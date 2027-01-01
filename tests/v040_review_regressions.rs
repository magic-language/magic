#![forbid(unsafe_code)]

pub mod common;

use common::{ALL, Engine, Project, exact, run};
use std::process::Command;
use std::time::{Duration, Instant};

fn parity(source: &str, expected: &str) {
    let p = Project::new(source);
    for engine in ALL {
        let mut cmd = p.prepare(engine).expect("Node is required to run Wasm");
        exact(engine, &run(&mut cmd, b""), 0, expected, "");
    }
}

#[test]
fn p0_1_vm_concurrent_tasks_isolate_lexical_arenas() {
    let src = r#"
fn a(c1: chan<i64>, c2: chan<i64>, out: chan<i64>) needs { async } {
    arena {
        let xs: [i64] = arena.list(4)
        xs.push(11)
        send(c1, 1)
        let w = recv(c2)
    }
    arena {
        let zs: [i64] = arena.list(8)
        for i in 0..8 {
            zs.push(777)
        }
        send(c1, 2)
        let w = recv(c2)
        send(out, zs[0])
    }
}
fn b(c1: chan<i64>, c2: chan<i64>, out: chan<i64>) needs { async } {
    let w = recv(c1)
    arena {
        let ys: [i64] = arena.list(4)
        ys.push(22)
        ys.push(23)
        send(c2, 1)
        let v = recv(c1)
        send(out, ys[0] * 100 + ys[1])
        send(c2, 1)
    }
}
fn main() needs { io, async } {
    let c1: chan<i64> = chan(1)
    let c2: chan<i64> = chan(1)
    let out: chan<i64> = chan(4)
    scope {
        spawn a(c1, c2, out)
        spawn b(c1, c2, out)
    }
    let mut r = [recv(out), recv(out)]
    r.sort()
    print(r)
}
"#;
    let p = Project::new(src);
    for threads in ["1", "4"] {
        for _ in 0..10 {
            let out = run(p.magic("run").env("MAGIC_THREADS", threads).arg("main.mg"), b"");
            exact(Engine::Vm, &out, 0, "[777, 2223]\n", "");
        }
    }
    for engine in [Engine::Dev, Engine::Release] {
        let mut cmd = p.prepare(engine).unwrap();
        exact(engine, &run(&mut cmd, b""), 0, "[777, 2223]\n", "");
    }

    let stress = r#"
fn worker(id: i64, out: chan<i64>) needs { async } {
    let mut total: i64 = 0
    for round in 0..12 {
        arena {
            let xs: [i64] = arena.list(16)
            for j in 0..16 {
                xs.push(id * 1000 + round * 20 + j)
            }
            let mut sum: i64 = 0
            for j in 0..16 {
                sum = sum + xs[j]
            }
            total = total + sum
        }
    }
    send(out, total)
}
fn main() needs { io, async } {
    let out: chan<i64> = chan(8)
    scope {
        for id in 0..8 {
            spawn worker(id, out)
        }
    }
    let mut res: [i64] = []
    for _ in 0..8 {
        res.push(recv(out))
    }
    res.sort()
    print(res[0], res[7])
}
"#;
    let ps = Project::new(stress);
    for threads in ["1", "4"] {
        for _ in 0..5 {
            let out = run(ps.magic("run").env("MAGIC_THREADS", threads).arg("main.mg"), b"");
            exact(Engine::Vm, &out, 0, "22560 1366560\n", "");
        }
    }
}

#[test]
fn p0_2_proved_index_with_mutating_index_is_memory_safe() {
    let src = r#"
fn grow(mut xs: [i64], k: i64) -> i64 {
    requires k >= 0 and k < 100 and xs.len() + k < 2000
    ensures result == 0 and xs.len() >= old(xs.len()) and xs.len() <= old(xs.len()) + k
    if k == 0 { return 0 }
    xs.push(7)
    return grow(mut xs, k - 1)
}
fn f(mut xs: [i64]) -> i64 {
    requires xs.len() > 0 and xs.len() < 100
    ensures true
    return xs[grow(mut xs, 60)]
}
fn main() needs { io } {
    let mut xs = [5]
    print(f(mut xs))
    print(xs.len())
}
"#;
    parity(src, "5\n61\n");

    let p = Project::new(src);
    let build = run(
        p.magic("build")
            .env("MAGIC_CC_FLAGS", "-fsanitize=address -fno-omit-frame-pointer")
            .args(["--release", "main.mg", "-o", "app_asan"]),
        b"",
    );
    assert!(build.status.success(), "{build:?}");
    let out = run(Command::new(p.0.join("app_asan")).current_dir(&p.0), b"");
    exact(Engine::Release, &out, 0, "5\n61\n", "");
}

