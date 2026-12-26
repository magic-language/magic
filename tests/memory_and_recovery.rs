pub mod common;
pub mod support;

use common::{Engine, HOSTS, Project, Running, parity, run};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::thread;
use support::*;

fn movement(i: usize) -> (String, String) {
    let sku = i % 128;
    let delta = if (i / 128) % 2 == 0 { 5 } else { -5 };
    let fields = format!(r#""id":"m{i}","sku":"p{sku:03}","delta":{delta}"#);
    (format!("{{{fields}}}"), format!(r#"{{{fields},"after":{}}}"#, delta.max(0)))
}

fn journal(p: &Project, rows: usize) -> String {
    let mut out = BufWriter::new(File::create(p.0.join("stock.ndjson")).unwrap());
    for i in 0..rows {
        writeln!(out, "{}", movement(i).1).unwrap();
    }
    out.flush().unwrap();
    let fields: Vec<_> = (0..128).map(|sku| {
        let count = rows / 128 + usize::from(sku < rows % 128);
        format!(r#""p{sku:03}":{}"#, 5 * (count % 2))
    }).collect();
    format!("{{{}}}", fields.join(","))
}

#[cfg(target_os = "linux")]
#[test]
fn quarter_million_recovery_including_first_snapshot_fits_105_mib() {
    let p = Project::new(STOCK);
    let expected = journal(&p, 250_000);
    let file = p.0.join("stock.ndjson");
    let bytes = fs::metadata(&file).unwrap().len();
    assert_eq!(bytes, 12_513_834);
    let app = Stock::start(&p);
    let mut s = connect(app.addr);
    get(&mut s, "/stock");
    ok(&mut s, expected.as_bytes());
    let peak = kib(app.id(), "VmHWM");
    let rss = kib(app.id(), "VmRSS");
    eprintln!("recovery rows=250000 journal={bytes} VmHWM={peak} KiB VmRSS={rss} KiB");
    assert!(peak <= 105 * 1024, "recovery peaked at {peak} KiB");
    for i in [0, 127, 128, 124_999, 125_000, 229_376, 249_999] {
        let (change, receipt) = movement(i);
        post(&mut s, "/moves", change.as_bytes());
        ok(&mut s, receipt.as_bytes());
    }
    post(&mut s, "/moves", br#"{"id":"m0","sku":"p000","delta":1}"#);
    expect(&mut s, 409, "keep-alive", br#"{"error":"id reused"}"#);
    get(&mut s, "/stock");
    ok(&mut s, expected.as_bytes());
    assert_eq!(fs::metadata(file).unwrap().len(), bytes);
    drop(s);
    app.stop(&p);
}

#[test]
fn recovery_rejects_duplicate_inconsistent_and_torn_tail_before_binding() {
    let p = Project::new(STOCK);
    let mut cmd = p.prepare(Engine::Release).unwrap();
    let row = movement(0).1;
    for (tail, message) in [
        (format!("{row}\n"), "invalid journal entry"),
        (format!("{}\n", movement(128).1.replace("\"after\":0", "\"after\":1")), "journal balance mismatch"),
        (movement(1).1, "truncated journal"),
    ] {
        let content = format!("{row}\n{tail}");
        p.write("stock.ndjson", &content);
        let mut child = Running::start(&mut cmd, b"");
        let t = std::time::Instant::now();
        while !child.done() {
            assert!(t.elapsed() < IO, "invalid journal reached serving loop");
            thread::sleep(std::time::Duration::from_millis(5));
        }
        let out = child.finish();
        common::exact(Engine::Release, &out, 1, "", &format!("{message}\n"));
        assert_eq!(fs::read_to_string(p.0.join("stock.ndjson")).unwrap(), content);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn nonempty_stock_rss_stabilizes_across_twenty_thousand_requests() {
    let p = Project::new(STOCK);
    let expected = journal(&p, 4_000);
    let app = Stock::start(&p);
    let mut clients: Vec<_> = (0..8).map(|_| connect(app.addr)).collect();
    let mut batch = |count: usize| {
        thread::scope(|scope| {
            for s in &mut clients {
                let body = expected.as_bytes();
                scope.spawn(move || {
                    for _ in 0..count {
                        get(s, "/stock");
                        ok(s, body);
                    }
                });
            }
        });
    };
    batch(250);
    let baseline = kib(app.id(), "VmRSS");
    let mut samples = Vec::new();
    for _ in 0..5 {
        batch(500);
        samples.push(kib(app.id(), "VmRSS"));
    }
    let peak = kib(app.id(), "VmHWM");
    eprintln!("warm={baseline} KiB samples={samples:?} peak={peak} KiB");
    assert!(samples.iter().all(|n| *n <= baseline + 8 * 1024), "{baseline} {samples:?}");
    assert!(samples[4] <= baseline + 4 * 1024, "{baseline} {samples:?}");
    assert!(peak <= 48 * 1024, "sustained peak {peak} KiB");
    drop(clients);
    app.stop(&p);
}

#[test]
fn map_reserve_preserves_aliases_entries_independent_copies_and_failure_atomicity() {
    parity(&HOSTS, r#"
fn main() needs { io } {
    let m: Map<str, i64> = {"before": 7}
    let alias = m
    let copy = m.copy()
    assert m.reserve(1024) == Ok(true)
    let capacity = m.capacity()
    assert capacity >= 1024 and alias.capacity() == capacity
    assert m.reserve(0) == Ok(true) and m.capacity() == capacity
    for i in 0..1023 { alias.set(to_str(i), i) }
    assert m.len() == 1024 and m.capacity() == capacity
    assert m.get("before") == Some(7) and m.get("1022") == Some(1022)
    assert copy.len() == 1 and copy.get("before") == Some(7)
    assert m.reserve(-1) == Err("invalid map capacity")
    assert m.reserve(9223372036854775807) == Err("invalid map capacity")
    assert m.capacity() == capacity and m.len() == 1024
    assert m.get("0") == Some(0) and m.get("before") == Some(7)
    print("ok")
}
"#, "ok\n");
}

#[cfg(target_os = "linux")]
#[test]
fn preallocated_map_holds_all_receipts_without_a_growth_peak() {
    let p = Project::new(r#"
struct Entry {
    id: str
    sku: str
    delta: i64
    after: i64
}
fn main() needs { fs, clock, io } {
    let seen: Map<str, Entry> = {}
    assert seen.reserve(250000) == Ok(true)
    let capacity = seen.capacity()
    assert capacity >= 250000
    for i in 0..250000 {
        let key = f"m{i}"
        let sku = "p" + to_str(i % 128)
        seen.set(key, Entry(id: key, sku: sku, delta: 1, after: i))
    }
    assert seen.len() == 250000 and seen.capacity() == capacity
    assert fs_write_text("filled", "ok").is_ok()
    while not fs_exists("verify").unwrap_or(false) { sleep_ms(2) }
    let mut total: i64 = 0
    for i in 0..250000 {
        let key = f"m{i}"
        match seen.get(key) {
            Some(entry) {
                assert entry.after == i and entry.delta == 1 and entry.id == key
                assert entry.sku == "p" + to_str(i % 128)
                total += entry.after
            }
            None { assert false }
        }
    }
    print(total)
}
"#);
    let mut child = Running::start(&mut p.prepare(Engine::Release).unwrap(), b"");
    wait_file(&p, &mut child, "filled", IO);
    let peak = kib(child.id(), "VmHWM");
    assert!(peak <= 68 * 1024, "reserved map peak={peak} KiB");
    p.write("verify", "");
    finish(Engine::Release, child, IO, "31249875000\n");
}

#[test]
fn moving_fresh_recovery_state_into_a_mutex_does_not_alias_live_maps() {
    let p = Project::new(r#"
struct State {
    seen: Map<str, i64>
}
fn main() needs { io } {
    let rows: Map<str, i64> = {"old": 1}
    let s = State(seen: rows)
    let mu = Mutex.new(s)
    rows.set("late", 2)
    lock mu as mut v {
        assert v.seen.get("late") == None
        v.seen.set("old", 3)
    }
    let snapshot = lock mu as v { v.seen }
    snapshot.set("old", 4)
    let stored = lock mu as v { v.seen.get("old").unwrap_or(-1) }
    assert stored == 3 and rows.get("old") == Some(1)
    print("ok")
}
"#);
    for engine in HOSTS {
        common::exact(engine, &run(&mut p.prepare(engine).unwrap(), b""), 0, "ok\n", "");
    }
}
