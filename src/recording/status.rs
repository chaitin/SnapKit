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

// Win32、X11 和桌面状态项的计时口径一致，不解析带样式的字符串。
#[cfg(any(windows, target_os = "linux", test))]
impl RecordingStatus {
    // 与浮条上的已录时间、上限使用同一秒刻度。到限仍由录制循环按毫秒处理。
    pub fn confirm_clock(self, zh: bool) -> String {
        let (elapsed, _) = self.strip_text(zh);
        if self.limit_secs == 0 {
            return elapsed;
        }
        let left = self.limit_secs.saturating_sub(self.elapsed_secs);
        let remaining = format!("{:02}:{:02}", left / 60, left % 60);
        if zh {
            format!("{elapsed}  剩 {remaining}")
        } else {
            format!("{elapsed}  {remaining} left")
        }
    }

    pub fn strip_text(self, zh: bool) -> (String, Option<String>) {
        let time = |t: u64| format!("{:02}:{:02}", t / 60, t % 60);
        let text = match self.phase {
            Phase::Live => time(self.elapsed_secs),
            Phase::Preparing if self.countdown_secs != 0 => {
                let secs = self.countdown_secs;
                if zh {
                    format!("{secs} 秒后开始")
                } else {
                    format!("Starts in {secs}s")
                }
            }
            Phase::Preparing => if zh { "正在启动…" } else { "Starting…" }.into(),
            Phase::Saving => if zh { "正在保存…" } else { "Saving…" }.into(),
        };
        (text, (self.limit_secs != 0).then(|| time(self.limit_secs)))
    }

    #[cfg(any(target_os = "linux", test))]
    pub fn label(self, zh: bool) -> String {
        let (text, limit) = self.strip_text(zh);
        match (self.phase, limit) {
            (Phase::Live, Some(limit)) => format!("● {text} / {limit}"),
            (Phase::Live, None) => format!("● {text}"),
            _ => text,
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
        assert_eq!(wait.label(true), "3 秒后开始");
        assert_eq!(wait.strip_text(false).0, "Starts in 3s");
        assert_eq!(RecordingStatus::STARTING.label(false), "Starting…");
        assert_eq!(RecordingStatus::STARTING.label(true), "正在启动…");
        let live = RecordingStatus::live(Duration::from_millis(61_999), Some(65_001));
        assert_eq!(live.label(true), "● 01:01 / 01:06");
        assert_eq!(
            RecordingStatus::live(Duration::ZERO, None).label(false),
            "● 00:00"
        );
        assert_eq!(RecordingStatus::SAVING.label(false), "Saving…");
        assert_eq!(RecordingStatus::SAVING.label(true), "正在保存…");
    }

    #[test]
    fn confirmation_keeps_the_clock_and_shows_time_left() {
        let live = |ms| RecordingStatus::live(Duration::from_millis(ms), Some(10_000));
        assert_eq!(live(9000).confirm_clock(true), "00:09  剩 00:01");
        assert_eq!(live(9999).confirm_clock(false), "00:09  00:01 left");
        assert_eq!(live(11000).confirm_clock(true), "00:11  剩 00:00");
        assert_eq!(
            RecordingStatus::live(Duration::from_secs(18), None).confirm_clock(true),
            "00:18"
        );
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
