pub mod common;
pub mod support;

use common::{Engine, Project, Running, accepts, exact, rejects, run};
use std::fs;
use std::time::Duration;
use support::{IO, connect, eof, expect, finish, line, local, send, wait_file};

const LINK: &str = r#"
import std/fs as fs

fn main() needs { fs } {
    let first: Result<bool, str> = fs.hard_link("api", "restart")
    assert first == Ok(true)
    let second: Result<bool, str> = fs_hard_link("api", "alias")
    assert second == Ok(true)
    assert fs.hard_link("api", "restart").is_err()
    assert fs_hard_link("other", "restart").is_err()
    assert fs.hard_link("api", "busy").is_err()
    assert fs.hard_link("absent", "new").is_err()
    assert fs_hard_link("absent", "another").is_err()
}
"#;

#[cfg(unix)]
fn hard_links(engine: Engine) {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let p = Project::new(LINK);
    let mut cmd = p.prepare(engine).unwrap();
    p.write("api", "initial");
    p.write("other", "different");
    p.write("busy", "occupied");
    let src = p.0.join("api");
    fs::set_permissions(&src, fs::Permissions::from_mode(0o751)).unwrap();
    let before = fs::metadata(&src).unwrap();
    let busy = fs::metadata(p.0.join("busy")).unwrap();
    exact(engine, &run(&mut cmd, b""), 0, "", "");
    for name in ["api", "restart", "alias"] {
        let m = fs::symlink_metadata(p.0.join(name)).unwrap();
        assert!(m.is_file());
        assert_eq!((m.dev(), m.ino()), (before.dev(), before.ino()));
        assert_eq!(m.mode() & 0o7777, 0o751);
        assert_eq!(m.nlink(), 3);
    }
    assert_eq!(fs::metadata(p.0.join("busy")).unwrap().ino(), busy.ino());
    assert_eq!(fs::read(p.0.join("busy")).unwrap(), b"occupied");
    assert_eq!(fs::read(p.0.join("other")).unwrap(), b"different");
    for name in ["absent", "new", "another"] {
        assert!(!p.0.join(name).try_exists().unwrap());
    }
    assert_eq!(fs::read(&src).unwrap(), b"initial");
    fs::write(&src, b"\0updated\xff").unwrap();
    assert_eq!(fs::read(p.0.join("restart")).unwrap(), b"\0updated\xff");
    fs::remove_file(src).unwrap();
    for name in ["restart", "alias"] {
        let path = p.0.join(name);
        assert_eq!(fs::read(&path).unwrap(), b"\0updated\xff");
        assert_eq!(fs::metadata(path).unwrap().nlink(), 2);
    }
}

#[test]
fn both_link_signatures_require_fs() {
    for call in ["fs_hard_link", "fs.hard_link"] {
        let src = format!("import std/fs as fs\nfn link() -> Result<bool, str> needs {{ fs }} {{ return {call}(\"a\", \"b\") }}");
        accepts(&src);
        rejects(&src.replace("needs { fs }", ""), "missing_capability");
        rejects(&src.replace("\"b\"", "42"), "type_mismatch");
    }
}

#[test]
fn wasm_denies_hard_links_at_the_capability_boundary() {
    accepts(LINK);
    let p = Project::new(LINK);
    let out = p.cli("build", &["--wasm", "main.mg", "-o", "link.wasm"], 1);
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("[wasm_capability_denied]") && err.contains("needs { fs }"), "{err}");
    assert!(!p.0.join("link.wasm").exists());
}

const SERVER: &str = r#"
import std/http as http

fn handle(c: i64) needs { net, fs, clock } {
    assert http_req_method(c) == "POST"
    assert http_req_path(c) == "/internal/convert"
    assert http_req_query(c) == "kind=video"
    let ctx = http_req_context(c)
    let token = http_req_header(c, "x-internal-token")
    if token != "secret" {
        let status = if token == "bad" { 401 } else { 403 }
        assert http_respond_full(c, status, {"Content-Type": "text/plain"}, "denied".as_bytes()).is_ok()
        return
    }
    assert fs_write_atomic("checked", "yes".as_bytes()).is_ok()
    while not fs_exists("allow").unwrap_or(false) { sleep_ms(1) }
    if http_req_header(c, "x-reader") == "text" {
        assert http_req_body(c) == "hello"
    }
    let body = http_req_body_bytes(c)
    assert http_req_body_bytes(c) == body
    assert http_respond_full(c, 200, {"Content-Type": "application/octet-stream"}, body).is_ok()
}

