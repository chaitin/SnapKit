//! X11 直接取目标矩形；Wayland 的预览和录像共用一次 ScreenCast 授权。
//! 区域外能放下控制条时使用独立窗口；否则使用桌面状态项。
use super::strip::{
    Action,
    paint::{indicator, warning},
};
use super::*;
use ksni::blocking::TrayMethods;
use x11rb::{
    connection::Connection,
    protocol::{
        randr::{ConnectionExt as _, NotifyMask},
        xfixes::ConnectionExt as _,
        xproto::{ConnectionExt, ImageFormat},
    },
    rust_connection::RustConnection,
};
mod bar;
mod monitor;
pub(crate) use monitor::Monitor;
mod portal;
pub(crate) use portal::Portal;

pub(crate) fn available() -> bool {
    std::env::var_os("DISPLAY").is_some()
        || (std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some()
            && std::env::var_os("WAYLAND_DISPLAY").is_some())
}
struct Indicator {
    control: RecordingControl,
    direct: bool,
    area: Option<(Region, Size)>,
    text: String,
    asking: bool,
    phase: Phase,
    zh: bool,
}
impl ksni::Tray for Indicator {
    fn id(&self) -> String {
        "snapkit-recording".into()
    }
    fn title(&self) -> String {
        self.text.clone()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        if let Some((region, size)) = self.area {
            return vec![area_icon(region, size, 32, self.phase)];
        }
        let dot = (indicator(self.phase) | 0xff000000).to_be_bytes();
        let mut data = Vec::with_capacity(24 * 24 * 4);
        for y in 0..24 {
            for x in 0..24 {
                let radius = (x * 2 - 23) * (x * 2 - 23) + (y * 2 - 23) * (y * 2 - 23);
                data.extend_from_slice(if radius <= 324 {
                    &dot
                } else if radius <= 441 {
                    &[255, 255, 255, 255]
                } else {
                    &[0, 0, 0, 0]
                });
            }
        }
        vec![ksni::Icon {
            width: 24,
            height: 24,
            data,
        }]
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        if self.direct {
            // X11 根窗口录制不能排除桌面绘制的弹出层。
            return ksni::ToolTip::default();
        }
        ksni::ToolTip {
            title: self.text.clone(),
            icon_pixmap: self
                .area
                .map(|(r, size)| vec![area_icon(r, size, 128, self.phase)])
                .unwrap_or_default(),
            description: match self.phase {
                Phase::Live => {
                    if self.zh {
                        "单击结束并保存"
                    } else {
                        "Click to stop and save"
                    }
                }
                Phase::Preparing => Action::Cancel.title(self.zh),
                Phase::Saving => "",
            }
            .into(),
            ..Default::default()
        }
    }
    fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
        self.control.cancel();
        false
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        if self.phase == Phase::Live {
            self.control.stop();
        } else if self.phase == Phase::Preparing {
            self.control.cancel();
        }
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        if self.direct {
            return Vec::new();
        }
        use ksni::menu::StandardItem;
        // ksni 保留同布局菜单项的 ID，不能用“确认放弃”原位替换“保存”的回调。
        let items = Action::ALL.map(|action| {
            let visible = action.visible(self.phase, self.asking);
            StandardItem {
                label: action.title(self.zh).to_owned(),
                visible,
                enabled: visible,
                activate: Box::new(move |s: &mut Self| {
                    action.apply(s.phase, &mut s.asking, &s.control)
                }),
                ..Default::default()
            }
            .into()
        });
        let mut menu = vec![
            StandardItem {
                label: if self.asking {
                    format!("{} · {}", self.text, warning(self.zh))
                } else {
                    self.text.clone()
                },
                enabled: false,
                ..Default::default()
            }
            .into(),
        ];
        menu.extend(items);
        menu
    }
}
// Portal 不提供安全的绝对坐标浮层。只画授权来源内的相对边界，不向状态区发送屏幕像素。
fn area_icon(r: Region, (w, h): Size, side: u32, phase: Phase) -> ksni::Icon {
    let fill = (0xff000000 | indicator(phase)).to_be_bytes();
    let scale = (side - 4) as f64 / w.max(h) as f64;
    let x0 = (side - (w as f64 * scale).round() as u32) / 2;
    let y0 = (side - (h as f64 * scale).round() as u32) / 2;
    let project = |v: u32| (v as f64 * scale).round() as u32;
    let (x, y) = (x0 + project(r.x), y0 + project(r.y));
    let (right, bottom) = (x0 + project(r.x + r.width), y0 + project(r.y + r.height));
    let mut data = Vec::with_capacity((side * side * 4) as usize);
    for j in 0..side {
        for i in 0..side {
            let inside = (x..=right).contains(&i) && (y..=bottom).contains(&j);
            let frame = (x0..=x0 + project(w)).contains(&i) && (y0..=y0 + project(h)).contains(&j);
            data.extend_from_slice(
                if inside && (i == x || j == y || i == right || j == bottom) {
                    &[255, 255, 255, 255]
                } else if inside {
                    &fill
                } else if frame {
                    &[255, 50, 55, 62]
                } else {
                    &[0, 0, 0, 0]
                },
            );
        }
    }
    ksni::Icon {
        width: side as i32,
        height: side as i32,
        data,
    }
}

