use std::{
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use egui::{TextureId, ViewportId};
use image::RgbaImage;
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalSize},
    event::{ElementState, Ime, MouseButton, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    keyboard::{Key, ModifiersState, NamedKey},
    window::{CursorIcon, Window, WindowId, WindowLevel},
};

use crate::{
    Error, Result, Target, Trace,
    editor::{Action, Point, Region, Selection, View},
    output::Confirmed,
    platform::{self, Display},
    render::{ColorPicker, Overlay, Renderer},
};

const CAPTURE_TIMEOUT: Duration = Duration::from_secs(5);
const IDLE_TIMEOUT: Duration = Duration::from_secs(300);

// Esc / Enter 要等到松键才关闭窗口。期间即使取色键先松开，也不能抢先提交。
#[cfg(any(not(target_os = "macos"), test))]
fn pick_on_key(
    picker: &ColorPicker,
    key: crate::render::ColorKey,
    state: ElementState,
    modifiers: ModifiersState,
    mut pending: impl Iterator<Item = Option<NamedKey>>,
) -> Option<String> {
    let allowed = if key == crate::render::ColorKey::Shift {
        ModifiersState::SHIFT
    } else {
        ModifiersState::empty()
    };
    let blocked = !allowed.contains(modifiers) || pending.any(|key| key.is_some());
    picker.key(key, state.is_pressed(), blocked)
}

enum Message {
    #[cfg(not(target_os = "macos"))]
    Warmup(std::sync::mpsc::Sender<Result<()>>),
    #[cfg(feature = "standalone")]
    Quit,
    Begin(Owner),
    Frames(u64, Result<Vec<RgbaImage>>),
    #[cfg(windows)]
    Prepare(u64, std::iter::Enumerate<std::vec::IntoIter<RgbaImage>>),
    #[cfg(windows)]
    Reveal(u64),
    #[cfg(not(windows))]
    Present(u64, usize, RgbaImage),
    #[cfg(not(windows))]
    Candidates(u64, Vec<Vec<Region>>),
}

enum Owner {
    #[cfg(not(target_os = "macos"))]
    Embedded(crate::embedded::Job),
    #[cfg(feature = "standalone")]
    Client(crate::ipc::Job),
}

impl Owner {
    fn magnifier(&self) -> bool {
        match self {
            #[cfg(not(target_os = "macos"))]
            Self::Embedded(job) => job.magnifier,
            #[cfg(feature = "standalone")]
            Self::Client(_) => false,
        }
    }
    fn info(&self) -> (u64, Target, Trace) {
        match self {
            #[cfg(not(target_os = "macos"))]
            Self::Embedded(j) => (j.serial, j.target, j.trace.clone()),
            #[cfg(feature = "standalone")]
            Self::Client(j) => (j.serial, j.target, j.trace.clone()),
        }
    }
    fn active(&self) -> bool {
        match self {
            #[cfg(not(target_os = "macos"))]
            Self::Embedded(j) => j.active(),
            #[cfg(feature = "standalone")]
            Self::Client(j) => j.alive() && j.authorized(),
        }
    }
    fn complete(self, result: Result<Confirmed>, clipboard: &mut Option<arboard::Clipboard>) {
        match self {
            #[cfg(not(target_os = "macos"))]
            Self::Embedded(j) => j.complete(result, clipboard),
            #[cfg(feature = "standalone")]
            Self::Client(j) => j.complete(result, clipboard),
        }
    }
}

struct Screen {
    window: Arc<Window>,
    id: ViewportId,
    frame: Option<(RgbaImage, TextureId)>,
    pointer: Option<Point>,
    picker: ColorPicker,
    selection: Selection,
    button_down: Option<Action>,
    candidates: Vec<Region>,
    modifiers: ModifiersState,
    pending_key: Option<NamedKey>,
    portal: bool,
    #[cfg(windows)]
    batched: bool,
}

impl Screen {
    fn new(
        el: &ActiveEventLoop,
        display: Option<&Display>,
        renderer: &mut Renderer,
        target: Target,
    ) -> Result<Self> {
        let title = match target {
            Target::Clipboard => "SnapKit · 复制到剪贴板",
            Target::Png => "SnapKit · 返回当前应用",
            #[cfg(feature = "standalone")]
            Target::Stdout => "SnapKit · 返回外部调用方",
            Target::File => "SnapKit · 保存到文件",
        };
        let attrs = Window::default_attributes()
            .with_title(title)
            .with_visible(false)
            .with_active(false);
        let attrs = if let Some(d) = display {
            let attrs = attrs
                .with_decorations(false)
                .with_resizable(false)
                .with_window_level(WindowLevel::AlwaysOnTop);
            #[cfg(target_os = "macos")]
            {
                use winit::{dpi::LogicalPosition, platform::macos::WindowAttributesExtMacOS};
                let size = PhysicalSize::<u32>::from(d.size);
                attrs
                    .with_position(LogicalPosition::<i32>::from(d.origin))
                    .with_inner_size(size.to_logical::<f64>(d.scale))
                    .with_accepts_first_mouse(true)
                    .with_has_shadow(false)
            }
            #[cfg(not(target_os = "macos"))]
            {
                // Windows 上 winit 先定大小再移动。先让小窗口落在目标屏，避免跨屏
                // 时按新旧 DPI 之比放大整张遮罩，再按目标屏的物理尺寸展开。
                #[cfg(windows)]
                let size = PhysicalSize::new(32u32, 32u32);
                #[cfg(not(windows))]
                let size = PhysicalSize::<u32>::from(d.size);
                attrs
                    .with_position(winit::dpi::PhysicalPosition::<i32>::from(d.origin))
                    .with_inner_size(size)
            }
        } else {
            attrs
                .with_inner_size(LogicalSize::new(1100, 740))
                .with_min_inner_size(LogicalSize::new(420, 250))
        };
        let window = Arc::new(el.create_window(attrs).map_err(|_| Error::Unavailable)?);
        #[cfg(windows)]
        if let Some(d) = display {
            Self::fit_overlay(&window, d)?;
        }
        window.set_cursor(CursorIcon::Crosshair);
        let id = ViewportId::from_hash_of(window.id());
        renderer.attach(id, window.clone())?;
        Ok(Self {
            window,
            id,
            frame: None,
            pointer: None,
            picker: ColorPicker::default(),
            selection: Selection::default(),
            button_down: None,
            candidates: vec![],
            modifiers: ModifiersState::empty(),
            pending_key: None,
            portal: display.is_none(),
            #[cfg(windows)]
            batched: false,
        })
    }

    fn hide(&self) {
        #[cfg(windows)]
        if self.batched {
            return platform::hide_overlay(&self.window);
        }
        self.window.set_visible(false);
    }

    #[cfg(not(target_os = "macos"))]
    fn focus(&self) {
        #[cfg(windows)]
        if self.batched {
            return platform::focus_overlay(&self.window);
        }
        self.window.focus_window();
    }

    #[cfg(windows)]
    fn fit_overlay(window: &Window, display: &Display) -> Result<()> {
        let origin = winit::dpi::PhysicalPosition::<i32>::from(display.origin);
        let size = PhysicalSize::<u32>::from(display.size);
        // WM_DPICHANGED 的建议矩形也可能移动窗口。遮罩无边框，客户区与外框同原点。
        if window.inner_position().ok() != Some(origin) {
            window.set_outer_position(origin);
        }
        if window.inner_size() != size {
            let _ = window.request_inner_size(size);
        }
        if window.inner_position().ok() != Some(origin) || window.inner_size() != size {
            return Err(Error::Capture);
        }
        Ok(())
    }

