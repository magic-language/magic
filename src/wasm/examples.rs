use super::*;

impl FuncEmitter<'_> {
    pub(super) fn emit_test_op(&mut self, name: &str, args: &[MirExpr]) {
        emit_i64_const(&mut self.code, STACK_TOP as i64);
        let helper = match name {
            "now_ms" => "test_time",
            "advance_clock" => {
                self.emit_expr(&args[0]);
                "test_advance"
            }
            "print" | "host_log" => {
                self.emit_text(args, true);
                "test_print"
            }
            "captured_output" => "test_output",
            _ => unreachable!(),
        };
        self.library_call(helper);
    }
}

#[test]
fn example_tests() {
    let output = std::env::var_os("MAGIC_EXAMPLE_MODULES").map(std::path::PathBuf::from);
    let mut passed = 0;
    let mut pending = 0;
    let mut sources: Vec<_> = fs::read_dir("tests/fixtures").unwrap().map(|f| f.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "mg")).collect();
    if let Some(dir) = &output {
        sources.extend(fs::read_dir(dir).unwrap().map(|f| f.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "mg")));
    }
    sources.sort();
    for path in sources {
        let file = path.to_str().unwrap();
        let mut prog = crate::parse_file(file).unwrap();
        if prog.tests.is_empty() {
            continue;
        }
        let count = crate::ast::assign_expr_ids(&mut prog);
        let (diags, info, concrete) = crate::check::check_program(&prog, count);
        assert!(diags.is_empty(), "{file} failed checking");
        let mut mir = crate::mir::lower_program(&concrete, &info);
        assert!(crate::mir_regions::check(&mir).is_empty(), "{file} failed region checking");
        for test in std::mem::take(&mut mir.tests) {
            let label = format!("{file}:{} {}", test.line, test.name);
            let entry = "magic.test";
            mir.funcs.push(MirFunc {
                name: entry.into(),
                is_priv: false,
                extern_c: None,
                source_file: None,
                line: test.line,
                params: Vec::new(),
                locals: test.locals,
                growing_elements: test.growing_elements,
                ret: Type::Void,
                body: test.body,
                needs: Vec::new(),
            });
            let module = emit_wasm_bytes(&mir, Some(100_000_000), 64, Some(entry));
            mir.funcs.pop();
            match module {
                Ok((bytes, ..)) => {
                    if let Some(dir) = &output {
                        let name = path.file_stem().unwrap().to_str().unwrap();
                        fs::write(dir.join(format!("{name}-{}.wasm", test.line)), bytes).unwrap();
                    }
                    if path.starts_with("tests/fixtures") {
                        passed += 1;
                    }
                }
                Err(error) if file == "tests/fixtures/disk_wal.mg" && error.starts_with("[wasm_capability_denied]") => pending += 1,
                Err(error) => panic!("{label} failed Wasm compilation. {error}"),
            }
        }
    }
    assert_eq!(pending, 1, "Wasm coverage changed for filesystem tests");
    assert!(passed >= 32);
    println!("Compiled {passed} Magic fixture tests to Wasm. One still requires the VM.");
}

#[test]
fn wasm_json_f64_exact_and_list_sum_and_entry_diagnostic() {
    let compile_src = |src: &str| -> Result<Vec<u8>, String> {
        let tokens = crate::lexer::lex(src)?;
        let mut prog = crate::parser::Parser::new(tokens).parse_program()?;
        let count = crate::ast::assign_expr_ids(&mut prog);
        let (diags, info, concrete) = crate::check::check_program(&prog, count);
        if !diags.is_empty() {
            return Err(format!("check failed: {:?}", diags));
        }
        let mir = crate::mir::lower_program(&concrete, &info);
        emit_wasm_bytes(&mir, Some(100_000_000), 64, None).map(|(b, ..)| b)
    };

    let timeline_src = r#"
struct Cue { start: f64 }
fn main() -> i64 {
    let mut changed = 0
    for ms in 1000..1200 {
        let cue = Cue(start: f64(ms) / 1000.0)
        let raw = json_encode(cue)
        let restored = match json_decode<Cue>(raw) {
            Ok(v) => v,
            Err(_) => return -1
        }
        if i64(restored.start * 1000.0) != i64(cue.start * 1000.0) {
            changed += 1
        }
    }
    let edges = [
        f64_from_bits(u64(1)),
        f64_from_bits(u64(4503599627370495)),
        f64_from_bits(u64(4503599627370496)),
        1.7976931348623157e308,
        1.0000000000000002,
        -0.0,
        0.1,
        1.066
    ]
    for x in edges {
        let raw = json_encode(Cue(start: x))
        let dec = match json_decode<Cue>(raw) {
            Ok(v) => v.start,
            Err(_) => return -2
        }
        if dec.to_bits() != x.to_bits() {
            changed += 100
        }
    }
    let counts = [12, 20, 5]
    if counts.sum() != 37 or sum(counts) != 37 {
        changed += 1000
    }
    return changed
}
"#;
    let wasm = compile_src(timeline_src).expect("timeline + edges + sum should compile to wasm");
    if let Ok(out) = std::process::Command::new("node")
        .arg("-e")
        .arg("const fs=require('fs');const m=new WebAssembly.Module(fs.readFileSync(0));console.log(String(new WebAssembly.Instance(m).exports.main()));")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            use std::io::Write;
            child.stdin.as_mut().unwrap().write_all(&wasm)?;
            child.wait_with_output()
        })
    {
        assert!(out.status.success(), "node failed: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "0");
    }

    let ineligible_main = r#"
fn helper(x: i64) -> i64 { return x + 1 }
fn main() -> i64 {
    let xs = [1, 2, 3]
    let ys = xs.map(helper)
    return len(ys)
}
"#;
    let err = compile_src(ineligible_main).expect_err("ineligible main must fail wasm build");
    assert!(err.starts_with("[wasm_unsupported]"), "unexpected error: {err}");
}
