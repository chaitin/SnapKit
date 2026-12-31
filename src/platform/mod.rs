pub mod privacy;
use std::thread;

use image::RgbaImage;
#[cfg(any(not(target_os = "macos"), feature = "standalone"))]
use winit::{event_loop::ActiveEventLoop, monitor::MonitorHandle};
use xcap::Monitor;

use crate::{Error, Result, Trace};

#[cfg(windows)]
pub(crate) mod dxgi;
#[cfg(target_os = "linux")]
pub(crate) mod portal;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::{focus_overlay, hide_overlay, show_overlays};

pub const MAX_PIXELS: u64 = 32_000_000;
pub const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_EDGE: u32 = 16384;

pub fn check_size((w, h): (u32, u32)) -> Result<()> {
    if w == 0 || h == 0 || w.max(h) > MAX_EDGE || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(Error::Capture);
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Display {
    // macOS 用 CG 的点坐标，Windows 和 X11 用桌面物理像素。
    pub origin: (i32, i32),
    pub size: (u32, u32),
    pub scale: f64,
    pub(crate) key: Key,
}

#[cfg(target_os = "linux")]
type Key = String;
#[cfg(not(target_os = "linux"))]
type Key = u32;

#[cfg(any(not(target_os = "macos"), feature = "standalone"))]
fn window_key(handle: &MonitorHandle) -> Result<Key> {
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::MonitorHandleExtMacOS;
        Ok(handle.native_id())
    }
    #[cfg(target_os = "windows")]
    {
        use winit::platform::windows::MonitorHandleExtWindows;
        Ok(handle.hmonitor() as u32)
    }
    #[cfg(target_os = "linux")]
    {
        // winit 的 RandR ID 是 CRTC，XCap 的是 Output；不能直接互比。
        handle
            .name()
            .filter(|name| !name.is_empty())
            .ok_or(Error::Capture)
    }
}

fn capture_key(monitor: &Monitor) -> Result<Key> {
    #[cfg(target_os = "linux")]
    let key = monitor.name();
    #[cfg(not(target_os = "linux"))]
    let key = monitor.id();
    key.map_err(|_| Error::Capture)
}

impl Display {
    #[cfg(any(not(target_os = "macos"), feature = "standalone"))]
    fn read(handle: MonitorHandle) -> Result<Self> {
        let size = handle.size().into();
        check_size(size)?;
        let scale = handle.scale_factor();
        if !scale.is_finite() || scale <= 0.0 {
            return Err(Error::Capture);
        }
        let origin = handle.position();
        #[cfg(target_os = "macos")]
        let origin = origin.to_logical::<i32>(scale);
        Ok(Self {
            origin: origin.into(),
            size,
            scale,
            key: window_key(&handle)?,
        })
    }

    pub fn local(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let ratio = if cfg!(target_os = "macos") {
            self.scale
        } else {
            1.0
        };
        (
            (x - f64::from(self.origin.0)) * ratio,
            (y - f64::from(self.origin.1)) * ratio,
        )
    }

    pub(crate) fn contains(&self, cursor: (f64, f64)) -> bool {
        let (x, y) = self.local(cursor);
        x >= 0.0 && x < f64::from(self.size.0) && y >= 0.0 && y < f64::from(self.size.1)
    }
}

#[cfg(target_os = "macos")]
pub fn cursor() -> Option<(f64, f64)> {
    use core_graphics::{
        event::CGEvent,
        event_source::{CGEventSource, CGEventSourceStateID},
    };
    let source = CGEventSource::new(CGEventSourceStateID::CombinedSessionState).ok()?;
    let p = CGEvent::new(source).ok()?.location();
    Some((p.x, p.y))
}

#[cfg(target_os = "windows")]
pub fn cursor() -> Option<(f64, f64)> {
    use windows_sys::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};
    let mut p = POINT { x: 0, y: 0 };
    // SAFETY: GetCursorPos 只在调用期间写入这个有效的 POINT。
    (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x.into(), p.y.into()))
}

#[cfg(target_os = "linux")]
pub fn cursor() -> Option<(f64, f64)> {
    use x11rb::{connection::Connection, protocol::xproto::ConnectionExt};
    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    let p = conn.query_pointer(root).ok()?.reply().ok()?;
    Some((p.root_x.into(), p.root_y.into()))
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    pub(crate) fn sk_window_number(window_or_view: *mut std::ffi::c_void) -> u32;
}

#[cfg(any(not(target_os = "macos"), feature = "standalone"))]
pub fn overlay_id(window: &winit::window::Window) -> Option<u32> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match window.window_handle().ok()?.as_raw() {
        #[cfg(target_os = "macos")]
        // SAFETY: 在窗口所属的主线程读取仍由 winit 持有的 NSView。
        RawWindowHandle::AppKit(h) => Some(unsafe { sk_window_number(h.ns_view.as_ptr()) }),
        #[cfg(windows)]
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as u32),
        #[cfg(target_os = "linux")]
        RawWindowHandle::Xlib(h) => u32::try_from(h.window).ok(),
        #[cfg(target_os = "linux")]
        RawWindowHandle::Xcb(h) => Some(h.window.get()),
        _ => None,
    }
}