    fn slide(&mut self, view: View, point: Point, target: Target, released: bool) {
        let overlay = Overlay::new(&self.window, view, &self.selection, target);
        if let Some((value, hover)) = overlay.slider_change(point, released) {
            self.selection.slide_size(value, released);
            self.selection.toolbar_hover = hover;
            self.sync_ime();
            self.window.request_redraw();
        }
    }

    fn sync_ime(&self) {
        let editing = self.selection.editing_text();
        self.window.set_ime_allowed(editing);
        if editing && let (Some(view), Some(mark)) = (self.view(), &self.selection.draft) {
            let (x, y) = view.project_point(mark.points[0]);
            self.window.set_ime_cursor_area(
                winit::dpi::PhysicalPosition::new(x, y),
                PhysicalSize::new(1u32, 30u32),
            );
        }
        self.window.request_redraw();
    }

    fn leave(&mut self, magnifier: bool) {
        self.picker.hide(&self.selection);
        let was_inside = self.pointer.take().is_some();
        let hovered = self.selection.hover.take().is_some();
        if self.selection.toolbar_hover.take().is_some()
            || hovered
            || ((cfg!(windows) || magnifier) && was_inside)
        {
            self.window.request_redraw();
        }
    }

    fn hover(&mut self, view: View, p: Point) {
        if self.selection.region.is_none() && !self.selection.dragging() {
            let hover = view
                .pixel(p)
                .and_then(|at| self.candidates.iter().copied().find(|r| r.contains(at)));
            if hover != self.selection.hover {
                self.selection.hover = hover;
                self.window.request_redraw();
            }
        }
    }

    fn view(&self) -> Option<View> {
        let size = self.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return None;
        }
        Some(View::new(
            size.into(),
            self.frame.as_ref()?.0.dimensions(),
            self.portal,
        ))
    }

    fn preview(&self, target: Target, magnifier: bool) -> Result<Overlay<'_>> {
        let view = self.view().ok_or(Error::Capture)?;
        let mut overlay = Overlay::new(&self.window, view, &self.selection, target);
        overlay.inactive = cfg!(windows)
            && self.pointer.is_none()
            && self.selection.region.is_none()
            && !self.selection.dragging();
        if magnifier && let (Some(p), Some((frame, _))) = (self.pointer, &self.frame) {
            overlay = self.picker.preview(overlay, frame, p);
        }
        Ok(overlay)
    }
    fn draw(&self, renderer: &mut Renderer, target: Target, magnifier: bool) -> Result<()> {
        let overlay = self.preview(target, magnifier)?;
        renderer.draw(
            &self.window,
            self.id,
            self.frame.as_ref().ok_or(Error::Capture)?.1,
            &overlay,
        )?;
        self.picker.presented(&overlay);
        Ok(())
    }
}

struct Session {
    target: Target,
    trace: Trace,
    proxy: EventLoopProxy<Message>,
    renderer: Option<Renderer>,
    displays: Vec<Display>,
    screens: Vec<Screen>,
    deadline: Option<Instant>,
    ready: bool,
    first_input: bool,
    owner: Option<Owner>,
    clipboard: Option<arboard::Clipboard>,
    startup_error: Option<Error>,
    #[cfg(feature = "standalone")]
    tray: Option<crate::tray::Tray>,
    embedded: bool,
    #[cfg(target_os = "linux")]
    portal_cancel: Option<async_channel::Sender<()>>,
    lost_focus: Option<Instant>,
    had_focus: bool,
    #[cfg(windows)]
    notification_window: Option<Arc<Window>>,
    #[cfg(windows)]
    desktop_device: Arc<std::sync::Mutex<Option<platform::dxgi::DesktopDevice>>>,
    #[cfg(windows)]
    waiting_gpu: Option<u64>,
}

impl Session {
    fn warmup(&mut self, el: &ActiveEventLoop) -> Result<()> {
        if self.renderer.is_some() {
            return Ok(());
        }
        let mut renderer = Renderer::new();
        let blank = el
            .create_window(
                Window::default_attributes()
                    .with_visible(false)
                    .with_active(false)
                    .with_inner_size(PhysicalSize::new(32u32, 32u32)),
            )
            .map_err(|_| Error::Unavailable)?;
        let blank = Arc::new(blank);
        renderer.attach(ViewportId::ROOT, blank.clone())?;
        renderer.reset();
        #[cfg(windows)]
        {
            platform::privacy::install(&blank)?;
            self.notification_window = Some(blank.clone());
            // 只预建设备，不创建桌面复制会话，不提前读屏。
            if self.embedded
                && let Ok(displays) = platform::layout(el)
                && let [display] = displays.as_slice()
            {
                self.desktop_device = Arc::new(std::sync::Mutex::new(
                    platform::dxgi::DesktopDevice::new(display),
                ));
            }
        }
        #[cfg(not(windows))]
        platform::privacy::install();
        self.renderer = Some(renderer);
        if self.embedded {
            return Ok(());
        }
        #[cfg(feature = "standalone")]
        {
            let quit = self.proxy.clone();
            self.tray = crate::tray::install(move || {
                let _ = quit.send_event(Message::Quit);
            });
            let proxy = self.proxy.clone();
            crate::ipc::listen(move |job| {
                let _ = proxy.send_event(Message::Begin(Owner::Client(job)));
            })
        }
        #[cfg(not(feature = "standalone"))]
        Err(Error::Unavailable)
    }

