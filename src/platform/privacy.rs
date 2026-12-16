//! 锁屏、用户切换会使已经受理的会话永久失效；即使解锁也不能恢复旧帧。
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
struct State(AtomicU64);
static DESKTOP: State = State(AtomicU64::new(0));
const LOCK: u64 = 1;
const INACTIVE: u64 = 2;
const SLEEP: u64 = 4;
const GENERATION: u64 = 16;

impl State {
    fn set(&self, bit: u64, blocked: bool) {
        if blocked {
            let mut old = self.current();
            while let Err(actual) = self.0.compare_exchange_weak(
                old,
                old.wrapping_add(GENERATION) | bit,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                old = actual;
            }
        } else {
            self.0.fetch_and(!bit, Ordering::Release);
        }
    }
    fn current(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }
    fn allows(&self, stamp: u64) -> bool {
        stamp & (GENERATION - 1) == 0 && self.current() == stamp
    }
}

pub fn stamp() -> u64 {
    DESKTOP.current()
}
pub fn allows(stamp: u64) -> bool {
    DESKTOP.allows(stamp)
}

#[cfg(target_os = "macos")]
pub fn install() {
    use block2::RcBlock;
    use objc2_app_kit::{
        NSWorkspace, NSWorkspaceDidWakeNotification, NSWorkspaceSessionDidBecomeActiveNotification,
        NSWorkspaceSessionDidResignActiveNotification, NSWorkspaceWillSleepNotification,
    };
    use objc2_foundation::{
        NSDistributedNotificationCenter, NSNotification, NSNotificationCenter, NSString,
    };
    fn observe(center: &NSNotificationCenter, name: &NSString, flag: u64, value: bool) {
        let block =
            RcBlock::new(move |_: std::ptr::NonNull<NSNotification>| DESKTOP.set(flag, value));
        // SAFETY: 无对象过滤和指定队列，回调只访问全局原子状态。中心持有回调至进程退出。
        let _token = unsafe {
            center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block)
        };
    }
    let local = NSWorkspace::sharedWorkspace().notificationCenter();
    // SAFETY: 系统框架导出的常量只读且在进程生命周期内有效。
    unsafe {
        observe(&local, NSWorkspaceWillSleepNotification, SLEEP, true);
        observe(&local, NSWorkspaceDidWakeNotification, SLEEP, false);
        observe(
            &local,
            NSWorkspaceSessionDidResignActiveNotification,
            INACTIVE,
            true,
        );
        observe(
            &local,
            NSWorkspaceSessionDidBecomeActiveNotification,
            INACTIVE,
            false,
        );
    }
    let distributed = NSDistributedNotificationCenter::defaultCenter();
    observe(
        &distributed,
        &NSString::from_str("com.apple.screenIsLocked"),
        LOCK,
        true,
    );
    observe(
        &distributed,
        &NSString::from_str("com.apple.screenIsUnlocked"),
        LOCK,
        false,
    );
}

