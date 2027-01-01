pub mod common;
pub mod support;

use common::{HOSTS, Project, Running, accepts, rejects};
use support::*;

const WS: &str = r#"
import std/http as http
import std/ws

fn read_exact(c: i64, n: i64) -> Result<[u8], str> needs { net } {
    let mut wire: [u8] = []
    while wire.len() < n {
        let data = tcp_read(c, n - wire.len())?
        if data.is_empty() { return Err("early EOF") }
        wire.extend(data)
    }
    return Ok(wire)
}

fn frame(c: i64, role: ws.Role, opcode: i64, size: i64) -> Result<[u8], str> needs { net } {
    let mut wire = read_exact(c, 2)?
    wire.extend(read_exact(c, size - 2)?)
    match ws.decode_frame(wire, role, 128) {
        Ok(d) {
            assert d.fin and d.opcode == opcode and d.consumed == size
            return Ok(d.payload)
        }
        Err(_) { return Err("bad frame") }
    }
}

fn write_all(c: i64, wire: [u8]) needs { net } {
    assert tcp_write(c, wire) == Ok(wire.len())
}

fn take(req: http.Request) -> Result<i64, str> needs { net } {
    let mut raw = req.method + " " + req.path + " HTTP/1.1\r\n"
    for k in req.headers.keys() {
        raw = raw + k + ": " + req.header(k) + "\r\n"
    }
    match ws.parse_handshake(raw + "\r\n") {
        Err(_) { return Err("bad handshake") }
        Ok(hs) {
            let reply = ws.handshake_reply(hs.key, "chat")
            assert reply.status == 101
            let c = http.upgrade(req, reply.headers)?
            assert http_req_upgrade(req.conn, reply.headers).is_err()
            assert req.respond_text(200, "late").is_err()
            http_close(req.conn)
            return Ok(c)
        }
    }
}

fn exchange(c: i64) -> Result<bool, str> needs { net } {
    defer tcp_close(c)
    assert tcp_set_timeout(c, 5000)?
    let text = frame(c, ws.Role.Server, ws.op_text(), 9)?
    write_all(c, ws.encode_text(bytes_to_str(text)?, []))
    let data = frame(c, ws.Role.Server, ws.op_binary(), 9)?
    write_all(c, ws.encode_binary(data, []))
    let ping = frame(c, ws.Role.Server, ws.op_ping(), 7)?
    write_all(c, ws.encode_pong(ping, []))
    let close = frame(c, ws.Role.Server, ws.op_close(), 11)?
    assert hex_encode(close) == "03e8627965"
    write_all(c, ws.encode_close(1000, "bye", []))
    return Ok(true)
}

fn worker(c: i64) needs { net } { assert exchange(c) == Ok(true) }

fn server() -> Result<bool, str> needs { net, async, fs } {
    let srv = http.listen("127.0.0.1:0")?
    fs_write_atomic("port", str_to_bytes(to_str(http.local_port(srv)?)))?
    scope {
        for i in 0..2 {
            let req = http.accept(srv)?
            let c = take(req)?
            spawn worker(c)
        }
        for i in 0..2 {
            let req = http.accept(srv)?
            req.respond_text(200, req.path)?
        }
        http.close(srv)
        fs_write_text("closed", "yes")?
    }
    return Ok(true)
}

fn client(addr: str, name: str) -> Result<bool, str> needs { net, fs, clock } {
    let c = tcp_connect(addr)?
    defer tcp_close(c)
    assert tcp_set_timeout(c, 5000)?
    let mask: [u8] = [8, 19, 0, 254]
    let extra = {"Sec-WebSocket-Protocol": "chat"}
    let header = ws.client_handshake(addr, "/" + name, "dGhlIHNhbXBsZSBub25jZQ==", extra)
    let mut wire = str_to_bytes(header)
    wire.extend(ws.encode_text(name, mask))
    write_all(c, wire)
    let mut reply = ""
    while not reply.ends_with("\r\n\r\n") {
        assert reply.len() < 4096
        reply = reply + bytes_to_str(read_exact(c, 1)?)?
    }
    assert reply.starts_with("HTTP/1.1 101 Switching Protocols\r\n")
    let mut headers: Map<str, str> = {}
    for field in reply.split("\r\n") {
        let colon = field.find(":")
        if colon > 0 {
            let key = field.slice(0, colon).to_lower()
            assert not headers.contains(key)
            headers.set(key, field.slice(colon + 1, field.len()).trim())
        }
    }
    assert ws.header_get(headers, "connection").to_lower() == "upgrade"
    assert ws.header_get(headers, "upgrade").to_lower() == "websocket"
    assert ws.header_get(headers, "sec-websocket-accept") == "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
    assert ws.header_get(headers, "sec-websocket-protocol") == "chat"
    assert not headers.contains("content-length") and not headers.contains("transfer-encoding")
    assert bytes_to_str(frame(c, ws.Role.Client, ws.op_text(), 5)?)? == name
    fs_write_text(name, "ready")?
    while not fs_exists("closed")? { sleep_ms(2) }
    let data: [u8] = [0, 255, 128]
    write_all(c, ws.encode_binary(data, mask))
    assert frame(c, ws.Role.Client, ws.op_binary(), 5)? == data
    write_all(c, ws.encode_ping([42], mask))
    assert hex_encode(frame(c, ws.Role.Client, ws.op_pong(), 3)?) == "2a"
    write_all(c, ws.encode_close(1000, "bye", mask))
    assert hex_encode(frame(c, ws.Role.Client, ws.op_close(), 7)?) == "03e8627965"
    assert tcp_read(c, 1)?.is_empty()
    return Ok(true)
}

fn main() needs { net, io, async, fs, clock, env } {
    let argv = args().unwrap_or([])
    if argv.is_empty() {
        assert server() == Ok(true)
    } else {
        assert client(argv[0], env_get("WS_NAME").unwrap_or("")) == Ok(true)
    }
}
"#;

#[test]
fn pipelined_frames_survive_takeover_keep_alive_traffic_and_listener_close() {
    accepts(WS);
    for engine in HOSTS {
        let p = Project::new(WS);
        let mut cmd = p.prepare(engine).unwrap();
        cmd.env("MAGIC_THREADS", "4");
        let mut server = Running::start(&mut cmd, b"");
        let addr = local(wait_file(&p, &mut server, "port", IO).parse().unwrap());
        cmd.arg(addr.to_string());
        let mut one = Running::start(cmd.env("WS_NAME", "one"), b"");
        wait_file(&p, &mut one, "one", IO);
        let mut two = Running::start(cmd.env("WS_NAME", "two"), b"");
        wait_file(&p, &mut two, "two", IO);
        let mut http = connect(addr);
        for path in ["/first", "/second"] {
            get(&mut http, path);
            ok(&mut http, path.as_bytes());
        }
        finish(engine, one, IO, "");
        finish(engine, two, IO, "");
        finish(engine, server, IO, "");
    }
}

#[test]
fn takeover_requires_net() {
    for call in ["http.upgrade(req, {})", "http_req_upgrade(req.conn, {})"] {
        let source = format!("import std/http as http\nfn take(req: http.Request) -> Result<i64, str> needs {{ net }} {{ return {call} }}");
        accepts(&source);
        rejects(&source.replace("needs { net }", ""), "missing_capability");
    }
}
