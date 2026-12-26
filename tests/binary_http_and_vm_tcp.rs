pub mod common;
pub mod support;

use common::{HOSTS, Project, Running, rejects};
use std::fs;
use std::io::{ErrorKind, Read};
use std::net::{Ipv4Addr, Shutdown, TcpListener};
use std::process::Command;
use std::time::Duration;
use support::{IO, connect, eof, finish, local, send, wait_file};

const PEER: &str = r#"
import pathlib, socket, ssl, sys, time

case, scheme = sys.argv[1:]
tls = scheme == "https"
payload = pathlib.Path("payload.bin").read_bytes()
if tls:
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain("cert.pem", "key.pem")
listener = socket.socket()
listener.bind(("127.0.0.1", 0))
listener.listen(8)
listener.settimeout(10)
port = listener.getsockname()[1]
pathlib.Path("bound").write_text(str(port))
pathlib.Path("bound").rename("port")

def accept():
    raw, addr = listener.accept()
    assert addr[0] == "127.0.0.1"
    raw.settimeout(5)
    if tls:
        return context.wrap_socket(raw, server_side=True)
    return raw

def request(s, method, body):
    header = bytearray()
    while not header.endswith(b"\r\n\r\n"):
        part = s.recv(1)
        assert part and len(header) < 65536, header
        header.extend(part)
    lines = header[:-4].decode("ascii").split("\r\n")
    assert lines[0] == method + " /bucket/key?part=1 HTTP/1.1", lines[0]
    fields = {}
    for line in lines[1:]:
        name, value = line.split(":", 1)
        fields.setdefault(name.lower(), []).append(value.strip())
    assert fields["host"] == [f"127.0.0.1:{port}"], fields
    assert fields["x-probe"] == ["binary"], fields
    assert "transfer-encoding" not in fields
    assert fields["content-length"] == [str(len(body))], fields
    got = bytearray()
    while len(got) < len(body):
        chunk = s.recv(min(4093, len(body) - len(got)))
        assert chunk, len(got)
        got.extend(chunk)
    assert got == body, (len(got), len(body))

def retired(s):
    s.settimeout(2)
    try:
        assert s.recv(1) == b""
    except ConnectionResetError:
        pass

def response(s):
    s.sendall(b"HTTP/1.1 201 Created\r\nX-Id: uploaded\r\nContent-Length: 5\r\nConnection: keep-alive\r\n\r\n\x00\xff\x80\x00\xfe")

def chunks(s):
    s.sendall(b"HTTP/1.1 200 OK\r\nX-Id: chunks\r\nTransfer-Encoding: chunked\r\nConnection: keep-alive\r\n\r\n")
    for frame in [b"2\r\n\xff", b"\x00\r\n3\r\n\xfe\x80\x01\r\n", b"0\r\n\r\n"]:
        s.sendall(frame)

if case == "reuse":
    with accept() as s:
        request(s, "PUT", payload)
        response(s)
        request(s, "POST", b"")
        chunks(s)
        request(s, "POST", b"text")
        s.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 2\r\n\r\nok")
elif case == "stream":
    with accept() as s:
        request(s, "PATCH", payload)
        chunks(s)
        retired(s)
elif case == "cancel":
    with accept() as s:
        request(s, "PUT", payload)
        pathlib.Path("cancel").touch()
        retired(s)
    with accept() as s:
        request(s, "PUT", payload)
        start = time.monotonic()
        s.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 44\r\nConnection: keep-alive\r\n\r\n\x00")
        retired(s)
        assert time.monotonic() - start >= 0.15
    with accept() as s:
        request(s, "PUT", payload)
        response(s)
elif case == "lost":
    with accept() as s:
        request(s, "PUT", payload)
        response(s)
        request(s, "POST", payload)
elif case in ("untrusted", "wrongname"):
    try:
        with accept() as s:
            raise AssertionError("accepted invalid certificate")
    except ssl.SSLError:
        pass
else:
    raise AssertionError(case)
