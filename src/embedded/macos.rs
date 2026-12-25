//! AppKit 的窗口和事件只在宿主主线程处理。不要在 Electron 中创建 winit EventLoop：
//! 它会改写 NSApplication.delegate 并接管 sendEvent:。
use super::{Capture, Job};
mod scroll;
mod stitch;

pub(super) enum Local {
    Save(std::path::PathBuf),
    Pin(u32, Region),
}

enum Mode {
    Saving(usize),
    Scroll(Box<scroll::Live>),
}

pub(super) fn pin(display: u32, at: Region, confirmed: Confirmed) -> Result<Capture> {
    let pixels = confirmed.region.crop(confirmed.frame);
    // 在 AppKit 主线程同步复制选区，NSPanel 不保留 Rust 指针。
    if main_thread()
        && unsafe {
            sk_pin(
                display,
                at.x.into(),
                at.y.into(),
                pixels.width(),
                pixels.height(),
                pixels.as_ptr(),
            )
        }
    {
        Ok(Capture::Handled)
    } else {
        Err(Error::Output)
    }
}
use crate::{
    Error, Result,
    editor::{Action, Mark, Point, Region, Selection, View},
    output::Confirmed,
    platform::{self, Display},
    render::{self, ColorKey, ColorPicker, Overlay, Renderer},
};
use egui::{Pos2, Rect, TextureId, vec2};
use egui_wgpu::{RenderState, RendererOptions, ScreenDescriptor, WgpuConfiguration, wgpu};
use image::RgbaImage;
use std::{
    cell::{Cell, RefCell},
    ffi::{CStr, c_char, c_void},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

type Ptr = *mut c_void;
const COLOR_KEY_UP: i32 = 17; // macos/panel.m 中的 ColorKeyUp，不属于长图面板动作。
unsafe extern "C" {
    fn sk_main() -> bool;
    fn sk_running() -> bool;
    fn sk_drain();
    fn sk_post(ctx: Ptr, callback: extern "C" fn(Ptr));
    fn sk_init_timeout(generation: u64, callback: extern "C" fn(u64));
    fn sk_tick(serial: u64);
    fn sk_layer() -> Ptr;
    fn sk_release(ptr: Ptr);
    fn sk_watch_focus(serial: u64) -> Ptr;
    fn sk_focus_changed(watch: Ptr) -> bool;
    fn sk_scale(key: u32) -> f64;
    fn sk_create(serial: u64, slot: usize, display: u32, layer: *mut Ptr) -> Ptr;
    fn sk_show(panel: Ptr, front: bool);
    fn sk_trace_ready(panel: Ptr, front: bool, notify: extern "C" fn(u64, usize, i32));
    fn sk_hide(panel: Ptr);
    fn sk_pin(display: u32, x: f64, y: f64, w: u32, h: u32, rgba: *const u8) -> bool;
    fn sk_has_pins() -> bool;
    fn sk_save_as(panel: Ptr);
    fn sk_scroll_available() -> bool;
    fn sk_end_tools(panel: Ptr);
    fn sk_close(panel: Ptr);
    fn sk_cursor(panel: Ptr, kind: i32);
    fn sk_draw_text(
        panel: Ptr,
        text: *const c_char,
        w: *mut u32,
        h: *mut u32,
        rgba: *mut u8,
    ) -> bool;
    fn sk_text_canvas(panel: Ptr, enabled: bool);
    fn sk_style_text(
        panel: Ptr,
        text: *const c_char,
        size: f64,
        bold: bool,
        rgb: u32,
        w: *mut u32,
        h: *mut u32,
        rgba: *mut u8,
    ) -> bool;
    fn sk_ime(
        panel: Ptr,
        enabled: bool,
        x: f64,
        y: f64,
        right: f64,
        bottom: f64,
        font_size: f64,
        bold: bool,
        rgb: u32,
        initial: *const c_char,
    );
}

pub(crate) fn main_thread() -> bool {
    unsafe { sk_main() }
}

// 诊断回调不经过输入事件派发，不能续期、撤销或改变会话。
extern "C" fn trace_ready(serial: u64, screen: usize, event: i32) {
    let _ = std::panic::catch_unwind(|| {
        UI.with(|slot| {
            let Ok(slot) = slot.try_borrow() else {
                return;
            };
            let Some(job) = slot.as_ref().and_then(|ui| ui.job.as_ref()) else {
                return;
            };
            if job.serial != serial {
                return;
            }
            let stage = match event {
                0 => "panel_visible",
                1 => "input_ready",
                _ => "ready_timeout",
            };
            job.trace.screen(stage, screen);
        });
    });
}

pub(super) fn has_pins() -> bool {
    // AppKit 桥接层仅在主线程访问存活的窗口集合。
    unsafe { sk_has_pins() }
}

pub(crate) fn pump_events() {
    if main_thread() && !unsafe { sk_running() } {
        unsafe { sk_drain() }
    }
}

pub(crate) fn wait_main<T>(rx: &mpsc::Receiver<Result<T>>) -> Result<T> {
    // 已有 Cocoa 主循环的应用必须异步等待，不递归驱动宿主。
    if unsafe { sk_running() } {
        return Err(Error::Unavailable);
    }
    loop {
        match rx.try_recv() {
            Ok(result) => return result,
            Err(mpsc::TryRecvError::Disconnected) => return Err(Error::Unavailable),
            Err(mpsc::TryRecvError::Empty) => unsafe { sk_drain() },
        }
    }
}

fn post(f: impl FnOnce() + Send + 'static) {
    // SAFETY: 工作线程投递的闭包可跨线程移动。
    unsafe { enqueue_main(f) };
}

fn defer_on_main(f: impl FnOnce() + 'static) {
    // SAFETY: 闭包的创建、调用和析构都在 AppKit 主线程，允许持有非 Send 的观察者。
    assert!(main_thread());
    unsafe { enqueue_main(f) };
}

// SAFETY: 仅允许在主线程提交非 Send 闭包。
unsafe fn enqueue_main<F: FnOnce() + 'static>(f: F) {
    extern "C" fn run<F: FnOnce()>(ptr: Ptr) {
        // SAFETY: sk_post 在主队列恰好执行一次，回收与传入相同的 Box<F>。
        let f = unsafe { Box::from_raw(ptr.cast::<F>()) };
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    }
    unsafe { sk_post(Box::into_raw(Box::new(f)).cast(), run::<F>) };
}

