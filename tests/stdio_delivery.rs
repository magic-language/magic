pub mod common;

use common::{Engine, Project};
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::process::Stdio;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

#[test]
#[cfg(target_os = "linux")]
fn failed_stdout_must_not_report_success() {
    let p = Project::new(r#"fn main() needs { io } { print("important") }"#);
    let mut wrong = Vec::new();
    for mode in [Engine::Dev, Engine::Release] {
        let full = OpenOptions::new().write(true).open("/dev/full").unwrap();
        let status = p.prepare(mode).unwrap().stdout(full).status().unwrap();
        if status.success() { wrong.push(mode); }
    }
    assert!(wrong.is_empty(), "lost output with exit 0 in {wrong:?}");

    let p_ret = Project::new(r#"fn main() -> i64 { return 42 }"#);
    for mode in [Engine::Dev, Engine::Release] {
        let full = OpenOptions::new().write(true).open("/dev/full").unwrap();
        let status = p_ret.prepare(mode).unwrap().stdout(full).status().unwrap();
        assert!(!status.success(), "lost return output with exit 0 in {mode:?}");
    }

    let p_exit = Project::new(r#"fn main() needs { io } { print("important"); exit(0) }"#);
    for mode in [Engine::Dev, Engine::Release] {
        let full = OpenOptions::new().write(true).open("/dev/full").unwrap();
        let status = p_exit.prepare(mode).unwrap().stdout(full).status().unwrap();
        assert!(!status.success(), "lost exit(0) output with exit 0 in {mode:?}");
    }
}

#[test]
fn print_delivers_handshake_before_stdin_read() {
    let p = Project::new(r#"
fn main() needs { io } {
    print("ready")
    match read_stdin() {
        Ok(text) { print(text.len()) }
        Err(e) { exit(2) }
    }
}
"#);
    let mut stalled = Vec::new();
    for mode in [Engine::Vm, Engine::Dev, Engine::Release] {
        let mut child = p.prepare(mode).unwrap()
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let (tx, rx) = mpsc::channel();
        let reader = thread::spawn(move || {
            let mut line = String::new();
            stdout.read_line(&mut line).unwrap();
            let _ = tx.send(line);
            let mut reply = String::new();
            stdout.read_line(&mut reply).unwrap();
            reply
        });
        if rx.recv_timeout(Duration::from_secs(2)).as_deref() != Ok("ready\n") {
            stalled.push(mode);
        }
        child.stdin.take().unwrap().write_all(b"abc").unwrap();
        assert!(child.wait().unwrap().success());
        assert_eq!(reader.join().unwrap(), "3\n");
    }
    assert!(stalled.is_empty(), "missing handshake in {stalled:?}");
}

#[test]
fn concurrent_print_keeps_one_record_per_line() {
    let p = Project::new(r#"
fn emit(worker: i64) needs { io } {
    for row in 0..5000 {
        print(worker, row)
    }
}
fn main() needs { io, async } {
    scope {
        for i in 0..8 { spawn emit(i) }
    }
}
"#);
    let mut expected: Vec<_> = (0..8)
        .flat_map(|w| (0..5000).map(move |r| format!("{w} {r}")))
        .collect();
    expected.sort_unstable();
    let mut broken = Vec::new();
    for mode in common::HOSTS {
        let mut command = p.prepare(mode).unwrap();
        command.env("MAGIC_THREADS", "8");
        let result = common::run(&mut command, b"");
        assert!(result.status.success());
        let text = String::from_utf8(result.stdout).unwrap();
        let mut lines: Vec<_> = text.lines().collect();
        lines.sort_unstable();
        if lines != expected { broken.push(mode); }
    }
    assert!(broken.is_empty(), "corrupt records in {broken:?}");
}
