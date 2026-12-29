//! X11 只负责显示和交互。将共用浮条绘制到本地 BGRX 位图，避免核心字体的单字节限制。
use super::*;
use crate::recording::strip::paint::{BG, Canvas};
use ab_glyph::{Font, FontVec, ScaleFont, point};

pub(super) struct Raster {
    width: usize,
    pixels: Vec<[u8; 4]>,
    latin: FontVec,
    chinese: Option<FontVec>,
}

fn bgr(rgb: u32) -> [u8; 4] {
    [rgb as u8, (rgb >> 8) as u8, (rgb >> 16) as u8, 255]
}

fn blend(pixel: &mut [u8; 4], color: [u8; 4], alpha: f32) {
    if alpha >= 1.0 {
        *pixel = color;
    } else if alpha > 0.0 {
        for (dst, src) in pixel.iter_mut().zip(color) {
            *dst = (f32::from(*dst) * (1.0 - alpha) + f32::from(src) * alpha).round() as u8;
        }
    }
}

impl Raster {
    pub fn new(view: &mut Strip) -> Result<Self> {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        let face = |cjk| {
            let data = crate::render::fonts::select(&db, cjk, true)
                .or_else(|| crate::render::fonts::select(&db, cjk, false))?;
            FontVec::try_from_vec_and_index(data.font.into_owned(), data.index).ok()
        };
        let latin = face(false)
            .or_else(|| {
                let fonts = egui::FontDefinitions::default();
                FontVec::try_from_vec(fonts.font_data.get("Ubuntu-Light")?.font.to_vec()).ok()
            })
            .ok_or(Error::Unavailable)?;
        let chinese = view.zh.then(|| face(true)).flatten().filter(|f| {
            "秒后开始正在启动保存录制中结束并放弃确认继续无法恢复取消剩…"
                .chars()
                .all(|c| f.glyph_id(c).0 != 0)
        });
        view.zh = chinese.is_some();
        let (w, h) = view.size();
        Ok(Self {
            width: w as usize,
            pixels: vec![bgr(BG); (w * h) as usize],
            latin,
            chinese,
        })
    }

    pub fn render(&mut self, view: Strip, hot: Option<Action>, pressed: Option<Action>) -> &[u8] {
        self.pixels.fill(bgr(BG));
        view.paint(self);
        for (action, left, right) in view.buttons().into_iter().flatten() {
            let hover = hot == Some(action);
            view.paint_button(
                self,
                action,
                view.button_rect(left, right),
                hover,
                hover && pressed == Some(action),
            );
        }
        self.pixels.as_flattened()
    }
}

impl Canvas for Raster {
    fn rounded(&mut self, [l, t, r, b]: [i32; 4], diameter: i32, fill: u32, edge: u32) {
        let fill = bgr(fill);
        let edge = bgr(edge);
        let radius = diameter.min(r - l).min(b - t) as f32 / 2.;
        // 只在圆角处求距离。内缘一像素描边，状态点与按钮边缘做抗锯齿。
        for y in t..b {
            let dy = (radius - (y - t).min(b - 1 - y) as f32 - 0.5).max(0.);
            for x in l..r {
                let dx = (radius - (x - l).min(r - 1 - x) as f32 - 0.5).max(0.);
                let pixel = &mut self.pixels[y as usize * self.width + x as usize];
                let distance = if dx == 0. || dy == 0. {
                    dx + dy
                } else {
                    (dx * dx + dy * dy).sqrt()
                };
                let coverage = radius + 0.5 - distance;
                if edge != fill {
                    blend(pixel, edge, coverage);
                    blend(pixel, fill, coverage - 1.);
                } else {
                    blend(pixel, fill, coverage);
                }
            }
        }
    }

    fn text(&mut self, [l, t, r, b]: [i32; 4], text: &str, size: i32, ink: u32) {
        let font = if text.is_ascii() {
            &self.latin
        } else {
            self.chinese.as_ref().unwrap_or(&self.latin)
        };
        let size = size as f32 * font.height_unscaled()
            / font.units_per_em().unwrap_or(font.height_unscaled());
        let measure = |scale| {
            let f = font.as_scaled(scale);
            text.chars()
                .map(|c| f.h_advance(f.glyph_id(c)))
                .sum::<f32>()
        };
        let width = measure(size);
        let scale = size * ((r - l - 2) as f32 / width).min(1.0);
        let f = font.as_scaled(scale);
        let mut x = ((l + r) as f32 - measure(scale)) * 0.5;
        let baseline = (((t + b) as f32 + f.ascent() + f.descent()) * 0.5).round();
        let color = bgr(ink);
        for ch in text.chars() {
            let id = f.glyph_id(ch);
            let glyph = id.with_scale_and_position(scale, point(x, baseline));
            x += f.h_advance(id);
            let Some(outline) = f.outline_glyph(glyph) else {
                continue;
            };
            let min = outline.px_bounds().min;
            outline.draw(|dx, dy, a| {
                let (x, y) = (min.x as i32 + dx as i32, min.y as i32 + dy as i32);
                if (l..r).contains(&x) && (t..b).contains(&y) {
                    blend(
                        &mut self.pixels[y as usize * self.width + x as usize],
                        color,
                        a,
                    );
                }
            });
        }
    }
}
