//! 两个后端只负责画圆角块和居中文字。传给画布的坐标均为物理像素。
use super::{Action, Phase, Strip};

pub(crate) const BG: u32 = 0x1d1e24;
const WHITE: u32 = 0xffffff;
const MUTED: u32 = 0xc0c2cc;
const LINE: u32 = 0x494b54;

pub(crate) fn indicator(phase: Phase) -> u32 {
    if phase == Phase::Live {
        0xff505b
    } else {
        0xffc35f
    }
}

pub(crate) trait Canvas {
    fn rounded(&mut self, rect: [i32; 4], diameter: i32, fill: u32, edge: u32);
    fn text(&mut self, rect: [i32; 4], value: &str, size: i32, ink: u32);
}

impl Strip {
    pub fn paint(self, c: &mut impl Canvas) {
        let px = |n| self.px(n);
        let rect = |r: [i32; 4]| r.map(px);
        let (width, height) = self.size();
        c.rounded([0, 0, width, height], height, BG, LINE);
        for x in [14, 18] {
            for y in [16, 21, 26] {
                c.rounded(rect([x, y, x + 2, y + 2]), px(2), 0x92939b, 0x92939b);
            }
        }
        let dot = indicator(self.status.phase);
        c.rounded(rect([32, 18, 40, 26]), px(8), dot, dot);
        let divider = self.divider();
        if divider < width {
            c.rounded(
                [divider, px(12), divider + px(1), px(32)],
                px(1),
                LINE,
                LINE,
            );
        }
        let (text, limit) = self.status.strip_text(self.zh);
        if self.status.phase != Phase::Live {
            c.text([px(40), 0, divider, height], &text, px(14), WHITE);
        } else if self.asking {
            let clock = self.status.confirm_clock(self.zh);
            c.text(
                rect([44, 3, 152, 23]),
                &clock,
                px(if limit.is_some() { 12 } else { 14 }),
                WHITE,
            );
            c.text(rect([44, 22, 152, 40]), warning(self.zh), px(12), 0xff9898);
        } else {
            let detail = limit
                .map(|t| format!("/ {t}"))
                .unwrap_or_else(|| if self.zh { "录制中" } else { "REC" }.into());
            c.text(
                rect([44, 0, 98, 44]),
                &text,
                px(if text.len() > 5 { 13 } else { 15 }),
                WHITE,
            );
            c.text(rect([98, 0, 152, 44]), &detail, px(12), MUTED);
        }
    }

    pub fn paint_button(
        self,
        c: &mut impl Canvas,
        action: Action,
        [x, y, right, bottom]: [i32; 4],
        hot: bool,
        down: bool,
    ) {
        let shade = |normal, hover, pressed| {
            if down {
                pressed
            } else if hot {
                hover
            } else {
                normal
            }
        };
        let (fill, ink) = match action {
            Action::Save => (shade(0xd72f43, 0xe5394d, 0xb92235), WHITE),
            Action::Confirm => (shade(0x462a32, 0x5b303a, 0x712e3d), 0xff999f),
            Action::Resume => (shade(0x383a42, 0x454750, 0x50535f), WHITE),
            Action::Cancel | Action::Ask => {
                (shade(BG, 0x36383f, 0x484b56), shade(MUTED, WHITE, WHITE))
            }
        };
        let px = |n| self.px(n);
        c.rounded([x, y + px(1), right, bottom - px(1)], px(30), fill, fill);
        let mut title = [x, y, right, bottom];
        if action == Action::Save {
            c.rounded(
                [x + px(10), y + px(12), x + px(18), y + px(20)],
                px(3),
                WHITE,
                WHITE,
            );
            title[0] += px(18);
        }
        c.text(title, action.title(self.zh), px(12), ink);
    }
}

pub(crate) fn warning(zh: bool) -> &'static str {
    if zh {
        "放弃后无法恢复"
    } else {
        "Can't be undone"
    }
}
