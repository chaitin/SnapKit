//! 录前界面由 SDK 自绘；不读取宿主主题，不复用截图工具栏的选中颜色。
use super::*;
use crate::{
    editor::Region,
    recording::{Picker, dimensions},
};
use egui::{Align2, Painter};
mod layout;
use layout::Panel;
pub(super) use layout::panel_size;

const RED: Color32 = Color32::from_rgb(255, 80, 91);
const MUTED: Color32 = Color32::from_rgb(192, 194, 204);
const WHITE: Color32 = Color32::WHITE;
const WARNING: Color32 = Color32::from_rgb(255, 195, 95);

fn surface(p: &Painter, rect: Rect, radius: f32, s: f32) {
    let shadow = egui::epaint::Shadow {
        offset: [0, (4. * s).round() as i8],
        blur: (14. * s).round() as u8,
        spread: 0,
        color: Color32::from_black_alpha(82),
    };
    p.add(shadow.as_shape(rect, radius * s));
    p.rect(
        rect,
        radius * s,
        Color32::from_rgba_unmultiplied(29, 30, 36, 245),
        Stroke::new(s, Color32::from_white_alpha(43)),
        StrokeKind::Inside,
    );
}

// 图标用矢量绘制，避免不同系统的符号字体缺字或错位。
fn mode_icon(p: &Painter, center: Pos2, display: bool, color: Color32, s: f32) {
    let at = |x, y| center + vec2(x, y) * s;
    let line = Stroke::new(1.5 * s, color);
    if display {
        p.rect_stroke(
            Rect::from_center_size(at(0., -1.5), vec2(16., 11.) * s),
            2. * s,
            line,
            StrokeKind::Middle,
        );
        p.line_segment([at(0., 4.), at(0., 7.)], line);
        p.line_segment([at(-4., 7.), at(4., 7.)], line);
    } else {
        for x in [-1., 1.] {
            for y in [-1., 1.] {
                p.add(egui::Shape::line(
                    vec![at(3. * x, 6. * y), at(7. * x, 6. * y), at(7. * x, 2. * y)],
                    line,
                ));
            }
        }
    }
}

fn segment(p: &Painter, rect: Rect, selected: bool, hover: bool, s: f32) -> Color32 {
    if selected || hover {
        p.rect_filled(
            rect.shrink(3. * s),
            8. * s,
            Color32::from_white_alpha(if selected { 55 } else { 23 }),
        );
        WHITE
    } else {
        MUTED
    }
}

