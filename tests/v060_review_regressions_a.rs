pub mod common;

use common::Project;
use magic_compiler::{
    ast::{Program, assign_expr_ids},
    check::{self, Diagnostic},
    lexer,
    parser::Parser,
};
use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    process::Command,
    time::Instant,
};

fn parse(src: &str) -> (Program, usize) {
    let mut p = Parser::new(lexer::lex(src).unwrap())
        .parse_program()
        .unwrap();
    let n = assign_expr_ids(&mut p);
    (p, n)
}

fn check_src(src: &str) -> (Vec<Diagnostic>, check::TypeInfo, Program) {
    let (p, n) = parse(src);
    check::check_program(&p, n)
}

fn median_check_ms(src: &str) -> (f64, Vec<f64>) {
    let (p, n) = parse(src);
    let (diags, _, _) = check::check_program(&p, n);
    assert!(diags.is_empty(), "{diags:?}");
    let mut samples = Vec::with_capacity(5);
    for _ in 0..5 {
        let t = Instant::now();
        let (d, _, _) = check::check_program(&p, n);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        assert!(d.is_empty(), "{d:?}");
        samples.push(ms);
    }
    let mut sorted = samples.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    (sorted[sorted.len() / 2], samples)
}

fn make_48_fn_program() -> String {
    let mut src = String::new();
    for i in 1..=47 {
        src.push_str(&format!("fn add{i}(x: i64) -> i64 {{ return x + 1 }}\n"));
    }
    src.push_str("fn main() needs { io } {\nlet mut x = black_box(0)\n");
    for i in 1..=47 {
        src.push_str(&format!("x = add{i}(x)\n"));
    }
    src.push_str("print(x)\n}\n");
    src
}

fn real_clang_path() -> String {
    let path = env::var_os("PATH").unwrap();
    for dir in env::split_paths(&path) {
        let cand = dir.join("clang");
        if cand.is_file() {
            return cand.to_string_lossy().into_owned();
        }
    }
    panic!("clang not found on PATH");
}

#[test]
fn a1_missing_field_def_does_not_hide_channel_hazard() {
    let src = r#"struct Box<T> { x: T }
struct Outer { payload: __mgI03_Box1_6_strbuf }
fn early(c: chan<Outer>) {}
fn install() { let xs: [Box<StrBuf>] = [] }
fn late(c: chan<Outer>) {}
"#;
    let (diags, _, _) = check_src(src);
    assert!(
        diags.iter().any(|d| d.code == "chan_shared_mut" && d.line == 5 && d.func == "late"),
        "expected chan_shared_mut on line 5 in late, got: {diags:?}"
    );
}

#[test]
fn a1_missing_field_def_does_not_hide_linear_hazard() {
    let src = r#"linear struct Box<T> { x: T }
struct Outer { payload: __mgI03_Box1_3_i64 }
fn early(c: Outer) {}
fn install() { let x = Box(x: 1); consume(move x) }
fn late(c: Outer) {}
"#;
    let (diags, _, _) = check_src(src);
    assert!(
        diags.iter().any(|d| d.code == "linear_param_needs_move" && d.line == 5 && d.func == "late"),
        "expected linear_param_needs_move on line 5 in late, got: {diags:?}"
    );
}

#[test]
fn a1_speculative_install_rollback_does_not_poison_type_props() {
    let src = r#"effect Clock { fn now() -> i64 }
linear struct Box<T> { x: T }
struct Outer { payload: __mgI03_Box1_3_i64 }
fn early(c: Outer) {}
fn spec_probe() { let f = |v| Box(x: 1) }
fn mid(c: Outer) {}
fn install() { let x = Box(x: 1); consume(move x) }
fn late(c: Outer) {}
"#;
    let (diags, _, _) = check_src(src);
    assert!(
        !diags.iter().any(|d| d.code == "linear_param_needs_move" && d.func == "early"),
        "early should not see rolled-back or later install: {diags:?}"
    );
    assert!(
        !diags.iter().any(|d| d.code == "linear_param_needs_move" && d.func == "mid"),
        "mid should not see rolled-back speculative install: {diags:?}"
    );
    assert!(
        diags.iter().any(|d| d.code == "linear_param_needs_move" && d.func == "late"),
        "late must see linear hazard after real install: {diags:?}"
    );
}

