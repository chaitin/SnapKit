//! 直接嵌入宿主的交互截图。默认不启动外部程序，不监听 IPC，也不安装托盘。
//! 只有用户确认的像素才会交给调用者。
mod editor;
mod embedded;
#[cfg(feature = "standalone")]
mod ipc;
mod output;
mod platform;
mod recording;
mod render;
#[cfg(any(not(target_os = "macos"), feature = "standalone"))]
mod session;
#[cfg(feature = "standalone")]
mod tray;

pub use embedded::{Capture, HostAction, Output, PendingCapture, SnapKit};
pub use recording::{
    Recording, RecordingControl, RecordingMode, RecordingOptions, RecordingResult, StopReason,
};

/// 平台支持的本地工具默认可用，宿主可以按请求关闭。不影响指定路径文件输出。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalFeatures {
    pub scroll: bool,
    pub pin: bool,
    pub save_as: bool,
}

impl Default for LocalFeatures {
    fn default() -> Self {
        Self {
            scroll: true,
            pin: true,
            save_as: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Locale {
    #[default]
    ZhCn,
    EnUs,
}

/// 每次截图的提示设置。默认不显示文字提示。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UiOptions {
    pub tooltips: bool,
    pub locale: Locale,
}

use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "standalone",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "lowercase")
)]
pub enum Target {
    Clipboard,
    #[cfg(feature = "standalone")]
    Stdout,
    #[cfg_attr(feature = "standalone", serde(skip))]
    Png,
    File,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Error {
    Cancelled = 1,
    Argument = 2,
    Busy = 3,
    Permission = 4,
    Unavailable = 5,
    Capture = 6,
    Output = 7,
    Connection = 8,
    Incompatible = 9,
}

impl Error {
    pub fn name(self) -> &'static str {
        match self {
            Self::Cancelled => "CANCELLED",
            Self::Argument => "INVALID_ARGUMENT",
            Self::Busy => "BUSY",
            Self::Permission => "PERMISSION_DENIED",
            Self::Unavailable => "UNAVAILABLE",
            Self::Capture => "CAPTURE_FAILED",
            Self::Output => "OUTPUT_FAILED",
            Self::Connection => "CONNECTION_FAILED",
            Self::Incompatible => "INCOMPATIBLE",
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}
impl std::error::Error for Error {}

#[derive(Clone, Debug)]
#[cfg_attr(feature = "standalone", derive(serde::Serialize, serde::Deserialize))]
pub struct Stamp {
    pub stage: String,
    pub screen: Option<usize>,
    pub us: u64,
}

#[derive(Clone)]
struct Trace {
    start: Instant,
    enabled: bool,
    events: Arc<Mutex<Vec<Stamp>>>,
    #[cfg(any(windows, target_os = "macos"))]
    request: Option<u64>,
}

impl Trace {
    fn new(enabled: bool) -> Self {
        Self {
            start: Instant::now(),
            enabled,
            events: Arc::default(),
            #[cfg(any(windows, target_os = "macos"))]
            request: None,
        }
    }
    #[cfg(any(windows, target_os = "macos"))]
    fn embedded(&mut self, serial: u64, native: Option<Instant>, rust: Instant) {
        self.enable_embedded(
            serial,
            native,
            rust,
            std::env::var_os("SNAPKIT_TRACE").as_deref() == Some(std::ffi::OsStr::new("1")),
        );
    }
    #[cfg(any(windows, target_os = "macos"))]
    fn enable_embedded(
        &mut self,
        serial: u64,
        native: Option<Instant>,
        rust: Instant,
        enabled: bool,
    ) {
        if !enabled {
            return;
        }
        self.enabled = true;
        self.request = Some(serial);
        self.start = native.unwrap_or(rust);
        if native.is_some() {
            self.record_at("napi_received", None, self.start);
        }
        self.record_at("rust_received", None, rust);
    }
    fn mark(&self, stage: &str) {
        self.record(stage, None);
    }
    fn screen(&self, stage: &str, index: usize) {
        self.record(stage, Some(index));
    }
    fn record(&self, stage: &str, screen: Option<usize>) {
        if !self.enabled {
            return;
        }
        self.record_at(stage, screen, Instant::now());
    }
    fn record_at(&self, stage: &str, screen: Option<usize>, at: Instant) {
        let us = at.saturating_duration_since(self.start).as_micros() as u64;
        let stamp = Stamp {
            stage: stage.into(),
            screen,
            us,
        };
        let mut events = self.events.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(any(windows, target_os = "macos"))]
        let timing = self.request.map(|request| {
            // 多屏并行时按各自的前一个阶段计时，累计时间均以本次入口为零点。
            let previous = events
                .iter()
                .rev()
                .find(|e| e.screen == screen)
                .or_else(|| events.last())
                .map_or(0, |e| e.us);
            (request, us.saturating_sub(previous))
        });
        events.push(stamp);
        // 宿主的 stderr 可能是慢管道，不能在持有所有屏幕共享的事件锁时写入。
        drop(events);
        #[cfg(target_os = "macos")]
        if let Some((request, delta)) = timing {
            use std::io::Write;
            let index = screen.map_or(-1, |i| i as i64);
            let _ = writeln!(
                std::io::stderr().lock(),
                "[SnapKit:trace] request={request} screen={index} stage={stage} delta_us={delta} total_us={us}"
            );
        }
        #[cfg(windows)]
        if let Some((request, delta)) = timing {
            // utilityProcess 的 stderr 可能无人消费。诊断允许丢行，不允许阻塞窗口线程。
            use std::sync::{OnceLock, mpsc};
            static LOG: OnceLock<Option<mpsc::SyncSender<String>>> = OnceLock::new();
            let log = LOG.get_or_init(|| {
                let (tx, rx) = mpsc::sync_channel::<String>(128);
                std::thread::Builder::new()
                    .name("snapkit-trace".into())
                    .spawn(move || {
                        use std::io::Write;
                        for line in rx {
                            let _ = writeln!(std::io::stderr().lock(), "{line}");
                        }
                    })
                    .ok()
                    .map(|_| tx)
            });
            if let Some(tx) = log {
                let index = screen.map_or(-1, |i| i as i64);
                let _ = tx.try_send(format!(
                    "[SnapKit:trace] request={request} screen={index} stage={stage} delta_us={delta} total_us={us}"
                ));
            }
        }
    }
}

#[cfg(all(test, any(windows, target_os = "macos")))]
mod trace_tests {
    use super::*;

