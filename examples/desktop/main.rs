#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {
    eprintln!("此示例用于 Windows；其他平台请运行 cargo run --example library");
}

#[cfg(windows)]
fn main() {
    use snapkit::{Error, Locale, Output, SnapKit, UiOptions};
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};

    let kit = SnapKit::new();
    let ui = UiOptions {
        tooltips: true,
        locale: Locale::ZhCn,
    };
    let result = kit
        .start_with_options(Output::Clipboard, &[], ui)
        .and_then(|pending| pending.wait());
    let error = match result {
        Ok(_) | Err(Error::Cancelled) => return,
        Err(e) => e,
    };
    let hint = match error {
        Error::Unavailable => "无法启动截图界面。请在已解锁的本地桌面重试，并检查显卡驱动。",
        Error::Permission => "系统未允许截图，请检查屏幕捕获权限。",
        Error::Output => "无法写入剪贴板，请检查是否有其他程序正在使用剪贴板。",
        Error::Capture => "无法获取屏幕画面，请检查显示器连接和分辨率后重试。",
        _ => "截图未完成，请重新打开程序。",
    };
    let text: Vec<u16> = format!("{hint}\n\n错误代码：{error}\0")
        .encode_utf16()
        .collect();
    let title: Vec<u16> = "SnapKit 截图测试版\0".encode_utf16().collect();
    // 两个缓冲区以空字符结尾，直到系统对话框关闭后才释放。
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
    std::process::exit(error as i32);
}