type OnReady = Box<dyn FnOnce(Result<()>)>;
thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
    static READY: Cell<bool> = const { Cell::new(false) };
    static WAITERS: RefCell<Vec<OnReady>> = const { RefCell::new(Vec::new()) };
    static GENERATION: Cell<u64> = const { Cell::new(0) };
}

extern "C" fn init_timeout(generation: u64) {
    let _ = std::panic::catch_unwind(|| {
        if generation == GENERATION.get() && !WAITERS.with_borrow(Vec::is_empty) {
            GENERATION.set(generation.wrapping_add(1));
            notify_ready(Err(Error::Unavailable));
        }
    });
}

pub(crate) fn init() -> Result<()> {
    if !main_thread() {
        return Err(Error::Unavailable);
    }
    // wgpu 的线程局部资源必须先于 UI 初始化，退出时才能在 UI 之后析构。
    if !READY.get() {
        if !WAITERS.with_borrow(Vec::is_empty) {
            return Err(Error::Busy);
        }
        let ui = std::panic::catch_unwind(Ui::new).map_err(|_| Error::Unavailable)??;
        UI.set(Some(ui));
        READY.set(true);
    }
    Ok(())
}

pub(super) fn initialize(done: impl FnOnce(Result<()>) + 'static) -> Result<()> {
    if !main_thread() {
        return Err(Error::Unavailable);
    }
    if READY.get() {
        done(Ok(()));
        return Ok(());
    }
    let first = WAITERS.with_borrow_mut(|pending| {
        pending.push(Box::new(done));
        pending.len() == 1
    });
    if !first {
        return Ok(());
    }
    // AppKit 和临时图层留在主线程。仅将 wgpu 的设备、队列和管线创建交给工作线程。
    let prepared = std::panic::catch_unwind(Ui::prepare).unwrap_or(Err(Error::Unavailable));
    let (instance, blank, layer) = match prepared {
        Ok(parts) => parts,
        Err(e) => {
            notify_ready(Err(e));
            return Ok(());
        }
    };
    // 所有权令牌只在主队列解引用和释放；blank 在此之前销毁。
    let token = layer.0 as usize;
    let generation = GENERATION.get().wrapping_add(1);
    GENERATION.set(generation);
    let spawned = thread::Builder::new()
        .name("snapkit-metal".into())
        .spawn(move || {
            let gpu = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                Ui::device(&instance, &blank)
            }))
            .unwrap_or(Err(Error::Unavailable));
            post(move || {
                drop(blank);
                unsafe { sk_release(token as Ptr) };
                if generation != GENERATION.get() {
                    return;
                }
                let ready = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let ui = Ui::from_device(instance, gpu?);
                    UI.set(Some(ui));
                    READY.set(true);
                    Ok(())
                }))
                .unwrap_or(Err(Error::Unavailable));
                notify_ready(ready);
            });
        });
    if spawned.is_err() {
        notify_ready(Err(Error::Unavailable));
    } else {
        // 主队列回调接管图层，超时只唤醒等待方，不在 GPU 仍使用图层时释放它。
        std::mem::forget(layer);
        unsafe { sk_init_timeout(generation, init_timeout) };
    }
    Ok(())
}

fn notify_ready(result: Result<()>) {
    let callbacks = WAITERS.take();
    for callback in callbacks {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback(result)));
    }
}

pub(crate) fn submit(job: Job) -> Result<()> {
    // 预热可以与其他调用共享，但焦点基线必须属于本次截图，不能等 GPU 就绪才记录。
    let focus = FocusWatch::new(job.serial)?;
    job.trace.mark("init_begin");
    initialize(move |result| {
        job.trace.mark("init_end");
        if focus.changed() || !job.active() {
            job.complete(Err(Error::Cancelled), &mut None);
            return;
        }
        if let Err(e) = result {
            job.complete(Err(e), &mut None);
            return;
        }
        let serial = job.serial;
        job.trace.mark("main_queued");
        defer_on_main(move || {
            job.trace.mark("main_begin");
            UI.with_borrow_mut(|slot| {
                let Some(ui) = slot.as_mut() else {
                    return;
                };
                // 安装 job 后、定时器启动前发生异常也要释放互斥票据并唤醒等待方。
                ui.job = Some(job);
                ui.focus = Some(focus);
                let started =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ui.start(serial)))
                        .unwrap_or(Err(Error::Capture));
                match started {
                    Err(e) => ui.finish(Err(e)),
                    Ok(()) => unsafe { sk_tick(serial) },
                }
            });
        });
    })
}

// AppKit 窗口坐标为左下角原点的点；编辑器与工具栏使用左上角原点的帧像素。
fn window_to_pixels((x, y): Point, height: u32, scale: f64) -> Point {
    (x * scale, f64::from(height) - y * scale)
}

fn layout() -> Result<Vec<Display>> {
    let monitors = xcap::Monitor::all().map_err(|_| Error::Unavailable)?;
    let mut screens = Vec::new();
    for m in monitors {
        let key = m.id().map_err(|_| Error::Capture)?;
        let scale = unsafe { sk_scale(key) };
        if !scale.is_finite() || scale <= 0. {
            return Err(Error::Capture);
        }
        let origin = (
            m.x().map_err(|_| Error::Capture)?,
            m.y().map_err(|_| Error::Capture)?,
        );
        let size = (
            (m.width().map_err(|_| Error::Capture)? as f64 * scale).round() as u32,
            (m.height().map_err(|_| Error::Capture)? as f64 * scale).round() as u32,
        );
        platform::check_size(size)?;
        screens.push(Display {
            key,
            origin,
            size,
            scale,
        });
    }
    platform::validate_layout(screens)
}

