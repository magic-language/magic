pub mod common;

use common::{Engine, Project, proof, run};
use magic_compiler::{ast, check, lexer, mir, parser::Parser, prove::prove_program_with_facts};

#[test]
fn repeat_array_len_overflow_fails_proof_and_traps_in_release() {
    let contracted = r#"fn add(x: i64) -> i64 {
    requires x <= 9223372036854775806
    ensures result >= x
    let xs = [7; 4]
    return x + xs.len()
}

fn main() needs { io } {
    print(add(9223372036854775806))
}
"#;
    let report = proof(contracted, "add", false);
    assert!(report.contains("overflow check") && report.contains("z3: sat"), "{report}");

    let mut parsed = Parser::new(lexer::lex(contracted).unwrap()).parse_program().unwrap();
    let n = ast::assign_expr_ids(&mut parsed);
    let (diags, info, prog) = check::check_program(&parsed, n);
    assert!(diags.is_empty(), "{diags:?}");
    let (proofs, facts) = prove_program_with_facts(&prog, &info, false);
    assert!(proofs.iter().any(|p| p.func == "add" && !p.passed), "{proofs:?}");
    assert!(facts.sites.is_empty(), "{facts:?}");
    let mir_prog = mir::lower_program_with_facts(&prog, &info, &facts);
    let add_fn = mir_prog.funcs.iter().find(|f| f.name == "add").unwrap();
    let has_proven_add = format!("{add_fn:?}").contains("Proven");
    assert!(!has_proven_add, "{add_fn:?}");

    let p_bad = Project::new(contracted);
    let build_out = p_bad.cli("build", &["--release", "main.mg", "-o", "app"], 1);
    assert!(String::from_utf8_lossy(&build_out.stderr).contains("proof failed"), "{build_out:?}");
    assert!(!p_bad.0.join("app").exists());

    let runtime = r#"fn add(x: i64) -> i64 {
    let xs = [7; 4]
    return x + xs.len()
}

fn main() needs { io } {
    print(add(black_box(9223372036854775806)))
}
"#;
    let p_run = Project::new(runtime);
    let mut cmd = p_run.prepare(Engine::Release).expect("release build");
    let out = run(&mut cmd, b"");
    assert_eq!(out.status.code(), Some(101), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("overflow"), "{out:?}");
}

#[test]
fn repeat_array_len_is_exact() {
    let ok = r#"fn four() -> i64 {
    ensures result == 4
    let xs = [7; 4]
    return xs.len()
}
"#;
    proof(ok, "four", true);

    let bad = r#"fn one() -> i64 {
    ensures result == 1
    let xs = [7; 4]
    return xs.len()
}
"#;
    let report = proof(bad, "one", false);
    assert!(report.contains("ensures") && report.contains("z3: sat"), "{report}");
}

#[test]
fn u8_fixed_array_preserves_byte_shift_semantics() {
    let bad = r#"fn shift_bad() -> bool {
    ensures result
    let a: [u8; 2] = [255, 1]
    return (a[0] << a[1]) > 254
}
"#;
    let report = proof(bad, "shift_bad", false);
    assert!(report.contains("ensures") && report.contains("z3: sat"), "{report}");

    let ok = r#"fn shift_ok() -> bool {
    ensures result
    let a: [u8; 2] = [255, 1]
    return (a[0] << a[1]) == 254
}
"#;
    proof(ok, "shift_ok", true);

    let param_bad = r#"fn param_shift(a: [u8; 2]) -> bool {
    requires a[0] == 255 and a[1] == 1
    ensures result
    return (a[0] << a[1]) > 254
}
"#;
    let report2 = proof(param_bad, "param_shift", false);
    assert!(report2.contains("ensures") && report2.contains("z3: sat"), "{report2}");
}

#[test]
fn fixed_array_by_value_copy_isolates_mutation() {
    let ok = r#"fn copy_mut() -> i64 {
    ensures result == 1
    let a: [i64; 2] = [1, 2]
    let mut b = a
    b[0] = 9
    assert a[0] == 1
    assert b[0] == 9
    return a[0]
}
"#;
    proof(ok, "copy_mut", true);

    let param_ok = r#"fn param_len(a: [u8; 2]) -> i64 {
    ensures result == 2
    return a.len()
}
"#;
    proof(param_ok, "param_len", true);
}