#[test]
fn a2_probe_does_not_copy_live_bindings_linear_scaling() {
    let make_src = |n: usize, annotated: bool| {
        let mut s = String::from("fn one() -> i64 { return 1 }\nfn work() {\n");
        for i in 0..n {
            if annotated {
                s.push_str(&format!("let x{i}: [i64] = [one()]\n"));
            } else {
                s.push_str(&format!("let x{i} = [one()]\n"));
            }
        }
        s.push_str("}\n");
        s
    };

    let (m500, s500) = median_check_ms(&make_src(500, false));
    let (m1000, s1000) = median_check_ms(&make_src(1000, false));
    let (m2000, s2000) = median_check_ms(&make_src(2000, false));
    let (c500, _) = median_check_ms(&make_src(500, true));
    let (c1000, _) = median_check_ms(&make_src(1000, true));
    let (c2000, _) = median_check_ms(&make_src(2000, true));
    eprintln!(
        "A2 one-scope inferred medians ms: 500={m500:.3} ({s500:.3?}), 1000={m1000:.3} ({s1000:.3?}), 2000={m2000:.3} ({s2000:.3?}); annotated: 500={c500:.3}, 1000={c1000:.3}, 2000={c2000:.3}"
    );
    let overhead_2000 = m2000 / c2000.max(0.1);
    assert!(
        overhead_2000 < 3.0,
        "A2 inferred/annotated overhead at 2000 too high ({overhead_2000:.2}x): inferred={m2000:.3}ms annotated={c2000:.3}ms"
    );
    assert!(
        m2000 < 30.0,
        "A2 2000 inferred bindings took {m2000:.3}ms (expected linear, well under 30ms)"
    );

    let mut cb_src = String::from("fn work() -> [i64] {\n");
    for i in 0..1000 {
        cb_src.push_str(&format!("let x{i} = {i}\n"));
    }
    cb_src.push_str("let xs = [1, 2, 3]\nreturn xs.map(|v| v + x999)\n}\n");
    let (cb_ms, _) = median_check_ms(&cb_src);
    eprintln!("A2 callback with 1000 live bindings ms: {cb_ms:.3}");
    assert!(cb_ms < 25.0, "callback with 1000 bindings took {cb_ms:.3}ms");
}

#[test]
fn a2_callback_linear_and_refinement_semantics_preserved() {
    let bad_move = r#"linear struct Token { id: i64 }
fn eat(move t: Token) -> i64 {
    let id = t.id
    consume(move t)
    return id
}
fn work() {
    let t = Token(id: 1)
    let xs = [1, 2]
    let ys = xs.map(|v| eat(move t) + v)
}
"#;
    let (diags, _, _) = check_src(bad_move);
    assert!(
        diags.iter().any(|d| d.code == "linear_moved_in_callback"),
        "expected linear_moved_in_callback, got: {diags:?}"
    );

    let good_refine = r#"fn add_to(mut out: [i64], v: i64) -> i64 {
    out.push(v)
    return v + 1
}
fn work() -> [i64] {
    let mut out = []
    let xs = [1, 2, 3]
    let ys = xs.map(|v| add_to(mut out, v))
    return out
}
"#;
    let (diags, _, _) = check_src(good_refine);
    assert!(diags.is_empty(), "expected clean refinement in callback, got: {diags:?}");
}

#[test]
fn a3_effect_probe_does_not_copy_systems_linear_scaling() {
    let make_src = |n: usize, annotated: bool| {
        let mut s = String::from("effect Clock { fn now() -> i64 }\n");
        for i in 0..n {
            if annotated {
                s.push_str(&format!("fn work{i}() needs {{ Clock }} {{ let x: [i64] = [Clock.now()] }}\n"));
            } else {
                s.push_str(&format!("fn work{i}() needs {{ Clock }} {{ let x = [Clock.now()] }}\n"));
            }
        }
        s
    };

    let (m500, s500) = median_check_ms(&make_src(500, false));
    let (m1000, s1000) = median_check_ms(&make_src(1000, false));
    let (m2000, s2000) = median_check_ms(&make_src(2000, false));
    let (c500, _) = median_check_ms(&make_src(500, true));
    let (c1000, _) = median_check_ms(&make_src(1000, true));
    let (c2000, _) = median_check_ms(&make_src(2000, true));
    eprintln!(
        "A3 effect-probe inferred medians ms: 500={m500:.3} ({s500:.3?}), 1000={m1000:.3} ({s1000:.3?}), 2000={m2000:.3} ({s2000:.3?}); annotated: 500={c500:.3}, 1000={c1000:.3}, 2000={c2000:.3}"
    );
    let overhead_2000 = m2000 / c2000.max(0.1);
    assert!(
        overhead_2000 < 3.0,
        "A3 inferred/annotated overhead at 2000 too high ({overhead_2000:.2}x): inferred={m2000:.3}ms annotated={c2000:.3}ms"
    );
    assert!(
        m2000 < 60.0,
        "A3 2000 effect-probed functions took {m2000:.3}ms (expected linear)"
    );
}

