use super::*;
use std::{
    ffi::CString,
    ptr,
    sync::atomic::{AtomicU64, Ordering},
};
use stitch::{Strip, Update};

unsafe extern "C" {
    fn sk_scroll_begin(
        panel: Ptr,
        display: u32,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        tooltips: bool,
        english: bool,
    ) -> bool;
    fn sk_scroll_status(
        panel: Ptr,
        message: *const c_char,
        height: u32,
        undo: bool,
        paused: bool,
        busy: bool,
        uncertain: bool,
        pixels: *const u8,
        w: u32,
        h: u32,
    );
    fn sk_scroll_take(panel: Ptr, wheel: *mut u32, state: *mut i32, flush: bool) -> Ptr;
    fn sk_scroll_retry(panel: Ptr);
    fn sk_scroll_failed(panel: Ptr, stage: i32) -> i32;
    fn sk_scroll_copy(buffer: Ptr, pixels: *mut u8, width: u32, height: u32) -> bool;
    fn sk_scroll_release(buffer: Ptr);
}

// 只把持有独立引用的 CVPixelBuffer 交给后台线程；不在后台访问 AppKit。
struct Buffer(Ptr);
// SAFETY: 所有权由 sk_scroll_take 转移，工作线程只读锁定一次，析构释放一次。
unsafe impl Send for Buffer {}
impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe { sk_scroll_release(self.0) }
    }
}
impl Buffer {
    fn image(&self, width: u32, height: u32) -> Result<RgbaImage> {
        let mut image = RgbaImage::new(width, height);
        if unsafe { sk_scroll_copy(self.0, image.as_mut_ptr(), width, height) } {
            Ok(image)
        } else {
            Err(Error::Capture)
        }
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Phase {
    Starting,
    Running,
    Paused,
    Failed,
}
#[derive(PartialEq, Clone, Copy)]
enum Command {
    Undo,
    Export,
    Edit,
}

pub(super) struct Live {
    locale: crate::Locale,
    misses: u8,
    id: u64,
    i: usize,
    region: Region,
    strip: Option<Strip>,
    phase: Phase,
    command: Option<Command>,
    drain_after: Option<Instant>,
    since: Instant,
    wheel: u32,
    last_motion: Instant,
    last_result: Update,
}

impl Live {
    fn fail(&mut self, panel: Ptr, stage: i32) {
        // 终止旧流，保留已拼接的数据。故障时不自动交付不完整的图片。
        let code = unsafe { sk_scroll_failed(panel, stage) };
        self.phase = Phase::Failed;
        self.command = None;
        self.drain_after = None;
        self.status(panel, &failure_message(stage, code, self.locale), false);
    }
    fn status(&self, panel: Ptr, message: &str, refresh: bool) {
        let Some(strip) = &self.strip else { return };
        let image = refresh.then(|| strip.thumbnail());
        let (bytes, w, h) = image.as_ref().map_or((ptr::null(), 0, 0), |img| {
            (img.as_ptr(), img.width(), img.height())
        });
        let text = CString::new(message).unwrap();
        // 缩略图由面板同步复制，原始图像留在当前会话内。
        unsafe {
            sk_scroll_status(
                panel,
                text.as_ptr(),
                strip.height(),
                strip.can_undo(),
                self.phase == Phase::Paused,
                self.command.is_some(),
                self.misses >= 2,
                bytes,
                w,
                h,
            )
        };
    }
    fn reset_motion(&mut self, now: Instant) {
        self.misses = 0;
        self.wheel = 0;
        self.last_motion = now;
        self.last_result = Update::Still;
    }
    fn at_boundary(&self, now: Instant) -> bool {
        // 空闲或折返不是到达边界：只有继续滚动、画面仍不变才暂停。
        self.wheel >= 4
            && self.last_result == Update::Still
            && now.duration_since(self.last_motion) >= Duration::from_millis(650)
            && self.strip.as_ref().is_some_and(Strip::can_undo)
    }
}

impl Screen {
    pub(super) fn view(&self, d: &Display) -> View {
        if !self.selection.long_image {
            return View::new(d.size, d.size, false);
        }
        let (w, h) = d.size;
        let margin = (16. * d.scale).round() as u32;
        let area = (
            w.saturating_sub(2 * margin).max(1),
            h.saturating_sub(8 * margin).max(1),
        );
        let mut v = View::new(area, self.frame.as_ref().unwrap().dimensions(), true);
        v.origin.0 += margin as f64;
        v.origin.1 += margin as f64;
        v
    }
}

impl Ui {
    pub(super) fn begin_scroll(&mut self, i: usize) -> Result<()> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.validate()?;
        let screen = &mut self.screens[i];
        if !screen.selection.enabled(Action::Scroll) {
            return Ok(());
        }
        let r = screen.selection.confirmed().ok_or(Error::Capture)?;
        screen.selection.toolbar_hover = None;
        let frame = screen.frame.as_ref().ok_or(Error::Capture)?;
        let first = image::imageops::crop_imm(frame, r.x, r.y, r.width, r.height).to_image();
        let stamp = Instant::now();
        let ui = screen.selection.ui;
        let live = Live {
            locale: ui.locale,
            misses: 0,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            i,
            region: r,
            phase: Phase::Starting,
            command: None,
            drain_after: None,
            strip: Some(Strip::new(
                first,
                self.gpu.device.limits().max_texture_dimension_2d,
            )),
            since: stamp,
            wheel: 0,
            last_motion: stamp,
            last_result: Update::Still,
        };
        let panel = screen.panel.0;
        for s in &self.screens {
            unsafe { sk_hide(s.panel.0) }
        }
        if !unsafe {
            sk_scroll_begin(
                panel,
                self.displays[i].key,
                r.x,
                r.y,
                r.width,
                r.height,
                ui.tooltips,
                ui.locale == crate::Locale::EnUs,
            )
        } {
            return self.restore(i);
        }
        live.status(panel, "", true);
        self.mode = Some(Mode::Scroll(Box::new(live)));
        Ok(())
    }

    pub(super) fn scroll_action(&mut self, i: usize, kind: i32) -> Result<()> {
        let Some(Mode::Scroll(live)) = &mut self.mode else {
            return Ok(());
        };
        if live.i != i {
            return Ok(());
        }
        if kind == 15 {
            return self.restore(i);
        }
        if live.command.is_some() {
            return Ok(());
        }
        match kind {
            12 if live.phase == Phase::Failed => {
                let panel = self.screens[i].panel.0;
                live.phase = Phase::Starting;
                live.since = Instant::now();
                live.reset_motion(live.since);
                unsafe { sk_scroll_retry(panel) };
                live.status(panel, "", false);
            }
            12 if live.phase == Phase::Paused => {
                live.phase = Phase::Running;
                live.reset_motion(Instant::now());
                live.status(self.screens[i].panel.0, "", false);
            }
            13 => live.command = Some(Command::Undo),
            14 => live.command = Some(Command::Export),
            16 => live.command = Some(Command::Edit),
            _ => return Ok(()),
        }
        if matches!(live.command, Some(Command::Edit | Command::Export))
            && live.phase == Phase::Running
        {
            // 点击可能早于最后一次屏幕刷新。给流一个采样周期，再强制取一次末帧。
            live.drain_after = Some(Instant::now() + Duration::from_millis(135));
            live.status(self.screens[i].panel.0, "", false);
        }
        self.scroll_tick()
    }

    pub(super) fn scroll_tick(&mut self) -> Result<()> {
        let Some(Mode::Scroll(live)) = &mut self.mode else {
            return Ok(());
        };
        if live.strip.is_none() {
            return Ok(());
        }
        let panel = self.screens[live.i].panel.0;
        if live.command == Some(Command::Undo) {
            live.command = None;
            live.strip.as_mut().unwrap().undo();
            if live.phase != Phase::Failed {
                live.phase = Phase::Paused;
            }
            live.reset_motion(Instant::now());
            live.status(panel, "", true);
            return Ok(());
        }
        if live.phase == Phase::Paused || live.phase == Phase::Failed {
            return self.finish_scroll();
        }
        let mut state = 0;
        let mut wheel = 0;
        let now = Instant::now();
        if live.drain_after.is_some_and(|deadline| now < deadline) {
            return Ok(());
        }
        live.drain_after = None;
        let final_sample = live.command.is_some();
        let raw = unsafe { sk_scroll_take(panel, &mut wheel, &mut state, final_sample) };
        if wheel > 0 {
            if live.wheel == 0 {
                live.last_motion = now;
            }
            live.wheel = live.wheel.saturating_add(wheel);
            self.deadline = now + Duration::from_secs(300);
        }
        if raw.is_null() {
            if state < 0 || (state == 0 && now.duration_since(live.since) > Duration::from_secs(8))
            {
                live.fail(panel, if state < 0 { state } else { -9 });
                return Ok(());
            } else if state == 2 {
                return Ok(());
            } else if state == 0 && final_sample {
                live.command = None;
                live.status(panel, "", false);
            } else if state == 1 && live.at_boundary(now) {
                live.phase = Phase::Paused;
                live.status(panel, "", false);
            }
            return self.finish_scroll();
        }
        let buffer = Buffer(raw);
        let serial = self.job.as_ref().ok_or(Error::Cancelled)?.serial;
        let id = live.id;
        let region = live.region;
        let mut strip = live.strip.take().unwrap();
        // 同时至多一个匹配任务；屏幕流在其间用新帧覆盖积压帧。
        thread::spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let image = buffer.image(region.width, region.height)?;
                drop(buffer);
                Ok(strip.append(image))
            }))
            .unwrap_or(Err(Error::Capture));
            post(move || {
                dispatch(serial, |ui| {
                    let Some(Mode::Scroll(live)) = &mut ui.mode else {
                        return Ok(());
                    };
                    if live.id != id {
                        return Ok(());
                    }
                    live.strip = Some(strip);
                    let panel = ui.screens[live.i].panel.0;
                    let Ok(update) = outcome else {
                        live.fail(panel, -10);
                        return Ok(());
                    };
                    let initial = live.phase == Phase::Starting;
                    live.phase = Phase::Running;
                    let grew = matches!(update, Update::Added | Update::Prepended);
                    if grew || update == Update::Revisited {
                        live.reset_motion(Instant::now());
                        ui.deadline = Instant::now() + Duration::from_secs(300);
                    } else if update == Update::Limit {
                        live.phase = Phase::Paused;
                    } else if !matches!(update, Update::Still) {
                        live.misses = live.misses.saturating_add(1);
                        live.last_result = update;
                    }
                    if live.command.is_some() {
                        if !final_sample {
                            return ui.scroll_tick();
                        }
                        // 完成或标注的是预览中已拼好的部分。松手回弹等不可靠末帧不应拦截操作。
                        return ui.finish_scroll();
                    }
                    if live.phase == Phase::Running && live.at_boundary(Instant::now()) {
                        live.phase = Phase::Paused;
                        live.status(panel, "", false);
                    } else if initial || update != Update::Still {
                        live.status(panel, "", grew);
                    }
                    Ok(())
                })
            });
        });
        Ok(())
    }

    fn finish_scroll(&mut self) -> Result<()> {
        let Some(Mode::Scroll(live)) = &self.mode else {
            return Ok(());
        };
        let Some(command) = live.command else {
            return Ok(());
        };
        if command == Command::Undo {
            return self.scroll_tick();
        }
        self.validate()?;
        let Some(Mode::Scroll(live)) = self.mode.take() else {
            unreachable!()
        };
        let i = live.i;
        let frame = live.strip.ok_or(Error::Capture)?.finish();
        let size = frame.dimensions();
        platform::check_size(size)?;
        if command == Command::Export {
            let region = Region {
                x: 0,
                y: 0,
                width: size.0,
                height: size.1,
            };
            self.finish(Ok(Confirmed { frame, region }));
            return Ok(());
        }
        let screen = &mut self.screens[i];
        let texture = Renderer::upload_to(&self.gpu, &frame)?;
        self.gpu.renderer.write().free_texture(&screen.texture);
        screen.frame = Some(frame);
        screen.texture = texture;
        screen.button = None;
        screen.candidates.clear();
        let mut selection = Selection::full(size);
        selection.actions = std::mem::take(&mut screen.selection.actions);
        selection.ui = screen.selection.ui;
        selection.long_image = true;
        selection.native_text = true;
        selection.features = screen.selection.features;
        screen.selection = selection;
        unsafe { sk_end_tools(screen.panel.0) };
        self.draw(i)?;
        unsafe { sk_show(self.screens[i].panel.0, true) };
        Ok(())
    }
}