#[test]
fn p1_1_prover_does_not_panic_on_typed_arena_alloc_or_list() {
    let src_alloc = r#"
struct Node { v: i64 }
fn g() -> i64 {
    ensures true
    arena {
        let r = arena.alloc(Node(v: 1))
    }
    return 0
}
fn main() needs { io } { print(g()) }
"#;
    let p1 = Project::new(src_alloc);
    let out1 = run(p1.magic("check").arg("main.mg"), b"");
    assert!(!out1.status.success());
    let combined1 = format!(
        "{}{}",
        String::from_utf8_lossy(&out1.stdout),
        String::from_utf8_lossy(&out1.stderr)
    );
    assert!(combined1.contains("proof_unsupported: arena allocation"), "{combined1}");
    assert!(!combined1.contains("panicked"), "{combined1}");

    let src_list = r#"
fn g() -> i64 {
    ensures true
    arena {
        let xs: [i64] = arena.list(4)
    }
    return 0
}
fn main() needs { io } { print(g()) }
"#;
    let p2 = Project::new(src_list);
    let out2 = run(p2.magic("check").arg("main.mg"), b"");
    assert!(!out2.status.success());
    let combined2 = format!(
        "{}{}",
        String::from_utf8_lossy(&out2.stdout),
        String::from_utf8_lossy(&out2.stderr)
    );
    assert!(combined2.contains("proof_unsupported: arena allocation"), "{combined2}");
    assert!(!combined2.contains("panicked"), "{combined2}");
}

#[test]
fn p1_2_release_preserves_infinite_loops_without_crashing() {
    let src = r#"
fn f(a: [i64], n: i64, k: i64) -> i64 {
    let mut i = if n > 0 { 1 } else { 2 }
    while i < 7 {
        i = (i + 1) % 5
    }
    return a[k]
}
fn main() needs { io } {
    print(f([1, 2], black_box(1), black_box(3000)))
}
"#;
    let p = Project::new(src);
    let build = run(p.magic("build").args(["--release", "main.mg", "-o", "loop_bin"]), b"");
    assert!(build.status.success(), "{build:?}");
    let mut child = Command::new(p.0.join("loop_bin"))
        .current_dir(&p.0)
        .spawn()
        .expect("spawn release binary");
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(200) {
        if let Some(status) = child.try_wait().expect("try_wait") {
            panic!("infinite loop exited unexpectedly with {status:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn p1_3_4_5_and_p2_2_simd_eq_and_display_match_across_all_engines() {
    let src = r#"
struct V { v: i64x4 }
struct F { v: f64x2 }
fn main() needs { io } {
    let a = V(v: i64x4.splat(3))
    let b = V(v: i64x4.splat(3))
    let c = V(v: i64x4.splat(4))
    print(a == b, a == c)
    let fa = F(v: f64x2.splat(-0.0))
    let fb = F(v: f64x2.splat(0.0))
    print(fa == fb)
    let nan_v = F(v: f64x2.splat(0.0 / 0.0))
    print(nan_v == nan_v)
    let xs = [a]
    print(xs.contains(b), xs.contains(c))
    let m1 = i64x4.splat(3).eq(i64x4.splat(3))
    let m2 = i64x4.splat(3).eq(i64x4.splat(3))
    let m3 = i64x4.splat(3).eq(i64x4.splat(4))
    print(Option.Some(m1) == Option.Some(m2), Option.Some(m1) == Option.Some(m3))
    print(i64x4.splat(3))
    print(u8x16.splat(u8(7)))
    print(f64x2.splat(-0.0))
}
"#;
    parity(
        src,
        "true false\ntrue\nfalse\ntrue false\ntrue false\n[3, 3, 3, 3]\n[7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7]\n[-0, -0]\n",
    );
}

#[test]
fn p1_6_and_p1_7_arena_json_encode_and_display_match_across_all_engines() {
    let src = r#"
struct Node { v: i64, next: Option<ArenaRef<Node>> }
struct Wrap { items: [i64] }
fn main() needs { io } {
    arena {
        let xs: [i64] = arena.list(4)
        xs.push(5)
        xs.push(9)
        print(json_encode(xs))
        let w = Wrap(items: xs)
        print(json_encode(w))
        let tail = arena.alloc(Node(v: 2, next: Option.None()))
        let head = arena.alloc(Node(v: 1, next: Option.Some(tail)))
        print(tail)
        print(head)
    }
}
"#;
    parity(
        src,
        "[5,9]\n{\"items\":[5,9]}\n(2, None)\n(1, Some((2, None)))\n",
    );
}

#[test]
fn p2_6_simd_compound_assignment_reports_clear_error() {
    let src = r#"
fn main() {
    let mut acc = i64x4.splat(0)
    acc += i64x4.splat(1)
}
"#;
    let p = Project::new(src);
    let out = run(p.magic("check").arg("main.mg"), b"");
    assert!(!out.status.success());
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        combined.contains("compound assignment is not supported for SIMD type i64x4"),
        "{combined}"
    );
}
