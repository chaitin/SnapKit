//! X11 不能把指定窗口从根窗口像素中排除。只在确认矩形外有足够空间时创建控制条。
use super::*;
use crate::recording::strip::{Action, Strip, paint::BG};
use x11rb::{
    COPY_FROM_PARENT,
    protocol::{
        Event,
        shape::{ConnectionExt as _, SK, SO},
        xproto::{
            AtomEnum, ClipOrdering, ConfigureWindowAux, CreateGCAux, CreateWindowAux, EventMask,
            PropMode, Rectangle, StackMode, WindowClass,
        },
    },
    wrapper::ConnectionExt as _,
};
mod paint;

// 只能在目标显示器的选区外放置。上下两侧不足时尝试左右，整屏使用状态区。
fn placement((w, h): Size, r: Region, view: Strip) -> Option<(u32, u32)> {
    view.outside(r, (0, 0, w as i32, h as i32))
        .map(|(x, y)| (x as u32, y as u32))
}

fn pill(width: u16, height: u16) -> Vec<Rectangle> {
    let radius = f64::from(height) / 2.;
    (0..height)
        .map(|row| {
            let y = f64::from(row) + 0.5 - radius;
            let inset = (radius - (radius * radius - y * y).sqrt()).round() as u16;
            Rectangle {
                x: inset as i16,
                y: row as i16,
                width: width - 2 * inset,
                height: 1,
            }
        })
        .collect()
}

#[test]
fn scaled_bar_never_overlaps_selection_or_full_screen() {
    let size = (1920, 1080);
    let full = Region {
        x: 0,
        y: 0,
        width: size.0,
        height: size.1,
    };
    for dpi in [87, 96, 120, 144, 192, 288, 384] {
        let view = Strip {
            status: RecordingStatus::STARTING,
            zh: false,
            asking: false,
            dpi,
        };
        let (w, h) = view.size();
        assert_eq!(placement(size, full, view), None);
        let (_, top) = placement(
            size,
            Region {
                y: 400,
                height: 680,
                ..full
            },
            view,
        )
        .unwrap();
        assert!(top + h as u32 <= 398);
        let (left, top) = placement(size, Region { width: 420, ..full }, view).unwrap();
        assert!(left >= 422 && left + w as u32 <= size.0 && top + h as u32 <= size.1);
    }
}

// 与取帧共用一条 X11 连接，按完整请求序号判定按下时可见的动作，不能截断为 u16。
#[derive(Default)]
struct Drawn {
    live: Option<u64>,
    confirm: Option<u64>,
}

impl Drawn {
    fn press(&self, mut view: Strip, seq: u64, x: i32, y: i32) -> Option<Action> {
        if view.status.phase == Phase::Live && self.live.is_none_or(|first| seq < first) {
            view.status = RecordingStatus::STARTING;
        }
        view.hit(x, y)
            .filter(|a| *a != Action::Confirm || self.confirm.is_some_and(|first| seq >= first))
    }
}

#[test]
fn clicks_follow_the_drawn_frame_even_across_sequence_wrap() {
    let mut view = Strip {
        status: RecordingStatus::live(Duration::ZERO, None),
        zh: true,
        asking: false,
        dpi: 96,
    };
    let mut drawn = Drawn::default();
    assert_eq!(drawn.press(view, 20, 263, 22), Some(Action::Cancel));
    drawn.live = Some(21);
    assert_eq!(drawn.press(view, 20, 263, 22), Some(Action::Cancel));
    assert_eq!(drawn.press(view, 21, 263, 22), Some(Action::Save));
    view.asking = true;
    assert_eq!(drawn.press(view, 22, 204, 22), None);
    drawn.confirm = Some(65540);
    assert_eq!(drawn.press(view, 4, 204, 22), None);
    assert_eq!(drawn.press(view, 65539, 204, 22), None);
    for delta in [0, 32768, 65535, 65536, 100000] {
        assert_eq!(
            drawn.press(view, 65540 + delta, 204, 22),
            Some(Action::Confirm)
        );
    }
}

