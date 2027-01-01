pub mod common;
pub mod support;

use common::{HOSTS, Project, Running, accepts, check, exact, rejects, run};
use std::fs;
use std::process::Command;
use support::*;

fn inspect(p: &Project) -> String {
    let out = p.cli("inspect", &["main.mg", "--no-color"], 0);
    let view = String::from_utf8(out.stdout).unwrap();
    for prefix in ["__mgm", "__priv_", "__mg_"] {
        assert!(!view.contains(prefix), "internal name {prefix} in {view}");
    }
    view
}

#[test]
fn inspect_disambiguates_imports_in_structs_impls_and_nested_signatures() {
    let p = Project::new(r#"
import std/http as web
import lib/other as other
struct Envelope {
    first: web.Request
    second: other.Request
}
fn route(q: chan<Option<web.Request>>, arg: other.Request) -> Result<other.Request, str> {
    return Ok(arg)
}
"#);
    p.write("lib/other.mg", "struct Request {\n    tag: str\n}\n");
    let view = inspect(&p);
    for text in [
        "struct Envelope { first: web.Request, second: other.Request }",
        "fn route(q: chan<Option<web.Request>>, arg: other.Request) -> Result<other.Request, str>",
        "struct web.Request {", "struct other.Request {", "impl web.Request {",
        "fn accept(srv: i64) -> Result<web.Request, str>",
        "fn respond_text(self, status: i64, text: str) -> Result<i64, str>",
    ] {
        assert!(view.contains(text), "missing {text:?} in {view}");
    }
}

#[test]
fn inspect_distinguishes_local_work_alias_mutation_transitive_writes_and_io() {
    let view = inspect(&Project::new(r#"
struct Bag {
    rows: Map<str, i64>
}
fn read(rows: Map<str, i64>) -> i64 { return rows.get("x").unwrap_or(0) }
fn local_only(n: i64) -> i64 {
    let rows: Map<str, i64> = {}
    record(rows, n)
    return read(rows)
}
fn edit_copy(xs: [i64]) -> i64 {
    let ys = xs.copy()
    ys.push(1)
    return ys.len()
}
fn record(rows: Map<str, i64>, n: i64) {
    rows.set("x", n)
}
fn relay(rows: Map<str, i64>) -> Map<str, i64> { return rows }
fn edit_alias(rows: Map<str, i64>) {
    let alias = relay(rows)
    alias.set("y", 2)
}
fn indirect(bag: Bag) {
    record(bag.rows, 3)
}
fn append(xs: [i64]) { xs.push(1) }
fn replace(mut xs: [i64]) { xs[0] = 9 }
fn emit(rows: Map<str, i64>) needs { io } { print(read(rows)) }
fn both(rows: Map<str, i64>) needs { io } {
    record(rows, 4)
    print(read(rows))
}
"#));
    for (names, label) in [
        (&["read", "local_only", "edit_copy", "relay"][..], "pure (no I/O)"),
        (&["record", "edit_alias", "indirect", "append", "replace"][..], "mutates arguments (no I/O)"),
        (&["emit"][..], "needs { io }"),
        (&["both"][..], "needs { io }, mutates arguments"),
    ] {
        for name in names {
            let signature = view.lines().find(|line| line.trim_start().starts_with(&format!("fn {name}(")))
                .unwrap_or_else(|| panic!("missing {name} in {view}"));
            assert_eq!(signature.split_once('|').unwrap().1.trim(), label, "{signature}");
        }
    }
}

#[test]
fn missing_test_capability_suggests_a_provider() {
    let source = r#"
fn exists(path: str) -> Result<bool, str> needs { fs } {
    return fs_exists(path)
}

test "absent journal" {
    assert exists("missing.ndjson") == Ok(false)
}
"#;
    let project = Project::new(source);
    let out = project.cli("check", &["main.mg", "--json"], 1);
    let json = String::from_utf8(out.stdout).unwrap();
    assert!(json.contains("missing_capability"), "{json}");
    assert!(json.contains("add `with fs` to the test declaration"), "{json}");
    assert!(!json.contains("enclosing function signature"), "{json}");

    project.write("fixed.mg", &source.replace("\"absent journal\" {", "\"absent journal\" with fs {"));
    project.cli("test", &["fixed.mg"], 0);
}

#[test]
fn cross_module_linear_hint_points_to_exported_consumer() {
    let source = r#"
module journal {
    linear struct Pending {
        row: str
    }

    fn prepare() -> Pending {
        return Pending(row: "{}")
    }

    fn cancel(move pending: Pending) {
        consume(move pending)
    }
}

fn preview() {
    let pending = prepare()
}
"#;
    let project = Project::new(source);
    let out = project.cli("check", &["main.mg", "--json"], 1);
    let json = String::from_utf8(out.stdout).unwrap();
    assert!(json.contains("linear_not_consumed"), "{json}");
    assert!(json.contains("exported consuming function from its defining module"), "{json}");
    assert!(json.contains("return it along every branch"), "{json}");
    assert!(!json.contains("consume(move"), "{json}");

    let fixed = source.replace("let pending = prepare()", "let pending = prepare()\n    cancel(move pending)");
    project.write("fixed.mg", &fixed);
    project.cli("check", &["fixed.mg", "--json"], 0);

    let same_module = source.replace("}\n\nfn preview()", "fn preview()") + "}\n";
    project.write("same-module.mg", &same_module);
    let out = project.cli("check", &["same-module.mg", "--json"], 1);
    let json = String::from_utf8(out.stdout).unwrap();
    assert!(json.contains("`consume(move pending)`"), "{json}");
}

const OWNED: &str = r#"
import std/http as http

fn server() -> Result<bool, str> needs { net, fs } {
    let mut listener = http.listen_owned("127.0.0.1:0")?
    let port = http.port_owned(mut listener).unwrap_or(-1)
    assert port > 0
    assert fs_write_atomic("port", str_to_bytes(to_str(port))).is_ok()
    match http.accept_owned(mut listener) {
        Ok(c) { http.close_connection(move c) }
        Err(e) {
            http.close_listener(move listener)
            return Err(e)
        }
    }
    let pending = http.accept_owned(mut listener)
    match pending {
        Ok(c) {
            let mut conn = c
            let path = http.path_owned(mut conn)
            let reply = http.respond_owned(move conn, 200, "text/plain", path)
            http.close_listener(move listener)
            return Ok(reply.is_ok())
        }
        Err(e) {
            http.close_listener(move listener)
            return Err(e)
        }
    }
}
fn main() needs { net, fs, io, clock } {
    assert server() == Ok(true)
    assert fs_write_text("closed", "").is_ok()
    while not fs_exists("finish").unwrap_or(false) { sleep_ms(2) }
    print("ok")
}
"#;

#[test]
fn owned_handles_close_the_actual_listener_and_each_accepted_connection() {
    for engine in HOSTS {
        let p = Project::new(OWNED);
        let mut child = Running::start(&mut p.prepare(engine).unwrap(), b"");
        let addr = local(wait_file(&p, &mut child, "port", IO).parse().unwrap());
        let mut first = connect(addr);
        get(&mut first, "/drop");
        eof(&mut first);
        let mut second = connect(addr);
        send(&mut second, "GET /reply HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        expect(&mut second, 200, "close", b"/reply");
        eof(&mut second);
        wait_file(&p, &mut child, "closed", IO);
        assert!(std::net::TcpStream::connect_timeout(&addr, IO).is_err());
        p.write("finish", "");
        finish(engine, child, IO, "ok\n");
    }
}

#[test]
fn owned_constructors_produce_non_discardable_resources() {
    let listener = r#"
import std/http as http
fn bad() -> Result<bool, str> needs { net } {
    let listener = http.listen_owned("127.0.0.1:0")?
    return Ok(true)
}
"#;
    let conn = r#"
import std/http as http
fn bad(mut listener: http.Listener) -> Result<bool, str> needs { net } {
    let conn = http.accept_owned(mut listener)?
    return Ok(true)
}
"#;
    for (source, name, ty) in [(listener, "listener", "Listener"), (conn, "conn", "Connection")] {
        let report = check(source, 1);
        assert!(report.contains(r#""code":"linear_not_consumed""#), "{report}");
        assert!(report.contains(&format!("linear value `{name}`")), "{report}");
        assert!(report.contains(ty), "{report}");
        assert!(!report.contains("__mgm"), "{report}");
        assert!(report.contains("exported consuming function"), "{report}");
        assert!(!report.contains("consume(move"), "{report}");
    }
}

#[test]
fn owned_handles_enforce_exactly_one_finalizer_on_every_path() {
    for (ty, close) in [("Listener", "close_listener"), ("Connection", "close_connection")] {
        let wrap = |body: &str| format!(
            "import std/http as http\nfn use_it(move h: http.{ty}, ok: bool, v: Result<i64, str>) -> Result<bool, str> needs {{ net }} {{ {body} }}\n"
        );
        let finish = format!("http.{close}(move h)");
        accepts(&wrap(&format!("defer {finish}; let n = v?; return Ok(n > 0)")));
        accepts(&wrap(&format!("if ok {{ {finish}; return Ok(true) }}; {finish}; return Ok(false)")));
        rejects(&wrap(&format!("if ok {{ return Ok(true) }}; {finish}; return Ok(false)")), "linear_not_consumed");
        rejects(&wrap(&format!("let n = v?; {finish}; return Ok(true)")), "linear_not_consumed");
        rejects(&wrap(&format!("{finish}; {finish}; return Ok(true)")), "use_after_move");
        rejects(&wrap(&format!("http.{close}(h); return Ok(true)")), "missing_move");
        rejects(&wrap("consume(move h); return Ok(true)"), "private_linear_consume");
    }
    rejects(r#"
import std/http as http
fn bad(move c: http.Connection) needs { net } {
    let _ = http.respond_owned(move c, 200, "text/plain", "done")
    http.close_connection(move c)
}
"#, "use_after_move");
}

const SENTINEL: &str = r#"
fn main() needs { io, fs } {
    let _ = fs_write_text("ran-main", "unexpected")
    print("MAIN_RAN")
}
test "NEVER_DISCOVER_THIS_TEST" with fs {
    assert fs_write_text("ran-test", "unexpected").is_ok()
    assert false
}
"#;

fn help(p: &Project, command: &str, extra: &[&str], flag: &str) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_magic"));
    cmd.current_dir(&p.0).env("HOME", &p.0).env("XDG_CACHE_HOME", &p.0)
        .env("GIT_CONFIG_NOSYSTEM", "1").env("NO_COLOR", "1")
        .args(command.split_whitespace()).args(extra).arg(flag);
    let out = run(&mut cmd, b"");
    assert!(out.status.success() && out.stderr.is_empty(), "{cmd:?} {out:?}");
    let usage = String::from_utf8(out.stdout).unwrap();
    let prefix = format!("usage: magic {command}");
    let first = usage.lines().next().unwrap_or("").to_ascii_lowercase();
    assert!(first == prefix || first.starts_with(&format!("{prefix} ")), "{cmd:?}: {usage}");
    assert!(!usage.contains("NEVER_DISCOVER") && !usage.contains("MAIN_RAN"), "{usage}");
    for file in ["ran-test", "ran-main", "magic.toml", "magic.lock", ".gitattributes", "README.md", "--help", "-h"] {
        assert!(!p.0.join(file).exists(), "{cmd:?} created {file}");
    }
}

#[test]
fn help_and_short_help_dispatch_before_all_subcommands_and_package_verbs() {
    let p = Project::new(SENTINEL);
    for alias in ["help", "--help", "-h"] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_magic"));
        cmd.current_dir(&p.0).arg(alias);
        let out = run(&mut cmd, b"");
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        let usage = String::from_utf8(out.stdout).unwrap();
        assert!(usage.contains("test") && usage.contains("build") && !usage.contains("NEVER_DISCOVER"));
    }
    for command in [
        "init", "init-git", "merge-driver", "add", "remove", "pkg", "pkg check", "pkg list",
        "pkg hash", "run", "test", "sim", "check", "inspect", "fmt", "build", "isolate", "lsp", "skill",
    ] {
        for flag in ["--help", "-h"] {
            help(&p, command, &[], flag);
        }
    }
    assert_eq!(fs::read_to_string(p.0.join("main.mg")).unwrap(), SENTINEL);
}

#[test]
fn test_help_takes_precedence_over_discovery_parse_list_and_execution() {
    let p = Project::new(SENTINEL);
    for flag in ["--help", "-h"] {
        help(&p, "test", &[], flag);
        help(&p, "test", &["main.mg", "--json"], flag);
    }
    p.write("tests/nested/broken.mg", "test \"NEVER_DISCOVER_BROKEN\" {");
    for flag in ["--help", "-h"] {
        help(&p, "test", &[], flag);
        help(&p, "test", &[".", "--list"], flag);
        help(&p, "test", &["tests/nested/broken.mg"], flag);
        help(&p, "test", &["no-such-file.mg"], flag);
        help(&p, "run", &["main.mg"], flag);
        help(&p, "fmt", &["main.mg"], flag);
        help(&p, "build", &["main.mg", "-o", "forbidden"], flag);
    }
    assert!(!p.0.join("forbidden").exists());
    assert_eq!(fs::read_to_string(p.0.join("main.mg")).unwrap(), SENTINEL);
}

#[cfg(target_os = "linux")]
#[test]
fn test_help_does_not_even_open_the_discovery_tree() {
    use std::ffi::{CString, c_char, c_int};
    use std::fs::File;
    use std::io::{ErrorKind, Read};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;

    unsafe extern "C" {
        fn inotify_init1(flags: c_int) -> c_int;
        fn inotify_add_watch(fd: c_int, path: *const c_char, mask: u32) -> c_int;
    }

    let p = Project::new(SENTINEL);
    p.write("tests/nested/also.mg", SENTINEL);
    const IN_NONBLOCK: c_int = 0x800;
    const IN_CLOEXEC: c_int = 0x80000;
    const IN_OPEN: u32 = 0x20;
    const IN_ACCESS: u32 = 0x01;
    let fd = unsafe { inotify_init1(IN_NONBLOCK | IN_CLOEXEC) };
    assert!(fd >= 0, "inotify unavailable: {}", std::io::Error::last_os_error());
    let mut monitor = unsafe { File::from_raw_fd(fd) };
    for name in ["main.mg", "tests", "tests/nested"] {
        let path = CString::new(p.0.join(name).as_os_str().as_bytes()).unwrap();
        let watch = unsafe { inotify_add_watch(monitor.as_raw_fd(), path.as_ptr(), IN_OPEN | IN_ACCESS) };
        assert!(watch >= 0, "watch failed: {}", std::io::Error::last_os_error());
    }
    for flag in ["--help", "-h"] {
        help(&p, "test", &[], flag);
        help(&p, "test", &["tests"], flag);
        let event = monitor.read(&mut [0; 4096]);
        assert!(matches!(event, Err(ref e) if e.kind() == ErrorKind::WouldBlock),
                "help opened a source or directory: {event:?}");
    }
}

#[test]
fn help_after_run_separator_is_application_input() {
    let p = Project::new(r#"
fn main() needs { io } {
    let argv = args().unwrap_or(["missing"])
    assert argv.len() == 2
    print(argv[0], argv[1])
}
"#);
    let out = p.cli("run", &["main.mg", "--", "--help", "-h"], 0);
    assert_eq!(out.stdout, b"--help -h\n");
}

#[test]
fn structured_logs_escape_and_isolate_fields_and_require_io() {
    let p = Project::new(r#"
import std/log as log
fn main() needs { io } {
    let fields = {"z": "A\nB", "level": "nested", "a": "q\"\\z"}
    let count = log.write("info", "first\nsecond", fields)
    assert fields.len() == 3 and fields.get("level") == Some("nested")
    assert log.write("bad", "drop", {}) == Err("invalid log level")
    print(count.unwrap_or(-1))
}
"#);
    let expected = "{\"level\":\"info\",\"event\":\"first\\nsecond\",\"fields\":{\"a\":\"q\\\"\\\\z\",\"level\":\"nested\",\"z\":\"A\\nB\"}}\n";
    for engine in HOSTS {
        let out = run(&mut p.prepare(engine).unwrap(), b"");
        exact(engine, &out, 0, &format!("{}\n", expected.len()), expected);
    }
    rejects("import std/log as log\nfn bad() { let _ = log.write(\"info\", \"event\", {}) }", "missing_capability");
}

#[test]
fn concurrent_structured_logs_are_indivisible_json_lines() {
    let p = Project::new(r#"
import std/log as log
fn worker(id: i64) needs { io } {
    for n in 0..32 {
        assert log.write("warn", "retry", {"id": to_str(id), "n": to_str(n)}).is_ok()
    }
}
fn main() needs { io, async } {
    scope { for id in 0..8 { spawn worker(id) } }
}
"#);
    let mut expected = Vec::new();
    for id in 0..8 {
        for n in 0..32 {
            expected.push(format!(r#"{{"level":"warn","event":"retry","fields":{{"id":"{id}","n":"{n}"}}}}"#));
        }
    }
    expected.sort();
    for engine in HOSTS {
        let out = run(&mut p.prepare(engine).unwrap(), b"");
        assert!(out.status.success() && out.stdout.is_empty(), "{out:?}");
        let log = String::from_utf8(out.stderr).unwrap();
        assert!(log.ends_with('\n'));
        let mut lines: Vec<_> = log.lines().collect();
        lines.sort();
        assert_eq!(lines, expected, "{engine:?}");
    }
}

#[test]
fn check_handles_every_explicit_file() {
    let p = Project::new("fn first() -> i64 { return 1 }\n");
    p.write("other.mg", "fn second() -> i64 { return 2 }\n");
    p.write("invalid.mg", "fn third() -> i64 { return \"wrong type\" }\n");
    let ok = p.cli("check", &["main.mg", "--no-cache", "other.mg", "--json"], 0);
    assert!(String::from_utf8(ok.stdout).unwrap().contains("\"files\":2"));
    let bad = p.cli("check", &["main.mg", "other.mg", "invalid.mg", "--no-cache", "--json"], 1);
    let diagnostics = String::from_utf8(bad.stdout).unwrap();
    assert!(diagnostics.contains("type_mismatch") && diagnostics.contains("third"), "{diagnostics}");
    p.cli("check", &["main.mg", "--no-cache"], 0);
    p.cli("check", &["invalid.mg", "--help"], 0);
}

#[test]
fn add_defaults_to_latest_registry_version_and_supports_at_shorthand() {
    let p = Project::new("fn main() {}\n");
    p.write("magic.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"main.mg\"\n");
    let reg = p.0.join("reg");
    let home = p.0.join("home");
    let pkg010 = reg.join("packages/demo/0.1.0");
    let pkg020 = reg.join("packages/demo/0.2.0");
    let index_dir = reg.join("index/demo");
    fs::create_dir_all(&pkg010).unwrap();
    fs::create_dir_all(&pkg020).unwrap();
    fs::create_dir_all(&index_dir).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(pkg010.join("magic.toml"), "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nentry = \"src/lib.mg\"\n").unwrap();
    fs::create_dir_all(pkg010.join("src")).unwrap();
    fs::write(pkg010.join("src/lib.mg"), "fn ver() -> i64 { return 1 }\n").unwrap();
    fs::write(pkg020.join("magic.toml"), "[package]\nname = \"demo\"\nversion = \"0.2.0\"\nentry = \"src/lib.mg\"\n").unwrap();
    fs::create_dir_all(pkg020.join("src")).unwrap();
    fs::write(pkg020.join("src/lib.mg"), "fn ver() -> i64 { return 2 }\n").unwrap();
    let hash010 = String::from_utf8(Command::new(env!("CARGO_BIN_EXE_magic")).args(["pkg", "hash", pkg010.to_str().unwrap()]).output().unwrap().stdout).unwrap().trim().to_string();
    let hash020 = String::from_utf8(Command::new(env!("CARGO_BIN_EXE_magic")).args(["pkg", "hash", pkg020.to_str().unwrap()]).output().unwrap().stdout).unwrap().trim().to_string();
    fs::write(index_dir.join("0.1.0.toml"), format!("name = \"demo\"\nversion = \"0.1.0\"\nsha256 = \"{hash010}\"\npath = \"packages/demo/0.1.0\"\n")).unwrap();
    fs::write(index_dir.join("0.2.0.toml"), format!("name = \"demo\"\nversion = \"0.2.0\"\nsha256 = \"{hash020}\"\npath = \"packages/demo/0.2.0\"\n")).unwrap();
    fs::write(reg.join("index/demo.json"), "{\"name\":\"demo\",\"latest\":\"0.2.0\"}\n").unwrap();
    let reg_url = format!("file://{}", reg.display());

    let out = Command::new(env!("CARGO_BIN_EXE_magic"))
        .args(["add", "demo"])
        .current_dir(&p.0)
        .env("MAGIC_REGISTRY_URL", &reg_url)
        .env("MAGIC_HOME", &home)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("version=0.2.0"), "{stdout}");
    let manifest = fs::read_to_string(p.0.join("magic.toml")).unwrap();
    assert!(manifest.contains("version = \"0.2.0\""), "{manifest}");

    let pinned = Command::new(env!("CARGO_BIN_EXE_magic"))
        .args(["add", "demo@0.1.0", "--registry", &reg_url])
        .current_dir(&p.0)
        .env("MAGIC_HOME", &home)
        .output()
        .unwrap();
    assert!(pinned.status.success(), "{pinned:?}");
    let pinned_out = String::from_utf8(pinned.stdout).unwrap();
    assert!(pinned_out.contains("version=0.1.0"), "{pinned_out}");

    fs::remove_file(reg.join("index/demo.json")).unwrap();
    let fallback = Command::new(env!("CARGO_BIN_EXE_magic"))
        .args(["add", "demo", "--registry", &reg_url])
        .current_dir(&p.0)
        .env("MAGIC_HOME", &home)
        .output()
        .unwrap();
    assert!(fallback.status.success(), "{fallback:?}");
    assert!(String::from_utf8(fallback.stdout).unwrap().contains("version=0.2.0"));

    let conflict = Command::new(env!("CARGO_BIN_EXE_magic"))
        .args(["add", "demo@0.1.0", "--version", "0.2.0"])
        .current_dir(&p.0)
        .output()
        .unwrap();
    assert_eq!(conflict.status.code(), Some(2));
}
