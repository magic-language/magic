use super::*;
use std::collections::VecDeque;
#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::io::{Cursor, IoSlice, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

const IO_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_HTTP_TIMEOUT_MS: i64 = 30_000;
const MAX_HEADER_BYTES: usize = 65536;
const MAX_HEADER_COUNT: usize = 100;
const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;
const HTTP_CLIENT_DEFAULT_READ_BYTES: usize = 16384;
const HTTP_CLIENT_MAX_READ_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy)]
struct HttpConfig {
    body: usize,
    read: Duration,
    write: Duration,
    idle: Duration,
    connections: usize,
    workers: i64,
}

impl HttpConfig {
    fn new([body, read, write, idle, connections]: [i64; 5], workers: i64) -> Option<Self> {
        if body < 0 || read <= 0 || write <= 0 || idle <= 0 || connections <= 0 {
            return None;
        }
        Some(Self {
            body: usize::try_from(body).unwrap_or(usize::MAX),
            read: Duration::from_millis(read as u64),
            write: Duration::from_millis(write as u64),
            idle: Duration::from_millis(idle as u64),
            connections: usize::try_from(connections).unwrap_or(usize::MAX),
            workers,
        })
    }
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            body: MAX_BODY_BYTES,
            read: Duration::from_secs(10),
            write: IO_TIMEOUT,
            idle: Duration::from_secs(30),
            connections: 1024,
            workers: 0,
        }
    }
}

struct HttpTransport {
    stream: Arc<TcpStream>,
    config: HttpConfig,
    dispatched: AtomicBool,
    slot: AtomicBool,
    listener: Weak<HttpListener>,
    io: Mutex<()>,
    lifetime: Mutex<HttpLifetime>,
}

#[derive(Default)]
struct HttpLifetime {
    handle: Option<i64>,
    context: Option<Context>,
}

struct HttpSocket {
    transport: Arc<HttpTransport>,
    pending: Vec<u8>,
    started: Instant,
    parsing: Option<HttpRequestHead>,
}

impl HttpSocket {
    fn from_stream(stream: TcpStream, config: HttpConfig, listener: Weak<HttpListener>) -> Self {
        let _ = stream.set_nodelay(true);
        let transport = Arc::new(HttpTransport {
            stream: Arc::new(stream),
            config,
            dispatched: AtomicBool::default(),
            slot: AtomicBool::default(),
            listener,
            io: Mutex::default(),
            lifetime: Mutex::default(),
        });
        Self { transport, pending: Vec::new(), started: Instant::now(), parsing: None }
    }

    #[cfg(test)]
    fn new(stream: TcpStream) -> Self {
        Self::from_stream(stream, HttpConfig::default(), Weak::new())
    }
}

struct IdleHttpSocket {
    socket: HttpSocket,
    parked: Instant,
    phase: HttpSocketPhase,
}

#[derive(Clone, Copy)]
enum HttpSocketPhase {
    First,
    KeepAlive,
    Parsing { reused: bool },
}

impl IdleHttpSocket {
    fn remaining(&self, now: Instant, config: HttpConfig) -> Duration {
        let (since, limit) = match self.phase {
            HttpSocketPhase::KeepAlive => (self.parked, config.idle),
            _ => (self.socket.started, config.read),
        };
        limit.saturating_sub(now - since)
    }

    fn parsing(&self) -> bool {
        matches!(self.phase, HttpSocketPhase::Parsing { .. })
    }

    fn activate(self) -> (HttpSocket, bool) {
        let mut socket = self.socket;
        let reused = match self.phase {
            HttpSocketPhase::First => false,
            HttpSocketPhase::KeepAlive => {
                socket.started = Instant::now();
                true
            }
            HttpSocketPhase::Parsing { reused } => reused,
        };
        (socket, reused)
    }
}

#[derive(Default)]
struct HttpIdlePool {
    sockets: VecDeque<IdleHttpSocket>,
    admitted: HashMap<usize, Weak<HttpTransport>>,
    closed: bool,
    draining: bool,
    limit: usize,
    permits: usize,
    #[cfg(unix)]
    waiters: usize,
    #[cfg(unix)]
    wake_pending: bool,
}

impl HttpIdlePool {
    fn detach(&mut self, transport: &Arc<HttpTransport>) {
        self.admitted.remove(&(Arc::as_ptr(transport) as usize));
        transport.dispatched.store(false, Ordering::Release);
        if transport.slot.swap(false, Ordering::AcqRel) {
            self.permits = self.permits.saturating_add(1);
        }
    }

    fn available(&self) -> bool {
        self.limit == 0 || self.permits > 0
    }

    fn acquire(&mut self, transport: &Arc<HttpTransport>) -> bool {
        if !self.available() || transport.slot.swap(true, Ordering::AcqRel) {
            return false;
        }
        self.permits -= 1;
        true
    }

    fn release(&mut self, transport: &HttpTransport) {
        if transport.slot.swap(false, Ordering::AcqRel) {
            self.permits = self.permits.saturating_add(1);
        }
    }

    fn blocked(&self) -> bool {
        !self.available() && self.admitted.values().any(|socket| {
            socket.upgrade().is_some_and(|socket| socket.slot.load(Ordering::Acquire))
        })
    }

    fn reap(&mut self, now: Instant, config: HttpConfig) {
        self.sockets.retain(|entry| {
            entry.parsing() || !entry.socket.pending.is_empty() || !entry.remaining(now, config).is_zero()
        });
    }

    fn buffered_or_expired(&self, now: Instant, config: HttpConfig) -> Option<usize> {
        self.sockets.iter().position(|entry| {
            if entry.parsing() { entry.remaining(now, config).is_zero() }
            else { !entry.socket.pending.is_empty() }
        })
    }
}

struct HttpListener {
    listener: TcpListener,
    config: HttpConfig,
    idle: Mutex<HttpIdlePool>,
    #[cfg(unix)]
    wake_read: UnixStream,
    #[cfg(unix)]
    wake_write: UnixStream,
    #[cfg(not(unix))]
    wake: std::sync::Condvar,
}

impl HttpListener {
    fn new(listener: TcpListener, config: HttpConfig) -> std::io::Result<Self> {
        listener.set_nonblocking(true)?;
        #[cfg(unix)]
        let (wake_read, wake_write) = {
            let (read, write) = UnixStream::pair()?;
            read.set_nonblocking(true)?;
            write.set_nonblocking(true)?;
            (read, write)
        };
        Ok(Self {
            listener,
            config,
            idle: Mutex::default(),
            #[cfg(unix)]
            wake_read,
            #[cfg(unix)]
            wake_write,
            #[cfg(not(unix))]
            wake: std::sync::Condvar::new(),
        })
    }

    fn notify(&self, _idle: &mut HttpIdlePool) {
        #[cfg(unix)]
        if _idle.waiters > 0 && !_idle.wake_pending {
            loop {
                match (&self.wake_write).write(b"x") {
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                    Ok(_) => _idle.wake_pending = true,
                    Err(_) => {}
                }
                break;
            }
        }
        #[cfg(not(unix))]
        self.wake.notify_all();
    }

    fn park(&self, socket: HttpSocket, phase: HttpSocketPhase, release: bool) -> bool {
        let mut idle = self.idle.lock().unwrap();
        let open = !idle.draining && !idle.closed;
        let settings = if open { self.config } else { HttpConfig::default() };
        let now = Instant::now();
        socket.transport.dispatched.store(false, Ordering::Release);
        if release {
            idle.release(&socket.transport);
        }
        idle.reap(now, settings);
        idle.sockets.push_back(IdleHttpSocket { socket, parked: now, phase });
        self.notify(&mut idle);
        open
    }

    fn stop(&self, idle: &mut HttpIdlePool, force: bool) {
        idle.draining = true;
        #[cfg(unix)]
        {
            unsafe extern "C" {
                fn shutdown(fd: i32, how: i32) -> i32;
            }
            unsafe { shutdown(self.listener.as_raw_fd(), 2) };
        }
        idle.sockets.clear();
        idle.admitted.retain(|_, socket| {
            let Some(socket) = socket.upgrade() else { return false };
            if let Some(ctx) = socket.lifetime.lock().unwrap().context.as_ref() { ctx.cancel(); }
            if force || !socket.dispatched.load(Ordering::Acquire) {
                let _ = socket.stream.shutdown(Shutdown::Both);
            }
            true
        });
        self.notify(idle);
    }

    fn wait_duration(&self, idle: &HttpIdlePool, timeout: Option<Duration>, start: Instant) -> Option<Duration> {
        let now = Instant::now();
        let accept_wait = timeout.map(|timeout| timeout.saturating_sub(now - start));
        let expiry = idle.sockets.iter().map(|entry| entry.remaining(now, self.config)).min();
        accept_wait.into_iter().chain(expiry).min()
    }

    fn accept_socket(self: &Arc<Self>, idle: &mut HttpIdlePool) -> std::io::Result<Option<HttpSocket>> {
        let (stream, _) = self.listener.accept()?;
        stream.set_nonblocking(true)?;
        let _ = stream.set_nodelay(true);
        idle.admitted.retain(|_, socket| socket.strong_count() > 0);
        if idle.admitted.len() >= self.config.connections {
            send_http_parse_error(&stream, "503 Service Unavailable");
            return Ok(None);
        }
        let socket = HttpSocket::from_stream(stream, self.config, Arc::downgrade(self));
        idle.admitted.insert(Arc::as_ptr(&socket.transport) as usize, Arc::downgrade(&socket.transport));
        #[cfg(unix)]
        {
            let mut ready = [HttpPollFd::read(socket.transport.stream.as_raw_fd())];
            http_poll(&mut ready, 0)?;
            if ready[0].revents == 0 {
                let parked = socket.started;
                idle.sockets.push_back(IdleHttpSocket { socket, parked, phase: HttpSocketPhase::First });
                self.notify(idle);
                return Ok(None);
            }
        }
        Ok(Some(socket))
    }

    #[cfg(unix)]
    fn next_socket(self: &Arc<Self>, timeout: Option<Duration>, start: Instant) -> Result<Option<(HttpSocket, bool)>, &'static str> {
        let mut fds = Vec::new();
        loop {
            let mut idle = self.idle.lock().unwrap();
            if idle.closed {
                return Err("invalid server handle");
            }
            if idle.draining {
                return Err("server shut down");
            }
            if !idle.available() {
                let cap = if idle.blocked() { Duration::from_millis(50) } else { Duration::from_millis(1) };
                let wait = self.wait_duration(&idle, timeout, start).map_or(cap, |wait| wait.min(cap));
                idle.waiters += 1;
                drop(idle);
                let millis = wait.as_millis().clamp(1, cap.as_millis().max(1)) as i32;
                let _ = http_poll(&mut [HttpPollFd::read(self.wake_read.as_raw_fd())], millis);
                let mut idle = self.idle.lock().unwrap();
                idle.waiters -= 1;
                if idle.waiters == 0 && idle.wake_pending {
                    let mut byte = [0];
                    while (&self.wake_read).read(&mut byte).is_err_and(|e| e.kind() == std::io::ErrorKind::Interrupted) {}
                    idle.wake_pending = false;
                }
                if idle.closed {
                    return Err("invalid server handle");
                }
                if idle.draining {
                    return Err("server shut down");
                }
                if timeout.is_some_and(|limit| start.elapsed() >= limit) {
                    return Ok(None);
                }
                continue;
            }
            let now = Instant::now();
            idle.reap(now, self.config);
            if let Some(index) = idle.buffered_or_expired(now, self.config) {
                return Ok(Some(idle.sockets.remove(index).unwrap().activate()));
            }
            fds.clear();
            fds.push(HttpPollFd::read(self.listener.as_raw_fd()));
            fds.push(HttpPollFd::read(self.wake_read.as_raw_fd()));
            fds.extend(idle.sockets.iter().map(|entry| {
                HttpPollFd::read(entry.socket.transport.stream.as_raw_fd())
            }));
            match http_poll(&mut fds, 0) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {
                    if timeout.is_some() {
                        return Ok(None);
                    }
                    continue;
                }
                Err(_) => return Err("accept failed"),
            }
            if fds[0].revents != 0 {
                match self.accept_socket(&mut idle) {
                    Ok(Some(socket)) => return Ok(Some((socket, false))),
                    Ok(None) => continue,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted && timeout.is_some() => return Ok(None),
                    Err(e) if retry_http_accept(&e) => continue,
                    Err(_) => return Err("accept failed"),
                }
            }
            if let Some(index) = fds[2..].iter().position(|fd| fd.revents != 0) {
                return Ok(Some(idle.sockets.remove(index).unwrap().activate()));
            }
            let wait = self.wait_duration(&idle, timeout, start);
            if wait.is_some_and(|wait| wait.is_zero()) {
                if timeout.is_some_and(|limit| start.elapsed() >= limit) {
                    return Ok(None);
                }
                continue;
            }
            let millis = wait.map_or(-1, |wait| wait.as_millis().clamp(1, 60_000) as i32);
            idle.waiters += 1;
            drop(idle);
            let result = http_poll(&mut fds, millis);
            let mut idle = self.idle.lock().unwrap();
            idle.waiters -= 1;
            if idle.waiters == 0 && idle.wake_pending {
                let mut byte = [0];
                while (&self.wake_read).read(&mut byte).is_err_and(|e| e.kind() == std::io::ErrorKind::Interrupted) {}
                idle.wake_pending = false;
            }
            if idle.closed {
                return Err("invalid server handle");
            }
            if idle.draining {
                return Err("server shut down");
            }
            match result {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {
                    if timeout.is_some() {
                        return Ok(None);
                    }
                }
                Err(_) => return Err("accept failed"),
            }
        }
    }

    #[cfg(not(unix))]
    fn next_socket(self: &Arc<Self>, timeout: Option<Duration>, start: Instant) -> Result<Option<(HttpSocket, bool)>, &'static str> {
        loop {
            let mut idle = self.idle.lock().unwrap();
            if idle.closed {
                return Err("invalid server handle");
            }
            if idle.draining {
                return Err("server shut down");
            }
            if !idle.available() {
                let cap = if idle.blocked() { Duration::from_millis(50) } else { Duration::from_millis(1) };
                let wait = self.wait_duration(&idle, timeout, start).map_or(cap, |wait| wait.min(cap));
                if timeout.is_some_and(|limit| start.elapsed() >= limit) {
                    return Ok(None);
                }
                drop(self.wake.wait_timeout(idle, wait).unwrap());
                continue;
            }
            let now = Instant::now();
            idle.reap(now, self.config);
            if let Some(index) = idle.buffered_or_expired(now, self.config) {
                return Ok(Some(idle.sockets.remove(index).unwrap().activate()));
            }
            let ready = idle.sockets.iter().position(|entry| {
                let stream = &entry.socket.transport.stream;
                !stream.peek(&mut [0]).is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
            });
            if let Some(index) = ready {
                return Ok(Some(idle.sockets.remove(index).unwrap().activate()));
            }
            match self.accept_socket(&mut idle) {
                Ok(Some(socket)) => return Ok(Some((socket, false))),
                    Ok(None) => continue,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted && timeout.is_some() => return Ok(None),
                Err(e) if retry_http_accept(&e) => {}
                Err(_) => return Err("accept failed"),
            }
            let interval = Duration::from_millis(5);
            let wait = self.wait_duration(&idle, timeout, start).map_or(interval, |wait| wait.min(interval));
            if wait.is_zero() {
                if timeout.is_some_and(|limit| start.elapsed() >= limit) {
                    return Ok(None);
                }
                continue;
            }
            drop(self.wake.wait_timeout(idle, wait).unwrap());
        }
    }
}

fn retry_http_accept(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::*;
    matches!(e.kind(), WouldBlock | Interrupted | ConnectionAborted | ConnectionReset)
}

#[cfg(unix)]
#[repr(C)]
struct HttpPollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

#[cfg(unix)]
impl HttpPollFd {
    fn read(fd: i32) -> Self {
        Self { fd, events: 1, revents: 0 }
    }
}