struct Panel(Ptr);
impl Panel {
    fn text_color(mark: &Mark) -> u32 {
        let [r, g, b, _] = render::art::COLORS[mark.color].to_array();
        u32::from_be_bytes([0, r, g, b])
    }

    fn text_texture(
        &self,
        ctx: &egui::Context,
        mark: &Mark,
        editing: bool,
    ) -> Option<egui::TextureHandle> {
        let text = std::ffi::CString::new(mark.text.as_str()).ok()?;
        let (mut w, mut h) = (0, 0);
        // 两次调用均在主线程。第二次绘制先核对尺寸，像素指针仅在调用期间有效。
        let draw = |w: &mut u32, h: &mut u32, pixels| unsafe {
            if editing {
                sk_draw_text(self.0, text.as_ptr(), w, h, pixels)
            } else {
                sk_style_text(
                    self.0,
                    text.as_ptr(),
                    f64::from(mark.font.size),
                    mark.font.bold,
                    Self::text_color(mark),
                    w,
                    h,
                    pixels,
                )
            }
        };
        if !draw(&mut w, &mut h, std::ptr::null_mut()) {
            return None;
        }
        platform::check_size((w, h)).ok()?;
        if w.max(h) as usize > ctx.input(|input| input.max_texture_side) {
            return None;
        }
        let mut pixels = vec![0; w as usize * h as usize * 4];
        if !draw(&mut w, &mut h, pixels.as_mut_ptr()) {
            return None;
        }
        let image = egui::ColorImage::from_rgba_premultiplied([w as usize, h as usize], &pixels);
        Some(ctx.load_texture("annotation", image, egui::TextureOptions::NEAREST))
    }
    fn sync_editor(&self, sel: &mut Selection, view: View, ctx: &egui::Context) {
        if let (Some(mark), Some(region)) = (&sel.draft, sel.region)
            && sel.editing_text()
        {
            let (x, y) = view.project_point(mark.points[0]);
            let (right, bottom) = view.project(region.x + region.width, region.y + region.height);
            let initial = std::ffi::CString::new(mark.text.as_str()).unwrap_or_default();
            // AppKit 编辑框只在主线程存活，不持有 Rust 草稿指针。
            unsafe {
                sk_ime(
                    self.0,
                    true,
                    x,
                    y,
                    right,
                    bottom,
                    f64::from(mark.font.size),
                    mark.font.bold,
                    Self::text_color(mark),
                    initial.as_ptr(),
                )
            };
        } else {
            unsafe {
                sk_ime(
                    self.0,
                    false,
                    0.,
                    0.,
                    0.,
                    0.,
                    0.,
                    false,
                    0,
                    std::ptr::null(),
                )
            };
        }
        let editing = sel.editing_text();
        let canvas = sel.canvas_text().is_some_and(|mark| {
            if mark.glyphs.is_none() && !mark.text.trim().is_empty() {
                mark.glyphs = self
                    .text_texture(ctx, mark, editing)
                    .map(|glyphs| (glyphs, (view.image.0 as f64 / view.extent.0) as f32));
            }
            mark.glyphs.is_some()
        });
        if editing {
            // 生成失败或输入法组合中时保留原生显示，不能让文字消失。
            unsafe { sk_text_canvas(self.0, canvas) };
        }
    }
    fn cursor(&self, cursor: winit::window::CursorIcon) {
        use winit::window::CursorIcon;
        let kind = match cursor {
            CursorIcon::NsResize => 1,
            CursorIcon::EwResize => 2,
            CursorIcon::NwseResize => 3,
            CursorIcon::NeswResize => 4,
            CursorIcon::Move | CursorIcon::Grab => 5,
            CursorIcon::Grabbing => 6,
            CursorIcon::Pointer => 7,
            CursorIcon::Default => 8,
            CursorIcon::Text => 9,
            _ => 0,
        };
        // 面板依然由当前 AppKit 主线程持有。
        unsafe { sk_cursor(self.0, kind) };
    }
}
impl Drop for Panel {
    fn drop(&mut self) {
        unsafe { sk_close(self.0) }
    }
}
struct Screen {
    // surface 必须先于持有 CAMetalLayer 的 panel 释放。
    surface: wgpu::Surface<'static>,
    panel: Panel,
    frame: Option<RgbaImage>,
    texture: TextureId,
    selection: Selection,
    picker: ColorPicker,
    button: Option<Action>,
    candidates: Vec<Region>,
}
struct Ui {
    instance: wgpu::Instance,
    gpu: RenderState,
    context: egui::Context,
    loading_hints: bool,
    job: Option<Job>,
    focus: Option<FocusWatch>,
    mode: Option<Mode>,
    displays: Vec<Display>,
    screens: Vec<Screen>,
    loupe_pointer: Option<(usize, Point)>,
    deadline: Instant,
    clipboard: Option<arboard::Clipboard>,
}

fn surface(instance: &wgpu::Instance, layer: Ptr) -> Result<wgpu::Surface<'static>> {
    if layer.is_null() {
        return Err(Error::Unavailable);
    }
    // SAFETY: layer 由 AppKit 主线程创建，调用者保证图层比 Surface 活得更久。
    unsafe { instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer)) }
        .map_err(|_| Error::Unavailable)
}

struct Layer(Ptr);
struct FocusWatch(Ptr);
impl FocusWatch {
    fn new(serial: u64) -> Result<Self> {
        if !main_thread() {
            return Err(Error::Unavailable);
        }
        // SAFETY: AppKit 主线程注册，返回的所有权由 Drop 释放。
        let ptr = unsafe { sk_watch_focus(serial) };
        if ptr.is_null() {
            return Err(Error::Unavailable);
        }
        Ok(Self(ptr))
    }

