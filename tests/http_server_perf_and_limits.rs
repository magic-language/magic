pub mod common;
pub mod support;

use common::{Engine, HOSTS, Project, Running, exact, parity};
use std::fs;
use std::io::{BufRead, Read};
use std::net::{SocketAddr, TcpStream};
use std::sync::Barrier;
use std::thread;
use std::time::{Duration, Instant};
use support::*;

const SERVER: &str = r#"
import std/http as http

fn mark(name: str, value: str) needs { fs } {
    assert fs_write_atomic(name, str_to_bytes(value)).is_ok()
}

fn wait(name: str) needs { fs, clock } {
    while not fs_exists(name).unwrap_or(false) { sleep_ms(2) }
}

fn attempt(c: i64, text: str, done: chan<bool>) needs { net, async } {
    match http_respond(c, 200, "text/plain", text) {
        Ok(_) { send(done, true) }
        Err(e) {
            assert e == "invalid connection handle"
            send(done, false)
        }
    }
}

fn handle(c: i64) needs { net, fs, clock, async } {
    let path = http_req_path(c)
    if path == "/echo" {
        assert http_respond_bytes(c, 200, "application/octet-stream", http_req_body_bytes(c)).is_ok()
    } else if path == "/stream" {
        assert http_stream_start_keep_alive(c, 200, "text/plain") == Ok(true)
        assert http_stream_write(c, "first") == Ok(5)
        wait("resume")
        assert http_stream_write(c, "last") == Ok(4)
        http_stream_end(c)
    } else if path == "/race" {
        let done: chan<bool> = chan(2)
        scope {
            spawn attempt(c, "A", done)
            spawn attempt(c, "B", done)
        }
        let a = recv(done)
        let b = recv(done)
        assert a != b
    } else if path == "/held" {
        mark("entered", "yes")
        wait("release")
        let outcome = http_respond(c, 200, "text/plain", "finished")
        if fs_exists("force").unwrap_or(false) {
            assert outcome.is_err()
        } else {
            assert outcome.is_ok()
        }
    } else if path == "/short" or path == "/long" {
        let result_code = http_respond(c, 200, "text/plain", "x".repeat(33554432))
        match result_code {
            Ok(_) { mark("sent", "ok") }
            Err(e) { mark("failed", e) }
        }
    } else {
        assert http_respond(c, 200, "text/plain", path).is_ok()
    }
}

