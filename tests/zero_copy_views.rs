pub mod common;

use common::{Engine, HOSTS, Project, accepts, parity, rejects, run};

#[test]
fn byte_subviews_use_relative_offsets_and_preserve_binary_data() {
    parity(&HOSTS, r#"
fn inspect(v: BytesView) -> i64 {
    let mid = v.slice(1, 5)
    let prefix: [u8] = [0, 255]
    let suffix: [u8] = [128]
    assert mid.len() == 4 and mid[0] == 0 and mid[1] == 255
    assert mid.starts_with(bytes_view(prefix)) and mid.ends_with(bytes_view(suffix))
    assert not mid.ends_with(bytes_view(prefix)) and mid != v
    assert mid.slice(0, 2) == bytes_view(prefix)
    assert mid.find_byte(0, 0) == 0 and mid.find_byte(0, 1) == 2
    assert mid.find_byte(255, 2) == -1 and mid.find_byte(0, 4) == -1
    assert mid.slice(4, 4).len() == 0 and mid.utf8() == None
    assert hex_encode(mid.to_owned()) == "00ff0080"
    return i64(mid[3])
}
fn main() needs { io } {
    let data: [u8] = [99, 0, 255, 0, 128, 88]
    print(inspect(bytes_view(data)))
}
"#, "128\n");
}

#[test]
fn utf8_indices_are_bytes_and_subviews_keep_character_boundaries() {
    parity(&HOSTS, r#"
fn main() needs { io } {
    let short_owner = to_str(black_box(12345))
    let short = str_view(short_owner).slice(1, 4)
    let other = to_str(black_box(99001))
    assert short == str_view("234") and other == "99001"
    let text = "aπ🌍z"
    let v: StrView = str_view(text)
    assert v.len() == 8 and v[1] == 207 and v[2] == 128
    assert v.slice(1, 7) == str_view("π🌍")
    assert v.starts_with(str_view("aπ")) and v.ends_with(str_view("🌍z"))
    assert v.find_byte(122, 0) == 7 and v.find_byte(120, 1) == -1
    assert v.slice(8, 8) == str_view("") and v != str_view("aπ")
    let bytes = str_to_bytes(text)
    match bytes_view(bytes).utf8() {
        Some(decoded) { assert decoded == v; print(decoded.slice(1, 7).to_owned()) }
        None { assert false }
    }
}
"#, "π🌍\n");
}

#[test]
fn splitting_preserves_empty_fields_and_only_consumes_the_first_delimiter() {
    parity(&HOSTS, r#"
fn main() needs { io } {
    let data: [u8] = [0, 120, 0, 255]
    let buf = bytes_view(data)
    match buf.split_once(0) {
        Some(parts) {
            let (left, right) = parts
            assert left.len() == 0 and right == buf.slice(1, 4)
            assert right.find_byte(0, 0) == 1 and right.split_once(44) == None
        }
        None { assert false }
    }
    let line = str_view("key=π=")
    match line.split_once(61) {
        Some(parts) {
            let (key, rest) = parts
            assert key == str_view("key") and rest == str_view("π=")
            match rest.split_once(61) {
                Some(pair) {
                    let (value, tail) = pair
                    assert tail.len() == 0 and tail.split_once(61) == None
                    print(value.to_owned())
                }
                None { assert false }
            }
        }
        None { assert false }
    }
    assert line.split_once(207) == None
}
"#, "π\n");
}

#[test]
fn decimal_tokens_are_strict_checked_i64_on_both_views() {
    parity(&HOSTS, r#"
fn verify(s: str, expected: Option<i64>) {
    let data = str_to_bytes(s)
    assert str_view(s).parse_i64() == expected
    assert bytes_view(data).parse_i64() == expected
}
fn main() needs { io } {
    verify("+0012", Some(12))
    verify("-0", Some(0))
    verify("-9223372036854775808", Some(-9223372036854775808))
    verify("9223372036854775807", Some(9223372036854775807))
    for bad in ["", "-", "+", " 1", "4 ", "2x", "1_2", "π", "9223372036854775808", "-9223372036854775809"] {
        verify(bad, None)
    }
    let binary: [u8] = [49, 0, 50]
    assert bytes_view(binary).parse_i64() == None
    print(str_view("id:-123,").slice(3, 7).parse_i64().unwrap_or(0))
}
"#, "-123\n");
}

#[test]
fn views_are_lexical_and_owned_copies_can_cross_a_return() {
    parity(&HOSTS, r#"
struct Token { text: StrView }
fn owned(s: str) -> str {
    let token = Token(text: str_view(s).slice(0, 2))
    let parts: [StrView] = [token.text]
    let by_name: Map<str, StrView> = {"part": parts[0]}
    return by_name.get("part").unwrap_or(token.text).to_owned()
}
fn main() needs { io } {
    let mut xs: [u8] = [65, 66, 67]
    let mut saved: [u8] = []
    if xs.len() == 3 {
        let v = bytes_view(xs)
        saved = v.slice(1, 3).to_owned()
    }
    xs[1] = 100
    xs.push(33)
    for x in xs.view(0, 1) { assert x == 65 }
    print(owned("ok!"), hex_encode(saved), hex_encode(xs))
}
"#, "ok 4243 41644321\n");
}

#[test]
fn borrowed_results_cannot_escape_directly_through_wrappers_or_try() {
    for source in [
        "fn bad(b: [u8]) -> BytesView { return bytes_view(b) }",
        "fn bad(v: StrView) -> StrView { return v }",
        "fn bad() -> StrView { return str_view(\"static\") }",
        "fn bad(s: str) -> Option<StrView> { return Some(str_view(s).slice(0, 0)) }",
        "struct Row { part: BytesView } fn bad(b: [u8]) -> Row { return Row(part: bytes_view(b)) }",
        "fn bad(s: str) -> [StrView] { let a: [StrView] = []; a.push(str_view(s)); return a }",
        "fn bad(x: Result<i64, BytesView>) -> Result<i64, BytesView> { let n = x?; return Ok(n) }",
        "fn bad(b: [u8]) -> Map<str, BytesView> { let m: Map<str, BytesView> = {}; m.set(\"k\", bytes_view(b)); return m }",
    ] {
        rejects(source, "view_escape");
    }
}

#[test]
fn inner_borrows_do_not_flow_into_outer_bindings_or_reachable_storage() {
    let head = r#"
struct Holder { token: StrView }
fn stash(xs: [StrView], token: StrView) { xs.push(token) }
fn forward(xs: [StrView], token: StrView) { stash(xs, token) }
fn bad(s: str, flag: bool) {
    let mut saved = str_view(s)
    let mut box = Holder(token: saved)
    let rows: [StrView] = []
    let dict: Map<str, StrView> = {}
    let alias = rows
    if flag {
        let other = "inner"
        let part = str_view(other)
"#;
    for stmt in [
        "saved = part",
        "box.token = part",
        "rows.push(part)",
        "dict.set(\"k\", part)",
        "forward(alias, part)",
        "saved = str_view(s)",
    ] {
        rejects(&format!("{head}\n{stmt}\n}}\n}}"), "view_escape");
    }
    accepts(&format!("{head}\nforward(alias, saved)\n}}\n}}"));
}

#[test]
fn task_and_shared_state_publication_are_rejected_even_with_a_join() {
    for stmt in [
        "let ch: chan<BytesView> = chan(1); send(ch, v)",
        "let ch: chan<Option<BytesView>> = chan(1); send(ch, Some(v))",
        "let m = Mutex.new(v)",
        "scope { spawn use_view(v) }",
    ] {
        rejects(&format!(r#"
fn use_view(v: BytesView) {{ assert v.len() > 0 }}
fn bad(data: [u8]) needs {{ async }} {{ let v = bytes_view(data); {stmt} }}
"#), "view_escape");
    }
}

#[test]
fn the_backing_storage_is_frozen_through_aliases_and_calls() {
    for mutation in [
        "data[0] = 1",
        "alias.push(3)",
        "rows[0].push(4)",
        "grow(alias)",
        "data = [5]",
    ] {
        rejects(&format!(r#"
fn grow(xs: [u8]) {{ xs.push(2) }}
fn bad() {{
    let mut data: [u8] = [8]
    let alias = data
    let rows = [alias]
    let v = bytes_view(data)
    {mutation}
    assert v[0] == 8
}}
"#), "cannot_mutate_viewed");
    }
    rejects("fn bad() { let mut s = \"a\"; let v = str_view(s); s = \"b\"; assert v[0] == 97 }", "cannot_mutate_viewed");
    rejects("fn bad(b: [u8]) { let mut v = bytes_view(b); v[0] = 1 }", "readonly_mutation");
    rejects("fn bad(n: i64) { let v = str_view(to_str(n)) }", "view_temporary");
    rejects("fn bad(b: [u8]) { let v = bytes_view(b.copy()) }", "view_temporary");
    accepts("fn ok(b: [u8]) { let v = bytes_view(b); let other = b.copy(); other.push(1); assert v.len() == b.len() }");
}

#[test]
fn invalid_ranges_and_mid_codepoint_slices_trap_in_every_host() {
    let p = Project::new(r#"
fn main() needs { io } {
    let argv = args().unwrap_or(["missing"])
    let data: [u8] = [3, 4]
    let b = bytes_view(data)
    let s = str_view("πx")
    if argv[0] == "index" { print(b[black_box(2)]) }
    if argv[0] == "negative" { print(b.slice(black_box(-1), 1).len()) }
    if argv[0] == "reversed" { print(b.slice(black_box(2), 1).len()) }
    if argv[0] == "past" { print(s.slice(0, black_box(4)).len()) }
    if argv[0] == "start" { print(s.slice(black_box(1), 2).len()) }
    if argv[0] == "end" { print(s.slice(0, black_box(1)).len()) }
    print("unexpected")
}
"#);
    for engine in HOSTS {
        let base = p.prepare(engine).unwrap();
        for case in ["index", "negative", "reversed", "past", "start", "end"] {
            let mut cmd = std::process::Command::new(base.get_program());
            cmd.args(base.get_args()).arg(case).current_dir(&p.0).env("MAGIC_NO_CACHE", "1");
            let out = run(&mut cmd, b"");
            let marker = if matches!(case, "start" | "end") { "UTF-8 boundary" } else { "out of bounds" };
            assert_eq!(out.status.code(), Some(if engine == Engine::Vm { 1 } else { 101 }), "{engine:?} {case} {out:?}");
            assert!(out.stdout.is_empty() && String::from_utf8_lossy(&out.stderr).contains(marker), "{engine:?} {case} {out:?}");
        }
    }
}

#[test]
fn native_views_point_into_the_original_buffers_at_the_exact_byte_offset() {
    use std::fs;
    use std::process::Command;

    let p = Project::new(r#"
fn viewproof(data: [u8], text: str, a: BytesView, b: StrView) -> i64 {
    let mut n = 0
    for i in 0..a.len() {
        assert data[i + 2] == a[i]
        n += i64(a[i])
    }
    assert b.len() == 4 and text.len() > 24
    return n
}
fn main() needs { io } {
    let data: [u8] = [0, 1, 2, 255, 0, 7]
    let text = "prefix-word-followed-by-a-long-runtime-string-" + to_str(black_box(7))
    let a = bytes_view(data).slice(1, 6).slice(1, 4)
    let b = str_view(text).slice(7, 11)
    print(viewproof(data, text, a, b))
}
"#);
    let build = p.magic("build").args(["--release", "main.mg", "-o", "normal"])
        .env("TMPDIR", &p.0).env("MAGIC_CC_SINGLE_TU", "1")
        .env("MAGIC_CC_FLAGS", "-save-temps=obj").output().unwrap();
    assert!(build.status.success(), "{build:?}");
    common::exact(Engine::Release, &run(&mut Command::new(p.0.join("normal")), b""), 0, "257\n", "");
    let unit = fs::read_dir(&p.0).unwrap().map(|f| f.unwrap().path())
        .find(|f| f.extension().is_some_and(|s| s == "i")).expect("missing Clang preprocessed unit");
    let mut c = fs::read_to_string(&unit).unwrap();
    let signature = c.lines().find(|s| s.contains("int64_t mg_fn_viewproof(") && s.trim_end().ends_with('{'))
        .expect("viewproof definition");
    let args = signature.split_once("mg_fn_viewproof(").unwrap().1.split_once(')').unwrap().0;
    let names: Vec<_> = args.split(',').map(|s| s.split_whitespace().last().unwrap()).collect();
    assert_eq!(names.len(), 4);
    let (bytes, text, a, b) = (names[0], names[1], names[2], names[3]);
    let guard = format!(r#"
_Static_assert(sizeof({a}) == 16 && sizeof({b}) == 16, "two words per view");
return {a}.len == 3 && {b}.len == 4 &&
    (const void *){a}.data == (const void *)({bytes}.data + 2) &&
    (const void *){b}.data == (const void *)(mg_str_ptr(&{text}) + 7) ? 9090 : -1;
"#);
    let at = c.find(signature).unwrap() + signature.len();
    c.insert_str(at, &guard);
    p.write("identity.i", &c);
    let audit = Command::new("clang").current_dir(&p.0)
        .args(["-std=c11", "-O2", "identity.i", "-o", "identity", "-lm", "-pthread"])
        .output().unwrap();
    assert!(audit.status.success(), "{audit:?}");
    common::exact(Engine::Release, &run(&mut Command::new(p.0.join("identity")), b""), 0, "9090\n", "");
}

#[test]
fn escape_diagnostic_locates_the_bad_return_and_offers_an_owned_alternative() {
    let report = common::check("fn leak(s: str) -> StrView {\n    let token = str_view(s)\n    return token\n}\n", 1);
    assert!(report.contains(r#""code":"view_escape","line":3,"fn":"leak""#), "{report}");
    assert!(report.contains(".to_owned()") && !report.contains("__mgm"), "{report}");
}
