pub mod common;
pub mod support;

use common::{Engine, Project, Running, accepts, exact, rejects, run};
use support::{IO, connect, eof, expect, finish, local, send, wait_file};

const MAP: &str = r#"
struct Counts { active: i64, peak: i64, calls: i64 }

fn work(state: Mutex<Counts>, n: i64) -> i64 {
    lock state as mut s {
        s.active += 1
        s.calls += 1
        if s.active > s.peak { s.peak = s.active }
    }
    let until = clock_us() + 50000 + n * 500
    while clock_us() < until {}
    lock state as mut s { s.active -= 1 }
    return n * n
}

fn exercise(limit: i64) needs { par, io } {
    let state = Mutex.new(Counts(active: 0, peak: 0, calls: 0))
    let items = [9, 1, 3, 2, 5, 4, 6, 8, 7, 0, 10, 3]
    let values = parallel_map_with(items, limit, |n| work(state, n))
    assert values == [81, 1, 9, 4, 25, 16, 36, 64, 49, 0, 100, 9]
    lock state as s {
        assert s.active == 0 and s.calls == items.len()
        print(s.peak)
    }
}

fn label(n: i64) -> str { return to_str(n) }

fn main() needs { par, io } {
    exercise(1)
    exercise(3)
    exercise(2)
    exercise(1)
    let empty: [i64] = []
    assert parallel_map_with(empty, 1, label).len() == 0
    let huge = black_box(9223372036854775807)
    let names: [str] = parallel_map_with([3, 1, 2], huge, label)
    assert names == ["3", "1", "2"]
}
"#;

fn map(engine: Engine) {
    let p = Project::new(MAP);
    let mut cmd = p.prepare(engine).unwrap();
    cmd.env_remove("MAGIC_THREADS");
    exact(engine, &run(&mut cmd, b""), 0, "1\n3\n2\n1\n", "");
}

#[test]
fn map_checks_workers_capability_and_callback_purity() {
    let source = r#"fn square(x: i64) -> i64 { return x * x }
fn calc() -> [i64] needs { par } { return parallel_map_with([3], 2, square) }"#;
    accepts(source);
    rejects(&source.replace("needs { par }", ""), "missing_capability");
    rejects(&source.replace(", 2,", ", true,"), "type_mismatch");
    rejects(&source.replace(", 2,", ","), "arity_mismatch");
    rejects(&source.replace("{ return x", "needs { io } { print(x); return x"), "parallel_requires_pure");
    rejects(&source.replace("x: i64", "x: str").replace("x * x", "x.len()"), "type_mismatch");
}

fn invalid(engine: Engine) {
    let p = Project::new(r#"
fn square(x: i64) -> i64 { return x * x }
fn main() needs { io, par } {
    let mode = match args() { Ok(v) => v[0], Err(_) => "bad" }
    let workers = if mode == "zero" { 0 } else { -1 }
    let mut xs: [i64] = []
    if mode == "zero" { xs.push(2) }
    print(parallel_map_with(xs, workers, square).len())
}
"#);
    p.cli("check", &["main.mg"], 0);
    for mode in ["zero", "negative"] {
        let mut cmd = p.prepare(engine).unwrap();
        let out = run(cmd.env_remove("MAGIC_THREADS").arg(mode), b"");
        let marker = if engine == Engine::Vm { "magic runtime error" } else { "panic" };
        let code = if engine == Engine::Vm { 1 } else { 101 };
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(code), "{engine:?} {out:?}");
        assert!(out.stdout.is_empty() && err.contains(marker) && err.contains("workers must be >= 1"), "{out:?}");
    }
}