listener.settimeout(0.35)
try:
    extra, _ = listener.accept()
    extra.close()
    raise AssertionError("unexpected new connection or replay")
except socket.timeout:
    pass
print("verified")
"#;

const REQUEST: &str = r#"
fn exercise() -> Result<bool, str> needs { io, async, fs, net } {
    let argv = args()?
    let payload = fs_read_bytes("payload.bin")?
    let headers: Map<str, str> = {"X-Probe": "binary"}
    let root = ctx_background()
    let (status, fields, body) = http_request_ctx_bytes(root, "PUT", argv[0], headers, payload)?
    assert status == 201 and fields.get("x-id") == Some("uploaded")
    assert hex_encode(body) == "00ff8000fe"
    assert payload == fs_read_bytes("payload.bin")?
    let empty: [u8] = []
    let (code, h, data) = http_request_ctx_bytes(root, "POST", argv[0], headers, empty)?
    assert code == 200 and h.get("x-id") == Some("chunks") and hex_encode(data) == "ff00fe8001"
    let (legacy, _, text) = http_request_ctx(root, "POST", argv[0], headers, "text")?
    assert legacy == 200 and text == "ok"
    return Ok(true)
}
fn main() needs { io, async, fs, net } { assert exercise() == Ok(true); print("ok") }
"#;

const STREAM: &str = r#"
fn exercise() -> Result<bool, str> needs { io, net, fs } {
    let argv = args()?
    let payload = fs_read_bytes("payload.bin")?
    let (h, status, fields) = http_client_open_bytes("PATCH", argv[0], {"X-Probe": "binary"}, payload, 4000)?
    assert status == 200 and fields.get("x-id") == Some("chunks")
    let mut body: [u8] = []
    while true {
        let chunk = http_client_read(h, 2, 4000)?
        if chunk.len() == 0 { break }
        assert chunk.len() <= 2
        body.extend(chunk)
    }
    http_client_close(h)
    http_client_close(h)
    assert http_client_read(h, 1, 100) == Err("invalid stream handle")
    assert hex_encode(body) == "ff00fe8001"
    return Ok(true)
}
fn main() needs { io, net, fs } { assert exercise() == Ok(true); print("ok") }
"#;

const CANCEL: &str = r#"
fn stop(ctx: Context) needs { fs, clock, async } {
    while not fs_exists("cancel").unwrap_or(false) { sleep_ms(2) }
    ctx_cancel(ctx)
}
fn exercise() -> Result<bool, str> needs { io, async, fs, net, clock } {
    let argv = args()?
    let data = fs_read_bytes("payload.bin")?
    let h: Map<str, str> = {"X-Probe": "binary"}
    let root = ctx_background()
    let child = ctx_with_cancel(root)
    scope {
        spawn stop(child)
        assert http_request_ctx_bytes(child, "PUT", argv[0], h, data) == Err("cancelled")
    }
    let timed = ctx_with_timeout(root, 700)
    assert http_request_ctx_bytes(timed, "PUT", argv[0], h, data) == Err("deadline exceeded")
    let (status, _, reply) = http_request_ctx_bytes(root, "PUT", argv[0], h, data)?
    assert status == 201 and hex_encode(reply) == "00ff8000fe"
    return Ok(true)
}
fn main() needs { io, async, fs, net, clock } { assert exercise() == Ok(true); print("ok") }
"#;

fn url(scheme: &str, port: u16) -> String {
    format!("{scheme}:{0}{0}127.0.0.1:{port}/bucket/key?part=1", '/')
}

