pub mod common;

use common::{Engine, HOSTS, Project, parity, rejects, run};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;
use std::time::Instant;

#[test]
fn array_and_struct_copies_pass_and_return_by_value() {
    parity(&HOSTS, r#"
value struct Point { x: i64, y: i64 }
value struct Triangle { points: [Point; 3] }
fn moved(t: Triangle) -> Triangle {
    let mut copy = t
    copy.points[1].x += 7
    return copy
}
fn change(mut t: Triangle) { t.points[2].y = 99 }
fn rotate(xs: [i64; 3]) -> [i64; 3] { return [xs[1], xs[2], xs[0]] }
fn main() needs { io } {
    let a = Triangle(points: [Point(x: 1, y: 2); 3])
    let mut b = moved(a)
    let before = b
    change(mut b)
    assert a.points[1].x == 1 and b.points[1].x == 8
    assert b.points[0].x == 1 and b.points[0].y == 2
    assert before.points[2].y == 2 and b.points[2].y == 99
    let mut arr: [i64; 3] = [3, 5, 7]
    let saved = arr
    arr[1] = 11
    let r = rotate(saved)
    print(r.len(), r[0], r[1], r[2], arr[1])
}
"#, "3 5 7 3 11\n");
}

#[test]
fn ring_buffer_repetition_evaluates_once_and_slots_are_independent() {
    parity(&HOSTS, r#"
value struct Slot { n: i64 }
fn seed(mut calls: i64) -> Slot { calls += 1; return Slot(n: -1) }
fn main() needs { io } {
    let mut calls = 0
    let mut ring: [Slot; 8] = [seed(mut calls); 8]
    assert calls == 1
    for i in 0..1000 { ring[i & 7] = Slot(n: i) }
    let mut total = 0
    for i in 0..ring.len() { total += ring[i].n }
    print(ring[0].n, ring[7].n, total)
}
"#, "992 999 7964\n");
}

#[test]
fn sizes_are_part_of_the_type_and_non_inline_fields_are_rejected() {
    for f in [
        "value struct Bad { name: str }",
        "value struct Bad { xs: [i64] }",
        "value struct Bad { map: Map<str, i64> }",
        "value struct Bad { next: Bad }",
        "value struct Bad { v: BytesView }",
        "linear struct File { id: i64 } value struct Bad { f: File }",
        "struct Boxed { n: i64 } value struct Bad { child: Boxed }",
        "fn bad(x: [str; 4]) {}",
    ] {
        rejects(f, "invalid_value_layout");
    }
    for source in [
        "fn bad(x: [u8; 0]) {}",
        "fn bad(x: [i64; 9223372036854775807]) {}",
        "fn bad(n: i64) { let xs = [0; n] }",
        "fn bad(x: [u8; 65537]) {}",
    ] {
        rejects(source, "invalid_array_length");
    }
    for source in [
        "fn bad() { let x: [i64; 3] = [1, 2] }",
        "fn bad() { let x: [u8; 3] = [0; 4] }",
        "fn bad(x: [i64; 3]) -> [i64; 2] { return x }",
        "fn bad(x: [i64]) -> [i64; 2] { return x }",
    ] {
        rejects(source, "type_mismatch");
    }
}

#[test]
fn dynamic_fixed_array_access_traps_on_both_edges() {
    for stmt in ["print(xs[black_box(-1)])", "xs[black_box(4)] = 9"] {
        let p = Project::new(&format!("fn main() needs {{ io }} {{ let mut xs: [i64; 4] = [0; 4]; {stmt}; print(1) }}"));
        for engine in HOSTS {
            let out = run(&mut p.prepare(engine).unwrap(), b"");
            assert_eq!(out.status.code(), Some(if engine == Engine::Vm { 1 } else { 101 }), "{out:?}");
            assert!(out.stdout.is_empty() && String::from_utf8_lossy(&out.stderr).contains("out of bounds"), "{out:?}");
        }
    }
}

#[test]
fn native_layout_has_exact_field_offsets_and_inline_array_stride() {
    let p = Project::new(r#"
value struct Item { id: i64, stamp: i64 }
value struct Block { marker: u8, items: [Item; 8] }
fn make(n: i64) -> Block { return Block(marker: 7, items: [Item(id: n, stamp: 4); 8]) }
fn main() needs { io } {
    let b = make(black_box(2))
    print(b.items[black_box(3)].id)
}
"#);
    let out = p.magic("build").args(["--release", "main.mg", "-o", "layout"])
        .env("MAGIC_CC_SINGLE_TU", "1").env("MAGIC_CC_FLAGS", "-save-temps=obj")
        .env("TMPDIR", &p.0).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let unit = fs::read_dir(&p.0).unwrap().map(|f| f.unwrap().path())
        .find(|f| f.extension().is_some_and(|s| s == "i")).expect("missing Clang preprocessed unit");
    let mut c = fs::OpenOptions::new().append(true).open(&unit).unwrap();
    c.write_all(br#"
_Static_assert(sizeof(mg_s_Item) == 16, "item header");
_Static_assert(__builtin_offsetof(mg_s_Item, mg_f_id) == 0, "id");
_Static_assert(__builtin_offsetof(mg_s_Item, mg_f_stamp) == 8, "stamp");
_Static_assert(__builtin_offsetof(mg_s_Block, mg_f_marker) == 0, "marker");
_Static_assert(__builtin_offsetof(mg_s_Block, mg_f_items) == 8, "array");
_Static_assert(sizeof(((mg_s_Block *)0)->mg_f_items) == 128, "inline storage");
_Static_assert(sizeof(mg_s_Block) == 136, "block header");
"#).unwrap();
    let check = Command::new("clang").args(["-std=c11", "-fsyntax-only", "-x", "cpp-output"]).arg(unit).output().unwrap();
    assert!(check.status.success(), "{check:?}");
}

const LOG_MAGIC: &str = r#"
fn kernel(data: [u8]) -> i64 {
    let log = bytes_view(data)
    let mut start = 0
    let mut score = 0
    while start < log.len() {
        let end = log.find_byte(10, start)
        assert end >= 0
        let line = log.slice(start, end)
        match line.split_once(32) {
            Some(fields) {
                let (tag, rest) = fields
                let sep = rest.find_byte(32, 0)
                let n = rest.slice(0, sep).parse_i64().unwrap_or(-1)
                assert n >= 0
                let weight = if tag.utf8() == Some(str_view("WARN")) { 3 } else { 1 }
                score += n * weight + i64(rest[rest.len() - 1])
            }
            None { assert false }
        }
        start = end + 1
    }
    return score
}
"#;

const LOG_RUST: &str = r#"
fn main() {
    let data = std::fs::read("input.bin").unwrap();
    let mut score = 0_i64;
    let mut rest = &data[..];
    while !rest.is_empty() {
        let end = rest.iter().position(|&b| b == b'\n').unwrap();
        let line = &rest[..end];
        let first = line.iter().position(|&b| b == b' ').unwrap();
        let tag = std::str::from_utf8(&line[..first]).ok();
        let fields = &line[first + 1..];
        let sep = fields.iter().position(|&b| b == b' ').unwrap();
        let n: i64 = std::str::from_utf8(&fields[..sep]).unwrap().parse().unwrap();
        assert!(n >= 0);
        let weight = if tag == Some("WARN") { 3 } else { 1 };
        score += n * weight + i64::from(*fields.last().unwrap());
        rest = &rest[end + 1..];
    }
    println!("{score}");
}
"#;

const FRAMES_MAGIC: &str = r#"
value struct Cell { total: i64, last: i64 }
fn word(data: [u8], at: i64) -> i64 {
    return i64(data[at]) | (i64(data[at + 1]) << 8) | (i64(data[at + 2]) << 16) | (i64(data[at + 3]) << 24)
}
fn update(old: Cell, amount: i64, sequence: i64) -> Cell {
    return Cell(total: old.total + amount, last: sequence)
}
fn kernel(data: [u8]) -> i64 {
    let mut index: [Cell; 256] = [Cell(total: 0, last: 0); 256]
    let mut pos = 0
    let mut bad = 0
    while pos < data.len() {
        let size = i64(data[pos]) + (i64(data[pos + 1]) << 8)
        assert size == 14
        let key = i64(data[pos + 2])
        let flags = i64(data[pos + 3])
        let amount = word(data, pos + 4)
        let sequence = word(data, pos + 8)
        let digest = ((amount ^ sequence) + key * 257 + flags) & 4294967295
        if digest == word(data, pos + 12) {
            index[key] = update(index[key], amount, sequence)
        } else { bad += 1 }
        pos += size + 2
    }
    let mut score = bad
    for i in 0..index.len() { score += index[i].total ^ index[i].last }
    return score
}
"#;

const FRAMES_RUST: &str = r#"
#[derive(Copy, Clone)]
struct Cell { total: i64, last: i64 }
fn word(bytes: &[u8], at: usize) -> i64 {
    i64::from(u32::from_le_bytes(bytes[at..at+4].try_into().unwrap()))
}
fn update(old: Cell, amount: i64, sequence: i64) -> Cell {
    Cell { total: old.total + amount, last: sequence }
}
fn main() {
    let data = std::fs::read("input.bin").unwrap();
    let mut index = [Cell { total: 0, last: 0 }; 256];
    let mut pos = 0;
    let mut bad = 0_i64;
    while pos < data.len() {
        let size = usize::from(u16::from_le_bytes([data[pos], data[pos + 1]]));
        assert_eq!(size, 14);
        let key = usize::from(data[pos + 2]);
        let flags = i64::from(data[pos + 3]);
        let amount = word(&data, pos + 4);
        let sequence = word(&data, pos + 8);
        let digest = ((amount ^ sequence) + key as i64 * 257 + flags) & 4294967295;
        if digest == word(&data, pos + 12) {
            index[key] = update(index[key], amount, sequence);
        } else { bad += 1; }
        pos += size + 2;
    }
    let score = index.iter().fold(bad, |n, cell| n + (cell.total ^ cell.last));
    println!("{score}");
}
"#;

const BYTES: usize = 64 * 1024 * 1024;

fn logs(out: &mut impl Write) -> i64 {
    let mut sum = 0;
    for i in 0..BYTES / 32 {
        let n = (i as i64 * 1_000_003 + 19) % 100_000_000;
        let warn = i % 7 == 0;
        let tag = if warn { "WARN" } else { "INFO" };
        let tail = 128 + (i % 128) as u8;
        write!(out, "{tag} {n:08} tenant=shard{i:04x}", i = i & 65535).unwrap();
        out.write_all(&[tail, 10]).unwrap();
        sum += n * if warn { 3 } else { 1 } + i64::from(tail);
    }
    sum
}

fn frames(out: &mut impl Write) -> i64 {
    let mut totals = [0_i64; 256];
    let mut latest = [0_i64; 256];
    let mut invalid = 0;
    for i in 0..(BYTES / 16) as u32 {
        let amount = i.wrapping_mul(2_654_435_761).rotate_left(7);
        let key = (amount >> 16) as u8;
        let flags = (i >> 4) as u8;
        let mut digest = (amount ^ i).wrapping_add(u32::from(key) * 257 + u32::from(flags));
        if i % 97 == 0 {
            digest ^= 1;
            invalid += 1;
        } else {
            totals[key as usize] += i64::from(amount);
            latest[key as usize] = i64::from(i);
        }
        out.write_all(&[14, 0, key, flags]).unwrap();
        for n in [amount, i, digest] { out.write_all(&n.to_le_bytes()).unwrap(); }
    }
    invalid + (0..256).map(|k| totals[k] ^ latest[k]).sum::<i64>()
}

const PROBE: &str = r#"
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <sys/types.h>
static volatile int64_t calls;
static void *volatile control;
void *__real_malloc(size_t);
void *__real_calloc(size_t, size_t);
void *__real_realloc(void *, size_t);
void *__real_aligned_alloc(size_t, size_t);
int __real_posix_memalign(void **, size_t, size_t);
void *__real_mmap(void *, size_t, int, int, int, off_t);
void *__wrap_malloc(size_t n) { calls++; return __real_malloc(n); }
void *__wrap_calloc(size_t n, size_t s) { calls++; return __real_calloc(n, s); }
void *__wrap_realloc(void *p, size_t n) { calls++; return __real_realloc(p, n); }
void *__wrap_aligned_alloc(size_t a, size_t n) { calls++; return __real_aligned_alloc(a, n); }
int __wrap_posix_memalign(void **p, size_t a, size_t n) { calls++; return __real_posix_memalign(p, a, n); }
void *__wrap_mmap(void *p, size_t n, int prot, int flags, int fd, off_t off) {
    calls++;
    return __real_mmap(p, n, prot, flags, fd, off);
}
void probe_begin(void) {
    calls = 0;
    control = malloc(32);
    if (!control || calls != 1) abort();
    free(control);
    calls = 0;
}
int64_t probe_end(int64_t result) { return result >= 0 ? calls : -1; }
"#;

fn program(kernel: &str, instrument: bool) -> String {
    let (ffi, extra, start, stop) = if instrument {
        ("extern \"C\" fn probe_begin()\nextern \"C\" fn probe_end(result: i64) -> i64", ", ffi",
         "probe_begin()", "print(probe_end(score))")
    } else {
        ("", "", "", "")
    };
    let execute_needs = if instrument { "fs, io, ffi" } else { "fs" };
    format!(r#"{ffi}
{kernel}
fn execute() -> Result<i64, str> needs {{ {execute_needs} }} {{
    let data = fs_read_bytes("input.bin")?
    assert data.len() == 67108864
    {start}
    let score = kernel(data)
    {stop}
    return Ok(score)
}}
fn main() needs {{ fs, io{extra} }} {{ print(execute().unwrap_or(-1)) }}
"#)
}

#[derive(Clone, Copy, Debug)]
enum Work { Logs, Frames }

impl Work {
    fn setup(self) -> (Project, String) {
        let (mg, rs) = match self { Self::Logs => (LOG_MAGIC, LOG_RUST), Self::Frames => (FRAMES_MAGIC, FRAMES_RUST) };
        let p = Project::new(&program(mg, false));
        p.write("probe.mg", &program(mg, true));
        p.write("probe.c", PROBE);
        p.write("baseline.rs", rs);
        let mut file = BufWriter::new(File::create(p.0.join("input.bin")).unwrap());
        let answer = match self { Self::Logs => logs(&mut file), Self::Frames => frames(&mut file) };
        file.flush().unwrap();
        assert_eq!(file.get_ref().metadata().unwrap().len(), BYTES as u64);
        (p, format!("{answer}\n"))
    }
}

fn magic_build(p: &Project) -> Command {
    let mut cmd = p.magic("build");
    cmd.arg("--release").env("MAGIC_CC_ARCH", "none")
        .env_remove("MAGIC_CC_LTO").env_remove("MAGIC_CC_FLAGS")
        .env_remove("MAGIC_CC_SINGLE_TU").env_remove("MAGIC_CC_SHARDS");
    cmd
}

fn zero_allocations(work: Work) {
    let (p, expected) = work.setup();
    let mut cmd = magic_build(&p);
    let flags = concat!(
        "probe.c -fno-builtin-malloc -fno-builtin-calloc -fno-builtin-realloc ",
        "-Wl,--wrap=malloc,--wrap=calloc,--wrap=realloc,--wrap=aligned_alloc,",
        "--wrap=posix_memalign,--wrap=mmap"
    );
    cmd.args(["probe.mg", "-o", "measured"]).env("MAGIC_CC_SINGLE_TU", "1").env("MAGIC_CC_FLAGS", flags);
    let out = run(&mut cmd, b"");
    assert!(out.status.success(), "{work:?} {out:?}");
    let out = run(Command::new(p.0.join("measured")).current_dir(&p.0), b"");
    common::exact(Engine::Release, &out, 0, &format!("0\n{expected}"), "");
}

fn timed(cmd: &mut Command, expected: Option<&str>) -> u128 {
    let start = Instant::now();
    let out = cmd.output().unwrap();
    let ns = start.elapsed().as_nanos();
    assert!(out.status.success(), "{cmd:?} {out:?}");
    if let Some(stdout) = expected {
        assert_eq!(out.stdout, stdout.as_bytes(), "{cmd:?}");
        assert!(out.stderr.is_empty(), "{cmd:?} {out:?}");
    }
    ns
}

fn paired(rounds: usize, mut sample: impl FnMut(usize) -> u128) -> [u128; 2] {
    assert!(rounds % 2 == 1);
    let mut times = [Vec::new(), Vec::new()];
    for round in 0..=rounds {
        for i in [round % 2, 1 - round % 2] {
            let ns = sample(i);
            if round > 0 { times[i].push(ns); }
        }
    }
    eprintln!("Magic and Rust wall ns {times:?}");
    times.map(|mut t| { t.sort_unstable(); t[rounds / 2] })
}

fn peak(p: &Project, binary: &str, expected: &str) -> u64 {
    let mut cmd = Command::new("/usr/bin/time");
    cmd.current_dir(&p.0).args(["-o", "peak", "-f", "%M", binary]);
    let out = run(&mut cmd, b"");
    common::exact(Engine::Release, &out, 0, expected, "");
    let kib: u64 = fs::read_to_string(p.0.join("peak")).unwrap().trim().parse().unwrap();
    assert!(kib > 0);
    kib
}

fn compare(work: Work) {
    let (p, expected) = work.setup();
    let sysroot = Command::new("rustc").args(["--print", "sysroot"]).output().unwrap();
    assert!(sysroot.status.success());
    let rustc = PathBuf::from(String::from_utf8(sysroot.stdout).unwrap().trim()).join("bin/rustc");
    let bins = ["./magic-app", "./rust-app"];
    let builds = paired(if matches!(work, Work::Frames) { 5 } else { 1 }, |i| {
        let target = p.0.join(bins[i]);
        if target.exists() { fs::remove_file(target).unwrap(); }
        if i == 0 {
            timed(magic_build(&p).args(["main.mg", "-o", bins[i]]), None)
        } else {
            timed(Command::new(&rustc).current_dir(&p.0).args(["--edition=2024", "-O", "baseline.rs", "-o", bins[i]]), None)
        }
    });
    let sizes = bins.map(|bin| {
        let out = Command::new("strip").current_dir(&p.0).args(["--strip-all", bin]).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let n = fs::metadata(p.0.join(bin)).unwrap().len();
        assert!(n > 0);
        n
    });
    let wall = paired(9, |i| timed(Command::new("timeout").current_dir(&p.0).args(["15s", bins[i]]), Some(&expected)));
    eprintln!("{work:?} Magic / Rust medians ns build={builds:?} run={wall:?} stripped bytes={sizes:?}");
    let enforce_timing = std::env::var_os("MAGIC_BENCH_STRICT").is_some_and(|value| value == "1");
    match work {
        Work::Logs => {
            let mut high = [0; 2];
            for round in 0..3 {
                for i in [round % 2, 1 - round % 2] {
                    high[i] = high[i].max(peak(&p, bins[i], &expected));
                }
            }
            eprintln!("Magic / Rust peak KiB {high:?}");
            assert!(high[0] <= high[1], "RSS KiB {high:?}");
        }
        Work::Frames => {
            if enforce_timing {
                assert!(builds[0] * 5 <= builds[1], "compile ns {builds:?}");
            }
            assert!(sizes[0] * 3 <= sizes[1], "stripped bytes {sizes:?}");
        }
    }
    if enforce_timing {
        assert!(wall[0] * 100 <= wall[1] * 115, "wall ns {wall:?}");
    }
}

static SERIAL: Mutex<()> = Mutex::new(());

#[test]
fn zero_copy_log_tokens_allocate_nothing_after_input_load() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    zero_allocations(Work::Logs);
}

#[test]
fn value_index_copy_pass_and_return_allocate_nothing_after_input_load() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    zero_allocations(Work::Frames);
}

#[test]
fn zero_copy_64_mib_log_wall_and_peak_rss_vs_rustc_o() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    compare(Work::Logs);
}

#[test]
fn framed_index_wall_build_and_stripped_size_vs_rustc_o() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    compare(Work::Frames);
}
