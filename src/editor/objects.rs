use super::{Action, Change, CursorIcon, Mark, Point, Region, Selection, Tool, View};

impl Selection {
    pub fn style_tool(&self) -> Tool {
        if self.editing_text() {
            return Tool::Text;
        }
        self.selected_mark().map_or(self.tool, |m| m.tool)
    }

    pub fn style_color(&self) -> usize {
        self.draft
            .as_ref()
            .or_else(|| self.selected_mark())
            .map_or(self.color, |m| m.color)
    }

    pub fn style_font(&self) -> super::TextStyle {
        self.draft
            .as_ref()
            .or_else(|| self.selected_mark())
            .map_or(self.font, |m| m.font)
    }

    pub fn style_filled(&self) -> bool {
        self.selected_mark().map_or(self.filled, |m| m.filled)
    }

    pub fn slide_size(&mut self, value: u8, released: bool) {
        if self.slider_start.is_none() {
            self.slider_start = self.selected_mark().cloned();
        }
        self.set_size(value);
        if released {
            self.finish_slider();
        }
    }

    pub fn finish_slider(&mut self) {
        if let (Some(old), Some(i)) = (self.slider_start.take(), self.selected)
            && !old.same_style(&self.marks[i])
        {
            self.record(Change::Replace(i, old));
        }
    }

    pub(super) fn update_selected(&mut self, action: Action) -> bool {
        let Some(i) = self.selected else { return false };
        if !matches!(
            action,
            Action::SetColor(_)
                | Action::SetWidth(_)
                | Action::ToggleFill
                | Action::ToggleBold
                | Action::SetFontSize(_)
        ) {
            return false;
        }
        // 重编时只改草稿，提交后才进入全局历史；单击改样式则直接作用于原图层。
        let editing = self.editing_text();
        let m = self.draft.as_mut().unwrap_or(&mut self.marks[i]);
        let old = m.clone();
        match action {
            Action::SetColor(color) => m.color = color,
            Action::SetWidth(w) => {
                m.width = f32::from(w) * m.pixels_per_point.clamp(0.5, 4.);
                m.filled = false;
            }
            Action::ToggleFill => m.filled = !m.filled,
            Action::ToggleBold => m.font.bold = !m.font.bold,
            Action::SetFontSize(size) => m.font.size = size,
            _ => unreachable!(),
        }
        if !old.same_style(m) {
            #[cfg(target_os = "macos")]
            {
                m.glyphs = None;
            }
            if !editing && self.slider_start.is_none() {
                self.record(Change::Replace(i, old));
            }
        }
        true
    }

    pub(super) fn grip_at(&self, view: View, p: Point, scale: f64) -> Option<(usize, usize)> {
        let r = self.region?;
        self.selected_mark()?
            .grips()
            .filter_map(|(indices, corner)| {
                if !r.contains_anchor(corner) {
                    return None;
                }
                let (x, y) = view.project_point(corner);
                let d = (x - p.0).hypot(y - p.1);
                (d <= 7. * scale).then_some((d, indices))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, indices)| indices)
    }

    pub fn selected_mark(&self) -> Option<&Mark> {
        if self.editing_text() {
            return None;
        }
        self.marks.get(self.selected?)
    }

    // 顶层草稿直接交给 AppKit。下方已有文字则要在原层绘制，不能盖住后画的标注。
    #[cfg(target_os = "macos")]
    pub(crate) fn canvas_text(&mut self) -> Option<&mut Mark> {
        let i = self.selected?;
        if self.marks[i].tool != Tool::Text || !self.preedit.is_empty() {
            return None;
        }
        if self.editing_text() {
            return self.draft.as_mut().filter(|_| i + 1 < self.marks.len());
        }
        self.marks.get_mut(i)
    }

    pub fn visible_marks(&self) -> impl Iterator<Item = &Mark> {
        // 新建草稿追加到顶层，修改旧文字则在原位置替换，不能盖住后画的图形。
        let slot = self.selected.unwrap_or(self.marks.len());
        self.marks
            .iter()
            .enumerate()
            .map(move |(i, m)| {
                if i == slot {
                    self.draft.as_ref().unwrap_or(m)
                } else {
                    m
                }
            })
            .chain(self.draft.iter().filter(move |_| slot == self.marks.len()))
    }

    pub fn delete_selected(&mut self) {
        self.finish_slider();
        if !self.dragging()
            && !self.editing_text()
            && let Some(i) = self.selected.take()
        {
            let inverse = Change::Remove(i).apply(&mut self.marks);
            self.record(inverse);
            self.toolbar_hover = None;
        }
    }

