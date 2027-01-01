pub mod common;

use common::{Engine, Project, exact, parity, run};
use std::fmt::Write;
use std::fs;

#[track_caller]
fn check_vm_and_native(source: &str, case_count: usize, error_type: &str) {
    let project = Project::new(source);
    let report = project.cli("test", &["main.mg", "--json"], 0);
    let stdout = String::from_utf8(report.stdout).unwrap();
    assert!(
        stdout.contains(&format!("\"passed\":{case_count},\"failed\":0,\"timed_out\":0")),
        "{stdout}"
    );

    let mut native_source = String::new();
    let mut cases = Vec::new();
    let mut in_test = false;
    for line in source.lines() {
        if let Some(name) = line
            .strip_prefix("test ")
            .and_then(|line| line.strip_suffix(" {"))
        {
            let index = cases.len();
            cases.push(name);
            writeln!(
                native_source,
                "fn case_{index}() -> Result<void, {error_type}> {{"
            )
            .unwrap();
            in_test = true;
            continue;
        }
        if in_test && line == "}" {
            native_source.push_str("    return Ok()\n");
            in_test = false;
        }
        writeln!(native_source, "{line}").unwrap();
    }
    assert!(!in_test);
    assert_eq!(cases.len(), case_count);
    native_source.push_str("\nfn main() needs { io } {\n");
    for (index, name) in cases.iter().enumerate() {
        writeln!(native_source, "    print({name})").unwrap();
        writeln!(native_source, "    assert case_{index}().is_ok()").unwrap();
    }
    native_source.push_str("}\n");

    project.write("main.mg", &native_source);
    let mut command = project.prepare(Engine::Release).unwrap();
    let expected = cases
        .iter()
        .map(|name| name.trim_matches('"'))
        .collect::<Vec<_>>()
        .join("\n");
    exact(
        Engine::Release,
        &run(&mut command, b""),
        0,
        &format!("{expected}\n"),
        "",
    );
}

#[test]
fn url() {
    check_vm_and_native(include_str!("fixtures/std_web/url.mg"), 28, "str");
}

#[test]
fn router() {
    check_vm_and_native(include_str!("fixtures/std_web/router.mg"), 26, "str");
}

#[test]
fn websocket() {
    check_vm_and_native(include_str!("fixtures/std_web/ws.mg"), 22, "ws.WsError");
}

#[test]
fn standalone_websocket_handshake_runs_in_wasm() {
    parity(
        &[Engine::Wasm],
        r#"
import std/ws

fn main() {
    assert ws.accept_key("dGhlIHNhbXBsZSBub25jZQ==") == "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
}
"#,
        "",
    );
}

#[test]
fn uuid() {
    check_vm_and_native(include_str!("fixtures/std_web/uuid.mg"), 9, "uuid.UuidError");
}

#[test]
fn datetime() {
    check_vm_and_native(include_str!("fixtures/std_web/datetime.mg"), 6, "datetime.TimeError");
}

#[test]
fn unused_modules_do_not_change_native_binary_size() {
    let main = "fn main() needs { io } { print(\"hi\") }\n";
    let project = Project::new(main);
    let mut command = project.prepare(Engine::Release).unwrap();
    exact(Engine::Release, &run(&mut command, b""), 0, "hi\n", "");
    let binary = project.0.join("program-release");
    let baseline_size = fs::metadata(&binary).unwrap().len();

    project.write(
        "main.mg",
        &format!("import std/url\nimport std/router\nimport std/ws\nimport std/uuid\nimport std/datetime\n\n{main}"),
    );
    let mut command = project.prepare(Engine::Release).unwrap();
    exact(Engine::Release, &run(&mut command, b""), 0, "hi\n", "");
    assert_eq!(fs::metadata(binary).unwrap().len(), baseline_size);
}