pub(super) struct Bar {
    window: u32,
    gc: u32,
    depth: u8,
    view: Strip,
    raster: paint::Raster,
    hot: Option<Action>,
    down: Option<Action>,
    drag: Option<(i16, i16)>,
    drawn: Drawn,
}
impl Bar {
    pub fn new(x: &X11, r: Region, zh: bool) -> Result<Option<Self>> {
        let dpi = (96. * x.display.scale).round().clamp(96., 384.) as u32;
        // 窄边优先保留可点击入口。最低档高度 40，兼容以前刚好能放下旧条的空间。
        let Some((mut view, (left, top))) = [dpi, 96, 87].into_iter().find_map(|dpi| {
            let view = Strip {
                status: RecordingStatus::STARTING,
                zh,
                asking: false,
                dpi,
            };
            placement(x.display.size, r, view).map(|pos| (view, pos))
        }) else {
            return Ok(None);
        };
        let c = &x.connection;
        let setup = c.setup();
        let depth = setup
            .roots
            .iter()
            .find(|screen| screen.root == x.root)
            .ok_or(Error::Unavailable)?
            .root_depth;
        if setup.image_byte_order != x11rb::protocol::xproto::ImageOrder::LSB_FIRST
            || !setup
                .pixmap_formats
                .iter()
                .any(|f| f.depth == depth && f.bits_per_pixel == 32)
        {
            return Err(Error::Unavailable);
        }
        let raster = paint::Raster::new(&mut view)?;
        let (width, height) = view.size();
        let (width, height) = (width as u16, height as u16);
        let cx = (x.display.origin.0 + left as i32)
            .try_into()
            .map_err(|_| Error::Unavailable)?;
        let cy = (x.display.origin.1 + top as i32)
            .try_into()
            .map_err(|_| Error::Unavailable)?;
        let window = c.generate_id().map_err(|_| Error::Unavailable)?;
        let gc = c.generate_id().map_err(|_| Error::Unavailable)?;
        let attrs = CreateWindowAux::new()
            .override_redirect(1)
            .background_pixel(BG)
            .event_mask(
                EventMask::BUTTON_PRESS
                    | EventMask::BUTTON_RELEASE
                    | EventMask::POINTER_MOTION
                    | EventMask::LEAVE_WINDOW
                    | EventMask::EXPOSURE
                    | EventMask::STRUCTURE_NOTIFY,
            );
        c.create_window(
            COPY_FROM_PARENT as u8,
            window,
            x.root,
            cx,
            cy,
            width,
            height,
            0,
            WindowClass::INPUT_OUTPUT,
            COPY_FROM_PARENT,
            &attrs,
        )
        .map_err(|_| Error::Unavailable)?
        .check()
        .map_err(|_| Error::Unavailable)?;
        c.shape_rectangles(
            SO::SET,
            SK::BOUNDING,
            ClipOrdering::Y_SORTED,
            window,
            0,
            0,
            &pill(width, height),
        )
        .map_err(|_| Error::Unavailable)?
        .check()
        .map_err(|_| Error::Unavailable)?;
        c.create_gc(gc, window, &CreateGCAux::new())
            .map_err(|_| Error::Unavailable)?
            .check()
            .map_err(|_| Error::Unavailable)?;
        let mut bar = Self {
            window,
            gc,
            depth,
            view,
            raster,
            hot: None,
            down: None,
            drag: None,
            drawn: Drawn::default(),
        };
        c.map_window(window)
            .map_err(|_| Error::Unavailable)?
            .check()
            .map_err(|_| Error::Unavailable)?;
        bar.draw(x)?;
        Ok(Some(bar))
    }

    fn draw(&mut self, x: &X11) -> Result<()> {
        let c = &x.connection;
        c.configure_window(
            self.window,
            &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
        )
        .map_err(|_| Error::Capture)?;
        let (width, _) = self.view.size();
        let pixels = self.raster.render(self.view, self.hot, self.down);
        // 不依赖 BIG-REQUESTS；高 DPI 时整张位图可能超过单个 X11 请求的长度限制。
        let stride = width as usize * 4;
        let rows = (usize::from(c.setup().maximum_request_length) * 4).saturating_sub(24) / stride;
        if rows == 0 {
            return Err(Error::Unavailable);
        }
        for (i, chunk) in pixels.chunks(rows * stride).enumerate() {
            c.put_image(
                ImageFormat::Z_PIXMAP,
                self.window,
                self.gc,
                width as u16,
                (chunk.len() / stride) as u16,
                0,
                (i * rows) as i16,
                0,
                self.depth,
                chunk,
            )
            .map_err(|_| Error::Capture)?;
        }
        let title: &[u8] = if self.view.asking {
            b"SnapKit Confirm Discard"
        } else {
            b"SnapKit Recording"
        };
        let painted = c
            .change_property8(
                PropMode::REPLACE,
                self.window,
                AtomEnum::WM_NAME,
                AtomEnum::STRING,
                title,
            )
            .map_err(|_| Error::Capture)?;
        if self.view.status.phase == Phase::Live {
            self.drawn.live.get_or_insert(painted.sequence_number());
        }
        if self.view.asking {
            self.drawn.confirm.get_or_insert(painted.sequence_number());
        } else {
            self.drawn.confirm = None;
        }
        c.flush().map_err(|_| Error::Capture)
    }