#[cfg(unix)]
fn http_poll(fds: &mut [HttpPollFd], timeout: i32) -> std::io::Result<()> {
    unsafe extern "C" {
        fn poll(fds: *mut HttpPollFd, nfds: usize, timeout: i32) -> i32;
    }
    if unsafe { poll(fds.as_mut_ptr(), fds.len(), timeout) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

struct HttpConn {
    socket: HttpSocket,
    srv_id: i64,
    keep_alive: bool,
    http11: bool,
    method: String,
    path: String,
    query: String,
    headers: Arc<[(String, String)]>,
    body: Arc<Vec<u8>>,
    deferred: Option<Arc<Mutex<DeferredBody>>>,
    streaming: bool,
    stream_suppress_body: bool,
    stream_reuse: bool,
    stream_busy: bool,
}

struct DeferredBody {
    state: HttpRequestBody,
    pending: Vec<u8>,
    continue_sent: bool,
    bytes: Option<Arc<Vec<u8>>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HttpFraming {
    Eof,
    ContentLength,
    Chunked,
    None,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChunkState {
    SizeLine,
    Data,
    DataCrlf,
    Trailers,
    Done,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StreamIoRes {
    Ok(usize),
    Eof,
    Timeout,
    Err,
}

struct HttpClientStream {
    tcp: TcpStream,
    tls: Option<tls::TlsStream>,
    framing: HttpFraming,
    remaining: usize,
    chunk_state: ChunkState,
    chunk_rem: usize,
    eof: bool,
    raw: Vec<u8>,
    raw_pos: usize,
}

impl Drop for HttpClientStream {
    fn drop(&mut self) {
        self.tls = None;
        let _ = self.tcp.shutdown(Shutdown::Both);
    }
}

struct ClientStreamSlot {
    epoch: u32,
    stream: Option<Arc<Mutex<HttpClientStream>>>,
}

#[derive(Default)]
struct NetTables {
    listeners: HashMap<i64, Arc<HttpListener>>,
    conns: HashMap<i64, HttpConn>,
    client_streams: Vec<ClientStreamSlot>,
    next_id: i64,
}

impl NetTables {
    fn alloc_id(&mut self) -> i64 {
        self.next_id += 1;
        assert!(self.next_id < 1 << 62, "HTTP handle space exhausted");
        (1 << 62) | self.next_id
    }
}

fn tables() -> &'static Mutex<NetTables> {
    static TABLES: OnceLock<Mutex<NetTables>> = OnceLock::new();
    TABLES.get_or_init(|| Mutex::new(NetTables::default()))
}

static SIGNAL_STOP: AtomicBool = AtomicBool::new(false);
static SIGNAL_INSTALLED: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn mg_vm_signal_handler(_sig: i32) {
    SIGNAL_STOP.store(true, Ordering::SeqCst);
}

pub(super) fn signal_should_stop() -> bool {
    #[cfg(unix)]
    if !SIGNAL_INSTALLED.swap(true, Ordering::SeqCst) {
        unsafe extern "C" {
            fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
        }
        unsafe {
            signal(2, mg_vm_signal_handler);
            signal(15, mg_vm_signal_handler);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = SIGNAL_INSTALLED.swap(true, Ordering::SeqCst);
    }
    SIGNAL_STOP.load(Ordering::SeqCst)
}

fn ok_val(v: Val) -> Val {
    Val::Ok(Box::new(v))
}

fn err_val(msg: impl Into<Arc<str>>) -> Val {
    Val::Err(Box::new(Val::Str(Text::from(msg))))
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn has_ctl(s: &str) -> bool {
    s.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
}

fn http_status_reason(status: i64) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "OK",
    }
}

struct TcpConnection {
    stream: Arc<TcpStream>,
    pending: Option<Mutex<Cursor<Vec<u8>>>>,
    timeout_ms: AtomicI64,
}

impl TcpConnection {
    fn new(stream: TcpStream) -> Result<Self, &'static str> {
        Self::from_stream(Arc::new(stream), Vec::new())
    }

    fn from_stream(stream: Arc<TcpStream>, pending: Vec<u8>) -> Result<Self, &'static str> {
        stream.set_nonblocking(true).map_err(|_| "connect failed")?;
        let _ = stream.set_nodelay(true);
        let pending = (!pending.is_empty()).then(|| Mutex::new(Cursor::new(pending)));
        Ok(Self { stream, pending, timeout_ms: AtomicI64::new(IO_TIMEOUT.as_millis() as i64) })
    }

    fn budget(&self) -> Duration {
        let ms = self.timeout_ms.load(Ordering::Relaxed);
        if ms > 0 { Duration::from_millis(ms as u64) } else { Duration::MAX }
    }

    fn wait(&self, _write: bool, duration: Duration) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            let events = if _write { 4 } else { 1 };
            let ms = duration.as_nanos().div_ceil(1_000_000).min(60_000) as i32;
            http_poll(&mut [HttpPollFd { fd: self.stream.as_raw_fd(), events, revents: 0 }], ms)
        }
        #[cfg(not(unix))]
        {
            std::thread::sleep(duration.min(Duration::from_millis(5)));
            Ok(())
        }
    }

    fn receive(&self, context: Option<&Context>, buf: &mut [u8], start: Instant, budget: Duration) -> Result<usize, &'static str> {
        loop {
            let remaining = budget.saturating_sub(start.elapsed());
            let mut read = || {
                if remaining.is_zero() { return Err("timeout"); }
                if let Some(pending) = &self.pending {
                    let mut pending = pending.lock().unwrap();
                    if !pending.get_ref().is_empty() {
                        let read = pending.read(buf);
                        if pending.position() == pending.get_ref().len() as u64 {
                            *pending = Cursor::default();
                        }
                        return Ok(read);
                    }
                }
                Ok(self.stream.as_ref().read(buf))
            };
            let result = match context {
                Some(ctx) => ctx.with_status(|error| match error { Some(error) => Err(error), None => read() }),
                None => read(),
            }?;
            match result {
                Ok(count) => return Ok(count),
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    let wait = if context.is_some() { remaining.min(Duration::from_millis(5)) } else { remaining };
                    if let Err(error) = self.wait(false, wait) {
                        if error.kind() != std::io::ErrorKind::Interrupted { return Err("read failed"); }
                    }
                }
                Err(_) => return Err("read failed"),
            }
        }
    }

    fn write(&self, data: &[u8]) -> Result<i64, &'static str> {
        let budget = self.budget();
        let start = Instant::now();
        let mut unsent = data;
        while !unsent.is_empty() {
            let remaining = budget.saturating_sub(start.elapsed());
            if remaining.is_zero() { return Err("timeout"); }
            match self.stream.as_ref().write(unsent) {
                Ok(0) => return Err("write failed"),
                Ok(count) => unsent = &unsent[count..],
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if let Err(error) = self.wait(true, remaining) {
                        if error.kind() != std::io::ErrorKind::Interrupted { return Err("write failed"); }
                    }
                }
                Err(_) => return Err("write failed"),
            }
        }
        Ok(data.len() as i64)
    }
}

enum TcpHandle {
    Listener(Arc<TcpListener>),
    Stream(Arc<TcpConnection>),
}

#[derive(Default)]
struct TcpRegistry {
    sockets: HashMap<i64, TcpHandle>,
    closed: bool,
}

#[derive(Default)]
pub(crate) struct TcpHandles {
    registry: Mutex<TcpRegistry>,
}

impl TcpHandles {
    fn insert(registry: &mut TcpRegistry, socket: TcpHandle) -> Result<i64, &'static str> {
        if registry.closed { return Err("TCP runtime closed"); }
        static NEXT: AtomicI64 = AtomicI64::new(1 << 61);
        let mut id = NEXT.load(Ordering::Relaxed);
        loop {
            if id >= 1 << 62 { return Err("TCP handle space exhausted"); }
            match NEXT.compare_exchange_weak(id, id + 1, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => break,
                Err(current) => id = current,
            }
        }
        registry.sockets.insert(id, socket);
        Ok(id)
    }

    pub(super) fn listen(&self, port: i64) -> i64 {
        let Ok(port) = u16::try_from(port) else { return -1 };
        let Ok(listener) = TcpListener::bind(("127.0.0.1", port)) else { return -1 };
        if listener.set_nonblocking(true).is_err() { return -1; }
        Self::insert(&mut self.registry.lock().unwrap(), TcpHandle::Listener(Arc::new(listener))).unwrap_or(-1)
    }

    fn listener(&self, id: i64) -> Result<Arc<TcpListener>, &'static str> {
        match self.registry.lock().unwrap().sockets.get(&id) {
            Some(TcpHandle::Listener(listener)) => Ok(Arc::clone(listener)),
            _ => Err("invalid listener handle"),
        }
    }

    pub(super) fn local_port(&self, id: i64) -> Result<i64, &'static str> {
        let addr = self.listener(id)?.local_addr().map_err(|_| "invalid listener handle")?;
        Ok(i64::from(addr.port()))
    }

    pub(super) fn accept(&self, id: i64) -> i64 {
        let Ok(listener) = self.listener(id) else { return -1 };
        loop {
            if !self.registry.lock().unwrap().sockets.contains_key(&id) { return -1; }
            match listener.accept() {
                Ok((stream, _)) => {
                    let Ok(stream) = TcpConnection::new(stream) else { return -1 };
                    let mut registry = self.registry.lock().unwrap();
                    if !registry.sockets.contains_key(&id) { return -1; }
                    return Self::insert(&mut registry, TcpHandle::Stream(Arc::new(stream))).unwrap_or(-1);
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    #[cfg(unix)]
                    let _ = http_poll(&mut [HttpPollFd::read(listener.as_raw_fd())], 10);
                    #[cfg(not(unix))]
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return -1,
            }
        }
    }

    fn add_stream(&self, stream: TcpStream) -> Result<i64, &'static str> {
        self.add_connection(TcpConnection::new(stream)?)
    }

    fn add_connection(&self, connection: TcpConnection) -> Result<i64, &'static str> {
        Self::insert(&mut self.registry.lock().unwrap(), TcpHandle::Stream(Arc::new(connection)))
    }

    fn stream(&self, id: i64) -> Result<Arc<TcpConnection>, &'static str> {
        match self.registry.lock().unwrap().sockets.get(&id) {
            Some(TcpHandle::Stream(stream)) => Ok(Arc::clone(stream)),
            _ => Err("invalid connection handle"),
        }
    }

    pub(super) fn close(&self, id: i64) {
        let socket = self.registry.lock().unwrap().sockets.remove(&id);
        if let Some(TcpHandle::Stream(connection)) = socket {
            let _ = connection.stream.shutdown(Shutdown::Both);
        }
    }

    pub(crate) fn shutdown(&self) {
        let sockets = {
            let mut registry = self.registry.lock().unwrap();
            registry.closed = true;
            std::mem::take(&mut registry.sockets)
        };
        for socket in sockets.into_values() {
            if let TcpHandle::Stream(connection) = socket {
                let _ = connection.stream.shutdown(Shutdown::Both);
            }
        }
    }

    pub(super) fn set_timeout(&self, id: i64, ms: i64) -> Result<(), &'static str> {
        self.stream(id)?.timeout_ms.store(ms, Ordering::Relaxed);
        Ok(())
    }

    pub(super) fn write(&self, id: i64, data: &[u8]) -> Result<i64, &'static str> {
        self.stream(id)?.write(data)
    }

    pub(super) fn read_text(&self, id: i64) -> String {
        let Ok(stream) = self.stream(id) else { return String::new() };
        let start = Instant::now();
        let budget = stream.budget();
        const LIMIT: usize = 1_048_576;
        let mut buf = Vec::with_capacity(1024);
        let mut chunk = [0u8; 4096];
        let mut target = None;
        while buf.len() < target.unwrap_or(LIMIT) {
            let want = (target.unwrap_or(LIMIT) - buf.len()).min(chunk.len());
            match stream.receive(None, &mut chunk[..want], start, budget) {
                Ok(0) => break,
                Ok(n) => {
                    let previous = buf.len();
                    buf.extend_from_slice(&chunk[..n]);
                    if target.is_none() {
                        let start = previous.saturating_sub(3);
                        if let Some(end) = find_subslice(&buf[start..], b"\r\n\r\n") {
                            let end = start + end;
                            let len = String::from_utf8_lossy(&buf[..end]).lines().find_map(|line| {
                                let (key, value) = line.split_once(':')?;
                                if key.trim().eq_ignore_ascii_case("content-length") { value.trim().parse::<usize>().ok() } else { None }
                            }).unwrap_or(0);
                            target = Some((end + 4).saturating_add(len).min(LIMIT));
                        }
                    }
                }
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    }

    pub(super) fn respond(&self, conn: i64, status: i64, body: &str) {
        let reason = match status {
            200 => "OK",
            201 => "Created",
            204 => "No Content",
            400 => "Bad Request",
            404 => "Not Found",
            405 => "Method Not Allowed",
            500 => "Internal Server Error",
            _ => "OK",
        };
        let response = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = self.write(conn, response.as_bytes());
    }
}

pub(super) fn tcp_connect(handles: &TcpHandles, addr: &str) -> Val {
    let connect = || {
        if addr.is_empty() || has_ctl(addr) { return Err("invalid address"); }
        let addresses = resolve_ctx(addr, None)?;
        let socket = addresses.first().ok_or("dns resolution failed")?;
        let stream = TcpStream::connect_timeout(socket, IO_TIMEOUT).map_err(|_| "connect failed")?;
        handles.add_stream(stream).map(Val::Int)
    };
    context_result(connect())
}

fn resolve_ctx(addr: &str, ctx: Option<&Context>) -> Result<Vec<SocketAddr>, &'static str> {
    if let Some(error) = ctx.and_then(Context::error) { return Err(error); }
    if let Ok(parsed) = addr.parse() { return Ok(vec![parsed]); }
    fn resolve(addr: &str) -> Result<Vec<SocketAddr>, &'static str> {
        addr.to_socket_addrs().map(|addresses| addresses.collect()).map_err(|_| "dns resolution failed")
    }
    let Some(ctx) = ctx else { return resolve(addr) };
    let addr = addr.to_owned();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new().spawn(move || { let _ = tx.send(resolve(&addr)); })
        .map_err(|_| "dns resolution failed")?;
    loop {
        if let Some(error) = ctx.error() { return Err(error); }
        match rx.recv_timeout(Duration::from_millis(5)) {
            Ok(result) => return result,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => return Err("dns resolution failed"),
        }
    }
}

#[cfg(target_os = "linux")]
fn dial_ctx(addr: &SocketAddr, ctx: &Context, deadline: Instant) -> Result<TcpStream, &'static str> {
    use std::os::fd::{FromRawFd, OwnedFd};
    unsafe extern "C" {
        fn socket(domain: i32, kind: i32, protocol: i32) -> i32;
        fn connect(fd: i32, addr: *const u8, len: u32) -> i32;
    }
    let mut address = [0u8; 28];
    address[2..4].copy_from_slice(&addr.port().to_be_bytes());
    let (domain, len) = match addr {
        SocketAddr::V4(v4) => {
            address[4..8].copy_from_slice(&v4.ip().octets());
            (2i32, 16)
        }
        SocketAddr::V6(v6) => {
            address[4..8].copy_from_slice(&v6.flowinfo().to_be_bytes());
            address[8..24].copy_from_slice(&v6.ip().octets());
            address[24..28].copy_from_slice(&v6.scope_id().to_ne_bytes());
            (10i32, 28)
        }
    };
    address[..2].copy_from_slice(&(domain as u16).to_ne_bytes());
    let fd = unsafe { socket(domain, 1 | 0x800 | 0x80000, 0) };
    if fd < 0 { return Err("connect failed"); }
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    let connected = ctx.with_status(|error| {
        if let Some(error) = error { return Err(error); }
        let rc = unsafe { connect(fd, address.as_ptr(), len) };
        if rc == 0 { return Ok(true); }
        if std::io::Error::last_os_error().raw_os_error() == Some(115) { return Ok(false); }
        Err("connect failed")
    })?;
    let stream = TcpStream::from(owned);
    if !connected {
        loop {
            if let Some(error) = ctx.error() { return Err(error); }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() { return Err("timeout"); }
            let millis = left.as_nanos().div_ceil(1_000_000).min(5) as i32;
            let mut fds = [HttpPollFd { fd, events: 4, revents: 0 }];
            match http_poll(&mut fds, millis) {
                Ok(()) if fds[0].revents == 0 => continue,
                Ok(()) => break,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return Err("connect failed"),
            }
        }
        if let Some(error) = ctx.error() { return Err(error); }
        if !matches!(stream.take_error(), Ok(None)) { return Err("connect failed"); }
    }
    stream.set_nonblocking(false).map_err(|_| "connect failed")?;
    Ok(stream)
}

#[cfg(not(target_os = "linux"))]
fn dial_ctx(addr: &SocketAddr, ctx: &Context, deadline: Instant) -> Result<TcpStream, &'static str> {
    if let Some(error) = ctx.error() { return Err(error); }
    let timeout = deadline.saturating_duration_since(Instant::now()).max(Duration::from_millis(1));
    let stream = TcpStream::connect_timeout(addr, timeout);
    if let Some(error) = ctx.error() { return Err(error); }
    stream.map_err(|_| "connect failed")
}

fn context_budget(ctx: &Context, default: i64) -> Duration {
    let remaining = ctx.remaining();
    Duration::from_millis(if remaining >= 0 { remaining as u64 } else { default as u64 })
}

pub(super) fn tcp_connect_ctx(handles: &TcpHandles, ctx: &Context, addr: &str) -> Val {
    let connect = || {
        if let Some(error) = ctx.error() { return Err(error); }
        if addr.is_empty() || has_ctl(addr) { return Err("invalid address"); }
        let start = Instant::now();
        let until = start.checked_add(context_budget(ctx, 5000)).unwrap_or_else(|| start + Duration::from_secs(u32::MAX as u64));
        let addresses = resolve_ctx(addr, Some(ctx))?;
        let socket = addresses.first().ok_or("dns resolution failed")?;
        let stream = dial_ctx(socket, ctx, until)?;
        handles.add_stream(stream).map(Val::Int)
    };
    context_result(connect())
}

fn tcp_read(context: Option<&Context>, conn: i64, max: i64, rt: &mut RuntimeCtx) -> Result<Val, RuntimeTrap> {
    let received = (|| {
        if let Some(error) = context.and_then(Context::error) { return Err(error); }
        if max < 0 { return Err("invalid max_bytes"); }
        let stream = rt.tcp.stream(conn)?;
        if max == 0 { return Ok(Vec::new()); }
        let cap = usize::try_from(max).unwrap_or(usize::MAX).min(MAX_BODY_BYTES);
        let mut buf = vec![0u8; cap];
        let count = stream.receive(context, &mut buf, Instant::now(), stream.budget())?;
        buf.truncate(count);
        Ok(buf)
    })();
    match received {
        Ok(bytes) => {
            rt.charge_heap(bytes.len())?;
            Ok(ok_val(Val::List(Arc::new(Mutex::new(bytes.into_iter().map(Val::U8).collect())))))
        }
        Err(error) => Ok(err_val(error)),
    }
}

