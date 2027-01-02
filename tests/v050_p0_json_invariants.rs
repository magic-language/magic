#![forbid(unsafe_code)]

pub mod common;

use common::{ALL, Engine, Project, accepts, exact, parity, run};

#[test]
fn count_and_range_invariants_enforced_across_all_engines() {
    let source = r##"
struct Count {
    n: i64
    invariant n >= 0
}

struct Range {
    lo: i64
    hi: i64
    invariant lo <= hi
}

struct Bounded {
    lo: i64
    hi: i64
    invariant lo >= 0
    invariant lo <= hi
}

struct Plain {
    n: i64
}

fn check_count(text: str) -> str {
    match json_decode<Count>(text) {
        Ok(c) { return f"ok:{c.n}" }
        Err(e) { return f"err:{e}" }
    }
}

fn check_range(text: str) -> str {
    match json_decode<Range>(text) {
        Ok(r) { return f"ok:{r.lo}..{r.hi}" }
        Err(e) { return f"err:{e}" }
    }
}

fn check_bounded(text: str) -> str {
    match json_decode<Bounded>(text) {
        Ok(b) { return f"ok:{b.lo}..{b.hi}" }
        Err(e) { return f"err:{e}" }
    }
}

fn main() needs { io } {
    let bad_count = check_count("{\"n\":-1}")
    assert bad_count.starts_with("err:") and bad_count.contains("invariant")
    print(bad_count)
    print(check_count("{\"n\":0}"))

    let bad_range = check_range("{\"lo\":5,\"hi\":2}")
    assert bad_range.starts_with("err:") and bad_range.contains("invariant")
    print(bad_range)
    print(check_range("{\"lo\":2,\"hi\":5}"))

    print(check_bounded("{\"lo\":-1,\"hi\":5}"))
    print(check_bounded("{\"lo\":6,\"hi\":2}"))
    print(check_bounded("{\"lo\":0,\"hi\":2}"))

    match json_decode<Plain>("{\"n\":-99}") {
        Ok(p) { print(f"plain:{p.n}") }
        Err(e) { print(f"err:{e}") }
    }
}
"##;
    parity(
        &ALL,
        source,
        concat!(
            "err:invariant violated for Count\n",
            "ok:0\n",
            "err:invariant violated for Range\n",
            "ok:2..5\n",
            "err:invariant violated for Bounded\n",
            "err:invariant violated for Bounded\n",
            "ok:0..2\n",
            "plain:-99\n",
        ),
    );
}

#[test]
fn nested_containers_defaults_and_duplicate_keys_across_all_engines() {
    let source = r##"
struct Count {
    n: i64
    invariant n >= 0
}

struct DirectHolder {
    count: Count
}

struct OptHolder {
    count: Option<Count>
}

struct BadDefault {
    @json("n", default: -1)
    n: i64
    invariant n >= 0
}

fn main() needs { io } {
    match json_decode<DirectHolder>("{\"count\":{\"n\":-1}}") {
        Ok(_) { print("unexpected") }
        Err(e) {
            assert e.contains("invariant") and e.contains("count")
            print(e)
        }
    }
    match json_decode<DirectHolder>("{\"count\":{\"n\":7}}") {
        Ok(h) { print(f"direct:{h.count.n}") }
        Err(e) { print(e) }
    }

    match json_decode<Option<Count>>("null") {
        Ok(opt) {
            match opt {
                None { print("opt:none") }
                Some(_) { print("unexpected") }
            }
        }
        Err(_) { print("unexpected") }
    }
    match json_decode<Option<Count>>("{\"n\":-1}") {
        Ok(_) { print("unexpected") }
        Err(e) {
            assert e.contains("invariant")
            print(e)
        }
    }
    match json_decode<Option<Count>>("{\"n\":3}") {
        Ok(opt) {
            match opt {
                Some(c) { print(f"opt:{c.n}") }
                None { print("unexpected") }
            }
        }
        Err(_) { print("unexpected") }
    }
    match json_decode<OptHolder>("{\"count\":{\"n\":-4}}") {
        Ok(_) { print("unexpected") }
        Err(e) {
            assert e.contains("invariant") and e.contains("count")
            print(e)
        }
    }

    match json_decode<[Count]>("[{\"n\":1},{\"n\":-2}]") {
        Ok(_) { print("unexpected") }
        Err(e) {
            assert e.contains("invariant") and e.contains("[1]")
            print(e)
        }
    }
    match json_decode<[Count]>("[{\"n\":0},{\"n\":4}]") {
        Ok(xs) { print(f"list:{xs.len()}:{xs[1].n}") }
        Err(e) { print(e) }
    }

    match json_decode<Map<str, Count>>("{\"good\":{\"n\":1},\"bad\":{\"n\":-3}}") {
        Ok(_) { print("unexpected") }
        Err(e) {
            assert e.contains("invariant") and e.contains("bad")
            print(e)
        }
    }
    match json_decode<Map<str, Count>>("{\"ok\":{\"n\":9}}") {
        Ok(m) { print(f"map:{m.len()}") }
        Err(e) { print(e) }
    }

    match json_decode<BadDefault>("{}") {
        Ok(_) { print("unexpected") }
        Err(e) {
            assert e.contains("invariant")
            print(e)
        }
    }
    match json_decode<BadDefault>("{\"n\":11}") {
        Ok(b) { print(f"default_ok:{b.n}") }
        Err(e) { print(e) }
    }

    match json_decode<Count>("{\"n\":-1,\"n\":5}") {
        Ok(c) { print(f"dup_ok:{c.n}") }
        Err(e) { print(e) }
    }
    match json_decode<Count>("{\"n\":5,\"n\":-1}") {
        Ok(_) { print("unexpected") }
        Err(e) {
            assert e.contains("invariant")
            print(e)
        }
    }
}
"##;
    parity(
        &ALL,
        source,
        concat!(
            "count: invariant violated for Count\n",
            "direct:7\n",
            "opt:none\n",
            "invariant violated for Count\n",
            "opt:3\n",
            "count: invariant violated for Count\n",
            "[1]: invariant violated for Count\n",
            "list:2:4\n",
            "bad: invariant violated for Count\n",
            "map:1\n",
            "invariant violated for BadDefault\n",
            "default_ok:11\n",
            "dup_ok:5\n",
            "invariant violated for Count\n",
        ),
    );
}

