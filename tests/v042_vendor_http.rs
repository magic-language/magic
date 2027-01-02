#![forbid(unsafe_code)]

pub mod common;
pub mod support;

use common::{Engine, HOSTS, Project, Running, exact, run};
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::thread;
use std::time::Duration;
use support::{Socket, connect, eof, finish, line, local, ok, send, wait_file};

const SERVER: &str = r#"
import std/http as http

fn raw_echo(c: i64) -> Result<bool, str> needs { net } {
    defer tcp_close(c)
    assert tcp_set_timeout(c, 5000)?
    let mut total = 0
    while total < 12 {
        let data = tcp_read(c, 12 - total)?
        if data.is_empty() { return Ok(false) }
        assert tcp_write(c, data)? == data.len()
        total += data.len()
    }
    return Ok(true)
}

fn handle(c: i64) needs { net, fs } {
    let path = http_req_path(c)
    if path == "/echo" {
        let _ = http_respond_bytes(c, 200, "application/octet-stream", http_req_body_bytes(c))
    } else if path == "/header" {
        let _ = http_respond(c, 200, "text/plain", http_req_header(c, "x-probe"))
    } else if path == "/count" {
        let _ = http_respond(c, 200, "text/plain", to_str(http_req_headers(c).len()))
    } else if path == "/stream" {
        assert http_stream_start_keep_alive(c, 200, "application/octet-stream") == Ok(true)
        let _ = http_stream_write_bytes(c, [u8(0), u8(255), u8(13), u8(10)])
        let _ = http_stream_write(c, "tail")
        http_stream_end(c)
    } else if path == "/upgrade" {
        match http_req_upgrade(c, {"Connection": "Upgrade", "Upgrade": "raw"}) {
            Ok(raw) { assert raw_echo(raw) == Ok(true) }
            Err(e) { assert false }
        }
    } else {
        if path == "/smuggled" { assert fs_write_text("smuggled", "yes").is_ok() }
        let _ = http_respond(c, 200, "text/plain", http_req_method(c) + " " + path + " " + http_req_query(c))
    }
}

fn worker(srv: i64) needs { net, fs, async } {
    while true {
        match http.next(srv) {
            Ok(c) { handle(c) }
            Err(e) {
                assert e == "server shut down"
                return
            }
        }
    }
}

fn serve() -> Result<bool, str> needs { net, fs, async, clock } {
    let cfg = http.ServerConfig(max_body_bytes: 65536, read_timeout_ms: 8000, write_timeout_ms: 8000, idle_timeout_ms: 8000, max_connections: 64)
    let srv = http.listen_with("127.0.0.1:0", cfg)?
    defer http.close(srv)
    scope {
        for i in 0..4 { spawn worker(srv) }
        fs_write_atomic("port", str_to_bytes(to_str(http.local_port(srv)?)))?
        while not fs_exists("stop").unwrap_or(false) { sleep_ms(2) }
        assert http.shutdown(srv, 2000) == Ok(true)
    }
    return Ok(true)
}

fn main() needs { io, net, fs, async, clock } {
    assert serve() == Ok(true)
    print("closed")
}
"#;

const TAIL: &str = "GET /smuggled HTTP/1.1\r\nHost: x\r\n\r\n";
const POST: &str = "POST /echo HTTP/1.1\r\nHost: x\r\n";
const CHUNKED: &str = "Transfer-Encoding: chunked\r\n\r\n";