pub(super) fn tcp_read_ctx(ctx: &Context, conn: i64, max: i64, rt: &mut RuntimeCtx) -> Result<Val, RuntimeTrap> {
    tcp_read(Some(ctx), conn, max, rt)
}

pub(super) fn tcp_read_bytes(conn: i64, max: i64, rt: &mut RuntimeCtx) -> Result<Val, RuntimeTrap> {
    tcp_read(None, conn, max, rt)
}

pub(super) fn http_listen(addr: &str, _rt: &mut RuntimeCtx) -> Val {
    http_bind(addr, HttpConfig::default())
}

pub(super) fn http_listen_config(addr: &str, fields: [i64; 5], workers: i64) -> Val {
    if !(0..=256).contains(&workers) {
        return err_val("invalid workers");
    }
    let Some(config) = HttpConfig::new(fields, workers) else { return err_val("invalid server config") };
    http_bind(addr, config)
}

pub(super) fn http_serve_start(srv: i64, workers: i64) -> Val {
    if !(0..=256).contains(&workers) {
        return err_val("invalid workers");
    }
    let listener = tables().lock().unwrap().listeners.get(&srv).cloned();
    let Some(listener) = listener else { return err_val("invalid server handle") };
    let mut idle = listener.idle.lock().unwrap();
    if idle.closed {
        return err_val("invalid server handle");
    }
    let effective = if workers > 0 {
        workers
    } else if listener.config.workers > 0 {
        listener.config.workers
    } else {
        1
    };
    let limit = effective as usize;
    idle.limit = limit;
    idle.permits = limit.saturating_sub(idle.admitted.values().filter_map(Weak::upgrade).filter(|socket| {
        socket.slot.load(Ordering::Acquire)
    }).count());
    ok_val(Val::Int(effective))
}

fn http_bind(addr: &str, config: HttpConfig) -> Val {
    match TcpListener::bind(addr).and_then(|listener| HttpListener::new(listener, config)) {
        Ok(listener) => {
            let mut g = tables().lock().unwrap();
            let id = g.alloc_id();
            g.listeners.insert(id, Arc::new(listener));
            ok_val(Val::Int(id))
        }
        Err(_) => err_val("cannot bind address"),
    }
}

pub(super) fn http_local_port(srv: i64, _rt: &mut RuntimeCtx) -> Val {
    let listener = {
        let g = tables().lock().unwrap();
        g.listeners.get(&srv).cloned()
    };
    let Some(listener) = listener else {
        return err_val("invalid server handle");
    };
    match listener.listener.local_addr() {
        Ok(addr) => ok_val(Val::Int(addr.port() as i64)),
        Err(_) => err_val("cannot read local address"),
    }
}

fn send_http_parse_error(mut stream: &TcpStream, status: &str) {
    let reply = format!("HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
    let _ = stream.write_all(reply.as_bytes());
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Both);
}

enum HttpRequestProgress {
    Ready(i64),
    Waiting(HttpSocket),
    Closed,
}

struct HttpRequestHead {
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
    keep_alive: bool,
    http11: bool,
    deferred: bool,
    body: HttpRequestBody,
}

enum HttpRequestBody {
    Fixed(usize),
    Chunked(ChunkedRequestBody),
}

#[derive(Default)]
struct ChunkedRequestBody {
    pos: usize,
    bytes: Vec<u8>,
    state: RequestChunk,
}

#[derive(Default)]
enum RequestChunk {
    #[default]
    Size,
    Data(usize),
    End,
    Trailers(usize),
}

impl ChunkedRequestBody {
    fn parse(&mut self, buf: &mut Vec<u8>, limit: usize) -> Result<bool, (&'static str, &'static str)> {
        const INVALID: (&str, &str) = ("400 Bad Request", "invalid chunked request");
        loop {
            let data = &buf[self.pos..];
            match self.state {
                RequestChunk::Size => {
                    let Some(end) = find_subslice(data, b"\r\n") else {
                        if data.len() > 4096 { return Err(INVALID); }
                        break;
                    };
                    let line = std::str::from_utf8(&data[..end]).map_err(|_| INVALID)?;
                    let hex = line.split(';').next().unwrap_or("").trim();
                    let size = usize::from_str_radix(hex, 16).map_err(|_| INVALID)?;
                    if size > limit - self.bytes.len() {
                        return Err(("413 Payload Too Large", "request body too large"));
                    }
                    self.pos += end + 2;
                    self.state = if size == 0 { RequestChunk::Trailers(0) } else { RequestChunk::Data(size) };
                }
                RequestChunk::Data(remaining) if !data.is_empty() => {
                    let take = remaining.min(data.len());
                    self.bytes.extend_from_slice(&data[..take]);
                    self.pos += take;
                    self.state = if take == remaining { RequestChunk::End } else { RequestChunk::Data(remaining - take) };
                }
                RequestChunk::End if data.len() >= 2 => {
                    if !data.starts_with(b"\r\n") { return Err(INVALID); }
                    self.pos += 2;
                    self.state = RequestChunk::Size;
                }
                RequestChunk::Trailers(bytes) => {
                    const LARGE: (&str, &str) = ("431 Request Header Fields Too Large", "request trailers too large");
                    let Some(end) = find_subslice(data, b"\r\n") else {
                        if bytes + data.len() > MAX_HEADER_BYTES { return Err(LARGE); }
                        break;
                    };
                    let total = bytes + end + 2;
                    if total > MAX_HEADER_BYTES { return Err(LARGE); }
                    self.pos += end + 2;
                    if end == 0 { return Ok(true); }
                    self.state = RequestChunk::Trailers(total);
                }
                _ => break,
            }
        }
        if self.pos >= 4096 || self.pos == buf.len() {
            buf.drain(..self.pos);
            self.pos = 0;
        }
        Ok(false)
    }
}

fn http_read_available(mut stream: &TcpStream, buf: &mut [u8], reads: &mut u8) -> std::io::Result<Option<usize>> {
    if *reads == 0 { return Ok(None); }
    *reads -= 1;
    loop {
        match stream.read(buf) {
            Ok(n) => return Ok(Some(n)),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(None),
            Err(e) => return Err(e),
        }
    }
}

fn parse_request_head(stream: &TcpStream, raw: &[u8], header_end: usize, max_body: usize, defer_continue: bool) -> Result<HttpRequestHead, &'static str> {
    if header_end + 4 > MAX_HEADER_BYTES {
        send_http_parse_error(stream, "431 Request Header Fields Too Large");
        return Err("request headers too large");
    }
    let Ok(header_text) = std::str::from_utf8(&raw[..header_end]) else {
        send_http_parse_error(stream, "400 Bad Request");
        return Err("invalid UTF-8");
    };
    let mut lines = header_text.split("\r\n");
    let Some(req_line) = lines.next() else {
        send_http_parse_error(stream, "400 Bad Request");
        return Err("invalid http request");
    };
    let mut parts = req_line.split(' ');
    let Some(method) = parts.next() else {
        send_http_parse_error(stream, "400 Bad Request");
        return Err("invalid http request");
    };
    let Some(raw_target) = parts.next() else {
        send_http_parse_error(stream, "400 Bad Request");
        return Err("invalid http request");
    };
    let Some(version) = parts.next() else {
        send_http_parse_error(stream, "400 Bad Request");
        return Err("invalid http request");
    };
    if method.is_empty() || raw_target.is_empty() || parts.next().is_some() || !matches!(version, "HTTP/1.0" | "HTTP/1.1") {
        if version.starts_with("HTTP/") && !matches!(version, "HTTP/1.0" | "HTTP/1.1") {
            send_http_parse_error(stream, "505 HTTP Version Not Supported");
            return Err("unsupported http version");
        }
        send_http_parse_error(stream, "400 Bad Request");
        return Err("invalid http request");
    }

    if method.len() > 32 || !http_token(method) || raw_target.len() > 8192
        || raw_target.bytes().any(|b| b <= b' ' || b == 127)
    {
        send_http_parse_error(stream, "400 Bad Request");
        return Err("invalid http request");
    }
    let method = method.to_owned();
    let (path, query) = match raw_target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (raw_target.to_string(), String::new()),
    };

    let mut headers = Vec::new();
    let mut content_len: usize = 0;
    let mut has_cl = false;
    let mut has_te = false;
    let mut te_chunked = false;
    let mut te_unsupported = false;
    let mut smuggled = false;
    let mut expects_100 = false;
    let mut bad_expect = false;
    let mut host_count = 0;
    let mut wants_close = false;
    let mut wants_keep_alive = false;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            send_http_parse_error(stream, "400 Bad Request");
            return Err("invalid http header");
        };
        if headers.len() == MAX_HEADER_COUNT {
            send_http_parse_error(stream, "431 Request Header Fields Too Large");
            return Err("request headers too large");
        }
        if !http_token(k) || v.bytes().any(|b| (b < b' ' && b != b'\t') || b == 127) {
            send_http_parse_error(stream, "400 Bad Request");
            return Err("invalid http header");
        }
        let key = k.to_ascii_lowercase();
        let val = v.trim_matches([' ', '\t']).to_owned();
        if key == "content-length" {
            let cl = val.bytes().all(|b| b.is_ascii_digit()).then(|| val.parse::<usize>().ok()).flatten();
            let Some(cl) = cl else {
                send_http_parse_error(stream, "400 Bad Request");
                return Err("invalid content-length");
            };
            if has_cl && cl != content_len {
                smuggled = true;
                break;
            }
            if cl > max_body {
                send_http_parse_error(stream, "413 Payload Too Large");
                return Err("request body too large");
            }
            has_cl = true;
            content_len = cl;
        } else if key == "transfer-encoding" {
            has_te = true;
            let mut saw_token = false;
            for tok in val.split(',') {
                let t = tok.trim();
                if t.is_empty() {
                    continue;
                }
                saw_token = true;
                if t.eq_ignore_ascii_case("chunked") {
                    if te_chunked {
                        smuggled = true;
                    } else {
                        te_chunked = true;
                    }
                } else {
                    te_unsupported = true;
                }
            }
            if !saw_token {
                smuggled = true;
            }
        } else if key == "expect" {
            if val.eq_ignore_ascii_case("100-continue") {
                expects_100 = true;
            } else if !val.is_empty() {
                bad_expect = true;
            }
        } else if key == "host" {
            host_count += 1;
        } else if key == "connection" {
            wants_close |= http_header_has_token(&val, "close");
            wants_keep_alive |= http_header_has_token(&val, "keep-alive");
        }
        if has_cl && has_te {
            smuggled = true;
            break;
        }
        headers.push((key, val));
    }

    if smuggled {
        send_http_parse_error(stream, "400 Bad Request");
        return Err("smuggled request rejected");
    }
    if version == "HTTP/1.1" && host_count != 1 {
        send_http_parse_error(stream, "400 Bad Request");
        return Err("invalid http header");
    }
    if bad_expect {
        send_http_parse_error(stream, "417 Expectation Failed");
        return Err("expectation failed");
    }
    if has_te && (!te_chunked || te_unsupported) {
        send_http_parse_error(stream, "501 Not Implemented");
        return Err("transfer-encoding not supported");
    }

    let body_start = header_end + 4;
    let body_already = raw.len() > body_start;
    let wants_100 = expects_100 && version == "HTTP/1.1" && !body_already && (has_te || content_len > 0);
    let deferred = wants_100 && defer_continue;
    if wants_100 && !defer_continue {
        let mut s = stream;
        if s.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").is_err() {
            return Err("write failed");
        }
    }

    let http11 = version == "HTTP/1.1";
    let keep_alive = !wants_close && (http11 || wants_keep_alive);
    let body = if has_te { HttpRequestBody::Chunked(ChunkedRequestBody::default()) } else { HttpRequestBody::Fixed(content_len) };
    Ok(HttpRequestHead { method, path, query, headers, keep_alive, http11, deferred, body })
}

fn parse_http_conn(srv_id: i64, mut socket: HttpSocket, ignore_empty_eof: bool, defer_continue: bool) -> Result<HttpRequestProgress, &'static str> {
    let stream = &socket.transport.stream;
    let config = socket.transport.config;
    let mut tmp = [0u8; 4096];
    let mut reads = 16;
    if socket.parsing.is_none() {
        let mut scan = 0;
        let header_end = loop {
            if socket.started.elapsed() >= config.read {
                send_http_parse_error(stream, "408 Request Timeout");
                return Err("read failed");
            }
            if let Some(idx) = find_subslice(&socket.pending[scan..], b"\r\n\r\n") {
                break scan + idx;
            }
            scan = socket.pending.len().saturating_sub(3);
            if socket.pending.len() >= MAX_HEADER_BYTES {
                send_http_parse_error(stream, "431 Request Header Fields Too Large");
                return Err("request headers too large");
            }
            match http_read_available(stream, &mut tmp, &mut reads) {
                Ok(None) => return Ok(HttpRequestProgress::Waiting(socket)),
                Ok(Some(0)) => {
                    if socket.pending.is_empty() && ignore_empty_eof {
                        return Ok(HttpRequestProgress::Closed);
                    }
                    if !socket.pending.is_empty() {
                        send_http_parse_error(stream, "400 Bad Request");
                    }
                    return Err("unexpected eof");
                }
                Ok(Some(n)) => socket.pending.extend_from_slice(&tmp[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset && socket.pending.is_empty() && ignore_empty_eof => {
                    return Ok(HttpRequestProgress::Closed);
                }
                Err(_) => return Err("read failed"),
            }
        };
        socket.parsing = Some(parse_request_head(stream, &socket.pending, header_end, config.body, defer_continue)?);
        socket.pending.drain(..header_end + 4);
    }
    let head = socket.parsing.as_mut().unwrap();
    if head.deferred {
        let head = socket.parsing.take().unwrap();
        let HttpRequestHead { method, path, query, headers, keep_alive, http11, body, .. } = head;
        let deferred = DeferredBody { state: body, pending: std::mem::take(&mut socket.pending), continue_sent: false, bytes: None };
        socket.transport.dispatched.store(true, Ordering::Release);
        let mut g = tables().lock().unwrap();
        let id = g.alloc_id();
        socket.transport.lifetime.lock().unwrap().handle = Some(id);
        g.conns.insert(
            id,
            HttpConn {
                socket,
                srv_id,
                keep_alive,
                http11,
                method,
                path,
                query,
                headers: headers.into(),
                body: Arc::new(Vec::new()),
                deferred: Some(Arc::new(Mutex::new(deferred))),
                streaming: false,
                stream_suppress_body: false,
                stream_reuse: false,
                stream_busy: false,
            },
        );
        return Ok(HttpRequestProgress::Ready(id));
    }
    let body_bytes = loop {
        if socket.started.elapsed() >= config.read {
            send_http_parse_error(stream, "408 Request Timeout");
            return Err("request body timeout");
        }
        let want = match &mut head.body {
            HttpRequestBody::Fixed(len) => {
                if socket.pending.len() >= *len {
                    let pending = socket.pending.split_off(*len);
                    break std::mem::replace(&mut socket.pending, pending);
                }
                (*len - socket.pending.len()).min(tmp.len())
            }
            HttpRequestBody::Chunked(chunked) => {
                match chunked.parse(&mut socket.pending, config.body) {
                    Ok(true) => {
                        socket.pending.drain(..chunked.pos);
                        break std::mem::take(&mut chunked.bytes);
                    }
                    Ok(false) => {}
                    Err((status, message)) => {
                        send_http_parse_error(stream, status);
                        return Err(message);
                    }
                }
                tmp.len()
            }
        };
        match http_read_available(stream, &mut tmp[..want], &mut reads) {
            Ok(None) => return Ok(HttpRequestProgress::Waiting(socket)),
            Ok(Some(0)) => {
                send_http_parse_error(stream, "400 Bad Request");
                return Err("unexpected eof");
            }
            Ok(Some(n)) => socket.pending.extend_from_slice(&tmp[..n]),
            Err(_) => return Err("read failed"),
        }
    };
    let HttpRequestHead { method, path, query, headers, keep_alive, http11, .. } = socket.parsing.take().unwrap();
    stream.set_nonblocking(false).map_err(|_| "read failed")?;
    let listener = socket.transport.listener.upgrade();
    if let Some(listener) = &listener {
        let mut idle = listener.idle.lock().unwrap();
        if idle.closed || idle.draining {
            return Err(if idle.closed { "invalid server handle" } else { "server shut down" });
        }
        if !idle.acquire(&socket.transport) {
            return Err("server shut down");
        }
    }
    socket.transport.dispatched.store(true, Ordering::Release);
    let mut g = tables().lock().unwrap();
    let id = g.alloc_id();
    socket.transport.lifetime.lock().unwrap().handle = Some(id);
    g.conns.insert(
        id,
        HttpConn {
            socket,
            srv_id,
            keep_alive,
            http11,
            method,
            path,
            query,
            headers: headers.into(),
            body: Arc::new(body_bytes),
            deferred: None,
            streaming: false,
            stream_suppress_body: false,
            stream_reuse: false,
            stream_busy: false,
        },
    );
    Ok(HttpRequestProgress::Ready(id))
}

fn http_header_has_token(value: &str, token: &str) -> bool {
    value.split(',').any(|part| part.trim_matches([' ', '\t']).eq_ignore_ascii_case(token))
}

fn http_token(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

fn http_accept_next(srv: i64, timeout: Option<Duration>, skip_bad: bool) -> Result<Option<i64>, &'static str> {
    let listener = tables().lock().unwrap().listeners.get(&srv).cloned().ok_or("invalid server handle")?;
    let start = Instant::now();
    while let Some((socket, reused)) = listener.next_socket(timeout, start)? {
        let defer_continue = listener.idle.lock().unwrap().limit == 0;
        match parse_http_conn(srv, socket, reused || skip_bad || timeout.is_some(), defer_continue) {
            Ok(HttpRequestProgress::Ready(id)) => return Ok(Some(id)),
            Ok(HttpRequestProgress::Waiting(socket)) => {
                listener.park(socket, HttpSocketPhase::Parsing { reused }, false);
            }
            Ok(HttpRequestProgress::Closed) => {}
            Err(error) if !skip_bad || matches!(error, "invalid server handle" | "server shut down") => return Err(error),
            Err(_) => {}
        }
        if timeout.is_some_and(|timeout| {
            (timeout.is_zero() && !reused) || (!timeout.is_zero() && start.elapsed() >= timeout)
        }) {
            break;
        }
    }
    Ok(None)
}

pub(super) fn http_accept(srv: i64, _rt: &mut RuntimeCtx) -> Val {
    match http_accept_next(srv, None, false) {
        Ok(Some(id)) => ok_val(Val::Int(id)),
        Ok(None) => err_val("accept failed"),
        Err(err) => err_val(err),
    }
}

pub(super) fn http_accept_timeout(srv: i64, timeout_ms: i64, _rt: &mut RuntimeCtx) -> Val {
    let timeout = Duration::from_millis(timeout_ms.max(0) as u64);
    match http_accept_next(srv, Some(timeout), true) {
        Ok(Some(id)) => ok_val(Val::Some(Box::new(Val::Int(id)))),
        Ok(None) => ok_val(Val::None),
        Err(err) => err_val(err),
    }
}

pub(super) fn http_next(srv: i64) -> Val {
    match http_accept_next(srv, None, true) {
        Ok(Some(id)) => ok_val(Val::Int(id)),
        Ok(None) => err_val("accept failed"),
        Err(error) => err_val(error),
    }
}

pub(super) fn http_shutdown(srv: i64, grace: i64) -> Val {
    if grace < 0 {
        return err_val("invalid grace");
    }
    let listener = tables().lock().unwrap().listeners.get(&srv).cloned();
    let Some(listener) = listener else { return err_val("invalid server handle") };
    let start = Instant::now();
    let budget = Duration::from_millis(grace as u64);
    let mut idle = listener.idle.lock().unwrap();
    listener.stop(&mut idle, false);
    loop {
        let dispatched = idle.admitted.values().any(|socket| {
            socket.upgrade().is_some_and(|socket| socket.dispatched.load(Ordering::Acquire))
        });
        if !dispatched {
            return ok_val(Val::Bool(true));
        }
        let remaining = budget.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            listener.stop(&mut idle, true);
            drop(idle);
            tables().lock().unwrap().conns.retain(|_, conn| conn.srv_id != srv);
            return err_val("drain timeout");
        }
        drop(idle);
        std::thread::sleep(remaining.min(Duration::from_millis(2)));
        idle = listener.idle.lock().unwrap();
    }
}