fn threads(engine: Engine) {
    let p = Project::new(r#"
import std/runtime as runtime

fn report(ch: chan<i64>) needs { async } {
    assert runtime.threads() == sched_workers()
    send(ch, sched_workers())
}

fn main() needs { async, io } {
    let n: i64 = runtime.threads()
    assert n >= 1 and n <= 256 and n == sched_workers()
    let ch: chan<i64> = chan(1)
    scope { spawn report(ch) }
    assert recv(ch) == n
    assert sched_workers() == n and runtime.threads() == n
    print(n)
}
"#);
    let mut cmd = p.prepare(engine).unwrap();
    let out = run(cmd.env_remove("MAGIC_THREADS"), b"");
    let n = String::from_utf8_lossy(&out.stdout).trim().parse::<usize>().unwrap_or(0);
    assert!((1..=256).contains(&n), "{engine:?} {out:?}");
    exact(engine, &out, 0, &format!("{n}\n"), "");
    for n in [1, 3] {
        exact(engine, &run(cmd.env("MAGIC_THREADS", n.to_string()), b""), 0, &format!("{n}\n"), "");
    }
}

const SERVERS: &str = r#"
import std/http as http

fn serve(srv: i64, ch: chan<Option<http.Request>>, count: i64, workers: i64) needs { io, async, net } {
    assert http.serve(srv, ch, workers, 10) == Ok(count)
}

fn take(ch: chan<Option<http.Request>>) -> i64 needs { async } {
    match recv(ch) {
        Some(req) { return req.conn }
        None { return -1 }
    }
}

fn reply(c: i64, body: str) needs { net } {
    assert http_respond(c, 200, "text/plain", body).is_ok()
}

fn run_servers() -> Result<bool, str> needs { io, fs, net, async } {
    let explicit = args()?.len() > 0
    let mut cfg = http.default_config()
    assert cfg.workers == 0
    cfg.workers = -1
    assert http.listen_with("127.0.0.1:0", cfg).is_err()
    cfg.workers = if explicit { 2 } else { 1 }
    let a = http.listen_with("127.0.0.1:0", cfg)?
    defer http.close(a)
    cfg.workers = if explicit { 1 } else { 2 }
    let b = http.listen_with("127.0.0.1:0", cfg)?
    defer http.close(b)
    let left: chan<Option<http.Request>> = chan(8)
    let right: chan<Option<http.Request>> = chan(8)
    let ports = to_str(http.local_port(a)?) + " " + to_str(http.local_port(b)?)
    fs_write_atomic("ports", ports.as_bytes())?
    scope {
        spawn serve(a, left, 2, if explicit { 1 } else { 0 })
        spawn serve(b, right, 3, if explicit { 2 } else { 0 })
        let x = take(left)
        let y = take(right)
        let z = take(right)
        assert recv_timeout(left, 200) == None
        assert recv_timeout(right, 200) == None
        reply(x, "a")
        reply(take(left), "a")
        reply(y, "b")
        reply(take(right), "b")
        reply(z, "b")
        assert http.shutdown(a, 1000) == Ok(true)
        assert http.shutdown(b, 1000) == Ok(true)
    }
    assert recv(left) == None and recv_timeout(left, 0) == None
    assert recv(right) == None and recv(right) == None and recv_timeout(right, 0) == None
    return Ok(true)
}

fn main() needs { io, fs, net, async } { assert run_servers() == Ok(true) }
"#;

fn servers(engine: Engine) {
    let p = Project::new(SERVERS);
    let mut cmd = p.prepare(engine).unwrap();
    p.cli("check", &["main.mg"], 0);
    for explicit in [false, true] {
        if explicit { cmd.arg("explicit"); }
        let mut child = Running::start(cmd.env_remove("MAGIC_THREADS"), b"");
        let ports = wait_file(&p, &mut child, "ports", IO);
        std::fs::remove_file(p.0.join("ports")).unwrap();
        let (a, b) = ports.split_once(' ').unwrap();
        let mut requests = Vec::new();
        for (port, body, count) in [(a, b"a", 2), (b, b"b", 3)] {
            for _ in 0..count {
                let mut s = connect(local(port.parse().unwrap()));
                send(&mut s, "GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
                requests.push((s, body));
            }
        }
        for (mut s, body) in requests {
            expect(&mut s, 200, "close", body);
            eof(&mut s);
        }
        finish(engine, child, IO, "");
    }
}

macro_rules! host {
    ($name:ident, $engine:expr) => {
        mod $name {
            use super::*;

            #[test]
            fn ordered_map_honors_each_call_limit_in_one_process() { map($engine); }

            #[test]
            fn nonpositive_workers_trap_even_on_empty_input() { invalid($engine); }

            #[test]
            fn runtime_matches_scheduler_before_during_and_after_spawn() { threads($engine); }

            #[test]
            fn two_servers_enforce_independent_dispatch_limits_and_shutdown_counts() { servers($engine); }
        }
    };
}

host!(vm, Engine::Vm);
host!(dev, Engine::Dev);
host!(release, Engine::Release);