type Case = (&'static str, Vec<u8>, &'static [u16]);
type Accepted = (&'static str, Vec<u8>, Vec<u8>);

fn fields(n: usize) -> String {
    (0..n).map(|i| format!("X{i}: v\r\n")).collect()
}

fn get(head: &str) -> Vec<u8> {
    format!("GET /a HTTP/1.1\r\nHost: x\r\n{head}\r\n\r\n{TAIL}").into_bytes()
}

fn post(rest: &str) -> Vec<u8> {
    format!("{POST}{rest}{TAIL}").into_bytes()
}

fn chunks(body: &str) -> Vec<u8> {
    format!("{POST}{CHUNKED}{body}{TAIL}").into_bytes()
}

fn rejected() -> Vec<Case> {
    const BAD: &[u16] = &[400];
    const VERSION: &[u16] = &[400, 505];
    let line = |start: &str| format!("{start}\r\nHost: x\r\n\r\n{TAIL}").into_bytes();
    let with = |before: &[u8], odd: &[u8], after: &[u8]| [before, odd, after, TAIL.as_bytes()].concat();
    vec![
        ("chunked then length", post("Transfer-Encoding: chunked\r\nContent-Length: 4\r\n\r\n0\r\n\r\n"), BAD),
        ("length then chunked", post("Content-Length: 4\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"), BAD),
        ("conflicting lengths", post("Content-Length: 3\r\nContent-Length: 4\r\n\r\nabcd"), BAD),
        ("length list", post("Content-Length: 3, 3\r\n\r\nabc"), BAD),
        ("length plus", post("Content-Length: +3\r\n\r\nabc"), BAD),
        ("length minus", post("Content-Length: -3\r\n\r\nabc"), BAD),
        ("length hex", post("Content-Length: 0x3\r\n\r\nabc"), BAD),
        ("length inner space", post("Content-Length: 1 2\r\n\r\nabc"), BAD),
        ("length empty", post("Content-Length: \r\n\r\n"), BAD),
        ("length overflow", post("Content-Length: 99999999999999999999\r\n\r\n"), &[400, 413]),
        ("length wraps to three", post("Content-Length: 18446744073709551619\r\n\r\nabc"), &[400, 413]),
        ("length over limit", post("Content-Length: 65537\r\n\r\n"), &[413]),
        ("chunked twice", post("Transfer-Encoding: chunked\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"), &[400, 501]),
        ("coding identity", post("Transfer-Encoding: identity\r\n\r\n"), &[400, 501]),
        ("coding gzip chunked", post("Transfer-Encoding: gzip, chunked\r\n\r\n0\r\n\r\n"), &[400, 501]),
        ("coding xchunked", post("Transfer-Encoding: xchunked\r\n\r\n0\r\n\r\n"), &[400, 501]),
        ("coding chunked after bare cr", post("Transfer-Encoding:\rchunked\r\n\r\n0\r\n\r\n"), &[400, 501]),
        ("bare lf everywhere", format!("GET /a HTTP/1.1\nHost: x\n\n{TAIL}").into_bytes(), VERSION),
        ("bare lf after start line", format!("GET /a HTTP/1.1\nHost: x\r\n\r\n{TAIL}").into_bytes(), VERSION),
        ("bare lf after field", get("X: y\nY: z"), BAD),
        ("bare lf before length", post("X: y\nContent-Length: 3\r\n\r\nabc"), BAD),
        ("bare lf at end", format!("GET /a HTTP/1.1\r\nHost: x\r\n\n{TAIL}\r\n").into_bytes(), BAD),
        ("bare cr in value", get("X: a\rb"), BAD),
        ("nul in name", get("X\0: y"), BAD),
        ("nul in value", get("X: a\0b"), BAD),
        ("control in value", get("X: a\u{1}b"), BAD),
        ("delete in value", get("X: a\u{7f}b"), BAD),
        ("space before colon", get("X : y"), BAD),
        ("length with space before colon", post("Content-Length : 3\r\n\r\nabc"), BAD),
        ("no colon", get("Xy"), BAD),
        ("empty name", get(": y"), BAD),
        ("paren in name", get("X(y): y"), BAD),
        ("non-ascii name", get("Xé: y"), BAD),
        ("folded value", get("X: y\r\n z"), BAD),
        ("folded first field", format!("GET /a HTTP/1.1\r\n Host: x\r\n\r\n{TAIL}").into_bytes(), BAD),
        ("value not utf-8", with(b"GET /header HTTP/1.1\r\nHost: x\r\nX-Probe: ", b"\xff", b"\r\n\r\n"), BAD),
        ("no host", format!("GET /a HTTP/1.1\r\n\r\n{TAIL}").into_bytes(), BAD),
        ("two hosts", get("Host: x"), BAD),
        ("leading blank line", b"\r\nGET /a HTTP/1.1\r\nHost: x\r\n\r\n".to_vec(), BAD),
        ("leading bare lf", b"\nGET /a HTTP/1.1\r\nHost: x\r\n\r\n".to_vec(), BAD),
        ("two spaces after method", line("GET  /a HTTP/1.1"), BAD),
        ("two spaces after target", line("GET /a  HTTP/1.1"), BAD),
        ("tabs in start line", line("GET\t/a\tHTTP/1.1"), BAD),
        ("no version", line("GET /a"), BAD),
        ("empty start line", line(" "), BAD),
        ("version 1.2", line("GET /a HTTP/1.2"), &[505]),
        ("version 2.0", line("GET /a HTTP/2.0"), &[505]),
        ("version 1.10", line("GET /a HTTP/1.10"), VERSION),
        ("space after version", line("GET /a HTTP/1.1 "), VERSION),
        ("lowercase version", line("GET /a http/1.1"), VERSION),
        ("bad method", line("G(T /a HTTP/1.1"), BAD),
        ("long method", line(&format!("{} /a HTTP/1.1", "M".repeat(33))), BAD),
        ("long target", line(&format!("GET /{} HTTP/1.1", "a".repeat(8192))), &[400, 414]),
        ("delete in target", line("GET /\u{7f} HTTP/1.1"), BAD),
        ("nul in target", line("GET /\0 HTTP/1.1"), BAD),
        ("not http", b"\x16\x03\x01\x02\x00\x01\x00\r\n\r\n".to_vec(), BAD),
        ("bad expectation", post("Content-Length: 2\r\nExpect: 200-ok\r\n\r\nab"), &[417]),
        ("size bare lf", chunks("3\nabc\r\n0\r\n\r\n"), BAD),
        ("data bare lf", chunks("3\r\nabc\n0\r\n\r\n"), BAD),
        ("size minus", chunks("-1\r\n\r\n"), BAD),
        ("size plus", chunks("+3\r\nabc\r\n0\r\n\r\n"), BAD),
        ("size hex prefix", chunks("0x3\r\nabc\r\n0\r\n\r\n"), BAD),
        ("size empty", chunks("\r\n\r\n"), BAD),
        ("size empty with extension", chunks(";a\r\n\r\n"), BAD),
        ("size leading space", chunks(" 3\r\nabc\r\n0\r\n\r\n"), BAD),
        ("size not hex", chunks("g\r\n\r\n"), BAD),
        ("size two numbers", chunks("3 3\r\nabc\r\n0\r\n\r\n"), BAD),
        ("size overflow", chunks("FFFFFFFFFFFFFFFFF\r\nabc\r\n0\r\n\r\n"), &[400, 413]),
        ("size wraps to three", chunks("10000000000000003\r\nabc\r\n0\r\n\r\n"), &[400, 413]),
        ("size maximum", chunks("FFFFFFFFFFFFFFFF\r\nabc\r\n0\r\n\r\n"), &[400, 413]),
        ("size over limit", chunks("10001\r\n"), &[413]),
        ("data too long", chunks("3\r\nabcd\r\n0\r\n\r\n"), BAD),
        ("extension nul", chunks("3;a=\0\r\nabc\r\n0\r\n\r\n"), BAD),
        ("extension bare lf", chunks("3;a\n\r\nabc\r\n0\r\n\r\n"), BAD),
        ("extension bare cr", chunks("3;a\rb\r\nabc\r\n0\r\n\r\n"), BAD),
        ("extension too long", chunks(&format!("3;{}\r\nabc\r\n0\r\n\r\n", "e".repeat(5000))), &[400, 431]),
        ("trailer no colon", chunks("0\r\nbad trailer\r\n\r\n"), BAD),
        ("trailer nul", chunks("0\r\nX: \0\r\n\r\n"), BAD),
        ("trailer bare lf", chunks("0\r\nX: y\n\r\n"), BAD),
        ("trailer space before colon", chunks("0\r\nX : y\r\n\r\n"), BAD),
        ("trailer folded", chunks("0\r\nX: y\r\n z\r\n\r\n"), BAD),
        ("trailer end bare lf", chunks(&format!("0\r\n\n{TAIL}")), BAD),
        ("too many trailers", chunks(&format!("0\r\n{}\r\n", fields(101))), &[431]),
        ("trailers too large", format!("{POST}{CHUNKED}0\r\nX: {}\r\n\r\n", "a".repeat(65536)).into_bytes(), &[431]),
        ("too many fields", get(fields(100).trim_end()), &[431]),
        ("fields too large", format!("GET /a HTTP/1.1\r\nHost: x\r\nX: {}\r\n\r\n", "a".repeat(65536)).into_bytes(), &[431]),
    ]
}

fn accepted() -> Vec<Accepted> {
    let case = |name, request: String, body: &str| (name, request.into_bytes(), body.as_bytes().to_vec());
    let echo = |name, request: &str, body: &str| (name, format!("{POST}{request}").into_bytes(), body.as_bytes().to_vec());
    let header = |name, value: &str, body: &str| case(name, format!("GET /header HTTP/1.1\r\nHost: x\r\nX-Probe:{value}\r\n\r\n"), body);
    vec![
        echo("equal lengths", "Content-Length: 3\r\nContent-Length: 3\r\n\r\nabc", "abc"),
        echo("length with zeros", "Content-Length: 0003\r\n\r\nabc", "abc"),
        echo("binary body", "Content-Length: 4\r\n\r\n\0\r\n\u{1}", "\0\r\n\u{1}"),
        echo("coding in mixed case", "transfer-encoding: ChUnKeD\r\n\r\n1\r\nz\r\n0\r\n\r\n", "z"),
        echo("extensions and trailers", "Transfer-Encoding: chunked\r\n\r\n3;a=b;c=\"d e\"\r\nabc\r\n0A\r\n0123456789\r\n0;last\r\nX-T: 1\r\nY-T:\r\n\r\n", "abc0123456789"),
        echo("size with zeros", "Transfer-Encoding: chunked\r\n\r\n0000000003\r\nabc\r\n000\r\n\r\n", "abc"),
        echo("trailer cannot set length", "Transfer-Encoding: chunked\r\n\r\n0\r\nContent-Length: 5\r\n\r\n", ""),
        echo("hundred trailers", &format!("{CHUNKED}1\r\nz\r\n0\r\n{}\r\n", fields(100)), "z"),
        echo("extension of 3000 bytes", &format!("{CHUNKED}3;{}\r\nabc\r\n0\r\n\r\n", "e".repeat(3000)), "abc"),
        echo("one byte chunks", &format!("{CHUNKED}{}0\r\n\r\n", "1\r\nx\r\n".repeat(40_000)), &"x".repeat(40_000)),
        echo("largest body", &format!("{CHUNKED}10000\r\n{}\r\n0\r\n\r\n", "y".repeat(65536)), &"y".repeat(65536)),
        header("tabs around value", "\t a\tb \t", "a\tb"),
        header("empty value", "", ""),
        header("utf-8 value", " café", "café"),
        case("hundred fields", format!("GET /count HTTP/1.1\r\nHost: x\r\n{}\r\n", fields(99)), "100"),
        case("longest method", format!("{} /a HTTP/1.1\r\nHost: x\r\n\r\n", "M".repeat(32)), &format!("{} /a ", "M".repeat(32))),
        case("longest target", format!("GET /{} HTTP/1.1\r\nHost: x\r\n\r\n", "a".repeat(8191)), &format!("GET /{} ", "a".repeat(8191))),
        case("utf-8 target", "GET /é?q=✓ HTTP/1.1\r\nHost: x\r\n\r\n".into(), "GET /é q=✓"),
        case("large field", format!("GET /a HTTP/1.1\r\nHost: x\r\nX: {}\r\n\r\n", "a".repeat(60_000)), "GET /a "),
    ]
}

fn last_words(s: &mut Socket) -> (Vec<u8>, bool) {
    let mut reply = Vec::new();
    let mut part = [0; 4096];
    loop {
        match s.read(&mut part) {
            Ok(0) => return (reply, true),
            Ok(n) => reply.extend_from_slice(&part[..n]),
            Err(_) => return (reply, false),
        }
        if reply.windows(10).any(|w| w == b"keep-alive") { return (reply, false); }
    }
}

fn refuse(addr: SocketAddr, project: &Project, label: &str) {
    let mut faults = Vec::new();
    for (name, request, codes) in rejected() {
        let mut s = connect(addr);
        let _ = s.get_mut().write_all(&request);
        let (reply, closed) = last_words(&mut s);
        let text = String::from_utf8_lossy(&reply);
        let one = text.matches("HTTP/1.1 ").count() == 1 && text.ends_with("\r\n\r\n") && text.contains("\r\nConnection: close\r\n");
        if !closed || !one || !codes.iter().any(|code| text.starts_with(&format!("HTTP/1.1 {code} "))) {
            faults.push(format!("{name}: want {codes:?}, closed {closed}, got {:?}", text.chars().take(160).collect::<String>()));
        }
    }
    assert!(faults.is_empty(), "{label} accepted or mishandled {} requests\n{}", faults.len(), faults.join("\n"));
    assert!(!project.0.join("smuggled").exists(), "{label} ran a smuggled request");
}

fn admit(addr: SocketAddr, label: &str) {
    let mut s = connect(addr);
    for (name, request, body) in accepted() {
        eprintln!("{label} {name}");
        send(&mut s, request);
        ok(&mut s, &body);
    }
    support::get(&mut s, "/after");
    ok(&mut s, b"GET /after ");
}

fn with_server(name: &str, mut command: std::process::Command, project: &Project, cases: impl FnOnce(SocketAddr)) {
    let mut server = Running::start(&mut command, b"");
    let port = wait_file(project, &mut server, "port", Duration::from_secs(20)).parse().unwrap();
    cases(local(port));
    assert!(!server.done(), "{name} died");
    project.write("stop", "");
    finish(Engine::Release, server, Duration::from_secs(20), "closed\n");
}

fn each_host(source: &str, cases: impl Fn(Engine, &Project, std::process::Command)) {
    let mut failures = Vec::new();
    for engine in HOSTS {
        let result = catch_unwind(AssertUnwindSafe(|| {
            let project = Project::new(source);
            let command = project.prepare(engine).unwrap();
            cases(engine, &project, command);
        }));
        if result.is_err() { failures.push(engine); }
    }
    assert!(failures.is_empty(), "failed on {failures:?}");
}

fn on_every_host(cases: impl Fn(SocketAddr, &Project, &str)) {
    each_host(SERVER, |engine, project, command| {
        let label = format!("{engine:?}");
        with_server(&label, command, project, |addr| cases(addr, project, &label));
    });
}

#[test]
fn servers_refuse_every_ambiguous_or_malformed_request_and_close() {
    on_every_host(refuse);
}

#[test]
fn servers_accept_every_legal_form_up_to_the_limits_on_one_connection() {
    on_every_host(|addr, _, label| admit(addr, label));
}

fn fragments(addr: SocketAddr) {
    let request = format!("{POST}X-Probe: é\r\n{CHUNKED}3;a=\"b\"\r\n\0\r\n\r\nA\r\n0123456789\r\n0\r\nX-T: 1\r\n\r\n").into_bytes();
    let body = b"\0\r\n0123456789";
    let mut s = connect(addr);
    for cut in 1..request.len() {
        send(&mut s, &request[..cut]);
        thread::sleep(Duration::from_micros(300));
        send(&mut s, &request[cut..]);
        ok(&mut s, body);
    }
    let fixed = format!("{POST}Content-Length: 3\r\n\r\nabcGET /next?q=1 HTTP/1.1\r\nHost: x\r\n\r\n").into_bytes();
    for byte in request.iter().chain(&fixed) {
        send(&mut s, [*byte]);
        thread::sleep(Duration::from_micros(200));
    }
    ok(&mut s, body);
    ok(&mut s, b"abc");
    ok(&mut s, b"GET /next q=1");
}

#[test]
fn requests_survive_every_split_point_and_byte_at_a_time_delivery() {
    on_every_host(|addr, _, _| fragments(addr));
}

fn lifecycle(addr: SocketAddr) {
    let mut s = connect(addr);
    send(&mut s, format!("GET /1 HTTP/1.1\r\nHost: x\r\n\r\n{POST}{CHUNKED}2\r\nhi\r\n0\r\n\r\n{POST}Content-Length: 1\r\n\r\n!GET /2?q=1 HTTP/1.1\r\nHost: x\r\n\r\n"));
    for body in [&b"GET /1 "[..], b"hi", b"!", b"GET /2 q=1"] { ok(&mut s, body); }
    send(&mut s, "HEAD /head HTTP/1.1\r\nHost: x\r\n\r\n");
    assert_eq!(support::head(&mut s, 200, "keep-alive").len, Some(11));
    for length in ["Content-Length: 4\r\n", "Transfer-Encoding: chunked\r\n"] {
        send(&mut s, format!("{POST}{length}Expect: 100-continue\r\n\r\n"));
        assert_eq!((line(&mut s).as_str(), line(&mut s).as_str()), ("HTTP/1.1 100 Continue", ""));
        send(&mut s, if length.starts_with('C') { &b"\0\xff\r\n"[..] } else { b"4\r\n\0\xff\r\n\r\n0\r\n\r\n" });
        ok(&mut s, b"\0\xff\r\n");
    }
    support::get(&mut s, "/stream");
    assert!(support::head(&mut s, 200, "keep-alive").chunked);
    let mut body = Vec::new();
    loop {
        let size = usize::from_str_radix(&line(&mut s), 16).unwrap();
        let mut chunk = vec![0; size + 2];
        s.read_exact(&mut chunk).unwrap();
        assert!(chunk.ends_with(b"\r\n"));
        if size == 0 { break; }
        body.extend_from_slice(&chunk[..size]);
    }
    assert_eq!(body, b"\0\xff\r\ntail");
    send(&mut s, "GET /old HTTP/1.0\r\n\r\n");
    support::expect(&mut s, 200, "close", b"GET /old ");
    eof(&mut s);

    let mut s = connect(addr);
    send(&mut s, "GET /upgrade HTTP/1.1\r\nHost: x\r\nConnection: upgrade\r\nUpgrade: raw\r\n\r\nGET /");
    assert!(line(&mut s).starts_with("HTTP/1.1 101 "));
    let mut headers = Vec::new();
    loop {
        let field = line(&mut s).to_ascii_lowercase();
        if field.is_empty() { break; }
        headers.push(field);
    }
    headers.sort();
    assert_eq!(headers, ["connection: upgrade", "upgrade: raw"]);
    send(&mut s, b"\0\xff\r\n\r\n\n");
    let mut echoed = [0; 12];
    s.read_exact(&mut echoed).unwrap();
    assert_eq!(&echoed, b"GET /\0\xff\r\n\r\n\n");
    eof(&mut s);
}

#[test]
fn keep_alive_pipelining_expect_streaming_and_upgrade_keep_their_framing() {
    on_every_host(|addr, _, _| lifecycle(addr));
}

fn abandoned(addr: SocketAddr, label: &str) {
    for (framing, part) in [("Content-Length: 60000\r\n", ""), ("Content-Length: 60000\r\n", "partial"), ("Transfer-Encoding: chunked\r\n", ""), ("Transfer-Encoding: chunked\r\n", "5\r\nab")] {
        for half in [true, false] {
            eprintln!("{label} {framing:?} then {part:?}, half close {half}");
            let mut s = connect(addr);
            send(&mut s, format!("{POST}{framing}Expect: 100-continue\r\n\r\n"));
            assert_eq!((line(&mut s).as_str(), line(&mut s).as_str()), ("HTTP/1.1 100 Continue", ""));
            send(&mut s, part);
            if half {
                s.get_ref().shutdown(Shutdown::Write).unwrap();
                let mut reply = Vec::new();
                s.read_to_end(&mut reply).unwrap();
                let text = String::from_utf8_lossy(&reply);
                assert!(text.is_empty() || text.ends_with("\r\n\r\n"), "{framing:?} {part:?} leaked {} bytes past the body: {:?}", reply.len(), text.chars().take(200).collect::<String>());
            }
            drop(s);
            thread::sleep(Duration::from_millis(20));
            let mut s = connect(addr);
            support::get(&mut s, "/alive");
            ok(&mut s, b"GET /alive ");
        }
    }
}

#[test]
fn clients_that_vanish_after_100_continue_cannot_crash_or_leak_memory() {
    on_every_host(|addr, _, label| abandoned(addr, label));
}

const CLIENT: &str = r#"
fn stream(url: str) -> Result<str, str> needs { net } {
    let (h, status, headers) = http_client_open("GET", url, {"Connection": "close"}, "", 4000)?
    defer http_client_close(h)
    let mut data: [u8] = []
    while true {
        let chunk = http_client_read(h, 7, 4000)?
        if chunk.is_empty() { break }
        data.extend(chunk)
    }
    return Ok(f"{status} {headers.len()} {hex_encode(data)}")
}

fn buffered(url: str) -> Result<str, str> needs { net } {
    let (status, headers, text) = http_request_timeout("GET", url, {"Connection": "close"}, "", 4000)?
    return Ok(f"{status} {headers.len()} {hex_encode(str_to_bytes(text))}")
}

fn show(result: Result<str, str>) needs { io } {
    match result {
        Ok(text) { print(text) }
        Err(e) { print(e) }
    }
}

fn main() needs { io, net } {
    let argv = args().unwrap_or([])
    for i in 0..parse_i64(argv[1]) {
        show(buffered(f"{argv[0]}{i}"))
        show(stream(f"{argv[0]}{i}"))
    }
}
"#;

fn responses() -> Vec<(&'static str, Vec<u8>, [String; 2])> {
    const OK: &str = "HTTP/1.1 200 OK\r\n";
    const TWO: &str = "Content-Length: 2\r\n\r\nhi";
    let good = |name, wire: String, text: &str| (name, wire.into_bytes(), [text.to_owned(), text.to_owned()]);
    let bad = |name, wire: String| (name, wire.into_bytes(), ["invalid http response".to_owned(), "invalid http response".to_owned()]);
    let chunk = |name, body: &str| (name, format!("{OK}{CHUNKED}{body}").into_bytes(), ["invalid chunked response".to_owned(), "invalid chunked response".to_owned()]);
    let split = |name, wire: String, whole: &str, streamed: &str| (name, wire.into_bytes(), [whole.to_owned(), streamed.to_owned()]);
    vec![
        good("fixed length", format!("{OK}{TWO}"), "200 1 6869"),
        good("until close", format!("{OK}X: y\r\n\r\nhi"), "200 1 6869"),
        good("no reason", format!("HTTP/1.1 200\r\n{TWO}"), "200 1 6869"),
        good("version 1.0", format!("HTTP/1.0 200 OK\r\n{TWO}"), "200 1 6869"),
        good("equal lengths", format!("{OK}Content-Length: 2\r\n{TWO}"), "200 1 6869"),
        good("three hundred fields", format!("{OK}{}{TWO}", fields(299)), "200 300 6869"),
        good("early hints", format!("HTTP/1.1 103 Early Hints\r\nX: y\r\n\r\n{OK}{TWO}"), "200 1 6869"),
        good("no content", "HTTP/1.1 204 No Content\r\nX: y\r\n\r\n".into(), "204 1 "),
        good("extensions and trailers", format!("{OK}{CHUNKED}3;x=\"y\"\r\nabc\r\n0A\r\n0123456789\r\n0\r\nT: 1\r\n\r\n"), "200 1 61626330313233343536373839"),
        good("one byte chunks", format!("{OK}{CHUNKED}{}0\r\n\r\n", "1\r\nx\r\n".repeat(30_000)), &format!("200 1 {}", "78".repeat(30_000))),
        bad("chunked and length", format!("{OK}Content-Length: 2\r\n{CHUNKED}3\r\nabc\r\n0\r\n\r\n")),
        bad("conflicting lengths", format!("{OK}Content-Length: 3\r\n{TWO}")),
        bad("length plus", format!("{OK}Content-Length: +2\r\n\r\nhi")),
        bad("length list", format!("{OK}Content-Length: 2, 2\r\n\r\nhi")),
        bad("coding gzip", format!("{OK}Transfer-Encoding: gzip\r\n\r\nhi")),
        bad("coding gzip chunked", format!("{OK}Transfer-Encoding: gzip, chunked\r\n\r\n1\r\na\r\n0\r\n\r\n")),
        bad("coding xchunked", format!("{OK}Transfer-Encoding: xchunked\r\n\r\n1\r\na\r\n0\r\n\r\n")),
        bad("bare lf everywhere", "HTTP/1.1 200 OK\nContent-Length: 2\n\nhi".into()),
        bad("bare lf after field", format!("{OK}X: y\n{TWO}")),
        bad("bare cr in value", format!("{OK}X: a\rb\r\n{TWO}")),
        bad("nul in value", format!("{OK}X: \0\r\n{TWO}")),
        bad("bad name", format!("{OK}X(a): b\r\n{TWO}")),
        bad("space before colon", format!("{OK}Content-Length : 2\r\n\r\nhi")),
        bad("folded value", format!("{OK}X: y\r\n z\r\n{TWO}")),
        bad("no colon", format!("{OK}Xy\r\n{TWO}")),
        bad("version 2", format!("HTTP/2.0 200 OK\r\n{TWO}")),
        bad("short status", format!("HTTP/1.1 20 OK\r\n{TWO}")),
        bad("long status", format!("HTTP/1.1 2000 OK\r\n{TWO}")),
        bad("not http", "hello\r\n\r\n".into()),
        split("truncated body", format!("{OK}Content-Length: 5\r\n\r\nhi"), "truncated http response", "unexpected eof"),
        split("truncated chunk", format!("{OK}{CHUNKED}3\r\nabc\r\n"), "invalid chunked response", "unexpected eof"),
        chunk("size plus", "+3\r\nabc\r\n0\r\n\r\n"),
        chunk("size leading space", " 3\r\nabc\r\n0\r\n\r\n"),
        chunk("size bare lf", "3\nabc\r\n0\r\n\r\n"),
        chunk("size overflow", "FFFFFFFFFFFFFFFFF\r\na\r\n0\r\n\r\n"),
        chunk("size wraps to three", "10000000000000003\r\nabc\r\n0\r\n\r\n"),
        chunk("extension bare lf", "3;a\nb\r\nabc\r\n0\r\n\r\n"),
        chunk("extension nul", "3;a=\0\r\nabc\r\n0\r\n\r\n"),
        chunk("data too long", "3\r\nabcd\r\n0\r\n\r\n"),
        chunk("bad trailer", "0\r\nbad\r\n\r\n"),
        chunk("trailer bare lf", "0\r\nX: y\n\r\n"),
    ]
}

fn converse(command: &mut std::process::Command, label: &str) {
    let cases = responses();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    command.args([format!("http:{0}{0}{1}{0}", '/', listener.local_addr().unwrap()), cases.len().to_string()]);
    let mut child = Running::start(command, b"");
    while !child.done() {
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(1));
                continue;
            }
            Err(e) => panic!("{e}"),
        };
        stream.set_nonblocking(false).unwrap();
        let mut s: Socket = support::socket(stream);
        let start = line(&mut s);
        while !line(&mut s).is_empty() {}
        let index: usize = start.split(' ').nth(1).unwrap()[1..].parse().unwrap();
        let _ = s.get_mut().write_all(&cases[index].1);
        let _ = s.get_mut().shutdown(Shutdown::Write);
    }
    let out = child.finish();
    assert!(out.status.success() && out.stderr.is_empty(), "{label} {out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), cases.len() * 2, "{label} {text}");
    let short = |s: &str| s.chars().take(80).collect::<String>();
    let faults: Vec<_> = cases.iter().zip(lines.chunks(2)).flat_map(|((name, _, want), got)| {
        ["buffered", "stream"].into_iter().zip(want.iter().zip(got)).filter(|(_, (want, got))| want != *got)
            .map(move |(mode, (want, got))| format!("{name} {mode}: want {:?}, got {:?}", short(want), short(got)))
    }).collect();
    assert!(faults.is_empty(), "{label} mishandled {} responses\n{}", faults.len(), faults.join("\n"));
}

