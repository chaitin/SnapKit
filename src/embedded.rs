//! 宿主 API。会话所有权、取消和结果通道都在当前进程内。
use crate::{
    Error, Result, Target, Trace,
    output::{self, Confirmed},
    platform::privacy,
};
use std::{
    io::Write,
    path::PathBuf,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
};

#[cfg(target_os = "macos")]
pub(crate) mod macos;
#[cfg(not(target_os = "macos"))]
use crate::session as backend;
#[cfg(target_os = "macos")]
use macos as backend;

/// 一个请求只有一个交付目标。文件模式不会覆盖现有文件。
#[derive(Debug, Clone)]
pub enum Output {
    Png,
    Clipboard,
    File(PathBuf),
}

/// 宿主显式启用的操作，点击后只把选区 PNG 返回给本次调用者。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostAction {
    Ocr,
    Translate,
    Share,
}

/// 用户确认后才能得到结果；取消返回 Error::Cancelled。
#[derive(Debug)]
pub enum Capture {
    Png {
        bytes: Vec<u8>,
        width: u32,
        height: u32,
    },
    Copied,
    Saved,
    Action {
        action: HostAction,
        bytes: Vec<u8>,
    },
    /// 本地工具已单独处理，不再执行原输出。
    Handled,
}

/// 同一进程同时只能编辑一张截图。不同实例不能取消对方的请求。
#[derive(Clone)]
pub struct SnapKit {
    active: Arc<Mutex<Weak<Ticket>>>,
    magnifier: bool,
}

impl Default for SnapKit {
    fn default() -> Self {
        Self {
            active: Default::default(),
            magnifier: true,
        }
    }
}

static BUSY: AtomicBool = AtomicBool::new(false);
static NEXT: AtomicU64 = AtomicU64::new(1);
#[derive(Default)]
struct Ticket {
    cancelled: AtomicBool,
    submitted: AtomicBool,
}
impl Ticket {
    fn cancel(&self) -> bool {
        if self.submitted.swap(true, Ordering::AcqRel) {
            return false;
        }
        self.cancelled.store(true, Ordering::Release);
        true
    }
}

impl SnapKit {
    /// 创建库句柄，不抓屏、不启动进程、不初始化托盘。
    pub fn new() -> Self {
        Self::default()
    }
    /// 像素放大镜默认开启。此设置只影响返回的句柄，两个句柄共享取消权。
    /// 框选前单按 Shift 切换 HEX/RGB，按 C 复制当前显示的色值并结束请求。
    /// 使用 W/A/S/D 微调准星，不移动系统鼠标。完成选区后 C/W 恢复标注快捷键。
    #[must_use]
    pub fn with_magnifier(&self, enabled: bool) -> Self {
        Self {
            active: self.active.clone(),
            magnifier: enabled,
        }
    }
    /// 可选的预热；只初始化本进程的 UI 和渲染设备。
    pub fn init(&self) -> Result<()> {
        backend::init()
    }

    /// 非阻塞预热。macOS 在主线程调用，等待期间须继续驱动 AppKit。
    /// 接收端断开视为初始化失败；预热不会发起截图。
    pub fn start_init(&self) -> Result<mpsc::Receiver<Result<()>>> {
        let (tx, rx) = mpsc::channel();
        #[cfg(target_os = "macos")]
        macos::initialize(move |result| {
            let _ = tx.send(result);
        })?;
        #[cfg(not(target_os = "macos"))]
        std::thread::Builder::new()
            .name("snapkit-init".into())
            .spawn(move || {
                let _ = tx.send(backend::init());
            })
            .map_err(|_| Error::Unavailable)?;
        Ok(rx)
    }

