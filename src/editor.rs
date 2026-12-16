use image::RgbaImage;
use winit::window::CursorIcon;

pub type Point = (f64, f64);
pub type Size = (u32, u32);
pub const COLOR_COUNT: usize = 6;
// 滑杆和 W 共用相同的档位。
const WIDTH_STEPS: [u8; 3] = [3, 5, 8];
const FONT_STEPS: [u8; 5] = [12, 16, 24, 32, 48];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub size: u8,
    pub bold: bool,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            size: 16,
            bold: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Region {
    pub fn between(a: Point, b: Point, size: Size) -> Option<Self> {
        let axis = |a: f64, b: f64, bound: u32| {
            let lo = a.min(b).clamp(0., bound.into());
            let hi = a.max(b).clamp(0., bound.into());
            if lo >= hi {
                return None;
            }
            Some((lo.floor() as u32, hi.ceil() as u32 - lo.floor() as u32))
        };
        let (x, width) = axis(a.0, b.0, size.0)?;
        let (y, height) = axis(a.1, b.1, size.1)?;
        Some(Self {
            x,
            y,
            width,
            height,
        })
    }

    pub fn crop(self, image: RgbaImage) -> RgbaImage {
        if (self.width, self.height) == image.dimensions() {
            return image;
        }
        image::imageops::crop_imm(&image, self.x, self.y, self.width, self.height).to_image()
    }
}

// 输入和绘制共享同一个变换；Portal 窗口缩放时不修改已有的像素选区。
#[derive(Clone, Copy)]
pub struct View {
    pub origin: Point,
    pub extent: Point,
    pub image: Size,
}

impl View {
    pub fn new(window: Size, image: Size, fit: bool) -> Self {
        let (w, h) = (f64::from(window.0), f64::from(window.1));
        let (iw, ih) = (f64::from(image.0), f64::from(image.1));
        let scale = (w / iw).min(h / ih);
        let extent = if fit {
            (iw * scale, ih * scale)
        } else {
            (w, h)
        };
        Self {
            origin: ((w - extent.0) / 2., (h - extent.1) / 2.),
            extent,
            image,
        }
    }

    pub fn pixel(self, (x, y): Point) -> Option<Point> {
        let u = (x - self.origin.0) * f64::from(self.image.0) / self.extent.0;
        let v = (y - self.origin.1) * f64::from(self.image.1) / self.extent.1;
        (u.is_finite() && v.is_finite()).then_some((u, v))
    }

    pub fn project_point(self, (x, y): Point) -> Point {
        (
            self.origin.0 + x * self.extent.0 / self.image.0 as f64,
            self.origin.1 + y * self.extent.1 / self.image.1 as f64,
        )
    }