#[test]
fn clients_refuse_ambiguous_responses_and_read_every_legal_one() {
    each_host(CLIENT, |engine, _, mut command| converse(&mut command, &format!("{engine:?}")));
}

#[cfg(target_os = "linux")]
mod linked {
    use super::*;
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::SystemTime;

    const HI: &str = "fn main() needs { io } {\n    print(\"hi\")\n}\n";
    const PREFIXES: [&str; 5] = ["yyjson_", "phr_", "crypto_", "br_sha", "br_hmac"];

    fn root() -> &'static Path {
        Path::new(env!("CARGO_MANIFEST_DIR"))
    }

    fn vendor(file: &str) -> PathBuf {
        root().join("src/release_c/vendor").join(file)
    }

    fn words(text: &str) -> String {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn pinned(files: &[(&str, &str)]) {
        for (file, digest) in files {
            let path = vendor(file);
            assert!(path.is_file(), "missing vendored file {}", path.display());
            let out = run(Command::new("sha256sum").arg(&path), b"");
            assert!(out.status.success(), "{out:?}");
            let actual = String::from_utf8(out.stdout).unwrap();
            assert_eq!(actual.split_whitespace().next(), Some(*digest), "{file} is not the pinned upstream file");
        }
    }

    fn attributed(facts: &[&str], license: &str) {
        let path = root().join("THIRD_PARTY_LICENSES.md");
        let text = words(&fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())));
        for fact in facts {
            assert!(text.contains(fact), "THIRD_PARTY_LICENSES.md does not mention {fact}");
        }
        assert!(text.contains(&words(license)), "THIRD_PARTY_LICENSES.md lacks the full license text");
    }

    fn compiler(p: &Project) -> Command {
        let mut cmd = p.magic("build");
        for key in ["MAGIC_CC_ARCH", "MAGIC_CC_FLAGS", "MAGIC_CC_LTO", "MAGIC_CC_SINGLE_TU", "MAGIC_CC_SHARDS"] {
            cmd.env_remove(key);
        }
        cmd
    }

    fn link(p: &Project, gear: &str, flags: &str) -> BTreeSet<String> {
        let map = p.0.join("link.map");
        let out = run(compiler(p)
            .env("MAGIC_CC_FLAGS", format!("-Wl,-Map={}{flags}", map.display()))
            .args([gear, "main.mg", "-o", "app"]), b"");
        assert!(out.status.success(), "{out:?}");
        fs::read_to_string(map).unwrap().split_whitespace()
            .filter(|word| PREFIXES.iter().any(|prefix| word.starts_with(prefix)))
            .map(str::to_owned)
            .collect()
    }

    fn hi_stays_tiny() {
        let p = Project::new(HI);
        for gear in ["--dev", "--release"] {
            let symbols = link(&p, gear, "");
            assert!(symbols.is_empty(), "{gear} hi links {symbols:?}");
        }
        let out = run(compiler(&p).args(["--release", "main.mg", "-o", "app"]), b"");
        assert!(out.status.success(), "{out:?}");
        let size = fs::metadata(p.0.join("app")).unwrap().len();
        assert!(size <= 25 * 1024, "hi is {size} bytes");
        exact(Engine::Release, &run(&mut Command::new(p.0.join("app")), b""), 0, "hi\n", "");
    }

    fn probe(p: &Project, include: &str, prelude: &str, functions: &[(&str, &str, &str, &str)]) -> String {
        let mut c = format!("#include <fcntl.h>\n#include <stddef.h>\n#include <stdint.h>\n#include <stdlib.h>\n#include <string.h>\n#include <unistd.h>\n{prelude}\n");
        c.push_str("static void hit(int *seen, const char *name) {\n    if (__atomic_exchange_n(seen, 1, __ATOMIC_SEQ_CST)) return;\n    int fd = open(getenv(\"MAGIC_PROBE\"), O_WRONLY | O_CREAT | O_APPEND, 0600);\n    if (fd < 0 || write(fd, name, strlen(name)) < 0 || write(fd, \"\\n\", 1) < 0) abort();\n    close(fd);\n}\n");
        for (name, result, params, args) in functions {
            let keep = if *result == "void" { "" } else { "return " };
            c.push_str(&format!("extern {result} __real_{name}({params});\n{result} __wrap_{name}({params}) {{\n    static int seen;\n    hit(&seen, \"{name}\");\n    {keep}__real_{name}({args});\n}}\n"));
        }
        p.write("probe.c", &c);
        let out = run(Command::new("clang").current_dir(&p.0)
            .args(["-std=gnu11", "-O1", "-c", "probe.c", "-o", "probe.o", "-I"]).arg(vendor(include)), b"");
        assert!(out.status.success(), "{out:?}");
        let wraps: String = functions.iter().map(|f| format!(",--wrap={}", f.0)).collect();
        format!("{wraps},{}", p.0.join("probe.o").display())
    }

    fn hits(p: &Project) -> BTreeSet<String> {
        fs::read_to_string(p.0.join("hits")).unwrap_or_default().lines().map(str::to_owned).collect()
    }

    fn names(functions: &[(&str, &str, &str, &str)]) -> BTreeSet<String> {
        functions.iter().map(|f| f.0.to_owned()).collect()
    }

    fn vendor_objects(p: &Project) -> Vec<(String, SystemTime)> {
        let dir = p.0.join("cache/magic/build/obj");
        let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
        let mut found: Vec<_> = entries.map(|e| e.unwrap())
            .map(|e| (e.file_name().into_string().unwrap(), e.metadata().unwrap().modified().unwrap()))
            .filter(|(name, _)| name.starts_with("vendor-"))
            .collect();
        found.sort();
        found
    }

    fn cached_once(first: &str, second: &str, units: &[&str]) {
        let p = Project::new(HI);
        p.write("first.mg", first);
        p.write("second.mg", second);
        let build = |file: &str| {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_magic"));
            for key in ["MAGIC_NO_CACHE", "MAGIC_CC_ARCH", "MAGIC_CC_FLAGS", "MAGIC_CC_LTO", "MAGIC_CC_SINGLE_TU", "MAGIC_CC_SHARDS"] {
                cmd.env_remove(key);
            }
            let out = run(cmd.current_dir(&p.0).env("XDG_CACHE_HOME", p.0.join("cache"))
                .args(["build", "--release", file, "-o", "cached"]), b"");
            assert!(out.status.success(), "{file} {out:?}");
        };
        build("main.mg");
        assert_eq!(vendor_objects(&p), [], "hi compiled a vendor object");
        build("first.mg");
        let objects = vendor_objects(&p);
        for unit in units {
            let prefix = format!("vendor-{unit}-");
            let count = objects.iter().filter(|(name, _)| name.starts_with(&prefix) && name.ends_with(".o")).count();
            assert_eq!(count, 1, "{unit} in {objects:?}");
        }
        assert_eq!(objects.len(), units.len(), "unrelated vendor objects: {objects:?}");
        build("second.mg");
        assert_eq!(vendor_objects(&p), objects, "vendor objects were rebuilt for a second program");
        run(Command::new(p.0.join("cached")).current_dir(&p.0), b"");
    }

    fn sanitized(p: &Project) -> Command {
        let out = run(compiler(p)
            .env("MAGIC_CC_SINGLE_TU", "1")
            .env("MAGIC_CC_FLAGS", "-fsanitize=address -fno-omit-frame-pointer")
            .args(["--release", "main.mg", "-o", "sanitized"]), b"");
        assert!(out.status.success(), "{out:?}");
        assert!(fs::read(p.0.join("sanitized")).unwrap().windows(11).any(|w| w == b"__asan_init"));
        let mut cmd = Command::new(p.0.join("sanitized"));
        cmd.current_dir(&p.0)
            .env("ASAN_OPTIONS", "detect_leaks=1:halt_on_error=1")
            .env("LSAN_OPTIONS", "exitcode=23");
        cmd
    }

    const FUNCTIONS: &[(&str, &str, &str, &str)] = &[
        ("phr_parse_request", "int", "const char *a, size_t n, const char **m, size_t *ml, const char **p, size_t *pl, int *v, struct phr_header *h, size_t *hn, size_t last", "a, n, m, ml, p, pl, v, h, hn, last"),
        ("phr_parse_response", "int", "const char *a, size_t n, int *v, int *s, const char **m, size_t *ml, struct phr_header *h, size_t *hn, size_t last", "a, n, v, s, m, ml, h, hn, last"),
        ("phr_decode_chunked", "ssize_t", "struct phr_chunked_decoder *d, char *a, size_t *n", "d, a, n"),
    ];

    #[test]
    fn upstream_sources_are_pinned_and_attributed() {
        pinned(&[
            ("picohttpparser/picohttpparser.h", "1fc9074dd12418b2b91e55ef3a8279bccf8d3577b790dea6f2f908ab2a157f1c"),
            ("picohttpparser/picohttpparser.c", "8aacb701e60a3a5c600f51845d9554463773eafed88f9c4f47472ed5dac6a942"),
        ]);
        attributed(
            &["picohttpparser", "dd573d8fa9264c646a400e96ce9f07dea6f156e4", "h2o/picohttpparser", "Kazuho Oku, Tokuhiro Matsuno, Daisuke Murase, Shigeo Mitsunari"],
            r#"Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions: The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software."#,
        );
    }

    #[test]
    fn http_programs_call_picohttpparser_and_hi_does_not_link_it() {
        hi_stays_tiny();
        for gear in ["--dev", "--release"] {
            let p = Project::new(SERVER);
            let flags = probe(&p, "picohttpparser", "#include <sys/types.h>\n#include \"picohttpparser.h\"", FUNCTIONS);
            let symbols = link(&p, gear, &flags);
            assert!(symbols.is_superset(&names(FUNCTIONS)), "{gear} {symbols:?}");
            let mut cmd = Command::new(p.0.join("app"));
            cmd.current_dir(&p.0).env("MAGIC_PROBE", p.0.join("hits"));
            with_server(gear, cmd, &p, |addr| lifecycle(addr));
            assert_eq!(hits(&p), ["phr_decode_chunked", "phr_parse_request"].map(String::from).into(), "{gear} server bypasses picohttpparser");

            let p = Project::new(CLIENT);
            let flags = probe(&p, "picohttpparser", "#include <sys/types.h>\n#include \"picohttpparser.h\"", FUNCTIONS);
            link(&p, gear, &flags);
            let mut cmd = Command::new(p.0.join("app"));
            cmd.current_dir(&p.0).env("MAGIC_PROBE", p.0.join("hits"));
            converse(&mut cmd, gear);
            assert_eq!(hits(&p), ["phr_decode_chunked", "phr_parse_response"].map(String::from).into(), "{gear} client bypasses picohttpparser");
        }
    }

    #[test]
    fn cached_vendor_objects_are_reused_between_programs() {
        cached_once(
            "fn main() needs { io, net } {\n    print(http_request(\"GET\", \"bad\", {}, \"\").is_err())\n}\n",
            "import std/http as http\nfn main() needs { io, net } {\n    match http.listen(\"127.0.0.1:0\") {\n        Ok(srv) { http.close(srv) }\n        Err(e) { print(e) }\n    }\n}\n",
            &["picohttpparser"],
        );
    }

    #[test]
    fn hostile_and_legal_traffic_is_clean_under_address_and_leak_sanitizers() {
        let p = Project::new(SERVER);
        let command = sanitized(&p);
        with_server("sanitized", command, &p, |addr| {
            admit(addr, "sanitized");
            fragments(addr);
            lifecycle(addr);
            abandoned(addr, "sanitized");
            refuse(addr, &p, "sanitized");
        });
        let p = Project::new(CLIENT);
        converse(&mut sanitized(&p), "sanitized client");
    }
}