fn worker(srv: i64) needs { net, async, fs, clock } {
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

fn run_pair() -> Result<bool, str> needs { net, async, clock, fs } {
    let small = http.ServerConfig(max_body_bytes: 8, read_timeout_ms: 300, write_timeout_ms: 250, idle_timeout_ms: 450, max_connections: 2)
    let large = http.ServerConfig(max_body_bytes: 16777216, read_timeout_ms: 3000, write_timeout_ms: 5000, idle_timeout_ms: 4000, max_connections: 32)
    let a = http.listen_with("127.0.0.1:0", small)?
    defer http.close(a)
    let b = http.listen_with("127.0.0.1:0", large)?
    defer http.close(b)
    let pa = http.local_port(a)?
    let pb = http.local_port(b)?
    scope {
        for i in 0..4 {
            spawn worker(a)
            spawn worker(b)
        }
        mark("ports", f"{pa} {pb}")
        wait("drain")
        if fs_exists("force")? {
            assert http.shutdown(a, 200) == Err("drain timeout")
        } else {
            assert http.shutdown(a, 3000) == Ok(true)
        }
        mark("drained", "yes")
        wait("stop")
        assert http.shutdown(b, 3000) == Ok(true)
    }
    return Ok(true)
}

fn main() needs { io, net, fs, clock, async } {
    mark("ready", "yes")
    wait("start")
    match run_pair() {
        Ok(_) { mark("closed", "yes") }
        Err(e) { print(e); exit(1) }
    }
    wait("exit")
    print("closed")
}
"#;

struct Pair {
    child: Running,
    project: Project,
    small: SocketAddr,
    large: SocketAddr,
    baseline: usize,
    engine: Engine,
}

fn descriptors(pid: u32) -> usize {
    if !cfg!(target_os = "linux") {
        return 0;
    }
    fs::read_dir(format!("/proc/{pid}/fd")).unwrap()
        .map(|e| e.unwrap().path())
        .filter_map(|path| fs::read_link(path).ok())
        .filter(|target| {
            let s = target.to_string_lossy();
            s.starts_with("socket:") || s.starts_with("pipe:")
        }).count()
}

impl Pair {
    fn start(engine: Engine) -> Self {
        let project = Project::new(SERVER);
        let mut cmd = project.prepare(engine).unwrap();
        let mut child = Running::start(&mut cmd, b"");
        wait_file(&project, &mut child, "ready", IO);
        let baseline = descriptors(child.id());
        project.write("start", "");
        let ports = wait_file(&project, &mut child, "ports", IO);
        let (a, b) = ports.split_once(' ').unwrap();
        let small = local(a.parse().unwrap());
        let large = local(b.parse().unwrap());
        assert_ne!(small, large);
        Self { child, project, small, large, baseline, engine }
    }

    fn flag(&self, name: &str) {
        self.project.write(name, "");
    }

    fn wait(&mut self, name: &str, limit: Duration) -> String {
        wait_file(&self.project, &mut self.child, name, limit)
    }

    fn stop(mut self) {
        self.flag("drain");
        self.flag("stop");
        self.wait("closed", IO);
        assert_eq!(descriptors(self.child.id()), self.baseline, "{:?} leaked sockets or pipes", self.engine);
        self.flag("exit");
        finish(self.engine, self.child, IO, "closed\n");
    }
}

fn sample(addr: SocketAddr) -> (f64, Duration) {
    let mut sockets = Vec::new();
    let request = b"GET /stock HTTP/1.1\r\nHost: localhost\r\n\r\n";
    for _ in 0..8 {
        let mut s = connect(addr);
        send(&mut s, request);
        ok(&mut s, b"{}");
        sockets.push(s);
    }
    for _ in 0..99 {
        for s in &mut sockets {
            send(s, request);
            ok(s, b"{}");
        }
    }
    let gate = Barrier::new(8);
    let mut times = Vec::with_capacity(8000);
    let (start, end) = thread::scope(|scope| {
        let workers: Vec<_> = sockets.into_iter().map(|mut s| {
            let barrier = &gate;
            scope.spawn(move || {
                let mut latencies = Vec::with_capacity(1000);
                barrier.wait();
                let start = Instant::now();
                for _ in 0..1000 {
                    let t = Instant::now();
                    send(&mut s, request);
                    ok(&mut s, b"{}");
                    latencies.push(t.elapsed());
                }
                (start, Instant::now(), latencies, s)
            })
        }).collect();
        let mut first = None;
        let mut last = None;
        let mut verified = Vec::new();
        for worker in workers {
            let (start, end, durations, s) = worker.join().unwrap();
            verified.push(s);
            first = Some(first.map_or(start, |t: Instant| t.min(start)));
            last = Some(last.map_or(end, |t: Instant| t.max(end)));
            times.extend(durations);
        }
        for s in &mut verified {
            get(s, "/stock");
            ok(s, b"{}");
        }
        (first.unwrap(), last.unwrap())
    });
    assert_eq!(times.len(), 8000);
    times.sort_unstable();
    let rate = times.len() as f64 / end.duration_since(start).as_secs_f64();
    let p99 = times[times.len() * 99 / 100];
    eprintln!("stock clients=8 n=8000 requests/s={rate:.1} p99={p99:?} close=0");
    (rate, p99)
}

#[test]
fn stock_eight_persistent_clients_meet_rate_and_tail_targets() {
    let project = Project::new(STOCK);
    let app = Stock::start(&project);
    let mut rates = Vec::new();
    let mut tails = Vec::new();
    for _ in 0..3 {
        let (rate, p99) = sample(app.addr);
        rates.push(rate);
        tails.push(p99);
    }
    app.stop(&project);
    rates.sort_by(f64::total_cmp);
    tails.sort_unstable();
    assert!(rates[1] >= 85_000.0 && tails[1] <= Duration::from_micros(450),
            "rates={rates:?}, p99={tails:?}");
}

#[test]
fn concurrent_stock_writes_survive_restart_and_retries_are_idempotent() {
    let project = Project::new(STOCK);
    for status in [201, 200] {
        let app = Stock::start(&project);
        let addr = app.addr;
        thread::scope(|scope| {
            for worker in 0..8 {
                scope.spawn(move || {
                    let mut s = connect(addr);
                    for k in 0..64 {
                        let data = format!(r#"{{"id":"w{worker}-{k}","sku":"p{worker}","delta":1}}"#);
                        post(&mut s, "/moves", data.as_bytes());
                        let receipt = format!(r#"{{"id":"w{worker}-{k}","sku":"p{worker}","delta":1,"after":{}}}"#, k + 1);
                        expect(&mut s, status, "keep-alive", receipt.as_bytes());
                    }
                });
            }
        });
        let mut snapshot = connect(addr);
        get(&mut snapshot, "/stock");
        ok(&mut snapshot, br#"{"p0":64,"p1":64,"p2":64,"p3":64,"p4":64,"p5":64,"p6":64,"p7":64}"#);
        drop(snapshot);
        app.stop(&project);
        let journal = fs::read_to_string(project.0.join("stock.ndjson")).unwrap();
        assert!(journal.ends_with('\n'));
        assert_eq!(journal.lines().count(), 512);
    }
}

#[test]
fn direct_workers_preserve_pipeline_order_binary_bodies_and_incremental_streams() {
    for engine in HOSTS {
        let pair = Pair::start(engine);
        let mut s = connect(pair.large);
        send(&mut s, concat!(
            "GET /one HTTP/1.1\r\nHost: localhost\r\n\r\n",
            "POST /echo HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n",
            "3;ext=ok\r\na\0b\r\n2\r\ncd\r\n0\r\nX-End: yes\r\n\r\n",
            "GET /stream HTTP/1.1\r\nHost: localhost\r\n\r\n",
            "GET /last HTTP/1.1\r\nHost: localhost\r\n\r\n"
        ));
        ok(&mut s, b"/one");
        ok(&mut s, b"a\0bcd");
        assert!(head(&mut s, 200, "keep-alive").chunked);
        assert_eq!(line(&mut s), "5");
        assert_eq!(line(&mut s), "first");
        pair.flag("resume");
        assert_eq!(line(&mut s), "4");
        assert_eq!(line(&mut s), "last");
        assert_eq!(line(&mut s), "0");
        assert_eq!(line(&mut s), "");
        ok(&mut s, b"/last");
        post(&mut s, "/echo", b"\xff\0\x80");
        ok(&mut s, b"\xff\0\x80");
        send(&mut s, "GET /bye HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        expect(&mut s, 200, "close", b"/bye");
        eof(&mut s);
        pair.stop();
    }
}

#[test]
fn competing_writers_commit_once_and_cannot_corrupt_a_reused_socket() {
    for engine in HOSTS {
        let pair = Pair::start(engine);
        let mut s = connect(pair.large);
        for _ in 0..32 {
            get(&mut s, "/race");
            get(&mut s, "/next");
            assert_eq!(head(&mut s, 200, "keep-alive").len, Some(1));
            let mut body = [0];
            s.read_exact(&mut body).unwrap();
            assert!(matches!(body[0], b'A' | b'B'));
            ok(&mut s, b"/next");
        }
        pair.stop();
        eof(&mut s);
    }
}

#[test]
fn configuration_defaults_and_invalid_limits_are_explicit() {
    parity(&HOSTS, r#"
import std/http as http
fn main() needs { net } {
    let mut cfg = http.default_config()
    assert cfg.max_body_bytes == 16777216
    assert cfg.read_timeout_ms == 10000
    assert cfg.write_timeout_ms == 5000
    assert cfg.idle_timeout_ms == 30000
    assert cfg.max_connections == 1024
    cfg.max_body_bytes = -1
    assert http.listen_with("127.0.0.1:0", cfg) == Err("invalid server config")
    cfg.max_body_bytes = 0
    let srv = http.listen_with("127.0.0.1:0", cfg).unwrap_or(-1)
    assert srv > 0
    http.close(srv)
    cfg.max_connections = 0
    assert http.listen_with("127.0.0.1:0", cfg) == Err("invalid server config")
    cfg.max_connections = 1
    cfg.read_timeout_ms = 0
    assert http.listen_with("127.0.0.1:0", cfg) == Err("invalid server config")
    cfg.read_timeout_ms = 1
    cfg.write_timeout_ms = -1
    assert http.listen_with("127.0.0.1:0", cfg) == Err("invalid server config")
    cfg.write_timeout_ms = 1
    cfg.idle_timeout_ms = 0
    assert http.listen_with("127.0.0.1:0", cfg) == Err("invalid server config")
}
"#, "");
}

#[test]
fn listener_body_budget_applies_before_continue_and_across_chunks() {
    for engine in HOSTS {
        let pair = Pair::start(engine);
        let mut small = connect(pair.small);
        post(&mut small, "/echo", b"12345678");
        ok(&mut small, b"12345678");
        send(&mut small, "POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 9\r\nExpect: 100-continue\r\n\r\n");
        expect(&mut small, 413, "close", b"");
        eof(&mut small);
        let mut large = connect(pair.large);
        post(&mut large, "/echo", b"123456789");
        ok(&mut large, b"123456789");
        let mut chunks = connect(pair.small);
        for end in ["5678", "56789"] {
            send(&mut chunks, format!(
                "POST /echo HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n1234\r\n{}\r\n{end}\r\n0\r\n\r\n", end.len()
            ));
            if end.len() == 4 {
                ok(&mut chunks, b"12345678");
            } else {
                expect(&mut chunks, 413, "close", b"");
                eof(&mut chunks);
            }
        }
        get(&mut large, "/alive");
        ok(&mut large, b"/alive");
        pair.stop();
    }
}

#[test]
fn absolute_header_and_body_deadlines_do_not_reset_on_progress() {
    for engine in HOSTS {
        let pair = Pair::start(engine);
        for (prefix, suffix) in [
            ("GET /echo HTTP/1.1\r\nHost: ", "\r\n\r\n"),
            ("POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 4\r\n\r\n", "d"),
        ] {
            let mut fast = connect(pair.small);
            let mut slow = connect(pair.large);
            let start = Instant::now();
            for s in [&mut fast, &mut slow] {
                send(s, prefix);
            }
            for ch in b"abc" {
                thread::sleep(Duration::from_millis(70));
                send(&mut fast, [*ch]);
                send(&mut slow, [*ch]);
            }
            fast.get_ref().set_read_timeout(Some(Duration::from_millis(400))).unwrap();
            if !fast.fill_buf().unwrap().is_empty() {
                expect(&mut fast, 408, "close", b"");
            }
            eof(&mut fast);
            let elapsed = start.elapsed();
            assert!((Duration::from_millis(250)..Duration::from_millis(480)).contains(&elapsed),
                    "{engine:?} {elapsed:?}");
            send(&mut slow, suffix);
            ok(&mut slow, if suffix == "d" { b"abcd" } else { b"" });
        }
        pair.stop();
    }
}

#[test]
fn idle_expiry_is_local_and_restarts_after_each_completed_reply() {
    for engine in HOSTS {
        let pair = Pair::start(engine);
        let mut a = connect(pair.small);
        let mut b = connect(pair.large);
        for s in [&mut a, &mut b] {
            get(s, "/a");
            ok(s, b"/a");
        }
        thread::sleep(Duration::from_millis(260));
        get(&mut a, "/refresh");
        ok(&mut a, b"/refresh");
        let t = Instant::now();
        a.get_ref().set_read_timeout(Some(Duration::from_millis(1000))).unwrap();
        eof(&mut a);
        assert!((Duration::from_millis(380)..Duration::from_millis(1000)).contains(&t.elapsed()));
        get(&mut b, "/still-open");
        ok(&mut b, b"/still-open");
        pair.stop();
    }
}

#[test]
fn admission_counts_idle_and_active_sockets_and_reclaims_capacity() {
    for engine in HOSTS {
        let mut pair = Pair::start(engine);
        let mut active = connect(pair.small);
        get(&mut active, "/held");
        pair.wait("entered", IO);
        let mut parked = connect(pair.small);
        get(&mut parked, "/ok");
        ok(&mut parked, b"/ok");
        let mut refused = connect(pair.small);
        get(&mut refused, "/overflow");
        expect(&mut refused, 503, "close", b"");
        eof(&mut refused);
        let mut b = connect(pair.large);
        get(&mut b, "/healthy");
        ok(&mut b, b"/healthy");
        send(&mut parked, "GET /bye HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
        expect(&mut parked, 200, "close", b"/bye");
        eof(&mut parked);
        let mut next = connect(pair.small);
        get(&mut next, "/new");
        ok(&mut next, b"/new");
        pair.flag("release");
        ok(&mut active, b"finished");
        pair.stop();
    }
}

#[test]
fn stalled_response_obeys_write_timeout_without_blocking_other_clients() {
    for engine in HOSTS {
        let mut pair = Pair::start(engine);
        let mut short = connect(pair.small);
        let mut long = connect(pair.large);
        get(&mut short, "/short");
        assert_eq!(head(&mut short, 200, "keep-alive").len, Some(33_554_432));
        let start = Instant::now();
        get(&mut long, "/long");
        assert_eq!(head(&mut long, 200, "keep-alive").len, Some(33_554_432));
        let mut other = connect(pair.small);
        get(&mut other, "/ok");
        ok(&mut other, b"/ok");
        assert_eq!(pair.wait("failed", Duration::from_millis(950)), "write timeout");
        assert!((Duration::from_millis(150)..Duration::from_millis(1200)).contains(&start.elapsed()));
        thread::sleep(Duration::from_millis(300));
        assert!(!pair.project.0.join("sent").exists());
        let mut buf = [0; 65536];
        for _ in 0..512 {
            long.read_exact(&mut buf).unwrap();
            assert!(buf.iter().all(|b| *b == b'x'));
        }
        assert_eq!(pair.wait("sent", IO), "ok");
        get(&mut long, "/reuse");
        ok(&mut long, b"/reuse");
        let mut partial = Vec::new();
        short.take(33_554_432).read_to_end(&mut partial).unwrap();
        assert!(partial.len() < 33_554_432 && partial.iter().all(|b| *b == b'x'));
        pair.stop();
    }
}

#[test]
fn shutdown_stops_admission_closes_idle_and_waits_for_the_last_response() {
    for engine in HOSTS {
        let mut pair = Pair::start(engine);
        let mut held = connect(pair.small);
        get(&mut held, "/held");
        pair.wait("entered", IO);
        let mut idle = connect(pair.small);
        get(&mut idle, "/idle");
        ok(&mut idle, b"/idle");
        pair.flag("drain");
        eof(&mut idle);
        assert!(TcpStream::connect_timeout(&pair.small, Duration::from_millis(250)).is_err());
        let mut b = connect(pair.large);
        get(&mut b, "/during");
        ok(&mut b, b"/during");
        assert!(!pair.project.0.join("drained").exists());
        pair.flag("release");
        expect(&mut held, 200, "close", b"finished");
        eof(&mut held);
        pair.wait("drained", IO);
        pair.stop();
        eof(&mut b);
    }
}

#[test]
fn drain_timeout_force_closes_unfinished_requests() {
    for engine in HOSTS {
        let mut pair = Pair::start(engine);
        let mut held = connect(pair.small);
        get(&mut held, "/held");
        pair.wait("entered", IO);
        pair.flag("force");
        let start = Instant::now();
        pair.flag("drain");
        pair.wait("drained", Duration::from_secs(1));
        eof(&mut held);
        assert!((Duration::from_millis(160)..Duration::from_secs(1)).contains(&start.elapsed()));
        pair.flag("release");
        pair.stop();
    }
}

#[cfg(target_os = "linux")]
#[test]
fn direct_path_skips_unused_body_conversions_and_returns_all_descriptors() {
    let pair = Pair::start(Engine::Release);
    let mut s = connect(pair.large);
    get(&mut s, "/warm");
    ok(&mut s, b"/warm");
    let before = kib(pair.child.id(), "VmRSS");
    let data = vec![0xff; 8 * 1024 * 1024];
    post(&mut s, "/discard", &data);
    ok(&mut s, b"/discard");
    get(&mut s, "/next");
    ok(&mut s, b"/next");
    let peak = kib(pair.child.id(), "VmHWM");
    assert!(peak <= before + 12 * 1024, "baseline={before} peak={peak} KiB");
    for _ in 0..128 {
        let mut client = connect(pair.large);
        send(&mut client, "GET /once HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
        expect(&mut client, 200, "close", b"/once");
        eof(&mut client);
    }
    let mut idle = Vec::new();
    for _ in 0..16 {
        let mut client = connect(pair.large);
        get(&mut client, "/idle");
        ok(&mut client, b"/idle");
        idle.push(client);
    }
    assert!(descriptors(pair.child.id()) >= pair.baseline + 19);
    pair.stop();
    for mut client in idle {
        eof(&mut client);
    }
}

#[test]
fn queued_serve_obeys_zero_body_limit_and_shutdown_sends_one_sentinel_per_worker() {
    let source = r#"
import std/http as http

fn consume_requests(ch: chan<Option<http.Request>>, done: chan<i64>) needs { async, net } {
    let mut count = 0
    while true {
        match recv(ch) {
            None { send(done, count); return }
            Some(req) {
                assert req.path == "/only" and req.body == "" and req.body_bytes.len() == 0
                assert req.respond_text(200, "ok").is_ok()
                count += 1
            }
        }
    }
}

fn shutdown_when_ready(srv: i64) needs { fs, net, clock } {
    while not fs_exists("stop").unwrap_or(false) { sleep_ms(2) }
    assert http.shutdown(srv, 2000) == Ok(true)
}

fn serve() -> Result<bool, str> needs { net, fs, io, async, clock } {
    let mut cfg = http.default_config()
    cfg.max_body_bytes = 0
    let srv = http.listen_with("127.0.0.1:0", cfg)?
    defer http.close(srv)
    let ch: chan<Option<http.Request>> = chan(8)
    let done: chan<i64> = chan(2)
    fs_write_atomic("port", str_to_bytes(to_str(http.local_port(srv)?)))?
    scope {
        spawn consume_requests(ch, done)
        spawn consume_requests(ch, done)
        spawn shutdown_when_ready(srv)
        assert http.serve(srv, ch, 2, 25) == Ok(1)
    }
    let first = recv(done)
    let second = recv(done)
    assert first + second == 1
    assert recv_timeout(ch, 0) == None
    return Ok(true)
}
fn main() needs { io, net, fs, clock, async } {
    assert serve() == Ok(true)
    print("ok")
}
"#;
    for engine in HOSTS {
        let p = Project::new(source);
        let mut child = Running::start(&mut p.prepare(engine).unwrap(), b"");
        let addr = local(wait_file(&p, &mut child, "port", IO).parse().unwrap());
        let mut rejected = connect(addr);
        post(&mut rejected, "/must-not-run", b"x");
        expect(&mut rejected, 413, "close", b"");
        eof(&mut rejected);
        let mut s = connect(addr);
        get(&mut s, "/only");
        ok(&mut s, b"ok");
        p.write("stop", "");
        eof(&mut s);
        finish(engine, child, IO, "ok\n");
    }
}

const PAUSED_UPLOAD_SERVER: &str = r#"
import std/http as http

fn worker(ch: chan<Option<http.Request>>) needs { net, async } {
    while true {
        match recv(ch) {
            None { return }
            Some(req) {
                if req.method == "POST" {
                    assert req.body == "0123456789abcdef"
                    assert req.respond_text(201, "uploaded").is_ok()
                } else {
                    assert req.respond_text(200, "ok").is_ok()
                }
            }
        }
    }
}

fn stop(srv: i64) needs { fs, net, clock } {
    while not fs_exists("stop").unwrap_or(false) { sleep_ms(2) }
    assert http.shutdown(srv, 2000) == Ok(true)
}

fn run() -> Result<i64, str> needs { net, io, async, fs, clock } {
    let argv = args()?
    let mut cfg = http.default_config()
    cfg.max_connections = if argv[0] == "limited" { 2 } else { 4 }
    let srv = http.listen_with("127.0.0.1:0", cfg)?
    defer http.close(srv)
    let ch: chan<Option<http.Request>> = chan(8)
    fs_write_atomic("port", str_to_bytes(to_str(http.local_port(srv)?)))?
    let mut accepted = 0
    scope {
        spawn worker(ch)
        spawn stop(srv)
        accepted = http.serve(srv, ch, 1, 25)?
    }
    return Ok(accepted)
}

fn main() needs { net, io, async, fs, clock } {
    assert run().is_ok()
    print("ok")
}
"#;

fn with_paused_upload(limited: bool, during_pause: impl Fn(Engine, SocketAddr, &mut Socket)) {
    for engine in HOSTS {
        let p = Project::new(PAUSED_UPLOAD_SERVER);
        let mut cmd = p.prepare(engine).unwrap();
        cmd.arg(if limited { "limited" } else { "normal" });
        let mut child = Running::start(&mut cmd, b"");
        let addr = local(wait_file(&p, &mut child, "port", IO).parse().unwrap());
        let mut reader = connect(addr);
        get(&mut reader, "/read");
        ok(&mut reader, b"ok");

        for chunked in if limited { &[false][..] } else { &[false, true][..] } {
            let mut upload = connect(addr);
            let framing = if *chunked { "Transfer-Encoding: chunked" } else { "Content-Length: 16" };
            send(&mut upload, format!("POST /upload HTTP/1.1\r\nHost: localhost\r\n{framing}\r\nExpect: 100-continue\r\n\r\n"));
            assert_eq!(line(&mut upload), "HTTP/1.1 100 Continue");
            assert_eq!(line(&mut upload), "");
            if *chunked { send(&mut upload, b"10\r\n"); }
            send(&mut upload, b"0123456789");
            thread::scope(|scope| {
                let complete_upload = scope.spawn(move || {
                    thread::sleep(Duration::from_millis(350));
                    send(&mut upload, b"abcdef");
                    if *chunked { send(&mut upload, b"\r\n0\r\nX-End: yes\r\n\r\n"); }
                    expect(&mut upload, 201, "keep-alive", b"uploaded");
                });
                during_pause(engine, addr, &mut reader);
                assert!(!complete_upload.is_finished(), "upload already completed");
                complete_upload.join().unwrap();
            });
        }

        p.write("stop", "");
        eof(&mut reader);
        finish(engine, child, IO, "ok\n");
    }
}

#[test]
fn queued_serve_paused_upload_does_not_block_fresh_or_reused_reads() {
    with_paused_upload(false, |engine, addr, reader| {
        let start = Instant::now();
        get(reader, "/read");
        ok(reader, b"ok");
        let reused = start.elapsed();
        let start = Instant::now();
        let mut fresh = connect(addr);
        get(&mut fresh, "/read");
        ok(&mut fresh, b"ok");
        let fresh = start.elapsed();
        eprintln!("{engine:?} paused upload reused={reused:?} fresh={fresh:?}");
        assert!(reused < Duration::from_millis(100) && fresh < Duration::from_millis(100));
    });
}

#[test]
fn paused_upload_does_not_delay_overload_503() {
    with_paused_upload(true, |engine, addr, _reader| {
        let start = Instant::now();
        let mut excess = connect(addr);
        expect(&mut excess, 503, "close", b"");
        let elapsed = start.elapsed();
        eprintln!("{engine:?} paused upload overload 503={elapsed:?}");
        assert!(elapsed < Duration::from_millis(100));
        eof(&mut excess);
    });
}

#[cfg(target_os = "linux")]
#[test]
fn repeated_listener_cycles_leave_zero_additional_open_file_descriptors() {
    let source = r#"
import std/http as http

fn cycle(i: i64) -> Result<bool, str> needs { net, fs } {
    let srv = http.listen_with("127.0.0.1:0", http.default_config())?
    defer http.close(srv)
    fs_write_atomic(f"port-{i}", str_to_bytes(to_str(http.local_port(srv)?)))?
    let c = http.next(srv)?
    assert http_respond(c, 200, "text/plain", "ok").is_ok()
    return http.shutdown(srv, 1000)
}
fn main() needs { io, net, fs, clock } {
    for i in 0..17 {
        assert cycle(i) == Ok(true)
        assert fs_write_atomic(f"closed-{i}", str_to_bytes("ok")).is_ok()
        while not fs_exists(f"next-{i}").unwrap_or(false) { sleep_ms(2) }
    }
    print("ok")
}
"#;
    for engine in HOSTS {
        let p = Project::new(source);
        let mut child = Running::start(&mut p.prepare(engine).unwrap(), b"");
        let mut baseline = None;
        for i in 0..17 {
            let addr = local(wait_file(&p, &mut child, &format!("port-{i}"), IO).parse().unwrap());
            let mut s = connect(addr);
            get(&mut s, "/");
            ok(&mut s, b"ok");
            eof(&mut s);
            wait_file(&p, &mut child, &format!("closed-{i}"), IO);
            let count = fs::read_dir(format!("/proc/{}/fd", child.id())).unwrap().count();
            assert_eq!(count, *baseline.get_or_insert(count), "cycle {i} on {engine:?}");
            p.write(&format!("next-{i}"), "");
        }
        finish(engine, child, IO, "ok\n");
    }
}

const KEEP_ALIVE_SERVER: &str = r#"
fn reply(c: i64, path: str) -> Result<i64, str> needs { net, clock } {
    if path == "/slow" { sleep_ms(100) }
    if path == "/empty" { return http_respond(c, 204, "text/plain", "hidden") }
    if path == "/cached" { return http_respond_full(c, 304, {"X-Cache": "hit"}, str_to_bytes("hidden")) }
    if path == "/interim" { return http_respond(c, 103, "text/plain", "hidden") }
    if path == "/response-close" {
        return http_respond_full(c, 200, {"cOnNeCtIoN": "extra, ClOsE"}, str_to_bytes("hello"))
    }
    if path == "/response-custom" {
        return http_respond_full(c, 200, {"Connection": "keep-alive, X-Trace"}, str_to_bytes("hello"))
    }
    if path == "/echo" {
        return http_respond_bytes(c, 200, "application/octet-stream", http_req_body_bytes(c))
    }
    if path == "/stream" {
        assert http_stream_start(c, 200, "text/plain")?
        assert http_stream_write(c, "stream")? == 6
        http_stream_end(c)
        return Ok(6)
    }
    return http_respond(c, 200, "text/plain", "hello")
}

fn worker(ch: chan<i64>) needs { net, async, clock } {
    while true {
        let c = recv(ch)
        if c == 0 { return }
        let path = http_req_path(c)
        if path == "" {
            http_close(c)
        } else {
            assert reply(c, path).is_ok()
        }
    }
}

fn wait_for_close(srv: i64, ready: chan<bool>) needs { net, async } {
    send(ready, true)
    assert http_accept(srv).is_err()
}

fn serve() -> Result<bool, str> needs { net, async, clock, fs } {
    let ch: chan<i64> = chan(16)
    let ready: chan<bool> = chan(2)
    scope {
        for i in 0..4 { spawn worker(ch) }
        fs_write_text("ready", "")?
        while not fs_exists("start")? { sleep_ms(2) }
        let srv = http_listen("127.0.0.1:0")?
        fs_write_text("port.tmp", to_str(http_local_port(srv)?))?
        fs_rename("port.tmp", "port")?
        let first = http_accept(srv)?
        send(ch, first)
        let second = http_accept(srv)?
        assert first != second
        send(ch, second)
        let mut serving = true
        while serving {
            match http_accept_timeout(srv, 10000) {
                Ok(next) {
                    match next {
                        None {}
                        Some(c) {
                            if http_req_path(c) == "/stop" {
                                assert http_respond(c, 200, "text/plain", "stopped").is_ok()
                                serving = false
                            } else {
                                send(ch, c)
                            }
                        }
                    }
                }
                Err(_) {}
            }
        }
        spawn wait_for_close(srv, ready)
        spawn wait_for_close(srv, ready)
        assert recv(ready)
        assert recv(ready)
        sleep_ms(20)
        http_close(srv)
        for i in 0..4 { send(ch, 0) }
    }
    fs_write_text("closed", "")?
    while not fs_exists("finish")? { sleep_ms(2) }
    return Ok(true)
}

fn main() needs { net, async, clock, fs, io } {
    match serve() {
        Ok(_) { print("closed") }
        Err(err) { print(err); exit(1) }
    }
}
"#;

fn read_headers(socket: &mut Socket, status: u16) -> Vec<(String, String)> {
    let mut line = String::new();
    socket.read_line(&mut line).unwrap();
    assert!(line.starts_with(&format!("HTTP/1.1 {status} ")), "{line:?}");
    let mut headers = Vec::new();
    loop {
        line.clear();
        assert!(socket.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" {
            return headers;
        }
        let (name, value) = line.trim_end_matches("\r\n").split_once(':').unwrap();
        headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
    }
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let mut values = headers.iter().filter(|(key, _)| key == name);
    let value = values.next().map(|(_, value)| value.as_str());
    assert!(values.next().is_none(), "duplicate {name} header: {headers:?}");
    value
}

fn expect_keep_alive_response(socket: &mut Socket, status: u16, connection: &str, body: &[u8]) {
    let headers = read_headers(socket, status);
    assert_eq!(header(&headers, "connection"), Some(connection));
    assert_eq!(header(&headers, "content-length").unwrap().parse::<usize>().unwrap(), body.len());
    let mut actual = vec![0; body.len()];
    socket.read_exact(&mut actual).unwrap();
    assert_eq!(actual, body);
}

fn eof(socket: &mut Socket) {
    assert_eq!(socket.read(&mut [0]).unwrap(), 0);
}

fn sequential_and_pipelined(addr: SocketAddr) {
    let mut socket = connect(addr);
    let client_addr = socket.get_ref().local_addr().unwrap();
    for index in 0..64 {
        let path = if index == 0 || index == 2 { "/slow" } else { "/" };
        get(&mut socket, path);
        expect_keep_alive_response(&mut socket, 200, "keep-alive", b"hello");
        assert_eq!(socket.get_ref().local_addr().unwrap(), client_addr);
    }
    send(&mut socket, concat!(
        "HEAD / HTTP/1.1\r\nHost: localhost\r\n\r\n",
        "GET /empty HTTP/1.1\r\nHost: localhost\r\n\r\n",
        "GET /cached HTTP/1.1\r\nHost: localhost\r\n\r\n",
        "GET /interim HTTP/1.1\r\nHost: localhost\r\n\r\n",
        "POST /echo HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n",
        "3;ext=1\r\none\r\n3\r\ntwo\r\n0\r\nX-End: yes\r\n\r\n",
        "POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: 3\r\n\r\nend",
        "GET /response-custom HTTP/1.1\r\nHost: localhost\r\n\r\n",
    ));
    let head = read_headers(&mut socket, 200);
    assert_eq!(header(&head, "connection"), Some("keep-alive"));
    assert_eq!(header(&head, "content-length"), Some("5"));
    for status in [204, 304, 103] {
        let headers = read_headers(&mut socket, status);
        assert_eq!(header(&headers, "connection"), Some("keep-alive"));
        assert_eq!(header(&headers, "content-length"), None);
    }
    expect_keep_alive_response(&mut socket, 200, "keep-alive", b"onetwo");
    expect_keep_alive_response(&mut socket, 200, "keep-alive", b"end");
    expect_keep_alive_response(&mut socket, 200, "keep-alive, X-Trace", b"hello");

    send(&mut socket, "POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\nExpect: 100-continue\r\n\r\n");
    assert!(read_headers(&mut socket, 100).is_empty());
    send(&mut socket, "ready");
    expect_keep_alive_response(&mut socket, 200, "keep-alive", b"ready");
    send(&mut socket, "GET / HTTP/1.1\r\nHost: localhost\r\nConnection: KEEP-ALIVE\r\nconnection: extra, cLoSe\r\n\r\n");
    expect_keep_alive_response(&mut socket, 200, "close", b"hello");
    eof(&mut socket);
}

fn connection_policies(addr: SocketAddr) {
    let mut legacy = connect(addr);
    send(&mut legacy, "GET / HTTP/1.0\r\n\r\n");
    expect_keep_alive_response(&mut legacy, 200, "close", b"hello");
    eof(&mut legacy);

    let mut legacy_keep_alive = connect(addr);
    for _ in 0..2 {
        send(&mut legacy_keep_alive, "GET / HTTP/1.0\r\nConnection: extra, KeEP-aLiVe\r\n\r\n");
        expect_keep_alive_response(&mut legacy_keep_alive, 200, "keep-alive", b"hello");
    }
    drop(legacy_keep_alive);

    let mut response_close = connect(addr);
    get(&mut response_close, "/response-close");
    expect_keep_alive_response(&mut response_close, 200, "extra, ClOsE", b"hello");
    eof(&mut response_close);

    let mut malformed = connect(addr);
    get(&mut malformed, "/");
    expect_keep_alive_response(&mut malformed, 200, "keep-alive", b"hello");
    send(&mut malformed, "POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: 16777217\r\n\r\n");
    expect_keep_alive_response(&mut malformed, 413, "close", b"");
    eof(&mut malformed);

    let mut stream = connect(addr);
    get(&mut stream, "/stream");
    let headers = read_headers(&mut stream, 200);
    assert_eq!(header(&headers, "connection"), Some("close"));
    assert_eq!(header(&headers, "transfer-encoding"), Some("chunked"));
    let mut body = Vec::new();
    stream.read_to_end(&mut body).unwrap();
    assert_eq!(body, b"6\r\nstream\r\n0\r\n\r\n");
}

fn concurrent_clients(addr: SocketAddr) -> Vec<Socket> {
    thread::scope(|scope| {
        let workers: Vec<_> = (0..8).map(|_| scope.spawn(move || {
            let mut socket = connect(addr);
            let client_addr = socket.get_ref().local_addr().unwrap();
            for _ in 0..100 {
                get(&mut socket, "/");
                expect_keep_alive_response(&mut socket, 200, "keep-alive", b"hello");
                assert_eq!(socket.get_ref().local_addr().unwrap(), client_addr);
            }
            socket
        })).collect();
        workers.into_iter().map(|worker| worker.join().unwrap()).collect()
    })
}

fn verify_server(engine: Engine) {
    let project = Project::new(KEEP_ALIVE_SERVER);
    let mut cmd = project.prepare(engine).unwrap();
    let mut server = Running::start(&mut cmd, b"");
    let ready_timeout = Duration::from_secs(15);
    wait_file(&project, &mut server, "ready", ready_timeout);
    let baseline_fds = descriptors(server.id());
    project.write("start", "");
    let port = wait_file(&project, &mut server, "port", ready_timeout).parse::<u16>().unwrap();
    let addr = local(port);
    sequential_and_pipelined(addr);
    connection_policies(addr);
    let mut parked = concurrent_clients(addr);

    let mut stop = connect(addr);
    send(&mut stop, "GET /stop HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    expect_keep_alive_response(&mut stop, 200, "close", b"stopped");
    eof(&mut stop);
    for socket in &mut parked {
        eof(socket);
    }
    wait_file(&project, &mut server, "closed", ready_timeout);
    assert_eq!(descriptors(server.id()), baseline_fds, "{engine:?} leaked a socket or wake pipe");
    project.write("finish", "");
    exact(engine, &server.finish(), 0, "closed\n", "");
}

#[test]
fn keep_alive_on_vm() {
    verify_server(Engine::Vm);
}

#[test]
fn keep_alive_on_native_dev() {
    verify_server(Engine::Dev);
}

#[test]
fn keep_alive_on_native_release() {
    verify_server(Engine::Release);
}
