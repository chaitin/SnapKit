use image::RgbaImage;
use winit::window::CursorIcon;

mod objects;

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
        // 投影再反算可能将 128 变成 127.99999999999999。框选和放大镜要使用同一像素边界。
        let snap = |v: f64| {
            let nearest = v.round();
            if (v - nearest).abs() < 1e-7 {
                nearest
            } else {
                v
            }
        };
        (u.is_finite() && v.is_finite()).then(|| (snap(u), snap(v)))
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
    RecordMode,
    RecordCursor,
    RecordTimer(u8),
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
    // 最近一次排版的尺寸（图像像素），用于匹配实际字形，而不是假设每个字符等宽。
    pub text_size: std::cell::Cell<Point>,
    // 橡皮、马赛克的实际覆盖网格。按图像坐标缓存，供绘制和命中共同使用。
    pub cells: std::cell::OnceCell<Box<[(i32, i32)]>>,
}

// 只保留被修改的对象及原图层位置，不为每个操作复制整张画布。
enum Change {
    Remove(usize),
    Insert(usize, Mark),
    Replace(usize, Mark),
}

impl Change {
    fn apply(self, marks: &mut Vec<Mark>) -> Self {
        match self {
            Self::Remove(i) => Self::Insert(i, marks.remove(i)),
            Self::Insert(i, mark) => {
                marks.insert(i, mark);
                Self::Remove(i)
            }
            Self::Replace(i, mark) => Self::Replace(i, std::mem::replace(&mut marks[i], mark)),
        }
    }
}

enum Gesture {
    New(Point, Option<Region>),
    Adjust(Point, Region, i8, i8),
    Object(Point, Box<Mark>, Option<(usize, usize)>),
    Draw,
}

impl Region {
    pub fn contains(self, p: Point) -> bool {
        p.0 >= self.x as f64
            && p.0 < (self.x + self.width) as f64
            && p.1 >= self.y as f64
            && p.1 < (self.y + self.height) as f64
    }
    // 像素和窗口命中仍为半开区间；标注端点可以落在选区最右、最下的边线上。
    fn clamp_anchor(self, p: Point) -> Point {
        (
            p.0.clamp(self.x as f64, (self.x + self.width) as f64),
            p.1.clamp(self.y as f64, (self.y + self.height) as f64),
        )
    }
    fn contains_anchor(self, p: Point) -> bool {
        // 视图缩放再反投影会有浮点误差，只容忍远小于一个图像像素的偏差。
        let q = self.clamp_anchor(p);
        (p.0 - q.0).abs().max((p.1 - q.1).abs()) < 1e-6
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
    #[cfg(not(target_os = "macos"))]
    pub countdown_until: Option<std::time::Instant>,
    pub recording: Option<crate::recording::Picker>,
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
    selected: Option<usize>,
    text_click: Option<(std::time::Instant, Point)>,
    slider_start: Option<Mark>,
    history: Vec<Change>,
    undone: Vec<Change>,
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
        if self.style_tool() == Tool::Text {
            self.style_font().size
        } else if let Some(m) = self.selected_mark() {
            (m.width / m.pixels_per_point.clamp(0.5, 4.)).round() as u8
        } else {
            self.stroke_width()
        }
    }

    fn stroke_width(&self) -> u8 {
        self.width.unwrap_or(WIDTH_STEPS[0])
    }

