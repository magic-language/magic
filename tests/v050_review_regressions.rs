pub mod common;

use common::{ALL, Engine, Project, exact, run};
use magic_compiler::{ast, check, lexer, mir, parser::Parser, prove};
use std::fs;

fn check_and_prove(source: &str) -> (Vec<prove::ProofResult>, mir::ProofFacts, mir::MirProgram) {
    let mut prog = Parser::new(lexer::lex(source).unwrap()).parse_program().unwrap();
    let count = ast::assign_expr_ids(&mut prog);
    let (diags, types, checked) = check::check_program(&prog, count);
    assert!(diags.is_empty(), "{diags:?}");
    let (proofs, facts) = prove::prove_program_with_facts(&checked, &types, false);
    let lowered = mir::lower_program_with_facts(&checked, &types, &facts);
    (proofs, facts, lowered)
}

#[test]
fn p0_loop_local_aliases_never_produce_false_proofs_or_elided_checks() {
    let cases = [
        r#"
fn bad() -> i64 {
    ensures result == 0
    arena {
        let xs: [i64] = arena.list(2)
        let src = [10, 20]
        for i in src {
            let alias = xs
            alias.push(i)
        }
        return xs.len()
    }
}
"#,
        r#"
fn bad() -> i64 {
    ensures result >= 0
    arena {
        let xs: [i64] = arena.list(2)
        let src = [10, 20]
        for i in src {
            let alias = xs
            alias.push(i)
        }
        return 9223372036854775807 + xs.len()
    }
}
"#,
        r#"
fn bad() -> i64 {
    ensures result >= 0
    arena {
        let xs: [i64] = arena.list(2)
        let src = [10, 20]
        for i in src {
            let alias = xs
            alias.push(i)
        }
        let a = [9]
        return a[xs.len()]
    }
}
"#,
        r#"
fn bad() -> i64 {
    ensures result == 0
    arena {
        let xs: [i64] = arena.list(1)
        let src = [10, 20]
        for i in src {
            let alias = xs
            alias.push(i)
        }
        return xs.len()
    }
}
"#,
        r#"
fn bad() -> i64 {
    ensures result == 0
    arena {
        let xs: [i64] = arena.list(2)
        for i in 0..2 {
            invariant i >= 0
            let alias = xs
            alias.push(i)
        }
        return xs.len()
    }
}
"#,
        r#"
fn bad() -> i64 {
    ensures result == 0
    arena {
        let xs: [i64] = arena.list(2)
        let mut i = 0
        while i < 2 {
            invariant 0 <= i and i <= 2
            let alias = xs
            alias.push(i)
            i += 1
        }
        return xs.len()
    }
}
"#,
        r#"
fn bad() -> i64 {
    ensures result == 1
    arena {
        let xs: [i64] = arena.list(1)
        xs.push(1)
        let src = [2]
        for item in src {
            let a = xs
            a[0] = item
        }
        return xs[0]
    }
}
"#,
        r#"
fn bad(flag: bool) -> i64 {
    ensures result == 0
    arena {
        let xs: [i64] = arena.list(2)
        let src = [10, 20]
        for item in src {
            if flag {
                let alias = xs
                alias.push(item)
            }
        }
        return xs.len()
    }
}
"#,
        r#"
struct Pair { a: [i64], b: [i64] }
fn bad() -> i64 {
    ensures result == 1
    arena {
        let a: [i64] = arena.list(2)
        let b: [i64] = arena.list(2)
        a.push(1)
        b.push(1)
        let p = Pair(a: a, b: b)
        let mut i = 0
        while i < 1 {
            invariant 0 <= i and i <= 1
            a[0] = 2
            let b_ref = b
            b_ref[0] = 9
            i += 1
        }
        return p.b[0]
    }
}
"#,
        r#"
struct Pair { a: [i64], b: [i64] }
fn bad() -> i64 {
    ensures result == 0
    arena {
        let a: [i64] = arena.list(2)
        let b: [i64] = arena.list(2)
        let p = Pair(a: a, b: b)
        for i in 0..2 {
            invariant 0 <= i and i <= 2
            a.push(i)
            let b_ref = b
            b_ref.push(i)
        }
        return p.b.len()
    }
}
"#,
        r#"
struct Pair { a: [i64], b: [i64], flag: bool }
fn bad() -> i64 {
    ensures result == 0
    arena {
        let a: [i64] = arena.list(1)
        let b: [i64] = arena.list(1)
        let mut p = Pair(a: a, b: b, flag: false)
        let mut i = 0
        while i < 1 {
            invariant 0 <= i and i <= 1
            invariant b.len() == i
            let alias = b
            alias.push(9)
            p.flag = true
            i += 1
        }
        return p.b.len()
    }
}
"#,
        r#"
struct Pair { a: [i64], b: [i64], flag: bool }
fn bad() -> i64 {
    ensures result >= 0
    arena {
        let a: [i64] = arena.list(1)
        let b: [i64] = arena.list(1)
        let mut p = Pair(a: a, b: b, flag: false)
        let mut i = 0
        while i < 1 {
            invariant 0 <= i and i <= 1
            invariant b.len() == i
            let alias = b
            alias.push(9)
            p.flag = true
            i += 1
        }
        return 9223372036854775807 + p.b.len()
    }
}
"#,
        r#"
struct Pair { a: [i64], b: [i64], flag: bool }
fn bad() -> i64 {
    ensures result == 0
    arena {
        let a: [i64] = arena.list(1)
        let b: [i64] = arena.list(1)
        let mut p = Pair(a: a, b: b, flag: false)
        for i in 0..1 {
            invariant 0 <= i and i <= 1
            invariant b.len() == i
            let alias = b
            alias.push(9)
            p.flag = true
        }
        return p.b.len()
    }
}
"#,
        r#"
struct Pair { a: [i64], b: [i64], flag: bool }
fn bad() -> i64 {
    ensures result == 0
    arena {
        let a: [i64] = arena.list(1)
        let b: [i64] = arena.list(1)
        let mut p = Pair(a: a, b: b, flag: false)
        for item in [9] {
            invariant b.len() <= 1
            let alias = b
            alias.push(item)
            p.flag = true
        }
        return p.b.len()
    }
}
"#,
        r#"
struct Pair { lists: ([i64], [i64]), flag: bool }
fn bad() -> i64 {
    ensures result == 0
    arena {
        let a: [i64] = arena.list(1)
        let b: [i64] = arena.list(1)
        let mut p = Pair(lists: (a, b), flag: false)
        let mut i = 0
        while i < 1 {
            invariant 0 <= i and i <= 1
            invariant b.len() == i
            let alias = b
            alias.push(9)
            p.flag = true
            i += 1
        }
        return p.lists.1.len()
    }
}
"#,
        r#"
struct Pair { a: [i64], b: [i64], flag: bool }
fn bad() -> i64 {
    ensures result == 1
    arena {
        let a: [i64] = arena.list(1)
        let b: [i64] = arena.list(1)
        b.push(1)
        let mut p = Pair(a: a, b: b, flag: false)
        let mut i = 0
        while i < 1 {
            invariant 0 <= i and i <= 1
            invariant b.len() == 1
            let alias = b
            alias[0] = 9
            p.flag = true
            i += 1
        }
        return p.b[0]
    }
}
"#,
    ];

    for (idx, src) in cases.iter().enumerate() {
        let (proofs, facts, lowered) = check_and_prove(src);
        let bad = proofs.iter().find(|p| p.func == "bad").expect("bad proof");
        assert!(!bad.passed, "case {idx} should fail proof: {bad:?}");
        assert!(facts.is_empty(), "case {idx} must emit zero proof sites: {facts:?}");
        let f = lowered.funcs.iter().find(|f| f.name == "bad").expect("bad mir");
        let mir_dbg = format!("{:?}", f.body);
        assert!(!mir_dbg.contains("Proven"), "case {idx} must not lower Proven checks: {mir_dbg}");
    }

    let ok_src = r#"
fn ok_untouched(src: [i64]) -> i64 {
    requires src.len() == 0
    ensures result == 0
    arena {
        let xs: [i64] = arena.list(2)
        let ys: [i64] = arena.list(2)
        for item in src {
            let alias = xs
            alias.push(item)
        }
        return ys.len()
    }
}
"#;
    let (proofs, _, _) = check_and_prove(ok_src);
    assert!(proofs.iter().all(|p| p.passed), "{proofs:?}");

    let scalar_copy_src = r#"
struct Box { seed: i64 }
fn ok_scalar_copy(xs: [i64]) -> i64 {
    ensures result == 42
    let seed = 42
    for i in xs {
        let ys = [seed]
        ys[0] = i
    }
    return seed
}
fn ok_scalar_field_copy(xs: [i64]) -> i64 {
    ensures result == 42
    let b = Box(seed: 42)
    for i in xs {
        let ys = [b.seed]
        ys[0] = i
    }
    return b.seed
}
"#;
    let (proofs, _, _) = check_and_prove(scalar_copy_src);
    assert!(proofs.iter().all(|p| p.passed), "{proofs:?}");
}

