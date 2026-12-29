//! Win32 和 X11 的录制浮条共用逻辑像素、按钮命中、交互文案和配色。
use super::{Phase, RecordingControl, RecordingStatus, Region};
#[cfg(any(windows, target_os = "linux"))]
pub(super) mod paint;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Action {
    Save,
    Ask,
    Confirm,
    Resume,
    Cancel,
}

impl Action {
    // Win32 控件 ID 和 StatusNotifier 菜单 ID 必须绑定动作，不能绑定可变的显示位置。
    pub const ALL: [Self; 5] = [
        Self::Save,
        Self::Ask,
        Self::Confirm,
        Self::Resume,
        Self::Cancel,
    ];

    pub fn visible(self, phase: Phase, asking: bool) -> bool {
        matches!(
            (phase, asking, self),
            (Phase::Preparing, _, Self::Cancel)
                | (Phase::Live, false, Self::Save | Self::Ask)
                | (Phase::Live, true, Self::Confirm | Self::Resume)
        )
    }

    // 相同的动作不能因确认状态的切换而变成另一条命令，旧菜单回调也不能误删录屏。
    pub fn apply(self, phase: Phase, asking: &mut bool, control: &RecordingControl) {
        if !self.visible(phase, *asking) {
            return;
        }
        match self {
            Self::Save => {
                control.stop();
            }
            Self::Ask => *asking = true,
            Self::Resume => *asking = false,
            Self::Confirm | Self::Cancel => {
                control.cancel();
            }
        }
    }

    pub fn title(self, zh: bool) -> &'static str {
        let (cn, en) = match self {
            Self::Save => ("结束并保存", "Stop & save"),
            Self::Ask => ("放弃…", "Discard"),
            Self::Confirm => ("确认放弃", "Discard?"),
            Self::Resume => ("继续录制", "Continue"),
            Self::Cancel => ("取消", "Cancel"),
        };
        if zh { cn } else { en }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Strip {
    pub status: RecordingStatus,
    pub zh: bool,
    pub asking: bool,
    pub dpi: u32,
}

impl Strip {
    const WIDTH: i32 = 336;
    const HEIGHT: i32 = 44;

    pub fn px(self, points: i32) -> i32 {
        (points * self.dpi as i32 + 48) / 96
    }

    pub fn size(self) -> (i32, i32) {
        (self.px(Self::WIDTH), self.px(Self::HEIGHT))
    }

    #[cfg(any(windows, test))]
    pub fn fit_dpi(&mut self, width: i32, height: i32) -> bool {
        // 与 X11 一样，最紧凑的布局保留 40 像素高度。先限制 DPI 再调整窗口，
        // 否则窗口放大后可能已经落入另一显示器，甚至无法被工作区容纳。
        let max = (width * 96 / Self::WIDTH).min(height * 96 / Self::HEIGHT);
        if max < 87 || self.dpi == 0 {
            return false;
        }
        self.dpi = self.dpi.min(max as u32);
        true
    }

    /// 所有坐标均相对目标屏；工作区需先扣除任务栏。X11 不允许回退到选区内。
    pub fn outside(
        self,
        r: Region,
        (left, top, right, bottom): (i32, i32, i32, i32),
    ) -> Option<(i32, i32)> {
        let (w, h) = self.size();
        if right - left < w || bottom - top < h {
            return None;
        }
        let gap = self.px(12);
        let (x, y) = (r.x as i32, r.y as i32);
        let (rw, rh) = (r.width as i32, r.height as i32);
        let cx = (x + rw / 2 - w / 2).clamp(left, right - w);
        let cy = (y + rh / 2 - h / 2).clamp(top, bottom - h);
        if y - gap - h >= top {
            Some((cx, (y - gap - h).min(bottom - h)))
        } else if y + rh + gap + h <= bottom {
            Some((cx, (y + rh + gap).max(top)))
        } else if x - gap - w >= left {
            Some(((x - gap - w).min(right - w), cy))
        } else if x + rw + gap + w <= right {
            Some(((x + rw + gap).max(left), cy))
        } else {
            None
        }
    }

    pub fn button_rect(self, left: i32, right: i32) -> [i32; 4] {
        [left, self.px(6), right, self.px(6) + self.px(32)]
    }

    #[cfg(any(target_os = "linux", test))]
    pub fn hit(self, x: i32, y: i32) -> Option<Action> {
        self.buttons()
            .into_iter()
            .flatten()
            .find_map(|(action, left, right)| {
                let [l, t, r, b] = self.button_rect(left, right);
                ((l..r).contains(&x) && (t..b).contains(&y)).then_some(action)
            })
    }

    pub fn divider(self) -> i32 {
        self.px(match self.status.phase {
            Phase::Preparing => 254,
            Phase::Live => 156,
            Phase::Saving => return self.size().0,
        })
    }