    fn changed(&self) -> bool {
        // SAFETY: 与 Ui 同在 AppKit 主线程，观察对象在 Drop 前有效。
        unsafe { sk_focus_changed(self.0) }
    }
}
impl Drop for FocusWatch {
    fn drop(&mut self) {
        unsafe { sk_release(self.0) };
    }
}
impl Drop for Layer {
    fn drop(&mut self) {
        unsafe { sk_release(self.0) }
    }
}

impl Ui {
    fn prepare() -> Result<(wgpu::Instance, wgpu::Surface<'static>, Layer)> {
        let config = WgpuConfiguration::default();
        let instance = pollster::block_on(config.wgpu_setup.new_instance());
        let layer = Layer(unsafe { sk_layer() });
        let blank = surface(&instance, layer.0)?;
        Ok((instance, blank, layer))
    }
    fn device(instance: &wgpu::Instance, blank: &wgpu::Surface<'static>) -> Result<RenderState> {
        pollster::block_on(RenderState::create(
            &WgpuConfiguration::default(),
            instance,
            Some(blank),
            RendererOptions::default(),
        ))
        .map_err(|_| Error::Unavailable)
    }
    fn new() -> Result<Self> {
        let (instance, blank, layer) = Self::prepare()?;
        let (layer, blank) = (layer, blank);
        let gpu = Self::device(&instance, &blank);
        drop(blank);
        drop(layer);
        Ok(Self::from_device(instance, gpu?))
    }
    fn from_device(instance: wgpu::Instance, gpu: RenderState) -> Self {
        let context = render::fonts::context();
        platform::privacy::install();
        Self {
            instance,
            gpu,
            context,
            loading_hints: false,
            job: None,
            focus: None,
            mode: None,
            displays: vec![],
            screens: vec![],
            loupe_pointer: None,
            deadline: Instant::now(),
            clipboard: None,
        }
    }
    fn start(&mut self, serial: u64) -> Result<()> {
        // 初始化回调到主队列执行之间也可能切换应用；失效时不能弹权限框或抓屏。
        if self.focus.as_ref().is_none_or(FocusWatch::changed)
            || !self.job.as_ref().is_some_and(Job::active)
        {
            return Err(Error::Cancelled);
        }
        let job = self.job.as_ref().ok_or(Error::Cancelled)?;
        let trace = job.trace.clone();
        let hints = job.ui.tooltips && job.ui.locale == crate::Locale::ZhCn;
        trace.mark("authorize_begin");
        let permission = platform::authorize();
        trace.mark("authorize_end");
        permission?;
        if self.focus.as_ref().is_some_and(FocusWatch::changed)
            || !self.job.as_ref().is_some_and(Job::active)
        {
            return Err(Error::Cancelled);
        }
        self.displays = layout()?;
        trace.mark("displays_ready");
        platform::prioritize(&mut self.displays);
        self.deadline = Instant::now() + Duration::from_secs(5);
        let displays = self.displays.clone();
        trace.mark("worker_queued");
        let worker = thread::spawn(move || {
            trace.mark("worker_begin");
            let frames = std::panic::catch_unwind(|| platform::capture(&displays, &trace))
                .unwrap_or(Err(Error::Capture));
            trace.mark("frames_done");
            trace.mark("present_queued");
            post(move || {
                trace.mark("present_begin");
                dispatch(serial, |ui| ui.show(frames?));
            });
        });
        if let Some(request) = self.job.as_mut().and_then(|j| j.recording.as_mut()) {
            request.preview_worker = Some(worker);
        }
        // 先发起取帧。首次中文提示的字体发现与抓屏并行，首帧无需等待字体就绪。
        if hints && !self.loading_hints && !render::fonts::loaded(&self.context) {
            self.loading_hints = thread::Builder::new()
                .name("snapkit-fonts".into())
                .spawn(move || {
                    let fonts = render::fonts::hint_fonts();
                    post(move || {
                        let redraw = UI.with_borrow_mut(|slot| {
                            let ui = slot.as_mut()?;
                            ui.loading_hints = false;
                            render::fonts::install(&ui.context, fonts);
                            let job = ui.job.as_ref()?;
                            if job.serial == serial {
                                job.trace.mark("hint_fonts_installed");
                            }
                            (ui.mode.is_none() && !ui.screens.is_empty() && job.ui.tooltips)
                                .then_some(job.serial)
                        });
                        // 字体缓存归同一 UI 上下文。只刷新当前会话，不保留任何请求、窗口或屏幕像素。
                        if let Some(serial) = redraw {
                            dispatch(serial, |ui| {
                                for i in 0..ui.screens.len() {
                                    ui.draw(i)?;
                                }
                                Ok(())
                            });
                        }
                    });
                })
                .is_ok();
        }
        Ok(())
    }
    fn validate(&self) -> Result<()> {
        let current = layout()?;
        if current.len() != self.displays.len()
            || self.displays.iter().any(|d| !current.contains(d))
        {
            return Err(Error::Capture);
        }
        Ok(())
    }
    fn show(&mut self, frames: Vec<RgbaImage>) -> Result<()> {
        self.validate()?;
        let job = self.job.as_ref().ok_or(Error::Cancelled)?;
        let serial = job.serial;
        let trace = &job.trace;
        trace.mark("layout_verified");
        if frames.is_empty() || frames.len() != self.displays.len() {
            return Err(Error::Capture);
        }
        if job.magnifier {
            self.loupe_pointer =
                platform::cursor().and_then(|cursor| pointer_on_screen(&self.displays, cursor));
        }
        for (i, frame) in frames.into_iter().enumerate() {
            trace.screen("panel_begin", i);
            let display = &self.displays[i];
            let mut layer = std::ptr::null_mut();
            let raw = unsafe { sk_create(serial, i, display.key, &mut layer) };
            if raw.is_null() {
                return Err(Error::Capture);
            }
            let panel = Panel(raw);
            trace.screen("panel_created", i);
            let surface = surface(&self.instance, layer)?;
            let (w, h) = display.size;
            if w.max(h) > self.gpu.device.limits().max_texture_dimension_2d {
                return Err(Error::Capture);
            }
            let mut config = surface
                .get_default_config(&self.gpu.adapter, w, h)
                .ok_or(Error::Unavailable)?;
            config.format = self.gpu.target_format;
            config.desired_maximum_frame_latency = 1;
            surface.configure(&self.gpu.device, &config);
            trace.screen("surface_ready", i);
            let texture = Renderer::upload_to(&self.gpu, &frame)?;
            trace.screen("texture_queued", i);
            let mut selection = Selection::default();
            selection.native_text = true;
            let job = self.job.as_ref().ok_or(Error::Cancelled)?;
            job.configure(
                &mut selection,
                Some(crate::LocalFeatures {
                    scroll: unsafe { sk_scroll_available() },
                    pin: true,
                    save_as: true,
                }),
            );
            self.screens.push(Screen {
                surface,
                panel,
                frame: Some(frame),
                texture,
                selection,
                picker: ColorPicker::default(),
                button: None,
                candidates: vec![],
            });
            self.draw_frame(i, trace.enabled.then_some(trace))?;
            unsafe { sk_show(raw, i == 0) };
            trace.screen("panel_ordered", i);
            if trace.enabled {
                unsafe { sk_trace_ready(raw, i == 0, trace_ready) };
            }
        }
        self.deadline = Instant::now() + Duration::from_secs(300);
        let displays = self.displays.clone();
        // SAFETY: 在 AppKit 主线程读取本次会话所有已显示面板的编号，后台线程只接收整数。
        let overlay_ids: Vec<_> = self
            .screens
            .iter()
            .map(|s| unsafe { platform::sk_window_number(s.panel.0) })
            .collect();
        thread::spawn(move || {
            let windows = platform::candidates(&displays, &overlay_ids);
            post(move || {
                dispatch(serial, |ui| {
                    let cursor = platform::cursor();
                    let old_pointer = ui.loupe_pointer;
                    if ui.job.as_ref().is_some_and(|job| job.magnifier)
                        && ui
                            .screens
                            .iter()
                            .all(|s| s.selection.region.is_none() && !s.selection.dragging())
                    {
                        ui.loupe_pointer = cursor.and_then(|p| pointer_on_screen(&ui.displays, p));
                    }
                    for (i, regions) in windows.into_iter().enumerate() {
                        let s = &mut ui.screens[i];
                        s.candidates = regions;
                        if let Some(p) = cursor
                            && s.selection.region.is_none()
                            && !s.selection.dragging()
                        {
                            let p = s.picker.canvas_point(ui.displays[i].local(p));
                            s.selection.hover =
                                s.candidates.iter().copied().find(|r| r.contains(p));
                        }
                        if s.selection.hover.is_some()
                            || (old_pointer != ui.loupe_pointer
                                && [old_pointer, ui.loupe_pointer]
                                    .into_iter()
                                    .flatten()
                                    .any(|(slot, _)| slot == i))
                        {
                            ui.draw(i)?;
                        }
                    }
                    Ok(())
                })
            });
        });
        Ok(())
    }
    fn draw(&self, i: usize) -> Result<()> {
        self.draw_frame(i, None)
    }
    fn preview(&self, i: usize) -> Result<Overlay<'_>> {
        let s = &self.screens[i];
        let d = &self.displays[i];
        let mut overlay = Overlay::from_size(
            d.size,
            d.scale,
            s.view(d),
            &s.selection,
            self.job.as_ref().ok_or(Error::Cancelled)?.target,
        );
        if let Some((slot, point)) = self.loupe_pointer
            && i == slot
            && let Some(frame) = &s.frame
        {
            overlay = s.picker.preview(overlay, frame, point);
        }
        Ok(overlay)
    }
    fn draw_frame(&self, i: usize, first: Option<&crate::Trace>) -> Result<()> {
        let s = &self.screens[i];
        let d = &self.displays[i];
        let (w, h) = d.size;
        let mut overlay = self.preview(i)?;
        overlay.defer_hint = self.loading_hints && s.selection.ui.locale == crate::Locale::ZhCn;
        let frame = s
            .surface
            .get_current_texture()
            .map_err(|_| Error::Capture)?;
        if let Some(trace) = first {
            trace.screen("drawable_ready", i);
        }
        let input = egui::RawInput {
            max_texture_side: Some(self.gpu.device.limits().max_texture_dimension_2d as usize),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w as f32, h as f32))),
            ..Default::default()
        };
        if !self.loading_hints {
            render::fonts::prepare(&self.context, &s.selection);
        }
        if let Some(trace) = first {
            trace.screen(
                if self.loading_hints {
                    "hint_fonts_pending"
                } else {
                    "fonts_ready"
                },
                i,
            );
        }
        let out = self.context.run(input, |ctx| {
            overlay.paint(&ctx.layer_painter(egui::LayerId::background()), s.texture)
        });
        let shapes = self.context.tessellate(out.shapes, 1.);
        let desc = ScreenDescriptor {
            size_in_pixels: [w, h],
            pixels_per_point: 1.,
        };
        let mut renderer = self.gpu.renderer.write();
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        for (id, delta) in &out.textures_delta.set {
            renderer.update_texture(&self.gpu.device, &self.gpu.queue, *id, delta);
        }
        let commands = renderer.update_buffers(
            &self.gpu.device,
            &self.gpu.queue,
            &mut encoder,
            &shapes,
            &desc,
        );
        {
            let view = frame.texture.create_view(&Default::default());
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            renderer.render(&mut pass.forget_lifetime(), &shapes, &desc);
        }
        if let Some(trace) = first {
            trace.screen("first_frame_encoded", i);
        }
        let submission = self
            .gpu
            .queue
            .submit(commands.into_iter().chain([encoder.finish()]));
        for id in &out.textures_delta.free {
            renderer.free_texture(id);
        }
        frame.present();
        s.picker.presented(&overlay);
        if let Some(trace) = first {
            trace.screen("first_frame_submitted", i);
            // write_texture 和首帧同批提交。仅诊断时在工作线程等这一次 GPU 栅栏。
            let device = self.gpu.device.clone();
            let trace = trace.clone();
            let _ = thread::Builder::new()
                .name("snapkit-trace".into())
                .spawn(move || {
                    let result = device.poll(wgpu::PollType::Wait {
                        submission_index: Some(submission),
                        timeout: Some(Duration::from_secs(3)),
                    });
                    trace.screen(
                        if result.is_ok() {
                            "gpu_upload_and_draw_done"
                        } else {
                            "gpu_wait_failed"
                        },
                        i,
                    );
                });
        }
        Ok(())
    }
    fn close_session(&mut self) -> Option<Job> {
        let job = self.job.take();
        self.loupe_pointer = None;
        self.focus = None;
        if let Some(j) = &job {
            j.trace.mark("finish");
        }
        self.mode = None;
        for s in self.screens.drain(..) {
            self.gpu.renderer.write().free_texture(&s.texture);
        }
        self.displays.clear();
        job
    }
    fn finish(&mut self, result: Result<Confirmed>) {
        if let Some(job) = self.close_session() {
            job.complete(result, &mut self.clipboard);
        }
    }
    fn confirm(&mut self, i: usize) -> Result<()> {
        let Some(region) = self.screens[i].selection.confirmed() else {
            return Ok(());
        };
        self.validate()?;
        if let Some(settings) = self.screens[i].selection.recording {
            if !self.screens[i].selection.enabled(Action::Confirm) {
                return Ok(());
            }
            let display = self.displays[i].clone();
            if let Some(job) = self.close_session() {
                job.record_region(Some(display), region, settings);
            }
            return Ok(());
        }
        let screen = &mut self.screens[i];
        let frame = screen.frame.take().ok_or(Error::Capture)?;
        let confirmed = if screen.selection.marks.is_empty() {
            Confirmed { frame, region }
        } else {
            let frame = render::art::compose(
                &self.context,
                &self.gpu,
                screen.texture,
                frame.dimensions(),
                &screen.selection,
                region,
            )?;
            Confirmed {
                frame,
                region: Region {
                    x: 0,
                    y: 0,
                    ..region
                },
            }
        };
        self.finish(Ok(confirmed));
        Ok(())
    }
    fn restore(&mut self, i: usize) -> Result<()> {
        self.mode = None;
        unsafe { sk_end_tools(self.screens[i].panel.0) };
        for (j, screen) in self.screens.iter().enumerate() {
            unsafe { sk_show(screen.panel.0, j == i) };
        }
        self.draw(i)
    }
    fn auxiliary(&mut self, i: usize, kind: i32, text: &str) -> Result<()> {
        self.validate()?;
        if let Some(Mode::Saving(slot)) = self.mode {
            if slot != i || kind != 11 {
                return Ok(());
            }
            if text.is_empty() {
                return self.restore(i);
            }
            let path = std::path::PathBuf::from(text);
            if !path.is_absolute() || path.file_name().is_none() {
                return Err(Error::Argument);
            }
            self.job.as_mut().ok_or(Error::Cancelled)?.local = Some(Local::Save(path));
            return self.confirm(i);
        }
        self.scroll_action(i, kind)
    }
    fn input(&mut self, i: usize, kind: i32, window_point: Point, text: &str) -> Result<()> {
        if kind == 5 {
            return Err(Error::Cancelled);
        }
        if self.mode.is_some() {
            if (11..COLOR_KEY_UP).contains(&kind) {
                self.deadline = Instant::now() + Duration::from_secs(300);
                return self.auxiliary(i, kind, text);
            }
            return Ok(());
        }
        if i >= self.screens.len() {
            return Ok(());
        }
        self.deadline = Instant::now() + Duration::from_secs(300);
        let job = self.job.as_ref().ok_or(Error::Cancelled)?;
        let target = job.target;
        let display = &self.displays[i];
        let p = window_to_pixels(window_point, display.size.1, display.scale);
        let mut lens_changed = false;
        if job.magnifier {
            let framing = self.screens.iter().all(|s| s.selection.framing());
            if matches!(kind, 1 | 3 | 4 | 6 | 9) || (kind == COLOR_KEY_UP && text.is_empty()) {
                for screen in &self.screens {
                    screen.picker.cancel_key();
                }
            }
            // 框选完成后 C / W 必须交回原有标注工具。键盘焦点可能还在另一屏。
            if framing
                && matches!(kind, 6 | COLOR_KEY_UP)
                && let Some((slot, raw)) = self.loupe_pointer
            {
                let blocked = self.screens.iter().any(|s| s.button.is_some())
                    || (self.displays.len() > 1
                        && !platform::cursor()
                            .is_some_and(|cursor| self.displays[slot].contains(cursor)));
                if let Some(key) = ColorKey::parse(text) {
                    let blocked = blocked || self.screens.iter().any(|s| s.selection.dragging());
                    if let Some(color) = self.screens[slot].picker.key(key, kind == 6, blocked) {
                        self.validate()?;
                        if let Some(job) = self.close_session() {
                            job.complete_color(|| {
                                crate::output::copy_color(color, &mut self.clipboard)
                            });
                        }
                    } else if key == ColorKey::Shift && kind == COLOR_KEY_UP && !blocked {
                        self.draw(slot)?;
                    }
                    return Ok(());
                }
                if kind == 6
                    && let Some(delta) = render::nudge_direction(text)
                {
                    let screen = &mut self.screens[slot];
                    let view = screen.view(&self.displays[slot]);
                    if !blocked
                        && let Some(at) =
                            screen.picker.nudge(&mut screen.selection, view, raw, delta)
                    {
                        if !screen.selection.dragging()
                            && let Some(pixel) = view.pixel(at)
                        {
                            screen.selection.hover = screen
                                .candidates
                                .iter()
                                .copied()
                                .find(|r| r.contains(pixel));
                        }
                        self.draw(slot)?;
                    }
                    return Ok(());
                }
            }
            if matches!(kind, 0..=2) {
                let previous = self.loupe_pointer;
                let tracking = kind == 1 || framing;
                self.loupe_pointer = tracking.then_some((i, p));
                lens_changed = previous != self.loupe_pointer;
                if let Some((old, _)) = previous
                    && old != i
                {
                    self.screens[old].selection.hover = None;
                    self.draw(old)?;
                }
            }
        }
        let s = &mut self.screens[i];
        let view = s.view(display);
        let overlay = Overlay::from_size(display.size, display.scale, view, &s.selection, target);
        let (hit, canvas) = match kind {
            0 => (overlay.hover(p), s.picker.canvas_point(p)),
            1 | 2 => s.picker.button_input(&overlay, p, kind == 1),
            _ => (None, p),
        };
        // 滑杆在按下时接管手势，越出属性栏仍然调节，直到松开。
        if (kind == 1 && hit == Some(Action::SizeSlider))
            || (matches!(kind, 0 | 2) && s.button == Some(Action::SizeSlider))
        {
            s.button = (kind != 2).then_some(Action::SizeSlider);
            if let Some((value, hover)) = overlay.slider_change(p, kind == 2) {
                let sel = &mut s.selection;
                sel.slide_size(value, kind == 2);
                sel.toolbar_hover = hover;
                s.panel
                    .cursor(sel.cursor(view, p, display.scale, sel.toolbar_hover));
                s.panel.sync_editor(sel, view, &self.context);
                return self.draw(i);
            }
            return Ok(());
        }
        let mut reset_others = false;
        let sel = &mut s.selection;
        let commit_by_tool = kind == 2 && s.button == hit && matches!(hit, Some(Action::Tool(_)));
        if (kind == 3 || (kind == 1 && hit.is_none()) || commit_by_tool)
            && sel.editing_text()
            && sel.preedit.is_empty()
            && let Some(draft) = sel.draft.as_mut()
            && draft.glyphs.is_none()
            && !draft.text.trim().is_empty()
        {
            draft.glyphs = s
                .panel
                .text_texture(&self.context, draft, true)
                .map(|glyphs| (glyphs, (view.image.0 as f64 / view.extent.0) as f32));
        }
        if kind == 0 {
            s.panel.cursor(sel.cursor(view, p, display.scale, hit));
        }
        match kind {
            0 if sel.dragging() => sel.drag(view, canvas),
            0 if sel.region.is_some() => {
                if sel.toolbar_hover == hit {
                    return Ok(());
                }
                sel.toolbar_hover = hit;
                return self.draw(i);
            }
            0 => {
                let hover = s.candidates.iter().copied().find(|r| r.contains(canvas));
                // 录屏面板在未框选时就能操作，此时也要刷新选项悬停态。
                let toolbar_changed = sel.recording.is_some() && sel.toolbar_hover != hit;
                if sel.hover == hover && !lens_changed && !toolbar_changed {
                    return Ok(());
                }
                if toolbar_changed {
                    sel.toolbar_hover = hit;
                }
                sel.hover = hover;
            }
            1 => {
                s.button = hit;
                if hit.is_none() {
                    if sel.region.is_none() && !sel.dragging() {
                        sel.hover = s.candidates.iter().copied().find(|r| r.contains(canvas));
                    }
                    reset_others = if text == "draw" {
                        sel.press_new(view, canvas, display.scale)
                    } else {
                        sel.press(view, canvas, display.scale)
                    };
                }
            }
            2 => {
                if let Some(a) = s.button.take() {
                    if hit == Some(a) {
                        match a {
                            Action::Confirm => return self.confirm(i),
                            _ if !sel.preedit.is_empty() => {}
                            Action::Pin => {
                                let at = sel.confirmed().ok_or(Error::Capture)?;
                                self.job.as_mut().ok_or(Error::Cancelled)?.local =
                                    Some(Local::Pin(display.key, at));
                                return self.confirm(i);
                            }
                            Action::Scroll => return self.begin_scroll(i),
                            Action::SaveAs => {
                                let panel = s.panel.0;
                                sel.toolbar_hover = None;
                                self.mode = Some(Mode::Saving(i));
                                for (index, screen) in self.screens.iter().enumerate() {
                                    if index != i {
                                        unsafe { sk_hide(screen.panel.0) };
                                    }
                                }
                                unsafe { sk_save_as(panel) };
                                return Ok(());
                            }
                            Action::Host(action) => {
                                self.job.as_mut().ok_or(Error::Cancelled)?.choose(action)?;
                                return self.confirm(i);
                            }
                            Action::Cancel => return Err(Error::Cancelled),
                            _ => {
                                sel.picker_action(a, view.image);
                                reset_others = a == Action::RecordMode;
                            }
                        }
                    }
                } else {
                    sel.drag(view, canvas);
                    sel.release();
                }
            }
            3 if sel.editing_text() => sel.commit_text(),
            3 => return self.confirm(i),
            4 if sel.editing_text() => sel.discard_text(),
            4 | 5 => return Err(Error::Cancelled),
            6 => {
                if let Some(action) = Action::shortcut(text, false) {
                    sel.action(action);
                }
            }
            7 if sel.editing_text() => {
                sel.preedit.clear();
                if let Some(d) = &mut sel.draft
                    && d.text != text
                {
                    d.glyphs = None;
                    d.text.clear();
                    sel.append_text(text);
                }
            }
            8 if sel.editing_text() => {
                sel.preedit = text.into();
                if let Some(d) = &mut sel.draft {
                    d.glyphs = None;
                }
            }
            9 => sel.delete_selected(),
            _ => return Ok(()),
        }
        if matches!(kind, 1 | 2 | 6) {
            let hover = Overlay::from_size(display.size, display.scale, view, sel, target).hover(p);
            if sel.recording.is_some() {
                sel.toolbar_hover = hover;
            }
            s.panel.cursor(sel.cursor(view, p, display.scale, hover));
        }
        if self.loupe_pointer.is_some() && !sel.framing() {
            self.loupe_pointer = None;
        }
        s.panel.sync_editor(sel, view, &self.context);
        if reset_others {
            for other in 0..self.screens.len() {
                if other != i {
                    let other_screen = &mut self.screens[other];
                    other_screen.selection.reset();
                    other_screen.picker.clear();
                    other_screen.button = None;
                    let other_view = other_screen.view(&self.displays[other]);
                    other_screen.panel.sync_editor(
                        &mut other_screen.selection,
                        other_view,
                        &self.context,
                    );
                    self.draw(other)?;
                }
            }
        }
        self.draw(i)
    }
}

