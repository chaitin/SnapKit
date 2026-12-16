#[cfg(unix)]
#[path = "unix.rs"]
mod transport;
#[cfg(windows)]
#[path = "windows.rs"]
mod transport;

use crate::{
    Error, Result, Target, Trace,
    output::{self, Confirmed},
    platform::{MAX_BYTES, check_size},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    io::{self, Read, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use transport::{Listener, Stream};

const VERSION: u8 = 1;
const MAX_CONTROL: usize = 16 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);

impl From<io::Error> for Error {
    fn from(_: io::Error) -> Self {
        Self::Connection
    }
}

use crate::Stamp;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    v: u8,
    id: u64,
    op: String,
    target: Option<Target>,
    timings: bool,
}

#[derive(Serialize, Deserialize)]
struct Reply {
    v: u8,
    id: u64,
    pid: u32,
    status: String,
    bytes: usize,
    width: u32,
    height: u32,
    timings: Vec<Stamp>,
}
impl Reply {
    fn status(id: u64, status: &str) -> Self {
        Self {
            v: VERSION,
            id,
            pid: std::process::id(),
            status: status.to_owned(),
            bytes: 0,
            width: 0,
            height: 0,
            timings: vec![],
        }
    }
    fn result(&self, id: u64, target: Option<Target>) -> Result<()> {
        if self.v != VERSION {
            return Err(Error::Incompatible);
        }
        if self.id != id || self.bytes > MAX_BYTES {
            return Err(Error::Connection);
        }
        if self.status != "OK" {
            if self.bytes != 0 {
                return Err(Error::Connection);
            }
            return Err([
                Error::Cancelled,
                Error::Argument,
                Error::Busy,
                Error::Permission,
                Error::Unavailable,
                Error::Capture,
                Error::Output,
                Error::Incompatible,
            ]
            .into_iter()
            .find(|e| e.name() == self.status)
            .unwrap_or(Error::Connection));
        }
        if matches!(target, Some(Target::Stdout | Target::File)) {
            if self.bytes < 45 || check_size((self.width, self.height)).is_err() {
                return Err(Error::Connection);
            }
        } else if self.bytes != 0 {
            return Err(Error::Connection);
        }
        Ok(())
    }
}

fn send(out: &mut impl Write, message: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(message).map_err(|_| Error::Connection)?;
    if bytes.len() > MAX_CONTROL {
        return Err(Error::Connection);
    }
    out.write_all(&(bytes.len() as u32).to_be_bytes())?;
    out.write_all(&bytes)?;
    Ok(())
}
fn receive<T: DeserializeOwned>(input: &mut impl Read) -> Result<T> {
    let mut size = [0u8; 4];
    input.read_exact(&mut size)?;
    let n = u32::from_be_bytes(size) as usize;
    if n == 0 || n > MAX_CONTROL {
        return Err(Error::Connection);
    }
    let mut bytes = vec![0; n];
    input.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(|_| Error::Connection)
}

fn valid_chunks(mut data: &[u8]) -> bool {
    let mut header = false;
    let mut pixels = false;
    while data.len() >= 12 {
        let n = u32::from_be_bytes(data[..4].try_into().unwrap()) as usize;
        if n > data.len() - 12
            || crc32fast::hash(&data[4..8 + n]).to_be_bytes() != data[8 + n..12 + n]
        {
            return false;
        }
        match &data[4..8] {
            b"IHDR" if !header && n == 13 => header = true,
            b"IHDR" => return false,
            _ if !header => return false,
            b"IDAT" => pixels |= n > 0,
            b"IEND" => return pixels && n == 0 && data.len() == 12,
            _ => {}
        }
        data = &data[n + 12..];
    }
    false
}

fn read_image(input: &mut impl Read, reply: &Reply, mut out: impl Write) -> Result<()> {
    if !(45..=MAX_BYTES).contains(&reply.bytes) {
        return Err(Error::Connection);
    }
    let mut data = vec![0; reply.bytes];
    input.read_exact(&mut data)?;
    if !data.starts_with(b"\x89PNG\r\n\x1a\n")
        || data[16..20] != reply.width.to_be_bytes()
        || data[20..24] != reply.height.to_be_bytes()
        || !valid_chunks(&data[8..])
    {
        return Err(Error::Connection);
    }
    out.write_all(&data)
        .and_then(|_| out.flush())
        .map_err(|_| Error::Output)
}

fn save(input: &mut impl Read, reply: &Reply, path: &std::path::Path) -> Result<()> {
    output::save(path, |file| read_image(input, reply, file))
}

