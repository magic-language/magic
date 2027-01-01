pub mod common;
pub mod support;

use common::{HOSTS, Project, Running, accepts, exact, parity, rejects, run};
use std::fs::{self, File};
use std::time::{Duration, UNIX_EPOCH};
use support::{IO, finish, wait_file};

#[test]
fn file_and_directory_mtime_match_the_host_to_the_millisecond() {
    for engine in HOSTS {
        let p = Project::new(r#"
import std/fs as fs

fn inspect() -> Result<bool, str> needs { fs, io } {
    let before: i64 = fs.mtime_ms("dir/item")?
    assert fs_mtime_ms("dir/item")? == before
    print(before)
    print(fs.mtime_ms("dir")?)
    assert fs.mtime_ms("missing").is_err()
    assert fs.write_text("dir/item", "updated")? == 7
    let after = fs.mtime_ms("dir/item")?
    assert after > before
    print(after)
    return Ok(true)
}

fn main() needs { fs, io } { assert inspect() == Ok(true) }
"#);
        let mut cmd = p.prepare(engine).unwrap();
        p.write("dir/item", "old");
        let path = p.0.join("dir/item");
        let dir = p.0.join("dir");
        let stamp = |path: &std::path::Path| fs::metadata(path).unwrap().modified().unwrap()
            .duration_since(UNIX_EPOCH).unwrap().as_millis();
        File::open(&path).unwrap().set_modified(UNIX_EPOCH + Duration::from_millis(1_234_567_890_123)).unwrap();
        File::open(&dir).unwrap().set_modified(UNIX_EPOCH + Duration::from_millis(1_456_789_012_345)).unwrap();
        let before = stamp(&path);
        let directory = stamp(&dir);
        let output = run(&mut cmd, b"");
        let after = stamp(&path);
        exact(engine, &output, 0, &format!("{before}\n{directory}\n{after}\n"), "");
        assert_eq!(fs::read(path).unwrap(), b"updated");
    }
}

#[test]
fn mtime_requires_fs() {
    for call in ["fs.mtime_ms", "fs_mtime_ms"] {
        let source = format!("import std/fs as fs\nfn probe() -> Result<i64, str> needs {{ fs }} {{ return {call}(\".\") }}");
        accepts(&source);
        rejects(&source.replace("needs { fs }", ""), "missing_capability");
    }
}

#[test]
fn process_permissions_are_checked_individually() {
    let run = r#"import std/proc as proc
fn probe(ctx: Context) -> Result<proc.Output, str> needs { proc, clock, async } {
    return proc.exec_run_ctx(ctx, "true", [], ".", {}, "")
}"#;
    accepts(run);
    for remaining in ["clock, async", "proc, async", "proc, clock"] {
        rejects(&run.replace("proc, clock, async", remaining), "missing_capability");
    }
    let kill = r#"import std/proc as proc
fn probe(h: i64) -> Result<bool, str> needs { proc } { return proc.exec_kill(h) }"#;
    accepts(kill);
    rejects(&kill.replace("needs { proc }", ""), "missing_capability");
}

#[test]
fn run_ctx_preserves_cwd_env_stdin_exit_and_both_output_streams() {
    parity(&HOSTS, r#"
import std/proc as proc

fn run_child() -> Result<bool, str> needs { fs, proc, clock, async } {
    fs_mkdir_all("work")?
    fs_write_text("work/marker", "cwd")?
    let script = "cat marker; cat; printf '%s' \"$V020\" >&2; exit 17"
    let out = proc.exec_run_ctx(ctx_background(), "/bin/sh", ["-c", script], "work", {"V020": "env"}, "stdin")?
    assert out.code == 17 and out.stdout == "cwdstdin" and out.stderr == "env"
    let ctx = ctx_with_cancel(ctx_background())
    ctx_cancel(ctx)
    match proc.exec_run_ctx(ctx, "/bin/sh", ["-c", "touch unexpected"], ".", {}, "") {
        Err(e) { assert e == "canceled" }
        Ok(_) { assert false }
    }
    assert not fs_exists("unexpected")?
    return Ok(true)
}

fn main() needs { fs, proc, clock, async } { assert run_child() == Ok(true) }
"#, "");
}

const CHILD: &str = r#"
import std/proc as proc

fn cancel(ctx: Context, start: chan<i64>) needs { fs, async, clock } {
    while not fs_exists("go").unwrap_or(false) { sleep_ms(1) }
    send(start, clock_us())
    ctx_cancel(ctx)
}

fn exercise(mode: str) -> Result<bool, str> needs { fs, async, clock, proc, exec } {
    let argv = ["-c", "echo $$ > pid.tmp; mv pid.tmp pid; exec sleep 30"]
    if mode == "kill" {
        let h = proc.spawn("/bin/sh", argv, ".", {}, false, "")?
        while not fs_exists("go")? { sleep_ms(1) }
        assert proc.exec_kill(h) == Ok(true)
        match proc.wait(h, 500, 1024) {
            Err(e) { assert e == "cancelled" or e == "invalid exec handle" }
            Ok(_) { assert false }
        }
        assert proc.exec_kill(h) != Ok(true)
    } else {
        let deadline = mode == "deadline"
        let start: chan<i64> = chan(1)
        let ctx = if deadline { ctx_with_timeout(ctx_background(), 750) } else { ctx_with_cancel(ctx_background()) }
        let due = clock_us() + 750000
        scope {
            if not deadline { spawn cancel(ctx, start) }
            let outcome = proc.exec_run_ctx(ctx, "/bin/sh", argv, ".", {}, "")
            let returned = clock_us()
            assert ctx_is_done(ctx)
            let since = if deadline { due } else { recv(start) }
            if not deadline { assert returned >= since }
            assert returned - since <= 500000
            match outcome {
                Err(e) {
                    if deadline { assert e == "deadline_exceeded" }
                    else { assert e == "canceled" }
                }
                Ok(_) { assert false }
            }
        }
    }
    fs_write_text("returned", "yes")?
    while not fs_exists("verified")? { sleep_ms(1) }
    return Ok(true)
}

fn main() needs { io, proc, exec, fs, clock, async } {
    let argv = args().unwrap_or([])
    assert exercise(argv[0]) == Ok(true)
}
"#;

fn child_exists(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        fs::metadata(format!("/proc/{pid}")).is_ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        std::process::Command::new("kill").args(["-0", &pid.to_string()]).output().unwrap().status.success()
    }
}

fn check_reaping(mode: &str) {
    accepts(CHILD);
    for engine in HOSTS {
        let p = Project::new(CHILD);
        let mut cmd = p.prepare(engine).unwrap();
        cmd.env("MAGIC_THREADS", "2").arg(mode);
        let mut parent = Running::start(&mut cmd, b"");
        let pid: u32 = wait_file(&p, &mut parent, "pid", IO).trim().parse().unwrap();
        assert!(pid > 1 && child_exists(pid));
        p.write("go", "");
        wait_file(&p, &mut parent, "returned", Duration::from_secs(2));
        assert!(!parent.done());
        assert!(!child_exists(pid), "{engine:?} {mode} left child {pid} alive or defunct");
        p.write("verified", "");
        finish(engine, parent, IO, "");
    }
}

#[test]
fn cancellation_terminates_and_reaps_within_500_ms() {
    check_reaping("cancel");
}

#[test]
fn deadline_terminates_and_reaps_within_500_ms() {
    check_reaping("deadline");
}

#[test]
fn kill_targets_a_live_handle_and_rejects_reuse() {
    check_reaping("kill");
}
