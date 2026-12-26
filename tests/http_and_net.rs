pub mod common;

use common::{Engine, HOSTS, Project, Running, exact};
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(8);
const CHUNKED: &str = "Transfer-Encoding: chunked";
const FRAGMENTS: &[u8] = b"3;part=one\r\nA\0B\r\n4\r\nCDEF\r\n0\r\nX-End: yes\r\n\r\n";

fn configure(socket: TcpStream) -> TcpStream {
    socket.set_read_timeout(Some(LIMIT)).unwrap();
    socket.set_write_timeout(Some(LIMIT)).unwrap();
    socket.set_nodelay(true).unwrap();
    socket
}

fn fragmented(socket: &mut TcpStream, data: &[u8]) {
    for b in data {
        socket.write_all(&[*b]).unwrap();
        thread::sleep(Duration::from_micros(250));
    }
}

fn connect(addr: SocketAddr) -> TcpStream {
    assert!(addr.ip().is_loopback());
    configure(TcpStream::connect_timeout(&addr, LIMIT).unwrap())
}

fn accept(listener: &TcpListener, child: &mut Running) -> TcpStream {
    let deadline = Instant::now() + LIMIT;
    listener.set_nonblocking(true).unwrap();
    loop {
        match listener.accept() {
            Ok((socket, peer)) => {
                assert!(peer.ip().is_loopback());
                socket.set_nonblocking(false).unwrap();
                return configure(socket);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                assert!(!child.done(), "client exited before connecting");
                assert!(Instant::now() < deadline, "client did not connect");
                thread::sleep(Duration::from_millis(2));
            }
            Err(e) => panic!("{e}"),
        }
    }
}

fn read_headers(socket: &mut TcpStream) -> String {
    let mut data = Vec::new();
    while !data.ends_with(b"\r\n\r\n") {
        assert!(data.len() < 65536);
        let mut b = [0];
        socket.read_exact(&mut b).unwrap();
        data.push(b[0]);
    }
    String::from_utf8(data).unwrap()
}

fn url(listener: &TcpListener) -> String {
    let addr = listener.local_addr().unwrap();
    format!("http:{0}{0}{addr}/payload?q=1", '/')
}

const CLIENT: &str = r#"
fn fetch(mode: str, url: str) -> Result<[u8], str> needs { net } {
    if mode == "timeout" {
        let (_, _, text) = http_request_timeout("GET", url, {}, "", 150)?
        return Ok(str_to_bytes(text))
    }
    if mode == "buffered" {
        let (status, headers, text) = http_request("GET", url, {}, "")?
        assert status == 200 and headers.get("x-final") == Some("yes")
        assert not headers.contains("x-interim")
        return Ok(str_to_bytes(text))
    }
    let (h, status, headers) = http_client_open("GET", url, {}, "", 5000)?
    defer http_client_close(h)
    assert status == 200 and headers.get("x-final") == Some("yes")
    assert not headers.contains("x-interim")
    let mut data: [u8] = []
    while true {
        let chunk = http_client_read(h, 1024, 5000)?
        if chunk.is_empty() { break }
        assert chunk.len() <= 1024
        data.extend(chunk)
    }
    http_client_close(h)
    assert http_client_read(h, 1, 100).is_err()
    return Ok(data)
}
fn main() needs { io, net, fs } {
    let argv = match args() { Ok(v) => v, Err(_) => return }
    match fetch(argv[0], argv[1]) {
        Ok(data) {
            assert fs_write_bytes("response.bin", data) == Ok(data.len())
            print("complete")
        }
        Err(e) { print(e) }
    }
}
"#;

struct Client {
    project: Project,
    engine: Engine,
    base: Command,
}

impl Client {
    fn new(engine: Engine) -> Self {
        let project = Project::new(CLIENT);
        let base = project.prepare(engine).unwrap();
        Self { project, engine, base }
    }

