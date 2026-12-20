use super::*;
use egui::{Align2, Mesh, Shape};
use std::cell::Cell;

const COLS: i32 = 19;
const ROWS: i32 = 11;
const CELL: f32 = 8.;
const WIDTH: f32 = 168.;
const HEIGHT: f32 = 166.;

// 反投影可能把整数边界算成 127.99999999999999。只吸附浮点误差，
// 其余位置仍落在当前像素内；右、下边界属于留白，不能夹到末像素。
fn pixel_index(value: f64, limit: u32) -> Option<u32> {
    let nearest = value.round();
    let value = if (value - nearest).abs() < 1e-7 {
        nearest
    } else {
        value
    };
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
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ColorKey {
    Hex,
    Rgb,
}

impl ColorKey {
    pub(crate) fn parse(key: &str) -> Option<Self> {
        match key {
            "h" | "H" => Some(Self::Hex),
            "r" | "R" => Some(Self::Rgb),
            _ => None,
        }
    }

    fn format(self, [r, g, b]: [u8; 3]) -> String {
        match self {
            Self::Hex => format!("#{r:02X}{g:02X}{b:02X}"),
            Self::Rgb => format!("rgb({r}, {g}, {b})"),
        }
    }
}

// 每块屏幕独立记录已提交的色值，不保留底图、指针或窗口引用。
#[derive(Default)]
pub(crate) struct ColorPicker {
    shown: Cell<Option<[u8; 3]>>,
    held: Cell<Option<(ColorKey, [u8; 3])>>,
}

impl ColorPicker {
    pub(crate) fn presented(&self, overlay: &Overlay<'_>) {
        if let Some(color) = overlay.pickable_sample() {
            self.shown.set(Some(color));
        } else {
            self.clear();
        }
    }

    pub(crate) fn clear(&self) {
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
        } else if let Some((held, color)) = self.held.take()
            && held == key
        {
            return Some(key.format(color));
        }
        None
    }
}

impl<'a> Overlay<'a> {
    fn image_pixel(&self, point: Point) -> Option<(u32, u32)> {
        let (x, y) = self.view.pixel(point)?;
        Some((
            pixel_index(x, self.view.image.0)?,
            pixel_index(y, self.view.image.1)?,
        ))
    }

    #[cfg(any(not(target_os = "macos"), feature = "standalone"))]
    pub(crate) fn over_image(&self, point: Point) -> bool {
        self.image_pixel(point).is_some()
    }

    pub(crate) fn with_loupe(mut self, frame: &'a RgbaImage, point: Point) -> Self {
        if !self.inactive
            && self.selection.framing()
            && self.hit(point).is_none()
            && frame.dimensions() == self.view.image
            && let Some(center) = self.image_pixel(point)
            && let Some((rect, scale)) = placement(self.bounds, pos(point), self.display_scale)
        {
            self.loupe = Some(Loupe {
                frame,
                center,
                rect,
                scale,
                pickable: !self.selection.dragging(),
            });
        }
        self
    }

    fn pickable_sample(&self) -> Option<[u8; 3]> {
        self.loupe
            .as_ref()
            .filter(|l| l.pickable)
            .map(Loupe::sample)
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
            format!("X {x}   Y {y}"),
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
            ColorKey::Hex.format([r, g, b]),
            FontId::monospace(14. * s),
            Color32::WHITE,
        );
        p.text(
            xy(10., 151.),
            Align2::LEFT_CENTER,
            ColorKey::Rgb.format([r, g, b]),
            mono.clone(),
            Color32::WHITE,
        );
        if self.pickable {
            for (y, key) in [(130., "H"), (151., "R")] {
                let at = xy(150., y);
                p.rect_filled(
                    Rect::from_center_size(at, vec2(17., 16.) * s),
                    3. * s,
                    Color32::from_rgb(57, 65, 78),
                );
                p.text(at, Align2::CENTER_CENTER, key, mono.clone(), Color32::WHITE);
            }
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
                        .picked_color("h")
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
        assert_eq!(o.picked_color("h").as_deref(), Some("#00BE7C"));
        assert_eq!(o.picked_color("r").as_deref(), Some("rgb(0, 190, 124)"));
        assert_eq!(o.picked_color("c"), None);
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
        assert!(plain().picked_color("h").is_none());
        let shown = plain().with_loupe(&frame, (200., 150.));
        assert_eq!(shown.picked_color("h").as_deref(), Some("#020BFF"));
        let mut inactive = plain();
        inactive.inactive = true;
        assert!(
            inactive
                .with_loupe(&frame, (200., 150.))
                .picked_color("r")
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
        let key = ColorKey::Hex;
        let a = preview(381.);
        assert!(picker.key(key, true, false).is_none());
        picker.presented(&a);
        assert!(picker.key(key, false, false).is_none()); // 没显示过就按下，不能补交
        let b = preview(382.); // 指针已移动，尚未提交新画面
        assert!(picker.key(key, true, false).is_none());
        picker.presented(&b);
        assert_eq!(picker.key(key, false, false).as_deref(), Some("#FE3737"));
        assert!(picker.key(key, false, false).is_none());
        picker.key(ColorKey::Rgb, true, false);
        assert_eq!(
            picker.key(ColorKey::Rgb, false, false).as_deref(),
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
        for key in [ColorKey::Hex, ColorKey::Rgb] {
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
    fn drag_shows_loupe_but_only_hover_can_pick() {
        let size = (800, 600);
        let frame = RgbaImage::new(size.0, size.1);
        let v = View::new(size, size, false);
        let mut s = Selection::default();
        let state = |sel: &Selection| {
            let o =
                Overlay::from_size(size, 1., v, sel, Target::Png).with_loupe(&frame, (220., 190.));
            (o.loupe.is_some(), o.picked_color("h").is_some())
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