    // (动作，左边界，右边界)。确认时让“继续”覆盖原“放弃”热区，双击不会误删。
    pub fn buttons(self) -> [Option<(Action, i32, i32)>; 2] {
        use Action::*;
        let button = |action, x, end| Some((action, self.px(x), self.px(end)));
        match self.status.phase {
            Phase::Preparing => [None, button(Cancel, 262, 326)],
            Phase::Live if self.asking => [button(Confirm, 164, 242), button(Resume, 246, 326)],
            Phase::Live => [button(Save, 164, 264), button(Ask, 268, 326)],
            Phase::Saving => [None, None],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn live(dpi: u32) -> Strip {
        Strip {
            status: RecordingStatus::live(Duration::from_secs(83), Some(125_001)),
            zh: true,
            asking: false,
            dpi,
        }
    }

    #[test]
    fn controls_scale_together_and_double_click_never_confirms() {
        for dpi in [96, 120, 144, 168, 192, 240, 288] {
            let bar = live(dpi);
            let asking = Strip {
                asking: true,
                ..bar
            };
            let (_, left, right) = bar.buttons()[1].unwrap();
            let (action, start, end) = asking.buttons()[1].unwrap();
            assert_eq!(action, Action::Resume);
            assert!(start <= left && right <= end);
            assert_eq!(bar.hit(left, bar.px(22)), Some(Action::Ask));
            assert_eq!(asking.hit(left, bar.px(22)), Some(Action::Resume));
            assert_eq!(asking.hit(left, bar.px(4)), None);
            assert_eq!(bar.size(), asking.size());
            for view in [bar, asking] {
                let (_, x1, x2) = view.buttons()[0].unwrap();
                let (_, x3, x4) = view.buttons()[1].unwrap();
                assert!(view.divider() < x1 && x1 < x2 && x2 <= x3 && x3 < x4);
                assert!(x4 < view.size().0);
            }
        }
    }

    #[test]
    fn narrow_work_area_fits_dpi_and_tall_selection_uses_side_space() {
        let mut bar = live(192);
        assert!(bar.fit_dpi(640, 960));
        let (w, h) = bar.size();
        assert!(w <= 640 && h <= 960);
        assert!(super::super::clamp_bar((-200, 900), (w, h), (-640, 0, 0, 960)).is_some());
        assert!(!bar.fit_dpi(200, 960));
        let bar = live(96);
        let left = Region {
            x: 0,
            y: 0,
            width: 400,
            height: 1080,
        };
        let work = (0, 0, 1920, 1040);
        assert_eq!(bar.outside(left, work), Some((412, 518)));
        assert_eq!(
            bar.outside(Region { x: 1520, ..left }, work),
            Some((1172, 518))
        );
        assert_eq!(
            bar.outside(
                Region {
                    width: 1920,
                    ..left
                },
                work
            ),
            None
        );
        // 下方物理屏幕有余量，但被任务栏占用。
        assert_eq!(
            bar.outside(
                Region {
                    height: 1000,
                    ..left
                },
                work
            ),
            Some((412, 478))
        );
    }

    #[test]
    fn old_save_command_cannot_confirm_discard() {
        let control = RecordingControl::default();
        control.state().start = Some(std::time::Instant::now());
        let mut view = live(96);
        let old_save = Action::ALL[0];
        Action::Ask.apply(Phase::Live, &mut view.asking, &control);
        old_save.apply(Phase::Live, &mut view.asking, &control);
        assert!(view.asking && control.state().end.is_none());
        for phase in [Phase::Preparing, Phase::Live, Phase::Saving] {
            view.status.phase = phase;
            for asking in [false, true] {
                view.asking = asking;
                let visible: Vec<_> = Action::ALL
                    .into_iter()
                    .filter(|a| a.visible(phase, asking))
                    .collect();
                let buttons: Vec<_> = view.buttons().into_iter().flatten().map(|b| b.0).collect();
                assert_eq!(visible, buttons);
            }
        }
    }

    #[test]
    fn discarding_requires_an_explicit_second_action() {
        let control = RecordingControl::default();
        let mut asking = false;
        Action::Confirm.apply(Phase::Live, &mut asking, &control);
        Action::Ask.apply(Phase::Live, &mut asking, &control);
        Action::Ask.apply(Phase::Live, &mut asking, &control);
        Action::Confirm.apply(Phase::Saving, &mut asking, &control);
        assert!(asking && control.state().end.is_none());
        Action::Resume.apply(Phase::Live, &mut asking, &control);
        assert!(!asking && control.state().end.is_none());
        Action::Ask.apply(Phase::Live, &mut asking, &control);
        Action::Confirm.apply(Phase::Live, &mut asking, &control);
        assert!(matches!(control.state().end, Some((_, None))));
    }

    #[test]
    fn status_and_titles_match_available_actions() {
        let mut bar = live(144);
        assert_eq!(bar.size(), (504, 66));
        assert_eq!(
            bar.status.strip_text(true),
            ("01:23".into(), Some("02:06".into()))
        );
        assert_eq!(bar.buttons()[0].unwrap().0.title(bar.zh), "结束并保存");
        bar.asking = true;
        assert_eq!(bar.buttons()[0].unwrap().0.title(false), "Discard?");
        bar.status = RecordingStatus::SAVING;
        assert_eq!(bar.buttons(), [None, None]);
        bar.status = RecordingStatus::STARTING;
        assert!(bar.buttons()[0].is_none());
        assert_eq!(bar.buttons()[1].unwrap().0, Action::Cancel);
    }
}