    /// 供没有 Cocoa 事件循环的 macOS 宿主在主线程调用。Electron 不需要调用。
    #[cfg(target_os = "macos")]
    pub fn pump_events(&self) {
        macos::pump_events();
    }
    /// 在 macOS 主线程查询本进程是否仍有钉图窗口，供一次性宿主决定退出时机。
    #[cfg(target_os = "macos")]
    pub fn has_pins(&self) -> bool {
        macos::has_pins()
    }
    /// 提交可见的交互请求。异步宿主应在非 UI 线程上等待返回的对象。
    pub fn start(&self, output: Output) -> Result<PendingCapture> {
        self.start_with_actions(output, &[])
    }
    pub fn start_with_actions(
        &self,
        output: Output,
        actions: &[HostAction],
    ) -> Result<PendingCapture> {
        self.start_with_options(output, actions, crate::UiOptions::default())
    }
    pub fn start_with_options(
        &self,
        output: Output,
        actions: &[HostAction],
        ui: crate::UiOptions,
    ) -> Result<PendingCapture> {
        self.start_with_features(output, actions, ui, crate::LocalFeatures::default())
    }
    /// 宿主动作按需注册；本地工具默认保留，调用方可分别关闭。
    pub fn start_with_features(
        &self,
        output: Output,
        actions: &[HostAction],
        ui: crate::UiOptions,
        features: crate::LocalFeatures,
    ) -> Result<PendingCapture> {
        self.start_with_features_at(output, actions, ui, features, None)
    }
    /// 供同进程语言绑定传入单调时钟入口时间，不改变公开的截图选项或返回类型。
    #[doc(hidden)]
    pub fn start_with_features_at(
        &self,
        output: Output,
        actions: &[HostAction],
        ui: crate::UiOptions,
        features: crate::LocalFeatures,
        _native: Option<std::time::Instant>,
    ) -> Result<PendingCapture> {
        #[cfg(any(windows, target_os = "macos"))]
        let received = std::time::Instant::now();
        let (mut job, pending) = self.reserve(output)?;
        #[cfg(any(windows, target_os = "macos"))]
        job.trace.embedded(job.serial, _native, received);
        job.actions = actions.to_vec();
        job.ui = ui;
        job.features = features;
        backend::submit(job)?;
        Ok(pending)
    }
    fn reserve(&self, output: Output) -> Result<(Job, PendingCapture)> {
        let (job, rx) = self.acquire(output, None)?;
        let ticket = job.ticket.clone();
        Ok((job, PendingCapture { ticket, rx }))
    }
    /// 提交一次交互式录屏；与截图共用互斥锁，但取消权只属于返回的录屏句柄。
    pub fn start_recording(&self, options: crate::RecordingOptions) -> Result<crate::Recording> {
        let locale = options.locale;
        let (request, recording) = crate::recording::Request::new(options)?;
        let (mut job, _) = self.acquire(Output::Png, Some(request))?;
        if !Self::recording_available() {
            return Err(Error::Unavailable);
        }
        job.magnifier = false;
        job.ui = crate::UiOptions {
            tooltips: true,
            locale,
        };
        backend::submit(job)?;
        Ok(recording)
    }
    pub fn recording_available() -> bool {
        crate::recording::available()
    }
    fn acquire(
        &self,
        output: Output,
        recording: Option<crate::recording::Request>,
    ) -> Result<(Job, mpsc::Receiver<Result<Capture>>)> {
        let target = match &output {
            Output::Png => Target::Png,
            Output::Clipboard => Target::Clipboard,
            Output::File(p) if p.file_name().is_some() => Target::File,
            Output::File(_) => return Err(Error::Argument),
        };
        let ticket = Arc::new(Ticket::default());
        let mut slot = self.active.lock().map_err(|_| Error::Unavailable)?;
        BUSY.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Error::Busy)?;
        if recording.is_none() {
            *slot = Arc::downgrade(&ticket);
        }
        let (tx, rx) = mpsc::channel();
        let job = Job {
            recording: recording.map(Box::new),
            serial: NEXT.fetch_add(1, Ordering::Relaxed),
            target,
            output,
            magnifier: self.magnifier,
            actions: Vec::new(),
            ui: Default::default(),
            features: Default::default(),
            chosen: None,
            #[cfg(target_os = "macos")]
            local: None,
            desktop: privacy::stamp(),
            trace: Trace::new(false),
            ticket: ticket.clone(),
            tx,
        };
        Ok((job, rx))
    }
    /// 阻塞至用户确认或取消。已有 GUI 事件循环的宿主请用 start + 工作线程。
    pub fn capture(&self, output: Output) -> Result<Capture> {
        self.start(output)?.wait()
    }
    /// 只撤销这个句柄或其克隆的未提交请求。
    pub fn cancel(&self) -> bool {
        self.active
            .lock()
            .ok()
            .and_then(|slot| slot.upgrade())
            .is_some_and(|t| t.cancel())
    }
}

/// 丢弃等待对象即撤销未提交的请求。不会把迟到的图片交给下一次请求。
#[must_use]
pub struct PendingCapture {
    ticket: Arc<Ticket>,
    rx: mpsc::Receiver<Result<Capture>>,
}
impl PendingCapture {
    pub fn wait(self) -> Result<Capture> {
        #[cfg(target_os = "macos")]
        if macos::main_thread() {
            return macos::wait_main(&self.rx);
        }
        self.rx.recv().unwrap_or(Err(Error::Unavailable))
    }
    pub fn cancel(&self) -> bool {
        self.ticket.cancel()
    }
}
impl Drop for PendingCapture {
    fn drop(&mut self) {
        self.ticket.cancel();
    }
}

