pub mod common;

use common::{ALL, HOSTS, Project, exact, parity, run};
use std::fs;

#[test]
fn text_views_parsing_sorting_and_builder_snapshots() {
    parity(&ALL, r#"
fn main() needs { io } {
    let lines = " one \r\nTwo\n\n".lines()
    assert lines == [" one ", "Two", ""]
    assert lines[0].trim().to_upper() == "ONE"
    assert lines[1].to_lower() == "two"
    let cols = ",a,,b,".split(",")
    assert cols.len() == 5 and cols.join("|") == "|a||b|"
    assert "aaax".replace("aa", "b") == "bax"
    assert "abc".replace("", "-") == "abc" and "x".repeat(-1) == ""
    assert "πx".byte_at(3) == -1 and "πx".find_byte(120, 0) == 2
    assert "42".parse_i64() == Some(42)
    assert "-9223372036854775808".parse_i64() == Some(-9223372036854775808)
    assert "9223372036854775808".parse_i64() == None
    assert " 2".parse_i64() == None and "3x".parse_i64() == None
    assert "3.125".parse_f64() == Some(3.125)
    let mut names = ["π", "z", "A", "a"]
    names.sort()
    let buf = StrBuf.new(1)
    buf.push(names.join(","))
    let saved = buf.to_str()
    buf.push("=")
    buf.push_i64(42)
    print(saved, buf.to_str())
}
"#, "A,a,z,π A,a,z,π=42\n");
}

#[test]
fn numeric_library_and_little_endian_layouts() {
    parity(&ALL, r#"
fn main() needs { io } {
    assert sqrt(2.25) == 1.5
    assert abs(sin(0.5) - 0.479425538604203) < 0.000000000001
    assert abs(cos(0.5) - 0.8775825618903728) < 0.000000000001
    assert min(-9, 4) == -9 and max(-5, 0) == 0
    assert clamp(7, 2, 5) == 5 and clamp(-4, 2, 5) == 2
    assert hex_encode(i32(-2).to_le_bytes()) == "feffffff"
    assert hex_encode(u32(305419896).to_le_bytes()) == "78563412"
    assert hex_encode(f32(1.0).to_le_bytes()) == "0000803f"
    assert hex_encode(f64(-0.0).to_le_bytes()) == "0000000000000080"
    print(abs(-31), clamp(3, 1, 5))
}
"#, "31 3\n");
}

#[test]
fn hash_and_mac_known_answers_and_equality() {
    parity(&ALL, r#"
fn main() needs { io } {
    let digest = sha256_hex("abc")
    assert digest == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    assert hex_encode(sha256_bytes(str_to_bytes("abc"))) == digest
    assert sha256_hex("") == "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    let input = "what do ya want for nothing?"
    let mac = hmac_sha256_hex("Jefe", input)
    assert mac == "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
    assert const_time_eq(mac, hex_encode(hmac_sha256(str_to_bytes("Jefe"), str_to_bytes(input))))
    assert const_time_eq("", "") and not const_time_eq("ab", "a")
    assert not const_time_eq("same", "samE") and not const_time_eq(digest, mac)
    print(digest.len(), mac.len())
}
"#, "64 64\n");
}

#[test]
fn byte_codecs_preserve_binary_data_and_reject_invalid_inputs() {
    parity(&ALL, r#"
fn main() needs { io } {
    let data: [u8] = [0, 255, 16, 128]
    assert hex_encode(data) == "00ff1080" and hex_decode("00fF1080") == Ok(data)
    assert hex_decode("1").is_err() and hex_decode("0z").is_err()
    assert base64_encode(data) == "AP8QgA==" and base64_decode("AP8QgA==") == Ok(data)
    assert base64_decode("Zh==").is_err() and base64_decode("abc").is_err()
    let binary: [u8] = [251, 255, 191]
    assert base64url_encode(binary) == "-_-_" and base64url_decode("-_-_") == Ok(binary)
    assert base64url_decode("Zg==").is_err()
    assert bytes_to_str(data) == Err("invalid utf-8")
    let truncated: [u8] = [240, 159, 166]
    assert bytes_to_str(truncated).is_err()
    assert bytes_to_str(str_to_bytes("café🦀")) == Ok("café🦀")
    assert url_decode("a+b%2F") == Ok("a+b/")
    assert url_decode("%f").is_err()
    print(url_encode("a β+"))
}
"#, "a%20%CE%B2%2B\n");
}

#[test]
fn test_providers_reset_clock_and_output_between_cases() {
    let p = Project::new(r#"
test "advance" with fake_clock(4000), capture_io {
    print(now_ms())
    advance_clock(25)
    sleep_ms(15)
    assert now_ms() == 4040
    print(now_ms())
    assert captured_output() == "4000\n4040"
}
test "reset" with fake_clock(4000), capture_io {
    assert now_ms() == 4000
    assert captured_output() == ""
}
"#);
    let out = p.cli("test", &["main.mg", "--json"], 0);
    let report = String::from_utf8(out.stdout).unwrap();
    assert!(report.contains("\"passed\":2,\"failed\":0,\"timed_out\":0"), "{report}");
}

#[test]
fn file_lifecycle_directory_order_and_missing_paths() {
    parity(&HOSTS, r#"
import std/fs as files
fn work() -> Result<str, str> needs { fs } {
    let folder = "scratch/π"
    assert fs_mkdir_all(folder)?
    assert fs_mkdir_all(folder)? and fs_is_dir(folder)
    let file = folder + "/notes"
    assert not fs_exists(file)?
    assert fs_read_text(file).is_err() and fs_read_bytes(file).is_err()
    assert fs_stat_size(file).is_err() and fs_list_dir(file).is_err()
    assert fs_remove(file) == -1
    assert fs_write_text(file, "α\n")? == 3
    assert files.append_text(file, "two")? == 3
    assert fs_stat_size(file)? == 6 and not fs_is_dir(file)
    assert fs_read_text(file)? == "α\ntwo"
    let dest = folder + "/z"
    assert fs_rename(file, dest)?
    assert not fs_exists(file)? and fs_exists(dest)?
    assert fs_write_text_sync(file, "x")? == 1
    let entries = files.list_dir(folder)?
    assert entries == ["notes", "z"]
    assert fs_remove(file) == 0 and fs_remove(dest) == 0
    let remaining = fs_list_dir(folder)?
    assert remaining.is_empty()
    return Ok(entries.join(","))
}
fn main() needs { fs, io } {
    match work() { Ok(names) { print(names) } Err(e) { print(e); exit(1) } }
}
"#, "notes,z\n");
}

#[test]
fn binary_random_access_sync_atomic_replacement_and_host_readback() {
    let source = r#"
fn work() -> Result<i64, str> needs { fs } {
    let data: [u8] = [0, 1, 255, 0, 2]
    assert fs_write_bytes("data", data)? == 5
    assert fs_read_bytes("data")? == data and fs_read_text("data").is_err()
    let f = fs_open_rw("data")?
    let replacement: [u8] = [0, 254]
    assert fs_pwrite(f, 1, replacement)? == 2
    assert fs_size(f)? == 5
    assert fs_pread(f, 1, 2)? == replacement
    let tail = fs_pread(f, 4, 32)?
    assert tail.len() == 1 and tail[0] == 2
    assert fs_sync(f) == 0
    fs_close(f)
    fs_close(f)
    assert fs_sync(f) == -1
    let final_data = fs_read_bytes("data")?
    assert fs_write_atomic("published", data)? == 5
    return fs_write_atomic("published", final_data)
}
fn main() needs { fs, io } {
    match work() { Ok(n) { print(n) } Err(e) { print(e); exit(1) } }
}
"#;
    for engine in HOSTS {
        let p = Project::new(source);
        let mut cmd = p.prepare(engine).unwrap();
        exact(engine, &run(&mut cmd, b""), 0, "5\n", "");
        for file in ["data", "published"] {
            assert_eq!(fs::read(p.0.join(file)).unwrap(), [0, 0, 254, 0, 2]);
        }
    }
}

#[test]
fn argument_boundaries_environment_stdin_stderr_and_exit_code() {
    let p = Project::new(r#"
fn inspect() -> Result<str, str> needs { io, env } {
    let argv = args()?
    assert argv == ["--json", "two words", "", "猫"]
    assert env_get("MAGIC_SUITE_VALUE") == Some("present π")
    assert env_get("MAGIC_SUITE_ABSENT") == None
    let text = read_stdin()?
    assert text == "one\n二\n"
    assert eprint("notice")? == 7
    return Ok(argv.join("|"))
}
fn main() needs { io, env } {
    match inspect() {
        Ok(line) { print(line); exit(23) }
        Err(e) { print(e); exit(1) }
    }
}
"#);
    for engine in HOSTS {
        let mut cmd = p.prepare(engine).unwrap();
        cmd.args(["--json", "two words", "", "猫"])
            .env("MAGIC_SUITE_VALUE", "present π")
            .env_remove("MAGIC_SUITE_ABSENT");
        exact(engine, &run(&mut cmd, "one\n二\n".as_bytes()), 23, "--json|two words||猫\n", "notice\n");
    }
}

#[test]
fn process_status_and_separate_streams_survive_child_failure() {
    parity(&HOSTS, r#"
fn worker() -> Result<i64, str> needs { exec } {
    let (code, out, err) = exec_run("/bin/sh", ["-c", "cat; printf diagnostic >&2; exit 17"], "payload\n", 5000)?
    assert out == "payload\n" and err == "diagnostic"
    let vars = {"MAGIC_CHILD_DATA": "custom value"}
    let (code2, value, errors) = exec_run_ex("/bin/sh", ["-c", "printf '%s' \"$MAGIC_CHILD_DATA\""], ".", vars, "", 5000)?
    assert code2 == 0 and value == "custom value" and errors == ""
    assert exec_run("./missing-command", [], "", 1000).is_err()
    match exec_run("sleep", ["4"], "", 100) {
        Ok(_) { assert false }
        Err(e) { assert e == "timeout" }
    }
    return Ok(code)
}
fn main() needs { io, exec } {
    match worker() { Ok(code) { print(code) } Err(e) { print(e); exit(1) } }
}
"#, "17\n");
}
