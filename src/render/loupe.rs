use super::*;
use egui::{Align2, Mesh, Shape};
use std::cell::Cell;

const COLS: i32 = 19;
const ROWS: i32 = 11;
const CELL: f32 = 8.;
const WIDTH: f32 = 168.;
const HEIGHT: f32 = 148.;

// 右、下边界属于留白，不能夹到末像素。
fn pixel_index(value: f64, limit: u32) -> Option<u32> {
    (0.0..f64::from(limit))
        .contains(&value)
        .then_some(value as u32)
}

// 仅借用本次冻结的底图，指针和取色都使用原图的左上角像素坐标。
pub(super) struct Loupe<'a> {
    frame: &'a RgbaImage,
    center: (u32, u32),
    rect: Rect,
    scale: f32,
    pickable: bool,
    format: ColorFormat,
    reticle: Option<Pos2>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ColorFormat {
    #[default]
    Hex,
    Rgb,
}

impl ColorFormat {
    fn format(self, [r, g, b]: [u8; 3]) -> String {
        match self {
            Self::Hex => format!("#{r:02X}{g:02X}{b:02X}"),
            Self::Rgb => format!("rgb({r}, {g}, {b})"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ColorKey {
    Copy,
    Shift,
}

impl ColorKey {
    pub(crate) fn parse(key: &str) -> Option<Self> {
        match key {
            "c" | "C" => Some(Self::Copy),
            "shift" => Some(Self::Shift),
            _ => None,
        }
    }
}

pub(crate) fn nudge_direction(key: &str) -> Option<Point> {
    match key {
        "w" | "W" => Some((0., -1.)),
        "a" | "A" => Some((-1., 0.)),
        "s" | "S" => Some((0., 1.)),
        "d" | "D" => Some((1., 0.)),
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct Sample {
    format: ColorFormat,
    rgb: [u8; 3],
}

#[derive(Clone, Copy)]
enum Aim {
    Hover { origin: Point, point: Point },
    Drag { offset: Point },
}

// 每屏独立记录已提交颜色与键盘微调位置，不持有底图或窗口引用。
#[derive(Default)]
pub(crate) struct ColorPicker {
    aim: Cell<Option<Aim>>,
    format: Cell<ColorFormat>,
    shown: Cell<Option<Sample>>,
    held: Cell<Option<(ColorKey, Sample)>>,
}

impl ColorPicker {
    pub(crate) fn preview<'a>(
        &self,
        mut overlay: Overlay<'a>,
        frame: &'a RgbaImage,
        raw: Point,
    ) -> Overlay<'a> {
        let point = self.canvas_point(raw);
        if !overlay.inactive
            && overlay.selection.framing()
            && overlay.hit(raw).is_none()
            && frame.dimensions() == overlay.view.image
            && let Some(center) = overlay.image_pixel(point)
            && let Some((rect, scale)) = placement(
                overlay.bounds,
                overlay.bounds.clamp(pos(point)),
                overlay.display_scale,
            )
        {
            // 微调手柄时，鼠标热区不一定在边线上。画布准星与镜内中心使用同一个原图像素。
            let reticle = (point != raw).then(|| {
                let (x, y) = center;
                pos(overlay.view.project_point((x as f64 + 0.5, y as f64 + 0.5)))
            });
            overlay.loupe = Some(Loupe {
                frame,
                center,
                rect,
                scale,
                pickable: !overlay.selection.dragging(),
                format: self.format.get(),
                reticle,
            });
        }
        overlay
    }

    // 框选前的微调只确定起点。拖动中产生的偏移则跟随实际鼠标，直到松手。
    pub(crate) fn canvas_point(&self, raw: Point) -> Point {
        match self.aim.get() {
            Some(Aim::Drag { offset }) => (raw.0 + offset.0, raw.1 + offset.1),
            Some(Aim::Hover { origin, point }) if origin == raw => point,
            Some(Aim::Hover { .. }) => {
                self.aim.set(None);
                raw
            }
            None => raw,
        }
    }

    // 按下和松开都只用真实鼠标命中工具栏。松开时先取画布终点，再清理微调，不等下一帧。
    pub(crate) fn button_input(
        &self,
        overlay: &Overlay<'_>,
        raw: Point,
        pressed: bool,
    ) -> (Option<Action>, Point) {
        let hit = overlay.hit(raw);
        let framing = hit.is_none() && overlay.selection.framing();
        let point = if framing { self.canvas_point(raw) } else { raw };
        if !pressed || !framing {
            self.clear();
        }
        (hit, point)
    }

    pub(crate) fn nudge(
        &self,
        selection: &mut Selection,
        view: View,
        raw: Point,
        delta: Point,
    ) -> Option<Point> {
        if !selection.framing() || (!selection.dragging() && self.shown.get().is_none()) {
            return None;
        }
        let at = view.pixel(self.canvas_point(raw))?;
        let point = view.project_point(selection.nudge_point(at, delta, view.image));
        self.cancel_key();
        if selection.dragging() {
            self.aim.set(Some(Aim::Drag {
                offset: (point.0 - raw.0, point.1 - raw.1),
            }));
            selection.drag(view, point);
        } else {
            self.aim.set(Some(Aim::Hover { origin: raw, point }));
        }
        Some(point)
    }

    pub(crate) fn presented(&self, overlay: &Overlay<'_>) {
        if let Some(sample) = overlay.pickable_sample() {
            self.shown.set(Some(sample));
        } else {
            self.hide(overlay.selection);
        }
    }

    pub(crate) fn hide(&self, selection: &Selection) {
        if selection.dragging() && selection.framing() {
            // 放大镜临时隐藏或指针越界时，拖动仍在进行，不能撤销已生效的位移。
            self.shown.set(None);
            self.cancel_key();
        } else {
            self.clear();
        }
    }

    pub(crate) fn clear(&self) {
        self.aim.set(None);
        self.shown.set(None);
        self.cancel_key();
    }

    pub(crate) fn cancel_key(&self) {
        self.held.set(None);
    }

    // 按下时锁定当时看到的颜色，松开同一个键时才允许交付。其间可被取消打断。
    pub(crate) fn key(&self, key: ColorKey, pressed: bool, blocked: bool) -> Option<String> {
        if blocked {
            self.cancel_key();
        } else if pressed {
            self.held.set(self.shown.get().map(|color| (key, color)));
        } else if let Some((held, sample)) = self.held.take()
            && held == key
        {
            match key {
                ColorKey::Copy => return Some(sample.format.format(sample.rgb)),
                ColorKey::Shift => self.format.set(match self.format.get() {
                    ColorFormat::Hex => ColorFormat::Rgb,
                    ColorFormat::Rgb => ColorFormat::Hex,
                }),
            }
        }
        None
    }
}

impl<'a> Overlay<'a> {
    fn image_pixel(&self, point: Point) -> Option<(u32, u32)> {
        let (x, y) = self.selection.framing_pixel(self.view.pixel(point)?);
        Some((
            pixel_index(x, self.view.image.0)?,
            pixel_index(y, self.view.image.1)?,
        ))
    }

    #[cfg(any(not(target_os = "macos"), feature = "standalone"))]
    pub(crate) fn over_image(&self, point: Point) -> bool {
        self.image_pixel(point).is_some()
    }

    #[cfg(test)]
    pub(crate) fn with_loupe(self, frame: &'a RgbaImage, point: Point) -> Self {
        ColorPicker::default().preview(self, frame, point)
    }

    fn pickable_sample(&self) -> Option<Sample> {
        self.loupe.as_ref().filter(|l| l.pickable).map(|l| Sample {
            format: l.format,
            rgb: l.sample(),
        })
    }

    #[cfg(test)]
    fn picked_color(&self, key: &str) -> Option<String> {
        let picker = ColorPicker::default();
        picker.presented(self);
        let key = ColorKey::parse(key)?;
        assert_eq!(picker.key(key, true, false), None);
        picker.key(key, false, false)
    }
}

fn placement(bounds: Rect, point: Pos2, scale: f32) -> Option<(Rect, f32)> {
    if !bounds.contains(point) {
        return None;
    }
    // 与工具栏长度无关。窄窗口仅在两侧都放不下时缩小，并给光标留出空隙。
    let available_x = (point.x - bounds.left()).max(bounds.right() - point.x);
    let available_y = (point.y - bounds.top()).max(bounds.bottom() - point.y);
    let scale = scale
        .min(bounds.width() / (WIDTH + 16.))
        .min(bounds.height() / (HEIGHT + 16.))
        .min((available_x / (WIDTH + 25.)).max(available_y / (HEIGHT + 25.)));
    if scale < 0.65 {
        return None;
    }
    let area = bounds.shrink(6. * scale);
    let size = vec2(WIDTH, HEIGHT) * scale;
    let side = |at: f32, lo: f32, hi: f32, len: f32| {
        let gap = 18. * scale;
        if at + gap + len <= hi {
            at + gap
        } else if at - gap - len >= lo {
            at - gap - len
        } else {
            (at - len / 2.).clamp(lo, hi - len)
        }
    };
    let origin = pos2(
        side(point.x, area.left(), area.right(), size.x),
        side(point.y, area.top(), area.bottom(), size.y),
    );
    let rect = Rect::from_min_size(origin, size);
    (!rect.expand(3. * scale).contains(point)).then_some((rect, scale))
}

impl Loupe<'_> {
    fn sample(&self) -> [u8; 3] {
        let [r, g, b, _] = self.frame.get_pixel(self.center.0, self.center.1).0;
        [r, g, b]
    }

    pub(super) fn paint(&self, p: &egui::Painter) {
        let s = self.scale;
        let xy = |x, y| self.rect.min + vec2(x, y) * s;
        let dark = Color32::from_rgb(26, 30, 37);
        if let Some(at) = self.reticle {
            for (width, color) in [(3., Color32::BLACK), (1., Color32::WHITE)] {
                for dir in [vec2(1., 0.), vec2(-1., 0.), vec2(0., 1.), vec2(0., -1.)] {
                    p.line_segment(
                        [at + dir * 2. * s, at + dir * 8. * s],
                        Stroke::new(width * s, color),
                    );
                }
            }
        }
        p.rect_filled(
            self.rect.translate(vec2(0., 2.) * s).expand(s),
            10. * s,
            Color32::from_black_alpha(65),
        );
        p.rect(
            self.rect,
            9. * s,
            dark,
            Stroke::new(s, Color32::from_white_alpha(85)),
            StrokeKind::Inside,
        );
        let mut mesh = Mesh::default();
        for j in 0..ROWS {
            for i in 0..COLS {
                let x = self.center.0 as i32 + i - COLS / 2;
                let y = self.center.1 as i32 + j - ROWS / 2;
                if let Some(pixel) = self.frame.get_pixel_checked(x as u32, y as u32) {
                    let [r, g, b, _] = pixel.0;
                    let rect = Rect::from_min_size(
                        xy(8. + i as f32 * CELL, 8. + j as f32 * CELL),
                        vec2(CELL, CELL) * s,
                    );
                    mesh.add_colored_rect(rect, Color32::from_rgb(r, g, b));
                }
            }
        }
        p.add(Shape::mesh(mesh));
        // 网格线落在格子边界上；中心的原色不被准星和网格覆盖。
        let grid = Stroke::new((0.6 * s).max(1.), Color32::from_black_alpha(38));
        for i in 1..COLS {
            let x = 8. + i as f32 * CELL;
            p.line_segment([xy(x, 8.), xy(x, 96.)], grid);
        }
        for j in 1..ROWS {
            let y = 8. + j as f32 * CELL;
            p.line_segment([xy(8., y), xy(160., y)], grid);
        }
        let center = xy(WIDTH / 2., 52.);
        let cell = Rect::from_center_size(center, vec2(CELL, CELL) * s);
        for (width, color) in [(3., Color32::BLACK), (1., Color32::WHITE)] {
            let stroke = Stroke::new(width * s, color);
            p.rect_stroke(cell, 0., stroke, StrokeKind::Middle);
            for dir in [vec2(1., 0.), vec2(-1., 0.), vec2(0., 1.), vec2(0., -1.)] {
                p.line_segment([center + dir * 6. * s, center + dir * 18. * s], stroke);
            }
        }
        let mono = FontId::monospace(12. * s);
        let muted = Color32::from_rgb(184, 197, 211);
        let (x, y) = self.center;
        p.text(
            xy(10., 109.),
            Align2::LEFT_CENTER,
            format!("({x}, {y})"),
            mono.clone(),
            muted,
        );
        let [r, g, b] = self.sample();
        p.rect(
            Rect::from_min_size(xy(10., 122.), vec2(15., 15.) * s),
            3. * s,
            Color32::from_rgb(r, g, b),
            Stroke::new(s, muted),
            StrokeKind::Inside,
        );
        p.text(
            xy(31., 130.),
            Align2::LEFT_CENTER,
            self.format.format([r, g, b]),
            FontId::monospace(if self.format == ColorFormat::Hex {
                14. * s
            } else {
                9.5 * s
            }),
            Color32::WHITE,
        );
        if self.pickable {
            let at = xy(150., 130.);
            p.rect_filled(
                Rect::from_center_size(at, vec2(17., 16.) * s),
                3. * s,
                Color32::from_rgb(57, 65, 78),
            );
            p.text(at, Align2::CENTER_CENTER, "C", mono, Color32::WHITE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Action;

    #[test]
    fn flips_inside_all_corners_and_never_covers_cursor() {
        let bounds = Rect::from_min_size(Pos2::ZERO, vec2(800., 600.));
        for s in [1., 1.25, 2.] {
            for x in [0., 400., 799.] {
                for y in [0., 300., 599.] {
                    let p = pos2(x, y);
                    let (rect, _) = placement(bounds, p, s).unwrap();
                    assert!(bounds.contains_rect(rect) && !rect.contains(p));
                    assert!(if x == 799. {
                        rect.right() < x
                    } else {
                        rect.left() > x
                    });
                }
            }
        }
        assert!(
            placement(
                Rect::from_min_size(Pos2::ZERO, vec2(90., 110.)),
                pos2(45., 55.),
                1.
            )
            .is_none()
        );
    }

    #[test]
    fn fractional_view_maps_exact_boundaries_without_rounding_subpixels() {
        for (image, window, column) in [
            ((1024, 768), (1100, 740), 128),
            ((1920, 1080), (1000, 740), 1008),
            ((3840, 2160), (1000, 740), 2016),
        ] {
            for transpose in [false, true] {
                let axes = |(x, y)| if transpose { (y, x) } else { (x, y) };
                let row = image.1 / 2;
                let image = axes(image);
                let window = axes(window);
                let mut frame = RgbaImage::new(image.0, image.1);
                let sel = Selection::full(image);
                let v = View::new(window, image, true);
                let (x, y) = axes((column, row));
                let (dx, dy) = axes((1, 0));
                frame.put_pixel(x - dx, y - dy, image::Rgba([255, 0, 0, 255]));
                frame.put_pixel(x, y, image::Rgba([0, 190, 124, 255]));
                let point = v.project(x, y);
                let pick = |p| {
                    Overlay::from_size(window, 1., v, &sel, Target::Png)
                        .with_loupe(&frame, p)
                        .picked_color("c")
                };
                assert_eq!(
                    pick(point).as_deref(),
                    Some("#00BE7C"),
                    "{image:?} {point:?}"
                );
                let before =
                    v.project_point((x as f64 - dx as f64 * 0.001, y as f64 - dy as f64 * 0.001));
                assert_eq!(pick(before).as_deref(), Some("#FF0000"));
                assert_eq!(pick(v.project(image.0, y)), None);
                assert_eq!(pick(v.project(x, image.1)), None);
            }
        }
    }

    #[test]
    fn sample_uses_image_pixels_and_rejects_letterboxing() {
        let mut frame = RgbaImage::new(320, 160);
        frame.put_pixel(319, 159, image::Rgba([0, 190, 124, 255]));
        let sel = Selection::full(frame.dimensions());
        let v = View::new((800, 600), frame.dimensions(), true);
        let at = |point| {
            Overlay::from_size((800, 600), 1., v, &sel, Target::Png).with_loupe(&frame, point)
        };
        for point in [
            (-0.1, 100.),
            (12., 99.),
            (800., 380.),
            (12., 500.),
            (f64::NAN, 0.),
        ] {
            assert!(at(point).loupe.is_none());
        }
        let o = at((799.9, 499.9));
        assert_eq!(o.loupe.as_ref().unwrap().center, (319, 159));
        assert_eq!(o.picked_color("c").as_deref(), Some("#00BE7C"));
        assert_eq!(o.picked_color("h"), None);
        assert_eq!(o.picked_color("r"), None);
    }

    #[test]
    fn narrow_window_and_toolbar_do_not_change_color_or_enable_hidden_picks() {
        let size = (400, 300);
        let frame = RgbaImage::from_pixel(400, 300, image::Rgba([2, 11, 255, 255]));
        let mut s = Selection::full(size);
        s.features = Some(crate::LocalFeatures::default());
        s.actions = vec![
            crate::HostAction::Ocr,
            crate::HostAction::Translate,
            crate::HostAction::Share,
        ];
        let view = View::new(size, size, false);
        let plain = || Overlay::from_size(size, 1., view, &s, Target::Png);
        assert!(plain().picked_color("c").is_none());
        let shown = plain().with_loupe(&frame, (200., 150.));
        assert_eq!(shown.picked_color("c").as_deref(), Some("#020BFF"));
        let mut inactive = plain();
        inactive.inactive = true;
        assert!(
            inactive
                .with_loupe(&frame, (200., 150.))
                .picked_color("c")
                .is_none()
        );
        let at = (200., 280.);
        assert!(plain().hit(at).is_some());
        assert!(plain().with_loupe(&frame, at).loupe.is_none());
    }

    #[test]
    fn picker_uses_last_submitted_frame_and_freezes_it_until_key_up() {
        let size = (800, 600);
        let mut frame = RgbaImage::new(800, 600);
        frame.put_pixel(381, 190, image::Rgba([254, 55, 55, 255]));
        frame.put_pixel(382, 190, image::Rgba([55, 55, 254, 255]));
        let s = Selection::default();
        let view = View::new(size, size, false);
        let preview =
            |x| Overlay::from_size(size, 1., view, &s, Target::Png).with_loupe(&frame, (x, 190.));
        let picker = ColorPicker::default();
        let key = ColorKey::Copy;
        let a = preview(381.);
        assert!(picker.key(key, true, false).is_none());
        picker.presented(&a);
        assert!(picker.key(key, false, false).is_none()); // 没显示过就按下，不能补交
        let b = preview(382.); // 指针已移动，尚未提交新画面
        assert!(picker.key(key, true, false).is_none());
        picker.presented(&b);
        assert_eq!(picker.key(key, false, false).as_deref(), Some("#FE3737"));
        assert!(picker.key(key, false, false).is_none());
        picker.key(ColorKey::Shift, true, false);
        picker.key(ColorKey::Shift, false, false);
        // 切换格式但还没有提交新画面时，仍复制显示中的 HEX。
        picker.key(key, true, false);
        assert_eq!(picker.key(key, false, false).as_deref(), Some("#3737FE"));
        let next = picker.preview(
            Overlay::from_size(size, 1., view, &s, Target::Png),
            &frame,
            (382., 190.),
        );
        picker.presented(&next);
        picker.key(key, true, false);
        assert_eq!(
            picker.key(key, false, false).as_deref(),
            Some("rgb(55, 55, 254)")
        );
    }

    #[test]
    fn cancel_or_hidden_preview_invalidates_pending_pick() {
        let size = (800, 600);
        let frame = RgbaImage::new(800, 600);
        let s = Selection::default();
        let v = View::new(size, size, false);
        let plain = || Overlay::from_size(size, 1., v, &s, Target::Png);
        let picker = ColorPicker::default();
        let shown = plain().with_loupe(&frame, (110., 180.));
        for key in [ColorKey::Copy, ColorKey::Shift] {
            picker.presented(&shown);
            picker.key(key, true, true);
            assert!(picker.key(key, false, false).is_none());
            picker.key(key, true, false);
            assert!(picker.key(key, false, true).is_none());
            picker.key(key, true, false);
            picker.cancel_key();
            assert!(picker.key(key, false, false).is_none());
            picker.key(key, true, false);
            picker.presented(&plain());
            picker.presented(&shown);
            assert!(picker.key(key, false, false).is_none());
        }
    }

    #[test]
    fn shift_chords_do_not_toggle_and_annotations_keep_shortcuts() {
        let frame = RgbaImage::from_pixel(800, 600, image::Rgba([17, 34, 51, 255]));
        let view = View::new(frame.dimensions(), frame.dimensions(), false);
        let picker = ColorPicker::default();
        let mut s = Selection::default();
        let present = |s: &Selection| {
            let overlay = picker.preview(
                Overlay::from_size(view.image, 1., view, s, Target::Png),
                &frame,
                (230., 180.),
            );
            picker.presented(&overlay);
            overlay.loupe.is_some()
        };
        assert!(present(&s));
        picker.key(ColorKey::Shift, true, false);
        picker.key(ColorKey::Copy, true, true);
        assert!(picker.key(ColorKey::Shift, false, false).is_none());
        assert!(present(&s));
        picker.key(ColorKey::Copy, true, false);
        assert_eq!(
            picker.key(ColorKey::Copy, false, false).as_deref(),
            Some("#112233")
        );
        s.begin(view, (50., 60.));
        s.drag(view, (560., 440.));
        s.release();
        assert!(!s.framing() && !present(&s));
        s.action(Action::Tool(Tool::Arrow));
        let old = (s.color, s.size_value());
        for key in ["c", "w"] {
            s.action(Action::shortcut(key, false).unwrap());
        }
        assert_ne!(s.color, old.0);
        assert_ne!(s.size_value(), old.1);
        s.begin(view, (110., 180.));
        s.drag(view, (360., 180.));
        assert!(!present(&s));
        s.release();
        s.begin(view, (230., 180.));
        assert!(!present(&s));
        s.release();
        s.begin(view, (360., 180.));
        assert!(!present(&s));
    }

    #[test]
    fn portal_keyboard_aim_cannot_click_confirm_or_share() {
        let size = (800, 600);
        let frame = RgbaImage::new(size.0, size.1);
        let v = View::new(size, size, true);
        for (x, action) in [
            (761., Action::Confirm),
            (667., Action::Host(crate::HostAction::Share)),
        ] {
            for redraw in [false, true] {
                let mut s = Selection::full(size);
                s.actions = vec![crate::HostAction::Share];
                let picker = ColorPicker::default();
                let raw = (x, 543.);
                let button = (x, 544.);
                let present = |s: &Selection| {
                    let o = picker.preview(
                        Overlay::from_size(size, 1., v, s, Target::Png),
                        &frame,
                        raw,
                    );
                    picker.presented(&o);
                    o.loupe.map(|lens| lens.center)
                };
                assert_eq!(present(&s), Some((x as u32, 543)));
                let aimed = picker.nudge(&mut s, v, raw, (0., 1.)).unwrap();
                let overlay = Overlay::from_size(size, 1., v, &s, Target::Png);
                assert_eq!(overlay.hit(raw), None);
                assert_eq!(overlay.hit(aimed), Some(action));
                if redraw {
                    assert_eq!(present(&s), Some((x as u32, 544)));
                }
                // 准星与按钮重叠，真实鼠标在按钮上方。按下和松开都只能落在画布。
                assert_eq!(picker.button_input(&overlay, raw, true), (None, aimed));
                assert_eq!(picker.button_input(&overlay, raw, false), (None, aimed));
                assert_eq!(picker.canvas_point(raw), raw);
                // 真实点击按钮仍然有效，移出后松开则不能命中原按钮。
                assert_eq!(picker.button_input(&overlay, button, true).0, Some(action));
                assert_eq!(picker.button_input(&overlay, button, false).0, Some(action));
                assert_eq!(picker.button_input(&overlay, button, true).0, Some(action));
                assert_eq!(picker.button_input(&overlay, raw, false).0, None);
            }
        }
    }

    #[test]
    fn keyboard_shrink_never_snaps_a_drag_to_a_window() {
        use crate::editor::Region;
        let v = View::new((800, 600), (800, 600), false);
        let window = Region {
            x: 100,
            y: 60,
            width: 640,
            height: 470,
        };
        for (from, to, key) in [
            ((210., 160.), (211., 300.), "a"),
            ((211., 300.), (210., 160.), "d"),
            ((210., 160.), (350., 161.), "w"),
            ((350., 161.), (210., 160.), "s"),
            ((210., 160.), (211., 161.), "a"),
        ] {
            let mut s = Selection::default();
            s.hover = Some(window);
            s.begin(v, from);
            s.drag(v, to);
            let before = s.region.unwrap();
            let picker = ColorPicker::default();
            picker
                .nudge(&mut s, v, to, nudge_direction(key).unwrap())
                .unwrap();
            let (_, end) = picker.button_input(
                &Overlay::from_size(v.image, 1., v, &s, Target::Png),
                to,
                false,
            );
            s.drag(v, end);
            s.release();
            assert_eq!(s.confirmed(), Some(before), "{from:?} → {to:?} / {key}");
        }
    }

    #[test]
    fn keyboard_start_pixel_is_included_in_all_four_directions() {
        let size = (800, 600);
        let frame = RgbaImage::new(size.0, size.1);
        let v = View::new(size, size, false);
        for end in [(210., 140.), (440., 350.), (210., 350.), (440., 140.)] {
            let raw = (300., 191.);
            let picker = ColorPicker::default();
            let mut s = Selection::default();
            picker.presented(&picker.preview(
                Overlay::from_size(size, 1., v, &s, Target::Png),
                &frame,
                raw,
            ));
            picker.nudge(&mut s, v, raw, (1., 0.)).unwrap();
            let shown = picker.preview(
                Overlay::from_size(size, 1., v, &s, Target::Png),
                &frame,
                raw,
            );
            assert_eq!(shown.loupe.as_ref().unwrap().center, (301, 191));
            let (hit, at) = picker.button_input(&shown, raw, true);
            assert_eq!(hit, None);
            s.begin(v, at);
            s.drag(v, picker.canvas_point(end));
            s.release();
            assert!(s.confirmed().unwrap().contains((301., 191.)), "{end:?}");
        }
    }

    #[test]
    fn keyboard_hover_yields_to_mouse_and_clear_cancels_drag_offset() {
        let size = (800, 600);
        let v = View::new(size, size, false);
        let frame = RgbaImage::new(size.0, size.1);
        let mut s = Selection::default();
        let picker = ColorPicker::default();
        let raw = (300., 190.);
        picker.presented(&picker.preview(
            Overlay::from_size(size, 1., v, &s, Target::Png),
            &frame,
            raw,
        ));
        picker.nudge(&mut s, v, raw, (1., 0.)).unwrap();
        let moved = (300., 190.25);
        assert_eq!(picker.canvas_point(moved), moved);
        assert_eq!(picker.canvas_point(raw), raw);
        picker.nudge(&mut s, v, raw, (1., 0.)).unwrap();
        picker.key(ColorKey::Copy, true, false);
        picker.hide(&s);
        assert_eq!(picker.canvas_point(raw), raw);
        assert!(picker.key(ColorKey::Copy, false, false).is_none());
        assert!(picker.nudge(&mut s, v, raw, (1., 0.)).is_none());

        s.begin(v, (120., 80.));
        s.drag(v, raw);
        picker.nudge(&mut s, v, raw, (1., 0.)).unwrap();
        picker.hide(&s);
        assert_eq!(picker.canvas_point(moved), (301., 190.25));
        picker.clear();
        assert_eq!(picker.canvas_point(moved), moved);
    }

    #[test]
    fn keyboard_drag_keeps_its_adjustment_on_mouse_motion() {
        let v = View::new((800, 600), (800, 600), false);
        for resize in [true, false] {
            let mut s = Selection::default();
            let picker = ColorPicker::default();
            let raw = (500., 220.);
            s.begin(v, (100., 100.));
            if resize {
                s.drag(v, (500., 400.));
                s.release();
                s.begin(v, raw);
            } else {
                s.drag(v, raw);
            }
            for _ in 0..3 {
                picker.nudge(&mut s, v, raw, (1., 0.)).unwrap();
            }
            assert_eq!(s.region.unwrap().width, 403);
            picker.presented(&Overlay::from_size((90, 110), 1., v, &s, Target::Png));
            s.drag(v, picker.canvas_point((500., 221.)));
            assert_eq!(s.region.unwrap().width, 403);
            let end = (502., 221.);
            let (hit, point) = picker.button_input(
                &Overlay::from_size(v.image, 1., v, &s, Target::Png),
                end,
                false,
            );
            assert_eq!(hit, None);
            s.drag(v, point);
            s.release();
            assert_eq!(s.confirmed().unwrap().width, 405);
            assert_eq!(picker.canvas_point(end), end);
        }
    }

    #[test]
    fn keyboard_new_drag_steps_back_from_clipped_edge_immediately() {
        let v = View::new((800, 600), (800, 600), false);
        for (end, key, expected) in [
            ((850., 230.), "a", (699, 130)),
            ((-50., 230.), "d", (99, 130)),
            ((230., 630.), "w", (130, 499)),
            ((230., -30.), "s", (130, 99)),
        ] {
            let mut s = Selection::default();
            s.begin(v, (100., 100.));
            s.drag(v, end);
            let picker = ColorPicker::default();
            picker
                .nudge(&mut s, v, end, nudge_direction(key).unwrap())
                .unwrap();
            let r = s.region.unwrap();
            assert_eq!((r.width, r.height), expected);
        }
    }

    #[test]
    fn keyboard_aim_is_in_image_pixels_and_applies_to_both_mouse_endpoints() {
        let size = (800, 600);
        let frame = RgbaImage::new(1600, 1200);
        let v = View::new(size, frame.dimensions(), true);
        let mut s = Selection::default();
        let picker = ColorPicker::default();
        let start = (120., 160.);
        let preview = |sel: &Selection, raw| {
            let o = picker.preview(
                Overlay::from_size(size, 1., v, sel, Target::Png),
                &frame,
                raw,
            );
            picker.presented(&o);
            o.loupe.as_ref().map(|l| l.center)
        };
        assert_eq!(preview(&s, start), Some((240, 320)));
        picker.nudge(&mut s, v, start, nudge_direction("d").unwrap());
        picker.nudge(&mut s, v, start, nudge_direction("w").unwrap());
        assert_eq!(preview(&s, start), Some((241, 319)));
        s.begin(v, picker.canvas_point(start));
        let end = (310., 280.);
        s.drag(v, picker.canvas_point(end));
        assert_eq!(preview(&s, end), Some((619, 559)));
        picker.nudge(&mut s, v, end, nudge_direction("a").unwrap());
        picker.nudge(&mut s, v, end, nudge_direction("s").unwrap());
        assert_eq!(preview(&s, end), Some((618, 560)));
        s.drag(v, picker.canvas_point(end));
        s.release();
        assert_eq!(
            s.confirmed().unwrap(),
            crate::editor::Region {
                x: 241,
                y: 319,
                width: 378,
                height: 242
            }
        );
        assert_eq!(preview(&s, end), None);
        assert_eq!(picker.canvas_point(end), end);
        assert!(picker.nudge(&mut s, v, end, (1., 0.)).is_none());
    }

    #[test]
    fn fractional_keyboard_start_matches_the_pixel_displayed() {
        let frame = RgbaImage::new(1024, 768);
        let size = (1100, 740);
        let view = View::new(size, frame.dimensions(), true);
        let mut sel = Selection::default();
        let raw = view.project(127, 384);
        let picker = ColorPicker::default();
        let overlay = || Overlay::from_size(size, 1., view, &sel, Target::Png);
        picker.presented(&picker.preview(overlay(), &frame, raw));
        let at = picker.nudge(&mut sel, view, raw, (1., 0.)).unwrap();
        let shown = picker.preview(
            Overlay::from_size(size, 1., view, &sel, Target::Png),
            &frame,
            raw,
        );
        let expected = shown.loupe.as_ref().unwrap().center;
        assert_eq!(expected, (128, 384));
        sel.begin(view, at);
        sel.drag(view, view.project(500, 600));
        sel.release();
        let r = sel.confirmed().unwrap();
        assert_eq!((r.x, r.y), expected);
    }

    #[test]
    fn keyboard_moves_a_resize_handle_one_pixel_even_if_pressed_off_center() {
        let size = (800, 600);
        let view = View::new(size, size, false);
        let mut s = Selection::default();
        s.begin(view, (60., 60.));
        s.drag(view, (798., 400.));
        s.release();
        let raw = (794., 230.);
        s.begin(view, raw);
        let picker = ColorPicker::default();
        let right = |s: &Selection| {
            let r = s.region.unwrap();
            r.x + r.width
        };
        for expected in [799, 800, 800, 800] {
            picker.nudge(&mut s, view, raw, (1., 0.));
            assert_eq!(right(&s), expected);
        }
        picker.nudge(&mut s, view, raw, (-1., 0.));
        assert_eq!(right(&s), 799);
        let frame = RgbaImage::new(size.0, size.1);
        let overlay = picker.preview(
            Overlay::from_size(size, 1., view, &s, Target::Png),
            &frame,
            raw,
        );
        let lens = overlay.loupe.as_ref().unwrap();
        assert_eq!(lens.center, (798, 230));
        assert_eq!(lens.reticle, Some(pos2(798.5, 230.5)));
        s.drag(view, picker.canvas_point(raw));
        s.release();
        assert_eq!(right(&s), 799);
    }

    #[test]
    fn edges_and_handles_preview_last_included_pixel_without_copying() {
        let size = (800, 600);
        let frame = RgbaImage::new(800, 600);
        let v = View::new(size, size, false);
        for (start, end, expected) in [
            ((496., 398.), (536., 418.), (539, 419)),
            ((500., 180.), (553., 180.), (552, 180)),
            ((180., 100.), (180., 82.), (180, 82)),
            ((100., 400.), (80., 610.), (80, 599)),
        ] {
            let mut s = Selection::default();
            s.begin(v, (100., 100.));
            s.drag(v, (500., 400.));
            s.release();
            assert!(!s.framing());
            assert!(s.begin(v, start));
            s.drag(v, end);
            let o = Overlay::from_size(size, 1., v, &s, Target::Png).with_loupe(&frame, end);
            assert_eq!(o.loupe.as_ref().unwrap().center, expected);
            assert!(o.pickable_sample().is_none());
            s.release();
            assert!(!s.framing());
            s.begin(v, (260., 220.));
            assert!(!s.framing());
        }
    }

    #[test]
    fn drag_shows_loupe_but_only_hover_can_pick() {
        let size = (800, 600);
        let frame = RgbaImage::new(size.0, size.1);
        let v = View::new(size, size, false);
        let mut s = Selection::default();
        let state = |sel: &Selection| {
            let o =
                Overlay::from_size(size, 1., v, sel, Target::Png).with_loupe(&frame, (220., 190.));
            (o.loupe.is_some(), o.picked_color("c").is_some())
        };
        assert_eq!(state(&s), (true, true));
        s.begin(v, (25., 25.));
        s.drag(v, (220., 190.));
        assert_eq!(state(&s), (true, false));
        s.release();
        assert_eq!(state(&s), (false, false));
        s.action(Action::Tool(Tool::Text));
        s.begin(v, (100., 100.));
        assert_eq!(state(&s), (false, false));
        let mut long = Selection::full(size);
        long.long_image = true;
        assert_eq!(state(&long), (false, false));
    }
}