pub fn invoke(target: Option<Target>, timings: bool, path: Option<&std::path::Path>) -> Result<()> {
    let start = Instant::now();
    let id = std::process::id() as u64;
    if timings {
        eprintln!("pid={id} stage=request us=0");
    }
    let mut stream = transport::connect()?;
    transport::configure(&stream, Some(TIMEOUT))?;
    let base = start.elapsed().as_micros() as u64;
    if timings {
        eprintln!("pid={id} stage=connected us={base}");
    }
    let op = if target.is_some() {
        "capture"
    } else {
        "warmup"
    };
    send(
        &mut stream,
        &Request {
            v: VERSION,
            id,
            op: op.into(),
            target,
            timings,
        },
    )?;
    let mut reply: Reply = receive(&mut stream)?;
    if reply.status == "ACCEPTED" && reply.id == id && reply.v == VERSION && target.is_some() {
        // 用户编辑和系统选择器不计入输出超时。连接断开后绝不重放请求。
        transport::configure(&stream, None)?;
        reply = receive(&mut stream)?;
        transport::configure(&stream, Some(TIMEOUT))?;
    }
    if timings {
        eprintln!("pid={id} agent={}", reply.pid);
        for t in &reply.timings {
            let screen = t.screen.map(|n| format!(" screen={n}")).unwrap_or_default();
            eprintln!("pid={id} stage={}{screen} us={}", t.stage, base + t.us);
        }
    }
    reply.result(id, target)?;
    if target == Some(Target::Stdout) {
        read_image(&mut stream, &reply, io::stdout().lock())?;
    } else if let Some(path) = path {
        save(&mut stream, &reply, path)?;
    }
    if timings {
        eprintln!(
            "pid={id} stage=delivered us={}",
            start.elapsed().as_micros()
        );
    }
    Ok(())
}

#[derive(Default)]
struct Gate {
    busy: AtomicBool,
    serial: AtomicU64,
}
struct Permit(Arc<Gate>);
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.busy.store(false, Ordering::Release);
    }
}

pub struct Job {
    stream: Stream,
    id: u64,
    pub serial: u64,
    desktop: u64,
    pub target: Target,
    pub trace: Trace,
    _permit: Permit,
}

impl Job {
    pub fn authorized(&self) -> bool {
        crate::platform::privacy::allows(self.desktop)
    }
    pub fn alive(&self) -> bool {
        transport::alive(&self.stream)
    }
    pub fn complete(
        mut self,
        result: Result<Confirmed>,
        clipboard: &mut Option<arboard::Clipboard>,
    ) {
        if !self.alive() {
            return;
        }
        let result = if self.authorized() {
            result
        } else {
            Err(Error::Cancelled)
        };
        let pending = match result {
            Ok(frame) if self.target == Target::Clipboard => {
                output::copy(frame, clipboard, &self.trace).map(|_| None)
            }
            other => other.map(Some),
        };
        thread::spawn(move || {
            let image = pending.and_then(|image| {
                image
                    .map(|c| {
                        let image = c.region.crop(c.frame);
                        self.trace.mark("crop_done");
                        let bytes = output::png(&image)?;
                        Ok((image.dimensions(), bytes))
                    })
                    .transpose()
            });
            let mut reply = Reply::status(self.id, "OK");
            let mut bytes = vec![];
            match image {
                Ok(Some(((w, h), png))) => {
                    reply.width = w;
                    reply.height = h;
                    reply.bytes = png.len();
                    bytes = png;
                }
                Ok(None) => {}
                Err(e) => reply.status = e.name().to_owned(),
            }
            self.trace.mark("reply_ready");
            reply.timings = self.trace.events.lock().unwrap().clone();
            if send(&mut self.stream, &reply).is_ok() && !bytes.is_empty() {
                let _ = self.stream.write_all(&bytes);
            }
            drop(self);
        });
    }
}

fn admit(mut stream: Stream, gate: Arc<Gate>) -> Result<Option<Job>> {
    transport::configure(&stream, Some(Duration::from_secs(2)))?;
    let req: Request = receive(&mut stream)?;
    let status = if req.v != VERSION {
        Error::Incompatible.name()
    } else if req.op == "warmup" && req.target.is_none() {
        "OK"
    } else if req.op != "capture" || req.target.is_none() {
        Error::Argument.name()
    } else if gate
        .busy
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        Error::Busy.name()
    } else {
        let serial = gate.serial.fetch_add(1, Ordering::Relaxed) + 1;
        let desktop = crate::platform::privacy::stamp();
        let permit = Permit(gate);
        send(&mut stream, &Reply::status(req.id, "ACCEPTED"))?;
        return Ok(Some(Job {
            stream,
            id: req.id,
            serial,
            desktop,
            target: req.target.ok_or(Error::Argument)?,
            trace: Trace::new(req.timings),
            _permit: permit,
        }));
    };
    send(&mut stream, &Reply::status(req.id, status))?;
    Ok(None)
}

