use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, RECT},
    Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
    UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetClassNameW, GetWindowLongPtrW, GetWindowRect, IsIconic,
        IsWindowVisible, WS_EX_TRANSPARENT,
    },
};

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
