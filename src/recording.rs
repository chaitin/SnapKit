//! 录屏和截图只共享选择界面和请求锁。确认后整份 Job 移交给录制线程，
//! 包括结果提交前的桌面会话校验；不经过 PNG / 剪贴板交付逻辑。
use crate::{
    Error, Locale, Result,
    editor::{Region, Size},
    embedded::Job,
    platform::Display,
};
use image::RgbaImage;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
#[cfg(target_os = "macos")]
mod macos;
mod movie;
mod status;
#[cfg(target_os = "macos")]
use macos as desktop;
#[cfg(any(windows, target_os = "linux", test))]
use status::Phase;
use status::RecordingStatus;
#[cfg(any(windows, target_os = "linux", test))]
mod strip;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as desktop;
#[cfg(target_os = "linux")]
pub(crate) mod linux;
pub(crate) use desktop::available;
#[cfg(target_os = "linux")]
use linux as desktop;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordingMode {
    Region,
    Display,
}
#[derive(Clone, Debug)]
pub struct RecordingOptions {
    pub path: PathBuf,
    pub mode: RecordingMode,
    pub cursor: bool,
    pub countdown_sec: u8,
    pub max_duration_ms: Option<u64>,
    pub locale: Locale,
}
impl RecordingOptions {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            mode: RecordingMode::Region,
            cursor: true,
            countdown_sec: 3,
            max_duration_ms: None,
            locale: Locale::ZhCn,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    Stopped,
    Limit,
}
#[derive(Clone, Debug)]
pub struct RecordingResult {
    pub path: PathBuf,
    pub duration_ms: u64,
    pub size_bytes: u64,
    pub width: u32,
    pub height: u32,
    pub reason: StopReason,
}
#[derive(Default)]
struct State {
    start: Option<Instant>,
    end: Option<(Instant, Option<StopReason>)>,
    done: bool,
}
#[derive(Clone, Default)]
pub struct RecordingControl(Arc<Mutex<State>>);
impl RecordingControl {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn started(&self) -> bool {
        self.state().start.is_some()
    }
    pub fn finished(&self) -> bool {
        self.state().done
    }
    fn terminate(&self, reason: Option<StopReason>) -> bool {
        let mut s = self.state();
        if s.done || s.end.is_some() || (reason.is_some() && s.start.is_none()) {
            return false;
        }
        s.end = Some((Instant::now(), reason));
        true
    }
    pub fn stop(&self) -> bool {
        self.terminate(Some(StopReason::Stopped))
    }
    pub fn cancel(&self) -> bool {
        self.terminate(None)
    }
}
#[must_use = "丢弃未完成的会话将请求取消录屏"]
pub struct Recording {
    control: RecordingControl,
    rx: mpsc::Receiver<Result<RecordingResult>>,
}
impl Recording {
    pub fn control(&self) -> RecordingControl {
        self.control.clone()
    }
    pub fn wait(self) -> Result<RecordingResult> {
        #[cfg(target_os = "macos")]
        if crate::embedded::macos::main_thread() {
            return crate::embedded::macos::wait_main(&self.rx);
        }
        self.rx.recv().unwrap_or(Err(Error::Unavailable))
    }
}
impl Drop for Recording {
    fn drop(&mut self) {
        self.control.cancel();
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Picker {
    pub display: bool,
    pub cursor: bool,
    pub countdown: u8,
    pub limit: Option<u64>,
    pub reauthorize_cursor: bool,
}
impl Picker {
    // 录前可选的档位和最小尺寸同时约束显示、点击与键盘确认。
    pub const DELAYS: [u8; 3] = [0, 3, 5];

    pub fn valid_region(r: Region) -> bool {
        r.width >= 64 && r.height >= 64
    }
}
pub(crate) struct Request {
    pub preview_worker: Option<thread::JoinHandle<()>>,
    #[cfg(target_os = "linux")]
    pub monitor: Option<linux::Monitor>,
    pub options: RecordingOptions,
    control: RecordingControl,
    tx: mpsc::Sender<Result<RecordingResult>>,
    #[cfg(target_os = "linux")]
    pub portal: linux::Portal,
}
impl Request {
    pub fn new(options: RecordingOptions) -> Result<(Self, Recording)> {
        let p = &options.path;
        if !p.is_absolute()
            || p.as_os_str().as_encoded_bytes().contains(&0)
            || !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4"))
            || !Picker::DELAYS.contains(&options.countdown_sec)
            || options
                .max_duration_ms
                .is_some_and(|ms| !(1000..=9007199254740991).contains(&ms))
        {
            return Err(Error::Argument);
        }
        if p.symlink_metadata().is_ok() || !p.parent().is_some_and(|dir| dir.is_dir()) {
            return Err(Error::Output);
        }
        let (tx, rx) = mpsc::channel();
        let control = RecordingControl::default();
        Ok((
            Self {
                preview_worker: None,
                #[cfg(target_os = "linux")]
                monitor: None,
                options,
                control: control.clone(),
                tx,
                #[cfg(target_os = "linux")]
                portal: Default::default(),
            },
            Recording { control, rx },
        ))
    }
    pub fn picker(&self) -> Picker {
        Picker {
            display: self.options.mode == RecordingMode::Display,
            cursor: self.options.cursor,
            countdown: self.options.countdown_sec,
            limit: self.options.max_duration_ms,
            reauthorize_cursor: false,
        }
    }
    pub fn cancelled(&self) -> bool {
        #[cfg(target_os = "linux")]
        if self.monitor.as_ref().is_some_and(linux::Monitor::lost) {
            return true;
        }
        matches!(self.control.state().end, Some((_, None)))
    }
}
impl Job {
    pub(crate) fn abort_recording(mut self, error: Error) {
        // 所有桌面后端都必须在取帧线程退出后才能释放 BUSY。不能在 UI 线程 join。
        if let Some(worker) = self
            .recording
            .as_mut()
            .and_then(|r| r.preview_worker.take())
        {
            thread::spawn(move || {
                let _ = worker.join();
                self.finish_recording(Err(error));
            });
        } else {
            self.finish_recording(Err(error));
        }
    }
    pub(crate) fn finish_recording(mut self, result: Result<RecordingResult>) {
        if let Some(request) = self.recording.take() {
            // 启动期间的取消和结束共用同一把锁。已接受的取消优先于稍后到达的
            // 首帧错误或超时，但不覆盖开始录制后的成片、清理错误。
            let mut state = request.control.state();
            let result = if state.start.is_none()
                && matches!(state.end, Some((_, None)))
                && matches!(result, Err(Error::Capture))
            {
                Err(Error::Cancelled)
            } else {
                result
            };
            state.done = true;
            drop(state);
            let tx = request.tx.clone();
            drop(request);
            drop(self);
            let _ = tx.send(result);
        }
    }
    pub(crate) fn record_region(
        mut self,
        display: Option<Display>,
        region: Region,
        picker: Picker,
    ) {
        thread::spawn(move || {
            if let Some(worker) = self
                .recording
                .as_mut()
                .and_then(|r| r.preview_worker.take())
                && worker.join().is_err()
            {
                self.finish_recording(Err(Error::Capture));
                return;
            }
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.record_loop(display, region, picker)
            }))
            .unwrap_or(Err(Error::Capture));
            self.finish_recording(outcome);
        });
    }
    fn record_loop(
        &self,
        display: Option<Display>,
        region: Region,
        picker: Picker,
    ) -> Result<RecordingResult> {
        let request = self.recording.as_ref().ok_or(Error::Unavailable)?;
        let path = &request.options.path;
        let mut file = tempfile::Builder::new()
            .prefix(".snapkit-")
            .suffix(".part")
            .tempfile_in(path.parent().ok_or(Error::Argument)?)
            .map_err(|_| Error::Output)?;
        let outcome = self.encode_recording(file.as_file_mut(), display, region, picker);
        complete_file(file, path, outcome, self.active())
    }
    fn encode_recording(
        &self,
        file: &mut std::fs::File,
        display: Option<Display>,
        region: Region,
        picker: Picker,
    ) -> Result<RecordingResult> {
        let request = self.recording.as_ref().ok_or(Error::Unavailable)?;
        let control = &request.control;
        let check = || {
            if self.active() {
                Ok(())
            } else {
                Err(Error::Cancelled)
            }
        };
        check()?;
        let mut backend = desktop::Source::new(request, display, region, picker.cursor)?;
        let countdown = Instant::now() + Duration::from_secs(picker.countdown.into());
        while let Some(left) = countdown.checked_duration_since(Instant::now()) {
            check()?;
            backend.update(control, RecordingStatus::countdown(left))?;
            thread::sleep(Duration::from_millis(20));
        }
        check()?;
        backend.update(control, RecordingStatus::STARTING)?;
        check()?;
        let mut movie = movie::Movie::new(file, region)?;
        let opening = Instant::now();
        check()?;
        backend.start()?;
        let mut start = None;
        let (end, reason) = loop {
            check()?;
            if let Some(t) = start {
                let elapsed = Instant::now().duration_since(t);
                // 先处理已经到达控制条的用户命令，再执行自动到限。
                backend.update(control, RecordingStatus::live(elapsed, picker.limit))?;
                if picker
                    .limit
                    .is_some_and(|ms| elapsed.as_millis() >= ms as u128)
                {
                    control.terminate(Some(StopReason::Limit));
                }
            } else {
                check_start_deadline(opening.elapsed())?;
                backend.update(control, RecordingStatus::STARTING)?;
            }
            if let Some((at, reason)) = control.state().end {
                break (at, reason.ok_or(Error::Cancelled)?);
            }
            let Some(frame) = backend.next()? else {
                continue;
            };
            check()?;
            if control.state().end.is_some() {
                continue;
            }
            let now = Instant::now();
            if start.is_none() {
                check_start_deadline(now.duration_since(opening))?;
            }
            let t = *start.get_or_insert(now);
            let elapsed = now.duration_since(t).as_millis() as u64;
            if picker.limit.is_some_and(|ms| elapsed >= ms) {
                continue;
            }
            movie.push(frame, elapsed)?;
            let mut state = control.state();
            if state.end.is_none() {
                state.start = Some(t);
            }
        };
        backend.stop();
        check()?;
        backend.update(control, RecordingStatus::SAVING)?;
        let elapsed = end
            .saturating_duration_since(start.ok_or(Error::Capture)?)
            .as_millis() as u64;
        let duration_ms = movie.finish(elapsed.min(picker.limit.unwrap_or(u64::MAX)))?;
        file.sync_all().map_err(|_| Error::Output)?;
        let size_bytes = file.metadata().map_err(|_| Error::Output)?.len();
        drop(backend);
        check()?;
        let (width, height) = dimensions(region);
        Ok(RecordingResult {
            path: request.options.path.clone(),
            duration_ms,
            width,
            height,
            size_bytes,
            reason,
        })
    }
}
#[cfg(any(windows, test))]
fn clamp_bar(
    (x, y): (i32, i32),
    (w, h): (i32, i32),
    (left, top, right, bottom): (i32, i32, i32, i32),
) -> Option<(i32, i32)> {
    if w <= 0 || h <= 0 || right - left < w || bottom - top < h {
        return None;
    }
    Some((x.clamp(left, right - w), y.clamp(top, bottom - h)))
}
fn check_start_deadline(elapsed: Duration) -> Result<()> {
    if elapsed >= Duration::from_secs(5) {
        Err(Error::Capture)
    } else {
        Ok(())
    }
}
// 不能只依赖 NamedTempFile 的析构：删除失败时调用方必须能区分取消和残片。
fn complete_file<T>(
    file: tempfile::NamedTempFile,
    path: &std::path::Path,
    outcome: Result<T>,
    active: bool,
) -> Result<T> {
    match outcome {
        Ok(value) if active => {
            file.persist_noclobber(path).map_err(|_| Error::Output)?;
            Ok(value)
        }
        other => {
            file.close().map_err(|_| Error::Output)?;
            Err(if active {
                other.err().unwrap_or(Error::Capture)
            } else {
                Error::Cancelled
            })
        }
    }
}
fn scaled(r: Region) -> Size {
    let (w, h) = (r.width, r.height);
    let scale = 1f64
        .min(1920. / w.max(h) as f64)
        .min(1080. / w.min(h) as f64);
    (
        ((w as f64 * scale).round() as u32).max(1),
        ((h as f64 * scale).round() as u32).max(1),
    )
}
pub(crate) fn dimensions(r: Region) -> Size {
    let (w, h) = scaled(r);
    (w.next_multiple_of(2).max(16), h.next_multiple_of(2).max(16))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn whole_bar_including_save_and_discard_is_kept_inside_work_area() {
        let work = (-1920, 32, 0, 1040);
        assert_eq!(clamp_bar((-20, 1032), (418, 44), work), Some((-418, 996)));
        assert_eq!(clamp_bar((-2111, -21), (627, 66), work), Some((-1920, 32)));
        assert_eq!(clamp_bar((-800, 270), (418, 44), work), Some((-800, 270)));
        assert_eq!(clamp_bar((0, 0), (418, 44), (0, 0, 320, 240)), None);
    }
    #[test]
    fn first_frame_must_arrive_before_deadline() {
        assert_eq!(check_start_deadline(Duration::from_millis(4995)), Ok(()));
        assert_eq!(
            check_start_deadline(Duration::from_millis(5000)),
            Err(Error::Capture)
        );
        assert_eq!(
            check_start_deadline(Duration::from_millis(5005)),
            Err(Error::Capture)
        );
    }
    #[test]
    fn cancelling_a_recording_checks_cleanup_and_never_publishes() {
        let root = tempfile::tempdir().unwrap();
        let output = root.path().join("out.mp4");
        let file = tempfile::NamedTempFile::new_in(root.path()).unwrap();
        let tmp = file.path().to_owned();
        assert_eq!(
            complete_file(file, &output, Ok(()), false),
            Err(Error::Cancelled)
        );
        assert!(!output.exists() && !tmp.exists());
        #[cfg(unix)]
        {
            let dir = root.path().join("videos");
            std::fs::create_dir(&dir).unwrap();
            let file = tempfile::NamedTempFile::new_in(&dir).unwrap();
            std::fs::rename(&dir, root.path().join("renamed")).unwrap();
            assert_eq!(
                complete_file(file, &output, Ok(()), false),
                Err(Error::Output)
            );
        }
    }
    #[test]
    fn only_the_first_command_wins() {
        let c = RecordingControl::default();
        assert!(!c.stop());
        c.state().start = Some(Instant::now());
        let other = c.clone();
        assert!(other.stop());
        assert!(!c.cancel());
        assert!(!c.terminate(Some(StopReason::Limit)));
        assert!(matches!(
            c.state().end,
            Some((_, Some(StopReason::Stopped)))
        ));
        let next = RecordingControl::default();
        assert!(next.cancel());
        assert!(!next.stop());
    }
    #[test]
    fn rejects_invalid_options_before_authorization() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clip.mp4");
        for p in [PathBuf::from("relative.mp4"), dir.path().join("clip.png")] {
            assert!(matches!(
                Request::new(RecordingOptions::new(p)),
                Err(Error::Argument)
            ));
        }
        let mut options = RecordingOptions::new(&path);
        options.countdown_sec = 1;
        assert!(matches!(
            Request::new(options.clone()),
            Err(Error::Argument)
        ));
        options.countdown_sec = 0;
        options.max_duration_ms = Some(999);
        assert!(matches!(Request::new(options), Err(Error::Argument)));
        std::fs::write(&path, b"existing").unwrap();
        assert!(matches!(
            Request::new(RecordingOptions::new(&path)),
            Err(Error::Output)
        ));
        assert_eq!(std::fs::read(&path).unwrap(), b"existing");
    }
    #[test]
    fn output_bounds_and_picker_do_not_enable_annotation() {
        use crate::editor::{Action, Selection, Tool};
        let r = Region {
            x: 0,
            y: 0,
            width: 3840,
            height: 2160,
        };
        assert_eq!(dimensions(r), (1920, 1080));
        assert_eq!(
            dimensions(Region {
                width: 2160,
                height: 3840,
                ..r
            }),
            (1080, 1920)
        );
        let mut s = Selection::default();
        s.recording = Some(Picker {
            cursor: true,
            display: false,
            countdown: 3,
            limit: None,
            reauthorize_cursor: false,
        });
        s.action(Action::Tool(Tool::Pen));
        assert_eq!(s.tool, Tool::Select);
        s.region = Some(Region { width: 63, ..r });
        assert!(!s.enabled(Action::Confirm));
        s.picker_action(Action::RecordMode, (1920, 1080));
        assert!(s.enabled(Action::Confirm));
        assert_eq!(s.confirmed().unwrap().width, 1920);
        for seconds in [0, 5, 3, 5] {
            s.picker_action(Action::RecordTimer(seconds), (1920, 1080));
            assert_eq!(s.recording.unwrap().countdown, seconds);
        }
        s.picker_action(Action::RecordTimer(2), (1920, 1080));
        s.picker_action(Action::RecordCursor, (1920, 1080));
        s.reset();
        let picker = s.recording.unwrap();
        assert_eq!(picker.countdown, 5);
        assert!(!picker.cursor);
    }
}
