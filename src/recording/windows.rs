//! DXGI 区域采集。控制窗口与消息循环只属于录制线程，不替换宿主窗口过程。
use super::*;
mod bar;
mod overlay;
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    Graphics::Gdi::*,
    UI::WindowsAndMessaging::*,
};
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
pub(crate) fn available() -> bool {
    // 更旧的 Windows 会把 WDA_EXCLUDEFROMCAPTURE 当作黑色遮挡。
    use windows_sys::{
        Wdk::System::SystemServices::RtlGetVersion,
        Win32::System::SystemInformation::OSVERSIONINFOW,
    };
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    unsafe { RtlGetVersion(&mut version) >= 0 && version.dwBuildNumber >= 19041 }
}
pub(super) struct Source {
    display: Display,
    region: Region,
    cursor: bool,
    bar: bar::Bar,
    border: Option<overlay::Border>,
    recorder: Option<(xcap::VideoRecorder, xcap::FrameReceiver)>,
    last_check: Instant,
}
fn monitor(d: &Display) -> Result<xcap::Monitor> {
    xcap::Monitor::all()
        .map_err(|_| Error::Capture)?
        .into_iter()
        .find(|m| {
            m.id().ok() == Some(d.key)
                && m.x().ok() == Some(d.origin.0)
                && m.y().ok() == Some(d.origin.1)
                && m.width().ok() == Some(d.size.0)
                && m.height().ok() == Some(d.size.1)
        })
        .ok_or(Error::Capture)
}
impl Source {
    pub fn new(
        request: &Request,
        display: Option<Display>,
        region: Region,
        cursor: bool,
    ) -> Result<Self> {
        let d = display.ok_or(Error::Capture)?;
        let border = overlay::Border::new(&d, region)?;
        let zh = request.options.locale == Locale::ZhCn;
        let bar = bar::Bar::new(&d, region, zh)?;
        Ok(Self {
            display: d,
            region,
            cursor,
            bar,
            border,
            recorder: None,
            last_check: Instant::now(),
        })
    }
    pub fn start(&mut self) -> Result<()> {
        let r = self.region;
        let options = xcap::VideoRecorderOptions::default()
            .fps(30)
            .channel_capacity(1)
            .region(xcap::CaptureRegion {
                x: r.x,
                y: r.y,
                width: r.width,
                height: r.height,
            });
        let pair = monitor(&self.display)?
            .video_recorder_with_options(options)
            .map_err(|_| Error::Capture)?;
        pair.0.start().map_err(|_| Error::Capture)?;
        self.recorder = Some(pair);
        Ok(())
    }
    pub fn update(&mut self, control: &RecordingControl, status: RecordingStatus) -> Result<()> {
        self.bar.update(control, status)?;
        if let Some(border) = &self.border {
            border.verify()?;
        }
        if self.last_check.elapsed() > Duration::from_millis(250) {
            monitor(&self.display)?;
            self.last_check = Instant::now();
        }
        Ok(())
    }
    pub fn next(&mut self) -> Result<Option<RgbaImage>> {
        let (_, rx) = self.recorder.as_ref().ok_or(Error::Capture)?;
        let frame = match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(f) => f,
            Err(mpsc::RecvTimeoutError::Timeout) => return Ok(None),
            Err(_) => return Err(Error::Capture),
        };
        let mut img =
            RgbaImage::from_raw(frame.width, frame.height, frame.raw).ok_or(Error::Capture)?;
        if self.cursor {
            draw_cursor(&mut img, self.display.origin, self.region);
        }
        Ok(Some(img))
    }
    pub fn stop(&mut self) {
        if let Some((rec, _)) = self.recorder.take() {
            let _ = rec.stop();
        }
    }
}
impl Drop for Source {
    fn drop(&mut self) {
        self.stop();
    }
}

// 只将指针附近的 128 × 128 像素拷入 GDI 位图。DrawIconEx 同时处理单色和透明光标。
fn draw_cursor(image: &mut RgbaImage, origin: (i32, i32), r: Region) {
    unsafe {
        let mut cursor = CURSORINFO {
            cbSize: std::mem::size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        let mut icon = ICONINFO::default();
        if GetCursorInfo(&mut cursor) == 0
            || cursor.flags != CURSOR_SHOWING
            || GetIconInfo(cursor.hCursor, &mut icon) == 0
        {
            return;
        }
        DeleteObject(icon.hbmMask);
        if !icon.hbmColor.is_null() {
            DeleteObject(icon.hbmColor);
        }
        let x = cursor.ptScreenPos.x - origin.0 - r.x as i32 - icon.xHotspot as i32;
        let y = cursor.ptScreenPos.y - origin.1 - r.y as i32 - icon.yHotspot as i32;
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = 128;
        info.bmiHeader.biHeight = -128;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return;
        }
        let mut data = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut data, null_mut(), 0);
        if !bitmap.is_null() && !data.is_null() {
            let old = SelectObject(dc, bitmap);
            for pass in 0..2 {
                if pass == 1 {
                    DrawIconEx(dc, 0, 0, cursor.hCursor, 0, 0, 0, null_mut(), DI_NORMAL);
                    GdiFlush();
                }
                let dib = std::slice::from_raw_parts_mut(data.cast::<u8>(), 128 * 128 * 4);
                for (n, p) in dib.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    if let Some(dst) = image.get_pixel_mut_checked(
                        (x + (n % 128) as i32) as u32,
                        (y + (n / 128) as i32) as u32,
                    ) {
                        if pass == 0 {
                            p.copy_from_slice(&[dst[2], dst[1], dst[0], 255]);
                        } else {
                            *dst = image::Rgba([p[2], p[1], p[0], 255]);
                        }
                    }
                }
            }
            SelectObject(dc, old);
            DeleteObject(bitmap);
        }
        DeleteDC(dc);
    }
}
