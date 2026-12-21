//! X11 不能把指定窗口从根窗口像素中排除。只在确认矩形外有足够空间时创建控制条。
use super::*;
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
const W: u16 = 320;
const H: u16 = 40;
pub(super) struct Bar {
    window: u32,
    gc: u32,
    asking: bool,
    confirm_drawn: Option<u16>,
    confirm_down: bool,
    previous: Option<RecordingStatus>,
}
impl Bar {
    pub fn new(x: &X11, r: Region) -> Result<Option<Self>> {
        let (w, h) = x.display.size;
        if w < u32::from(W) || h < u32::from(H) {
            return Ok(None);
        }
        let margin = u32::from(H) + 12;
        let center_x = (r.x + r.width / 2)
            .saturating_sub(u32::from(W) / 2)
            .min(w - u32::from(W));
        let center_y = (r.y + r.height / 2)
            .saturating_sub(u32::from(H) / 2)
            .min(h - u32::from(H));
        let (left, top) = if r.y >= margin {
            (center_x, r.y - margin)
        } else if r.y + r.height + margin <= h {
            (center_x, r.y + r.height + 12)
        } else if r.x >= u32::from(W) + 12 {
            (r.x - u32::from(W) - 12, center_y)
        } else if r.x + r.width + u32::from(W) + 12 <= w {
            (r.x + r.width + 12, center_y)
        } else {
            return Ok(None);
        };
        let cx = (x.display.origin.0 + left as i32)
            .try_into()
            .map_err(|_| Error::Unavailable)?;
        let cy = (x.display.origin.1 + top as i32)
            .try_into()
            .map_err(|_| Error::Unavailable)?;
        let c = &x.connection;
        let window = c.generate_id().map_err(|_| Error::Unavailable)?;
        let gc = c.generate_id().map_err(|_| Error::Unavailable)?;
        let attrs = CreateWindowAux::new()
            .override_redirect(1)
            .background_pixel(0x19212b)
            .event_mask(
                EventMask::BUTTON_PRESS
                    | EventMask::BUTTON_RELEASE
                    | EventMask::EXPOSURE
                    | EventMask::STRUCTURE_NOTIFY,
            );
        c.create_window(
            COPY_FROM_PARENT as u8,
            window,
            x.root,
            cx,
            cy,
            W,
            H,
            0,
            WindowClass::INPUT_OUTPUT,
            COPY_FROM_PARENT,
            &attrs,
        )
        .map_err(|_| Error::Unavailable)?
        .check()
        .map_err(|_| Error::Unavailable)?;
        c.change_property8(
            PropMode::REPLACE,
            window,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            b"SnapKit Recording",
        )
        .map_err(|_| Error::Unavailable)?;
        c.create_gc(
            gc,
            window,
            &CreateGCAux::new().foreground(0xffffff).background(0x19212b),
        )
        .map_err(|_| Error::Unavailable)?
        .check()
        .map_err(|_| Error::Unavailable)?;
        c.map_window(window)
            .map_err(|_| Error::Unavailable)?
            .check()
            .map_err(|_| Error::Unavailable)?;
        Ok(Some(Self {
            window,
            gc,
            asking: false,
            confirm_drawn: None,
            confirm_down: false,
            previous: None,
        }))
    }
    pub fn update(
        &mut self,
        x: &X11,
        control: &RecordingControl,
        status: RecordingStatus,
    ) -> Result<()> {
        let phase = status.phase;
        let live = phase == Phase::Live;
        let c = &x.connection;
        while let Some(event) = c.poll_for_event().map_err(|_| Error::Capture)? {
            match event {
                Event::Expose(_) => self.previous = None,
                Event::UnmapNotify(_) | Event::DestroyNotify(_) | Event::Error(_) => {
                    return Err(Error::Capture);
                }
                Event::ButtonPress(e) if e.detail == 1 && e.event == self.window => {
                    // 只有服务器已经处理确认界面的绘制请求后，新的按下才可确认。
                    self.confirm_down = self.asking
                        && (136..=224).contains(&e.event_x)
                        && self
                            .confirm_drawn
                            .is_some_and(|seq| e.sequence.wrapping_sub(seq) < 0x8000);
                }
                Event::ButtonRelease(e)
                    if phase != Phase::Saving
                        && e.detail == 1
                        && e.event == self.window
                        && (0..H as i16).contains(&e.event_y) =>
                {
                    match e.event_x {
                        136..=224 if live && !self.asking => {
                            control.stop();
                        }
                        136..=224 if live && self.confirm_down => {
                            control.cancel();
                        }
                        225..=319 if !live => {
                            control.cancel();
                        }
                        225..=319 => {
                            self.asking = !self.asking;
                            self.confirm_drawn = None;
                        }
                        _ => {}
                    }
                    self.confirm_down = false;
                    self.previous = None;
                }
                _ => {}
            }
        }
        if self.previous == Some(status) {
            return Ok(());
        }
        self.previous = Some(status);
        c.configure_window(
            self.window,
            &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
        )
        .map_err(|_| Error::Capture)?;
        c.clear_area(false, self.window, 0, 0, 0, 0)
            .map_err(|_| Error::Capture)?;
        let status = status.x11_label();
        if phase == Phase::Saving {
            c.image_text8(self.window, self.gc, 10, 24, status.as_bytes())
                .map_err(|_| Error::Capture)?;
            return c.flush().map_err(|_| Error::Capture);
        }
        // X11 核心字体只接受单字节字符；不依赖桌面上另装 CJK 字体。
        for (at, label) in [
            (10, status.as_str()),
            (
                150,
                if self.asking {
                    "Discard?"
                } else if live {
                    "Stop & save"
                } else {
                    ""
                },
            ),
            (
                240,
                if self.asking {
                    "Continue"
                } else if live {
                    "Discard..."
                } else {
                    "Cancel"
                },
            ),
        ] {
            c.image_text8(self.window, self.gc, at, 24, label.as_bytes())
                .map_err(|_| Error::Capture)?;
        }
        c.poly_rectangle(
            self.window,
            self.gc,
            &[
                Rectangle {
                    x: 136,
                    y: 4,
                    width: 88,
                    height: 31,
                },
                Rectangle {
                    x: 229,
                    y: 4,
                    width: 85,
                    height: 31,
                },
            ],
        )
        .map_err(|_| Error::Capture)?;
        let title: &[u8] = if self.asking {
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
        if self.asking {
            self.confirm_drawn = Some(painted.sequence_number() as u16);
        }
        c.flush().map_err(|_| Error::Capture)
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
