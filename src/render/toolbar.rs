use super::*;
use crate::{HostAction, editor::COLOR_COUNT};

mod icons;

pub(super) const GREEN: Color32 = Color32::from_rgb(0, 190, 124);
const INK: Color32 = Color32::from_rgb(67, 71, 75);
const MUTED: Color32 = Color32::from_rgb(176, 180, 184);
const RULE: Color32 = Color32::from_rgb(223, 225, 227);
const BUTTON: f32 = 42.;
const HEIGHT: f32 = 44.;
const PAD: f32 = 6.;
const GAP: f32 = 10.;
const OPTION: f32 = 25.;
const TRACK: f32 = 96.;
const END_CAP: f32 = 24.;
const SLIDER: f32 = TRACK + END_CAP * 2.;
const VALUE: f32 = 35.;
const ROW: f32 = 36.;
const ROW_GAP: f32 = 4.;
const PALETTE: [usize; COLOR_COUNT] = [2, 5, 1, 4, 3, 0];
const TOOLS: &[Action] = &[
    Action::Tool(Tool::Select),
    Action::Tool(Tool::Rectangle),
    Action::Tool(Tool::Ellipse),
    Action::Tool(Tool::Arrow),
    Action::Tool(Tool::Pen),
    Action::Tool(Tool::Text),
    Action::Tool(Tool::Mosaic),
    Action::Tool(Tool::Erase),
];
const GROUPS: &[&[Action]] = &[
    TOOLS,
    &[
        Action::Host(HostAction::Translate),
        Action::Host(HostAction::Ocr),
        Action::Scroll,
    ],
    &[
        Action::Undo,
        Action::Redo,
        Action::SaveAs,
        Action::Pin,
        Action::Host(HostAction::Share),
    ],
    &[Action::Cancel, Action::Confirm],
];

// 只为每个非空组的首项留分隔线。测量、绘制与命中复用同一份坐标规则。
fn slots(sel: &Selection) -> impl Iterator<Item = (Action, f32, bool)> + '_ {
    GROUPS
        .iter()
        .flat_map(move |group| {
            group
                .iter()
                .copied()
                .filter(|&a| sel.visible(a))
                .enumerate()
        })
        .scan(PAD, |x, (i, action)| {
            let divider = i == 0 && *x > PAD;
            if divider {
                *x += GAP;
            }
            let left = *x;
            *x += BUTTON;
            Some((action, left, divider))
        })
}

pub(super) fn width(sel: &Selection) -> f32 {
    slots(sel)
        .last()
        .map_or(0., |(_, left, _)| left + BUTTON + PAD)
}

pub(super) struct Toolbar<'a> {
    overlay: &'a Overlay<'a>,
    main: Rect,
    panel: Option<Rect>,
    above: bool,
}

impl<'a> Toolbar<'a> {
    pub(super) fn new(overlay: &'a Overlay<'a>, sel: Rect) -> Self {
        let s = overlay.scale;
        let bounds = overlay.bounds.shrink(8. * s);
        let size = vec2(overlay.toolbar_width, HEIGHT) * s;
        let offset = 12. * s;
        // 始终预留属性栏的空间，切换工具时主栏不会从鼠标下方跳走。
        let extra = (ROW_GAP + ROW) * s;
        let needed = offset + size.y + extra;
        let above = bounds.bottom() - sel.bottom() < needed;
        let y = if !above {
            sel.bottom() + offset
        } else if sel.top() - bounds.top() >= needed {
            sel.top() - offset - size.y
        } else {
            // 近全屏选区：内收至右下方，避开调整手柄。
            (sel.bottom() - offset - size.y).max(bounds.top() + extra)
        };
        let right = sel.right().min(bounds.right()).max(bounds.left() + size.x);
        let main = Rect::from_min_size(pos2(right - size.x, y), size);
        let tool = overlay.selection.style_tool();
        let panel = (tool != Tool::Select).then(|| {
            let colors = !matches!(tool, Tool::Mosaic | Tool::Erase);
            let mut width = PAD * 2. + SLIDER + VALUE;
            if tool.can_fill() || tool == Tool::Text {
                width += GAP + OPTION;
            }
            if colors {
                width += GAP + OPTION * COLOR_COUNT as f32;
            }
            let dy = if above {
                -extra
            } else {
                (HEIGHT + ROW_GAP) * s
            };
            let index = TOOLS.iter().position(|&a| a == Action::Tool(tool)).unwrap();
            let dx = (PAD + (index as f32 + 0.5) * BUTTON - width / 2.)
                .clamp(0., overlay.toolbar_width - width)
                * s;
            Rect::from_min_size(main.min + vec2(dx, dy), vec2(width, ROW) * s)
        });
        Self {
            overlay,
            main,
            panel,
            above,
        }
    }