fn cancelled_http_context() -> Context {
    let context = Context::default().child(None);
    context.cancel();
    context
}

pub(super) fn http_req_context(id: i64) -> Context {
    let transport = tables().lock().unwrap().conns.get(&id).map(|c| Arc::clone(&c.socket.transport));
    let Some(transport) = transport else { return cancelled_http_context() };
    let listener = transport.listener.upgrade();
    let idle = listener.as_ref().map(|listener| listener.idle.lock().unwrap());
    let mut lifetime = transport.lifetime.lock().unwrap();
    if lifetime.handle != Some(id) {
        return cancelled_http_context();
    }
    let context = lifetime.context.get_or_insert_with(|| {
        let peer = Arc::downgrade(&transport);
        Context::monitored(move || peer.upgrade().is_none_or(|peer| peer_disconnected(&peer.stream)))
    });
    if idle.is_none_or(|idle| idle.draining || idle.closed) {
        context.cancel();
    }
    context.clone()
}

#[cfg(unix)]
fn peer_disconnected(stream: &TcpStream) -> bool {
    #[cfg(target_os = "linux")]
    let events = 0x2000;
    #[cfg(not(target_os = "linux"))]
    let events = 1;
    let mut state = [HttpPollFd { fd: stream.as_raw_fd(), events, revents: 0 }];
    if http_poll(&mut state, 0).is_err() { return false; }
    let ready = state[0].revents;
    if ready & (0x2000 | 0x0010 | 0x0008 | 0x0020) != 0 { return true; }
    #[cfg(not(target_os = "linux"))]
    if ready & 1 != 0 { return stream.peek(&mut [0]).is_ok_and(|n| n == 0); }
    false
}

#[cfg(not(unix))]
fn peer_disconnected(_stream: &TcpStream) -> bool { false }

pub(super) fn http_req_method(conn: i64, _rt: &RuntimeCtx) -> Val {
    let g = tables().lock().unwrap();
    let s = g.conns.get(&conn).map(|c| c.method.as_str()).unwrap_or("");
    Val::Str(s.into())
}

pub(super) fn http_req_path(conn: i64, _rt: &RuntimeCtx) -> Val {
    let g = tables().lock().unwrap();
    let s = g.conns.get(&conn).map(|c| c.path.as_str()).unwrap_or("");
    Val::Str(s.into())
}

pub(super) fn http_req_query(conn: i64, _rt: &RuntimeCtx) -> Val {
    let g = tables().lock().unwrap();
    let s = g.conns.get(&conn).map(|c| c.query.as_str()).unwrap_or("");
    Val::Str(s.into())
}

pub(super) fn http_req_body(conn: i64, _rt: &RuntimeCtx) -> Val {
    let body = http_body_of(conn);
    Val::Str(body.as_ref().map_or_else(String::new, |body| String::from_utf8_lossy(body).into_owned()).into())
}

fn http_body_of(conn: i64) -> Option<Arc<Vec<u8>>> {
    let (deferred, transport) = {
        let g = tables().lock().unwrap();
        match g.conns.get(&conn) {
            Some(c) => match &c.deferred {
                Some(d) => (Arc::clone(d), Arc::clone(&c.socket.transport)),
                None => return Some(Arc::clone(&c.body)),
            },
            None => return None,
        }
    };
    let bytes = read_deferred_body(&deferred, &transport);
    if let Some(bytes) = &bytes {
        let mut g = tables().lock().unwrap();
        if let Some(c) = g.conns.get_mut(&conn) {
            c.body = Arc::clone(bytes);
            c.deferred = None;
        }
    }
    bytes
}

fn read_deferred_body(deferred: &Arc<Mutex<DeferredBody>>, transport: &HttpTransport) -> Option<Arc<Vec<u8>>> {
    let mut d = deferred.lock().unwrap();
    if let Some(bytes) = &d.bytes {
        return Some(Arc::clone(bytes));
    }
    let stream = transport.stream.as_ref();
    let outcome = read_deferred_locked(&mut d, transport, stream);
    let _ = stream.set_nonblocking(true);
    let body_bytes = outcome?;
    let bytes = Arc::new(body_bytes);
    d.bytes = Some(Arc::clone(&bytes));
    Some(bytes)
}
fn read_deferred_locked(d: &mut DeferredBody, transport: &HttpTransport, mut stream: &TcpStream) -> Option<Vec<u8>> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(transport.config.read));
    if !d.continue_sent {
        if http_write(transport, &[b"HTTP/1.1 100 Continue\r\n\r\n"]).is_err() {
            return None;
        }
        d.continue_sent = true;
    }
    let mut tmp = [0u8; 4096];
    let body_bytes = loop {
        {
            let DeferredBody { state, pending, .. } = &mut *d;
            match state {
                HttpRequestBody::Fixed(len) => {
                    if pending.len() >= *len {
                        let rest = pending.split_off(*len);
                        break std::mem::replace(pending, rest);
                    }
                }
                HttpRequestBody::Chunked(chunked) => {
                    match chunked.parse(pending, transport.config.body) {
                        Ok(true) => {
                            pending.drain(..chunked.pos);
                            break std::mem::take(&mut chunked.bytes);
                        }
                        Ok(false) => {}
                        Err(_) => return None,
                    }
                }
            }
        }
        let n = match stream.read(&mut tmp) {
            Ok(0) => return None,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };
        d.pending.extend_from_slice(&tmp[..n]);
    };
    Some(body_bytes)
}

pub(super) fn http_req_body_bytes(conn: i64, rt: &mut RuntimeCtx) -> Result<Val, RuntimeTrap> {
    let bytes = http_body_of(conn);
    let bytes = bytes.as_ref().map_or(&[][..], |bytes| bytes.as_slice());
    rt.charge_heap(bytes.len())?;
    let elems: Vec<Val> = bytes.iter().copied().map(Val::U8).collect();
    Ok(Val::List(Arc::new(Mutex::new(elems))))
}

pub(super) fn http_req_header(conn: i64, name: &str, _rt: &RuntimeCtx) -> Val {
    let target = name.to_ascii_lowercase();
    let g = tables().lock().unwrap();
    let s = g
        .conns
        .get(&conn)
        .and_then(|c| c.headers.iter().find(|(k, _)| *k == target).map(|(_, v)| v.as_str()))
        .unwrap_or("");
    Val::Str(s.into())
}

pub(super) fn http_req_headers(conn: i64, rt: &mut RuntimeCtx) -> Result<Val, RuntimeTrap> {
    let pairs = tables().lock().unwrap().conns.get(&conn).map(|c| Arc::clone(&c.headers));
    let pairs = pairs.as_deref().unwrap_or(&[]);
    rt.charge_heap(pairs.len().saturating_mul(64))?;
    let mut map = VmMap::new();
    for (k, v) in pairs {
        map.insert(MapKey::Str(k.as_str().into()), Val::Str(v.as_str().into()));
    }
    Ok(Val::Map(Arc::new(Mutex::new(map))))
}

pub(super) fn http_respond_text(
    conn: i64,
    status: i64,
    content_type: &str,
    body: &str,
    rt: &mut RuntimeCtx,
) -> Val {
    http_respond_bytes(conn, status, content_type, body.as_bytes(), rt)
}

pub(super) fn http_respond_bytes(
    conn: i64,
    status: i64,
    content_type: &str,
    body: &[u8],
    _rt: &mut RuntimeCtx,
) -> Val {
    if has_ctl(content_type) {
        return err_val("invalid header");
    }
    let Some(c) = http_take_request(conn) else {
        return err_val("invalid connection handle");
    };
    let is_head = c.method == "HEAD";
    let no_body_status = status == 204 || status == 304 || (100..200).contains(&status);
    let wire_body = if is_head || no_body_status { &[][..] } else { body };
    let reason = http_status_reason(status);
    let reuse = http_reusable(&c);
    let connection = if reuse { "keep-alive" } else { "close" };
    let head = if no_body_status {
        format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nConnection: {connection}\r\n\r\n"
        )
    } else {
        format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: {connection}\r\n\r\n",
            body.len()
        )
    };
    http_send_response(c, &head, wire_body, reuse)
}

pub(super) fn http_respond_with_headers(
    conn: i64,
    status: i64,
    headers: &[(String, String)],
    body: &[u8],
) -> Val {
    for (k, v) in headers {
        if !http_token(k) || has_ctl(v) {
            return err_val("invalid header");
        }
    }
    let Some(c) = http_take_request(conn) else {
        return err_val("invalid connection handle");
    };
    let is_head = c.method == "HEAD";
    let no_body_status = status == 204 || status == 304 || (100..200).contains(&status);
    let wire_body = if is_head || no_body_status { &[][..] } else { body };
    let reason = http_status_reason(status);
    let mut head = format!("HTTP/1.1 {status} {reason}\r\n");
    let mut has_conn = false;
    let explicit_close = headers.iter().any(|(key, value)| {
        key.eq_ignore_ascii_case("connection") && http_header_has_token(value, "close")
    });
    let reuse = !explicit_close && http_reusable(&c);
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("content-length") || k.eq_ignore_ascii_case("transfer-encoding") {
            continue;
        }
        if k.eq_ignore_ascii_case("connection") {
            if !reuse && !explicit_close { continue; }
            has_conn = true;
        }
        head.push_str(k);
        head.push_str(": ");
        head.push_str(v);
        head.push_str("\r\n");
    }
    if !no_body_status {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    if !has_conn {
        head.push_str(if reuse { "Connection: keep-alive\r\n" } else { "Connection: close\r\n" });
    }
    head.push_str("\r\n");
    http_send_response(c, &head, wire_body, reuse)
}

fn http_take_request(id: i64) -> Option<HttpConn> {
    let mut tables = tables().lock().unwrap();
    if tables.conns.get(&id).is_some_and(|conn| !conn.streaming) {
        tables.conns.remove(&id)
    } else {
        None
    }
}

pub(super) fn http_req_upgrade(
    id: i64,
    headers: &[(String, String)],
    tcp: &TcpHandles,
) -> Val {
    let upgrade = || {
        let mut head = String::from("HTTP/1.1 101 Switching Protocols\r\n");
        for (key, value) in headers {
            if !http_token(key) || has_ctl(value) {
                return Err("invalid header");
            }
            if key.eq_ignore_ascii_case("content-length") || key.eq_ignore_ascii_case("transfer-encoding") {
                continue;
            }
            head.push_str(key);
            head.push_str(": ");
            head.push_str(value);
            head.push_str("\r\n");
        }
        head.push_str("\r\n");
        let conn = http_take_request(id).ok_or("invalid connection handle")?;
        let HttpSocket { transport, pending, .. } = conn.socket;
        let listener = transport.listener.upgrade().ok_or("invalid server handle")?;
        {
            let mut idle = listener.idle.lock().unwrap();
            if idle.closed {
                return Err("invalid connection handle");
            }
            http_retire_request(&transport);
            idle.release(&transport);
            idle.detach(&transport);
            listener.notify(&mut idle);
        }
        http_write(&transport, &[head.as_bytes()])?;
        let connection = TcpConnection::from_stream(Arc::clone(&transport.stream), pending)?;
        tcp.add_connection(connection).map(Val::Int)
    };
    context_result(upgrade())
}

fn http_reusable(c: &HttpConn) -> bool {
    c.deferred.is_none() && c.keep_alive && c.socket.transport.listener.upgrade().is_some_and(|listener| {
        let idle = listener.idle.lock().unwrap();
        !idle.draining && !idle.closed
    })
}
fn http_send_response(c: HttpConn, head: &str, wire_body: &[u8], reuse: bool) -> Val {
    let reuse = reuse && c.deferred.is_none();
    let total = head.len() + wire_body.len();
    let result = http_write(&c.socket.transport, &[head.as_bytes(), wire_body]);
    if let Some(deferred) = &c.deferred {
        let mut d = deferred.lock().unwrap();
        d.bytes = Some(Arc::new(Vec::new()));
    }
    http_finish(c, result.is_ok() && reuse);
    match result {
        Ok(()) => ok_val(Val::Int(total as i64)),
        Err(error) => err_val(error),
    }
}

fn http_retire_request(transport: &HttpTransport) {
    let mut lifetime = transport.lifetime.lock().unwrap();
    lifetime.handle = None;
    if let Some(context) = lifetime.context.take() { context.cancel(); }
}

fn http_finish(c: HttpConn, reuse: bool) {
    let transport = Arc::clone(&c.socket.transport);
    http_retire_request(&transport);
    let listener = transport.listener.upgrade();
    let parked = reuse && transport.stream.set_nonblocking(true).is_ok()
        && listener.as_ref().is_some_and(|listener| listener.park(c.socket, HttpSocketPhase::KeepAlive, true));
    if parked {
        return;
    }
    if let Some(listener) = listener {
        let mut idle = listener.idle.lock().unwrap();
        idle.detach(&transport);
        listener.notify(&mut idle);
    }
    let _ = transport.stream.shutdown(Shutdown::Both);
}

