pub mod common;

use common::{ALL, Engine, Project, exact, parity, run};
use std::fmt::Write;
use std::process::Command;

const LIMITS: [(&str, i128, i128); 8] = [
    ("i8", -128, 127),
    ("i16", -32768, 32767),
    ("i32", -2147483648, 2147483647),
    ("i64", -9223372036854775808, 9223372036854775807),
    ("u8", 0, 255),
    ("u16", 0, 65535),
    ("u32", 0, 4294967295),
    ("u64", 0, 18446744073709551615),
];

#[test]
fn integer_widths_signedness_and_conversions() {
    let mut source = String::from("fn main() needs { io } {\n");
    let mut expected = String::new();
    for (ty, lo, hi) in LIMITS {
        writeln!(source, "let lo_{ty}: {ty} = {lo}\nlet hi_{ty}: {ty} = {hi}").unwrap();
        writeln!(source, "assert lo_{ty} < hi_{ty}\nprint(lo_{ty}, hi_{ty})").unwrap();
        writeln!(expected, "{lo} {hi}").unwrap();
    }
    source.push_str(r#"
    assert i8(hi_u8) == -1 and u8(lo_i16) == 0
    assert u16(hi_u32) == hi_u16
    assert i64(hi_u64) == -1 and u64(i64(-1)) == hi_u64
    assert wrapping_add(hi_i32, 1) == lo_i32
    assert wrapping_sub(lo_u64, 1) == hi_u64
    assert (hi_u64 >> 63) == 1 and (lo_i64 >> 63) == -1
    assert ((21 << 3) | 3) == 171
    assert ((171 ^ 255) & 15) == 4
    assert -17 / 5 == -3 and -17 % 5 == -2
}
"#);
    parity(&ALL, &source, &expected);
}

