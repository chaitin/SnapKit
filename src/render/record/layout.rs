//! 选项的绘制和点击共用同一套点坐标，窄窗口改为两行而不压扁点击区。
use super::*;

const WIDE: f32 = 696.;
const NARROW: f32 = 416.;
const MARGIN: f32 = 16.;
const HEIGHT: f32 = 86.;
const EXTRA_ROW: f32 = 46.;

// 返回设计宽度和含上下留白的最小高度，实际缩放由 Overlay 统一计算。
pub(in crate::render) fn panel_size(bounds: Rect, scale: f32) -> (f32, f32) {
    if bounds.width() < 620. * scale && bounds.height() > bounds.width() * 0.3 {
        (NARROW, HEIGHT + EXTRA_ROW + 56.)
    } else {
        (WIDE, HEIGHT + 56.)
    }
}

pub(super) struct Panel {
    pub rect: Rect,
    pub modes: [Rect; 2],
    pub cursor: Rect,
    pub timers: [Rect; 3],
    pub cancel: Rect,
    pub start: Rect,
    pub narrow: bool,
}

impl Panel {
    pub fn new(overlay: &Overlay<'_>) -> Self {
        let s = overlay.scale;
        let width = overlay.toolbar_width;
        let narrow = width == NARROW;
        let extra = if narrow { EXTRA_ROW } else { 0. };
        let size = vec2(width, HEIGHT + extra) * s;
        let bounds = overlay.bounds.shrink(8. * s);
        let gap = MARGIN * s;
        // 选区尚未确认时固定在底部，不跟随候选窗口跳动。选好后优先避开选区及调整手柄。
        let mut origin = overlay.bounds.center_bottom() - vec2(size.x / 2., size.y + gap);
        if let Some(r) = overlay.selection.region {
            let area = overlay.projected(r);
            origin.x = area.center().x - size.x / 2.;
            if area.bottom() + gap + size.y <= bounds.bottom() {
                origin.y = area.bottom() + gap;
            } else if area.top() - gap - size.y >= bounds.top() {
                origin.y = area.top() - gap - size.y;
            } else if area.right() + gap + size.x <= bounds.right() {
                origin.x = area.right() + gap;
            } else if area.left() - gap - size.x >= bounds.left() {
                origin.x = area.left() - gap - size.x;
            } else {
                // 近全屏时收进选区，避开底边中间的缩放手柄。
                origin.y = area.bottom() - gap - size.y;
            }
            origin.x = origin.x.max(bounds.left()).min(bounds.right() - size.x);
            origin.y = origin.y.max(bounds.top()).min(bounds.bottom() - size.y);
        }
        let rect = Rect::from_min_size(origin, size);
        let button = |x, y, w| Rect::from_min_size(origin + vec2(x, y) * s, vec2(w, 36.) * s);
        let bottom = 38. + extra;
        // “开始时间”常驻显示，三个档位和录制按钮均预留最长文案的宽度。
        let timer_x = if narrow { 72. } else { 364. };
        let timer_width = if narrow { 50. } else { 47. };
        Self {
            rect,
            narrow,
            modes: [button(12., 38., 76.), button(88., 38., 76.)],
            cursor: button(if narrow { width - 116. } else { 182. }, 38., 104.),
            timers: std::array::from_fn(|i| {
                button(timer_x + i as f32 * timer_width, bottom, timer_width)
            }),
            cancel: button(width - 184., bottom, 52.),
            start: button(width - 128., bottom, 116.),
        }
    }

    pub fn hit(&self, point: Pos2, picker: Picker) -> Option<Action> {
        if !self.rect.contains(point) {
            return None;
        }
        // 重复点击当前模式不应清空已选区域或切换模式。
        Some(
            if self.modes[usize::from(!picker.display)].contains(point) {
                Action::RecordMode
            } else if self.cursor.contains(point) {
                Action::RecordCursor
            } else if let Some(i) = self.timers.iter().position(|r| r.contains(point)) {
                Action::RecordTimer(Picker::DELAYS[i])
            } else if self.start.contains(point) {
                Action::Confirm
            } else if self.cancel.contains(point) {
                Action::Cancel
            } else {
                Action::Inert
            },
        )
    }
}