#[test]
fn p1_parallel_z3_sessions_stay_bounded_across_repeated_calls() {
    let src = r#"
fn one(x: i64) -> bool {
    ensures result
    return x * 0 == 0
}
fn two(y: i64) -> bool {
    ensures result
    return y * 0 == 0
}
fn three(xs: [i64]) -> i64 {
    requires xs.len() > 0
    ensures result == xs[0]
    return xs[0]
}
"#;
    let mut prog = Parser::new(lexer::lex(src).unwrap()).parse_program().unwrap();
    let count = ast::assign_expr_ids(&mut prog);
    let (diags, types, checked) = check::check_program(&prog, count);
    assert!(diags.is_empty(), "{diags:?}");

    let mut max_children = 0usize;
    let pid = std::process::id();
    for _ in 0..5 {
        let proofs = prove::prove_program(&checked, &types, false);
        assert!(proofs.iter().all(|p| p.passed), "{proofs:?}");
        let mut children = 0usize;
        if let Ok(entries) = fs::read_dir(format!("/proc/{pid}/task")) {
            for entry in entries.flatten() {
                if let Ok(text) = fs::read_to_string(entry.path().join("children")) {
                    children += text.split_whitespace().count();
                }
            }
        }
        max_children = max_children.max(children);
    }
    assert!(max_children <= 16, "unbounded Z3 child sessions: {max_children}");
}