#[test]
fn a4_empty_link_and_compile_outputs_rejected_and_preserve_target() {
    let real_clang = real_clang_path();
    let main_src = make_48_fn_program();

    let p_link = Project::new("a4_empty_link");
    p_link.write("main.mg", &main_src);
    p_link.write("app", "previous-good-app\n");
    p_link.write(
        "clang",
        &format!(
            "#!/bin/sh\nprev=\nout=\nfor arg in \"$@\"; do\n  if [ \"$arg\" = -c ]; then exec \"{real_clang}\" \"$@\"; fi\n  if [ \"$prev\" = -o ]; then out=$arg; fi\n  prev=$arg\ndone\nif [ -n \"$out\" ]; then : >\"$out\"; exit 0; fi\nexec \"{real_clang}\" \"$@\"\n"
        ),
    );
    fs::set_permissions(p_link.0.join("clang"), fs::Permissions::from_mode(0o755)).unwrap();

    let path = env::var_os("PATH").unwrap();
    let wrapped =
        env::join_paths(std::iter::once(p_link.0.clone()).chain(env::split_paths(&path))).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_magic"))
        .current_dir(&p_link.0)
        .args(["build", "--dev", "main.mg", "-o", "app"])
        .env("PATH", &wrapped)
        .env("XDG_CACHE_HOME", p_link.0.join("cache"))
        .env("MAGIC_CC_SINGLE_TU", "0")
        .env("MAGIC_CC_ARCH", "none")
        .env_remove("MAGIC_NO_CACHE")
        .env_remove("MAGIC_CC_FLAGS")
        .output()
        .unwrap();
    assert!(!out.status.success(), "empty link output must fail build: {out:?}");
    assert_eq!(
        fs::read_to_string(p_link.0.join("app")).unwrap(),
        "previous-good-app\n",
        "prior target executable must remain untouched"
    );
    let cache_dir = p_link.0.join("cache").join("magic").join("build");
    if cache_dir.exists() {
        for entry in fs::read_dir(&cache_dir).unwrap() {
            let entry = entry.unwrap();
            if entry.path().extension().and_then(|e| e.to_str()) == Some("bin") {
                assert!(
                    entry.metadata().unwrap().len() > 0,
                    "zero-byte binary must not be cached: {:?}",
                    entry.path()
                );
            }
        }
    }

    let p_obj = Project::new("a4_empty_obj");
    p_obj.write("main.mg", &main_src);
    p_obj.write("app", "previous-good-app\n");
    p_obj.write(
        "clang",
        &format!(
            "#!/bin/sh\nis_c=0\nprev=\nout=\nfor arg in \"$@\"; do\n  if [ \"$arg\" = -c ]; then is_c=1; fi\n  if [ \"$prev\" = -o ]; then out=$arg; fi\n  prev=$arg\ndone\nif [ \"$is_c\" = 1 ] && [ -n \"$out\" ]; then : >\"$out\"; exit 0; fi\nexec \"{real_clang}\" \"$@\"\n"
        ),
    );
    fs::set_permissions(p_obj.0.join("clang"), fs::Permissions::from_mode(0o755)).unwrap();

    let wrapped_obj =
        env::join_paths(std::iter::once(p_obj.0.clone()).chain(env::split_paths(&path))).unwrap();
    let out_obj = Command::new(env!("CARGO_BIN_EXE_magic"))
        .current_dir(&p_obj.0)
        .args(["build", "--dev", "main.mg", "-o", "app"])
        .env("PATH", &wrapped_obj)
        .env("XDG_CACHE_HOME", p_obj.0.join("cache"))
        .env("MAGIC_CC_SINGLE_TU", "0")
        .env("MAGIC_CC_ARCH", "none")
        .env_remove("MAGIC_NO_CACHE")
        .env_remove("MAGIC_CC_FLAGS")
        .output()
        .unwrap();
    assert!(!out_obj.status.success(), "empty compile output must fail build: {out_obj:?}");
    assert_eq!(
        fs::read_to_string(p_obj.0.join("app")).unwrap(),
        "previous-good-app\n",
        "prior target executable must remain untouched after empty compile"
    );
    let obj_cache_dir = p_obj.0.join("cache").join("magic").join("build").join("obj");
    if obj_cache_dir.exists() {
        for entry in fs::read_dir(&obj_cache_dir).unwrap() {
            let entry = entry.unwrap();
            assert!(
                entry.metadata().unwrap().len() > 0,
                "zero-byte object must not be cached: {:?}",
                entry.path()
            );
        }
    }

    let out_single = Command::new(env!("CARGO_BIN_EXE_magic"))
        .current_dir(&p_link.0)
        .args(["build", "--dev", "main.mg", "-o", "app"])
        .env("PATH", &wrapped)
        .env("XDG_CACHE_HOME", p_link.0.join("cache_single"))
        .env("MAGIC_CC_SINGLE_TU", "1")
        .env("MAGIC_CC_ARCH", "none")
        .env_remove("MAGIC_NO_CACHE")
        .env_remove("MAGIC_CC_FLAGS")
        .output()
        .unwrap();
    assert!(!out_single.status.success(), "empty single-TU output must fail build: {out_single:?}");
    assert_eq!(
        fs::read_to_string(p_link.0.join("app")).unwrap(),
        "previous-good-app\n"
    );
}

#[test]
fn a5_method_collision_rollback_preserves_existing_method() {
    let src = r#"effect Clock { fn now() -> i64 }
struct Box<T> { x: T }
impl<T> Box<T> { fn get(self) -> T { return self.x } }
impl __mgI03_Box1_3_i64 { fn get() -> bool { return missing } }
fn bad() { let f = |v| Box(x: 1) }
"#;
    let (diags, _, _) = check_src(src);
    assert!(
        diags.iter().any(|d| d.code == "unbound_name" && d.line == 4 && d.message.contains("missing")),
        "expected unbound_name for missing on line 4 after probe rollback, got: {diags:?}"
    );
}