fn http_write(socket: &HttpTransport, parts: &[&[u8]]) -> Result<(), &'static str> {
    let mut stream = socket.stream.as_ref();
    let _guard = socket.io.lock().unwrap();
    let budget = socket.config.write;
    let start = Instant::now();
    let mut offset = 0;
    let mut index = 0;
    while index < parts.len() {
        if offset == parts[index].len() {
            index += 1;
            offset = 0;
            continue;
        }
        let remaining = budget.saturating_sub(start.elapsed());
        if remaining.is_zero() { return Err("write timeout"); }
        stream.set_write_timeout(Some(remaining)).map_err(|_| "write failed")?;
        let mut buffers = [IoSlice::new(&[]); 3];
        buffers[0] = IoSlice::new(&parts[index][offset..]);
        for (buffer, part) in buffers[1..].iter_mut().zip(&parts[index + 1..]) {
            *buffer = IoSlice::new(part);
        }
        match stream.write_vectored(&buffers[..parts.len() - index]) {
            Ok(0) => return Err("write failed"),
            Ok(n) => {
                offset += n;
                while index < parts.len() && offset >= parts[index].len() {
                    offset -= parts[index].len();
                    index += 1;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return Err("write timeout"),
            Err(_) => return Err("write failed"),
        }
    }
    Ok(())
}

pub(super) fn http_stream_start(conn: i64, status: i64, content_type: &str, keep_alive: bool) -> Val {
    if has_ctl(content_type) {
        return err_val("invalid header");
    }
    let (transport, suppress_body, eligible) = {
        let mut g = tables().lock().unwrap();
        let Some(c) = g.conns.get_mut(&conn) else {
            return err_val("invalid connection handle");
        };
        if c.streaming {
            return err_val("stream already started");
        }
        let is_head = c.method == "HEAD";
        let no_body_status = status == 204 || status == 304 || (100..200).contains(&status);
        let suppress = is_head || no_body_status;
        c.streaming = true;
        c.stream_busy = true;
        c.stream_suppress_body = suppress;
        (Arc::clone(&c.socket.transport), suppress, keep_alive && c.http11 && c.keep_alive)
    };
    let reuse = eligible && transport.listener.upgrade().is_some_and(|listener| !listener.idle.lock().unwrap().draining);
    let reason = http_status_reason(status);
    let framing = if suppress_body { "" } else { "Transfer-Encoding: chunked\r\n" };
    let policy = if reuse { "keep-alive" } else { "close" };
    let head = format!("HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\n{framing}Cache-Control: no-cache\r\nConnection: {policy}\r\n\r\n");
    match http_write(&transport, &[head.as_bytes()]) {
        Ok(()) => {
            if let Some(c) = tables().lock().unwrap().conns.get_mut(&conn) {
                c.stream_reuse = reuse;
                c.stream_busy = false;
            }
            ok_val(Val::Bool(true))
        }
        Err(err) => {
            let c = tables().lock().unwrap().conns.remove(&conn);
            if let Some(c) = c { http_finish(c, false); }
            err_val(err)
        }
    }
}

pub(super) fn http_stream_write(conn: i64, chunk: &[u8], detect_disconnect: bool) -> Val {
    let (transport, suppress_body) = {
        let mut g = tables().lock().unwrap();
        let Some(c) = g.conns.get_mut(&conn) else {
            return err_val("invalid connection handle");
        };
        if !c.streaming {
            return err_val("stream not started");
        }
        if c.stream_busy { return err_val("invalid connection handle"); }
        c.stream_busy = true;
        (Arc::clone(&c.socket.transport), c.stream_suppress_body)
    };
    let outcome = if chunk.is_empty() || suppress_body {
        Ok(())
    } else if detect_disconnect && peer_disconnected(&transport.stream) {
        Err("write failed")
    } else {
        let prefix = format!("{:x}\r\n", chunk.len());
        http_write(&transport, &[prefix.as_bytes(), chunk, b"\r\n"])
    };
    match outcome {
        Ok(()) => {
            if let Some(c) = tables().lock().unwrap().conns.get_mut(&conn) { c.stream_busy = false; }
            ok_val(Val::Int(chunk.len() as i64))
        }
        Err(err) => {
            let c = tables().lock().unwrap().conns.remove(&conn);
            if let Some(c) = c { http_finish(c, false); }
            err_val(err)
        }
    }
}

pub(super) fn http_stream_end(conn: i64) {
    let c = {
        let mut g = tables().lock().unwrap();
        if g.conns.get(&conn).is_some_and(|c| !c.stream_busy) { g.conns.remove(&conn) } else { None }
    };
    if let Some(c) = c {
        let socket = &c.socket;
        let done = !c.streaming || c.stream_suppress_body || http_write(&socket.transport, &[b"0\r\n\r\n"]).is_ok();
        let stream = socket.transport.stream.as_ref();
        let reuse = c.streaming && c.stream_reuse && done
            && (!socket.pending.is_empty() || !peer_disconnected(stream)
                || stream.peek(&mut [0]).is_ok_and(|n| n > 0));
        http_finish(c, reuse);
    }
}

pub(super) fn http_close(handle: i64, _rt: &mut RuntimeCtx) {
    let (listener, conn) = {
        let mut g = tables().lock().unwrap();
        (g.listeners.remove(&handle), g.conns.remove(&handle))
    };
    if let Some(listener) = listener {
        let mut idle = listener.idle.lock().unwrap();
        idle.closed = true;
        listener.stop(&mut idle, true);
        drop(idle);
        tables().lock().unwrap().conns.retain(|_, conn| conn.srv_id != handle);
    }
    if let Some(c) = conn {
        http_finish(c, false);
    }
}

struct ParsedUrl {
    https: bool,
    host: String,
    port: u16,
    path: String,
    authority: String,
}

fn parse_http_url(url: &str) -> Result<ParsedUrl, &'static str> {
    let (https, rest, default_port) = if let Some(r) = url.strip_prefix("https://") {
        (true, r, 443u16)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r, 80u16)
    } else {
        return Err("invalid url");
    };
    if rest.is_empty() || has_ctl(rest) {
        return Err("invalid url");
    }
    let split_idx = rest.find(|c| c == '/' || c == '?');
    let (authority, path) = match split_idx {
        Some(idx) => {
            if rest.as_bytes()[idx] == b'?' {
                (&rest[..idx], format!("/{}", &rest[idx..]))
            } else {
                (&rest[..idx], rest[idx..].to_string())
            }
        }
        None => (rest, "/".to_string()),
    };
    if authority.is_empty() {
        return Err("invalid url");
    }
    let (host, port) = if authority.starts_with('[') {
        let Some(end_br) = authority.find(']') else {
            return Err("invalid url");
        };
        let h = &authority[1..end_br];
        let after = &authority[end_br + 1..];
        if after.is_empty() {
            (h, default_port)
        } else if let Some(p_str) = after.strip_prefix(':') {
            let Ok(p) = p_str.parse::<u16>() else { return Err("invalid url") };
            (h, p)
        } else {
            return Err("invalid url");
        }
    } else if let Some(idx) = authority.rfind(':') {
        let h = &authority[..idx];
        let p_str = &authority[idx + 1..];
        let Ok(p) = p_str.parse::<u16>() else { return Err("invalid url") };
        (h, p)
    } else {
        (authority, default_port)
    };
    if host.is_empty() {
        return Err("invalid url");
    }
    Ok(ParsedUrl {
        https,
        host: host.to_string(),
        port,
        path,
        authority: authority.to_string(),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HttpResponseBoundary {
    Pending,
    Complete,
    Reusable,
}

fn buffered_http_response_boundary(raw: &[u8], is_head: bool) -> HttpResponseBoundary {
    use HttpResponseBoundary::*;
    let complete = |reusable| if reusable { Reusable } else { Complete };
    let mut clean = true;
    let mut offset = 0usize;
    let mut interim_count = 0usize;
    let (header_end, status, chunked, content_len) = loop {
        let Some(rel_end) = find_subslice(&raw[offset..], b"\r\n\r\n") else {
            return Pending;
        };
        let header_end = offset + rel_end;
        let Ok(header_text) = std::str::from_utf8(&raw[offset..header_end]) else {
            return Complete;
        };
        let mut lines = header_text.split("\r\n");
        let Some(status_line) = lines.next() else {
            return Complete;
        };
        let mut parts = status_line.split(' ');
        let Some(proto) = parts.next() else { return Complete };
        let Some(status_str) = parts.next() else { return Complete };
        if !proto.starts_with("HTTP/1.") {
            return Complete;
        }
        let Ok(status) = status_str.parse::<i64>() else {
            return Complete;
        };
        let interim = (100..200).contains(&status) && status != 101;
        clean &= proto == "HTTP/1.1" && (100..=599).contains(&status);
        let mut chunked = false;
        let mut has_te = false;
        let mut content_len: Option<usize> = None;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                clean &= http_token(k) && !v.bytes().any(|b| (b < b' ' && b != b'\t') || b == 127);
                let key = k.trim();
                let val = v.trim();
                if key.eq_ignore_ascii_case("transfer-encoding") {
                    clean &= !has_te && val.eq_ignore_ascii_case("chunked");
                    has_te = true;
                    chunked |= val.to_ascii_lowercase().contains("chunked");
                } else if key.eq_ignore_ascii_case("connection") {
                    clean &= !http_header_has_token(val, "close") && !http_header_has_token(val, "upgrade");
                } else if key.eq_ignore_ascii_case("content-length") {
                    if interim {
                        clean = false;
                        continue;
                    }
                    let Ok(cl) = val.parse::<usize>() else {
                        return Complete;
                    };
                    if let Some(prev) = content_len {
                        if prev != cl {
                            return Complete;
                        }
                    }
                    clean &= val.bytes().all(|b| b.is_ascii_digit());
                    content_len = Some(cl);
                }
            } else {
                clean = false;
            }
        }
        clean &= !(has_te && content_len.is_some()) && (status != 204 || (!has_te && content_len.unwrap_or(0) == 0));
        if interim {
            clean &= !has_te && content_len.is_none();
            interim_count += 1;
            if interim_count > 16 {
                return Complete;
            }
            offset = header_end + 4;
            continue;
        }
        break (header_end, status, chunked, content_len);
    };

    clean &= status >= 200;
    let body = &raw[header_end + 4..];
    if is_head || status == 204 || status == 304 || (100..200).contains(&status) {
        return complete(clean && body.is_empty());
    }
    if chunked {
        let mut pos = 0usize;
        loop {
            let Some(rel) = find_subslice(&body[pos..], b"\r\n") else {
                return Pending;
            };
            let Ok(size_line) = std::str::from_utf8(&body[pos..pos + rel]) else {
                return Complete;
            };
            let hex_part = size_line.split(';').next().unwrap_or("").trim();
            clean &= hex_part.bytes().all(|b| b.is_ascii_hexdigit());
            let Ok(size) = usize::from_str_radix(hex_part, 16) else {
                return Complete;
            };
            pos += rel + 2;
            if size == 0 {
                loop {
                    let Some(trel) = find_subslice(&body[pos..], b"\r\n") else {
                        return Pending;
                    };
                    pos += trel + 2;
                    if trel == 0 {
                        return complete(clean && pos == body.len());
                    }
                }
            }
            if size > body.len().saturating_sub(pos) || body.len() - pos - size < 2 {
                return Pending;
            }
            if body[pos + size] != b'\r' || body[pos + size + 1] != b'\n' {
                return Complete;
            }
            pos += size + 2;
        }
    }
    if let Some(cl) = content_len {
        if body.len() >= cl {
            return complete(clean && body.len() == cl);
        }
    }
    Pending
}

fn decode_chunked(data: &[u8]) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::new();
    let mut pos = 0;
    loop {
        let Some(rel) = find_subslice(&data[pos..], b"\r\n") else {
            return Err("invalid chunked response");
        };
        let size_line = std::str::from_utf8(&data[pos..pos + rel]).map_err(|_| "invalid chunked response")?;
        let hex_part = size_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(hex_part, 16).map_err(|_| "invalid chunked response")?;
        pos += rel + 2;
        if size == 0 {
            loop {
                let Some(trel) = find_subslice(&data[pos..], b"\r\n") else {
                    return Err("invalid chunked response");
                };
                pos += trel + 2;
                if trel == 0 {
                    break;
                }
            }
            break;
        }
        if size > data.len().saturating_sub(pos)
            || data.len() - pos - size < 2
            || out.len().saturating_add(size) > MAX_BODY_BYTES
        {
            return Err("invalid chunked response");
        }
        if data[pos + size] != b'\r' || data[pos + size + 1] != b'\n' {
            return Err("invalid chunked response");
        }
        out.extend_from_slice(&data[pos..pos + size]);
        pos += size + 2;
    }
    Ok(out)
}

#[cfg(unix)]
mod tls {
    use super::StreamIoRes;
    use std::ffi::{CStr, CString, c_char, c_int, c_long, c_void};
    use std::net::TcpStream;
    use std::os::unix::io::AsRawFd;
    use std::sync::OnceLock;
    use std::time::Instant;

    type FnMethod = unsafe extern "C" fn() -> *const c_void;
    type FnCtxNew = unsafe extern "C" fn(*const c_void) -> *mut c_void;
    type FnCtxDefVerify = unsafe extern "C" fn(*mut c_void) -> c_int;
    type FnCtxSetVerify = unsafe extern "C" fn(*mut c_void, c_int, *const c_void);
    type FnCtxCtrl = unsafe extern "C" fn(*mut c_void, c_int, c_long, *mut c_void) -> c_long;
    type FnSslNew = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
    type FnSslFree = unsafe extern "C" fn(*mut c_void);
    type FnSslSetFd = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
    type FnSslCtrl = unsafe extern "C" fn(*mut c_void, c_int, c_long, *mut c_void) -> c_long;
    type FnSslSet1Host = unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int;
    type FnSslGetParam = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
    type FnParamSetIp = unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int;
    type FnParamSetFlags = unsafe extern "C" fn(*mut c_void, u32);
    const X509_CHECK_FLAG_NEVER_CHECK_SUBJECT: u32 = 0x20;
    type FnSslConnect = unsafe extern "C" fn(*mut c_void) -> c_int;
    type FnSslWrite = unsafe extern "C" fn(*mut c_void, *const c_void, c_int) -> c_int;
    type FnSslRead = unsafe extern "C" fn(*mut c_void, *mut c_void, c_int) -> c_int;
    type FnSslShutdown = unsafe extern "C" fn(*mut c_void) -> c_int;
    type FnSslGetError = unsafe extern "C" fn(*const c_void, c_int) -> c_int;
    type FnSslPending = unsafe extern "C" fn(*const c_void) -> c_int;

    struct OpenSslState {
        ctx: *mut c_void,
        ssl_new: FnSslNew,
        ssl_free: FnSslFree,
        ssl_set_fd: FnSslSetFd,
        ssl_ctrl: FnSslCtrl,
        ssl_set1_host: FnSslSet1Host,
        ssl_get0_param: FnSslGetParam,
        param_set_ip: FnParamSetIp,
        param_set_flags: FnParamSetFlags,
        ssl_connect: FnSslConnect,
        ssl_write: FnSslWrite,
        ssl_read: FnSslRead,
        ssl_shutdown: FnSslShutdown,
        ssl_get_error: FnSslGetError,
        ssl_pending: Option<FnSslPending>,
        ssl_peek: Option<FnSslRead>,
    }

    unsafe impl Sync for OpenSslState {}
    unsafe impl Send for OpenSslState {}

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PollFd {
        fd: c_int,
        events: i16,
        revents: i16,
    }

