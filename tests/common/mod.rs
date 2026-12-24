use std::fs;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    Vm,
    Dev,
    Release,
    Wasm,
}

pub const HOSTS: [Engine; 3] = [Engine::Vm, Engine::Dev, Engine::Release];
pub const ALL: [Engine; 4] = [Engine::Vm, Engine::Dev, Engine::Release, Engine::Wasm];

const NODE: &str = r#"
const fs = require('node:fs')
const mod = new WebAssembly.Module(fs.readFileSync(process.argv[1]))
const argv = Buffer.from(process.argv.slice(2).map(s => s + '\0').join(''))
let input
const bytes = p => Buffer.from(instance.exports.memory.buffer, Number(p & 4294967295n), Number(p >> 32n))
function line(fd, p) {
    fs.writeSync(fd, Buffer.concat([bytes(p), Buffer.from('\n')]))
    return 0
}
const host = {
    1: p => line(1, p),
    2: p => line(2, p),
    3(_, reply) {
        input ??= fs.readFileSync(0)
        const size = input.length
        if (reply) {
            bytes(reply).set(input)
            input = Buffer.alloc(0)
        }
        return size
    },
    4(_, reply) {
        if (reply) bytes(reply).set(argv)
        return argv.length
    },
    5: p => process.exit(bytes(p)[0])
}
const instance = new WebAssembly.Instance(mod, {'magic.v1': host})
if (WebAssembly.Module.imports(mod).length && instance.exports['magic.needs.io']?.value !== 1)
    throw Error('missing io grant marker')
try {
    instance.exports.main()
} catch (e) {
    if (!(e instanceof WebAssembly.RuntimeError)) throw e
    console.error(e.message)
    process.exitCode = 101
}
"#;

fn node_available() -> bool {
    static NODE_AVAILABLE: OnceLock<bool> = OnceLock::new();
    *NODE_AVAILABLE.get_or_init(|| match Command::new("node").arg("--version").output() {
        Ok(out) => { assert!(out.status.success(), "{out:?}"); true }
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => panic!("{e}"),
    })
}

pub struct Project(pub PathBuf);

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Project {
    pub fn new(source: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let project = loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("magic-suite-{}-{id}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => break Self(dir),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{e}"),
            }
        };
        project.write("main.mg", source);
        project
    }

    pub fn write(&self, path: &str, contents: &str) {
        let file = self.0.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, contents).unwrap();
    }

    pub fn magic(&self, subcommand: &str) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_magic"));
        cmd.current_dir(&self.0).env("MAGIC_NO_CACHE", "1").arg(subcommand);
        if !matches!(subcommand, "merge-driver" | "fmt") {
            cmd.arg("--no-cache");
        }
        cmd
    }

    #[track_caller]
    pub fn cli(&self, subcommand: &str, args: &[&str], code: i32) -> Output {
        let mut cmd = self.magic(subcommand);
        cmd.args(args);
        let out = run(&mut cmd, b"");
        assert_eq!(out.status.code(), Some(code), "{cmd:?}\n{out:?}");
        out
    }

    pub fn prepare(&self, engine: Engine) -> Option<Command> {
        static COMPILE: Mutex<()> = Mutex::new(());
        let name = match engine {
            Engine::Vm => return Some({
                let mut cmd = self.magic("run");
                cmd.args(["main.mg", "--"]);
                cmd
            }),
            Engine::Dev => "dev",
            Engine::Release => "release",
            Engine::Wasm => "wasm",
        };
        let file = format!("program-{name}");
        {
            let _guard = COMPILE.lock().unwrap_or_else(|e| e.into_inner());
            self.cli("build", &[&format!("--{name}"), "main.mg", "-o", &file], 0);
        }
        let mut command = if engine == Engine::Wasm {
            if !node_available() {
                eprintln!("Node unavailable, checked Wasm compilation only");
                return None;
            }
            let mut node = Command::new("node");
            node.args(["-e", NODE, &file]);
            node
        } else {
            Command::new(self.0.join(file))
        };
        command.current_dir(&self.0);
        Some(command)
    }
}

pub struct Running {
    child: Child,
    stdout: Option<thread::JoinHandle<Vec<u8>>>,
    stderr: Option<thread::JoinHandle<Vec<u8>>>,
    command: String,
}

fn drain(mut stream: impl Read + Send + 'static) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).unwrap();
        buf
    })
}

impl Running {
    pub fn start(cmd: &mut Command, input: &[u8]) -> Self {
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().unwrap_or_else(|e| panic!("{cmd:?}: {e}"));
        let mut running = Self {
            stdout: Some(drain(child.stdout.take().unwrap())),
            stderr: Some(drain(child.stderr.take().unwrap())),
            child,
            command: format!("{cmd:?}"),
        };
        running.child.stdin.take().unwrap().write_all(input).unwrap();
        running
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn done(&mut self) -> bool {
        self.child.try_wait().unwrap().is_some()
    }

    pub fn finish(mut self) -> Output {
        let deadline = Instant::now() + Duration::from_secs(120);
        while !self.done() {
            assert!(Instant::now() < deadline, "timeout running {}", self.command);
            thread::sleep(Duration::from_millis(5));
        }
        Output {
            status: self.child.wait().unwrap(),
            stdout: self.stdout.take().unwrap().join().unwrap(),
            stderr: self.stderr.take().unwrap().join().unwrap(),
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn run(cmd: &mut Command, input: &[u8]) -> Output {
    Running::start(cmd, input).finish()
}

#[track_caller]
pub fn exact(engine: Engine, out: &Output, code: i32, stdout: &str, stderr: &str) {
    assert_eq!(out.status.code(), Some(code), "{engine:?} {out:?}");
    assert_eq!(std::str::from_utf8(&out.stdout).unwrap(), stdout, "{engine:?} {out:?}");
    assert_eq!(std::str::from_utf8(&out.stderr).unwrap(), stderr, "{engine:?} {out:?}");
}

#[track_caller]
pub fn parity(engines: &[Engine], source: &str, stdout: &str) {
    for &engine in engines {
        let project = Project::new(source);
        if let Some(mut cmd) = project.prepare(engine) {
            exact(engine, &run(&mut cmd, b""), 0, stdout, "");
        }
    }
}

#[track_caller]
pub fn check(source: &str, expected_code: i32) -> String {
    let p = Project::new(source);
    let out = p.cli("check", &["main.mg", "--json"], expected_code);
    let report = String::from_utf8(out.stdout).unwrap();
    assert!(report.contains(&format!("\"ok\":{}", expected_code == 0)), "{source}\n{report}");
    report
}

#[track_caller]
pub fn accepts(source: &str) {
    check(source, 0);
}

#[track_caller]
pub fn rejects(source: &str, code: &str) {
    let report = check(source, 1);
    assert!(report.contains(&format!("\"code\":\"{code}\"")), "{source}\n{report}");
}

#[track_caller]
pub fn proof(source: &str, name: &str, passes: bool) -> String {
    let report = check(source, if passes { 0 } else { 1 });
    let key = format!("\"fn\":\"{name}\",\"passed\":{passes},\"cached\":false");
    assert!(report.contains(&key), "{source}\n{report}");
    assert!(!report.contains("z3 not found") && !report.contains("failed to spawn"), "{report}");
    report
}