#[test]
fn verified_callee_receives_valid_decoded_count() {
    let source = r##"
struct Count {
    n: i64
    invariant n >= 0
}

fn value(c: Count) -> i64 {
    ensures result >= 0
    return c.n
}

fn main() needs { io } {
    match json_decode<Count>("{\"n\":42}") {
        Ok(c) { print(value(c)) }
        Err(e) { print(e) }
    }
    match json_decode<Count>("{\"n\":-9}") {
        Ok(c) { print(value(c)) }
        Err(e) {
            assert e.contains("invariant")
            print(e)
        }
    }
}
"##;
    accepts(source);
    parity(&ALL, source, "42\ninvariant violated for Count\n");
}

#[test]
fn managed_fields_failing_invariant_have_zero_leaks() {
    let source = r##"
struct Payload {
    label: str
    items: [i64]
    tag: str
    invariant label.len() > 0 and items.len() > 0
}

struct Envelope {
    title: str
    payload: Payload
    extras: [Payload]
    by_key: Map<str, Payload>
}

fn main() needs { io } {
    let long_a = "alpha-heap-allocated-string-past-sso-threshold-0123456789"
    let long_b = "beta-heap-allocated-string-past-sso-threshold-0123456789"
    let good_p = "{\"label\":\"" + long_a + "\",\"items\":[1,2,3,4],\"tag\":\"" + long_b + "\"}"
    let bad_empty_label = "{\"label\":\"\",\"items\":[10,20,30],\"tag\":\"" + long_b + "\"}"
    let bad_empty_items = "{\"label\":\"" + long_a + "\",\"items\":[],\"tag\":\"" + long_b + "\"}"
    let bad_dup = "{\"label\":\"" + long_a + "\",\"items\":[1,2],\"tag\":\"" + long_b + "\",\"items\":[]}"
    let bad_env_direct = "{\"title\":\"" + long_a + "\",\"payload\":" + bad_empty_label + ",\"extras\":[],\"by_key\":{}}"
    let bad_env_list = "{\"title\":\"" + long_a + "\",\"payload\":" + good_p + ",\"extras\":[" + good_p + "," + bad_empty_items + "],\"by_key\":{}}"
    let bad_env_map = "{\"title\":\"" + long_a + "\",\"payload\":" + good_p + ",\"extras\":[" + good_p + "],\"by_key\":{\"ok\":" + good_p + ",\"bad\":" + bad_empty_label + "}}"
    let good_env = "{\"title\":\"" + long_a + "\",\"payload\":" + good_p + ",\"extras\":[" + good_p + "],\"by_key\":{\"ok\":" + good_p + "}}"

    for i in 0..50 {
        let r1 = json_decode<Payload>(bad_empty_label)
        assert r1.is_err()
        let r2 = json_decode<Payload>(bad_empty_items)
        assert r2.is_err()
        let r3 = json_decode<Payload>(bad_dup)
        assert r3.is_err()
        let r4 = json_decode<Envelope>(bad_env_direct)
        assert r4.is_err()
        let r5 = json_decode<Envelope>(bad_env_list)
        assert r5.is_err()
        let r6 = json_decode<Envelope>(bad_env_map)
        assert r6.is_err()
        match json_decode<Envelope>(good_env) {
            Ok(env) { assert env.extras.len() == 1 and env.by_key.len() == 1 }
            Err(e) { print(e) }
        }
    }
    print("clean")
}
"##;
    parity(&ALL, source, "clean\n");

    #[cfg(target_os = "linux")]
    {
        use std::fs;
        use std::process::Command;

        for gear in ["--dev", "--release"] {
            let p = Project::new(source);
            let mut build = p.magic("build");
            for key in ["MAGIC_CC_ARCH", "MAGIC_CC_FLAGS", "MAGIC_CC_LTO", "MAGIC_CC_SINGLE_TU", "MAGIC_CC_SHARDS"] {
                build.env_remove(key);
            }
            let out = run(
                build
                    .env("MAGIC_CC_SINGLE_TU", "1")
                    .env("MAGIC_CC_FLAGS", "-fsanitize=address -fno-omit-frame-pointer")
                    .args([gear, "main.mg", "-o", "sanitized"]),
                b"",
            );
            assert!(out.status.success(), "{gear} {out:?}");
            assert!(fs::read(p.0.join("sanitized")).unwrap().windows(11).any(|w| w == b"__asan_init"));
            let mut cmd = Command::new(p.0.join("sanitized"));
            cmd.current_dir(&p.0)
                .env("ASAN_OPTIONS", "detect_leaks=1:halt_on_error=1")
                .env("LSAN_OPTIONS", "exitcode=23");
            let engine = if gear == "--dev" { Engine::Dev } else { Engine::Release };
            exact(engine, &run(&mut cmd, b""), 0, "clean\n", "");
        }
    }
}
