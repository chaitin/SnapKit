use super::*;
use std::ffi::c_void;
// 仅在独立录制线程调用。桥接层同步到主线程创建、更新、关闭面板。
unsafe extern "C" {
    fn sk_rec_supported() -> bool;
    fn sk_rec_new(
        display: u32,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        scale: f64,
        cursor: bool,
        zh: bool,
        target: *const c_void,
        command: extern "C" fn(*const c_void, bool) -> bool,
    ) -> *mut c_void;
    fn sk_rec_start(ptr: *mut c_void);
    fn sk_rec_update(ptr: *mut c_void, status: RecordingStatus) -> i32;
    fn sk_rec_next(ptr: *mut c_void, bytes: *mut u8, w: u32, h: u32) -> i32;
    fn sk_rec_stop(ptr: *mut c_void);
    fn sk_rec_free(ptr: *mut c_void);
}
extern "C" fn command(target: *const c_void, save: bool) -> bool {
    // SAFETY: Box 的地址稳定，主队列在 sk_rec_free 返回之前解绑此回调。
    let control = unsafe { &*target.cast::<RecordingControl>() };
    if save {
        control.stop()
    } else {
        control.cancel()
    }
}
pub(crate) fn available() -> bool {
    unsafe { sk_rec_supported() }
}
pub(super) struct Source {
    ptr: *mut c_void,
    _target: Box<RecordingControl>,
    region: Region,
    buffer: RgbaImage,
}
impl Source {
    pub fn new(
        request: &Request,
        display: Option<Display>,
        r: Region,
        cursor: bool,
    ) -> Result<Self> {
        let display = display.ok_or(Error::Capture)?;
        let target = Box::new(request.control.clone());
        let ptr = unsafe {
            sk_rec_new(
                display.key,
                r.x,
                r.y,
                r.width,
                r.height,
                display.scale,
                cursor,
                request.options.locale == Locale::ZhCn,
                std::ptr::from_ref(&*target).cast(),
                command,
            )
        };
        if ptr.is_null() {
            return Err(Error::Capture);
        }
        Ok(Self {
            ptr,
            _target: target,
            region: r,
            buffer: RgbaImage::new(r.width, r.height),
        })
    }
    pub fn start(&mut self) -> Result<()> {
        unsafe { sk_rec_start(self.ptr) };
        Ok(())
    }
    pub fn update(&mut self, _: &RecordingControl, status: RecordingStatus) -> Result<()> {
        if unsafe { sk_rec_update(self.ptr, status) } != 0 {
            return Err(Error::Capture);
        }
        Ok(())
    }
    pub fn next(&mut self) -> Result<Option<RgbaImage>> {
        let r = self.region;
        match unsafe { sk_rec_next(self.ptr, self.buffer.as_mut_ptr(), r.width, r.height) } {
            0 => {
                thread::sleep(Duration::from_millis(12));
                Ok(None)
            }
            1 => Ok(Some(std::mem::replace(
                &mut self.buffer,
                RgbaImage::new(r.width, r.height),
            ))),
            _ => Err(Error::Capture),
        }
    }
    pub fn stop(&mut self) {
        unsafe { sk_rec_stop(self.ptr) }
    }
}
impl Drop for Source {
    fn drop(&mut self) {
        unsafe { sk_rec_free(self.ptr) }
    }
}
