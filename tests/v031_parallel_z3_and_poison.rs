pub mod common;

use common::{Project, check, run};
use std::fmt::Write;
use std::fs;
use std::process::Command;
use std::time::{Duration, Instant};

const COUNT: usize = 32;
const BAD: [usize; 3] = [2, 15, 27];

fn name(i: usize) -> String {
    format!("step_{:03}", (i * 17 + 9) % 257)
}

fn program(count: usize, mixed: bool) -> String {
    let mut src = String::new();
    for i in 0..count {
        let extra = usize::from(mixed && BAD.contains(&i));
        writeln!(src, "fn {}(x: i64) -> i64 {{", name(i)).unwrap();
        writeln!(src, "    requires x == {i}").unwrap();
        writeln!(src, "    ensures result == x + {}", i + 1).unwrap();
        writeln!(src, "    return x + {}\n}}", i + 1 + extra).unwrap();
    }
    if mixed {
        src.push_str(r#"
fn caller(x: i64) -> i64 {
    requires x == 7
    ensures result == x
    return broken(x)
}
fn broken(x: i64) -> i64 {
    requires x == 7
    ensures result == x
    return x + 1
}
"#);
    }
    src.push_str("fn main() {}\n");
    src
}

fn command(p: &Project, jobs: usize, no_cache: bool) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_magic"));
    cmd.current_dir(&p.0)
        .env("HOME", &p.0)
        .env_remove("MAGIC_NO_CACHE")
        .env("MAGIC_PROVE_JOBS", jobs.to_string())
        .args(["check", "main.mg", "--json"]);
    if no_cache {
        cmd.arg("--no-cache");
    }
    cmd
}