#[test]
fn p1_exclusive_byte_view_and_owner_slice_overlap_is_rejected() {
    let src = r#"
fn f(noalias readonly a: BytesView, readonly b: [u8]) -> u8 { return a[0] + b[0] }
fn main() needs { io } { let data: [u8] = [1]; print(f(bytes_view(data), data)) }
"#;
    let mut prog = Parser::new(lexer::lex(src).unwrap()).parse_program().unwrap();
    let count = ast::assign_expr_ids(&mut prog);
    let (diags, _, _) = check::check_program(&prog, count);
    assert!(diags.iter().any(|d| d.code == "noalias_overlap"), "{diags:?}");
}

#[test]
fn p1_nested_diverging_lazy_default_preserves_linear_ownership() {
    let src = r#"
linear struct T { x: i64 }
fn d(move t: T) -> i64 { consume(move t); return 3 }
fn f(o: Option<i64>) -> i64 {
    let t = T(x: 1)
    let y = o.unwrap_or(d(move t) + (match o {
        Some(x) => { return x }
        None => { return 0 }
    }))
    consume(move t)
    return y
}
fn g(o: Option<i64>) -> i64 {
    let t = T(x: 1)
    let y = o.unwrap_or(d(move t) + (match o {
        Some(x) => { return x }
        None => {
            let _ = match o {
                Some(z) => { return z }
                None => { return 0 }
            };
            1
        }
    }))
    consume(move t)
    return y
}
fn h(o: Option<i64>, stop: bool) -> i64 {
    let t = T(x: 1)
    let y = o.unwrap_or(match stop {
        true => {
            consume(move t);
            let _ = match o {
                Some(z) => { return z }
                None => { return 0 }
            };
            1
        }
        false => 2
    })
    consume(move t)
    return y
}
fn main() needs { io } { print(f(Some(7)), f(None), g(Some(9)), g(None), h(Some(9), true), h(None, true), h(None, false)) }
"#;
    let p = Project::new(src);
    for engine in ALL {
        let mut cmd = p.prepare(engine).expect("Node required");
        exact(engine, &run(&mut cmd, b""), 0, "7 0 9 0 9 0 2\n", "");
    }

    let bad_while_cases = [
        r#"
linear struct T { x: i64 }
fn d(move t: T) -> i64 { let x = t.x; consume(move t); return x }
fn f(o: Option<i64>) -> i64 {
    for i in [1] {
        let t = T(x: 10)
        let y = o.unwrap_or(d(move t) + (match o {
            Some(x) => { return x }
            None => {
                while (match o {
                    Some(z) => { break }
                    None => { break }
                }) {}
                1
            }
        }))
        return y + d(move t)
    }
    return 0
}
"#,
        r#"
linear struct T { x: i64 }
fn d(move t: T) { consume(move t) }
fn f(stop: bool, early: bool) {
    for i in [1] {
        let t = T(x: 10)
        if stop {
            d(move t)
            while (match i {
                _ => { if early { break } return }
            }) {}
        }
        d(move t)
    }
}
"#,
        r#"
linear struct T { x: i64 }
fn d(move t: T) { consume(move t) }
fn f(stop: bool, early: bool) {
    for i in [1] {
        let t = T(x: 10)
        if stop {
            d(move t)
            while let Some(_) = (match i {
                _ => { if early { break } return }
            }) {}
        }
        d(move t)
    }
}
"#,
        r#"
linear struct T { x: i64 }
fn d(move t: T) { consume(move t) }
fn f(stop: bool, early: bool) -> i64 {
    for i in [1] {
        let t = T(x: 10)
        if stop {
            d(move t)
            while (match i {
                _ => { return (match early { true => { break } false => 0 }) }
            }) {}
        }
        d(move t)
    }
    return 0
}
"#,
    ];
    for (idx, bad_src) in bad_while_cases.iter().enumerate() {
        let mut prog = Parser::new(lexer::lex(bad_src).unwrap()).parse_program().unwrap();
        let count = ast::assign_expr_ids(&mut prog);
        let (diags, _, _) = check::check_program(&prog, count);
        assert!(diags.iter().any(|d| d.code == "linear_branch_mismatch"), "case {idx}: {diags:?}");
        assert!(diags.iter().any(|d| d.code == "use_after_move"), "case {idx}: {diags:?}");
    }

    let else_label_src = r#"
linear struct T { x: i64 }
fn f(stop: bool) {
    if stop { return } else { let t = T(x: 10) }
}
"#;
    let mut prog = Parser::new(lexer::lex(else_label_src).unwrap()).parse_program().unwrap();
    let count = ast::assign_expr_ids(&mut prog);
    let (diags, _, _) = check::check_program(&prog, count);
    assert!(
        diags.iter().any(|d| d.code == "linear_not_consumed" && d.message.contains("`else` branch")),
        "{diags:?}"
    );
}