fn dispatch(serial: u64, action: impl FnOnce(&mut Ui) -> Result<()>) {
    UI.with_borrow_mut(|slot| {
        let Some(ui) = slot.as_mut() else {
            return;
        };
        let Some(job) = ui.job.as_ref().filter(|j| j.serial == serial) else {
            return;
        };
        let result = if !job.active() || ui.focus.as_ref().is_some_and(FocusWatch::changed) {
            Err(Error::Cancelled)
        } else if Instant::now() >= ui.deadline {
            Err(if ui.screens.is_empty() {
                Error::Capture
            } else {
                Error::Cancelled
            })
        } else {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| action(ui)))
                .unwrap_or(Err(Error::Capture))
        };
        if let Err(e) = result {
            ui.finish(Err(e));
        }
    });
}

#[unsafe(no_mangle)]
extern "C" fn sk_input(serial: u64, slot: usize, kind: i32, x: f64, y: f64, text: *const c_char) {
    let _ = std::panic::catch_unwind(|| {
        dispatch(serial, |ui| {
            if kind == 10 {
                unsafe { sk_tick(serial) };
                return ui.scroll_tick();
            }
            // SAFETY: 桥接层在本次同步调用结束前持有 NSString，数值事件可传 NULL。
            let text = if text.is_null() {
                ""
            } else {
                unsafe { CStr::from_ptr(text) }.to_str().unwrap_or_default()
            };
            ui.input(slot, kind, (x, y), text)
        })
    });
}