#[test]
fn a6_sharded_dev_forwards_profile_flags_matching_single_tu() {
    let p = Project::new("a6_profile_flags");
    p.write("main.mg", &make_48_fn_program());

    for single in ["1", "0"] {
        let bin = p.0.join(format!("profile_{single}"));
        let prof = p.0.join(format!("run_{single}.profraw"));
        let build = Command::new(env!("CARGO_BIN_EXE_magic"))
            .current_dir(&p.0)
            .args(["build", "--dev", "main.mg", "-o"])
            .arg(&bin)
            .env("MAGIC_NO_CACHE", "1")
            .env("MAGIC_CC_SINGLE_TU", single)
            .env("MAGIC_CC_FLAGS", "-fprofile-instr-generate")
            .env("MAGIC_CC_ARCH", "none")
            .output()
            .unwrap();
        assert!(build.status.success(), "build failed for single={single}: {build:?}");

        let run = Command::new(&bin)
            .current_dir(&p.0)
            .env("LLVM_PROFILE_FILE", &prof)
            .output()
            .unwrap();
        assert!(run.status.success(), "run failed for single={single}: {run:?}");
        assert_eq!(run.stdout, b"47\n");
        let len = fs::metadata(&prof)
            .unwrap_or_else(|e| panic!("missing profile for single={single}: {e}"))
            .len();
        assert!(len > 0, "empty profile for single={single}");
    }
}

#[test]
fn a7_enum_specialization_order_is_deterministic() {
    let src = r#"struct Box<T> { x: T }
impl<T> Box<T> { fn get(self) -> T { return self.x } }
enum A { A1(Box<i64>) }
enum B { B1(Box<bool>) }
"#;
    let (_, _, first) = check_src(src);
    let first_structs: Vec<String> = first.structs.iter().map(|s| s.name.clone()).collect();
    let first_impls: Vec<String> = first.impls.iter().map(|i| i.struct_name.clone()).collect();
    assert_eq!(
        first_structs,
        vec!["__mgI03_Box1_3_i64".to_string(), "__mgI03_Box1_4_bool".to_string()]
    );
    assert_eq!(first_impls, first_structs);
    for _ in 0..20 {
        let (diags, _, concrete) = check_src(src);
        assert!(diags.is_empty(), "{diags:?}");
        let structs: Vec<String> = concrete.structs.iter().map(|s| s.name.clone()).collect();
        let impls: Vec<String> = concrete.impls.iter().map(|i| i.struct_name.clone()).collect();
        assert_eq!(structs, first_structs);
        assert_eq!(impls, first_impls);
    }
}

#[test]
fn a8_generic_static_method_library_and_systems_lookups() {
    let src = r#"effect Log { fn emit(msg: str) }
struct Console { tag: i64 }
impl Log for Console {
    fn emit(self, msg: str) needs { io } { print(msg) }
}
linear struct Guard<T> { val: T }
drop Guard(move g) needs { io } {
    consume(move g)
}
struct Box<T> { x: T }
impl<T> Box<T> {
    fn make(x: T) -> Box<T> { return Box(x: x) }
    fn get(self) -> T { return self.x }
}
fn work() needs { io } {
    let b = Box.make(42)
    let ok = str_contains("hello world", "world")
    let n = str_to_int("123")
    let joined = str_join(["a", "b"], ",")
    handle Log with Console(tag: 0) {
        Log.emit(joined)
        scoped let g = Guard(val: b.get() + n)
        if ok {
            print(g.val)
        }
    }
}
"#;
    let (diags, _, _) = check_src(src);
    assert!(diags.is_empty(), "{diags:?}");

    let missing_cap = r#"effect Log { fn emit(msg: str) }
struct Console { tag: i64 }
impl Log for Console {
    fn emit(self, msg: str) needs { io } { print(msg) }
}
linear struct Guard { val: i64 }
drop Guard(move g) needs { io } {
    consume(move g)
}
fn bad_handle() {
    handle Log with Console(tag: 0) {
        Log.emit("hi")
    }
}
fn bad_scoped() {
    scoped let g = Guard(val: 1)
}
"#;
    let (diags, _, _) = check_src(missing_cap);
    assert!(
        diags.iter().any(|d| d.code == "missing_capability" && d.func == "bad_handle"),
        "expected missing_capability in bad_handle: {diags:?}"
    );
    assert!(
        diags.iter().any(|d| d.code == "missing_capability" && d.func == "bad_scoped"),
        "expected missing_capability in bad_scoped: {diags:?}"
    );
}

