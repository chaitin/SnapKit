use crate::{Error, Result};
use std::{
    cell::Cell,
    ffi::{OsStr, OsString},
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    ptr::{null, null_mut},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, *},
    Storage::FileSystem::*,
    System::{Pipes::*, Threading::*},
};

fn wide(value: &str) -> Vec<u16> {
    OsStr::new(value).encode_wide().chain([0]).collect()
}

fn logon() -> Result<String> {
    // SAFETY: TokenLogonSid 返回一个 SID 组。缓冲区按指针宽度对齐，在读取完 SID 前保持有效。
    unsafe {
        let mut raw = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) == 0 {
            return Err(Error::Connection);
        }
        let token = OwnedHandle::from_raw_handle(raw);
        let mut buffer = [0usize; 128];
        let mut len = 0;
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenLogonSid,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut len,
        ) == 0
        {
            return Err(Error::Connection);
        }
        let group = &*buffer.as_ptr().cast::<TOKEN_GROUPS>();
        if group.GroupCount != 1 {
            return Err(Error::Connection);
        }
        let sid = group.Groups[0].Sid;
        if *GetSidSubAuthorityCount(sid) != 3 || *GetSidSubAuthority(sid, 0) != 5 {
            return Err(Error::Connection);
        }
        Ok(format!(
            "S-1-5-5-{}-{}",
            *GetSidSubAuthority(sid, 1),
            *GetSidSubAuthority(sid, 2)
        ))
    }
}
fn name(sid: &str) -> String {
    format!(r"\\.\pipe\SnapKit-{sid}")
}

pub(super) struct Stream {
    file: File,
    timeout: Cell<Option<Duration>>,
}
impl Stream {
    fn new(file: File) -> io::Result<Self> {
        // SAFETY: 同步字节管道改为非阻塞模式，让读写具有明确的无进展超时。
        if unsafe { SetNamedPipeHandleState(file.as_raw_handle(), &PIPE_NOWAIT, null(), null()) }
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            file,
            timeout: Cell::new(None),
        })
    }
}
pub(super) fn configure(stream: &Stream, timeout: Option<Duration>) -> io::Result<()> {
    stream.timeout.set(timeout);
    Ok(())
}
impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let start = Instant::now();
        loop {
            match self.file.read(buf) {
                Err(e) if e.raw_os_error() == Some(ERROR_NO_DATA as i32) => {}
                r => return r,
            }
            if self.timeout.get().is_some_and(|t| start.elapsed() >= t) {
                return Err(io::ErrorKind::TimedOut.into());
            }
            thread::sleep(Duration::from_millis(4));
        }
    }
}
impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let start = Instant::now();
        loop {
            match self.file.write(&buf[..buf.len().min(32768)]) {
                Ok(0) if !buf.is_empty() => {}
                r => return r,
            }
            if start.elapsed() > Duration::from_secs(10) {
                return Err(io::ErrorKind::TimedOut.into());
            }
            thread::sleep(Duration::from_millis(1));
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn alive(stream: &Stream) -> bool {
    let mut ready = 0;
    // SAFETY: 只查询缓冲区字节数，不读取对方数据。
    unsafe {
        PeekNamedPipe(
            stream.file.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            &mut ready,
            null_mut(),
        ) != 0
            && ready == 0
    }
}

fn verify_server(file: &File, agent: &Path) -> Result<()> {
    let mut pid = 0;
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    // SAFETY: 不信任管道名，使用内核返回的 PID 取真实路径；进程句柄由 OwnedHandle 关闭。
    unsafe {
        if GetNamedPipeServerProcessId(file.as_raw_handle(), &mut pid) == 0 {
            return Err(Error::Connection);
        }
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            return Err(Error::Connection);
        }
        let p = OwnedHandle::from_raw_handle(p);
        if QueryFullProcessImageNameW(p.as_raw_handle(), 0, buf.as_mut_ptr(), &mut len) == 0 {
            return Err(Error::Connection);
        }
    }
    if PathBuf::from(OsString::from_wide(&buf[..len as usize])).canonicalize()?
        != agent.canonicalize()?
    {
        return Err(Error::Incompatible);
    }
    Ok(())
}

pub(super) fn connect() -> Result<Stream> {
    let sid = logon()?;
    let path = name(&sid);
    let agent = std::env::current_exe()?.with_file_name("snapkit-agent.exe");
    let mut guard = None;
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end {
        match OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(&path)
        {
            Ok(file) => {
                verify_server(&file, &agent)?;
                return Ok(Stream::new(file)?);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if guard.is_none() {
                    // SAFETY: 命名互斥量仅用于合并并发冷启动，最后一个句柄关闭时释放。
                    let (h, existing) = unsafe {
                        let h = CreateMutexW(
                            null(),
                            0,
                            wide(&format!(r"Local\SnapKitStart-{sid}")).as_ptr(),
                        );
                        (h, GetLastError() == ERROR_ALREADY_EXISTS)
                    };
                    if h.is_null() {
                        return Err(Error::Connection);
                    }
                    guard = Some(unsafe { OwnedHandle::from_raw_handle(h) });
                    if !existing {
                        Command::new(&agent)
                            .creation_flags(CREATE_NO_WINDOW)
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .spawn()?;
                    }
                }
            }
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {}
            Err(_) => return Err(Error::Connection),
        }
        thread::sleep(Duration::from_millis(15));
    }
    Err(Error::Connection)
}

fn instance(sid: &str, first: bool) -> Result<File> {
    let mut descriptor = null_mut();
    let dacl = wide(&format!("D:P(A;;GA;;;{sid})"));
    let flags = PIPE_ACCESS_DUPLEX
        | if first {
            FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            0
        };
    // SAFETY: DACL 只授予当前登录 SID；CreateNamedPipe 复制安全描述符后立即释放临时内存。
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            dacl.as_ptr(),
            1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(Error::Connection);
        }
        let attr = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let raw = CreateNamedPipeW(
            wide(&name(sid)).as_ptr(),
            flags,
            PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            65536,
            16384,
            0,
            &attr,
        );
        LocalFree(descriptor);
        if raw == INVALID_HANDLE_VALUE {
            return Err(Error::Connection);
        }
        Ok(File::from_raw_handle(raw))
    }
}

pub(super) struct Listener {
    sid: String,
    next: File,
}
impl Listener {
    pub fn bind() -> Result<Self> {
        let sid = logon()?;
        let next = instance(&sid, true)?;
        Ok(Self { sid, next })
    }
    pub fn accept(&mut self) -> io::Result<Option<Stream>> {
        // SAFETY: 只在监听线程同步等待一个本地连接，先建后继实例避免互斥空窗。
        let connected = unsafe {
            ConnectNamedPipe(self.next.as_raw_handle(), null_mut()) != 0
                || GetLastError() == ERROR_PIPE_CONNECTED
        };
        let next = instance(&self.sid, false).map_err(|_| io::Error::other("无法创建本地管道"))?;
        let file = std::mem::replace(&mut self.next, next);
        if !connected {
            return Ok(None);
        }
        Ok(Stream::new(file).ok())
    }
}