    pub(super) fn object_at(&self, view: View, at: Point, scale: f64) -> Option<usize> {
        let region = self.region?;
        // 图形和文字工具可直接选中已有标注；连续涂抹必须能从标注上起笔。
        if matches!(self.tool, Tool::Pen | Tool::Mosaic | Tool::Erase)
            || self.editing_text()
            || !region.contains_anchor(at)
        {
            return None;
        }
        // 从顶层向下找。空心图形的内部让给下层标注或选区移动。
        let tolerance = 5. * scale * view.image.0 as f64 / view.extent.0;
        let mut has_mask = false;
        for (i, m) in self.marks.iter().enumerate().rev() {
            if matches!(m.tool, Tool::Erase | Tool::Mosaic) {
                has_mask = true;
                if m.covers(at, region) {
                    return None;
                }
            } else if let Some(ink) = m.hit_point(at, tolerance) {
                // 鼠标在容差带内时，真正命中的笔迹可能已被上层橡皮覆盖。
                if !has_mask
                    || !self.marks[i + 1..]
                        .iter()
                        .any(|mask| mask.covers(ink, region))
                {
                    return Some(i);
                }
            }
        }
        None
    }
}

impl Mark {
    fn same_style(&self, other: &Self) -> bool {
        (self.width, self.color, self.filled, self.font)
            == (other.width, other.color, other.filled, other.font)
    }

    pub fn stamp_step(&self) -> f64 {
        (self.width * if self.tool == Tool::Erase { 1. } else { 3. })
            .round()
            .max(3.) as f64
    }

    pub fn stamp_cells(&self) -> &[(i32, i32)] {
        self.cells.get_or_init(|| {
            let step = self.stamp_step();
            let radius = if self.tool == Tool::Erase { 3 } else { 1 };
            let mut cells = std::collections::BTreeSet::new();
            let mut last = self.points[0];
            for &point in &self.points {
                let dx = point.0 - last.0;
                let dy = point.1 - last.1;
                let steps = (dx.hypot(dy) / step * 2.).ceil().max(1.) as usize;
                for n in 1..=steps {
                    let t = n as f64 / steps as f64;
                    let x = ((last.0 + t * dx) / step).floor() as i32;
                    let y = ((last.1 + t * dy) / step).floor() as i32;
                    for i in -radius..=radius {
                        for j in -radius..=radius {
                            if i * i + j * j <= radius * radius + 1 {
                                cells.insert((x + i, y + j));
                            }
                        }
                    }
                    if cells.len() >= 32768 {
                        break;
                    }
                }
                if cells.len() >= 32768 {
                    break;
                }
                last = point;
            }
            cells.into_iter().collect()
        })
    }

    fn covers(&self, p: Point, region: Region) -> bool {
        if !matches!(self.tool, Tool::Erase | Tool::Mosaic) {
            return false;
        }
        // 右、下边线对应选区内最后一列、最后一行，而非相邻格子。
        let step = self.stamp_step();
        let cell = |v: f64, start: u32, len: u32| {
            (v.clamp(start as f64, ((start + len) as f64).next_down()) / step).floor() as i32
        };
        self.stamp_cells()
            .binary_search(&(
                cell(p.0, region.x, region.width),
                cell(p.1, region.y, region.height),
            ))
            .is_ok()
    }