#[test]
fn concrete_impl_materialization_preserves_referenced_generic_impl() {
    let src = r#"struct Box<T> { x: T }
impl<T> Box<T> { fn get(self) -> T { return self.x } }
struct S { val: i64 }
impl S { fn read(self, b: Box<i64>) -> i64 { return b.get() } }
"#;
    let (diags, _, concrete) = check_src(src);
    assert!(diags.is_empty(), "{diags:?}");
    let impl_structs: Vec<&str> = concrete.impls.iter().map(|i| i.struct_name.as_str()).collect();
    assert_eq!(impl_structs, vec!["S", "__mgI03_Box1_3_i64"]);
}

fn find_files_recursive(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if let Ok(meta) = fs::symlink_metadata(&p) {
                if meta.file_type().is_dir() {
                    find_files_recursive(&p, out);
                } else {
                    out.push(p);
                }
            }
        }
    }
}

#[test]
fn a4a_empty_vendor_object_rejected_and_preserves_working_library() {
    let real_clang = real_clang_path();
    let p = Project::new("a4a_vendor_empty");
    p.write(
        "lib.mg",
        "fn total(text: str) -> i64 {\n    return json_decode<[i64]>(text).unwrap_or([]).len()\n}\n",
    );
    p.write("host.c", "int main(void) { return 0; }\n");

    let good_build = Command::new(env!("CARGO_BIN_EXE_magic"))
        .current_dir(&p.0)
        .args(["build", "--lib", "lib.mg", "-o", "lib.o"])
        .env("XDG_CACHE_HOME", p.0.join("good_cache"))
        .env("MAGIC_CC_ARCH", "none")
        .env_remove("MAGIC_NO_CACHE")
        .env_remove("MAGIC_CC_FLAGS")
        .output()
        .unwrap();
    assert!(good_build.status.success(), "initial good lib build failed: {good_build:?}");
    let good_bytes = fs::read(p.0.join("lib.o")).unwrap();
    assert!(!good_bytes.is_empty());

    let host_link_good = Command::new(&real_clang)
        .current_dir(&p.0)
        .args(["host.c", "lib.o", "-lm", "-lpthread", "-o", "host_good"])
        .output()
        .unwrap();
    assert!(host_link_good.status.success(), "initial host link failed: {host_link_good:?}");

    p.write(
        "clang",
        &format!(
            "#!/bin/sh\nvendor=0\nprev=\nout=\nfor a in \"$@\"; do\n  case \"$a\" in *yyjson.c) vendor=1 ;; esac\n  if [ \"$prev\" = -o ]; then out=$a; fi\n  prev=$a\ndone\nif [ \"$vendor\" = 1 ] && [ -n \"$out\" ]; then : >\"$out\"; exit 0; fi\nexec \"{real_clang}\" \"$@\"\n"
        ),
    );
    fs::set_permissions(p.0.join("clang"), fs::Permissions::from_mode(0o755)).unwrap();

    let path = env::var_os("PATH").unwrap();
    let wrapped =
        env::join_paths(std::iter::once(p.0.clone()).chain(env::split_paths(&path))).unwrap();

    let fault_cache = p.0.join("fault_cache");
    let out_cached = Command::new(env!("CARGO_BIN_EXE_magic"))
        .current_dir(&p.0)
        .args(["build", "--lib", "lib.mg", "-o", "lib.o"])
        .env("PATH", &wrapped)
        .env("XDG_CACHE_HOME", &fault_cache)
        .env("MAGIC_CC_ARCH", "none")
        .env_remove("MAGIC_NO_CACHE")
        .env_remove("MAGIC_CC_FLAGS")
        .output()
        .unwrap();
    assert!(!out_cached.status.success(), "empty vendor object (cached) must fail build: {out_cached:?}");
    assert_eq!(fs::read(p.0.join("lib.o")).unwrap(), good_bytes, "prior lib.o must be preserved (cached)");
    let host_link_after_cached = Command::new(&real_clang)
        .current_dir(&p.0)
        .args(["host.c", "lib.o", "-lm", "-lpthread", "-o", "host_after_cached"])
        .output()
        .unwrap();
    assert!(host_link_after_cached.status.success(), "preserved lib.o must still link (cached): {host_link_after_cached:?}");
    let mut cached_files = Vec::new();
    find_files_recursive(&fault_cache, &mut cached_files);
    for f in &cached_files {
        let fname = f.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if fname.starts_with("vendor-") && fname.ends_with(".o") {
            let meta = fs::symlink_metadata(f).unwrap();
            assert!(
                meta.file_type().is_file() && meta.len() > 0,
                "invalid cached vendor object must not exist: {:?}",
                f
            );
        }
    }

    let out_nocache = Command::new(env!("CARGO_BIN_EXE_magic"))
        .current_dir(&p.0)
        .args(["build", "--lib", "lib.mg", "-o", "lib.o"])
        .env("PATH", &wrapped)
        .env("MAGIC_NO_CACHE", "1")
        .env("MAGIC_CC_ARCH", "none")
        .env_remove("MAGIC_CC_FLAGS")
        .output()
        .unwrap();
    assert!(!out_nocache.status.success(), "empty vendor object (uncached) must fail build: {out_nocache:?}");
    assert_eq!(fs::read(p.0.join("lib.o")).unwrap(), good_bytes, "prior lib.o must be preserved (uncached)");
    let host_link_after_nocache = Command::new(&real_clang)
        .current_dir(&p.0)
        .args(["host.c", "lib.o", "-lm", "-lpthread", "-o", "host_after_nocache"])
        .output()
        .unwrap();
    assert!(host_link_after_nocache.status.success(), "preserved lib.o must still link (uncached): {host_link_after_nocache:?}");
}