    fn start(&mut self, el: &ActiveEventLoop, job: Owner) -> Result<()> {
        let (serial, target, trace) = job.info();
        self.target = target;
        self.trace = trace;
        self.owner = Some(job);
        self.check_owner()?;
        self.trace.mark("event_loop_ready");
        let portal = platform::is_portal(el);
        if !portal {
            platform::authorize()?;
            self.check_owner()?;
            self.displays = platform::layout(el)?;
            platform::prioritize(&mut self.displays);
            self.deadline = Some(Instant::now() + CAPTURE_TIMEOUT);
        } else {
            // Portal 包含用户与系统选区框交互的时间，不能套用普通取帧的短超时。
            self.deadline = Some(Instant::now() + IDLE_TIMEOUT);
        }
        #[cfg(target_os = "linux")]
        let cancel = portal.then(|| {
            let (tx, rx) = async_channel::bounded(1);
            self.portal_cancel = Some(tx);
            rx
        });
        let displays = self.displays.clone();
        #[cfg(windows)]
        let desktop_device = match &self.owner {
            Some(Owner::Embedded(job)) if job.recording.is_none() => {
                Some(self.desktop_device.clone())
            }
            _ => None,
        };
        #[cfg(target_os = "linux")]
        let recording = self.owner.as_ref().and_then(|owner| match owner {
            Owner::Embedded(j) => j
                .recording
                .as_ref()
                .map(|r| (r.portal.clone(), r.options.cursor)),
            #[cfg(feature = "standalone")]
            Owner::Client(_) => None,
        });
        let trace = self.trace.clone();
        let proxy = self.proxy.clone();
        let worker = thread::spawn(move || {
            let frames = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                #[cfg(target_os = "linux")]
                if let Some(cancel) = cancel {
                    if let Some((source, cursor)) = recording {
                        return source.preview(cursor, cancel).map(|image| vec![image]);
                    }
                    return platform::portal::capture(&trace, cancel).map(|image| vec![image]);
                }
                #[cfg(windows)]
                if let (Some(device), [display]) = (desktop_device, displays.as_slice()) {
                    trace.screen("dxgi_begin", 0);
                    // 上次取消后采集线程可能仍在退出，不能并发使用立即上下文。
                    if let Ok(mut device) = device.try_lock()
                        && let Some(frame) = platform::dxgi::capture(&mut device, display)
                    {
                        trace.screen("dxgi_ready", 0);
                        return Ok(vec![frame]);
                    }
                    trace.screen("dxgi_fallback", 0);
                }
                platform::capture(&displays, &trace)
            }))
            .unwrap_or(Err(Error::Capture));
            if frames.is_ok() {
                trace.mark("frames_ready");
            }
            let _ = proxy.send_event(Message::Frames(serial, frames));
        });
        #[cfg(not(target_os = "macos"))]
        if let Some(Owner::Embedded(job)) = &mut self.owner
            && let Some(request) = &mut job.recording
        {
            request.preview_worker = Some(worker);
        }
        #[cfg(target_os = "macos")]
        drop(worker);
        let renderer = self.renderer.as_mut().ok_or(Error::Unavailable)?;
        for display in &self.displays {
            self.screens
                .push(Screen::new(el, Some(display), renderer, self.target)?);
        }
        self.trace.mark("render_init");
        Ok(())
    }

    fn check_layout(&self, el: &ActiveEventLoop) -> Result<()> {
        if !self.displays.is_empty() {
            let current = platform::layout(el)?;
            if current.len() != self.displays.len()
                || self.displays.iter().any(|d| !current.contains(d))
            {
                return Err(Error::Capture);
            }
        }
        Ok(())
    }

    fn check_owner(&self) -> Result<()> {
        if self.owner.as_ref().is_some_and(Owner::active) {
            Ok(())
        } else {
            Err(Error::Cancelled)
        }
    }

    fn show(&mut self, el: &ActiveEventLoop, serial: u64, frames: Vec<RgbaImage>) -> Result<()> {
        self.check_owner()?;
        if self.deadline.is_some_and(|d| Instant::now() >= d) {
            return Err(Error::Capture);
        }
        self.check_layout(el)?;
        let renderer = self.renderer.as_mut().ok_or(Error::Unavailable)?;
        if self.displays.is_empty() {
            self.screens
                .push(Screen::new(el, None, renderer, self.target)?);
        }
        if self.screens.len() != frames.len() || frames.is_empty() {
            return Err(Error::Capture);
        }
        // 取帧后不再换序。采集、绘制和诊断始终使用同一个屏幕编号。
        #[cfg(windows)]
        if let Some((i, point)) = self.cursor_screen() {
            self.screens[i].pointer = Some(point);
        }
        // 其他平台副屏延后上传。只取一次初始位置，避免两块屏幕各留下一个放大镜。
        #[cfg(not(windows))]
        if self.magnifying()
            && !self.displays.is_empty()
            && let Some(cursor) = platform::cursor()
            && let Some(i) = self.displays.iter().position(|d| d.contains(cursor))
        {
            self.screens[i].pointer = Some(self.displays[i].local(cursor));
        }
        if !self.displays.is_empty()
            && let Some(overlay_ids) = self
                .screens
                .iter()
                .map(|s| platform::overlay_id(&s.window))
                .collect::<Option<Vec<_>>>()
        {
            // Windows 在遮罩显示之前采集窗口边界，保证鼠标静止时首次点击也能吸附。
            #[cfg(windows)]
            for (s, regions) in self
                .screens
                .iter_mut()
                .zip(platform::candidates(&self.displays, &overlay_ids))
            {
                s.candidates = regions;
            }
            #[cfg(not(windows))]
            {
                let proxy = self.proxy.clone();
                let displays = self.displays.clone();
                thread::spawn(move || {
                    let _ = proxy.send_event(Message::Candidates(
                        serial,
                        platform::candidates(&displays, &overlay_ids),
                    ));
                });
            }
        }
        #[cfg(windows)]
        if frames.len() > 1 {
            for screen in &mut self.screens {
                screen.batched = true;
            }
            return self.prepare_next(serial, frames.into_iter().enumerate());
        }
        let mut frames = frames.into_iter();
        self.present(0, frames.next().ok_or(Error::Capture)?)?;
        self.input_ready();
        #[cfg(not(windows))]
        for (i, frame) in frames.enumerate() {
            self.proxy
                .send_event(Message::Present(serial, i + 1, frame))
                .map_err(|_| Error::Unavailable)?;
        }
        Ok(())
    }

    fn input_ready(&mut self) {
        self.ready = true;
        self.trace.mark("input_ready");
        self.deadline = Some(Instant::now() + IDLE_TIMEOUT);
    }

    #[cfg(windows)]
    fn cursor_screen(&self) -> Option<(usize, Point)> {
        let cursor = platform::cursor()?;
        let i = self.displays.iter().position(|d| d.contains(cursor))?;
        Some((i, self.displays[i].local(cursor)))
    }

    #[cfg(windows)]
    fn check_startup(&self) -> Result<()> {
        self.check_owner()?;
        if self.deadline.is_none_or(|end| Instant::now() >= end) {
            return Err(Error::Capture);
        }
        Ok(())
    }

    #[cfg(windows)]
    fn prepare_next(
        &mut self,
        serial: u64,
        mut frames: std::iter::Enumerate<std::vec::IntoIter<RgbaImage>>,
    ) -> Result<()> {
        // 每屏提交后交还消息泵。最后一屏也不直接显示，先处理排队的锁屏和 DPI 通知。
        self.check_startup()?;
        let (i, frame) = frames.next().ok_or(Error::Capture)?;
        Screen::fit_overlay(&self.screens[i].window, &self.displays[i])?;
        self.prepare_frame(i, frame)?;
        if frames.len() == 0 {
            self.waiting_gpu = Some(serial);
        } else {
            self.proxy
                .send_event(Message::Prepare(serial, frames))
                .map_err(|_| Error::Unavailable)?;
        }
        Ok(())
    }

    #[cfg(windows)]
    fn reveal(&mut self, el: &ActiveEventLoop, serial: u64) -> Result<()> {
        self.check_startup()?;
        self.check_layout(el)?;
        let (focus, point) = self.cursor_screen().ok_or(Error::Cancelled)?;
        if self.screens[focus].pointer.is_none() {
            // 等待时发生跨屏：只重画旧屏和新屏，修正后的帧也必须通过 GPU 屏障。
            let magnifier = self.magnifying();
            let renderer = self.renderer.as_mut().ok_or(Error::Unavailable)?;
            for (i, screen) in self.screens.iter_mut().enumerate() {
                if i == focus {
                    screen.pointer = Some(point);
                    screen.hover(screen.view().ok_or(Error::Capture)?, point);
                } else if screen.pointer.is_some() {
                    screen.leave(magnifier);
                } else {
                    continue;
                }
                screen.draw(renderer, self.target, magnifier)?;
                self.trace.screen("cursor_resubmit", i);
            }
            self.waiting_gpu = Some(serial);
            return Ok(());
        }
        self.trace.mark("first_frames_ready");
        let mut windows = Vec::with_capacity(self.screens.len());
        for (screen, display) in self.screens.iter().zip(&self.displays) {
            if screen.frame.is_none()
                || screen.window.is_visible() != Some(false)
                || screen.window.inner_position().ok() != Some(display.origin.into())
                || screen.window.inner_size() != display.size.into()
            {
                return Err(Error::Capture);
            }
            windows.push(screen.window.as_ref());
        }
        self.trace.mark("reveal_begin");
        self.check_startup()?;
        platform::show_overlays(&windows)?;
        self.trace.mark("reveal_end");
        self.check_owner()?;
        self.screens[focus].focus();
        self.trace.screen("focus_requested", focus);
        self.input_ready();
        Ok(())
    }

    fn present(&mut self, i: usize, frame: RgbaImage) -> Result<()> {
        self.prepare_frame(i, frame)?;
        #[cfg(windows)]
        self.check_startup()?;
        let window = &self.screens[i].window;
        window.set_visible(true);
        if i == 0 {
            window.focus_window();
        }
        Ok(())
    }

    fn prepare_frame(&mut self, i: usize, frame: RgbaImage) -> Result<()> {
        let magnifier = self.magnifying();
        let screen = &mut self.screens[i];
        let renderer = self.renderer.as_mut().ok_or(Error::Unavailable)?;
        if screen.portal {
            screen.selection = Selection::full(frame.dimensions());
        }
        #[cfg(not(target_os = "macos"))]
        if let Some(Owner::Embedded(job)) = &self.owner {
            job.configure(&mut screen.selection, None);
            if screen.portal
                && let Some(settings) = &mut screen.selection.recording
            {
                settings.reauthorize_cursor = true;
                if settings.display {
                    screen.selection.region = Some(Region {
                        x: 0,
                        y: 0,
                        width: frame.width(),
                        height: frame.height(),
                    });
                }
            }
        }
        let id = renderer.upload(&frame)?;
        self.trace.screen("texture_queued", i);
        screen.frame = Some((frame, id));
        if let (Some(view), Some(p)) = (screen.view(), screen.pointer) {
            screen.hover(view, p);
        }
        screen.draw(renderer, self.target, magnifier)?;
        self.trace.screen("first_submit", i);
        Ok(())
    }

    fn magnifying(&self) -> bool {
        self.owner.as_ref().is_some_and(Owner::magnifier)
            && self.screens.iter().all(|screen| screen.selection.framing())
    }

    fn finish(&mut self, el: &ActiveEventLoop, result: Result<Confirmed>) {
        if let Some(job) = self.close_session(el) {
            job.complete(result, &mut self.clipboard);
        }
    }

    fn close_session(&mut self, el: &ActiveEventLoop) -> Option<Owner> {
        #[cfg(target_os = "linux")]
        self.portal_cancel.take(); // 关闭本次请求的通道，唤醒仍在等待系统回包的线程。
        let job = self.owner.take()?;
        for screen in &self.screens {
            screen.hide();
        }
        #[cfg(windows)]
        {
            self.waiting_gpu = None;
        }
        self.screens.clear();
        self.lost_focus = None;
        self.had_focus = false;
        self.displays.clear();
        self.deadline = None;
        self.first_input = false;
        self.ready = false;
        if let Some(renderer) = &mut self.renderer {
            renderer.reset();
        }
        el.set_control_flow(ControlFlow::Wait);
        Some(job)
    }

    fn confirm(&mut self, el: &ActiveEventLoop, index: usize) -> Result<()> {
        self.check_owner()?;
        let Some(region) = self.screens[index].selection.confirmed() else {
            return Ok(());
        };
        self.check_layout(el)?;
        if !self.first_input {
            self.trace.screen("first_input", index);
        }
        self.trace.mark("confirmed");
        #[cfg(not(target_os = "macos"))]
        if let Some(mut settings) = self.screens[index].selection.recording {
            if !self.screens[index].selection.enabled(Action::Confirm) {
                return Ok(());
            }
            if settings.countdown > 0 {
                // 复用当前有焦点的窗口，缩成独立倒计时条。仅截获本窗口的 Esc，
                // 不使用全局键盘监听，也不把倒计时画面交给采集后端。
                for (i, s) in self.screens.iter().enumerate() {
                    if i != index {
                        s.hide();
                    }
                }
                let s = &mut self.screens[index];
                let until = Instant::now() + Duration::from_secs(settings.countdown.into());
                settings.countdown = 0;
                s.selection.recording = Some(settings);
                s.selection.countdown_until = Some(until);
                s.window.set_title("SnapKit Countdown");
                s.window.set_cursor(CursorIcon::Pointer);
                s.window.set_min_inner_size(None::<PhysicalSize<u32>>);
                let size = LogicalSize::new(332., 56.).to_physical::<u32>(s.window.scale_factor());
                let _ = s.window.request_inner_size(size);
                if let Some(d) = self.displays.get(index) {
                    let x = d.origin.0 + (d.size.0 as i32 - size.width as i32) / 2;
                    s.window
                        .set_outer_position(winit::dpi::PhysicalPosition::new(x, d.origin.1 + 32));
                }
                s.focus();
                s.window.request_redraw();
                self.deadline = None;
                self.lost_focus = None;
                el.set_control_flow(ControlFlow::WaitUntil(
                    Instant::now() + Duration::from_millis(50),
                ));
                return Ok(());
            }
            let display = self.displays.get(index).cloned();
            if let Some(Owner::Embedded(job)) = self.close_session(el) {
                job.record_region(display, region, settings);
            }
            return Ok(());
        }
        let screen = &mut self.screens[index];
        let (frame, texture) = screen.frame.take().ok_or(Error::Capture)?;
        let confirmed = if screen.selection.marks.is_empty() {
            Confirmed { frame, region }
        } else {
            let image = self.renderer.as_ref().ok_or(Error::Unavailable)?.export(
                texture,
                frame.dimensions(),
                &screen.selection,
                region,
            )?;
            Confirmed {
                frame: image,
                region: Region {
                    x: 0,
                    y: 0,
                    ..region
                },
            }
        };
        self.finish(el, Ok(confirmed));
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    fn picker_screen(&self) -> Option<usize> {
        // 键盘焦点与光标可能不在同一屏。Portal 只有一个视图，不查询 X11 指针。
        let i = if self.screens.len() == 1 {
            0
        } else {
            let cursor = platform::cursor()?;
            self.displays.iter().position(|d| d.contains(cursor))?
        };
        self.screens
            .get(i)
            .filter(|s| s.pointer.is_some() && s.view().is_some())
            .map(|_| i)
    }

    fn handle(&mut self, el: &ActiveEventLoop, i: usize, event: WindowEvent) -> Result<()> {
        #[cfg(not(target_os = "macos"))]
        if let Some(active) = self
            .screens
            .iter()
            .position(|s| s.selection.countdown_until.is_some())
        {
            if i != active {
                return Ok(());
            }
            let s = &self.screens[i];
            match event {
                WindowEvent::CloseRequested
                | WindowEvent::MouseInput {
                    state: ElementState::Pressed,
                    ..
                } => return Err(Error::Cancelled),
                WindowEvent::KeyboardInput { event, .. }
                    if event.logical_key == Key::Named(NamedKey::Escape) =>
                {
                    return Err(Error::Cancelled);
                }
                WindowEvent::Resized(size) if size.width > 0 && size.height > 0 => {
                    self.renderer
                        .as_mut()
                        .ok_or(Error::Unavailable)?
                        .resize(s.id, size.into());
                    s.window.request_redraw();
                }
                WindowEvent::RedrawRequested if s.view().is_some() => s.draw(
                    self.renderer.as_mut().ok_or(Error::Unavailable)?,
                    self.target,
                    false,
                )?,
                _ => {}
            }
            return Ok(());
        }
        let magnifier = self.ready && self.magnifying();
        #[cfg(not(target_os = "macos"))]
        if magnifier {
            // 键盘可能在另一块屏幕。按键被打断时，所有屏幕都要丢弃待交付色值。
            let interrupted = match &event {
                WindowEvent::KeyboardInput { event, .. } => {
                    event.state.is_pressed() && !event.repeat
                }
                WindowEvent::ModifiersChanged(m) => {
                    !m.state().is_empty() && m.state() != ModifiersState::SHIFT
                }
                WindowEvent::Focused(false)
                | WindowEvent::MouseInput {
                    state: ElementState::Pressed,
                    ..
                } => true,
                _ => false,
            };
            if interrupted {
                for s in &self.screens {
                    s.picker.cancel_key();
                }
            }
            if let WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } = &event
                && !event.repeat
            {
                let text = match &event.logical_key {
                    Key::Named(NamedKey::Shift) => "shift",
                    Key::Character(text) => text.as_str(),
                    _ => "",
                };
                if let Some(key) = crate::render::ColorKey::parse(text) {
                    if !self
                        .screens
                        .iter()
                        .any(|s| s.selection.dragging() || s.button_down.is_some())
                        && let Some(slot) = self.picker_screen()
                    {
                        let screen = &self.screens[slot];
                        let color = pick_on_key(
                            &screen.picker,
                            key,
                            event.state,
                            self.screens[i].modifiers,
                            self.screens.iter().map(|s| s.pending_key),
                        );
                        if let Some(color) = color {
                            self.check_owner()?;
                            self.check_layout(el)?;
                            if let Some(Owner::Embedded(job)) = self.close_session(el) {
                                job.complete_color(|| {
                                    crate::output::copy_color(color, &mut self.clipboard)
                                });
                            }
                        } else if key == crate::render::ColorKey::Shift && !event.state.is_pressed()
                        {
                            screen.window.request_redraw();
                        }
                    }
                    return Ok(());
                }
                if let Some(delta) = crate::render::nudge_direction(text) {
                    if event.state.is_pressed()
                        && self.screens[i].modifiers.is_empty()
                        && self
                            .screens
                            .iter()
                            .all(|s| s.pending_key.is_none() && s.button_down.is_none())
                        && let Some(slot) = self.picker_screen()
                    {
                        let screen = &mut self.screens[slot];
                        if let (Some(view), Some(raw)) = (screen.view(), screen.pointer)
                            && let Some(at) =
                                screen.picker.nudge(&mut screen.selection, view, raw, delta)
                        {
                            screen.hover(view, at);
                            screen.window.request_redraw();
                        }
                    }
                    return Ok(());
                }
            }
        }
        #[cfg(not(windows))]
        if self.ready
            && self.owner.as_ref().is_some_and(Owner::magnifier)
            && matches!(event, WindowEvent::CursorMoved { .. })
        {
            for (j, other) in self.screens.iter_mut().enumerate() {
                if j != i && other.pointer.is_some() {
                    other.leave(true);
                }
            }
        }
        #[cfg(windows)]
        if self.ready
            && matches!(
                event,
                WindowEvent::CursorMoved { .. } | WindowEvent::CursorEntered { .. }
            )
            && self.screens[i].pointer.is_none()
            && !self
                .screens
                .iter()
                .any(|s| s.selection.dragging() || s.button_down.is_some())
        {
            // 只在截图窗口之间交接焦点。已有选区时保留 Enter 和文字输入的归属。
            let handoff = self.screens.iter().any(|s| s.window.has_focus())
                && self.screens.iter().all(|s| s.selection.region.is_none());
            for (j, other) in self.screens.iter_mut().enumerate() {
                if i != j {
                    other.leave(magnifier);
                }
            }
            let screen = &mut self.screens[i];
            if let Some(p) = platform::cursor().filter(|&p| self.displays[i].contains(p)) {
                let local = self.displays[i].local(p);
                screen.pointer = Some(local);
                if let Some(view) = screen.view() {
                    screen.hover(view, local);
                }
            }
            screen.window.request_redraw();
            if handoff && !screen.window.has_focus() {
                screen.focus();
            }
        }
        let screen = &mut self.screens[i];
        match event {
            WindowEvent::Focused(focused) if self.ready => {
                // 切到同一会话的其他屏幕会先失焦再获焦，保留短暂的事件交接时间。
                // X11 在首次映射前可能先收到 Focused(false)，此时尚未发生焦点交接。
                self.had_focus |= focused;
                self.lost_focus = (self.had_focus && !focused).then(Instant::now);
                if !focused {
                    screen.picker.clear();
                    screen.pending_key = None;
                    screen.button_down = None;
                    screen.selection.finish_slider();
                }
            }
            WindowEvent::CloseRequested
            | WindowEvent::Destroyed
            | WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Right,
                ..
            } => return Err(Error::Cancelled),
            WindowEvent::ModifiersChanged(m) => screen.modifiers = m.state(),
            WindowEvent::Ime(ime) if screen.selection.editing_text() => {
                self.deadline = Some(Instant::now() + IDLE_TIMEOUT);
                match ime {
                    Ime::Preedit(value, _) => screen.selection.preedit = value,
                    Ime::Commit(value) => {
                        screen.selection.preedit.clear();
                        screen.selection.append_text(&value);
                    }
                    Ime::Disabled => screen.selection.preedit.clear(),
                    _ => {}
                }
                screen.window.request_redraw();
            }
            // 关闭窗口前等到松键。否则 X11 可能把下一次会话的首个回车认作长按。
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } if self.ready && !event.state.is_pressed() => {
                if let Key::Named(key) = event.logical_key
                    && screen.pending_key == Some(key)
                {
                    screen.pending_key = None;
                    match key {
                        NamedKey::Escape => return Err(Error::Cancelled),
                        NamedKey::Enter => {
                            if let Some(selected) = self
                                .screens
                                .iter()
                                .position(|s| s.selection.confirmed().is_some())
                            {
                                return self.confirm(el, selected);
                            }
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } if self.ready && event.state.is_pressed() => {
                self.deadline = Some(Instant::now() + IDLE_TIMEOUT);
                if screen.selection.editing_text() {
                    screen.pending_key = None;
                    if !screen.selection.preedit.is_empty() {
                        return Ok(());
                    }
                    match &event.logical_key {
                        Key::Named(NamedKey::Escape) => screen.selection.discard_text(),
                        Key::Named(NamedKey::Enter) => screen.selection.commit_text(),
                        Key::Named(NamedKey::Backspace) => {
                            if let Some(d) = screen.selection.draft.as_mut() {
                                d.text.pop();
                            }
                        }
                        _ if !screen.modifiers.control_key() && !screen.modifiers.super_key() => {
                            if let Some(t) = event.text {
                                screen.selection.append_text(&t)
                            }
                        }
                        _ => {}
                    }
                    screen.sync_ime();
                    return Ok(());
                }
                if event.repeat {
                    return Ok(());
                }
                match event.logical_key {
                    Key::Named(NamedKey::Delete | NamedKey::Backspace) => {
                        screen.selection.delete_selected();
                        screen.window.request_redraw();
                    }
                    Key::Character(ref key) => {
                        if let Some(action) = Action::shortcut(key, screen.modifiers.shift_key()) {
                            screen.selection.action(action);
                        }
                        screen.window.request_redraw();
                    }
                    Key::Named(key @ (NamedKey::Escape | NamedKey::Enter)) => {
                        screen.pending_key = Some(key)
                    }
                    _ => {}
                }
            }
            WindowEvent::Resized(size) => {
                // Windows 遮罩在 attach 前已经按物理像素配置。忽略创建时的旧尺寸和
                // 显示时重复的 WM_SIZE，避免重建交换链丢掉已绘制的首帧。倒计时另行处理。
                #[cfg(windows)]
                if !screen.portal
                    && (!self.ready
                        || size != screen.window.inner_size()
                        || self.displays[i].size == (size.width, size.height))
                {
                    return Ok(());
                }
                screen.picker.clear();
                if !screen.portal
                    && self.ready
                    && self.displays[i].size != (size.width, size.height)
                {
                    return Err(Error::Capture);
                }
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.resize(screen.id, size.into());
                }
                screen.window.request_redraw();
            }
            WindowEvent::Moved(_) if self.ready && !screen.portal => self.check_layout(el)?,
            #[cfg(windows)]
            WindowEvent::ScaleFactorChanged {
                mut inner_size_writer,
                ..
            } if !screen.portal => {
                // 窗口跨屏不等于显示器配置改变。只接受布局仍与抓屏快照一致的事件，
                // 并覆盖 winit 按逻辑尺寸换算的建议值（包括延迟送达的创建事件）。
                self.check_layout(el)?;
                inner_size_writer
                    .request_inner_size(self.displays[i].size.into())
                    .map_err(|_| Error::Capture)?;
            }
            #[cfg(not(windows))]
            WindowEvent::ScaleFactorChanged { scale_factor, .. }
                if !screen.portal && scale_factor != self.displays[i].scale =>
            {
                return Err(Error::Capture);
            }
            WindowEvent::ScaleFactorChanged { .. } if screen.portal => {
                screen.picker.clear();
                screen.window.request_redraw();
            }
            WindowEvent::RedrawRequested if self.ready && screen.view().is_some() => {
                screen.draw(
                    self.renderer.as_mut().ok_or(Error::Unavailable)?,
                    self.target,
                    magnifier,
                )?;
            }
            WindowEvent::CursorMoved { position, .. } if self.ready => {
                self.deadline = Some(Instant::now() + IDLE_TIMEOUT);
                let point = (position.x, position.y);
                if magnifier && screen.pointer != Some(point) {
                    screen.window.request_redraw();
                }
                screen.pointer = Some(point);
                if let Some(view) = screen.view() {
                    let canvas = screen.picker.canvas_point(point);
                    if screen.button_down == Some(Action::SizeSlider) {
                        screen.slide(view, point, self.target, false);
                    } else if screen.selection.dragging() {
                        screen.selection.drag(view, canvas);
                        screen.window.request_redraw();
                    } else {
                        screen.hover(view, canvas);
                        let overlay =
                            Overlay::new(&screen.window, view, &screen.selection, self.target);
                        let hit = overlay.hover(point);
                        // Portal 的留白、工具栏都不能沿用上一次取色，即使重绘还在排队。
                        if magnifier
                            && screen.portal
                            && (hit.is_some() || !overlay.over_image(point))
                        {
                            screen.picker.clear();
                        }
                        if screen.selection.toolbar_hover != hit {
                            screen.selection.toolbar_hover = hit;
                            screen.window.request_redraw();
                        }
                    }
                    screen.window.set_cursor(screen.selection.cursor(
                        view,
                        point,
                        screen.window.scale_factor(),
                        screen.selection.toolbar_hover,
                    ));
                }
            }
            WindowEvent::CursorLeft { .. } if self.ready => screen.leave(magnifier),
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } if self.ready => {
                self.deadline = Some(Instant::now() + IDLE_TIMEOUT);
                let Some(view) = screen.view() else {
                    return Ok(());
                };
                let point = screen.pointer.or_else(|| {
                    let display = self.displays.get(i)?;
                    platform::cursor().map(|p| display.local(p))
                });
                let input = point.map(|raw| {
                    let overlay =
                        Overlay::new(&screen.window, view, &screen.selection, self.target);
                    screen
                        .picker
                        .button_input(&overlay, raw, state.is_pressed())
                });
                let on_button = input.and_then(|(hit, _)| hit);
                if state.is_pressed() {
                    screen.pending_key = None;
                    screen.button_down = on_button;
                    if on_button == Some(Action::SizeSlider)
                        && let Some(p) = point
                    {
                        screen.slide(view, p, self.target, false);
                        return Ok(());
                    }
                    if let Some((None, p)) = input {
                        screen.hover(view, p);
                        let scale = screen.window.scale_factor();
                        let started = if screen.modifiers.alt_key() {
                            screen.selection.press_new(view, p, scale)
                        } else {
                            screen.selection.press(view, p, scale)
                        };
                        if !started {
                            return Ok(());
                        }
                        if !self.first_input {
                            self.trace.screen("first_input", i);
                            self.first_input = true;
                        }
                        screen.sync_ime();
                        for (other, s) in self.screens.iter_mut().enumerate() {
                            if other != i {
                                s.selection.reset();
                                s.picker.clear();
                                s.button_down = None;
                                s.sync_ime();
                                s.window.request_redraw();
                            }
                        }
                    }
                } else if let Some(action) = screen.button_down.take() {
                    if action == Action::SizeSlider {
                        if let Some(p) = point {
                            screen.slide(view, p, self.target, true);
                            screen.window.set_cursor(screen.selection.cursor(
                                view,
                                p,
                                screen.window.scale_factor(),
                                screen.selection.toolbar_hover,
                            ));
                        }
                    } else if Some(action) == on_button {
                        match action {
                            Action::Confirm => return self.confirm(el, i),
                            _ if !screen.selection.preedit.is_empty() => {}
                            #[cfg(not(target_os = "macos"))]
                            Action::Host(a) => {
                                if let Some(Owner::Embedded(job)) = &mut self.owner {
                                    job.choose(a)?;
                                    return self.confirm(el, i);
                                }
                            }
                            Action::Cancel => return Err(Error::Cancelled),
                            #[cfg(target_os = "linux")]
                            Action::RecordCursor if screen.portal => {
                                let current = screen.selection.recording.ok_or(Error::Capture)?;
                                let mut owner = self.close_session(el).ok_or(Error::Cancelled)?;
                                if let Owner::Embedded(job) = &mut owner
                                    && let Some(request) = job.recording.as_mut()
                                {
                                    request.options.cursor = !current.cursor;
                                    request.options.countdown_sec = current.countdown;
                                    request.options.mode = if current.display {
                                        crate::RecordingMode::Display
                                    } else {
                                        crate::RecordingMode::Region
                                    };
                                }
                                // 滑标模式属于本次授权，重新选择后必须再次确认，不能沿用旧矩形。
                                return self.start(el, owner);
                            }
                            other => screen.selection.picker_action(other, view.image),
                        }
                        screen.sync_ime();
                        screen.window.request_redraw();
                        if action == Action::RecordMode {
                            for (n, other) in self.screens.iter_mut().enumerate() {
                                if n != i {
                                    other.selection.reset();
                                    other.window.request_redraw();
                                }
                            }
                            return Ok(());
                        }
                    }
                } else {
                    if let Some((_, canvas)) = input {
                        screen.selection.drag(view, canvas);
                    } else {
                        screen.picker.clear();
                    }
                    screen.selection.release();
                    if let Some(p) = point {
                        screen.window.set_cursor(screen.selection.cursor(
                            view,
                            p,
                            screen.window.scale_factor(),
                            None,
                        ));
                    }
                    screen.window.request_redraw();
                }
            }
            _ => {}
        }
        Ok(())
    }
}

