use crate::common::{Engine, Project, Running, exact};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub const IO: Duration = Duration::from_secs(4);
pub const STOCK: &str = include_str!("stock.mg");
pub type Socket = BufReader<TcpStream>;

pub fn local(port: u16) -> SocketAddr {
    assert_ne!(port, 0);
    (Ipv4Addr::LOCALHOST, port).into()
}

pub fn socket(stream: TcpStream) -> Socket {
    stream.set_nodelay(true).unwrap();
    stream.set_read_timeout(Some(IO)).unwrap();
    stream.set_write_timeout(Some(IO)).unwrap();
    BufReader::new(stream)
}

pub fn connect(addr: SocketAddr) -> Socket {
    socket(TcpStream::connect_timeout(&addr, IO).unwrap())
}

pub fn send(s: &mut Socket, bytes: impl AsRef<[u8]>) {
    s.get_mut().write_all(bytes.as_ref()).unwrap();
}

pub fn get(s: &mut Socket, path: &str) {
    send(s, format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n"));
}

pub fn post(s: &mut Socket, path: &str, data: &[u8]) {
    let mut request = format!(
        "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n", data.len()
    ).into_bytes();
    request.extend_from_slice(data);
    send(s, request);
}

pub fn eof(s: &mut Socket) {
    assert_eq!(s.read(&mut [0]).unwrap(), 0, "expected clean EOF");
}

pub fn line(s: &mut Socket) -> String {
    let mut buf = String::new();
    s.take(65_537).read_line(&mut buf).unwrap();
    assert!(buf.ends_with("\r\n") && buf.len() <= 65_536, "{buf:?}");
    buf.truncate(buf.len() - 2);
    buf
}

#[derive(Debug)]
pub struct Head {
    pub len: Option<usize>,
    pub chunked: bool,
}

pub fn head(s: &mut Socket, status: u16, policy: &str) -> Head {
    let status_line = line(s);
    assert!(status_line.starts_with(&format!("HTTP/1.1 {status} ")), "{status_line:?}");
    let mut len = None;
    let mut connection = false;
    let mut chunked = false;
    for _ in 0..=100 {
        let field = line(s);
        if field.is_empty() {
            assert!(connection, "missing Connection");
            assert_ne!(len.is_some(), chunked, "ambiguous or absent response framing");
            return Head { len, chunked };
        }
        let (key, value) = field.split_once(':').unwrap();
        let value = value.trim();
        if key.eq_ignore_ascii_case("Content-Length") {
            assert!(len.replace(value.parse::<usize>().unwrap()).is_none());
        } else if key.eq_ignore_ascii_case("Connection") {
            assert!(!connection && value.eq_ignore_ascii_case(policy), "{field}");
            connection = true;
        } else if key.eq_ignore_ascii_case("Transfer-Encoding") {
            assert!(!chunked && value.eq_ignore_ascii_case("chunked"), "{field}");
            chunked = true;
        }
    }
    panic!("too many headers")
}

pub fn expect(s: &mut Socket, status: u16, policy: &str, expected: &[u8]) {
    assert_eq!(head(s, status, policy).len, Some(expected.len()));
    let mut actual = vec![0; expected.len()];
    s.read_exact(&mut actual).unwrap();
    assert_eq!(actual, expected);
}

pub fn ok(s: &mut Socket, body: &[u8]) {
    expect(s, 200, "keep-alive", body);
}

pub fn wait_file(p: &Project, child: &mut Running, name: &str, limit: Duration) -> String {
    let start = Instant::now();
    loop {
        if let Ok(value) = fs::read_to_string(p.0.join(name)) {
            return value;
        }
        assert!(!child.done(), "child exited before publishing {name}");
        assert!(start.elapsed() < limit, "no {name} within {limit:?}");
        thread::sleep(Duration::from_millis(2));
    }
}

pub fn finish(engine: Engine, mut child: Running, limit: Duration, stdout: &str) {
    let start = Instant::now();
    while !child.done() {
        assert!(start.elapsed() < limit, "{engine:?} failed to exit within {limit:?}");
        thread::sleep(Duration::from_millis(2));
    }
    exact(engine, &child.finish(), 0, stdout, "");
}

#[cfg(target_os = "linux")]
pub fn kib(pid: u32, metric: &str) -> u64 {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let row = status.lines().find_map(|s| s.strip_prefix(&format!("{metric}:"))).unwrap();
    let n = row.trim().strip_suffix(" kB").unwrap().trim().parse::<u64>().unwrap();
    assert!(n > 0, "{metric} missing or zero");
    n
}

pub struct Stock {
    child: Child,
    pub addr: SocketAddr,
}

impl Stock {
    pub fn start(p: &Project) -> Self {
        let mut cmd = p.prepare(Engine::Release).unwrap();
        cmd.env_remove("MAGIC_THREADS")
            .stdin(Stdio::null())
            .stdout(File::create(p.0.join("stdout")).unwrap())
            .stderr(File::create(p.0.join("stderr")).unwrap());
        let mut app = Self { child: cmd.spawn().unwrap(), addr: (Ipv4Addr::LOCALHOST, 0).into() };
        let start = Instant::now();
        loop {
            let output = fs::read_to_string(p.0.join("stdout")).unwrap();
            if let Some((port, _)) = output.split_once('\n') {
                app.addr = local(port.parse().unwrap());
                return app;
            }
            assert!(app.child.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(12),
                    "stock failed to start: {:?}", fs::read_to_string(p.0.join("stderr")));
            thread::sleep(Duration::from_millis(2));
        }
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn stop(mut self, p: &Project) {
        assert!(self.child.try_wait().unwrap().is_none());
        #[cfg(unix)]
        {
            assert!(Command::new("kill").arg("-TERM").arg(self.id().to_string()).status().unwrap().success());
            let start = Instant::now();
            while self.child.try_wait().unwrap().is_none() {
                assert!(start.elapsed() < IO, "stock did not stop after SIGTERM");
                thread::sleep(Duration::from_millis(5));
            }
            assert!(self.child.wait().unwrap().success());
            assert!(fs::read_to_string(p.0.join("stdout")).unwrap().lines().nth(1)
                .is_some_and(|s| s.starts_with("accepted ")));
        }
        assert_eq!(fs::read_to_string(p.0.join("stderr")).unwrap(), "");
    }
}

impl Drop for Stock {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