fn is_candidate(id: Option<u32>, overlay_ids: &[u32]) -> bool {
    id.is_some_and(|id| id != 0 && !overlay_ids.contains(&id))
}

pub fn candidates(displays: &[Display], overlay_ids: &[u32]) -> Vec<Vec<crate::editor::Region>> {
    use crate::editor::Region;
    let mut result = vec![vec![]; displays.len()];
    // 遮罩无法可靠识别时仅保留自由框选，避免把全屏遮罩当作目标。
    if overlay_ids.len() != displays.len() || overlay_ids.contains(&0) {
        return result;
    }
    // 按可见层级排列，只使用矩形，不收集标题，也不读取窗口画面。
    #[cfg(windows)]
    let bounds = windows::bounds(overlay_ids);
    #[cfg(not(windows))]
    let Ok(windows) = xcap::Window::all() else {
        return result;
    };
    // 库模式中宿主与遮罩同进程，必须只排除本次会话的窗口 ID。
    #[cfg(not(windows))]
    let bounds = windows
        .into_iter()
        .filter(|w| is_candidate(w.id().ok(), overlay_ids))
        .take(128)
        .filter(|w| !w.is_minimized().unwrap_or(true))
        .filter_map(|w| Some((w.x().ok()?, w.y().ok()?, w.width().ok()?, w.height().ok()?)));
    for (x, y, width, height) in bounds {
        if width < 32 || height < 24 {
            continue;
        }
        for (d, items) in displays.iter().zip(&mut result) {
            let a = d.local((x.into(), y.into()));
            let b = d.local((x as f64 + width as f64, y as f64 + height as f64));
            if let Some(r) = Region::between(a, b, d.size) {
                items.push(r);
            }
        }
    }
    result
}

#[cfg(any(not(target_os = "macos"), feature = "standalone"))]
pub fn is_portal(event_loop: &ActiveEventLoop) -> bool {
    #[cfg(target_os = "linux")]
    {
        use winit::platform::wayland::ActiveEventLoopExtWayland;
        // 有 XWayland 的 DISPLAY 也不能退回 X11 抓屏。
        event_loop.is_wayland()
            || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
            || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = event_loop;
        false
    }
}

pub fn authorize() -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        use core_graphics::access::ScreenCaptureAccess;
        if !ScreenCaptureAccess.preflight() && !ScreenCaptureAccess.request() {
            return Err(Error::Permission);
        }
    }
    Ok(())
}

#[cfg(any(not(target_os = "macos"), feature = "standalone"))]
pub fn layout(event_loop: &ActiveEventLoop) -> Result<Vec<Display>> {
    let displays = event_loop
        .available_monitors()
        .map(Display::read)
        .collect::<Result<Vec<_>>>()?;
    validate_layout(displays)
}

pub(crate) fn validate_layout(displays: Vec<Display>) -> Result<Vec<Display>> {
    if displays.is_empty() {
        return Err(Error::Unavailable);
    }
    if displays
        .iter()
        .enumerate()
        .any(|(i, d)| displays[..i].iter().any(|other| other.key == d.key))
        || displays
            .iter()
            .map(|d| u64::from(d.size.0) * u64::from(d.size.1))
            .sum::<u64>()
            > 2 * MAX_PIXELS
    {
        return Err(Error::Capture);
    }
    Ok(displays)
}

pub fn prioritize(displays: &mut [Display]) {
    if let Some(p) = cursor()
        && let Some(i) = displays.iter().position(|d| d.contains(p))
    {
        displays.swap(0, i);
    }
}

fn pair<T>(
    items: impl IntoIterator<Item = T>,
    key: &Key,
    identify: impl Fn(&T) -> Result<Key>,
) -> Result<T> {
    let mut found = None;
    for item in items {
        if identify(&item)? == *key && found.replace(item).is_some() {
            return Err(Error::Capture);
        }
    }
    found.ok_or(Error::Capture)
}

fn capture_one(display: &Display, index: usize, trace: &Trace) -> Result<RgbaImage> {
    #[cfg(target_os = "macos")]
    trace.screen("screen_worker_begin", index);
    // HMONITOR 不跨线程传递；每个工作线程根据已冻结的标识解析自己的句柄。
    let monitors = Monitor::all().map_err(|_| Error::Unavailable)?;
    let monitor = pair(monitors, &display.key, capture_key)?;
    #[cfg(not(target_os = "linux"))]
    if (
        monitor.x().map_err(|_| Error::Capture)?,
        monitor.y().map_err(|_| Error::Capture)?,
    ) != display.origin
    {
        return Err(Error::Capture);
    }
    let rotation = monitor.rotation().map_err(|_| Error::Capture)?;
    trace.screen("capture_start", index);
    let frame = monitor.capture_image().map_err(|_| Error::Capture)?;
    trace.screen("capture_end", index);
    if frame.dimensions() != display.size
        || monitor.rotation().map_err(|_| Error::Capture)? != rotation
    {
        return Err(Error::Capture);
    }
    Ok(frame)
}

