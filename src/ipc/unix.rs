use crate::{Error, Result};
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
pub(super) type Stream = UnixStream;

pub(super) fn configure(stream: &Stream, timeout: Option<Duration>) -> io::Result<()> {
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    stream.set_read_timeout(timeout)
}

#[cfg(target_os = "macos")]
#[repr(C)]
struct AuditToken([u32; 8]);

#[cfg(target_os = "macos")]
#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SessionGetInfo(caller: u32, session: *mut u32, attrs: *mut u32) -> i32;
}
#[cfg(target_os = "macos")]
#[link(name = "bsm")]
unsafe extern "C" {
    fn audit_token_to_asid(token: AuditToken) -> i32;
    fn audit_token_to_euid(token: AuditToken) -> u32;
    fn audit_token_to_pid(token: AuditToken) -> i32;
}

#[derive(Clone, Copy)]
struct Identity {
    uid: u32,
    session: u32,
}

#[cfg(target_os = "macos")]
impl Identity {
    fn current() -> Result<Self> {
        let mut session = 0;
        let mut attrs = 0;
        // SAFETY: callerSecuritySession 查询当前登录会话，两处输出均为有效 u32。
        unsafe {
            if SessionGetInfo(u32::MAX, &mut session, &mut attrs) != 0 {
                return Err(Error::Connection);
            }
            Ok(Self {
                uid: libc::geteuid(),
                session,
            })
        }
    }
    fn verify(self, stream: &UnixStream) -> Result<i32> {
        let mut token = AuditToken([0; 8]);
        let mut len = size_of::<AuditToken>() as libc::socklen_t;
        // SAFETY: getsockopt 只写入给定长度的 audit_token_t，不使用对方自报的身份。
        unsafe {
            if libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_LOCAL,
                libc::LOCAL_PEERTOKEN,
                (&raw mut token).cast(),
                &mut len,
            ) != 0
                || len as usize != size_of::<AuditToken>()
            {
                return Err(Error::Connection);
            }
            if audit_token_to_euid(AuditToken(token.0)) != self.uid
                || audit_token_to_asid(AuditToken(token.0)) as u32 != self.session
            {
                return Err(Error::Connection);
            }
            Ok(audit_token_to_pid(token))
        }
    }
}

#[cfg(target_os = "linux")]
impl Identity {
    fn current() -> Result<Self> {
        // SAFETY: 获取当前进程有效用户 ID，无指针参数。
        let uid = unsafe { libc::geteuid() };
        let session = fs::read_to_string("/proc/self/sessionid")?
            .trim()
            .parse()
            .map_err(|_| Error::Connection)?;
        Ok(Self { uid, session })
    }
    fn verify(self, stream: &UnixStream) -> Result<i32> {
        let mut cred = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut len = size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: 内核向指定长度的 ucred 写入真实的本地对端身份。
        if unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&raw mut cred).cast(),
                &mut len,
            )
        } != 0
            || cred.uid != self.uid
        {
            return Err(Error::Connection);
        }
        let peer = fs::read_to_string(format!("/proc/{}/sessionid", cred.pid))?;
        if peer.trim() != self.session.to_string() {
            return Err(Error::Connection);
        }
        Ok(cred.pid)
    }
}

pub(super) fn alive(stream: &UnixStream) -> bool {
    let mut byte = 0u8;
    // SAFETY: 只窥视一个字节，不消费数据。协议一条连接只有一个请求，EOF 或额外输入均撤销。
    let n = unsafe {
        libc::recv(
            stream.as_raw_fd(),
            (&raw mut byte).cast(),
            1,
            libc::MSG_DONTWAIT | libc::MSG_PEEK,
        )
    };
    n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::WouldBlock
}

