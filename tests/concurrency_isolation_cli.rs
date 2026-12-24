pub mod common;

use common::{ALL, Engine, HOSTS, Project, exact, parity, rejects, run};
use std::fs;

#[test]
fn scoped_workers_join_and_unlock_on_early_return() {
    parity(&HOSTS, r#"
struct State {
    count: i64
    history: [i64]
}
fn increment(mu: Mutex<State>, value: i64) {
    for i in 0..100 {
        lock mu as mut s {
            s.count += value
            if i == 99 { s.history.push(value) }
        }
    }
}
fn read(mu: Mutex<State>) -> i64 {
    lock mu as s { return s.count }
}
fn main() needs { async, io } {
    let mut initial = [0]
    let mu = Mutex.new(State(count: 0, history: initial))
    initial.push(999)
    scope {
        spawn increment(mu, 1)
        spawn increment(mu, 2)
        spawn increment(mu, 3)
        spawn increment(mu, 4)
    }
    assert read(mu) == 1000
    let mut snapshot = lock mu as s { s.history }
    snapshot.sort()
    assert snapshot == [0, 1, 2, 3, 4]
    snapshot.push(99)
    let size = lock mu as s { s.history.len() }
    print(read(mu), size)
}
"#, "1000 5\n");
}

#[test]
fn channels_preserve_fifo_and_isolate_mutable_payloads() {
    parity(&HOSTS, r#"
fn sender(ch: chan<i64>) needs { async } {
    for i in 0..32 { send(ch, i) }
}
fn main() needs { async, io } {
    let inbox: chan<[i64]> = chan(1)
    let mut values = [1, 2]
    send(inbox, values)
    values[0] = 90
    let mut snapshot = recv(inbox)
    snapshot.push(3)
    assert values == [90, 2] and snapshot == [1, 2, 3]
    let sync: chan<i64> = chan(0)
    assert recv_timeout(sync, 10) == None
    let mut total = 0
    scope {
        spawn sender(sync)
        for i in 0..32 {
            let n = recv(sync)
            assert n == i
            total += n
        }
    }
    print(total)
}
"#, "496\n");
}

#[test]
fn checker_rejects_unsafe_task_sharing_and_suspension_while_locked() {
    for (src, code) in [
        ("fn work() {} fn bad() needs { async } { spawn work() }", "spawn_outside_scope"),
        ("fn work(xs: [i64]) {} fn bad() needs { async } { let a = [1]; scope { spawn work(a) } }", "spawn_shared_mut"),
        ("fn bad(mu: Mutex<i64>) { lock mu as a { lock mu as b { assert a == b } } }", "mutex_reentrant_lock"),
        ("fn wait() needs { clock } { sleep_ms(1) } fn bad(mu: Mutex<i64>) needs { clock } { lock mu as n { wait() } }", "suspend_in_lock"),
        ("fn noisy(n: i64) -> i64 needs { io } { print(n); return n } fn bad() needs { par } { let xs = parallel_map([1], noisy) }", "parallel_requires_pure"),
    ] {
        rejects(src, code);
    }
}

#[test]
fn parallel_callbacks_preserve_order_and_share_the_isolate_budget() {
    let src = r#"
fn square(n: i64) -> i64 { return n * n }
fn main() needs { par, io } {
    let ys = parallel_map([4, 1, 3, 2], square)
    assert ys == [16, 1, 9, 4]
    print(parallel_sum(10, square))
}
"#;
    parity(&[Engine::Vm], src, "285\n");
    let p = Project::new(src);
    let out = p.cli("isolate", &["main.mg", "--allow", "par,io", "--json"], 0);
    assert!(String::from_utf8_lossy(&out.stdout).contains(r#""output":["285"]"#), "{out:?}");
    let denied = p.cli("isolate", &["main.mg", "--allow", "par,io", "--fuel", "15", "--json"], 1);
    assert!(String::from_utf8_lossy(&denied.stdout).contains("fuel_exhausted"), "{denied:?}");
}

#[test]
fn isolate_rejects_each_ungranted_host_effect_even_in_unused_functions() {
    for (cap, body) in [
        ("env", r#"let value = env_get("MAGIC_SUITE_VALUE")"#),
        ("fs", r#"let _ = fs_write_text("forbidden", "data")"#),
        ("net", r#"let _ = http_listen("127.0.0.1:0")"#),
        ("exec", r#"let _ = exec_run("/bin/true", [], "", 500)"#),
    ] {
        let p = Project::new(&format!("fn unused() needs {{ {cap} }} {{ {body} }}\nfn main() {{}}\n"));
        p.cli("check", &["main.mg"], 0);
        let out = p.cli("isolate", &["main.mg", "--allow", "io", "--json"], 1);
        let report = String::from_utf8(out.stdout).unwrap();
        assert!(report.contains("\"code\":\"sandbox_capability_denied\""), "{report}");
        assert!(report.contains(&format!("\"capability\":\"{cap}\"")), "{report}");
        assert!(!p.0.join("forbidden").exists());
    }
}

#[test]
fn explicit_isolate_grants_enable_only_requested_io() {
    let p = Project::new(r#"
fn main() -> i64 needs { fs, io } {
    match fs_read_text("input.txt") {
        Ok(s) { print(s); return s.len() }
        Err(_) { return -1 }
    }
}
"#);
    p.write("input.txt", "ready");
    p.cli("isolate", &["main.mg", "--allow", "io"], 1);
    let allowed = p.cli("isolate", &["main.mg", "--allow", "io,fs", "--json"], 0);
    let report = String::from_utf8(allowed.stdout).unwrap();
    assert!(report.contains(r#""result":"5""#) && report.contains(r#""output":["ready"]"#), "{report}");
}

#[test]
fn isolate_distinguishes_fuel_memory_assertions_and_index_errors() {
    for (body, code) in [
        ("while true {}", "fuel_exhausted"),
        ("arena { let xs: [i64] = arena.slice(8192, 7); assert xs[0] == 7 }", "arena_oom"),
        ("assert false", "assert_failed"),
        ("let xs = [1]; assert xs[1] == 0", "runtime_error"),
    ] {
        let p = Project::new(&format!("fn main() {{ {body} }}"));
        let out = p.cli("isolate", &["main.mg", "--fuel", "2000", "--mem-kb", "2", "--json"], 1);
        let report = String::from_utf8(out.stdout).unwrap();
        assert!(report.contains(&format!("\"code\":\"{code}\"")), "{report}");
        assert!(report.contains("\"fuel_limit\":2000") && report.contains("\"mem_limit_bytes\":2048"), "{report}");
    }
}

#[test]
fn check_run_and_build_observe_current_sources_across_targets() {
    let p = Project::new("fn main() needs { io } { print(1) }\n");
    p.cli("check", &["main.mg", "--json"], 0);
    assert_eq!(p.cli("run", &["main.mg"], 0).stdout, b"1\n");
    p.write("main.mg", "fn main() needs { io } { print(2); exit(7) }\n");
    for engine in ALL {
        if let Some(mut cmd) = p.prepare(engine) {
            exact(engine, &run(&mut cmd, b""), 7, "2\n", "");
        }
    }
}

#[test]
fn ineligible_main_is_diagnosed_even_with_exportable_helpers() {
    let p = Project::new(r#"
fn next(x: i64) -> i64 { return x + 1 }
fn main() -> i64 {
    let xs = [1, 2, 3]
    let ys = xs.map(next)
    return ys.len()
}
"#);
    p.cli("check", &["main.mg"], 0);
    for (mode, diagnostic) in [
        ("--wasm", "[wasm_unsupported]"),
        ("--dev", "[native_unsupported]"),
        ("--release", "[native_unsupported]"),
    ] {
        let out = p.cli("build", &[mode, "main.mg", "-o", "ineligible"], 1);
        assert!(String::from_utf8_lossy(&out.stderr).contains(diagnostic), "{out:?}");
        assert!(!p.0.join("ineligible").exists());
    }
}

#[test]
fn test_runner_reports_failure_timeout_filtered_pass_and_listing() {
    let p = Project::new(r#"
test "ordinary" { assert true }
test "bad \"quote\"" { assert false }
test "slow" { while true {} }
"#);
    let out = p.cli("test", &["main.mg", "--timeout-ms", "150", "--json"], 1);
    assert!(out.stderr.is_empty(), "{out:?}");
    let report = String::from_utf8(out.stdout).unwrap();
    for part in [
        r#""passed":1,"failed":1,"timed_out":1"#,
        r#""name":"ordinary","status":"pass""#,
        r#""name":"bad \"quote\"","status":"fail""#,
        r#""name":"slow","status":"timeout""#,
        "timed out after 150 ms",
    ] {
        assert!(report.contains(part), "{part}\n{report}");
    }
    let good = p.cli("test", &["main.mg", "-k", "ordinary", "--json"], 0);
    assert!(String::from_utf8_lossy(&good.stdout).contains(r#""passed":1,"failed":0,"timed_out":0"#));
    let fail = p.cli("test", &["main.mg", "-k", "bad", "--json"], 1);
    assert!(String::from_utf8_lossy(&fail.stdout).contains(r#""passed":0,"failed":1,"timed_out":0"#));
    let list = p.cli("test", &["main.mg", "--list"], 0);
    assert!(String::from_utf8_lossy(&list.stdout).contains(":: slow"), "{list:?}");
}

#[test]
fn formatting_is_idempotent_and_check_mode_never_rewrites() {
    let original = "fn main() needs { io } { let n=6*7;print(n) }\n";
    let p = Project::new(original);
    let path = p.0.join("main.mg");
    p.cli("fmt", &["--check", "main.mg"], 1);
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    p.cli("fmt", &["main.mg"], 0);
    let formatted = fs::read_to_string(&path).unwrap();
    assert!(formatted.contains("\n    let n = 6 * 7\n"), "{formatted}");
    p.cli("fmt", &["--check", "main.mg"], 0);
    p.cli("fmt", &["main.mg"], 0);
    assert_eq!(fs::read_to_string(path).unwrap(), formatted);
    assert_eq!(p.cli("run", &["main.mg"], 0).stdout, b"42\n");
}

#[test]
fn merge_driver_combines_independent_functions_and_marks_conflicts() {
    let base = "fn left() -> i64 { return 1 }\nfn right() -> i64 { return 2 }\nfn main() needs { io } { print(left() + right()) }\n";
    let p = Project::new(base);
    p.write("base.mg", base);
    p.write("main.mg", &base.replace("return 1", "return 10"));
    p.write("theirs.mg", &base.replace("return 2", "return 32"));
    let args = ["base.mg", "main.mg", "theirs.mg"];
    p.cli("merge-driver", &args, 0);
    assert_eq!(p.cli("run", &["main.mg"], 0).stdout, b"42\n");
    p.write("main.mg", &base.replace("return 1", "return 10"));
    p.write("theirs.mg", &base.replace("return 1", "return 99"));
    p.cli("merge-driver", &args, 1);
    let merged = fs::read_to_string(p.0.join("main.mg")).unwrap();
    for marker in ["<<<<<<< ours", "return 10", "=======", "return 99", ">>>>>>> theirs"] {
        assert!(merged.contains(marker), "{merged}");
    }
    assert_eq!(fs::read_to_string(p.0.join("base.mg")).unwrap(), base);
}

#[test]
fn aliased_imports_resolve_relative_to_each_file_and_refresh() {
    let p = Project::new("import lib/a as a\nimport lib/b as b\nfn main() needs { io } { print(a.value(), b.value()) }\n");
    p.write("lib/a.mg", "import price as price\nfn value() -> i64 { return price.net() + 1 }\n");
    p.write("lib/price.mg", "fn net() -> i64 { return 10 }\n");
    p.write("lib/b.mg", "fn value() -> i64 { return 20 }\n");
    assert_eq!(p.cli("run", &["main.mg"], 0).stdout, b"11 20\n");
    p.write("lib/price.mg", "fn net() -> i64 { return 30 }\n");
    assert_eq!(p.cli("run", &["main.mg"], 0).stdout, b"31 20\n");
}

#[test]
fn import_cycles_are_deduplicated_but_recursive_layouts_are_rejected() {
    let p = Project::new("import peer\nfn value() -> i64 { return 3 }\nfn main() needs { io } { print(twice()) }\n");
    p.write("peer.mg", "import main\nfn twice() -> i64 { return value() * 2 }\n");
    assert_eq!(p.cli("run", &["main.mg"], 0).stdout, b"6\n");
    p.write("main.mg", "import peer\nstruct Parent { child: Child }\n");
    p.write("peer.mg", "import main\nstruct Child { parent: Parent }\n");
    let out = p.cli("check", &["main.mg", "--json"], 1);
    assert!(String::from_utf8_lossy(&out.stdout).contains("recursive_layout"), "{out:?}");
}