    pub fn set_size(&mut self, value: u8) {
        if self.enabled(Action::SizeSlider) {
            self.action(if self.style_tool() == Tool::Text {
                Action::SetFontSize(value)
            } else {
                Action::SetWidth(value)
            });
            self.toolbar_hover = Some(Action::SizeSlider);
        }
    }
    pub fn reset(&mut self) {
        *self = Self {
            recording: self.recording,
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
    // 调整选区边界时重新放大，移动整块选区或编辑标注时不显示。
    pub fn framing(&self) -> bool {
        if self.long_image || self.editing_text() {
            return false;
        }
        match self.gesture {
            Some(Gesture::New(..)) => true,
            Some(Gesture::Adjust(_, _, i, j)) => (i, j) != (0, 0),
            None => {
                self.region.is_none()
                    || (self.portal_full && self.tool == Tool::Select && self.marks.is_empty())
            }
            _ => false,
        }
    }

    // 手柄有点击热区，指针和真正的边线可能相距几个像素。右、下边线本身不在裁剪范围内。
    pub fn framing_pixel(&self, point: Point) -> Point {
        let Some(r) = self.region else { return point };
        let (i, j) = match self.gesture {
            Some(Gesture::Adjust(_, _, i, j)) => (i, j),
            Some(Gesture::New(..)) => (0, 0),
            _ => return point,
        };
        let axis = |value: f64, origin: u32, len: u32, edge: i8| {
            let (min, max) = (origin as f64, (origin + len - 1) as f64);
            match edge {
                -1 => min,
                1 => max,
                _ => value.clamp(min, max),
            }
        };
        (
            axis(point.0, r.x, r.width, i),
            axis(point.1, r.y, r.height, j),
        )
    }

    pub fn nudge_point(&self, at: Point, delta: Point, size: Size) -> Point {
        if !self.dragging() {
            // 微调选中的是像素而非网格线。起点放在像素中心，反向框选也能包含它。
            let center =
                |v: f64, by: f64, len: u32| (v.floor() + by).clamp(0., f64::from(len - 1)) + 0.5;
            return (center(at.0, delta.0, size.0), center(at.1, delta.1, size.1));
        }
        let axis = |v: f64, by: f64, len: u32| {
            if by == 0. {
                v
            } else {
                (v + by).clamp(0., f64::from(len))
            }
        };
        let mut next = (axis(at.0, delta.0, size.0), axis(at.1, delta.1, size.1));
        let Some(r) = self.region else { return next };
        if let Some(Gesture::New(start, _)) = self.gesture {
            // 从裁剪后的活动边步进，复用手柄的最小一像素限制，不移动另一条边。
            let i = if at.0 < start.0 { -1 } else { 1 };
            let j = if at.1 < start.1 { -1 } else { 1 };
            let adjusted = r.adjusted(delta, (i, j), size);
            if delta.0 != 0. {
                next.0 = f64::from(if i < 0 {
                    adjusted.x
                } else {
                    adjusted.x + adjusted.width
                });
            }
            if delta.1 != 0. {
                next.1 = f64::from(if j < 0 {
                    adjusted.y
                } else {
                    adjusted.y + adjusted.height
                });
            }
        } else if let Some(Gesture::Adjust(start, original, i, j)) = self.gesture {
            // 用实际边线做步进，再还原按下手柄时的偏移；抵边后反向按一次就能移回。
            let adjusted = r.adjusted(delta, (i, j), size);
            if i != 0 {
                next.0 = start.0 + f64::from(i) * (adjusted.width as f64 - original.width as f64);
            }
            if j != 0 {
                next.1 = start.1 + f64::from(j) * (adjusted.height as f64 - original.height as f64);
            }
        }
        next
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
        if self.recording.is_some() {
            use crate::recording::Picker;
            return match action {
                Action::Confirm => self.confirmed().is_some_and(Picker::valid_region),
                Action::RecordTimer(seconds) => Picker::DELAYS.contains(&seconds),
                Action::RecordCursor | Action::Cancel | Action::RecordMode => true,
                _ => false,
            };
        }
        if !self.visible(action) {
            return false;
        }
        match action {
            Action::Confirm => !self.editing_text(),
            Action::Host(_) | Action::Pin | Action::SaveAs => !self.editing_text(),
            Action::Scroll => {
                !self.long_image
                    && self.marks.is_empty()
                    && !self.editing_text()
                    && self.region.is_some_and(|r| r.width >= 64 && r.height >= 96)
            }
            // 重编时清空也是一笔待提交的修改。输入期间不能让全局历史隐式提交草稿。
            Action::Undo => !self.editing_text() && !self.history.is_empty(),
            Action::Redo => !self.editing_text() && !self.undone.is_empty(),
            Action::SetColor(i) => i < COLOR_COUNT,
            Action::SizeSlider => self.style_tool() != Tool::Select && self.preedit.is_empty(),
            Action::SetWidth(size) | Action::SetFontSize(size) => {
                matches!(action, Action::SetFontSize(_)) == (self.style_tool() == Tool::Text)
                    && self.style_tool().size_steps().contains(&size)
            }
            Action::ToggleBold => self.style_tool() == Tool::Text,
            Action::ToggleFill => self.style_tool().can_fill(),
            Action::Inert => false,
            _ => true,
        }
    }
    pub fn picker_action(&mut self, action: Action, size: Size) {
        if self.dragging() || !self.enabled(action) {
            return;
        }
        if let Some(settings) = &mut self.recording {
            match action {
                Action::RecordMode => {
                    self.toolbar_hover = None;
                    settings.display = !settings.display;
                    self.region = settings.display.then_some(Region {
                        x: 0,
                        y: 0,
                        width: size.0,
                        height: size.1,
                    });
                    self.hover = None;
                }
                Action::RecordCursor => settings.cursor = !settings.cursor,
                Action::RecordTimer(seconds) => settings.countdown = seconds,
                _ => {}
            }
        } else {
            self.action(action);
        }
    }
    pub fn action(&mut self, action: Action) {
        self.text_click = None;
        if !matches!(action, Action::SetWidth(_) | Action::SetFontSize(_)) {
            self.finish_slider();
        }
        if self.dragging() || !self.enabled(action) {
            return;
        }
        self.toolbar_hover = None;
        let action = match action {
            Action::Color => Action::SetColor((self.style_color() + 1) % COLOR_COUNT),
            Action::SizeSlider => return,
            Action::Width => {
                let text = self.style_tool() == Tool::Text;
                let steps = self.style_tool().size_steps();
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
        if self.update_selected(action) {
            return;
        }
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
            Action::Tool(_) => self.commit_text(),
            _ => {}
        }
        match action {
            Action::SetFontSize(_) | Action::ToggleBold => {
                if let Some(draft) = &mut self.draft {
                    draft.font = self.font;
                }
            }
            Action::Tool(tool) => {
                self.selected = None;
                self.tool = tool;
            }
            Action::Undo => {
                self.selected = None;
                if let Some(change) = self.history.pop() {
                    self.undone.push(change.apply(&mut self.marks));
                }
            }
            Action::Redo => {
                self.selected = None;
                if let Some(change) = self.undone.pop() {
                    self.history.push(change.apply(&mut self.marks));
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
            if let Some(i) = self.selected {
                let old = &self.marks[i];
                if (mark.text.as_str(), mark.color, mark.font)
                    == (old.text.as_str(), old.color, old.font)
                {
                    return;
                }
                let change = if mark.text.trim().is_empty() {
                    self.selected = None;
                    Change::Remove(i)
                } else {
                    Change::Replace(i, mark)
                };
                let inverse = change.apply(&mut self.marks);
                self.record(inverse);
                return;
            }
            if mark.tool == Tool::Text && mark.text.trim().is_empty() {
                return;
            }
            // 绘图工具中单击空白处只取消选择，不提交零长度对象或清掉重做栈。
            if mark.tool.can_fill() || mark.tool == Tool::Arrow {
                let [a, b] = mark.points.as_slice() else {
                    return;
                };
                if a == b || (mark.tool.can_fill() && (a.0 == b.0 || a.1 == b.1)) {
                    return;
                }
            }
            self.record(Change::Remove(self.marks.len()));
            self.marks.push(mark);
        }
    }
    fn record(&mut self, inverse: Change) {
        if self.history.len() == 256 {
            self.history.remove(0);
        }
        self.history.push(inverse);
        self.undone.clear();
    }
    fn handle(&self, view: View, p: Point, scale: f64) -> Option<(i8, i8)> {
        if self.tool != Tool::Select {
            return None;
        }
        let radius = 7. * scale;
        // 小选区的热区可能重叠，优先选距鼠标最近的手柄。
        let r = self.region?;
        let handle = r
            .handles()
            .filter_map(|(i, j, h)| {
                let (x, y) = view.project_point(h);
                let (dx, dy) = (p.0 - x, p.1 - y);
                (dx.abs() <= radius && dy.abs() <= radius).then_some((dx * dx + dy * dy, (i, j)))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, edge)| edge);
        if handle.is_some() {
            return handle;
        }
        // 非手柄位置也可以拖绿框。紧贴边框的已有标注仍可直接点中。
        let (left, top) = view.project(r.x, r.y);
        let (right, bottom) = view.project(r.x + r.width, r.y + r.height);
        let near = 3. * scale;
        let edge = if (top..=bottom).contains(&p.1)
            && (p.0 - left).abs().min((p.0 - right).abs()) <= near
        {
            (if p.0 < (left + right) / 2. { -1 } else { 1 }, 0)
        } else if (left..=right).contains(&p.0)
            && (p.1 - top).abs().min((p.1 - bottom).abs()) <= near
        {
            (0, if p.1 < (top + bottom) / 2. { -1 } else { 1 })
        } else {
            return None;
        };
        self.object_at(view, view.pixel(p)?, scale)
            .is_none()
            .then_some(edge)
    }
    pub fn cursor(&self, view: View, p: Point, scale: f64, hit: Option<Action>) -> CursorIcon {
        let edge = match &self.gesture {
            Some(Gesture::Adjust(_, _, i, j)) => Some((*i, *j)),
            Some(Gesture::Object(_, m, grip)) => {
                return grip.map_or(CursorIcon::Grabbing, |g| m.grip_cursor(g));
            }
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
                if self.recording.is_some_and(|picker| picker.display) {
                    return CursorIcon::Default;
                }
                if let Some(grip) = self.grip_at(view, p, scale) {
                    return self.selected_mark().unwrap().grip_cursor(grip);
                }
                let crop_handle = self.handle(view, p, scale);
                if crop_handle.is_none()
                    && let Some(at) = view.pixel(p)
                    && self.object_at(view, at, scale).is_some()
                {
                    return CursorIcon::Grab;
                }
                crop_handle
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
                .is_some_and(|r| view.pixel(p).is_some_and(|pt| r.contains_anchor(pt))) =>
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
        self.press_at(view, p, scale, false)
    }
    // 按住 Alt / Option 允许在图形上叠画，不需要先把已有标注移开。
    pub fn press_new(&mut self, view: View, p: Point, scale: f64) -> bool {
        self.press_at(view, p, scale, self.tool != Tool::Select)
    }
    fn press_at(&mut self, view: View, p: Point, scale: f64, force_draw: bool) -> bool {
        self.finish_slider();
        let Some(at) = view.pixel(p) else {
            return false;
        };
        if self.recording.is_some_and(|s| s.display) {
            self.region = Some(Region {
                x: 0,
                y: 0,
                width: view.image.0,
                height: view.image.1,
            });
            return true;
        }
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
            let click = self.text_click.take();
            let grip = self.grip_at(view, p, scale);
            let previous = self.selected.take();
            // 已选对象的蓝色控制点优先；其余位置保留绿色选区手柄的拖动语义。
            if grip.is_none()
                && let Some((i, j)) = self.handle(view, p, scale)
            {
                self.portal_full = false;
                self.gesture = Some(Gesture::Adjust(at, r, i, j));
                return true;
            }
            if !force_draw
                && let Some(i) = grip
                    .and(previous)
                    .or_else(|| self.object_at(view, at, scale))
            {
                self.selected = Some(i);
                if self.marks[i].tool == Tool::Text {
                    if previous == Some(i)
                        && click.is_some_and(|(time, pos)| {
                            time.elapsed() <= std::time::Duration::from_millis(500)
                                && (pos.0 - p.0).hypot(pos.1 - p.1) <= 5. * scale
                        })
                    {
                        let mut d = self.marks[i].clone();
                        #[cfg(target_os = "macos")]
                        {
                            d.glyphs = None;
                        }
                        d.text_size = Default::default();
                        self.draft = Some(d);
                        return true;
                    }
                    self.text_click = Some((std::time::Instant::now(), p));
                }
                self.gesture = Some(Gesture::Object(at, Box::new(self.marks[i].clone()), grip));
                return true;
            }
            // 叠画可以从控制点伸出选区的部分起笔，不能误入下面的重选分支。
            let inside = r.contains_anchor(at);
            if (inside || (force_draw && grip.is_some())) && self.tool != Tool::Select {
                if self.marks.len() >= 256 {
                    return false;
                }
                let pixels_per_point = (scale * view.image.0 as f64 / view.extent.0) as f32;
                self.draft = Some(Mark {
                    tool: self.tool,
                    points: vec![r.clamp_anchor(at)],
                    color: self.color,
                    width: f32::from(self.stroke_width()) * pixels_per_point.clamp(0.5, 4.),
                    font: self.font,
                    pixels_per_point,
                    #[cfg(target_os = "macos")]
                    glyphs: None,
                    filled: self.tool.can_fill() && self.filled,
                    text: String::new(),
                    text_size: Default::default(),
                    cells: Default::default(),
                });
                if self.tool != Tool::Text {
                    self.gesture = Some(Gesture::Draw);
                }
                return true;
            }
            if self.portal_full && (self.long_image || previous.is_some()) {
                return previous.is_some();
            }
            if inside && !self.portal_full {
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
        match &mut self.gesture {
            Some(Gesture::New(a, snap)) => {
                // 松手时后端也会送一次 drag。只有从未离开起点的单击才可吸附。
                if b != *a {
                    *snap = None;
                }
                self.region = Region::between(*a, b, view.image);
            }
            Some(Gesture::Adjust(a, r, i, j)) => {
                self.region = Some(r.adjusted((b.0 - a.0, b.1 - a.1), (*i, *j), view.image))
            }
            Some(Gesture::Object(a, original, grip)) => {
                let mark = &mut self.marks[self.selected.unwrap()];
                let delta = (b.0 - a.0, b.1 - a.1);
                if let Some(corner) = grip {
                    mark.resize_from(original, delta, self.region.unwrap(), *corner);
                } else {
                    mark.move_from(original, delta, self.region.unwrap());
                }
            }
            Some(Gesture::Draw) => {
                let Some(d) = &mut self.draft else {
                    return;
                };
                let r = self.region.unwrap();
                b = r.clamp_anchor(b);
                if matches!(d.tool, Tool::Pen | Tool::Mosaic | Tool::Erase) {
                    let a = d.points.last().unwrap();
                    if d.points.len() < 4096 && (a.0 - b.0).hypot(a.1 - b.1) >= 1. {
                        d.points.push(b);
                        d.cells.take();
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
            Some(Gesture::Object(_, original, _)) => {
                let i = self.selected.unwrap();
                if self.marks[i].points != original.points {
                    self.text_click = None;
                    self.record(Change::Replace(i, *original));
                }
            }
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
    fn change_history_restores_layers_and_invalidates_redo_on_new_draw() {
        let view = View::new((400, 300), (400, 300), false);
        let mut s = Selection::full(view.image);
        s.action(Action::Tool(Tool::Text));
        for text in ["一", "二", "三"] {
            s.begin(view, (35., 50.));
            s.append_text(text);
            s.commit_text();
        }
        let mut revised = s.marks[0].clone();
        revised.text = "新".into();
        let inverse = Change::Replace(0, revised).apply(&mut s.marks);
        s.record(inverse);
        let inverse = Change::Remove(1).apply(&mut s.marks);
        s.record(inverse);
        let order = |s: &Selection| s.marks.iter().map(|m| m.text.as_str()).collect::<String>();
        assert_eq!(order(&s), "新三");
        s.action(Action::Undo);
        assert_eq!(order(&s), "新二三");
        s.action(Action::Undo);
        assert_eq!(order(&s), "一二三");
        s.action(Action::Redo);
        assert_eq!(order(&s), "新二三");
        s.begin(view, (80., 80.));
        s.append_text("四");
        s.commit_text();
        assert!(!s.enabled(Action::Redo));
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
    fn collapsed_manual_drag_is_not_a_window_click() {
        let v = View::new((800, 600), (800, 600), false);
        let window = Region {
            x: 100,
            y: 60,
            width: 640,
            height: 470,
        };
        for end in [(210., 300.), (210., 160.), (520., 160.)] {
            let mut s = Selection {
                hover: Some(window),
                ..Default::default()
            };
            s.begin(v, (210., 160.));
            s.drag(v, (420., 300.));
            s.drag(v, end);
            s.release();
            assert_eq!(s.confirmed(), None);
        }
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
        s.drag(view, (30., 20.));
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