#[test]
fn a4b_symlink_linker_output_rejected_and_preserves_target() {
    let real_clang = real_clang_path();
    let p = Project::new("a4b_symlink_link");
    p.write("main.mg", &make_48_fn_program());
    p.write("app", "previous-good-app\n");
    p.write(
        "clang",
        &format!(
            "#!/bin/sh\nprev=\nout=\nfor a in \"$@\"; do\n  if [ \"$a\" = -c ]; then exec \"{real_clang}\" \"$@\"; fi\n  if [ \"$prev\" = -o ]; then out=$a; fi\n  prev=$a\ndone\nif [ -z \"$out\" ]; then exec \"{real_clang}\" \"$@\"; fi\n\"{real_clang}\" \"$@\" || exit 1\nreal=$(dirname \"$1\")/linked-app\nmv \"$out\" \"$real\" && ln -s \"$real\" \"$out\"\n"
        ),
    );
    fs::set_permissions(p.0.join("clang"), fs::Permissions::from_mode(0o755)).unwrap();

    let path = env::var_os("PATH").unwrap();
    let wrapped =
        env::join_paths(std::iter::once(p.0.clone()).chain(env::split_paths(&path))).unwrap();

    let out_nocache = Command::new(env!("CARGO_BIN_EXE_magic"))
        .current_dir(&p.0)
        .args(["build", "--dev", "main.mg", "-o", "app"])
        .env("PATH", &wrapped)
        .env("MAGIC_NO_CACHE", "1")
        .env("MAGIC_CC_SINGLE_TU", "0")
        .env("MAGIC_CC_ARCH", "none")
        .env_remove("MAGIC_CC_FLAGS")
        .output()
        .unwrap();
    assert!(!out_nocache.status.success(), "symlink linker output (uncached) must fail build: {out_nocache:?}");
    let app_path = p.0.join("app");
    let app_meta = fs::symlink_metadata(&app_path).unwrap();
    assert!(!app_meta.file_type().is_symlink(), "target app must not become a symlink");
    assert_eq!(fs::read_to_string(&app_path).unwrap(), "previous-good-app\n");

    let cache_dir = p.0.join("cache");
    let out_cached = Command::new(env!("CARGO_BIN_EXE_magic"))
        .current_dir(&p.0)
        .args(["build", "--dev", "main.mg", "-o", "app"])
        .env("PATH", &wrapped)
        .env("XDG_CACHE_HOME", &cache_dir)
        .env("MAGIC_CC_SINGLE_TU", "0")
        .env("MAGIC_CC_ARCH", "none")
        .env_remove("MAGIC_NO_CACHE")
        .env_remove("MAGIC_CC_FLAGS")
        .output()
        .unwrap();
    assert!(!out_cached.status.success(), "symlink linker output (cached) must fail build: {out_cached:?}");
    let app_meta2 = fs::symlink_metadata(&app_path).unwrap();
    assert!(!app_meta2.file_type().is_symlink(), "target app must not become a symlink (cached)");
    assert_eq!(fs::read_to_string(&app_path).unwrap(), "previous-good-app\n");
    let mut cached_files = Vec::new();
    find_files_recursive(&cache_dir, &mut cached_files);
    for f in &cached_files {
        if f.extension().and_then(|e| e.to_str()) == Some("bin") {
            let m = fs::symlink_metadata(f).unwrap();
            assert!(!m.file_type().is_symlink(), "symlink binary must not be cached: {:?}", f);
        }
    }
}