pub(crate) struct Job {
    pub recording: Option<Box<crate::recording::Request>>,
    pub magnifier: bool,
    pub ui: crate::UiOptions,
    pub actions: Vec<HostAction>,
    pub features: crate::LocalFeatures,
    chosen: Option<HostAction>,
    #[cfg(target_os = "macos")]
    local: Option<macos::Local>,
    pub serial: u64,
    pub target: Target,
    pub trace: Trace,
    output: Output,
    desktop: u64,
    ticket: Arc<Ticket>,
    tx: mpsc::Sender<Result<Capture>>,
}
impl Drop for Job {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}
impl Job {
    /// 后端给出实际可用的本地能力，不能扩大本次请求的授权。
    pub fn configure(
        &self,
        selection: &mut crate::editor::Selection,
        supported: Option<crate::LocalFeatures>,
    ) {
        selection.actions.clone_from(&self.actions);
        selection.ui = self.ui;
        if let Some(request) = &self.recording {
            selection.recording = Some(request.picker());
            selection.region = None;
            selection.portal_full = false;
        }
        selection.features = supported.map(|supported| crate::LocalFeatures {
            scroll: self.features.scroll && supported.scroll,
            pin: self.features.pin && supported.pin,
            save_as: self.features.save_as && supported.save_as,
        });
    }

