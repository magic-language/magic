mod ast;
mod check;
mod fmt;
mod lexer;
mod lsp;
mod merge;
mod mir;
mod mir_opt;
mod mir_regions;
mod modules;
mod mono;
mod parser;
mod pkg;
mod prove;
mod release_c;
mod sched;
mod sim;
mod skill;
mod vm;
mod wasm;

use std::collections::HashSet;
use std::env;
use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::Arc;
use std::time::Instant;

fn escape_json(s: &str) -> String {
    use std::fmt::Write;

    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0'..='\u{1f}' => {
                let _ = write!(out, "\\u{:04x}", ch as u32);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn parse_file(path: &str) -> Result<ast::Program, String> {
    modules::parse_file(path)
}

fn discover_mg_files_inner(cur: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(cur).map_err(|e| format!("cannot read directory {}: {e}", cur.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("directory entry error in {}: {e}", cur.display()))?;
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == ".git" || name_str == "target" || name_str == ".magic" {
            continue;
        }
        let meta = fs::symlink_metadata(&path)
            .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
        if meta.is_dir() {
            discover_mg_files_inner(&path, out)?;
        } else if meta.is_file() && path.extension().is_some_and(|ext| ext == "mg") {
            out.push(path);
        }
    }
    Ok(())
}

fn discover_mg_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    discover_mg_files_inner(dir, &mut files)?;
    files.sort_by(|a, b| a.to_string_lossy().cmp(&b.to_string_lossy()));
    Ok(files)
}

fn display_rel_path(path: &Path) -> String {
    if let Ok(cwd) = env::current_dir() {
        if let Ok(rel) = path.strip_prefix(&cwd) {
            return rel.to_string_lossy().to_string();
        }
    }
    path.to_string_lossy().to_string()
}

fn resolve_project_entry() -> Result<(PathBuf, PathBuf), String> {
    let cwd = env::current_dir().map_err(|e| format!("cannot get current directory: {e}"))?;
    if let Some((root, manifest)) = pkg::load_project_manifest_from(&cwd)? {
        if !manifest.entry.is_empty() {
            let candidate = root.join(&manifest.entry);
            if candidate.is_file() {
                return Ok((root, candidate));
            }
        }
        let src_main = root.join("src").join("main.mg");
        if src_main.is_file() {
            return Ok((root, src_main));
        }
        let top_main = root.join("main.mg");
        if top_main.is_file() {
            return Ok((root, top_main));
        }
        return Err(format!(
            "cannot find project entry file in {} (checked `{}`, `src/main.mg`, `main.mg`)",
            root.display(),
            manifest.entry
        ));
    }
    let src_main = cwd.join("src").join("main.mg");
    if src_main.is_file() {
        return Ok((cwd, src_main));
    }
    let top_main = cwd.join("main.mg");
    if top_main.is_file() {
        return Ok((cwd, top_main));
    }
    Err("no magic.toml, src/main.mg, or main.mg found in current directory".to_string())
}