    fn buttons(&self) -> impl Iterator<Item = (Action, Rect, bool)> + '_ {
        let s = self.overlay.scale;
        slots(self.overlay.selection).map(move |(action, left, divider)| {
            let rect =
                Rect::from_min_size(self.main.min + vec2(left * s, 0.), vec2(BUTTON, HEIGHT) * s);
            (action, rect, divider)
        })
    }

    fn options(&self, panel: Rect) -> impl Iterator<Item = (Action, Rect)> + '_ {
        let s = self.overlay.scale;
        let tool = self.overlay.selection.style_tool();
        let colors = !matches!(tool, Tool::Mosaic | Tool::Erase);
        std::iter::once(Action::SizeSlider)
            .chain(tool.can_fill().then_some(Action::ToggleFill))
            .chain((tool == Tool::Text).then_some(Action::ToggleBold))
            .chain(
                PALETTE
                    .into_iter()
                    .filter(move |_| colors)
                    .map(Action::SetColor),
            )
            .scan(PAD, move |x, action| {
                if matches!(action, Action::ToggleBold | Action::ToggleFill)
                    || action == Action::SetColor(PALETTE[0])
                {
                    *x += GAP;
                }
                let w = if action == Action::SizeSlider {
                    SLIDER
                } else {
                    OPTION
                };
                let start = panel.min + vec2(*x, 0.) * s;
                *x += w;
                if action == Action::SizeSlider {
                    *x += VALUE;
                }
                Some((action, Rect::from_min_size(start, vec2(w, ROW) * s)))
            })
    }

    fn track(&self, panel: Rect) -> (Pos2, Pos2) {
        let start = pos2(
            panel.left() + (PAD + END_CAP) * self.overlay.scale,
            panel.center().y,
        );
        (start, start + vec2(TRACK * self.overlay.scale, 0.))
    }

    pub(super) fn slider_value(&self, x: f32) -> Option<u8> {
        let (start, end) = self.track(self.panel?);
        let steps = self.overlay.selection.style_tool().size_steps();
        let fraction = ((x - start.x) / (end.x - start.x)).clamp(0., 1.);
        Some(steps[(fraction * (steps.len() - 1) as f32).round() as usize])
    }

    pub(super) fn hover(&self, pt: Pos2) -> Option<Action> {
        let button = if self.main.contains(pt) {
            self.buttons()
                .find(|(_, r, _)| r.contains(pt))
                .map(|(a, r, _)| (a, r))
        } else if let Some(panel) = self.panel
            && panel.x_range().contains(pt.x)
            && panel.union(self.main).contains(pt)
        {
            self.options(panel).find(|(_, r)| r.contains(pt))
        } else {
            return None;
        };
        Some(button.map(|(a, _)| a).unwrap_or(Action::Inert))
    }
    pub(super) fn hit(&self, pt: Pos2) -> Option<Action> {
        self.hover(pt).map(|a| {
            if self.overlay.selection.enabled(a) {
                a
            } else {
                Action::Inert
            }
        })
    }

    pub(super) fn dimensions(&self, p: &egui::Painter, sel: Rect, label: String) {
        let s = self.overlay.scale;
        let galley = p.layout_no_wrap(label, FontId::proportional(13. * s), Color32::WHITE);
        let x = (sel.left() + 7. * s).min(self.overlay.bounds.right() - galley.size().x - 9. * s);
        let mut at = pos2(x, sel.top() - 8. * s - galley.size().y);
        let label = Rect::from_min_size(at, galley.size());
        if label.top() < 4. * s || (self.above && self.main.intersects(label)) {
            at.y = sel.top() + 7. * s;
            p.rect_filled(
                Rect::from_min_size(at, galley.size()).expand(3. * s),
                4. * s,
                Color32::from_black_alpha(165),
            );
        } else {
            p.galley_with_override_text_color(
                at + vec2(0., s),
                galley.clone(),
                Color32::from_black_alpha(105),
            );
        }
        p.galley(at, galley, Color32::WHITE);
    }

    pub(super) fn paint(&self, p: &egui::Painter, chinese: bool) {
        let s = self.overlay.scale;
        let sel = self.overlay.selection;
        surface(p, self.main, 8., s);
        for (action, rect, divider) in self.buttons() {
            if divider {
                separator(p, rect.left() - GAP * s / 2., rect, s);
            }
            if sel.toolbar_hover == Some(action) && sel.enabled(action) {
                p.rect_filled(
                    rect.shrink(4. * s),
                    6. * s,
                    Color32::from_rgb(237, 240, 242),
                );
            }
            if sel.ui.tooltips && sel.toolbar_hover == Some(action) {
                let at = rect.center() + vec2(0., if self.above { 42. } else { -42. }) * s;
                let name = self.label(action, chinese);
                let reason = match action {
                    Action::Scroll if sel.long_image => {
                        if chinese {
                            " · 已在标注长图"
                        } else {
                            " · Editing long image"
                        }
                    }
                    Action::Scroll if !sel.marks.is_empty() => {
                        if chinese {
                            " · 请在标注前使用"
                        } else {
                            " · Before drawing only"
                        }
                    }
                    Action::Scroll if !sel.enabled(action) && !sel.editing_text() => {
                        if chinese {
                            " · 选区太小"
                        } else {
                            " · Selection too small"
                        }
                    }
                    Action::Host(_)
                    | Action::SaveAs
                    | Action::Pin
                    | Action::Scroll
                    | Action::Undo
                    | Action::Redo
                        if sel.editing_text() =>
                    {
                        if chinese {
                            " · 请先点画布空白处"
                        } else {
                            " · Finish typing first"
                        }
                    }
                    _ => "",
                };
                hint(p, self.overlay.bounds, at, &format!("{name}{reason}"), s);
            }
            let ink = match action {
                _ if !sel.enabled(action) => MUTED,
                Action::Cancel => Color32::from_rgb(248, 82, 82),
                Action::Confirm => GREEN,
                Action::Tool(t) if t == sel.style_tool() => GREEN,
                _ => INK,
            };
            icons::draw(p, action, rect.center(), ink, s);
        }
        if let Some(panel) = self.panel {
            surface(p, panel, 8., s);
            for (action, r) in self.options(panel) {
                self.paint_option(p, action, r, chinese);
            }
        }
    }

    fn paint_slider(&self, p: &egui::Painter, r: Rect, hover: bool) {
        let s = self.overlay.scale;
        let sel = self.overlay.selection;
        let steps = sel.style_tool().size_steps();
        let value = sel.size_value();
        let index = steps.iter().position(|&n| n == value).unwrap_or(0);
        let last = (steps.len() - 1) as f32;
        let (start, end) = self.track(self.panel.unwrap());
        let thumb = start.lerp(end, index as f32 / last);
        let accent = Color32::from_rgb(0, 178, 120);
        let text = sel.style_tool() == Tool::Text;
        for (x, size) in [(r.left() + 8. * s, 11.), (r.right() - 9. * s, 16.)] {
            let at = pos2(x, r.center().y);
            if text {
                p.text(
                    at,
                    egui::Align2::CENTER_CENTER,
                    "A",
                    FontId::proportional(size * s),
                    INK,
                );
            } else {
                p.circle_filled(at, if size < 12. { 1.65 * s } else { 4.6 * s }, INK);
            }
        }
        p.line_segment([start, end], Stroke::new(3. * s, RULE));
        if index > 0 {
            p.line_segment([start, thumb], Stroke::new(3. * s, accent));
        }
        for i in 0..steps.len() {
            if i != index {
                let at = start.lerp(end, i as f32 / last);
                p.circle_filled(at, 2.6 * s, if i < index { accent } else { MUTED });
            }
        }
        if hover {
            p.circle_filled(
                thumb,
                10. * s,
                Color32::from_rgba_unmultiplied(0, 184, 126, 35),
            );
        }
        p.circle_filled(thumb + vec2(0., s), 7. * s, Color32::from_black_alpha(24));
        p.circle(thumb, 6.5 * s, Color32::WHITE, Stroke::new(2. * s, accent));
        let center = pos2(r.right() + VALUE * 0.5 * s, thumb.y);
        let badge = Rect::from_center_size(center, vec2(31., 22.) * s);
        p.rect_filled(
            badge,
            5. * s,
            if hover {
                Color32::from_rgb(219, 247, 235)
            } else {
                Color32::from_rgb(237, 240, 242)
            },
        );
        p.text(
            center,
            egui::Align2::CENTER_CENTER,
            value.to_string(),
            FontId::proportional(13. * s),
            INK,
        );
    }

    fn paint_option(&self, p: &egui::Painter, action: Action, r: Rect, chinese: bool) {
        let s = self.overlay.scale;
        let sel = self.overlay.selection;
        let filled = sel.style_tool().can_fill() && sel.style_filled();
        let hover = sel.toolbar_hover == Some(action);
        if action == Action::SizeSlider {
            self.paint_slider(p, r, hover);
            return;
        }
        if action == Action::ToggleBold {
            let selected = sel.style_font().bold;
            separator(p, r.left() - GAP * s / 2., r, s);
            if selected || hover {
                let bg = if selected {
                    Color32::from_rgb(214, 246, 233)
                } else {
                    Color32::from_gray(237)
                };
                p.rect_filled(r.shrink2(vec2(1., 4.) * s), 5. * s, bg);
            }
            let ink = if selected {
                Color32::from_rgb(0, 124, 83)
            } else {
                INK
            };
            let g = p.layout_no_wrap("B".into(), fonts::id(16. * s, true), ink);
            let pos = r.center() - g.size() / 2.;
            p.galley(pos, g, ink);
            if hover && sel.ui.tooltips {
                let at = pos2(
                    r.center().x,
                    self.main.center().y + if self.above { 42. } else { -42. } * s,
                );
                hint(
                    p,
                    self.overlay.bounds,
                    at,
                    if chinese { "加粗" } else { "Bold" },
                    s,
                );
            }
            return;
        }
        let square = |side| Rect::from_center_size(r.center(), egui::Vec2::splat(side * s));
        if action == Action::SetColor(sel.style_color()) {
            p.rect_stroke(
                square(22.),
                4. * s,
                Stroke::new(1.5 * s, INK),
                StrokeKind::Inside,
            );
        } else if hover {
            p.rect_filled(square(22.), 3. * s, Color32::from_gray(237));
        }
        match action {
            Action::ToggleFill => {
                separator(p, r.left() - GAP * s / 2., r, s);
                let ink = if filled { GREEN } else { MUTED };
                p.rect_stroke(
                    square(15.),
                    1.5 * s,
                    Stroke::new(1.4 * s, ink),
                    StrokeKind::Inside,
                );
                p.rect_filled(square(9.), s, ink);
                if hover && sel.ui.tooltips {
                    let at = pos2(
                        r.center().x,
                        self.main.center().y + if self.above { 42. } else { -42. } * s,
                    );
                    hint(
                        p,
                        self.overlay.bounds,
                        at,
                        if chinese { "实心填充" } else { "Fill" },
                        s,
                    );
                }
            }
            Action::SetColor(i) => {
                if i == PALETTE[0] {
                    separator(p, r.left() - GAP * s / 2., r, s);
                }
                let color = art::COLORS[i];
                p.rect_filled(square(15.), 1.5 * s, color);
                if color == Color32::WHITE {
                    p.rect_stroke(
                        square(15.),
                        1.5 * s,
                        Stroke::new(s, RULE),
                        StrokeKind::Inside,
                    );
                }
            }
            _ => unreachable!(),
        }
    }

    fn label(&self, a: Action, chinese: bool) -> &'static str {
        let (zh, fallback) = match a {
            Action::Tool(Tool::Select) => ("调整选区或标注  1", "Select region or annotation  1"),
            Action::Tool(Tool::Rectangle) => ("矩形  2", "Rectangle  2"),
            Action::Tool(Tool::Ellipse) => ("椭圆  3", "Ellipse  3"),
            Action::Tool(Tool::Arrow) => ("箭头  4", "Arrow  4"),
            Action::Tool(Tool::Pen) => ("画笔  5", "Pen  5"),
            Action::Tool(Tool::Text) => ("文字  6", "Text  6"),
            Action::Tool(Tool::Mosaic) => ("马赛克  7", "Mosaic  7"),
            Action::Tool(Tool::Erase) => ("橡皮  8", "Eraser  8"),
            Action::Scroll => ("滚动长截图", "Scroll capture"),
            Action::Pin => ("钉在屏幕上", "Pin"),
            Action::SaveAs => ("另存为 PNG", "Save as PNG"),
            Action::Host(HostAction::Translate) => ("翻译", "Translate"),
            Action::Host(HostAction::Ocr) => ("提取文字", "OCR"),
            Action::Host(HostAction::Share) => ("分享", "Share"),
            Action::Undo => ("撤销  Z", "Undo  Z"),
            Action::Redo => ("重做  Y", "Redo  Y"),
            Action::Cancel => ("取消截图", "Cancel"),
            Action::Confirm if self.overlay.selection.editing_text() => {
                if self.overlay.selection.preedit.is_empty() {
                    (
                        "点击画布空白处结束文字",
                        "Click outside the text to finish editing",
                    )
                } else {
                    (
                        "请先选词，再点击画布空白处",
                        "Choose a candidate before finishing",
                    )
                }
            }
            Action::Confirm => match self.overlay.target {
                Target::Clipboard => ("复制到剪贴板  Enter", "Copy  Enter"),
                Target::Png => ("返回当前应用  Enter", "Return PNG  Enter"),
                Target::File => ("保存到文件  Enter", "Save  Enter"),
                #[cfg(feature = "standalone")]
                Target::Stdout => ("返回外部调用方  Enter", "Return PNG  Enter"),
            },
            _ => unreachable!(),
        };
        if chinese { zh } else { fallback }
    }
}

