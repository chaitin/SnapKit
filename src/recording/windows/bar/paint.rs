//! 控制条与录前面板使用相同的深色底。只在状态、交互或 DPI 变化时重绘。
use super::*;
use crate::recording::strip::paint::{BG, Canvas};

// 设计色为 RRGGBB，GDI COLORREF 为 00BBGGRR。
fn color(rgb: u32) -> u32 {
    rgb.swap_bytes() >> 8
}

struct Gdi {
    dc: HDC,
    view: Strip,
    saved: i32,
}

impl Gdi {
    fn new(dc: HDC, view: Strip) -> Self {
        // SAFETY: DC 由 WM_PAINT 或 WM_DRAWITEM 提供，库存笔和刷由系统持有。
        unsafe {
            let saved = SaveDC(dc);
            SelectObject(dc, GetStockObject(DC_BRUSH));
            SelectObject(dc, GetStockObject(DC_PEN));
            SetBkMode(dc, TRANSPARENT as i32);
            Self { dc, view, saved }
        }
    }
}

impl Canvas for Gdi {
    fn rounded(&mut self, [x, y, right, bottom]: [i32; 4], d: i32, fill: u32, edge: u32) {
        unsafe {
            SetDCBrushColor(self.dc, color(fill));
            SetDCPenColor(self.dc, color(edge));
            RoundRect(self.dc, x, y, right, bottom, d, d);
        }
    }

    fn text(&mut self, [left, top, right, bottom]: [i32; 4], value: &str, size: i32, ink: u32) {
        let mut r = RECT {
            left,
            top,
            right,
            bottom,
        };
        // 选择支持中文的回退字体；字符串仍通过 DrawTextW 按 UTF-16 输出。
        let (family, charset) = if self.view.zh && !value.is_ascii() {
            ("Microsoft YaHei UI", GB2312_CHARSET)
        } else {
            ("Segoe UI", DEFAULT_CHARSET)
        };
        // SAFETY: 恢复旧字体后再删除新字体，不能将临时字体留在按钮 DC 中。
        unsafe {
            let font = CreateFontW(
                -size,
                0,
                0,
                0,
                FW_SEMIBOLD as i32,
                0,
                0,
                0,
                charset.into(),
                0,
                0,
                CLEARTYPE_QUALITY.into(),
                0,
                wide(family).as_ptr(),
            );
            let old = SelectObject(self.dc, font);
            SetTextColor(self.dc, color(ink));
            DrawTextW(
                self.dc,
                wide(value).as_ptr(),
                -1,
                &mut r,
                DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            if !font.is_null() {
                SelectObject(self.dc, old);
                DeleteObject(font);
            }
        }
    }
}

impl Drop for Gdi {
    fn drop(&mut self) {
        unsafe {
            RestoreDC(self.dc, self.saved);
        }
    }
}

pub(super) fn background(dc: HDC, view: Strip) {
    view.paint(&mut Gdi::new(dc, view));
}

pub(super) fn button(dc: HDC, r: RECT, view: Strip, action: Action, hot: bool, down: bool) {
    let mut c = Gdi::new(dc, view);
    unsafe {
        SetDCBrushColor(dc, color(BG));
        FillRect(dc, &r, GetStockObject(DC_BRUSH));
    }
    view.paint_button(
        &mut c,
        action,
        [r.left, r.top, r.right, r.bottom],
        hot,
        down,
    );
}

#[test]
fn dark_strip_and_stop_button_render_offscreen() {
    let view = Strip {
        status: RecordingStatus::live(std::time::Duration::from_secs(12), None),
        zh: true,
        asking: false,
        dpi: 144,
    };
    let (width, height) = view.size();
    // 只在内存位图上检查绘制，不创建可见窗口，也不读取桌面。
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        assert!(!dc.is_null());
        let bitmap = CreateBitmap(width, height, 1, 32, null());
        let old = SelectObject(dc, bitmap);
        background(dc, view);
        let pixel = |x, y| GetPixel(dc, view.px(x), view.px(y));
        let strip = [pixel(25, 22), pixel(36, 22)];
        let (action, left, right) = view.buttons()[0].unwrap();
        let r = RECT {
            left: 0,
            top: 0,
            right: right - left,
            bottom: view.px(32),
        };
        let fills = [(false, false), (true, false), (true, true)].map(|(hot, down)| {
            button(dc, r, view, action, hot, down);
            pixel(6, 16)
        });
        let icon = pixel(14, 16);
        SelectObject(dc, old);
        DeleteObject(bitmap);
        DeleteDC(dc);
        assert_eq!(strip, [color(BG), color(0xff505b)]);
        assert_eq!(icon, color(0xffffff));
        assert_eq!(fills, [color(0xd72f43), color(0xe5394d), color(0xb92235)]);
    }
}