    pub const POLLIN: i16 = 0x0001;
    pub const POLLOUT: i16 = 0x0004;

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn poll(fds: *mut PollFd, nfds: usize, timeout: c_int) -> c_int;
    }

    pub fn poll_fd(fd: c_int, events: i16, deadline: Instant) -> c_int {
        loop {
            let now = Instant::now();
            if now >= deadline {
                return 0;
            }
            let rem = deadline.saturating_duration_since(now).as_millis();
            let wait_ms = if rem == 0 {
                1
            } else if rem > 60_000 {
                60_000
            } else {
                rem as c_int
            };
            let mut pfd = PollFd { fd, events, revents: 0 };
            let pr = unsafe { poll(&mut pfd, 1, wait_ms) };
            if pr < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return -1;
            }
            if pr == 0 {
                if Instant::now() >= deadline {
                    return 0;
                }
                continue;
            }
            return 1;
        }
    }

    fn load_sym(handle: *mut c_void, name: &[u8]) -> Option<*mut c_void> {
        let cs = CStr::from_bytes_with_nul(name).ok()?;
        let p = unsafe { dlsym(handle, cs.as_ptr()) };
        if p.is_null() { None } else { Some(p) }
    }

    fn state() -> Result<&'static OpenSslState, &'static str> {
        static STATE: OnceLock<Result<OpenSslState, &'static str>> = OnceLock::new();
        STATE
            .get_or_init(|| {
                let candidates: [&[u8]; 5] = [
                    b"libssl.so.3\0",
                    b"libssl.so\0",
                    b"libssl.so.1.1\0",
                    b"libssl.3.dylib\0",
                    b"libssl.dylib\0",
                ];
                let mut handle = std::ptr::null_mut();
                for lib in candidates {
                    let cs = CStr::from_bytes_with_nul(lib).unwrap();
                    let h = unsafe { dlopen(cs.as_ptr(), 1) };
                    if !h.is_null() {
                        handle = h;
                        break;
                    }
                }
                if handle.is_null() {
                    return Err("tls unavailable: libssl not found");
                }
                unsafe {
                    let Some(p_method) = load_sym(handle, b"TLS_client_method\0") else {
                        return Err("tls unavailable: libssl not found");
                    };
                    let Some(p_ctx_new) = load_sym(handle, b"SSL_CTX_new\0") else {
                        return Err("tls unavailable: libssl not found");
                    };
                    let Some(p_ctx_def) = load_sym(handle, b"SSL_CTX_set_default_verify_paths\0") else {
                        return Err("tls unavailable: libssl not found");
                    };
                    let Some(p_ctx_ver) = load_sym(handle, b"SSL_CTX_set_verify\0") else {
                        return Err("tls unavailable: libssl not found");
                    };
                    let Some(p_ssl_new) = load_sym(handle, b"SSL_new\0") else {
                        return Err("tls unavailable: libssl not found");
                    };
                    let Some(p_ssl_free) = load_sym(handle, b"SSL_free\0") else {
                        return Err("tls unavailable: libssl not found");
                    };
                    let Some(p_ssl_set_fd) = load_sym(handle, b"SSL_set_fd\0") else {
                        return Err("tls unavailable: libssl not found");
                    };
                    let Some(p_ssl_ctrl) = load_sym(handle, b"SSL_ctrl\0") else {
                        return Err("tls unavailable: libssl not found");
                    };
                    let Some(p_ssl_connect) = load_sym(handle, b"SSL_connect\0") else {
                        return Err("tls unavailable: libssl not found");
                    };
                    let Some(p_ssl_write) = load_sym(handle, b"SSL_write\0") else {
                        return Err("tls unavailable: libssl not found");
                    };
                    let Some(p_ssl_read) = load_sym(handle, b"SSL_read\0") else {
                        return Err("tls unavailable: libssl not found");
                    };
                    let Some(p_ssl_shutdown) = load_sym(handle, b"SSL_shutdown\0") else {
                        return Err("tls unavailable: libssl not found");
                    };
                    let Some(p_ssl_get_error) = load_sym(handle, b"SSL_get_error\0") else {
                        return Err("tls unavailable: libssl not found");
                    };
                    let Some(ssl_set1_host) = load_sym(handle, b"SSL_set1_host\0") else {
                        return Err("tls hostname verification unavailable");
                    };
                    let Some(ssl_get0_param) = load_sym(handle, b"SSL_get0_param\0") else {
                        return Err("tls hostname verification unavailable");
                    };
                    let Some(param_set_ip) = load_sym(handle, b"X509_VERIFY_PARAM_set1_ip_asc\0") else {
                        return Err("tls hostname verification unavailable");
                    };
                    let Some(param_set_flags) = load_sym(handle, b"X509_VERIFY_PARAM_set_hostflags\0") else {
                        return Err("tls hostname verification unavailable");
                    };
                    let tls_client_method: FnMethod = std::mem::transmute(p_method);
                    let ctx_new: FnCtxNew = std::mem::transmute(p_ctx_new);
                    let ctx_def_verify: FnCtxDefVerify = std::mem::transmute(p_ctx_def);
                    let ctx_set_verify: FnCtxSetVerify = std::mem::transmute(p_ctx_ver);
                    let ctx_ctrl: Option<FnCtxCtrl> =
                        load_sym(handle, b"SSL_CTX_ctrl\0").map(|p| std::mem::transmute(p));
                    let method = tls_client_method();
                    if method.is_null() {
                        return Err("tls init failed");
                    }
                    let ctx = ctx_new(method);
                    if ctx.is_null() {
                        return Err("tls init failed");
                    }
                    let _ = ctx_def_verify(ctx);
                    ctx_set_verify(ctx, 1, std::ptr::null());
                    if let Some(ctrl) = ctx_ctrl {
                        let _ = ctrl(ctx, 33, 0x10 | 0x4, std::ptr::null_mut());
                    }
                    Ok(OpenSslState {
                        ctx,
                        ssl_new: std::mem::transmute(p_ssl_new),
                        ssl_free: std::mem::transmute(p_ssl_free),
                        ssl_set_fd: std::mem::transmute(p_ssl_set_fd),
                        ssl_ctrl: std::mem::transmute(p_ssl_ctrl),
                        ssl_set1_host: std::mem::transmute(ssl_set1_host),
                        ssl_get0_param: std::mem::transmute(ssl_get0_param),
                        param_set_ip: std::mem::transmute(param_set_ip),
                        param_set_flags: std::mem::transmute(param_set_flags),
                        ssl_connect: std::mem::transmute(p_ssl_connect),
                        ssl_write: std::mem::transmute(p_ssl_write),
                        ssl_read: std::mem::transmute(p_ssl_read),
                        ssl_shutdown: std::mem::transmute(p_ssl_shutdown),
                        ssl_get_error: std::mem::transmute(p_ssl_get_error),
                        ssl_pending: load_sym(handle, b"SSL_pending\0").map(|p| std::mem::transmute(p)),
                        ssl_peek: load_sym(handle, b"SSL_peek\0").map(|p| std::mem::transmute(p)),
                    })
                }
            })
            .as_ref()
            .map_err(|e| *e)
    }

    pub struct TlsStream {
        ssl: *mut c_void,
        api: &'static OpenSslState,
    }

    unsafe impl Send for TlsStream {}

    impl Drop for TlsStream {
        fn drop(&mut self) {
            unsafe {
                let _ = (self.api.ssl_shutdown)(self.ssl);
                (self.api.ssl_free)(self.ssl);
            }
        }
    }

    impl TlsStream {
        pub fn clean(&self) -> bool {
            let Some(peek) = self.api.ssl_peek else { return false };
            let mut byte = 0u8;
            let n = unsafe { peek(self.ssl, (&mut byte as *mut u8).cast(), 1) };
            n <= 0 && unsafe { (self.api.ssl_get_error)(self.ssl, n) } == 2
        }

        fn new(stream: &TcpStream, host: &str) -> Result<Self, &'static str> {
            let api = state()?;
            let host_c = CString::new(host).map_err(|_| "invalid host")?;
            let ip = host.parse::<std::net::IpAddr>().is_ok();
            unsafe {
                let ssl = (api.ssl_new)(api.ctx);
                if ssl.is_null() { return Err("tls init failed"); }
                if (api.ssl_set_fd)(ssl, stream.as_raw_fd()) != 1 {
                    (api.ssl_free)(ssl);
                    return Err("tls init failed");
                }
                let param = (api.ssl_get0_param)(ssl);
                let verified = if param.is_null() {
                    false
                } else if ip {
                    (api.param_set_ip)(param, host_c.as_ptr()) == 1
                } else {
                    (api.param_set_flags)(param, X509_CHECK_FLAG_NEVER_CHECK_SUBJECT);
                    (api.ssl_ctrl)(ssl, 55, 0, host_c.as_ptr() as *mut c_void) == 1
                        && (api.ssl_set1_host)(ssl, host_c.as_ptr()) == 1
                };
                if !verified {
                    (api.ssl_free)(ssl);
                    return Err("tls hostname verify setup failed");
                }
                Ok(Self { ssl, api })
            }
        }

        pub fn connect(stream: &TcpStream, host: &str, deadline: Instant) -> Result<Self, &'static str> {
            let tls = Self::new(stream, host)?;
            let Self { api, ssl } = tls;
            unsafe {
                let fd = stream.as_raw_fd();
                loop {
                    let cr = (api.ssl_connect)(ssl);
                    if cr == 1 {
                        return Ok(tls);
                    }
                    let err = (api.ssl_get_error)(ssl, cr);
                    if err == 2 || err == 3 {
                        let pr = poll_fd(fd, if err == 2 { POLLIN } else { POLLOUT }, deadline);
                        if pr == 0 {
                            return Err("timeout");
                        }
                        if pr < 0 {
                            return Err("tls handshake failed");
                        }
                        continue;
                    }
                    if err == 5 {
                        let kind = std::io::Error::last_os_error().kind();
                        if matches!(kind, std::io::ErrorKind::Interrupted | std::io::ErrorKind::WouldBlock) {
                            let pr = poll_fd(fd, POLLIN, deadline);
                            if pr == 0 {
                                return Err("timeout");
                            }
                            if pr < 0 {
                                return Err("tls handshake failed");
                            }
                            continue;
                        }
                    }
                    if Instant::now() >= deadline {
                        return Err("timeout");
                    }
                    return Err("tls handshake failed");
                }
            }
        }

        pub fn write_all(&mut self, stream: &TcpStream, data: &[u8], deadline: Instant) -> Result<(), &'static str> {
            let fd = stream.as_raw_fd();
            let mut sent = 0usize;
            while sent < data.len() {
                let chunk = (data.len() - sent).min(16384) as c_int;
                let w = unsafe { (self.api.ssl_write)(self.ssl, data[sent..].as_ptr() as *const c_void, chunk) };
                if w > 0 {
                    sent += w as usize;
                    continue;
                }
                let err = unsafe { (self.api.ssl_get_error)(self.ssl, w) };
                if err == 2 || err == 3 {
                    let pr = poll_fd(fd, if err == 2 { POLLIN } else { POLLOUT }, deadline);
                    if pr == 0 {
                        return Err("timeout");
                    }
                    if pr < 0 {
                        return Err("write failed");
                    }
                    continue;
                }
                if err == 5 {
                    let kind = std::io::Error::last_os_error().kind();
                    if matches!(kind, std::io::ErrorKind::Interrupted | std::io::ErrorKind::WouldBlock) {
                        let pr = poll_fd(fd, POLLOUT, deadline);
                        if pr == 0 {
                            return Err("timeout");
                        }
                        if pr < 0 {
                            return Err("write failed");
                        }
                        continue;
                    }
                }
                if Instant::now() >= deadline {
                    return Err("timeout");
                }
                return Err("write failed");
            }
            Ok(())
        }

        pub fn read_some(&mut self, stream: &TcpStream, buf: &mut [u8], deadline: Instant) -> StreamIoRes {
            let fd = stream.as_raw_fd();
            loop {
                let has_pending = self.api.ssl_pending.is_some_and(|f| unsafe { f(self.ssl) > 0 });
                let r = unsafe { (self.api.ssl_read)(self.ssl, buf.as_mut_ptr() as *mut c_void, buf.len() as c_int) };
                if r > 0 {
                    return StreamIoRes::Ok(r as usize);
                }
                let err = unsafe { (self.api.ssl_get_error)(self.ssl, r) };
                if err == 6 {
                    return StreamIoRes::Eof;
                }
                if err == 2 || err == 3 {
                    if has_pending && err == 2 {
                        continue;
                    }
                    let pr = poll_fd(fd, if err == 2 { POLLIN } else { POLLOUT }, deadline);
                    if pr == 0 {
                        return StreamIoRes::Timeout;
                    }
                    if pr < 0 {
                        return StreamIoRes::Err;
                    }
                    continue;
                }
                if err == 5 {
                    if r == 0 {
                        return StreamIoRes::Eof;
                    }
                    let kind = std::io::Error::last_os_error().kind();
                    if kind == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    if kind == std::io::ErrorKind::WouldBlock {
                        let pr = poll_fd(fd, POLLIN, deadline);
                        if pr == 0 {
                            return StreamIoRes::Timeout;
                        }
                        if pr < 0 {
                            return StreamIoRes::Err;
                        }
                        continue;
                    }
                    return StreamIoRes::Err;
                }
                return StreamIoRes::Err;
            }
        }
    }

    pub fn exchange(
        context: Option<&super::Context>,
        stream: &TcpStream,
        host: &str,
        req: &[u8],
        max_resp: usize,
        deadline: Instant,
        is_head: bool,
        session: &mut Option<TlsStream>,
    ) -> Result<Vec<u8>, &'static str> {
        stream.set_nonblocking(context.is_some()).map_err(|_| "tls init failed")?;
        let wait = |err: c_int| {
            if context.is_some() {
                let until = deadline.min(Instant::now() + std::time::Duration::from_millis(5));
                let _ = poll_fd(stream.as_raw_fd(), if err == 2 { POLLIN } else { POLLOUT }, until);
            }
        };
        let tls = if let Some(tls) = session.take() {
            tls
        } else {
            let tls = TlsStream::new(stream, host)?;
            loop {
                super::apply_http_deadline(stream, deadline, context)?;
                let cr = unsafe { (tls.api.ssl_connect)(tls.ssl) };
                if cr == 1 { break; }
                let err = unsafe { (tls.api.ssl_get_error)(tls.ssl, cr) };
                if Instant::now() >= deadline { return Err("timeout"); }
                if err != 2 && err != 3 { return Err("tls handshake failed"); }
                wait(err);
            }
            tls
        };
        let ssl = tls.ssl;
        let api = tls.api;
        let mut sent = 0;
        while sent < req.len() {
            super::apply_http_deadline(stream, deadline, context)?;
            let chunk = (req.len() - sent).min(16384) as c_int;
            let n = unsafe { (api.ssl_write)(ssl, req[sent..].as_ptr().cast(), chunk) };
            if n > 0 {
                sent += n as usize;
                continue;
            }
            let err = unsafe { (api.ssl_get_error)(ssl, n) };
            if Instant::now() >= deadline {
                return Err("timeout");
            }
            if err != 2 && err != 3 {
                return Err("write failed");
            }
            wait(err);
        }
        let mut raw = Vec::new();
        let mut tmp = [0u8; 4096];
        loop {
            super::apply_http_deadline(stream, deadline, context)?;
            let n = unsafe { (api.ssl_read)(ssl, tmp.as_mut_ptr().cast(), tmp.len() as c_int) };
            if n > 0 {
                let n = n as usize;
                if raw.len() + n > max_resp {
                    return Err("response too large");
                }
                raw.extend_from_slice(&tmp[..n]);
                if super::buffered_http_response_boundary(&raw, is_head) != super::HttpResponseBoundary::Pending {
                    break;
                }
                continue;
            }
            let err = unsafe { (api.ssl_get_error)(ssl, n) };
            if n == 0 || err == 6 {
                break;
            }
            if Instant::now() >= deadline {
                return Err("timeout");
            }
            if err != 2 && err != 3 {
                return Err("read failed");
            }
            wait(err);
        }
        *session = Some(tls);
        Ok(raw)
    }
}

#[cfg(not(unix))]
mod tls {
    use super::StreamIoRes;
    use std::net::TcpStream;
    use std::time::Instant;

    pub struct TlsStream;

    impl TlsStream {
        pub fn clean(&self) -> bool { false }

        pub fn connect(_stream: &TcpStream, _host: &str, _deadline: Instant) -> Result<Self, &'static str> {
            Err("tls unavailable on this platform")
        }

        pub fn write_all(&mut self, _stream: &TcpStream, _data: &[u8], _deadline: Instant) -> Result<(), &'static str> {
            Err("tls unavailable on this platform")
        }

        pub fn read_some(&mut self, _stream: &TcpStream, _buf: &mut [u8], _deadline: Instant) -> StreamIoRes {
            StreamIoRes::Err
        }
    }

    pub fn exchange(
        _context: Option<&super::Context>,
        _stream: &TcpStream,
        _host: &str,
        _req: &[u8],
        _max_resp: usize,
        _deadline: Instant,
        _is_head: bool,
        _session: &mut Option<TlsStream>,
    ) -> Result<Vec<u8>, &'static str> {
        Err("tls unavailable on this platform")
    }
}

fn apply_deadline(stream: &TcpStream, deadline: Instant) -> Result<(), &'static str> {
    let now = Instant::now();
    if now >= deadline {
        return Err("timeout");
    }
    let rem = deadline.saturating_duration_since(now).max(Duration::from_millis(1));
    let _ = stream.set_read_timeout(Some(rem));
    let _ = stream.set_write_timeout(Some(rem));
    Ok(())
}

fn apply_http_deadline(stream: &TcpStream, deadline: Instant, context: Option<&Context>) -> Result<(), &'static str> {
    let Some(context) = context else { return apply_deadline(stream, deadline) };
    if let Some(error) = context.error() { return Err(error); }
    let now = Instant::now();
    if now >= deadline { return Err("timeout"); }
    let next = deadline.min(now + Duration::from_millis(5));
    apply_deadline(stream, next)
}

#[derive(Clone, Copy)]
pub(super) enum HttpBody<'a> {
    Text(&'a str),
    Bytes(&'a [u8]),
}

impl<'a> HttpBody<'a> {
    fn bytes(self) -> &'a [u8] {
        match self {
            Self::Text(text) => text.as_bytes(),
            Self::Bytes(bytes) => bytes,
        }
    }

    fn binary(self) -> bool {
        matches!(self, Self::Bytes(_))
    }
}

struct HttpResponseData {
    status: i64,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn execute_http_request(method: &str, url: &str, headers: &[(String, String)], body: &str, timeout_ms: i64) -> Result<HttpResponseData, &'static str> {
    execute_http_with_context(method, url, headers, HttpBody::Text(body), timeout_ms, None)
}

fn build_http_request(
    method: &str, url: &ParsedUrl, headers: &[(String, String)], body: HttpBody<'_>, streaming: bool,
) -> Result<(Vec<u8>, bool), &'static str> {
    let binary = body.binary();
    let body = body.bytes();
    let mut has_host = false;
    let mut has_length = false;
    let mut has_connection = false;
    let mut has_encoding = false;
    let mut allow_reuse = !method.eq_ignore_ascii_case("CONNECT");
    for (key, value) in headers {
        let invalid = if binary {
            !http_token(key) || value.bytes().any(|b| (b < b' ' && b != b'\t') || b == 127)
        } else {
            key.is_empty() || has_ctl(key) || key.contains(':') || has_ctl(value)
        };
        if invalid { return Err("invalid header"); }
        if key.eq_ignore_ascii_case("host") {
            has_host = true;
        } else if key.eq_ignore_ascii_case("content-length") {
            let length = value.trim_matches([' ', '\t']);
            let matches = length.bytes().all(|b| b.is_ascii_digit()) && length.parse::<usize>() == Ok(body.len());
            if binary && (has_length || !matches) { return Err("invalid content length"); }
            allow_reuse &= matches;
            has_length = true;
        } else if key.eq_ignore_ascii_case("connection") {
            has_connection = true;
            allow_reuse &= !http_header_has_token(value, "close") && !http_header_has_token(value, "upgrade");
        } else if key.eq_ignore_ascii_case("transfer-encoding") {
            if binary { return Err("invalid header"); }
            allow_reuse = false;
        } else if key.eq_ignore_ascii_case("accept-encoding") {
            has_encoding = true;
        }
    }

    let mut request = format!("{method} {} HTTP/1.1\r\n", url.path);
    if !has_host {
        request.push_str(&format!("Host: {}\r\n", url.authority));
    }
    for (key, value) in headers {
        request.push_str(key);
        request.push_str(": ");
        request.push_str(value);
        request.push_str("\r\n");
    }
    if streaming && !has_encoding {
        request.push_str("Accept-Encoding: identity\r\n");
    }
    let sends_length = !body.is_empty() || ["POST", "PUT", "PATCH"].iter().any(|m| method.eq_ignore_ascii_case(m));
    if !has_length && sends_length {
        request.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    if streaming && !has_connection {
        request.push_str("Connection: close\r\n");
    }
    request.push_str("\r\n");
    let mut request = request.into_bytes();
    request.extend_from_slice(body);
    Ok((request, allow_reuse))
}