    pub fn update(
        &mut self,
        x: &X11,
        region: Region,
        control: &RecordingControl,
        status: RecordingStatus,
    ) -> Result<()> {
        let previous = (self.view, self.hot, self.down);
        self.view.status = status;
        if status.phase != Phase::Live {
            self.view.asking = false;
        }
        let mut exposed = false;
        let c = &x.connection;
        while let Some((event, seq)) = c
            .poll_for_event_with_sequence()
            .map_err(|_| Error::Capture)?
        {
            match event {
                Event::Expose(_) => exposed = true,
                Event::UnmapNotify(_) | Event::DestroyNotify(_) | Event::Error(_) => {
                    return Err(Error::Capture);
                }
                Event::LeaveNotify(_) => self.hot = None,
                Event::MotionNotify(e) if e.event == self.window => {
                    self.hot = self.view.hit(e.event_x.into(), e.event_y.into());
                    if let Some((dx, dy)) = self.drag {
                        let (w, h) = self.view.size();
                        let d = &x.display;
                        let left = (i32::from(e.root_x) - i32::from(dx) - d.origin.0)
                            .clamp(0, d.size.0 as i32 - w);
                        let top = (i32::from(e.root_y) - i32::from(dy) - d.origin.1)
                            .clamp(0, d.size.1 as i32 - h);
                        // 移动只能落在选区外，连边线也留出两像素。
                        if left + w + 2 <= region.x as i32
                            || left >= (region.x + region.width) as i32 + 2
                            || top + h + 2 <= region.y as i32
                            || top >= (region.y + region.height) as i32 + 2
                        {
                            c.configure_window(
                                self.window,
                                &ConfigureWindowAux::new()
                                    .x(left + d.origin.0)
                                    .y(top + d.origin.1),
                            )
                            .map_err(|_| Error::Capture)?;
                            c.flush().map_err(|_| Error::Capture)?;
                        }
                    }
                }
                Event::ButtonPress(e) if e.event == self.window && e.detail == 1 => {
                    self.down =
                        self.drawn
                            .press(self.view, seq, e.event_x.into(), e.event_y.into());
                    self.hot = self.down;
                    self.drag = (i32::from(e.event_x) < self.view.divider())
                        .then_some((e.event_x, e.event_y));
                }
                Event::ButtonRelease(e) if e.event == self.window && e.detail == 1 => {
                    self.drag = None;
                    self.hot = self.view.hit(e.event_x.into(), e.event_y.into());
                    // 在首帧之前按住取消、之后松开时，仍按原取消按钮的边界命中。
                    let mut pressed_view = self.view;
                    if self.down == Some(Action::Cancel) && status.phase != Phase::Saving {
                        pressed_view.status = RecordingStatus::STARTING;
                    }
                    let release = pressed_view.hit(e.event_x.into(), e.event_y.into());
                    if let Some(action) = self.down.take().filter(|a| Some(*a) == release) {
                        action.apply(pressed_view.status.phase, &mut self.view.asking, control);
                        if matches!(action, Action::Ask | Action::Resume) {
                            self.drawn.confirm = None;
                            self.hot = None;
                        }
                    }
                }
                _ => {}
            }
        }
        if exposed || previous != (self.view, self.hot, self.down) {
            self.draw(x)?;
        }
        Ok(())
    }
}

// 只绘制选区外的细线；贴屏边缘无可用外侧像素时省略该边，不遮挡或扩大录制范围。
pub(super) fn border(x: &X11, r: Region) -> Result<Vec<u32>> {
    let (w, h) = x.display.size;
    let right = r.x + r.width;
    let bottom = r.y + r.height;
    let c = &x.connection;
    let mut ids = Vec::new();
    if (r.width, r.height) == (w, h) {
        return Ok(ids);
    }
    let version = c
        .shape_query_version()
        .map_err(|_| Error::Unavailable)?
        .reply()
        .map_err(|_| Error::Unavailable)?;
    if (version.major_version, version.minor_version) < (1, 1) {
        return Err(Error::Unavailable);
    }
    let attrs = CreateWindowAux::new()
        .override_redirect(1)
        .background_pixel(0xef4050);
    for (a, b, width, height) in [
        (r.x, r.y.saturating_sub(2), r.width, r.y.min(2)),
        (r.x, bottom, r.width, (h - bottom).min(2)),
        (r.x.saturating_sub(2), r.y, r.x.min(2), r.height),
        (right, r.y, (w - right).min(2), r.height),
    ] {
        if width == 0 || height == 0 {
            continue;
        }
        let id = c.generate_id().map_err(|_| Error::Unavailable)?;
        let left = (x.display.origin.0 + a as i32)
            .try_into()
            .map_err(|_| Error::Unavailable)?;
        let top = (x.display.origin.1 + b as i32)
            .try_into()
            .map_err(|_| Error::Unavailable)?;
        c.create_window(
            COPY_FROM_PARENT as u8,
            id,
            x.root,
            left,
            top,
            width as u16,
            height as u16,
            0,
            WindowClass::INPUT_OUTPUT,
            COPY_FROM_PARENT,
            &attrs,
        )
        .map_err(|_| Error::Unavailable)?
        .check()
        .map_err(|_| Error::Unavailable)?;
        c.shape_rectangles(SO::SET, SK::INPUT, ClipOrdering::UNSORTED, id, 0, 0, &[])
            .map_err(|_| Error::Unavailable)?
            .check()
            .map_err(|_| Error::Unavailable)?;
        c.map_window(id)
            .map_err(|_| Error::Unavailable)?
            .check()
            .map_err(|_| Error::Unavailable)?;
        ids.push(id);
    }
    Ok(ids)
}
pub(super) fn raise(x: &X11, ids: &[u32]) -> Result<()> {
    for &id in ids {
        x.connection
            .configure_window(id, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))
            .map_err(|_| Error::Capture)?;
    }
    x.connection.flush().map_err(|_| Error::Capture)
}
