//! 直接嵌入宿主的交互截图。默认不启动外部程序，不监听 IPC，也不安装托盘。
//! 只有用户确认的像素才会交给调用者。
mod editor;
mod embedded;
#[cfg(feature = "standalone")]
mod ipc;
mod output;
mod platform;
mod render;
#[cfg(any(not(target_os = "macos"), feature = "standalone"))]
mod session;
#[cfg(feature = "standalone")]
mod tray;

pub use embedded::{Capture, HostAction, Output, PendingCapture, SnapKit};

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
}

impl Trace {
    fn new(enabled: bool) -> Self {
        Self {
            start: Instant::now(),
            enabled,
            events: Arc::default(),
        }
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
        let us = self.start.elapsed().as_micros() as u64;
        self.events.lock().unwrap().push(Stamp {
            stage: stage.into(),
            screen,
            us,
        });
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