fn validate_http_target(method: &str, url: &str, binary: bool) -> Result<(), &'static str> {
    if method.is_empty() || method.bytes().any(|b| b <= b' ' || b > b'~') || (binary && !http_token(method)) {
        return Err("invalid http method");
    }
    if binary && url.bytes().any(|b| b <= b' ' || b == 127) { return Err("invalid url"); }
    Ok(())
}

#[derive(PartialEq, Eq)]
struct HttpOrigin {
    https: bool,
    host: String,
    port: u16,
}

struct BufferedHttpConnection {
    tls: Option<tls::TlsStream>,
    stream: TcpStream,
}

impl BufferedHttpConnection {
    fn clean(&self) -> bool {
        if self.stream.set_nonblocking(true).is_err() {
            return false;
        }
        if let Some(tls) = &self.tls {
            return tls.clean();
        }
        loop {
            match self.stream.peek(&mut [0]) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return true,
                _ => return false,
            }
        }
    }
}

struct IdleHttpClient {
    origin: HttpOrigin,
    connection: BufferedHttpConnection,
    parked_at: Instant,
}

fn http_client_pool() -> &'static Mutex<VecDeque<IdleHttpClient>> {
    static POOL: OnceLock<Mutex<VecDeque<IdleHttpClient>>> = OnceLock::new();
    POOL.get_or_init(Mutex::default)
}

fn prune_http_client_pool(pool: &mut VecDeque<IdleHttpClient>) {
    while pool.front().is_some_and(|entry| entry.parked_at.elapsed() >= Duration::from_secs(60)) {
        pool.pop_front();
    }
}

fn take_http_client(origin: &HttpOrigin) -> Option<BufferedHttpConnection> {
    loop {
        let mut pool = http_client_pool().lock().unwrap();
        prune_http_client_pool(&mut pool);
        let index = pool.iter().rposition(|entry| entry.origin == *origin)?;
        let connection = pool.remove(index).unwrap().connection;
        drop(pool);
        if connection.clean() {
            return Some(connection);
        }
    }
}

fn park_http_client(origin: HttpOrigin, connection: BufferedHttpConnection) {
    let mut pool = http_client_pool().lock().unwrap();
    prune_http_client_pool(&mut pool);
    if pool.len() >= 64 {
        pool.pop_front();
    }
    pool.push_back(IdleHttpClient { origin, connection, parked_at: Instant::now() });
}

fn dial_http_client(parsed: &ParsedUrl, context: Option<&Context>, deadline: Instant) -> Result<BufferedHttpConnection, &'static str> {
    let address = if parsed.host.contains(':') {
        format!("[{}]:{}", parsed.host, parsed.port)
    } else { format!("{}:{}", parsed.host, parsed.port) };
    let addresses = resolve_ctx(&address, context)?;
    if addresses.is_empty() { return Err("dns resolution failed"); }
    for addr in addresses {
        if let Some(error) = context.and_then(Context::error) { return Err(error); }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() { return Err("timeout"); }
        let stream = match context {
            Some(ctx) => dial_ctx(&addr, ctx, deadline),
            None => TcpStream::connect_timeout(&addr, remaining).map_err(|_| "connect failed"),
        };
        match stream {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                return Ok(BufferedHttpConnection { tls: None, stream });
            }
            Err("connect failed") => continue,
            Err(error) => return Err(error),
        }
    }
    if Instant::now() >= deadline { return Err("timeout"); }
    Err("connect failed")
}

fn exchange_http_plain(
    mut stream: &TcpStream, req: &[u8], deadline: Instant, context: Option<&Context>,
    is_head: bool, retry_eof: bool,
) -> Result<Option<Vec<u8>>, &'static str> {
    stream.set_nonblocking(false).map_err(|_| "write failed")?;
    let mut sent = 0;
    while sent < req.len() {
        apply_http_deadline(stream, deadline, context)?;
        match stream.write(&req[sent..]) {
            Ok(0) if sent == 0 => return Ok(None),
            Ok(0) => return Err("write failed"),
            Ok(n) => sent += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                if context.is_some() { continue; }
                return Err("timeout");
            }
            Err(_) if Instant::now() >= deadline => return Err("timeout"),
            Err(_) if sent == 0 => return Ok(None),
            Err(_) => return Err("write failed"),
        }
    }
    let mut raw = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        apply_http_deadline(stream, deadline, context)?;
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                if raw.len() + n > MAX_HEADER_BYTES + MAX_BODY_BYTES {
                    return Err("response too large");
                }
                raw.extend_from_slice(&tmp[..n]);
                if buffered_http_response_boundary(&raw, is_head) != HttpResponseBoundary::Pending {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                if context.is_some() { continue; }
                return Err("timeout");
            }
            Err(e) if retry_eof && raw.is_empty() && e.kind() == std::io::ErrorKind::ConnectionReset => break,
            Err(_) if Instant::now() >= deadline => return Err("timeout"),
            Err(_) => return Err("read failed"),
        }
    }
    Ok(Some(raw))
}

fn execute_http_with_context(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: HttpBody<'_>,
    timeout_ms: i64,
    context: Option<&Context>,
) -> Result<HttpResponseData, &'static str> {
    let effective_ms = if timeout_ms > 0 { timeout_ms } else { DEFAULT_HTTP_TIMEOUT_MS };
    let now = Instant::now();
    if let Some(error) = context.and_then(Context::error) { return Err(error); }
    let budget = context.map_or(Duration::from_millis(effective_ms as u64), |ctx| context_budget(ctx, effective_ms));
    let deadline = now.checked_add(budget).unwrap_or_else(|| now + Duration::from_secs(u32::MAX as u64));

    validate_http_target(method, url, body.binary())?;
    let parsed = parse_http_url(url)?;
    let (req, allow_reuse) = build_http_request(method, &parsed, headers, body, false)?;

    let is_head = method.eq_ignore_ascii_case("HEAD");
    let retry_eof = body.bytes().is_empty() && (is_head || method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("OPTIONS"));
    let origin = allow_reuse.then(|| HttpOrigin {
        https: parsed.https, host: parsed.host.to_ascii_lowercase(), port: parsed.port,
    });
    let mut cached = origin.as_ref().and_then(take_http_client);
    let (raw, connection) = loop {
        let reused = cached.is_some();
        let mut connection = match cached.take() {
            Some(connection) => connection,
            None => dial_http_client(&parsed, context, deadline)?,
        };
        apply_http_deadline(&connection.stream, deadline, context)?;
        let result = if parsed.https {
            tls::exchange(context, &connection.stream, &parsed.host, &req, MAX_HEADER_BYTES + MAX_BODY_BYTES,
                deadline, is_head, &mut connection.tls).map(Some)
        } else {
            exchange_http_plain(&connection.stream, &req, deadline, context, is_head, reused && retry_eof)
        };
        match result? {
            Some(raw) if !raw.is_empty() => break (raw, connection),
            Some(_) if reused && retry_eof => continue,
            None if reused && (!body.binary() || body.bytes().is_empty()) => continue,
            Some(_) => return Err("invalid http response"),
            None => return Err("write failed"),
        }
    };

    let mut offset = 0usize;
    let mut interim_count = 0usize;
    let (header_end, status, resp_headers, chunked, content_len) = loop {
        let Some(rel_end) = find_subslice(&raw[offset..], b"\r\n\r\n") else {
            return Err("invalid http response");
        };
        let header_end = offset + rel_end;
        let Ok(header_text) = std::str::from_utf8(&raw[offset..header_end]) else {
            return Err("invalid UTF-8");
        };
        let mut lines = header_text.split("\r\n");
        let Some(status_line) = lines.next() else {
            return Err("invalid http response");
        };
        let mut parts = status_line.split(' ');
        let Some(proto) = parts.next() else { return Err("invalid http response") };
        let Some(status_str) = parts.next() else { return Err("invalid http response") };
        if !proto.starts_with("HTTP/1.") {
            return Err("invalid http response");
        }
        let Ok(status) = status_str.parse::<i64>() else {
            return Err("invalid http response");
        };
        if (100..200).contains(&status) && status != 101 {
            interim_count += 1;
            if interim_count > 16 {
                return Err("too many interim responses");
            }
            offset = header_end + 4;
            continue;
        }

        let mut resp_headers = Vec::new();
        let mut chunked = false;
        let mut content_len: Option<usize> = None;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim().to_string();
                if key == "transfer-encoding" && val.to_ascii_lowercase().contains("chunked") {
                    chunked = true;
                } else if key == "content-length" {
                    let Ok(cl) = val.parse::<usize>() else {
                        return Err("invalid http response");
                    };
                    if let Some(prev) = content_len {
                        if prev != cl {
                            return Err("invalid http response");
                        }
                    }
                    content_len = Some(cl);
                }
                resp_headers.push((key, val));
            }
        }
        break (header_end, status, resp_headers, chunked, content_len);
    };

    let raw_body = &raw[header_end + 4..];
    let no_body = method.eq_ignore_ascii_case("HEAD")
        || status == 204
        || status == 304
        || (100..200).contains(&status);
    let body_bytes = if no_body {
        Vec::new()
    } else if chunked {
        decode_chunked(raw_body)?
    } else if let Some(cl) = content_len {
        if raw_body.len() < cl {
            return Err("truncated http response");
        }
        raw_body[..cl].to_vec()
    } else {
        raw_body.to_vec()
    };

    if !body.binary() && std::str::from_utf8(&body_bytes).is_err() { return Err("invalid UTF-8"); }
    if let Some(error) = context.and_then(Context::error) { return Err(error); }
    if let Some(origin) = origin {
        if context.and_then(Context::error).is_none()
            && buffered_http_response_boundary(&raw, is_head) == HttpResponseBoundary::Reusable
            && connection.clean()
            && context.and_then(Context::error).is_none()
        {
            park_http_client(origin, connection);
        }
    }
    Ok(HttpResponseData {
        status,
        headers: resp_headers,
        body: body_bytes,
    })
}

pub(super) fn http_request_with_context(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: HttpBody<'_>,
    timeout_ms: i64,
    context: Option<&Context>,
    rt: &mut RuntimeCtx,
) -> Result<Val, RuntimeTrap> {
    match execute_http_with_context(method, url, headers, body, timeout_ms, context) {
        Ok(resp) => {
            let body_heap = if body.binary() {
                resp.body.len().saturating_mul(size_of::<Val>())
            } else {
                resp.body.len()
            };
            rt.charge_heap(body_heap.saturating_add(resp.headers.len().saturating_mul(64)))?;
            let mut hmap = VmMap::new();
            for (k, v) in resp.headers {
                hmap.insert(MapKey::Str(k.into()), Val::Str(v.into()));
            }
            let body = if body.binary() {
                Val::List(Arc::new(Mutex::new(resp.body.into_iter().map(Val::U8).collect())))
            } else {
                let text = String::from_utf8(resp.body).map_err(|_| RuntimeTrap::error("invalid UTF-8"))?;
                Val::Str(text.into())
            };
            let tup = Val::Struct(rt.fields(vec![
                Val::Int(resp.status),
                Val::Map(Arc::new(Mutex::new(hmap))),
                body,
            ])?);
            Ok(ok_val(tup))
        }
        Err(msg) => Ok(err_val(context.and_then(Context::error).unwrap_or(msg))),
    }
}

pub(super) fn http_request(
    method: &str,
    url: &str,
    content_type: Option<&str>,
    body: &str,
    rt: &mut RuntimeCtx,
) -> Result<Val, RuntimeTrap> {
    let mut hdrs = Vec::new();
    if let Some(ct) = content_type {
        hdrs.push(("Content-Type".to_string(), ct.to_string()));
    }
    match execute_http_request(method, url, &hdrs, body, DEFAULT_HTTP_TIMEOUT_MS) {
        Ok(resp) => {
            if !(200..300).contains(&resp.status) {
                return Ok(err_val(format!("http {}", resp.status)));
            }
            rt.charge_heap(resp.body.len())?;
            let text = String::from_utf8(resp.body).map_err(|_| RuntimeTrap::error("invalid UTF-8"))?;
            Ok(ok_val(Val::Str(text.into())))
        }
        Err(msg) => Ok(err_val(msg)),
    }
}

fn stream_write_all_deadline(
    tcp: &mut TcpStream,
    tls_conn: &mut Option<tls::TlsStream>,
    data: &[u8],
    deadline: Instant,
) -> Result<(), &'static str> {
    if let Some(t) = tls_conn.as_mut() {
        return t.write_all(tcp, data, deadline);
    }
    let mut sent = 0usize;
    while sent < data.len() {
        #[cfg(not(unix))]
        apply_deadline(tcp, deadline)?;
        match tcp.write(&data[sent..]) {
            Ok(0) => return Err("write failed"),
            Ok(n) => sent += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                #[cfg(unix)]
                {
                    use std::os::unix::io::AsRawFd;
                    let pr = tls::poll_fd(tcp.as_raw_fd(), tls::POLLOUT, deadline);
                    if pr == 0 {
                        return Err("timeout");
                    }
                    if pr < 0 {
                        return Err("write failed");
                    }
                    continue;
                }
                #[cfg(not(unix))]
                return Err("timeout");
            }
            Err(_) => {
                if Instant::now() >= deadline {
                    return Err("timeout");
                }
                return Err("write failed");
            }
        }
    }
    Ok(())
}

fn stream_read_some_deadline(
    tcp: &mut TcpStream,
    tls_conn: &mut Option<tls::TlsStream>,
    buf: &mut [u8],
    deadline: Instant,
) -> StreamIoRes {
    if let Some(t) = tls_conn.as_mut() {
        return t.read_some(tcp, buf, deadline);
    }
    loop {
        #[cfg(not(unix))]
        if apply_deadline(tcp, deadline).is_err() {
            return StreamIoRes::Timeout;
        }
        match tcp.read(buf) {
            Ok(0) => return StreamIoRes::Eof,
            Ok(n) => return StreamIoRes::Ok(n),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                #[cfg(unix)]
                {
                    use std::os::unix::io::AsRawFd;
                    let pr = tls::poll_fd(tcp.as_raw_fd(), tls::POLLIN, deadline);
                    if pr == 0 {
                        return StreamIoRes::Timeout;
                    }
                    if pr < 0 {
                        return StreamIoRes::Err;
                    }
                    continue;
                }
                #[cfg(not(unix))]
                return StreamIoRes::Timeout;
            }
            Err(_) => return StreamIoRes::Err,
        }
    }
}

impl HttpClientStream {
    fn fill_raw(&mut self, deadline: Instant) -> StreamIoRes {
        if self.raw_pos == self.raw.len() {
            self.raw.clear();
            self.raw_pos = 0;
        } else if self.raw_pos >= 4096 {
            self.raw.drain(..self.raw_pos);
            self.raw_pos = 0;
        }
        let mut tmp = [0u8; 4096];
        match stream_read_some_deadline(&mut self.tcp, &mut self.tls, &mut tmp, deadline) {
            StreamIoRes::Ok(n) => {
                self.raw.extend_from_slice(&tmp[..n]);
                StreamIoRes::Ok(n)
            }
            other => other,
        }
    }

