#![cfg(target_os = "linux")]

pub mod common;
pub mod support;

use common::{Engine, Project, Running};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::net::{SocketAddr, TcpStream};
use std::process::Command;
use std::sync::{Barrier, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use support::*;

static SERIAL: Mutex<()> = Mutex::new(());

fn launch(command: &Command, threads: usize) -> Running {
    let mask = std::env::var("MAGIC_BENCH_CPUS").unwrap_or_else(|_| {
        let status = fs::read_to_string("/proc/self/status").unwrap();
        let list = status.lines().find_map(|l| l.strip_prefix("Cpus_allowed_list:")).unwrap();
        list.trim().split(',').flat_map(|part| {
            let (a, b) = part.split_once('-').unwrap_or((part, part));
            a.parse::<usize>().unwrap()..=b.parse::<usize>().unwrap()
        }).take(4).map(|n| n.to_string()).collect::<Vec<_>>().join(",")
    });
    let cpus = mask.split(',').collect::<Vec<_>>();
    assert_eq!(cpus.len(), 4);
    assert_eq!(cpus.iter().map(|s| s.parse::<usize>().unwrap()).collect::<BTreeSet<_>>().len(), 4);
    let mut c = Command::new("taskset");
    c.args(["-c", &cpus[..threads].join(",")])
        .arg(command.get_program()).args(command.get_args())
        .current_dir(command.get_current_dir().unwrap())
        .envs(command.get_envs().map(|(k, v)| (k, v.unwrap())))
        .env("MAGIC_THREADS", threads.to_string());
    Running::start(&mut c, b"")
}

fn cpu_ms(pid: u32) -> f64 {
    static HZ: OnceLock<f64> = OnceLock::new();
    let hz = HZ.get_or_init(|| {
        let out = Command::new("getconf").arg("CLK_TCK").output().unwrap();
        String::from_utf8(out.stdout).unwrap().trim().parse().unwrap()
    });
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let ticks: u64 = stat.rsplit_once(") ").unwrap().1.split_whitespace()
        .skip(11).take(2).map(|s| s.parse::<u64>().unwrap()).sum();
    ticks as f64 * 1000.0 / hz
}

fn report(pid: u32, label: &str, elapsed: Duration, initial: f64) -> f64 {
    let cpu = cpu_ms(pid) - initial;
    let wall = elapsed.as_secs_f64() * 1000.0;
    eprintln!("{label} wall_ms={wall:.2} user+sys_ms={cpu:.0} peak_rss_KiB={}", kib(pid, "VmHWM"));
    cpu / wall
}

const CPU: &str = r#"
fn compute(first: i64, stride: i64, out: chan<i64>) needs { async } {
    let mut lane = first
    while lane < 4 {
        let mut x = black_box(lane + 17)
        for i in 0..ROUNDS {
            x = (x * 48271) % 2147483647
        }
        send(out, x)
        lane += stride
    }
}

fn main() needs { async, fs, env, clock, io } {
    let tasks = if env_get("MAGIC_THREADS").unwrap_or("") == "4" { 4 } else { 1 }
    let out: chan<i64> = chan(4)
    scope {
        for i in 0..tasks { spawn compute(i, tasks, out) }
    }
    let mut values: [i64] = []
    for i in 0..4 { values.push(recv(out)) }
    values.sort()
    print(values[0], values[1], values[2], values[3])
    assert fs_write_atomic("ready", str_to_bytes("yes")).is_ok()
    while not fs_exists("exit").unwrap_or(false) { sleep_ms(2) }
}
"#;

fn scaling(engine: Engine, rounds: u64) {
    let _lock = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let p = Project::new(&CPU.replace("ROUNDS", &rounds.to_string()));
    let cmd = p.prepare(engine).unwrap();
    let mut expected = [17_u64, 18, 19, 20];
    let mut factor = 48271_u64;
    let mut n = rounds;
    while n > 0 {
        if n & 1 == 1 {
            for x in &mut expected { *x = *x * factor % 2147483647; }
        }
        n >>= 1;
        factor = factor * factor % 2147483647;
    }
    expected.sort();
    let stdout = expected.map(|x| x.to_string()).join(" ") + "\n";
    let mut wall = [Vec::new(), Vec::new()];
    let mut utilization = Vec::new();
    for i in [0, 1, 1, 0, 0, 1] {
        let threads = [1, 4][i];
        let start = Instant::now();
        let mut child = launch(&cmd, threads);
        wait_file(&p, &mut child, "ready", Duration::from_secs(90));
        let elapsed = start.elapsed();
        let usage = report(child.id(), &format!("{engine:?} tasks={threads}"), elapsed, 0.0);
        if i == 1 { utilization.push(usage); }
        wall[i].push(elapsed);
        p.write("exit", "");
        finish(engine, child, IO, &stdout);
        for file in ["ready", "exit"] { fs::remove_file(p.0.join(file)).unwrap(); }
    }
    for times in &mut wall { times.sort(); }
    utilization.sort_by(f64::total_cmp);
    let ratio = wall[0][1].as_secs_f64() / wall[1][1].as_secs_f64();
    eprintln!("{engine:?} checksum={} speedup={ratio:.3}x cpu/wall={:.3}", stdout.trim(), utilization[1]);
    assert!(utilization[1] > 1.0, "no measured simultaneous execution");
    if std::env::var_os("MAGIC_BENCH_STRICT").is_some_and(|v| v == "1") {
        match engine {
            Engine::Release => assert!(ratio >= 3.2),
            Engine::Vm => assert!(ratio > 1.0),
            _ => unreachable!(),
        }
    }
}

#[test]
fn native_four_core_scaling() {
    scaling(Engine::Release, 50_000_000);
}

#[test]
fn vm_four_core_scaling() {
    scaling(Engine::Vm, 250_000);
}

#[test]
fn vm_respects_worker_limit_independent_of_affinity() {
    let _lock = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let p = Project::new(r#"
fn work() {}
fn main() needs { async, io } {
    scope { spawn work() }
    print(sched_workers())
}
"#);
    let mut cmd = p.prepare(Engine::Vm).unwrap();
    for n in ["4", "1"] {
        let child = Running::start(cmd.env("MAGIC_THREADS", n), b"");
        finish(Engine::Vm, child, IO, &format!("{n}\n"));
    }
}

const SERVER: &str = r#"
import std/http as http
EXTRA

fn wait(name: str) needs { clock, fs } {
    while not fs_exists(name).unwrap_or(false) { sleep_ms(2) }
}

fn mark(name: str, value: str) needs { fs } {
    assert fs_write_atomic(name, str_to_bytes(value)).is_ok()
}

fn worker(ch: chan<Option<http.Request>>) needs { net, async, clock, fs } {
    while true {
        match recv(ch) {
            None { return }
            Some(req) { HANDLE }
        }
    }
}

fn stop(srv: i64, id: str) needs { clock, fs, net } {
    wait(id + "stop")
    assert http.shutdown(srv, 5000) == Ok(true)
    mark(id + "drained", "yes")
}

fn dispatch(srv: i64, ch: chan<Option<http.Request>>, id: str) needs { net, async, io, fs } {
    let n = http.serve(srv, ch, WORKERS, 25).unwrap_or(-1)
    mark(id + "count", to_str(n))
}

fn run(id: str) -> Result<bool, str> needs { io, fs, net, async, clock } {
    let srv = http.listen("127.0.0.1:0")?
    defer http.close(srv)
    let ch: chan<Option<http.Request>> = chan(64)
    scope {
        for i in 0..WORKERS { spawn worker(ch) }
        mark(id + "port", to_str(http.local_port(srv)?))
        spawn stop(srv, id)
        dispatch(srv, ch, id)
    }
    return Ok(true)
}

fn main() needs { io, fs, net, async, clock } {
    assert run("warm") == Ok(true)
    mark("baseline", "yes")
    wait("go")
    assert run("") == Ok(true)
    mark("closed", "yes")
    wait("exit")
}
"#;

type Fds = BTreeMap<u32, String>;

fn fds(pid: u32) -> Fds {
    fs::read_dir(format!("/proc/{pid}/fd")).unwrap().flatten().filter_map(|e| {
        let link = fs::read_link(e.path()).ok()?;
        Some((e.file_name().to_str()?.parse().ok()?, link.to_string_lossy().into_owned()))
    }).collect()
}

fn sockets(table: &Fds) -> BTreeSet<u32> {
    table.iter().filter(|(_, v)| v.starts_with("socket:")).map(|(&k,_)| k).collect()
}

fn watched(pid: u32, targets: &BTreeSet<u32>, mask: u32, shared: bool) -> BTreeSet<u32> {
    let start = Instant::now();
    assert!(!targets.is_empty());
    loop {
        let mut owners = BTreeSet::new();
        let mut found = BTreeSet::new();
        for (fd, name) in fds(pid) {
            if name != "anon_inode:[eventpoll]" { continue; }
            let info = fs::read_to_string(format!("/proc/{pid}/fdinfo/{fd}")).unwrap();
            for line in info.lines().filter_map(|l| l.strip_prefix("tfd:")) {
                let mut fields = line.split_whitespace();
                let peer = fields.next().unwrap().parse::<u32>().unwrap();
                let events = u32::from_str_radix(fields.nth(1).unwrap(), 16).unwrap();
                if targets.contains(&peer) && events & mask != 0 {
                    owners.insert(fd);
                    assert!(found.insert(peer) || shared, "fd {peer} armed on multiple shards");
                }
            }
        }
        if &found == targets { return owners; }
        assert!(start.elapsed() < IO, "unwatched fd(s) {:?} mask={mask}", targets - &found);
        thread::sleep(Duration::from_millis(2));
    }
}

struct Server {
    project: Project,
    child: Running,
    baseline: Fds,
    addr: SocketAddr,
    listeners: BTreeSet<u32>,
}

impl Server {
    fn new(extra: &str, handle: &str, workers: usize) -> Self {
        let project = Project::new(&SERVER.replace("EXTRA", extra).replace("HANDLE", handle)
            .replace("WORKERS", &workers.to_string()));
        let cmd = project.prepare(Engine::Release).unwrap();
        let mut child = launch(&cmd, 4);
        let warm = local(wait_file(&project, &mut child, "warmport", IO).parse().unwrap());
        let mut s = connect(warm);
        get(&mut s, "/");
        ok(&mut s, b"{}");
        let mixed = !extra.is_empty();
        if mixed {
            let before = sockets(&fds(child.id()));
            let mut ws = upgrade(warm, 0);
            watched(child.id(), &(&sockets(&fds(child.id())) - &before), 1, false);
            close_ws(&mut ws, 0);
        }
        project.write("warmstop", "");
        eof(&mut s);
        wait_file(&project, &mut child, "baseline", IO);
        assert_eq!(fs::read_to_string(project.0.join("warmcount")).unwrap(), if mixed {"2"} else {"1"});
        let baseline = fds(child.id());
        assert!(sockets(&baseline).is_empty(), "{baseline:?}");
        project.write("go", "");
        let addr = local(wait_file(&project, &mut child, "port", IO).parse().unwrap());
        let listeners = sockets(&fds(child.id()));
        assert!(!listeners.is_empty());
        Self { project, child, baseline, addr, listeners }
    }

    fn done(mut self, expected: usize) {
        wait_file(&self.project, &mut self.child, "closed", IO);
        let count = fs::read_to_string(self.project.0.join("count")).unwrap();
        assert_eq!(count, expected.to_string());
        assert!(TcpStream::connect_timeout(&self.addr, IO).is_err());
        assert_eq!(fds(self.child.id()), self.baseline, "descriptor leak before process exit");
        self.project.write("exit", "");
        finish(Engine::Release, self.child, IO, "");
    }
}

const CLIENTS: usize = 16;
const N: usize = 2000;
const WARM: usize = 100;
const REQUEST: &[u8] = b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n";

fn round(server: &Server, mut clients: Vec<Socket>) -> (Vec<Socket>, f64, Duration) {
    let gate = Barrier::new(CLIENTS);
    let mut times = Vec::with_capacity(CLIENTS * N);
    let pid = server.child.id();
    let initial = cpu_ms(pid);
    let (first, last) = thread::scope(|scope| {
        let jobs: Vec<_> = clients.drain(..).map(|mut s| {
            let gate = &gate;
            scope.spawn(move || {
                let mut samples = Vec::with_capacity(N);
                gate.wait();
                let start = Instant::now();
                for _ in 0..N {
                    let t = Instant::now();
                    send(&mut s, REQUEST);
                    ok(&mut s, b"{}");
                    samples.push(t.elapsed());
                }
                (start, Instant::now(), s, samples)
            })
        }).collect();
        let mut first = None;
        let mut last = None;
        for job in jobs {
            let (a, b, s, samples) = job.join().unwrap();
            first = Some(first.unwrap_or(a).min(a));
            last = Some(last.unwrap_or(b).max(b));
            times.extend(samples);
            clients.push(s);
        }
        (first.unwrap(), last.unwrap())
    });
    let wall = last - first;
    report(pid, "HTTP", wall, initial);
    times.sort_unstable();
    let p99 = times[times.len() * 99 / 100 - 1];
    let rate = times.len() as f64 / wall.as_secs_f64();
    eprintln!("clients={CLIENTS} n={} rps={rate:.1} p99={p99:?} closes=0", times.len());
    (clients, rate, p99)
}

#[test]
fn sharded_http_keep_alive_and_drain() {
    let _lock = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let server = Server::new("", r#"assert req.respond_json(200, "{}").is_ok()"#, 4);
    let mut clients: Vec<_> = (0..CLIENTS).map(|_| connect(server.addr)).collect();
    for _ in 0..WARM {
        for s in &mut clients { send(s, REQUEST); }
        for s in &mut clients { ok(s, b"{}"); }
    }
    let mut rates = Vec::new();
    let mut tails = Vec::new();
    for _ in 0..3 {
        let (s, rate, tail) = round(&server, clients);
        clients = s;
        rates.push(rate);
        tails.push(tail);
    }
    let pid = server.child.id();
    let peers = &sockets(&fds(pid)) - &server.listeners;
    assert_eq!(peers.len(), CLIENTS);
    let accept = watched(pid, &server.listeners, 1, true);
    let idle = watched(pid, &peers, 1, false);
    server.project.write("stop", "");
    for s in &mut clients { eof(s); }
    server.done(CLIENTS * (WARM + 3 * N));
    rates.sort_by(f64::total_cmp);
    tails.sort();
    eprintln!("median_rps={:.1} median_p99={:?} accept={accept:?} idle={idle:?}", rates[1], tails[1]);
    assert!(accept.len() >= 2 && idle.len() >= 2, "single HTTP reactor");
    if std::env::var_os("MAGIC_BENCH_STRICT").is_some_and(|v| v == "1") {
        assert!(rates[1] >= 213_000.0 && tails[1] <= Duration::from_micros(150));
    }
}

const MIXED: &str = r#"
import std/ws

fn frame(c: i64, op: i64, size: i64) -> Result<[u8], str> needs { net } {
    let mut wire: [u8] = []
    while wire.len() < size {
        let part = tcp_read(c, size - wire.len())?
        assert not part.is_empty()
        wire.extend(part)
    }
    match ws.decode_frame(wire, ws.Role.Server, 64) {
        Ok(d) {
            assert d.fin and d.opcode == op and d.consumed == size
            return Ok(d.payload)
        }
        Err(_) { return Err("invalid frame") }
    }
}

fn handle(req: http.Request) -> Result<bool, str> needs { net, fs, clock } {
    if req.path == "/ws" {
        let response = ws.handshake_reply(req.header("sec-websocket-key"), "")
        let c = http.upgrade(req, response.headers)?
        defer tcp_close(c)
        assert tcp_set_timeout(c, 15000)?
        assert req.respond_text(200, "stale").is_err()
        for i in 0..2 {
            let data = frame(c, ws.op_binary(), 9)?
            assert tcp_write(c, ws.encode_binary(data, []))? == 5
        }
        assert hex_encode(frame(c, ws.op_close(), 8)?) == "03e8"
        assert tcp_write(c, ws.encode_close(1000, "", []))? == 4
    } else if req.path.starts_with("/stream") {
        let c = req.conn
        assert http_stream_start_keep_alive(c, 200, "application/octet-stream")?
        assert http_stream_write_bytes(c, str_to_bytes(req.path))? == req.path.len()
        let block = str_to_bytes("x".repeat(8388608))
        assert http_stream_write_bytes(c, block)? == block.len()
        assert http_stream_write_bytes(c, [0, 255, 128])? == 3
        http_stream_finish(c)
        assert http_stream_write_bytes(c, [1]).is_err()
    } else {
        req.respond_json(200, "{}")?
    }
    return Ok(true)
}
"#;

fn bytes(s: &mut Socket, expected: &[u8]) {
    let mut wire = vec![0; expected.len()];
    s.read_exact(&mut wire).unwrap();
    assert_eq!(wire, expected);
}

fn upgrade(addr: SocketAddr, id: u8) -> Socket {
    let mut s = connect(addr);
    let mut request = concat!(
        "GET /ws HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\n",
        "Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n",
        "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
    ).as_bytes().to_vec();
    request.extend([0x82, 0x83, 1, 2, 3, 4, id ^ 1, 2, 252]);
    send(&mut s, request);
    assert_eq!(line(&mut s), "HTTP/1.1 101 Switching Protocols");
    let mut fields = BTreeMap::new();
    loop {
        let item = line(&mut s);
        if item.is_empty() { break; }
        let (name, value) = item.split_once(':').unwrap();
        assert!(fields.insert(name.to_ascii_lowercase(), value.trim().to_owned()).is_none());
        assert!(fields.len() <= 32);
    }
    assert_eq!(fields["sec-websocket-accept"], "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    assert!(fields["connection"].eq_ignore_ascii_case("upgrade"));
    assert!(fields["upgrade"].eq_ignore_ascii_case("websocket"));
    assert!(!fields.contains_key("content-length") && !fields.contains_key("transfer-encoding"));
    bytes(&mut s, &[0x82, 3, id, 0, 255]);
    s
}

fn close_ws(s: &mut Socket, id: u8) {
    send(s, [0x82, 0x83, 5, 6, 7, 8, id ^ 5, 249, 7, 0x88, 0x82, 1, 2, 3, 4, 2, 234]);
    bytes(s, &[0x82, 3, id, 255, 0, 0x88, 2, 3, 232]);
    eof(s);
}

#[test]
fn upgraded_and_streaming_sockets_during_shutdown() {
    let _lock = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut server = Server::new(MIXED, "assert handle(req) == Ok(true)", 32);
    let pid = server.child.id();
    let baseline = fds(pid);
    let initial = cpu_ms(pid);
    let start = Instant::now();
    let addr = server.addr;
    for _ in 0..3 {
        thread::scope(|scope| {
            for id in 0..12 {
                scope.spawn(move || close_ws(&mut upgrade(addr, id), id));
            }
        });
        let settle = Instant::now();
        while fds(pid) != baseline {
            assert!(settle.elapsed() < IO, "descriptor growth after upgrade churn");
            thread::sleep(Duration::from_millis(2));
        }
    }
    let mut idle: Vec<_> = (0..8).map(|_| connect(addr)).collect();
    for s in &mut idle { get(s, "/"); ok(s, b"{}"); }
    let ordinary = sockets(&fds(pid));
    let mut streams: Vec<_> = (0..8).map(|_| connect(addr)).collect();
    for s in &mut streams { get(s, "/"); ok(s, b"{}"); }
    let before = sockets(&fds(pid));
    assert_eq!((&before - &ordinary).len(), 8);
    let ws = thread::scope(|scope| {
        let jobs: Vec<_> = (0..12).map(|id| scope.spawn(move || (upgrade(addr, id), id))).collect();
        for (i, s) in streams.iter_mut().enumerate() {
            let path = format!("/stream/{i}");
            get(s, &path);
            assert!(head(s, 200, "keep-alive").chunked);
            assert_eq!(line(s), format!("{:x}", path.len()));
            bytes(s, path.as_bytes());
            assert_eq!(line(s), "");
        }
        for _ in 0..32 {
            for s in &mut idle { get(s, "/"); }
            for s in &mut idle { ok(s, b"{}"); }
        }
        jobs.into_iter().map(|j| j.join().unwrap()).collect::<Vec<_>>()
    });
    let upgraded = &sockets(&fds(pid)) - &before;
    assert_eq!(upgraded.len(), 12);
    let owners = watched(pid, &upgraded, 1, false);
    let writers = watched(pid, &(&before - &ordinary), 4, false);
    server.project.write("stop", "");
    for s in &mut idle { eof(s); }
    assert!(TcpStream::connect_timeout(&addr, IO).is_err());
    assert!(!server.project.0.join("drained").exists(), "shutdown returned before active streams");
    thread::scope(|scope| {
        for mut s in streams {
            scope.spawn(move || {
                assert_eq!(line(&mut s), "800000");
                let mut block = [0; 16384];
                for _ in 0..512 {
                    s.read_exact(&mut block).unwrap();
                    assert!(block.iter().all(|b| *b == b'x'));
                }
                bytes(&mut s, b"\r\n3\r\n\x00\xff\x80\r\n0\r\n\r\n");
                eof(&mut s);
            });
        }
    });
    wait_file(&server.project, &mut server.child, "drained", IO);
    assert_eq!(sockets(&fds(pid)), upgraded);
    thread::scope(|scope| {
        for (mut s, id) in ws { scope.spawn(move || close_ws(&mut s, id)); }
    });
    report(pid, "mixed", start.elapsed(), initial);
    server.done(3 * 12 + 16 + 12 + 8 + 32 * 8);
    eprintln!("upgraded socket epolls={owners:?} blocked stream epolls={writers:?}");
    assert!(owners.len() >= 2 && writers.len() >= 2, "unsharded TCP reads or streaming writes");
}
