pub mod common;

use common::{Engine, HOSTS, Project, exact, parity, run};

fn assert_traps_everywhere(source: &str, vm_msg: &str, native_msg: &str) {
    let p = Project::new(source);
    for engine in HOSTS {
        let mut cmd = p.prepare(engine).unwrap();
        let out = run(&mut cmd, b"");
        let (code, expected) = if engine == Engine::Vm {
            (1, vm_msg)
        } else {
            (101, native_msg)
        };
        assert_eq!(out.status.code(), Some(code), "{engine:?}: {out:?}");
        assert!(
            out.stdout.is_empty() && String::from_utf8_lossy(&out.stderr).contains(expected),
            "{engine:?}: {out:?}"
        );
    }
    let iso = p.cli("isolate", &["main.mg", "--allow", "io", "--fuel", "100000", "--mem-kb", "64", "--json"], 1);
    let report = String::from_utf8(iso.stdout).unwrap();
    assert!(report.contains("\"ok\":false"), "isolate: {report}");
    assert!(report.contains(vm_msg), "isolate missing {vm_msg:?}: {report}");
}

#[test]
fn u8_loop_arithmetic_traps_across_engines_and_isolate() {
    let cases = [
        (
            r#"fn main() needs { io } {
                let mut a: [u8] = [u8(230), u8(40)]
                let n = black_box(1)
                for i in 0..n { a[i] = a[i] + a[1] }
                print(a)
            }"#,
            "integer overflow",
            "integer overflow",
        ),
        (
            r#"fn main() needs { io } {
                let mut a: [u8] = [u8(10), u8(20)]
                let n = black_box(1)
                for i in 0..n { a[i] = a[i] - a[1] }
                print(a)
            }"#,
            "integer underflow",
            "integer overflow",
        ),
        (
            r#"fn main() needs { io } {
                let mut a: [u8] = [u8(20), u8(20)]
                let n = black_box(1)
                for i in 0..n { a[i] = a[i] * a[1] }
                print(a)
            }"#,
            "integer overflow",
            "integer overflow",
        ),
        (
            r#"fn main() needs { io } {
                let mut a: [u8] = [u8(1), u8(8)]
                let n = black_box(1)
                for i in 0..n { a[i] = a[i] << a[1] }
                print(a)
            }"#,
            "shift amount out of range",
            "shift amount out of range",
        ),
        (
            r#"fn main() needs { io } {
                let mut a: [u8] = [u8(1)]
                let n = black_box(1)
                for i in 0..n { a[i] = a[i] << u8(8) }
                print(a)
            }"#,
            "shift amount out of range",
            "shift amount out of range",
        ),
        (
            r#"fn main() needs { io } {
                let mut a: [u8] = [u8(255)]
                let n = black_box(1)
                for i in 0..n { a[i] = a[i] >> u8(8) }
                print(a)
            }"#,
            "shift amount out of range",
            "shift amount out of range",
        ),
        (
            r#"fn main() needs { io } {
                let mut a: [u8] = [u8(230), u8(40)]
                let n = black_box(1)
                for i in 0..n { a[i] = (a[i] + a[1]) - u8(50) }
                print(a)
            }"#,
            "integer overflow",
            "integer overflow",
        ),
        (
            r#"fn main() needs { io } {
                let mut a: [u8] = [u8(230), u8(40)]
                let mut hits = 0
                let n = black_box(1)
                for i in 0..n {
                    if (a[i] + a[1]) > u8(10) { hits += 1 }
                }
                print(hits)
            }"#,
            "integer overflow",
            "integer overflow",
        ),
        (
            r#"fn main() needs { io } {
                arena {
                    let mut a: [u8] = arena.list(4)
                    a.push(u8(230))
                    a.push(u8(40))
                    let n = black_box(1)
                    for i in 0..n { a[i] = a[i] + a[1] }
                    print(a[0])
                }
            }"#,
            "integer overflow",
            "integer overflow",
        ),
    ];
    for (src, vm_msg, native_msg) in cases {
        assert_traps_everywhere(src, vm_msg, native_msg);
    }
}

#[test]
fn u8_shift_7_preserves_byte_width_and_executes_unboxed() {
    let src = r#"
fn main() needs { io } {
    let mut a: [u8] = [u8(1), u8(2), u8(3), u8(5)]
    let mut hi: [u8] = [u8(0), u8(0), u8(0), u8(0)]
    let mut i = 0
    while i < a.len() {
        let s = a[i] << u8(7)
        a[i] = s
        hi[i] = s >> u8(7)
        i += 1
    }
    print(a, hi)
}
"#;
    let expected = "[128, 0, 128, 128] [1, 0, 1, 1]\n";
    parity(&HOSTS, src, expected);
    let p = Project::new(src);
    let iso = p.cli("isolate", &["main.mg", "--allow", "io", "--fuel", "100000", "--mem-kb", "64", "--json"], 0);
    let report = String::from_utf8(iso.stdout).unwrap();
    assert!(report.contains(r#""output":["[128, 0, 128, 128] [1, 0, 1, 1]"]"#), "{report}");
    let out = run(
        p.magic("run").env("MAGIC_VM_TRACE_UNBOXED", "1").arg("main.mg"),
        b"",
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, expected.as_bytes());
    let log = String::from_utf8(out.stderr).unwrap();
    assert!(log.lines().any(|line| line == "unboxed u8"), "missing unboxed u8 in {log:?}");
}

#[test]
fn arena_lists_execute_in_fast_loops_with_aliasing_and_trace() {
    let src = r#"
fn main() needs { io } {
    let mut sum = 0
    let mut bx = 0
    let mut count = 0
    arena {
        let mut nums: [i64] = arena.list(8)
        let alias = nums
        for i in 0..6 { nums.push(i + 1) }
        let mut i = 1
        while i < nums.len() {
            nums[i] = alias[i - 1] + nums[i]
            i += 1
        }
        sum = alias[5]

        let mut bytes: [u8] = arena.list(8)
        for i in 0..4 { bytes.push(u8(i + 10)) }
        let mut j = 0
        while j < bytes.len() {
            bytes[j] = bytes[j] ^ u8(255)
            j += 1
        }
        bx = i64(bytes[0]) + i64(bytes[3])

        let mut flags: [bool] = arena.list(8)
        for i in 0..6 { flags.push(false) }
        let mut k = 0
        while k < 6 {
            flags[k] = true
            k += 2
        }
        for k in 0..6 {
            if not flags[k] { count += 1 }
        }
    }
    print(sum, bx, count)
}
"#;
    let expected = "21 487 3\n";
    parity(&HOSTS, src, expected);
    let p = Project::new(src);
    let out = run(
        p.magic("run").env("MAGIC_VM_TRACE_UNBOXED", "1").arg("main.mg"),
        b"",
    );
    exact(Engine::Vm, &out, 0, expected, "unboxed i64\nunboxed u8\nunboxed bool\nunboxed bool\n");
}