#[test]
fn p2_imported_foreach_invariant_and_counterexample_watch_are_accurate() {
    let p = Project::new(
        r#"
import lib as lib
fn main() needs { io } { lib.visit([2]); print("ok") }
"#,
    );
    p.write(
        "lib.mg",
        r#"
fn item() -> i64 { return 42 }
fn visit(xs: [i64]) {
    for item in xs {
        invariant item == item
        assert item == item
    }
}
"#,
    );
    let out = run(p.magic("check").args(["--no-cache", "main.mg"]), b"");
    assert!(out.status.success(), "{out:?}");

    let ce_src = r#"
fn f(xs: [i64]) {
    requires xs.len() == 2 and xs[0] == 1 and xs[1] == -1
    for item in xs {
        invariant item > 0
        assert item >= 1
    }
}
"#;
    let (proofs, _, _) = check_and_prove(ce_src);
    let f = proofs.iter().find(|p| p.func == "f").expect("f proof");
    assert!(!f.passed);
    assert!(
        f.counterexample.iter().any(|(k, v)| k == "item" && v == "-1"),
        "{:?}",
        f.counterexample
    );
}

#[test]
fn backend_review_fixes_match_across_all_four_engines() {
    let src = r#"
struct Node { v: i64 }
fn grow(noalias mut a: [i64]) {
    let mut i = 0
    while i < 16 {
        a.push(i)
        i += 1
    }
    a[0] = 777
}
fn rebind(noalias mut a: [i64]) {
    a = [9, 10, 11]
}
fn fma_try(mut acc: f32x4) -> Option<i64> {
    let mut i = 0
    while i < 2 {
        acc = fma(f32x4.splat(0.0), f32x4.splat(1.0 / 0.0), acc)
        if i == 0 {
            let none: Option<i64> = None
            let _ = none?
        }
        i += 1
    }
    return Some(0)
}
fn main() needs { io } {
    let mut xs = [1, 2]
    grow(mut xs)
    print(xs.len(), xs[0], xs[17])
    rebind(mut xs)
    print(xs.len(), xs[0])
    arena {
        let a = arena.alloc(Node(v: 1))
        let b = arena.alloc(Node(v: 2))
        let oa: Option<ArenaRef<Node>> = Some(a)
        let ob: Option<ArenaRef<Node>> = Some(b)
        let on: Option<ArenaRef<Node>> = None
        print(oa.is_some() == ob.is_some(), oa.is_some() == on.is_some(), oa.is_none() == ob.is_none())
    }
    let mut v = f32x4.splat(1.0)
    let _ = fma_try(mut v)
    print(v.extract(0).to_bits())
    print(fma(-1.0e-300, 1.0e-300, 0.0).to_bits(), fma(f64_from_bits(1), 0.5, f64_from_bits(1)).to_bits())
}
"#;
    let p = Project::new(src);
    let expected = "18 777 15\n3 9\ntrue false true\n2143289344\n9223372036854775808 2\n";
    for engine in ALL {
        let mut cmd = p.prepare(engine).expect("Node required");
        exact(engine, &run(&mut cmd, b""), 0, expected, "");
    }
    let _ = Engine::Vm;
}

