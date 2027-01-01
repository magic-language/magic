pub mod common;
pub mod support;

use common::{HOSTS, Project, Running, accepts, rejects};
use std::io::{ErrorKind, Read};
use std::net::{SocketAddr, TcpListener};
use std::thread;
use std::time::{Duration, Instant};
use support::*;

const PROXY: &str = r#"
import std/http as http

fn forward(c: i64, url: str) -> Result<bool, str> needs { net } {
    let upstream = http.open_stream("GET", url, {}, "", 5000)?
    defer upstream.close()
    assert upstream.status == 206
    START
    while true {
        let data = upstream.read_chunk(512, 5000)?
        if data.is_empty() { break }
        WRITE
    }
    FINISH
    return Ok(true)
}

fn serve() -> Result<bool, str> needs { net, fs, io } {
    let argv = args()?
    let srv = http.listen("127.0.0.1:0")?
    defer http.close(srv)
    fs_write_atomic("port", str_to_bytes(to_str(http.local_port(srv)?)))?
    let mut n = 0
    while true {
        let req = http.accept(srv)?
        if req.path == "/done" {
            req.respond_text(200, "healthy")?
            break
        }
        let complete = forward(req.conn, argv[0])?
        assert complete == (req.path != "/abort")
        fs_write_atomic("done" + to_str(n), str_to_bytes("yes"))?
        n += 1
    }
    return Ok(true)
}

fn main() needs { net, fs, io } { assert serve() == Ok(true) }
"#;

fn proxy(binary: bool) -> String {
    let (start, write, end) = if binary {
        (
            r#"assert http_stream_start_keep_alive(c, upstream.status, "application/octet-stream")?
    assert http_stream_write_bytes(c, [])? == 0"#,
            r#"match http_stream_write_bytes(c, data) {
            Ok(n) { assert n == data.len() }
            Err(_) {
                assert http_stream_write_bytes(c, [1]).is_err()
                return Ok(false)
            }
        }"#,
            "http_stream_finish(c)",
        )
    } else {
        (
            r#"assert http_stream_start(c, upstream.status, "text/plain")?"#,
            "assert http_stream_write(c, bytes_to_str(data)?)? == data.len()",
            "http_stream_end(c)",
        )
    };
    PROXY.replace("START", start).replace("WRITE", write).replace("FINISH", end)
}

fn upstream(listener: &TcpListener, child: &mut Running) -> Socket {
    let start = Instant::now();
    let mut s = loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                break socket(stream);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                assert!(!child.done() && start.elapsed() < IO, "proxy did not open upstream");
                thread::sleep(Duration::from_millis(2));
            }
            Err(e) => panic!("{e}"),
        }
    };
    assert_eq!(line(&mut s), "GET /data HTTP/1.1");
    while !line(&mut s).is_empty() {}
    send(&mut s, "HTTP/1.1 206 Partial Content\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n");
    s
}

fn chunk(s: &mut Socket, payload: &[u8]) {
    let mut wire = format!("{:x}\r\n", payload.len()).into_bytes();
    wire.extend_from_slice(payload);
    wire.extend_from_slice(b"\r\n");
    send(s, wire);
}

fn receive(s: &mut Socket, expected: &[u8]) {
    let mut body = Vec::new();
    while body.len() < expected.len() {
        let n = usize::from_str_radix(&line(s), 16).unwrap();
        assert!(n > 0 && n <= expected.len() - body.len());
        let start = body.len();
        body.resize(start + n, 0);
        s.read_exact(&mut body[start..]).unwrap();
        assert_eq!(line(s), "");
    }
    assert_eq!(body, expected);
}

#[cfg(target_os = "linux")]
fn sockets(child: &Running) -> usize {
    std::fs::read_dir(format!("/proc/{}/fd", child.id())).unwrap()
        .flatten().filter_map(|fd| std::fs::read_link(fd.path()).ok())
        .filter(|path| path.to_string_lossy().starts_with("socket:[")).count()
}

fn exercise(binary: bool, aborts: usize) {
    let source = proxy(binary);
    accepts(&source);
    for engine in HOSTS {
        let p = Project::new(&source);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http:{0}{0}{1}/data", '/', listener.local_addr().unwrap());
        let mut cmd = p.prepare(engine).unwrap();
        let mut child = Running::start(cmd.arg(url), b"");
        let addr: SocketAddr = local(wait_file(&p, &mut child, "port", IO).parse().unwrap());
        #[cfg(target_os = "linux")]
        let baseline = sockets(&child);
        for i in 0..aborts {
            let mut down = connect(addr);
            get(&mut down, "/abort");
            let mut up = upstream(&listener, &mut child);
            assert!(head(&mut down, 206, "keep-alive").chunked);
            chunk(&mut up, b"first");
            receive(&mut down, b"first");
            drop(down);
            chunk(&mut up, &[0xff; 16384]);
            wait_file(&p, &mut child, &format!("done{i}"), IO);
            match up.read(&mut [0]) {
                Ok(0) => {}
                Err(e) if e.kind() == ErrorKind::ConnectionReset => {}
                other => panic!("upstream still open after abort: {other:?}"),
            }
        }
        #[cfg(target_os = "linux")]
        if aborts > 0 {
            assert_eq!(sockets(&child), baseline, "{engine:?} leaked sockets");
        }
        let mut down = connect(addr);
        get(&mut down, "/forward");
        let mut up = upstream(&listener, &mut child);
        let policy = if binary { "keep-alive" } else { "close" };
        assert!(head(&mut down, 206, policy).chunked);
        let first: &[u8] = if binary { b"\0\xff\x80\r\n" } else { b"first" };
        let second: &[u8] = if binary { b"\xfe\0\xc0\x80" } else { b"second" };
        chunk(&mut up, first);
        receive(&mut down, first);
        chunk(&mut up, second);
        receive(&mut down, second);
        chunk(&mut up, b"");
        assert_eq!(line(&mut down), "0");
        assert_eq!(line(&mut down), "");
        if !binary {
            eof(&mut down);
            down = connect(addr);
        }
        get(&mut down, "/done");
        ok(&mut down, b"healthy");
        finish(engine, child, IO, "");
    }
}

#[test]
fn text_proxy_forwards_before_upstream_finishes() {
    exercise(false, 0);
}

#[test]
fn binary_proxy_preserves_octets_and_reuses_connection() {
    exercise(true, 0);
}

#[test]
fn repeated_downstream_aborts_release_both_sockets_and_allow_recovery() {
    exercise(true, 8);
}

#[test]
fn stream_write_bytes_requires_net() {
    let src = "fn write(c: i64) -> Result<i64, str> needs { net } { return http_stream_write_bytes(c, [0,255]) }";
    accepts(src);
    rejects(&src.replace("needs { net }", ""), "missing_capability");
}