pub fn listen(dispatch: impl Fn(Job) + Send + Sync + 'static) -> Result<()> {
    let mut listener = Listener::bind()?;
    let gate = Arc::new(Gate::default());
    let dispatch = Arc::new(dispatch);
    thread::spawn(move || {
        loop {
            let stream = match listener.accept() {
                Ok(Some(s)) => s,
                Ok(None) => continue,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            if Arc::strong_count(&dispatch) > 12 {
                continue;
            }
            let (gate, dispatch) = (gate.clone(), dispatch.clone());
            thread::spawn(move || {
                if let Ok(Some(job)) = admit(stream, gate) {
                    dispatch(job)
                }
            });
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_save_rejects_corrupt_data_and_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("截图 01.png");
        let mut png = output::png(&image::RgbaImage::new(4, 4)).unwrap();
        let mut r = Reply::status(1, "OK");
        r.width = 4;
        r.height = 4;
        r.bytes = png.len();
        png[32] ^= 1;
        assert_eq!(save(&mut &png[..], &r, &path), Err(Error::Connection));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        png[32] ^= 1;
        save(&mut &png[..], &r, &path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), png);
        std::fs::write(&path, b"existing").unwrap();
        assert_eq!(save(&mut &png[..], &r, &path), Err(Error::Output));
        assert_eq!(std::fs::read(&path).unwrap(), b"existing");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn reject_wrong_version_id_size_and_truncated_frames() {
        let mut r = Reply::status(12, "OK");
        assert_eq!(r.result(13, None), Err(Error::Connection));
        r.v = VERSION + 1;
        assert_eq!(r.result(12, None), Err(Error::Incompatible));
        r.v = VERSION;
        r.bytes = MAX_BYTES + 1;
        assert_eq!(r.result(12, Some(Target::Stdout)), Err(Error::Connection));
        assert!(receive::<Reply>(&mut &[0, 0, 0, 10, b'{'][..]).is_err());
        assert!(receive::<Reply>(&mut &[0, 1, 0, 0][..]).is_err());
    }

    #[test]
    fn no_partial_png_and_short_stdout_is_not_success() {
        let png = output::png(&image::RgbaImage::new(1, 1)).unwrap();
        let mut r = Reply::status(1, "OK");
        r.bytes = png.len();
        r.width = 1;
        r.height = 1;
        let mut out = Vec::new();
        assert_eq!(
            read_image(&mut &png[..png.len() - 1], &r, &mut out),
            Err(Error::Connection)
        );
        assert!(out.is_empty());
        assert_eq!(
            read_image(&mut &png[..], &r, &mut [0u8; 4][..]),
            Err(Error::Output)
        );
    }

    #[cfg(unix)]
    fn client(gate: &Arc<Gate>, op: &str, target: Option<Target>) -> (Stream, Option<Job>, Reply) {
        let (mut client, server) = Stream::pair().unwrap();
        transport::configure(&client, Some(Duration::from_secs(2))).unwrap();
        // 两个连接故意用同一 ID 以验证真正决定结果归属的是连接。
        send(
            &mut client,
            &Request {
                v: VERSION,
                id: 17,
                op: op.into(),
                target,
                timings: false,
            },
        )
        .unwrap();
        let job = admit(server, gate.clone()).unwrap();
        let reply = receive(&mut client).unwrap();
        (client, job, reply)
    }

    #[cfg(unix)]
    #[test]
    fn only_original_connection_receives_confirmed_selection() {
        let gate = Arc::new(Gate::default());
        let (mut a, job, ack) = client(&gate, "capture", Some(Target::Stdout));
        assert_eq!(ack.status, "ACCEPTED");
        let (mut b, b_job, busy) = client(&gate, "capture", Some(Target::Clipboard));
        assert!(b_job.is_none());
        assert_eq!(busy.result(17, Some(Target::Clipboard)), Err(Error::Busy));
        let frame = image::RgbaImage::from_pixel(6, 7, image::Rgba([1, 2, 3, 255]));
        let region = crate::editor::Region {
            x: 1,
            y: 2,
            width: 4,
            height: 3,
        };
        job.unwrap()
            .complete(Ok(Confirmed { frame, region }), &mut None);
        let reply: Reply = receive(&mut a).unwrap();
        reply.result(17, Some(Target::Stdout)).unwrap();
        let mut data = vec![];
        read_image(&mut a, &reply, &mut data).unwrap();
        assert_eq!(
            image::load_from_memory(&data)
                .unwrap()
                .into_rgba8()
                .dimensions(),
            (4, 3)
        );
        assert_eq!(b.read(&mut [0]).unwrap(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn disconnect_releases_permit_and_cancel_sends_no_pixels() {
        let gate = Arc::new(Gate::default());
        let (_, job, r) = client(&gate, "warmup", None);
        assert!(job.is_none());
        assert_eq!(r.result(17, None), Ok(()));
        let (a, job, _) = client(&gate, "capture", Some(Target::Stdout));
        let job = job.unwrap();
        let old = job.serial;
        drop(a);
        assert!(!job.alive());
        job.complete(Err(Error::Cancelled), &mut None);
        let (mut b, job, _) = client(&gate, "capture", Some(Target::Clipboard));
        let job = job.unwrap();
        assert_ne!(job.serial, old);
        let mut clipboard = None;
        job.complete(Err(Error::Cancelled), &mut clipboard);
        let r: Reply = receive(&mut b).unwrap();
        assert_eq!(r.result(17, Some(Target::Clipboard)), Err(Error::Cancelled));
        assert_eq!(r.bytes, 0);
        assert!(clipboard.is_none());
    }
}