#[test]
fn p1_restricted_bytes_view_works_alongside_growing_byte_lists() {
    let src = r#"
fn first(noalias readonly b: BytesView) -> u8 { return b[0] }
fn sum_simd(noalias readonly b: BytesView) -> i64 {
    let v = u8x32.load(b, 0)
    return i64(v.extract(0)) + i64(v.extract(31))
}
fn main() needs { io } {
    let mut xs: [u8] = []
    xs.push(9)
    let mut big: [u8] = []
    for i in 0..40 { big.push(u8(i)) }
    let v = bytes_view(big).slice(4, 36)
    print(first(bytes_view(xs)), first(v), sum_simd(v))
}
"#;
    let p = Project::new(src);
    for engine in ALL {
        let mut cmd = p.prepare(engine).expect("Node required");
        exact(engine, &run(&mut cmd, b""), 0, "9 4 39\n", "");
    }
}

#[test]
fn p1_map_and_pool_helpers_handle_nullable_and_nested_arena_ref_options() {
    let src = r#"
struct N { v: i64 }
fn main() needs { io } {
    arena {
        let n = arena.alloc(N(v: 2))
        let xs = {"a": n}
        let s = "xxayy"
        print(xs.get("a"), xs.get(s.slice(2, 3)), xs.get("missing"), xs)
        let nested: Map<str, Option<ArenaRef<N>>> = {"some": Some(n), "none": None}
        print(nested.get("some"), nested.get("none"), nested.get("missing"))
        let p = Pool<ArenaRef<N>>.new(2)
        match p.insert(n) {
            Some(id) {
                print(p.get(id), p.remove(id), p.get(id))
            }
            None { print("full") }
        }
        let empty = Pool<ArenaRef<N>>.new(1)
        print(empty.len())
    }
}
"#;
    let p = Project::new(src);
    let expected = "Some((2)) Some((2)) None {a: (2)}\nSome(Some((2))) Some(None) None\nSome((2)) Some((2)) None\n0\n";
    for engine in ALL {
        let mut cmd = p.prepare(engine).expect("Node required");
        exact(engine, &run(&mut cmd, b""), 0, expected, "");
    }
}