    // 返回图形上的实际落点，而非放大后的可点击区域中的鼠标位置。
    fn hit_point(&self, p: Point, tolerance: f64) -> Option<Point> {
        // 文字和实心图形只填充到右、下边线的内侧。落在边线时从最后一个格子取样。
        let inside = |at: Point, a: Point, b: Point| {
            let axis = |v: f64, x: f64, y: f64| v.min(x.max(y).next_down()).max(x.min(y));
            (axis(at.0, a.0, b.0), axis(at.1, a.1, b.1))
        };
        if self.tool == Tool::Text {
            let (a, b) = self.bounds();
            return (b.0 > a.0
                && b.1 > a.1
                && p.0 >= a.0 - tolerance
                && p.1 >= a.1 - tolerance
                && p.0 <= b.0 + tolerance
                && p.1 <= b.1 + tolerance)
                .then(|| inside(p, a, b));
        }
        let [a, b] = self.points.as_slice() else {
            return None;
        };
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let (cx, cy) = (a.0 + dx / 2., a.1 + dy / 2.);
        let (x, y) = ((p.0 - cx).abs(), (p.1 - cy).abs());
        let (rx, ry) = (dx.abs() / 2., dy.abs() / 2.);
        let t = tolerance + f64::from(self.width) / 2.;
        match self.tool {
            Tool::Rectangle => {
                if x > rx + t || y > ry + t || (!self.filled && x < rx - t && y < ry - t) {
                    return None;
                }
                if self.filled {
                    return Some(inside(p, *a, *b));
                }
                let mut q = (p.0.clamp(cx - rx, cx + rx), p.1.clamp(cy - ry, cy + ry));
                if x < rx && y < ry {
                    if rx - x < ry - y {
                        q.0 = cx + rx.copysign(p.0 - cx);
                    } else {
                        q.1 = cy + ry.copysign(p.1 - cy);
                    }
                }
                Some(q)
            }
            Tool::Ellipse if rx > 0. && ry > 0. => {
                if (x / (rx + t)).hypot(y / (ry + t)) > 1.
                    || (!self.filled && rx > t && ry > t && (x / (rx - t)).hypot(y / (ry - t)) < 1.)
                {
                    return None;
                }
                let k = (x / rx).hypot(y / ry);
                if self.filled {
                    let k = k.max(1.);
                    return Some(inside((cx + (p.0 - cx) / k, cy + (p.1 - cy) / k), *a, *b));
                }
                if k == 0. {
                    return Some(if rx < ry {
                        (cx + rx, cy)
                    } else {
                        (cx, cy + ry)
                    });
                }
                Some((cx + (p.0 - cx) / k, cy + (p.1 - cy) / k))
            }
            Tool::Arrow => {
                let len = dx.hypot(dy);
                if len == 0. {
                    return None;
                }
                let u = ((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len;
                let v = ((p.1 - a.1) * dx - (p.0 - a.0) * dy) / len;
                let head = Self::arrow_head(len as f32, self.width) as f64;
                // 箭身逐渐变宽，箭头两翼也要能选中，不能只测中心线。
                let shaft = head * 0.145 * (u / (len - 0.88 * head)).clamp(0., 1.);
                let wing = if u >= len - head - tolerance {
                    (len - u) * 0.39
                } else {
                    0.
                };
                if !(-t..=len + t).contains(&u)
                    || v.abs() > tolerance + shaft.max(wing).max(f64::from(self.width) * 0.22)
                {
                    return None;
                }
                let inset = (len / 2.).min(0.5);
                let u = u.clamp(inset, len - inset);
                let half = if u >= len - head {
                    (len - u) * 0.39
                } else {
                    shaft
                };
                let v = v.clamp(-half, half);
                Some((a.0 + (dx * u - dy * v) / len, a.1 + (dy * u + dx * v) / len))
            }
            _ => None,
        }
    }

    pub(crate) fn arrow_head(len: f32, width: f32) -> f32 {
        (len * 0.08 + width * 8.5).min(width * 24.).min(len * 0.44)
    }

    pub(super) fn move_from(&mut self, original: &Self, delta: Point, r: Region) {
        let (a, b) = original.bounds();
        // 按起点计算平移，不累计舍入误差。缩小选区裁掉的部分允许移回，不强行跳位。
        let axis = |d: f64, a: f64, b: f64, origin: u32, size: u32| {
            d.clamp(
                (origin as f64 - a.min(b)).min(0.),
                ((origin + size) as f64 - a.max(b)).max(0.),
            )
        };
        let dx = axis(delta.0, a.0, b.0, r.x, r.width);
        let dy = axis(delta.1, a.1, b.1, r.y, r.height);
        for (point, &(x, y)) in self.points.iter_mut().zip(&original.points) {
            *point = (x + dx, y + dy);
        }
    }

    pub fn bounds(&self) -> (Point, Point) {
        let a = self.points[0];
        if self.tool != Tool::Text {
            return (a, *self.points.last().unwrap());
        }
        let (w, h) = self.text_size.get();
        #[cfg(target_os = "macos")]
        let (w, h) = if let Some((g, ratio)) = &self.glyphs {
            let size = g.size_vec2() * *ratio;
            (f64::from(size.x), f64::from(size.y))
        } else {
            (w, h)
        };
        (a, (a.0 + w, a.1 + h))
    }

    // 一对下标分别指定控制点的横、纵坐标来自哪个端点，也适用于反向框选。
    pub fn grips(&self) -> impl Iterator<Item = ((usize, usize), Point)> + '_ {
        let count = match self.tool {
            Tool::Arrow => 2,
            Tool::Rectangle | Tool::Ellipse => 4,
            _ => 0,
        };
        [(0, 0), (1, 1), (0, 1), (1, 0)]
            .into_iter()
            .take(count)
            .map(|(i, j)| ((i, j), (self.points[i].0, self.points[j].1)))
    }

    pub(super) fn grip_cursor(&self, (i, j): (usize, usize)) -> CursorIcon {
        if self.tool == Tool::Arrow {
            CursorIcon::Crosshair
        } else if (self.points[i].0 < self.points[1 - i].0)
            == (self.points[j].1 < self.points[1 - j].1)
        {
            CursorIcon::NwseResize
        } else {
            CursorIcon::NeswResize
        }
    }

    pub(super) fn resize_from(
        &mut self,
        original: &Self,
        delta: Point,
        r: Region,
        (i, j): (usize, usize),
    ) {
        let x = (original.points[i].0 + delta.0).clamp(r.x as f64, (r.x + r.width) as f64);
        let y = (original.points[j].1 + delta.1).clamp(r.y as f64, (r.y + r.height) as f64);
        let w = (x - original.points[1 - i].0).abs();
        let h = (y - original.points[1 - j].1).abs();
        if (self.tool == Tool::Arrow && w.hypot(h) >= 1.) || (w >= 1. && h >= 1.) {
            self.points[i].0 = x;
            self.points[j].1 = y;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(s: &mut Selection, view: View, tool: Tool, a: Point, b: Point) {
        s.action(Action::Tool(tool));
        assert!(s.begin(view, a));
        s.drag(view, b);
        s.release();
        s.action(Action::Tool(Tool::Select));
    }

    #[test]
    fn direct_edit_blank_click_deselects_without_an_invisible_stroke() {
        let v = View::new((800, 600), (800, 600), false);
        for tool in [Tool::Arrow, Tool::Rectangle, Tool::Ellipse] {
            let mut s = Selection::full(v.image);
            draw(&mut s, v, Tool::Arrow, (40., 80.), (250., 80.));
            s.action(Action::Tool(tool));
            for point in [(120., 80.), (350., 210.)] {
                s.begin(v, point);
                s.drag(v, point);
                s.release();
            }
            assert!(s.selected_mark().is_none());
            assert_eq!(s.marks.len(), 1);
            s.action(Action::Undo);
            assert!(s.marks.is_empty());
        }
    }

    #[test]
    fn direct_edit_allows_brush_strokes_and_explicit_overlap() {
        let v = View::new((800, 600), (800, 600), false);
        for tool in [Tool::Pen, Tool::Mosaic, Tool::Erase, Tool::Arrow] {
            let mut s = Selection::full(v.image);
            draw(&mut s, v, Tool::Arrow, (40., 80.), (250., 80.));
            s.action(Action::Tool(tool));
            if tool == Tool::Arrow {
                assert_eq!(s.cursor(v, (100., 80.), 1., None), CursorIcon::Grab);
                s.press_new(v, (100., 80.), 1.);
            } else {
                s.begin(v, (100., 80.));
            }
            s.drag(v, (150., 130.));
            s.release();
            assert_eq!(s.marks.len(), 2);
            assert_eq!(s.marks[1].tool, tool);
            assert_eq!(s.marks[0].points[0], (40., 80.));
        }
    }

    #[test]
    fn direct_edit_without_switching_tools() {
        let v = View::new((800, 600), (800, 600), false);
        for tool in [Tool::Arrow, Tool::Rectangle, Tool::Ellipse, Tool::Text] {
            let mut s = Selection::full(v.image);
            s.action(Action::Tool(Tool::Arrow));
            s.begin(v, (40., 80.));
            s.drag(v, (250., 80.));
            s.release();
            if tool != Tool::Arrow {
                s.action(Action::Tool(tool));
            }
            s.begin(v, (120., 80.));
            s.drag(v, (130., 100.));
            s.release();
            assert_eq!(s.marks.len(), 1, "{tool:?} 不应新建对象");
            assert_eq!(s.marks[0].points[0], (50., 100.));
            assert_eq!(s.tool, tool);
            assert_eq!(s.style_tool(), Tool::Arrow);
            s.begin(v, (260., 100.));
            s.drag(v, (300., 130.));
            s.release();
            assert_eq!(s.marks[0].points[1], (300., 130.));
            s.begin(v, (410., 150.));
            assert_eq!(s.draft.as_ref().unwrap().tool, tool);
        }
    }

    fn annotated_text(v: View) -> Selection {
        let mut s = Selection::full(v.image);
        s.action(Action::Tool(Tool::Text));
        s.begin(v, (100., 100.));
        s.append_text("示例文字");
        s.commit_text();
        s.marks[0].text_size.set((80., 24.));
        s
    }

    fn reopen(s: &mut Selection, v: View) {
        for _ in 0..2 {
            s.begin(v, (110., 110.));
            s.release();
        }
        assert!(s.editing_text());
    }

    #[test]
    fn direct_edit_single_click_text_changes_style_not_drawing_defaults() {
        let v = View::new((800, 600), (800, 600), false);
        let mut s = annotated_text(v);
        s.action(Action::Tool(Tool::Arrow));
        s.begin(v, (110., 110.));
        s.release();
        assert_eq!(s.style_tool(), Tool::Text);
        assert!(!s.editing_text());
        s.action(Action::SetColor(3));
        s.action(Action::ToggleBold);
        s.slide_size(24, false);
        s.slide_size(32, true);
        assert_eq!(
            (s.style_color(), s.size_value(), s.style_font().bold),
            (3, 32, true)
        );
        assert_eq!(
            (s.tool, s.color, s.font.size, s.font.bold),
            (Tool::Arrow, 0, 16, false)
        );
        s.action(Action::Undo);
        assert_eq!((s.marks[0].font.size, s.marks[0].font.bold), (16, true));
        s.action(Action::Redo);
        assert_eq!(s.marks[0].font.size, 32);
        s.begin(v, (400., 210.));
        assert_eq!(s.draft.as_ref().unwrap().tool, Tool::Arrow);
    }

    #[test]
    fn direct_edit_text_and_keep_drawing() {
        let v = View::new((800, 600), (800, 600), false);
        let mut s = annotated_text(v);
        reopen(&mut s, v);
        assert_eq!(s.draft.as_ref().unwrap().text, "示例文字");
        s.append_text("二");
        s.commit_text();
        assert_eq!(s.marks.len(), 1);
        assert_eq!(s.marks[0].text, "示例文字二");
    }

    #[test]
    fn direct_edit_history_is_frozen_even_for_empty_revisions() {
        let v = View::new((800, 600), (800, 600), false);
        let mut s = annotated_text(v);
        draw(&mut s, v, Tool::Rectangle, (300., 170.), (420., 240.));
        s.action(Action::Undo);
        reopen(&mut s, v);
        s.draft.as_mut().unwrap().text.clear();
        assert!(!s.enabled(Action::Redo));
        s.action(Action::Redo);
        assert!(s.editing_text());
        s.discard_text();
        s.action(Action::Redo);
        assert_eq!(s.marks.len(), 2);
        reopen(&mut s, v);
        s.action(Action::Undo);
        assert!(s.editing_text());
        assert_eq!(s.marks.len(), 2);
    }

    #[test]
    fn direct_edit_keeps_text_under_later_layers() {
        let v = View::new((800, 600), (800, 600), false);
        let mut s = annotated_text(v);
        draw(&mut s, v, Tool::Rectangle, (145., 90.), (255., 140.));
        reopen(&mut s, v);
        s.append_text("新");
        #[cfg(target_os = "macos")]
        assert_eq!(s.canvas_text().unwrap().text, "示例文字新");
        let mut it = s.visible_marks();
        assert_eq!(it.next().unwrap().text, "示例文字新");
        assert_eq!(it.next().unwrap().tool, Tool::Rectangle);
        assert!(it.next().is_none());
    }

    #[test]
    fn direct_edit_edge_drag_preserves_region_and_history() {
        let v = View::new((900, 650), (900, 650), false);
        for (end, to) in [
            ((600., 175.), (535., 190.)),
            ((280., 400.), (255., 360.)),
            ((600., 400.), (550., 310.)),
        ] {
            let mut s = Selection::default();
            s.begin(v, (40., 40.));
            s.drag(v, (600., 400.));
            s.release();
            let region = s.region;
            draw(&mut s, v, Tool::Rectangle, (60., 60.), (220., 120.));
            draw(&mut s, v, Tool::Arrow, (260., 175.), end);
            s.action(Action::Tool(Tool::Arrow));
            let original = s.marks[1].points.clone();
            s.begin(v, end);
            s.drag(v, to);
            s.release();
            assert_eq!(s.marks.len(), 2, "拖动端点 {end:?} 应保留所有图层");
            assert_eq!(s.region, region);
            assert_eq!(s.marks[1].points[1], to);
            s.action(Action::Undo);
            assert_eq!(s.marks[1].points, original);
            s.action(Action::Undo);
            assert_eq!(s.marks.len(), 1);
        }
    }

    #[test]
    fn direct_edit_edge_survives_fractional_view_round_trip() {
        let size = (900, 650);
        let v = View::new(size, size, false);
        let mut s = Selection::default();
        s.begin(v, (40., 40.));
        s.drag(v, (600., 400.));
        s.release();
        let crop = s.region;
        draw(&mut s, v, Tool::Arrow, (280., 175.), (600., 175.));
        s.action(Action::Tool(Tool::Arrow));
        let fit = View::new((483, 500), size, true);
        let p = fit.project(600, 175);
        assert_eq!(s.cursor(fit, p, 1., None), CursorIcon::Grab);
        s.begin(fit, p);
        s.drag(fit, fit.project(550, 180));
        s.release();
        assert_eq!(s.region, crop);
        assert_eq!(s.marks.len(), 1);
        assert!((s.marks[0].points[1].0 - 550.).abs() < 1e-6);
    }

    #[test]
    fn direct_edit_edge_overlap_starts_new_stroke_inside_crop() {
        let v = View::new((900, 650), (900, 650), false);
        for x in [599., 600., 603.] {
            let mut s = Selection::default();
            s.begin(v, (40., 40.));
            s.drag(v, (600., 400.));
            s.release();
            let region = s.region;
            draw(&mut s, v, Tool::Arrow, (280., 175.), (650., 175.));
            s.action(Action::Tool(Tool::Arrow));
            s.begin(v, (390., 175.));
            s.release();
            assert!(s.selected_mark().is_some());
            s.press_new(v, (x, 175.), 1.);
            s.drag(v, (535., 190.));
            s.release();
            assert_eq!(s.marks.len(), 2, "从蓝色端点叠画，起点 x={x}");
            assert_eq!(s.marks[1].points[0], (x.min(600.), 175.));
            assert_eq!(s.region, region);
            s.action(Action::Undo);
            assert_eq!(s.marks.len(), 1);
            assert_eq!(s.marks[0].points[1], (600., 175.));
        }
    }

    #[test]
    fn direct_edit_erased_arrow_cannot_be_dragged_from_its_hit_margin() {
        let v = View::new((900, 650), (900, 650), false);
        for x in [120., 130., 133., 140.] {
            let mut s = Selection::full(v.image);
            draw(&mut s, v, Tool::Arrow, (113., 142.), (129., 142.));
            let original = s.marks[0].points.clone();
            draw(&mut s, v, Tool::Erase, (120., 141.), (120., 141.));
            s.action(Action::Tool(Tool::Arrow));
            s.begin(v, (x, 142.));
            s.drag(v, (300., 230.));
            s.release();
            assert_eq!(s.marks[0].points, original, "从 x={x} 不能拖出已擦掉的箭头");
            assert_eq!(s.marks.len(), 3);
            s.action(Action::Undo);
            s.action(Action::Undo);
            assert_eq!(s.object_at(v, (133., 142.), 1.), Some(0));
        }
    }

    #[test]
    fn direct_edit_erased_shapes_do_not_intercept_nearby_drawing() {
        let v = View::new((800, 600), (800, 600), false);
        for tool in [Tool::Rectangle, Tool::Ellipse, Tool::Text] {
            let mut s = Selection::full(v.image);
            if tool == Tool::Text {
                s.action(Action::Tool(tool));
                s.begin(v, (114., 139.));
                s.append_text("A");
                s.commit_text();
                s.marks[0].text_size.set((15., 6.));
            } else {
                draw(&mut s, v, tool, (114., 139.), (129., 145.));
            }
            assert_eq!(s.object_at(v, (133., 142.), 1.), Some(0));
            draw(&mut s, v, Tool::Erase, (120., 141.), (120., 141.));
            assert_eq!(s.object_at(v, (133., 142.), 1.), None, "{tool:?}");
        }
    }

    #[test]
    fn direct_edit_erased_fill_ending_on_stamp_edge_is_not_selectable() {
        let v = View::new((800, 600), (800, 600), false);
        for tool in [Tool::Rectangle, Tool::Ellipse] {
            let mut s = Selection::full(v.image);
            s.action(Action::Tool(tool));
            s.action(Action::ToggleFill);
            s.begin(v, (114., 139.));
            s.drag(v, (132., 145.));
            s.release();
            draw(&mut s, v, Tool::Erase, (120., 141.), (120., 141.));
            assert_eq!(s.object_at(v, (133., 142.), 1.), None, "{tool:?}");
        }
    }

    #[test]
    fn direct_edit_mask_does_not_hide_nearby_visible_ink() {
        let v = View::new((800, 600), (800, 600), false);
        let mut s = Selection::full(v.image);
        draw(&mut s, v, Tool::Arrow, (113., 142.), (214., 142.));
        draw(&mut s, v, Tool::Erase, (120., 141.), (120., 141.));
        // 擦掉起点，但 132 以右的箭身仍然可见；其旁的空白也保留正常点击容差。
        assert_eq!(s.object_at(v, (133., 146.), 1.), Some(0));
        assert_eq!(s.object_at(v, (120., 142.), 1.), None);
    }

    #[test]
    fn direct_edit_skips_erased_ink_but_not_newer_objects() {
        let v = View::new((800, 600), (800, 600), false);
        let mut s = Selection::full(v.image);
        draw(&mut s, v, Tool::Arrow, (110., 140.), (260., 140.));
        draw(&mut s, v, Tool::Erase, (140., 100.), (140., 185.));
        assert_eq!(s.object_at(v, (140., 140.), 1.), None);
        assert_eq!(s.object_at(v, (210., 140.), 1.), Some(0));
        draw(&mut s, v, Tool::Arrow, (140., 100.), (140., 180.));
        assert_eq!(s.object_at(v, (140., 140.), 1.), Some(2));
        s.action(Action::Undo);
        s.action(Action::Undo);
        assert_eq!(s.object_at(v, (140., 140.), 1.), Some(0));
    }

    #[test]
    fn edit_under_outline_preserves_selection_order_and_single_step_history() {
        let v = View::new((500, 300), (1000, 600), false);
        let mut s = Selection::full(v.image);
        draw(&mut s, v, Tool::Arrow, (40., 60.), (140., 60.));
        draw(&mut s, v, Tool::Rectangle, (30., 30.), (200., 180.));
        let region = s.region;
        let original = s.marks[0].points.clone();
        let top = s.marks[1].points.clone();
        s.begin(v, (80., 60.));
        assert_eq!(s.selected_mark().unwrap().tool, Tool::Arrow);
        assert!(s.confirmed().is_none());
        s.drag(v, (100., 80.));
        s.drag(v, (120., 90.));
        s.release();
        assert_eq!(s.confirmed(), region);
        assert_eq!(s.marks[0].points, [(160., 180.), (360., 180.)]);
        assert_eq!(s.marks[1].points, top);
        s.action(Action::Undo);
        assert_eq!(s.marks[0].points, original);
        s.begin(v, (80., 60.));
        s.release();
        assert!(s.enabled(Action::Redo));
        s.action(Action::Redo);
        s.begin(v, (120., 90.));
        s.release();
        s.delete_selected();
        assert_eq!(s.marks.len(), 1);
        assert_eq!(s.marks[0].points, top);
        s.action(Action::Undo);
        assert_eq!(s.marks[0].tool, Tool::Arrow);
        assert_eq!(s.marks[1].points, top);
    }

    #[test]
    fn crop_handle_wins_unless_object_grip_is_shown() {
        let v = View::new((500, 300), (500, 300), false);
        let mut s = Selection::default();
        s.begin(v, (40., 40.));
        s.drag(v, (440., 240.));
        s.release();
        draw(&mut s, v, Tool::Arrow, (160., 140.), (440., 140.));
        s.begin(v, (439., 140.));
        s.drag(v, (438., 140.));
        s.release();
        assert_eq!(s.region.unwrap().width, 399);
        assert_eq!(s.marks[0].points[1], (440., 140.));
        s.action(Action::Tool(Tool::Select));
        s.begin(v, (439., 140.));
        s.drag(v, (440., 140.));
        s.release();
        s.begin(v, (220., 140.));
        s.release();
        s.begin(v, (440., 140.));
        s.drag(v, (395., 80.));
        s.release();
        assert_eq!(s.marks[0].points[1], (395., 80.));
        assert_eq!(s.region.unwrap().width, 400);
    }

    #[test]
    fn history_is_bounded_and_reset_removes_old_layer_references() {
        let v = View::new((400, 300), (400, 300), false);
        let mut s = Selection::full(v.image);
        draw(&mut s, v, Tool::Arrow, (40., 80.), (240., 80.));
        s.begin(v, (130., 80.));
        s.release();
        for _ in 0..300 {
            s.action(Action::Color);
        }
        assert_eq!(s.history.len(), 256);
        while s.enabled(Action::Undo) {
            s.action(Action::Undo);
        }
        assert_eq!(s.marks.len(), 1);
        s.reset();
        assert!(!s.enabled(Action::Redo));
        assert!(s.selected_mark().is_none() && s.marks.is_empty());
    }

    #[test]
    fn double_click_revises_only_the_text_and_escape_keeps_original() {
        let v = View::new((600, 400), (600, 400), false);
        let mut s = Selection::full(v.image);
        draw(&mut s, v, Tool::Arrow, (30., 50.), (200., 50.));
        s.action(Action::Tool(Tool::Text));
        s.begin(v, (50., 100.));
        s.append_text("中文");
        s.commit_text();
        s.marks[1].text_size.set((55., 24.));
        draw(&mut s, v, Tool::Rectangle, (290., 40.), (500., 240.));
        let edit = |s: &mut Selection| {
            for _ in 0..2 {
                s.begin(v, (90., 110.));
                s.release();
            }
            assert!(s.editing_text());
            assert_eq!(s.draft.as_ref().unwrap().text, "中文");
            assert_eq!(s.visible_marks().count(), 3);
            assert!(s.confirmed().is_none());
        };
        edit(&mut s);
        s.append_text("暂存");
        s.discard_text();
        assert_eq!(s.marks[1].text, "中文");
        edit(&mut s);
        s.action(Action::SetColor(4));
        s.action(Action::ToggleBold);
        s.set_size(24);
        s.append_text("修改");
        s.commit_text();
        assert_eq!(s.marks[1].text, "中文修改");
        assert_eq!(s.marks[1].font.size, 24);
        assert!(s.marks[1].font.bold);
        assert_eq!(s.marks[1].color, 4);
        s.action(Action::Undo);
        assert_eq!(s.marks[1].text, "中文");
        assert_eq!(s.marks[1].color, 0);
        assert_eq!(s.marks[2].tool, Tool::Rectangle);
        edit(&mut s);
        s.commit_text();
        assert!(s.enabled(Action::Redo));
        edit(&mut s);
        s.draft.as_mut().unwrap().text.clear();
        s.commit_text();
        assert_eq!(s.marks.len(), 2);
        assert!(!s.enabled(Action::Redo));
        s.action(Action::Undo);
        assert_eq!(s.marks[1].text, "中文");
    }

    #[test]
    fn shape_styles_are_local_and_slider_drag_is_one_step() {
        let v = View::new((500, 300), (1000, 600), false);
        let mut s = Selection::full(v.image);
        draw(&mut s, v, Tool::Rectangle, (60., 40.), (300., 210.));
        s.begin(v, (100., 40.));
        s.release();
        assert_eq!(s.style_tool(), Tool::Rectangle);
        s.action(Action::SetColor(3));
        s.action(Action::ToggleFill);
        s.slide_size(5, false);
        s.slide_size(8, true);
        assert_eq!(
            (s.marks[0].width, s.marks[0].color, s.marks[0].filled),
            (16., 3, false)
        );
        assert_eq!((s.color, s.filled), (0, false));
        s.action(Action::Undo);
        assert_eq!((s.marks[0].width, s.marks[0].filled), (6., true));
        s.action(Action::Undo);
        assert!(!s.marks[0].filled);
        s.action(Action::Undo);
        assert_eq!(s.marks[0].color, 0);
    }

    #[test]
    fn grips_edit_one_end_or_corner_without_moving_crop() {
        let v = View::new((640, 480), (640, 480), false);
        for tool in [Tool::Arrow, Tool::Rectangle, Tool::Ellipse] {
            let mut s = Selection::full(v.image);
            draw(&mut s, v, tool, (210., 180.), (50., 80.));
            let arrow = tool == Tool::Arrow;
            s.begin(v, (130., if arrow { 130. } else { 80. }));
            s.release();
            let from = (if arrow { 50. } else { 210. }, 80.);
            s.begin(v, from);
            s.drag(v, (320., 60.));
            s.release();
            assert_eq!(
                s.marks[0].points[0],
                (if arrow { 210. } else { 320. }, 180.)
            );
            assert_eq!(s.marks[0].points[1], (if arrow { 320. } else { 50. }, 60.));
            assert_eq!(s.region.unwrap().width, 640);
            s.action(Action::Undo);
            assert_eq!(s.marks[0].points, [(210., 180.), (50., 80.)]);
        }
    }

    #[test]
    fn ellipse_hit_respects_fill_and_clamps_move_to_region() {
        let v = View::new((400, 300), (400, 300), false);
        let mut s = Selection::full(v.image);
        draw(&mut s, v, Tool::Ellipse, (150., 120.), (50., 40.));
        assert_eq!(s.object_at(v, (50., 40.), 1.), None);
        assert_eq!(s.object_at(v, (50., 80.), 1.), Some(0));
        assert_eq!(s.object_at(v, (100., 80.), 1.), None);
        s.marks[0].filled = true;
        s.begin(v, (100., 80.));
        s.drag(v, (500., -50.));
        s.release();
        assert_eq!(s.marks[0].points, [(400., 80.), (300., 0.)]);
    }
}
