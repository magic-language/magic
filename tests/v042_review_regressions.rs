#![forbid(unsafe_code)]

pub mod common;

use common::{ALL, Engine, HOSTS, Project, exact, parity, run};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::Command;
use std::time::Duration;

#[test]
fn p0_1_map_float_encode_is_safe_in_dev_release_wasm_and_ubsan() {
    let src = r##"
struct Row {
    scores: Map<str, f64>
}
fn main() needs { io } {
    match json_decode<Map<str, f64>>(r#"{"k":1.5,"z":-0.0}"#) {
        Ok(v) { print(json_encode(v)) }
        Err(e) { print(e) }
    }
    match json_decode<[Row]>(r#"[{"scores":{"a":2.25,"b":1e20}}]"#) {
        Ok(v) { print(json_encode(v)) }
        Err(e) { print(e) }
    }
}
"##;
    parity(&ALL, src, "{\"k\":1.5,\"z\":-0}\n[{\"scores\":{\"a\":2.25,\"b\":100000000000000000000}}]\n");

    let p = Project::new(src);
    let build = run(
        p.magic("build")
            .env("MAGIC_CC_SINGLE_TU", "1")
            .env("MAGIC_CC_FLAGS", "-fsanitize=address,undefined -fno-omit-frame-pointer")
            .args(["--release", "main.mg", "-o", "san"]),
        b"",
    );
    assert!(build.status.success(), "{build:?}");
    let out = run(
        Command::new(p.0.join("san"))
            .current_dir(&p.0)
            .env("ASAN_OPTIONS", "detect_leaks=1:halt_on_error=1")
            .env("UBSAN_OPTIONS", "halt_on_error=1:print_stacktrace=1"),
        b"",
    );
    exact(Engine::Release, &out, 0, "{\"k\":1.5,\"z\":-0}\n[{\"scores\":{\"a\":2.25,\"b\":100000000000000000000}}]\n", "");
}

#[test]
fn p1_1_float_exact_tie_rounding_matches_across_all_engines_and_print() {
    let src = r#"
fn main() needs { io } {
    let f64s = json_decode<[f64]>("[1557336687159217.25,1125899906842624.25,-1557336687159217.25]").unwrap_or([])
    print(json_encode(f64s))
    print(f64s[0], f64s[1], f64s[2])
    let f32s = json_decode<[f32]>("[2473636.25,2097152.25,-2473636.25]").unwrap_or([])
    print(json_encode(f32s))
    print(f32s[0], f32s[1], f32s[2])
}
"#;
    parity(
        &ALL,
        src,
        "[1557336687159217.3,1125899906842624.3,-1557336687159217.3]\n\
1557336687159217.3 1125899906842624.3 -1557336687159217.3\n\
[2473636.3,2097152.3,-2473636.3]\n\
2473636.3 2097152.3 -2473636.3\n",
    );
}

#[test]
fn p2_2_lib_mode_with_flto_builds_with_vendor_objects() {
    let p = Project::new("fn total(text: str) -> i64 {\n    return json_decode<[i64]>(text).unwrap_or([]).len()\n}\n");
    let out = run(
        p.magic("build")
            .env("MAGIC_CC_FLAGS", "-flto")
            .args(["--lib", "--release", "main.mg", "-o", "lib.o"]),
        b"",
    );
    assert!(out.status.success(), "{out:?}");
    p.write("main.c", "extern char mg_fn_total;\nint main(void) { return &mg_fn_total == 0; }\n");
    let link = run(
        Command::new("clang")
            .current_dir(&p.0)
            .args(["main.c", "lib.o", "-lm", "-lpthread", "-o", "host"]),
        b"",
    );
    assert!(link.status.success(), "{link:?}");
    assert!(run(&mut Command::new(p.0.join("host")), b"").status.success());
}

#[test]
fn p2_3_http10_chunked_request_closes_even_with_keep_alive_header() {
    let src = r#"
import std/http as http

fn main() needs { io, net, fs } {
    let srv = http.listen("127.0.0.1:0").unwrap_or(-1)
    assert srv >= 0
    defer http.close(srv)
    let port = http.local_port(srv).unwrap_or(0)
    assert fs_write_atomic("port", str_to_bytes(to_str(port))).is_ok()
    match http.next(srv) {
        Ok(c) {
            let body = http_req_body(c)
            let _ = http_respond(c, 200, "text/plain", body)
        }
        Err(_) { assert false }
    }
    print("done")
}
"#;
    for engine in HOSTS {
        let p = Project::new(src);
        let mut cmd = p.prepare(engine).unwrap();
        let mut child = cmd.spawn().unwrap();
        let port = loop {
            if let Ok(s) = fs::read_to_string(p.0.join("port")) {
                if let Ok(n) = s.trim().parse::<u16>() {
                    break n;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        stream
            .write_all(b"POST /x HTTP/1.0\r\nHost: x\r\nConnection: keep-alive\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nhi\r\n0\r\n\r\n")
            .unwrap();
        let mut reply = Vec::new();
        stream.read_to_end(&mut reply).unwrap();
        let text = String::from_utf8_lossy(&reply);
        assert!(text.contains("200 OK"), "{engine:?}: {text}");
        assert!(text.to_ascii_lowercase().contains("connection: close"), "{engine:?}: {text}");
        assert!(text.ends_with("\r\n\r\nhi"), "{engine:?}: {text}");
        let status = child.wait().unwrap();
        assert!(status.success(), "{engine:?}: {status:?}");
    }
}

#[test]
fn p2_5_empty_cached_vendor_object_is_rebuilt() {
    let p = Project::new("fn main() needs { io } {\n    print(json_valid(\"[1]\"))\n}\n");
    let cache_dir = p.0.join("cache");
    let build = |out_name: &str| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_magic"));
        for key in ["MAGIC_NO_CACHE", "MAGIC_CC_ARCH", "MAGIC_CC_FLAGS", "MAGIC_CC_LTO", "MAGIC_CC_SINGLE_TU", "MAGIC_CC_SHARDS"] {
            cmd.env_remove(key);
        }
        let out = run(
            cmd.current_dir(&p.0)
                .env("XDG_CACHE_HOME", &cache_dir)
                .args(["build", "--release", "main.mg", "-o", out_name]),
            b"",
        );
        assert!(out.status.success(), "{out:?}");
    };
    build("a");
    let obj_dir = cache_dir.join("magic/build/obj");
    let mut truncated = 0usize;
    for entry in fs::read_dir(&obj_dir).unwrap() {
        let path = entry.unwrap().path();
        if path.file_name().unwrap().to_string_lossy().starts_with("vendor-yyjson-") {
            fs::write(&path, b"").unwrap();
            truncated += 1;
        }
    }
    assert_eq!(truncated, 1);
    p.write("main.mg", "fn main() needs { io } {\n    print(json_valid(\"[1,2]\"))\n}\n");
    build("b");
    exact(Engine::Release, &run(&mut Command::new(p.0.join("b")), b""), 0, "true\n", "");
}