fn surface(p: &egui::Painter, rect: Rect, radius: f32, s: f32) {
    let shadow = egui::epaint::Shadow {
        offset: [0, (3. * s).round() as i8],
        blur: (10. * s).round() as u8,
        spread: 0,
        color: Color32::from_black_alpha(62),
    };
    p.add(shadow.as_shape(rect, radius * s));
    p.rect_filled(rect, radius * s, Color32::from_gray(252));
}

fn separator(p: &egui::Painter, x: f32, r: Rect, s: f32) {
    p.vline(x, r.shrink(8. * s).y_range(), Stroke::new(s, RULE));
}

pub(super) fn hint(p: &egui::Painter, bounds: Rect, at: Pos2, text: &str, s: f32) {
    let font = FontId::proportional(13. * s);
    let galley = p.layout_no_wrap(text.into(), font, Color32::WHITE);
    let size = galley.size() + vec2(20., 12.) * s;
    let center = bounds.shrink(4. * s).shrink2(size / 2.).clamp(at);
    let rect = Rect::from_center_size(center, size);
    p.rect_filled(rect, 5. * s, Color32::from_black_alpha(207));
    p.galley(rect.min + vec2(10., 6.) * s, galley, Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Region;

    #[test]
    fn selected_shape_shows_its_own_options_while_select_stays_active() {
        let size = (1200, 800);
        let v = View::new(size, size, false);
        let mut s = Selection::full(size);
        s.action(Action::Tool(Tool::Rectangle));
        s.begin(v, (40., 50.));
        s.drag(v, (300., 220.));
        s.release();
        s.action(Action::Tool(Tool::Select));
        s.begin(v, (120., 50.));
        s.release();
        let o = Overlay::from_size(size, 1., v, &s, Target::Png);
        let bar = Toolbar::new(&o, o.projected(s.region.unwrap()));
        let panel = bar.panel.unwrap();
        let fill = bar
            .options(panel)
            .find(|(a, _)| *a == Action::ToggleFill)
            .unwrap()
            .1
            .center();
        let hit = o.hit((fill.x.into(), fill.y.into())).unwrap();
        assert_eq!(hit, Action::ToggleFill);
        s.action(hit);
        assert!(s.marks[0].filled);
        assert_eq!(s.tool, Tool::Select);
        assert!(!s.filled);
    }

    #[test]
    fn placed_and_hit_in_view_coordinates() {
        for (size, factor) in [((1440, 900), 1.), ((2880, 1800), 2.), ((420, 250), 1.25)] {
            let v = View::new(size, (1440, 900), true);
            for (x, y, width, height) in
                [(50, 0, 350, 100), (1040, 760, 400, 130), (0, 0, 1440, 900)]
            {
                let mut s = Selection::default();
                let region = Region {
                    x,
                    y,
                    width,
                    height,
                };
                s.region = Some(region);
                let overlay = Overlay::from_size(size, factor, v, &s, Target::Png);
                let sel = overlay.projected(region);
                let main = Toolbar::new(&overlay, sel).main;
                if y == 760 {
                    assert!(main.bottom() < sel.top());
                }
                if height == 100 {
                    assert!(main.top() > sel.bottom());
                }
                for (tool, count) in [
                    (Tool::Select, 0),
                    (Tool::Rectangle, 8),
                    (Tool::Ellipse, 8),
                    (Tool::Text, 8),
                    (Tool::Pen, 7),
                    (Tool::Arrow, 7),
                    (Tool::Erase, 1),
                    (Tool::Mosaic, 1),
                ] {
                    s.action(Action::Tool(tool));
                    let overlay = Overlay::from_size(size, factor, v, &s, Target::Png);
                    let bar = Toolbar::new(&overlay, sel);
                    assert_eq!(bar.main, main);
                    assert!(overlay.bounds.contains_rect(main));
                    assert_eq!(bar.hit(main.min), Some(Action::Inert));
                    for (action, r, _) in bar.buttons() {
                        let expected = if !s.enabled(action) {
                            Action::Inert
                        } else {
                            action
                        };
                        assert_eq!(bar.hit(r.center()), Some(expected));
                    }
                    assert_eq!(bar.panel.is_some(), count != 0);
                    if let Some(panel) = bar.panel {
                        assert!(overlay.bounds.contains_rect(panel));
                        assert!(!main.intersects(panel));
                        let gap = panel.center().y
                            + (ROW + ROW_GAP) * overlay.scale / 2.
                                * if bar.above { 1. } else { -1. };
                        assert_eq!(bar.hit(pos2(panel.center().x, gap)), Some(Action::Inert));
                        assert_eq!(bar.options(panel).count(), count);
                        for (action, r) in bar.options(panel) {
                            assert!(panel.contains(r.center()));
                            assert_eq!(bar.hit(r.center()), Some(action));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn sliders_use_the_painted_track_and_clamp_outside_the_panel() {
        for (size, factor) in [((420, 250), 1.), ((1440, 900), 1.), ((3840, 2160), 1.75)] {
            let v = View::new(size, size, false);
            for tool in [
                Tool::Text,
                Tool::Pen,
                Tool::Arrow,
                Tool::Rectangle,
                Tool::Ellipse,
                Tool::Mosaic,
                Tool::Erase,
            ] {
                let mut s = Selection::full(size);
                s.action(Action::Tool(tool));
                let overlay = Overlay::from_size(size, factor, v, &s, Target::Png);
                let bar = Toolbar::new(&overlay, overlay.projected(s.region.unwrap()));
                let panel = bar.panel.unwrap();
                let (a, b) = bar.track(panel);
                let steps = tool.size_steps();
                let last = steps.len() - 1;
                for (i, &value) in steps.iter().enumerate() {
                    let pt = a.lerp(b, i as f32 / last as f32);
                    let p = (pt.x as f64, pt.y as f64);
                    assert_eq!(overlay.hit(p), Some(Action::SizeSlider));
                    assert_eq!(overlay.slider_value(p), Some(value));
                    for offset in [-0.49, 0.49] {
                        let x = a.lerp(b, (i as f32 + offset) / last as f32).x;
                        assert_eq!(bar.slider_value(x), Some(value));
                    }
                }
                assert_eq!(overlay.slider_value((-100., -100.)), Some(steps[0]));
                assert_eq!(overlay.slider_value((10000., 10000.)), Some(steps[last]));
                let value_label = (b.x + (END_CAP + VALUE / 2.) * overlay.scale, b.y);
                assert_eq!(bar.hit(value_label.into()), Some(Action::Inert));
            }
        }
    }

    #[test]
    fn actions_stay_bound_to_the_request() {
        let size = (1440, 900);
        let v = View::new(size, size, false);
        let mut s = Selection::default();
        s.actions.push(HostAction::Ocr);
        s.features = Some(crate::LocalFeatures::default());
        s.begin(v, (100., 100.));
        s.drag(v, (1100., 650.));
        s.release();
        let overlay = Overlay::from_size(size, 1., v, &s, Target::Png);
        let bar = Toolbar::new(&overlay, overlay.projected(s.region.unwrap()));
        for a in [
            Action::Host(HostAction::Ocr),
            Action::Pin,
            Action::SaveAs,
            Action::Scroll,
        ] {
            let point = bar
                .buttons()
                .find(|(action, _, _)| *action == a)
                .unwrap()
                .1
                .center();
            assert_eq!(bar.hit(point), Some(a));
        }
        assert!(
            !bar.buttons()
                .any(|(a, _, _)| a == Action::Host(HostAction::Share))
        );
        let width = bar.main.width();
        s.action(Action::Tool(Tool::Text));
        s.begin(v, (160., 180.));
        let overlay = Overlay::from_size(size, 1., v, &s, Target::Png);
        let bar = Toolbar::new(&overlay, overlay.projected(s.region.unwrap()));
        assert_eq!(bar.main.width(), width);
        for (a, r, _) in bar.buttons().filter(|(a, _, _)| {
            matches!(
                a,
                Action::Host(_) | Action::Pin | Action::SaveAs | Action::Scroll
            )
        }) {
            assert_eq!(bar.hover(r.center()), Some(a));
            assert_eq!(bar.hit(r.center()), Some(Action::Inert));
        }
    }

    #[test]
    fn local_tools_are_hidden_only_when_unavailable_or_disabled() {
        let mut s = Selection::full((48, 70));
        for a in [Action::Scroll, Action::Pin, Action::SaveAs] {
            assert!(!s.visible(a) && !s.enabled(a));
        }
        s.features = Some(crate::LocalFeatures {
            pin: false,
            ..Default::default()
        });
        assert!(!s.visible(Action::Pin));
        assert!(s.enabled(Action::SaveAs));
        assert!(s.visible(Action::Scroll) && !s.enabled(Action::Scroll));
        let before = width(&s);
        s.region.as_mut().unwrap().width = 100;
        s.region.as_mut().unwrap().height = 100;
        assert!(s.enabled(Action::Scroll));
        s.long_image = true;
        assert!(!s.enabled(Action::Scroll));
        assert_eq!(width(&s), before);
    }

    #[test]
    fn optional_groups_collapse_and_hit_correctly_at_any_scale() {
        let optional = [
            Action::Host(HostAction::Translate),
            Action::Host(HostAction::Ocr),
            Action::Scroll,
            Action::SaveAs,
            Action::Pin,
            Action::Host(HostAction::Share),
        ];
        for mask in 0..64u32 {
            let has = |bit: u32| mask & (1 << bit) != 0;
            for (size, dpi) in [((420, 250), 1.25), ((1920, 1080), 1.75)] {
                let mut s = Selection::full(size);
                s.features = Some(crate::LocalFeatures {
                    scroll: has(2),
                    save_as: has(3),
                    pin: has(4),
                });
                for (i, &a) in optional.iter().enumerate() {
                    if let Action::Host(host) = a
                        && has(i as u32)
                    {
                        s.actions.push(host);
                    }
                }
                let view = View::new(size, size, false);
                let overlay = Overlay::from_size(size, dpi, view, &s, Target::Clipboard);
                let bar = Toolbar::new(&overlay, overlay.projected(s.region.unwrap()));
                assert!(overlay.bounds.contains_rect(bar.main));
                let count = 12 + mask.count_ones() as usize;
                let dividers = if mask & 7 == 0 { 2 } else { 3 };
                assert_eq!(bar.buttons().count(), count);
                assert_eq!(bar.buttons().filter(|(_, _, d)| *d).count(), dividers);
                assert_eq!(
                    overlay.toolbar_width,
                    2. * PAD + count as f32 * BUTTON + dividers as f32 * GAP
                );
                for (i, &a) in optional.iter().enumerate() {
                    assert_eq!(bar.buttons().any(|(b, _, _)| b == a), has(i as u32));
                }
                for (action, rect, divider) in bar.buttons() {
                    assert_eq!(bar.hover(rect.center()), Some(action));
                    assert_eq!(
                        bar.hit(rect.center()),
                        Some(if s.enabled(action) {
                            action
                        } else {
                            Action::Inert
                        })
                    );
                    if divider {
                        assert_eq!(
                            bar.hit(rect.left_center() - vec2(GAP * overlay.scale / 2., 0.)),
                            Some(Action::Inert)
                        );
                    }
                }
            }
        }
    }
}