// 与 macOS 桥接层的 SKList 等错误阶段一一对应，不记录选区内容或窗口名称。
fn failure_message(stage: i32, code: i32, locale: crate::Locale) -> String {
    if locale == crate::Locale::EnUs {
        let reason = match code {
            -3801 | -3803 => "Check the host app's screen recording permission",
            -3817 | -3821 => "Screen recording stopped",
            _ => match stage {
                -2 => "Screen list unavailable",
                -3 => "Display disconnected",
                -4 => "Preview not ready",
                -5 => "Cannot connect to video output",
                -6 => "Cannot start capture",
                -7 => "Capture interrupted",
                -8 => "Frame capture failed",
                -9 => "First frame timed out",
                -10 => "Unexpected frame size or format",
                _ => "Capture session unavailable",
            },
        };
        return if code == 0 {
            reason.into()
        } else {
            format!("{reason} ({code})")
        };
    }
    let reason = match code {
        -3801 => "请检查宿主应用的屏幕录制权限",
        -3803 => "宿主应用缺少录屏授权",
        -3817 => "已停止屏幕录制",
        -3821 => "系统已停止录制",
        _ => match stage {
            -2 => "无法获取屏幕列表",
            -3 => "找不到选区所在屏幕",
            -4 => "预览窗口尚未就绪，请重试",
            -5 => "无法连接画面输出",
            -6 => "无法启动选区录制",
            -7 => "屏幕录制已中断",
            -8 => "单帧采集失败",
            -9 => "等待首帧超时，请重试",
            -10 => "画面尺寸或格式不匹配",
            _ => "找不到录制会话",
        },
    };
    if code == 0 {
        reason.to_owned()
    } else {
        format!("{reason}（{code}）")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguishes_permission_timeout_and_window_registration() {
        use crate::Locale::{EnUs, ZhCn};
        assert!(failure_message(-2, -3801, ZhCn).contains("权限"));
        assert!(failure_message(-6, -3812, EnUs).contains("-3812"));
        assert!(failure_message(-4, 0, ZhCn).contains("预览窗口"));
        assert!(failure_message(-9, 0, ZhCn).contains("首帧"));
        assert!(failure_message(-9, 0, EnUs).contains("timed out"));
    }
    #[test]
    fn only_repeated_scroll_without_growth_can_pause() {
        let page = |start: u32| {
            RgbaImage::from_fn(80, 120, |x, y| {
                image::Rgba([x as u8, (y + start) as u8, 0, 255])
            })
        };
        let mut strip = Strip::new(page(0), 16384);
        assert_eq!(strip.append(page(40)), Update::Added);
        let now = Instant::now();
        let mut live = Live {
            locale: Default::default(),
            misses: 0,
            id: 1,
            i: 0,
            region: Region {
                x: 0,
                y: 0,
                width: 80,
                height: 120,
            },
            strip: Some(strip),
            command: None,
            drain_after: None,
            phase: Phase::Running,
            since: now,
            wheel: 0,
            last_motion: now,
            last_result: Update::Still,
        };
        let later = now + Duration::from_secs(2);
        assert!(!live.at_boundary(later));
        live.wheel = 6;
        assert!(!live.at_boundary(now));
        assert!(live.at_boundary(later));
        live.last_result = Update::Miss;
        assert!(!live.at_boundary(later));
        live.reset_motion(later);
        assert!(!live.at_boundary(later + Duration::from_secs(10)));
    }
}