#[test]
fn a2_control_flow_probes_scale_linearly_and_preserve_semantics() {
    let make_cond = |n: usize, annotated: bool| {
        let mut s = String::from("fn one() -> i64 { return 1 }\nfn work() {\n");
        for i in 0..n {
            if annotated {
                s.push_str(&format!("let x{i}: [i64] = [if true {{ one() }} else {{ one() }}]\n"));
            } else {
                s.push_str(&format!("let x{i} = [if true {{ one() }} else {{ one() }}]\n"));
            }
        }
        s.push_str("}\n");
        s
    };
    let (m500, s500) = median_check_ms(&make_cond(500, false));
    let (m1000, s1000) = median_check_ms(&make_cond(1000, false));
    let (m2000, s2000) = median_check_ms(&make_cond(2000, false));
    let (c500, _) = median_check_ms(&make_cond(500, true));
    let (c1000, _) = median_check_ms(&make_cond(1000, true));
    let (c2000, _) = median_check_ms(&make_cond(2000, true));
    eprintln!(
        "A2 conditional.mg medians ms: inferred 500={m500:.3} ({s500:.3?}), 1000={m1000:.3} ({s1000:.3?}), 2000={m2000:.3} ({s2000:.3?}); annotated 500={c500:.3}, 1000={c1000:.3}, 2000={c2000:.3}"
    );
    assert!(m2000 < 50.0, "conditional.mg 2000 inferred took {m2000:.3}ms (expected linear)");
    assert!(c2000 < 50.0, "conditional.mg 2000 annotated took {c2000:.3}ms (expected linear)");
    let cond_growth = m2000 / m500.max(0.1);
    assert!(cond_growth < 8.0, "conditional.mg 2000/500 ratio too high ({cond_growth:.2}x): {m500:.3}ms -> {m2000:.3}ms");

    let make_sc = |n: usize| {
        let mut s = String::from("fn work() {\n");
        for i in 0..n {
            s.push_str(&format!("let x{i} = [true and false]\n"));
        }
        s.push_str("}\n");
        s
    };
    let (sc500, _) = median_check_ms(&make_sc(500));
    let (sc2000, _) = median_check_ms(&make_sc(2000));
    eprintln!("A2 short-circuit medians ms: 500={sc500:.3}, 2000={sc2000:.3}");
    assert!(sc2000 < 50.0, "short-circuit 2000 took {sc2000:.3}ms");
    assert!(sc2000 / sc500.max(0.1) < 8.0, "short-circuit superlinear: {sc500:.3}ms -> {sc2000:.3}ms");

    let make_match = |n: usize| {
        let mut s = String::from("fn one() -> i64 { return 1 }\nfn work() {\n");
        for i in 0..n {
            s.push_str(&format!("let x{i} = [match true {{ true => one(), false => one() }}]\n"));
        }
        s.push_str("}\n");
        s
    };
    let (ma500, _) = median_check_ms(&make_match(500));
    let (ma2000, _) = median_check_ms(&make_match(2000));
    eprintln!("A2 match medians ms: 500={ma500:.3}, 2000={ma2000:.3}");
    assert!(ma2000 < 50.0, "match 2000 took {ma2000:.3}ms");
    assert!(ma2000 / ma500.max(0.1) < 8.0, "match superlinear: {ma500:.3}ms -> {ma2000:.3}ms");

    let make_unwrap = |n: usize| {
        let mut s = String::from("fn one() -> i64 { return 1 }\nfn work() {\n");
        for i in 0..n {
            s.push_str(&format!("let x{i} = [Some(one()).unwrap_or(one())]\n"));
        }
        s.push_str("}\n");
        s
    };
    let (uw500, _) = median_check_ms(&make_unwrap(500));
    let (uw2000, _) = median_check_ms(&make_unwrap(2000));
    eprintln!("A2 unwrap_or medians ms: 500={uw500:.3}, 2000={uw2000:.3}");
    assert!(uw2000 < 50.0, "unwrap_or 2000 took {uw2000:.3}ms");
    assert!(uw2000 / uw500.max(0.1) < 8.0, "unwrap_or superlinear: {uw500:.3}ms -> {uw2000:.3}ms");

    let bad_if_expr = r#"linear struct Tok { id: i64 }
fn eat(move t: Tok) -> i64 { let id = t.id; consume(move t); return id }
fn work(b: bool) -> i64 {
    let t = Tok(id: 1)
    return if b { eat(move t) } else { 0 }
}
"#;
    let (diags, _, _) = check_src(bad_if_expr);
    assert!(diags.iter().any(|d| d.code == "linear_branch_mismatch"), "{diags:?}");

    let good_if_expr = r#"linear struct Tok { id: i64 }
fn eat(move t: Tok) -> i64 { let id = t.id; consume(move t); return id }
fn work(b: bool) -> i64 {
    let t = Tok(id: 1)
    return if b { eat(move t) } else { eat(move t) + 1 }
}
"#;
    let (diags, _, _) = check_src(good_if_expr);
    assert!(diags.is_empty(), "{diags:?}");

    let bad_short_circuit = r#"linear struct Tok { id: i64 }
fn eat(move t: Tok) -> bool { consume(move t); return true }
fn work(b: bool) -> bool {
    let t = Tok(id: 1)
    return b and eat(move t)
}
"#;
    let (diags, _, _) = check_src(bad_short_circuit);
    assert!(diags.iter().any(|d| d.code == "linear_branch_mismatch"), "{diags:?}");

    let bad_unwrap = r#"linear struct Tok { id: i64 }
fn eat(move t: Tok) -> i64 { let id = t.id; consume(move t); return id }
fn work(o: Option<i64>) -> i64 {
    let t = Tok(id: 1)
    return o.unwrap_or(eat(move t))
}
"#;
    let (diags, _, _) = check_src(bad_unwrap);
    assert!(diags.iter().any(|d| d.code == "linear_branch_mismatch"), "{diags:?}");

    let bad_match_expr = r#"linear struct Tok { id: i64 }
fn eat(move t: Tok) -> i64 { let id = t.id; consume(move t); return id }
fn work(o: Option<i64>) -> i64 {
    let t = Tok(id: 1)
    return match o {
        Option.Some(v) => eat(move t) + v
        Option.None => 0
    }
}
"#;
    let (diags, _, _) = check_src(bad_match_expr);
    assert!(diags.iter().any(|d| d.code == "linear_branch_mismatch"), "{diags:?}");

    let good_match_expr = r#"linear struct Tok { id: i64 }
fn eat(move t: Tok) -> i64 { let id = t.id; consume(move t); return id }
fn work(o: Option<i64>) -> i64 {
    let t = Tok(id: 1)
    return match o {
        Option.Some(v) => eat(move t) + v
        Option.None => eat(move t)
    }
}
"#;
    let (diags, _, _) = check_src(good_match_expr);
    assert!(diags.is_empty(), "{diags:?}");

    let good_refinements = r#"fn push_and_true(mut xs: [i64], v: i64) -> bool {
    xs.push(v)
    return true
}
fn push_and_val(mut xs: [i64], v: i64) -> i64 {
    xs.push(v)
    return v
}
fn work(b: bool, o: Option<i64>) -> ([i64], [i64], [i64], [i64]) {
    let mut a = []
    if b { a.push(1) } else {}
    let mut c = []
    let _sc = b and push_and_true(mut c, 2)
    let mut d = []
    let _uw = o.unwrap_or(push_and_val(mut d, 3))
    let mut e = []
    let _m = match o {
        Option.Some(v) => push_and_val(mut e, v)
        Option.None => 0
    }
    return (a, c, d, e)
}
"#;
    let (diags, _, _) = check_src(good_refinements);
    assert!(diags.is_empty(), "expected branch refinements to propagate cleanly: {diags:?}");

    let shadow_outer_linear = r#"linear struct Tok { id: i64 }