    fn read_decoded(&mut self, want: usize, deadline: Instant) -> Result<Vec<u8>, &'static str> {
        if self.eof || self.framing == HttpFraming::None {
            self.eof = true;
            return Ok(Vec::new());
        }
        let res = match self.framing {
            HttpFraming::None => {
                self.eof = true;
                Ok(Vec::new())
            }
            HttpFraming::ContentLength => {
                if self.remaining == 0 {
                    self.eof = true;
                    Ok(Vec::new())
                } else {
                    if self.raw_pos == self.raw.len() {
                        match self.fill_raw(deadline) {
                            StreamIoRes::Ok(_) => {}
                            StreamIoRes::Timeout => return Err("timeout"),
                            StreamIoRes::Eof => return Err("unexpected eof"),
                            StreamIoRes::Err => return Err("read failed"),
                        }
                    }
                    let avail = self.raw.len() - self.raw_pos;
                    let take = avail.min(want).min(self.remaining);
                    let out = self.raw[self.raw_pos..self.raw_pos + take].to_vec();
                    self.raw_pos += take;
                    self.remaining -= take;
                    if self.remaining == 0 {
                        self.eof = true;
                    }
                    Ok(out)
                }
            }
            HttpFraming::Eof => {
                if self.raw_pos == self.raw.len() {
                    match self.fill_raw(deadline) {
                        StreamIoRes::Ok(_) => {}
                        StreamIoRes::Timeout => return Err("timeout"),
                        StreamIoRes::Eof => {
                            self.eof = true;
                            return Ok(Vec::new());
                        }
                        StreamIoRes::Err => return Err("read failed"),
                    }
                }
                let avail = self.raw.len() - self.raw_pos;
                let take = avail.min(want);
                let out = self.raw[self.raw_pos..self.raw_pos + take].to_vec();
                self.raw_pos += take;
                Ok(out)
            }
            HttpFraming::Chunked => {
                let mut out = Vec::new();
                loop {
                    match self.chunk_state {
                        ChunkState::Done => {
                            self.eof = true;
                            break;
                        }
                        ChunkState::SizeLine => {
                            let avail = &self.raw[self.raw_pos..];
                            let Some(rel) = find_subslice(avail, b"\r\n") else {
                                if avail.len() > 4096 {
                                    return Err("invalid chunked response");
                                }
                                if !out.is_empty() {
                                    break;
                                }
                                match self.fill_raw(deadline) {
                                    StreamIoRes::Ok(_) => continue,
                                    StreamIoRes::Timeout => return Err("timeout"),
                                    StreamIoRes::Eof => return Err("unexpected eof"),
                                    StreamIoRes::Err => return Err("read failed"),
                                }
                            };
                            let Ok(size_line) = std::str::from_utf8(&avail[..rel]) else {
                                return Err("invalid chunked response");
                            };
                            let hex_part = size_line.split(';').next().unwrap_or("").trim();
                            let Ok(chunk_sz) = usize::from_str_radix(hex_part, 16) else {
                                return Err("invalid chunked response");
                            };
                            self.raw_pos += rel + 2;
                            if chunk_sz == 0 {
                                self.chunk_state = ChunkState::Trailers;
                            } else {
                                self.chunk_rem = chunk_sz;
                                self.chunk_state = ChunkState::Data;
                            }
                        }
                        ChunkState::Data => {
                            if out.len() >= want {
                                break;
                            }
                            let avail = self.raw.len() - self.raw_pos;
                            if avail == 0 {
                                if !out.is_empty() {
                                    break;
                                }
                                match self.fill_raw(deadline) {
                                    StreamIoRes::Ok(_) => continue,
                                    StreamIoRes::Timeout => return Err("timeout"),
                                    StreamIoRes::Eof => return Err("unexpected eof"),
                                    StreamIoRes::Err => return Err("read failed"),
                                }
                            }
                            let take = avail.min(self.chunk_rem).min(want - out.len());
                            out.extend_from_slice(&self.raw[self.raw_pos..self.raw_pos + take]);
                            self.raw_pos += take;
                            self.chunk_rem -= take;
                            if self.chunk_rem == 0 {
                                self.chunk_state = ChunkState::DataCrlf;
                            }
                        }
                        ChunkState::DataCrlf => {
                            let avail = self.raw.len() - self.raw_pos;
                            if avail < 2 {
                                if !out.is_empty() {
                                    break;
                                }
                                match self.fill_raw(deadline) {
                                    StreamIoRes::Ok(_) => continue,
                                    StreamIoRes::Timeout => return Err("timeout"),
                                    StreamIoRes::Eof => return Err("unexpected eof"),
                                    StreamIoRes::Err => return Err("read failed"),
                                }
                            }
                            if self.raw[self.raw_pos] != b'\r' || self.raw[self.raw_pos + 1] != b'\n' {
                                return Err("invalid chunked response");
                            }
                            self.raw_pos += 2;
                            self.chunk_state = ChunkState::SizeLine;
                        }
                        ChunkState::Trailers => {
                            let avail = &self.raw[self.raw_pos..];
                            let Some(rel) = find_subslice(avail, b"\r\n") else {
                                if avail.len() > MAX_HEADER_BYTES {
                                    return Err("invalid chunked response");
                                }
                                if !out.is_empty() {
                                    break;
                                }
                                match self.fill_raw(deadline) {
                                    StreamIoRes::Ok(_) => continue,
                                    StreamIoRes::Timeout => return Err("timeout"),
                                    StreamIoRes::Eof => {
                                        if self.raw_pos == self.raw.len() {
                                            self.chunk_state = ChunkState::Done;
                                            self.eof = true;
                                            break;
                                        }
                                        return Err("unexpected eof");
                                    }
                                    StreamIoRes::Err => return Err("read failed"),
                                }
                            };
                            self.raw_pos += rel + 2;
                            if rel == 0 {
                                self.chunk_state = ChunkState::Done;
                                self.eof = true;
                                break;
                            }
                        }
                    }
                }
                Ok(out)
            }
        };
        if self.raw_pos == self.raw.len() {
            self.raw.clear();
            self.raw_pos = 0;
        }
        res
    }
}

fn alloc_client_handle(st: HttpClientStream) -> i64 {
    let mut g = tables().lock().unwrap();
    let arc = Arc::new(Mutex::new(st));
    for (idx, slot) in g.client_streams.iter_mut().enumerate() {
        if slot.stream.is_none() && slot.epoch < 0x2000_0000 {
            slot.stream = Some(arc);
            return ((slot.epoch as i64) << 32) | ((idx + 1) as i64);
        }
    }
    let idx = g.client_streams.len();
    g.client_streams.push(ClientStreamSlot { epoch: 1, stream: Some(arc) });
    (1i64 << 32) | ((idx + 1) as i64)
}

fn get_client_stream(handle: i64) -> Option<Arc<Mutex<HttpClientStream>>> {
    if handle <= 0 {
        return None;
    }
    let low = (handle as u64) & 0xffff_ffff;
    let epoch = ((handle as u64) >> 32) as u32;
    if low == 0 || epoch == 0 {
        return None;
    }
    let idx = (low - 1) as usize;
    let g = tables().lock().unwrap();
    let slot = g.client_streams.get(idx)?;
    if slot.epoch != epoch {
        return None;
    }
    slot.stream.clone()
}

pub(super) fn http_client_close(handle: i64) {
    if handle <= 0 {
        return;
    }
    let low = (handle as u64) & 0xffff_ffff;
    let epoch = ((handle as u64) >> 32) as u32;
    if low == 0 || epoch == 0 {
        return;
    }
    let idx = (low - 1) as usize;
    let taken = {
        let mut g = tables().lock().unwrap();
        if let Some(slot) = g.client_streams.get_mut(idx) {
            if slot.epoch == epoch && slot.stream.is_some() {
                slot.epoch += 1;
                slot.stream.take()
            } else {
                None
            }
        } else {
            None
        }
    };
    drop(taken);
}

fn execute_http_client_open(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: HttpBody<'_>,
    timeout_ms: i64,
) -> Result<(i64, i64, Vec<(String, String)>), &'static str> {
    let effective_ms = if timeout_ms > 0 { timeout_ms } else { DEFAULT_HTTP_TIMEOUT_MS };
    let deadline = Instant::now() + Duration::from_millis(effective_ms as u64);

    validate_http_target(method, url, body.binary())?;
    let parsed = parse_http_url(url)?;
    let (req, _) = build_http_request(method, &parsed, headers, body, true)?;
    let Ok(addrs) = (parsed.host.as_str(), parsed.port).to_socket_addrs() else {
        return Err("dns resolution failed");
    };
    let addr_list: Vec<_> = addrs.collect();
    if addr_list.is_empty() {
        return Err("dns resolution failed");
    }
    let mut connected_stream = None;
    for sock_addr in addr_list {
        let now = Instant::now();
        if now >= deadline {
            return Err("timeout");
        }
        let rem = deadline.saturating_duration_since(now).max(Duration::from_millis(1));
        if let Ok(s) = TcpStream::connect_timeout(&sock_addr, rem) {
            connected_stream = Some(s);
            break;
        }
        if Instant::now() >= deadline {
            return Err("timeout");
        }
    }
    let Some(mut tcp) = connected_stream else {
        return Err("connect failed");
    };
    let _ = tcp.set_nodelay(true);
    #[cfg(unix)]
    if tcp.set_nonblocking(true).is_err() {
        return Err("connect failed");
    }

    let mut tls_conn = if parsed.https {
        Some(tls::TlsStream::connect(&tcp, &parsed.host, deadline)?)
    } else {
        None
    };

    stream_write_all_deadline(&mut tcp, &mut tls_conn, &req, deadline)?;

    let mut raw = Vec::new();
    let mut tmp = [0u8; 4096];
    let mut interim_count = 0usize;
    let (header_end, status, resp_headers, chunked, content_len) = loop {
        let header_end = loop {
            if let Some(idx) = find_subslice(&raw, b"\r\n\r\n") {
                break idx;
            }
            if raw.len() >= MAX_HEADER_BYTES {
                return Err("response headers too large");
            }
            match stream_read_some_deadline(&mut tcp, &mut tls_conn, &mut tmp, deadline) {
                StreamIoRes::Ok(n) => raw.extend_from_slice(&tmp[..n]),
                StreamIoRes::Timeout => return Err("timeout"),
                StreamIoRes::Eof => return Err("invalid http response"),
                StreamIoRes::Err => return Err("read failed"),
            }
        };

        let Ok(header_text) = std::str::from_utf8(&raw[..header_end]) else {
            return Err("invalid UTF-8");
        };
        let mut lines = header_text.split("\r\n");
        let Some(status_line) = lines.next() else {
            return Err("invalid http response");
        };
        let mut parts = status_line.split(' ');
        let Some(proto) = parts.next() else { return Err("invalid http response") };
        let Some(status_str) = parts.next() else { return Err("invalid http response") };
        if !proto.starts_with("HTTP/1.") {
            return Err("invalid http response");
        }
        let Ok(status) = status_str.parse::<i64>() else {
            return Err("invalid http response");
        };
        if (100..200).contains(&status) && status != 101 {
            interim_count += 1;
            if interim_count > 16 {
                return Err("too many interim responses");
            }
            raw.drain(..header_end + 4);
            continue;
        }

        let mut resp_headers = Vec::new();
        let mut chunked = false;
        let mut content_len: Option<usize> = None;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim().to_string();
                if key == "transfer-encoding" && val.to_ascii_lowercase().contains("chunked") {
                    chunked = true;
                } else if key == "content-length" {
                    let Ok(cl) = val.parse::<usize>() else {
                        return Err("invalid http response");
                    };
                    if let Some(prev) = content_len {
                        if prev != cl {
                            return Err("invalid http response");
                        }
                    }
                    content_len = Some(cl);
                }
                resp_headers.push((key, val));
            }
        }
        break (header_end, status, resp_headers, chunked, content_len);
    };

    let body_start = header_end + 4;
    let mut body_prefix = raw.split_off(body_start);
    let (framing, remaining, eof) =
        if method.eq_ignore_ascii_case("HEAD") || status == 204 || status == 304 || (100..200).contains(&status) {
            body_prefix.clear();
            (HttpFraming::None, 0, true)
        } else if chunked {
            (HttpFraming::Chunked, 0, false)
        } else if let Some(cl) = content_len {
            (HttpFraming::ContentLength, cl, cl == 0)
        } else {
            (HttpFraming::Eof, 0, false)
        };

    let handle = alloc_client_handle(HttpClientStream {
        tcp,
        tls: tls_conn,
        framing,
        remaining,
        chunk_state: ChunkState::SizeLine,
        chunk_rem: 0,
        eof,
        raw: body_prefix,
        raw_pos: 0,
    });
    Ok((handle, status, resp_headers))
}

pub(super) fn http_client_open(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: HttpBody<'_>,
    timeout_ms: i64,
    rt: &mut RuntimeCtx,
) -> Result<Val, RuntimeTrap> {
    match execute_http_client_open(method, url, headers, body, timeout_ms) {
        Ok((handle, status, resp_headers)) => {
            let build = || -> Result<Val, RuntimeTrap> {
                rt.charge_heap(resp_headers.len().saturating_mul(64))?;
                let mut hmap = VmMap::new();
                for (k, v) in resp_headers {
                    hmap.insert(MapKey::Str(k.into()), Val::Str(v.into()));
                }
                let tup = Val::Struct(rt.fields(vec![
                    Val::Int(handle),
                    Val::Int(status),
                    Val::Map(Arc::new(Mutex::new(hmap))),
                ])?);
                Ok(ok_val(tup))
            };
            let result = build();
            if result.is_err() { http_client_close(handle); }
            result
        }
        Err(msg) => Ok(err_val(msg)),
    }
}

pub(super) fn http_client_read(
    handle: i64,
    max_bytes: i64,
    timeout_ms: i64,
    rt: &mut RuntimeCtx,
) -> Result<Val, RuntimeTrap> {
    let want = if max_bytes <= 0 {
        HTTP_CLIENT_DEFAULT_READ_BYTES
    } else {
        (max_bytes as usize).min(HTTP_CLIENT_MAX_READ_BYTES)
    };
    let effective_ms = if timeout_ms > 0 { timeout_ms } else { DEFAULT_HTTP_TIMEOUT_MS };
    let deadline = Instant::now() + Duration::from_millis(effective_ms as u64);

    let Some(stream) = get_client_stream(handle) else {
        return Ok(err_val("invalid stream handle"));
    };
    let bytes = {
        let mut st = stream.lock().unwrap();
        match st.read_decoded(want, deadline) {
            Ok(b) => b,
            Err(e) => return Ok(err_val(e)),
        }
    };
    rt.charge_heap(bytes.len())?;
    let elems: Vec<Val> = bytes.into_iter().map(Val::U8).collect();
    Ok(ok_val(Val::List(Arc::new(Mutex::new(elems)))))
}

#[cfg(test)]
mod http_framing_tests {
    use super::*;

    fn spawn_raw_server(response: Vec<u8>) -> (u16, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let mut req = Vec::new();
                let mut buf = [0u8; 1024];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => req.extend_from_slice(&buf[..n]),
                    }
                }
                let _ = s.write_all(&response);
                let _ = s.flush();
                let _ = s.shutdown(Shutdown::Write);
            }
        });
        (port, handle)
    }

    #[test]
    fn client_rejects_truncated_and_handles_interim_1xx() {
        let (p1, h1) = spawn_raw_server(
            b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\n123".to_vec(),
        );
        let r1 = execute_http_request("GET", &format!("http://127.0.0.1:{p1}/"), &[], "", 2000);
        assert_eq!(r1.err(), Some("truncated http response"));
        h1.join().unwrap();

        let (p2, h2) = spawn_raw_server(
            b"HTTP/1.1 103 Early Hints\r\nLink: </a.css>; rel=preload\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\n1234567".to_vec(),
        );
        let r2 = execute_http_request("GET", &format!("http://127.0.0.1:{p2}/"), &[], "", 2000).unwrap();
        assert_eq!(r2.status, 200);
        assert_eq!(r2.body, b"1234567");
        h2.join().unwrap();

        let (p3, h3) = spawn_raw_server(
            b"HTTP/1.1 103 Early Hints\r\nLink: </a.css>; rel=preload\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\n123".to_vec(),
        );
        let (sh, st, _) = execute_http_client_open("GET", &format!("http://127.0.0.1:{p3}/"), &[], HttpBody::Text(""), 2000).unwrap();
        assert_eq!(st, 200);
        let stream = get_client_stream(sh).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let first = stream.lock().unwrap().read_decoded(1024, deadline).unwrap();
        assert_eq!(first, b"123");
        let second = stream.lock().unwrap().read_decoded(1024, deadline);
        assert_eq!(second.err(), Some("unexpected eof"));
        http_client_close(sh);
        h3.join().unwrap();

        let (p4, h4) = spawn_raw_server(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n3\r\n123\r\n0\r\n".to_vec(),
        );
        let r4 = execute_http_request("GET", &format!("http://127.0.0.1:{p4}/"), &[], "", 2000);
        assert_eq!(r4.err(), Some("invalid chunked response"));
        h4.join().unwrap();

        let (p5, h5) = spawn_raw_server(
            b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n".to_vec(),
        );
        let r5 = execute_http_request("GET", &format!("http://127.0.0.1:{p5}/"), &[], "", 2000).unwrap();
        assert_eq!(r5.status, 204);
        assert_eq!(r5.body, b"");
        h5.join().unwrap();
    }

    #[test]
    fn server_decodes_chunked_expect_100_and_204_headers() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut rt = RuntimeCtx::new_host();
            for _ in 0..5 {
                let (stream, _) = listener.accept().unwrap();
                if let Ok(HttpRequestProgress::Ready(id)) = parse_http_conn(0, HttpSocket::new(stream), false, true) {
                    let path = match http_req_path(id, &rt) {
                        Val::Str(s) => s.to_string(),
                        _ => String::new(),
                    };
                    if path == "/empty" {
                        let _ = http_respond_bytes(id, 204, "text/plain", b"", &mut rt);
                    } else if path == "/head" {
                        let _ = http_respond_bytes(id, 200, "text/plain", b"hello", &mut rt);
                    } else {
                        let body = match http_req_body(id, &rt) {
                            Val::Str(s) => s.to_string().into_bytes(),
                            _ => Vec::new(),
                        };
                        let _ = http_respond_bytes(id, 200, "application/octet-stream", &body, &mut rt);
                    }
                }
            }
        });

        let mut c1 = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c1.write_all(b"POST /echo HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n3;ext=1\r\none\r\n3\r\ntwo\r\n0\r\nX-Trail: ok\r\n\r\n").unwrap();
        let mut out1 = Vec::new();
        c1.read_to_end(&mut out1).unwrap();
        assert!(out1.ends_with(b"\r\n\r\nonetwo"));

        let mut c2 = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c2.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        c2.write_all(b"POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\nExpect: 100-continue\r\n\r\n").unwrap();
        let mut interim = [0u8; 64];
        let n = c2.read(&mut interim).unwrap();
        assert_eq!(&interim[..n], b"HTTP/1.1 100 Continue\r\n\r\n");
        c2.write_all(b"hello").unwrap();
        let mut out2 = Vec::new();
        c2.read_to_end(&mut out2).unwrap();
        assert!(out2.ends_with(b"\r\n\r\nhello"));

        let mut c3 = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c3.write_all(b"GET /empty HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
        let mut out3 = String::new();
        c3.read_to_string(&mut out3).unwrap();
        assert!(out3.starts_with("HTTP/1.1 204 No Content\r\n"));
        assert!(!out3.to_ascii_lowercase().contains("content-length"));

        let mut c4 = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c4.write_all(b"HEAD /head HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
        let mut out4 = String::new();
        c4.read_to_string(&mut out4).unwrap();
        assert!(out4.contains("Content-Length: 5\r\n"));
        assert!(out4.ends_with("\r\n\r\n"));

        let mut c5 = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c5.write_all(b"POST /echo HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: gzip\r\n\r\n").unwrap();
        let mut out5 = String::new();
        c5.read_to_string(&mut out5).unwrap();
        assert!(out5.starts_with("HTTP/1.1 501 Not Implemented\r\n"));

        server.join().unwrap();
    }
}