// X11 没有足够的选区外空间时，另设独立放弃项；不弹出会入片的菜单。
struct DiscardItem {
    control: RecordingControl,
    zh: bool,
    armed: Option<Instant>,
}
impl ksni::Tray for DiscardItem {
    fn id(&self) -> String {
        "snapkit-discard".into()
    }
    fn title(&self) -> String {
        match (self.armed.is_some(), self.zh) {
            (false, true) => "放弃录制…",
            (false, false) => "Discard recording…",
            (true, true) => "再次单击确认放弃",
            (true, false) => "Click again to discard",
        }
        .into()
    }
    fn icon_name(&self) -> String {
        if self.armed.is_some() {
            "dialog-warning"
        } else {
            "edit-delete"
        }
        .into()
    }
    fn activate(&mut self, _: i32, _: i32) {
        if !self.control.started() {
            return;
        }
        match self.armed.map(|t| t.elapsed().as_millis()) {
            Some(0..=499) => {} // 忽略误双击，留出可见确认时间。
            Some(500..=5000) => {
                self.control.cancel();
            }
            _ => self.armed = Some(Instant::now()),
        }
    }
}
struct X11 {
    // 独立的 RandR 事件队列，避免控制窗口消费掉布局失效消息。
    layout: RustConnection,
    connection: RustConnection,
    root: u32,
    display: Display,
    cursor: bool,
    last_check: Instant,
}
impl X11 {
    fn new(display: Display, cursor: bool) -> Result<Self> {
        let (connection, index) = x11rb::connect(None).map_err(|_| Error::Unavailable)?;
        let screen = &connection.setup().roots[index];
        let root = screen.root;
        let (layout, _) = x11rb::connect(None).map_err(|_| Error::Unavailable)?;
        layout
            .randr_query_version(1, 3)
            .map_err(|_| Error::Unavailable)?
            .reply()
            .map_err(|_| Error::Unavailable)?;
        layout
            .randr_select_input(
                root,
                NotifyMask::SCREEN_CHANGE | NotifyMask::CRTC_CHANGE | NotifyMask::OUTPUT_CHANGE,
            )
            .map_err(|_| Error::Unavailable)?
            .check()
            .map_err(|_| Error::Unavailable)?;
        let visual = screen
            .allowed_depths
            .iter()
            .flat_map(|d| &d.visuals)
            .find(|v| v.visual_id == screen.root_visual)
            .ok_or(Error::Unavailable)?;
        if !matches!(screen.root_depth, 24 | 32)
            || visual.red_mask != 0xff0000
            || visual.blue_mask != 255
        {
            return Err(Error::Unavailable);
        }
        if cursor {
            connection
                .xfixes_query_version(5, 0)
                .map_err(|_| Error::Unavailable)?
                .reply()
                .map_err(|_| Error::Unavailable)?;
        }
        Ok(Self {
            layout,
            connection,
            root,
            display,
            cursor,
            last_check: Instant::now(),
        })
    }
    fn validate(&self) -> Result<()> {
        // 同步一次以收齐已排队的事件。即使布局变化后又恢复也不能交付旧会话。
        self.layout
            .get_input_focus()
            .map_err(|_| Error::Capture)?
            .reply()
            .map_err(|_| Error::Capture)?;
        self.check_layout_events()?;
        let d = &self.display;
        if xcap::Monitor::all()
            .map_err(|_| Error::Capture)?
            .iter()
            .any(|m| {
                m.name().ok().as_ref() == Some(&d.key)
                    && m.x().ok() == Some(d.origin.0)
                    && m.y().ok() == Some(d.origin.1)
                    && m.width().ok() == Some(d.size.0)
                    && m.height().ok() == Some(d.size.1)
            })
        {
            Ok(())
        } else {
            Err(Error::Capture)
        }
    }
    fn check_layout_events(&self) -> Result<()> {
        use x11rb::protocol::Event;
        while let Some(ev) = self.layout.poll_for_event().map_err(|_| Error::Capture)? {
            if matches!(
                ev,
                Event::RandrNotify(_) | Event::RandrScreenChangeNotify(_) | Event::Error(_)
            ) {
                return Err(Error::Capture);
            }
        }
        Ok(())
    }
    fn frame(&mut self, r: Region) -> Result<RgbaImage> {
        self.check_layout_events()?;
        if self.last_check.elapsed() > Duration::from_millis(250) {
            self.validate()?;
            self.last_check = Instant::now();
        }
        let (x, y) = (
            self.display.origin.0 + r.x as i32,
            self.display.origin.1 + r.y as i32,
        );
        let reply = self
            .connection
            .get_image(
                ImageFormat::Z_PIXMAP,
                self.root,
                x.try_into().map_err(|_| Error::Capture)?,
                y.try_into().map_err(|_| Error::Capture)?,
                r.width as u16,
                r.height as u16,
                u32::MAX,
            )
            .map_err(|_| Error::Capture)?
            .reply()
            .map_err(|_| Error::Capture)?;
        let mut frame = RgbaImage::from_raw(r.width, r.height, reply.data).ok_or(Error::Capture)?;
        for p in frame.pixels_mut() {
            p.0.swap(0, 2);
            p[3] = 255;
        }
        if self.cursor {
            let cursor = self
                .connection
                .xfixes_get_cursor_image()
                .map_err(|_| Error::Capture)?
                .reply()
                .map_err(|_| Error::Capture)?;
            let width = usize::from(cursor.width).max(1);
            for (i, px) in cursor.cursor_image.into_iter().enumerate() {
                let cx = i32::from(cursor.x) - x - i32::from(cursor.xhot) + (i % width) as i32;
                let cy = i32::from(cursor.y) - y - i32::from(cursor.yhot) + (i / width) as i32;
                if let Some(dst) = frame.get_pixel_mut_checked(cx as u32, cy as u32) {
                    let [a, r, g, b] = px.to_be_bytes();
                    for (c, v) in [r, g, b].into_iter().enumerate() {
                        dst[c] = v
                            .saturating_add(((255 - u16::from(a)) * u16::from(dst[c]) / 255) as u8);
                    }
                }
            }
        }
        self.check_layout_events()?;
        Ok(frame)
    }
}
pub(super) struct Source {
    discard: Option<ksni::blocking::Handle<DiscardItem>>,
    edges: Vec<u32>,
    tray: Option<ksni::blocking::Handle<Indicator>>,
    bar: Option<bar::Bar>,
    x: Option<X11>,
    portal: Portal,
    region: Region,
    previous: Option<RecordingStatus>,
    next: Instant,
}
impl Source {
    pub fn new(
        request: &Request,
        display: Option<Display>,
        region: Region,
        cursor: bool,
    ) -> Result<Self> {
        let x = display.map(|d| X11::new(d, cursor)).transpose()?;
        let edges = match &x {
            Some(x) => bar::border(x, region)?,
            None => vec![],
        };
        let bar = x
            .as_ref()
            .map(|x| bar::Bar::new(x, region, request.options.locale == Locale::ZhCn))
            .transpose()?
            .flatten();
        let tray = if bar.is_none() {
            let area = if x.is_none() {
                let size = request.portal.size()?;
                ((region.width, region.height) != size).then_some((region, size))
            } else {
                None
            };
            Some(
                Indicator {
                    area,
                    control: request.control.clone(),
                    direct: x.is_some(),
                    text: "SnapKit".into(),
                    asking: false,
                    phase: Phase::Preparing,
                    zh: request.options.locale == Locale::ZhCn,
                }
                .spawn()
                .map_err(|_| Error::Unavailable)?,
            )
        } else {
            None
        };
        let mut source = Self {
            discard: None,
            edges,
            bar,
            tray,
            x,
            portal: request.portal.clone(),
            region,
            previous: None,
            next: Instant::now(),
        };
        if source.x.is_some() && source.tray.is_some() {
            source.discard = Some(
                DiscardItem {
                    control: request.control.clone(),
                    zh: request.options.locale == Locale::ZhCn,
                    armed: None,
                }
                .spawn()
                .map_err(|_| Error::Unavailable)?,
            );
        }
        Ok(source)
    }
    pub fn start(&mut self) -> Result<()> {
        if let Some(x) = &self.x {
            x.validate()?;
        } else {
            self.portal.start()?;
        }
        Ok(())
    }
    pub fn update(&mut self, control: &RecordingControl, status: RecordingStatus) -> Result<()> {
        let phase = status.phase;
        if phase == Phase::Saving
            && let Some(x) = &self.x
        {
            x.validate()?;
        }
        if let Some(x) = &self.x
            && self.previous != Some(status)
        {
            bar::raise(x, &self.edges)?;
            if self.bar.is_some() {
                self.previous = Some(status);
            }
        }
        if let (Some(bar), Some(x)) = (&mut self.bar, &self.x) {
            return bar.update(x, self.region, control, status);
        }
        if self.previous != Some(status) {
            self.previous = Some(status);
            if let Some(discard) = &self.discard {
                discard
                    .update(|s| {
                        if s.armed
                            .is_some_and(|t| t.elapsed() > Duration::from_secs(5))
                        {
                            s.armed = None;
                        }
                    })
                    .ok_or(Error::Unavailable)?;
            }
            self.tray
                .as_ref()
                .ok_or(Error::Unavailable)?
                .update(|s| {
                    s.text = status.label(s.zh);
                    if let Some((r, _)) = s.area {
                        s.text += &format!(" · {}×{} @ {},{}", r.width, r.height, r.x, r.y);
                    }
                    s.phase = phase;
                    if phase != Phase::Live {
                        s.asking = false;
                    }
                })
                .ok_or(Error::Unavailable)?;
        }
        Ok(())
    }
    pub fn next(&mut self) -> Result<Option<RgbaImage>> {
        if let Some(remaining) = self.next.checked_duration_since(Instant::now()) {
            thread::sleep(remaining);
        }
        self.next = Instant::now() + Duration::from_nanos(33_333_334);
        match &mut self.x {
            Some(x) => x.frame(self.region).map(Some),
            None => self.portal.next(self.region),
        }
    }
    pub fn stop(&mut self) {
        if let Some(discard) = self.discard.take() {
            discard.shutdown().wait();
        }
        self.portal.stop();
    }
}
impl Drop for Source {
    fn drop(&mut self) {
        self.stop();
        if let Some(tray) = self.tray.take() {
            tray.shutdown().wait();
        }
    }
}

