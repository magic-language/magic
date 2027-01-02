#![forbid(unsafe_code)]

pub mod common;

use common::{ALL, Engine, HOSTS, Project, exact, parity, run};
use std::collections::BTreeMap;

const PRELUDE: &str = r##"
fn wire(hex: str) -> str {
    return bytes_to_str(hex_decode(hex).unwrap_or([])).unwrap_or("not utf-8")
}

fn expect(name: str, good: bool) needs { io } {
    if not good { print("FAIL", name) }
}

struct Doc {
    a: i64
    b: Option<str>
    c: [i64]
}

fn doc(text: str) -> str {
    match json_decode<Doc>(text) {
        Ok(value) { return json_encode(value) }
        Err(e) { return "error " + e }
    }
}
"##;

fn hex(bytes: impl AsRef<[u8]>) -> String {
    bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn suite(engines: &[Engine], helpers: &str, checks: &[String]) {
    parity(engines, &format!("{PRELUDE}{helpers}\nfn main() needs {{ io }} {{\n    {}\n    print(\"done\")\n}}\n", checks.join("\n    ")), "done\n");
}

#[test]
fn rfc_8259_strings_cover_surrogates_controls_escapes_and_whitespace() {
    let helpers = r#"
fn good(text: str, value: str) needs { io } {
    let t = wire(text)
    expect("valid " + text, json_valid(t))
    expect("value " + text, json_decode<str>(t) == Ok(wire(value)))
    expect("parse " + text, json_parse_str(t) == Ok(wire(value)))
    let back = json_encode(wire(value))
    expect("round trip " + text, json_decode<str>(back) == Ok(wire(value)))
    expect("escape " + text, back == json_escape(wire(value)))
}
fn bad(text: str) needs { io } {
    let t = wire(text)
    expect("invalid " + text, not json_valid(t))
    expect("error " + text, json_decode<str>(t) == Err("invalid json"))
    expect("parse error " + text, json_parse_str(t) == Err("invalid json"))
    expect("ignored field " + text, doc("{\"a\":1,\"c\":[],\"z\":" + t + "}") == "error invalid json")
}
fn escaped(value: str, text: str) needs { io } {
    expect("encodes " + value, json_encode(wire(value)) == wire(text) and json_escape(wire(value)) == wire(text))
}
"#;
    let good: &[(&str, &str)] = &[
        (r#""""#, ""), (r#""\uD83D\uDE00""#, "😀"), (r#""\ud83d\ude00\uD83D\uDE00""#, "😀😀"), (r#""\uD800\uDC00""#, "\u{10000}"),
        (r#""\uDBFF\uDFFF""#, "\u{10ffff}"), (r#""\uD7FF\uE000""#, "\u{d7ff}\u{e000}"), (r#""\uFFFF\uFEFF""#, "\u{ffff}\u{feff}"),
        (r#""\u0000a\u0000""#, "\0a\0"), (r#""\"\\\/\b\f\n\r\t""#, "\"\\/\u{8}\u{c}\n\r\t"), (r#""\u00e9\u00E9é""#, "ééé"),
        ("\"\u{7f}\u{80}\u{2028}\u{2029}😀\"", "\u{7f}\u{80}\u{2028}\u{2029}😀"), (" \t\r\n\"x\" \t\r\n", "x"), (r#""/* no */ // no""#, "/* no */ // no"),
    ];
    let bad: &[&str] = &[
        r#""\uD800""#, r#""\uDBFFx""#, r#""\uDC00""#, r#""\uDE00\uD83D""#, r#""\uD83D\uD83D""#, r#""\uD83D\u0041""#, r#""\uD83D\n""#, r#""\uD83D😀""#, r#""\uD83D"#,
        r#""\uD83D\uDE0""#, r#""\u12""#, r#""\u12G4""#, r#""\U0041""#, r#""\x41""#, r#""\a""#, r#""\'""#, r#""\"#, r#"""#, r#""a"#, "'a'",
        "\"\0\"", "\"\u{1}\"", "\"\n\"", "\"\t\"", "\"\u{1f}\"", "\"a\"b", "\"a\" \"b\"", "\"a\"\0", "\u{feff}\"a\"", "\u{a0}\"a\"", "\u{c}\"a\"", "\"a\",", "", " ",
    ];
    let long = format!("{}\u{1}é", "a\"b\\".repeat(5000));
    let long_wire = format!("\"{}\\u0001é\"", "a\\\"b\\\\".repeat(5000));
    let mut checks: Vec<_> = good.iter().map(|(t, v)| format!("good(\"{}\", \"{}\")", hex(t), hex(v))).collect();
    checks.extend(bad.iter().map(|t| format!("bad(\"{}\")", hex(t))));
    checks.extend([
        ("", r#""""#), ("\"\\/\u{8}\u{c}\n\r\t", r#""\"\\/\b\f\n\r\t""#), ("\0\u{1}\u{b}\u{1f}", r#""\u0000\u0001\u000b\u001f""#),
        ("\u{7f}é\u{2028}😀", "\"\u{7f}é\u{2028}😀\""), (&long, &long_wire),
    ].map(|(v, t)| format!("escaped(\"{}\", \"{}\")", hex(v), hex(t))));
    suite(&ALL, helpers, &checks);
}

#[test]
fn rfc_8259_numbers_keep_every_bit_and_reject_every_malformed_form() {
    let helpers = r#"
fn float(text: str, bits: str, back: str) needs { io } {
    match json_decode<f64>(text) {
        Ok(value) {
            expect("bits " + text, to_str(value.to_bits()) == bits)
            expect("encode " + text, json_encode(value) == back)
            expect("round trip " + text, to_str(json_decode<f64>(back).unwrap_or(0.5).to_bits()) == bits)
        }
        Err(e) { expect("float " + text + " " + e, false) }
    }
}
fn bad(text: str) needs { io } {
    let t = wire(text)
    expect("invalid " + t, not json_valid(t) and not json_valid("[" + t + "]"))
    expect("f64 " + t, json_decode<f64>(t) == Err("invalid json"))
    expect("i64 " + t, json_decode<i64>(t).is_err())
}
"#;
    let mut texts: Vec<String> = [
        "0", "-0", "-0.0", "0e0", "-0E-5", "1", "-1", "0.1", "1.5", "1e5", "1E+5", "1e-5", "0.00001", "1e16", "1e21", "1e22", "1e23", "1e300", "1e-300",
        "9007199254740991", "9007199254740992", "9007199254740993", "-9007199254740993", "9223372036854775807", "-9223372036854775808", "9223372036854775808",
        "18446744073709551615", "18446744073709551616", "123456789012345680", "1.7976931348623157e308", "1.7976931348623158e308", "2.2250738585072014e-308", "2.2250738585072011e-308",
        "4.9e-324", "5e-324", "2.4703282292062328e-324", "2.4703282292062327e-324", "1e-400", "-1e-400", "0e999", "9007199254740992.5", "9007199254740993.00000000000000000000000000000001",
        "179769313486231580793728971405303415079934132710037826936173778980444968292764750946649017977587207096330286416692887910946555547851940402630657488671505820681908902000708383676273854845817711531764475730270069855571366959622842914819860834936475292719074168444365510704342711559699508093042880",
    ].map(String::from).into();
    let mut x = 88_172_645_463_325_252_u64;
    while texts.len() < 300 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let value = f64::from_bits(x);
        if value.is_finite() { texts.push(format!("{value:e}")); }
        texts.push(format!("{}.{}", x % 1_000_000, x >> 40));
        texts.push(format!("-{}e-{}", x >> 3, x % 40));
    }
    let mut checks: Vec<_> = texts.iter().map(|text| {
        let value: f64 = text.parse().unwrap();
        format!("float(\"{text}\", \"{}\", \"{value}\")", value.to_bits())
    }).collect();
    for text in ["-", "+1", "01", "-01", "00", "1.", ".1", "-.1", "1.e1", "1e", "1e+", "1E-", "0x10", "1_000", "1 2", "--1", "1.2.3", "1e1.5", "NaN", "nan", "Infinity", "-Infinity", "inf", "1f", "1;", "\u{661}", "1\0"] {
        checks.push(format!("bad(\"{}\")", hex(text)));
    }
    for (kind, text, result) in [
        ("i64", "-0", "Ok(0)"), ("i64", "9223372036854775807", "Ok(9223372036854775807)"), ("i64", "-9223372036854775808", "Ok(0 - 9223372036854775807 - 1)"),
        ("i64", "9223372036854775808", "Err(\"expected integer\")"), ("i64", "-9223372036854775809", "Err(\"expected integer\")"), ("i64", "1.0", "Err(\"expected integer\")"),
        ("i64", "1e2", "Err(\"expected integer\")"), ("i64", "1e999", "Err(\"expected integer\")"), ("i64", "9007199254740993", "Ok(9007199254740993)"),
        ("u64", "18446744073709551615", "Ok(18446744073709551615)"), ("u64", "18446744073709551616", "Err(\"expected unsigned integer\")"), ("u64", "-1", "Err(\"expected unsigned integer\")"),
        ("u64", "-0", "Err(\"expected unsigned integer\")"), ("u8", "256", "Err(\"integer out of range\")"), ("i8", "-129", "Err(\"integer out of range\")"),
        ("f64", "1e309", "Err(\"number out of range\")"), ("f64", "-1e309", "Err(\"number out of range\")"), ("f64", "true", "Err(\"expected number\")"), ("f32", "3.5e38", "Err(\"number out of range\")"),
    ] {
        checks.push(format!("expect(\"{kind} {text}\", json_decode<{kind}>(\"{text}\") == {result})"));
    }
    checks.push("expect(\"min max\", json_encode([0 - 9223372036854775807 - 1, 9223372036854775807]) == \"[-9223372036854775808,9223372036854775807]\")".into());
    checks.push("expect(\"big ignored\", json_valid(\"[1e999,-1e999]\") and doc(\"{\\\"a\\\":1,\\\"c\\\":[],\\\"z\\\":1e999}\") == \"{\\\"a\\\":1,\\\"b\\\":null,\\\"c\\\":[]}\")".into());
    suite(&ALL, helpers, &checks);
}

#[test]
fn nesting_stops_at_128_without_touching_the_stack_even_inside_a_fiber() {
    let helpers = r#"
fn nested(open: str, inner: str, close: str, n: i64) -> str {
    return open.repeat(n) + inner + close.repeat(n)
}
fn limit(open: str, close: str) needs { io } {
    expect("128 " + open, json_valid(nested(open, "0", close, 128)))
    expect("129 " + open, not json_valid(nested(open, "0", close, 129)))
    for n in [130, 1000, 20000] {
        expect(f"{n} " + open, not json_valid(nested(open, "0", close, n)))
        expect(f"unclosed {n} " + open, not json_valid(open.repeat(n)))
    }
}
fn limits() needs { io } {
    limit("[", "]")
    limit("{\"k\":", "}")
    expect("129 empty", json_valid(nested("[", "", "]", 129)) and json_valid(nested("[", "{}", "]", 128)))
    expect("130 empty", not json_valid(nested("[", "", "]", 130)) and not json_valid(nested("[", "{}", "]", 129)))
    expect("wide", json_valid("[" + "[[]],".repeat(5000) + "0]"))
    let deep = nested("[", "0", "]", 127)
    expect("ignored at limit", doc("{\"a\":1,\"c\":[],\"z\":" + deep + "}") == "{\"a\":1,\"b\":null,\"c\":[]}")
    expect("ignored past limit", doc("{\"a\":1,\"c\":[],\"z\":[" + deep + "]}") == "error invalid json")
    expect("raw at limit", json_get_raw("{\"z\":" + deep + "}", "z") == Ok(deep))
    expect("items past limit", json_array_items(nested("[", "0", "]", 20000)) == Err("invalid json"))
}
"#;
    suite(&ALL, helpers, &["limits()".into()]);
    parity(&HOSTS, &format!("{PRELUDE}{helpers}{}", r#"
fn task(done: chan<bool>) needs { async, io } {
    limits()
    send(done, true)
}
fn main() needs { async, io } {
    let done: chan<bool> = chan(4)
    scope {
        for i in 0..4 { spawn task(done) }
    }
    for i in 0..4 { assert recv(done) }
    print("done")
}
"#), "done\n");
}

#[test]
fn duplicate_keys_raw_slices_and_error_paths_follow_the_published_contract() {
    let helpers = r##"
fn typed(text: str, result: str) needs { io } {
    let actual = doc(wire(text))
    expect(wire(text) + " gave " + actual, actual == wire(result))
}
fn slices() needs { io } {
    let d = r#"{ "k" : [ 1 , {"x": 2 } ] , "k2": 1.50e+3, "k":"last", "n": -0, "b": true, "i": 12, "e\u0041": "A", "o": { "p" : [ ] } }"#
    expect("last raw", json_get_raw(d, "k") == Ok("\"last\"") and json_get_str(d, "k") == Ok("last"))
    expect("verbatim", json_get_raw(d, "k2") == Ok("1.50e+3") and json_get_raw(d, "n") == Ok("-0") and json_get_raw(d, "o") == Ok("{ \"p\" : [ ] }"))
    expect("i64", json_get_i64(d, "n") == Ok(0) and json_get_i64(d, "i") == Ok(12) and json_get_i64(d, "k2") == Err("expected i64"))
    expect("bool", json_get_bool(d, "b") == Ok(true) and json_get_bool(d, "i") == Err("expected bool"))
    expect("str", json_get_str(d, "eA") == Ok("A") and json_get_str(d, "zz") == Err("missing key") and json_get_str(d, "i") == Err("expected string"))
    expect("not object", json_get_raw("[1]", "a") == Err("expected json object") and json_get_raw("{", "a") == Err("invalid json"))
    expect("trailing", json_get_raw("{\"a\":1} 2", "a") == Err("invalid json") and json_get_i64("{\"a\":1,\"b\":[1,]}", "a") == Err("invalid json"))
    expect("items", json_array_items(r#" [ 1 , [ 2, 3 ] , {"a" : 1 } , "x\n" ,1.50] "#) == Ok(["1", "[ 2, 3 ]", "{\"a\" : 1 }", r#""x\n""#, "1.50"]))
    expect("items empty", json_array_items("[ ]") == Ok([]) and json_array_items("{}") == Err("expected json array"))
    expect("items invalid", json_array_items("[1,]") == Err("invalid json") and json_array_items("[1] 2") == Err("invalid json"))
    expect("not string", json_parse_str("3") == Err("expected string"))
}
"##;
    let mut checks: Vec<_> = [
        (r#"{"a":1,"c":[]}"#, r#"{"a":1,"b":null,"c":[]}"#),
        (r#"{"a":1,"a":2,"c":[1],"c":[3,4]}"#, r#"{"a":2,"b":null,"c":[3,4]}"#),
        (r#"{"a":1,"c":[1],"\u0061":7,"b":"x","b":null}"#, r#"{"a":7,"b":null,"c":[1]}"#),
        (r#"{"a":"x","a":2,"c":[]}"#, "error a: expected integer"),
        (r#"{"a":"x","c":[1,}"#, "error a: expected integer"),
        (r#"{"a":1,"c":[1,}"#, "error c[1]: invalid json"),
        (r#"{"a":1,"c":[1,"q"]"#, "error c[1]: expected integer"),
        (r#"{"a":1,"c":[1]} x"#, "error invalid json"),
        (r#"{"c":[1],"b":3}"#, "error b: expected string"),
        (r#"{"c":[1]}"#, "error a: missing required field"),
        (r#"{"a":1,"c":[1],"z":{"z":{"z":[{},[],"",null]}}}"#, r#"{"a":1,"b":null,"c":[1]}"#),
        (r#"{"a"}"#, "error invalid json"), ("{", "error invalid json"), ("", "error invalid json"),
        (r#"{"a":1,"c":[],}"#, "error invalid json"), (r#"{"a":1,"c":[],"z":tru}"#, "error invalid json"), (r#"{"a":1,"c":[],"z":[1 2]}"#, "error invalid json"),
        (r#"{"a":1,"c":[],"z":{1:2}}"#, "error invalid json"), (r#"{"a":1,"c":[],/**/"z":1}"#, "error invalid json"), (r#"{"a":1,"c":[],"z":True}"#, "error invalid json"),
    ].iter().map(|(t, r)| format!("typed(\"{}\", \"{}\")", hex(t), hex(r))).collect();
    checks.push("slices()".into());
    suite(&ALL, helpers, &checks);
}

#[test]
fn typed_codecs_apply_defaults_and_round_trip_maps_enums_and_arena_lists() {
    parity(&ALL, r##"
@json(snake_case)
enum Phase {
    InProgress
    Done
}
struct Job {
    @json("jobId")
    id: u32
    @json("phase", default: Phase.InProgress)
    phase: Phase
    @json("retries", default: 3)
    retries: i64
    weights: [f64]
    note: Option<str>
}
struct Batch {
    jobs: [Job]
    counts: Map<str, i64>
}
fn main() needs { io } {
    let text = r#"{"counts":{"z":2,"a":-1,"z":9},"jobs":[{"jobId":7,"weights":[-0.0,1e-7]},{"phase":"done","jobId":4294967295,"retries":0,"note":"\uD83D\uDE00","weights":[]}],"extra":[{}]}"#
    match json_decode<Batch>(text) {
        Ok(batch) {
            assert batch.jobs[0].phase == Phase.InProgress and batch.jobs[0].retries == 3 and batch.jobs[0].note == None
            assert batch.jobs[1].retries == 0 and batch.jobs[1].note == Some("😀")
            let wire = json_encode(batch)
            print(wire)
            match json_decode<Batch>(wire) {
                Ok(again) { assert json_encode(again) == wire }
                Err(e) { print(e) }
            }
        }
        Err(e) { print(e) }
    }
    for bad in [
        r#"{"counts":{},"jobs":[{"jobId":1,"weights":[]},{"jobId":"2"}]}"#,
        r#"{"counts":{},"jobs":[{"jobId":4294967296,"weights":[]}]}"#,
        r#"{"counts":{},"jobs":[{"jobId":1,"weights":[1,null]}]}"#,
        r#"{"counts":{"a":1.5},"jobs":[]}"#,
        r#"{"counts":{},"jobs":[{"jobId":1}]}"#,
    ] {
        match json_decode<Batch>(bad) {
            Ok(batch) { print("accepted", bad) }
            Err(e) { print(e) }
        }
    }
    arena {
        let xs: [i64] = arena.list(4)
        let source = json_decode<[i64]>("[1,-2,9223372036854775807]").unwrap_or([])
        for x in source { xs.push(x) }
        let fixed = arena.slice(3, 1.5)
        print(json_encode(xs), json_encode(fixed))
    }
}
"##, concat!(
        r#"{"jobs":[{"jobId":7,"phase":"in_progress","retries":3,"weights":[-0,0.0000001],"note":null},{"jobId":4294967295,"phase":"done","retries":0,"weights":[],"note":"😀"}],"counts":{"a":-1,"z":9}}"#, "\n",
        "jobs[1].jobId: expected unsigned integer\n",
        "jobs[0].jobId: integer out of range\n",
        "jobs[0].weights[1]: expected number\n",
        "counts.a: expected integer\n",
        "jobs[0].weights: missing required field\n",
        "[1,-2,9223372036854775807] [1.5,1.5,1.5]\n",
    ));
}

#[test]
fn every_prefix_and_byte_mutation_has_one_pinned_verdict_on_every_engine() {
    let source = format!("{PRELUDE}{}", r##"
fn verdict(text: str) needs { io } {
    let result = doc(text)
    let valid = json_valid(text)
    let failed = result.starts_with("error ")
    assert valid or failed
    print(valid, if failed { result } else { "ok" })
}
fn main() needs { io } {
    let seed = str_to_bytes(r#" {"a":-12,"b":"x\u0041\n","c":[1,20],"d":{"e":[true,false,null,{}],"f":1.5e-3}} "#)
    for i in 0..seed.len() {
        verdict(bytes_to_str(seed.slice(0, i)).unwrap_or("?"))
        for byte in [0, 9, 32, 34, 44, 46, 48, 58, 91, 92, 93, 101, 123, 125] {
            let mut copy = seed.slice(0, seed.len())
            copy[i] = u8(byte)
            verdict(bytes_to_str(copy).unwrap_or("?"))
        }
    }
}
"##).replace("seed.slice(0, i)", "part(seed, i)").replace("seed.slice(0, seed.len())", "part(seed, seed.len())")
        + "fn part(from: [u8], n: i64) -> [u8] {\n    let mut out: [u8] = []\n    for i in 0..n { out.push(from[i]) }\n    return out\n}\n";
    let mut first: Option<String> = None;
    for engine in ALL {
        let p = Project::new(&source);
        let Some(mut cmd) = p.prepare(engine) else { continue };
        let out = run(&mut cmd, b"");
        assert!(out.status.success() && out.stderr.is_empty(), "{engine:?} {out:?}");
        let text = String::from_utf8(out.stdout).unwrap();
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for line in text.lines() { *counts.entry(line).or_default() += 1; }
        assert_eq!(counts.into_iter().collect::<Vec<_>>(), CORPUS, "{engine:?}");
        let expected = first.get_or_insert_with(|| text.clone());
        for (case, (left, right)) in expected.lines().zip(text.lines()).enumerate() {
            assert_eq!(left, right, "{engine:?} corpus case {case}");
        }
    }
}

const CORPUS: &[(&str, usize)] = &[
    ("false error a: expected integer", 1),
    ("false error a: invalid json", 29),
    ("false error a: missing required field", 1),
    ("false error b: expected string", 1),
    ("false error b: invalid json", 104),
    ("false error c: expected json array", 4),
    ("false error c: invalid json", 37),
    ("false error c: missing required field", 3),
    ("false error c[0]: expected integer", 1),
    ("false error c[0]: invalid json", 12),
    ("false error c[1]: expected integer", 2),
    ("false error c[1]: invalid json", 14),
    ("false error c[2]: expected integer", 3),
    ("false error c[2]: invalid json", 2),
    ("false error expected json object", 6),
    ("false error invalid json", 809),
    ("true error a: missing required field", 10),
    ("true error c: missing required field", 10),
    ("true error c[0]: expected integer", 2),
    ("true ok", 149),
];

const FEED: &str = r#"
struct Point {
    x: f64
    y: f64
}
struct Event {
    id: i64
    kind: str
    score: f64
    active: bool
    tags: [str]
    at: Point
    note: Option<str>
}
struct Feed { events: [Event] }

fn make(n: i64) -> Feed {
    let mut events: [Event] = []
    for i in 0..n {
        events.push(Event(id: i * 7919 - 1000003, kind: f"kind-{i % 17}", score: f64(i) * 0.37 - 4.25, active: i % 3 == 0,
            tags: ["alpha", f"t{i % 101}", "café \"q\""], at: Point(x: f64(i) / 8.0, y: f64(i % 977) * 1.5), note: if i % 4 == 0 { None } else { Some("line\nbreak") }))
    }
    return Feed(events: events)
}
"#;

#[test]
fn multi_megabyte_feed_meets_throughput_and_memory_limits() {
    let p = Project::new(&format!("{FEED}{}", r#"
fn main() needs { io, clock, fs } {
    let text = json_encode(make(20000))
    print(text.len())
    for round in 0..9 {
        let a = clock_us()
        assert json_valid(text)
        let b = clock_us()
        let feed = json_decode<Feed>(text)
        let c = clock_us()
        match feed {
            Ok(value) {
                let d = clock_us()
                let back = json_encode(value)
                let e = clock_us()
                assert back == text
                print(b - a, c - b, e - d)
            }
            Err(e) { print(e) }
        }
        if round == 2 or round == 8 { assert fs_write_text(f"rss{round}", fs_read_text("/proc/self/status").unwrap_or("")).is_ok() }
    }
}
"#));
    let out = run(&mut p.prepare(Engine::Release).unwrap(), b"");
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    let mut lines = text.lines();
    let bytes: f64 = lines.next().unwrap().parse().unwrap();
    assert!(bytes > 2_500_000.0);
    let rows: Vec<Vec<f64>> = lines.map(|l| l.split(' ').map(|n| n.parse().unwrap()).collect()).collect();
    assert_eq!(rows.len(), 9);
    let speed = |column: usize| {
        let mut times: Vec<_> = rows.iter().map(|row| row[column]).collect();
        times.sort_by(f64::total_cmp);
        bytes / times[0].max(1.0)
    };
    let strict = std::env::var_os("MAGIC_BENCH_STRICT").is_some_and(|v| v == "1");
    for (column, name, gate, floor) in [(0, "validate", 600.0, 100.0), (1, "decode", 250.0, 40.0), (2, "encode", 60.0, 2.0)] {
        let actual = speed(column);
        let limit = if strict { gate } else { floor };
        eprintln!("json {name} {actual:.0} MB/s, limit {limit:.0} MB/s");
        assert!(actual >= limit, "{name} {actual:.1} MB/s is below {limit} MB/s");
    }
    #[cfg(target_os = "linux")]
    {
        let rss = |round: u32| -> u64 {
            let status = std::fs::read_to_string(p.0.join(format!("rss{round}"))).unwrap();
            status.lines().find_map(|l| l.strip_prefix("VmRSS:")).unwrap().trim().trim_end_matches(" kB").parse().unwrap()
        };
        assert!(rss(8) <= rss(2) + 8192, "resident memory grew from {} to {} KiB", rss(2), rss(8));
    }
}

#[cfg(target_os = "linux")]
mod linked {
    use super::*;
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::SystemTime;

    const HI: &str = "fn main() needs { io } {\n    print(\"hi\")\n}\n";
    const PREFIXES: [&str; 5] = ["yyjson_", "phr_", "crypto_", "br_sha", "br_hmac"];

    fn root() -> &'static Path {
        Path::new(env!("CARGO_MANIFEST_DIR"))
    }

    fn vendor(file: &str) -> PathBuf {
        root().join("src/release_c/vendor").join(file)
    }

    fn words(text: &str) -> String {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn pinned(files: &[(&str, &str)]) {
        for (file, digest) in files {
            let path = vendor(file);
            assert!(path.is_file(), "missing vendored file {}", path.display());
            let out = run(Command::new("sha256sum").arg(&path), b"");
            assert!(out.status.success(), "{out:?}");
            let actual = String::from_utf8(out.stdout).unwrap();
            assert_eq!(actual.split_whitespace().next(), Some(*digest), "{file} is not the pinned upstream file");
        }
    }

    fn attributed(facts: &[&str], license: &str) {
        let path = root().join("THIRD_PARTY_LICENSES.md");
        let text = words(&fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())));
        for fact in facts {
            assert!(text.contains(fact), "THIRD_PARTY_LICENSES.md does not mention {fact}");
        }
        assert!(text.contains(&words(license)), "THIRD_PARTY_LICENSES.md lacks the full license text");
    }

    fn compiler(p: &Project) -> Command {
        let mut cmd = p.magic("build");
        for key in ["MAGIC_CC_ARCH", "MAGIC_CC_FLAGS", "MAGIC_CC_LTO", "MAGIC_CC_SINGLE_TU", "MAGIC_CC_SHARDS"] {
            cmd.env_remove(key);
        }
        cmd
    }

    fn link(p: &Project, gear: &str, flags: &str) -> BTreeSet<String> {
        let map = p.0.join("link.map");
        let out = run(compiler(p)
            .env("MAGIC_CC_FLAGS", format!("-Wl,-Map={}{flags}", map.display()))
            .args([gear, "main.mg", "-o", "app"]), b"");
        assert!(out.status.success(), "{out:?}");
        fs::read_to_string(map).unwrap().split_whitespace()
            .filter(|word| PREFIXES.iter().any(|prefix| word.starts_with(prefix)))
            .map(str::to_owned)
            .collect()
    }

    fn hi_stays_tiny() {
        let p = Project::new(HI);
        for gear in ["--dev", "--release"] {
            let symbols = link(&p, gear, "");
            assert!(symbols.is_empty(), "{gear} hi links {symbols:?}");
        }
        let out = run(compiler(&p).args(["--release", "main.mg", "-o", "app"]), b"");
        assert!(out.status.success(), "{out:?}");
        let size = fs::metadata(p.0.join("app")).unwrap().len();
        assert!(size <= 25 * 1024, "hi is {size} bytes");
        exact(Engine::Release, &run(&mut Command::new(p.0.join("app")), b""), 0, "hi\n", "");
    }

    fn probe(p: &Project, include: &str, prelude: &str, functions: &[(&str, &str, &str, &str)]) -> String {
        let mut c = format!("#include <fcntl.h>\n#include <stddef.h>\n#include <stdint.h>\n#include <stdlib.h>\n#include <string.h>\n#include <unistd.h>\n{prelude}\n");
        c.push_str("static void hit(int *seen, const char *name) {\n    if (__atomic_exchange_n(seen, 1, __ATOMIC_SEQ_CST)) return;\n    int fd = open(getenv(\"MAGIC_PROBE\"), O_WRONLY | O_CREAT | O_APPEND, 0600);\n    if (fd < 0 || write(fd, name, strlen(name)) < 0 || write(fd, \"\\n\", 1) < 0) abort();\n    close(fd);\n}\n");
        for (name, result, params, args) in functions {
            let keep = if *result == "void" { "" } else { "return " };
            c.push_str(&format!("extern {result} __real_{name}({params});\n{result} __wrap_{name}({params}) {{\n    static int seen;\n    hit(&seen, \"{name}\");\n    {keep}__real_{name}({args});\n}}\n"));
        }
        p.write("probe.c", &c);
        let out = run(Command::new("clang").current_dir(&p.0)
            .args(["-std=gnu11", "-O1", "-c", "probe.c", "-o", "probe.o", "-I"]).arg(vendor(include)), b"");
        assert!(out.status.success(), "{out:?}");
        let wraps: String = functions.iter().map(|f| format!(",--wrap={}", f.0)).collect();
        format!("{wraps},{}", p.0.join("probe.o").display())
    }

    fn hits(p: &Project) -> BTreeSet<String> {
        fs::read_to_string(p.0.join("hits")).unwrap_or_default().lines().map(str::to_owned).collect()
    }

    fn names(functions: &[(&str, &str, &str, &str)]) -> BTreeSet<String> {
        functions.iter().map(|f| f.0.to_owned()).collect()
    }

    fn vendor_objects(p: &Project) -> Vec<(String, SystemTime)> {
        let dir = p.0.join("cache/magic/build/obj");
        let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
        let mut found: Vec<_> = entries.map(|e| e.unwrap())
            .map(|e| (e.file_name().into_string().unwrap(), e.metadata().unwrap().modified().unwrap()))
            .filter(|(name, _)| name.starts_with("vendor-"))
            .collect();
        found.sort();
        found
    }

    fn cached_once(first: &str, second: &str, units: &[&str]) {
        let p = Project::new(HI);
        p.write("first.mg", first);
        p.write("second.mg", second);
        let build = |file: &str| {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_magic"));
            for key in ["MAGIC_NO_CACHE", "MAGIC_CC_ARCH", "MAGIC_CC_FLAGS", "MAGIC_CC_LTO", "MAGIC_CC_SINGLE_TU", "MAGIC_CC_SHARDS"] {
                cmd.env_remove(key);
            }
            let out = run(cmd.current_dir(&p.0).env("XDG_CACHE_HOME", p.0.join("cache"))
                .args(["build", "--release", file, "-o", "cached"]), b"");
            assert!(out.status.success(), "{file} {out:?}");
        };
        build("main.mg");
        assert_eq!(vendor_objects(&p), [], "hi compiled a vendor object");
        build("first.mg");
        let objects = vendor_objects(&p);
        for unit in units {
            let prefix = format!("vendor-{unit}-");
            let count = objects.iter().filter(|(name, _)| name.starts_with(&prefix) && name.ends_with(".o")).count();
            assert_eq!(count, 1, "{unit} in {objects:?}");
        }
        assert_eq!(objects.len(), units.len(), "unrelated vendor objects: {objects:?}");
        build("second.mg");
        assert_eq!(vendor_objects(&p), objects, "vendor objects were rebuilt for a second program");
        run(Command::new(p.0.join("cached")).current_dir(&p.0), b"");
    }

    fn sanitized(p: &Project) -> Command {
        let out = run(compiler(p)
            .env("MAGIC_CC_SINGLE_TU", "1")
            .env("MAGIC_CC_FLAGS", "-fsanitize=address -fno-omit-frame-pointer")
            .args(["--release", "main.mg", "-o", "sanitized"]), b"");
        assert!(out.status.success(), "{out:?}");
        assert!(fs::read(p.0.join("sanitized")).unwrap().windows(11).any(|w| w == b"__asan_init"));
        let mut cmd = Command::new(p.0.join("sanitized"));
        cmd.current_dir(&p.0)
            .env("ASAN_OPTIONS", "detect_leaks=1:halt_on_error=1")
            .env("LSAN_OPTIONS", "exitcode=23");
        cmd
    }

    const FUNCTIONS: &[(&str, &str, &str, &str)] = &[
        ("yyjson_read_opts", "yyjson_doc *", "char *a, size_t n, yyjson_read_flag f, const yyjson_alc *m, yyjson_read_err *e", "a, n, f, m, e"),
        ("yyjson_write_number", "char *", "const yyjson_val *v, char *b", "v, b"),
    ];

    fn busy() -> String {
        format!("{PRELUDE}{FEED}{}", r#"
fn round(n: i64) -> bool needs { io } {
    let text = json_encode(make(n))
    match json_decode<Feed>(text) {
        Ok(feed) { expect("feed", json_encode(feed) == text) }
        Err(e) { expect(e, false) }
    }
    for cut in [1, text.len() / 3, text.len() / 2, text.len() - 1] {
        expect("cut", json_decode<Feed>(text.slice(0, cut)).is_err() and not json_valid(text.slice(0, cut)))
    }
    expect("trailing", json_decode<Feed>(text + "x").is_err())
    expect("raw", json_array_items(json_get_raw(text, "events").unwrap_or("")).unwrap_or([]).len() == n)
    expect("escape", json_parse_str(json_escape(text)) == Ok(text))
    expect("surrogate", json_decode<[str]>("[\"ok\",\"\\uD83D\"]").is_err() and not json_valid("[".repeat(5000)))
    return doc("{\"a\":1,\"c\":[1,2,\"x\"]}") == "error c[2]: expected integer"
}
fn task(n: i64, done: chan<bool>) needs { async, io } {
    send(done, round(n))
}
fn main() needs { async, io } {
    let done: chan<bool> = chan(4)
    assert round(300)
    scope {
        for i in 0..4 { spawn task(20 + i, done) }
    }
    for i in 0..4 { assert recv(done) }
    print("done")
}
"#)
    }

    #[test]
    fn upstream_sources_are_pinned_and_attributed() {
        pinned(&[
            ("yyjson/yyjson.h", "ef803cda5c06b8962face6dfa39c3284b3bcf3e73f4d7317664690cc779679ca"),
            ("yyjson/yyjson.c", "d2d58ef0a3b2267862dc363832c4f3185fd375aea933d5d3419d1a940d6ece2e"),
            ("yyjson/LICENSE", "45e384d3d52c73cba3a64d6e6c25d47cd738cd8a55c30629e3201046eda62947"),
        ]);
        attributed(&["yyjson", "0.13.0", "ibireme/yyjson"], &fs::read_to_string(vendor("yyjson/LICENSE")).unwrap());
    }

    #[test]
    fn json_programs_call_yyjson_and_hi_does_not_link_it() {
        hi_stays_tiny();
        let p = Project::new(&busy());
        let flags = probe(&p, "yyjson", "#include \"yyjson.h\"", FUNCTIONS);
        for gear in ["--dev", "--release"] {
            let symbols = link(&p, gear, &flags);
            assert!(symbols.is_superset(&names(FUNCTIONS)), "{gear} {symbols:?}");
            assert!(symbols.iter().all(|s| s.starts_with("yyjson_")), "{gear} {symbols:?}");
            let _ = fs::remove_file(p.0.join("hits"));
            let out = run(Command::new(p.0.join("app")).env("MAGIC_PROBE", p.0.join("hits")), b"");
            exact(Engine::Release, &out, 0, "done\n", "");
            assert_eq!(hits(&p), names(FUNCTIONS), "{gear} bypasses yyjson");
        }
    }

    #[test]
    fn cached_vendor_objects_are_reused_between_programs() {
        cached_once(
            "fn main() needs { io } {\n    print(json_valid(\"[1]\"))\n}\n",
            "fn main() needs { io } {\n    print(json_decode<i64>(\"1\"), json_encode(1.5))\n}\n",
            &["yyjson"],
        );
    }

    #[test]
    fn library_objects_stay_self_contained() {
        let p = Project::new("fn total(text: str) -> i64 {\n    return json_decode<[i64]>(text).unwrap_or([]).len()\n}\n");
        let out = run(compiler(&p).args(["--lib", "main.mg", "-o", "lib.o"]), b"");
        assert!(out.status.success(), "{out:?}");
        let out = run(Command::new("nm").current_dir(&p.0).arg("lib.o"), b"");
        let symbols = String::from_utf8(out.stdout).unwrap();
        assert!(symbols.contains(" T mg_fn_total"), "{symbols}");
        assert!(symbols.lines().any(|l| l.ends_with(" yyjson_read_opts") && !l.contains(" U ")), "yyjson is not inside the library object");
        p.write("main.c", "extern char mg_fn_total;\nint main(void) { return &mg_fn_total == 0; }\n");
        let out = run(Command::new("clang").current_dir(&p.0).args(["main.c", "lib.o", "-lm", "-lpthread", "-o", "host"]), b"");
        assert!(out.status.success(), "{out:?}");
        assert!(run(&mut Command::new(p.0.join("host")), b"").status.success());
    }

    #[test]
    fn valid_truncated_and_hostile_documents_are_clean_under_sanitizers() {
        let p = Project::new(&busy());
        exact(Engine::Release, &run(&mut sanitized(&p), b""), 0, "done\n", "");
    }
}