    fn exchange(&self, mode: &str, response: &[u8], split: bool, expected: Result<&[u8], &str>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut cmd = Command::new(self.base.get_program());
        cmd.current_dir(&self.project.0).args(self.base.get_args()).arg(mode).arg(url(&listener));
        let path = self.project.0.join("response.bin");
        if path.exists() { fs::remove_file(&path).unwrap(); }
        let mut child = Running::start(&mut cmd, b"");
        let mut socket = accept(&listener, &mut child);
        let head = read_headers(&mut socket);
        assert!(head.starts_with("GET /payload?q=1 HTTP/1.1\r\n"), "{head}");
        if mode != "timeout" {
            if split { fragmented(&mut socket, response); }
            else { socket.write_all(response).unwrap(); }
            let _ = socket.shutdown(Shutdown::Write);
        } else {
            let mut end = [0];
            assert_eq!(socket.read(&mut end).unwrap(), 0);
        }
        let out = child.finish();
        match expected {
            Ok(data) => {
                exact(self.engine, &out, 0, "complete\n", "");
                let actual = fs::read(path).unwrap();
                assert_eq!(actual.len(), data.len(), "{mode} {:?}", self.engine);
                assert!(actual == data, "wrong body for {mode} {:?}", self.engine);
            }
            Err(message) => {
                exact(self.engine, &out, 0, &format!("{message}\n"), "");
                assert!(!path.exists(), "unexpected partial success");
            }
        }
    }
}