impl Overlay<'_> {
    // 标签优先放在框外。靠边时换到另一边，不压住选项栏和调整手柄。
    pub(super) fn badge_rect(&self, area: Rect, size: egui::Vec2) -> Rect {
        let s = self.scale;
        let bounds = self.bounds.shrink(6. * s).shrink2(size / 2.);
        let gap = size / 2. + vec2(12., 12.) * s;
        let panel = (!self.selection.dragging()).then(|| Panel::new(self).rect);
        let candidate = |at| Rect::from_center_size(bounds.clamp(at), size);
        let free = |r: &Rect| panel.is_none_or(|bar| !bar.expand(4. * s).intersects(*r));
        let safe = area.expand(7. * s);
        [
            area.center_top() - vec2(0., gap.y),
            area.center_bottom() + vec2(0., gap.y),
            area.right_center() + vec2(gap.x, 0.),
            area.left_center() - vec2(gap.x, 0.),
        ]
        .into_iter()
        .map(candidate)
        .find(|r| !r.intersects(safe) && free(r))
        .unwrap_or_else(|| {
            let inside = candidate(area.center_top() + vec2(0., gap.y));
            if free(&inside) {
                inside
            } else {
                candidate(self.bounds.center_top() + vec2(0., gap.y))
            }
        })
    }

    pub(in crate::render) fn record_hit(&self, point: Point) -> Option<Action> {
        if self.selection.dragging() {
            return None;
        }
        let action = Panel::new(self).hit(pos(point), self.selection.recording?)?;
        Some(if self.selection.enabled(action) {
            action
        } else {
            Action::Inert
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picker() -> Selection {
        let mut sel = Selection::default();
        sel.recording = Some(Picker {
            display: false,
            cursor: true,
            countdown: 3,
            limit: Some(60_000),
            reauthorize_cursor: false,
        });
        sel
    }

    #[test]
    fn options_and_clicks_match_at_different_scales() {
        for (size, scale) in [
            ((360, 240), 1.),
            ((800, 600), 2.),
            ((1024, 768), 1.25),
            ((2880, 1800), 2.),
        ] {
            let view = View::new(size, size, false);
            let mut sel = picker();
            for display in [false, true] {
                let overlay = Overlay::from_size(size, scale, view, &sel, Target::Png);
                let bar = Panel::new(&overlay);
                let hit = |r: Rect| {
                    assert!(bar.rect.contains_rect(r));
                    let pt = r.center();
                    let raw = (pt.x as f64, pt.y as f64);
                    assert_eq!(overlay.hit(raw), overlay.hover(raw));
                    overlay.hit(raw)
                };
                assert!(overlay.bounds.contains_rect(bar.rect));
                assert_eq!(bar.narrow, size.0 <= 800);
                assert_eq!(hit(bar.modes[usize::from(display)]), Some(Action::Inert));
                assert_eq!(
                    hit(bar.modes[usize::from(!display)]),
                    Some(Action::RecordMode)
                );
                assert_eq!(hit(bar.cursor), Some(Action::RecordCursor));
                assert!(bar.timers[2].right() < bar.cancel.left());
                assert!(bar.cancel.right() < bar.start.left());
                for (slot, delay) in bar.timers.into_iter().zip([0, 3, 5]) {
                    assert_eq!(hit(slot), Some(Action::RecordTimer(delay)));
                }
                assert_eq!(hit(bar.cancel), Some(Action::Cancel));
                assert_eq!(
                    hit(bar.start),
                    Some(if display {
                        Action::Confirm
                    } else {
                        Action::Inert
                    })
                );
                assert_eq!(hit(bar.rect), Some(Action::Inert));
                sel.picker_action(Action::RecordMode, size);
            }
            assert!(sel.region.is_none());
        }
    }

    #[test]
    fn badge_and_panel_clear_handles_at_edges() {
        let size = (1800, 1140);
        let view = View::new(size, size, false);
        for (x, y, w, h) in [
            (260, 132, 1280, 720),
            (5, 850, 35, 90),
            (0, 0, 64, 64),
            (1737, 1076, 63, 64),
            (0, 0, 360, 1140),
            (1440, 0, 360, 1140),
        ] {
            let mut sel = picker();
            let r = Region {
                x,
                y,
                width: w,
                height: h,
            };
            sel.region = Some(r);
            let overlay = Overlay::from_size(size, 2., view, &sel, Target::Png);
            let area = overlay.projected(r);
            let bar = Panel::new(&overlay);
            let badge = overlay.badge_rect(area, vec2(200., 50.));
            assert!(overlay.bounds.contains_rect(badge) && overlay.bounds.contains_rect(bar.rect));
            assert!(!badge.intersects(bar.rect));
            assert!(!badge.intersects(area.expand(14.)));
            assert!(!bar.rect.intersects(area.expand(14.)));
            let button = bar.start.center();
            assert_eq!(
                overlay.hit((button.x as f64, button.y as f64)),
                Some(if w < 64 {
                    Action::Inert
                } else {
                    Action::Confirm
                })
            );
        }
    }

    #[test]
    fn dragging_across_the_panel_never_triggers_record() {
        let size = (1280, 720);
        let view = View::new(size, size, false);
        let mut sel = picker();
        let point = Panel::new(&Overlay::from_size(size, 1., view, &sel, Target::Png))
            .start
            .center();
        let raw = (point.x as f64, point.y as f64);
        sel.begin(view, (60., 40.));
        sel.drag(view, raw);
        let overlay = Overlay::from_size(size, 1., view, &sel, Target::Png);
        assert!(overlay.hit(raw).is_none());
        assert!(!sel.enabled(Action::Confirm));
        sel.release();
        assert!(sel.enabled(Action::Confirm));
    }
}
