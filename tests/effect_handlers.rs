pub mod common;

use common::{HOSTS, Project, check, parity, rejects};
use std::process::Command;
use std::time::Instant;

const CLOCK: &str = r#"
effect Clock { fn now() -> i64 }
struct Fixed { tick: i64 }
impl Clock for Fixed {
    fn now(self) -> i64 { return self.tick }
}
struct SystemClock { offset: i64 }
impl Clock for SystemClock {
    fn now(self) -> i64 needs { clock } { return now_ms() + self.offset }
}
fn read_tick() -> i64 needs { Clock } { return Clock.now() }
fn twice() -> i64 needs { Clock } { return read_tick() + read_tick() }
"#;

#[test]
fn one_client_runs_under_real_and_fake_bindings_with_lexical_shadowing() {
    let source = format!("{CLOCK}\n{}", r#"
fn main() needs { io, clock } {
    handle Clock with Fixed(tick: 11) {
        print(twice())
        handle Clock with Fixed(tick: 4) { print(twice()) }
        handle Clock with SystemClock(offset: 0) { assert read_tick() > 0 }
        print(read_tick())
    }
}
"#);
    let report = check(&source, 0);
    assert!(!report.contains("unused_need"), "{report}");
    parity(&HOSTS, &source, "22\n8\n11\n");
}

#[test]
fn multi_operation_handler_shares_state_and_evaluates_the_provider_once() {
    let source = format!("{CLOCK}\n{}", r#"
effect Store {
    fn get(key: str) -> Option<str>
    fn put(key: str, value: str)
}
struct Memory { data: Map<str, str> }
impl Store for Memory {
    fn get(self, key: str) -> Option<str> { return self.data.get(key) }
    fn put(self, key: str, value: str) { self.data.set(key, value) }
}
fn create() -> Memory needs { io } {
    print("create")
    return Memory(data: {})
}
fn save(key: str) needs { Clock, Store } { Store.put(key, to_str(Clock.now())) }
fn main() needs { io } {
    handle Store with create() {
        assert Store.get("x") == None
        handle Clock with Fixed(tick: 17) { save("x") }
        handle Store with Memory(data: {}) {
            assert Store.get("x") == None
            Store.put("x", "inner")
            print(Store.get("x").unwrap_or("lost"))
        }
        print(Store.get("x").unwrap_or("lost"))
    }
}
"#);
    parity(&HOSTS, &source, "create\ninner\n17\n");
}

#[test]
fn try_early_return_and_defer_restore_the_callers_handler() {
    let source = format!("{CLOCK}\n{}", r#"
fn fetch(input: Result<i64, str>) -> Result<i64, str> needs { io } {
    handle Clock with Fixed(tick: 3) {
        defer print(read_tick())
        let n = input?
        return Ok(n + read_tick())
    }
}
fn main() needs { io } {
    handle Clock with Fixed(tick: 42) {
        assert fetch(Err("missing")) == Err("missing")
        print(read_tick())
        assert fetch(Ok(5)) == Ok(8)
        print(read_tick())
    }
}
"#);
    parity(&HOSTS, &source, "3\n42\n3\n42\n");
}

#[test]
fn recursive_calls_and_loop_exits_preserve_the_selected_instance() {
    parity(&HOSTS, &format!("{CLOCK}\n{}", r#"
fn count(n: i64) -> i64 needs { Clock } {
    if n == 0 { return Clock.now() }
    return read_tick() + count(n - 1)
}
fn main() needs { io } {
    handle Clock with Fixed(tick: 7) {
        for i in 0..4 {
            handle Clock with Fixed(tick: i) {
                if i == 0 { continue }
                if i == 2 { break }
                print(count(3))
            }
            print(read_tick())
        }
        print(read_tick())
    }
}
"#), "4\n7\n7\n");
}

#[test]
fn unhandled_operations_and_transitive_requirements_are_static_errors() {
    for (i, f) in [
        "fn bad() -> i64 { return Clock.now() }",
        "fn bad() -> i64 { return twice() }",
        "fn bad() -> i64 needs { clock } { return read_tick() }",
        "fn bad() -> i64 { handle Clock with Fixed(tick: 0) { let x = read_tick() }; return read_tick() }",
        "fn bad() { handle Clock with SystemClock(offset: 0) { let n = twice() } }",
        "fn bad() { handle Clock with Fixed(tick: 0) { let n = now_ms() } }",
    ].iter().enumerate() {
        let report = check(&format!("{CLOCK}\n{f}"), 1);
        let need = if i < 4 { "Clock" } else { "clock" };
        assert!(report.contains("\"code\":\"missing_capability\"") && report.contains(&format!("needs {{ {need} }}")), "{report}");
    }
    rejects(&format!("{CLOCK}\nfn main() needs {{ Clock }} {{ let n = read_tick() }}"), "unhandled_effect");
}

#[test]
fn handler_contracts_require_complete_unambiguous_matching_operations() {
    for (body, code) in [
        ("impl Clock for Wrong { fn other(self) -> i64 { return 1 } }", "handler_missing_operation"),
        ("impl Clock for Wrong { fn now(self) -> str { return \"x\" } }", "handler_signature"),
        ("impl Clock for Wrong { fn now(self, n: i64) -> i64 { return n } }", "handler_signature"),
        ("fn bad() { handle Clock with Wrong(x: 1) { let n = twice() } }", "handler_type"),
        ("effect Clock { fn next() -> i64 }", "duplicate_effect"),
        ("fn bad() needs { Clock } { let n = Clock.later() }", "unknown_operation"),
        ("fn bad() needs { Clock } { let n = Clock.now(1) }", "arity_mismatch"),
        ("fn bad() { handle net with Wrong(x: 1) {} }", "unhandleable_capability"),
        (r#"
fn bad() needs { async } {
    handle Clock with Fixed(tick: 1) { scope { spawn worker() } }
}
fn worker() needs { Clock } { let n = read_tick() }
"#, "handler_escape"),
    ] {
        let source = format!("{CLOCK}\nstruct Wrong {{ x: i64 }}\n{body}");
        rejects(&source, code);
    }
}

#[test]
fn selected_provider_cannot_hide_a_suspending_operation_inside_a_lock() {
    rejects(&format!("{CLOCK}\n{}", r#"
struct Slow { delay: i64 }
impl Clock for Slow {
    fn now(self) -> i64 needs { clock } { sleep_ms(self.delay); return 0 }
}
fn bad(m: Mutex<i64>) needs { clock } {
    handle Clock with Slow(delay: 1) {
        lock m as value { assert read_tick() == value }
    }
}
"#), "suspend_in_lock");
}

const MIX: &str = r#"
struct Mixer { salt: i64 }
impl Mixer {
    fn mix(self, word: i64) -> i64 {
        return (((word ^ (word >> 13)) * 1664525) + self.salt) & 2147483647
    }
}
"#;

fn build_kernel(handled: bool) -> Project {
    let (extra, signature, step, call) = if handled {
        (r#"
effect Transform { fn step(word: i64) -> i64 }
impl Transform for Mixer {
    fn step(self, word: i64) -> i64 { return self.mix(word) }
}
"#, "seed: i64) -> i64 needs { Transform }", "Transform.step(x)",
         "handle Transform with m { print(kernel(seed)) }")
    } else {
        ("", "seed: i64, m: Mixer) -> i64", "m.mix(x)", "print(kernel(seed, m))")
    };
    let source = format!(r#"{MIX}
{extra}
fn kernel({signature} {{
    let mut x = seed
    for i in 0..64000000 {{ x = {step} }}
    return x
}}
fn main() needs {{ io }} {{
    let m = Mixer(salt: black_box(1013904223))
    let seed = black_box(7)
    {call}
}}
"#);
    let p = Project::new(&source);
    p.prepare(common::Engine::Release).unwrap();
    p
}

#[test]
fn release_handler_dispatch_is_within_five_percent_of_direct_calls() {
    let mut x = 7_i64;
    for _ in 0..64_000_000 {
        x = (((x ^ (x >> 13)) * 1664525) + 1013904223) & 2147483647;
    }
    let expected = format!("{x}\n");
    let projects = [build_kernel(false), build_kernel(true)];
    let mut times = [Vec::new(), Vec::new()];
    for round in 0..10 {
        for index in [round % 2, 1 - round % 2] {
            let mut cmd = Command::new("timeout");
            cmd.current_dir(&projects[index].0).args(["15s", "./program-release"]);
            let start = Instant::now();
            let out = cmd.output().unwrap();
            let elapsed = start.elapsed().as_nanos();
            common::exact(common::Engine::Release, &out, 0, &expected, "");
            if round > 0 { times[index].push(elapsed); }
        }
    }
    eprintln!("direct and handled wall ns {times:?}");
    for t in &mut times { t.sort_unstable(); }
    assert!(100 * times[1][4] <= 105 * times[0][4], "{times:?}");
}

#[test]
fn magic_test_supports_custom_handlers_alongside_existing_test_providers() {
    let p = Project::new(&format!("{CLOCK}\n{}", r#"
test "custom" {
    handle Clock with Fixed(tick: 19) { assert twice() == 38 }
}
test "builtin" with fake_clock(4000), capture_io {
    handle Clock with SystemClock(offset: 2) {
        print(read_tick())
        advance_clock(25)
        assert read_tick() == 4027
    }
    assert captured_output() == "4002"
}
"#));
    let out = p.cli("test", &["main.mg", "--json"], 0);
    let report = String::from_utf8(out.stdout).unwrap();
    assert!(report.contains(r#""passed":2,"failed":0,"timed_out":0"#), "{report}");
}