#[cfg(target_os = "linux")]
pub fn install() {
    use zbus::{
        blocking::{Connection, Proxy},
        zvariant::OwnedObjectPath,
    };
    // logind 可能没有当前 PID 的会话（如无 systemd 的虚拟桌面）。此时保留失焦保护。
    fn session(bus: &Connection) -> zbus::Result<Proxy<'_>> {
        let service = "org.freedesktop.login1";
        let manager = Proxy::new(
            bus,
            service,
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
        )?;
        let path: OwnedObjectPath = manager.call("GetSessionByPID", &(std::process::id(),))?;
        Proxy::new(bus, service, path, "org.freedesktop.login1.Session")
    }
    for (name, flag, expected) in [("LockedHint", LOCK, true), ("Active", INACTIVE, false)] {
        std::thread::spawn(move || {
            let Ok(bus) = Connection::system() else {
                return;
            };
            let Ok(proxy) = session(&bus) else {
                return;
            };
            let changes = proxy.receive_property_changed::<bool>(name);
            if let Ok(value) = proxy.get_property::<bool>(name) {
                DESKTOP.set(flag, value == expected);
            }
            for change in changes {
                if let Ok(value) = change.get() {
                    DESKTOP.set(flag, value == expected);
                }
            }
        });
    }
    std::thread::spawn(|| {
        let Ok(bus) = Connection::system() else {
            return;
        };
        let Ok(proxy) = Proxy::new(
            &bus,
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
        ) else {
            return;
        };
        let Ok(changes) = proxy.receive_signal("PrepareForSleep") else {
            return;
        };
        for change in changes {
            if let Ok(value) = change.body().deserialize::<bool>() {
                DESKTOP.set(SLEEP, value);
            }
        }
    });
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() {
        std::thread::spawn(|| {
            let Ok(bus) = Connection::session() else {
                return;
            };
            let Ok(proxy) = Proxy::new(
                &bus,
                "org.freedesktop.ScreenSaver",
                "/org/freedesktop/ScreenSaver",
                "org.freedesktop.ScreenSaver",
            ) else {
                return;
            };
            let Ok(changes) = proxy.receive_signal("ActiveChanged") else {
                return;
            };
            for change in changes {
                if let Ok(value) = change.body().deserialize::<bool>() {
                    DESKTOP.set(8, value);
                }
            }
        });
    }
}

#[cfg(windows)]
pub fn install(window: &winit::window::Window) -> crate::Result<()> {
    use windows_sys::Win32::{
        Foundation::*,
        System::RemoteDesktop::*,
        UI::{Shell::*, WindowsAndMessaging::*},
    };
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    unsafe extern "system" fn notify(
        hwnd: HWND,
        msg: u32,
        w: WPARAM,
        l: LPARAM,
        uid: usize,
        _: usize,
    ) -> LRESULT {
        match msg {
            WM_WTSSESSION_CHANGE => match w as u32 {
                WTS_SESSION_LOCK => DESKTOP.set(LOCK, true),
                WTS_SESSION_UNLOCK => DESKTOP.set(LOCK, false),
                WTS_REMOTE_DISCONNECT | WTS_CONSOLE_DISCONNECT | WTS_SESSION_LOGOFF => {
                    DESKTOP.set(INACTIVE, true)
                }
                WTS_REMOTE_CONNECT | WTS_CONSOLE_CONNECT | WTS_SESSION_LOGON => {
                    DESKTOP.set(INACTIVE, false)
                }
                _ => {}
            },
            WM_POWERBROADCAST => match w as u32 {
                PBT_APMSUSPEND => DESKTOP.set(SLEEP, true),
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => DESKTOP.set(SLEEP, false),
                _ => {}
            },
            // SAFETY: 当前窗口尚未销毁，按注册时的子类编号和回调解除订阅。
            WM_NCDESTROY => unsafe {
                WTSUnRegisterSessionNotification(hwnd);
                RemoveWindowSubclass(hwnd, Some(notify), uid);
            },
            _ => {}
        }
        // SAFETY: 原样转发由系统提供的窗口消息。
        unsafe { DefSubclassProc(hwnd, msg, w, l) }
    }
    let RawWindowHandle::Win32(raw) = window
        .window_handle()
        .map_err(|_| crate::Error::Unavailable)?
        .as_raw()
    else {
        return Err(crate::Error::Unavailable);
    };
    let hwnd = raw.hwnd.get() as HWND;
    // SAFETY: 仅在所属 UI 线程上为常驻空窗口安装回调，不传递任何 Rust 引用。
    unsafe {
        if SetWindowSubclass(hwnd, Some(notify), 1, 0) == 0
            || WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) == 0
        {
            return Err(crate::Error::Unavailable);
        }
    }
    Ok(())
}

#[test]
fn unlock_never_revives_old_request() {
    let state = State::default();
    let first = state.current();
    assert!(state.allows(first));
    state.set(LOCK, true);
    let during = state.current();
    assert!(!state.allows(during));
    state.set(INACTIVE, true);
    state.set(LOCK, false);
    assert!(!state.allows(state.current()));
    state.set(INACTIVE, false);
    assert!(state.allows(state.current()));
    assert!(!state.allows(first));
    assert!(!state.allows(during));
}