fn wire(source: &str, scenario: &str, scheme: &str) {
    let p = Project::new(source);
    let mut body: Vec<u8> = (0..=255).cycle().take(65_792).collect();
    body.extend_from_slice(&[0, 255, 128, 13, 10, 0]);
    fs::write(p.0.join("payload.bin"), body).unwrap();
    if scheme == "https" {
        let san = if scenario == "wrongname" { "IP:127.0.0.2" } else { "IP:127.0.0.1" };
        let cert = Command::new("openssl").current_dir(&p.0).args([
            "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=loopback",
            "-addext", &format!("subjectAltName={san}"), "-keyout", "key.pem", "-out", "cert.pem",
        ]).output().unwrap();
        assert!(cert.status.success(), "{cert:?}");
    }
    for engine in HOSTS {
        for name in ["port", "cancel"] {
            let path = p.0.join(name);
            if path.exists() { fs::remove_file(path).unwrap(); }
        }
        let mut client = p.prepare(engine).unwrap();
        let mut peer = Running::start(Command::new("python3").current_dir(&p.0)
            .args(["-I", "-B", "-c", PEER, scenario, scheme]), b"");
        let port = wait_file(&p, &mut peer, "port", IO).parse::<u16>().unwrap();
        client.arg(url(scheme, port));
        if scheme == "https" {
            if scenario == "untrusted" {
                client.env_remove("SSL_CERT_FILE").env_remove("SSL_CERT_DIR");
            } else {
                client.env("SSL_CERT_FILE", p.0.join("cert.pem"));
            }
        }
        let child = Running::start(&mut client, b"");
        finish(engine, child, Duration::from_secs(12), "ok\n");
        finish(engine, peer, IO, "verified\n");
    }
}

#[test]
fn http_binary_put_empty_post_and_text_share_one_socket() {
    wire(REQUEST, "reuse", "http");
}

#[test]
fn https_binary_put_empty_post_and_text_share_one_tls_session() {
    wire(REQUEST, "reuse", "https");
}

#[test]
fn byte_uploads_can_also_stream_binary_responses() {
    for scheme in ["http", "https"] { wire(STREAM, "stream", scheme); }
}