fn work(b: bool) {
    let t = Tok(id: 1)
    if b {
        let t = 42
        let _ = t
    }
}
"#;
    let (diags, _, _) = check_src(shadow_outer_linear);
    assert!(diags.iter().any(|d| d.code == "linear_not_consumed"), "outer linear obligation must survive inner shadow: {diags:?}");
}

#[test]
fn a2_shadowed_loop_break_preserves_linear_obligation() {
    let cases_must_fail = [
        (
            "while_shadow_break",
            r#"linear struct Tok { id: i64 }
fn work(b: bool) {
    let mut slot = None
    while b {
        slot = Some(Tok(id: 1))
        let slot = 0
        break
    }
}
"#,
        ),
        (
            "while_let_shadow_break",
            r#"linear struct Tok { id: i64 }
fn work(x: Option<i64>) {
    let mut slot = None
    while let Some(_) = x {
        slot = Some(Tok(id: 1))
        let slot = 0
        break
    }
}
"#,
        ),
        (
            "for_range_shadow_break",
            r#"linear struct Tok { id: i64 }
fn work() {
    let mut slot = None
    for i in 0..3 {
        slot = Some(Tok(id: i))
        let slot = 0
        break
    }
}
"#,
        ),
        (
            "for_list_shadow_break",
            r#"linear struct Tok { id: i64 }
fn work(xs: [i64]) {
    let mut slot = None
    for x in xs {
        slot = Some(Tok(id: x))
        let slot = 0
        break
    }
}
"#,
        ),
        (
            "tuple_shadow_break",
            r#"linear struct Tok { id: i64 }
fn work(b: bool) {
    let mut pair = (0, None)
    while b {
        pair = (1, Some(Tok(id: 1)))
        let pair = 0
        break
    }
}
"#,
        ),
        (
            "two_breaks_shadow_first",
            r#"linear struct Tok { id: i64 }
fn work(a: bool, b: bool) {
    let mut slot = None
    while a {
        slot = Some(Tok(id: 1))
        if b {
            let slot = 0
            break
        }
        break
    }
}
"#,
        ),
        (
            "unshadowed_control",
            r#"linear struct Tok { id: i64 }
fn work(b: bool) {
    let mut slot = None
    while b {
        slot = Some(Tok(id: 1))
        break
    }
}
"#,
        ),
    ];

    for (label, src) in cases_must_fail {
        let (diags, _, _) = check_src(src);
        assert!(
            diags.len() == 1 && diags[0].code == "linear_not_consumed",
            "{label}: expected only linear_not_consumed, got {diags:?}"
        );
    }

    let consumed_control = r#"linear struct Tok { id: i64 }
fn work(b: bool) {
    let mut slot = None
    while b {
        slot = Some(Tok(id: 1))
        let slot = 0
        let _ = slot
        break
    }
    match slot {
        Option.Some(t) => consume(move t)
        Option.None => {}
    }
}
"#;
    let (diags, _, _) = check_src(consumed_control);
    assert!(diags.is_empty(), "consumed_control must pass cleanly: {diags:?}");
}