pub fn capture(displays: &[Display], trace: &Trace) -> Result<Vec<RgbaImage>> {
    // Portal 由会话层独立调度，不枚举 X11 屏幕或光标。
    if displays.is_empty() {
        return Err(Error::Unavailable);
    }
    let mut frames = Vec::with_capacity(displays.len());
    for batch in displays.chunks(4) {
        let offset = frames.len();
        thread::scope(|scope| -> Result<()> {
            let mut jobs = Vec::new();
            for (i, display) in batch.iter().enumerate().skip(1) {
                jobs.push(scope.spawn(move || capture_one(display, offset + i, trace)));
            }
            frames.push(capture_one(&batch[0], offset, trace)?);
            for job in jobs {
                frames.push(job.join().map_err(|_| Error::Capture)??);
            }
            Ok(())
        })?;
    }
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    fn key(n: u32) -> Key {
        format!("DP-{n}")
    }
    #[cfg(not(target_os = "linux"))]
    fn key(n: u32) -> Key {
        n
    }

    #[test]
    fn snapping_keeps_host_and_child_but_excludes_all_overlay_windows() {
        let overlays = [501, 502];
        // 按前后顺序排列的 (窗口 ID, 进程 ID)。前四个窗口同属一个 Electron 实例。
        let windows = [(502, 42), (501, 42), (88, 42), (77, 42), (99, 51)];
        let targets: Vec<_> = windows
            .into_iter()
            .filter(|(id, _)| is_candidate(Some(*id), &overlays))
            .collect();
        assert_eq!(targets, [(88, 42), (77, 42), (99, 51)]);
        assert!(!is_candidate(None, &overlays));
        assert!(!is_candidate(Some(0), &overlays));
    }

    #[test]
    fn pairing_never_falls_back_to_order() {
        let find = |keys| pair(keys, &key(1), |n| Ok(key(*n)));
        assert_eq!(find([2, 1]).unwrap(), 1);
        assert!(find([2, 3]).is_err());
        assert!(find([1, 1]).is_err());
    }

    #[test]
    fn invalid_frame_sizes_fail_closed() {
        assert!(check_size((0, 500)).is_err());
        assert!(check_size((u32::MAX, u32::MAX)).is_err());
        assert!(check_size((MAX_EDGE + 1, 1)).is_err());
        assert!(check_size((8000, 4000)).is_ok());
        assert!(check_size((8001, 4000)).is_err());
    }

    #[test]
    #[cfg(windows)]
    #[ignore = "仅在隔离 Windows 桌面运行，会创建两个重叠的测试窗口"]
    fn front_window_snaps_before_background_window() {
        use crate::editor::{Selection, View};
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WS_POPUP, WS_VISIBLE,
        };
        let create = |x, y, w, h| unsafe {
            CreateWindowExW(
                0,
                windows_sys::w!("STATIC"),
                null(),
                WS_POPUP | WS_VISIBLE,
                x,
                y,
                w,
                h,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        let back = create(80, 60, 670, 480);
        let front = create(200, 150, 350, 240);
        assert!(!front.is_null() && !back.is_null());
        let size = (1024, 768);
        let display = Display {
            key: key(1),
            origin: (0, 0),
            size,
            scale: 1.75,
        };
        let regions = candidates(std::slice::from_ref(&display), &[u32::MAX]);
        let excluded = candidates(&[display], &[front as u32]);
        // 两个窗口均属于当前测试线程，枚举结束后即可释放。
        unsafe {
            DestroyWindow(front);
            DestroyWindow(back);
        }
        let point = (350., 275.);
        let hit =
            |items: &[crate::editor::Region]| items.iter().copied().find(|r| r.contains(point));
        let mut selection = Selection::default();
        selection.hover = hit(&regions[0]);
        assert!(selection.press(View::new(size, size, false), point, 1.75));
        selection.release();
        let selected = selection.confirmed().unwrap();
        assert_eq!(
            (selected.x, selected.y, selected.width, selected.height),
            (200, 150, 350, 240)
        );
        assert_eq!(hit(&excluded[0]).unwrap().width, 670);
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn cursor_uses_physical_edges_across_mixed_dpi_displays() {
        let left = Display {
            key: key(1),
            origin: (-3840, -240),
            size: (3840, 2160),
            scale: 1.75,
        };
        let right = Display {
            key: key(2),
            origin: (0, 0),
            size: (3840, 2160),
            scale: 1.5,
        };
        assert!(left.contains((-1., 20.)) && !right.contains((-1., 20.)));
        assert!(!left.contains((0., 20.)) && right.contains((0., 20.)));
        assert_eq!(left.local((-1., 20.)), (3839., 260.));
        assert!(!left.contains((-1., 1920.)));
    }

    #[test]
    fn negative_origin_is_local_to_one_screen() {
        let screen = Display {
            key: key(1),
            origin: (-1440, 0),
            size: (1440, 900),
            scale: 1.0,
        };
        assert!(screen.contains((-1440.0, 0.0)));
        assert!(!screen.contains((0.0, 0.0)));
        assert_eq!(screen.local((-1340.0, 20.0)), (100.0, 20.0));
    }
}
