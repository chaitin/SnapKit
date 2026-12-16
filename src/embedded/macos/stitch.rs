use crate::platform;
use image::RgbaImage;
use std::{collections::VecDeque, ops::Range};

const SAMPLES: usize = 64;
type Row = [[u8; 3]; SAMPLES];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Update {
    Added,
    Prepended,
    Revisited,
    Still,
    Miss,
    Ambiguous,
    Limit,
}

fn profile(bytes: &[u8], width: usize) -> Vec<Row> {
    let pad = width / 24;
    bytes
        .chunks_exact(width * 4)
        .map(|line| {
            std::array::from_fn(|i| {
                let x = pad + (width - 2 * pad - 1) * i / (SAMPLES - 1);
                [line[4 * x], line[4 * x + 1], line[4 * x + 2]]
            })
        })
        .collect()
}
fn distance(a: [u8; 3], b: [u8; 3]) -> u8 {
    a[0].abs_diff(b[0])
        .max(a[1].abs_diff(b[1]))
        .max(a[2].abs_diff(b[2]))
}

struct Join {
    // 新窗口相对上一帧在文档中的位移，向上为负。
    shift: isize,
    header: usize,
    footer: usize,
}

struct Step {
    inserted: Range<usize>,
    viewport: usize,
    header: usize,
    footer: usize,
}

// 同位置未动的边缘通常是导航栏或底栏；正文内只用发生移动的特征，忽略固定侧栏。
fn align(old: &[Row], new: &[Row]) -> Result<Join, Update> {
    let h = new.len();
    let moving: Vec<_> = (0..h)
        .map(|y| {
            (0..SAMPLES)
                .filter(|&x| distance(old[y][x], new[y][x]) > 6)
                .take(2)
                .count()
                >= 2
        })
        .collect();
    let Some(first) = moving.iter().position(|v| *v) else {
        return Err(Update::Still);
    };
    let top = first.min(h / 4);
    let footer = moving.iter().rev().take_while(|v| !**v).count().min(h / 4);
    let end = h - footer;
    let body = end - top;
    let overlap = (body / 5).max(32);
    if body <= overlap {
        return Err(Update::Miss);
    }
    // 沿垂直方向均匀抽样。每个水平分区只取一个高对比点，避免一块动画支配整幅图。
    let mut anchors = Vec::new();
    for y in (top..end).step_by(body.div_ceil(192)) {
        if !moving[y] {
            continue;
        }
        for band in 0..4 {
            let start = band * SAMPLES / 4;
            let (diff, x) = (start..start + SAMPLES / 4)
                .map(|x| (distance(old[y][x], new[y][x]), x))
                .max()
                .unwrap();
            if diff > 6 {
                anchors.push((y, x));
            }
        }
    }
    if anchors.len() < 8 {
        return Err(Update::Still);
    }
    let mut best = (f32::INFINITY, 0);
    let mut second = f32::INFINITY;
    // 新旧两帧用同一组特征同时评估两个方向，避免受触控板自然滚动设置影响。
    let max_shift = (body - overlap) as isize;
    for shift in (-max_shift..0).chain(1..=max_shift) {
        let start_y = top + (-shift).max(0) as usize;
        let end_y = end - shift.max(0) as usize;
        let start = anchors.partition_point(|&(y, _)| y < start_y);
        let mut total = 0;
        let mut good = 0;
        let mut loss = 0u32;
        let mut span = None;
        let mut last = 0;
        for &(y, x) in &anchors[start..] {
            if y >= end_y {
                break;
            }
            let delta = distance(new[y][x], old[(y as isize + shift) as usize][x]);
            total += 1;
            // 封顶的残差容忍视频、光标闪烁和小幅色差，保留精确像素对齐的优势。
            loss += u32::from(delta.min(32));
            if delta <= 7 {
                good += 1;
                span.get_or_insert(y);
                last = y;
            }
        }
        if good < 8
            || good * 100 < total * 65
            || last - span.unwrap_or(last) < (end_y - start_y) / 5
        {
            continue;
        }
        let cost = loss as f32 / total as f32;
        if cost < best.0 {
            second = best.0;
            best = (cost, shift);
        } else {
            second = second.min(cost);
        }
    }
    if best.1 == 0 || best.0 > 11. {
        return Err(Update::Miss);
    }
    if second <= best.0 * 1.10 + 0.45 {
        return Err(Update::Ambiguous);
    }
    Ok(Join {
        shift: best.1,
        header: top,
        footer,
    })
}

