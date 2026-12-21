//! 只接受 Portal 返回的一个显示器节点，使用该会话专用的 PipeWire FD。
use super::*;
use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use pipewire::{
    context::ContextRc,
    main_loop::MainLoopRc,
    properties,
    spa::{
        param::{
            ParamType,
            format::{FormatProperties, MediaSubtype, MediaType},
            video::{VideoFormat, VideoInfoRaw},
        },
        pod::{self, Pod, serialize::PodSerializer},
        utils::{Direction, SpaTypes},
    },
    stream::{StreamFlags, StreamRc, StreamState},
};
use std::{
    io::Cursor,
    os::fd::OwnedFd,
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Default)]
pub(crate) struct Portal(Arc<Mutex<Option<Feed>>>);
struct Feed {
    rx: mpsc::Receiver<RgbaImage>,
    begin: Option<mpsc::Sender<()>>,
    allow_frame: Arc<AtomicBool>,
    size: Size,
    done: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Drop for Feed {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
        self.begin.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
impl Portal {
    pub(super) fn size(&self) -> Result<Size> {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .map(|feed| feed.size)
            .ok_or(Error::Capture)
    }
    pub(crate) fn preview(
        &self,
        cursor: bool,
        cancel: async_channel::Receiver<()>,
    ) -> Result<RgbaImage> {
        use crate::platform::portal::{portal_error, until_cancelled};
        // 更换鼠标模式时关闭之前的共享；不在 winit 事件线程等待 D-Bus。
        self.stop();
        let bus = pollster::block_on(until_cancelled(&cancel, async {
            ashpd::zbus::Connection::session()
                .await
                .map_err(|_| Error::Unavailable)
        }))?;
        let setup = pollster::block_on(until_cancelled(&cancel, async {
            let proxy = Screencast::with_connection(bus.clone())
                .await
                .map_err(portal_error)?;
            let session = proxy
                .create_session(Default::default())
                .await
                .map_err(portal_error)?;
            let mode = if cursor {
                CursorMode::EMBEDDED
            } else {
                CursorMode::HIDDEN
            };
            if !proxy
                .available_cursor_modes()
                .await
                .map_err(portal_error)?
                .contains(mode)
            {
                return Err(Error::Unavailable);
            }
            let opts = SelectSourcesOptions::default()
                .set_cursor_mode(mode)
                .set_sources(SourceType::MONITOR)
                .set_multiple(false);
            proxy
                .select_sources(&session, opts)
                .await
                .map_err(portal_error)?
                .response()
                .map_err(portal_error)?;
            let sources = proxy
                .start(&session, None, Default::default())
                .await
                .map_err(portal_error)?
                .response()
                .map_err(portal_error)?;
            let [source] = sources.streams() else {
                return Err(Error::Capture);
            };
            if source
                .source_type()
                .is_some_and(|t| t != SourceType::MONITOR)
            {
                return Err(Error::Capture);
            }
            let fd = proxy
                .open_pipe_wire_remote(&session, Default::default())
                .await
                .map_err(portal_error)?;
            Ok((proxy, session, fd, source.pipe_wire_node_id()))
        }));
        let (proxy, session, fd, node) = match setup {
            Ok(source) => source,
            Err(e) => {
                let _ = pollster::block_on(bus.close());
                return Err(e);
            }
        };
        let (tx, rx) = mpsc::sync_channel(1);
        let (begin, confirmed) = mpsc::channel();
        let done = Arc::new(AtomicBool::new(false));
        // 预览流只活到首帧。录制必须在确认和倒计时结束后，新建独立的流和缓冲队列。
        let allow_frame = Arc::new(AtomicBool::new(true));
        let demand = allow_frame.clone();
        let quit = done.clone();
        let worker = thread::spawn(move || {
            let preview = stream(fd, node, tx.clone(), &quit, demand.clone(), true);
            if preview.is_ok() && confirmed.recv().is_ok() && !quit.load(Ordering::Acquire) {
                let recording_fd = pollster::block_on(futures_lite::future::or(
                    async {
                        proxy
                            .open_pipe_wire_remote(&session, Default::default())
                            .await
                            .ok()
                    },
                    async {
                        async_io::Timer::after(Duration::from_secs(3)).await;
                        None
                    },
                ));
                if let Some(fd) = recording_fd
                    && !quit.load(Ordering::Acquire)
                {
                    demand.store(true, Ordering::Release);
                    let _ = stream(fd, node, tx.clone(), &quit, demand, false);
                }
            }
            drop(tx);
            pollster::block_on(async {
                let _ = futures_lite::future::or(
                    async {
                        let _ = session.close().await;
                    },
                    async {
                        async_io::Timer::after(Duration::from_millis(500)).await;
                    },
                )
                .await;
                let _ = bus.close().await;
            });
        });
        let mut feed = Feed {
            rx,
            begin: Some(begin),
            allow_frame,
            done,
            size: (0, 0),
            worker: Some(worker),
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if cancel.is_closed() {
                return Err(Error::Cancelled);
            }
            match feed.rx.recv_timeout(Duration::from_millis(40)) {
                Ok(img) => {
                    feed.size = img.dimensions();
                    *self.0.lock().unwrap() = Some(feed);
                    return Ok(img);
                }
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
                _ => return Err(Error::Capture),
            }
        }
    }
    pub(super) fn start(&self) -> Result<()> {
        let mut guard = self.0.lock().unwrap();
        let feed = guard.as_mut().ok_or(Error::Capture)?;
        feed.begin
            .take()
            .ok_or(Error::Capture)?
            .send(())
            .map_err(|_| Error::Capture)
    }
    pub(super) fn next(&self, r: Region) -> Result<Option<RgbaImage>> {
        let guard = self.0.lock().unwrap();
        let feed = guard.as_ref().ok_or(Error::Capture)?;
        match feed.rx.recv_timeout(Duration::from_millis(20)) {
            Ok(frame) if frame.dimensions() == feed.size => {
                feed.allow_frame.store(true, Ordering::Release);
                Ok(Some(r.crop(frame)))
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            _ => Err(Error::Capture),
        }
    }
    pub(super) fn stop(&self) {
        self.0.lock().unwrap().take();
    }
}
fn stream(
    fd: OwnedFd,
    node: u32,
    tx: mpsc::SyncSender<RgbaImage>,
    done: &AtomicBool,
    demand: Arc<AtomicBool>,
    preview: bool,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    pipewire::init();
    let main = MainLoopRc::new(None)?;
    let ctx = ContextRc::new(&main, None)?;
    let core = ctx.connect_fd_rc(fd, None)?;
    let stream = StreamRc::new(
        core,
        "SnapKit",
        properties::properties! {"media.type"=>"Video","media.category"=>"Capture","media.role"=>"Screen"},
    )?;
    let delivered = demand.clone();
    let listener = stream
        .add_local_listener_with_user_data(VideoInfoRaw::default())
        .param_changed(|_, info, id, param| {
            if id == ParamType::Format.as_raw()
                && let Some(p) = param
            {
                let _ = info.parse(p);
            }
        })
        .process(move |stream, info| {
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            if !demand.load(Ordering::Acquire) {
                return;
            }
            let Some(data) = buffer.datas_mut().first_mut() else {
                return;
            };
            let size = info.size();
            let (w, h) = (size.width, size.height);
            if crate::platform::check_size((w, h)).is_err() {
                return;
            }
            let chunk = data.chunk();
            let pitch = chunk.stride();
            let offset = chunk.offset() as usize;
            if pitch < (w * 4) as i32 || chunk.size() == 0 {
                return;
            }
            let len = chunk.size() as usize;
            let Some(raw) = data
                .data()
                .and_then(|p| p.get(offset..offset.saturating_add(len)))
            else {
                return;
            };
            let pitch = pitch as usize;
            if raw.len() < pitch * (h as usize - 1) + w as usize * 4 {
                return;
            }
            let mut img = RgbaImage::new(w, h);
            for (dst, src) in img.chunks_exact_mut(w as usize * 4).zip(raw.chunks(pitch)) {
                dst.copy_from_slice(&src[..dst.len()]);
            }
            let bgr = matches!(info.format(), VideoFormat::BGRx | VideoFormat::BGRA);
            for px in img.pixels_mut() {
                if bgr {
                    px.0.swap(0, 2);
                }
                px[3] = 255;
            }
            demand.store(false, Ordering::Release);
            let _ = tx.try_send(img);
        })
        .register()?;
    let format = pod::object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        pod::property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
            VideoFormat::RGBx,
            VideoFormat::RGBA,
        ),
    );
    let bytes = PodSerializer::serialize(Cursor::new(Vec::new()), &pod::Value::Object(format))?
        .0
        .into_inner();
    let mut params = [Pod::from_bytes(&bytes).ok_or(Error::Capture)?];
    stream.connect(
        Direction::Input,
        Some(node),
        StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
        &mut params,
    )?;
    while !done.load(Ordering::Acquire) {
        main.loop_()
            .iterate(pipewire::loop_::Timeout::Finite(Duration::from_millis(25)));
        if preview && !delivered.load(Ordering::Acquire) {
            break;
        }
        if matches!(
            stream.state(),
            StreamState::Error(_) | StreamState::Unconnected
        ) {
            return Err(Error::Capture.into());
        }
    }
    drop(listener);
    stream.disconnect()?;
    Ok(())
}