fn response(headers: &str, body: &[u8]) -> Vec<u8> {
    let mut bytes = format!("HTTP/1.1 200 OK\r\nX-Final: yes\r\n{headers}\r\n\r\n").into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

fn bodies() -> [Vec<u8>; 4] {
    [vec![], b"tea".to_vec(), b"A\0B\0C".to_vec(), b"abcd0123".repeat(8192)]
}

#[test]
fn buffered_and_streaming_content_length_and_fragmented_chunks() {
    for engine in HOSTS {
        let client = Client::new(engine);
        for mode in ["buffered", "stream"] {
            for data in bodies() {
                let wire = response(&format!("Content-Length: {}", data.len()), &data);
                client.exchange(mode, &wire, false, Ok(&data));
            }
            client.exchange(mode, &response(CHUNKED, FRAGMENTS), true, Ok(b"A\0BCDEF"));
            client.exchange(mode, &response(CHUNKED, b"0\r\n\r\n"), false, Ok(b""));
        }
        client.exchange("stream", &response(CHUNKED, b"3\r\n\xff\0\xfe\r\n0\r\n\r\n"), true, Ok(b"\xff\0\xfe"));
    }
}

#[test]
fn interim_headers_never_replace_final_status_or_headers() {
    for engine in HOSTS {
        let client = Client::new(engine);
        let interim: [&[&str]; 4] = [
            &["100 Continue"][..],
            &["102 Processing"],
            &["103 Early Hints"],
            &["100 Continue", "102 Processing", "103 Early Hints"],
        ];
        for codes in interim {
            let mut bytes = Vec::new();
            for code in codes {
                write!(bytes, "HTTP/1.1 {code}\r\nX-Interim: discard\r\n\r\n").unwrap();
            }
            bytes.extend(response("Content-Length: 5", b"final"));
            for mode in ["buffered", "stream"] {
                client.exchange(mode, &bytes, codes.len() > 1, Ok(b"final"));
            }
        }
    }
}

#[test]
fn clients_reject_ambiguous_or_truncated_bodies_and_honor_deadlines() {
    for engine in HOSTS {
        let client = Client::new(engine);
        for mode in ["buffered", "stream"] {
            client.exchange(mode, &response("Content-Length: 4\r\nContent-Length: 3", b"abcd"), false, Err("invalid http response"));
            let buffered = mode == "buffered";
            client.exchange(mode, &response("Content-Length: 8", b"abc"), false,
                Err(if buffered { "truncated http response" } else { "unexpected eof" }));
            client.exchange(mode, &response(CHUNKED, b"5\r\nab"), false,
                Err(if buffered { "invalid chunked response" } else { "unexpected eof" }));
        }
        client.exchange("buffered", &response(CHUNKED, b"1\r\nx\r\n0\r\n"), false, Err("invalid chunked response"));
        client.exchange("timeout", b"", false, Err("timeout"));
    }
}

const SERVER: &str = r#"
fn handle(c: i64, path: str) -> Result<i64, str> needs { net } {
    if path == "/echo" {
        assert http_req_method(c) == "POST"
        assert http_req_query(c) == "part=2"
        assert http_req_header(c, "X-Trace") == "suite"
        return http_respond_bytes(c, 200, "application/octet-stream", http_req_body_bytes(c))
    }
    if path == "/stream" {
        assert http_stream_start(c, 200, "text/plain")?
        assert http_stream_write(c, "abc")? == 3
        assert http_stream_write(c, "")? == 0
        assert http_stream_write(c, "π")? == 2
        http_stream_end(c)
        return Ok(5)
    }
    if path == "/empty" { return http_respond(c, 204, "text/plain", "hidden") }
    if path == "/cached" {
        return http_respond_full(c, 304, {"X-Flag": "cache"}, str_to_bytes("hidden"))
    }
    if path == "/header" {
        assert http_respond(c, 200, "text/plain\r\nX-Extra: bad", "bad").is_err()
        let bad = {"X-Flag": "value\r\nX-Extra: bad"}
        assert http_respond_full(c, 200, bad, str_to_bytes("bad")).is_err()
    }
    return http_respond(c, 200, "text/plain", "hello")
}
fn serve() -> Result<i64, str> needs { net, fs } {
    let srv = http_listen("127.0.0.1:0")?
    defer http_close(srv)
    let idle = http_accept_timeout(srv, 20)?
    assert idle == None
    let port = http_local_port(srv)?
    fs_write_text("port.tmp", to_str(port))?
    fs_rename("port.tmp", "port")?
    let mut served = 0
    while true {
        match http_accept_timeout(srv, 10000) {
            Ok(item) {
                match item {
                    Some(c) {
                        let path = http_req_path(c)
                        if path == "" { http_close(c); continue }
                        let _ = handle(c, path)?
                        if path == "/stop" { break }
                        served += 1
                    }
                    None { return Err("idle timeout") }
                }
            }
            Err(_) { continue }
        }
    }
    return Ok(served)
}
fn main() needs { net, fs, io } {
    match serve() { Ok(n) { print(n) } Err(e) { print(e); exit(1) } }
}
"#;

fn with_server(count: usize, cases: impl Fn(SocketAddr)) {
    for engine in HOSTS {
        let project = Project::new(SERVER);
        let mut cmd = project.prepare(engine).unwrap();
        let mut server = Running::start(&mut cmd, b"");
        let deadline = Instant::now() + LIMIT;
        let port = loop {
            if let Ok(port) = fs::read_to_string(project.0.join("port")) {
                break port.parse::<u16>().unwrap();
            }
            if server.done() { panic!("{engine:?} server failed: {:?}", server.finish()); }
            assert!(Instant::now() < deadline, "{engine:?} server failed to publish port");
            thread::sleep(Duration::from_millis(5));
        };
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        cases(addr);
        let stop = request(addr, "GET /stop", "", b"", false);
        assert_eq!(stop.body, b"hello");
        exact(engine, &server.finish(), 0, &format!("{count}\n"), "");
    }
}

struct Reply {
    status: u16,
    head: String,
    body: Vec<u8>,
}

fn receive(mut socket: TcpStream) -> Reply {
    let head = read_headers(&mut socket).to_ascii_lowercase();
    assert!(head.starts_with("http/1.1 "), "{head}");
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    let mut body = Vec::new();
    socket.read_to_end(&mut body).unwrap();
    Reply { status, head, body }
}

fn request(addr: SocketAddr, target: &str, headers: &str, body: &[u8], split: bool) -> Reply {
    let mut socket = connect(addr);
    write!(socket, "{target} HTTP/1.1\r\nHost: 127.0.0.1\r\nx-trace: suite\r\n").unwrap();
    if !headers.is_empty() { write!(socket, "{headers}\r\n").unwrap(); }
    socket.write_all(b"\r\n").unwrap();
    if split { fragmented(&mut socket, body); }
    else { socket.write_all(body).unwrap(); }
    let _ = socket.shutdown(Shutdown::Write);
    receive(socket)
}

const POST: &str = "POST /echo?part=2";

fn verify_echo(reply: Reply, data: &[u8]) {
    assert_eq!(reply.status, 200, "{}", reply.head);
    assert!(reply.head.contains(&format!("\r\ncontent-length: {}\r\n", data.len())), "{}", reply.head);
    assert_eq!(reply.body.len(), data.len());
    assert!(reply.body == data, "echo differs");
}

#[test]
fn server_decodes_binary_bodies_extensions_trailers_and_continue_handshake() {
    with_server(8, |addr| {
        for data in bodies() {
            let header = format!("Content-Length: {}", data.len());
            verify_echo(request(addr, POST, &header, &data, false), &data);
        }
        verify_echo(request(addr, POST, CHUNKED, FRAGMENTS, true), b"A\0BCDEF");
        verify_echo(request(addr, POST, CHUNKED, b"0\r\n\r\n", true), b"");
        verify_echo(request(addr, POST, CHUNKED, b"3\r\n\xff\0\xfe\r\n0\r\n\r\n", false), b"\xff\0\xfe");
        let mut socket = connect(addr);
        write!(socket, "{POST} HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Trace: suite\r\nContent-Length: 5\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n").unwrap();
        assert_eq!(read_headers(&mut socket), "HTTP/1.1 100 Continue\r\n\r\n");
        socket.write_all(b"ready").unwrap();
        verify_echo(receive(socket), b"ready");
    });
}

#[test]
fn server_rejects_invalid_framing_and_remains_available() {
    with_server(1, |addr| {
        let cases: [(&str, &[u8], u16); 9] = [
            ("Expect: unknown\r\nContent-Length: 1", &b""[..], 417),
            ("Transfer-Encoding: gzip", b"", 501),
            ("Transfer-Encoding: chunked\r\nContent-Length: 0", b"", 400),
            ("Content-Length: 1\r\nContent-Length: 2", b"", 400),
            ("Content-Length: 16777217", b"", 413),
            ("Content-Length: 5", b"ab", 400),
            (CHUNKED, b"1000001\r\n", 413),
            (CHUNKED, b"4\r\nab", 400),
            (CHUNKED, b"1\r\nx\r\n0\r\n", 400),
        ];
        for (header, bytes, code) in cases {
            let reply = request(addr, POST, header, bytes, false);
            assert_eq!(reply.status, code, "{header} {bytes:?} {}", reply.head);
        }
        verify_echo(request(addr, POST, "Content-Length: 2", b"ok", false), b"ok");
    });
}

#[test]
fn response_framing_head_no_content_not_modified_and_stream_end() {
    with_server(5, |addr| {
        for (target, status) in [("GET /empty", 204), ("GET /cached", 304)] {
            let reply = request(addr, target, "", b"", false);
            assert_eq!(reply.status, status);
            assert!(!reply.head.contains("content-length:") && reply.body.is_empty(), "{}", reply.head);
        }
        let head = request(addr, "HEAD /item", "", b"", false);
        assert_eq!(head.status, 200);
        assert!(head.head.contains("content-length: 5\r\n") && head.body.is_empty());
        let clean = request(addr, "GET /header", "", b"", false);
        assert_eq!(clean.status, 200);
        assert!(!clean.head.contains("x-extra:"));
        assert_eq!(clean.body, b"hello");
        let stream = request(addr, "GET /stream", "", b"", false);
        assert_eq!(stream.status, 200);
        assert!(stream.head.contains("transfer-encoding: chunked\r\n"));
        assert!(!stream.head.contains("content-length:"));
        assert_eq!(stream.body, "3\r\nabc\r\n2\r\nπ\r\n0\r\n\r\n".as_bytes());
    });
}

#[test]
fn concurrent_burst_preserves_per_connection_payloads() {
    with_server(16, |addr| {
        thread::scope(|scope| {
            for i in 0..16 {
                scope.spawn(move || {
                    let data = format!("request-{i}").repeat(128);
                    let header = format!("Content-Length: {}", data.len());
                    verify_echo(request(addr, POST, &header, data.as_bytes(), false), data.as_bytes());
                });
            }
        });
    });
}

#[test]
fn tcp_timeout_can_be_followed_by_fragmented_reads_and_binary_writes() {
    let project = Project::new(r#"
fn exchange() -> Result<i64, str> needs { net, io } {
    let argv = args()?
    let c = tcp_connect(argv[0])?
    defer tcp_close(c)
    assert tcp_set_timeout(c, 50)?
    assert tcp_read(c, 8) == Err("timeout")
    assert tcp_set_timeout(c, 4000)?
    assert tcp_write(c, str_to_bytes("ready"))? == 5
    let mut bytes_in: [u8] = []
    while bytes_in.len() < 6 {
        let part = tcp_read(c, 2)?
        assert not part.is_empty() and part.len() <= 2
        bytes_in.extend(part)
    }
    let end = tcp_read(c, 1)?
    assert end.is_empty()
    return tcp_write(c, bytes_in)
}
fn main() needs { net, io } {
    match exchange() { Ok(n) { print(n) } Err(e) { print(e); exit(1) } }
}
"#);
    for engine in HOSTS {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut cmd = project.prepare(engine).unwrap();
        cmd.arg(listener.local_addr().unwrap().to_string());
        let mut child = Running::start(&mut cmd, b"");
        let mut socket = accept(&listener, &mut child);
        let mut ready = [0; 5];
        socket.read_exact(&mut ready).unwrap();
        assert_eq!(&ready, b"ready");
        let data = b"a\0b\xffcd";
        fragmented(&mut socket, data);
        socket.shutdown(Shutdown::Write).unwrap();
        let mut echo = Vec::new();
        socket.read_to_end(&mut echo).unwrap();
        assert_eq!(echo, data);
        exact(engine, &child.finish(), 0, "6\n", "");
    }
}

#[test]
fn outgoing_posts_use_byte_lengths_and_reject_line_breaks_in_headers() {
    let project = Project::new(r#"
fn post_all() -> Result<i64, str> needs { io, net } {
    let argv = args()?
    let url = argv[0]
    let bad = {"X-Label": "bad\r\nX-Extra: value"}
    assert http_request_timeout("GET", url, bad, "", 500) == Err("invalid header")
    assert http_client_open("GET", url, bad, "", 500) == Err("invalid header")
    let inputs = ["", "tea", "A\0B\0C", "abcd0123".repeat(8192), "π🦀"]
    for input in inputs {
        let (status, _, text) = http_request_timeout("POST", url, {"X-Label": "ok"}, input, 5000)?
        assert status == 201 and text == "saved"
    }
    return Ok(inputs.len())
}
fn main() needs { net, io } {
    match post_all() { Ok(n) { print(n) } Err(e) { print(e); exit(1) } }
}
"#);
    for engine in HOSTS {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut cmd = project.prepare(engine).unwrap();
        cmd.arg(url(&listener));
        let mut child = Running::start(&mut cmd, b"");
        for data in bodies().into_iter().chain(["π🦀".as_bytes().to_vec()]) {
            let mut socket = accept(&listener, &mut child);
            let headers = read_headers(&mut socket).to_ascii_lowercase();
            assert!(headers.starts_with("post /payload?q=1 http/1.1\r\n"), "{headers}");
            assert!(headers.contains("\r\nx-label: ok\r\n") && !headers.contains("x-extra:"), "{headers}");
            assert_eq!(headers.matches("\r\ncontent-length:").count(), 1, "{headers}");
            assert!(headers.contains(&format!("\r\ncontent-length: {}\r\n", data.len())), "{headers}");
            let mut actual = vec![0; data.len()];
            socket.read_exact(&mut actual).unwrap();
            assert!(actual == data, "request body mismatch for {engine:?}");
            socket.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 5\r\nConnection: close\r\n\r\nsaved").unwrap();
        }
        exact(engine, &child.finish(), 0, "5\n", "");
    }
}

#[test]
fn buffered_clients_complete_without_eof_on_persistent_connections() {
    let project = Project::new(r#"
fn run_all() -> Result<i64, str> needs { io, net } {
    let argv = args()?
    let url = argv[0]
    let ka = {"Connection": "keep-alive"}
    let (s1, _, b1) = http_request_timeout("POST", url, ka, "{\"item\":1}", 500)?
    assert s1 == 201 and b1 == "receipt-1"
    let (s2, _, b2) = http_request_timeout("GET", url, ka, "", 500)?
    assert s2 == 200 and b2 == "onetwo"
    let (s3, _, b3) = http_request_timeout("GET", url, ka, "", 500)?
    assert s3 == 200 and b3 == "ready"
    let (s4, _, b4) = http_request_timeout("GET", url, ka, "", 500)?
    assert s4 == 204 and b4 == ""
    let (s5, _, b5) = http_request_timeout("HEAD", url, ka, "", 500)?
    assert s5 == 200 and b5 == ""
    return Ok(5)
}
fn main() needs { net, io } {
    match run_all() { Ok(n) { print(n) } Err(e) { print(e); exit(1) } }
}
"#);
    let responses: [&[u8]; 5] = [
        b"HTTP/1.1 201 Created\r\nContent-Length: 9\r\nConnection: keep-alive\r\n\r\nreceipt-1",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: keep-alive\r\n\r\n3\r\none\r\n3\r\ntwo\r\n0\r\nX-End: 1\r\n\r\n",
        b"HTTP/1.1 103 Early Hints\r\nLink: </a.css>; rel=preload\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: keep-alive\r\n\r\nready",
        b"HTTP/1.1 204 No Content\r\nConnection: keep-alive\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: keep-alive\r\n\r\n",
    ];
    for engine in HOSTS {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut cmd = project.prepare(engine).unwrap();
        cmd.arg(url(&listener));
        let mut child = Running::start(&mut cmd, b"");
        let mut socket = accept(&listener, &mut child);
        for resp in responses {
            let headers = read_headers(&mut socket).to_ascii_lowercase();
            if headers.starts_with("post ") {
                let mut req_body = [0u8; 10];
                socket.read_exact(&mut req_body).unwrap();
            }
            socket.write_all(resp).unwrap();
            socket.flush().unwrap();
        }
        exact(engine, &child.finish(), 0, "5\n", "");
    }
}

#[test]
fn buffered_http_request_context_reuses_one_tcp_connection() {
    let project = Project::new(r#"
fn request_all() -> Result<bool, str> needs { io, net, fs, clock, async } {
    let argv = args()?
    let root = ctx_background()
    for i in 0..5 {
        let ctx = ctx_with_timeout(root, 3000)
        let (status, _, body) = http_request_ctx(ctx, "GET", argv[0], {}, "")?
        assert status == 200 and body == "ok"
    }
    fs_write_atomic("five", str_to_bytes("done"))?
    while not fs_exists("resume").unwrap_or(false) { sleep_ms(2) }
    let (status, _, body) = http_request_timeout("GET", argv[0], {}, "", 3000)?
    assert status == 200 and body == "ok"
    let (status, _, body) = http_request("GET", argv[0], {"Connection": "close"}, "")?
    assert status == 200 and body == "ok"
    let (status, _, body) = http_request("GET", argv[0], {}, "")?
    assert status == 200 and body == "ok"
    return Ok(true)
}

fn main() needs { io, net, fs, clock, async } {
    assert request_all() == Ok(true)
    print("ok")
}
"#);
    for engine in HOSTS {
        for name in ["five", "resume"] {
            let _ = fs::remove_file(project.0.join(name));
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut cmd = project.prepare(engine).unwrap();
        cmd.arg(url(&listener));
        let mut child = Running::start(&mut cmd, b"");
        let mut peer = accept(&listener, &mut child);
        let mut ports = std::collections::BTreeSet::new();
        let mut buf = [0u8; 1];
        for index in 0..5 {
            peer.set_nonblocking(true).unwrap();
            let deadline = Instant::now() + LIMIT;
            loop {
                assert!(Instant::now() < deadline && !child.done(), "missing request {index} on {engine:?}");
                match peer.peek(&mut buf) {
                    Ok(0) => {
                        peer = accept(&listener, &mut child);
                        break;
                    }
                    Ok(_) => break,
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        if let Ok((next, _)) = listener.accept() {
                            peer = configure(next);
                            break;
                        }
                        thread::sleep(Duration::from_millis(1));
                    }
                    Err(err) => panic!("{err}"),
                }
            }
            peer.set_nonblocking(false).unwrap();
            ports.insert(peer.peer_addr().unwrap().port());
            let headers = read_headers(&mut peer).to_ascii_lowercase();
            assert!(!headers.contains("connection: close"));
            let reply = if index % 2 == 0 {
                "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"
            } else {
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nok\r\n0\r\nX-End: yes\r\n\r\n"
            };
            peer.write_all(reply.as_bytes()).unwrap();
        }
        eprintln!("{engine:?} five context GETs used {} peer ports", ports.len());
        assert_eq!(ports.len(), 1, "{engine:?}: {ports:?}");

        let deadline = Instant::now() + LIMIT;
        while !project.0.join("five").exists() {
            assert!(Instant::now() < deadline && !child.done(), "missing completion marker");
            thread::sleep(Duration::from_millis(1));
        }
        peer.shutdown(Shutdown::Both).unwrap();
        drop(peer);
        project.write("resume", "");
        let mut peer = accept(&listener, &mut child);
        assert!(!ports.contains(&peer.peer_addr().unwrap().port()));
        assert!(!read_headers(&mut peer).to_ascii_lowercase().contains("connection: close"));
        peer.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").unwrap();
        assert_eq!(peer.read(&mut buf).unwrap(), 0);
        let mut closing = accept(&listener, &mut child);
        assert!(read_headers(&mut closing).to_ascii_lowercase().contains("connection: close"));
        closing.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").unwrap();
        assert_eq!(closing.read(&mut buf).unwrap(), 0);
        let mut last = accept(&listener, &mut child);
        assert!(!read_headers(&mut last).to_ascii_lowercase().contains("connection: close"));
        last.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").unwrap();
        exact(engine, &child.finish(), 0, "ok\n", "");
    }
}

#[test]
fn streamed_head_204_and_304_emit_zero_body_bytes_and_pass_node_http() {
    let project = Project::new(r#"
fn serve() -> Result<i64, str> needs { io, net, fs } {
    let srv = http_listen("127.0.0.1:0")?
    let port = http_local_port(srv)?
    fs_write_text("port.tmp", to_str(port))?
    fs_rename("port.tmp", "port")?
    let mut handled = 0
    while handled < 8 {
        let conn = http_accept(srv)?
        let path = http_req_path(conn)
        if path == "/empty" {
            let _ = http_stream_start(conn, 204, "text/csv")?
            http_stream_end(conn)
        } else if path == "/notmod" {
            let _ = http_stream_start(conn, 304, "text/csv")?
            let _ = http_stream_write(conn, "ignored")?
            http_stream_end(conn)
        } else {
            let _ = http_stream_start(conn, 200, "text/csv")?
            let a = http_stream_write(conn, "id,value\n")?
            let b = http_stream_write(conn, "1,420\n")?
            assert a == 9 and b == 6
            http_stream_end(conn)
        }
        handled += 1
    }
    http_close(srv)
    return Ok(handled)
}
fn main() needs { io, net, fs } {
    match serve() { Ok(n) { print(n) } Err(e) { print(e); exit(1) } }
}
"#);
    let node_script = r#"
const http = require("node:http");
let failed = false;
const req = http.request({ agent: false, host: "127.0.0.1", port: +process.argv[1], method: process.argv[2], path: process.argv[3] }, r => {
  let bytes = 0;
  r.on("data", d => { bytes += d.length; });
  r.on("end", () => { console.log(r.statusCode + ":" + bytes + ":" + r.complete); });
  r.on("error", e => { failed = true; console.error(e.code, e.message); });
});
req.on("error", e => { failed = true; console.error(e.code, e.message); });
req.on("close", () => { process.exitCode = failed ? 1 : 0; });
req.setTimeout(2000, () => req.destroy());
req.end();
"#;
    for engine in HOSTS {
        let _ = fs::remove_file(project.0.join("port"));
        let mut cmd = project.prepare(engine).unwrap();
        let child = Running::start(&mut cmd, b"");
        let deadline = Instant::now() + LIMIT;
        let port = loop {
            if let Ok(p) = fs::read_to_string(project.0.join("port")) {
                break p.trim().parse::<u16>().unwrap();
            }
            assert!(Instant::now() < deadline, "server did not publish port for {engine:?}");
            thread::sleep(Duration::from_millis(10));
        };
        let send = |raw: &[u8]| -> Vec<u8> {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            s.write_all(raw).unwrap();
            let mut out = Vec::new();
            s.read_to_end(&mut out).unwrap();
            out
        };
        let r_get = send(b"GET /export HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        let h_get = r_get.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        assert!(String::from_utf8_lossy(&r_get[..h_get]).to_ascii_lowercase().contains("transfer-encoding: chunked"));
        assert!(r_get[h_get + 4..].ends_with(b"0\r\n\r\n"));

        for (req_raw, expected_prefix) in [
            (&b"HEAD /export HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"[..], "HTTP/1.1 200 OK\r\n"),
            (&b"GET /empty HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"[..], "HTTP/1.1 204 No Content\r\n"),
            (&b"GET /notmod HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"[..], "HTTP/1.1 304 Not Modified\r\n"),
        ] {
            let wire = send(req_raw);
            let hend = wire.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            let head = String::from_utf8_lossy(&wire[..hend]);
            assert!(head.starts_with(expected_prefix), "{engine:?}: {head}");
            assert!(!head.to_ascii_lowercase().contains("transfer-encoding"), "{engine:?}: {head}");
            assert_eq!(&wire[hend + 4..], b"", "{engine:?}: unexpected trailing bytes {:?}", &wire[hend + 4..]);
        }

        for (method, path, expected_out) in [
            ("GET", "/export", "200:15:true"),
            ("HEAD", "/export", "200:0:true"),
            ("GET", "/empty", "204:0:true"),
            ("GET", "/notmod", "304:0:true"),
        ] {
            let out = std::process::Command::new("node")
                .arg("-e")
                .arg(node_script)
                .arg(port.to_string())
                .arg(method)
                .arg(path)
                .output()
                .unwrap();
            assert!(out.status.success(), "{engine:?} {method} {path} node stderr: {}", String::from_utf8_lossy(&out.stderr));
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected_out, "{engine:?} {method} {path}");
        }
        exact(engine, &child.finish(), 0, "8\n", "");
    }
}