pub(super) struct Strip {
    width: usize,
    pixels: VecDeque<u8>,
    previous: Vec<Row>,
    // 仅记录当前视口在已拼长图中的行偏移，折返时不重复插入。
    viewport: usize,
    steps: Vec<Step>,
    max_edge: u32,
}
impl Strip {
    pub fn new(first: RgbaImage, max_edge: u32) -> Self {
        let width = first.width() as usize;
        let previous = profile(&first, width);
        Self {
            width,
            previous,
            pixels: first.into_raw().into(),
            viewport: 0,
            steps: Vec::new(),
            max_edge,
        }
    }
    pub fn height(&self) -> u32 {
        (self.pixels.len() / (self.width * 4)) as u32
    }
    pub fn can_undo(&self) -> bool {
        !self.steps.is_empty()
    }
    pub fn undo(&mut self) {
        if let Some(Step {
            inserted,
            viewport,
            header,
            footer,
        }) = self.steps.pop()
        {
            let stride = self.width * 4;
            self.pixels.drain(inserted);
            self.viewport = viewport;
            // 恢复插入前的视口。固定头尾只保留在长图的两端，不能从中间的正文采样。
            let bytes = self.pixels.make_contiguous();
            let from = viewport * stride;
            let to = from + self.previous.len() * stride;
            self.previous = profile(&bytes[from..to], self.width);
            self.previous[..header]
                .copy_from_slice(&profile(&bytes[..header * stride], self.width));
            let end = self.previous.len() - footer;
            self.previous[end..].copy_from_slice(&profile(
                &bytes[bytes.len() - footer * stride..],
                self.width,
            ));
        }
    }
    pub fn append(&mut self, next: RgbaImage) -> Update {
        let h = self.previous.len();
        if next.dimensions() != (self.width as u32, h as u32) {
            return Update::Miss;
        }
        let rows = profile(&next, self.width);
        let join = match align(&self.previous, &rows) {
            Ok(j) => j,
            Err(reason) => return reason,
        };
        let last = self.height() as usize - h;
        let up = join.shift < 0;
        let distance = join.shift.unsigned_abs();
        let covered = if up {
            self.viewport
        } else {
            last - self.viewport
        };
        let extra = distance.saturating_sub(covered);
        if extra == 0 {
            self.viewport = (self.viewport as isize + join.shift) as usize;
            self.previous = rows;
            return Update::Revisited;
        }
        let stride = self.width * 4;
        let height = self.height() + extra as u32;
        if height > self.max_edge
            || platform::check_size((self.width as u32, height)).is_err()
            || self.pixels.try_reserve(stride * extra).is_err()
        {
            return Update::Limit;
        }
        // 把插入点临时旋转到双端队列末尾，只搬动固定栏和新增行，避免每次上滚都复制整张图。
        let count = extra * stride;
        let (pos, src) = if up {
            (join.header * stride, join.header * stride)
        } else {
            (
                self.pixels.len() - join.footer * stride,
                (h - join.footer - extra) * stride,
            )
        };
        self.pixels.rotate_left(pos);
        self.pixels.extend(&next.as_raw()[src..src + count]);
        self.pixels.rotate_right(pos + count);
        self.steps.push(Step {
            inserted: pos..pos + count,
            viewport: self.viewport,
            header: join.header,
            footer: join.footer,
        });
        self.viewport = if up { 0 } else { last + extra };
        self.previous = rows;
        if up { Update::Prepended } else { Update::Added }
    }
    pub fn thumbnail(&self) -> RgbaImage {
        let h = self.height() as usize;
        let ratio = (self.width as f64 / 368.).max(h as f64 / 900.).max(1.);
        let w = (self.width as f64 / ratio).round().max(1.) as u32;
        let th = (h as f64 / ratio).round().max(1.) as u32;
        RgbaImage::from_fn(w, th, |x, y| {
            let offset = 4
                * ((y as usize * h / th as usize) * self.width
                    + x as usize * self.width / w as usize);
            image::Rgba(std::array::from_fn(|c| self.pixels[offset + c]))
        })
    }
    pub fn finish(self) -> RgbaImage {
        RgbaImage::from_raw(self.width as u32, self.height(), self.pixels.into()).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn page(y: u32) -> RgbaImage {
        RgbaImage::from_fn(160, 200, |x, j| {
            image::Rgba([x as u8, (j + y) as u8, ((j + y) >> 8) as u8, 255])
        })
    }
    #[test]
    fn stitches_only_new_rows_and_can_go_back() {
        let mut s = Strip::new(page(0), 16384);
        assert_eq!(s.append(page(80)), Update::Added);
        assert_eq!(s.append(page(150)), Update::Added);
        assert_eq!(s.height(), 350);
        s.append(page(150));
        s.append(page(500));
        s.append(page(10));
        assert_eq!(s.height(), 350);
        s.undo();
        assert_eq!(s.height(), 280);
        s.append(page(190));
        let result = s.finish();
        assert_eq!(result.dimensions(), (160, 390));
        assert_eq!(
            image::imageops::crop_imm(&result, 0, 190, 160, 200).to_image(),
            page(190)
        );
    }
    #[test]
    fn ambiguous_rows_and_mismatched_dimensions_are_rejected() {
        let stripes = |offset| {
            RgbaImage::from_fn(128, 200, |_, y| {
                image::Rgba([((y + offset) % 20u32) as u8, 0, 0, 255])
            })
        };
        let mut s = Strip::new(stripes(0), 16384);
        assert_eq!(s.append(stripes(7)), Update::Ambiguous);
        assert_eq!(s.append(page(50)), Update::Miss);
        assert!(!s.can_undo());
    }
    fn pixel(x: u32, y: u32) -> image::Rgba<u8> {
        let v = (y.wrapping_mul(123456789) ^ x.wrapping_mul(90111)).wrapping_mul(44657);
        image::Rgba([(v >> 8) as u8, (v >> 16) as u8, (v >> 24) as u8, 255])
    }
    fn document(offset: u32) -> RgbaImage {
        RgbaImage::from_fn(320, 360, |x, y| {
            if (32..332).contains(&y) {
                pixel(x, y + offset)
            } else {
                pixel(x, y)
            }
        })
    }
    #[test]
    fn ignores_headers_footers_and_local_animation() {
        let mut s = Strip::new(document(0), 16384);
        for offset in [65, 160, 325] {
            let mut frame = document(offset);
            for (x, y, p) in frame.enumerate_pixels_mut() {
                if x < 60 && (70..180).contains(&y) {
                    *p = pixel(x, offset * 3 + y);
                }
                if x % 8 == 1 {
                    p.0[1] = p.0[1].saturating_add(2);
                }
            }
            assert_eq!(s.append(frame), Update::Added);
        }
        assert_eq!(s.height(), 685);
        s.undo();
        let image = s.finish();
        for y in 0..520 {
            assert_eq!(
                *image.get_pixel(100, y),
                pixel(100, if y >= 492 { y - 160 } else { y })
            );
        }
    }
    #[test]
    fn extend_both_ends_and_undo_without_duplicating_fixed_rows() {
        let mut s = Strip::new(document(300), 16384);
        for (offset, expected, height) in [
            (180, Update::Prepended, 480),
            (90, Update::Prepended, 570),
            (210, Update::Revisited, 570),
            (350, Update::Added, 620),
            (480, Update::Added, 750),
            (350, Update::Revisited, 750),
            (175, Update::Revisited, 750),
            (40, Update::Prepended, 800),
        ] {
            assert_eq!(s.append(document(offset)), expected, "offset={offset}");
            assert_eq!(s.height(), height);
        }
        assert_eq!(s.thumbnail().dimensions(), (320, 800));
        let preview = s.thumbnail();
        for y in 0..800 {
            let src_y = if y < 32 {
                y
            } else if y >= 772 {
                y - 440
            } else {
                y + 40
            };
            assert_eq!(*preview.get_pixel(137, y), pixel(137, src_y));
        }
        s.undo();
        assert_eq!(s.append(document(40)), Update::Prepended);
        for _ in 0..5 {
            s.undo();
        }
        assert!(!s.can_undo());
        assert_eq!(s.finish(), document(300));
    }
    #[test]
    fn upward_limit_and_wrong_frame_do_not_move_the_reference() {
        let mut s = Strip::new(document(500), 500);
        assert_eq!(s.append(document(300)), Update::Limit);
        assert_eq!(s.append(document(0)), Update::Miss);
        assert_eq!(s.append(document(420)), Update::Prepended);
        assert_eq!(s.height(), 440);
        s.undo();
        assert_eq!(s.finish(), document(500));
    }
    #[test]
    fn sparse_chat_rows_and_hover_changes_in_both_directions() {
        let chat = |start: u32, hover: u32| {
            RgbaImage::from_fn(480, 500, |x, y| {
                let row = y + start;
                let id = row / 63;
                if !(35..481).contains(&y) {
                    return image::Rgba([238, 238, 238, 255]);
                }
                if (18..59).contains(&x) && (10..51).contains(&(row % 63)) {
                    return pixel(x, row);
                }
                if (76..(138 + id * 17 % 165)).contains(&x)
                    && (15..27).contains(&(row % 63))
                    && (x + id) % 7 < 5
                {
                    return image::Rgba([48, 48, 48, 255]);
                }
                let gray = if id == hover { 236 } else { 255 };
                image::Rgba([gray, gray, gray, 255])
            })
        };
        let mut s = Strip::new(chat(420, 9), 16384);
        assert_eq!(s.append(chat(304, 7)), Update::Prepended);
        assert_eq!(s.append(chat(470, 10)), Update::Added);
        assert_eq!(s.height(), 666);
    }
    #[test]
    fn recovers_after_skipped_frame_and_preserves_last_preview_on_miss() {
        let mut s = Strip::new(document(400), 16384);
        assert_eq!(s.append(document(310)), Update::Prepended);
        let saved = s.thumbnail();
        assert_eq!(s.append(document(0)), Update::Miss);
        assert_eq!(s.thumbnail(), saved);
        assert_eq!(s.append(document(215)), Update::Prepended);
        assert_eq!(s.height(), 545);
    }
    #[test]
    fn rejects_fast_jump_and_respects_gpu_limit() {
        let mut s = Strip::new(document(0), 490);
        assert_eq!(s.append(document(310)), Update::Miss);
        assert_eq!(s.append(document(150)), Update::Limit);
        assert_eq!(s.append(document(0)), Update::Still);
        assert_eq!(s.height(), 360);
    }
}