    pub fn choose(&mut self, action: HostAction) -> Result<()> {
        if !self.actions.contains(&action) {
            return Err(Error::Argument);
        }
        self.chosen = Some(action);
        Ok(())
    }
    pub fn active(&self) -> bool {
        privacy::allows(self.desktop)
            && !self.ticket.cancelled.load(Ordering::Acquire)
            && self.recording.as_ref().is_none_or(|r| !r.cancelled())
    }
    fn reply(self, result: Result<Capture>) {
        let tx = self.tx.clone();
        drop(self);
        let _ = tx.send(result);
    }
    fn claim(&self) -> bool {
        !self.ticket.submitted.swap(true, Ordering::AcqRel) && self.active()
    }
    // 显式取色与确认图片共用提交保护；取消、锁屏或切换会话后不能写剪贴板。
    pub(crate) fn complete_color(self, copy: impl FnOnce() -> Result<()>) {
        let result = if !self.claim() {
            Err(Error::Cancelled)
        } else if !self.magnifier || self.chosen.is_some() {
            Err(Error::Argument)
        } else {
            copy().map(|()| Capture::Handled)
        };
        self.reply(result);
    }
    pub fn complete(self, result: Result<Confirmed>, clipboard: &mut Option<arboard::Clipboard>) {
        if self.recording.is_some() {
            self.abort_recording(result.err().unwrap_or(Error::Capture));
            return;
        }
        if !self.claim() {
            self.reply(Err(Error::Cancelled));
            return;
        }
        let result = match result {
            Err(e) => {
                self.reply(Err(e));
                return;
            }
            Ok(r) => r,
        };
        #[cfg(target_os = "macos")]
        if let Some(local) = &self.local {
            let allowed = match local {
                macos::Local::Pin(..) => self.features.pin,
                macos::Local::Save(_) => self.features.save_as,
            };
            if !allowed {
                self.reply(Err(Error::Argument));
                return;
            }
            match local {
                macos::Local::Pin(display, at) => {
                    let reply = macos::pin(*display, *at, result);
                    self.reply(reply);
                }
                macos::Local::Save(path) => {
                    let path = path.clone();
                    std::thread::spawn(move || {
                        let reply =
                            output::png(&result.region.crop(result.frame)).and_then(|bytes| {
                                output::save(&path, |file| {
                                    file.write_all(&bytes).map_err(|_| Error::Output)
                                })
                            });
                        self.reply(reply.map(|_| Capture::Handled));
                    });
                }
            }
            return;
        }
        if self.chosen.is_none() && matches!(self.output, Output::Clipboard) {
            let result = output::copy(result, clipboard, &self.trace).map(|()| Capture::Copied);
            self.reply(result);
        } else {
            std::thread::spawn(move || {
                let result = self.encode(result);
                self.reply(result);
            });
        }
    }
    fn encode(&self, confirmed: Confirmed) -> Result<Capture> {
        let image = confirmed.region.crop(confirmed.frame);
        let bytes = output::png(&image)?;
        if let Some(action) = self.chosen {
            return Ok(Capture::Action { action, bytes });
        }
        if let Output::File(path) = &self.output {
            output::save(path, |file| {
                file.write_all(&bytes).map_err(|_| Error::Output)
            })?;
            Ok(Capture::Saved)
        } else {
            Ok(Capture::Png {
                bytes,
                width: image.width(),
                height: image.height(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    #[ignore = "只在隔离的 Windows 扩展桌面运行，会实际取屏并显示遮罩"]
    fn windows_session_reveals_only_after_all_first_frames() {
        use std::time::{Duration, Instant};
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CMONITORS};
        // SAFETY: 仅查询当前虚拟桌面活动显示器的数量。
        let count = unsafe { GetSystemMetrics(SM_CMONITORS) } as usize;
        assert!(count >= 2, "需要至少两个独立输出");
        let kit = SnapKit::new();
        kit.init().unwrap();
        for cancel_early in [true, false] {
            // 和 start_with_features_at 一样直接提交真实 Job，保留计时记录而不输出日志。
            let (mut job, pending) = kit.reserve(Output::Png).unwrap();
            job.trace = Trace::new(true);
            let trace = job.trace.clone();
            backend::submit(job).unwrap();
            if !cancel_early {
                let deadline = Instant::now() + Duration::from_secs(10);
                while !trace
                    .events
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|s| s.stage == "input_ready")
                {
                    assert!(Instant::now() < deadline, "未进入交互状态");
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            assert!(kit.cancel());
            assert!(matches!(pending.wait(), Err(Error::Cancelled)));
            let events = trace.events.lock().unwrap();
            let stages: Vec<_> = events.iter().map(|s| s.stage.as_str()).collect();
            if cancel_early {
                assert!(!stages.contains(&"reveal_begin"));
                continue;
            }
            let order: Vec<_> = stages
                .iter()
                .copied()
                .filter(|s| {
                    matches!(
                        *s,
                        "first_frames_ready" | "reveal_begin" | "reveal_end" | "input_ready"
                    )
                })
                .collect();
            assert_eq!(
                order,
                [
                    "first_frames_ready",
                    "reveal_begin",
                    "reveal_end",
                    "input_ready"
                ]
            );
            let ready = stages
                .iter()
                .position(|s| *s == "first_frames_ready")
                .unwrap();
            for i in 0..count {
                let screen: Vec<_> = events[..ready]
                    .iter()
                    .filter(|s| s.screen == Some(i))
                    .map(|s| s.stage.as_str())
                    .collect();
                assert!(screen.starts_with(&[
                    "capture_start",
                    "capture_end",
                    "texture_queued",
                    "first_submit"
                ]));
            }
        }
    }

    fn confirmed() -> Confirmed {
        Confirmed {
            frame: image::RgbaImage::from_pixel(80, 60, image::Rgba([17, 42, 180, 255])),
            region: crate::editor::Region {
                x: 20,
                y: 10,
                width: 25,
                height: 14,
            },
        }
    }
    #[test]
    fn ownership_cancel_png_and_noclobber() {
        let a = SnapKit::new();
        let b = SnapKit::new();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("图.png");
        let video = dir.path().join("视频.mp4");
        let (mut request, recording) =
            crate::recording::Request::new(crate::RecordingOptions::new(&video)).unwrap();
        let (release, held) = mpsc::channel();
        request.preview_worker = Some(std::thread::spawn(move || {
            let _ = held.recv();
        }));
        let (job, _) = a.acquire(Output::Png, Some(request)).unwrap();
        assert!(!a.cancel());
        assert!(matches!(b.reserve(Output::Png), Err(Error::Busy)));
        assert!(recording.control().cancel());
        assert!(!job.active());
        // 模拟首帧等待期间取消成功，随后 GPU 报错或超时。
        job.complete(Err(Error::Capture), &mut None);
        assert!(matches!(b.reserve(Output::Png), Err(Error::Busy)));
        assert!(!recording.control().finished());
        release.send(()).unwrap();
        assert!(matches!(recording.wait(), Err(Error::Cancelled)));
        assert!(!video.exists());
        let disabled = a.with_magnifier(false);
        let picker = disabled.with_magnifier(true);
        let (job, pending) = a.reserve(Output::File(path.clone())).unwrap();
        assert!(job.magnifier && !disabled.magnifier && picker.magnifier);
        job.complete_color(|| Ok(()));
        assert!(matches!(pending.wait(), Ok(Capture::Handled)));
        assert!(!path.exists());
        let (job, pending) = picker.reserve(Output::Png).unwrap();
        assert!(a.cancel());
        job.complete_color(|| panic!("取消后不能写剪贴板"));
        assert!(matches!(pending.wait(), Err(Error::Cancelled)));
        let (job, pending) = disabled.reserve(Output::Png).unwrap();
        job.complete_color(|| panic!("显式关闭放大镜时不能取色"));
        assert!(matches!(pending.wait(), Err(Error::Argument)));
        let (job, pending) = picker.reserve(Output::Clipboard).unwrap();
        job.complete_color(|| Err(Error::Output));
        assert!(matches!(pending.wait(), Err(Error::Output)));
        let (job, pending) = a.reserve(Output::File(path.clone())).unwrap();
        assert!(matches!(
            b.start_recording(crate::RecordingOptions::new(&video)),
            Err(Error::Busy)
        ));
        assert!(matches!(b.reserve(Output::Png), Err(Error::Busy)));
        let mut sel = crate::editor::Selection::default();
        let all = crate::LocalFeatures {
            scroll: true,
            pin: true,
            save_as: true,
        };
        job.configure(&mut sel, Some(all));
        assert_eq!(sel.features, Some(all));
        assert!(!b.cancel());
        assert!(a.cancel());
        job.complete(Ok(confirmed()), &mut None);
        assert!(matches!(pending.wait(), Err(Error::Cancelled)));
        assert!(!path.exists());
        let (job, pending) = b.reserve(Output::Png).unwrap();
        assert!(!a.cancel());
        job.complete(Ok(confirmed()), &mut None);
        let Capture::Png {
            bytes,
            width,
            height,
        } = pending.wait().unwrap()
        else {
            panic!()
        };
        assert_eq!((width, height), (25, 14));
        assert_eq!(
            image::load_from_memory(&bytes)
                .unwrap()
                .into_rgba8()
                .get_pixel(0, 0)
                .0,
            [17, 42, 180, 255]
        );
        let (job, pending) = a.reserve(Output::File(path.clone())).unwrap();
        job.complete(Ok(confirmed()), &mut None);
        assert!(matches!(pending.wait(), Ok(Capture::Saved)));
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let (job, pending) = a.reserve(Output::File(path.clone())).unwrap();
        job.complete(Ok(confirmed()), &mut None);
        assert!(matches!(pending.wait(), Err(Error::Output)));
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let (job, pending) = a.reserve(Output::Clipboard).unwrap();
        drop(pending);
        let mut clipboard = None;
        job.complete(Ok(confirmed()), &mut clipboard);
        assert!(clipboard.is_none());
        for action in [HostAction::Ocr, HostAction::Translate, HostAction::Share] {
            let (mut job, pending) = a.reserve(Output::Clipboard).unwrap();
            job.features = crate::LocalFeatures {
                scroll: true,
                pin: true,
                save_as: false,
            };
            assert_eq!(job.choose(action), Err(Error::Argument));
            job.actions.push(action);
            job.configure(&mut sel, None);
            assert_eq!(sel.features, None);
            assert_eq!(sel.actions, [action]);
            job.configure(
                &mut sel,
                Some(crate::LocalFeatures {
                    scroll: false,
                    ..all
                }),
            );
            sel.reset();
            assert_eq!(
                sel.features,
                Some(crate::LocalFeatures {
                    pin: true,
                    scroll: false,
                    save_as: false,
                })
            );
            assert_eq!(sel.actions, [action]);
            job.choose(action).unwrap();
            job.complete(Ok(confirmed()), &mut clipboard);
            let Capture::Action {
                action: selected,
                bytes: data,
            } = pending.wait().unwrap()
            else {
                panic!()
            };
            assert_eq!(selected, action);
            assert_eq!(data, bytes);
            assert!(clipboard.is_none());
        }
        #[cfg(target_os = "macos")]
        {
            let file = dir.path().join("另存.png");
            let (mut job, pending) = a.reserve(Output::Clipboard).unwrap();
            job.features.save_as = false;
            job.local = Some(macos::Local::Save(file.clone()));
            job.complete(Ok(confirmed()), &mut clipboard);
            assert!(matches!(pending.wait(), Err(Error::Argument)));
            assert!(!file.exists());
            let (mut job, pending) = a.reserve(Output::Clipboard).unwrap();
            job.local = Some(macos::Local::Save(file.clone()));
            job.complete(Ok(confirmed()), &mut clipboard);
            assert!(matches!(pending.wait(), Ok(Capture::Handled)));
            assert_eq!(std::fs::read(&file).unwrap(), bytes);
            assert!(clipboard.is_none());
            let (mut job, pending) = a.reserve(Output::Png).unwrap();
            job.local = Some(macos::Local::Save(file));
            job.complete(Ok(confirmed()), &mut clipboard);
            assert!(matches!(pending.wait(), Err(Error::Output)));
        }
    }
}
