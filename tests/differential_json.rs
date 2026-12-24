pub mod common;

use common::{ALL, parity};

#[test]
fn typed_wire_names_defaults_enums_and_sorted_maps() {
    parity(&ALL, r##"
@json(snake_case)
enum Phase {
    InProgress
    Done
}
struct Task {
    @json("task_id")
    id: u32
    @json("phase", default: Phase.InProgress)
    phase: Phase
    note: Option<str>
}
struct Batch {
    jobs: [Task]
    counts: Map<str, i64>
}
fn main() needs { io } {
    let input = r#"{"counts":{"z":2,"a":1},"jobs":[{"task_id":7},{"phase":"done","task_id":8,"note":"✓"}],"extra":true}"#
    match json_decode<Batch>(input) {
        Ok(batch) {
            assert batch.jobs[0].phase == Phase.InProgress
            assert batch.jobs[0].note == None
            assert batch.jobs[1].note == Some("✓")
            assert batch.counts.get("z") == Some(2)
            let wire = json_encode(batch)
            assert json_valid(wire)
            match json_decode<Batch>(wire) {
                Ok(decoded) { assert json_encode(decoded) == wire }
                Err(e) { print(e); assert false }
            }
            print(wire)
        }
        Err(e) { print(e); assert false }
    }
    let bad = r#"{"jobs":[{"task_id":1},{"task_id":"2"}],"counts":{}}"#
    assert json_decode<Batch>(bad) == Err("jobs[1].task_id: expected unsigned integer")
    let bad_signed = r#"{"jobs":[],"counts":{"a":"nope"}}"#
    assert json_decode<Batch>(bad_signed) == Err("counts.a: expected integer")
    assert json_decode<Task>(r#"{"task_id":1,"phase":"invalid"}"#).is_err()
}
"##, concat!(r#"{"jobs":[{"task_id":7,"phase":"in_progress","note":null},{"task_id":8,"phase":"done","note":"✓"}],"counts":{"a":1,"z":2}}"#, "\n"));
}

#[test]
fn two_hundred_cue_timeline_preserves_bits_and_millisecond_boundaries() {
    parity(&ALL, r#"
struct Cue {
    start: f64
    label: str
}
struct Track { cues: [Cue] }
fn main() needs { io } {
    let mut cues: [Cue] = []
    for ms in 1000..1200 {
        let cue = Cue(start: f64(ms) / 1000.0, label: f"cue-{ms}")
        cues.push(cue)
    }
    let wire = json_encode(Track(cues: cues))
    match json_decode<Track>(wire) {
        Ok(track) {
            assert track.cues.len() == 200
            for i in 0..track.cues.len() {
                let actual = track.cues[i]
                let original = cues[i]
                assert actual.label == original.label
                assert actual.start.to_bits() == original.start.to_bits()
                assert i64(actual.start * 1000.0) == i64(original.start * 1000.0)
            }
            assert track.cues[66].start == 1.066
            print(track.cues.len(), track.cues[66].label, track.cues[199].label)
        }
        Err(e) { print(e); assert false }
    }
}
"#, "200 cue-1066 cue-1199\n");
}

#[test]
fn decimal_extremes_round_trip_without_losing_a_bit() {
    parity(&ALL, r#"
struct Sample { value: f64 }
fn main() needs { io } {
    let values = [
        1.066, 0.1, 1.0000000000000002, 1.2345678901234567,
        1.7976931348623157e308, -1.7976931348623157e308,
        f64_from_bits(u64(1)), f64_from_bits(u64(4503599627370495)),
        f64_from_bits(u64(4503599627370496)), -0.0, 0.0
    ]
    for value in values {
        let wire = json_encode(Sample(value: value))
        assert json_valid(wire)
        match json_decode<Sample>(wire) {
            Ok(decoded) { assert decoded.value.to_bits() == value.to_bits() }
            Err(e) { print(e); assert false }
        }
    }
    assert json_decode<f64>("1e309").is_err()
    assert json_decode<f32>("3.5e38").is_err()
    print(values.len())
}
"#, "11\n");
}

#[test]
fn unicode_surrogates_and_escaped_control_bytes() {
    let plain = "🦀\0\t\"\\\nα\r";
    let wire = magic_compiler::escape_json(plain);
    parity(&ALL, r##"
fn main() needs { io } {
    let data = r#""\uD83E\uDD80\u0000\t\"\\\n\u03b1\r""#
    match json_decode<str>(data) {
        Ok(text) {
            assert text.len() == 12
            assert json_parse_str(json_encode(text)) == Ok(text)
            print(json_encode(text))
        }
        Err(e) { print(e); assert false }
    }
    assert json_parse_str(r#""\ud83e""#).is_err()
    assert json_parse_str(r#""\udd80""#).is_err()
    assert json_parse_str(r#""\z""#).is_err()
}
"##, &format!("\"{wire}\"\n"));
}

#[test]
fn malformed_syntax_depth_and_integer_bounds() {
    parity(&ALL, r##"
fn main() needs { io } {
    let invalid = ["", " ", "NaN", "Infinity", "+1", "01", "1.", "1e", "[1,]", "[", "{", "true false", r#"{"a":}"#, r#"{"a":1,}"#]
    for text in invalid { assert not json_valid(text) }
    let nested = "[".repeat(80) + "0" + "]".repeat(80)
    assert json_valid(nested)
    assert not json_valid("[".repeat(140) + "0" + "]".repeat(140))
    assert json_decode<i8>("-128") == Ok(-128)
    assert json_decode<i8>("-129").is_err()
    assert json_decode<u8>("256").is_err()
    assert json_decode<u32>("-1").is_err()
    assert json_decode<i64>("9223372036854775808").is_err()
    assert json_decode<u64>("18446744073709551616").is_err()
    assert json_decode<u64>("18446744073709551615") == Ok(18446744073709551615)
    assert json_decode<i32>("3.5").is_err()
    assert json_decode<bool>("true junk").is_err()
    let data = r#"{"x":[1,{"k":true}],"name":"π"}"#
    assert json_get_str(data, "name") == Ok("π")
    assert json_get_raw(data, "x") == Ok(r#"[1,{"k":true}]"#)
    print(invalid.len())
}
"##, "14\n");
}