    pub fn project(self, x: u32, y: u32) -> Point {
        (
            self.origin.0 + f64::from(x) * self.extent.0 / f64::from(self.image.0),
            self.origin.1 + f64::from(y) * self.extent.1 / f64::from(self.image.1),
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    #[default]
    Select,
    Rectangle,
    Ellipse,
    Arrow,
    Pen,
    Text,
    Mosaic,
    Erase,
}

impl Tool {
    pub fn size_steps(self) -> &'static [u8] {
        match self {
            Self::Text => &FONT_STEPS,
            _ => &WIDTH_STEPS,
        }
    }

    pub fn can_fill(self) -> bool {
        matches!(self, Self::Rectangle | Self::Ellipse)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Tool(Tool),
    Undo,
    Redo,
    Color,
    Width,
    SetColor(usize),
    SizeSlider,
    SetWidth(u8),
    SetFontSize(u8),
    ToggleBold,
    ToggleFill,
    Host(crate::HostAction),
    SaveAs,
    Pin,
    Scroll,
    Confirm,
    Cancel,
    // 面板空白或禁用按钮也要拦截点击，不能穿透到画布。
    Inert,
}

impl Action {
    pub fn shortcut(key: &str, shift: bool) -> Option<Self> {
        Some(match key.to_ascii_lowercase().as_str() {
            "1" => Self::Tool(Tool::Select),
            "2" => Self::Tool(Tool::Rectangle),
            "3" => Self::Tool(Tool::Ellipse),
            "4" => Self::Tool(Tool::Arrow),
            "5" => Self::Tool(Tool::Pen),
            "6" => Self::Tool(Tool::Text),
            "7" => Self::Tool(Tool::Mosaic),
            "8" => Self::Tool(Tool::Erase),
            "z" if shift => Self::Redo,
            "z" => Self::Undo,
            "y" => Self::Redo,
            "c" => Self::Color,
            "w" => Self::Width,
            _ => return None,
        })
    }
}

#[derive(Clone)]
pub struct Mark {
    pub tool: Tool,
    pub points: Vec<Point>,
    pub color: usize,
    pub width: f32,
    pub font: TextStyle,
    pub pixels_per_point: f32,
    #[cfg(target_os = "macos")]
    pub glyphs: Option<(egui::TextureHandle, f32)>,
    pub filled: bool,
    pub text: String,
}

#[derive(Clone, Copy)]
enum Gesture {
    New(Point, Option<Region>),
    Adjust(Point, Region, i8, i8),
    Draw,
}

impl Region {
    pub fn contains(self, p: Point) -> bool {
        p.0 >= self.x as f64
            && p.0 < (self.x + self.width) as f64
            && p.1 >= self.y as f64
            && p.1 < (self.y + self.height) as f64
    }
    pub fn handles(self) -> impl Iterator<Item = (i8, i8, Point)> {
        [-1, 0, 1].into_iter().flat_map(move |i| {
            [-1, 0, 1].into_iter().filter_map(move |j| {
                (i != 0 || j != 0).then_some((
                    i,
                    j,
                    (
                        self.x as f64 + (i + 1) as f64 * self.width as f64 / 2.,
                        self.y as f64 + (j + 1) as f64 * self.height as f64 / 2.,
                    ),
                ))
            })
        })
    }
    fn adjusted(self, delta: Point, (i, j): (i8, i8), size: Size) -> Self {
        let axis = |a: u32, len: u32, change: f64, sign: i8, max: u32| {
            let d = change.round() as i64;
            let (a, b) = (a as i64, (a + len) as i64);
            match sign {
                -1 => {
                    let l = (a + d).clamp(0, b - 1);
                    (l as u32, (b - l) as u32)
                }
                1 => (a as u32, ((b + d).clamp(a + 1, max as i64) - a) as u32),
                _ if (i, j) == (0, 0) => ((a + d).clamp(0, (max - len) as i64) as u32, len),
                _ => (a as u32, len),
            }
        };
        let (x, width) = axis(self.x, self.width, delta.0, i, size.0);
        let (y, height) = axis(self.y, self.height, delta.1, j, size.1);
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

#[derive(Default)]
pub struct Selection {
    pub ui: crate::UiOptions,
    pub actions: Vec<crate::HostAction>,
    // None 表示当前后端不提供本地扩展工具。
    pub features: Option<crate::LocalFeatures>,
    pub long_image: bool,
    pub native_text: bool,
    gesture: Option<Gesture>,
    pub region: Option<Region>,
    pub hover: Option<Region>,
    pub toolbar_hover: Option<Action>,
    pub tool: Tool,
    pub color: usize,
    width: Option<u8>,
    pub font: TextStyle,
    pub filled: bool,
    pub marks: Vec<Mark>,
    undone: Vec<Mark>,
    pub draft: Option<Mark>,
    pub preedit: String,
    pub portal_full: bool,
}

impl Selection {
    pub fn full((width, height): Size) -> Self {
        Self {
            region: Some(Region {
                x: 0,
                y: 0,
                width,
                height,
            }),
            portal_full: true,
            ..Self::default()
        }
    }
    pub fn size_value(&self) -> u8 {
        if self.tool == Tool::Text {
            self.font.size
        } else {
            self.stroke_width()
        }
    }

    fn stroke_width(&self) -> u8 {
        self.width.unwrap_or(WIDTH_STEPS[0])
    }

    pub fn set_size(&mut self, value: u8) {
        if self.enabled(Action::SizeSlider) {
            self.action(if self.tool == Tool::Text {
                Action::SetFontSize(value)
            } else {
                Action::SetWidth(value)
            });
            self.toolbar_hover = Some(Action::SizeSlider);
        }
    }
    pub fn reset(&mut self) {
        *self = Self {
            actions: std::mem::take(&mut self.actions),
            ui: self.ui,
            features: self.features,
            long_image: self.long_image,
            native_text: self.native_text,
            ..Default::default()
        };
    }
    pub fn editing_text(&self) -> bool {
        self.draft.as_ref().is_some_and(|m| m.tool == Tool::Text)
    }
    // 仅根据本次接入能力决定布局。编辑、撤销等临时状态不让按钮跳位。
    pub fn visible(&self, action: Action) -> bool {
        match action {
            Action::Host(a) => self.actions.contains(&a),
            Action::Pin => self.features.is_some_and(|f| f.pin),
            Action::SaveAs => self.features.is_some_and(|f| f.save_as),
            Action::Scroll => self.features.is_some_and(|f| f.scroll),
            _ => true,
        }
    }
    pub fn enabled(&self, action: Action) -> bool {
        if !self.visible(action) {
            return false;
        }
        let pending = || {
            self.draft
                .as_ref()
                .is_some_and(|d| !d.text.trim().is_empty())
        };
        match action {
            Action::Confirm => !self.editing_text(),
            Action::Host(_) | Action::Pin | Action::SaveAs => !self.editing_text(),
            Action::Scroll => {
                !self.long_image
                    && self.marks.is_empty()
                    && !self.editing_text()
                    && self.region.is_some_and(|r| r.width >= 64 && r.height >= 96)
            }
            Action::Undo => pending() || !self.marks.is_empty(),
            Action::Redo => !pending() && !self.undone.is_empty(),
            Action::SetColor(i) => i < COLOR_COUNT,
            Action::SizeSlider => self.tool != Tool::Select && self.preedit.is_empty(),
            Action::SetWidth(size) | Action::SetFontSize(size) => {
                matches!(action, Action::SetFontSize(_)) == (self.tool == Tool::Text)
                    && self.tool.size_steps().contains(&size)
            }
            Action::ToggleBold => self.tool == Tool::Text,
            Action::ToggleFill => self.tool.can_fill(),
            Action::Inert => false,
            _ => true,
        }
    }
    pub fn action(&mut self, action: Action) {
        if self.dragging() || !self.enabled(action) {
            return;
        }
        self.toolbar_hover = None;
        let action = match action {
            Action::Color => Action::SetColor((self.color + 1) % COLOR_COUNT),
            Action::SizeSlider => return,
            Action::Width => {
                let text = self.tool == Tool::Text;
                let steps = self.tool.size_steps();
                let next = steps
                    .iter()
                    .copied()
                    .find(|&n| n > self.size_value())
                    .unwrap_or(steps[0]);
                if text {
                    Action::SetFontSize(next)
                } else {
                    Action::SetWidth(next)
                }
            }
            other => other,
        };
        // 参数直接作用于未提交的文字，保留起笔时的视图缩放比例。
        match action {
            Action::SetColor(i) => {
                self.color = i;
                if let Some(d) = &mut self.draft {
                    d.color = i;
                }
            }
            Action::SetFontSize(size) => self.font.size = size,
            Action::ToggleBold => self.font.bold = !self.font.bold,
            Action::SetWidth(width) => {
                self.width = Some(width);
                if self.tool.can_fill() {
                    self.filled = false;
                }
            }
            Action::ToggleFill => self.filled = !self.filled,
            _ => self.commit_text(),
        }
        match action {
            Action::SetFontSize(_) | Action::ToggleBold => {
                if let Some(draft) = &mut self.draft {
                    draft.font = self.font;
                }
            }
            Action::Tool(tool) => self.tool = tool,
            Action::Undo => {
                if let Some(m) = self.marks.pop() {
                    self.undone.push(m)
                }
            }
            Action::Redo => {
                if let Some(m) = self.undone.pop() {
                    self.marks.push(m)
                }
            }
            _ => {}
        }
    }
    pub fn append_text(&mut self, text: &str) {
        if let Some(d) = &mut self.draft
            && d.tool == Tool::Text
        {
            d.text.extend(
                text.chars()
                    .filter(|c| !c.is_control())
                    .take(512usize.saturating_sub(d.text.chars().count())),
            );
        }
    }
    pub fn discard_text(&mut self) {
        self.preedit.clear();
        self.draft = None;
    }
    pub fn commit_text(&mut self) {
        if self.editing_text() {
            self.preedit.clear();
            self.commit();
        }
    }
    fn commit(&mut self) {
        if let Some(mark) = self.draft.take() {
            if mark.tool == Tool::Text && mark.text.trim().is_empty() {
                return;
            }
            self.marks.push(mark);
            self.undone.clear();
        }
    }
    fn handle(&self, view: View, p: Point, scale: f64) -> Option<(i8, i8)> {
        if self.tool != Tool::Select {
            return None;
        }
        let radius = 7. * scale;
        // 小选区的热区可能重叠，优先选距鼠标最近的手柄。
        self.region?
            .handles()
            .filter_map(|(i, j, h)| {
                let (x, y) = view.project_point(h);
                let (dx, dy) = (p.0 - x, p.1 - y);
                (dx.abs() <= radius && dy.abs() <= radius).then_some((dx * dx + dy * dy, (i, j)))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, edge)| edge)
    }
    pub fn cursor(&self, view: View, p: Point, scale: f64, hit: Option<Action>) -> CursorIcon {
        let edge = match self.gesture {
            Some(Gesture::Adjust(_, _, i, j)) => Some((i, j)),
            Some(_) => return CursorIcon::Crosshair,
            None => {
                if let Some(a) = hit {
                    if a == Action::SizeSlider && self.enabled(a) {
                        return CursorIcon::EwResize;
                    }
                    return if self.enabled(a) {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    };
                }
                self.handle(view, p, scale)
            }
        };
        match edge {
            Some((0, 0)) => CursorIcon::Grabbing,
            Some((0, _)) => CursorIcon::NsResize,
            Some((_, 0)) => CursorIcon::EwResize,
            Some((x, y)) if x == y => CursorIcon::NwseResize,
            Some(_) => CursorIcon::NeswResize,
            None if self
                .region
                .is_some_and(|r| view.pixel(p).is_some_and(|pt| r.contains(pt))) =>
            {
                match self.tool {
                    Tool::Text => CursorIcon::Text,
                    Tool::Select if !self.portal_full => CursorIcon::Move,
                    _ => CursorIcon::Crosshair,
                }
            }
            None => CursorIcon::Crosshair,
        }
    }
    #[cfg(test)]
    pub fn begin(&mut self, view: View, p: Point) -> bool {
        self.press(view, p, 1.)
    }
    pub fn press(&mut self, view: View, p: Point, scale: f64) -> bool {
        let Some(at) = view.pixel(p) else {
            return false;
        };
        if self.dragging() {
            return false;
        }
        self.toolbar_hover = None;
        // 编辑时的一次画布点击只负责结束文字，不新建文字框、不重新框选。
        if self.editing_text() {
            if self.preedit.is_empty() {
                self.commit_text();
            }
            return true;
        }
        if let Some(r) = self.region {
            if let Some((i, j)) = self.handle(view, p, scale) {
                self.portal_full = false;
                self.gesture = Some(Gesture::Adjust(at, r, i, j));
                return true;
            }
            if r.contains(at) && self.tool != Tool::Select {
                if self.marks.len() >= 256 {
                    return false;
                }
                let pixels_per_point = (scale * view.image.0 as f64 / view.extent.0) as f32;
                self.draft = Some(Mark {
                    tool: self.tool,
                    points: vec![at],
                    color: self.color,
                    width: f32::from(self.stroke_width()) * pixels_per_point.clamp(0.5, 4.),
                    font: self.font,
                    pixels_per_point,
                    #[cfg(target_os = "macos")]
                    glyphs: None,
                    filled: self.tool.can_fill() && self.filled,
                    text: String::new(),
                });
                if self.tool != Tool::Text {
                    self.gesture = Some(Gesture::Draw);
                }
                return true;
            }
            if self.long_image && self.portal_full {
                return false;
            }
            if r.contains(at) && !self.portal_full {
                self.gesture = Some(Gesture::Adjust(at, r, 0, 0));
                return true;
            }
        }
        if at.0 < 0. || at.1 < 0. || at.0 > view.image.0.into() || at.1 > view.image.1.into() {
            return false;
        }
        let snap = self.hover.take().filter(|r| r.contains(at));
        self.reset();
        self.gesture = Some(Gesture::New(at, snap));
        true
    }
    pub fn dragging(&self) -> bool {
        self.gesture.is_some()
    }
    pub fn drag(&mut self, view: View, p: Point) {
        let Some(mut b) = view.pixel(p) else {
            return;
        };
        match self.gesture {
            Some(Gesture::New(a, _)) => self.region = Region::between(a, b, view.image),
            Some(Gesture::Adjust(a, r, i, j)) => {
                self.region = Some(r.adjusted((b.0 - a.0, b.1 - a.1), (i, j), view.image))
            }
            Some(Gesture::Draw) => {
                let Some(d) = &mut self.draft else {
                    return;
                };
                let r = self.region.unwrap();
                b.0 = b.0.clamp(r.x as f64, (r.x + r.width) as f64);
                b.1 = b.1.clamp(r.y as f64, (r.y + r.height) as f64);
                if matches!(d.tool, Tool::Pen | Tool::Mosaic | Tool::Erase) {
                    let a = d.points.last().unwrap();
                    if d.points.len() < 4096 && (a.0 - b.0).hypot(a.1 - b.1) >= 1. {
                        d.points.push(b);
                    }
                } else {
                    d.points.truncate(1);
                    d.points.push(b);
                }
            }
            None => {}
        }
    }
    pub fn release(&mut self) {
        match self.gesture.take() {
            Some(Gesture::Draw) => self.commit(),
            Some(Gesture::New(_, snap)) if self.region.is_none() => self.region = snap,
            _ => {}
        }
    }
    pub fn confirmed(&self) -> Option<Region> {
        if self.dragging() || self.editing_text() {
            None
        } else {
            self.region
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canvas_click_finishes_text_without_reselecting_or_starting_a_new_draft() {
        let v = View::new((640, 480), (640, 480), false);
        for destination in [(200., 150.), (600., 400.)] {
            let mut s = Selection::default();
            s.begin(v, (10., 10.));
            s.drag(v, (400., 300.));
            s.release();
            let original = s.region;
            s.action(Action::Tool(Tool::Text));
            s.begin(v, (50., 50.));
            s.release();
            s.preedit = "zhong".into();
            assert!(!s.enabled(Action::Confirm));
            s.action(Action::Confirm);
            s.begin(v, destination);
            s.release();
            assert!(s.editing_text() && s.marks.is_empty());
            s.preedit.clear();
            s.append_text("中文");
            s.begin(v, destination);
            s.release();
            assert!(!s.editing_text());
            assert_eq!(s.confirmed(), original);
            assert!(s.enabled(Action::Confirm));
            assert_eq!(s.marks.len(), 1);
            assert_eq!(s.marks[0].text, "中文");
            s.begin(v, (200., 160.));
            s.release();
            assert!(s.editing_text());
            s.begin(v, destination);
            s.release();
            assert_eq!(s.marks.len(), 1);
        }
    }

    #[test]
    fn cursor_matches_all_handles_and_locks_during_resize() {
        let v = View::new((1600, 1000), (1600, 1000), false);
        for size in [20, 380] {
            let r = Region {
                x: 200,
                y: 180,
                width: size,
                height: size,
            };
            for (x, y, pt) in r.handles() {
                let mut s = Selection {
                    region: Some(r),
                    ..Default::default()
                };
                let expected = match (x, y) {
                    (-1, -1) | (1, 1) => CursorIcon::NwseResize,
                    (-1, 1) | (1, -1) => CursorIcon::NeswResize,
                    (_, 0) => CursorIcon::EwResize,
                    _ => CursorIcon::NsResize,
                };
                assert_eq!(s.cursor(v, pt, 2., None), expected);
                assert!(s.press(v, pt, 2.));
                assert_eq!(s.cursor(v, (5., 5.), 2., Some(Action::Confirm)), expected);
                s.release();
                s.action(Action::Tool(Tool::Arrow));
                assert_eq!(s.cursor(v, pt, 2., None), CursorIcon::Crosshair);
            }
        }
    }

    #[test]
    fn slider_edits_only_drafts_and_future_strokes() {
        let size = (1200, 800);
        let view = View::new(size, size, false);
        let mut s = Selection::full(size);
        s.action(Action::Tool(Tool::Pen));
        s.set_size(5);
        s.press(view, (100., 80.), 1.75);
        s.drag(view, (140., 130.));
        s.release();
        s.set_size(8);
        assert_eq!(s.marks[0].width, 5. * 1.75);
        s.action(Action::Tool(Tool::Text));
        s.begin(view, (145., 150.));
        s.append_text("测试");
        s.set_size(24);
        assert_eq!(s.draft.as_ref().unwrap().font.size, 24);
        s.preedit = "shi".into();
        s.set_size(48);
        assert_eq!(s.font.size, 24);
        s.preedit.clear();
        s.commit_text();
        s.set_size(32);
        assert_eq!(s.marks[1].font.size, 24);
        s.action(Action::Tool(Tool::Rectangle));
        assert_eq!(s.size_value(), 8);
        s.action(Action::ToggleFill);
        s.set_size(3);
        assert!(!s.filled);
        assert_eq!(s.marks.len(), 2);
        assert_eq!(s.region.unwrap().width, size.0);
    }

    #[test]
    fn shortcut_cycles_through_slider_stops_only() {
        let mut s = Selection::default();
        for tool in [Tool::Pen, Tool::Text, Tool::Mosaic, Tool::Erase] {
            s.action(Action::Tool(tool));
            let stops = tool.size_steps();
            s.set_size(stops[0]);
            s.set_size(7);
            assert_eq!(s.size_value(), stops[0]);
            for &next in stops.iter().cycle().skip(1).take(stops.len()) {
                s.action(Action::Width);
                assert_eq!(s.size_value(), next);
            }
        }
    }

    #[test]
    fn style_changes_preserve_drafts_and_committed_history() {
        let v = View::new((500, 400), (1000, 800), false);
        let mut s = Selection::full(v.image);
        s.action(Action::Tool(Tool::Text));
        s.begin(v, (25., 30.));
        s.append_text("测试");
        s.action(Action::SetColor(5));
        assert_eq!(s.font.size, 16);
        s.action(Action::SetFontSize(24));
        s.action(Action::ToggleBold);
        s.action(Action::SetWidth(2)); // 线宽不应改变字号
        s.action(Action::Inert);
        assert!(s.editing_text());
        s.commit_text();
        s.action(Action::SetFontSize(12));
        s.action(Action::ToggleBold);
        assert_eq!(
            s.marks[0].font,
            TextStyle {
                size: 24,
                bold: true
            }
        );
        assert_eq!(s.marks[0].pixels_per_point, 2.);
        assert_eq!(s.width, None);
        assert_eq!(s.marks[0].color, 5);
        s.action(Action::Tool(Tool::Ellipse));
        s.action(Action::SetWidth(8));
        assert_eq!(
            s.font,
            TextStyle {
                size: 12,
                bold: false
            }
        );
        s.action(Action::ToggleFill);
        s.begin(v, (25., 30.));
        s.drag(v, (100., 80.));
        s.release();
        s.action(Action::Color);
        s.action(Action::Width);
        assert_eq!((s.color, s.size_value(), s.filled), (0, 3, false));
        s.action(Action::Undo);
        assert!(s.enabled(Action::Redo));
        s.action(Action::Redo);
        assert!(s.marks[1].filled);
        assert_eq!(s.marks[1].color, 5);
    }

    #[test]
    fn eight_handles_and_move_preserve_marks() {
        let view = View::new((500, 400), (500, 400), false);
        let r = Region {
            x: 100,
            y: 100,
            width: 160,
            height: 140,
        };
        let mut s = Selection {
            region: Some(r),
            ..Default::default()
        };
        for (i, j, p) in r.handles() {
            s.region = Some(r);
            assert!(s.begin(view, p));
            s.drag(view, (p.0 + i as f64 * 10., p.1 + j as f64 * 10.));
            s.release();
            let changed = s.confirmed().unwrap();
            assert_eq!(changed.width, 160 + 10 * u32::from(i != 0));
            assert_eq!(changed.height, 140 + 10 * u32::from(j != 0));
        }
        s.region = Some(r);
        s.action(Action::Tool(Tool::Pen));
        s.begin(view, (125., 130.));
        s.drag(view, (135., 149.));
        s.release();
        s.action(Action::Tool(Tool::Select));
        s.begin(view, (125., 130.));
        s.drag(view, (800., 900.));
        s.release();
        assert_eq!(s.marks[0].points[0], (125., 130.));
        assert_eq!(s.region.unwrap().x, 340);
        s.begin(view, (10., 20.));
        s.drag(view, (100., 200.));
        s.release();
        s.action(Action::Redo);
        assert!(s.marks.is_empty());
    }

    #[test]
    fn draft_and_history_are_separate_from_confirmation() {
        let v = View::new((500, 400), (500, 400), false);
        let mut s = Selection::full(v.image);
        s.action(Action::Tool(Tool::Text));
        s.begin(v, (85., 65.));
        s.append_text("草稿");
        assert!(s.confirmed().is_none());
        s.discard_text();
        assert!(s.confirmed().is_some());
        assert!(s.marks.is_empty());
        s.begin(v, (90., 80.));
        s.append_text("中文输入");
        s.commit_text();
        s.action(Action::Undo);
        assert!(s.marks.is_empty());
        s.action(Action::Redo);
        assert_eq!(s.marks[0].text, "中文输入");
        s.action(Action::Undo);
        s.action(Action::Tool(Tool::Arrow));
        s.begin(v, (30., 30.));
        s.drag(v, (90., 110.));
        s.release();
        s.action(Action::Redo);
        assert_eq!(s.marks.len(), 1);
    }

    #[test]
    fn hover_click_snaps_but_drag_uses_pointer() {
        let view = View::new((500, 400), (500, 400), false);
        let r = Region {
            x: 20,
            y: 10,
            width: 150,
            height: 170,
        };
        let mut s = Selection {
            hover: Some(r),
            ..Default::default()
        };
        s.begin(view, (30., 20.));
        s.release();
        assert_eq!(s.region, Some(r));
        s = Selection {
            hover: Some(r),
            ..Default::default()
        };
        s.begin(view, (30., 20.));
        s.drag(view, (90., 60.));
        s.release();
        assert_eq!(s.region.unwrap().width, 60);
    }

    #[test]
    fn reverse_drag_on_retina() {
        let view = View::new((1440, 900), (2880, 1800), false);
        let mut s = Selection::default();
        s.begin(view, (300., 200.));
        s.drag(view, (100., 30.));
        assert_eq!(s.confirmed(), None);
        s.release();
        assert_eq!(
            s.confirmed(),
            Some(Region {
                x: 200,
                y: 60,
                width: 400,
                height: 340
            })
        );
    }

    #[test]
    fn fractional_dpi_clipping_and_zero_area() {
        let v = View::new((800, 600), (1000, 900), false);
        let mut s = Selection::default();
        assert!(!s.begin(v, (f64::NAN, 3.)));
        assert!(s.begin(v, (1., 1.)));
        s.drag(v, (1., 90.));
        assert_eq!(s.region, None);
        s.drag(v, (7., 5.));
        assert_eq!(
            s.region,
            Some(Region {
                x: 1,
                y: 1,
                width: 8,
                height: 7
            })
        );
        s.drag(v, (-1., 700.));
        assert_eq!(
            s.region,
            Some(Region {
                x: 0,
                y: 1,
                width: 2,
                height: 899
            })
        );
    }

    #[test]
    fn portal_ignores_letterboxing_and_preserves_selection_on_resize() {
        let v = View::new((500, 500), (1000, 500), true);
        let mut s = Selection::full(v.image);
        assert!(!s.begin(v, (100., 50.)));
        assert_eq!(s.confirmed().unwrap().width, 1000);
        s.begin(v, (25., 150.));
        s.drag(v, (500., 500.));
        s.release();
        let region = s.confirmed().unwrap();
        assert_eq!(
            region,
            Region {
                x: 50,
                y: 50,
                width: 950,
                height: 450
            }
        );
        assert_eq!(
            View::new((1000, 500), v.image, true).project(region.x, region.y),
            (50., 50.)
        );
    }
}
