#![cfg(windows)]

use snapkit::{Error, Output, SnapKit};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    UI::WindowsAndMessaging::{
        FindWindowExW, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible, SendMessageW,
        WM_DPICHANGED,
    },
};

fn overlay() -> HWND {
    let title: Vec<u16> = "SnapKit · 返回当前应用\0".encode_utf16().collect();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let mut hwnd = std::ptr::null_mut();
        // 只操作本测试进程的可见截图窗口。
        unsafe {
            loop {
                hwnd = FindWindowExW(std::ptr::null_mut(), hwnd, std::ptr::null(), title.as_ptr());
                if hwnd.is_null() {
                    break;
                }
                let mut pid = 0;
                GetWindowThreadProcessId(hwnd, &mut pid);
                if pid == std::process::id() && IsWindowVisible(hwnd) != 0 {
                    return hwnd;
                }
            }
        }
        assert!(Instant::now() < deadline, "未出现截图窗口");
        std::thread::park_timeout(Duration::from_millis(20));
    }
}

fn bounds(hwnd: HWND) -> RECT {
    let mut rect = RECT::default();
    // 调用期间 rect 是有效的可写缓冲区。
    assert_ne!(unsafe { GetWindowRect(hwnd, &mut rect) }, 0);
    rect
}

#[test]
#[ignore = "仅在隔离的 Windows 图形桌面执行，会显示一次截图遮罩"]
fn dpi_notifications_keep_overlay_in_physical_pixels() {
    let kit = SnapKit::new();
    let pending = kit.start(Output::Png).unwrap();
    let hwnd = overlay();
    let rect = bounds(hwnd);
    // 物理布局没有变化，仅模拟窗口切换 DPI，覆盖正反方向和非整数比例。
    for dpi in [144usize, 168, 144, 96, 120, 192, 132, 96] {
        let mut suggested = rect;
        suggested.right += 100;
        suggested.bottom += 50;
        // 同一进程同步发送，建议矩形在窗口过程返回前保持有效。
        unsafe {
            SendMessageW(
                hwnd,
                WM_DPICHANGED,
                dpi | (dpi << 16),
                (&mut suggested as *mut RECT) as isize,
            );
        }
        let now = bounds(hwnd);
        assert_eq!(
            (now.left, now.top, now.right, now.bottom),
            (rect.left, rect.top, rect.right, rect.bottom),
            "DPI = {dpi}"
        );
    }
    assert!(kit.cancel());
    assert!(matches!(pending.wait(), Err(Error::Cancelled)));
}