impl Overlay<'_> {
    pub(super) fn paint_record_frame(&self, p: &Painter, region: Region, picker: Picker, zh: bool) {
        let s = self.scale;
        let area = self.projected(region);
        let preview = self.selection.region.is_none();
        let small = !Picker::valid_region(region);
        let accent = if small && !preview { WARNING } else { RED };
        // 内描边保证整屏和贴边时仍可见，窗口吸附预览不显示可拖动的手柄。
        p.rect_stroke(
            area,
            0.,
            Stroke::new(3. * s, Color32::from_black_alpha(90)),
            StrokeKind::Inside,
        );
        p.rect_stroke(area, 0., Stroke::new(1.5 * s, accent), StrokeKind::Inside);
        if preview {
            return;
        }
        if !picker.display {
            for (i, j, handle) in region.handles() {
                let center = pos(self.view.project_point(handle));
                let size = match (i, j) {
                    (0, _) => vec2(12., 6.),
                    (_, 0) => vec2(6., 12.),
                    _ => vec2(8., 8.),
                };
                p.rect(
                    Rect::from_center_size(center, size * s),
                    3. * s,
                    WHITE,
                    Stroke::new(1.25 * s, accent),
                    StrokeKind::Outside,
                );
            }
        }
        let (w, h) = dimensions(region);
        let mut text = format!("{} × {}", region.width, region.height);
        if !small && (w, h) != (region.width, region.height) {
            let video = if zh { "视频" } else { "Video" };
            text += &format!("   →   {video}  {w} × {h}");
        }
        let color = if small { WARNING } else { WHITE };
        let galley = p.layout_no_wrap(text, FontId::proportional(13. * s), color);
        let size = galley.size() + vec2(22., 10.) * s;
        let badge = self.badge_rect(area, size);
        surface(p, badge, 14., s);
        p.galley(badge.center() - galley.size() / 2., galley, color);
    }

    pub(super) fn paint_record(&self, p: &Painter, picker: Picker, zh: bool) {
        if self.selection.dragging() {
            return;
        }
        let panel = Panel::new(self);
        let s = self.scale;
        surface(p, panel.rect, 18., s);
        self.record_hint(p, &panel, picker, zh);
        self.record_modes(p, &panel, picker, zh);
        self.record_delay(p, &panel, picker, zh);
        self.record_actions(p, &panel, zh);
    }

    fn record_hint(&self, p: &Painter, panel: &Panel, picker: Picker, zh: bool) {
        let s = self.scale;
        let rect = panel.rect;
        let tr = |a: &'static str, b: &'static str| if zh { a } else { b };
        let valid = self.selection.enabled(Action::Confirm);
        let warn = self.selection.region.is_some() && !valid;
        let timing;
        let hint = if picker.reauthorize_cursor
            && self.selection.toolbar_hover == Some(Action::RecordCursor)
        {
            tr("切换鼠标需重新授权", "Reauthorize to switch")
        } else if warn {
            tr("选区至少需要 64 × 64", "Minimum 64 × 64")
        } else if valid && self.selection.toolbar_hover == Some(Action::Confirm) {
            // 只在确认按钮上提示已选延迟，避免悬停其他档位时显示不同秒数。
            timing = match (picker.countdown, zh) {
                (0, _) => tr("点击「开始录制」后立即开录", "Click Record to start now").to_owned(),
                (seconds, true) => format!("点击「开始录制」后倒计时 {seconds} 秒"),
                (seconds, false) => format!("Click Record to start in {seconds}s"),
            };
            &timing
        } else if valid && matches!(self.selection.toolbar_hover, Some(Action::RecordTimer(_))) {
            tr(
                "选好时间后，点击「开始录制」",
                "Choose a delay, then click Record",
            )
        } else if panel.narrow {
            match (picker.display, valid) {
                (true, true) => tr("整屏录制 · 按回车开始", "Full screen · Enter to record"),
                (true, false) => tr("单击选择屏幕", "Click a display"),
                (false, true) => tr("固定区域 · 按回车开始", "Fixed area · Enter to record"),
                (false, false) => tr("拖动框选区域", "Drag to select"),
            }
        } else if picker.display {
            if valid {
                tr(
                    "点击「开始录制」或按回车  ·  将录制整屏可见内容",
                    "Click Record or press Enter  ·  Everything on this display will be recorded",
                )
            } else {
                tr("单击选择要录制的屏幕", "Click a display to record")
            }
        } else if valid {
            tr(
                "点击「开始录制」或按回车  ·  固定区域，不跟随窗口移动",
                "Click Record or press Enter  ·  The area won't follow the window",
            )
        } else if self.selection.hover.is_some() && self.selection.toolbar_hover.is_none() {
            tr(
                "拖动框选区域，或单击选择窗口",
                "Drag to select an area or click a window",
            )
        } else {
            tr("拖动框选录制区域", "Drag to select a recording area")
        };
        let mut note = tr("不录音", "No audio").to_owned();
        if let Some(ms) = picker.limit {
            let seconds = ms.div_ceil(1000);
            let prefix = tr("最长", "Max");
            note += &format!("   ·   {prefix} {:02}:{:02}", seconds / 60, seconds % 60);
        }
        let top = rect.left_top() + vec2(18., 20.) * s;
        let note_rect = p.text(
            pos2(rect.right() - 18. * s, top.y),
            Align2::RIGHT_CENTER,
            note,
            FontId::proportional(12. * s),
            MUTED,
        );
        let mut line = rect;
        line.max.x = note_rect.left() - 8. * s;
        p.with_clip_rect(line).text(
            top,
            Align2::LEFT_CENTER,
            hint,
            FontId::proportional(13. * s),
            if warn { WARNING } else { WHITE },
        );
    }

    fn record_modes(&self, p: &Painter, panel: &Panel, picker: Picker, zh: bool) {
        let s = self.scale;
        let tr = |a: &'static str, b: &'static str| if zh { a } else { b };
        let hovered = |a| self.selection.toolbar_hover == Some(a);
        let mode = panel.modes[0].union(panel.modes[1]);
        p.rect_filled(mode, 11. * s, Color32::from_black_alpha(84));
        for (index, label) in [tr("区域", "Area"), tr("整屏", "Screen")]
            .into_iter()
            .enumerate()
        {
            let slot = panel.modes[index];
            let selected = picker.display == (index == 1);
            let ink = segment(
                p,
                slot,
                selected,
                !selected && hovered(Action::RecordMode),
                s,
            );
            let text = p.layout_no_wrap(label.to_owned(), FontId::proportional(13. * s), ink);
            let center = slot.center();
            mode_icon(
                p,
                center - vec2(text.size().x / 2. + 3. * s, 0.),
                index == 1,
                ink,
                s,
            );
            p.galley(center + vec2(11. * s, 0.) - text.size() / 2., text, ink);
        }
        if !panel.narrow {
            for x in [mode.right() + 10. * s, panel.cursor.right() + 10. * s] {
                p.vline(
                    x,
                    mode.shrink(8. * s).y_range(),
                    Stroke::new(s, Color32::from_white_alpha(42)),
                );
            }
        }
        let cursor = panel.cursor;
        if hovered(Action::RecordCursor) {
            p.rect_filled(cursor, 9. * s, Color32::from_white_alpha(21));
        }
        p.text(
            cursor.left_center() + vec2(5. * s, 0.),
            Align2::LEFT_CENTER,
            if picker.reauthorize_cursor {
                tr("鼠标 ↻", "Cursor ↻")
            } else {
                tr("显示鼠标", "Cursor")
            },
            FontId::proportional(13. * s),
            WHITE,
        );
        let switch = cursor.right_center() - vec2(21. * s, 0.);
        p.rect_filled(
            Rect::from_center_size(switch, vec2(32., 19.) * s),
            10. * s,
            if picker.cursor {
                RED
            } else {
                Color32::from_gray(90)
            },
        );
        p.circle_filled(
            switch + vec2(if picker.cursor { 6.5 } else { -6.5 }, 0.) * s,
            7.5 * s,
            WHITE,
        );
    }

    fn record_delay(&self, p: &Painter, panel: &Panel, picker: Picker, zh: bool) {
        let s = self.scale;
        let tr = |a: &'static str, b: &'static str| if zh { a } else { b };
        let timer = panel.timers[0].union(panel.timers[2]);
        p.rect_filled(timer, 11. * s, Color32::from_black_alpha(84));
        p.text(
            timer.left_center() - vec2(8. * s, 0.),
            Align2::RIGHT_CENTER,
            tr("开始时间", "Start"),
            FontId::proportional(13. * s),
            WHITE,
        );
        for (slot, seconds) in panel.timers.into_iter().zip(Picker::DELAYS) {
            let ink = segment(
                p,
                slot,
                picker.countdown == seconds,
                self.selection.toolbar_hover == Some(Action::RecordTimer(seconds)),
                s,
            );
            let label = if seconds == 0 {
                tr("立即", "Now").to_owned()
            } else if zh {
                format!("{seconds} 秒后")
            } else {
                format!("In {seconds}s")
            };
            p.text(
                slot.center(),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(12. * s),
                ink,
            );
        }
    }

    fn record_actions(&self, p: &Painter, panel: &Panel, zh: bool) {
        let s = self.scale;
        let tr = |a: &'static str, b: &'static str| if zh { a } else { b };
        let hovered = |a| self.selection.toolbar_hover == Some(a);
        let valid = self.selection.enabled(Action::Confirm);
        if hovered(Action::Cancel) {
            p.rect_filled(panel.cancel, 10. * s, Color32::from_white_alpha(25));
        }
        p.text(
            panel.cancel.center(),
            Align2::CENTER_CENTER,
            tr("取消", "Cancel"),
            FontId::proportional(13. * s),
            WHITE,
        );
        let fill = if !valid {
            Color32::from_white_alpha(20)
        } else if hovered(Action::Confirm) {
            Color32::from_rgb(240, 56, 75)
        } else {
            Color32::from_rgb(217, 40, 60)
        };
        let ink = if valid {
            WHITE
        } else {
            Color32::from_gray(155)
        };
        p.rect_filled(panel.start, 18. * s, fill);
        // 固定动作名，避免将延迟设置误读为进行中的倒计时。键帽与文字共用整块按钮热区。
        let center = panel.start.center();
        let shortcut = Rect::from_center_size(center + vec2(28. * s, 0.), vec2(34., 19.) * s);
        p.text(
            if valid {
                center - vec2(20. * s, 0.)
            } else {
                center
            },
            Align2::CENTER_CENTER,
            tr("开始录制", "Record"),
            fonts::id(14. * s, true),
            ink,
        );
        if valid {
            p.rect(
                shortcut,
                5. * s,
                Color32::from_black_alpha(28),
                Stroke::new(s, Color32::from_white_alpha(110)),
                StrokeKind::Inside,
            );
            p.text(
                shortcut.center(),
                Align2::CENTER_CENTER,
                tr("回车", "Enter"),
                FontId::proportional(11. * s),
                WHITE,
            );
        }
    }
}
