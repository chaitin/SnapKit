use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, RECT},
    Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
    UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetClassNameW, GetWindowLongPtrW, GetWindowRect, IsIconic,
        IsWindowVisible, WS_EX_TRANSPARENT,
    },
};

fn handle(window: &winit::window::Window) -> crate::Result<HWND> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match window.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => Ok(h.hwnd.get() as HWND),
        _ => Err(crate::Error::Capture),
    }
}

// 批量显示不改变 winit 的 VISIBLE 缓存。不能再逐窗 set_visible(true)，它还会
// 调用 ShowWindow 和 SWP_FRAMECHANGED。因此这组窗口的隐藏、焦点交接也交给 Win32。
pub(crate) fn hide_overlay(window: &winit::window::Window) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
    if let Ok(hwnd) = handle(window) {
        // SAFETY: 仅操作当前线程持有的会话窗口，不缓存 HWND。
        unsafe { ShowWindow(hwnd, SW_HIDE) };
    }
}

pub(crate) fn focus_overlay(window: &winit::window::Window) {
    use windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
    if let Ok(hwnd) = handle(window) {
        // SAFETY: 只请求激活当前会话的可见窗口。前台权限由系统决定。
        unsafe { SetForegroundWindow(hwnd) };
    }
}

pub(crate) fn show_overlays(windows: &[&winit::window::Window]) -> crate::Result<()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BeginDeferWindowPos, DeferWindowPos, EndDeferWindowPos, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    };
    // 不改变已经按各显示器物理像素对齐的大小、位置和置顶顺序，也不逐屏激活。
    let flags = SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER;
    let handles = windows
        .iter()
        .map(|w| handle(w))
        .collect::<crate::Result<Vec<_>>>()?;
    // SAFETY: 同一 UI 线程创建的顶层遮罩，整个批次内均由调用方持有。
    let mut batch = unsafe { BeginDeferWindowPos(handles.len() as i32) };
    if batch.is_null() {
        return Err(crate::Error::Capture);
    }
    for hwnd in handles {
        batch = unsafe { DeferWindowPos(batch, hwnd, std::ptr::null_mut(), 0, 0, 0, 0, flags) };
        if batch.is_null() {
            // DeferWindowPos 失败会释放批次，不能再调用 EndDeferWindowPos。
            return Err(crate::Error::Capture);
        }
    }
    if unsafe { EndDeferWindowPos(batch) } == 0 {
        return Err(crate::Error::Capture);
    }
    Ok(())
}

type Bounds = (i32, i32, u32, u32);

struct Windows<'a> {
    overlays: &'a [u32],
    rects: Vec<Bounds>,
}

pub(super) fn bounds(overlays: &[u32]) -> Vec<Bounds> {
    let mut windows = Windows {
        overlays,
        rects: Vec::new(),
    };
    // EnumWindows 按前后顺序同步回调，引用不会离开本次调用。
    unsafe { EnumWindows(Some(collect), (&mut windows as *mut Windows<'_>) as LPARAM) };
    windows.rects
}

unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> i32 {
    // SAFETY: data 指向 bounds 中的局部对象，输出缓冲区大小与属性类型匹配。
    unsafe {
        let windows = &mut *(data as *mut Windows<'_>);
        if !super::is_candidate(Some(hwnd as u32), windows.overlays)
            || IsWindowVisible(hwnd) == 0
            || IsIconic(hwnd) != 0
            || GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT != 0
        {
            return 1;
        }
        let mut class = [0u16; 128];
        let n = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
        if matches!(
            String::from_utf16_lossy(&class[..n as usize]).as_str(),
            "Progman" | "WorkerW" | "SysShadow" | "tooltips_class32"
        ) {
            return 1;
        }
        let mut cloaked = 0u32;
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return 1;
        }
        let mut rect = RECT::default();
        // DWM 边界不含不可见的调整大小边框；没有合成边界时使用系统窗口矩形。
        let hr = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&mut rect as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        );
        if (hr < 0 || rect.right <= rect.left || rect.bottom <= rect.top)
            && GetWindowRect(hwnd, &mut rect) == 0
        {
            return 1;
        }
        if rect.right > rect.left && rect.bottom > rect.top {
            windows.rects.push((
                rect.left,
                rect.top,
                rect.right.abs_diff(rect.left),
                rect.bottom.abs_diff(rect.top),
            ));
        }
        i32::from(windows.rects.len() < 128)
    }
}