#[test]
fn wayland_menu_keeps_the_original_discard_position_safe() {
    use ksni::{MenuItem, Tray};
    let control = RecordingControl::default();
    control.state().start = Some(Instant::now());
    let mut item = Indicator {
        control: control.clone(),
        direct: false,
        area: None,
        text: "● 00:15".to_owned(),
        asking: false,
        phase: Phase::Live,
        zh: true,
    };
    let entry = |s: &Indicator, title: &str| {
        s.menu()
            .into_iter()
            .enumerate()
            .find_map(|(id, item)| match item {
                MenuItem::Standard(e) if e.visible && e.enabled && e.label == title => {
                    Some((id, e))
                }
                _ => None,
            })
            .unwrap()
    };
    let click = |s: &mut Indicator, title: &str| {
        let (_, entry) = entry(s, title);
        (entry.activate)(s);
    };
    let save_id = entry(&item, "结束并保存").0;
    let ask_id = entry(&item, "放弃…").0;
    click(&mut item, "放弃…");
    // 模拟 ksni 以缓存的旧 ID 查找最新菜单回调，不只是调用旧闭包。
    for id in [save_id, ask_id] {
        let MenuItem::Standard(old) = item.menu().remove(id) else {
            panic!()
        };
        (old.activate)(&mut item);
        assert!(
            item.asking && control.state().end.is_none(),
            "旧菜单事件改变了录屏状态"
        );
    }
    click(&mut item, "继续录制");
    assert!(control.state().end.is_none());
    click(&mut item, "放弃…");
    click(&mut item, "确认放弃");
    assert!(matches!(control.state().end, Some((_, None))));
}

#[test]
fn x11_direct_indicator_stops_without_opening_a_menu() {
    use ksni::Tray;
    let control = RecordingControl::default();
    control.state().start = Some(Instant::now());
    let mut item = Indicator {
        control: control.clone(),
        area: None,
        direct: true,
        text: String::new(),
        asking: false,
        phase: Phase::Live,
        zh: true,
    };
    assert!(item.menu().is_empty());
    let mut discard = DiscardItem {
        control: control.clone(),
        zh: true,
        armed: None,
    };
    discard.activate(0, 0);
    discard.activate(0, 0);
    assert!(control.state().end.is_none());
    item.activate(0, 0);
    assert!(matches!(
        control.state().end,
        Some((_, Some(StopReason::Stopped)))
    ));
    let next = RecordingControl::default();
    next.state().start = Some(Instant::now());
    discard.control = next.clone();
    discard.armed = Some(Instant::now() - Duration::from_secs(1));
    discard.activate(0, 0);
    assert!(matches!(next.state().end, Some((_, None))));
}
