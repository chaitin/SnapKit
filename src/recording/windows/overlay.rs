//! 控制条以实际窗口尺寸和最近显示器工作区为准，支持负原点、任务栏和混合 DPI。
use super::*;
use windows_sys::Win32::Foundation::RECT;

pub(super) fn work_area(rect: &RECT) -> Result<RECT> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: 输入是本线程的屏幕坐标，info 在整个调用期间可写。
    if unsafe { GetMonitorInfoW(MonitorFromRect(rect, MONITOR_DEFAULTTONEAREST), &mut info) } == 0 {
        return Err(Error::Capture);
    }
    Ok(info.rcWork)
}

fn constrain(rect: &mut RECT) -> bool {
    let Ok(area) = work_area(rect) else {
        return false;
    };
    let size = (rect.right - rect.left, rect.bottom - rect.top);
    let Some((x, y)) = crate::recording::clamp_bar(
        (rect.left, rect.top),
        size,
        (area.left, area.top, area.right, area.bottom),
    ) else {
        return false;
    };
    *rect = RECT {
        left: x,
        top: y,
        right: x + size.0,
        bottom: y + size.1,
    };
    true
}

/// 先按目标屏的工作区限制缩放，再一次性归位和调整大小。极窄的副屏则退回起始屏。
pub(super) fn fit_window(hwnd: HWND, home: &RECT, view: &mut strip::Strip) -> Result<()> {
    let mut rect = RECT::default();
    // SAFETY: hwnd 是当前线程创建并持有的控制条。调整时不激活窗口、不改变层级。
    unsafe {
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return Err(Error::Capture);
        }
        let mut area = work_area(&rect)?;
        let mut origin = (rect.left, rect.top);
        if !view.fit_dpi(area.right - area.left, area.bottom - area.top) {
            area = work_area(home)?;
            origin = (home.left, home.top);
            if !view.fit_dpi(area.right - area.left, area.bottom - area.top) {
                return Err(Error::Unavailable);
            }
        }
        let (w, h) = view.size();
        let (x, y) = crate::recording::clamp_bar(
            origin,
            (w, h),
            (area.left, area.top, area.right, area.bottom),
        )
        .ok_or(Error::Unavailable)?;
        if (x, y, w, h)
            != (
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
            )
            && SetWindowPos(hwnd, null_mut(), x, y, w, h, SWP_NOACTIVATE | SWP_NOZORDER) == 0
        {
            return Err(Error::Capture);
        }
    }
    Ok(())
}

pub(super) unsafe fn moving(l: LPARAM) -> LRESULT {
    // SAFETY: 仅在 WM_MOVING 期间访问系统提供的 RECT。
    if l != 0 && constrain(unsafe { &mut *(l as *mut RECT) }) {
        1
    } else {
        0
    }
}

/// 单个中空、鼠标穿透的提示窗。必须先设置排除属性，再显示；创建失败不启动采集。
pub(super) struct Border(HWND);
impl Drop for Border {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}
unsafe extern "system" fn paint(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_PAINT => unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let brush = CreateSolidBrush(0x005040ef);
            if !brush.is_null() {
                FillRect(dc, &ps.rcPaint, brush);
                DeleteObject(brush);
            }
            EndPaint(hwnd, &ps);
            0
        },
        _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
}
impl Border {
    pub fn new(display: &Display, r: Region) -> Result<Option<Self>> {
        if (r.width, r.height) == display.size {
            return Ok(None);
        }
        let (w, h) = (r.width as i32, r.height as i32);
        let (x, y) = (display.origin.0 + r.x as i32, display.origin.1 + r.y as i32);
        // SAFETY: 只在当前录制线程操作该 HWND。SetWindowRgn 成功后系统接管外部区域。
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TRANSPARENT
                    | WS_EX_LAYERED,
                wide("STATIC").as_ptr(),
                null(),
                WS_POPUP,
                x,
                y,
                w,
                h,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            if hwnd.is_null() {
                return Err(Error::Unavailable);
            }
            let border = Self(hwnd);
            if SetWindowLongPtrW(hwnd, GWLP_WNDPROC, paint as *const () as isize) == 0
                || SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA) == 0
                || SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0
            {
                return Err(Error::Unavailable);
            }
            let outer = CreateRectRgn(0, 0, w, h);
            let inner = CreateRectRgn(2, 2, w - 2, h - 2);
            let ok = !outer.is_null()
                && !inner.is_null()
                && CombineRgn(outer, outer, inner, RGN_DIFF) != 0
                && SetWindowRgn(hwnd, outer, 1) != 0;
            if !inner.is_null() {
                DeleteObject(inner);
            }
            if !ok {
                if !outer.is_null() {
                    DeleteObject(outer);
                }
                return Err(Error::Unavailable);
            }
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            border.verify()?;
            Ok(Some(border))
        }
    }
    pub fn verify(&self) -> Result<()> {
        let mut affinity = 0;
        if unsafe {
            IsWindowVisible(self.0) == 0 || GetWindowDisplayAffinity(self.0, &mut affinity) == 0
        } || affinity != WDA_EXCLUDEFROMCAPTURE
        {
            return Err(Error::Capture);
        }
        Ok(())
    }
}