fn collect_link_config(entry_path: &Path, flags: &[String]) -> Result<release_c::LinkConfig, String> {
    let mut cfg = release_c::LinkConfig::default();
    let search_dir = entry_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    if let Some((manifest_dir, manifest)) = pkg::load_project_manifest_from(&search_dir)? {
        for lib in manifest.link_libs {
            if !cfg.libs.contains(&lib) {
                cfg.libs.push(lib);
            }
        }
        for dir in manifest.link_dirs {
            let p = Path::new(&dir);
            let resolved = if p.is_absolute() {
                dir
            } else {
                manifest_dir.join(p).to_string_lossy().to_string()
            };
            if !cfg.lib_dirs.contains(&resolved) {
                cfg.lib_dirs.push(resolved);
            }
        }
    }
    let mut i = 0;
    while i < flags.len() {
        if flags[i] == "--link" && i + 1 < flags.len() {
            let lib = flags[i + 1].clone();
            if !cfg.libs.contains(&lib) {
                cfg.libs.push(lib);
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    Ok(cfg)
}

fn collect_loop_invariants<'a>(stmts: &'a [ast::Stmt], out: &mut Vec<&'a ast::Expr>) {
    for s in stmts {
        match &s.kind {
            ast::StmtKind::While(_, invs, body) | ast::StmtKind::ForRange(_, _, _, _, invs, body) => {
                for inv in invs {
                    out.push(inv);
                }
                collect_loop_invariants(body, out);
            }
            ast::StmtKind::If(_, t, e) => {
                collect_loop_invariants(t, out);
                collect_loop_invariants(e, out);
            }
            ast::StmtKind::Arena(b)
            | ast::StmtKind::Scope(b)
            | ast::StmtKind::Defer(b)
            | ast::StmtKind::For(_, _, _, b)
            | ast::StmtKind::WhileLet { body: b, .. }
            | ast::StmtKind::Lock { body: b, .. } => {
                collect_loop_invariants(b, out);
            }
            ast::StmtKind::Match(_, arms) => {
                for arm in arms {
                    collect_loop_invariants(&arm.body, out);
                }
            }
            _ => {}
        }
    }
}

fn uses_arena(stmts: &[ast::Stmt]) -> bool {
    for s in stmts {
        match &s.kind {
            ast::StmtKind::Arena(_) => return true,
            ast::StmtKind::If(_, t, e) => {
                if uses_arena(t) || uses_arena(e) {
                    return true;
                }
            }
            ast::StmtKind::While(_, _, b)
            | ast::StmtKind::WhileLet { body: b, .. }
            | ast::StmtKind::For(_, _, _, b)
            | ast::StmtKind::ForRange(_, _, _, _, _, b)
            | ast::StmtKind::Scope(b)
            | ast::StmtKind::Lock { body: b, .. } => {
                if uses_arena(b) {
                    return true;
                }
            }
            ast::StmtKind::Match(_, arms) => {
                if arms.iter().any(|a| uses_arena(&a.body)) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

struct Palette {
    enabled: bool,
}

impl Palette {
    fn new(enabled: bool) -> Self {
        Self { enabled }
    }

    fn paint(&self, code: &str, text: &str) -> String {
        if self.enabled {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }

    fn header(&self, text: &str) -> String {
        self.paint("1;97", text)
    }

    fn module(&self, text: &str) -> String {
        self.paint("1;94", text)
    }

    fn name(&self, text: &str) -> String {
        self.paint("1;97", text)
    }

    fn ty(&self, text: &str) -> String {
        self.paint("38;5;111", text)
    }

    fn safety(&self, text: &str) -> String {
        self.paint("1;33", text)
    }

    fn cap(&self, text: &str) -> String {
        self.paint("1;35", text)
    }

    fn pure(&self, text: &str) -> String {
        self.paint("2;37", text)
    }

    fn req(&self, text: &str) -> String {
        self.paint("1;36", text)
    }

    fn ens(&self, text: &str) -> String {
        self.paint("1;32", text)
    }

    fn inv(&self, text: &str) -> String {
        self.paint("36", text)
    }

    fn proved(&self, text: &str) -> String {
        self.paint("1;32", text)
    }

    fn dim(&self, text: &str) -> String {
        self.paint("2", text)
    }
}

const HELP: &str = "Magic  ·  Write a .mg file, then use magic run file.mg

  init [dir] [--force]           Scaffold a starter Magic project (magic.toml + main.mg + README.md)
  init-git                       Configure .gitattributes and git merge.magic.driver
  merge-driver <base> <ours> <theirs>  AST-aware 3-way Git merge driver for .mg files
  add <name> --path|--git|--version  Add a dependency to magic.toml and lock its SHA-256
  remove <name>                  Remove a dependency from magic.toml and magic.lock
  pkg check|list|hash            Verify locked dependency hashes or list manifest dependencies
  run file.mg [--link L] [-- args...]  Run main on the VM
  test [path] [-k S] [--list] [--seed N] [--timeout-ms N] [--json]  Run tests & fuzzes
  sim file.mg [--seed N]         Run state-machine simulation (--runs R --steps S --actors A --json)
  check [file.mg ...] [--json]       Check types, capabilities and contracts (defaults to project)
  inspect file.mg                Show signatures, capabilities and proof results
  fmt file.mg [--check]          Format in place or check without writing
  build [file.mg] [-o path] [--link L]  Build with --dev (default), --release [--lib] or --wasm
  isolate file.mg                Run on the VM with --fuel N --mem-kb K --allow io
  lsp                            Run the Magic language server over stdio
  skill [--full]                 Show examples or the full language guide
  --version                      Show the compiler version

Native builds need Clang. Uncached proofs need Z3. Use --no-cache to rerun proofs.";

fn command_help(args: &[String]) -> Option<String> {
    let (command, options) = args.split_first()?;
    if !options.iter().any(|arg| matches!(arg.as_str(), "--help" | "-h")) {
        return None;
    }
    let usage = match command.as_str() {
        "init" => "init [dir] [--force]",
        "init-git" => "init-git",
        "merge-driver" => "merge-driver <base> <ours> <theirs>",
        "add" => "add <name>[@<version>] [--version <version>] [--registry <url>] | --path <dir> | --git <url> [--rev <rev>]",
        "remove" => "remove <name>",
        "pkg" => match options.iter().find(|arg| matches!(arg.as_str(), "check" | "list" | "hash")).map(String::as_str) {
            Some("check") => "pkg check",
            Some("list") => "pkg list",
            Some("hash") => "pkg hash <dir>",
            _ => "pkg [check | list | hash <dir>]",
        },
        "run" => "run [file.mg] [--link <lib>] [--disasm] [--bench <n>] [--no-cache] [-- <args>...]",
        "test" => "test [path] [-k <pattern>] [--list] [--seed <n>] [--fuzz-runs <n>] [--timeout-ms <ms>] [--json] [--no-cache]",
        "sim" => "sim [file.mg] [--seed <n>] [--runs <n>] [--steps <n>] [--actors <n>] [--json] [--no-cache]",
        "check" => "check [file.mg ...] [--json] [--no-cache]",
        "inspect" => "inspect [file.mg] [--color | --no-color] [--no-cache]",
        "fmt" => "fmt <file.mg> [--check]",
        "build" => "build [file.mg] [-o <path>] [--dev | --release | --wasm] [--lib] [--link <lib>] [--fuel <n>] [--mem-pages <n>] [--no-cache]",
        "isolate" => "isolate [file.mg] [--fuel <n>] [--mem-kb <n>] [--allow <caps>] [--json] [--no-cache]",
        "lsp" => "lsp",
        "skill" => "skill [--full]",
        _ => return None,
    };
    Some(format!("Usage: magic {usage}"))
}

const INIT_MAIN_MG: &str = "fn reserve(remaining: i64, requested: i64) -> i64 {
    requires remaining >= 0 and requested >= 0 and requested <= remaining
    ensures result >= 0 and result + requested == remaining
    return remaining - requested
}

fn score_steps(n: i64) -> i64 {
    let mut total = 0
    for i in 0..n {
        let bonus = if i % 2 == 0 { 2 } else { 1 }
        total += bonus
    }
    return total
}

fn main() needs { io } {
    let left = reserve(10, 3)
    let pts = left |> score_steps()
    print(f\"left={left} points={pts}\")
}

test \"reserve and score\" {
    assert reserve(10, 3) == 7
    assert 4 |> score_steps() == 6
}

fuzz \"reserve preserves total\"(rem: i64 in 0..1000, req: i64 in 0..1000) {
    if req <= rem {
        assert reserve(rem, req) + req == rem
    }
}
";

const INIT_README_MD: &str = "# Magic Starter Project

Run the starter workflow:

```sh
magic check main.mg
magic fmt --check main.mg
magic test main.mg
magic run main.mg
magic build --release main.mg -o app
magic build --wasm main.mg -o app.wasm
```

Use `magic lsp` in your editor for live diagnostics, hover, go-to-definition, and formatting.
";

fn run_init(rest: &[String]) {
    let mut dir: Option<String> = None;
    let mut force = false;
    for arg in rest {
        if arg == "--force" || arg == "-f" {
            force = true;
        } else if arg.starts_with('-') {
            eprintln!("usage: magic init [dir] [--force]");
            process::exit(2);
        } else if dir.is_none() {
            dir = Some(arg.clone());
        } else {
            eprintln!("usage: magic init [dir] [--force]");
            process::exit(2);
        }
    }
    let target_dir = dir.as_deref().unwrap_or(".");
    let dir_path = Path::new(target_dir);
    if target_dir != "." {
        if let Err(e) = fs::create_dir_all(dir_path) {
            eprintln!("magic init error: cannot create {}: {e}", dir_path.display());
            process::exit(1);
        }
    }
    let main_path = dir_path.join("main.mg");
    if main_path.exists() && !force {
        eprintln!(
            "magic init: {} already exists (pass --force to overwrite)",
            main_path.display()
        );
        process::exit(1);
    }
    if let Err(e) = fs::write(&main_path, INIT_MAIN_MG) {
        eprintln!("magic init error: cannot write {}: {e}", main_path.display());
        process::exit(1);
    }
    let readme_path = dir_path.join("README.md");
    let mut wrote_readme = false;
    if !readme_path.exists() || force {
        if let Err(e) = fs::write(&readme_path, INIT_README_MD) {
            eprintln!("magic init error: cannot write {}: {e}", readme_path.display());
            process::exit(1);
        }
        wrote_readme = true;
    }
    let manifest_path = dir_path.join("magic.toml");
    let mut wrote_manifest = false;
    if !manifest_path.exists() || force {
        let proj_name = pkg::infer_project_name(dir_path);
        let manifest_src = pkg::default_manifest_toml(&proj_name);
        if let Err(e) = fs::write(&manifest_path, manifest_src) {
            eprintln!("magic init error: cannot write {}: {e}", manifest_path.display());
            process::exit(1);
        }
        wrote_manifest = true;
    }
    println!("magic init ok: created {}", main_path.display());
    if wrote_manifest {
        println!("               created {}", manifest_path.display());
    }
    if wrote_readme {
        println!("               created {}", readme_path.display());
    }
    if target_dir == "." {
        println!("next: magic check main.mg && magic test main.mg && magic run main.mg");
    } else {
        println!("next: cd {target_dir} && magic check main.mg && magic test main.mg && magic run main.mg");
    }
}

fn split_path_and_flags(rest: &[String]) -> (Option<String>, Vec<String>) {
    let mut path: Option<String> = None;
    let mut flags: Vec<String> = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        let arg = &rest[i];
        if (arg == "-o"
            || arg == "-k"
            || arg == "--link"
            || arg == "--bench"
            || arg == "--fuel"
            || arg == "--mem-kb"
            || arg == "--mem-pages"
            || arg == "--allow"
            || arg == "--seed"
            || arg == "--fuzz-runs"
            || arg == "--timeout-ms"
            || arg == "--runs"
            || arg == "--steps"
            || arg == "--actors")
            && i + 1 < rest.len()
        {
            flags.push(arg.clone());
            flags.push(rest[i + 1].clone());
            i += 2;
            continue;
        }
        if arg.starts_with('-') {
            flags.push(arg.clone());
        } else if path.is_none() {
            path = Some(arg.clone());
        } else {
            flags.push(arg.clone());
        }
        i += 1;
    }
    (path, flags)
}

fn parse_test_timeout_ms(flags: &[String]) -> Result<u64, String> {
    let mut i = 0;
    while i < flags.len() {
        if flags[i] == "--timeout-ms" {
            let Some(val) = flags.get(i + 1) else {
                return Err("magic test: missing value for --timeout-ms".into());
            };
            return val
                .parse::<u64>()
                .map_err(|_| format!("magic test: invalid --timeout-ms value `{val}`"));
        }
        if let Some(val) = flags[i].strip_prefix("--timeout-ms=") {
            return val
                .parse::<u64>()
                .map_err(|_| format!("magic test: invalid --timeout-ms value `{val}`"));
        }
        i += 1;
    }
    Ok(10000)
}

struct TestJsonEntry {
    file: String,
    name: String,
    status: &'static str,
    duration_ms: f64,
    error: String,
}

fn format_test_json(
    passed: usize,
    failed: usize,
    timed_out: usize,
    duration_ms: f64,
    entries: &[TestJsonEntry],
) -> String {
    let items: Vec<String> = entries
        .iter()
        .map(|e| {
            format!(
                "{{\"file\":\"{}\",\"name\":\"{}\",\"status\":\"{}\",\"duration_ms\":{:.2},\"error\":\"{}\"}}",
                escape_json(&e.file),
                escape_json(&e.name),
                e.status,
                e.duration_ms,
                escape_json(&e.error)
            )
        })
        .collect();
    format!(
        "{{\"passed\":{passed},\"failed\":{failed},\"timed_out\":{timed_out},\"duration_ms\":{duration_ms:.2},\"tests\":[{}]}}",
        items.join(",")
    )
}

fn main() {
    let mut raw = env::args_os().collect::<Vec<_>>();
    let mut program_args = Vec::new();
    if raw.get(1).is_some_and(|arg| arg == "run") {
        if let Some(i) = raw.iter().position(|arg| arg == "--") {
            program_args = raw.split_off(i + 1);
            raw.pop();
        }
    }
    let args: Vec<String> = raw.into_iter().map(|s| s.into_string().unwrap_or_else(|_| {
        eprintln!("magic: expected UTF-8 command options");
        process::exit(2);
    })).collect();
    if args.len() == 2 {
        match args[1].as_str() {
            "help" | "--help" | "-h" => return println!("{HELP}"),
            "--version" | "-V" => return println!("magic {}", env!("CARGO_PKG_VERSION")),
            _ => {}
        }
    }
    if let Some(help) = command_help(args.get(1..).unwrap_or_default()) {
        return println!("{help}");
    }
    if args.len() >= 2 && args[1] == "init" {
        run_init(&args[2..]);
        return;
    }
    if args.len() >= 2 && args[1] == "init-git" {
        merge::run_init_git(&args[2..]);
        return;
    }
    if args.len() >= 2 && args[1] == "merge-driver" {
        merge::run_merge_driver(&args[2..]);
        return;
    }
    if args.len() >= 2 && args[1] == "add" {
        pkg::run_add(&args[2..]);
        return;
    }
    if args.len() >= 2 && args[1] == "remove" {
        pkg::run_remove(&args[2..]);
        return;
    }
    if args.len() >= 2 && args[1] == "pkg" {
        pkg::run_pkg(&args[2..]);
        return;
    }
    if args.len() >= 2 && args[1] == "lsp" {
        if args.len() > 2 {
            eprintln!("usage: magic lsp");
            process::exit(2);
        }
        process::exit(lsp::run_stdio());
    }
    if args.len() >= 2 && args[1] == "skill" {
        match args.get(2..) {
            Some([]) | None => {
                print!("{}", skill::MAGIC_SKILL);
                return;
            }
            Some([flag]) if flag == "--full" => {
                print!("{}", skill::MAGIC_SKILL_FULL);
                return;
            }
            _ => {
                eprintln!("usage: magic skill [--full]");
                process::exit(2);
            }
        }
    }
    if args.len() < 2 {
        eprintln!("{HELP}");
        process::exit(2);
    }
    let cmd = args[1].as_str();
    let (mut path_opt, flags_vec, check_files) = if cmd == "check" {
        let (paths, flags): (Vec<_>, Vec<_>) = args[2..].iter().cloned()
            .partition(|arg| !arg.starts_with('-'));
        (paths.first().cloned(), flags, paths)
    } else {
        let (path, flags) = split_path_and_flags(&args[2..]);
        (path, flags, Vec::new())
    };
    let flags = flags_vec.as_slice();
    let json_mode = flags.iter().any(|f| f == "--json");
    let use_cache = !flags.iter().any(|f| f == "--no-cache");
    let force_color = flags.iter().any(|f| f == "--color");
    let no_color = flags.iter().any(|f| f == "--no-color");
    let color_enabled = if no_color {
        false
    } else if force_color {
        true
    } else {
        std::io::stdout().is_terminal() && env::var_os("NO_COLOR").is_none()
    };

    if cmd == "check" && check_files.len() != 1 {
        let t_start = Instant::now();
        let unique_files = if check_files.is_empty() {
            let (root, entry) = match resolve_project_entry() {
                Ok(v) => v,
                Err(e) => {
                    if json_mode {
                        println!("{{\"ok\":false,\"stage\":\"project\",\"error\":\"{}\"}}", escape_json(&e));
                    } else {
                        eprintln!("magic check error: {e}");
                    }
                    process::exit(1);
                }
            };
            let mut check_files = vec![entry];
            let tests_dir = root.join("tests");
            if tests_dir.is_dir() {
                match discover_mg_files(&tests_dir) {
                    Ok(found) => check_files.extend(found),
                    Err(e) => {
                        eprintln!("magic check error: {e}");
                        process::exit(1);
                    }
                }
            }
            let mut seen_canon = HashSet::new();
            let mut unique_files = Vec::new();
            for f in check_files {
                let key = fs::canonicalize(&f).unwrap_or_else(|_| f.clone());
                if seen_canon.insert(key) {
                    unique_files.push(f);
                }
            }
            unique_files
        } else {
            check_files.into_iter().map(PathBuf::from).collect()
        };
        let mut total_ob = 0usize;
        let mut total_fns = 0usize;
        let mut all_proofs: Vec<prove::ProofResult> = Vec::new();
        let mut all_warnings: Vec<check::Diagnostic> = Vec::new();
        let mut any_failed = false;
        for fpath in &unique_files {
            let fstr = fpath.to_string_lossy().to_string();
            let mut prog = match parse_file(&fstr) {
                Ok(p) => p,
                Err(e) => {
                    if json_mode {
                        println!("{{\"ok\":false,\"stage\":\"parse\",\"file\":\"{}\",\"error\":\"{}\"}}", escape_json(&fstr), escape_json(&e));
                    } else {
                        eprintln!("parse error in {}: {e}", display_rel_path(fpath));
                    }
                    process::exit(1);
                }
            };
            let expr_count = ast::assign_expr_ids(&mut prog);
            let (diags, type_info, concrete_prog) = check::check_program(&prog, expr_count);
            exit_on_diagnostics(&diags, json_mode);
            let mir_prog = mir::lower_program(&concrete_prog, &type_info);
            exit_on_diagnostics(&mir_regions::check(&mir_prog), json_mode);
            all_warnings.extend(type_info.warnings.iter().cloned());
            let proofs = prove::prove_program(&concrete_prog, &type_info, use_cache);
            if proofs.iter().any(|p| !p.passed) {
                any_failed = true;
            }
            total_ob += proofs.iter().map(|p| p.obligations).sum::<usize>();
            total_fns += proofs.len();
            all_proofs.extend(proofs);
        }
        let total_ms = t_start.elapsed().as_secs_f64() * 1000.0;
        if json_mode {
            let items: Vec<String> = all_proofs
                .iter()
                .map(|p| {
                    let ce: Vec<String> = p
                        .counterexample
                        .iter()
                        .map(|(k, v)| format!("\"{}\":\"{}\"", escape_json(k), escape_json(v)))
                        .collect();
                    format!(
                        "{{\"fn\":\"{}\",\"passed\":{},\"cached\":{},\"obligations\":{},\"ms\":{:.1},\"reason\":{},\"counterexample\":{{{}}}}}",
                        escape_json(&p.func),
                        p.passed,
                        p.cached,
                        p.obligations,
                        p.elapsed_ms,
                        p.failure_reason.as_ref().map_or("null".into(), |r| format!("\"{}\"", escape_json(r))),
                        ce.join(",")
                    )
                })
                .collect();
            let warn_items = format_warnings_json(&all_warnings);
            println!("{{\"ok\":{},\"files\":{},\"total_ms\":{:.1},\"proofs\":[{}],\"warnings\":[{}]}}", !any_failed, unique_files.len(), total_ms, items.join(","), warn_items);
        } else {
            print_warnings_text(&all_warnings);
            if any_failed {
                for p in all_proofs.iter().filter(|p| !p.passed) {
                    eprintln!("PROOF FAILED in `{}`: {}", p.func, p.failure_reason.as_deref().unwrap_or("unknown"));
                    if !p.counterexample.is_empty() {
                        let ce: Vec<String> = p.counterexample.iter().map(|(k, v)| format!("{k}={v}")).collect();
                        eprintln!("  counterexample: {}", ce.join(", "));
                    }
                }
            } else {
                println!(
                    "magic check ok: {} files checked ({} Z3 proof obligations across {} functions) ({:.1} ms)",
                    unique_files.len(),
                    total_ob,
                    total_fns,
                    total_ms
                );
            }
        }
        process::exit(if any_failed { 1 } else { 0 });
    }

    if cmd == "test" {
        let list_only = flags.iter().any(|f| f == "--list");
        let name_filter: Option<String> = flags
            .windows(2)
            .find(|w| w[0] == "-k")
            .map(|w| w[1].clone());
        let is_multi = match &path_opt {
            None => true,
            Some(p) => Path::new(p).is_dir(),
        };
        if list_only || is_multi {
            let files: Vec<PathBuf> = match &path_opt {
                Some(p) if Path::new(p).is_file() => vec![PathBuf::from(p)],
                Some(p) if Path::new(p).is_dir() => match discover_mg_files(Path::new(p)) {
                    Ok(v) => v,
                    Err(e) => {
                        eprintln!("magic test error: {e}");
                        process::exit(1);
                    }
                },
                Some(p) => vec![PathBuf::from(p)],
                None => {
                    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                    let search_root = pkg::find_manifest_upward(&cwd)
                        .and_then(|p| p.parent().map(Path::to_path_buf))
                        .unwrap_or(cwd);
                    match discover_mg_files(&search_root) {
                        Ok(v) => v,
                        Err(e) => {
                            eprintln!("magic test error: {e}");
                            process::exit(1);
                        }
                    }
                }
            };
            if list_only {
                for fpath in &files {
                    let fstr = fpath.to_string_lossy().to_string();
                    let prog = match parse_file(&fstr) {
                        Ok(p) => p,
                        Err(e) => {
                            eprintln!("parse error: {e}");
                            process::exit(1);
                        }
                    };
                    let disp = display_rel_path(fpath);
                    for t in &prog.tests {
                        if name_filter.as_deref().is_none_or(|sub| t.name.contains(sub)) {
                            println!("{disp} :: {}", t.name);
                        }
                    }
                    for fz in &prog.fuzzes {
                        if name_filter.as_deref().is_none_or(|sub| fz.name.contains(sub)) {
                            println!("{disp} :: {}", fz.name);
                        }
                    }
                }
                process::exit(0);
            }
            let seed: u64 = match flags.windows(2).find(|w| w[0] == "--seed") {
                Some(w) => match w[1].parse::<u64>() {
                    Ok(n) => n,
                    Err(_) => {
                        eprintln!("magic test: invalid --seed value `{}`", w[1]);
                        process::exit(2);
                    }
                },
                None => 1,
            };
            let fuzz_runs: usize = match flags.windows(2).find(|w| w[0] == "--fuzz-runs") {
                Some(w) => match w[1].parse::<usize>() {
                    Ok(n) => n,
                    Err(_) => {
                        eprintln!("magic test: invalid --fuzz-runs value `{}`", w[1]);
                        process::exit(2);
                    }
                },
                None => 200,
            };
            let timeout_ms: u64 = match parse_test_timeout_ms(&flags) {
                Ok(n) => n,
                Err(msg) => {
                    eprintln!("{msg}");
                    process::exit(2);
                }
            };
            let t_suite = Instant::now();
            let mut total_passed = 0usize;
            let mut total_failed = 0usize;
            let mut total_timed_out = 0usize;
            let mut files_run = 0usize;
            let mut json_entries: Vec<TestJsonEntry> = Vec::new();
            for fpath in &files {
                let fstr = fpath.to_string_lossy().to_string();
                let mut prog = match parse_file(&fstr) {
                    Ok(p) => p,
                    Err(e) => {
                        if json_mode {
                            println!(
                                "{{\"ok\":false,\"stage\":\"parse\",\"file\":\"{}\",\"error\":\"{}\"}}",
                                escape_json(&fstr),
                                escape_json(&e)
                            );
                        } else {
                            eprintln!("parse error in {}: {e}", display_rel_path(fpath));
                        }
                        process::exit(1);
                    }
                };
                let has_matching = prog
                    .tests
                    .iter()
                    .any(|t| name_filter.as_deref().is_none_or(|sub| t.name.contains(sub)))
                    || prog
                        .fuzzes
                        .iter()
                        .any(|fz| name_filter.as_deref().is_none_or(|sub| fz.name.contains(sub)));
                if !has_matching {
                    continue;
                }
                files_run += 1;
                let expr_count = ast::assign_expr_ids(&mut prog);
                let (diags, type_info, concrete_prog) = check::check_program(&prog, expr_count);
                exit_on_diagnostics(&diags, json_mode);
                let mir_prog = mir::lower_program(&concrete_prog, &type_info);
                exit_on_diagnostics(&mir_regions::check(&mir_prog), json_mode);
                let proofs = prove::prove_program(&concrete_prog, &type_info, use_cache);
                if proofs.iter().any(|p| !p.passed) {
                    if json_mode {
                        let items: Vec<String> = proofs
                            .iter()
                            .filter(|p| !p.passed)
                            .map(|p| {
                                format!(
                                    "{{\"fn\":\"{}\",\"reason\":\"{}\"}}",
                                    escape_json(&p.func),
                                    escape_json(p.failure_reason.as_deref().unwrap_or("unknown"))
                                )
                            })
                            .collect();
                        println!("{{\"ok\":false,\"stage\":\"prove\",\"failures\":[{}]}}", items.join(","));
                    } else {
                        for p in proofs.iter().filter(|p| !p.passed) {
                            eprintln!("magic: refusing to continue — proof failed in `{}`: {}", p.func, p.failure_reason.as_deref().unwrap_or("unknown"));
                        }
                    }
                    process::exit(1);
                }
                let total_ob: usize = proofs.iter().map(|p| p.obligations).sum();
                let bm = Arc::new(vm::compile_vm(&mir_prog));
                let disp = display_rel_path(fpath);
                if !json_mode {
                    println!(
                        "magic test {disp} ({} Z3 proof obligations across {} functions verified)",
                        total_ob,
                        proofs.len()
                    );
                }
                for t in &bm.tests {
                    if !name_filter.as_deref().is_none_or(|sub| t.name.contains(sub)) {
                        continue;
                    }
                    let t0 = Instant::now();
                    let outcome = vm::exec_test(&bm, t, timeout_ms);
                    let dur_ms = t0.elapsed().as_secs_f64() * 1000.0;
                    match outcome {
                        vm::TestOutcome::Pass => {
                            total_passed += 1;
                            if json_mode {
                                json_entries.push(TestJsonEntry {
                                    file: disp.clone(),
                                    name: t.name.clone(),
                                    status: "pass",
                                    duration_ms: dur_ms,
                                    error: String::new(),
                                });
                            } else {
                                println!("  PASS  {} ({dur_ms:.2} ms)", t.name);
                            }
                        }
                        vm::TestOutcome::Fail(err) => {
                            total_failed += 1;
                            if json_mode {
                                json_entries.push(TestJsonEntry {
                                    file: disp.clone(),
                                    name: t.name.clone(),
                                    status: "fail",
                                    duration_ms: dur_ms,
                                    error: err,
                                });
                            } else {
                                eprintln!("  FAIL  {} ({dur_ms:.2} ms): {err}", t.name);
                            }
                        }
                        vm::TestOutcome::Timeout(ms) => {
                            total_timed_out += 1;
                            let err = format!("timed out after {ms} ms");
                            if json_mode {
                                json_entries.push(TestJsonEntry {
                                    file: disp.clone(),
                                    name: t.name.clone(),
                                    status: "timeout",
                                    duration_ms: dur_ms,
                                    error: err,
                                });
                            } else {
                                eprintln!("  TIMEOUT  {} ({dur_ms:.2} ms): {err}", t.name);
                            }
                        }
                    }
                }
                for fz in &bm.fuzzes {
                    if !name_filter.as_deref().is_none_or(|sub| fz.name.contains(sub)) {
                        continue;
                    }
                    let t0 = Instant::now();
                    let outcome = vm::exec_fuzz(&bm, fz, seed, fuzz_runs, timeout_ms);
                    let dur_ms = t0.elapsed().as_secs_f64() * 1000.0;
                    match outcome {
                        vm::FuzzOutcome::Pass(ran) => {
                            total_passed += 1;
                            if json_mode {
                                json_entries.push(TestJsonEntry {
                                    file: disp.clone(),
                                    name: fz.name.clone(),
                                    status: "pass",
                                    duration_ms: dur_ms,
                                    error: String::new(),
                                });
                            } else {
                                println!(
                                    "  FUZZ  {} ({ran} runs, seed={seed}, {dur_ms:.2} ms)",
                                    fz.name
                                );
                            }
                        }
                        vm::FuzzOutcome::Fail(fail) => {
                            total_failed += 1;
                            if json_mode {
                                json_entries.push(TestJsonEntry {
                                    file: disp.clone(),
                                    name: fz.name.clone(),
                                    status: "fail",
                                    duration_ms: dur_ms,
                                    error: fail.error,
                                });
                            } else {
                                eprintln!(
                                    "  FAIL  fuzz \"{}\" (run #{}, seed={}, {dur_ms:.2} ms): {}",
                                    fz.name,
                                    fail.run_index,
                                    fail.seed,
                                    fail.error
                                );
                                if !fail.shrunk_args.is_empty() {
                                    let args_s: Vec<String> = fail
                                        .shrunk_args
                                        .iter()
                                        .map(|(k, v)| format!("{k} = {v}"))
                                        .collect();
                                    eprintln!("        shrunk inputs: {}", args_s.join(", "));
                                }
                                eprintln!(
                                    "        replay: magic test {disp} --seed {} --fuzz-runs {fuzz_runs}",
                                    fail.seed
                                );
                            }
                        }
                        vm::FuzzOutcome::Timeout(ms) => {
                            total_timed_out += 1;
                            let err = format!("timed out after {ms} ms");
                            if json_mode {
                                json_entries.push(TestJsonEntry {
                                    file: disp.clone(),
                                    name: fz.name.clone(),
                                    status: "timeout",
                                    duration_ms: dur_ms,
                                    error: err,
                                });
                            } else {
                                eprintln!(
                                    "  TIMEOUT  fuzz \"{}\" (seed={seed}, {dur_ms:.2} ms): {err}",
                                    fz.name
                                );
                            }
                        }
                    }
                }
            }
            let suite_ms = t_suite.elapsed().as_secs_f64() * 1000.0;
            if json_mode {
                println!(
                    "{}",
                    format_test_json(total_passed, total_failed, total_timed_out, suite_ms, &json_entries)
                );
            } else if total_timed_out > 0 {
                println!(
                    "magic test result: {total_passed} passed, {total_failed} failed, {total_timed_out} timed out across {files_run} files ({suite_ms:.2} ms)"
                );
            } else {
                println!(
                    "magic test result: {total_passed} passed, {total_failed} failed across {files_run} files ({suite_ms:.2} ms)"
                );
            }
            process::exit(if total_failed > 0 || total_timed_out > 0 { 1 } else { 0 });
        }
    }

    if cmd == "build" && path_opt.is_none() {
        match resolve_project_entry() {
            Ok((_, entry)) => path_opt = Some(entry.to_string_lossy().to_string()),
            Err(e) => {
                eprintln!("magic build error: {e}");
                process::exit(1);
            }
        }
    }

    let Some(path_str) = path_opt else {
        eprintln!("{HELP}");
        process::exit(2);
    };
    let path = path_str.as_str();

    if cmd == "fmt" {
        let check_only = flags.iter().any(|f| f == "--check");
        let orig = match fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("magic fmt error: cannot read {path}: {e}");
                process::exit(1);
            }
        };
        let formatted = match fmt::format_source(&orig) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("parse error: {e}");
                process::exit(1);
            }
        };
        if check_only {
            if orig == formatted {
                println!("magic fmt ok: {path}");
                process::exit(0);
            } else {
                eprintln!("magic fmt: {path} is not canonically formatted");
                process::exit(1);
            }
        }
        if orig != formatted {
            if let Err(e) = fs::write(path, &formatted) {
                eprintln!("magic fmt error: cannot write {path}: {e}");
                process::exit(1);
            }
        }
        println!("magic fmt ok: {path}");
        return;
    }

    let t_start = Instant::now();
    let loaded = match modules::load_file(path) {
        Ok(loaded) => loaded,
        Err(e) => {
            if json_mode {
                println!("{{\"ok\":false,\"stage\":\"parse\",\"error\":\"{}\"}}", escape_json(&e));
            } else {
                eprintln!("parse error: {e}");
            }
            process::exit(1);
        }
    };

    let mut prog = loaded.program;
    let expr_count = ast::assign_expr_ids(&mut prog);
    let (diags, type_info, concrete_prog) = check::check_program(&prog, expr_count);
    exit_on_diagnostics(&diags, json_mode);
    let mir_prog = mir::lower_program(&concrete_prog, &type_info);
    exit_on_diagnostics(&mir_regions::check(&mir_prog), json_mode);

    if cmd == "isolate" {
        let allowed_caps: HashSet<String> = flags
            .windows(2)
            .find(|w| w[0] == "--allow")
            .map(|w| {
                w[1].split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        let mut violations: Vec<(usize, String, String)> = Vec::new();
        for f in &prog.funcs {
            for cap in &f.needs {
                if !allowed_caps.contains(cap.as_str()) {
                    violations.push((f.line, f.name.clone(), cap.clone()));
                }
            }
        }
        for imp in &prog.impls {
            for m in &imp.methods {
                for cap in &m.needs {
                    if !allowed_caps.contains(cap.as_str()) {
                        violations.push((m.line, format!("{}.{}", imp.struct_name, m.name), cap.clone()));
                    }
                }
            }
        }
        if !violations.is_empty() {
            let mut allow_list: Vec<&str> = allowed_caps.iter().map(String::as_str).collect();
            allow_list.sort();
            let allow_str = if allow_list.is_empty() {
                "none (pure only)".to_string()
            } else {
                allow_list.join(", ")
            };
            if json_mode {
                let items: Vec<String> = violations
                    .iter()
                    .map(|(line, fname, cap)| {
                        let msg = format!("capability `{cap}` is not permitted by isolate policy (allowed: {allow_str})");
                        let hint_json = match check::diagnostic_hint("sandbox_capability_denied", &msg) {
                            Some(h) => format!("\"{}\"", escape_json(&h)),
                            None => "null".into(),
                        };
                        format!(
                            "{{\"code\":\"sandbox_capability_denied\",\"line\":{},\"fn\":\"{}\",\"capability\":\"{}\",\"message\":\"{}\",\"hint\":{}}}",
                            line,
                            escape_json(fname),
                            escape_json(cap),
                            escape_json(&msg),
                            hint_json
                        )
                    })
                    .collect();
                println!("{{\"ok\":false,\"stage\":\"isolate\",\"code\":\"sandbox_capability_denied\",\"violations\":[{}]}}", items.join(","));
            } else {
                for (line, fname, cap) in &violations {
                    let msg = format!("capability `{cap}` is not permitted by isolate policy (allowed: {allow_str})");
                    eprintln!("[sandbox_capability_denied] line {line} in `{fname}`: {msg}");
                    if let Some(hint) = check::diagnostic_hint("sandbox_capability_denied", &msg) {
                        eprintln!("  hint: {hint}");
                    }
                }
            }
            process::exit(1);
        }
    }

    let need_proof_facts = cmd == "build"
        && flags.iter().any(|f| f == "--release")
        && !flags.iter().any(|f| f == "--wasm");
    let (proofs, proof_facts) = if need_proof_facts {
        prove::prove_program_with_facts(&concrete_prog, &type_info, use_cache)
    } else {
        (prove::prove_program(&concrete_prog, &type_info, use_cache), mir::ProofFacts::empty())
    };
    let any_failed = proofs.iter().any(|p| !p.passed);
    let proved_funcs: HashSet<String> = proofs
        .iter()
        .filter(|p| p.passed)
        .map(|p| p.func.clone())
        .collect();

    if cmd == "check" {
        let total_ms = t_start.elapsed().as_secs_f64() * 1000.0;
        let total_ob: usize = proofs.iter().map(|p| p.obligations).sum();
        let cached_count = proofs.iter().filter(|p| p.cached).count();
        if json_mode {
            let items: Vec<String> = proofs
                .iter()
                .map(|p| {
                    let ce: Vec<String> = p
                        .counterexample
                        .iter()
                        .map(|(k, v)| format!("\"{}\":\"{}\"", escape_json(k), escape_json(v)))
                        .collect();
                    format!(
                        "{{\"fn\":\"{}\",\"passed\":{},\"cached\":{},\"obligations\":{},\"ms\":{:.1},\"reason\":{},\"counterexample\":{{{}}}}}",
                        escape_json(&p.func),
                        p.passed,
                        p.cached,
                        p.obligations,
                        p.elapsed_ms,
                        p.failure_reason.as_ref().map_or("null".into(), |r| format!("\"{}\"", escape_json(r))),
                        ce.join(",")
                    )
                })
                .collect();
            let warn_items = format_warnings_json(&type_info.warnings);
            println!("{{\"ok\":{},\"total_ms\":{:.1},\"proofs\":[{}],\"warnings\":[{}]}}", !any_failed, total_ms, items.join(","), warn_items);
        } else {
            print_warnings_text(&type_info.warnings);
            if any_failed {
                for p in proofs.iter().filter(|p| !p.passed) {
                    eprintln!("PROOF FAILED in `{}`: {}", p.func, p.failure_reason.as_deref().unwrap_or("unknown"));
                    if !p.counterexample.is_empty() {
                        let ce: Vec<String> = p.counterexample.iter().map(|(k, v)| format!("{k}={v}")).collect();
                        eprintln!("  counterexample: {}", ce.join(", "));
                    }
                }
            } else if cached_count > 0 && cached_count == proofs.len() {
                println!(
                    "magic check ok: types, ownership/linear, modules, regions, capabilities, and {} Z3 proof obligations across {} functions [cached] ({:.1} ms)",
                    total_ob,
                    proofs.len(),
                    total_ms
                );
            } else {
                println!(
                    "magic check ok: types, ownership/linear, modules, regions, capabilities, and {} Z3 proof obligations across {} functions ({:.1} ms)",
                    total_ob,
                    proofs.len(),
                    total_ms
                );
            }
        }
        process::exit(if any_failed { 1 } else { 0 });
    }

    if any_failed {
        if json_mode {
            let items: Vec<String> = proofs
                .iter()
                .filter(|p| !p.passed)
                .map(|p| {
                    format!(
                        "{{\"fn\":\"{}\",\"reason\":\"{}\"}}",
                        escape_json(&p.func),
                        escape_json(p.failure_reason.as_deref().unwrap_or("unknown"))
                    )
                })
                .collect();
            println!("{{\"ok\":false,\"stage\":\"prove\",\"failures\":[{}]}}", items.join(","));
        } else {
            for p in proofs.iter().filter(|p| !p.passed) {
                eprintln!("magic: refusing to continue — proof failed in `{}`: {}", p.func, p.failure_reason.as_deref().unwrap_or("unknown"));
                if !p.counterexample.is_empty() {
                    let ce: Vec<String> = p.counterexample.iter().map(|(k, v)| format!("{k}={v}")).collect();
                    eprintln!("  counterexample: {}", ce.join(", "));
                }
            }
        }
        process::exit(1);
    }

    if cmd == "isolate" {
        let fuel_limit: u64 = match flags.windows(2).find(|w| w[0] == "--fuel") {
            Some(w) => match w[1].parse::<u64>() {
                Ok(n) => n,
                Err(_) => {
                    eprintln!("magic isolate: invalid --fuel value `{}`", w[1]);
                    process::exit(2);
                }
            },
            None => 100_000,
        };
        let mem_kb: usize = match flags.windows(2).find(|w| w[0] == "--mem-kb") {
            Some(w) => match w[1].parse::<usize>() {
                Ok(n) => n,
                Err(_) => {
                    eprintln!("magic isolate: invalid --mem-kb value `{}`", w[1]);
                    process::exit(2);
                }
            },
            None => 64,
        };
        let mem_limit_bytes = mem_kb.saturating_mul(1024);
        let allow_io = flags
            .windows(2)
            .find(|w| w[0] == "--allow")
            .is_some_and(|w| w[1].split(',').any(|s| s.trim() == "io"));

        let bm = Arc::new(vm::compile_vm_sandbox(&mir_prog));
        let Some(&main_fi) = bm.func_index.get("main") else {
            if json_mode {
                println!("{{\"ok\":false,\"stage\":\"isolate\",\"code\":\"missing_entry\",\"message\":\"no `main` function\"}}");
            } else {
                eprintln!("magic isolate: no `main` function found");
            }
            process::exit(1);
        };
        let t_exec = Instant::now();
        let outcome = vm::exec_isolate(&bm, main_fi, fuel_limit, mem_limit_bytes, allow_io);
        let exec_ms = t_exec.elapsed().as_secs_f64() * 1000.0;
        let total_ms = t_start.elapsed().as_secs_f64() * 1000.0;

        match outcome.result {
            Ok(val_str) => {
                if json_mode {
                    let out_lines: Vec<String> = outcome
                        .captured_output
                        .iter()
                        .map(|s| format!("\"{}\"", escape_json(s)))
                        .collect();
                    println!(
                        "{{\"ok\":true,\"result\":\"{}\",\"fuel_used\":{},\"fuel_limit\":{},\"peak_arena_bytes\":{},\"mem_limit_bytes\":{},\"exec_ms\":{:.3},\"total_ms\":{:.3},\"output\":[{}]}}",
                        escape_json(&val_str),
                        outcome.fuel_used,
                        outcome.fuel_limit,
                        outcome.peak_arena_bytes,
                        outcome.mem_limit_bytes,
                        exec_ms,
                        total_ms,
                        out_lines.join(",")
                    );
                } else {
                    for line in &outcome.captured_output {
                        println!("{line}");
                    }
                    println!(
                        "magic isolate ok: result={}, fuel_used={}/{}, peak_arena_bytes={}/{} (exec={:.3} ms, total={:.2} ms)",
                        val_str,
                        outcome.fuel_used,
                        outcome.fuel_limit,
                        outcome.peak_arena_bytes,
                        outcome.mem_limit_bytes,
                        exec_ms,
                        total_ms
                    );
                }
                process::exit(0);
            }
            Err(trap) => {
                let (code, msg) = match trap {
                    vm::RuntimeTrap::FuelExhausted => (
                        "fuel_exhausted",
                        format!(
                            "isolate aborted after consuming {}/{} fuel ({:.3} ms)",
                            outcome.fuel_used, outcome.fuel_limit, exec_ms
                        ),
                    ),
                    vm::RuntimeTrap::Timeout(ms) => ("timeout", format!("timed out after {ms} ms")),
                    vm::RuntimeTrap::ArenaOom(m) => ("arena_oom", m),
                    vm::RuntimeTrap::AssertFailed(m) => ("assert_failed", m),
                    vm::RuntimeTrap::Exit(status) => ("program_exit", format!("program requested exit({status})")),
                    vm::RuntimeTrap::RuntimeError(m) => ("runtime_error", m),
                };
                if json_mode {
                    println!(
                        "{{\"ok\":false,\"stage\":\"isolate\",\"code\":\"{}\",\"message\":\"{}\",\"fuel_used\":{},\"fuel_limit\":{},\"peak_arena_bytes\":{},\"mem_limit_bytes\":{},\"exec_ms\":{:.3}}}",
                        code,
                        escape_json(&msg),
                        outcome.fuel_used,
                        outcome.fuel_limit,
                        outcome.peak_arena_bytes,
                        outcome.mem_limit_bytes,
                        exec_ms
                    );
                } else {
                    eprintln!(
                        "[{code}] {msg} (fuel_used={}/{}, peak_arena_bytes={}/{}, exec={:.3} ms)",
                        outcome.fuel_used,
                        outcome.fuel_limit,
                        outcome.peak_arena_bytes,
                        outcome.mem_limit_bytes,
                        exec_ms
                    );
                }
                process::exit(1);
            }
        }
    }

    if cmd == "inspect" {
        let mutating_functions: Vec<_> = concrete_prog.funcs.iter()
            .filter(|f| type_info.arg_mutations.contains_key(&f.name)).map(|f| (f.name.clone(), f))
            .chain(concrete_prog.impls.iter().flat_map(|imp| imp.methods.iter().filter_map(|f| {
                let name = format!("{}__{}", imp.struct_name, f.name);
                type_info.arg_mutations.contains_key(&name).then_some((name, f))
            })))
            .collect();
        let mut stdout = std::io::stdout().lock();
        if let Err(e) = write_inspection(&mut stdout, path, &prog, &proofs, &loaded.audit_names, &mutating_functions, Palette::new(color_enabled)) {
            if e.kind() != std::io::ErrorKind::BrokenPipe {
                eprintln!("magic inspect error: {e}");
                process::exit(1);
            }
        }
        return;
    }

    if cmd == "test" {
        let seed: u64 = match flags.windows(2).find(|w| w[0] == "--seed") {
            Some(w) => match w[1].parse::<u64>() {
                Ok(n) => n,
                Err(_) => {
                    eprintln!("magic test: invalid --seed value `{}`", w[1]);
                    process::exit(2);
                }
            },
            None => 1,
        };
        let fuzz_runs: usize = match flags.windows(2).find(|w| w[0] == "--fuzz-runs") {
            Some(w) => match w[1].parse::<usize>() {
                Ok(n) => n,
                Err(_) => {
                    eprintln!("magic test: invalid --fuzz-runs value `{}`", w[1]);
                    process::exit(2);
                }
            },
            None => 200,
        };
        let timeout_ms: u64 = match parse_test_timeout_ms(&flags) {
            Ok(n) => n,
            Err(msg) => {
                eprintln!("{msg}");
                process::exit(2);
            }
        };
        let name_filter: Option<String> = flags
            .windows(2)
            .find(|w| w[0] == "-k")
            .map(|w| w[1].clone());
        let total_ob: usize = proofs.iter().map(|p| p.obligations).sum();
        let bm = Arc::new(vm::compile_vm(&mir_prog));
        if !json_mode {
            println!(
                "magic test {path} ({} Z3 proof obligations across {} functions verified)",
                total_ob,
                proofs.len()
            );
        }
        let mut passed = 0usize;
        let mut failed = 0usize;
        let mut timed_out = 0usize;
        let mut json_entries: Vec<TestJsonEntry> = Vec::new();
        let t_suite = Instant::now();
        for t in &bm.tests {
            if !name_filter.as_deref().is_none_or(|sub| t.name.contains(sub)) {
                continue;
            }
            let t0 = Instant::now();
            let outcome = vm::exec_test(&bm, t, timeout_ms);
            let dur_ms = t0.elapsed().as_secs_f64() * 1000.0;
            match outcome {
                vm::TestOutcome::Pass => {
                    passed += 1;
                    if json_mode {
                        json_entries.push(TestJsonEntry {
                            file: path.to_string(),
                            name: t.name.clone(),
                            status: "pass",
                            duration_ms: dur_ms,
                            error: String::new(),
                        });
                    } else {
                        println!("  PASS  {} ({dur_ms:.2} ms)", t.name);
                    }
                }
                vm::TestOutcome::Fail(err) => {
                    failed += 1;
                    if json_mode {
                        json_entries.push(TestJsonEntry {
                            file: path.to_string(),
                            name: t.name.clone(),
                            status: "fail",
                            duration_ms: dur_ms,
                            error: err,
                        });
                    } else {
                        eprintln!("  FAIL  {} ({dur_ms:.2} ms): {err}", t.name);
                    }
                }
                vm::TestOutcome::Timeout(ms) => {
                    timed_out += 1;
                    let err = format!("timed out after {ms} ms");
                    if json_mode {
                        json_entries.push(TestJsonEntry {
                            file: path.to_string(),
                            name: t.name.clone(),
                            status: "timeout",
                            duration_ms: dur_ms,
                            error: err,
                        });
                    } else {
                        eprintln!("  TIMEOUT  {} ({dur_ms:.2} ms): {err}", t.name);
                    }
                }
            }
        }
        for fz in &bm.fuzzes {
            if !name_filter.as_deref().is_none_or(|sub| fz.name.contains(sub)) {
                continue;
            }
            let t0 = Instant::now();
            let outcome = vm::exec_fuzz(&bm, fz, seed, fuzz_runs, timeout_ms);
            let dur_ms = t0.elapsed().as_secs_f64() * 1000.0;
            match outcome {
                vm::FuzzOutcome::Pass(ran) => {
                    passed += 1;
                    if json_mode {
                        json_entries.push(TestJsonEntry {
                            file: path.to_string(),
                            name: fz.name.clone(),
                            status: "pass",
                            duration_ms: dur_ms,
                            error: String::new(),
                        });
                    } else {
                        println!(
                            "  FUZZ  {} ({ran} runs, seed={seed}, {dur_ms:.2} ms)",
                            fz.name
                        );
                    }
                }
                vm::FuzzOutcome::Fail(fail) => {
                    failed += 1;
                    if json_mode {
                        json_entries.push(TestJsonEntry {
                            file: path.to_string(),
                            name: fz.name.clone(),
                            status: "fail",
                            duration_ms: dur_ms,
                            error: fail.error,
                        });
                    } else {
                        eprintln!(
                            "  FAIL  fuzz \"{}\" (run #{}, seed={}, {dur_ms:.2} ms): {}",
                            fz.name,
                            fail.run_index,
                            fail.seed,
                            fail.error
                        );
                        if !fail.shrunk_args.is_empty() {
                            let args_s: Vec<String> = fail
                                .shrunk_args
                                .iter()
                                .map(|(k, v)| format!("{k} = {v}"))
                                .collect();
                            eprintln!("        shrunk inputs: {}", args_s.join(", "));
                        }
                        eprintln!(
                            "        replay: magic test {path} --seed {} --fuzz-runs {fuzz_runs}",
                            fail.seed
                        );
                    }
                }
                vm::FuzzOutcome::Timeout(ms) => {
                    timed_out += 1;
                    let err = format!("timed out after {ms} ms");
                    if json_mode {
                        json_entries.push(TestJsonEntry {
                            file: path.to_string(),
                            name: fz.name.clone(),
                            status: "timeout",
                            duration_ms: dur_ms,
                            error: err,
                        });
                    } else {
                        eprintln!(
                            "  TIMEOUT  fuzz \"{}\" (seed={seed}, {dur_ms:.2} ms): {err}",
                            fz.name
                        );
                    }
                }
            }
        }
        let suite_ms = t_suite.elapsed().as_secs_f64() * 1000.0;
        if json_mode {
            println!(
                "{}",
                format_test_json(passed, failed, timed_out, suite_ms, &json_entries)
            );
        } else if timed_out > 0 {
            println!("magic test result: {passed} passed, {failed} failed, {timed_out} timed out ({suite_ms:.2} ms)");
        } else {
            println!("magic test result: {passed} passed, {failed} failed ({suite_ms:.2} ms)");
        }
        process::exit(if failed > 0 || timed_out > 0 { 1 } else { 0 });
    }

    if cmd == "sim" {
        let seed: u64 = match flags.windows(2).find(|w| w[0] == "--seed") {
            Some(w) => match w[1].parse::<u64>() {
                Ok(n) => n,
                Err(_) => {
                    eprintln!("magic sim: invalid --seed value `{}`", w[1]);
                    process::exit(2);
                }
            },
            None => 1,
        };
        let runs: usize = match flags.windows(2).find(|w| w[0] == "--runs") {
            Some(w) => match w[1].parse::<usize>() {
                Ok(n) => n,
                Err(_) => {
                    eprintln!("magic sim: invalid --runs value `{}`", w[1]);
                    process::exit(2);
                }
            },
            None => 100,
        };
        let steps: usize = match flags.windows(2).find(|w| w[0] == "--steps") {
            Some(w) => match w[1].parse::<usize>() {
                Ok(n) => n,
                Err(_) => {
                    eprintln!("magic sim: invalid --steps value `{}`", w[1]);
                    process::exit(2);
                }
            },
            None => 40,
        };
        let actors: i64 = match flags.windows(2).find(|w| w[0] == "--actors") {
            Some(w) => match w[1].parse::<i64>() {
                Ok(n) => n,
                Err(_) => {
                    eprintln!("magic sim: invalid --actors value `{}`", w[1]);
                    process::exit(2);
                }
            },
            None => 3,
        };

        let bm = Arc::new(vm::compile_vm(&mir_prog));
        let cfg = sim::SimConfig { seed, runs, steps, actors };
        match sim::run_sim(&mir_prog, &bm, cfg) {
            Err(err) => {
                if json_mode {
                    println!(
                        "{{\"ok\":false,\"stage\":\"sim\",\"error\":\"{}\"}}",
                        escape_json(&err)
                    );
                } else {
                    eprintln!("magic sim error: {err}");
                }
                process::exit(1);
            }
            Ok(sim::SimOutcome::Passed(ok)) => {
                if json_mode {
                    println!(
                        "{{\"ok\":true,\"runs\":{},\"states_explored\":{},\"violations\":0,\"seed\":{},\"actors\":{},\"steps\":{},\"ms\":{:.2}}}",
                        ok.runs, ok.total_states, ok.seed, ok.actors, ok.steps, ok.elapsed_ms
                    );
                } else {
                    println!(
                        "magic sim ok: {} runs, {} states explored, 0 invariant violations (seed={}, {:.2} ms)",
                        ok.runs, ok.total_states, ok.seed, ok.elapsed_ms
                    );
                }
                process::exit(0);
            }
            Ok(sim::SimOutcome::Failed(fail)) => {
                if json_mode {
                    let trace_json: Vec<String> = fail
                        .shrunk_trace
                        .iter()
                        .enumerate()
                        .map(|(i, ev)| {
                            format!(
                                "{{\"step\":{i},\"actor\":{},\"action\":{},\"clock_ms\":{},\"drop_net\":{}}}",
                                ev.actor, ev.action, ev.clock_ms, ev.drop_net
                            )
                        })
                        .collect();
                    println!(
                        "{{\"ok\":false,\"stage\":\"sim\",\"failing_seed\":{},\"run_index\":{},\"states_explored\":{},\"original_steps\":{},\"shrunk_steps\":{},\"error\":\"{}\",\"ms\":{:.2},\"trace\":[{}]}}",
                        fail.failing_seed,
                        fail.run_index,
                        fail.total_states,
                        fail.original_len,
                        fail.shrunk_trace.len(),
                        escape_json(&fail.error),
                        fail.elapsed_ms,
                        trace_json.join(",")
                    );
                } else {
                    eprintln!(
                        "magic sim FAILED: {} (failing_seed={}, run #{}, states_explored={}, shrunk {} -> {} steps, {:.2} ms)",
                        fail.error,
                        fail.failing_seed,
                        fail.run_index,
                        fail.total_states,
                        fail.original_len,
                        fail.shrunk_trace.len(),
                        fail.elapsed_ms
                    );
                    for (i, ev) in fail.shrunk_trace.iter().enumerate() {
                        eprintln!(
                            "  step {i}: actor={} action={} clock={} drop={}",
                            ev.actor, ev.action, ev.clock_ms, ev.drop_net
                        );
                    }
                    eprintln!(
                        "  replay: magic sim {path} --seed {} --steps {steps} --actors {actors}",
                        fail.failing_seed
                    );
                }
                process::exit(1);
            }
        }
    }

    if cmd == "build" {
        let is_release = flags.iter().any(|f| f == "--release");
        let is_dev = flags.iter().any(|f| f == "--dev");
        let is_wasm = flags.iter().any(|f| f == "--wasm");
        let is_lib = flags.iter().any(|f| f == "--lib");
        if (is_release && is_dev) || (is_wasm && (is_release || is_dev)) {
            eprintln!("magic build failed: pass at most one of --dev, --release, or --wasm");
            process::exit(2);
        }
        if is_lib && is_wasm {
            eprintln!("magic build failed: --lib is only supported for native builds (--dev or --release)");
            process::exit(2);
        }
        let stem = Path::new(path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("magic_out");
        let explicit_out = flags
            .windows(2)
            .find(|w| w[0] == "-o")
            .map(|w| w[1].clone());
        let out_path = explicit_out
            .clone()
            .unwrap_or_else(|| {
                if is_wasm {
                    format!("{stem}.wasm")
                } else {
                    stem.to_string()
                }
            });
        if is_wasm {
            let fuel: Option<i64> = match flags.windows(2).find(|w| w[0] == "--fuel") {
                Some(w) => match w[1].parse::<i64>() {
                    Ok(n) if n > 0 => Some(n),
                    _ => {
                        eprintln!("magic build --wasm: invalid --fuel value `{}`", w[1]);
                        process::exit(2);
                    }
                },
                None => None,
            };
            let max_pages: u32 = match flags.windows(2).find(|w| w[0] == "--mem-pages") {
                Some(w) => match w[1].parse::<u32>() {
                    Ok(p) if (1..=16384).contains(&p) => p,
                    _ => {
                        eprintln!("magic build --wasm: invalid --mem-pages value `{}` (expected 1..=16384)", w[1]);
                        process::exit(2);
                    }
                },
                None => 64,
            };
            match wasm::build_wasm(&mir_prog, &out_path, fuel, max_pages) {
                Ok(info) => {
                    let fuel_s = match fuel {
                        Some(n) => format!("fuel={n}, hoisted_loops={}, ", info.hoisted_loops),
                        None => String::new(),
                    };
                    println!(
                        "built {out_path} (gear=wasm32, {fuel_s}mem_pages={}..{max_pages}, fns={}, exports=[{}], binary={} bytes, emit={:.2} ms)",
                        info.initial_pages,
                        info.total_fns,
                        info.exported_fns.join(", "),
                        info.bytes,
                        info.emit_ms
                    );
                    if !info.skipped_non_abi.is_empty() {
                        println!("note: skipped non-ABI exports: {}", info.skipped_non_abi.join(", "));
                    }
                }
                Err(e) => {
                    eprintln!("magic build --wasm failed: {e}");
                    process::exit(1);
                }
            }
            return;
        }
        let link_cfg = match collect_link_config(Path::new(path), flags) {
            Ok(cfg) => cfg,
            Err(e) => {
                eprintln!("magic build failed: {e}");
                process::exit(1);
            }
        };
        let gear = if is_release { "llvm-release" } else { "llvm-dev" };
        let release_mir = if is_release && !proof_facts.is_empty() {
            Some(mir::lower_program_with_facts(&concrete_prog, &type_info, &proof_facts))
        } else {
            None
        };
        let build_mir = release_mir.as_ref().unwrap_or(&mir_prog);
        if is_lib {
            match release_c::build_c_lib(build_mir, &proved_funcs, explicit_out.as_deref(), is_release, &link_cfg) {
                Ok(info) => {
                    if let Some(ref out) = explicit_out {
                        println!(
                            "built {out} (gear={gear}-lib, fns={}, proved_fns={}, object={} bytes, emit={:.2} ms, clang={:.2} ms)",
                            info.total_native_count,
                            info.proved_count,
                            info.binary_bytes,
                            info.emit_ms,
                            info.clang_ms
                        );
                    } else {
                        println!(
                            "magic build --lib ok: {path} (gear={gear}-lib, fns={}, proved_fns={}, object={} bytes, emit={:.2} ms, clang={:.2} ms)",
                            info.total_native_count,
                            info.proved_count,
                            info.binary_bytes,
                            info.emit_ms,
                            info.clang_ms
                        );
                    }
                }
                Err(e) => {
                    eprintln!("magic build failed: {e}");
                    process::exit(1);
                }
            }
            return;
        }
        match release_c::build_c(build_mir, &proved_funcs, &out_path, is_release, &link_cfg) {
            Ok(info) => {
                println!(
                    "built {out_path} (gear={gear}, entry=`{}`, fns={}, proved_fns={}, binary={} bytes, emit={:.2} ms, clang={:.2} ms)",
                    info.entry_fn,
                    info.total_native_count,
                    info.proved_count,
                    info.binary_bytes,
                    info.emit_ms,
                    info.clang_ms
                );
            }
            Err(e) => {
                eprintln!("magic build failed: {e}");
                process::exit(1);
            }
        }
        return;
    }

    if cmd == "run" {
        let do_disasm = flags.iter().any(|f| f == "--disasm");
        if let Some(index) = flags.iter().position(|arg| arg == "--bench") {
            let Some(n) = flags.get(index + 1).and_then(|s| s.parse::<i64>().ok()) else {
                eprintln!("magic run --bench: expected an i64 count");
                process::exit(1);
            };
            let t_vm_compile = Instant::now();
            let bm = Arc::new(vm::compile_vm(&mir_prog));
            let vm_compile_ms = t_vm_compile.elapsed().as_secs_f64() * 1000.0;
            let Some(&bench_fi) = bm.func_index.get("bench_ledger") else {
                eprintln!("magic run --bench: no `bench_ledger` function found");
                process::exit(1);
            };
            if !mir_prog.funcs.iter().any(|f| {
                f.name == "bench_ledger" && release_c::accepts_count(f) && f.ret == ast::Type::I64
            }) {
                eprintln!("magic run --bench: expected bench_ledger(n: i64) -> i64");
                process::exit(1);
            }
            let t_vm = Instant::now();
            let vm_res = vm::exec_func_checked(&bm, bench_fi, &[vm::Val::Int(n)], false).unwrap_or_else(|err| {
                eprintln!("magic runtime error: {err}");
                process::exit(1);
            });
            let vm_ms = t_vm.elapsed().as_secs_f64() * 1000.0;
            let vm_text = vm_res.display(&bm, usize::MAX).unwrap_or_else(|err| {
                eprintln!("magic run --bench: invalid result: {err:?}");
                process::exit(1);
            });

            let link_cfg = collect_link_config(Path::new(path), flags).unwrap_or_else(|err| {
                eprintln!("magic run --bench: {err}");
                process::exit(1);
            });
            let tmp_bin = env::temp_dir().join(format!("magic_bench_{}", process::id()));
            let tmp_str = tmp_bin.to_string_lossy().to_string();
            let build_info = release_c::build_c(&mir_prog, &proved_funcs, &tmp_str, true, &link_cfg).unwrap_or_else(|err| {
                eprintln!("magic run --bench: release build failed: {err}");
                process::exit(1);
            });
            if build_info.counted_fn.as_deref() != Some("bench_ledger") {
                let _ = fs::remove_file(&tmp_bin);
                eprintln!("magic run --bench: bench_ledger is unavailable in the native build");
                process::exit(1);
            }
            let t_nat = Instant::now();
            let nat_out = process::Command::new(&tmp_str).arg(n.to_string()).output();
            let nat_ms = t_nat.elapsed().as_secs_f64() * 1000.0;
            let _ = fs::remove_file(&tmp_bin);
            let nat_out = nat_out.unwrap_or_else(|err| {
                eprintln!("magic run --bench: failed to execute native benchmark: {err}");
                process::exit(1);
            });
            if !nat_out.status.success() {
                eprintln!("magic run --bench: native benchmark failed: {}", nat_out.status);
                process::exit(1);
            }
            let nat_res = String::from_utf8_lossy(&nat_out.stdout).trim().to_string();
            if nat_res != vm_text {
                eprintln!("magic run --bench: results differ (VM {vm_text}, native {nat_res})");
                process::exit(1);
            }
            println!("bench_ledger(n={n}) [checked-overflow]:");
            println!("  Gear 1 (Isolate VM):    compile={:.2} ms  run={:.2} ms  result={}", vm_compile_ms, vm_ms, vm_text);
            println!("  Gear 2 (LLVM Release):  compile={:.2} ms  run={:.2} ms  result={}", build_info.emit_ms + build_info.clang_ms, nat_ms, nat_res);
            println!("  Speedup (LLVM vs VM):   {:.1}x", vm_ms / nat_ms.max(0.0001));
            return;
        }

        let bm = vm::compile_vm(&mir_prog);
        if do_disasm {
            vm::disasm(&bm);
            return;
        }
        let Some(&main_fi) = bm.func_index.get("main") else {
            eprintln!("magic run: no `main` function found");
            process::exit(1);
        };
        match vm::exec_program(bm, main_fi, program_args) {
            Ok(status) => process::exit(i32::from(status)),
            Err(err) => {
                eprintln!("magic runtime error: {err}");
                process::exit(1);
            }
        }
    }

    eprintln!("magic: unknown command: {cmd}");
    process::exit(2);
}

fn write_inspection(
    out: &mut impl std::io::Write,
    path: &str,
    prog: &ast::Program,
    proofs: &[prove::ProofResult],
    names: &std::collections::HashMap<String, String>,
    mutations: &[(String, &ast::FuncDef)],
    pal: Palette,
) -> std::io::Result<()> {
    writeln!(out, "{}\n", pal.header(&format!("=== MAGIC HUMAN AUDIT VIEW: {path} ===")))?;
    let display_name = |name: &str| {
        if let Some(human) = names.get(name) {
            return human.clone();
        }
        let name = ast::demangle_module_name(name);
        let name = name.strip_prefix("__priv_").and_then(|s| s.split_once("__")).map_or(name, |(_, source)| source);
        ast::demangle_module_name(name).strip_prefix("__mg_").unwrap_or(ast::demangle_module_name(name)).to_owned()
    };
    let display_type = |ty: &ast::Type| pal.ty(&ty.display_with(&display_name));
    let display_expr = |expr: &ast::Expr| expr.fmt_clean_with(&display_name);
    let meta = |func: &ast::FuncDef, name: &str| {
        let mutates = mutations.iter().any(|(symbol, definition)| {
            if definition.source_file != func.source_file || definition.line != func.line {
                return false;
            }
            let key = symbol.strip_prefix("__priv_").and_then(|s| s.split_once("__")).map_or(symbol.as_str(), |(_, original)| original);
            key == name || mono::is_specialization_of(key, name)
                || key.rsplit_once("__").is_some_and(|(owner, method)| {
                    name.rsplit_once("__").is_some_and(|(base, name)| method == name && mono::is_specialization_of(owner, base))
                })
        });
        let mut label = if func.needs.is_empty() {
            if mutates {
                pal.safety("mutates arguments (no I/O)")
            } else {
                pal.pure("pure (no I/O)")
            }
        } else {
            let mut needs = format!("{} {{ {} }}", pal.cap("needs"), pal.cap(&func.needs.join(", ")));
            if mutates {
                needs.push_str(", ");
                needs.push_str(&pal.safety("mutates arguments"));
            }
            needs
        };
        if uses_arena(&func.body) {
            label.push_str("  ");
            label.push_str(&pal.safety("arena"));
        }
        label
    };
    let mut modules: Vec<Option<String>> = Vec::new();
    for s in &prog.structs {
        if !modules.contains(&s.module) {
            modules.push(s.module.clone());
        }
    }
    for e in &prog.enums {
        if !modules.contains(&e.module) {
            modules.push(e.module.clone());
        }
    }
    for f in &prog.funcs {
        if !modules.contains(&f.module) {
            modules.push(f.module.clone());
        }
    }
    for imp in &prog.impls {
        if !modules.contains(&imp.module) {
            modules.push(imp.module.clone());
        }
    }
    for m in &modules {
        match m {
            Some(mname) => writeln!(out, "{}", pal.module(&format!("module {} {{", display_name(mname))))?,
            None => writeln!(out, "{}", pal.module("module <root> {"))?,
        }
        for s in prog.structs.iter().filter(|s| &s.module == m) {
            let tag = if s.linear {
                format!("{} struct", pal.safety("linear"))
            } else {
                "struct".into()
            };
            let tp = if s.type_params.is_empty() {
                String::new()
            } else {
                format!("<{}>", s.type_params.join(", "))
            };
            let fs: Vec<String> = s
                .fields
                .iter()
                .filter(|_| !s.opaque)
                .map(|f| format!("{}: {}", f.name, display_type(&f.ty)))
                .collect();
            let badge = if s.linear { pal.dim("  (must be consumed inside owning module)") } else { String::new() };
            writeln!(out, "  {tag} {}{tp} {{ {} }}{badge}", pal.name(&display_name(&s.name)), fs.join(", "))?;
            for inv in &s.invariants {
                writeln!(out, "      {} {}", pal.inv("invariant"), display_expr(inv))?;
            }
        }
        for e in prog.enums.iter().filter(|e| &e.module == m) {
            let vs: Vec<String> = e
                .variants
                .iter()
                .map(|v| {
                    if v.fields.is_empty() {
                        v.name.clone()
                    } else {
                        let ts: Vec<String> = v.fields.iter().map(|t| display_type(t)).collect();
                        format!("{}({})", v.name, ts.join(", "))
                    }
                })
                .collect();
            writeln!(out, "  enum {} {{ {} }}", pal.name(&display_name(&e.name)), vs.join(", "))?;
        }
        for f in prog.funcs.iter().filter(|f| &f.module == m) {
            let ps: Vec<String> = f
                .params
                .iter()
                .map(|p| {
                    let mut pref = String::new();
                    if p.is_move {
                        pref.push_str(&format!("{} ", pal.safety("move")));
                    }
                    if p.is_mut {
                        pref.push_str(&format!("{} ", pal.safety("mut")));
                    }
                    format!("{pref}{}: {}", p.name, display_type(&p.ty))
                })
                .collect();
            let proof_badge = match proofs.iter().find(|p| p.func == f.name) {
                Some(pr) if pr.cached => format!(
                    " {}",
                    pal.proved(&format!("[PROVED: {} Z3 checks, cached]", pr.obligations))
                ),
                Some(pr) => format!(
                    " {}",
                    pal.proved(&format!("[PROVED: {} Z3 checks, {:.0} ms]", pr.obligations, pr.elapsed_ms))
                ),
                None => String::new(),
            };
            let tp = if f.type_params.is_empty() {
                String::new()
            } else {
                format!("<{}>", f.type_params.join(", "))
            };
            let vis = if f.is_priv { "priv " } else { "" };
            let ext = if f.extern_c.is_some() { "extern \"C\" " } else { "" };
            writeln!(
                out,
                "  {vis}{ext}fn {}{tp}({}) -> {}  {}  {}{}",
                pal.name(ast::demangle_module_name(&f.name)),
                ps.join(", "),
                display_type(&f.ret),
                pal.dim("|"),
                meta(f, &f.name),
                proof_badge
            )?;
            for r in &f.requires {
                writeln!(out, "      {}  {}", pal.req("requires"), display_expr(r))?;
            }
            for e in &f.ensures {
                writeln!(out, "      {}   {}", pal.ens("ensures"), display_expr(e))?;
            }
            let mut invs = Vec::new();
            collect_loop_invariants(&f.body, &mut invs);
            for inv in invs {
                writeln!(out, "      {} {}", pal.inv("invariant"), display_expr(inv))?;
            }
        }
        for imp in prog.impls.iter().filter(|i| &i.module == m) {
            if imp.type_params.is_empty() {
                writeln!(out, "  impl {} {{", pal.name(&display_name(&imp.struct_name)))?;
            } else {
                let tp = imp.type_params.join(", ");
                writeln!(out, "  impl<{tp}> {}<{tp}> {{", pal.name(&display_name(&imp.struct_name)))?;
            }
            for f in &imp.methods {
                let mangled = format!("{}__{}", imp.struct_name, f.name);
                let ps: Vec<String> = f
                    .params
                    .iter()
                    .map(|p| {
                        let mut pref = String::new();
                        if p.is_move {
                            pref.push_str(&format!("{} ", pal.safety("move")));
                        }
                        if p.is_mut {
                            pref.push_str(&format!("{} ", pal.safety("mut")));
                        }
                        if p.name == "self" {
                            format!("{pref}self")
                        } else {
                            format!("{pref}{}: {}", p.name, display_type(&p.ty))
                        }
                    })
                    .collect();
                let proof_badge = match proofs.iter().find(|p| p.func == mangled) {
                    Some(pr) => format!(" {}", pal.proved(&format!("[PROVED: {} Z3 checks]", pr.obligations))),
                    None => String::new(),
                };
                writeln!(
                    out,
                    "    fn {}({}) -> {}  {}  {}{}",
                    pal.name(&f.name),
                    ps.join(", "),
                    display_type(&f.ret),
                    pal.dim("|"),
                    meta(f, &mangled),
                    proof_badge
                )?;
                for r in &f.requires {
                    writeln!(out, "        {}  {}", pal.req("requires"), display_expr(r))?;
                }
                for e in &f.ensures {
                    writeln!(out, "        {}   {}", pal.ens("ensures"), display_expr(e))?;
                }
                let mut invs = Vec::new();
                collect_loop_invariants(&f.body, &mut invs);
                for inv in invs {
                    writeln!(out, "        {} {}", pal.inv("invariant"), display_expr(inv))?;
                }
            }
            writeln!(out, "  }}")?;
        }
        writeln!(out, "{}", pal.module("}"))?;
        writeln!(out)?;
    }
    if !prog.tests.is_empty() {
        writeln!(out, "{}", pal.module(&format!("tests ({}):", prog.tests.len())))?;
        for t in &prog.tests {
            if t.providers.is_empty() {
                writeln!(out, "  test \"{}\"", pal.name(&t.name))?;
            } else {
                let ps: Vec<String> = t
                    .providers
                    .iter()
                    .map(|p| {
                        if p.args.is_empty() {
                            display_name(&p.name)
                        } else {
                            let a: Vec<String> = p.args.iter().map(display_expr).collect();
                            format!("{}({})", display_name(&p.name), a.join(", "))
                        }
                    })
                    .collect();
                writeln!(out, "  test \"{}\" {} {}", pal.name(&t.name), pal.cap("with"), pal.cap(&ps.join(", ")))?;
            }
        }
    }
    if !prog.fuzzes.is_empty() {
        writeln!(out, "{}", pal.module(&format!("fuzz tests ({}):", prog.fuzzes.len())))?;
        for fz in &prog.fuzzes {
            let ps: Vec<String> = fz
                .params
                .iter()
                .map(|p| match p.range {
                    Some((lo, hi)) => format!("{}: {} in {lo}..{hi}", p.name, display_type(&p.ty)),
                    None => format!("{}: {}", p.name, display_type(&p.ty)),
                })
                .collect();
            writeln!(out, "  fuzz \"{}\"({})", pal.name(&fz.name), ps.join(", "))?;
        }
    }
    Ok(())
}

fn format_warnings_json(warnings: &[check::Diagnostic]) -> String {
    warnings
        .iter()
        .map(|w| {
            let hint_json = match &w.hint {
                Some(h) => format!("\"{}\"", escape_json(h)),
                None => "null".into(),
            };
            format!(
                "{{\"code\":\"{}\",\"line\":{},\"fn\":\"{}\",\"message\":\"{}\",\"hint\":{}}}",
                w.code,
                w.line,
                escape_json(&w.func),
                escape_json(&w.message),
                hint_json
            )
        })
        .collect::<Vec<String>>()
        .join(",")
}

fn print_warnings_text(warnings: &[check::Diagnostic]) {
    for w in warnings {
        eprintln!("warning[{}]: line {}: {}", w.code, w.line, w.message);
    }
}

fn exit_on_diagnostics(diags: &[check::Diagnostic], json_mode: bool) {
    if !diags.is_empty() {
        if json_mode {
            let items: Vec<String> = diags
                .iter()
                .map(|d| {
                    let hint_json = match &d.hint {
                        Some(h) => format!("\"{}\"", escape_json(h)),
                        None => "null".into(),
                    };
                    format!(
                        "{{\"code\":\"{}\",\"line\":{},\"fn\":\"{}\",\"message\":\"{}\",\"hint\":{}}}",
                        d.code,
                        d.line,
                        escape_json(&d.func),
                        escape_json(&d.message),
                        hint_json
                    )
                })
                .collect();
            println!("{{\"ok\":false,\"stage\":\"check\",\"diagnostics\":[{}]}}", items.join(","));
        } else {
            for d in diags {
                eprintln!("[{}] line {} in `{}`: {}", d.code, d.line, d.func, d.message);
                if let Some(hint) = &d.hint {
                    eprintln!("  hint: {hint}");
                }
            }
        }
        process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_test_timeout_ms_handles_default_zero_custom_and_invalid() {
        assert_eq!(parse_test_timeout_ms(&[]).unwrap(), 10000);
        assert_eq!(parse_test_timeout_ms(&["--timeout-ms".into(), "0".into()]).unwrap(), 0);
        assert_eq!(parse_test_timeout_ms(&["--timeout-ms".into(), "150".into()]).unwrap(), 150);
        assert_eq!(parse_test_timeout_ms(&["--timeout-ms=250".into()]).unwrap(), 250);
        assert!(parse_test_timeout_ms(&["--timeout-ms".into()]).is_err());
        assert!(parse_test_timeout_ms(&["--timeout-ms".into(), "abc".into()]).is_err());
    }

    #[test]
    fn format_test_json_escapes_fields_and_reports_statuses() {
        let entries = vec![
            TestJsonEntry {
                file: "a/\"b\"\\c.mg".into(),
                name: "ok \"1\"".into(),
                status: "pass",
                duration_ms: 1.25,
                error: String::new(),
            },
            TestJsonEntry {
                file: "x.mg".into(),
                name: "bad\nline".into(),
                status: "fail",
                duration_ms: 2.5,
                error: "assert failed: \"x\"\nnext".into(),
            },
            TestJsonEntry {
                file: "x.mg".into(),
                name: "hang".into(),
                status: "timeout",
                duration_ms: 150.1,
                error: "timed out after 150 ms".into(),
            },
        ];
        let json = format_test_json(1, 1, 1, 153.85, &entries);
        assert_eq!(
            json,
            r#"{"passed":1,"failed":1,"timed_out":1,"duration_ms":153.85,"tests":[{"file":"a/\"b\"\\c.mg","name":"ok \"1\"","status":"pass","duration_ms":1.25,"error":""},{"file":"x.mg","name":"bad\nline","status":"fail","duration_ms":2.50,"error":"assert failed: \"x\"\nnext"},{"file":"x.mg","name":"hang","status":"timeout","duration_ms":150.10,"error":"timed out after 150 ms"}]}"#
        );
    }
}