fn verify(cmd: &mut Command, count: usize, mixed: bool, cached: bool) -> String {
    let out = run(cmd, b"");
    assert_eq!(out.status.code(), Some(i32::from(mixed)), "{cmd:?} {out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    let json = String::from_utf8(out.stdout).unwrap();
    assert!(json.starts_with(&format!("{{\"ok\":{},", !mixed)), "{json}");
    let mut proofs = json.split_once("\"proofs\":[").unwrap().1.to_string();
    while let Some(pos) = proofs.find(",\"ms\":") {
        let end = pos + 6 + proofs[pos + 6..].find(',').unwrap();
        proofs[pos + 6..end].parse::<f64>().unwrap();
        proofs.replace_range(pos..end, "");
    }
    let rows: Vec<_> = proofs.split("{\"fn\":\"").skip(1).collect();
    assert_eq!(rows.len(), count + if mixed { 2 } else { 0 }, "{json}");
    for (i, row) in rows[..count].iter().enumerate() {
        let pass = !mixed || !BAD.contains(&i);
        let prefix = format!("{}\",\"passed\":{pass},\"cached\":{cached},\"obligations\":", name(i));
        let n = row.strip_prefix(&prefix).unwrap_or_else(|| panic!("expected {prefix}, got {row}"));
        assert!(n.split(',').next().unwrap().parse::<usize>().unwrap() > 0, "{row}");
        if pass {
            assert!(row.contains("\"reason\":null"), "{row}");
        } else {
            assert!(row.contains("ensures") && row.contains(&format!("\"x\":\"{i}\"")), "{row}");
        }
    }
    if mixed {
        assert!(rows[count].starts_with("caller\",\"passed\":false,\"cached\":false,"), "{json}");
        assert!(rows[count].contains("relies on unverified contract of `broken`"), "{json}");
        assert!(rows[count + 1].starts_with("broken\",\"passed\":false,\"cached\":false,"), "{json}");
        assert!(rows[count + 1].contains("\"x\":\"7\""), "{json}");
    }
    proofs
}

#[test]
fn parallel_and_serial_results_match_in_source_order_including_failures_and_callers() {
    for mixed in [false, true] {
        let p = Project::new(&program(COUNT, mixed));
        let reference = verify(&mut command(&p, 1, true), COUNT, mixed, false);
        for jobs in [4, 2, 4] {
            assert_eq!(verify(&mut command(&p, jobs, true), COUNT, mixed, false), reference);
        }
    }
}

#[test]
fn no_cache_bypasses_a_warm_cache_and_never_populates_a_cold_one() {
    let p = Project::new(&program(COUNT, false));
    let path = p.0.join(".cache/magic/proofs.cache");
    let cold = verify(&mut command(&p, 4, true), COUNT, false, false);
    assert!(!path.exists());
    assert_eq!(verify(&mut command(&p, 4, false), COUNT, false, false), cold);
    let saved = fs::read(&path).unwrap();
    assert!(!saved.is_empty());
    verify(&mut command(&p, 1, false), COUNT, false, true);
    assert_eq!(verify(&mut command(&p, 4, true), COUNT, false, false), cold);
    assert_eq!(fs::read(path).unwrap(), saved);
}

#[cfg(unix)]
#[test]
fn concurrent_sessions_reach_real_z3_queries_within_the_job_limit() {
    use std::os::unix::fs::PermissionsExt;
    for jobs in [1, 4] {
        let p = Project::new(&program(COUNT, false));
        let wrapper = p.0.join("solver");
        p.write("solver", r#"#!/bin/sh
set -eu
{
    while IFS= read -r line
    do
        if [ "$line" = "(check-sat)" ]; then
            : > "query.$$"
            if [ "$MAGIC_PROVE_JOBS" -gt 1 ]; then
                : > "waiting.$$"
                n=0
                while [ "$n" -lt 100 ] && [ ! -f overlap ]; do
                    set -- waiting.*
                    if [ "$#" -ge 2 ]; then
                        : > overlap
                        break
                    fi
                    sleep 0.01
                    n=$((n+1))
                done
                rm -f "waiting.$$"
            fi
            printf '%s\n' "$line"
            cat
            break
        fi
        printf '%s\n' "$line"
    done
} | "$REAL_Z3" "$@"
"#);
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
        let mut cmd = command(&p, jobs, true);
        cmd.env("REAL_Z3", std::env::var_os("MAGIC_Z3").filter(|s| !s.is_empty()).unwrap_or_else(|| "z3".into()));
        cmd.env("MAGIC_Z3", wrapper);
        verify(&mut cmd, COUNT, false, false);
        let sessions = fs::read_dir(&p.0).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with("query.")).count();
        assert!((1..=jobs).contains(&sessions), "{sessions} active solver sessions for jobs={jobs}");
        assert_eq!(p.0.join("overlap").exists(), jobs > 1, "jobs={jobs}, sessions reaching check-sat={sessions}");
    }
}

#[test]
fn uncached_z3_wall_clock_speedup() {
    let count = 192;
    let p = Project::new(&program(count, false));
    let reference = verify(&mut command(&p, 1, true), count, false, false);
    let mut times = [Vec::<Duration>::new(), Vec::new()];
    for i in [0, 1, 1, 0, 0, 1] {
        let mut cmd = command(&p, [1, 4][i], true);
        let start = Instant::now();
        let out = verify(&mut cmd, count, false, false);
        times[i].push(start.elapsed());
        assert_eq!(out, reference);
    }
    for series in &mut times { series.sort(); }
    let ratio = times[0][1].as_secs_f64() / times[1][1].as_secs_f64();
    eprintln!("Z3 jobs=1 vs jobs=4 median speedup {ratio:.3}x, samples {times:?}");
    if std::env::var_os("MAGIC_BENCH_STRICT").is_some_and(|v| v == "1") {
        assert!(ratio >= 1.2, "expected at least 1.2x on four available cores");
    }
}

fn primary(body: &str, ret: &str) {
    for root in ["missing", "missing()"] {
        let expr = body.replace("ROOT", root);
        let src = format!("struct Row {{ name: str }}\nfn probe() -> {ret} {{\n    {expr}\n}}");
        let report = check(&src, 1);
        assert_eq!(report.matches("\"code\":").count(), 1, "{src}\n{report}");
        assert!(report.contains("\"code\":\"unbound_name\",\"line\":3,\"fn\":\"probe\"") &&
            report.contains("`missing`"), "{report}");
    }
}

#[test]
fn poison_flows_through_arithmetic_and_local_bindings() {
    primary("let n = ROOT; return (n * 2) + \"suffix\"", "str");
    primary("return 1 + (ROOT + \"suffix\")", "str");
}

#[test]
fn poison_flows_through_field_access() {
    primary("return ROOT.name", "str");
}

#[test]
fn poison_flows_through_method_chains() {
    primary("return ROOT.to_lower().trim()", "str");
}

#[test]
fn poison_prevents_return_type_cascades() {
    primary("return ROOT", "str");
}

#[test]
fn poison_prevents_struct_field_type_cascades() {
    primary("return Row(name: ROOT)", "Row");
}

#[test]
fn independent_errors_in_the_same_expression_survive_recovery() {
    let report = check(r#"struct Row { name: str, count: i64 }
fn probe() -> Row {
    return Row(name: missing + absent(), count: "bad")
}"#, 1);
    assert_eq!(report.matches("\"code\":").count(), 3, "{report}");
    assert_eq!(report.matches("\"code\":\"unbound_name\"").count(), 2, "{report}");
    assert!(report.contains("`missing`") && report.contains("`absent`"), "{report}");
    assert!(report.contains("\"code\":\"type_mismatch\"") && report.contains("`count`"), "{report}");
}
