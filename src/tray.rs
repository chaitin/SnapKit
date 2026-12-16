use std::{
    process::{Command, Stdio},
    thread,
};

// 独立入口同样经客户端竞争服务。这样托盘不能跳过 BUSY，也不会接管其他产品的会话。
fn capture() {
    thread::spawn(|| {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let mut child = Command::new(exe.with_file_name(if cfg!(windows) {
            "snapkit.exe"
        } else {
            "snapkit"
        }));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            child.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        }
        let _ = child
            .args(["capture", "--clipboard"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
}

#[cfg(not(target_os = "linux"))]
pub type Tray = tray_icon::TrayIcon;

#[cfg(not(target_os = "linux"))]
pub fn install(quit: impl Fn() + Send + Sync + 'static) -> Option<Tray> {
    use tray_icon::{
        Icon, TrayIconBuilder,
        menu::{Menu, MenuEvent, MenuItem},
    };
    let menu = Menu::new();
    menu.append(&MenuItem::with_id("copy", "截图并复制", true, None))
        .ok()?;
    menu.append(&MenuItem::with_id("quit", "退出 SnapKit", true, None))
        .ok()?;
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| match event.id.0.as_str() {
        "copy" => capture(),
        "quit" => quit(),
        _ => {}
    }));
    let mut pixels = vec![0u8; 32 * 32 * 4];
    for y in 0..32i32 {
        for x in 0..32i32 {
            let (a, b) = ((2 * x - 31).abs(), (2 * y - 31).abs());
            if (a.max(b) <= 27 && a.max(b) >= 21 && a.min(b) >= 9)
                || (50..=160).contains(&(a * a + b * b))
            {
                let i = (y * 32 + x) as usize * 4;
                pixels[i..i + 4].copy_from_slice(&[35, 161, 236, 255]);
            }
        }
    }
    TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("SnapKit")
        .with_icon(Icon::from_rgba(pixels, 32, 32).ok()?)
        .with_icon_as_template(cfg!(target_os = "macos"))
        .build()
        .ok()
}

#[cfg(target_os = "linux")]
pub struct Applet(Box<dyn Fn() + Send + Sync>);
#[cfg(target_os = "linux")]
pub type Tray = ksni::blocking::Handle<Applet>;
#[cfg(target_os = "linux")]
impl ksni::Tray for Applet {
    fn id(&self) -> String {
        "snapkit".into()
    }
    fn title(&self) -> String {
        "SnapKit".into()
    }
    fn icon_name(&self) -> String {
        "applets-screenshooter".into()
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        capture();
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::StandardItem;
        vec![
            StandardItem {
                label: "截图并复制".into(),
                activate: Box::new(|_| capture()),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "退出 SnapKit".into(),
                activate: Box::new(|s: &mut Self| (s.0)()),
                ..Default::default()
            }
            .into(),
        ]
    }
}
#[cfg(target_os = "linux")]
pub fn install(quit: impl Fn() + Send + Sync + 'static) -> Option<Tray> {
    use ksni::blocking::TrayMethods;
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        return None;
    }
    Applet(Box::new(quit)).spawn().ok()
}
