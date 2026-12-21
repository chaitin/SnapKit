//! 录制控制条的只读快照。显示以秒为单位，停止期限和文件时长仍由录制循环按毫秒处理。
use std::time::Duration;

// macOS 的私有 ABI 见 macos/recording/controls.h。不要跨 FFI 传 Rust 字符串或 Option。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(super) enum Phase {
    Preparing = 0,
    Live = 1,
    Saving = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub(super) struct RecordingStatus {
    pub phase: Phase,
    countdown_secs: u32, // 准备阶段为 0 表示等待首帧
    elapsed_secs: u64,
    limit_secs: u64, // 0 表示没有上限；非空上限至少 1000 ms
}

impl RecordingStatus {
    pub const STARTING: Self = Self {
        phase: Phase::Preparing,
        countdown_secs: 0,
        elapsed_secs: 0,
        limit_secs: 0,
    };
    pub const SAVING: Self = Self {
        phase: Phase::Saving,
        ..Self::STARTING
    };

    pub fn countdown(left: Duration) -> Self {
        Self {
            // 倒计时只允许 0/3/5 秒。
            countdown_secs: left.as_secs() as u32 + 1,
            ..Self::STARTING
        }
    }

    pub fn live(elapsed: Duration, limit_ms: Option<u64>) -> Self {
        Self {
            phase: Phase::Live,
            elapsed_secs: elapsed.as_secs(),
            limit_secs: limit_ms.unwrap_or_default().div_ceil(1000),
            ..Self::STARTING
        }
    }
}

// Windows 和 Linux 托盘使用 Unicode；X11 核心字体只能绘制单字节字符。
#[cfg(any(windows, target_os = "linux", test))]
impl RecordingStatus {
    fn clock(self, prefix: &str) -> String {
        let secs = self.elapsed_secs;
        let mut text = format!("{prefix} {:02}:{:02}", secs / 60, secs % 60);
        if self.limit_secs != 0 {
            text += &format!(" / {}s", self.limit_secs);
        }
        text
    }

    pub fn label(self, zh: bool) -> String {
        match self.phase {
            Phase::Live => self.clock("●"),
            Phase::Preparing if self.countdown_secs != 0 => format!("{}…", self.countdown_secs),
            Phase::Preparing => if zh { "正在启动…" } else { "Starting…" }.into(),
            Phase::Saving => if zh { "正在保存…" } else { "Saving…" }.into(),
        }
    }

    #[cfg(any(target_os = "linux", test))]
    pub fn x11_label(self) -> String {
        match self.phase {
            Phase::Live => self.clock("REC"),
            Phase::Preparing if self.countdown_secs != 0 => {
                format!("Ready {}", self.countdown_secs)
            }
            Phase::Preparing => "Starting...".into(),
            Phase::Saving => "Saving...".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_is_not_derived_from_localized_text() {
        let wait = RecordingStatus::countdown(Duration::from_millis(2350));
        assert_eq!(wait.countdown_secs, 3);
        assert_eq!(wait.x11_label(), "Ready 3");
        assert_eq!(wait.label(true), "3…");
        assert_eq!(RecordingStatus::STARTING.label(false), "Starting…");
        assert_eq!(RecordingStatus::STARTING.label(true), "正在启动…");
        let live = RecordingStatus::live(Duration::from_millis(61_999), Some(65_001));
        assert_eq!(live.label(true), "● 01:01 / 66s");
        assert_eq!(live.x11_label(), "REC 01:01 / 66s");
        assert_eq!(
            RecordingStatus::live(Duration::ZERO, None).label(false),
            "● 00:00"
        );
        assert_eq!(RecordingStatus::SAVING.x11_label(), "Saving...");
        assert_eq!(RecordingStatus::SAVING.label(true), "正在保存…");
    }

    #[test]
    fn native_layout_is_stable() {
        assert_eq!(size_of::<RecordingStatus>(), 24);
        assert_eq!(std::mem::offset_of!(RecordingStatus, countdown_secs), 4);
        assert_eq!(std::mem::offset_of!(RecordingStatus, elapsed_secs), 8);
        assert_eq!(std::mem::offset_of!(RecordingStatus, limit_secs), 16);
        assert_eq!(
            [
                Phase::Preparing as u32,
                Phase::Live as u32,
                Phase::Saving as u32
            ],
            [0, 1, 2]
        );
    }
}