impl ApplicationHandler<Message> for Session {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        // 内嵌版只建立事件循环。设备预热失败时保留循环，下一次请求可重新预热。
        if self.embedded {
            return;
        }
        if let Err(e) = self.warmup(el) {
            self.startup_error = Some(e);
            el.exit();
        }
    }
    fn suspended(&mut self, el: &ActiveEventLoop) {
        self.finish(el, Err(Error::Cancelled));
    }
    fn user_event(&mut self, el: &ActiveEventLoop, event: Message) {
        let active = self.owner.as_ref().map(|job| job.info().0);
        let result = match event {
            #[cfg(not(target_os = "macos"))]
            Message::Warmup(reply) => {
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.warmup(el)))
                        .unwrap_or(Err(Error::Unavailable));
                let _ = reply.send(result);
                return;
            }
            #[cfg(feature = "standalone")]
            Message::Quit => {
                if self.owner.is_some() {
                    self.finish(el, Err(Error::Cancelled));
                }
                el.exit();
                return;
            }
            #[cfg(not(windows))]
            Message::Candidates(serial, windows) if active == Some(serial) => {
                for (screen, regions) in self.screens.iter_mut().zip(windows) {
                    screen.candidates = regions;
                    if let (Some(view), Some(p)) = (screen.view(), screen.pointer) {
                        screen.hover(view, screen.picker.canvas_point(p));
                    }
                }
                Ok(())
            }
            Message::Begin(job) if active.is_none() => self.start(el, job),
            Message::Begin(job) => {
                job.complete(Err(Error::Busy), &mut self.clipboard);
                return;
            }
            Message::Frames(serial, result) if active == Some(serial) => {
                result.and_then(|frames| self.show(el, serial, frames))
            }
            #[cfg(windows)]
            Message::Prepare(serial, frames) if active == Some(serial) && !self.ready => {
                self.prepare_next(serial, frames)
            }
            #[cfg(windows)]
            Message::Reveal(serial) if active == Some(serial) && !self.ready => {
                self.reveal(el, serial)
            }
            #[cfg(not(windows))]
            Message::Present(serial, i, frame) if active == Some(serial) => {
                self.check_owner().and_then(|_| self.present(i, frame))
            }
            _ => return,
        };
        if let Err(e) = result {
            self.finish(el, Err(e));
        }
    }
    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if let Some(i) = self.screens.iter().position(|s| s.window.id() == id)
            && let Err(e) = self.handle(el, i, event)
        {
            self.finish(el, Err(e));
        }
    }
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if self.owner.is_none() {
            return;
        }
        if self
            .lost_focus
            .is_some_and(|since| since.elapsed() >= Duration::from_millis(200))
            && !self.screens.iter().any(|s| s.window.has_focus())
        {
            self.finish(el, Err(Error::Cancelled));
            return;
        }
        if self.check_owner().is_err() {
            self.finish(el, Err(Error::Cancelled));
            return;
        }
        #[cfg(windows)]
        if let Some(serial) = self.waiting_gpu {
            let result = self.check_startup().and_then(|_| {
                self.renderer
                    .as_ref()
                    .ok_or(Error::Unavailable)?
                    .first_frames_done()
            });
            match result {
                Ok(false) => {
                    el.set_control_flow(ControlFlow::WaitUntil(
                        Instant::now() + Duration::from_millis(2),
                    ));
                    return;
                }
                Ok(true) => {
                    self.waiting_gpu = None;
                    if self.proxy.send_event(Message::Reveal(serial)).is_err() {
                        self.finish(el, Err(Error::Unavailable));
                        return;
                    }
                }
                Err(error) => {
                    self.finish(el, Err(error));
                    return;
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        if let Some((index, until)) = self
            .screens
            .iter()
            .enumerate()
            .find_map(|(i, s)| s.selection.countdown_until.map(|t| (i, t)))
        {
            if Instant::now() >= until {
                if let Some(settings) = &mut self.screens[index].selection.recording {
                    settings.countdown = 0;
                }
                if let Err(e) = self.confirm(el, index) {
                    self.finish(el, Err(e));
                }
            } else {
                let screen = &mut self.screens[index];
                let remaining = until.saturating_duration_since(Instant::now()).as_secs() as u8 + 1;
                if let Some(settings) = &mut screen.selection.recording
                    && settings.countdown != remaining
                {
                    settings.countdown = remaining;
                    screen.window.request_redraw();
                }
                el.set_control_flow(ControlFlow::WaitUntil(
                    until.min(Instant::now() + Duration::from_millis(100)),
                ));
            }
            return;
        }
        let check = Instant::now() + Duration::from_millis(100);
        el.set_control_flow(ControlFlow::WaitUntil(check));
        if let Some(deadline) = self.deadline {
            if Instant::now() >= deadline {
                self.finish(
                    el,
                    Err(if self.ready {
                        Error::Cancelled
                    } else {
                        Error::Capture
                    }),
                );
            } else {
                el.set_control_flow(ControlFlow::WaitUntil(deadline.min(check)));
            }
        }
    }
}

#[cfg(feature = "standalone")]
pub fn serve() -> Result<()> {
    run(None)
}

#[cfg(not(target_os = "macos"))]
fn runtime() -> Result<EventLoopProxy<Message>> {
    use std::sync::{Mutex, OnceLock, mpsc};
    // winit 不允许重建 EventLoop。只缓存已创建的代理，不缓存图形设备和预热错误。
    static PROXY: OnceLock<EventLoopProxy<Message>> = OnceLock::new();
    static STARTING: Mutex<Option<mpsc::Receiver<EventLoopProxy<Message>>>> = Mutex::new(None);
    if let Some(proxy) = PROXY.get() {
        return Ok(proxy.clone());
    }
    let mut starting = STARTING.lock().map_err(|_| Error::Unavailable)?;
    if let Some(proxy) = PROXY.get() {
        return Ok(proxy.clone());
    }
    if starting.is_none() {
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("snapkit-ui".into())
            .spawn(move || {
                let _ = run(Some(tx));
            })
            .map_err(|_| Error::Unavailable)?;
        *starting = Some(rx);
    }
    // 等待超时时保留接收端，迟到的事件循环仍能在下一次调用被使用。
    let proxy = starting
        .as_ref()
        .ok_or(Error::Unavailable)?
        .recv_timeout(Duration::from_secs(15))
        .map_err(|_| Error::Unavailable)?;
    let _ = PROXY.set(proxy.clone());
    *starting = None;
    Ok(proxy)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn init() -> Result<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    runtime()?
        .send_event(Message::Warmup(tx))
        .map_err(|_| Error::Unavailable)?;
    rx.recv_timeout(Duration::from_secs(15))
        .map_err(|_| Error::Unavailable)?
}
#[cfg(not(target_os = "macos"))]
pub(crate) fn submit(job: crate::embedded::Job) -> Result<()> {
    // 先同步占用请求票据，等待事件循环与设备的工作不占用宿主线程。
    thread::Builder::new()
        .name("snapkit-submit".into())
        .spawn(move || {
            #[cfg(target_os = "linux")]
            let mut job = job;
            #[cfg(target_os = "linux")]
            if let Some(request) = &mut job.recording {
                match crate::recording::linux::Monitor::start() {
                    Ok(watch) => request.monitor = Some(watch),
                    Err(e) => {
                        job.complete(Err(e), &mut None);
                        return;
                    }
                }
            }
            if let Err(e) = init() {
                job.complete(Err(e), &mut None);
            } else if !job.active() {
                job.complete(Err(Error::Cancelled), &mut None);
            } else if let Ok(proxy) = runtime() {
                let _ = proxy.send_event(Message::Begin(Owner::Embedded(job)));
            }
        })
        .map(|_| ())
        .map_err(|_| Error::Unavailable)
}

fn run(initialized: Option<std::sync::mpsc::Sender<EventLoopProxy<Message>>>) -> Result<()> {
    let mut builder = EventLoop::with_user_event();
    #[cfg(target_os = "linux")]
    if initialized.is_some() {
        use winit::platform::{wayland::EventLoopBuilderExtWayland, x11::EventLoopBuilderExtX11};
        EventLoopBuilderExtWayland::with_any_thread(&mut builder, true);
        EventLoopBuilderExtX11::with_any_thread(&mut builder, true);
    }
    #[cfg(target_os = "windows")]
    {
        use winit::platform::windows::EventLoopBuilderExtWindows;
        // 不改变嵌入宿主已经设置的进程 DPI 策略。
        builder
            .with_any_thread(initialized.is_some())
            .with_dpi_aware(initialized.is_none());
    }
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        builder
            .with_activation_policy(ActivationPolicy::Accessory)
            .with_activate_ignoring_other_apps(false);
    }
    let event_loop = builder.build().map_err(|_| Error::Unavailable)?;
    if let Some(tx) = &initialized {
        tx.send(event_loop.create_proxy())
            .map_err(|_| Error::Unavailable)?;
    }
    let mut session = Session {
        target: Target::Clipboard,
        trace: Trace::new(false),
        proxy: event_loop.create_proxy(),
        renderer: None,
        displays: vec![],
        screens: vec![],
        deadline: None,
        ready: false,
        first_input: false,
        owner: None,
        clipboard: None,
        startup_error: None,
        #[cfg(feature = "standalone")]
        tray: None,
        embedded: initialized.is_some(),
        #[cfg(target_os = "linux")]
        portal_cancel: None,
        lost_focus: None,
        had_focus: false,
        #[cfg(windows)]
        notification_window: None,
        #[cfg(windows)]
        desktop_device: Default::default(),
        #[cfg(windows)]
        waiting_gpu: None,
    };
    event_loop
        .run_app(&mut session)
        .map_err(|_| Error::Unavailable)?;
    session.startup_error.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::ColorKey;

    #[cfg(windows)]
    #[test]
    #[ignore = "仅限隔离 Windows 桌面：显示三个合成窗口，不抓屏"]
    fn windows_overlay_batch_preserves_physical_bounds_and_can_hide() {
        use winit::platform::windows::EventLoopBuilderExtWindows;

        struct Probe;
        impl ApplicationHandler for Probe {
            fn resumed(&mut self, el: &ActiveEventLoop) {
                let mut renderer = Renderer::new();
                let mut screens = Vec::new();
                for (i, scale) in [1.0, 1.5, 1.75].into_iter().enumerate() {
                    let display = Display {
                        key: i as u32,
                        origin: (40 + 250 * i as i32, 100),
                        size: (240, 150),
                        scale,
                    };
                    let mut s =
                        Screen::new(el, Some(&display), &mut renderer, Target::Png).unwrap();
                    let frame = RgbaImage::from_pixel(240, 150, image::Rgba([20, 80, 160, 255]));
                    let texture = renderer.upload(&frame).unwrap();
                    s.frame = Some((frame, texture));
                    s.draw(&mut renderer, Target::Png, false).unwrap();
                    screens.push(s);
                    assert!(screens.iter().all(|s| s.window.is_visible() == Some(false)));
                }
                let deadline = Instant::now() + CAPTURE_TIMEOUT;
                while !renderer.first_frames_done().unwrap() {
                    assert!(Instant::now() < deadline);
                    std::thread::yield_now();
                }
                let windows: Vec<_> = screens.iter().map(|s| s.window.as_ref()).collect();
                platform::show_overlays(&windows).unwrap();
                for (i, window) in windows.iter().enumerate() {
                    assert_eq!(window.is_visible(), Some(true));
                    assert_eq!(window.inner_size(), PhysicalSize::new(240, 150));
                    assert_eq!(
                        window.inner_position().unwrap(),
                        (40 + 250 * i as i32, 100).into()
                    );
                    platform::hide_overlay(window);
                    assert_eq!(window.is_visible(), Some(false));
                }
                renderer.reset();
                el.exit();
            }
            fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
        }

        EventLoop::builder()
            .with_any_thread(true)
            .build()
            .unwrap()
            .run_app(&mut Probe)
            .unwrap();
    }

    #[test]
    fn pending_escape_or_enter_wins_over_color_key_on_either_screen() {
        let picker = ColorPicker::default();
        let size = (800, 600);
        let frame = RgbaImage::from_pixel(800, 600, image::Rgba([0, 190, 124, 255]));
        let selection = Selection::default();
        let preview = Overlay::from_size(
            size,
            1.,
            View::new(size, size, false),
            &selection,
            Target::Png,
        )
        .with_loupe(&frame, (200., 150.));
        picker.presented(&preview);
        let idle = [None, None];
        for modifiers in [
            ModifiersState::CONTROL,
            ModifiersState::SUPER,
            ModifiersState::ALT,
            ModifiersState::SHIFT,
        ] {
            pick_on_key(
                &picker,
                ColorKey::Copy,
                ElementState::Pressed,
                modifiers,
                idle.into_iter(),
            );
            assert!(
                pick_on_key(
                    &picker,
                    ColorKey::Copy,
                    ElementState::Released,
                    ModifiersState::empty(),
                    idle.into_iter()
                )
                .is_none()
            );
        }
        pick_on_key(
            &picker,
            ColorKey::Shift,
            ElementState::Pressed,
            ModifiersState::SHIFT,
            idle.into_iter(),
        );
        pick_on_key(
            &picker,
            ColorKey::Shift,
            ElementState::Released,
            ModifiersState::empty(),
            idle.into_iter(),
        );
        picker.presented(&picker.preview(
            Overlay::from_size(
                size,
                1.,
                View::new(size, size, false),
                &selection,
                Target::Png,
            ),
            &frame,
            (200., 150.),
        ));
        pick_on_key(
            &picker,
            ColorKey::Copy,
            ElementState::Pressed,
            ModifiersState::empty(),
            idle.into_iter(),
        );
        assert_eq!(
            pick_on_key(
                &picker,
                ColorKey::Copy,
                ElementState::Released,
                ModifiersState::empty(),
                idle.into_iter()
            )
            .as_deref(),
            Some("rgb(0, 190, 124)")
        );
        for key in [ColorKey::Copy, ColorKey::Shift] {
            let send = |state, pending: [Option<NamedKey>; 2]| {
                pick_on_key(
                    &picker,
                    key,
                    state,
                    ModifiersState::empty(),
                    pending.into_iter(),
                )
            };
            for stop in [NamedKey::Escape, NamedKey::Enter] {
                for pending in [[Some(stop), None], [None, Some(stop)]] {
                    // 先按取消或确认，再快速按下并松开取色键。
                    assert!(send(ElementState::Pressed, pending).is_none());
                    assert!(send(ElementState::Released, pending).is_none());
                    // 先按取色，再按 Esc / Enter，不能晚交付。
                    assert!(send(ElementState::Pressed, idle).is_none());
                    assert!(send(ElementState::Released, pending).is_none());
                    assert!(send(ElementState::Released, idle).is_none());
                }
            }
            assert!(send(ElementState::Pressed, idle).is_none());
            assert_eq!(
                send(ElementState::Released, idle).is_some(),
                key == ColorKey::Copy
            );
        }
    }
}