#[test]
fn arithmetic_and_bounds_traps_do_not_wrap_or_continue() {
    let mut cases = Vec::new();
    for (ty, lo, hi) in LIMITS {
        cases.push(format!("let a: {ty} = {hi}; print(black_box(a) + 1)"));
        cases.push(format!("let b: {ty} = {lo}; print(black_box(b) - 1)"));
        cases.push(format!("let c: {ty} = {hi}; print(black_box(c) * 2)"));
    }
    cases.extend([
        "print(7 / black_box(0))",
        "print(7 % black_box(0))",
        "let x: i64 = -9223372036854775808; print(x / black_box(-1))",
        "let x: i64 = -9223372036854775808; print(x % black_box(-1))",
        "let x: i64 = -9223372036854775808; print(-black_box(x))",
        "print(1 << black_box(64))",
        "print(7 >> black_box(-1))",
        "let xs = [9223372036854775807, 1, -1]; print(xs.sum())",
        "let xs = [-9223372036854775808, -1, 1]; print(sum(xs))",
        "let xs = [11]; print(xs[black_box(1)])",
        "let mut xs = [11]; xs[black_box(-1)] = 0",
    ].map(String::from));
    let mut source = String::from(r#"
fn main() needs { io } {
    let mode = match args() { Ok(v) => v[0], Err(_) => "bad" }
"#);
    for (i, case) in cases.iter().enumerate() {
        writeln!(source, "if mode == \"{i}\" {{ {case} }}").unwrap();
    }
    source.push_str("print(\"finished\")\n}\n");
    let p = Project::new(&source);
    for engine in ALL {
        let Some(base) = p.prepare(engine) else { continue };
        let invoke = |arg: &str| {
            let mut cmd = Command::new(base.get_program());
            cmd.current_dir(&p.0).args(base.get_args()).arg(arg);
            run(&mut cmd, b"")
        };
        exact(engine, &invoke("control"), 0, "finished\n", "");
        for (i, case) in cases.iter().enumerate() {
            let out = invoke(&i.to_string());
            let stderr = String::from_utf8_lossy(&out.stderr);
            let (code, marker) = match engine {
                Engine::Vm => (1, "magic runtime error"),
                Engine::Dev | Engine::Release => (101, "panic"),
                Engine::Wasm => (101, ""),
            };
            assert_eq!(out.status.code(), Some(code), "{engine:?} {case} {out:?}");
            assert!(out.stdout.is_empty() && !stderr.is_empty() && stderr.contains(marker),
                "{engine:?} {case} {out:?}");
        }
    }
}

#[test]
fn ieee_rounding_zero_nan_and_bit_patterns() {
    parity(&ALL, r#"
fn main() needs { io } {
    let a: f32 = 1.5
    let b: f64 = 2.25
    assert a * 2.0 + 0.5 == 3.5
    assert b / 1.5 == f64(a) and b > 2.0
    assert (black_box(f32(16777216)) + 1.0) - 16777216.0 == 0.0
    assert i32(-3.875) == -3
    let negative: f32 = -0.0
    assert negative == 0.0 and negative.to_bits() == 2147483648
    assert f32_from_bits(a.to_bits()) == a
    assert f64_from_bits(b.to_bits()) == b
    let nan = f64_from_bits(9221120237041090561)
    assert nan != nan and i64(nan) == 0
    assert min(nan, b) == b and max(b, nan) == b
    print(min(0.0, -0.0).to_bits(), max(-0.0, 0.0).to_bits())
}
"#, "9223372036854775808 0\n");
}

#[test]
fn utf8_offsets_raw_and_interpolated_strings() {
    parity(&ALL, r##"
fn main() needs { io } {
    let title = "é🦀東京"
    assert title.len() == 12 and title.find("東") == 6
    assert title[2..6] == "🦀" and title[6..] == "東京"
    assert title[..2].concat("🦀") + "東京" == title
    assert title.slice(0, 1) == "�"
    assert title.slice(999, 2) == ""
    let raw = r#"{"id":"\n"}"#
    print(f"{{{title}}}={title.len()}", raw)
    print("x\t\"y\"\\z\n終")
}
"##, "{é🦀東京}=12 {\"id\":\"\\n\"}\nx\t\"y\"\\z\n終\n");
}

#[test]
fn lists_share_mutations_while_copies_and_slices_are_independent() {
    parity(&ALL, r#"
struct Row { values: [i64] }
fn main() needs { io } {
    let mut xs: [i64] = []
    assert xs.is_empty() and xs.pop() == None and sum(xs) == 0
    xs.push(3)
    xs.extend([1, 2])
    let alias = xs
    let copy = xs.copy()
    let cut = xs[1..]
    xs.sort()
    assert alias == [1, 2, 3] and copy == [3, 1, 2] and cut == [1, 2]
    xs.extend(xs)
    assert xs.pop() == Some(3)
    let mut rows = [Row(values: xs), Row(values: cut)]
    assert rows == [Row(values: [1, 2, 3, 1, 2]), Row(values: [1, 2])]
    rows[1].values[0] += 8
    assert rows[1] != Row(values: [1, 2])
    let mut tally = 0
    for n in xs.view(1, 4) { tally += n }
    print(xs.len(), sum(xs), xs.sum(), tally, cut[0])
}
"#, "5 9 9 6 9\n");
}

#[test]
fn maps_sets_tuples_and_byte_views() {
    parity(&ALL, r#"
fn main() needs { io } {
    let by_name: Map<str, i64> = {}
    assert by_name.is_empty() and by_name.get("absent") == None
    by_name.add("β", 4)
    by_name.set("A", 2)
    by_name.add("β", -1)
    let snapshot = by_name.keys()
    assert snapshot == ["A", "β"] and by_name.values() == [2, 3]
    let other = by_name.copy()
    assert other != by_name
    by_name.remove("β")
    assert not by_name.contains_key("β") and snapshot.len() == 2
    let tags = Set<i64>.new()
    assert tags.is_empty() and tags.insert(5) and not tags.insert(5)
    assert tags.insert(3) and tags.items() == [3, 5]
    let saved = tags.copy()
    assert saved == tags and tags.remove(5) and saved != tags
    let mut n = 0
    for v in saved { n += v }
    let pair = (snapshot, (n, tags.len()))
    let (keys, counts) = pair
    assert counts == (8, 1)
    let data = str_to_bytes("Aβ")
    assert data.len() == 3 and data[1] == 206 and data[2] == 178
    print(keys.join(","), counts.0, counts.1)
}
"#, "A,β 8 1\n");
}

#[test]
fn nested_matches_guarded_values_and_wildcards() {
    parity(&ALL, r#"
struct Bid { amount: i64 }
enum Order {
    Buy(Bid, Option<i64>)
    Cancel
    Pending
}
fn price(order: Order) -> i64 {
    match order {
        Buy(bid, limit) {
            let pair = (bid.amount, limit)
            let (amount, cap) = pair
            return match cap {
                Some(n) => if amount <= n { amount } else { -1 },
                None => amount
            }
        }
        Cancel => return 0
        _ => return -2
    }
}
fn main() needs { io } {
    let bid = Bid(amount: 12)
    print(price(Order.Buy(bid, Some(10))), price(Order.Buy(bid, None)))
    print(price(Order.Cancel), price(Order.Pending))
}
"#, "-1 12\n0 -2\n");
}

#[test]
fn loop_ranges_early_returns_and_lifo_cleanup() {
    parity(&ALL, r#"
fn collect(mut trace: [i64]) -> i64 {
    let mut n = 0
    defer trace.push(90)
    for i in 0..5 {
        defer trace.push(i)
        if i == 1 { continue }
        if i == 3 { break }
        n += i
    }
    for j in 3..3 { n += 100 }
    for k in 5..=2 { n += 100 }
    for j in 3..=5 { n += j }
    let hi: i64 = 9223372036854775807
    for i in hi..=hi { n += 1 }
    while n < 20 {
        defer trace.push(n)
        n += 1
        if n == 17 { return n }
    }
    return -1
}
fn main() needs { io } {
    let mut trace: [i64] = []
    let n = collect(mut trace)
    assert trace == [0, 1, 2, 3, 16, 17, 90]
    print(n, trace.sum())
}
"#, "17 129\n");
}

#[test]
fn try_propagation_unwinds_scopes_on_both_paths() {
    parity(&ALL, r#"
fn read(n: Option<i64>, mut log: [str]) -> Option<i64> {
    defer log.push("read")
    return Some(n? + 1)
}
fn convert(n: Result<i64, str>, mut log: [str]) -> Result<i64, str> {
    defer log.push("outer")
    arena {
        defer log.push("inner")
        let xs = arena.slice(2, n?)
        return Ok(xs.sum())
    }
}
fn main() needs { io } {
    let mut log: [str] = []
    assert read(None, mut log) == None
    assert read(Some(8), mut log) == Some(9)
    assert convert(Err("no"), mut log) == Err("no")
    assert convert(Ok(6), mut log) == Ok(12)
    print(log.join("|"))
}
"#, "read|read|inner|outer|inner|outer\n");
}

#[test]
fn generic_methods_nested_tags_and_mutual_recursion() {
    parity(&ALL, r#"
struct Cell<T> { value: T }
impl<T> Cell<T> {
    fn swap(mut self, next: T) -> T {
        let before = self.value
        self.value = next
        return before
    }
}
fn identity<T>(x: T) -> T { return x }
fn even(n: i64) -> bool { return if n == 0 { true } else { odd(n - 1) } }
fn odd(n: i64) -> bool { return if n == 0 { false } else { even(n - 1) } }
fn fib(n: i64) -> i64 {
    if n < 2 { return n }
    return fib(n - 1) + fib(n - 2)
}
fn main() needs { io } {
    let mut x = Cell<i64>(value: fib(10))
    let prev = x.swap(7)
    let nested = Cell<Cell<i64>>(value: x)
    let tagged: Result<Option<i64>, str> = Ok(Some(identity(nested.value.value)))
    assert tagged == Ok(Some(7))
    print(prev, identity("ok"), even(prev), odd(13))
}
"#, "55 ok false true\n");
}

#[test]
fn evaluation_order_in_calls_literals_assignments_and_short_circuits() {
    parity(&ALL, r#"
struct Point {
    x: i64
    y: i64
}
fn tick(mut seq: i64) -> i64 { seq += 1; return seq }
fn digits(a: i64, b: i64, c: i64) -> i64 { return a * 100 + b * 10 + c }
fn main() needs { io } {
    let mut seq = 0
    let abc = digits(tick(mut seq), tick(mut seq), tick(mut seq))
    let p = Point(y: tick(mut seq), x: tick(mut seq))
    assert p.x == 5 and p.y == 4 and abc == 123
    let mut points = [p]
    points[tick(mut seq) - 6].x += tick(mut seq)
    let mut cells = [1]
    cells[tick(mut seq) - 8] = tick(mut seq)
    let a = false and tick(mut seq) > 0
    let b = true or tick(mut seq) > 0
    assert not a and b and seq == 9
    print(abc, points[0].x, cells[0], seq)
}
"#, "123 12 9 9\n");
}

#[test]
fn captured_callbacks_and_immutable_bytes_in_vm() {
    parity(&[Engine::Vm], r#"
fn main() needs { io } {
    let scale = 3
    let source = [1, 2, 3, 4]
    let products = source.map(|n| n * scale)
    let kept = products.filter(|v| v > 6)
    assert kept.any(|n| n == 12)
    let data: bytes = bytes("π!")
    print(kept.sum(), data[0], data[1], data[2])
}
"#, "21 207 128 33\n");
}

#[test]
fn tables_keep_indices_stable_while_pools_retire_stale_handles() {
    parity(&ALL, r#"
fn main() needs { io } {
    let mut table = Table<i64>.new()
    let first = table.add(3)
    for i in 0..100 { let index = table.add(i) }
    let snapshot = table.copy()
    assert table == snapshot and first.raw() == 0
    table[first] = 7
    assert snapshot[first] == 3 and table != snapshot
    let mut pool: Pool<i64> = Pool.new(1)
    let old_id = match pool.insert(7) { Some(id) => id, None => return }
    assert pool.insert(9) == None
    assert pool.remove(old_id) == Some(7)
    let new_id = match pool.insert(11) { Some(id) => id, None => return }
    assert old_id.index == new_id.index and old_id.gen != new_id.gen
    assert pool.get(old_id) == None and not pool.set(old_id, 15)
    assert pool.get(new_id) == Some(11)
    print(table.len(), table[first], pool.len())
}
"#, "101 7 1\n");
}

#[test]
fn command_io_preserves_nuls_empty_arguments_and_nonzero_status() {
    let p = Project::new(r#"
fn command() -> Result<i64, str> needs { io } {
    let values = args()?
    assert values == ["", "two words", "π"]
    let text = read_stdin()?
    assert text.len() == 6 and text.byte_at(1) == 0
    print(text, values.join("|"))
    return eprint("done")
}
fn main() needs { io } {
    match command() {
        Ok(n) { assert n == 5; exit(9) }
        Err(e) { print(e); exit(1) }
    }
}
"#);
    for engine in ALL {
        let Some(mut cmd) = p.prepare(engine) else { continue };
        cmd.args(["", "two words", "π"]);
        exact(engine, &run(&mut cmd, "a\0🦀".as_bytes()), 9, "a\0🦀 |two words|π\n", "done\n");
    }
}

#[test]
fn strbuf_equality_uses_identity_in_lists_and_directly() {
    parity(&common::HOSTS, r#"
fn main() needs { io } {
    let a = StrBuf.new(8)
    let b = StrBuf.new(8)
    a.push("same")
    b.push("same")
    let xs = [a]
    let ys = [a]
    let zs = [b]
    print(a == a, a != b, xs == ys, xs != zs)
}
"#, "true true true true\n");
}

#[test]
fn untyped_branch_literals_and_slice_of_sets_compile_natively() {
    parity(&common::HOSTS, r#"
fn pick(flag: bool) -> (Option<i64>, [str], (Option<i64>, Option<str>)) {
    let a = if flag { None } else { Some(7) }
    let b = if flag { [] } else { ["ok"] }
    let c = if flag { (None, None) } else { (Some(3), Some("hi")) }
    return (a, b, c)
}
fn main() needs { io } {
    let (a, b, c) = pick(false)
    let mut nums = [1, 2]
    nums[0] = 9
    let mut sets: [Set<i64>] = []
    let mut s = Set<i64>.new()
    s.insert(nums[0])
    sets.push(s)
    print(a.unwrap_or(0), b.len(), c.0.unwrap_or(0), sets[0].contains(9))
}
"#, "7 1 3 true\n");
}

#[test]
fn moved_heap_strings_stay_alive_across_inline_calls() {
    parity(&common::HOSTS, r#"
fn make(tag: str) -> str {
    let sb = StrBuf.new(36)
    sb.push("hello-")
    sb.push(tag)
    sb.push("-012345678901234567890123456789")
    return sb.to_str()
}
fn main() needs { io } {
    assert make("a") != make("b")
    assert make("a") < make("b")
    print("cat=" + make("a") + "|" + make("b"))
}
"#, "cat=hello-a-012345678901234567890123456789|hello-b-012345678901234567890123456789\n");
}