    #[test]
    fn embedded_timing_is_opt_in_and_uses_one_clock_across_workers() {
        let start = Instant::now() - std::time::Duration::from_micros(12);
        let mut trace = Trace::new(false);
        trace.enable_embedded(7, Some(start), start, false);
        trace.mark("main_begin");
        assert!(trace.events.lock().unwrap().is_empty());
        trace.enable_embedded(
            7,
            Some(start),
            start + std::time::Duration::from_micros(12),
            true,
        );
        let worker = trace.clone();
        std::thread::spawn(move || worker.screen("capture_start", 1))
            .join()
            .unwrap();
        let events = trace.events.lock().unwrap();
        assert_eq!(events[0].stage, "napi_received");
        assert_eq!(events[0].us, 0);
        assert_eq!(events[1].stage, "rust_received");
        assert_eq!(events[1].us, 12);
        assert_eq!(events[2].screen, Some(1));
        assert!(events[2].us >= events[1].us);
    }

    #[test]
    fn concurrent_screen_traces_keep_each_screens_order() {
        let mut trace = Trace::new(false);
        let start = Instant::now();
        trace.enable_embedded(8, None, start, true);
        std::thread::scope(|scope| {
            for screen in 0..4 {
                let worker = trace.clone();
                scope.spawn(move || {
                    worker.screen("capture_start", screen);
                    worker.screen("capture_end", screen);
                });
            }
        });
        let events = trace.events.lock().unwrap();
        assert_eq!(events.len(), 9);
        for screen in 0..4 {
            let mut records = events.iter().filter(|e| e.screen == Some(screen));
            let first = records.next().unwrap();
            let last = records.next().unwrap();
            assert_eq!(first.stage, "capture_start");
            assert_eq!(last.stage, "capture_end");
            assert!(last.us >= first.us);
        }
    }
}

#[cfg(feature = "standalone")]
pub fn serve() -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let exe = std::env::current_exe().map_err(|_| Error::Unavailable)?;
        if !exe.ends_with("SnapKit.app/Contents/MacOS/SnapKitAgent") {
            return Err(Error::Unavailable);
        }
    }
    session::serve()
}

#[cfg(feature = "standalone")]
pub fn invoke(target: Option<Target>, timings: bool, path: Option<&std::path::Path>) -> Result<()> {
    if target == Some(Target::Png) || (target == Some(Target::File)) != path.is_some() {
        return Err(Error::Argument);
    }
    ipc::invoke(target, timings, path)
}