fn serve() -> Result<bool, str> needs { fs, net, async, clock } {
    let config = http.ServerConfig(max_body_bytes: 52428801, read_timeout_ms: 10000,
        write_timeout_ms: 115000, idle_timeout_ms: 30000, max_connections: 1024)
    let srv = http.listen_with("127.0.0.1:0", config)?
    defer http.close(srv)
    fs_write_atomic("port", to_str(http_local_port(srv)?).as_bytes())?
    while true {
        match http_accept_timeout(srv, 200)? {
            Some(c) {
                scope { spawn handle(c) }
                return Ok(true)
            }
            None {}
        }
    }
    return Err("unreachable")
}

fn main() needs { fs, net, async, clock } { assert serve() == Ok(true) }
"#;

const OFFSET: &str = "POST /internal/convert?kind=video HTTP/1.1\r\nHost: localhost\r\nContent-Length: 52428800\r\nExpect: 100-continue\r\nX-Internal-Token: bad\r\nConnection: close\r\n\r\n";

fn denied(engine: Engine) {
    let p = Project::new(SERVER);
    let mut cmd = p.prepare(engine).unwrap();
    for (token, policy, status) in [("bad", "close", 401), ("forbidden", "keep-alive", 403)] {
        let mut child = Running::start(&mut cmd, b"");
        let addr = local(wait_file(&p, &mut child, "port", IO).parse().unwrap());
        let mut s = connect(addr);
        s.get_ref().set_read_timeout(Some(Duration::from_millis(1500))).unwrap();
        send(&mut s, OFFSET.replace("bad", token).replace("close", policy));
        expect(&mut s, status, "close", b"denied");
        eof(&mut s);
        finish(engine, child, IO, "");
        fs::remove_file(p.0.join("port")).unwrap();
    }
}

fn allowed(engine: Engine) {
    use std::io::{ErrorKind, Read};
    let p = Project::new(SERVER);
    let mut cmd = p.prepare(engine).unwrap();
    for (framing, reader, wire, body) in [
        ("Content-Length: 5", "text", &b"hello"[..], &b"hello"[..]),
        ("Transfer-Encoding: chunked", "bytes", &b"2\r\n\xff\0\r\n2\r\nAB\r\n0\r\n\r\n"[..], &b"\xff\0AB"[..]),
    ] {
        let mut child = Running::start(&mut cmd, b"");
        let addr = local(wait_file(&p, &mut child, "port", IO).parse().unwrap());
        let mut s = connect(addr);
        send(&mut s, OFFSET.replace("bad", "secret").replace("Content-Length: 52428800", &format!("{framing}\r\nX-Reader: {reader}")));
        assert_eq!(wait_file(&p, &mut child, "checked", IO), "yes");
        s.get_ref().set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        let err = s.read(&mut [0]).expect_err("received a response before the handler requested the body");
        assert!(matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut));
        s.get_ref().set_read_timeout(Some(IO)).unwrap();
        p.write("allow", "");
        assert_eq!(line(&mut s), "HTTP/1.1 100 Continue");
        assert_eq!(line(&mut s), "");
        send(&mut s, wire);
        expect(&mut s, 200, "close", body);
        eof(&mut s);
        finish(engine, child, IO, "");
        for file in ["allow", "checked", "port"] {
            fs::remove_file(p.0.join(file)).unwrap();
        }
    }
}

macro_rules! host {
    ($name:ident, $engine:expr) => {
        mod $name {
            use super::*;

            #[cfg(unix)]
            #[test]
            fn hard_link_preserves_identity_permissions_and_conflicts() {
                hard_links($engine);
            }

            #[test]
            fn unauthorized_upload_gets_final_status_without_continue_or_body() {
                denied($engine);
            }

            #[test]
            fn only_first_body_access_sends_continue() {
                allowed($engine);
            }
        }
    };
}

host!(vm, Engine::Vm);
host!(dev, Engine::Dev);
host!(release, Engine::Release);
