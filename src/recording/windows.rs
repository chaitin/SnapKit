//! DXGI 区域采集。控制窗口与消息循环只属于录制线程，不替换宿主窗口过程。
use super::*;
mod overlay;
use std::{
    cell::Cell,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    Graphics::Gdi::*,
    UI::WindowsAndMessaging::*,
};
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
thread_local! {static BUTTON:Cell<usize>=const{Cell::new(0)};}
unsafe extern "system" fn bar_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_MOVING => unsafe { overlay::moving(l) },
        WM_COMMAND => {
            BUTTON.set(w & 0xffff);
            0
        }
        WM_CLOSE => {
            BUTTON.set(2);
            0
        }
        WM_NCHITTEST => {
            // 仅左侧状态区可以拖动。不能把保存和放弃按钮命中为标题栏。
            let mut rect = windows_sys::Win32::Foundation::RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut rect) } != 0 && (l as i16 as i32) - rect.left < 185
            {
                HTCAPTION as LRESULT
            } else {
                HTCLIENT as LRESULT
            }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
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
    bar: HWND,
    border: Option<overlay::Border>,
    label: HWND,
    save: HWND,
    discard: HWND,
    recorder: Option<(xcap::VideoRecorder, xcap::FrameReceiver)>,
    previous: Option<RecordingStatus>,
    zh: bool,
    asking: bool,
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
        let x = d.origin.0 + (d.size.0 as i32 - 418) / 2;
        let y = d.origin.1
            + if region.y > 65 {
                region.y as i32 - 56
            } else {
                12
            };
        // SAFETY: 所有窗口由当前线程创建、泵消息和销毁。父窗口使用系统 STATIC 类，
        // 仅为本实例安装窗口过程；子窗口句柄不传给宿主。
        unsafe {
            let bar = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                wide("STATIC").as_ptr(),
                null(),
                WS_POPUP | WS_BORDER,
                x,
                y,
                418,
                44,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            if bar.is_null() {
                return Err(Error::Unavailable);
            }
            if SetWindowLongPtrW(bar, GWLP_WNDPROC, bar_proc as *const () as isize) == 0
                || SetLayeredWindowAttributes(bar, 0, 255, LWA_ALPHA) == 0
                || overlay::keep_visible(bar).is_err()
                || SetWindowDisplayAffinity(bar, WDA_EXCLUDEFROMCAPTURE) == 0
            {
                DestroyWindow(bar);
                return Err(Error::Unavailable);
            }
            let child = |class: &str, id: usize, left, width| {
                CreateWindowExW(
                    0,
                    wide(class).as_ptr(),
                    null(),
                    WS_CHILD | WS_VISIBLE,
                    left,
                    5,
                    width,
                    32,
                    bar,
                    id as _,
                    null_mut(),
                    null(),
                )
            };
            let label = child("STATIC", 3, 8, 175);
            let save = child("BUTTON", 1, 186, 120);
            let discard = child("BUTTON", 2, 310, 100);
            if label.is_null() || save.is_null() || discard.is_null() {
                DestroyWindow(bar);
                return Err(Error::Unavailable);
            }
            ShowWindow(bar, SW_SHOWNOACTIVATE);
            Ok(Self {
                display: d,
                region,
                cursor,
                bar,
                border,
                save,
                discard,
                label,
                recorder: None,
                previous: None,
                zh,
                asking: false,
                last_check: Instant::now(),
            })
        }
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
        let phase = status.phase;
        let live = phase == Phase::Live;
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            overlay::keep_visible(self.bar)?;
            if let Some(border) = &self.border {
                border.verify()?;
            }
            let mut affinity = 0;
            if IsWindowVisible(self.bar) == 0
                || GetWindowDisplayAffinity(self.bar, &mut affinity) == 0
                || affinity != WDA_EXCLUDEFROMCAPTURE
            {
                return Err(Error::Capture);
            }
            match BUTTON.replace(0) {
                _ if phase == Phase::Saving => {}
                1 if live && !self.asking => {
                    control.stop();
                }
                1 => {
                    self.asking = false;
                    self.previous = None;
                }
                2 if !live || self.asking => {
                    control.cancel();
                }
                2 => {
                    self.asking = true;
                    self.previous = None;
                }
                _ => {}
            }
            if self.previous != Some(status) {
                self.previous = Some(status);
                let tr = |a, b| if self.zh { a } else { b };
                SetWindowTextW(self.label, wide(&status.label(self.zh)).as_ptr());
                SetWindowTextW(
                    self.save,
                    wide(if self.asking {
                        tr("继续录制", "Continue")
                    } else {
                        tr("结束并保存", "Stop & save")
                    })
                    .as_ptr(),
                );
                SetWindowTextW(
                    self.discard,
                    wide(if self.asking {
                        tr("确认放弃", "Discard?")
                    } else if live {
                        tr("放弃…", "Discard…")
                    } else {
                        tr("取消", "Cancel")
                    })
                    .as_ptr(),
                );
                ShowWindow(self.save, if live { SW_SHOWNOACTIVATE } else { SW_HIDE });
                ShowWindow(
                    self.discard,
                    if phase == Phase::Saving {
                        SW_HIDE
                    } else {
                        SW_SHOWNOACTIVATE
                    },
                );
            }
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
        unsafe {
            DestroyWindow(self.bar);
        }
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
                for (n, p) in dib.chunks_exact_mut(4).enumerate() {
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