fn pointer_on_screen(displays: &[Display], cursor: Point) -> Option<(usize, Point)> {
    displays
        .iter()
        .enumerate()
        .find(|(_, d)| d.contains(cursor))
        .map(|(i, d)| (i, d.local(cursor)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magnifier_uses_one_screen_and_its_own_scale() {
        let displays = [
            Display {
                origin: (0, 0),
                size: (2560, 1600),
                scale: 2.,
                key: 1,
            },
            Display {
                origin: (-1920, 0),
                size: (1920, 1080),
                scale: 1.,
                key: 2,
            },
        ];
        assert_eq!(
            pointer_on_screen(&displays, (-1., 125.)),
            Some((1, (1919., 125.)))
        );
        assert_eq!(
            pointer_on_screen(&displays, (0., 125.)),
            Some((0, (0., 250.)))
        );
        assert_eq!(pointer_on_screen(&displays, (1280., 125.)), None);
    }

    #[test]
    fn timed_out_generation_cannot_complete_the_next_warmup() {
        GENERATION.set(10);
        let (tx, rx) = mpsc::channel();
        WAITERS.with_borrow_mut(|w| w.push(Box::new(move |r| tx.send(r).unwrap())));
        init_timeout(10);
        assert_eq!(rx.try_recv(), Ok(Err(Error::Unavailable)));
        let (tx, rx) = mpsc::channel();
        WAITERS.with_borrow_mut(|w| w.push(Box::new(move |r| tx.send(r).unwrap())));
        init_timeout(10);
        assert!(rx.try_recv().is_err());
        notify_ready(Ok(()));
        assert_eq!(rx.try_recv(), Ok(Ok(())));
    }

    #[test]
    fn retina_window_points_form_a_valid_selection_in_both_directions() {
        let size = (5120, 2160);
        let view = View::new(size, size, false);
        let a = window_to_pixels((120., 130.), size.1, 2.);
        let b = window_to_pixels((460., 300.), size.1, 2.);
        assert_eq!(a, (240., 1900.));
        assert_eq!(b, (920., 1560.));
        for (from, to) in [(a, b), (b, a)] {
            let mut selection = Selection::default();
            assert!(selection.press(view, from, 2.));
            selection.drag(view, to);
            let area = Region {
                x: 240,
                y: 1560,
                width: 680,
                height: 340,
            };
            assert_eq!(selection.region, Some(area));
            selection.release();
            assert_eq!(selection.confirmed(), Some(area));
            // 鼠标松开时没有新的移动事件，也会立即更新选区角落的光标。
            let overlay = Overlay::from_size(size, 2., view, &selection, crate::Target::Png);
            assert_eq!(
                selection.cursor(view, to, 2., overlay.hover(to)),
                winit::window::CursorIcon::NeswResize
            );
        }
    }

    #[test]
    fn points_use_the_local_display_scale_and_toolbar_origin() {
        for scale in [1., 2.] {
            let size = ((1440. * scale) as u32, (900. * scale) as u32);
            let pixels = |p| window_to_pixels(p, size.1, scale);
            assert_eq!(pixels((0., 900.)), (0., 0.));
            assert_eq!(pixels((1440., 0.)), (size.0 as f64, size.1 as f64));
            let selection = Selection::full(size);
            let overlay = Overlay::from_size(
                size,
                scale,
                View::new(size, size, false),
                &selection,
                crate::Target::Png,
            );
            assert_eq!(overlay.hit(pixels((1401., 34.))), Some(Action::Confirm));
            assert_eq!(overlay.hit(pixels((1401., 866.))), None);
        }
    }
}
