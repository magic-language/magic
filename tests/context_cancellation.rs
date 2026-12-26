pub mod common;
pub mod support;

use common::{HOSTS, Project, Running, rejects};
use std::io::{ErrorKind, Read};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};
use support::*;

const WAKE: Duration = Duration::from_millis(1000);

fn all_hosts(source: &str) {
    let p = Project::new(source);
    for engine in HOSTS {
        let mut cmd = p.prepare(engine).unwrap();
        cmd.env("MAGIC_THREADS", "1");
        finish(engine, Running::start(&mut cmd, b""), IO, "ok\n");
    }
}

fn listener() -> TcpListener {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    listener
}

fn accept(listener: &TcpListener, child: &mut Running) -> Socket {
    let start = Instant::now();
    loop {
        match listener.accept() {
            Ok((stream, addr)) => {
                assert!(addr.ip().is_loopback());
                stream.set_nonblocking(false).unwrap();
                return socket(stream);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                assert!(!child.done(), "client exited before connect");
                assert!(start.elapsed() < IO, "client failed to connect");
                thread::sleep(Duration::from_millis(2));
            }
            Err(e) => panic!("{e}"),
        }
    }
}

fn no_connection(listener: &TcpListener) {
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[test]
fn tree_cancellation_is_downward_sticky_idempotent_and_inherited_at_birth() {
    all_hosts(r#"
fn main() needs { async, clock, io } {
    let root: Context = ctx_background()
    assert ctx_remaining_ms(root) == -1
    assert ctx_err(root) == None and not ctx_is_done(root)
    let parent = ctx_with_cancel(root)
    let a = ctx_with_cancel(parent)
    let b = ctx_with_timeout(parent, 5000)
    let leaf = ctx_with_cancel(b)
    let alias = a
    ctx_cancel(alias)
    ctx_cancel(a)
    assert ctx_is_done(a) and ctx_err(a) == Some("cancelled")
    assert ctx_remaining_ms(a) == 0
    assert not ctx_is_done(parent) and not ctx_is_done(b)
    ctx_cancel(parent)
    assert ctx_err(b) == Some("cancelled")
    assert ctx_err(leaf) == Some("cancelled")
    assert ctx_is_done(ctx_with_cancel(leaf))
    assert ctx_err(ctx_with_timeout(parent, 2000)) == Some("cancelled")
    ctx_cancel(root)
    assert not ctx_is_done(root)
    assert ctx_err(ctx_with_cancel(root)) == None
    print("ok")
}
"#);
}

#[test]
fn minimum_monotonic_deadline_wins_and_sleep_returns_the_first_reason() {
    all_hosts(r#"
fn main() needs { async, clock, io } {
    let root = ctx_background()
    assert sleep_ctx(root, 0) == Ok(true)
    let start = now_ms()
    let p = ctx_with_timeout(root, 180)
    let child = ctx_with_timeout(p, 5000)
    let initial = ctx_remaining_ms(child)
    assert initial > 0 and initial <= 180
    assert sleep_ctx(child, 25) == Ok(true)
    assert ctx_remaining_ms(child) < initial
    assert sleep_ctx(child, 30000) == Err("deadline exceeded")
    let elapsed = now_ms() - start
    assert elapsed >= 150 and elapsed < 1000
    assert ctx_is_done(p) and ctx_remaining_ms(child) == 0
    ctx_cancel(p)
    assert ctx_err(p) == Some("deadline exceeded")
    assert ctx_err(ctx_with_cancel(p)) == Some("deadline exceeded")
    let long = ctx_with_timeout(root, 5000)
    let short = ctx_with_timeout(long, 35)
    assert sleep_ctx(short, 5000) == Err("deadline exceeded")
    assert not ctx_is_done(long)
    for n in [-1, 0] {
        let expired = ctx_with_timeout(long, n)
        assert ctx_is_done(expired)
        assert sleep_ctx(expired, 0) == Err("deadline exceeded")
    }
    let first = ctx_with_timeout(root, 20)
    ctx_cancel(first)
    sleep_ms(40)
    assert ctx_err(first) == Some("cancelled")
    print("ok")
}
"#);
}

#[test]
fn cancelling_one_parent_wakes_parked_sleep_send_and_receive_without_late_delivery() {
    all_hosts(r#"
fn sleeper(ctx: Context, ready: chan<i64>, done: chan<i64>) needs { async, clock } {
    send(ready, 1)
    assert sleep_ctx(ctx, 30000) == Err("cancelled")
    send(done, 1)
}
fn reader(ctx: Context, ready: chan<i64>, done: chan<i64>, empty: chan<i64>) needs { async } {
    send(ready, 1)
    assert chan_recv_ctx(ctx, empty) == Err("cancelled")
    send(done, 2)
}
fn writer(ctx: Context, ready: chan<i64>, done: chan<i64>, full: chan<i64>) needs { async } {
    send(ready, 1)
    assert chan_send_ctx(ctx, full, 99) == Err("cancelled")
    send(done, 4)
}
fn main() needs { async, clock, io } {
    let root = ctx_background()
    let parent = ctx_with_cancel(root)
    let ctx = ctx_with_cancel(parent)
    let ready: chan<i64> = chan(3)
    let done: chan<i64> = chan(3)
    let full: chan<i64> = chan(1)
    let empty: chan<i64> = chan(1)
    send(full, 7)
    scope {
        spawn sleeper(ctx, ready, done)
        spawn reader(ctx, ready, done, empty)
        spawn writer(ctx, ready, done, full)
        for i in 0..3 { assert recv(ready) == 1 }
        sleep_ms(60)
        assert recv_timeout(done, 0) == None
        let start = now_ms()
        ctx_cancel(parent)
        let mut total = 0
        for i in 0..3 { total += recv_timeout(done, 800).unwrap_or(0) }
        assert total == 7 and now_ms() - start < 1000
    }
    assert chan_recv_ctx(ctx, full) == Err("cancelled")
    assert recv(full) == 7 and recv_timeout(full, 10) == None
    assert chan_send_ctx(ctx, empty, 9) == Err("cancelled")
    assert recv_timeout(empty, 10) == None
    assert chan_send_ctx(root, empty, 42) == Ok(true)
    assert chan_recv_ctx(root, empty) == Ok(42)
    print("ok")
}
"#);
}

#[test]
fn channel_deadlines_unlink_waiters_and_success_preserves_payload_isolation() {
    all_hosts(r#"
fn main() needs { async, clock, io } {
    let root = ctx_background()
    let ch: chan<i64> = chan(0)
    let begin = now_ms()
    assert chan_recv_ctx(ctx_with_timeout(root, 80), ch) == Err("deadline exceeded")
    assert chan_send_ctx(ctx_with_timeout(root, 80), ch, 17) == Err("deadline exceeded")
    assert now_ms() - begin >= 130 and now_ms() - begin < 1000
    assert recv_timeout(ch, 10) == None
    let buffered: chan<[i64]> = chan(2)
    let mut values = [3, 4]
    assert chan_send_ctx(root, buffered, values) == Ok(true)
    values[0] = 10
    assert chan_send_ctx(root, buffered, values) == Ok(true)
    assert chan_recv_ctx(root, buffered) == Ok([3, 4])
    assert chan_recv_ctx(root, buffered) == Ok([10, 4])
    print("ok")
}
"#);
}

#[test]
fn pre_cancelled_network_calls_never_reach_the_peer() {
    let p = Project::new(r#"
fn main() needs { net, async, io } {
    let argv = args().unwrap_or(["missing"])
    let dead = ctx_with_cancel(ctx_background())
    ctx_cancel(dead)
    assert tcp_connect_ctx(dead, argv[0]) == Err("cancelled")
    assert http_request_ctx(dead, "POST", argv[1], {}, "never") == Err("cancelled")
    print("ok")
}
"#);
    for engine in HOSTS {
        let peer = listener();
        let addr = peer.local_addr().unwrap();
        let mut cmd = p.prepare(engine).unwrap();
        cmd.arg(addr.to_string()).arg(format!("http:{0}{0}{addr}/never", '/'));
        finish(engine, Running::start(&mut cmd, b""), IO, "ok\n");
        no_connection(&peer);
    }
}

#[test]
fn cancelled_tcp_read_keeps_the_socket_usable_and_does_not_consume_later_bytes() {
    let p = Project::new(r#"
fn cancel_when_ready(ctx: Context) needs { async, fs, clock } {
    while not fs_exists("cancel").unwrap_or(false) { sleep_ms(2) }
    ctx_cancel(ctx)
}
fn client() -> Result<bool, str> needs { net, io, async, clock, fs } {
    let root = ctx_background()
    let argv = args()?
    let c = tcp_connect_ctx(ctx_with_timeout(root, 3000), argv[0])?
    defer tcp_close(c)
    let ctx = ctx_with_cancel(root)
    scope {
        spawn cancel_when_ready(ctx)
        assert tcp_write(c, str_to_bytes("start"))? == 5
        assert tcp_read_ctx(ctx, c, 4) == Err("cancelled")
    }
    assert tcp_read_ctx(ctx_with_timeout(root, 100), c, 4) == Err("deadline exceeded")
    assert tcp_write(c, str_to_bytes("awake"))? == 5
    let data = tcp_read_ctx(root, c, 1)?
    assert hex_encode(data) == "ff"
    assert tcp_read_ctx(root, c, 1)?.len() == 0
    return Ok(true)
}
fn main() needs { net, io, async, clock, fs } {
    assert client() == Ok(true)
    print("ok")
}
"#);
    for engine in HOSTS {
        let _ = std::fs::remove_file(p.0.join("cancel"));
        let peer = listener();
        let mut cmd = p.prepare(engine).unwrap();
        cmd.arg(peer.local_addr().unwrap().to_string());
        let mut child = Running::start(&mut cmd, b"");
        let mut s = accept(&peer, &mut child);
        let mut word = [0; 5];
        s.read_exact(&mut word).unwrap();
        assert_eq!(&word, b"start");
        thread::sleep(Duration::from_millis(60));
        let start = Instant::now();
        p.write("cancel", "");
        s.read_exact(&mut word).unwrap();
        assert_eq!(&word, b"awake");
        assert!((Duration::from_millis(80)..WAKE).contains(&start.elapsed()));
        send(&mut s, [0xff]);
        s.get_ref().shutdown(std::net::Shutdown::Write).unwrap();
        eof(&mut s);
        finish(engine, child, WAKE, "ok\n");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn pending_loopback_connect_obeys_a_deadline() {
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn listen(fd: i32, backlog: i32) -> i32;
    }
    let p = Project::new(r#"
fn main() needs { net, async, clock, io } {
    let argv = args().unwrap_or(["missing"])
    let start = now_ms()
    let ctx = ctx_with_timeout(ctx_background(), 160)
    assert tcp_connect_ctx(ctx, argv[0]) == Err("deadline exceeded")
    assert now_ms() - start >= 130 and now_ms() - start < 1000
    print("ok")
}
"#);
    for engine in HOSTS {
        let mut cmd = p.prepare(engine).unwrap();
        let peer = listener();
        let addr = peer.local_addr().unwrap();
        assert_eq!(unsafe { listen(peer.as_raw_fd(), 1) }, 0);
        let mut pending = Vec::new();
        loop {
            assert!(pending.len() < 8, "loopback accept queue did not fill");
            match TcpStream::connect_timeout(&addr, Duration::from_millis(80)) {
                Ok(s) => pending.push(s),
                Err(e) if e.kind() == ErrorKind::TimedOut => break,
                Err(e) => panic!("failed to establish local backlog fixture: {e}"),
            }
        }
        cmd.arg(addr.to_string());
        finish(engine, Running::start(&mut cmd, b""), IO, "ok\n");
        drop(pending);
    }
}

fn request_head(s: &mut Socket) {
    assert_eq!(line(s), "GET /stall HTTP/1.1");
    for _ in 0..100 {
        if line(s).is_empty() {
            return;
        }
    }
    panic!("unterminated request");
}

#[test]
fn http_cancel_during_headers_and_deadline_during_body_retire_the_socket() {
    let p = Project::new(r#"
fn stop(ctx: Context) needs { fs, clock, async } {
    while not fs_exists("cancel").unwrap_or(false) { sleep_ms(2) }
    ctx_cancel(ctx)
}
fn request_all() -> Result<bool, str> needs { io, async, net, clock, fs } {
    let argv = args()?
    let url = argv[0]
    let root = ctx_background()
    let ctx = ctx_with_cancel(root)
    scope {
        spawn stop(ctx)
        assert http_request_ctx(ctx, "GET", url, {}, "") == Err("cancelled")
    }
    let deadline = ctx_with_timeout(root, 300)
    assert http_request_ctx(deadline, "GET", url, {}, "") == Err("deadline exceeded")
    let (status, headers, body) = http_request_ctx(root, "GET", url, {}, "")?
    assert status == 201 and headers.get("x-id") == Some("3") and body == "fresh"
    return Ok(true)
}
fn main() needs { io, async, net, clock, fs } {
    assert request_all() == Ok(true)
    print("ok")
}
"#);
    for engine in HOSTS {
        let _ = std::fs::remove_file(p.0.join("cancel"));
        let peer = listener();
        let addr = peer.local_addr().unwrap();
        let mut cmd = p.prepare(engine).unwrap();
        cmd.arg(format!("http:{0}{0}{addr}/stall", '/'));
        let mut child = Running::start(&mut cmd, b"");
        let mut first = accept(&peer, &mut child);
        request_head(&mut first);
        thread::sleep(Duration::from_millis(60));
        let cancel = Instant::now();
        p.write("cancel", "");
        eof(&mut first);
        assert!(cancel.elapsed() < WAKE);
        let mut second = accept(&peer, &mut child);
        request_head(&mut second);
        let start = Instant::now();
        send(&mut second, "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: keep-alive\r\n\r\nst");
        eof(&mut second);
        assert!((Duration::from_millis(210)..WAKE).contains(&start.elapsed()));
        let mut third = accept(&peer, &mut child);
        request_head(&mut third);
        send(&mut third, "HTTP/1.1 201 Created\r\nX-Id: 3\r\nContent-Length: 5\r\nConnection: close\r\n\r\nfresh");
        finish(engine, child, WAKE, "ok\n");
        no_connection(&peer);
    }
}

const INBOUND: &str = r#"
import std/http as http

fn drain(srv: i64) needs { net, fs, clock } {
    while not fs_exists("drain").unwrap_or(false) { sleep_ms(2) }
    assert http.shutdown(srv, 2500) == Ok(true)
}

fn serve() -> Result<bool, str> needs { net, async, clock, fs } {
    let srv = http.listen("127.0.0.1:0")?
    defer http.close(srv)
    fs_write_atomic("port", str_to_bytes(to_str(http.local_port(srv)?)))?
    let req = http.accept(srv)?
    let ctx = req.context()
    let child = ctx_with_cancel(ctx)
    assert not ctx_is_done(ctx)
    fs_write_text("handling", "")?
    assert sleep_ctx(child, 30000) == Err("cancelled")
    assert ctx_err(ctx) == Some("cancelled")
    http_close(req.conn)
    fs_write_text("detached", "")?
    let next = http.next(srv)?
    let first = http_req_context(next)
    assert not ctx_is_done(first)
    assert http_respond(next, 200, "text/plain", "one").is_ok()
    assert ctx_is_done(first)
    let last = http.next(srv)?
    let active = http_req_context(last)
    assert not ctx_is_done(active) and ctx_is_done(first)
    scope {
        spawn drain(srv)
        fs_write_text("last", "")?
        assert sleep_ctx(active, 30000) == Err("cancelled")
        assert ctx_err(active) == Some("cancelled")
        assert http_respond(last, 200, "text/plain", "done").is_ok()
    }
    return Ok(true)
}
fn main() needs { io, net, async, clock, fs } {
    assert serve() == Ok(true)
    print("ok")
}
"#;

#[test]
fn inbound_disconnect_completion_reuse_and_shutdown_have_distinct_lifetimes() {
    for engine in HOSTS {
        let p = Project::new(INBOUND);
        let mut child = Running::start(&mut p.prepare(engine).unwrap(), b"");
        let addr = local(wait_file(&p, &mut child, "port", IO).parse().unwrap());
        let mut abandoned = connect(addr);
        get(&mut abandoned, "/held");
        wait_file(&p, &mut child, "handling", IO);
        thread::sleep(Duration::from_millis(60));
        assert!(!p.0.join("detached").exists());
        drop(abandoned);
        wait_file(&p, &mut child, "detached", WAKE);
        let mut s = connect(addr);
        get(&mut s, "/one");
        ok(&mut s, b"one");
        get(&mut s, "/last");
        wait_file(&p, &mut child, "last", IO);
        let start = Instant::now();
        p.write("drain", "");
        expect(&mut s, 200, "close", b"done");
        eof(&mut s);
        assert!(start.elapsed() < WAKE);
        finish(engine, child, WAKE, "ok\n");
    }
}

#[test]
fn context_operations_retain_effect_and_transitive_lock_checks() {
    for source in [
        "fn f(c: Context) needs { async } { let _ = sleep_ctx(c, 2) }",
        "fn f(c: Context) needs { async } { let _ = ctx_with_timeout(c, 2) }",
        "fn f(c: Context, ch: chan<i64>) { let _ = chan_recv_ctx(c, ch) }",
        "fn f(c: Context) needs { async } { let _ = tcp_connect_ctx(c, \"127.0.0.1:1\") }",
        "fn f(c: Context) needs { async } { let _ = http_request_ctx(c, \"GET\", \"\", {}, \"\") }",
    ] {
        rejects(source, "missing_capability");
    }
    for op in [
        "sleep_ctx(c, 10)", "chan_recv_ctx(c, ch)", "chan_send_ctx(c, ch, 1)",
        "tcp_read_ctx(c, 1, 10)", "tcp_connect_ctx(c, \"127.0.0.1:1\")",
        "http_request_ctx(c, \"GET\", \"\", {}, \"\")",
    ] {
        let source = format!(r#"
fn wait(c: Context, ch: chan<i64>) needs {{ async, net, clock }} {{ let _ = {op} }}
fn bad(mu: Mutex<i64>, c: Context, ch: chan<i64>) needs {{ async, net, clock }} {{
    lock mu as n {{ wait(c, ch) }}
}}
"#);
        rejects(&source, "suspend_in_lock");
    }
    rejects("fn f(c: Context, ch: chan<i64>) needs { async } { let _ = chan_send_ctx(c, ch, true) }",
            "type_mismatch");
}