#[test]
fn p1_transfer_checks_and_recv_timeout_handle_nullable_arena_ref_options() {
    let src = r#"
struct N { v: i64 }
struct Item { value: Option<ArenaRef<N>>, flags: [bool] }
fn main() needs { io, async } {
    let x: Option<ArenaRef<N>> = None
    let m = Mutex.new(x)
    let d = lock m as s { s }
    print(d.is_none())
    let m2 = Mutex.new(1)
    arena {
        let a = arena.alloc(N(v: 8))
        let b = Item(value: Some(a), flags: [true])
        let r = lock m2 as s { b }
        print(r.value == b.value)
    }
    let ch: chan<ArenaRef<N>> = chan(1)
    print(recv_timeout(ch, 1))
    let ch2: chan<Option<ArenaRef<N>>> = chan(1)
    send(ch2, None)
    print(recv_timeout(ch2, 1))
}
"#;
    let p = Project::new(src);
    let expected = "true\ntrue\nNone\nSome(None)\n";
    for engine in [Engine::Vm, Engine::Dev, Engine::Release] {
        let mut cmd = p.prepare(engine).unwrap();
        exact(engine, &run(&mut cmd, b""), 0, expected, "");
    }
}

#[test]
fn p1_bool_list_equality_charges_per_element_fuel_in_isolate() {
    let equal_src = r#"
fn main() -> bool {
    let mut a = [true]
    for i in 0..10 { a.extend(a) }
    let b = a.copy()
    let mut t = true
    for i in 0..30 { t = t and a == b }
    return t
}
"#;
    let p = Project::new(equal_src);
    let low = run(p.magic("isolate").args(["main.mg", "--no-cache", "--fuel", "5000", "--json"]), b"");
    let low_out = String::from_utf8_lossy(&low.stdout);
    assert!(low_out.contains("fuel_exhausted"), "expected fuel_exhausted: {low_out}");
    let high = run(p.magic("isolate").args(["main.mg", "--no-cache", "--fuel", "100000", "--json"]), b"");
    let high_out = String::from_utf8_lossy(&high.stdout);
    assert!(high_out.contains("\"ok\":true") && high_out.contains("\"result\":\"true\""), "{high_out}");

    let mismatch_src = r#"
fn main() -> bool {
    let mut a = [true]
    for i in 0..10 { a.extend(a) }
    let mut b = a.copy()
    b[0] = false
    let mut t = true
    for i in 0..30 { t = t and a != b }
    return t
}
"#;
    let p2 = Project::new(mismatch_src);
    let early = run(p2.magic("isolate").args(["main.mg", "--no-cache", "--fuel", "5000", "--json"]), b"");
    let early_out = String::from_utf8_lossy(&early.stdout);
    assert!(early_out.contains("\"ok\":true") && early_out.contains("\"result\":\"true\""), "{early_out}");
}