#[test]
fn tls_must_validate_trust_and_the_requested_identity() {
    for scenario in ["untrusted", "wrongname"] {
        wire(r#"
fn main() needs { io, net, async } {
    let argv = args().unwrap_or(["missing"])
    let b: [u8] = [255, 0]
    assert http_request_ctx_bytes(ctx_background(), "PUT", argv[0], {}, b).is_err()
    print("ok")
}
"#, scenario, "https");
    }
}

#[test]
fn cancellation_before_headers_and_deadline_mid_body_retire_each_transport() {
    for scheme in ["http", "https"] { wire(CANCEL, "cancel", scheme); }
}

#[test]
fn a_lost_response_on_a_reused_connection_does_not_replay_a_post() {
    for scheme in ["http", "https"] {
        wire(r#"
fn exercise() -> Result<bool, str> needs { io, net, fs, async } {
    let argv = args()?
    let h: Map<str, str> = {"X-Probe": "binary"}
    let data = fs_read_bytes("payload.bin")?
    let ctx = ctx_background()
    let (code, _, _) = http_request_ctx_bytes(ctx, "PUT", argv[0], h, data)?
    assert code == 201
    assert http_request_ctx_bytes(ctx, "POST", argv[0], h, data).is_err()
    return Ok(true)
}
fn main() needs { io, net, fs, async } { assert exercise() == Ok(true); print("ok") }
"#, "lost", scheme);
    }
}

#[test]
fn precancelled_requests_and_invalid_lengths_do_not_connect() {
    let p = Project::new(r#"
fn main() needs { io, net, async } {
    let argv = args().unwrap_or(["missing"])
    let root = ctx_background()
    let dead = ctx_with_cancel(root)
    ctx_cancel(dead)
    let b: [u8] = [255, 0, 254]
    for target in argv {
        assert http_request_ctx_bytes(dead, "PUT", target, {}, b) == Err("cancelled")
        assert http_request_ctx_bytes(root, "POST", target, {"Content-Length": "2"}, b) == Err("invalid content length")
        assert http_request_ctx_bytes(root, "POST", target, {"Transfer-Encoding": "chunked"}, b) == Err("invalid header")
    }
    print("ok")
}
"#);
    for engine in HOSTS {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut cmd = p.prepare(engine).unwrap();
        cmd.arg(url("http", port)).arg(url("https", port));
        finish(engine, Running::start(&mut cmd, b""), IO, "ok\n");
        assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    }
}

#[test]
fn byte_api_types_capabilities_and_lock_rules_are_checked() {
    for needs in ["net", "async"] {
        rejects(&format!(r#"fn bad(c: Context, b: [u8]) needs {{ {needs} }} {{
            let _ = http_request_ctx_bytes(c, "PUT", "local", {{}}, b)
        }}"#), "missing_capability");
    }
    rejects(r#"fn bad() { let _ = http_client_open_bytes("PUT", "local", {}, [0], 100) }"#, "missing_capability");
    rejects(r#"fn bad(c: Context) needs { async, net } { let _ = http_request_ctx_bytes(c, "PUT", "local", {}, "text") }"#, "type_mismatch");
    rejects(r#"fn bad(c: Context, b: [u8]) needs { async, net } { let _ = http_request_ctx(c, "PUT", "local", {}, b) }"#, "type_mismatch");
    rejects(r#"fn bad() needs { net } {
        let _ = http_client_open_bytes("PUT", "local", {}, "text", 10)
    }"#, "type_mismatch");
    rejects(r#"fn bad(c: Context) needs { async, net } {
        let _ = http_request_ctx_bytes(c, "PUT", "local", {})
    }"#, "arity_mismatch");
    rejects(r#"fn bad(m: Mutex<i64>, b: [u8]) needs { net } {
        lock m as n { let _ = http_client_open_bytes("PUT", "local", {}, b, 10) }
    }"#, "suspend_in_lock");
    rejects(r#"fn bad(m: Mutex<i64>, b: [u8]) needs { async, net } {
        lock m as n { let _ = http_request_ctx_bytes(ctx_background(), "PUT", "local", {}, b) }
    }"#, "suspend_in_lock");
}

const SERVER: &str = r#"
fn serve() -> Result<bool, str> needs { fs, net, async, clock } {
    let listener = tcp_listen(0)
    assert listener >= 0
    let port = tcp_local_port(listener)?
    fs_write_atomic("ready", str_to_bytes(to_str(port)))?
    let c = tcp_accept(listener)
    assert c >= 0 and c != listener
    assert tcp_set_timeout(c, 80)?
    assert tcp_read(c, 1) == Err("timeout")
    assert tcp_set_timeout(c, 2500)?
    let root = ctx_background()
    assert tcp_read_ctx(ctx_with_timeout(root, 100), c, 1) == Err("deadline exceeded")
    assert tcp_write(c, [0, 255])? == 2
    let first = tcp_read(c, 1)?
    assert hex_encode(first) == "fe"
    let dead = ctx_with_cancel(root)
    ctx_cancel(dead)
    assert tcp_read_ctx(dead, c, 1) == Err("cancelled")
    assert tcp_read(c, -1) == Err("invalid max_bytes")
    assert tcp_read_ctx(root, c, 0)?.len() == 0
    let mut message = first.copy()
    while message.len() < 9 {
        let part = tcp_read_ctx(root, c, 2)?
        assert part.len() > 0 and part.len() <= 2
        message.extend(part)
    }
    assert hex_encode(message) == "fe0000000480ff0100"
    assert tcp_read(c, 1)?.len() == 0
    assert tcp_read_ctx(root, c, 1)?.len() == 0
    assert tcp_write(c, message)? == 9
    tcp_close(c)
    tcp_close(c)
    let next = tcp_accept(listener)
    assert next >= 0 and next != c
    assert tcp_read(c, 1) == Err("invalid connection handle")
    assert tcp_read_ctx(root, c, 1) == Err("invalid connection handle")
    assert tcp_write(c, [1]) == Err("invalid connection handle")
    assert tcp_set_timeout(c, 1) == Err("invalid connection handle")
    tcp_close(c)
    tcp_close(listener)
    assert tcp_local_port(listener) == Err("invalid listener handle")
    assert tcp_accept(listener) == -1
    assert tcp_write(next, "ok") == 2
    assert tcp_write(next, [0, 255])? == 2
    tcp_close(next)
    return Ok(true)
}
fn main() needs { io, fs, net, async, clock } { assert serve() == Ok(true); print("ok") }
"#;

#[test]
fn accepted_stream_survives_timeout_and_cancellation_and_rejects_stale_ids() {
    for engine in HOSTS {
        let p = Project::new(SERVER);
        let mut child = Running::start(&mut p.prepare(engine).unwrap(), b"");
        let addr = local(wait_file(&p, &mut child, "ready", IO).parse().unwrap());
        let mut peer = connect(addr);
        let mut ack = [0; 2];
        peer.read_exact(&mut ack).unwrap();
        assert_eq!(ack, [0, 255]);
        let data = [254, 0, 0, 0, 4, 128, 255, 1, 0];
        for bytes in data.chunks(2) { send(&mut peer, bytes); }
        peer.get_ref().shutdown(Shutdown::Write).unwrap();
        let mut reply = [0; 9];
        peer.read_exact(&mut reply).unwrap();
        assert_eq!(reply, data);
        eof(&mut peer);
        let mut second = connect(addr);
        let mut mixed = [0; 4];
        second.read_exact(&mut mixed).unwrap();
        assert_eq!(mixed, [b'o', b'k', 0, 255]);
        eof(&mut second);
        finish(engine, child, IO, "ok\n");
    }
}

#[test]
fn dialed_and_accepted_handles_share_one_collision_free_binary_namespace() {
    let p = Project::new(r#"
fn exchange() -> Result<bool, str> needs { net, async } {
    let server = tcp_listen(0)
    let port = tcp_local_port(server)?
    let client = tcp_connect("127.0.0.1:" + to_str(port))?
    let peer = tcp_accept(server)
    assert peer >= 0 and client != peer and client != server and peer != server
    assert tcp_set_timeout(client, 2000)? and tcp_set_timeout(peer, 2000)?
    assert tcp_read(server, 1) == Err("invalid connection handle")
    assert tcp_local_port(peer) == Err("invalid listener handle")
    assert tcp_write(client, [255])? == 1
    assert hex_encode(tcp_read_ctx(ctx_background(), peer, 1)?) == "ff"
    assert tcp_write(peer, [128])? == 1
    assert hex_encode(tcp_read(client, 1)?) == "80"
    tcp_close(peer)
    assert tcp_read(client, 1)?.len() == 0
    tcp_close(client)
    tcp_close(server)
    return Ok(true)
}
fn main() needs { io, net, async } { assert exchange() == Ok(true); print("ok") }
"#);
    for engine in HOSTS {
        finish(engine, Running::start(&mut p.prepare(engine).unwrap(), b""), IO, "ok\n");
    }
}

#[test]
fn legacy_text_reader_and_binary_writer_can_use_one_accepted_connection() {
    let src = r#"
fn serve() -> Result<bool, str> needs { net, fs } {
    let s = tcp_listen(0)
    let port = tcp_local_port(s)?
    fs_write_atomic("ready", str_to_bytes(to_str(port)))?
    let c = tcp_accept(s)
    assert tcp_set_timeout(c, 2500)?
    let text: str = tcp_read(c)
    assert text.starts_with("GET /test HTTP/1.1")
    assert tcp_write(c, [255, 0])? == 2
    tcp_close(c)
    tcp_close(s)
    return Ok(true)
}
fn main() needs { io, net, fs } { assert serve() == Ok(true); print("ok") }
"#;
    for engine in HOSTS {
        let p = Project::new(src);
        let mut child = Running::start(&mut p.prepare(engine).unwrap(), b"");
        let mut s = connect(local(wait_file(&p, &mut child, "ready", IO).parse().unwrap()));
        support::get(&mut s, "/test");
        let mut data = [0; 2];
        s.read_exact(&mut data).unwrap();
        assert_eq!(data, [255, 0]);
        eof(&mut s);
        finish(engine, child, IO, "ok\n");
    }
}