struct Endpoint {
    dir: PathBuf,
    owner: Identity,
}
impl Endpoint {
    fn new() -> Result<Self> {
        let owner = Identity::current()?;
        #[cfg(target_os = "macos")]
        let dir = PathBuf::from(format!(
            "/private/tmp/snapkit-{}-{}",
            owner.uid, owner.session
        ));
        #[cfg(target_os = "linux")]
        let dir = {
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut desktop = DefaultHasher::new();
            std::env::var_os("XDG_SESSION_ID").hash(&mut desktop);
            std::env::var_os("WAYLAND_DISPLAY")
                .or_else(|| std::env::var_os("DISPLAY"))
                .ok_or(Error::Unavailable)?
                .hash(&mut desktop);
            let runtime = std::env::var_os("XDG_RUNTIME_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/tmp"));
            if !runtime.is_absolute() {
                return Err(Error::Connection);
            }
            runtime.join(format!(
                "snapkit-{}-{}-{:x}",
                owner.uid,
                owner.session,
                desktop.finish()
            ))
        };
        if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&dir)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(Error::Connection);
        }
        let meta = dir.symlink_metadata()?;
        if !meta.is_dir() || meta.uid() != owner.uid || meta.mode() & 0o077 != 0 {
            return Err(Error::Connection);
        }
        Ok(Self { dir, owner })
    }
    fn lock(&self, name: &str) -> Result<File> {
        Ok(OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(self.dir.join(name))?)
    }
    fn socket(&self) -> PathBuf {
        self.dir.join("service.sock")
    }
    fn connect(&self, agent: &Path) -> Result<Option<UnixStream>> {
        let stream = match UnixStream::connect(self.socket()) {
            Ok(s) => s,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                return Ok(None);
            }
            Err(_) => return Err(Error::Connection),
        };
        let pid = self.owner.verify(&stream)?;
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::ffi::OsStrExt;
            let mut buf = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
            // SAFETY: 内核将 peer pid 的可执行文件名写入固定长度的字节缓冲区。
            let len = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
            if len <= 0 || agent.as_os_str().as_bytes() != &buf[..len as usize] {
                return Err(Error::Incompatible);
            }
        }
        #[cfg(target_os = "linux")]
        if fs::read_link(format!("/proc/{pid}/exe"))? != agent {
            return Err(Error::Incompatible);
        }
        Ok(Some(stream))
    }
}

pub(super) fn connect() -> Result<UnixStream> {
    let exe = std::env::current_exe()?;
    let parent = exe.parent().ok_or(Error::Connection)?;
    #[cfg(target_os = "macos")]
    let app = if parent.ends_with("SnapKit.app/Contents/MacOS") {
        parent
            .ancestors()
            .nth(2)
            .ok_or(Error::Connection)?
            .to_path_buf()
    } else {
        parent.join("SnapKit.app")
    };
    #[cfg(target_os = "macos")]
    let agent = app.join("Contents/MacOS/SnapKitAgent");
    #[cfg(target_os = "linux")]
    let agent = parent.join("snapkit-agent");
    if !agent.is_file() {
        return Err(Error::Connection);
    }
    let ep = Endpoint::new()?;
    if let Some(s) = ep.connect(&agent)? {
        return Ok(s);
    }
    let startup = ep.lock("start.lock")?;
    let until = Instant::now() + Duration::from_secs(5);
    let mut launched = false;
    while Instant::now() < until {
        if let Some(s) = ep.connect(&agent)? {
            return Ok(s);
        }
        if !launched && startup.try_lock().is_ok() {
            if let Some(s) = ep.connect(&agent)? {
                return Ok(s);
            }
            #[cfg(target_os = "macos")]
            {
                // 由 LaunchServices 启动独立应用，不能把 CLI 的宿主变成负责抓屏的进程。
                let status = Command::new("/usr/bin/open")
                    .arg("-g")
                    .arg(&app)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()?;
                if !status.success() {
                    return Err(Error::Connection);
                }
            }
            #[cfg(target_os = "linux")]
            {
                use std::os::unix::process::CommandExt;
                Command::new(&agent)
                    .current_dir("/")
                    .process_group(0)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()?;
            }
            launched = true;
        }
        thread::sleep(Duration::from_millis(15));
    }
    Err(Error::Connection)
}

pub(super) struct Listener {
    socket: UnixListener,
    owner: Identity,
    _lock: File,
}
impl Listener {
    pub fn bind() -> Result<Self> {
        let ep = Endpoint::new()?;
        let lock = ep.lock("instance.lock")?;
        lock.try_lock().map_err(|_| Error::Busy)?;
        let path = ep.socket();
        if let Ok(meta) = path.symlink_metadata() {
            if !meta.file_type().is_socket() || meta.uid() != ep.owner.uid {
                return Err(Error::Connection);
            }
            match UnixStream::connect(&path) {
                Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => fs::remove_file(&path)?,
                _ => return Err(Error::Busy),
            }
        }
        Ok(Self {
            socket: UnixListener::bind(path)?,
            owner: ep.owner,
            _lock: lock,
        })
    }
    pub fn accept(&mut self) -> io::Result<Option<UnixStream>> {
        let (s, _) = self.socket.accept()?;
        Ok(self.owner.verify(&s).is_ok().then_some(s))
    }
}
