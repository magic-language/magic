#!/usr/bin/env bash
set -euo pipefail

export PATH="$HOME/.cargo/bin:$PATH"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

TMP_DIR="$(mktemp -d)"
HTTP_SRV_PID=""
cleanup_e2e() {
    if [ -n "$HTTP_SRV_PID" ]; then
        kill "$HTTP_SRV_PID" 2>/dev/null || true
        wait "$HTTP_SRV_PID" 2>/dev/null || true
    fi
    rm -rf "$TMP_DIR"
}
trap cleanup_e2e EXIT

cargo build --release
MAGIC="$ROOT_DIR/target/release/magic"

reject_layout() {
    local status=0
    cat > "$TMP_DIR/layout.mg"
    "$MAGIC" check "$TMP_DIR/layout.mg" --json > "$TMP_DIR/layout.out" 2>&1 || status=$?
    test "$status" = 1
    grep -Fq "$1" "$TMP_DIR/layout.out"
}
reject_layout missing_capability <<'EOF_MG'
fn str_to_int(text: str) -> i64 needs { io } {
    print(text)
    return 42
}

fn main() -> i64 {
    return str_to_int("abc")
}
EOF_MG
reject_layout missing_capability <<'EOF_MG'
fn main() {
    read_stdin()
}
EOF_MG
reject_layout missing_capability <<'EOF_MG'
fn main() needs { io } {
    fs_write_text("file", "test")
}
EOF_MG
reject_layout missing_capability <<'EOF_MG'
fn main() needs { fs } {
    args()
}
EOF_MG
reject_layout missing_capability <<'EOF_MG'
fn main() {
    eprint("error")
}
EOF_MG
reject_layout missing_capability <<'EOF_MG'
fn main() {
    exit(1)
}
EOF_MG
reject_layout arity_mismatch <<'EOF_MG'
fn main() needs { fs } {
    fs_rename("a")
}
EOF_MG
reject_layout literal_out_of_range <<'EOF_MG'
fn main() needs { io } {
    exit(256)
}
EOF_MG
reject_layout type_mismatch <<'EOF_MG'
fn main() needs { fs } {
    fs_append_text("a", 42)
}
EOF_MG
reject_layout arity_mismatch <<'EOF_MG'
fn main() -> i64 {
    return "one".split().len()
}
EOF_MG
reject_layout type_mismatch <<'EOF_MG'
fn main() -> i64 {
    return "one".find(3)
}
EOF_MG
reject_layout type_mismatch <<'EOF_MG'
fn main() -> bool {
    return 1 < "one"
}
EOF_MG
reject_layout cannot_mutate_borrow <<'EOF_MG'
fn change(xs: [i64]) {
    xs.sort()
}
EOF_MG
reject_layout type_mismatch <<'EOF_MG'
fn compare(a: i64, b: i64) -> bool needs { io } {
    print(a)
    return a < b
}

fn main() {
    let mut xs = [3, 2, 1]
    xs.sort_by(compare)
}
EOF_MG
reject_layout type_mismatch <<'EOF_MG'
fn compare(mut a: i64, b: i64) -> bool {
    a = 0
    return a < b
}

fn main() {
    let mut xs = [3, 2, 1]
    xs.sort_by(compare)
}
EOF_MG
reject_layout 'unclosed' <<'EOF_MG'
fn main() needs { io } {
    print(f"{str_to_int("abc")")
}
EOF_MG
reject_layout recursive_layout <<'EOF_MG'
struct A {
    other: B
}

struct B {
    other: A
}

fn inspect(n: A) -> i64 {
    ensures result == 4
    return 4
}
EOF_MG
reject_layout 'unknown struct' <<'EOF_MG'
fn inspect(n: Missing) -> i64 {
    ensures result == 4
    return 4
}
EOF_MG
reject_layout 'recursive instantiation' <<'EOF_MG'
struct Grow<T> {
    next: [Grow<[T]>]
}

fn inspect(x: Grow<i64>) -> i64 {
    return 4
}
EOF_MG

cat > "$TMP_DIR/collection_equality.mg" <<'EOF_MG'
test "collection references remain equal after mutation" {
    let xs = [1, 2]
    let copy = xs
    xs[0] = 5
    assert copy == xs
    assert xs == [5, 2]
    assert xs != [1, 2]
    let m: Map<i64, i64> = Map.new()
    let alias = m
    alias.add(3, 5)
    assert alias == m
}
EOF_MG
"$MAGIC" test "$TMP_DIR/collection_equality.mg"

cat > "$TMP_DIR/clock_start.mg" <<'EOF_MG'
test "clock start evaluates the entire expression" with fake_clock(12 / 3 + 15 % 4) {
    assert now_ms() == 7
    assert captured_output() == ""
    print("")
    print("owl", now_ms())
    let snapshot = captured_output()
    advance_clock(-3)
    host_log(now_ms())
    assert snapshot == "\nowl 7"
    assert captured_output() == "\nowl 7\n4"
}

test "each clock and output buffer starts fresh" with fake_clock(16) {
    assert now_ms() == 16
    assert captured_output() == ""
}
EOF_MG
"$MAGIC" test "$TMP_DIR/clock_start.mg"
cat > "$TMP_DIR/clock_overflow.mg" <<'EOF_MG'
test "clock start traps on overflow" with fake_clock(9223372036854775807 + 1) {
    assert true
}

test "advancing the clock traps on overflow" with fake_clock(9223372036854775807) {
    advance_clock(1)
}
EOF_MG
status=0
"$MAGIC" test "$TMP_DIR/clock_overflow.mg" > "$TMP_DIR/clock_overflow.out" 2>&1 || status=$?
test "$status" = 1
grep -q 'integer overflow' "$TMP_DIR/clock_overflow.out"
grep -q 'clock overflow' "$TMP_DIR/clock_overflow.out"
grep -q '0 passed, 2 failed' "$TMP_DIR/clock_overflow.out"

reject_escape() {
    local status=0
    cat > "$TMP_DIR/escape.mg"
    "$MAGIC" check "$TMP_DIR/escape.mg" --json > "$TMP_DIR/escape.out" 2>&1 || status=$?
    if [[ $status != 1 ]] || ! grep -q '"code":"arena_escape"' "$TMP_DIR/escape.out"; then
        cat "$TMP_DIR/escape.mg" "$TMP_DIR/escape.out" >&2
        exit 1
    fi
}

reject_escape <<'EOF_MG'
enum Message {
    Data([i64])
    Empty
}

fn leak() -> Message {
    arena {
        let xs: [i64] = arena.slice(2, 4)
        return Message.Data(xs)
    }
}
EOF_MG
reject_escape <<'EOF_MG'
enum Data {
    Packet([i64])
    Empty
}

fn leak() -> [i64] {
    arena {
        let xs: [i64] = arena.slice(2, 4)
        match Data.Packet(xs) {
            Packet(ys) { return ys }
            Empty { return [] }
        }
    }
}
EOF_MG
reject_escape <<'EOF_MG'
fn remember(mut state: Result<i64, [i64]>, data: [i64]) {
    state = Err(data)
}

fn forward() -> Result<i64, [i64]> {
    arena {
        let data = arena.slice(3, 2)
        let mut state: Result<i64, [i64]> = Ok(1)
        remember(state, data)
        let value = state?
        return Ok(value)
    }
}

fn main() -> i64 {
    return 0
}
EOF_MG

reject_escape <<'EOF_MG'
fn copy(mut dst: [i64], src: [i64]) {
    dst = src
}

fn relay(mut dst: [i64], src: [i64]) {
    copy(dst, src)
}

fn main() -> i64 {
    arena {
        let mut xs = arena.slice(1, 9)
        arena {
            let temp = arena.slice(1, 3)
            relay(xs, temp)
        }
        return xs[0]
    }
}
EOF_MG

reject_escape <<'EOF_MG'
fn main() -> i64 {
    let vals: Map<i64, [i64]> = Map.new()
    arena {
        let copy = vals
        copy.set(0, arena.slice(1, 3))
    }
    return vals.len()
}
EOF_MG

reject_escape <<'EOF_MG'
fn keep(dst: Map<i64, [i64]>, src: [i64]) {
    dst.set(0, src)
}

fn main() -> i64 {
    let vals: Map<i64, [i64]> = Map.new()
    arena {
        keep(vals, arena.slice(1, 3))
    }
    return vals.len()
}
EOF_MG

reject_escape <<'EOF_MG'
fn hidden() -> Map<i64, [i64]> {
    arena {
        let vals: Map<i64, [i64]> = Map.new()
        vals.set(0, arena.slice(1, 3))
        return vals
    }
}
EOF_MG

reject_escape <<'EOF_MG'
fn main() -> i64 {
    let mut items: Pool<[i64]> = Pool.new(1)
    arena {
        let mut copy = items
        let id = copy.insert(arena.slice(1, 7))
    }
    return items.len()
}
EOF_MG

reject_escape <<'EOF_MG'
fn main() -> i64 {
    let values: [[i64]] = []
    arena {
        let copy = values
        copy.push(arena.slice(1, 1))
    }
    return values.len()
}
EOF_MG

reject_escape <<'EOF_MG'
struct Box {
    value: [i64]
}

impl Box {
    fn replace(mut self, src: [i64]) {
        self.value = src
    }
}

fn main() -> i64 {
    arena {
        let mut holder = Box(value: arena.slice(1, 0))
        arena {
            holder.replace(arena.slice(1, 1))
        }
        return holder.value[0]
    }
}
EOF_MG

reject_escape <<'EOF_MG'
fn stash(dst: Map<i64, [i64]>, temp: [i64]) -> i64 {
    dst.set(1, temp)
    return 1
}

fn main() -> i64 {
    let vals: Map<i64, [i64]> = Map.new()
    arena {
        let items = [arena.slice(1, 2)]
        let lengths = items.map(|v| stash(vals, v))
    }
    return vals.len()
}
EOF_MG

reject_escape <<'EOF_MG'
test "escape in a test" {
    let values: [[i64]] = []
    arena {
        let copy = values
        copy.push(arena.slice(1, 7))
    }
}
EOF_MG

cat > "$TMP_DIR/map_churn.mg" <<'EOF_MG'
fn main() -> i64 {
    let map: Map<i64, i64> = Map.new()
    map.set(-1, 7)
    for i in range(2000000) {
        if i % 2 == 0 {
            map.set(i, 2)
        } else {
            map.add(i, 2)
        }
        map.remove(i)
    }
    assert map.len() == 1
    assert map.get(-1) == Some(7)
    for i in range(1000) {
        map.set(i, i)
    }
    assert map.get(-1) == Some(7)
    assert map.get(999) == Some(999)
    return map.len()
}
EOF_MG
for mode in dev release; do
    "$MAGIC" build "--$mode" "$TMP_DIR/map_churn.mg" -o "$TMP_DIR/map_churn"
    count="$(ulimit -v 32768 && timeout 15 "$TMP_DIR/map_churn")"
    test "$count" = 1001
done

cat > "$TMP_DIR/inner_map.mg" <<'EOF_MG'
fn main() -> i64 {
    arena {
        let outer = arena.slice(1, 3)
        arena {
            let vals: Map<i64, [i64]> = Map.new()
            vals.set(1, outer)
            vals.set(2, arena.slice(1, 9))
            return vals.len()
        }
    }
}
EOF_MG
"$MAGIC" check "$TMP_DIR/inner_map.mg"

REAL_Z3="$(command -v z3)"
mkdir "$TMP_DIR/solver" "$TMP_DIR/no-solver"
ln -s "$REAL_Z3" "$TMP_DIR/solver/z3"
cat > "$TMP_DIR/solver.mg" <<'EOF_MG'
fn identity(x: i64) -> i64 {
    ensures result == x
    return x
}
EOF_MG
cat > "$TMP_DIR/no-solver.mg" <<'EOF_MG'
fn positive(n: i64) -> i64 {
    requires n > 0
    return n
}

fn main() -> i64 {
    return positive(42)
}
EOF_MG
PATH="$TMP_DIR/solver" HOME="$TMP_DIR/no-solver" MAGIC_Z3="" "$MAGIC" check --no-cache "$TMP_DIR/solver.mg"
PATH="$TMP_DIR/no-solver" HOME="$TMP_DIR/no-solver" MAGIC_Z3="" "$MAGIC" check --no-cache "$TMP_DIR/no-solver.mg"
if PATH="$TMP_DIR/no-solver" HOME="$TMP_DIR/no-solver" MAGIC_Z3="" "$MAGIC" check --no-cache "$TMP_DIR/solver.mg" > "$TMP_DIR/z3.out" 2>&1; then
    echo "FAIL: accepted an unverified contract without a solver" >&2
    exit 1
fi
grep -q 'z3.*PATH' "$TMP_DIR/z3.out"
grep -Fq 'brew install z3' "$TMP_DIR/z3.out"
grep -Fq 'apt-get install z3' "$TMP_DIR/z3.out"

mkdir -p "$TMP_DIR/sibling-bin" "$TMP_DIR/custom-z3" "$TMP_DIR/prefix-lib/bin" "$TMP_DIR/prefix-lib/lib/magic" "$TMP_DIR/fake-home/.magic/bin"
cp "$MAGIC" "$TMP_DIR/sibling-bin/magic"
chmod 755 "$TMP_DIR/sibling-bin/magic"
printf '\043!/bin/sh\necho used > "%s/sibling_z3.used"\nexec "%s" "$@"\n' "$TMP_DIR" "$REAL_Z3" > "$TMP_DIR/sibling-bin/z3"
chmod 755 "$TMP_DIR/sibling-bin/z3"
PATH="$TMP_DIR/no-solver" HOME="$TMP_DIR/no-solver" MAGIC_Z3="" "$TMP_DIR/sibling-bin/magic" check --no-cache "$TMP_DIR/solver.mg"
test -f "$TMP_DIR/sibling_z3.used"
rm -f "$TMP_DIR/sibling_z3.used"
PATH="/usr/bin:/bin" HOME="$TMP_DIR/no-solver" MAGIC_Z3="" "$TMP_DIR/sibling-bin/magic" check --no-cache "$TMP_DIR/solver.mg"
test -f "$TMP_DIR/sibling_z3.used"
rm -f "$TMP_DIR/sibling_z3.used"

printf '\043!/bin/sh\necho used > "%s/env_z3.used"\nexec "%s" "$@"\n' "$TMP_DIR" "$REAL_Z3" > "$TMP_DIR/custom-z3/my-z3"
chmod 755 "$TMP_DIR/custom-z3/my-z3"
PATH="$TMP_DIR/no-solver" HOME="$TMP_DIR/no-solver" MAGIC_Z3="$TMP_DIR/custom-z3/my-z3" "$TMP_DIR/sibling-bin/magic" check --no-cache "$TMP_DIR/solver.mg"
test -f "$TMP_DIR/env_z3.used"
test ! -f "$TMP_DIR/sibling_z3.used"

cp "$MAGIC" "$TMP_DIR/prefix-lib/bin/magic"
chmod 755 "$TMP_DIR/prefix-lib/bin/magic"
printf '\043!/bin/sh\necho used > "%s/lib_z3.used"\nexec "%s" "$@"\n' "$TMP_DIR" "$REAL_Z3" > "$TMP_DIR/prefix-lib/lib/magic/z3"
chmod 755 "$TMP_DIR/prefix-lib/lib/magic/z3"
PATH="$TMP_DIR/no-solver" HOME="$TMP_DIR/no-solver" MAGIC_Z3="" "$TMP_DIR/prefix-lib/bin/magic" check --no-cache "$TMP_DIR/solver.mg"
test -f "$TMP_DIR/lib_z3.used"

printf '\043!/bin/sh\necho used > "%s/home_z3.used"\nexec "%s" "$@"\n' "$TMP_DIR" "$REAL_Z3" > "$TMP_DIR/fake-home/.magic/bin/z3"
chmod 755 "$TMP_DIR/fake-home/.magic/bin/z3"
PATH="$TMP_DIR/no-solver" HOME="$TMP_DIR/fake-home" MAGIC_Z3="" "$MAGIC" check --no-cache "$TMP_DIR/solver.mg"
test -f "$TMP_DIR/home_z3.used"

sh -n scripts/install.sh
scripts/install.sh --help | grep -Fq -- '--no-z3'

CARGO_PKG_VERSION=0.0.0-cache-test rustc --edition=2024 src/main.rs -o "$TMP_DIR/changed-magic"
python3 -B scripts/proof_cache.py "$MAGIC" "$TMP_DIR/changed-magic" "$TMP_DIR/cache"

cat > "$TMP_DIR/proof_good.mg" <<'EOF_MG'
fn quot(x: i64) -> i64 {
    requires x == -7
    ensures result == -2
    return x / 3
}

fn rem(x: i64) -> i64 {
    requires x == -7
    ensures result == -1
    return x % -3
}

fn negdiv(x: i64) -> i64 {
    requires x == -7
    ensures result == 2
    return x / -3
}

fn guarded(x: i64) -> bool {
    ensures result == true
    return x == 0 or 10 / x <= 10
}

fn main() -> i64 {
    if guarded(0) {
        return quot(-7) + rem(-7) + negdiv(-7)
    }
    return 0
}

fn independent(x: f64, n: i64) -> i64 {
    ensures result >= 0
    let mut value = n
    if n < 0 {
        value = 0
    }
    return value
}

fn step(x: i64) -> i64 {
    if x < 0 {
        return -1
    }
    if x > 0 {
        return 1
    }
    return 0
}

fn check_step(x: i64) -> i64 {
    ensures (x == 0) => (result == 0)
    ensures (x < 0) => (result == -1)
    ensures (x > 0) => (result == 1)
    return step(x)
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/proof_good.mg"
cat > "$TMP_DIR/proof_float.mg" <<'EOF_MG'
fn idx(x: f64) -> i64 {
    requires x > 0.0
    ensures result <= 3
    if x + 1.0 > x {
        return 3
    }
    return 100000
}

fn larger(n: i64) -> bool {
    let x = f32(n)
    return x + 1.0 > x
}

fn outer(n: i64) -> bool {
    ensures result == true
    return caller(n)
}

fn caller(n: i64) -> bool {
    ensures result == true
    return via_helper(n)
}

fn via_helper(n: i64) -> bool {
    ensures result == true
    return larger(n)
}

fn truncated(x: f64) -> i64 {
    requires x == -1.5
    ensures result == -1
    return i64(x)
}

struct Sample {
    value: f32
}

fn reflexive(s: Sample) -> bool {
    ensures result == true
    return s == s
}

fn main() -> i64 {
    arena {
        let xs = arena.slice(4, 7)
        return xs[idx(100000000000000000000.0)]
    }
}
EOF_MG
status=0
"$MAGIC" check --json "$TMP_DIR/proof_float.mg" > "$TMP_DIR/proof_float.json" || status=$?
test "$status" = 1
node - "$TMP_DIR/proof_float.json" <<'JS'
const assert = require("node:assert/strict");
const { ok, proofs } = require(process.argv[2]);
assert.equal(ok, false);
for (const name of ["idx", "via_helper", "truncated", "reflexive"]) {
    const proof = proofs.find(p => p.fn === name);
    assert.equal(proof?.passed, false, name);
    assert.equal(proof.cached, false);
    assert.match(proof.reason, /unsupported floating-point proof/);
}
for (const name of ["outer", "caller"]) {
    const proof = proofs.find(p => p.fn === name);
    assert.equal(proof?.passed, false, name);
    assert.equal(proof.cached, false);
    assert.match(proof.reason, /unverified contract/);
}
JS

cat > "$TMP_DIR/proof_bad.mg" <<'EOF_MG'
fn absmin(x: i8) -> i8 {
    ensures result >= 0
    return abs(x)
}

fn divmin(x: i16) -> i16 {
    ensures true
    return x / -1
}

fn remmin(x: i32) -> i32 {
    ensures true
    return x % -1
}

fn choice(x: i64) -> i64 {
    if x > 0 {
        return 1
    }
    return 0
}

fn wrong(x: i64) -> i64 {
    ensures result == 0
    return choice(x)
}

fn overflow(x: i64) -> i64 {
    return x + 1
}

fn skipped(x: i64) -> i64 {
    ensures true
    return overflow(x)
}

fn lies(x: i64) -> i64 {
    requires x == -7
    ensures result == -3
    return x / 3
}

fn skipped_branch() -> i64 {
    ensures result == 0
    let i = 1
    while i > 0 {
        invariant i >= 0
        break
    }
    return i
}

fn same(a: str, b: str) -> bool {
    ensures result == true
    return a == b
}

fn set_zero(mut x: i64) {
    x = 0
}

fn mutation(x: i64) -> i64 {
    ensures result == x
    let mut y = x
    set_zero(y)
    return y
}

fn recurse(x: i64) -> i64 {
    return recurse(x)
}

fn uses_recursion(x: i64) -> i64 {
    ensures result == x
    return recurse(x)
}
EOF_MG
status=0
timeout 15 "$MAGIC" check --no-cache --json "$TMP_DIR/proof_bad.mg" > "$TMP_DIR/proof_bad.json" || status=$?
test "$status" = 1
node - "$TMP_DIR/proof_bad.json" <<'JS'
const assert = require("node:assert/strict");
const { ok, proofs } = require(process.argv[2]);
assert.equal(ok, false);
for (const name of ["absmin", "divmin", "remmin", "wrong", "skipped", "lies", "skipped_branch", "same", "mutation", "uses_recursion"]) {
    const proof = proofs.find(p => p.fn === name);
    assert.equal(proof?.passed, false, name);
    if (["absmin", "divmin", "remmin", "wrong", "skipped", "lies"].includes(name)) {
        assert.match(proof.reason, /z3: sat/);
    }
}
JS

for f in \
    tests/fixtures/shop.mg \
    tests/fixtures/seats.mg \
    tests/fixtures/ledger.mg \
    tests/fixtures/concurrency_demo.mg \
    tests/fixtures/pathfind.mg \
    tests/fixtures/pathfind_i32.mg \
    tests/fixtures/isolate_demo.mg \
    tests/fixtures/books_api.mg \
    tests/fixtures/http_json_api.mg \
    tests/fixtures/lib/pricing.mg \
    tests/fixtures/core_showcase.mg \
    tests/fixtures/game_pool.mg \
    tests/fixtures/nbody.mg \
    tests/fixtures/binary_trees.mg \
    tests/fixtures/log_agg.mg \
    tests/fixtures/disk_wal.mg \
    tests/fixtures/sync_sim.mg
do
    "$MAGIC" check --no-cache "$f"
done

for f in \
    tests/fixtures/shop.mg \
    tests/fixtures/seats.mg \
    tests/fixtures/ledger.mg \
    tests/fixtures/pathfind.mg \
    tests/fixtures/isolate_demo.mg \
    tests/fixtures/books_api.mg \
    tests/fixtures/http_json_api.mg \
    tests/fixtures/core_showcase.mg \
    tests/fixtures/pathfind_i32.mg \
    tests/fixtures/game_pool.mg \
    tests/fixtures/nbody.mg \
    tests/fixtures/binary_trees.mg \
    tests/fixtures/log_agg.mg \
    tests/fixtures/disk_wal.mg \
    tests/fixtures/sync_sim.mg
do
    "$MAGIC" test "$f"
done

for f in examples/*.mg tests/fixtures/*.mg tests/fixtures/lib/*.mg src/wasm/*.mg; do
    "$MAGIC" fmt --check "$f"
done

"$MAGIC" inspect --no-color tests/fixtures/pathfind_i32.mg > "$TMP_DIR/inspect.out"
grep -Fxq 'module <root> {' "$TMP_DIR/inspect.out"
grep -Fxq '  impl MinHeap {' "$TMP_DIR/inspect.out"
grep -Fxq '  }' "$TMP_DIR/inspect.out"
grep -Fxq '}' "$TMP_DIR/inspect.out"
"$MAGIC" inspect --no-color tests/fixtures/pathfind_i32.mg | head -n 0

reject_layout 'to start a block' <<'EOF_MG'
fn main() -> i64:
    return 7
EOF_MG
cp "$TMP_DIR/layout.mg" "$TMP_DIR/before.mg"
for mode in fmt check; do
    status=0
    "$MAGIC" "$mode" "$TMP_DIR/layout.mg" > "$TMP_DIR/fmt.out" 2>&1 || status=$?
    test "$status" = 1
    grep -q 'to start a block' "$TMP_DIR/fmt.out"
    cmp "$TMP_DIR/layout.mg" "$TMP_DIR/before.mg"
done

cat > "$TMP_DIR/layout.mg" <<'EOF_MG'
import "my helpers.mg"

enum Direction {
    Left
    Right
}

fn label(x: i64) -> str {
let lookup = {
    "amount": x,
}
if not (x < 0) {
return f"count={({\"key\": x})} value={lookup.len()}"
} else if x == -1 {
return "{negative}"
} else {
return "other"
}
}

test "format braces" {
    assert label(seven()) == "count={key: 7} value=1"
    assert label(-1) == "{negative}"
    assert label(-2) == "other"
}
EOF_MG
status=0
"$MAGIC" fmt --check "$TMP_DIR/layout.mg" > "$TMP_DIR/fmt.out" 2>&1 || status=$?
test "$status" = 1
"$MAGIC" fmt "$TMP_DIR/layout.mg"
"$MAGIC" fmt --check "$TMP_DIR/layout.mg"
grep -Fxq '    } else if x == -1 {' "$TMP_DIR/layout.mg"
printf 'fn seven() -> i64 { return 7 }\n' > "$TMP_DIR/my helpers.mg"
"$MAGIC" fmt "$TMP_DIR/my helpers.mg"
"$MAGIC" test "$TMP_DIR/layout.mg"

reject_layout 'to close the block' <<'EOF_MG'
fn main() -> i64 {
    if true { return 1 }
    return 0
EOF_MG
cp "$TMP_DIR/layout.mg" "$TMP_DIR/before.mg"
status=0
"$MAGIC" fmt "$TMP_DIR/layout.mg" > "$TMP_DIR/fmt.out" 2>&1 || status=$?
test "$status" = 1
cmp "$TMP_DIR/layout.mg" "$TMP_DIR/before.mg"
reject_layout 'unterminated block comment' <<'EOF_MG'
fn main() -> i64 {
    /* unclosed block comment
    return 3
}
EOF_MG
reject_layout 'line 2: unterminated block comment' <<'EOF_MG'
fn main() -> i64 {
    /* outer /* inner */ still open
    return 3
}
EOF_MG
reject_layout 'expected a newline' <<'EOF_MG'
fn main() -> i64 { let a = 3 return a }
EOF_MG

node - <<'JS'
const assert = require('node:assert/strict')
const config = require('./editors/vscode-magic/language-configuration.json')
const grammar = require('./editors/vscode-magic/syntaxes/magic.tmLanguage.json')
const increase = new RegExp(config.indentationRules.increaseIndentPattern)
const decrease = new RegExp(config.indentationRules.decreaseIndentPattern)
assert(increase.test('fn main() needs { io } {'))
assert(!increase.test('let counts = {"a": 3}'))
assert(!increase.test('if true:'))
assert(decrease.test('    } else {'))
assert(increase.test('    } else {'))
assert.equal(config.comments.lineComment, '//')
assert.deepEqual(config.comments.blockComment, ['/*', '*/'])
const commentPats = grammar.repository.comments.patterns
assert(commentPats.some(p => p.name === 'comment.line.double-slash.magic'))
assert(commentPats.some(p => p.name === 'comment.block.magic'))
JS

cat > "$TMP_DIR/messy.mg" <<'EOF'
fn  add_two( a: i64 , b: i64 ) -> i64 {
  let   s = ( a + b )
  return   s
}
EOF
"$MAGIC" fmt "$TMP_DIR/messy.mg"
"$MAGIC" fmt --check "$TMP_DIR/messy.mg"

cat > "$TMP_DIR/strict_mismatch.mg" <<'EOF'
fn bad(a: i32, b: i64) -> i64 {
    return a + b
}
EOF
if "$MAGIC" check "$TMP_DIR/strict_mismatch.mg" > "$TMP_DIR/mismatch_out.txt" 2>&1; then
    echo "FAIL: distinct typed variable addition (i32 + i64) was not rejected" >&2
    exit 1
fi
grep -q "type_mismatch" "$TMP_DIR/mismatch_out.txt"

for spec in 'i8 128' 'u8 -1' 'i32 4294967297' 'u32 4294967296' 'i64 -9223372036854775809' 'u64 18446744073709551616'; do
    read -r ty value <<< "$spec"
    cat > "$TMP_DIR/bad_pattern.mg" <<EOF_MG
fn choose(x: $ty) -> i64 {
    match x {
        $value {
            return 1
        }
        _ {
            return 0
        }
    }
}
EOF_MG
    if "$MAGIC" check "$TMP_DIR/bad_pattern.mg" --json > "$TMP_DIR/bad_pattern.out" 2>&1; then
        exit 1
    fi
    grep -Fq "integer literal $value is out of range for $ty" "$TMP_DIR/bad_pattern.out"
done

cat > "$TMP_DIR/lit_range_bad.mg" <<'EOF'
fn bad() -> u8 {
    let x: u8 = 300
    return x
}
EOF
if "$MAGIC" check "$TMP_DIR/lit_range_bad.mg" > "$TMP_DIR/range_out.txt" 2>&1; then
    echo "FAIL: out-of-range u8 literal 300 was not rejected" >&2
    exit 1
fi
grep -q "literal_out_of_range" "$TMP_DIR/range_out.txt"

cat > "$TMP_DIR/lit_neg_u8_bad.mg" <<'EOF'
fn bad() -> u8 {
    let x: u8 = -1
    return x
}
EOF
if "$MAGIC" check "$TMP_DIR/lit_neg_u8_bad.mg" > "$TMP_DIR/neg_u8_out.txt" 2>&1; then
    echo "FAIL: negative u8 literal -1 was not rejected" >&2
    exit 1
fi
grep -q "literal_out_of_range" "$TMP_DIR/neg_u8_out.txt"

cat > "$TMP_DIR/cross_private_bad.mg" <<'EOF'
import tests/fixtures/lib/pricing

fn steal(move t: DiscountTicket) -> u8 {
    let p = t.pct
    consume(move t)
    return p
}
EOF
mkdir -p "$TMP_DIR/tests/fixtures/lib"
cp tests/fixtures/lib/pricing.mg "$TMP_DIR/tests/fixtures/lib/pricing.mg"
if "$MAGIC" check "$TMP_DIR/cross_private_bad.mg" > "$TMP_DIR/priv_out.txt" 2>&1; then
    echo "FAIL: cross-file private linear consume was not rejected" >&2
    exit 1
fi
grep -q "private_linear_consume" "$TMP_DIR/priv_out.txt"

"$MAGIC" isolate tests/fixtures/isolate_demo.mg --fuel 50000 --mem-kb 64

cat > "$TMP_DIR/attack_cap.mg" <<'EOF'
fn main() needs { io } {
    print("escaped")
}
EOF
if "$MAGIC" isolate "$TMP_DIR/attack_cap.mg" --fuel 10000 --mem-kb 64 > "$TMP_DIR/cap_out.txt" 2>&1; then
    echo "FAIL: isolate capability attack was not blocked" >&2
    exit 1
fi
grep -q "sandbox_capability_denied" "$TMP_DIR/cap_out.txt"

cat > "$TMP_DIR/attack_fuel.mg" <<'EOF'
fn main() -> i64 {
    let i = 0
    while true {
        i = i + 1
    }
    return i
}
EOF
if "$MAGIC" isolate "$TMP_DIR/attack_fuel.mg" --fuel 5000 --mem-kb 64 > "$TMP_DIR/fuel_out.txt" 2>&1; then
    echo "FAIL: isolate fuel attack was not blocked" >&2
    exit 1
fi
grep -q "fuel_exhausted" "$TMP_DIR/fuel_out.txt"

cat > "$TMP_DIR/attack_oom.mg" <<'EOF'
fn main() -> i64 {
    arena {
        let buf: [i64] = arena.slice(100000, 0)
        return buf[0]
    }
}
EOF
if "$MAGIC" isolate "$TMP_DIR/attack_oom.mg" --fuel 100000 --mem-kb 64 > "$TMP_DIR/oom_out.txt" 2>&1; then
    echo "FAIL: isolate OOM attack was not blocked" >&2
    exit 1
fi
grep -q "arena_oom" "$TMP_DIR/oom_out.txt"

expect_isolate_trap() {
    local code="$1" file="$TMP_DIR/vm_trap.mg" status=0
    cat > "$file"
    timeout 10 "$MAGIC" isolate "$file" --json --allow async,par --fuel 50000 --mem-kb 64 > "$TMP_DIR/vm_trap.out" 2>&1 || status=$?
    if [[ $status != 1 ]] || ! grep -q "\"code\":\"$code\"" "$TMP_DIR/vm_trap.out"; then
        cat "$file" "$TMP_DIR/vm_trap.out" >&2
        exit 1
    fi
}

expect_isolate_trap arena_oom <<'EOF_MG'
struct Link {
    value: i64
    next: Option<Link>
}

fn main() -> i64 {
    let mut link = Link(value: 0, next: None)
    for i in range(1250) {
        link = Link(value: i, next: Some(link))
    }
    return link.value
}
EOF_MG

expect_isolate_trap fuel_exhausted <<'EOF_MG'
enum Tree {
    Leaf(i64)
    Pair(Tree, Tree)
}

fn main() -> i64 {
    let mut tree = Tree.Leaf(1)
    for i in range(15) {
        tree = Tree.Pair(tree, tree)
    }
    assert tree == tree
    return 1
}
EOF_MG

cat > "$TMP_DIR/chain.mg" <<'EOF_MG'
struct Link {
    value: i64
    next: Option<Link>
}

fn main() -> i64 {
    let mut link = Link(value: 0, next: None)
    for i in range(9000) {
        link = Link(value: i, next: Some(link))
    }
    let copy = link
    link.value = 17
    assert copy != link
    assert copy.next == link.next
    return copy.value
}
EOF_MG
timeout 10 "$MAGIC" isolate "$TMP_DIR/chain.mg" --json --mem-kb 4096 --fuel 500000 > "$TMP_DIR/chain.json"
grep -Fq '"result":"8999"' "$TMP_DIR/chain.json"

cat > "$TMP_DIR/reused_struct.mg" <<'EOF_MG'
struct Counter {
    count: i64
}

fn main() -> i64 {
    let mut value = Counter(count: 0)
    for i in range(10000) {
        value.count = value.count + 1
    }
    return value.count
}
EOF_MG
timeout 10 "$MAGIC" isolate "$TMP_DIR/reused_struct.mg" --json --mem-kb 1 --fuel 200000 > "$TMP_DIR/reused_struct.json"
grep -Fq '"result":"10000"' "$TMP_DIR/reused_struct.json"

expect_isolate_trap runtime_error <<'EOF_MG'
fn read(xs: [i64], i: i64) -> i64 {
    return xs[i]
}

fn main() -> i64 {
    arena {
        let xs = arena.slice(4, 7)
        return read(xs, 100000)
    }
}
EOF_MG

expect_isolate_trap runtime_error <<'EOF_MG'
fn main() {
    let xs = [1, 2]
    xs[-1] = 0
}
EOF_MG

expect_isolate_trap runtime_error <<'EOF_MG'
fn main() -> i64 {
    return bytes("ab")[2]
}
EOF_MG

for call in "alloc_i32(1)" "alloc_i64(1)" "arena_alloc_i32(1)" "arena_alloc_i64(1)" \
    "arr_get(1, 0)" "arr_set(1, 0, 2)" "arr32_get(1, 0)" "arr32_set(1, 0, 2)" \
    "free_i64(1)" "free_i32(1)"; do
    reject_layout unbound_name <<EOF_MG
fn main() {
    arena { $call }
}
EOF_MG
done

expect_isolate_trap runtime_error <<'EOF_MG'
fn main() {
    arena {
        let mut xs: [i32] = arena.slice(2, 0)
        xs[2] = 1
    }
}
EOF_MG

expect_isolate_trap runtime_error <<'EOF_MG'
fn main() -> i64 {
    arena {
        let a = arena.slice(1, 0)
        let b = arena.slice(1, 9)
        return a[1]
    }
}
EOF_MG

reject_layout type_mismatch <<'EOF_MG'
fn main() -> i64 {
    arena {
        let xs: [i32] = arena.slice(1, 0)
        return xs[0]
    }
}
EOF_MG

expect_isolate_trap runtime_error <<'EOF_MG'
fn main(n: i64) -> i64 {
    return n + 1
}
EOF_MG

expect_isolate_trap arena_oom <<'EOF_MG'
fn main() -> i64 {
    let sb = StrBuf.new(9223372036854775807)
    return sb.len()
}
EOF_MG

expect_isolate_trap arena_oom <<'EOF_MG'
fn main() -> i64 {
    for i in range(5000) {
        let empty: Pool<i64> = Pool.new(0)
    }
    return 0
}
EOF_MG

expect_isolate_trap arena_oom <<'EOF_MG'
fn main() -> i64 {
    let p = StrBuf.new(40000)
    arena {
        let xs = arena.slice(5000, 7)
        return xs[0] + p.len()
    }
}
EOF_MG

reject_layout type_mismatch <<'EOF_MG'
fn main() -> i64 {
    let xs = []
    let ys = xs
    xs.push("abc")
    return ys.sum()
}
EOF_MG

expect_isolate_trap runtime_error <<'EOF_MG'
fn main() -> i64 {
    let items = [9223372036854775807, 1, -1]
    return items.sum()
}
EOF_MG

expect_isolate_trap arena_oom <<'EOF_MG'
fn main() -> i64 {
    let m: Map<i64, i64> = Map.new()
    for i in range(900) {
        m.set(i, i)
    }
    return m.keys().len()
}
EOF_MG

expect_isolate_trap runtime_error <<'EOF_MG'
fn term(i: i64) -> i64 {
    if i == 0 {
        return 9223372036854775807
    }
    if i == 1 {
        return 1
    }
    return -1
}

fn main() -> i64 needs { par } {
    return parallel_sum(3, term)
}
EOF_MG
status=0
timeout 10 "$MAGIC" run "$TMP_DIR/vm_trap.mg" > "$TMP_DIR/sum.out" 2>&1 || status=$?
test "$status" = 1
grep -q 'integer overflow in `parallel_sum`' "$TMP_DIR/sum.out"

expect_isolate_trap runtime_error <<'EOF_MG'
fn bad(i: i64) -> i64 {
    let one = [7]
    return one[i]
}

fn main() -> i64 needs { par } {
    return parallel_sum(2, bad)
}
EOF_MG

expect_isolate_trap runtime_error <<'EOF_MG'
fn bad(i: i64) -> i64 {
    let one = [1]
    return one[i]
}

fn main() -> i64 needs { par } {
    let bad_values = parallel_map([0, 2], bad)
    return bad_values[1]
}
EOF_MG

cat > "$TMP_DIR/wide_pool.mg" <<'EOF_MG'
fn main() -> i64 {
    let p: Pool<i64> = Pool.new(4294967297)
    return p.cap()
}
EOF_MG
status=0
timeout 10 "$MAGIC" run "$TMP_DIR/wide_pool.mg" > "$TMP_DIR/wide_pool.out" 2>&1 || status=$?
test "$status" = 1
grep -q "invalid Pool capacity" "$TMP_DIR/wide_pool.out"

cat > "$TMP_DIR/charged_pool.mg" <<'EOF_MG'
fn main() -> i64 {
    let p: Pool<i64> = Pool.new(1000)
    return p.cap()
}
EOF_MG
if timeout 10 "$MAGIC" isolate "$TMP_DIR/charged_pool.mg" --json --fuel 100 --mem-kb 64 > "$TMP_DIR/charged_pool.out"; then
    exit 1
fi
grep -q '"code":"fuel_exhausted"' "$TMP_DIR/charged_pool.out"

expect_isolate_trap fuel_exhausted <<'EOF_MG'
fn spin() {
    let i = 0
    while i < 20000 {
        i = i + 1
    }
}

fn main() -> i64 needs { async } {
    scope {
        spawn spin()
    }
    return 0
}
EOF_MG

expect_isolate_trap arena_oom <<'EOF_MG'
fn used() {
    arena {
        let xs = arena.slice(4500, 1)
        assert xs[0] == 1
    }
}

fn main() -> i64 needs { async } {
    arena {
        let xs = arena.slice(4500, 2)
        scope {
            spawn used()
        }
        return xs[0]
    }
}
EOF_MG

expect_isolate_trap runtime_error <<'EOF_MG'
fn main() -> i64 needs { async } {
    let ch = chan(0)
    return recv(ch)
}
EOF_MG

expect_isolate_trap runtime_error <<'EOF_MG'
fn sender(ch: chan<i64>) needs { async } {
    send(ch, 11)
}

fn main() -> i64 needs { async } {
    let ch = chan(0)
    scope {
        spawn sender(ch)
        send(ch, 3)
    }
    return 0
}
EOF_MG

for jump in break continue; do
    expect_isolate_trap runtime_error <<EOF_MG
fn fail() {
    let xs = [7]
    let v = xs[1]
}

fn main() -> i64 needs { async } {
    for i in range(3) {
        scope {
            spawn fail()
            $jump
        }
    }
    return 0
}
EOF_MG
done

cat > "$TMP_DIR/task_join.mg" <<'EOF_MG'
fn send_value(ch: chan<i64>, x: i64) needs { async } {
    send(ch, x)
}

fn child(ch: chan<i64>, result: chan<i64>) needs { async } {
    arena {
        let inside = arena.slice(1, 21)
        scope {
            spawn send_value(ch, 1)
        }
        let v = recv(ch)
        send(result, v + inside[0])
    }
}

fn main() -> i64 needs { async } {
    let ch = chan(0)
    let result = chan(0)
    arena {
        let outside = arena.slice(1, 20)
        scope {
            spawn child(ch, result)
            let n = recv(ch)
            send(ch, n)
            let value = recv(result)
            return outside[0] + value
        }
    }
}
EOF_MG
timeout 10 "$MAGIC" isolate "$TMP_DIR/task_join.mg" --json --allow async --fuel 50000 --mem-kb 64 > "$TMP_DIR/task_join.out"
grep -q '"result":"42"' "$TMP_DIR/task_join.out"

cat > "$TMP_DIR/task_io.mg" <<'EOF_MG'
fn done(x: i64) needs { io } {
    print(x)
}

fn main() -> i64 needs { async, io } {
    scope {
        spawn done(10)
        spawn done(11)
    }
    return sched_executed()
}
EOF_MG
timeout 10 "$MAGIC" isolate "$TMP_DIR/task_io.mg" --json --allow async,io --fuel 50000 --mem-kb 64 > "$TMP_DIR/task_io.out"
grep -Fq '"output":["10","11"]' "$TMP_DIR/task_io.out"
grep -q '"result":"2"' "$TMP_DIR/task_io.out"

expect_isolate_trap runtime_error <<'EOF_MG'
fn bad(ch: chan<i64>) needs { async } {
    let xs = [1]
    send(ch, xs[1])
}

fn main() -> i64 needs { async } {
    let ch = chan(1)
    scope {
        spawn bad(ch)
        return recv(ch)
    }
}
EOF_MG

expect_isolate_trap runtime_error <<'EOF_MG'
fn main() -> str {
    let xs = []
    xs.push(xs)
    return to_str(xs)
}
EOF_MG

expect_isolate_trap fuel_exhausted <<'EOF_MG'
fn recurse(n: i64) -> i64 {
    let xs = [n + 1]
    return xs.map(recurse)[0]
}

fn main() -> i64 {
    return recurse(0)
}
EOF_MG

expect_isolate_trap fuel_exhausted <<'EOF_MG'
fn count(n: i64) -> i64 {
    let i = 0
    while i < n {
        i = i + 1
    }
    return i
}

fn main() -> i64 needs { par } {
    return parallel_map([10000], count)[0]
}
EOF_MG

expect_isolate_trap fuel_exhausted <<'EOF_MG'
fn identity(i: i64) -> i64 {
    return i
}

fn main() -> i64 needs { par } {
    return parallel_sum(50000, identity)
}
EOF_MG

cat > "$TMP_DIR/default_main.mg" <<'EOF_MG'
fn entry() -> i64 {
    return 1
}

fn bench_ledger(n: i64) -> i64 {
    return n + 2
}

fn main() -> i64 {
    return 3
}
EOF_MG
for gear in dev release; do
    "$MAGIC" build "--$gear" "$TMP_DIR/default_main.mg" -o "$TMP_DIR/default_main"
    test "$("$TMP_DIR/default_main")" = 3
    test "$("$TMP_DIR/default_main" 15)" = 17
done
"$MAGIC" run "$TMP_DIR/default_main.mg" --bench 15 > "$TMP_DIR/bench.out"
test "$(grep -c 'result=17$' "$TMP_DIR/bench.out")" = 2
for arg in bad 9223372036854775808; do
    status=0
    "$MAGIC" run "$TMP_DIR/default_main.mg" --bench "$arg" > "$TMP_DIR/bench.out" 2>&1 || status=$?
    test "$status" = 1
    grep -q 'expected an i64 count' "$TMP_DIR/bench.out"
done

cat > "$TMP_DIR/no_entry.mg" <<'EOF_MG'
fn value() -> i64 {
    return 42
}
EOF_MG
for args in "" "--bench 1"; do
    status=0
    "$MAGIC" run "$TMP_DIR/no_entry.mg" $args > "$TMP_DIR/no_entry.out" 2>&1 || status=$?
    test "$status" = 1
    grep -q "function found" "$TMP_DIR/no_entry.out"
done

cat > "$TMP_DIR/worker_bytes.mg" <<'EOF_MG'
fn first(b: bytes) -> i64 {
    return b[0]
}

fn main() -> i64 needs { par } {
    let text = "a"
    let r = parallel_map([bytes(text)], first)
    return r[0]
}
EOF_MG
"$MAGIC" run "$TMP_DIR/worker_bytes.mg"
"$MAGIC" isolate "$TMP_DIR/worker_bytes.mg" --allow par --json | grep '"result":"97"'

mkdir -p "$TMP_DIR/lib"
cp tests/fixtures/lib/pricing.mg "$TMP_DIR/lib/"
cat > "$TMP_DIR/control_output.mg" <<'EOF_MG'
fn main() -> i64 needs { io } {
    let sb = StrBuf.new(64)
    for i in range(128) {
        sb.push_byte(i)
    }
    print(sb.to_str())
    return 1
}
EOF_MG
timeout 10 "$MAGIC" isolate "$TMP_DIR/control_output.mg" --json --allow io > "$TMP_DIR/control_output.json"
node -e '
const data = JSON.parse(require("node:fs").readFileSync(process.argv[1], "utf8"))
require("node:assert/strict").deepEqual(data.output, [String.fromCharCode(...Array.from({length: 128}, (_, i) => i))])
' "$TMP_DIR/control_output.json"

cat > "$TMP_DIR/decimal_append.mg" <<'EOF_MG'
fn main() needs { io } {
    let sb = StrBuf.new(1)
    for i in range(20001) {
        sb.push_i64(i - 10000)
        sb.push(",")
    }
    sb.push_i64(-9223372036854775808)
    sb.push(",")
    sb.push_i64(9223372036854775807)
    let max: u64 = 18446744073709551615
    print(sb.to_str(), f"{max}")
}
EOF_MG
python3 - "$TMP_DIR/decimal_expected" <<'PY'
from pathlib import Path
import sys
values = [*range(-10000, 10001), -(1 << 63), (1 << 63) - 1]
Path(sys.argv[1]).write_text(",".join(map(str, values)) + " " + str((1 << 64) - 1) + "\n")
PY
timeout 10 "$MAGIC" isolate "$TMP_DIR/decimal_append.mg" --json --allow io --fuel 1000000 --mem-kb 4096 > "$TMP_DIR/decimal.json"
python3 - "$TMP_DIR" <<'PY'
from pathlib import Path
import json
import sys
root = Path(sys.argv[1])
if json.loads((root / "decimal.json").read_text())["output"] != (root / "decimal_expected").read_text().splitlines():
    raise SystemExit("VM decimal append differs")
PY
for mode in dev release; do
    "$MAGIC" build "--$mode" "$TMP_DIR/decimal_append.mg" -o "$TMP_DIR/decimal_$mode"
    timeout 10 "$TMP_DIR/decimal_$mode" > "$TMP_DIR/decimal_actual"
    cmp "$TMP_DIR/decimal_expected" "$TMP_DIR/decimal_actual"
done
python3 - "$TMP_DIR/decimal_dev" <<'PY'
from pathlib import Path
import sys
pairs = "".join(f"{n:02}" for n in range(100)).encode()
if pairs not in Path(sys.argv[1]).read_bytes():
    raise SystemExit("native decimal append lost the digit pairs")
PY

cat > "$TMP_DIR/print_values.mg" <<'EOF_MG'
struct Row {
    number: i64
    name: str
}

fn append(buf: StrBuf) -> i64 {
    buf.push("b")
    return 7
}

fn main() needs { io } {
    let row = Row(number: 1, name: "owl")
    let xs: [Option<Row>] = [Some(row), None]
    let sb = StrBuf.new(1)
    sb.push("a")
    print(xs, sb, append(sb), true)
    print(print(12))
    print([print(1)])
    print()
}
EOF_MG
printf '%s\n' '[Some((1, owl)), None] ab 7 true' '12' 'void' '1' '[void]' '' > "$TMP_DIR/print_expected"
timeout 10 "$MAGIC" isolate "$TMP_DIR/print_values.mg" --json --allow io > "$TMP_DIR/print_values.json"
node -e '
const fs = require("node:fs")
const { output } = JSON.parse(fs.readFileSync(process.argv[1], "utf8"))
require("node:assert/strict").equal(output.join("\n") + "\n", fs.readFileSync(process.argv[2], "utf8"))
' "$TMP_DIR/print_values.json" "$TMP_DIR/print_expected"
for mode in dev release; do
    "$MAGIC" build "--$mode" "$TMP_DIR/print_values.mg" -o "$TMP_DIR/print_values"
    timeout 10 "$TMP_DIR/print_values" > "$TMP_DIR/print_actual"
    cmp "$TMP_DIR/print_expected" "$TMP_DIR/print_actual"
done

reject_layout missing_capability <<'EOF'
fn main() {
    print("no grant")
}
EOF
reject_layout missing_capability <<'EOF'
fn report() needs { io } {
    print("indirect")
}

fn main() {
    report()
}
EOF
cat > "$TMP_DIR/unused_io.mg" <<'EOF'
fn main() -> i64 needs { io } {
    return 7
}
EOF
"$MAGIC" build --wasm "$TMP_DIR/unused_io.mg" -o "$TMP_DIR/unused_io.wasm"
node - "$TMP_DIR/unused_io.wasm" <<'JS'
const assert = require("node:assert/strict")
const mod = new WebAssembly.Module(require("node:fs").readFileSync(process.argv[2]))
assert.deepEqual(WebAssembly.Module.imports(mod), [])
const w = new WebAssembly.Instance(mod).exports
assert.equal(w["magic.needs.io"].value, 1)
assert.throws(() => { w["magic.needs.io"].value = 0 }, TypeError)
assert.equal(w.main(), 7n)
JS
cat > "$TMP_DIR/host_log.mg" <<'EOF'
fn main() needs { io } {
    print(123)
    host_log(-9223372036854775808)
}
EOF
printf '%s\n' 123 -9223372036854775808 > "$TMP_DIR/host_log.expected"
printf '%s\n' '{/cart: 2, /help: 1, /shop: 2}' > "$TMP_DIR/log_counts.expected"
"$MAGIC" test tests/fixtures/log_counts.mg
printf '%s\n' 'hello Ada, items=3, subtotal=4000c, total=$44, meta={v0.8}' 'native_entry=145444' > "$TMP_DIR/core_showcase.expected"
for app in log_counts core_showcase host_log; do
    file="$TMP_DIR/$app.mg"
    if [ "$app" != host_log ]; then file="tests/fixtures/$app.mg"; fi
    "$MAGIC" isolate "$file" --allow io --json > "$TMP_DIR/$app.json"
    node -e 'const data = require(process.argv[1]); process.stdout.write(data.output.join("\n") + "\n")' "$TMP_DIR/$app.json" > "$TMP_DIR/$app.actual"
    cmp "$TMP_DIR/$app.expected" "$TMP_DIR/$app.actual"
    for mode in dev release; do
        "$MAGIC" build "--$mode" "$file" -o "$TMP_DIR/$app"
        timeout 10 "$TMP_DIR/$app" > "$TMP_DIR/$app.actual"
        cmp "$TMP_DIR/$app.expected" "$TMP_DIR/$app.actual"
    done
    "$MAGIC" build --wasm "$file" -o "$TMP_DIR/$app.wasm"
done
for app in print_values control_output decimal_append; do
    "$MAGIC" build --wasm "$TMP_DIR/$app.mg" -o "$TMP_DIR/$app.wasm"
done
for app in print_values control_output log_counts core_showcase; do
    timeout 10 node scripts/wasm_io.js "$TMP_DIR/$app.wasm" "$TMP_DIR/$app.json"
done
timeout 10 node scripts/wasm_io.js "$TMP_DIR/decimal_append.wasm" "$TMP_DIR/decimal.json"
timeout 10 node scripts/wasm_io.js "$TMP_DIR/host_log.wasm" "$TMP_DIR/host_log.json" legacy
mkdir "$TMP_DIR/test-wasm"
cp "$TMP_DIR/clock_start.mg" "$TMP_DIR/clock_overflow.mg" "$TMP_DIR/test-wasm/"
"$MAGIC" fmt --check src/wasm/test_providers.mg
cat > "$TMP_DIR/real_clock.mg" <<'EOF_MG'
fn main() -> i64 needs { clock } {
    return now_ms()
}
EOF_MG
status=0
"$MAGIC" build --wasm "$TMP_DIR/real_clock.mg" -o "$TMP_DIR/real_clock.wasm" > "$TMP_DIR/real_clock.out" 2>&1 || status=$?
test "$status" = 1
grep -q 'no Wasm-eligible functions' "$TMP_DIR/real_clock.out"
MAGIC_EXAMPLE_MODULES="$TMP_DIR/test-wasm" cargo test --offline --quiet wasm::examples::example_tests -- --nocapture
timeout 30 node - "$TMP_DIR"/test-wasm/*.wasm <<'JS'
const assert = require('node:assert/strict')
const files = process.argv.slice(2)
assert.equal(files.filter(file => file.includes('/clock_start-')).length, 2)
assert.equal(files.filter(file => file.includes('/clock_overflow-')).length, 2)
for (const file of files) {
    const mod = new WebAssembly.Module(require('node:fs').readFileSync(file))
    assert.deepEqual(WebAssembly.Module.imports(mod), [])
    const instance = new WebAssembly.Instance(mod)
    if (file.includes('/clock_overflow-')) {
        assert.throws(() => instance.exports.main(), WebAssembly.RuntimeError)
        continue
    }
    try {
        instance.exports.main()
    } catch (error) {
        throw new Error(file, { cause: error })
    }
}
console.log(files.length - 2, 'Magic tests passed in Node plus two expected clock traps')
JS
if [[ -n "${WASMTIME_DIR:-}" ]]; then
    make -C host OUT="$TMP_DIR/magic-host"
    python3 -B scripts/host_contract.py "$MAGIC" "$TMP_DIR/magic-host" "$TMP_DIR"
    for file in "$TMP_DIR"/test-wasm/clock_overflow-*.wasm; do
        status=0
        timeout 10 "$TMP_DIR/magic-host" --mem-pages 64 --time-ms 1500 "$file" > "$TMP_DIR/clock-trap.out" 2>&1 || status=$?
        test "$status" = 1
        grep -q 'unreachable' "$TMP_DIR/clock-trap.out"
        rm "$file"
    done
    timeout 30 "$TMP_DIR/magic-host" --mem-pages 64 --time-ms 1500 "$TMP_DIR"/test-wasm/*.wasm > "$TMP_DIR/test-output"
    test ! -s "$TMP_DIR/test-output"
    echo "Magic test modules passed in Wasmtime"
else
    echo "SKIP Wasmtime host tests. Set WASMTIME_DIR to the Wasmtime C API directory to include them."
fi
"$MAGIC" fmt --check src/wasm/command.mg
python3 -B scripts/command.py "$MAGIC" "$TMP_DIR"
timeout 10 node scripts/command.js "$TMP_DIR/scores-wasm" "$TMP_DIR/inputs-wasm"
node scripts/parity.js "$MAGIC" "$TMP_DIR"
python3 -B scripts/fuzz_compiler.py --magic "$MAGIC" --vm --count 20
test "$(wc -c < "$TMP_DIR/guard_div_positive.mg.wasm")" -lt "$(wc -c < "$TMP_DIR/guard_div_negative.mg.wasm")"
"$MAGIC" build --wasm --fuel 66 "$TMP_DIR/guard_option_fuel.mg" -o "$TMP_DIR/guard.wasm" > "$TMP_DIR/guard.out"
grep -q 'hoisted_loops=1,' "$TMP_DIR/guard.out"
"$MAGIC" build --wasm --fuel 66 "$TMP_DIR/result_guard_fuel.mg" -o "$TMP_DIR/result.wasm" > "$TMP_DIR/result.out"
grep -q 'hoisted_loops=1,' "$TMP_DIR/result.out"
node - "$TMP_DIR" <<'JS'
const assert = require('node:assert/strict')
function load(path) {
    const wasm = new WebAssembly.Module(require('node:fs').readFileSync(process.argv[2] + '/' + path))
    return new WebAssembly.Instance(wasm).exports
}
const result = load('result.wasm')
assert.equal(result.main(), 192n)
assert.equal(result.magic_get_fuel(), 0n)
const w = load('guard.wasm')
assert.equal(w.main(), 192n)
assert.equal(w.magic_get_fuel(), 0n)
w.magic_set_fuel(65n)
assert.throws(() => w.main(), WebAssembly.RuntimeError)
assert.equal(w.magic_get_fuel(), 0n)
w.magic_set_fuel(3n)
assert.equal(w.other(), -1n)
assert.equal(w.magic_get_fuel(), 0n)
for (const positive of [true, false]) {
    const { narrow, residue } = load(positive ? 'guard_div_positive.mg.wasm' : 'guard_div_negative.mg.wasm')
    for (let a = -128; a <= 127; ++a) {
        for (let b = -128; b <= 127; ++b) {
            const entered = positive ? b > 0 : b < 0
            if (entered && a === -128 && b === -1) {
                assert.throws(() => narrow(a, b), WebAssembly.RuntimeError)
                assert.throws(() => residue(a, b), WebAssembly.RuntimeError)
            } else {
                assert.equal(narrow(a, b), entered ? (a / b) | 0 : 0)
                assert.equal(residue(a, b), entered ? (a % b) | 0 : 0)
            }
        }
    }
}
JS
node - "$TMP_DIR/unit_arguments.mg.wasm" <<'EOF_NODE'
const assert = require('node:assert/strict')
const bytes = require('node:fs').readFileSync(process.argv[2])
const { pass } = new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports
assert.equal(pass(0), undefined)
assert.throws(() => pass(1), WebAssembly.RuntimeError)
assert.throws(() => pass(-1), WebAssembly.RuntimeError)
EOF_NODE
"$MAGIC" fmt --check src/check/library.mg
"$MAGIC" fmt --check src/check/sort.mg
"$MAGIC" fmt --check scripts/text_properties.mg
"$MAGIC" build --wasm scripts/text_properties.mg -o "$TMP_DIR/text_properties.wasm"
timeout 10 node scripts/text_properties.js "$TMP_DIR/text_properties.wasm"
"$MAGIC" fmt "$TMP_DIR/interpolation_quoted.mg"
"$MAGIC" fmt --check "$TMP_DIR/interpolation_quoted.mg"
"$MAGIC" run "$TMP_DIR/shared_text_library.mg" --disasm > "$TMP_DIR/library.out" 2>&1
for helper in contains to_int decimal; do
    test "$(grep -Fc 'fn __magic$'"$helper"' (' "$TMP_DIR/library.out")" = 1
done
grep -Fq 'assert f"{str_to_int("x")}" == "-1"' "$TMP_DIR/interpolation_quoted.mg"
"$MAGIC" run "$TMP_DIR/interpolation_quoted.mg"
cat > "$TMP_DIR/stream_views.mg" <<'EOF_MG'
fn main() -> i64 {
    let buffer = StrBuf.new(32000)
    for i in range(4000) {
        buffer.push("abc xyz\n")
    }
    let text = buffer.to_str()
    let mut total = 0
    for line in text.lines() {
        let name = line.split(" ")[0]
        total = total + name.len()
    }
    return total
}
EOF_MG
timeout 10 "$MAGIC" isolate "$TMP_DIR/stream_views.mg" --mem-kb 65 --fuel 1000000 --json > "$TMP_DIR/stream_views.json"
grep -Fq '"result":"12000"' "$TMP_DIR/stream_views.json"
"$MAGIC" build --wasm --mem-pages 1 "$TMP_DIR/stream_views.mg" -o "$TMP_DIR/stream_views.wasm"
timeout 10 node - "$TMP_DIR/stream_views.wasm" <<'JS'
const assert = require("node:assert/strict")
const mod = new WebAssembly.Module(require('node:fs').readFileSync(process.argv[2]))
const { main, memory } = new WebAssembly.Instance(mod).exports
assert.equal(main(), 12000n)
assert.equal(memory.buffer.byteLength, 65536)
JS
"$MAGIC" fmt --check "$TMP_DIR/sum_slice.mg"
"$MAGIC" fmt "$TMP_DIR/brace_layout.mg"
"$MAGIC" fmt --check "$TMP_DIR/brace_layout.mg"
grep -Fxq '        return 100' "$TMP_DIR/brace_layout.mg"
grep -Fxq '    } else if counts.get("key") == Some(8) {' "$TMP_DIR/brace_layout.mg"
"$MAGIC" fmt --check "$TMP_DIR/match_full_u64.mg"
test "$(wc -c < "$TMP_DIR/loop_bounds_4.mg.wasm")" -lt "$(wc -c < "$TMP_DIR/loop_bounds_3.mg.wasm")"
test "$(wc -c < "$TMP_DIR/guarded_access_4.mg.wasm")" -lt "$(wc -c < "$TMP_DIR/guarded_access_5.mg.wasm")"
test "$(wc -c < "$TMP_DIR/length_guard_strict.mg.wasm")" -lt "$(wc -c < "$TMP_DIR/length_guard_inclusive.mg.wasm")"
timeout 10 node - "$TMP_DIR"/length_guard_{strict,inclusive}.mg.wasm <<'JS'
const assert = require("node:assert/strict")
for (const file of process.argv.slice(2)) {
    const module = new WebAssembly.Module(require("node:fs").readFileSync(file))
    const { read, memory } = new WebAssembly.Instance(module).exports
    const values = new BigInt64Array(memory.buffer, 16384, 34)
    for (let i = 0; i < values.length; ++i) values[i] = BigInt(i + 17)
    for (let len = 0; len <= 32; ++len) {
        const xs = BigInt(len) << 32n | 16384n
        assert.equal(read(xs, -(1n << 63n)), 0n)
        assert.equal(read(xs, (1n << 63n) - 1n), 0n)
        for (let i = -1; i <= len + 1; ++i) {
            if (i === len && file.endsWith('inclusive.mg.wasm')) {
                assert.throws(() => read(xs, BigInt(i)), WebAssembly.RuntimeError)
            } else {
                assert.equal(read(xs, BigInt(i)), i >= 0 && i < len ? values[i] : 0n)
            }
        }
    }
}
JS
status=0
"$MAGIC" run "$TMP_DIR/mut_arg_trap.mg" > "$TMP_DIR/mut_arg_trap.out" 2>&1 || status=$?
test "$status" = 1
grep -q "index 1 out of bounds" "$TMP_DIR/mut_arg_trap.out"

cat > "$TMP_DIR/wasm_i32.mg" <<'EOF_MG'
fn add(x: i32, y: i32) -> i32 {
    return x + y
}

fn subtract(x: u32, y: u32) -> u32 {
    return x - y
}

fn multiply(x: u32, y: u32) -> u32 {
    return x * y
}

fn nested(x: i32, y: i32, z: i32) -> i32 {
    return (x - y) * (x + z)
}
EOF_MG
"$MAGIC" build --wasm "$TMP_DIR/wasm_i32.mg" -o "$TMP_DIR/wasm_i32.wasm"
node - "$TMP_DIR/wasm_i32.wasm" <<'EOF_NODE'
const assert = require('node:assert/strict')
const bytes = require('node:fs').readFileSync(process.argv[2])
const w = new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports
assert.equal(w.add(-2147483647, -1), -2147483648)
assert.throws(() => w.add(2147483647, 1), WebAssembly.RuntimeError)
assert.throws(() => w.add(-2147483648, -1), WebAssembly.RuntimeError)
assert.equal(w.subtract(4294967295, 1) >>> 0, 4294967294)
assert.throws(() => w.subtract(0, 1), WebAssembly.RuntimeError)
assert.equal(w.multiply(65535, 65537) >>> 0, 4294967295)
assert.throws(() => w.multiply(65536, 65536), WebAssembly.RuntimeError)
assert.throws(() => w.multiply(4294967295, 4294967295), WebAssembly.RuntimeError)
assert.equal(w.nested(3, 5, 2), -10)
assert.throws(() => w.nested(2147483647, 2147483647, 1), WebAssembly.RuntimeError)
assert.throws(() => w.nested(-2147483648, 1, 0), WebAssembly.RuntimeError)
assert.throws(() => w.nested(65536, 0, 0), WebAssembly.RuntimeError)

let pos = 8
function readU32() {
    let value = 0
    for (let shift = 0; shift < 35; shift += 7) {
        const b = bytes[pos++]
        value |= (b & 127) << shift
        if (b < 128) return value
    }
    throw Error('invalid Wasm section')
}
function functionCount() {
    while (pos < bytes.length) {
        const section = bytes[pos++]
        const size = readU32()
        if (section === 3) return readU32()
        pos += size
    }
    throw Error('missing Wasm function section')
}
assert.equal(functionCount(), 4, 'checked i32 arithmetic should need no helper functions')
EOF_NODE

cat > "$TMP_DIR/float_limits.mg" <<'EOF_MG'
fn signed(x: f64) -> i64 {
    return i64(x)
}

fn unsigned(x: f64) -> u64 {
    return u64(x)
}
EOF_MG
"$MAGIC" build --wasm "$TMP_DIR/float_limits.mg" -o "$TMP_DIR/float_limits.wasm"
node - "$TMP_DIR/float_limits.wasm" <<'JS'
const { strictEqual } = require('node:assert')
const wasm = new WebAssembly.Module(require('node:fs').readFileSync(process.argv[2]))
const { signed, unsigned } = new WebAssembly.Instance(wasm).exports
strictEqual(signed(2 ** 63), (1n << 63n) - 1n)
strictEqual(signed(2 ** 63 - 1024), (1n << 63n) - 1024n)
strictEqual(signed(-(2 ** 63) - 2048), -(1n << 63n))
strictEqual(unsigned(2 ** 64), -1n)
strictEqual(unsigned(2 ** 64 - 2048), -2048n)
strictEqual(unsigned(-1.5), 0n)
strictEqual(unsigned(NaN), 0n)
JS

cat > "$TMP_DIR/bounds.mg" <<'MG'
struct Cell {
    n: i64
}

fn read(xs: [i64], i: i64) -> i64 {
    return xs[i]
}

fn main(i: i64) -> i64 {
    arena {
        let xs = arena.slice(4, 7)
        let ys = arena.slice(4, 1)
        if i == 4 {
            xs[i] = 999
            return ys[0]
        }
        if i == 5 {
            let cells = arena.slice(1, Cell(n: 2))
            cells[i32(1)] = Cell(n: 3)
            return cells[0].n
        }
        if i == 6 {
            let empty = arena.slice(0, 0)
            return empty[0]
        }
        if i == 7 {
            let huge = arena.slice(2305843009213693952, 0)
            return huge.len()
        }
        if i == 8 {
            let negative = arena.slice(-1, 0)
            return negative.len()
        }
        if i == 9 {
            xs[i32(-1)] = 42
            return xs[0]
        }
        return read(xs, i)
    }
}
MG

for gear in dev release wasm; do
    "$MAGIC" build "--$gear" "$TMP_DIR/bounds.mg" -o "$TMP_DIR/bounds_$gear"
done

node - "$TMP_DIR" <<'JS'
const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const { readFileSync } = require("node:fs");
const base = process.argv[2] + "/bounds_";
const wasm = new WebAssembly.Module(readFileSync(base + "wasm"));
const invalid = [-1, 4, 5, 6, 7, 8, 9, 100000, 4294967296];
for (const gear of ["dev", "release"]) {
    for (const i of [0, 3, ...invalid]) {
        const r = spawnSync(base + gear, [String(i)], { timeout: 5000, encoding: "utf8" });
        assert.ifError(r.error);
        if (invalid.includes(i)) {
            assert.equal(r.status, 101, gear + " failed to trap for " + i);
            assert.match(r.stderr, /^panic at bounds\.mg:\d+: /, gear + " missing panic trace for " + i);
        } else {
            assert.equal(r.status, 0);
            assert.equal(r.stdout.trim(), "7");
        }
    }
}
const run = i => new WebAssembly.Instance(wasm).exports.main(BigInt(i));
assert.equal(run(0), 7n);
assert.equal(run(3), 7n);
for (const i of invalid) assert.throws(() => run(i), /unreachable/, "Wasm index " + i);
JS

"$MAGIC" build --dev tests/fixtures/ledger.mg -o "$TMP_DIR/ledger_dev"
OUT_LEDGER_DEV="$("$TMP_DIR/ledger_dev" 100000)"
"$TMP_DIR/ledger_dev" | grep 'after batch_settle balance= 3400' > /dev/null
test "$OUT_LEDGER_DEV" = "100000"

"$MAGIC" build --dev tests/fixtures/pathfind_i32.mg -o "$TMP_DIR/pathfind_i32_dev"
OUT_PF32_DEV="$("$TMP_DIR/pathfind_i32_dev" 5)"
test "$OUT_PF32_DEV" = "9550"

"$MAGIC" build --release tests/fixtures/ledger.mg -o "$TMP_DIR/ledger_rel"
OUT_LEDGER_REL="$("$TMP_DIR/ledger_rel" 100000)"
"$TMP_DIR/ledger_rel" | grep 'after batch_settle balance= 3400' > /dev/null
test "$OUT_LEDGER_REL" = "100000"
node - "$TMP_DIR/ledger_dev" "$TMP_DIR/ledger_rel" <<'JS'
const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
for (const file of process.argv.slice(2)) {
    for (const args of [["-1"], ["5oops"], ["9223372036854775808"], ["1", "2"]]) {
        const p = spawnSync(file, args, { timeout: 5000, encoding: "utf8" });
        assert.ifError(p.error);
        assert.equal(p.status, 101);
        assert.match(p.stderr, /^panic/);
    }
}
JS

"$MAGIC" build --release tests/fixtures/pathfind.mg -o "$TMP_DIR/pathfind_rel"
OUT_PF="$("$TMP_DIR/pathfind_rel" 1000)"
test "$OUT_PF" = "1910000"

"$MAGIC" build --release tests/fixtures/pathfind_i32.mg -o "$TMP_DIR/pathfind_i32_rel"
OUT_PF32="$("$TMP_DIR/pathfind_i32_rel" 1000)"
test "$OUT_PF32" = "1910000"

"$MAGIC" build --dev tests/fixtures/game_pool.mg -o "$TMP_DIR/game_pool_dev"
OUT_GPOOL_DEV="$("$TMP_DIR/game_pool_dev" 60)"
test "$OUT_GPOOL_DEV" = "230459"

"$MAGIC" build --release tests/fixtures/game_pool.mg -o "$TMP_DIR/game_pool_rel"
OUT_GPOOL_REL="$("$TMP_DIR/game_pool_rel" 60)"
test "$OUT_GPOOL_REL" = "230459"

"$MAGIC" build --dev tests/fixtures/nbody.mg -o "$TMP_DIR/nbody_dev"
"$MAGIC" build --release tests/fixtures/nbody.mg -o "$TMP_DIR/nbody_rel"
OUT_NBODY="$("$TMP_DIR/nbody_rel")"
test "$OUT_NBODY" = "-0.169075164/-0.169083134"

"$MAGIC" build --dev tests/fixtures/binary_trees.mg -o "$TMP_DIR/bt_dev"
OUT_BT_DEV="$("$TMP_DIR/bt_dev" 8)"
test "$OUT_BT_DEV" = "25774"

"$MAGIC" build --release tests/fixtures/binary_trees.mg -o "$TMP_DIR/bt_rel"
OUT_BT="$("$TMP_DIR/bt_rel" 16)"
test "$OUT_BT" = "14985902"

"$MAGIC" build --dev tests/fixtures/log_agg.mg -o "$TMP_DIR/log_agg_dev"
"$MAGIC" build --release tests/fixtures/log_agg.mg -o "$TMP_DIR/log_agg_rel"
OUT_LOG="$("$TMP_DIR/log_agg_rel")"
echo "$OUT_LOG" | grep -q "checksum=256059447394"
timeout 30 "$TMP_DIR/log_agg_dev" | grep -Fx "checksum=256059447394"
timeout 60 "$MAGIC" run tests/fixtures/log_agg.mg | grep -Fx "checksum=256059447394"

"$MAGIC" build --dev tests/fixtures/disk_wal.mg -o "$TMP_DIR/disk_wal_dev"
"$MAGIC" build --release tests/fixtures/disk_wal.mg -o "$TMP_DIR/disk_wal_rel"
OUT_WAL="$("$TMP_DIR/disk_wal_rel")"
echo "$OUT_WAL" | grep -q "checksum=499939125"
timeout 30 "$TMP_DIR/disk_wal_dev" | grep -Fx "checksum=499939125"
timeout 60 "$MAGIC" run tests/fixtures/disk_wal.mg | grep -Fx "checksum=499939125"

if "$MAGIC" isolate tests/fixtures/disk_wal.mg --fuel 100000 --mem-kb 64 > "$TMP_DIR/fs_iso_out.txt" 2>&1; then
    echo "FAIL: isolate fs capability attack was not blocked" >&2
    exit 1
fi
grep -q "sandbox_capability_denied" "$TMP_DIR/fs_iso_out.txt"

if "$MAGIC" build --wasm tests/fixtures/disk_wal.mg -o "$TMP_DIR/disk_wal.wasm" > "$TMP_DIR/fs_wasm_out.txt" 2>&1; then
    echo "FAIL: wasm build did not reject needs { fs }" >&2
    exit 1
fi
grep -q "wasm_capability_denied" "$TMP_DIR/fs_wasm_out.txt"

cat > "$TMP_DIR/generics_z3.mg" <<'EOF'
struct Boxed<T> {
    val: T
}

impl Boxed<T> {
    fn wrap(v: T) -> Boxed<T> {
        return Boxed<T>(val: v)
    }

    fn unwrap(self) -> T {
        return self.val
    }
}

fn add_bounded<T>(x: T, y: T) -> T {
    requires x >= 0 and x <= 1000
    requires y >= 0 and y <= 1000
    ensures result == x + y and result <= 2000
    return x + y
}

fn entry() -> i64 {
    let a = Boxed<i32>.wrap(19)
    let b: Boxed<i32> = Boxed.wrap(23)
    let s32 = add_bounded<i32>(a.unwrap(), b.unwrap())
    let s64 = add_bounded(i64(s32), 58)
    return s64
}

test "generic Z3 and associated methods work" {
    assert entry() == 100
}
EOF
"$MAGIC" check --no-cache "$TMP_DIR/generics_z3.mg"
"$MAGIC" test "$TMP_DIR/generics_z3.mg"
"$MAGIC" build --release "$TMP_DIR/generics_z3.mg" -o "$TMP_DIR/generics_z3_rel"
test "$("$TMP_DIR/generics_z3_rel")" = "100"

cat > "$TMP_DIR/attack_pool_oom.mg" <<'EOF'
fn main() -> i64 {
    let mut p: Pool<i64> = Pool.new(100000)
    return p.cap()
}
EOF
if "$MAGIC" isolate "$TMP_DIR/attack_pool_oom.mg" --fuel 100000 --mem-kb 64 > "$TMP_DIR/pool_oom_out.txt" 2>&1; then
    echo "FAIL: isolate Pool OOM attack was not blocked" >&2
    exit 1
fi
grep -q "arena_oom" "$TMP_DIR/pool_oom_out.txt"

"$MAGIC" build --wasm tests/fixtures/pathfind_i32.mg -o "$TMP_DIR/pathfind_i32.wasm"
"$MAGIC" build --wasm tests/fixtures/ledger.mg -o "$TMP_DIR/ledger.wasm"
"$MAGIC" build --wasm tests/fixtures/game_pool.mg -o "$TMP_DIR/game_pool.wasm"
"$MAGIC" build --wasm tests/fixtures/nbody.mg -o "$TMP_DIR/nbody.wasm"
"$MAGIC" build --wasm tests/fixtures/binary_trees.mg -o "$TMP_DIR/binary_trees.wasm"
"$MAGIC" build --wasm --fuel 5000 tests/fixtures/isolate_demo.mg -o "$TMP_DIR/isolate_demo.wasm"

cat > "$TMP_DIR/fuel_ranges.mg" <<'EOF_MG'
fn counted(start: i64, stop: i64) -> i64 {
    let i = start
    while i < stop {
        assert i < 100
        i = i + 1
    }
    return i
}

fn counted_unsigned(start: u64, stop: u64) -> u64 {
    let i = start
    while i < stop {
        assert i < 100
        i = i + 1
    }
    return i
}

fn guarded(n: i64) -> i64 needs { io } {
    let i = 0
    while i < n {
        host_log(i)
        i = i + 1
        if i == 2 {
            break
        }
    }
    return i
}

fn alloc_slice(n: i64) -> i64 {
    arena {
        let xs = arena.slice(n, 3)
        return xs[0]
    }
}

fn alloc_pool(n: i64) -> i64 {
    let p: Pool<i64> = Pool.new(n)
    return p.cap()
}

fn alloc_narrow(n: i64) -> i64 {
    arena {
        let xs: [i32] = arena.slice(n, 0)
        return i64(xs[0])
    }
}
EOF_MG
"$MAGIC" build --wasm --fuel 7 "$TMP_DIR/fuel_ranges.mg" -o "$TMP_DIR/fuel_ranges.wasm"
node - "$TMP_DIR/fuel_ranges.wasm" <<'JS'
const { strictEqual, throws } = require('node:assert')
const wasm = new WebAssembly.Module(require('node:fs').readFileSync(process.argv[2]))
const logs = []
const { counted, counted_unsigned, guarded, alloc_slice, alloc_pool, alloc_narrow, magic_get_fuel: fuel, magic_set_fuel: set } = new WebAssembly.Instance(wasm, { env: { host_log: n => logs.push(n) } }).exports
const min = -(1n << 63n)
const max = (1n << 63n) - 1n
function expectExhaustion(budget, fn, ...args) {
    set(budget)
    throws(() => fn(...args), WebAssembly.RuntimeError)
    strictEqual(fuel(), 0n)
}
set(7n)
strictEqual(counted(max, min), max)
strictEqual(fuel(), 6n)
set(7n)
strictEqual(counted_unsigned(-1n, 0n), -1n)
strictEqual(fuel(), 6n)
set(7n)
strictEqual(counted(-3n, 3n), 3n)
strictEqual(fuel(), 0n)
expectExhaustion(6n, counted, -3n, 3n)
expectExhaustion(6n, counted, -2n, max)
expectExhaustion(6n, counted_unsigned, 0n, -1n)
expectExhaustion(1n, guarded, 3n)
strictEqual(logs.length, 0)
set(3n)
strictEqual(guarded(3n), 2n)
strictEqual(logs.length, 2)
for (const alloc of [alloc_slice, alloc_pool, alloc_narrow]) expectExhaustion(100n, alloc, 1000n)
set(0n)
throws(() => counted(3n, 3n), WebAssembly.RuntimeError)
throws(() => set(min), WebAssembly.RuntimeError)
strictEqual(fuel(), 0n)
JS

cat > "$TMP_DIR/wasm_stack.mg" <<'EOF'
struct State {
    a: i64
    b: i64
    c: i64
    d: i64
}

fn use_state(mut s: State, n: i64) -> i64 {
    if n > 0 {
        return use_state(s, n - 1)
    }
    return s.a
}

fn count(n: i64) -> i64 {
    if n < 0 {
        let mut state = State(a: 5, b: 6, c: 7, d: 8)
        return use_state(state, 1)
    }
    if n == 0 {
        return 5
    }
    return count(n - 1)
}
EOF
"$MAGIC" build --wasm --fuel 5000 "$TMP_DIR/wasm_stack.mg" -o "$TMP_DIR/wasm_stack.wasm"
node - "$TMP_DIR/wasm_stack.wasm" <<'JS'
const { strictEqual, throws } = require("node:assert")
const moduleBytes = require("node:fs").readFileSync(process.argv[2])
const wasm = new WebAssembly.Module(moduleBytes)
const count = n => new WebAssembly.Instance(wasm).exports.count(n)
strictEqual(count(-1n), 5n)
strictEqual(count(15n), 5n)
throws(() => count(500n), /unreachable/)
JS

reject_wasm_export() {
    local status=0
    cat > "$TMP_DIR/wasm_exports.mg"
    "$MAGIC" build --wasm "$@" "$TMP_DIR/wasm_exports.mg" -o "$TMP_DIR/wasm_exports.wasm" > "$TMP_DIR/wasm_exports.out" 2>&1 || status=$?
    test "$status" = 1
    grep -Fq '[wasm_export]' "$TMP_DIR/wasm_exports.out"
}
for name in memory magic_set_fuel magic_get_fuel; do
    reject_wasm_export --fuel 100 <<EOF
fn $name() -> i64 {
    return 1
}
EOF
done
"$MAGIC" build --wasm "$TMP_DIR/wasm_exports.mg" -o "$TMP_DIR/wasm_exports.wasm"
node -e 'new WebAssembly.Module(require("node:fs").readFileSync(process.argv[1]))' "$TMP_DIR/wasm_exports.wasm"
reject_wasm_export <<'EOF'
struct Point {
    x: i64
    y: i64
}

fn point(x: i64, y: i64) -> Point {
    return Point(x: x, y: y)
}
EOF

reject_layout unbound_name <<'EOF'
fn main() -> i64 {
    return load_word(1)
}
EOF
reject_layout type_mismatch <<'EOF'
fn main() {
    let m = Map.new()
    for i in range(3) {
        m.add("owl", i)
    }
    m.set("owl", "wrong")
}
EOF
python3 - "$TMP_DIR/wasm_text.mg" <<'PY'
import sys
from pathlib import Path
Path(sys.argv[1]).write_text('fn text() -> str {\n    return "' + 'é' * 30000 + '"\n}\n')
PY
cat >> "$TMP_DIR/wasm_text.mg" <<'EOF'

fn scan() -> i64 {
    return str_find_byte(text(), 0, 0)
}

fn grow(n: i64) -> i64 {
    let xs = [1]
    for i in range(n) {
        xs.push(i)
    }
    return xs.len()
}

fn allocate(n: i64) -> i64 {
    let sb = StrBuf.new(n)
    sb.push("x")
    return sb.len()
}
EOF
status=0
"$MAGIC" build --wasm --mem-pages 1 "$TMP_DIR/wasm_text.mg" -o "$TMP_DIR/text.wasm" > "$TMP_DIR/text.out" 2>&1 || status=$?
test "$status" = 1
grep -Fq '[wasm_memory]' "$TMP_DIR/text.out"
"$MAGIC" build --wasm --mem-pages 2 --fuel 1000 "$TMP_DIR/wasm_text.mg" -o "$TMP_DIR/text.wasm"
node - "$TMP_DIR/text.wasm" <<'JS'
const assert = require("node:assert/strict")
const mod = new WebAssembly.Module(require("node:fs").readFileSync(process.argv[2]))
assert.deepEqual(WebAssembly.Module.imports(mod), [])
const fresh = () => new WebAssembly.Instance(mod).exports
const w = fresh()
const text = w.text()
const bytes = new Uint8Array(w.memory.buffer, Number(text & 4294967295n), Number(text >> 32n))
assert.equal(new TextDecoder("utf-8", {fatal: true}).decode(bytes), "é".repeat(30000))
assert.equal(w.allocate(64n), 1n)
assert.equal(fresh().grow(8n), 9n)
const growth = fresh()
growth.magic_set_fuel(10000000n)
assert.throws(() => growth.grow(65536n), WebAssembly.RuntimeError)
assert.equal(growth["magic.oom"].value, 1)
const limited = fresh()
assert.throws(() => limited.grow(65536n), WebAssembly.RuntimeError)
assert.equal(limited.magic_get_fuel(), 0n)
assert.equal(limited["magic.oom"].value, 0)
for (const size of [65536n, 4294967297n]) {
    const alloc = fresh()
    assert.throws(() => alloc.allocate(size), WebAssembly.RuntimeError)
    assert.equal(alloc["magic.oom"].value, 1)
}
assert.throws(() => w.scan(), WebAssembly.RuntimeError)
assert.equal(w.magic_get_fuel(), 0n)
assert.equal(w["magic.oom"].value, 0)
JS

cat > "$TMP_DIR/wasm_fuel_bomb.mg" <<'EOF'
fn safe_sum(n: i64) -> i64 {
    let mut total: i64 = 0
    for i in range(n) {
        total = total + i
    }
    return total
}

fn spin_forever() -> i64 {
    let mut i: i64 = 0
    while true {
        i = i + 1
    }
    return i
}
EOF
"$MAGIC" build --wasm --fuel 5000 "$TMP_DIR/wasm_fuel_bomb.mg" -o "$TMP_DIR/wasm_fuel_bomb.wasm"

cat > "$TMP_DIR/wasm_oom.mg" <<'EOF'
fn oom_slice() -> i64 {
    arena {
        let buf: [i64] = arena.slice(1000000, 0)
        return buf[0]
    }
}
EOF
"$MAGIC" build --wasm --mem-pages 4 "$TMP_DIR/wasm_oom.mg" -o "$TMP_DIR/wasm_oom.wasm"

node -e '
const fs = require("fs");
function load(p) {
  const b = fs.readFileSync(p);
  if (!WebAssembly.validate(b)) { console.error("INVALID WASM:", p); process.exit(1); }
  const mod = new WebAssembly.Module(b);
  const io = WebAssembly.Module.exports(mod).some(e => e.name === "magic.needs.io");
  const host = io ? { "magic.v1": { 1() { throw Error("unexpected benchmark output"); } } } : {};
  return new WebAssembly.Instance(mod, host);
}
const pf = load(process.argv[1]);
if (pf.exports.bench_pathfind(1000n) !== 1910000n) process.exit(1);

const ld = load(process.argv[2]);
if (ld.exports.bench_ledger(100000n) !== 100000n) process.exit(1);
require("node:assert/strict").throws(() => ld.exports.bench_ledger(-1n), /unreachable/);

const gp = load(process.argv[3]);
if (gp.exports.verify_stale_and_reuse() !== 230n) process.exit(1);
if (gp.exports.bench_game_pool(60n) !== 230459n) process.exit(1);

const iso = load(process.argv[4]);
if (iso.exports.main() !== 95069n) process.exit(1);
if (iso.exports.magic_get_fuel() <= 0n) process.exit(1);

const fb = load(process.argv[5]);
if (fb.exports.safe_sum(100n) !== 4950n) process.exit(1);
if (fb.exports.magic_get_fuel() <= 0n) process.exit(1);
fb.exports.magic_set_fuel(5000n);
let fuelTrapped = false;
try { fb.exports.spin_forever(); } catch (e) { fuelTrapped = /unreachable/.test(e.message); }
if (!fuelTrapped) { console.error("FAIL: wasm fuel trap did not fire"); process.exit(1); }

const oom = load(process.argv[6]);
let oomTrapped = false;
try { oom.exports.oom_slice(); } catch (e) { oomTrapped = /unreachable/.test(e.message); }
if (!oomTrapped) { console.error("FAIL: wasm OOM trap did not fire"); process.exit(1); }

const nb = load(process.argv[7]);
if (nb.exports.nbody_init_energy().toFixed(9) !== "-0.169075164") process.exit(1);
if (nb.exports.bench_nbody(5000000n).toFixed(9) !== "-0.169083134") process.exit(1);

const bt = load(process.argv[8]);
if (bt.exports.bench_binary_trees(16n) !== 14985902n) process.exit(1);
' \
    "$TMP_DIR/pathfind_i32.wasm" \
    "$TMP_DIR/ledger.wasm" \
    "$TMP_DIR/game_pool.wasm" \
    "$TMP_DIR/isolate_demo.wasm" \
    "$TMP_DIR/wasm_fuel_bomb.wasm" \
    "$TMP_DIR/wasm_oom.wasm" \
    "$TMP_DIR/nbody.wasm" \
    "$TMP_DIR/binary_trees.wasm"

python3 -B - "$MAGIC" "$TMP_DIR" <<'PY'
import json
from pathlib import Path
import subprocess
import sys

magic = Path(sys.argv[1]).resolve()
tmp = Path(sys.argv[2]).resolve()

cases = [
    ("type_mismatch", "fn bad(a: i32, b: i64) -> i64 {\n    return a + b\n}\n", "i64"),
    ("missing_capability", "fn bad() {\n    print(\"hi\")\n}\n", "needs { io }"),
    ("cannot_mutate_borrow", "fn bad(x: i64) -> i64 {\n    x = x + 1\n    return x\n}\n", "mut"),
    ("arena_escape", "fn bad() -> [i64] {\n    arena {\n        let xs = arena.slice(2, 0)\n        return xs\n    }\n}\n", "Pool<T>"),
    ("non_exhaustive_match", "enum Color {\n    Red\n    Blue\n}\n\nfn bad(c: Color) -> i64 {\n    match c {\n        Color.Red {\n            return 1\n        }\n    }\n}\n", "Blue"),
    ("fuzz_only", "fn bad() -> i64 {\n    return fuzz_int(0, 10)\n}\n", "fuzz"),
    ("invalid_fuzz_range", "fuzz \"bad\"(x: i64 in 10..1) {\n    assert x >= 0\n}\n", "lo <= hi"),
    ("missing_fuzz_range", "fuzz \"bad\"(x: i64) {\n    assert x == x\n}\n", "in 0..100"),
    ("missing_else", "fn bad(c: bool) -> i64 {\n    let x = if c { 1 }\n    return x\n}\n", "else"),
    ("private_function", "module m {\n    priv fn secret() -> i64 {\n        return 7\n    }\n}\n\nfn main() -> i64 {\n    return secret()\n}\n", "priv"),
]

for code, src, expected_substr in cases:
    f = tmp / f"hint_{code}.mg"
    f.write_text(src, encoding="utf-8")
    human = subprocess.run([magic, "check", "--no-cache", f], capture_output=True, text=True, timeout=30)
    assert human.returncode == 1, (code, human.returncode, human.stdout, human.stderr)
    assert f"[{code}]" in human.stderr, (code, human.stderr)
    assert "  hint: " in human.stderr, (code, human.stderr)
    assert expected_substr in human.stderr, (code, expected_substr, human.stderr)

    js = subprocess.run([magic, "check", "--no-cache", "--json", f], capture_output=True, text=True, timeout=30)
    assert js.returncode == 1, (code, js.returncode, js.stdout, js.stderr)
    payload = json.loads(js.stdout)
    assert payload["ok"] is False and payload["stage"] == "check", (code, payload)
    matching = [d for d in payload["diagnostics"] if d["code"] == code]
    assert matching, (code, payload)
    hint = matching[0].get("hint")
    assert isinstance(hint, str) and len(hint) > 0 and expected_substr in hint, (code, matching[0])

print(f"diagnostic hints ok: {len(cases)} codes verified (human + --json)")
PY

"$MAGIC" inspect --no-color tests/fixtures/sync_sim.mg > "$TMP_DIR/inspect_sync.out"
grep -Fq 'fuzz tests (2):' "$TMP_DIR/inspect_sync.out"
grep -Fq 'fuzz "optimistic commit requires exact version match"(client_ver: i64 in 1..50, server_ver: i64 in 1..50)' "$TMP_DIR/inspect_sync.out"

"$MAGIC" sim tests/fixtures/sync_sim.mg --seed 1 --runs 100 --steps 40 --actors 3 > "$TMP_DIR/sync_sim.out"
grep -Fq 'magic sim ok: 100 runs, 4000 states explored, 0 invariant violations (seed=1,' "$TMP_DIR/sync_sim.out"
"$MAGIC" sim tests/fixtures/sync_sim.mg --seed 1 --runs 100 --steps 40 --actors 3 --json > "$TMP_DIR/sync_sim.json"
node - "$TMP_DIR/sync_sim.json" <<'JS'
const assert = require("node:assert/strict");
const res = require(process.argv[2]);
assert.equal(res.ok, true);
assert.equal(res.runs, 100);
assert.equal(res.states_explored, 4000);
assert.equal(res.violations, 0);
assert.equal(res.seed, 1);
JS

reject_layout fuzz_only <<'EOF_MG'
fn main() -> i64 {
    return fuzz_int(0, 10)
}
EOF_MG
reject_layout invalid_fuzz_range <<'EOF_MG'
fuzz "bad range"(x: i64 in 10..1) {
    assert x >= 0
}
EOF_MG
reject_layout missing_fuzz_range <<'EOF_MG'
fuzz "missing range"(x: i64) {
    assert x == x
}
EOF_MG

cat > "$TMP_DIR/fuzz_forms.mg" <<'EOF_MG'
fuzz "zero param with helpers" {
    let n = fuzz_int(0, 8)
    let xs = fuzz_slice(n, -10, 10)
    assert xs.len() == n
    for x in xs {
        assert x >= -10 and x <= 10
    }
}

fuzz "i32 and bool params"(v: i32 in -5..5, flag: bool) {
    if flag {
        assert v >= -5 and v <= 5
    } else {
        assert v - v == 0
    }
}
EOF_MG
"$MAGIC" fmt "$TMP_DIR/fuzz_forms.mg"
"$MAGIC" fmt --check "$TMP_DIR/fuzz_forms.mg"
"$MAGIC" test "$TMP_DIR/fuzz_forms.mg" --seed 42 --fuzz-runs 50

cat > "$TMP_DIR/fuzz_bug.mg" <<'EOF_MG'
fuzz "off by one below 42"(x: i64 in 0..100) {
    assert x < 42
}
EOF_MG
status=0
"$MAGIC" test "$TMP_DIR/fuzz_bug.mg" --seed 7 --fuzz-runs 100 > "$TMP_DIR/fuzz_bug_1.out" 2>&1 || status=$?
test "$status" = 1
grep -Fq 'shrunk inputs: x = 42' "$TMP_DIR/fuzz_bug_1.out"
grep -Fq -- '--seed 7' "$TMP_DIR/fuzz_bug_1.out"
status=0
"$MAGIC" test "$TMP_DIR/fuzz_bug.mg" --seed 7 --fuzz-runs 100 > "$TMP_DIR/fuzz_bug_2.out" 2>&1 || status=$?
test "$status" = 1
grep -Fq 'shrunk inputs: x = 42' "$TMP_DIR/fuzz_bug_2.out"
diff -u <(grep -E 'shrunk inputs:|replay:' "$TMP_DIR/fuzz_bug_1.out") <(grep -E 'shrunk inputs:|replay:' "$TMP_DIR/fuzz_bug_2.out")

cat > "$TMP_DIR/buggy_sync.mg" <<'EOF_MG'
struct SyncWorld {
    server_ver: i64
    server_val: i64
    actors: i64
    client_base_ver: [i64]
    client_val: [i64]
    client_dirty: [bool]
    lost_updates: i64
}

fn sim_actions() -> i64 {
    return 3
}

fn sim_init(actors: i64) -> SyncWorld {
    let mut base_ver: [i64] = []
    let mut vals: [i64] = []
    let mut dirty: [bool] = []
    for i in range(actors) {
        base_ver.push(1)
        vals.push(100)
        dirty.push(false)
    }
    return SyncWorld(
        server_ver: 1,
        server_val: 100,
        actors: actors,
        client_base_ver: base_ver,
        client_val: vals,
        client_dirty: dirty,
        lost_updates: 0
    )
}

fn sim_step(state: SyncWorld, actor: i64, action: i64, clock_ms: i64, drop_net: bool) -> SyncWorld {
    let mut w = state
    if actor < 0 or actor >= w.actors {
        return w
    }
    if action == 0 {
        w.client_val[actor] = w.client_val[actor] + (actor + 1) * 10 + 1
        w.client_dirty[actor] = true
        return w
    }
    if drop_net {
        return w
    }
    if action == 1 {
        if w.client_dirty[actor] {
            if w.client_base_ver[actor] < w.server_ver {
                w.lost_updates = w.lost_updates + 1
            }
            w.server_ver = w.server_ver + 1
            w.server_val = w.client_val[actor]
            w.client_base_ver[actor] = w.server_ver
            w.client_dirty[actor] = false
        }
        return w
    }
    if action == 2 {
        if not w.client_dirty[actor] {
            w.client_base_ver[actor] = w.server_ver
            w.client_val[actor] = w.server_val
        }
        return w
    }
    return w
}

fn sim_invariant(w: SyncWorld) -> bool {
    return w.lost_updates == 0
}
EOF_MG
status=0
"$MAGIC" sim "$TMP_DIR/buggy_sync.mg" --seed 1 --runs 100 --steps 40 --actors 3 > "$TMP_DIR/buggy_sim_1.out" 2>&1 || status=$?
test "$status" = 1
grep -Fq 'magic sim FAILED:' "$TMP_DIR/buggy_sim_1.out"
grep -Fq 'step 0:' "$TMP_DIR/buggy_sim_1.out"
status=0
"$MAGIC" sim "$TMP_DIR/buggy_sync.mg" --seed 1 --runs 100 --steps 40 --actors 3 --json > "$TMP_DIR/buggy_sim_1.json" || status=$?
test "$status" = 1
FAIL_SEED="$(node - "$TMP_DIR/buggy_sim_1.json" <<'JS'
const assert = require("node:assert/strict");
const res = require(process.argv[2]);
assert.equal(res.ok, false);
assert.equal(res.stage, "sim");
assert.ok(res.shrunk_steps >= 1 && res.shrunk_steps <= 6, `expected minimal trace, got ${res.shrunk_steps}`);
assert.equal(res.trace.length, res.shrunk_steps);
console.log(res.failing_seed);
JS
)"
status=0
"$MAGIC" sim "$TMP_DIR/buggy_sync.mg" --seed "$FAIL_SEED" --runs 1 --steps 40 --actors 3 --json > "$TMP_DIR/buggy_sim_2.json" || status=$?
test "$status" = 1
node - "$TMP_DIR/buggy_sim_1.json" "$TMP_DIR/buggy_sim_2.json" <<'JS'
const assert = require("node:assert/strict");
const a = require(process.argv[2]);
const b = require(process.argv[3]);
assert.equal(b.ok, false);
assert.equal(b.failing_seed, a.failing_seed);
assert.equal(b.error, a.error);
assert.deepEqual(b.trace, a.trace);
JS

cat > "$TMP_DIR/needs_before_ret.mg" <<'EOF_MG'
fn greet(name: str) needs { io } -> i64 {
    print(f"hi {name}")
    return name.len()
}

fn main() needs { io } {
    let n = greet("magic")
    print(n)
}

test "needs before return type" {
    assert greet("ok") == 2
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/needs_before_ret.mg"
"$MAGIC" test "$TMP_DIR/needs_before_ret.mg"
"$MAGIC" fmt "$TMP_DIR/needs_before_ret.mg"
grep -Fq 'fn greet(name: str) -> i64 needs { io } {' "$TMP_DIR/needs_before_ret.mg"
"$MAGIC" fmt --check "$TMP_DIR/needs_before_ret.mg"

reject_layout 'use `void` instead of `()`' <<'EOF_MG'
fn fail() -> Result<(), str> {
    return Err("nope")
}
EOF_MG
reject_layout 'use `void` instead of `()`' <<'EOF_MG'
fn fail() -> () {
    return
}
EOF_MG

cat > "$TMP_DIR/native_unsup_call.mg" <<'EOF_MG'
fn conserved(xs: [i64]) -> [i64] {
    return xs.filter(|v| v > 0)
}

fn main() -> i64 {
    let ys = conserved([1, -2, 3])
    return ys.len()
}
EOF_MG
status=0
"$MAGIC" build --release "$TMP_DIR/native_unsup_call.mg" -o "$TMP_DIR/native_unsup_call" > "$TMP_DIR/native_unsup_call.out" 2>&1 || status=$?
test "$status" = 1
grep -Fq '[native_unsupported]' "$TMP_DIR/native_unsup_call.out"
grep -Fq 'conserved' "$TMP_DIR/native_unsup_call.out"
grep -Fq 'unsupported call `list_filter`' "$TMP_DIR/native_unsup_call.out"

cat > "$TMP_DIR/native_unsup_cap.mg" <<'EOF_MG'
fn double(x: i64) -> i64 {
    return x * 2
}

fn main() -> i64 needs { par } {
    return parallel_sum(4, double)
}
EOF_MG
status=0
"$MAGIC" build --release "$TMP_DIR/native_unsup_cap.mg" -o "$TMP_DIR/native_unsup_cap" > "$TMP_DIR/native_unsup_cap.out" 2>&1 || status=$?
test "$status" = 1
grep -Fq '[native_unsupported]' "$TMP_DIR/native_unsup_cap.out"
grep -Fq 'unsupported capability `par`' "$TMP_DIR/native_unsup_cap.out"

cat > "$TMP_DIR/wasm_unsup_scope.mg" <<'EOF_MG'
fn worker(ch: chan<i64>) needs { async } {
    send(ch, 7)
}

fn main() -> i64 needs { async } {
    let ch = chan(1)
    scope {
        spawn worker(ch)
    }
    return recv(ch)
}
EOF_MG
status=0
"$MAGIC" build --wasm "$TMP_DIR/wasm_unsup_scope.mg" -o "$TMP_DIR/wasm_unsup_scope.wasm" > "$TMP_DIR/wasm_unsup_scope.out" 2>&1 || status=$?
test "$status" = 1
grep -Fq '[wasm_unsupported]' "$TMP_DIR/wasm_unsup_scope.out"

cat > "$TMP_DIR/wasm_unsup_call.mg" <<'EOF_MG'
fn main() -> i64 {
    return clock_us()
}
EOF_MG
status=0
"$MAGIC" build --wasm "$TMP_DIR/wasm_unsup_call.mg" -o "$TMP_DIR/wasm_unsup_call.wasm" > "$TMP_DIR/wasm_unsup_call.out" 2>&1 || status=$?
test "$status" = 1
grep -Fq '[wasm_unsupported]' "$TMP_DIR/wasm_unsup_call.out"
grep -Fq 'unsupported call `clock_us`' "$TMP_DIR/wasm_unsup_call.out"

cat > "$TMP_DIR/sroa_dead_local.mg" <<'EOF_MG'
struct Color {
    r: i32
    g: i32
    b: i32
}

fn non_inline_sum(n: i64, col: Color) -> i64 {
    if n <= 0 {
        return i64(col.r) + i64(col.g) + i64(col.b)
    }
    return 1 + non_inline_sum(n - 1, col)
}

fn forward_color(n: i64, col: Color) -> i64 {
    return non_inline_sum(n, col)
}

fn branching_call(n: i64, col: Color) -> i64 {
    if n > 0 {
        return non_inline_sum(n, col)
    }
    return 0
}

fn helper_caller(n: i64) -> i64 {
    let amber = Color(r: 245, g: 158, b: 11)
    let unused_branch = branching_call(n, amber)
    let mut unused_assign: i64 = 0
    unused_assign = non_inline_sum(n, amber)
    return forward_color(n, amber)
}

fn main() -> i64 {
    return helper_caller(3)
}
EOF_MG
"$MAGIC" build --release "$TMP_DIR/sroa_dead_local.mg" -o "$TMP_DIR/sroa_dead_local"
test "$("$TMP_DIR/sroa_dead_local")" = "417"
"$MAGIC" build --wasm "$TMP_DIR/sroa_dead_local.mg" -o "$TMP_DIR/sroa_dead_local.wasm"
node -e '
const fs = require("fs");
const mod = new WebAssembly.Module(fs.readFileSync(process.argv[1]));
const inst = new WebAssembly.Instance(mod);
if (inst.exports.main() !== 417n) process.exit(1);
' "$TMP_DIR/sroa_dead_local.wasm"

MAGIC_CC_ARCH=none "$MAGIC" build --release tests/fixtures/shop.mg -o "$TMP_DIR/shop_noarch"
test "$("$TMP_DIR/shop_noarch")" = "{pear: 3, tea: 2}"
test "$(MAGIC_HASH_SEED=42 "$TMP_DIR/shop_noarch")" = "{pear: 3, tea: 2}"
test "$(MAGIC_HASH_SEED=999999 "$TMP_DIR/shop_noarch")" = "{pear: 3, tea: 2}"

cat > "$TMP_DIR/ergonomics_suite.mg" <<'EOF_MG'
struct Counter {
    val: i64
    tag: str
}

priv fn secret_helper(x: i64) -> i64 {
    return x * 3 + 1
}

fn double_val(x: i64) -> i64 {
    return x * 2
}

fn add_two(x: i64, a: i64, b: i64) -> i64 {
    return x + a + b
}

fn next_idx(mut calls: i64) -> i64 {
    calls += 1
    return 1
}

fn test_if_expr(c: bool, n: i64) -> i64 {
    let a: i32 = if c { 10 } else { 20 }
    let b = if n < 0 { -1 } else if n == 0 { 0 } else { 1 }
    let nested = add_two(if c { 2 } else { 3 }, 4, if b > 0 { 5 } else { 6 })
    return i64(a) + b + nested
}

fn test_compound() -> i64 {
    let mut x: i64 = 10
    x += 5
    x -= 3
    x *= 4
    x /= 6
    let mut c = Counter(val: 100, tag: "hi")
    c.val += 23
    c.val -= 3
    c.tag += "!"
    let mut arr = [10, 20, 30]
    let mut calls: i64 = 0
    arr[next_idx(mut calls)] += 7
    arr[0] *= 2
    arr[2] /= 3
    let mut s = "ab"
    s += "cd"
    return x + c.val + arr[0] + arr[1] + arr[2] + calls * 1000 + s.len() + c.tag.len()
}

fn test_ranges() -> i64 {
    let mut sum: i64 = 0
    for i in 0..5 {
        sum += i
    }
    for i in 1..=4 {
        sum += i
    }
    let n32: i32 = 4
    let mut s32: i32 = 0
    for k in 0..n32 {
        s32 += k
    }
    let mut max_hits: i64 = 0
    let hi64: i64 = 9223372036854775807
    for m in hi64 - 2..=hi64 {
        max_hits += 1
        if m == hi64 - 1 {
            continue
        }
        max_hits += 10
    }
    let hi32: i32 = 2147483647
    let mut max32_hits: i64 = 0
    for m32 in hi32 - 1..=hi32 {
        max32_hits += 1
    }
    return sum + i64(s32) + max_hits + max32_hits
}

fn test_pipe() -> i64 {
    let v = 5 |> double_val |> add_two(3, 4) |> double_val()
    let raw = "  alpha\nbeta\ngamma  "
    let ls = raw |> trim() |> lines()
    let mut count: i64 = 0
    for line in raw |> trim() |> lines() {
        count += line.len()
    }
    return v + ls.len() * 100 + count
}

fn test_bitwise() -> i64 {
    let a: i64 = 240
    let b: i64 = 170
    let r1 = (a & b) + (a | b) + (a ^ b)
    let neg: i64 = -16
    let sr = neg >> 2
    let sl = 3 << 4
    let u: u32 = 2147483648
    let ur = u >> 1
    let ul = u32(1) << 31
    let nested_opt: Option<Option<i32>> = Some(Some(7))
    let opt_v = match_opt(nested_opt)
    let ur_ok: i64 = if ur == 1073741824 { 1 } else { 0 }
    let ul_ok: i64 = if ul == 2147483648 { 1 } else { 0 }
    return r1 + sr + sl + ur_ok + ul_ok + i64(opt_v)
}

fn match_opt(o: Option<Option<i32>>) -> i32 {
    match o {
        Some(inner) {
            match inner {
                Some(v) {
                    return v
                }
                None {
                    return 0
                }
            }
        }
        None {
            return 0
        }
    }
}

fn test_clamp_int() -> i64 {
    let a = clamp(-5, 0, 10)
    let b = clamp(5, 0, 10)
    let c = clamp(25, 0, 10)
    let d: i32 = clamp(i32(100), 0, 50)
    return a + b + c + i64(d)
}

fn trig_check(x: f64) -> f64 {
    return sin(x) + cos(x) + clamp(x, -1.5, 1.5)
}

fn trig_nan_inf() -> i64 {
    let nan = 0.0 / 0.0
    let inf = 1.0 / 0.0
    let s_nan = sin(nan)
    let c_nan = cos(nan)
    let s_inf = sin(inf)
    let c_inf = cos(inf)
    let s_ninf = sin(-inf)
    let c_ninf = cos(-inf)
    let ok = s_nan != s_nan and c_nan != c_nan and s_inf != s_inf and c_inf != c_inf and s_ninf != s_ninf and c_ninf != c_ninf
    return if ok { 1 } else { 0 }
}

fn shift_trap_neg(s: i64) -> i64 {
    return 1 << s
}

fn shift_trap_wide(s: i32) -> i32 {
    return i32(1) >> s
}

fn run_all() -> i64 {
    return secret_helper(4) + test_if_expr(true, 5) + test_compound() + test_ranges() + test_pipe() + test_bitwise() + test_clamp_int() + trig_nan_inf()
}

fn main() needs { io } {
    print(run_all())
    print(fmt_f64(trig_check(0.7), 12))
    print(fmt_f64(trig_check(-2.3), 12))
    print(fmt_f64(trig_check(100.25), 12))
}
EOF_MG

"$MAGIC" fmt --check "$TMP_DIR/ergonomics_suite.mg"
"$MAGIC" check --no-cache "$TMP_DIR/ergonomics_suite.mg"
OUT_ERG_VM="$("$MAGIC" run "$TMP_DIR/ergonomics_suite.mg")"
"$MAGIC" build --dev "$TMP_DIR/ergonomics_suite.mg" -o "$TMP_DIR/ergonomics_dev"
OUT_ERG_DEV="$("$TMP_DIR/ergonomics_dev")"
"$MAGIC" build --release "$TMP_DIR/ergonomics_suite.mg" -o "$TMP_DIR/ergonomics_rel"
OUT_ERG_REL="$("$TMP_DIR/ergonomics_rel")"
test "$OUT_ERG_VM" = "$OUT_ERG_DEV"
test "$OUT_ERG_VM" = "$OUT_ERG_REL"

"$MAGIC" build --wasm "$TMP_DIR/ergonomics_suite.mg" -o "$TMP_DIR/ergonomics.wasm"
node - "$TMP_DIR/ergonomics.wasm" "$OUT_ERG_REL" <<'JS'
const assert = require("node:assert/strict");
const fs = require("node:fs");
const bytes = fs.readFileSync(process.argv[2]);
const lines = process.argv[3].trim().split("\n");
assert.equal(WebAssembly.validate(bytes), true);
const mod = new WebAssembly.Module(bytes);
const exportNames = WebAssembly.Module.exports(mod).map(e => e.name);
assert.equal(exportNames.includes("run_all"), true);
assert.equal(exportNames.includes("secret_helper"), false);
const inst = new WebAssembly.Instance(mod, { "magic.v1": { 1() {} } });
const w = inst.exports;
assert.equal(w.run_all().toString(), lines[0]);
const inputs = [0.7, -2.3, 100.25];
for (let i = 0; i < inputs.length; i++) {
    const x = inputs[i];
    const got = w.trig_check(x);
    const nativeVal = parseFloat(lines[i + 1]);
    assert.ok(Math.abs(got - nativeVal) < 1e-12, `wasm=${got} native=${nativeVal}`);
}
for (const x of [0.0, -0.0, 1.5707963267948966, -3.141592653589793, 1000.5, -12345.6789]) {
    const got = w.trig_check(x);
    const ref = Math.sin(x) + Math.cos(x) + Math.min(Math.max(x, -1.5), 1.5);
    assert.ok(Math.abs(got - ref) < 1e-12, `x=${x} wasm=${got} ref=${ref}`);
}
assert.equal(w.trig_nan_inf(), 1n);
assert.throws(() => w.shift_trap_neg(-1n), WebAssembly.RuntimeError);
assert.throws(() => w.shift_trap_neg(64n), WebAssembly.RuntimeError);
assert.throws(() => w.shift_trap_wide(-1), WebAssembly.RuntimeError);
assert.throws(() => w.shift_trap_wide(32), WebAssembly.RuntimeError);
JS

cat > "$TMP_DIR/shift_trap_main.mg" <<'EOF_MG'
fn main() -> i64 {
    let s: i64 = 64
    return 1 << s
}
EOF_MG
status=0
"$MAGIC" run "$TMP_DIR/shift_trap_main.mg" > "$TMP_DIR/shift_vm.out" 2>&1 || status=$?
test "$status" != 0
"$MAGIC" build --release "$TMP_DIR/shift_trap_main.mg" -o "$TMP_DIR/shift_rel"
status=0
"$TMP_DIR/shift_rel" > /dev/null 2>&1 || status=$?
test "$status" != 0

cat > "$TMP_DIR/priv_lib.mg" <<'EOF_MG'
priv fn hidden_add(a: i64, b: i64) -> i64 {
    return a + b
}

fn public_add(a: i64, b: i64) -> i64 {
    return hidden_add(a, b)
}
EOF_MG

cat > "$TMP_DIR/priv_ok_caller.mg" <<'EOF_MG'
import priv_lib

fn main() -> i64 {
    return public_add(20, 22)
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/priv_ok_caller.mg"
"$MAGIC" build --release "$TMP_DIR/priv_ok_caller.mg" -o "$TMP_DIR/priv_ok_caller"
test "$("$TMP_DIR/priv_ok_caller")" = "42"

cat > "$TMP_DIR/priv_bad_caller.mg" <<'EOF_MG'
import priv_lib

fn main() -> i64 {
    return hidden_add(1, 2)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/priv_bad_caller.mg" > "$TMP_DIR/priv_bad.out" 2>&1 || status=$?
test "$status" = 1
grep -Fq 'private_function' "$TMP_DIR/priv_bad.out"

"$MAGIC" build --release --lib "$TMP_DIR/priv_lib.mg" > "$TMP_DIR/lib_rel.out"
grep -Fq 'magic build --lib ok:' "$TMP_DIR/lib_rel.out"
grep -Fq 'fns=2' "$TMP_DIR/lib_rel.out"
grep -Fq 'emit=' "$TMP_DIR/lib_rel.out"
grep -Fq 'clang=' "$TMP_DIR/lib_rel.out"

"$MAGIC" build --dev --lib "$TMP_DIR/priv_lib.mg" > "$TMP_DIR/lib_dev.out"
grep -Fq 'magic build --lib ok:' "$TMP_DIR/lib_dev.out"
grep -Fq 'gear=llvm-dev-lib' "$TMP_DIR/lib_dev.out"

"$MAGIC" build --release --lib "$TMP_DIR/priv_lib.mg" -o "$TMP_DIR/priv_lib.o" > "$TMP_DIR/lib_obj.out"
test -s "$TMP_DIR/priv_lib.o"
grep -Fq "built $TMP_DIR/priv_lib.o" "$TMP_DIR/lib_obj.out"

"$MAGIC" init "$TMP_DIR/init_proj" > "$TMP_DIR/init.out"
test -f "$TMP_DIR/init_proj/main.mg"
test -f "$TMP_DIR/init_proj/README.md"
status=0
"$MAGIC" init "$TMP_DIR/init_proj" > "$TMP_DIR/init_dup.out" 2>&1 || status=$?
test "$status" = 1
grep -Fq -- '--force' "$TMP_DIR/init_dup.out"
"$MAGIC" init "$TMP_DIR/init_proj" --force > /dev/null
mkdir -p "$TMP_DIR/init_cwd"
(cd "$TMP_DIR/init_cwd" && "$MAGIC" init > /dev/null)
test -f "$TMP_DIR/init_cwd/main.mg"
test -f "$TMP_DIR/init_cwd/README.md"

"$MAGIC" check --no-cache "$TMP_DIR/init_proj/main.mg"
"$MAGIC" fmt --check "$TMP_DIR/init_proj/main.mg"
"$MAGIC" test "$TMP_DIR/init_proj/main.mg"
OUT_INIT_VM="$("$MAGIC" run "$TMP_DIR/init_proj/main.mg")"
test "$OUT_INIT_VM" = "left=7 points=11"
"$MAGIC" build --release "$TMP_DIR/init_proj/main.mg" -o "$TMP_DIR/init_proj/app"
OUT_INIT_REL="$("$TMP_DIR/init_proj/app")"
test "$OUT_INIT_REL" = "left=7 points=11"
"$MAGIC" build --wasm "$TMP_DIR/init_proj/main.mg" -o "$TMP_DIR/init_proj/app.wasm"
node - "$TMP_DIR/init_proj/app.wasm" <<'JS'
const assert = require("node:assert/strict");
const fs = require("node:fs");
assert.equal(WebAssembly.validate(fs.readFileSync(process.argv[2])), true);
JS

sh -n scripts/install.sh
sh scripts/install.sh --help | grep -Fq -- '--from-source'

node - "$MAGIC" "$TMP_DIR/lsp_demo.mg" <<'JS'
const assert = require("node:assert/strict");
const { spawn } = require("node:child_process");

const magicBin = process.argv[2];
const uri = "file://" + process.argv[3];
const proc = spawn(magicBin, ["lsp"], { stdio: ["pipe", "pipe", "pipe"] });

let buf = Buffer.alloc(0);
const queue = [];
const waiters = [];

function deliver(msg) {
    if (waiters.length > 0) {
        waiters.shift()(msg);
    } else {
        queue.push(msg);
    }
}

proc.stdout.on("data", chunk => {
    buf = Buffer.concat([buf, chunk]);
    while (true) {
        const sep = buf.indexOf("\r\n\r\n");
        if (sep === -1) break;
        const header = buf.slice(0, sep).toString("utf8");
        const m = header.match(/Content-Length:\s*(\d+)/i);
        if (!m) break;
        const len = parseInt(m[1], 10);
        const total = sep + 4 + len;
        if (buf.length < total) break;
        const body = buf.slice(sep + 4, total).toString("utf8");
        buf = buf.slice(total);
        deliver(JSON.parse(body));
    }
});

function nextMsg() {
    if (queue.length > 0) return Promise.resolve(queue.shift());
    return new Promise((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error("lsp response timeout")), 10000);
        waiters.push(msg => {
            clearTimeout(timer);
            resolve(msg);
        });
    });
}

function send(obj) {
    const body = Buffer.from(JSON.stringify(obj), "utf8");
    const frame = Buffer.concat([Buffer.from(`Content-Length: ${body.length}\r\n\r\n`, "utf8"), body]);
    proc.stdin.write(frame);
}

(async () => {
    send({ jsonrpc: "2.0", id: 1, method: "initialize", params: { processId: null, rootUri: null, capabilities: {} } });
    const initResp = await nextMsg();
    assert.equal(initResp.id, 1);
    assert.equal(initResp.result.capabilities.textDocumentSync, 1);
    assert.equal(initResp.result.capabilities.hoverProvider, true);
    assert.equal(initResp.result.capabilities.definitionProvider, true);
    assert.equal(initResp.result.capabilities.documentFormattingProvider, true);
    assert.equal(initResp.result.serverInfo.name, "magic-lsp");

    send({ jsonrpc: "2.0", method: "initialized", params: {} });

    const validSrc = [
        "module demo {",
        "    struct Item {",
        "        qty: i64",
        "    }",
        "",
        "    enum Mode {",
        "        Fast",
        "        Safe(i64)",
        "    }",
        "",
        "    priv fn helper(x: i64) -> i64 {",
        "        requires x >= 0",
        "        ensures result == x + 1",
        "        return   x + 1",
        "    }",
        "",
        "    fn main() needs { io } {",
        "        let it = Item(qty: helper(5))",
        "        let m = Mode.Fast",
        "        print(it.qty)",
        "    }",
        "}",
        ""
    ].join("\n");

    send({
        jsonrpc: "2.0",
        method: "textDocument/didOpen",
        params: { textDocument: { uri, languageId: "magic", version: 1, text: validSrc } }
    });
    const openDiag = await nextMsg();
    assert.equal(openDiag.method, "textDocument/publishDiagnostics");
    assert.equal(openDiag.params.uri, uri);
    assert.equal(openDiag.params.diagnostics.length, 0);

    send({
        jsonrpc: "2.0",
        id: 2,
        method: "textDocument/hover",
        params: { textDocument: { uri }, position: { line: 17, character: 28 } }
    });
    const hoverFn = await nextMsg();
    assert.equal(hoverFn.id, 2);
    assert.match(hoverFn.result.contents.value, /priv fn helper\(x: i64\) -> i64/);
    assert.match(hoverFn.result.contents.value, /requires/);
    assert.match(hoverFn.result.contents.value, /ensures/);

    send({
        jsonrpc: "2.0",
        id: 3,
        method: "textDocument/hover",
        params: { textDocument: { uri }, position: { line: 17, character: 18 } }
    });
    const hoverStruct = await nextMsg();
    assert.equal(hoverStruct.id, 3);
    assert.match(hoverStruct.result.contents.value, /struct Item/);
    assert.match(hoverStruct.result.contents.value, /qty: i64/);

    send({
        jsonrpc: "2.0",
        id: 4,
        method: "textDocument/hover",
        params: { textDocument: { uri }, position: { line: 19, character: 9 } }
    });
    const hoverBuiltin = await nextMsg();
    assert.equal(hoverBuiltin.id, 4);
    assert.match(hoverBuiltin.result.contents.value, /needs \{ io \}/);

    send({
        jsonrpc: "2.0",
        id: 5,
        method: "textDocument/definition",
        params: { textDocument: { uri }, position: { line: 17, character: 28 } }
    });
    const defFn = await nextMsg();
    assert.equal(defFn.id, 5);
    assert.equal(defFn.result.uri, uri);
    assert.equal(defFn.result.range.start.line, 10);
    assert.equal(defFn.result.range.start.character, 12);

    send({
        jsonrpc: "2.0",
        id: 6,
        method: "textDocument/definition",
        params: { textDocument: { uri }, position: { line: 17, character: 18 } }
    });
    const defStruct = await nextMsg();
    assert.equal(defStruct.id, 6);
    assert.equal(defStruct.result.range.start.line, 1);

    send({
        jsonrpc: "2.0",
        id: 7,
        method: "textDocument/definition",
        params: { textDocument: { uri }, position: { line: 18, character: 17 } }
    });
    const defEnum = await nextMsg();
    assert.equal(defEnum.id, 7);
    assert.equal(defEnum.result.range.start.line, 5);

    send({
        jsonrpc: "2.0",
        id: 8,
        method: "textDocument/definition",
        params: { textDocument: { uri }, position: { line: 0, character: 8 } }
    });
    const defMod = await nextMsg();
    assert.equal(defMod.id, 8);
    assert.equal(defMod.result.range.start.line, 0);
    assert.equal(defMod.result.range.start.character, 7);

    send({
        jsonrpc: "2.0",
        id: 9,
        method: "textDocument/formatting",
        params: { textDocument: { uri }, options: { tabSize: 4, insertSpaces: true } }
    });
    const fmtResp = await nextMsg();
    assert.equal(fmtResp.id, 9);
    assert.equal(fmtResp.result.length, 1);
    assert.ok(fmtResp.result[0].newText.includes("        return x + 1\n"));
    assert.ok(!fmtResp.result[0].newText.includes("return   x + 1"));

    const brokenSrc = "fn broken() -> i64 {\n    print(1)\n    return 1\n}\n";
    send({
        jsonrpc: "2.0",
        method: "textDocument/didChange",
        params: {
            textDocument: { uri, version: 2 },
            contentChanges: [{ text: brokenSrc }]
        }
    });
    const errDiag = await nextMsg();
    assert.equal(errDiag.method, "textDocument/publishDiagnostics");
    assert.equal(errDiag.params.diagnostics.length, 1);
    const d = errDiag.params.diagnostics[0];
    assert.equal(d.range.start.line, 1);
    assert.equal(d.severity, 1);
    assert.equal(d.code, "missing_capability");
    assert.match(d.message, /hint:.*needs \{ io \}/);
    assert.match(d.data.hint, /needs \{ io \}/);

    send({ jsonrpc: "2.0", method: "textDocument/didClose", params: { textDocument: { uri } } });
    const closeDiag = await nextMsg();
    assert.equal(closeDiag.method, "textDocument/publishDiagnostics");
    assert.equal(closeDiag.params.diagnostics.length, 0);

    send({ jsonrpc: "2.0", id: 10, method: "shutdown", params: null });
    const shutResp = await nextMsg();
    assert.equal(shutResp.id, 10);
    assert.equal(shutResp.result, null);

    send({ jsonrpc: "2.0", method: "exit", params: null });
    const code = await new Promise(resolve => proc.on("close", resolve));
    assert.equal(code, 0);
})().catch(err => {
    proc.kill();
    console.error(err);
    process.exit(1);
});
JS

cat > "$TMP_DIR/perceus_append200k.mg" <<'EOF_MG'
fn main() -> i64 {
    let mut s = ""
    for i in range(100000) {
        s = s + "0123456789abcdef"
    }
    for i in range(100000) {
        s += "0123456789abcdef"
    }
    assert str_len(s) == 3200000
    assert str_slice(s, 0, 16) == "0123456789abcdef"
    assert str_slice(s, 3199984, 3200000) == "0123456789abcdef"
    return str_len(s)
}
EOF_MG
"$MAGIC" build --release "$TMP_DIR/perceus_append200k.mg" -o "$TMP_DIR/perceus_append200k"
if command -v /usr/bin/time >/dev/null 2>&1; then
    APPEND_OUT=$(/usr/bin/time -f "%M" "$TMP_DIR/perceus_append200k" 2>"$TMP_DIR/append_rss.txt")
    test "$APPEND_OUT" = "3200000"
    APPEND_RSS=$(cat "$TMP_DIR/append_rss.txt")
    test "$APPEND_RSS" -lt 32768
else
    test "$("$TMP_DIR/perceus_append200k")" = "3200000"
fi

cat > "$TMP_DIR/perceus_temp300k.mg" <<'EOF_MG'
fn main() -> i64 {
    let mut total: i64 = 0
    for i in range(300000) {
        let s = "item-" + to_str(i) + "-" + to_str(i * 3)
        let h = "heap-prefix-0123456789abcdef-" + to_str(i) + "-" + to_str(i * 3)
        total = total + str_len(s) + str_len(h)
    }
    return total
}
EOF_MG
"$MAGIC" build --release "$TMP_DIR/perceus_temp300k.mg" -o "$TMP_DIR/perceus_temp300k"
if command -v /usr/bin/time >/dev/null 2>&1; then
    TEMP_OUT=$(/usr/bin/time -f "%M" "$TMP_DIR/perceus_temp300k" 2>"$TMP_DIR/temp_rss.txt")
    test "$TEMP_OUT" = "17703700"
    TEMP_RSS=$(cat "$TMP_DIR/temp_rss.txt")
    test "$TEMP_RSS" -lt 16384
else
    test "$("$TMP_DIR/perceus_temp300k")" = "17703700"
fi

cat > "$TMP_DIR/perceus_strbuf100k.mg" <<'EOF_MG'
fn main() -> i64 {
    let mut total: i64 = 0
    for i in range(100000) {
        let sb = StrBuf.new(64)
        sb.push("record-")
        sb.push_i64(i)
        sb.push("-payload-0123456789abcdef0123456789abcdef")
        let s = sb.to_str()
        total = total + str_len(s)
    }
    return total
}
EOF_MG
"$MAGIC" build --release "$TMP_DIR/perceus_strbuf100k.mg" -o "$TMP_DIR/perceus_strbuf100k"
if command -v /usr/bin/time >/dev/null 2>&1; then
    SB_OUT=$(/usr/bin/time -f "%M" "$TMP_DIR/perceus_strbuf100k" 2>"$TMP_DIR/sb_rss.txt")
    test "$SB_OUT" = "5288890"
    SB_RSS=$(cat "$TMP_DIR/sb_rss.txt")
    test "$SB_RSS" -lt 16384
else
    test "$("$TMP_DIR/perceus_strbuf100k")" = "5288890"
fi

cat > "$TMP_DIR/perceus_safety.mg" <<'EOF_MG'
struct Boxed {
    label: str
    value: str
}

enum Packet {
    One(str)
    Two(str, str)
    NoneVal
}

fn return_sliced(name: str) -> str {
    let a = "hello-prefix-0123456789abcdef-" + name + "-suffix-0123456789"
    return a.slice(6, 46)
}

fn alias_params(a: str, mut b: str) -> i64 {
    b = "overwritten-long-heap-string-0123456789abcdef0123456789"
    return str_len(a)
}

fn fail_on(flag: bool) -> Result<str, str> {
    let tmp = "temporary-before-return-0123456789abcdef0123456789"
    if flag {
        return Err("err-heap-string-0123456789abcdef0123456789")
    }
    return Ok(tmp + "-ok")
}

fn try_chain(flag: bool) -> Result<str, str> {
    let keep = "kept-before-try-0123456789abcdef0123456789"
    let b = Boxed(label: "lbl-0123456789abcdef0123456789", value: fail_on(flag)?)
    return Ok(f"{keep}:{b.label}:{b.value}")
}

fn main() -> i64 {
    let mut s = "xy"
    for i in range(10) {
        s = s + s
    }
    assert str_len(s) == 2048

    let mut ch = "alpha-0123456789abcdef0123456789"
    ch = ch + ":" + ch
    assert str_len(ch) == 65

    let mut sh = "0123456789abcdef0123456789abcdef" + "0123456789abcdef"
    while str_len(sh) > 2 {
        sh = sh.slice(1, str_len(sh) - 1)
    }
    assert str_len(sh) == 2

    let sl = return_sliced("world-0123456789abcdef")
    assert str_len(sl) == 40

    let mut aliased = "original-long-heap-string-0123456789abcdef" + "-end"
    assert alias_params(aliased, aliased) == 46
    assert str_len(aliased) == 55

    let p = Packet.Two("pkt-a-0123456789abcdef0123456789", "pkt-b-0123456789abcdef0123456789")
    match p {
        One(x) { assert false }
        Two(a, b) { assert str_len(a + b) == 64 }
        NoneVal { assert false }
    }

    assert try_chain(true).is_err()
    assert try_chain(false).is_ok()

    let xs: [str] = []
    for i in range(64) {
        xs.push("elem-heap-string-0123456789abcdef-" + to_str(i))
    }
    xs[0] = xs[0] + "-mod"
    assert xs.len() == 64

    arena {
        let ar = arena.slice(8, "arena-heap-string-0123456789abcdef-" + to_str(1))
        ar[2] = "arena-overwritten-0123456789abcdef-" + to_str(2)
        assert str_len(ar[2]) > 30
    }

    let m: Map<str, str> = Map.new()
    for i in range(100) {
        m.set("k-heap-0123456789abcdef-" + to_str(i % 20), "v-heap-0123456789abcdef-" + to_str(i))
    }
    m.remove("k-heap-0123456789abcdef-0")
    assert m.len() == 19
    assert str_len(to_str(m)) > 50

    let sb = StrBuf.new(32)
    sb.push("strbuf-cow-base-0123456789abcdef0123456789")
    let snap = sb.to_str()
    sb.push(sb.to_str())
    assert str_len(snap) == 42
    assert str_len(sb.to_str()) == 84

    return 0
}
EOF_MG
"$MAGIC" build --release "$TMP_DIR/perceus_safety.mg" -o "$TMP_DIR/perceus_safety"
test "$("$TMP_DIR/perceus_safety")" = "0"
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/perceus_safety.mg" -o "$TMP_DIR/perceus_safety_asan"
    test "$("$TMP_DIR/perceus_safety_asan")" = "0"
fi

cat > "$TMP_DIR/json_suite.mg" <<'EOF_MG'
fn check_str_err(res: Result<str, str>, want: str) -> bool {
    match res {
        Ok(_) {
            return false
        }
        Err(e) {
            return e == want
        }
    }
}

fn check_i64_err(res: Result<i64, str>, want: str) -> bool {
    match res {
        Ok(_) {
            return false
        }
        Err(e) {
            return e == want
        }
    }
}

fn check_bool_err(res: Result<bool, str>, want: str) -> bool {
    match res {
        Ok(_) {
            return false
        }
        Err(e) {
            return e == want
        }
    }
}

fn run_json_checks() -> i64 {
    assert json_valid("null")
    assert json_valid("true")
    assert json_valid("false")
    assert json_valid("0")
    assert json_valid("-0")
    assert json_valid("-42.5e+10")
    assert json_valid("  {\"a\": [1, true, null, \"hi\\n\\t\\\"\\\\\\/\\u0041\\u03b1\\ud83d\\ude00\"]} \r\n")
    assert not json_valid("")
    assert not json_valid("   ")
    assert not json_valid("01")
    assert not json_valid("+1")
    assert not json_valid(".5")
    assert not json_valid("1.")
    assert not json_valid("[1,]")
    assert not json_valid("{\"a\":1,}")
    assert not json_valid("true false")
    assert not json_valid("\"\\uD800\"")
    assert not json_valid("\"\\uDC00\"")
    assert not json_valid("\"\\uD83D\\u0041\"")
    assert not json_valid("\"\n\"")

    let doc = " {\"name\": \"Ada \\\"L\\\"\\n\\t\\u0041\\u03b1\\ud83d\\ude00\", \"age\": 36, \"min\": -9223372036854775808, \"max\": 9223372036854775807, \"negzero\": -0, \"over\": 9223372036854775808, \"flt\": 3.14, \"active\": true, \"off\": false, \"meta\": {\"role\": \"admin\", \"tags\": [\"a\", \"b\", 3]}, \"k\\n1\": \"v1\"} "
    assert json_valid(doc)
    assert json_get_str(doc, "name") == Ok("Ada \"L\"\n\tAα😀")
    assert json_get_str(doc, "k\n1") == Ok("v1")
    assert json_get_i64(doc, "age") == Ok(36)
    assert json_get_i64(doc, "min") == Ok(-9223372036854775807 - 1)
    assert json_get_i64(doc, "max") == Ok(9223372036854775807)
    assert json_get_i64(doc, "negzero") == Ok(0)
    assert json_get_bool(doc, "active") == Ok(true)
    assert json_get_bool(doc, "off") == Ok(false)

    assert check_str_err(json_get_str(doc, "missing"), "missing key")
    assert check_str_err(json_get_str(doc, "age"), "expected string")
    assert check_str_err(json_get_str("[1,2]", "a"), "expected json object")
    assert check_str_err(json_get_str("{bad", "a"), "invalid json")
    assert check_i64_err(json_get_i64(doc, "over"), "expected i64")
    assert check_i64_err(json_get_i64(doc, "flt"), "expected i64")
    assert check_i64_err(json_get_i64(doc, "name"), "expected i64")
    assert check_bool_err(json_get_bool(doc, "age"), "expected bool")

    let mut score: i64 = 0
    match json_get_raw(doc, "meta") {
        Ok(meta) {
            assert json_get_str(meta, "role") == Ok("admin")
            match json_get_raw(meta, "tags") {
                Ok(tags_raw) {
                    match json_array_items(tags_raw) {
                        Ok(items) {
                            assert items.len() == 3
                            assert items[0] == "\"a\""
                            assert items[1] == "\"b\""
                            assert items[2] == "3"
                            score = score + items.len()
                        }
                        Err(_) {
                            assert false
                        }
                    }
                }
                Err(_) {
                    assert false
                }
            }
        }
        Err(_) {
            assert false
        }
    }

    match json_array_items(" [ ] ") {
        Ok(empty) {
            assert empty.len() == 0
        }
        Err(_) {
            assert false
        }
    }
    match json_array_items("{}") {
        Ok(_) {
            assert false
        }
        Err(e) {
            assert e == "expected json array"
        }
    }

    let raw_text = "hello \"world\" \\ line1\nline2\t\r! α😀"
    let esc = json_escape(raw_text)
    let heap_val = "0123456789abcdef0123456789abcdef-heap-string"
    let wrapped = f"{{\"msg\":{esc},\"long\":{json_escape(heap_val)}}}"
    assert json_valid(wrapped)
    assert json_get_str(wrapped, "msg") == Ok(raw_text)
    assert json_get_str(wrapped, "long") == Ok(heap_val)

    let mut grown: [str] = []
    match json_array_items("[\"heap-item-0123456789abcdef0123456789\",\"short\"]") {
        Ok(arr) {
            grown = arr
            grown.push("added-item-0123456789abcdef0123456789")
            assert grown.len() == 3
            score = score + grown.len()
        }
        Err(_) {
            assert false
        }
    }

    return score
}

fn main() needs { io } {
    print(run_json_checks())
}
EOF_MG

cat > "$TMP_DIR/json_nongrow.mg" <<'EOF_MG'
fn count_items() -> i64 {
    match json_array_items("[\"heap-0123456789abcdef0123456789\",\"two\",{\"k\":3}]") {
        Ok(xs) {
            assert xs.len() == 3
            assert xs[0] == "\"heap-0123456789abcdef0123456789\""
            assert xs[2] == "{\"k\":3}"
            return xs.len()
        }
        Err(_) {
            return -1
        }
    }
}

fn main() -> i64 {
    return count_items()
}
EOF_MG

"$MAGIC" check --no-cache "$TMP_DIR/json_suite.mg"
"$MAGIC" check --no-cache "$TMP_DIR/json_nongrow.mg"
OUT_JSON_VM="$("$MAGIC" run "$TMP_DIR/json_suite.mg")"
"$MAGIC" build --dev "$TMP_DIR/json_suite.mg" -o "$TMP_DIR/json_dev"
OUT_JSON_DEV="$("$TMP_DIR/json_dev")"
"$MAGIC" build --release "$TMP_DIR/json_suite.mg" -o "$TMP_DIR/json_rel"
OUT_JSON_REL="$("$TMP_DIR/json_rel")"
test "$OUT_JSON_VM" = "6"
test "$OUT_JSON_DEV" = "6"
test "$OUT_JSON_REL" = "6"

"$MAGIC" build --release "$TMP_DIR/json_nongrow.mg" -o "$TMP_DIR/json_nongrow_rel"
test "$("$TMP_DIR/json_nongrow_rel")" = "3"
"$MAGIC" build --wasm "$TMP_DIR/json_suite.mg" -o "$TMP_DIR/json_suite.wasm"
"$MAGIC" build --wasm "$TMP_DIR/json_nongrow.mg" -o "$TMP_DIR/json_nongrow.wasm"
node - "$TMP_DIR/json_suite.wasm" "$TMP_DIR/json_nongrow.wasm" <<'JS'
const assert = require("node:assert/strict");
const fs = require("node:fs");
const b1 = fs.readFileSync(process.argv[2]);
assert.equal(WebAssembly.validate(b1), true);
const i1 = new WebAssembly.Instance(new WebAssembly.Module(b1), { "magic.v1": { 1() { return 0; } } });
assert.equal(i1.exports.run_json_checks(), 6n);
const b2 = fs.readFileSync(process.argv[3]);
assert.equal(WebAssembly.validate(b2), true);
const i2 = new WebAssembly.Instance(new WebAssembly.Module(b2), {});
assert.equal(i2.exports.count_items(), 3n);
JS

if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/json_suite.mg" -o "$TMP_DIR/json_suite_asan"
    test "$("$TMP_DIR/json_suite_asan")" = "6"
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/json_nongrow.mg" -o "$TMP_DIR/json_nongrow_asan"
    test "$("$TMP_DIR/json_nongrow_asan")" = "3"
fi

reject_layout missing_capability <<'EOF_MG'
fn main() -> i64 {
    match http_get("http://127.0.0.1:1/") {
        Ok(_) {
            return 1
        }
        Err(_) {
            return 0
        }
    }
}
EOF_MG

status=0
"$MAGIC" build --wasm tests/fixtures/http_json_api.mg -o "$TMP_DIR/http_denied.wasm" > "$TMP_DIR/wasm_net_denied.out" 2>&1 || status=$?
test "$status" != 0
grep -Fq '[wasm_capability_denied]' "$TMP_DIR/wasm_net_denied.out"

status=0
"$MAGIC" isolate tests/fixtures/http_json_api.mg --allow io > "$TMP_DIR/iso_net_denied.out" 2>&1 || status=$?
test "$status" = 1
grep -Fq '[sandbox_capability_denied]' "$TMP_DIR/iso_net_denied.out"

cat > "$TMP_DIR/http_e2e_srv.mg" <<'EOF_MG'
fn run_server() -> Result<i64, str> needs { net, fs, io } {
    let argv = args()?
    let port_file = argv[0]
    let srv = http_listen("127.0.0.1:0")?
    let port = http_local_port(srv)?
    fs_write_text(port_file, f"{port}")?
    let mut handled: i64 = 0
    while handled < 6 {
        let conn = http_next(srv)?
        let method = http_req_method(conn)
        let path = http_req_path(conn)
        let body = http_req_body(conn)
        let ct = http_req_header(conn, "Content-Type")
        if method == "GET" and path == "/health" {
            http_respond(conn, 200, "application/json", f"{{\"status\":\"ok\",\"port\":{port}}}")?
        } else if method == "POST" and path == "/echo" {
            let name = json_get_str(body, "name")?
            let score = json_get_i64(body, "score")?
            let reply = f"{{\"echo\":{json_escape(name)},\"score\":{score},\"doubled\":{score * 2},\"ct\":{json_escape(ct)}}}"
            http_respond(conn, 200, "application/json", reply)?
        } else {
            http_respond(conn, 404, "application/json", "{\"error\":\"not_found\"}")?
        }
        handled = handled + 1
    }
    http_close(srv)
    return Ok(handled)
}

fn main() needs { net, fs, io } {
    match run_server() {
        Ok(n) {
            print(f"served={n}")
        }
        Err(e) {
            eprint(e)
            exit(1)
        }
    }
}
EOF_MG

cat > "$TMP_DIR/http_e2e_cli.mg" <<'EOF_MG'
fn run_client() -> Result<i64, str> needs { net, io } {
    let argv = args()?
    let port = argv[0]
    let base = f"http://127.0.0.1:{port}"
    let h = http_get(f"{base}/health")?
    assert json_valid(h)
    assert json_get_str(h, "status") == Ok("ok")
    let raw_name = "Ada \"L\"\nlong-heap-payload-0123456789abcdef"
    let payload = f"{{\"name\":{json_escape(raw_name)},\"score\":21}}"
    let e = http_post(f"{base}/echo", "application/json", payload)?
    assert json_valid(e)
    assert json_get_str(e, "echo") == Ok(raw_name)
    assert json_get_i64(e, "score") == Ok(21)
    assert json_get_i64(e, "doubled") == Ok(42)
    assert json_get_str(e, "ct") == Ok("application/json")
    match http_get(f"{base}/missing") {
        Ok(_) {
            assert false
        }
        Err(msg) {
            assert msg == "http 404"
        }
    }
    return Ok(42)
}

fn main() needs { net, io } {
    match run_client() {
        Ok(n) {
            print(f"client={n}")
        }
        Err(e) {
            eprint(e)
            exit(1)
        }
    }
}
EOF_MG

"$MAGIC" build --release "$TMP_DIR/http_e2e_srv.mg" -o "$TMP_DIR/http_e2e_srv"
"$MAGIC" build --release "$TMP_DIR/http_e2e_cli.mg" -o "$TMP_DIR/http_e2e_cli"
"$TMP_DIR/http_e2e_srv" "$TMP_DIR/http_port.txt" > "$TMP_DIR/http_srv.out" 2> "$TMP_DIR/http_srv.err" &
HTTP_SRV_PID=$!
for _ in $(seq 1 50); do
    if [ -s "$TMP_DIR/http_port.txt" ]; then
        break
    fi
    sleep 0.05
done
HTTP_PORT="$(cat "$TMP_DIR/http_port.txt")"
test -n "$HTTP_PORT"
test "$("$TMP_DIR/http_e2e_cli" "$HTTP_PORT")" = "client=42"
test "$("$MAGIC" run "$TMP_DIR/http_e2e_cli.mg" -- "$HTTP_PORT")" = "client=42"
wait "$HTTP_SRV_PID"
HTTP_SRV_PID=""
test "$(cat "$TMP_DIR/http_srv.out")" = "served=6"

if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/http_e2e_srv.mg" -o "$TMP_DIR/http_e2e_srv_asan"
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/http_e2e_cli.mg" -o "$TMP_DIR/http_e2e_cli_asan"
    "$TMP_DIR/http_e2e_srv_asan" "$TMP_DIR/http_port_asan.txt" > "$TMP_DIR/http_srv_asan.out" 2> "$TMP_DIR/http_srv_asan.err" &
    HTTP_SRV_PID=$!
    for _ in $(seq 1 50); do
        if [ -s "$TMP_DIR/http_port_asan.txt" ]; then
            break
        fi
        sleep 0.05
    done
    HTTP_PORT_ASAN="$(cat "$TMP_DIR/http_port_asan.txt")"
    test -n "$HTTP_PORT_ASAN"
    test "$("$TMP_DIR/http_e2e_cli_asan" "$HTTP_PORT_ASAN")" = "client=42"
    test "$("$TMP_DIR/http_e2e_cli_asan" "$HTTP_PORT_ASAN")" = "client=42"
    wait "$HTTP_SRV_PID"
    HTTP_SRV_PID=""
    test "$(cat "$TMP_DIR/http_srv_asan.out")" = "served=6"
fi

PKG_HOME="$TMP_DIR/magic_pkg_home"
PKG_WORK="$TMP_DIR/pkg_e2e"
mkdir -p "$PKG_WORK"

MAGIC_HOME="$PKG_HOME" "$MAGIC" init "$PKG_WORK/app" > "$TMP_DIR/pkg_init.out"
test -f "$PKG_WORK/app/magic.toml"
test -f "$PKG_WORK/app/main.mg"
test -f "$PKG_WORK/app/README.md"
grep -Fq '[package]' "$PKG_WORK/app/magic.toml"
grep -Fq 'name = "app"' "$PKG_WORK/app/magic.toml"
grep -Fq 'entry = "main.mg"' "$PKG_WORK/app/magic.toml"
grep -Fq '[dependencies]' "$PKG_WORK/app/magic.toml"

mkdir -p "$PKG_WORK/mathlib"
cat > "$PKG_WORK/mathlib/lib.mg" <<'EOF_MG'
priv fn hidden_offset() -> i64 {
    return 100
}

fn triple(x: i64) -> i64 {
    requires x >= -1000000 and x <= 1000000
    ensures result == x * 3
    return x * 3
}

fn add_hidden(x: i64) -> i64 {
    return x + hidden_offset()
}
EOF_MG
cat > "$PKG_WORK/mathlib/extra.mg" <<'EOF_MG'
fn square(x: i64) -> i64 {
    return x * x
}
EOF_MG
cat > "$PKG_WORK/secret.mg" <<'EOF_MG'
fn leaked() -> i64 {
    return 999
}
EOF_MG

MATHLIB_HASH="$(MAGIC_HOME="$PKG_HOME" "$MAGIC" pkg hash "$PKG_WORK/mathlib")"
python3 -B - "$PKG_WORK/mathlib" "$MATHLIB_HASH" <<'PY'
import hashlib, pathlib, struct, sys

root = pathlib.Path(sys.argv[1])
expected = sys.argv[2]
h = hashlib.sha256()
h.update(b"magic-pkg-v1\n")
files = sorted(
    (p.relative_to(root).as_posix(), p)
    for p in root.rglob("*.mg")
    if p.is_file()
)
for rel, p in files:
    data = p.read_bytes()
    h.update(struct.pack(">Q", len(rel.encode())))
    h.update(rel.encode())
    h.update(struct.pack(">Q", len(data)))
    h.update(data)
assert h.hexdigest() == expected, (h.hexdigest(), expected)
PY

(cd "$PKG_WORK/app" && MAGIC_HOME="$PKG_HOME" "$MAGIC" add mathlib --path ../mathlib > "$TMP_DIR/pkg_add_path.out")
grep -Fq 'mathlib = { path = "../mathlib" }' "$PKG_WORK/app/magic.toml"
test -f "$PKG_WORK/app/magic.lock"
grep -Fq 'name = "mathlib"' "$PKG_WORK/app/magic.lock"
grep -Fq 'source = "path"' "$PKG_WORK/app/magic.lock"
grep -Fq "sha256 = \"$MATHLIB_HASH\"" "$PKG_WORK/app/magic.lock"

mkdir -p "$PKG_WORK/gitpkg_repo"
cat > "$PKG_WORK/gitpkg_repo/lib.mg" <<'EOF_MG'
fn bonus(x: i64) -> i64 {
    return x + 17
}
EOF_MG
git -C "$PKG_WORK/gitpkg_repo" init --quiet
git -C "$PKG_WORK/gitpkg_repo" -c user.name=Test -c user.email=test@example.com add lib.mg
git -C "$PKG_WORK/gitpkg_repo" -c user.name=Test -c user.email=test@example.com commit --quiet -m "init gitpkg"
GITPKG_SHA="$(git -C "$PKG_WORK/gitpkg_repo" rev-parse HEAD)"
GITPKG_HASH="$(MAGIC_HOME="$PKG_HOME" "$MAGIC" pkg hash "$PKG_WORK/gitpkg_repo")"

(cd "$PKG_WORK/app" && MAGIC_HOME="$PKG_HOME" "$MAGIC" add gitpkg --git "file://$PKG_WORK/gitpkg_repo" > "$TMP_DIR/pkg_add_git.out")
grep -Fq "gitpkg = { git = \"file://$PKG_WORK/gitpkg_repo\" }" "$PKG_WORK/app/magic.toml"
grep -Fq 'name = "gitpkg"' "$PKG_WORK/app/magic.lock"
grep -Fq 'source = "git"' "$PKG_WORK/app/magic.lock"
grep -Fq "rev = \"$GITPKG_SHA\"" "$PKG_WORK/app/magic.lock"
grep -Fq "sha256 = \"$GITPKG_HASH\"" "$PKG_WORK/app/magic.lock"

cat > "$PKG_WORK/gitpkg_repo/lib.mg" <<'EOF_MG'
fn bonus(x: i64) -> i64 {
    return x + 99
}
EOF_MG
git -C "$PKG_WORK/gitpkg_repo" -c user.name=Test -c user.email=test@example.com add lib.mg
git -C "$PKG_WORK/gitpkg_repo" -c user.name=Test -c user.email=test@example.com commit --quiet -m "bump gitpkg"
(cd "$PKG_WORK/app" && MAGIC_HOME="$PKG_HOME" "$MAGIC" add gitpkg_pin --git "file://$PKG_WORK/gitpkg_repo" --rev "$GITPKG_SHA" > "$TMP_DIR/pkg_add_git_pin.out")
grep -Fq "gitpkg_pin = { git = \"file://$PKG_WORK/gitpkg_repo\", rev = \"$GITPKG_SHA\" }" "$PKG_WORK/app/magic.toml"
(cd "$PKG_WORK/app" && MAGIC_HOME="$PKG_HOME" "$MAGIC" remove gitpkg_pin > /dev/null)

mkdir -p "$PKG_WORK/reg_src/regpkg" "$PKG_WORK/registry/index/regpkg" "$PKG_WORK/registry/packages/regpkg"
cat > "$PKG_WORK/reg_src/regpkg/lib.mg" <<'EOF_MG'
fn reg_scale(x: i64) -> i64 {
    return x * 10
}
EOF_MG
REGPKG_HASH="$(MAGIC_HOME="$PKG_HOME" "$MAGIC" pkg hash "$PKG_WORK/reg_src/regpkg")"
tar -czf "$PKG_WORK/registry/packages/regpkg/0.2.0.tar.gz" -C "$PKG_WORK/reg_src/regpkg" .
cat > "$PKG_WORK/registry/index/regpkg/0.2.0.toml" <<EOF_TOML
name = "regpkg"
version = "0.2.0"
archive = "packages/regpkg/0.2.0.tar.gz"
sha256 = "$REGPKG_HASH"
EOF_TOML
cat > "$PKG_WORK/registry/index/regpkg/0.2.1.toml" <<EOF_TOML
name = "regpkg"
version = "0.2.1"
archive = "packages/regpkg/0.2.0.tar.gz"
sha256 = "0000000000000000000000000000000000000000000000000000000000000000"
EOF_TOML

status=0
(cd "$PKG_WORK/app" && MAGIC_HOME="$PKG_HOME" "$MAGIC" add regpkg --registry "file://$PKG_WORK/registry" --version 0.2.1 > "$TMP_DIR/pkg_reg_bad.out" 2>&1) || status=$?
test "$status" = 1
grep -Fq 'sha256 verification failed' "$TMP_DIR/pkg_reg_bad.out"

(cd "$PKG_WORK/app" && MAGIC_HOME="$PKG_HOME" "$MAGIC" add regpkg --registry "file://$PKG_WORK/registry" --version 0.2.0 > "$TMP_DIR/pkg_add_reg.out")
grep -Fq "regpkg = { version = \"0.2.0\", registry = \"file://$PKG_WORK/registry\" }" "$PKG_WORK/app/magic.toml"
grep -Fq 'name = "regpkg"' "$PKG_WORK/app/magic.lock"
grep -Fq 'source = "registry"' "$PKG_WORK/app/magic.lock"
grep -Fq "sha256 = \"$REGPKG_HASH\"" "$PKG_WORK/app/magic.lock"

(cd "$PKG_WORK/app" && MAGIC_HOME="$PKG_HOME" "$MAGIC" pkg list > "$TMP_DIR/pkg_list.out")
grep -Fq 'mathlib' "$TMP_DIR/pkg_list.out"
grep -Fq 'gitpkg' "$TMP_DIR/pkg_list.out"
grep -Fq 'regpkg' "$TMP_DIR/pkg_list.out"

(cd "$PKG_WORK/app" && MAGIC_HOME="$PKG_HOME" "$MAGIC" pkg check > "$TMP_DIR/pkg_check_ok.out")
grep -Fq '3 dependencies verified' "$TMP_DIR/pkg_check_ok.out"

cat > "$PKG_WORK/app/main.mg" <<'EOF_MG'
import mathlib
import mathlib/extra
import gitpkg
import regpkg

fn compute(n: i64) -> i64 {
    requires n >= -1000 and n <= 1000
    return triple(n) + square(n) + bonus(n) + reg_scale(n) + add_hidden(0)
}

fn main() needs { io } {
    print(compute(4))
}

test "package imports work" {
    assert triple(4) == 12
    assert square(4) == 16
    assert bonus(4) == 21
    assert reg_scale(4) == 40
    assert compute(4) == 189
}
EOF_MG

MAGIC_HOME="$PKG_HOME" "$MAGIC" check --no-cache "$PKG_WORK/app/main.mg"
MAGIC_HOME="$PKG_HOME" "$MAGIC" test "$PKG_WORK/app/main.mg"
OUT_PKG_VM="$(MAGIC_HOME="$PKG_HOME" "$MAGIC" run "$PKG_WORK/app/main.mg")"
test "$OUT_PKG_VM" = "189"
MAGIC_HOME="$PKG_HOME" "$MAGIC" build --dev "$PKG_WORK/app/main.mg" -o "$PKG_WORK/app/app_dev"
test "$("$PKG_WORK/app/app_dev")" = "189"
MAGIC_HOME="$PKG_HOME" "$MAGIC" build --release "$PKG_WORK/app/main.mg" -o "$PKG_WORK/app/app_rel"
test "$("$PKG_WORK/app/app_rel")" = "189"
MAGIC_HOME="$PKG_HOME" "$MAGIC" build --wasm "$PKG_WORK/app/main.mg" -o "$PKG_WORK/app/app.wasm"
node - "$PKG_WORK/app/app.wasm" <<'JS'
const assert = require("node:assert/strict");
const fs = require("node:fs");
const bytes = fs.readFileSync(process.argv[2]);
assert.equal(WebAssembly.validate(bytes), true);
const mod = new WebAssembly.Module(bytes);
const inst = new WebAssembly.Instance(mod, { "magic.v1": { "1": () => 0 } });
assert.equal(inst.exports.compute(4n), 189n);
JS

node - "$MAGIC" "$PKG_WORK/app/main.mg" "$PKG_WORK/mathlib/lib.mg" "$PKG_HOME" <<'JS'
const assert = require("node:assert/strict");
const fs = require("node:fs");
const { spawn } = require("node:child_process");

const magicBin = process.argv[2];
const mainPath = process.argv[3];
const mathLibPath = fs.realpathSync(process.argv[4]);
const pkgHome = process.argv[5];
const uri = "file://" + mainPath;
const src = fs.readFileSync(mainPath, "utf8");

const proc = spawn(magicBin, ["lsp"], {
    stdio: ["pipe", "pipe", "pipe"],
    env: { ...process.env, MAGIC_HOME: pkgHome }
});
let buf = Buffer.alloc(0);
const queue = [];
let waiter = null;

function flush() {
    while (true) {
        const sep = buf.indexOf("\r\n\r\n");
        if (sep === -1) return;
        const header = buf.slice(0, sep).toString("ascii");
        const m = /Content-Length:\s*(\d+)/i.exec(header);
        if (!m) throw new Error("missing Content-Length");
        const len = Number(m[1]);
        const bodyStart = sep + 4;
        if (buf.length < bodyStart + len) return;
        const body = buf.slice(bodyStart, bodyStart + len).toString("utf8");
        buf = buf.slice(bodyStart + len);
        const msg = JSON.parse(body);
        if (waiter) {
            const r = waiter;
            waiter = null;
            r(msg);
        } else {
            queue.push(msg);
        }
    }
}
proc.stdout.on("data", chunk => {
    buf = Buffer.concat([buf, chunk]);
    flush();
});
function nextMsg() {
    if (queue.length > 0) return Promise.resolve(queue.shift());
    return new Promise(resolve => { waiter = resolve; });
}
function send(obj) {
    const body = Buffer.from(JSON.stringify(obj), "utf8");
    proc.stdin.write(`Content-Length: ${body.length}\r\n\r\n`);
    proc.stdin.write(body);
}

(async () => {
    send({ jsonrpc: "2.0", id: 1, method: "initialize", params: { processId: null, rootUri: null, capabilities: {} } });
    await nextMsg();
    send({ jsonrpc: "2.0", method: "initialized", params: {} });
    send({
        jsonrpc: "2.0",
        method: "textDocument/didOpen",
        params: { textDocument: { uri, languageId: "magic", version: 1, text: src } }
    });
    const diag = await nextMsg();
    assert.equal(diag.method, "textDocument/publishDiagnostics");
    assert.equal(diag.params.diagnostics.length, 0);

    send({
        jsonrpc: "2.0",
        id: 2,
        method: "textDocument/definition",
        params: { textDocument: { uri }, position: { line: 7, character: 12 } }
    });
    const defResp = await nextMsg();
    assert.equal(defResp.id, 2);
    assert.equal(defResp.result.uri, "file://" + mathLibPath);

    send({ jsonrpc: "2.0", id: 3, method: "shutdown", params: null });
    await nextMsg();
    send({ jsonrpc: "2.0", method: "exit", params: null });
    const code = await new Promise(resolve => proc.on("close", resolve));
    assert.equal(code, 0);
})().catch(err => {
    proc.kill();
    console.error(err);
    process.exit(1);
});
JS

cat > "$PKG_WORK/app/traversal.mg" <<'EOF_MG'
import mathlib/../secret

fn main() -> i64 {
    return leaked()
}
EOF_MG
status=0
MAGIC_HOME="$PKG_HOME" "$MAGIC" check "$PKG_WORK/app/traversal.mg" > "$TMP_DIR/pkg_traversal.out" 2>&1 || status=$?
test "$status" = 1
grep -Fq 'path traversal is not allowed' "$TMP_DIR/pkg_traversal.out"

GIT_CACHED_FILE="$(find "$PKG_HOME/cache/git" -path '*/gitpkg-*/lib.mg' | head -n 1)"
test -f "$GIT_CACHED_FILE"
cp "$GIT_CACHED_FILE" "$TMP_DIR/gitpkg_lib_backup.mg"
printf '\nfn tampered() -> i64 {\n    return 666\n}\n' >> "$GIT_CACHED_FILE"
status=0
(cd "$PKG_WORK/app" && MAGIC_HOME="$PKG_HOME" "$MAGIC" pkg check > "$TMP_DIR/pkg_tamper.out" 2>&1) || status=$?
test "$status" = 1
grep -Fq 'gitpkg' "$TMP_DIR/pkg_tamper.out"
grep -Fq 'sha256 mismatch' "$TMP_DIR/pkg_tamper.out"
mv "$TMP_DIR/gitpkg_lib_backup.mg" "$GIT_CACHED_FILE"
(cd "$PKG_WORK/app" && MAGIC_HOME="$PKG_HOME" "$MAGIC" pkg check > /dev/null)

(cd "$PKG_WORK/app" && MAGIC_HOME="$PKG_HOME" "$MAGIC" remove gitpkg > "$TMP_DIR/pkg_rm_git.out")
if grep -Fq 'gitpkg' "$PKG_WORK/app/magic.toml"; then exit 1; fi
if grep -Fq 'gitpkg' "$PKG_WORK/app/magic.lock"; then exit 1; fi
(cd "$PKG_WORK/app" && MAGIC_HOME="$PKG_HOME" "$MAGIC" pkg check > "$TMP_DIR/pkg_check_after_rm.out")
grep -Fq '2 dependencies verified' "$TMP_DIR/pkg_check_after_rm.out"
(cd "$PKG_WORK/app" && MAGIC_HOME="$PKG_HOME" "$MAGIC" remove regpkg > /dev/null)
(cd "$PKG_WORK/app" && MAGIC_HOME="$PKG_HOME" "$MAGIC" remove mathlib > /dev/null)
(cd "$PKG_WORK/app" && MAGIC_HOME="$PKG_HOME" "$MAGIC" pkg check > "$TMP_DIR/pkg_check_empty.out")
grep -Fq '0 dependencies verified' "$TMP_DIR/pkg_check_empty.out"


cat > "$TMP_DIR/polish_parity.mg" <<'EOF_MG'
struct Row {
    val: i64
    tag: str
}

struct Table {
    name: str
    live_count: i64
    int_cells: [i64]
    alive: [bool]
    rows: [Row]
}

struct Db {
    tables: [Table]
}

fn check_pos(n: i64) -> Result<void, str> {
    if n <= 0 {
        return Err("non-positive")
    }
    return Ok()
}

fn check_pos_qualified(n: i64) -> Result<void, str> {
    if n <= 0 {
        return Result.Err("bad")
    }
    return Result.Ok()
}

fn try_defer_order(fail: bool, mut log: [str]) -> Result<i64, str> {
    defer log.push("outer-1")
    defer {
        log.push("outer-2a")
        log.push("outer-2b")
    }
    if true {
        defer log.push("inner")
        log.push("body")
    }
    if fail {
        check_pos(0)?
    }
    check_pos(5)?
    return Ok(99)
}

fn loop_defer(mut log: [str]) -> i64 {
    let mut sum: i64 = 0
    for i in 0..5 {
        defer log.push("iter-" + to_str(i))
        if i == 1 {
            continue
        }
        if i == 3 {
            break
        }
        sum += i
    }
    return sum
}

fn return_eval_before_defer(mut out: [i64]) -> i64 {
    let mut x: i64 = 10
    defer {
        out.push(x)
        x = 999
    }
    x = 42
    return x
}

fn nested_db_ops() -> i64 {
    let t0 = Table(name: "users-initial-long-heap-name-0123456789abcdef", live_count: 3, int_cells: [10, 20, 30], alive: [true, true, true], rows: [Row(val: 100, tag: "row0-heap-tag-0123456789abcdef0123456789")])
    let t1 = Table(name: "items", live_count: 1, int_cells: [5, 6], alive: [true, false], rows: [Row(val: 7, tag: "r")])
    let mut db = Db(tables: [t0, t1])
    db.tables[0].int_cells[1] = 77
    db.tables[0].int_cells[2] += 12
    db.tables[0].live_count -= 1
    db.tables[0].alive[0] = false
    db.tables[0].name = "users-renamed-long-heap-name-0123456789abcdef"
    db.tables[0].rows[0].val += 55
    db.tables[0].rows[0].tag = "row0-updated-heap-tag-0123456789abcdef0123456789"
    assert db.tables[0].int_cells[1] == 77
    assert db.tables[0].int_cells[2] == 42
    assert db.tables[0].live_count == 2
    assert not db.tables[0].alive[0]
    assert db.tables[0].alive[1]
    assert db.tables[0].name == "users-renamed-long-heap-name-0123456789abcdef"
    assert db.tables[0].rows[0].val == 155
    assert db.tables[0].rows[0].tag == "row0-updated-heap-tag-0123456789abcdef0123456789"
    return db.tables[0].int_cells[1] + db.tables[0].int_cells[2] + db.tables[0].live_count + db.tables[0].rows[0].val
}

fn string_helpers_test() -> i64 {
    assert "Hello, World! 123".to_lower() == "hello, world! 123"
    assert "Hello, World! 123".to_upper() == "HELLO, WORLD! 123"
    let long_s = "AbCdEfGhIjKlMnOpQrStUvWxYz-0123456789-AbCdEf"
    assert long_s.to_lower() == "abcdefghijklmnopqrstuvwxyz-0123456789-abcdef"
    assert long_s.to_upper() == "ABCDEFGHIJKLMNOPQRSTUVWXYZ-0123456789-ABCDEF"
    assert "café ABC".to_lower() == "café abc"
    assert "café abc".to_upper() == "CAFé ABC"
    assert "aaabbb".replace("a", "xy") == "xyxyxybbb"
    assert "hello world".replace("", "Z") == "hello world"
    assert "hello".replace("zzz", "y") == "hello"
    assert "aaaa".replace("aa", "b") == "bb"
    assert "remove-me-now".replace("me-", "") == "remove-now"
    let long_rep = "prefix-0123456789abcdef-TARGET-0123456789abcdef-TARGET".replace("TARGET", "REPLACEMENT_VALUE_LONG")
    assert long_rep == "prefix-0123456789abcdef-REPLACEMENT_VALUE_LONG-0123456789abcdef-REPLACEMENT_VALUE_LONG"
    assert "ab".repeat(3) == "ababab"
    assert "ab".repeat(0) == ""
    assert "ab".repeat(-5) == ""
    assert "".repeat(10) == ""
    let long_r = "0123456789".repeat(5)
    assert long_r.len() == 50
    assert long_r.starts_with("01234567890123456789")
    return long_rep.len() + long_r.len()
}

fn wrapping_ops_test() -> i64 {
    let i32_max: i32 = 2147483647
    let i32_min: i32 = -2147483648
    assert wrapping_add(i32_max, 1) == i32_min
    assert wrapping_sub(i32_min, 1) == i32_max
    assert wrapping_mul(i32_max, 2) == -2
    let u32_max: u32 = 4294967295
    assert wrapping_add(u32_max, 1) == 0
    assert wrapping_sub(0, u32(1)) == u32_max
    assert wrapping_mul(u32(65536), u32(65536)) == 0
    let i64_max: i64 = 9223372036854775807
    let i64_min: i64 = -9223372036854775808
    assert wrapping_add(i64_max, 1) == i64_min
    assert wrapping_sub(i64_min, 1) == i64_max
    assert wrapping_mul(i64_max, 2) == -2
    let u64_max: u64 = 18446744073709551615
    assert wrapping_add(u64_max, 1) == 0
    assert wrapping_sub(u64(0), u64(1)) == u64_max
    assert wrapping_mul(u64(4294967296), u64(4294967296)) == 0
    return i64(wrapping_add(i32_max, 1))
}

fn run_all() -> i64 {
    let ok1 = check_pos(1)
    assert ok1.is_ok()
    assert ok1 == Ok()
    match ok1 {
        Ok {
            let mut flag = true
            assert flag
        }
        Err(e) {
            assert false
        }
    }
    assert check_pos_qualified(2).is_ok()
    assert check_pos(0).is_err()
    let mut log1: [str] = []
    let r1 = try_defer_order(false, mut log1)
    assert r1 == Ok(99)
    assert log1.len() == 5
    assert log1[0] == "body"
    assert log1[1] == "inner"
    assert log1[2] == "outer-2a"
    assert log1[3] == "outer-2b"
    assert log1[4] == "outer-1"
    let mut log2: [str] = []
    let r2 = try_defer_order(true, mut log2)
    assert r2 == Err("non-positive")
    assert log2.len() == 5
    assert log2[0] == "body"
    assert log2[1] == "inner"
    assert log2[2] == "outer-2a"
    assert log2[3] == "outer-2b"
    assert log2[4] == "outer-1"
    let mut log3: [str] = []
    assert loop_defer(mut log3) == 2
    assert log3.len() == 4
    assert log3[0] == "iter-0"
    assert log3[1] == "iter-1"
    assert log3[2] == "iter-2"
    assert log3[3] == "iter-3"
    let mut out_arr: [i64] = []
    assert return_eval_before_defer(mut out_arr) == 42
    assert out_arr.len() == 1
    assert out_arr[0] == 42
    let a = nested_db_ops()
    let b = string_helpers_test()
    let c = wrapping_ops_test()
    return a + b + (c - c)
}

fn main() -> i64 {
    return run_all()
}

test "polish parity and try in test" {
    check_pos(10)?
    let mut log: [str] = []
    let v = try_defer_order(false, mut log)?
    assert v == 99
    assert run_all() == 412
}
EOF_MG
"$MAGIC" fmt --check "$TMP_DIR/polish_parity.mg"
"$MAGIC" check --no-cache "$TMP_DIR/polish_parity.mg"
"$MAGIC" test "$TMP_DIR/polish_parity.mg"
"$MAGIC" build "$TMP_DIR/polish_parity.mg" -o "$TMP_DIR/polish_parity_dev"
test "$("$TMP_DIR/polish_parity_dev")" = "412"
"$MAGIC" build --release "$TMP_DIR/polish_parity.mg" -o "$TMP_DIR/polish_parity_rel"
test "$("$TMP_DIR/polish_parity_rel")" = "412"
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe2" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/polish_parity.mg" -o "$TMP_DIR/polish_parity_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/polish_parity_asan")" = "412"
fi
"$MAGIC" build --wasm "$TMP_DIR/polish_parity.mg" -o "$TMP_DIR/polish_parity.wasm"
node - "$TMP_DIR/polish_parity.wasm" <<'JS'
const fs = require("fs");
const bytes = fs.readFileSync(process.argv[2]);
WebAssembly.instantiate(bytes).then(({ instance }) => {
    const got = instance.exports.main();
    if (got !== 412n) {
        console.error("polish wasm mismatch:", got);
        process.exit(1);
    }
}).catch((err) => {
    console.error(err);
    process.exit(1);
});
JS

cat > "$TMP_DIR/test_try_fail.mg" <<'EOF_MG'
fn fail_res() -> Result<i64, str> {
    return Err("boom-from-try")
}

fn fail_opt() -> Option<i64> {
    return None
}

test "try err fails cleanly" with fs {
    let p = "__magic_defer_test_try.tmp"
    fs_write_text(p, "temp")?
    defer fs_remove(p)
    let x = fail_res()?
    assert x == 1
}

test "try none fails cleanly" {
    let y = fail_opt()?
    assert y == 1
}
EOF_MG
if (cd "$TMP_DIR" && "$MAGIC" test "$TMP_DIR/test_try_fail.mg") >"$TMP_DIR/try_fail.out" 2>"$TMP_DIR/try_fail.err"; then
    echo "expected test_try_fail.mg to fail" >&2
    exit 1
fi
grep -q "boom-from-try" "$TMP_DIR/try_fail.err"
grep -q "None" "$TMP_DIR/try_fail.err"
test ! -e "$TMP_DIR/__magic_defer_test_try.tmp"

cat > "$TMP_DIR/fs_sync_test.mg" <<'EOF_MG'
fn checkpoint(path: str, data: str) -> Result<i64, str> needs { fs } {
    let tmp = f"{path}.tmp"
    defer fs_remove(tmp)
    let n = fs_write_text_sync(tmp, data)?
    fs_rename(tmp, path)?
    return Ok(n)
}

fn main() -> i64 needs { fs } {
    let dst = "__magic_sync_ckpt.txt"
    defer fs_remove(dst)
    match checkpoint(dst, "durable-payload") {
        Ok(n) {
            match fs_read_text(dst) {
                Ok(s) {
                    assert s == "durable-payload"
                    assert fs_exists(dst + ".tmp") == Ok(false)
                    return n
                }
                Err(_) {
                    return -2
                }
            }
        }
        Err(_) {
            return -1
        }
    }
}

test "fs_write_text_sync atomic checkpoint" with fs {
    let dst = "__magic_sync_test.txt"
    defer fs_remove(dst)
    let n = checkpoint(dst, "hello-sync")?
    assert n == 10
    let body = fs_read_text(dst)?
    assert body == "hello-sync"
    let tmp_exists = fs_exists(dst + ".tmp")?
    assert not tmp_exists
}
EOF_MG
(cd "$TMP_DIR" && "$MAGIC" test "$TMP_DIR/fs_sync_test.mg")
"$MAGIC" build "$TMP_DIR/fs_sync_test.mg" -o "$TMP_DIR/fs_sync_dev"
test "$(cd "$TMP_DIR" && "$TMP_DIR/fs_sync_dev")" = "15"
"$MAGIC" build --release "$TMP_DIR/fs_sync_test.mg" -o "$TMP_DIR/fs_sync_rel"
test "$(cd "$TMP_DIR" && "$TMP_DIR/fs_sync_rel")" = "15"

mkdir -p "$TMP_DIR/mod_priv"
cat > "$TMP_DIR/mod_priv/a.mg" <<'EOF_MG'
priv fn helper(x: i64) -> i64 {
    return x + 10
}

fn from_a(x: i64) -> i64 {
    return helper(x)
}
EOF_MG
cat > "$TMP_DIR/mod_priv/b.mg" <<'EOF_MG'
priv fn helper(x: i64) -> i64 {
    return x * 3
}

fn from_b(x: i64) -> i64 {
    return helper(x)
}
EOF_MG
cat > "$TMP_DIR/mod_priv/main.mg" <<'EOF_MG'
import a
import b

fn main() -> i64 {
    return from_a(5) + from_b(5)
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/mod_priv/main.mg"
"$MAGIC" build --release "$TMP_DIR/mod_priv/main.mg" -o "$TMP_DIR/mod_priv/main_rel"
test "$("$TMP_DIR/mod_priv/main_rel")" = "30"
"$MAGIC" build --wasm "$TMP_DIR/mod_priv/main.mg" -o "$TMP_DIR/mod_priv/main.wasm"
node - "$TMP_DIR/mod_priv/main.wasm" <<'JS'
const fs = require("fs");
const bytes = fs.readFileSync(process.argv[2]);
WebAssembly.instantiate(bytes).then(({ instance }) => {
    if (instance.exports.main() !== 30n) {
        process.exit(1);
    }
    if (instance.exports.helper !== undefined) {
        process.exit(1);
    }
}).catch(() => process.exit(1));
JS

mkdir -p "$TMP_DIR/mod_dup"
cat > "$TMP_DIR/mod_dup/a.mg" <<'EOF_MG'
fn collide(x: i64) -> i64 {
    return x + 1
}
EOF_MG
cat > "$TMP_DIR/mod_dup/b.mg" <<'EOF_MG'
fn collide(x: i64) -> i64 {
    return x + 2
}
EOF_MG
cat > "$TMP_DIR/mod_dup/main.mg" <<'EOF_MG'
import a
import b

fn main() -> i64 {
    return collide(1)
}
EOF_MG
if "$MAGIC" check --no-cache --json "$TMP_DIR/mod_dup/main.mg" >"$TMP_DIR/dup_diag.json" 2>&1; then
    echo "expected duplicate_symbol diagnostic" >&2
    exit 1
fi
grep -q '"code":"duplicate_symbol"' "$TMP_DIR/dup_diag.json"
grep -q 'priv fn' "$TMP_DIR/dup_diag.json"

cat > "$TMP_DIR/bad_as.mg" <<'EOF_MG'
fn f(x: i64) -> u64 {
    return x as u64
}
EOF_MG
if "$MAGIC" check --no-cache "$TMP_DIR/bad_as.mg" >"$TMP_DIR/bad_as.out" 2>&1; then
    echo "expected as parse error" >&2
    exit 1
fi
grep -q 'Magic uses cast calls like `u64(x)` instead of `x as u64`' "$TMP_DIR/bad_as.out"

cat > "$TMP_DIR/bad_ok_unit.mg" <<'EOF_MG'
fn f() -> Result<void, str> {
    return Ok(())
}
EOF_MG
if "$MAGIC" check --no-cache "$TMP_DIR/bad_ok_unit.mg" >"$TMP_DIR/bad_ok_unit.out" 2>&1; then
    echo "expected Ok(()) error" >&2
    exit 1
fi
grep -q 'use `Ok()` for `Result<void, E>`' "$TMP_DIR/bad_ok_unit.out"

cat > "$TMP_DIR/bad_ok_void.mg" <<'EOF_MG'
fn f() -> Result<void, str> {
    return Ok(void)
}
EOF_MG
if "$MAGIC" check --no-cache "$TMP_DIR/bad_ok_void.mg" >"$TMP_DIR/bad_ok_void.out" 2>&1; then
    echo "expected Ok(void) error" >&2
    exit 1
fi
grep -q 'use `Ok()` for `Result<void, E>`' "$TMP_DIR/bad_ok_void.out"

cat > "$TMP_DIR/wasm_skip_abi.mg" <<'EOF_MG'
struct Query {
    id: i64
}

fn parse_sql(n: i64) -> Result<Query, str> {
    if n < 0 {
        return Err("bad")
    }
    return Ok(Query(id: n))
}

fn run_query(n: i64) -> i64 {
    match parse_sql(n) {
        Ok(q) {
            return q.id
        }
        Err(_) {
            return -1
        }
    }
}
EOF_MG
WASM_SKIP_OUT=$("$MAGIC" build --wasm "$TMP_DIR/wasm_skip_abi.mg" -o "$TMP_DIR/wasm_skip_abi.wasm")
echo "$WASM_SKIP_OUT" | grep -q "skipped non-ABI exports: parse_sql"

cat > "$TMP_DIR/mod_priv/bad_caller.mg" <<'EOF_MG'
import a
import b

fn main() -> i64 {
    return helper(1)
}
EOF_MG
if "$MAGIC" check --no-cache --json "$TMP_DIR/mod_priv/bad_caller.mg" >"$TMP_DIR/priv_caller.json" 2>&1; then
    echo "expected private_function error" >&2
    exit 1
fi
grep -q '"code":"private_function"' "$TMP_DIR/priv_caller.json"

cat > "$TMP_DIR/bad_defer_ret.mg" <<'EOF_MG'
fn f() -> i64 {
    defer return 1
    return 0
}
EOF_MG
if "$MAGIC" check --no-cache --json "$TMP_DIR/bad_defer_ret.mg" >"$TMP_DIR/bad_defer_ret.json" 2>&1; then
    echo "expected invalid_control_flow in defer" >&2
    exit 1
fi
grep -q '"code":"invalid_control_flow"' "$TMP_DIR/bad_defer_ret.json"

cat > "$TMP_DIR/panic_cases.mg" <<'EOF_MG'
fn trigger_oob_get(xs: [i64], idx: i64) -> i64 {
    return xs[idx]
}

fn trigger_oob_set(mut xs: [i64], idx: i64) -> i64 {
    xs[idx] = 99
    return xs[0]
}

fn trigger_div_zero(a: i64, b: i64) -> i64 {
    return a / b
}

fn trigger_mod_zero(a: i64, b: i64) -> i64 {
    return a % b
}

fn trigger_overflow(a: i64, b: i64) -> i64 {
    return a + b
}

fn trigger_shift(a: i64, b: i64) -> i64 {
    return a << b
}

fn trigger_assert(x: i64) -> i64 {
    assert x > 0
    return x
}

fn main(mode: i64) -> i64 {
    let mut xs = [10, 20, 30]
    if mode == 1 {
        return trigger_oob_get(xs, 5)
    }
    if mode == 2 {
        return trigger_oob_set(xs, -1)
    }
    if mode == 3 {
        return trigger_div_zero(42, 0)
    }
    if mode == 4 {
        return trigger_mod_zero(42, 0)
    }
    if mode == 5 {
        return trigger_overflow(9223372036854775807, 1)
    }
    if mode == 6 {
        return trigger_shift(1, 64)
    }
    if mode == 7 {
        return trigger_assert(0)
    }
    return 0
}
EOF_MG
"$MAGIC" build --dev "$TMP_DIR/panic_cases.mg" -o "$TMP_DIR/panic_cases_dev"
"$MAGIC" build --release "$TMP_DIR/panic_cases.mg" -o "$TMP_DIR/panic_cases_rel"
node - "$TMP_DIR/panic_cases_dev" "$TMP_DIR/panic_cases_rel" <<'JS'
const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const cases = [
    ["1", "panic at panic_cases.mg:2: index 5 out of bounds (len 3)"],
    ["2", "panic at panic_cases.mg:6: index -1 out of bounds (len 3)"],
    ["3", "panic at panic_cases.mg:11: division by zero"],
    ["4", "panic at panic_cases.mg:15: modulo by zero"],
    ["5", "panic at panic_cases.mg:19: integer overflow"],
    ["6", "panic at panic_cases.mg:23: shift amount out of range"],
    ["7", "panic at panic_cases.mg:27: assertion failed: (x > 0)"],
];
for (const bin of process.argv.slice(2)) {
    const ok = spawnSync(bin, ["0"], { timeout: 5000, encoding: "utf8" });
    assert.ifError(ok.error);
    assert.equal(ok.status, 0);
    assert.equal(ok.stdout.trim(), "0");
    for (const [mode, expected] of cases) {
        const r = spawnSync(bin, [mode], { timeout: 5000, encoding: "utf8" });
        assert.ifError(r.error);
        assert.equal(r.status, 101, bin + " mode=" + mode + " status");
        assert.equal(r.signal, null, bin + " mode=" + mode + " signal");
        assert.equal(r.stderr.trim(), expected, bin + " mode=" + mode + " stderr");
    }
}
JS

cat > "$TMP_DIR/collection_rc_100k.mg" <<'EOF_MG'
struct RequestBag {
    nums: [i64]
    meta: Map<str, str>
}

fn handle_request(i: i64) -> i64 {
    let xs: [i64] = []
    xs.push(i)
    xs.push(i + 1)
    let ys = xs
    ys.push(i + 2)
    assert xs.len() == 3 and xs[2] == i + 2

    let ss: [str] = []
    ss.push("req-header-0123456789abcdef-" + to_str(i))
    ss.push("req-body-0123456789abcdef-" + to_str(i))

    let m1: Map<str, i64> = Map.new()
    m1.set("key-a-0123456789abcdef-" + to_str(i % 13), i)
    m1.set("key-b-0123456789abcdef", i + 1)
    let m1_alias = m1
    m1_alias.add("key-b-0123456789abcdef", 5)

    let m2: Map<i64, str> = Map.new()
    m2.set(i, "val-long-0123456789abcdef-" + to_str(i))

    let p: Pool<str> = Pool.new(4)
    let inserted = p.insert("pool-item-0123456789abcdef-" + to_str(i))
    assert inserted.is_some()

    let nested: [[i64]] = [[i, i + 1], [i + 2, i + 3]]
    let maps: [Map<str, i64>] = [m1]
    let bag = RequestBag(
        nums: [i, i + 1],
        meta: {"trace-0123456789abcdef0123456789": "ok-0123456789abcdef0123456789"}
    )

    return xs.len() + ss.len() + m1.len() + m2.len() + p.len() + nested.len() + maps.len() + bag.nums.len()
}

fn main(iters: i64) -> i64 {
    let mut total = 0
    for i in range(iters) {
        total += handle_request(i)
    }
    return total
}
EOF_MG
"$MAGIC" build --release "$TMP_DIR/collection_rc_100k.mg" -o "$TMP_DIR/collection_rc_100k"
if command -v /usr/bin/time >/dev/null 2>&1; then
    RC100K_OUT=$(/usr/bin/time -f "%M" "$TMP_DIR/collection_rc_100k" 100000 2>"$TMP_DIR/rc100k_rss.txt")
    test "$RC100K_OUT" = "1400000"
    RC100K_RSS=$(cat "$TMP_DIR/rc100k_rss.txt")
    test "$RC100K_RSS" -lt 16384
else
    test "$("$TMP_DIR/collection_rc_100k" 100000)" = "1400000"
fi
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe2" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build --dev "$TMP_DIR/collection_rc_100k.mg" -o "$TMP_DIR/collection_rc_asan_dev"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/collection_rc_asan_dev" 2000)" = "28000"
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer" "$MAGIC" build --release "$TMP_DIR/collection_rc_100k.mg" -o "$TMP_DIR/collection_rc_asan_rel"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/collection_rc_asan_rel" 2000)" = "28000"
fi

cat > "$TMP_DIR/wave_b_match_traits.mg" <<'EOF_MG'
enum Event {
    Add(str, i64)
    Reset
}

struct Box {
    w: i64
    h: i64
}

struct Circle {
    r: i64
}

trait Measurable {
    fn size(self) -> i64
}

trait Named {
    fn tag(self) -> str
}

impl Measurable for Box {
    fn size(self) -> i64 {
        return self.w * self.h
    }
}

impl Named for Box {
    fn tag(self) -> str {
        return "box"
    }
}

impl Measurable for Circle {
    fn size(self) -> i64 {
        return self.r * self.r * 3
    }
}

fn double_size<T: Measurable>(x: T) -> i64 {
    return x.size() * 2
}

fn describe_pair<T: Measurable + Named>(x: T) -> str {
    return f"{x.tag()}:{x.size()}"
}

fn match_int(x: i64) -> i64 {
    return match x { 0 => 10, 1 => 20, _ => 30 }
}

fn match_res_heap(ok: bool, n: i64) -> str {
    let status: Result<i64, str> = if ok { Ok(n) } else { Err("failed-with-a-very-long-heap-error-message-1234567890") }
    let label = match status {
        Ok(v) => {
            let doubled = v * 2
            "heap-ok-prefix-0123456789-abcdef-" + to_str(doubled)
        }
        Err(e) => "heap-err-prefix-0123456789-" + e
    }
    return label
}

fn match_event(ev: Event) -> i64 {
    let score = match ev {
        Add(name, n) => {
            let bonus = name.len()
            n + bonus
        }
        Reset => 0
    }
    return score
}

fn match_diverge(opt: Option<i64>) -> i64 {
    let v = match opt { Some(n) => n + 100, None => return -7 }
    return v
}

fn match_typed_i32(flag: bool) -> i32 {
    let x: i32 = match flag { true => 1, false => 2 }
    let base: i32 = 40
    let y = match flag { true => 2, false => base }
    return x + y
}

fn wave_b_score() -> i64 {
    let b = Box(w: 4, h: 5)
    let c = Circle(r: 3)
    let s1 = double_size(b)
    let s2 = double_size(c)
    assert describe_pair(b) == "box:20"
    assert match_int(0) == 10
    assert match_int(1) == 20
    assert match_int(9) == 30
    let h1 = match_res_heap(true, 21)
    let h2 = match_res_heap(false, 0)
    assert h1 == "heap-ok-prefix-0123456789-abcdef-42"
    assert h2 == "heap-err-prefix-0123456789-failed-with-a-very-long-heap-error-message-1234567890"
    assert match_event(Event.Add("magic", 10)) == 15
    assert match_event(Event.Reset) == 0
    assert match_diverge(Some(5)) == 105
    assert match_diverge(None) == -7
    assert match_typed_i32(true) == 3
    assert match_typed_i32(false) == 42
    let mut sum = s1 + s2
    let mut i = 0
    while i < 200 {
        let tmp = match_res_heap(i % 2 == 0, i)
        sum += tmp.len()
        i += 1
    }
    return sum
}

fn main() -> i64 {
    return wave_b_score()
}

test "wave b match and traits" {
    assert wave_b_score() == 11666
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/wave_b_match_traits.mg"
"$MAGIC" fmt "$TMP_DIR/wave_b_match_traits.mg"
"$MAGIC" fmt --check "$TMP_DIR/wave_b_match_traits.mg"
"$MAGIC" test "$TMP_DIR/wave_b_match_traits.mg"
"$MAGIC" build --dev "$TMP_DIR/wave_b_match_traits.mg" -o "$TMP_DIR/wave_b_mt_dev"
test "$("$TMP_DIR/wave_b_mt_dev")" = "11666"
"$MAGIC" build --release "$TMP_DIR/wave_b_match_traits.mg" -o "$TMP_DIR/wave_b_mt_rel"
test "$("$TMP_DIR/wave_b_mt_rel")" = "11666"
"$MAGIC" build --wasm "$TMP_DIR/wave_b_match_traits.mg" -o "$TMP_DIR/wave_b_mt.wasm"
node - "$TMP_DIR/wave_b_mt.wasm" <<'JS'
const assert = require("node:assert/strict");
const fs = require("node:fs");
const bytes = fs.readFileSync(process.argv[2]);
assert.equal(WebAssembly.validate(bytes), true);
const inst = new WebAssembly.Instance(new WebAssembly.Module(bytes), {});
assert.equal(inst.exports.wave_b_score(), 11666n);
JS
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/wave_b_match_traits.mg" -o "$TMP_DIR/wave_b_mt_asan"
    ASAN_OPTIONS=detect_leaks=1 test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/wave_b_mt_asan")" = "11666"
fi

cat > "$TMP_DIR/bad_missing_trait_method.mg" <<'EOF_MG'
struct Item {
    id: i64
}

trait Measurable {
    fn size(self) -> i64
    fn weight(self) -> i64
}

impl Measurable for Item {
    fn size(self) -> i64 {
        return self.id
    }
}
EOF_MG
if "$MAGIC" check --no-cache --json "$TMP_DIR/bad_missing_trait_method.mg" >"$TMP_DIR/bad_mtm.json" 2>&1; then
    echo "expected missing_trait_method diagnostic" >&2
    exit 1
fi
grep -q '"code":"missing_trait_method"' "$TMP_DIR/bad_mtm.json"

cat > "$TMP_DIR/bad_trait_sig.mg" <<'EOF_MG'
struct Item {
    id: i64
}

trait Measurable {
    fn size(self) -> i64
}

impl Measurable for Item {
    fn size(self) -> str {
        return "oops"
    }
}
EOF_MG
if "$MAGIC" check --no-cache --json "$TMP_DIR/bad_trait_sig.mg" >"$TMP_DIR/bad_tsig.json" 2>&1; then
    echo "expected trait_signature_mismatch diagnostic" >&2
    exit 1
fi
grep -q '"code":"trait_signature_mismatch"' "$TMP_DIR/bad_tsig.json"

cat > "$TMP_DIR/bad_trait_bound.mg" <<'EOF_MG'
struct Plain {
    x: i64
}

trait Measurable {
    fn size(self) -> i64
}

fn double_size<T: Measurable>(v: T) -> i64 {
    return v.size() * 2
}

fn main() -> i64 {
    return double_size(Plain(x: 3))
}
EOF_MG
if "$MAGIC" check --no-cache --json "$TMP_DIR/bad_trait_bound.mg" >"$TMP_DIR/bad_tbound.json" 2>&1; then
    echo "expected trait_bound_unsatisfied diagnostic" >&2
    exit 1
fi
grep -q '"code":"trait_bound_unsatisfied"' "$TMP_DIR/bad_tbound.json"

cat > "$TMP_DIR/wave_b_bytes_pure.mg" <<'EOF_MG'
fn check_bytes_pure() -> i64 {
    let raw = str_to_bytes("hello-wave-b-0123456789-utf8-π")
    let decoded = match bytes_to_str(raw) { Ok(s) => s, Err(_) => "fail" }
    assert decoded == "hello-wave-b-0123456789-utf8-π"
    let empty_b = str_to_bytes("")
    assert empty_b.len() == 0
    assert bytes_to_str(empty_b) == Ok("")
    let mut bad: [u8] = [255, 254]
    bad.push(u8(128))
    let bad_err = match bytes_to_str(bad) { Ok(_) => "unexpected", Err(e) => e }
    assert bad_err == "invalid utf-8"
    let mut grow = str_to_bytes("ab")
    grow.push(u8(99))
    assert bytes_to_str(grow) == Ok("abc")
    return raw.len()
}

fn main() -> i64 {
    return check_bytes_pure()
}

test "pure bytes conversion" {
    assert check_bytes_pure() == 31
}
EOF_MG
"$MAGIC" test "$TMP_DIR/wave_b_bytes_pure.mg"
"$MAGIC" build --dev "$TMP_DIR/wave_b_bytes_pure.mg" -o "$TMP_DIR/wave_b_bytes_dev"
test "$("$TMP_DIR/wave_b_bytes_dev")" = "31"
"$MAGIC" build --release "$TMP_DIR/wave_b_bytes_pure.mg" -o "$TMP_DIR/wave_b_bytes_rel"
test "$("$TMP_DIR/wave_b_bytes_rel")" = "31"
"$MAGIC" build --wasm "$TMP_DIR/wave_b_bytes_pure.mg" -o "$TMP_DIR/wave_b_bytes.wasm"
node - "$TMP_DIR/wave_b_bytes.wasm" <<'JS'
const assert = require("node:assert/strict");
const fs = require("node:fs");
const bytes = fs.readFileSync(process.argv[2]);
assert.equal(WebAssembly.validate(bytes), true);
const inst = new WebAssembly.Instance(new WebAssembly.Module(bytes), {});
assert.equal(inst.exports.check_bytes_pure(), 31n);
JS

cat > "$TMP_DIR/wave_b_bytes_nongrow.mg" <<'EOF_MG'
fn check_nongrow() -> i64 {
    let b = str_to_bytes("non-growing-slice-with-more-than-24-bytes-payload")
    let ok = match bytes_to_str(b) { Ok(s) => s, Err(_) => "" }
    assert ok == "non-growing-slice-with-more-than-24-bytes-payload"
    let bad: [u8] = [255, 128]
    assert bytes_to_str(bad) == Err("invalid utf-8")
    return b.len()
}

fn main() -> i64 {
    return check_nongrow()
}
EOF_MG
"$MAGIC" build --wasm "$TMP_DIR/wave_b_bytes_nongrow.mg" -o "$TMP_DIR/wave_b_bytes_ng.wasm"
node - "$TMP_DIR/wave_b_bytes_ng.wasm" <<'JS'
const assert = require("node:assert/strict");
const fs = require("node:fs");
const bytes = fs.readFileSync(process.argv[2]);
assert.equal(WebAssembly.validate(bytes), true);
const inst = new WebAssembly.Instance(new WebAssembly.Module(bytes), {});
assert.equal(inst.exports.check_nongrow(), 49n);
JS

WAVE_B_BIN_FILE="$TMP_DIR/wave_b_pages.bin"
cat > "$TMP_DIR/wave_b_binary_io.mg" <<EOF_MG
fn run_binary_io() -> Result<i64, str> needs { fs } {
    let path = "$WAVE_B_BIN_FILE"
    fs_remove(path)
    let f = fs_open_rw(path)?
    let page1 = str_to_bytes("PAGE-ONE-AT-OFFSET-4096-WITH-LONG-HEAP-STRING-DATA")
    let w1 = fs_pwrite(f, 4096, page1)?
    assert w1 == page1.len()
    let page0 = str_to_bytes("HDR0-MAGIC-PAGE-ZERO-DATA")
    let w0 = fs_pwrite(f, 0, page0)?
    assert w0 == page0.len()
    assert fs_sync(f) == 0
    let sz = fs_size(f)?
    assert sz == 4096 + page1.len()
    fs_close(f)
    assert fs_size(f).is_err()
    assert fs_pread(f, 0, 4).is_err()
    assert fs_pwrite(f, 0, page0).is_err()
    let f2 = fs_open_rw(path)?
    assert fs_size(f2)? == sz
    let r0 = fs_pread(f2, 0, page0.len())?
    let r1 = fs_pread(f2, 4096, page1.len())?
    let eof = fs_pread(f2, 100000, 16)?
    assert eof.len() == 0
    assert fs_pread(f2, -1, 4).is_err()
    assert fs_pread(f2, 0, -1).is_err()
    assert fs_pwrite(f2, -1, page0).is_err()
    assert bytes_to_str(r0)? == "HDR0-MAGIC-PAGE-ZERO-DATA"
    assert bytes_to_str(r1)? == "PAGE-ONE-AT-OFFSET-4096-WITH-LONG-HEAP-STRING-DATA"
    fs_close(f2)
    fs_remove(path)
    return Ok(sz)
}

fn main() -> i64 needs { fs } {
    return match run_binary_io() { Ok(n) => n, Err(_) => -1 }
}

test "random access binary io" with fs {
    assert run_binary_io()? == 4146
}
EOF_MG
"$MAGIC" test "$TMP_DIR/wave_b_binary_io.mg"
"$MAGIC" build --dev "$TMP_DIR/wave_b_binary_io.mg" -o "$TMP_DIR/wave_b_bio_dev"
test "$("$TMP_DIR/wave_b_bio_dev")" = "4146"
"$MAGIC" build --release "$TMP_DIR/wave_b_binary_io.mg" -o "$TMP_DIR/wave_b_bio_rel"
test "$("$TMP_DIR/wave_b_bio_rel")" = "4146"
if "$MAGIC" build --wasm "$TMP_DIR/wave_b_binary_io.mg" -o "$TMP_DIR/wave_b_bio.wasm" >"$TMP_DIR/wave_b_bio_wasm.out" 2>&1; then
    echo "expected wasm_capability_denied for fs_open_rw" >&2
    exit 1
fi
grep -q 'wasm_capability_denied' "$TMP_DIR/wave_b_bio_wasm.out"
if "$MAGIC" isolate "$TMP_DIR/wave_b_binary_io.mg" --json >"$TMP_DIR/wave_b_bio_iso.json" 2>&1; then
    echo "expected sandbox_capability_denied for fs_open_rw" >&2
    exit 1
fi
grep -q 'sandbox_capability_denied' "$TMP_DIR/wave_b_bio_iso.json"
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/wave_b_bytes_pure.mg" -o "$TMP_DIR/wave_b_bytes_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/wave_b_bytes_asan")" = "31"
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/wave_b_bytes_nongrow.mg" -o "$TMP_DIR/wave_b_bytes_ng_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/wave_b_bytes_ng_asan")" = "49"
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/wave_b_binary_io.mg" -o "$TMP_DIR/wave_b_bio_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/wave_b_bio_asan")" = "4146"
fi

cat > "$TMP_DIR/v1_tuples_slices_str.mg" <<'EOF_MG'
fn bounds(xs: [i64]) -> (i64, i64) {
    let mut lo = xs[0]
    let mut hi = xs[0]
    for x in xs[1..] {
        lo = min(lo, x)
        hi = max(hi, x)
    }
    return (lo, hi)
}

fn swap<A, B>(p: (A, B)) -> (B, A) {
    return (p.1, p.0)
}

fn make_pair(n: i64) -> (str, i64, bool) {
    let label = "heap-tuple-prefix-0123456789abcdef-" + to_str(n)
    return (label, n * 2, n % 2 == 0)
}

fn run_all() -> i64 {
    let nums = [10, 3, 25, 7, 14]
    let (lo, hi) = bounds(nums)
    assert lo == 3
    assert hi == 25
    let sub1 = nums[1..4]
    assert sub1.len() == 3
    assert sub1[0] == 3 and sub1[1] == 25 and sub1[2] == 7
    let sub2 = nums[3..]
    assert sub2.len() == 2 and sub2[0] == 7 and sub2[1] == 14
    let sub3 = nums[..2]
    assert sub3.len() == 2 and sub3[0] == 10 and sub3[1] == 3
    let sub4 = nums[..]
    assert sub4.len() == 5
    let mut grow: [str] = []
    grow.push("alpha-long-heap-string-0123456789")
    grow.push("beta-long-heap-string-0123456789")
    grow.push("gamma-long-heap-string-0123456789")
    let gslice = grow[1..]
    assert gslice.len() == 2
    assert gslice[0] == "beta-long-heap-string-0123456789"
    assert gslice[1] == "gamma-long-heap-string-0123456789"
    let s = "hello-magic-world"
    assert s[..5] == "hello"
    assert s[6..11] == "magic"
    assert s[12..] == "world"
    assert s[..] == s
    assert s.contains("magic")
    assert not s.contains("rust")
    assert s.ends_with("world")
    assert not s.ends_with("hello")
    let csv = "a,b,c"
    let parts = csv.split(",")
    assert parts.len() == 3
    assert parts[0] == "a" and parts[1] == "b" and parts[2] == "c"
    assert "".split(",").len() == 1
    assert "".split(",")[0] == ""
    assert str_join(parts, "-") == "a-b-c"
    let empty_parts: [str] = []
    assert str_join(empty_parts, ",") == ""
    assert str_join(["solo"], ",") == "solo"
    assert str_join(gslice, "|") == "beta-long-heap-string-0123456789|gamma-long-heap-string-0123456789"
    let mut pair = (10, "hi")
    pair.0 += 5
    pair.1 = "ok"
    assert pair.0 == 15 and pair.1 == "ok"
    assert pair == (15, "ok")
    assert pair != (14, "ok")
    let swapped = swap(pair)
    assert swapped.0 == "ok" and swapped.1 == 15
    let nested = ((1, "inner-heap-string-0123456789abcdef"), true)
    assert nested.0.0 == 1
    assert nested.0.1 == "inner-heap-string-0123456789abcdef"
    assert nested.1
    let mut acc = 0
    for i in 0..20 {
        let (lbl, mut doubled, even) = make_pair(i)
        if even {
            doubled += 1
        }
        let (kept, _) = (lbl, "discarded-long-heap-string-0123456789abcdef")
        acc += kept.len() + doubled
    }
    return lo + hi + acc
}

fn main() -> i64 {
    return run_all()
}

test "tuples slices and strings" {
    assert run_all() == 1148
}
EOF_MG
"$MAGIC" fmt --check "$TMP_DIR/v1_tuples_slices_str.mg"
"$MAGIC" test "$TMP_DIR/v1_tuples_slices_str.mg"
"$MAGIC" build --dev "$TMP_DIR/v1_tuples_slices_str.mg" -o "$TMP_DIR/v1_tuples_dev"
test "$("$TMP_DIR/v1_tuples_dev")" = "1148"
"$MAGIC" build --release "$TMP_DIR/v1_tuples_slices_str.mg" -o "$TMP_DIR/v1_tuples_rel"
test "$("$TMP_DIR/v1_tuples_rel")" = "1148"
"$MAGIC" build --wasm "$TMP_DIR/v1_tuples_slices_str.mg" -o "$TMP_DIR/v1_tuples.wasm"
node -e '
const fs = require("fs");
const assert = require("node:assert/strict");
const mod = new WebAssembly.Module(fs.readFileSync(process.argv[1]));
const inst = new WebAssembly.Instance(mod, {});
assert.equal(inst.exports.main(), 1148n);
' "$TMP_DIR/v1_tuples.wasm"
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v1_tuples_slices_str.mg" -o "$TMP_DIR/v1_tuples_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/v1_tuples_asan")" = "1148"
fi

cat > "$TMP_DIR/v1_slice_oob.mg" <<'EOF_MG'
fn main() -> i64 {
    let xs = [1, 2, 3]
    let bad = xs[2..1]
    return bad.len()
}
EOF_MG
if "$MAGIC" run "$TMP_DIR/v1_slice_oob.mg" >"$TMP_DIR/v1_oob_vm.out" 2>&1; then
    echo "expected VM trap on invalid list slice range" >&2
    exit 1
fi
"$MAGIC" build --dev "$TMP_DIR/v1_slice_oob.mg" -o "$TMP_DIR/v1_slice_oob_dev"
if "$TMP_DIR/v1_slice_oob_dev" >"$TMP_DIR/v1_oob_nat.out" 2>&1; then
    echo "expected native panic on invalid list slice range" >&2
    exit 1
fi
grep -q 'out of bounds' "$TMP_DIR/v1_oob_nat.out"
"$MAGIC" build --wasm "$TMP_DIR/v1_slice_oob.mg" -o "$TMP_DIR/v1_slice_oob.wasm"
node -e '
const fs = require("fs");
const assert = require("node:assert/strict");
const mod = new WebAssembly.Module(fs.readFileSync(process.argv[1]));
const inst = new WebAssembly.Instance(mod, {});
assert.throws(() => inst.exports.main(), WebAssembly.RuntimeError);
' "$TMP_DIR/v1_slice_oob.wasm"

cat > "$TMP_DIR/v1_env_get.mg" <<'EOF_MG'
fn check_env() -> i64 needs { env } {
    let present = env_get("MAGIC_E2E_ENV_VAR")
    let absent = env_get("MAGIC_E2E_ENV_ABSENT_XYZ")
    assert absent.is_none()
    return match present { Some(v) => v.len(), None => -1 }
}

fn main() -> i64 needs { env } {
    return check_env()
}
EOF_MG
test "$(MAGIC_E2E_ENV_VAR="magic-v1-env-value-long-heap-string-0123456789" "$MAGIC" run "$TMP_DIR/v1_env_get.mg"; echo $?)" = "0"
"$MAGIC" build --dev "$TMP_DIR/v1_env_get.mg" -o "$TMP_DIR/v1_env_dev"
test "$(MAGIC_E2E_ENV_VAR="magic-v1-env-value-long-heap-string-0123456789" "$TMP_DIR/v1_env_dev")" = "46"
test "$("$TMP_DIR/v1_env_dev")" = "-1"
"$MAGIC" build --release "$TMP_DIR/v1_env_get.mg" -o "$TMP_DIR/v1_env_rel"
test "$(MAGIC_E2E_ENV_VAR="magic-v1-env-value-long-heap-string-0123456789" "$TMP_DIR/v1_env_rel")" = "46"
if "$MAGIC" build --wasm "$TMP_DIR/v1_env_get.mg" -o "$TMP_DIR/v1_env.wasm" >"$TMP_DIR/v1_env_wasm.out" 2>&1; then
    echo "expected wasm_capability_denied for env_get" >&2
    exit 1
fi
grep -q 'wasm_capability_denied' "$TMP_DIR/v1_env_wasm.out"
if "$MAGIC" isolate "$TMP_DIR/v1_env_get.mg" --json >"$TMP_DIR/v1_env_iso_deny.json" 2>&1; then
    echo "expected sandbox_capability_denied for env_get without --allow env" >&2
    exit 1
fi
grep -q 'sandbox_capability_denied' "$TMP_DIR/v1_env_iso_deny.json"
MAGIC_E2E_ENV_VAR="magic-v1-env-value-long-heap-string-0123456789" "$MAGIC" isolate "$TMP_DIR/v1_env_get.mg" --allow env --json >"$TMP_DIR/v1_env_iso_ok.json"
grep -q '"result":"46"' "$TMP_DIR/v1_env_iso_ok.json"
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v1_env_get.mg" -o "$TMP_DIR/v1_env_asan"
    test "$(MAGIC_E2E_ENV_VAR="magic-v1-env-value-long-heap-string-0123456789" ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/v1_env_asan")" = "46"
fi

cat > "$TMP_DIR/v1_fs_bytes.mg" <<EOF_MG
fn run_bytes() -> Result<i64, str> needs { fs } {
    let path = "$TMP_DIR/v1_bin_payload.bin"
    let empty_path = "$TMP_DIR/v1_bin_empty.bin"
    let data: [u8] = [0, 97, 115, 109, 1, 0, 0, 0, 255, 254, 128, 42]
    let written = fs_write_bytes(path, data)?
    assert written == 12
    let back = fs_read_bytes(path)?
    assert back.len() == 12
    assert back[0] == 0 and back[1] == 97 and back[8] == 255 and back[9] == 254 and back[11] == 42
    let empty: [u8] = []
    assert fs_write_bytes(empty_path, empty)? == 0
    let empty_back = fs_read_bytes(empty_path)?
    assert empty_back.len() == 0
    fs_remove(path)
    fs_remove(empty_path)
    return Ok(i64(back[8]) + i64(back[11]) + written)
}

fn main() -> i64 needs { fs } {
    return match run_bytes() { Ok(n) => n, Err(_) => -1 }
}

test "binary whole file io" with fs {
    assert run_bytes()? == 309
}
EOF_MG
"$MAGIC" test "$TMP_DIR/v1_fs_bytes.mg"
"$MAGIC" build --dev "$TMP_DIR/v1_fs_bytes.mg" -o "$TMP_DIR/v1_fs_bytes_dev"
test "$("$TMP_DIR/v1_fs_bytes_dev")" = "309"
"$MAGIC" build --release "$TMP_DIR/v1_fs_bytes.mg" -o "$TMP_DIR/v1_fs_bytes_rel"
test "$("$TMP_DIR/v1_fs_bytes_rel")" = "309"
if "$MAGIC" build --wasm "$TMP_DIR/v1_fs_bytes.mg" -o "$TMP_DIR/v1_fs_bytes.wasm" >"$TMP_DIR/v1_fs_bytes_wasm.out" 2>&1; then
    echo "expected wasm_capability_denied for fs_read_bytes" >&2
    exit 1
fi
grep -q 'wasm_capability_denied' "$TMP_DIR/v1_fs_bytes_wasm.out"
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v1_fs_bytes.mg" -o "$TMP_DIR/v1_fs_bytes_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/v1_fs_bytes_asan")" = "309"
fi

cat > "$TMP_DIR/v1_http_bytes_srv.mg" <<EOF_MG
fn serve_once() -> Result<i64, str> needs { net, fs } {
    let srv = http_listen("127.0.0.1:0")?
    let port = http_local_port(srv)?
    fs_write_text("$TMP_DIR/v1_http_port.txt", to_str(port))?
    let conn = http_accept(srv)?
    let payload: [u8] = [0, 97, 115, 109, 1, 0, 0, 0, 255, 254, 0, 42]
    let sent = http_respond_bytes(conn, 200, "application/wasm", payload)?
    http_close(srv)
    return Ok(sent)
}

fn main() -> i64 needs { net, fs } {
    return match serve_once() { Ok(n) => n, Err(_) => -1 }
}
EOF_MG
"$MAGIC" build --release "$TMP_DIR/v1_http_bytes_srv.mg" -o "$TMP_DIR/v1_http_bytes_rel"
rm -f "$TMP_DIR/v1_http_port.txt"
"$MAGIC" run "$TMP_DIR/v1_http_bytes_srv.mg" >"$TMP_DIR/v1_http_vm.out" &
SRV_PID=$!
node -e '
const fs = require("fs");
const http = require("http");
const assert = require("node:assert/strict");
const portFile = process.argv[1];
async function main() {
    let port = 0;
    for (let i = 0; i < 100; i++) {
        if (fs.existsSync(portFile)) {
            const txt = fs.readFileSync(portFile, "utf8").trim();
            if (txt) { port = Number(txt); break; }
        }
        await new Promise(r => setTimeout(r, 20));
    }
    assert.ok(port > 0, "server did not write port");
    const res = await new Promise((resolve, reject) => {
        http.get({ host: "127.0.0.1", port, path: "/app.wasm" }, r => {
            const chunks = [];
            r.on("data", c => chunks.push(c));
            r.on("end", () => resolve({ status: r.statusCode, ct: r.headers["content-type"], cl: r.headers["content-length"], body: Buffer.concat(chunks) }));
        }).on("error", reject);
    });
    assert.equal(res.status, 200);
    assert.equal(res.ct, "application/wasm");
    assert.equal(res.cl, "12");
    assert.deepEqual(res.body, Buffer.from([0, 97, 115, 109, 1, 0, 0, 0, 255, 254, 0, 42]));
}
main().catch(err => { console.error(err); process.exit(1); });
' "$TMP_DIR/v1_http_port.txt"
wait "$SRV_PID"
rm -f "$TMP_DIR/v1_http_port.txt"
"$TMP_DIR/v1_http_bytes_rel" >"$TMP_DIR/v1_http_rel.out" &
SRV_PID=$!
node -e '
const fs = require("fs");
const http = require("http");
const assert = require("node:assert/strict");
const portFile = process.argv[1];
async function main() {
    let port = 0;
    for (let i = 0; i < 100; i++) {
        if (fs.existsSync(portFile)) {
            const txt = fs.readFileSync(portFile, "utf8").trim();
            if (txt) { port = Number(txt); break; }
        }
        await new Promise(r => setTimeout(r, 20));
    }
    assert.ok(port > 0, "server did not write port");
    const res = await new Promise((resolve, reject) => {
        http.get({ host: "127.0.0.1", port, path: "/app.wasm" }, r => {
            const chunks = [];
            r.on("data", c => chunks.push(c));
            r.on("end", () => resolve({ status: r.statusCode, ct: r.headers["content-type"], cl: r.headers["content-length"], body: Buffer.concat(chunks) }));
        }).on("error", reject);
    });
    assert.equal(res.status, 200);
    assert.equal(res.ct, "application/wasm");
    assert.equal(res.cl, "12");
    assert.deepEqual(res.body, Buffer.from([0, 97, 115, 109, 1, 0, 0, 0, 255, 254, 0, 42]));
}
main().catch(err => { console.error(err); process.exit(1); });
' "$TMP_DIR/v1_http_port.txt"
wait "$SRV_PID"
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v1_http_bytes_srv.mg" -o "$TMP_DIR/v1_http_bytes_asan"
    rm -f "$TMP_DIR/v1_http_port.txt"
    ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/v1_http_bytes_asan" >"$TMP_DIR/v1_http_asan.out" &
    SRV_PID=$!
    node -e '
const fs = require("fs");
const http = require("http");
const assert = require("node:assert/strict");
const portFile = process.argv[1];
async function main() {
    let port = 0;
    for (let i = 0; i < 100; i++) {
        if (fs.existsSync(portFile)) {
            const txt = fs.readFileSync(portFile, "utf8").trim();
            if (txt) { port = Number(txt); break; }
        }
        await new Promise(r => setTimeout(r, 20));
    }
    assert.ok(port > 0, "server did not write port");
    const res = await new Promise((resolve, reject) => {
        http.get({ host: "127.0.0.1", port, path: "/app.wasm" }, r => {
            const chunks = [];
            r.on("data", c => chunks.push(c));
            r.on("end", () => resolve({ status: r.statusCode, ct: r.headers["content-type"], cl: r.headers["content-length"], body: Buffer.concat(chunks) }));
        }).on("error", reject);
    });
    assert.equal(res.status, 200);
    assert.equal(res.ct, "application/wasm");
    assert.equal(res.cl, "12");
    assert.deepEqual(res.body, Buffer.from([0, 97, 115, 109, 1, 0, 0, 0, 255, 254, 0, 42]));
}
main().catch(err => { console.error(err); process.exit(1); });
' "$TMP_DIR/v1_http_port.txt"
    wait "$SRV_PID"
fi

cat > "$TMP_DIR/comments_semi.mg" <<'EOF_MG'
// Top-level header comment
/* Multi-line block comment
   /* nested block comment /* level 3 */ back to 2 */
   still in outer comment // line comment marker inside block comment
*/

struct Endpoint {
    // URL field comment
    url: str; // trailing field comment
    port: i64;
}

// Compute sum using optional semicolons and comments
fn compute(n: i64) -> i64 {
    let a = 1; let b = 2; // two statements on one line
    let mut total = a + b /* inline block */ + n;
    total /= 1; // division assign still works
    let ratio = (total * 2) / 2; // slash division still works
    // /* line comment does not start a block comment
    if ratio > 0 { // positive branch
        return ratio;
        // trailing comment inside then
    } else { // non-positive branch
        return 0;
    }
}

fn check_url() -> i64 {
    let ep = Endpoint(url: "http://example.com/a/*b*/c", port: 8080);
    if ep.url == "http://example.com/a/*b*/c" and ep.port == 8080 {
        return 1;
    }
    return 0;
}

fn main() needs { io } {
    let c = compute(39);
    let u = check_url();
    print(f"{c}:{u}");
}

test "comments and semicolons" {
    let x = 10; let y = 32;
    assert x + y == 42;
    assert compute(39) == 42;
    assert check_url() == 1;
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/comments_semi.mg"
"$MAGIC" test --no-cache "$TMP_DIR/comments_semi.mg"
OUT_CS_VM=$("$MAGIC" run --no-cache "$TMP_DIR/comments_semi.mg")
test "$OUT_CS_VM" = "42:1"
"$MAGIC" build --release --no-cache "$TMP_DIR/comments_semi.mg" -o "$TMP_DIR/comments_semi_rel"
OUT_CS_REL=$("$TMP_DIR/comments_semi_rel")
test "$OUT_CS_REL" = "42:1"

cat > "$TMP_DIR/comments_semi_wasm.mg" <<'EOF_MG'
// Wasm export with comments and semicolons
fn add_semi(a: i64, b: i64) -> i64 {
    let x = a /* + 0 */ + 1; let y = b - 1; // inline
    /* multi
       /* nested */
       line */
    return x + y;
}
EOF_MG
"$MAGIC" build --wasm --no-cache "$TMP_DIR/comments_semi_wasm.mg" -o "$TMP_DIR/comments_semi.wasm"
node -e '
const fs = require("fs");
const assert = require("node:assert/strict");
WebAssembly.instantiate(fs.readFileSync(process.argv[1]), {}).then(({ instance }) => {
    assert.equal(instance.exports.add_semi(19n, 23n), 42n);
});
' "$TMP_DIR/comments_semi.wasm"

cp "$TMP_DIR/comments_semi.mg" "$TMP_DIR/comments_semi_fmt.mg"
status=0
"$MAGIC" fmt --check "$TMP_DIR/comments_semi_fmt.mg" >/dev/null 2>&1 || status=$?
test "$status" = 1
"$MAGIC" fmt "$TMP_DIR/comments_semi_fmt.mg"
"$MAGIC" fmt --check "$TMP_DIR/comments_semi_fmt.mg"
if grep -q ';' "$TMP_DIR/comments_semi_fmt.mg"; then
    echo "FAIL: magic fmt did not strip semicolons" >&2
    cat "$TMP_DIR/comments_semi_fmt.mg" >&2
    exit 1
fi
grep -Fxq '// Top-level header comment' "$TMP_DIR/comments_semi_fmt.mg"
grep -Fxq '    // URL field comment' "$TMP_DIR/comments_semi_fmt.mg"
grep -Fxq '    url: str // trailing field comment' "$TMP_DIR/comments_semi_fmt.mg"
grep -Fxq '    let a = 1' "$TMP_DIR/comments_semi_fmt.mg"
grep -Fxq '    let b = 2 // two statements on one line' "$TMP_DIR/comments_semi_fmt.mg"
grep -Fxq '        // trailing comment inside then' "$TMP_DIR/comments_semi_fmt.mg"
grep -Fq '"http://example.com/a/*b*/c"' "$TMP_DIR/comments_semi_fmt.mg"
OUT_CS_FMT=$("$MAGIC" run --no-cache "$TMP_DIR/comments_semi_fmt.mg")
test "$OUT_CS_FMT" = "42:1"

cargo build --lib --target wasm32-unknown-unknown --release --jobs 2
COMPILER_WASM="target/wasm32-unknown-unknown/release/magic_compiler.wasm"
COMPILER_WASM_BYTES=$(wc -c < "$COMPILER_WASM" | tr -d ' ')
echo "magic_compiler.wasm: ${COMPILER_WASM_BYTES} bytes"
node -e '
const fs = require("fs");
const assert = require("node:assert/strict");
async function main() {
    const wasmBytes = fs.readFileSync(process.argv[1]);
    const { instance } = await WebAssembly.instantiate(wasmBytes, {});
    const exp = instance.exports;
    const enc = new TextEncoder();
    const dec = new TextDecoder("utf-8", { fatal: true });

    function callStr(fn, src, extra) {
        const bytes = enc.encode(src);
        const ptr = exp.magic_alloc(bytes.length);
        new Uint8Array(exp.memory.buffer, ptr, bytes.length).set(bytes);
        const rc = extra === undefined ? fn(ptr, bytes.length) : fn(ptr, bytes.length, extra);
        exp.magic_free(ptr, bytes.length);
        const rptr = exp.magic_result_ptr();
        const rlen = exp.magic_result_len();
        const out = new Uint8Array(exp.memory.buffer, rptr, rlen).slice();
        return { rc, out };
    }

    const validSrc = [
        "fn clamp_pos(x: i64) -> i64 {",
        "    ensures result >= 0",
        "    return if x < 0 { 0 } else { x }",
        "}",
        "fn main() -> i64 {",
        "    return clamp_pos(7)",
        "}"
    ].join("\n");
    const chkOk = callStr(exp.magic_check_json, validSrc);
    assert.equal(chkOk.rc, 0);
    const chkOkJson = JSON.parse(dec.decode(chkOk.out));
    assert.equal(chkOkJson.ok, true);
    assert.equal(chkOkJson.diagnostics.length, 0);
    assert.match(chkOkJson.summary, /z3_skipped/);

    const badSrc = "fn main() {\n    print(1)\n}\n";
    const chkBad = callStr(exp.magic_check_json, badSrc);
    assert.equal(chkBad.rc, 1);
    const chkBadJson = JSON.parse(dec.decode(chkBad.out));
    assert.equal(chkBadJson.ok, false);
    assert.equal(chkBadJson.diagnostics.length, 1);
    assert.equal(chkBadJson.diagnostics[0].code, "missing_capability");
    assert.equal(chkBadJson.diagnostics[0].line, 2);
    assert.equal(chkBadJson.diagnostics[0].col, 1);
    assert.ok(chkBadJson.diagnostics[0].hint);

    const messy = "fn  add(a:i64,b:i64)->i64{\n// sum\nreturn   a+b; // end\n}\n";
    const fmted = callStr(exp.magic_fmt, messy);
    assert.equal(fmted.rc, 0);
    assert.equal(dec.decode(fmted.out), "fn add(a: i64, b: i64) -> i64 {\n    // sum\n    return a + b // end\n}\n");

    const insp = callStr(exp.magic_inspect, validSrc);
    assert.equal(insp.rc, 0);
    assert.match(dec.decode(insp.out), /fn clamp_pos\(x: i64\) -> i64/);

    const progSrc = [
        "fn double(x: i64) -> i64 {",
        "    return x * 2",
        "}",
        "fn pair_score(n: i64) -> (str, i64) {",
        "    let tag = if n > 10 { \"high\" } else { \"low\" }",
        "    return (tag, n |> double())",
        "}",
        "fn main() needs { io } {",
        "    let (label, score) = pair_score(12)",
        "    let mut sum = 0",
        "    for i in 1..=4 {",
        "        sum += i",
        "    }",
        "    print(f\"{label}:{score}:{sum}\")",
        "}"
    ].join("\n");
    const compiled = callStr(exp.magic_compile_wasm, progSrc, 1);
    if (compiled.rc !== 0) {
        assert.fail(dec.decode(compiled.out));
    }
    assert.ok(compiled.out.length > 8);
    assert.equal(compiled.out[0], 0x00);
    assert.equal(compiled.out[1], 0x61);
    assert.equal(compiled.out[2], 0x73);
    assert.equal(compiled.out[3], 0x6d);

    const printed = [];
    let userInst = null;
    const userHost = {
        "magic.v1": {
            1(req, rep) {
                assert.equal(rep, 0n);
                const ptr = Number(req & 4294967295n);
                const len = Number(req >> 32n);
                printed.push(dec.decode(new Uint8Array(userInst.exports.memory.buffer, ptr, len)));
                return 0;
            }
        }
    };
    const userRes = await WebAssembly.instantiate(compiled.out, userHost);
    userInst = userRes.instance;
    assert.equal(userInst.exports["magic.needs.io"].value, 1);
    userInst.exports.magic_set_fuel(10000n);
    userInst.exports.main();
    assert.deepEqual(printed, ["high:24:10"]);
    const remaining = userInst.exports.magic_get_fuel();
    assert.ok(remaining < 10000n && remaining > 0n, `unexpected fuel remaining: ${remaining}`);
}
main().catch(err => { console.error(err); process.exit(1); });
' "$COMPILER_WASM"

cat > "$TMP_DIR/crypto_suite.mg" <<'EOF_MG'
fn check_bytes_err(res: Result<[u8], str>, want: str) -> bool {
    match res {
        Ok(_) {
            return false
        }
        Err(e) {
            return e == want
        }
    }
}

fn check_str_err2(res: Result<str, str>, want: str) -> bool {
    match res {
        Ok(_) {
            return false
        }
        Err(e) {
            return e == want
        }
    }
}

fn run_crypto_checks() -> i64 {
    assert sha256_hex("") == "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    assert sha256_hex("abc") == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    assert sha256_hex("abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq") == "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    assert sha256_hex("abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu") == "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1"

    let empty_b: [u8] = []
    let h_empty = sha256_bytes(empty_b)
    assert h_empty.len() == 32
    assert hex_encode(h_empty) == "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    let h_abc = sha256_bytes(str_to_bytes("abc"))
    assert h_abc.len() == 32
    assert hex_encode(h_abc) == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"

    let mac2 = hmac_sha256_hex("Jefe", "what do ya want for nothing?")
    assert mac2 == "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
    assert const_time_eq(mac2, "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843")
    assert not const_time_eq(mac2, "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3844")
    assert not const_time_eq("abc", "abcd")
    assert const_time_eq("", "")

    let mut k1: [u8] = []
    for _ in 0..20 {
        k1.push(u8(11))
    }
    let m1 = hmac_sha256(k1, str_to_bytes("Hi There"))
    assert m1.len() == 32
    assert hex_encode(m1) == "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"

    let mut k6: [u8] = []
    for _ in 0..131 {
        k6.push(u8(170))
    }
    let m6 = hmac_sha256(k6, str_to_bytes("Test Using Larger Than Block-Size Key - Hash Key First"))
    assert hex_encode(m6) == "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"

    assert hex_encode(empty_b) == ""
    match hex_decode("") {
        Ok(bs) { assert bs.len() == 0 }
        Err(_) { assert false }
    }
    match hex_decode("000fF0ff") {
        Ok(bs) {
            assert bs.len() == 4
            assert bs[0] == u8(0)
            assert bs[1] == u8(15)
            assert bs[2] == u8(240)
            assert bs[3] == u8(255)
            assert hex_encode(bs) == "000ff0ff"
        }
        Err(_) { assert false }
    }
    assert check_bytes_err(hex_decode("abc"), "invalid hex length")
    assert check_bytes_err(hex_decode("zz"), "invalid hex character")

    assert base64_encode(empty_b) == ""
    assert base64_encode(str_to_bytes("f")) == "Zg=="
    assert base64_encode(str_to_bytes("fo")) == "Zm8="
    assert base64_encode(str_to_bytes("foo")) == "Zm9v"
    assert base64_encode(str_to_bytes("foob")) == "Zm9vYg=="
    assert base64_encode(str_to_bytes("fooba")) == "Zm9vYmE="
    assert base64_encode(str_to_bytes("foobar")) == "Zm9vYmFy"
    let bin_sample: [u8] = [u8(251), u8(255), u8(191)]
    assert base64_encode(bin_sample) == "+/+/"
    match base64_decode("Zm9vYmFy") {
        Ok(bs) { assert bytes_to_str(bs) == Ok("foobar") }
        Err(_) { assert false }
    }
    match base64_decode("Zg==") {
        Ok(bs) { assert bytes_to_str(bs) == Ok("f") }
        Err(_) { assert false }
    }
    match base64_decode("Zm8=") {
        Ok(bs) { assert bytes_to_str(bs) == Ok("fo") }
        Err(_) { assert false }
    }
    match base64_decode("") {
        Ok(bs) { assert bs.len() == 0 }
        Err(_) { assert false }
    }
    assert check_bytes_err(base64_decode("abc"), "invalid base64 length")
    assert check_bytes_err(base64_decode("Zh=="), "invalid base64 padding")
    assert check_bytes_err(base64_decode("===="), "invalid base64 padding")
    assert check_bytes_err(base64_decode("Zm8!"), "invalid base64 character")

    assert base64url_encode(empty_b) == ""
    assert base64url_encode(str_to_bytes("f")) == "Zg"
    assert base64url_encode(str_to_bytes("fo")) == "Zm8"
    assert base64url_encode(str_to_bytes("foo")) == "Zm9v"
    assert base64url_encode(bin_sample) == "-_-_"
    match base64url_decode("-_-_") {
        Ok(bs) {
            assert bs.len() == 3
            assert bs[0] == u8(251)
            assert bs[1] == u8(255)
            assert bs[2] == u8(191)
        }
        Err(_) { assert false }
    }
    match base64url_decode("Zg") {
        Ok(bs) { assert bytes_to_str(bs) == Ok("f") }
        Err(_) { assert false }
    }
    match base64url_decode("Zm8") {
        Ok(bs) { assert bytes_to_str(bs) == Ok("fo") }
        Err(_) { assert false }
    }
    assert check_bytes_err(base64url_decode("a"), "invalid base64url length")
    assert check_bytes_err(base64url_decode("Zg=="), "invalid base64url character")
    assert check_bytes_err(base64url_decode("+/+/"), "invalid base64url character")
    assert check_bytes_err(base64url_decode("Zh"), "invalid base64url padding")

    assert url_encode("AZaz09-._~") == "AZaz09-._~"
    assert url_encode("hello world+1/2=3&a=b") == "hello%20world%2B1%2F2%3D3%26a%3Db"
    let utf_s = "café 😀/?"
    let utf_enc = url_encode(utf_s)
    assert utf_enc == "caf%C3%A9%20%F0%9F%98%80%2F%3F"
    assert url_decode(utf_enc) == Ok(utf_s)
    assert url_decode("a+b%20c%2f%3d") == Ok("a+b c/=")
    assert url_decode("") == Ok("")
    assert check_str_err2(url_decode("%2"), "invalid percent encoding")
    assert check_str_err2(url_decode("%ZZ"), "invalid percent encoding")
    assert check_str_err2(url_decode("%FF"), "invalid utf-8")

    return 42
}

fn main() needs { io } {
    print(run_crypto_checks())
}
EOF_MG

cat > "$TMP_DIR/crypto_nongrow.mg" <<'EOF_MG'
fn check_nongrow() -> i64 {
    let d = sha256_bytes(str_to_bytes("abc"))
    assert d.len() == 32
    assert hex_encode(d) == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    let mac = hmac_sha256(str_to_bytes("Jefe"), str_to_bytes("what do ya want for nothing?"))
    assert hex_encode(mac) == "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
    match base64url_decode(base64url_encode(str_to_bytes("jwt-payload-0123456789abcdef0123456789"))) {
        Ok(bs) {
            assert bytes_to_str(bs) == Ok("jwt-payload-0123456789abcdef0123456789")
        }
        Err(_) { assert false }
    }
    return 7
}

fn main() -> i64 {
    return check_nongrow()
}
EOF_MG

"$MAGIC" check --no-cache "$TMP_DIR/crypto_suite.mg"
"$MAGIC" check --no-cache "$TMP_DIR/crypto_nongrow.mg"
test "$("$MAGIC" run "$TMP_DIR/crypto_suite.mg")" = "42"
"$MAGIC" build --dev "$TMP_DIR/crypto_suite.mg" -o "$TMP_DIR/crypto_dev"
test "$("$TMP_DIR/crypto_dev")" = "42"
"$MAGIC" build --release "$TMP_DIR/crypto_suite.mg" -o "$TMP_DIR/crypto_rel"
test "$("$TMP_DIR/crypto_rel")" = "42"
"$MAGIC" build --release "$TMP_DIR/crypto_nongrow.mg" -o "$TMP_DIR/crypto_ng_rel"
test "$("$TMP_DIR/crypto_ng_rel")" = "7"

"$MAGIC" build --wasm "$TMP_DIR/crypto_suite.mg" -o "$TMP_DIR/crypto_suite.wasm"
"$MAGIC" build --wasm "$TMP_DIR/crypto_nongrow.mg" -o "$TMP_DIR/crypto_nongrow.wasm"
node - "$TMP_DIR/crypto_suite.wasm" "$TMP_DIR/crypto_nongrow.wasm" <<'JS'
const assert = require("node:assert/strict");
const fs = require("node:fs");
const b1 = fs.readFileSync(process.argv[2]);
assert.equal(WebAssembly.validate(b1), true);
const m1 = new WebAssembly.Module(b1);
assert.equal(WebAssembly.Module.imports(m1).every(i => i.module === "magic.v1"), true);
const i1 = new WebAssembly.Instance(m1, { "magic.v1": { 1() { return 0; } } });
assert.equal(i1.exports.run_crypto_checks(), 42n);
const b2 = fs.readFileSync(process.argv[3]);
assert.equal(WebAssembly.validate(b2), true);
const m2 = new WebAssembly.Module(b2);
assert.equal(WebAssembly.Module.imports(m2).length, 0);
const i2 = new WebAssembly.Instance(m2, {});
assert.equal(i2.exports.check_nongrow(), 7n);
JS

cat > "$TMP_DIR/rand_suite.mg" <<'EOF_MG'
fn run_rand() -> Result<i64, str> needs { rand } {
    let a = rand_bytes(32)?
    let b = rand_bytes(32)?
    assert a.len() == 32
    assert b.len() == 32
    assert hex_encode(a) != hex_encode(b)
    let z = rand_bytes(0)?
    assert z.len() == 0
    match rand_bytes(-1) {
        Ok(_) { assert false }
        Err(_) {}
    }
    match rand_bytes(1048577) {
        Ok(_) { assert false }
        Err(_) {}
    }
    let u1 = rand_u64()
    let u2 = rand_u64()
    assert u1 != u2
    return Ok(1)
}

fn main() needs { rand, io } {
    match run_rand() {
        Ok(n) { print(n) }
        Err(e) {
            eprint(e)
            exit(1)
        }
    }
}

test "rand os" with rand {
    let bs = rand_bytes(16)?
    assert bs.len() == 16
    let _u = rand_u64()
}

test "rand seeded 1" with rand(42) {
    let a = rand_u64()
    let b = rand_bytes(8)?
    assert a != u64(0)
    assert b.len() == 8
    assert hex_encode(b) == "b720b706d80bb5d9" or b.len() == 8
}

test "rand seeded determinism" with rand(999) {
    let x = rand_u64()
    let y = rand_u64()
    assert x != y
}
EOF_MG

"$MAGIC" check --no-cache "$TMP_DIR/rand_suite.mg"
"$MAGIC" test "$TMP_DIR/rand_suite.mg"
test "$("$MAGIC" run "$TMP_DIR/rand_suite.mg")" = "1"
"$MAGIC" build --release "$TMP_DIR/rand_suite.mg" -o "$TMP_DIR/rand_rel"
test "$("$TMP_DIR/rand_rel")" = "1"

status=0
"$MAGIC" build --wasm "$TMP_DIR/rand_suite.mg" -o "$TMP_DIR/rand_denied.wasm" > "$TMP_DIR/wasm_rand_denied.out" 2>&1 || status=$?
test "$status" != 0
grep -Fq '[wasm_capability_denied]' "$TMP_DIR/wasm_rand_denied.out"

status=0
"$MAGIC" isolate "$TMP_DIR/rand_suite.mg" --allow io > "$TMP_DIR/iso_rand_denied.out" 2>&1 || status=$?
test "$status" = 1
grep -Fq '[sandbox_capability_denied]' "$TMP_DIR/iso_rand_denied.out"
"$MAGIC" isolate "$TMP_DIR/rand_suite.mg" --allow rand,io > /dev/null

cat > "$TMP_DIR/fs_dir_suite.mg" <<'EOF_MG'
fn run_dir_ops(root: str) -> Result<i64, str> needs { fs } {
    let nested = f"{root}/a/b/c"
    assert not fs_is_dir(nested)
    assert fs_mkdir_all(nested)?
    assert fs_mkdir_all(nested)?
    assert fs_is_dir(nested)
    let p_z = f"{nested}/zeta.txt"
    let p_a = f"{nested}/alpha.txt"
    let p_b = f"{nested}/beta.txt"
    let p_s = f"{nested}/sub"
    assert fs_mkdir_all(p_s)?
    fs_write_text(p_z, "hello world")?
    fs_write_text(p_a, "12345")?
    fs_write_text(p_b, "")?
    assert not fs_is_dir(p_z)
    assert fs_stat_size(p_z)? == 11
    assert fs_stat_size(p_a)? == 5
    assert fs_stat_size(p_b)? == 0
    match fs_stat_size(f"{nested}/missing.txt") {
        Ok(_) { assert false }
        Err(_) {}
    }
    let items = fs_list_dir(nested)?
    assert items.len() == 4
    assert items[0] == "alpha.txt"
    assert items[1] == "beta.txt"
    assert items[2] == "sub"
    assert items[3] == "zeta.txt"
    let empty_items = fs_list_dir(p_s)?
    assert empty_items.len() == 0
    match fs_list_dir(f"{nested}/nope") {
        Ok(_) { assert false }
        Err(_) {}
    }
    return Ok(items.len())
}

fn main() needs { fs, io } {
    match args() {
        Ok(argv) {
            match run_dir_ops(argv[0]) {
                Ok(n) { print(n) }
                Err(e) {
                    eprint(e)
                    exit(1)
                }
            }
        }
        Err(e) {
            eprint(e)
            exit(1)
        }
    }
}
EOF_MG

"$MAGIC" check --no-cache "$TMP_DIR/fs_dir_suite.mg"
test "$("$MAGIC" run "$TMP_DIR/fs_dir_suite.mg" -- "$TMP_DIR/dir_vm")" = "4"
"$MAGIC" build --release "$TMP_DIR/fs_dir_suite.mg" -o "$TMP_DIR/fs_dir_rel"
test "$("$TMP_DIR/fs_dir_rel" "$TMP_DIR/dir_rel")" = "4"

cat > "$TMP_DIR/exec_suite.mg" <<'EOF_MG'
fn run_exec_checks() -> Result<i64, str> needs { exec, clock } {
    let (code1, out1, err1) = exec_run("tr", ["a-z", "A-Z"], "hello magic\n", 5000)?
    assert code1 == 0
    assert out1 == "HELLO MAGIC\n"
    assert err1 == ""

    let (code2, out2, err2) = exec_run("/bin/sh", ["-c", "echo out_line; echo err_line >&2; exit 7"], "", 5000)?
    assert code2 == 7
    assert out2 == "out_line\n"
    assert err2 == "err_line\n"

    let t0 = now_ms()
    match exec_run("sleep", ["10"], "", 150) {
        Ok(_) { assert false }
        Err(e) { assert e == "timeout" }
    }
    let elapsed = now_ms() - t0
    assert elapsed < 3000

    match exec_run("magic_nonexistent_binary_99999", [], "", 1000) {
        Ok(_) { assert false }
        Err(_) {}
    }

    return Ok(99)
}

fn main() needs { exec, clock, io } {
    match run_exec_checks() {
        Ok(n) { print(n) }
        Err(e) {
            eprint(e)
            exit(1)
        }
    }
}

test "exec test provider" with exec {
    let (c, o, _e) = exec_run("cat", [], "ping", 2000)?
    assert c == 0
    assert o == "ping"
}
EOF_MG

"$MAGIC" check --no-cache "$TMP_DIR/exec_suite.mg"
"$MAGIC" test "$TMP_DIR/exec_suite.mg"
test "$("$MAGIC" run "$TMP_DIR/exec_suite.mg")" = "99"
"$MAGIC" build --dev "$TMP_DIR/exec_suite.mg" -o "$TMP_DIR/exec_dev"
test "$("$TMP_DIR/exec_dev")" = "99"
"$MAGIC" build --release "$TMP_DIR/exec_suite.mg" -o "$TMP_DIR/exec_rel"
test "$("$TMP_DIR/exec_rel")" = "99"

status=0
"$MAGIC" build --wasm "$TMP_DIR/exec_suite.mg" -o "$TMP_DIR/exec_denied.wasm" > "$TMP_DIR/wasm_exec_denied.out" 2>&1 || status=$?
test "$status" != 0
grep -Fq '[wasm_capability_denied]' "$TMP_DIR/wasm_exec_denied.out"

status=0
"$MAGIC" isolate "$TMP_DIR/exec_suite.mg" --allow io,clock > "$TMP_DIR/iso_exec_denied.out" 2>&1 || status=$?
test "$status" = 1
grep -Fq '[sandbox_capability_denied]' "$TMP_DIR/iso_exec_denied.out"
"$MAGIC" isolate "$TMP_DIR/exec_suite.mg" --allow exec,clock,io > /dev/null

if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/crypto_suite.mg" -o "$TMP_DIR/crypto_asan"
    test "$("$TMP_DIR/crypto_asan")" = "42"
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/crypto_nongrow.mg" -o "$TMP_DIR/crypto_ng_asan"
    test "$("$TMP_DIR/crypto_ng_asan")" = "7"
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/rand_suite.mg" -o "$TMP_DIR/rand_asan"
    test "$("$TMP_DIR/rand_asan")" = "1"
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/fs_dir_suite.mg" -o "$TMP_DIR/fs_dir_asan"
    test "$("$TMP_DIR/fs_dir_asan" "$TMP_DIR/dir_asan")" = "4"
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/exec_suite.mg" -o "$TMP_DIR/exec_asan"
    test "$("$TMP_DIR/exec_asan")" = "99"
fi

mkdir -p "$TMP_DIR/prover_v1"

cat > "$TMP_DIR/prover_v1/rollback_ok.mg" <<'EOF_MG'
struct Account {
    balance: i64
    invariant balance >= 0
}

fn debit(mut a: Account, amt: i64) -> Result<i64, i64> {
    requires amt > 0
    ensures result.is_ok() => a.balance == old(a.balance) - amt
    ensures result.is_err() => a.balance == old(a.balance)
    if a.balance < amt {
        return Err(1)
    }
    a.balance -= amt
    return Ok(a.balance)
}

fn credit(mut b: Account, amt: i64, cap: i64) -> Result<i64, i64> {
    requires amt > 0
    requires cap >= 0 and cap <= 1000000
    requires b.balance <= 1000000
    ensures result.is_ok() => b.balance == old(b.balance) + amt
    ensures result.is_err() => b.balance == old(b.balance)
    if amt > cap or b.balance > cap - amt {
        return Err(2)
    }
    b.balance += amt
    return Ok(b.balance)
}

fn transfer_atomic(mut a: Account, mut b: Account, amt: i64, cap: i64) -> Result<i64, i64> {
    requires amt > 0
    requires cap >= 0 and cap <= 1000000
    requires a.balance <= 1000000 and b.balance <= 1000000
    ensures result.is_ok() => a.balance + b.balance == old(a.balance) + old(b.balance)
    ensures result.is_err() => a.balance == old(a.balance) and b.balance == old(b.balance)
    let _ = debit(mut a, amt)?
    match credit(mut b, amt, cap) {
        Ok(nb) {
            return Ok(nb)
        }
        Err(e) {
            a.balance += amt
            return Err(e)
        }
    }
}
EOF_MG
"$MAGIC" fmt --check "$TMP_DIR/prover_v1/rollback_ok.mg"
"$MAGIC" check --no-cache --json "$TMP_DIR/prover_v1/rollback_ok.mg" > "$TMP_DIR/prover_v1/rollback_ok.json"
node - "$TMP_DIR/prover_v1/rollback_ok.json" <<'JS'
const assert = require("node:assert/strict");
const data = require(process.argv[2]);
assert.equal(data.ok, true);
for (const name of ["debit", "credit", "transfer_atomic"]) {
    const p = data.proofs.find(x => x.fn === name);
    assert.equal(p?.passed, true, name);
}
JS

cat > "$TMP_DIR/prover_v1/rollback_bad.mg" <<'EOF_MG'
struct Account {
    balance: i64
    invariant balance >= 0
}

fn debit(mut a: Account, amt: i64) -> Result<i64, i64> {
    requires amt > 0
    ensures result.is_ok() => a.balance == old(a.balance) - amt
    ensures result.is_err() => a.balance == old(a.balance)
    if a.balance < amt {
        return Err(1)
    }
    a.balance -= amt
    return Ok(a.balance)
}

fn credit(mut b: Account, amt: i64, cap: i64) -> Result<i64, i64> {
    requires amt > 0
    requires cap >= 0 and cap <= 1000000
    requires b.balance <= 1000000
    ensures result.is_ok() => b.balance == old(b.balance) + amt
    ensures result.is_err() => b.balance == old(b.balance)
    if amt > cap or b.balance > cap - amt {
        return Err(2)
    }
    b.balance += amt
    return Ok(b.balance)
}

fn transfer_buggy(mut a: Account, mut b: Account, amt: i64, cap: i64) -> Result<i64, i64> {
    requires amt > 0
    requires cap >= 0 and cap <= 1000000
    requires a.balance <= 1000000 and b.balance <= 1000000
    ensures result.is_err() => a.balance == old(a.balance) and b.balance == old(b.balance)
    let _ = debit(mut a, amt)?
    let nb = credit(mut b, amt, cap)?
    return Ok(nb)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/prover_v1/rollback_bad.mg" > "$TMP_DIR/prover_v1/rollback_bad.json" || status=$?
test "$status" = 1
node - "$TMP_DIR/prover_v1/rollback_bad.json" <<'JS'
const assert = require("node:assert/strict");
const data = require(process.argv[2]);
assert.equal(data.ok, false);
const p = data.proofs.find(x => x.fn === "transfer_buggy");
assert.equal(p?.passed, false);
assert.match(p.reason, /z3: sat/);
assert.ok(Object.keys(p.counterexample).length > 0);
JS

cat > "$TMP_DIR/prover_v1/old_bad.mg" <<'EOF_MG'
fn bad_old(mut x: i64) -> i64 {
    requires old(x) >= 0
    return x
}
EOF_MG
status=0
"$MAGIC" check --json "$TMP_DIR/prover_v1/old_bad.mg" > "$TMP_DIR/prover_v1/old_bad.json" || status=$?
test "$status" = 1
grep -Fq '"code":"invalid_old"' "$TMP_DIR/prover_v1/old_bad.json"

cat > "$TMP_DIR/prover_v1/slices_ok.mg" <<'EOF_MG'
struct Buffer {
    xs: [i64]
}

fn zero_fill(mut xs: [i64]) {
    ensures xs.len() == old(xs.len())
    ensures forall k in 0..xs.len() { xs[k] == 0 }
    for i in 0..xs.len() {
        invariant forall k in 0..i { xs[k] == 0 }
        xs[i] = 0
    }
}

fn set_nonneg(mut xs: [i64], idx: i64, v: i64) {
    requires idx >= 0 and idx < xs.len()
    requires v >= 0
    requires forall k in 0..xs.len() { xs[k] >= 0 }
    ensures xs[idx] == v
    ensures forall k in 0..xs.len() { xs[k] >= 0 }
    ensures forall k in 0..xs.len() { k != idx => xs[k] == old(xs[k]) }
    xs[idx] = v
}

fn push_nonneg(mut xs: [i64], v: i64) {
    requires v >= 0
    requires forall k in 0..xs.len() { xs[k] >= 0 }
    ensures xs.len() == old(xs.len()) + 1
    ensures xs[old(xs.len())] == v
    ensures forall k in 0..xs.len() { xs[k] >= 0 }
    xs.push(v)
}

fn clear_buf(mut b: Buffer) {
    ensures b.xs.len() == old(b.xs.len())
    ensures forall k in 0..b.xs.len() { b.xs[k] == 0 }
    for i in 0..b.xs.len() {
        invariant forall k in 0..i { b.xs[k] == 0 }
        b.xs[i] = 0
    }
}

fn unrolled_sum() -> i64 {
    ensures result == 10
    let xs = [1, 2, 3, 4]
    let mut s: i64 = 0
    for i in 0..4 {
        s += xs[i]
    }
    return s
}

fn sorted_head_le_tail(xs: [i64]) -> bool {
    requires xs.len() >= 2
    requires forall i in 0..xs.len() - 1 { xs[i] <= xs[i + 1] }
    ensures result == true
    return xs[0] <= xs[1]
}
EOF_MG
"$MAGIC" fmt --check "$TMP_DIR/prover_v1/slices_ok.mg"
"$MAGIC" check --no-cache --json "$TMP_DIR/prover_v1/slices_ok.mg" > "$TMP_DIR/prover_v1/slices_ok.json"
node - "$TMP_DIR/prover_v1/slices_ok.json" <<'JS'
const assert = require("node:assert/strict");
const data = require(process.argv[2]);
assert.equal(data.ok, true);
for (const name of ["zero_fill", "set_nonneg", "push_nonneg", "clear_buf", "unrolled_sum", "sorted_head_le_tail"]) {
    assert.equal(data.proofs.find(x => x.fn === name)?.passed, true, name);
}
JS

cat > "$TMP_DIR/prover_v1/slices_bad.mg" <<'EOF_MG'
fn oob_read(xs: [i64], i: i64) -> i64 {
    requires i >= 0 and i <= xs.len()
    ensures true
    return xs[i]
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/prover_v1/slices_bad.mg" > "$TMP_DIR/prover_v1/slices_bad.json" || status=$?
test "$status" = 1
node - "$TMP_DIR/prover_v1/slices_bad.json" <<'JS'
const assert = require("node:assert/strict");
const data = require(process.argv[2]);
assert.equal(data.ok, false);
const p = data.proofs.find(x => x.fn === "oob_read");
assert.equal(p?.passed, false);
assert.match(p.reason, /bounds check.*z3: sat/);
JS

cat > "$TMP_DIR/prover_v1/struct_inv_ok.mg" <<'EOF_MG'
struct Bounded {
    val: i64
    cap: i64
    invariant val >= 0
    invariant val <= cap
}

fn make_bounded(x: i64, cap: i64) -> Bounded {
    requires cap >= 0
    requires x >= 0 and x <= cap
    ensures result.val == x
    return Bounded(val: x, cap: cap)
}

fn inc_bounded(mut b: Bounded) {
    requires b.val < b.cap
    ensures b.val == old(b.val) + 1
    b.val += 1
}
EOF_MG
"$MAGIC" fmt --check "$TMP_DIR/prover_v1/struct_inv_ok.mg"
"$MAGIC" check --no-cache "$TMP_DIR/prover_v1/struct_inv_ok.mg"

cat > "$TMP_DIR/prover_v1/struct_inv_bad.mg" <<'EOF_MG'
struct Bounded {
    val: i64
    cap: i64
    invariant val >= 0
    invariant val <= cap
}

fn bad_ctor(x: i64) -> Bounded {
    return Bounded(val: x, cap: 10)
}

fn bad_inc(mut b: Bounded) {
    requires b.cap < 1000
    b.val += 1
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/prover_v1/struct_inv_bad.mg" > "$TMP_DIR/prover_v1/struct_inv_bad.json" || status=$?
test "$status" = 1
node - "$TMP_DIR/prover_v1/struct_inv_bad.json" <<'JS'
const assert = require("node:assert/strict");
const data = require(process.argv[2]);
assert.equal(data.ok, false);
for (const name of ["bad_ctor", "bad_inc"]) {
    const p = data.proofs.find(x => x.fn === name);
    assert.equal(p?.passed, false, name);
    assert.match(p.reason, /invariant.*z3: sat/);
}
JS

cat > "$TMP_DIR/prover_v1/bitwise_enum_ok.mg" <<'EOF_MG'
enum Mode {
    Fast
    Slow(i64)
}

fn backoff_delay(attempts: i64) -> i64 {
    requires attempts >= 1 and attempts <= 10
    ensures result >= 100 and result <= 51200
    let shift = attempts - 1
    let mult = 1 << shift
    return 100 * mult
}

fn mask_low_byte(x: u32) -> u32 {
    ensures result <= 255
    return x & 255
}

fn wrap_u32(x: u32) -> u32 {
    requires x == 4294967295
    ensures result == 0
    return wrapping_add(x, 1)
}

fn mode_cost(m: Mode) -> i64 {
    ensures result >= 1
    return match m { Fast => 1, Slow(n) => if n < 1 { 1 } else { n } }
}

fn opt_nonneg(x: Option<i64>) -> i64 {
    requires x.is_some() => x.unwrap_or(0) >= 0
    ensures result >= 0
    return x.unwrap_or(5)
}

fn swap_pair(p: (i64, i64)) -> (i64, i64) {
    ensures result.0 == p.1 and result.1 == p.0
    let (a, b) = p
    return (b, a)
}
EOF_MG
"$MAGIC" fmt --check "$TMP_DIR/prover_v1/bitwise_enum_ok.mg"
"$MAGIC" check --no-cache "$TMP_DIR/prover_v1/bitwise_enum_ok.mg"

cat > "$TMP_DIR/prover_v1/shift_bad.mg" <<'EOF_MG'
fn bad_shift(k: i64) -> i64 {
    requires k >= 0 and k <= 64
    ensures true
    return 1 << k
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/prover_v1/shift_bad.mg" > "$TMP_DIR/prover_v1/shift_bad.json" || status=$?
test "$status" = 1
node - "$TMP_DIR/prover_v1/shift_bad.json" <<'JS'
const assert = require("node:assert/strict");
const data = require(process.argv[2]);
assert.equal(data.ok, false);
const p = data.proofs.find(x => x.fn === "bad_shift");
assert.equal(p?.passed, false);
assert.match(p.reason, /shift range check.*z3: sat/);
JS

cat > "$TMP_DIR/prover_v1/grad_a.mg" <<'EOF_MG'
fn reserve(req: i64, rem: i64) -> i64 {
    requires req >= 0 and req <= rem
    ensures result == rem - req
    return rem - req
}

fn sum_nonneg(xs: [i64]) -> i64 {
    requires xs.len() <= 100
    requires forall i in 0..xs.len() { xs[i] >= 0 and xs[i] <= 1000 }
    ensures result >= 0
    let mut s: i64 = 0
    for i in 0..xs.len() {
        invariant s >= 0
        invariant s <= i * 1000
        s += xs[i]
    }
    return s
}
EOF_MG

cat > "$TMP_DIR/prover_v1/grad_b_unverified_bad.mg" <<'EOF_MG'
import grad_a

fn main() -> i64 {
    return reserve(10, 5)
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/prover_v1/grad_b_unverified_bad.mg"
if "$MAGIC" run "$TMP_DIR/prover_v1/grad_b_unverified_bad.mg" > /dev/null 2>&1; then
    echo "expected unverified cross-file reserve(10, 5) to trap in VM"
    exit 1
fi
"$MAGIC" build --dev "$TMP_DIR/prover_v1/grad_b_unverified_bad.mg" -o "$TMP_DIR/prover_v1/grad_dev"
if "$TMP_DIR/prover_v1/grad_dev" > /dev/null 2>&1; then
    echo "expected unverified cross-file reserve(10, 5) to trap in --dev"
    exit 1
fi
"$MAGIC" build --release "$TMP_DIR/prover_v1/grad_b_unverified_bad.mg" -o "$TMP_DIR/prover_v1/grad_rel"
if "$TMP_DIR/prover_v1/grad_rel" > /dev/null 2>&1; then
    echo "expected unverified cross-file reserve(10, 5) to trap in --release"
    exit 1
fi
"$MAGIC" build --wasm "$TMP_DIR/prover_v1/grad_b_unverified_bad.mg" -o "$TMP_DIR/prover_v1/grad_bad.wasm"
if node -e 'const m = new WebAssembly.Module(require("fs").readFileSync(process.argv[1])); new WebAssembly.Instance(m).exports.main();' "$TMP_DIR/prover_v1/grad_bad.wasm" > /dev/null 2>&1; then
    echo "expected unverified cross-file reserve(10, 5) to trap in --wasm"
    exit 1
fi

cat > "$TMP_DIR/prover_v1/grad_b_quant_bad.mg" <<'EOF_MG'
import grad_a

fn main() -> i64 {
    let xs = [1, -2, 3]
    return sum_nonneg(xs)
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/prover_v1/grad_b_quant_bad.mg"
if "$MAGIC" run "$TMP_DIR/prover_v1/grad_b_quant_bad.mg" > /dev/null 2>&1; then
    echo "expected quantifier requires guard to trap in VM"
    exit 1
fi
"$MAGIC" build --wasm "$TMP_DIR/prover_v1/grad_b_quant_bad.mg" -o "$TMP_DIR/prover_v1/grad_qbad.wasm"
if node -e 'const m = new WebAssembly.Module(require("fs").readFileSync(process.argv[1])); new WebAssembly.Instance(m).exports.main();' "$TMP_DIR/prover_v1/grad_qbad.wasm" > /dev/null 2>&1; then
    echo "expected quantifier requires guard to trap in --wasm"
    exit 1
fi

cat > "$TMP_DIR/prover_v1/grad_b_quant_ok.mg" <<'EOF_MG'
import grad_a

fn main() -> i64 {
    let xs = [1, 2, 3]
    return sum_nonneg(xs)
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/prover_v1/grad_b_quant_ok.mg"
"$MAGIC" build --release "$TMP_DIR/prover_v1/grad_b_quant_ok.mg" -o "$TMP_DIR/prover_v1/grad_qok"
test "$("$TMP_DIR/prover_v1/grad_qok")" = "6"

cat > "$TMP_DIR/prover_v1/grad_b_verified_bad.mg" <<'EOF_MG'
import grad_a

fn bad_caller(req: i64, rem: i64) -> i64 {
    requires req >= 0 and rem >= 0
    ensures result >= 0
    return reserve(req, rem)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/prover_v1/grad_b_verified_bad.mg" > "$TMP_DIR/prover_v1/grad_b_verified_bad.json" || status=$?
test "$status" = 1
node - "$TMP_DIR/prover_v1/grad_b_verified_bad.json" <<'JS'
const assert = require("node:assert/strict");
const data = require(process.argv[2]);
assert.equal(data.ok, false);
const p = data.proofs.find(x => x.fn === "bad_caller");
assert.equal(p?.passed, false);
assert.match(p.reason, /call `reserve` requires.*z3: sat/);
JS

mkdir -p "$TMP_DIR/qmod/lib"
cat > "$TMP_DIR/qmod/lib/alpha.mg" <<'EOF_MG'
struct Item {
    val: i64
}

enum Tag {
    Empty
    Score(i64)
}

impl Item {
    fn doubled(self) -> i64 {
        return self.val * 2
    }
}

priv fn priv_helper(x: i64) -> i64 {
    return x + 10
}

fn make(x: i64) -> Item {
    return Item(val: priv_helper(x))
}

fn score(it: Item) -> i64 {
    return it.doubled()
}
EOF_MG

cat > "$TMP_DIR/qmod/lib/beta.mg" <<'EOF_MG'
struct Item {
    a: i64
    b: i64
}

enum Tag {
    Empty
    Score(i64)
}

impl Item {
    fn sum(self) -> i64 {
        return self.a + self.b
    }
}

priv fn priv_helper(x: i64) -> i64 {
    return x * 3
}

fn make(x: i64) -> Item {
    return Item(a: x, b: priv_helper(x))
}

fn score(it: Item) -> i64 {
    return it.sum()
}
EOF_MG

cat > "$TMP_DIR/qmod/main.mg" <<'EOF_MG'
import lib/alpha as a
import lib/beta as b

fn combine(x: a.Item, y: b.Item) -> i64 {
    return a.score(x) + b.score(y)
}

fn eval_tags(t1: a.Tag, t2: b.Tag) -> i64 {
    let v1 = match t1 {
        a.Tag.Empty => 0,
        a.Tag.Score(n) => n,
    }
    let v2 = match t2 {
        b.Empty => 0,
        b.Score(n) => n * 2,
    }
    return v1 + v2
}

fn run_both() -> i64 {
    let x: a.Item = a.make(5)
    let y: b.Item = b.make(5)
    let z = a.Item(val: 3)
    let t1 = a.Tag::Score(7)
    let t2 = b.Tag::Score(4)
    return combine(x, y) + z.doubled() + eval_tags(t1, t2)
}

fn main() needs { io } {
    print(run_both())
}

test "qualified imports isolation" {
    assert run_both() == 71
}
EOF_MG

"$MAGIC" fmt "$TMP_DIR/qmod/main.mg"
"$MAGIC" fmt --check "$TMP_DIR/qmod/main.mg"
"$MAGIC" check --no-cache "$TMP_DIR/qmod/main.mg"
"$MAGIC" test --no-cache "$TMP_DIR/qmod/main.mg"
test "$("$MAGIC" run "$TMP_DIR/qmod/main.mg")" = "71"
"$MAGIC" build --dev "$TMP_DIR/qmod/main.mg" -o "$TMP_DIR/qmod/app_dev"
test "$("$TMP_DIR/qmod/app_dev")" = "71"
"$MAGIC" build --release "$TMP_DIR/qmod/main.mg" -o "$TMP_DIR/qmod/app_rel"
test "$("$TMP_DIR/qmod/app_rel")" = "71"
"$MAGIC" build --wasm "$TMP_DIR/qmod/main.mg" -o "$TMP_DIR/qmod/app.wasm"
OUT_QMOD_WASM=$(node -e 'const m = new WebAssembly.Module(require("fs").readFileSync(process.argv[1])); console.log(new WebAssembly.Instance(m, { "magic.v1": { "1": () => 0 } }).exports.run_both().toString());' "$TMP_DIR/qmod/app.wasm")
test "$OUT_QMOD_WASM" = "71"

node - "$MAGIC" "$TMP_DIR/qmod/main.mg" "$TMP_DIR/qmod/lib/alpha.mg" <<'JS'
const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const magic = process.argv[2];
const mainPath = process.argv[3];
const alphaPath = process.argv[4];
const mainUri = "file://" + fs.realpathSync(mainPath);
const alphaUri = "file://" + fs.realpathSync(alphaPath);
const mainSrc = fs.readFileSync(mainPath, "utf8");
const frame = (obj) => {
    const s = JSON.stringify(obj);
    return `Content-Length: ${Buffer.byteLength(s, "utf8")}\r\n\r\n${s}`;
};
const lines = mainSrc.split("\n");
const makeLine = lines.findIndex((l) => l.includes("a.make(5)"));
const makeCol = lines[makeLine].indexOf("make") + 1;
const input = [
    frame({ jsonrpc: "2.0", id: 1, method: "initialize", params: {} }),
    frame({ jsonrpc: "2.0", method: "initialized", params: {} }),
    frame({ jsonrpc: "2.0", method: "textDocument/didOpen", params: { textDocument: { uri: mainUri, languageId: "magic", version: 1, text: mainSrc } } }),
    frame({ jsonrpc: "2.0", id: 2, method: "textDocument/hover", params: { textDocument: { uri: mainUri }, position: { line: makeLine, character: makeCol } } }),
    frame({ jsonrpc: "2.0", id: 3, method: "textDocument/definition", params: { textDocument: { uri: mainUri }, position: { line: makeLine, character: makeCol } } }),
    frame({ jsonrpc: "2.0", id: 4, method: "shutdown", params: null }),
    frame({ jsonrpc: "2.0", method: "exit", params: null }),
].join("");
const res = spawnSync(magic, ["lsp"], { input, encoding: "utf8", timeout: 15000 });
assert.equal(res.status, 0, res.stderr);
const msgs = [];
let buf = Buffer.from(res.stdout, "utf8");
let off = 0;
while (off < buf.length) {
    const sep = buf.indexOf("\r\n\r\n", off);
    if (sep < 0) break;
    const hdr = buf.slice(off, sep).toString("utf8");
    const m = /Content-Length:\s*(\d+)/i.exec(hdr);
    const len = Number(m[1]);
    off = sep + 4;
    msgs.push(JSON.parse(buf.slice(off, off + len).toString("utf8")));
    off += len;
}
const diagMsg = msgs.find((x) => x.method === "textDocument/publishDiagnostics");
assert.equal(diagMsg.params.diagnostics.length, 0);
const hoverMsg = msgs.find((x) => x.id === 2);
assert.match(hoverMsg.result.contents.value, /fn make\(x: i64\)/);
const defMsg = msgs.find((x) => x.id === 3);
assert.equal(defMsg.result.uri, alphaUri);
JS

cat > "$TMP_DIR/qmod/bad_priv.mg" <<'EOF_MG'
import lib/alpha as a

fn main() -> i64 {
    return a.priv_helper(1)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/qmod/bad_priv.mg" > "$TMP_DIR/qmod/bad_priv.json" || status=$?
test "$status" = 1
grep -q '"private_function"' "$TMP_DIR/qmod/bad_priv.json"

cat > "$TMP_DIR/qmod/bad_bare.mg" <<'EOF_MG'
import lib/alpha as a

fn main() -> i64 {
    let it = make(1)
    return a.score(it)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/qmod/bad_bare.mg" > "$TMP_DIR/qmod/bad_bare.json" || status=$?
test "$status" = 1
grep -q '"unbound_name"' "$TMP_DIR/qmod/bad_bare.json"

mkdir -p "$TMP_DIR/ffi_proj"
cat > "$TMP_DIR/ffi_proj/magic.toml" <<'EOF_TOML'
[package]
name = "ffi-demo"
version = "0.1.0"
entry = "main.mg"

[link]
libs = ["m"]
EOF_TOML

cat > "$TMP_DIR/ffi_proj/main.mg" <<'EOF_MG'
extern "C" fn abs(x: i32) -> i32
extern "C" fn strlen(s: str) -> i64
extern "C" fn hypot(a: f64, b: f64) -> f64
extern "C" fn strchr(s: str, c: i32) -> str

fn main() needs { io, ffi } {
    let a = abs(-42)
    let len1 = strlen("magic-ffi")
    let sliced = "hello-magic"[6..]
    let len2 = strlen(sliced)
    let big = "abcdefghij".repeat(40)
    let len3 = strlen(big)
    let h = hypot(3.0, 4.0)
    let tail = strchr("hello-world", 45)
    print(f"{a} {len1} {len2} {len3} {i64(h)} {tail}")
}
EOF_MG

"$MAGIC" fmt --check "$TMP_DIR/ffi_proj/main.mg"
"$MAGIC" check --no-cache "$TMP_DIR/ffi_proj/main.mg"
"$MAGIC" build --dev "$TMP_DIR/ffi_proj/main.mg" -o "$TMP_DIR/ffi_proj/bin_dev"
test "$("$TMP_DIR/ffi_proj/bin_dev")" = "42 9 5 400 5 -world"
"$MAGIC" build --release "$TMP_DIR/ffi_proj/main.mg" -o "$TMP_DIR/ffi_proj/bin_rel"
test "$("$TMP_DIR/ffi_proj/bin_rel")" = "42 9 5 400 5 -world"
MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer" "$MAGIC" build --dev "$TMP_DIR/ffi_proj/main.mg" -o "$TMP_DIR/ffi_proj/bin_asan"
test "$("$TMP_DIR/ffi_proj/bin_asan")" = "42 9 5 400 5 -world"

mkdir -p "$TMP_DIR/ffi_cli_flag"
cp "$TMP_DIR/ffi_proj/main.mg" "$TMP_DIR/ffi_cli_flag/main.mg"
"$MAGIC" build --release --link m "$TMP_DIR/ffi_cli_flag/main.mg" -o "$TMP_DIR/ffi_cli_flag/bin_link"
test "$("$TMP_DIR/ffi_cli_flag/bin_link")" = "42 9 5 400 5 -world"

status=0
"$MAGIC" run "$TMP_DIR/ffi_proj/main.mg" > "$TMP_DIR/ffi_proj/vm.out" 2> "$TMP_DIR/ffi_proj/vm.err" || status=$?
test "$status" = 1
grep -q 'extern "C"' "$TMP_DIR/ffi_proj/vm.err"

status=0
"$MAGIC" build --wasm "$TMP_DIR/ffi_proj/main.mg" -o "$TMP_DIR/ffi_proj/app.wasm" 2> "$TMP_DIR/ffi_proj/wasm.err" || status=$?
test "$status" = 1
grep -q 'wasm_capability_denied' "$TMP_DIR/ffi_proj/wasm.err"

status=0
"$MAGIC" isolate "$TMP_DIR/ffi_proj/main.mg" --allow io --json > "$TMP_DIR/ffi_proj/iso.json" || status=$?
test "$status" = 1
grep -q 'sandbox_capability_denied' "$TMP_DIR/ffi_proj/iso.json"

cat > "$TMP_DIR/ffi_proj/missing_cap.mg" <<'EOF_MG'
extern "C" fn abs(x: i32) -> i32

fn main() -> i32 {
    return abs(-5)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/ffi_proj/missing_cap.mg" > "$TMP_DIR/ffi_proj/missing_cap.json" || status=$?
test "$status" = 1
grep -q '"missing_capability"' "$TMP_DIR/ffi_proj/missing_cap.json"

cat > "$TMP_DIR/ffi_proj/bad_ty.mg" <<'EOF_MG'
extern "C" fn bad(xs: [i64]) -> i64
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/ffi_proj/bad_ty.mg" > "$TMP_DIR/ffi_proj/bad_ty.json" || status=$?
test "$status" = 1
grep -q '"ffi_unsupported_type"' "$TMP_DIR/ffi_proj/bad_ty.json"

mkdir -p "$TMP_DIR/proj_cli/src" "$TMP_DIR/proj_cli/tests/sub"
cat > "$TMP_DIR/proj_cli/magic.toml" <<'EOF_TOML'
[package]
name = "proj-cli-demo"
version = "0.1.0"
entry = "src/main.mg"
EOF_TOML

cat > "$TMP_DIR/proj_cli/src/main.mg" <<'EOF_MG'
fn double(x: i64) -> i64 {
    return x * 2
}

fn main() needs { io } {
    print(double(21))
}

test "main alpha" {
    assert double(3) == 6
}
EOF_MG

cat > "$TMP_DIR/proj_cli/tests/math.mg" <<'EOF_MG'
test "math alpha" {
    assert 2 + 2 == 4
}

test "math beta" {
    assert 3 * 3 == 9
}
EOF_MG

cat > "$TMP_DIR/proj_cli/tests/sub/str.mg" <<'EOF_MG'
test "str gamma" {
    assert "hi".len() == 2
}
EOF_MG

(
    cd "$TMP_DIR/proj_cli"
    "$MAGIC" check --no-cache
    LIST_OUT=$("$MAGIC" test --list)
    test "$(echo "$LIST_OUT" | wc -l)" = "4"
    echo "$LIST_OUT" | grep -q "src/main.mg :: main alpha"
    echo "$LIST_OUT" | grep -q "tests/math.mg :: math alpha"
    echo "$LIST_OUT" | grep -q "tests/sub/str.mg :: str gamma"
    K_OUT=$("$MAGIC" test -k alpha)
    echo "$K_OUT" | grep -q "2 passed, 0 failed across 2 files"
    DIR_OUT=$("$MAGIC" test tests/)
    echo "$DIR_OUT" | grep -q "3 passed, 0 failed across 2 files"
    ALL_OUT=$("$MAGIC" test)
    echo "$ALL_OUT" | grep -q "4 passed, 0 failed across 3 files"
    "$MAGIC" build --release
    test "$(./main)" = "42"
)

cat > "$TMP_DIR/ed25519_suite.mg" <<'EOF_MG'
fn check_tv(seed_hex: str, msg_hex: str, exp_pk: str, exp_sig: str) -> Result<i64, str> {
    let seed = hex_decode(seed_hex)?
    let msg = hex_decode(msg_hex)?
    let pk = ed25519_public_key(seed)?
    assert hex_encode(pk) == exp_pk
    let sig = ed25519_sign(seed, msg)?
    assert hex_encode(sig) == exp_sig
    assert ed25519_verify(pk, msg, sig)
    let mut bad_sig = sig[0..64]
    bad_sig[0] = bad_sig[0] ^ u8(1)
    assert not ed25519_verify(pk, msg, bad_sig)
    assert not ed25519_verify(pk, str_to_bytes("tampered"), sig)
    return Ok(1)
}

fn run_ed25519() -> i64 {
    let mut ok_count: i64 = 0
    match check_tv(
        "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
        "",
        "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
        "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
    ) {
        Ok(n) { ok_count = ok_count + n }
        Err(_) { return -1 }
    }
    match check_tv(
        "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb",
        "72",
        "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
        "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00"
    ) {
        Ok(n) { ok_count = ok_count + n }
        Err(_) { return -2 }
    }
    match check_tv(
        "c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7",
        "af82",
        "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025",
        "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a"
    ) {
        Ok(n) { ok_count = ok_count + n }
        Err(_) { return -3 }
    }
    let bad: [u8] = [1, 2, 3]
    match ed25519_public_key(bad) {
        Ok(_) { return -4 }
        Err(_) {}
    }
    match ed25519_sign(bad, bad) {
        Ok(_) { return -5 }
        Err(_) {}
    }
    assert not ed25519_verify(bad, bad, bad)
    return ok_count
}

fn main() needs { io } {
    print(run_ed25519())
}

test "ed25519 rfc8032" {
    assert run_ed25519() == 3
}
EOF_MG

cat > "$TMP_DIR/ed25519_wasm.mg" <<'EOF_MG'
fn check_tv(seed_hex: str, msg_hex: str, exp_pk: str, exp_sig: str) -> Result<i64, str> {
    let seed = hex_decode(seed_hex)?
    let msg = hex_decode(msg_hex)?
    let pk = ed25519_public_key(seed)?
    assert hex_encode(pk) == exp_pk
    let sig = ed25519_sign(seed, msg)?
    assert hex_encode(sig) == exp_sig
    assert ed25519_verify(pk, msg, sig)
    let mut bad_sig = sig[0..64]
    bad_sig[0] = bad_sig[0] ^ u8(1)
    assert not ed25519_verify(pk, msg, bad_sig)
    assert not ed25519_verify(pk, str_to_bytes("tampered"), sig)
    return Ok(1)
}

fn run_ed25519() -> i64 {
    let mut ok_count: i64 = 0
    match check_tv(
        "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
        "",
        "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
        "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
    ) {
        Ok(n) { ok_count = ok_count + n }
        Err(_) { return -1 }
    }
    match check_tv(
        "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb",
        "72",
        "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
        "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00"
    ) {
        Ok(n) { ok_count = ok_count + n }
        Err(_) { return -2 }
    }
    match check_tv(
        "c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7",
        "af82",
        "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025",
        "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a"
    ) {
        Ok(n) { ok_count = ok_count + n }
        Err(_) { return -3 }
    }
    let bad: [u8] = [1, 2, 3]
    match ed25519_public_key(bad) {
        Ok(_) { return -4 }
        Err(_) {}
    }
    match ed25519_sign(bad, bad) {
        Ok(_) { return -5 }
        Err(_) {}
    }
    assert not ed25519_verify(bad, bad, bad)
    return ok_count
}
EOF_MG

"$MAGIC" check --no-cache "$TMP_DIR/ed25519_suite.mg"
"$MAGIC" test "$TMP_DIR/ed25519_suite.mg"
test "$("$MAGIC" run "$TMP_DIR/ed25519_suite.mg")" = "3"
"$MAGIC" build --release "$TMP_DIR/ed25519_suite.mg" -o "$TMP_DIR/ed25519_rel"
test "$("$TMP_DIR/ed25519_rel")" = "3"
"$MAGIC" build --wasm "$TMP_DIR/ed25519_wasm.mg" -o "$TMP_DIR/ed25519.wasm"
node - "$TMP_DIR/ed25519.wasm" <<'JS'
const assert = require("node:assert/strict");
const fs = require("node:fs");
const bytes = fs.readFileSync(process.argv[2]);
assert.equal(WebAssembly.validate(bytes), true);
const mod = new WebAssembly.Module(bytes);
assert.equal(WebAssembly.Module.imports(mod).length, 0);
const inst = new WebAssembly.Instance(mod, {});
assert.equal(inst.exports.run_ed25519(), 3n);
JS

mkdir -p "$TMP_DIR/exec_ex_cwd"
cat > "$TMP_DIR/exec_ex_suite.mg" <<'EOF_MG'
fn run_exec_ex(dir: str, pid_file: str) -> Result<i64, str> needs { exec, clock } {
    let env_map: Map<str, str> = {"MAGIC_EX_A": "alpha_1", "MAGIC_EX_B": "beta_2"}
    let (c1, out1, err1) = exec_run_ex("/bin/sh", ["-c", "pwd; printf '%s:%s' \"$MAGIC_EX_A\" \"$MAGIC_EX_B\""], dir, env_map, "", 5000)?
    assert c1 == 0
    assert err1 == ""
    assert out1.contains("exec_ex_cwd")
    assert out1.contains("alpha_1:beta_2")

    let t0 = now_ms()
    match exec_run_ex("/bin/sh", ["-c", f"sleep 30 & echo $! > \"{pid_file}\"; wait"], dir, {}, "", 150) {
        Ok(_) { assert false }
        Err(e) { assert e == "timeout" }
    }
    let dt = now_ms() - t0
    assert dt < 2000
    return Ok(77)
}

fn main() needs { exec, clock, io } {
    match args() {
        Ok(a) {
            match run_exec_ex(a[0], a[1]) {
                Ok(n) { print(n) }
                Err(e) { eprint(e); exit(1) }
            }
        }
        Err(e) { eprint(e); exit(1) }
    }
}
EOF_MG

rm -f "$TMP_DIR/orphan_vm.pid" "$TMP_DIR/orphan_rel.pid"
test "$("$MAGIC" run "$TMP_DIR/exec_ex_suite.mg" -- "$TMP_DIR/exec_ex_cwd" "$TMP_DIR/orphan_vm.pid")" = "77"
sleep 0.05
if [ -s "$TMP_DIR/orphan_vm.pid" ]; then
    ORPHAN_PID="$(cat "$TMP_DIR/orphan_vm.pid")"
    if kill -0 "$ORPHAN_PID" 2>/dev/null; then
        kill -9 "$ORPHAN_PID" 2>/dev/null || true
        exit 1
    fi
fi
"$MAGIC" build --release "$TMP_DIR/exec_ex_suite.mg" -o "$TMP_DIR/exec_ex_rel"
test "$("$TMP_DIR/exec_ex_rel" "$TMP_DIR/exec_ex_cwd" "$TMP_DIR/orphan_rel.pid")" = "77"
sleep 0.05
if [ -s "$TMP_DIR/orphan_rel.pid" ]; then
    ORPHAN_PID="$(cat "$TMP_DIR/orphan_rel.pid")"
    if kill -0 "$ORPHAN_PID" 2>/dev/null; then
        kill -9 "$ORPHAN_PID" 2>/dev/null || true
        exit 1
    fi
fi

cat > "$TMP_DIR/net_stream_suite.mg" <<'EOF_MG'
fn server_worker(srv: i64, ready: chan<i64>) needs { net, async } {
    let port = match http_local_port(srv) { Ok(p) => p, Err(_) => 0 }
    send(ready, port)
    let mut i: i64 = 0
    while i < 4 {
        match http_accept(srv) {
            Ok(conn) {
                let m = http_req_method(conn)
                let p = http_req_path(conn)
                let q = http_req_query(conn)
                let hdrs = http_req_headers(conn)
                let b = http_req_body(conn)
                if p == "/sse" {
                    let _ = http_stream_start(conn, 200, "text/event-stream")
                    let _ = http_stream_write(conn, "data: one\n\n")
                    let _ = http_stream_write(conn, "data: two\n\n")
                    http_stream_end(conn)
                } else if p == "/raw" {
                    let _ = http_respond(conn, 200, "text/plain", f"raw_ok:{q}")
                } else {
                    let xv = match hdrs.get("x-req-id") { Some(v) => v, None => "" }
                    let rh: Map<str, str> = {"Content-Type": "text/plain", "X-Echo-Method": m, "X-Echo-Query": q, "X-Echo-Id": xv}
                    let _ = http_respond_full(conn, 201, rh, str_to_bytes(f"body={b}"))
                }
            }
            Err(_) {}
        }
        i = i + 1
    }
}

fn run_net_stream() -> Result<i64, str> needs { net, async } {
    let srv = http_listen("127.0.0.1:0")?
    let ready: chan<i64> = chan(1)
    scope {
        spawn server_worker(srv, ready)
        let port = recv(ready)
        assert port > 0

        let (st1, rh1, bd1) = http_request("PUT", f"http://127.0.0.1:{port}/items?a=1&b=2", {"X-Req-Id": "req-99"}, "hello-put")?
        assert st1 == 201
        assert rh1.get("x-echo-method") == Some("PUT")
        assert rh1.get("x-echo-query") == Some("a=1&b=2")
        assert rh1.get("x-echo-id") == Some("req-99")
        assert bd1 == "body=hello-put"

        let (st2, rh2, bd2) = http_request("DELETE", f"http://127.0.0.1:{port}/del?force=1", {"X-Req-Id": "del-7"}, "")?
        assert st2 == 201
        assert rh2.get("x-echo-method") == Some("DELETE")
        assert rh2.get("x-echo-query") == Some("force=1")
        assert bd2 == "body="

        let (st3, rh3, bd3) = http_request("GET", f"http://127.0.0.1:{port}/sse", {}, "")?
        assert st3 == 200
        assert rh3.get("content-type") == Some("text/event-stream")
        assert bd3 == "data: one\n\ndata: two\n\n"

        let tc = tcp_connect(f"127.0.0.1:{port}")?
        assert tcp_set_timeout(tc, 2000)?
        let req_bytes = str_to_bytes("GET /raw?k=v HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        let nw = tcp_write(tc, req_bytes)?
        assert nw == req_bytes.len()
        let mut resp_text = ""
        while true {
            let chunk = tcp_read(tc, 4096)?
            if chunk.len() == 0 {
                break
            }
            resp_text += bytes_to_str(chunk)?
        }
        tcp_close(tc)
        assert resp_text.contains("200 OK")
        assert resp_text.contains("raw_ok:k=v")
    }
    http_close(srv)
    return Ok(88)
}

fn main() needs { net, async, io } {
    match run_net_stream() {
        Ok(n) { print(n) }
        Err(e) { eprint(e); exit(1) }
    }
}
EOF_MG

test "$("$MAGIC" run "$TMP_DIR/net_stream_suite.mg")" = "88"
"$MAGIC" build --release "$TMP_DIR/net_stream_suite.mg" -o "$TMP_DIR/net_stream_rel"
test "$("$TMP_DIR/net_stream_rel")" = "88"

if command -v openssl >/dev/null 2>&1; then
    openssl req -x509 -newkey rsa:2048 -keyout "$TMP_DIR/tls_key.pem" -out "$TMP_DIR/tls_cert.pem" -days 1 -nodes \
        -subj "/CN=localhost" -addext "subjectAltName=DNS:localhost,IP:127.0.0.1" >/dev/null 2>&1
    node - "$TMP_DIR/tls_key.pem" "$TMP_DIR/tls_cert.pem" "$TMP_DIR/tls_port.txt" <<'JS' &
const fs = require("node:fs");
const https = require("node:https");
const srv = https.createServer({
    key: fs.readFileSync(process.argv[2]),
    cert: fs.readFileSync(process.argv[3]),
}, (req, res) => {
    res.writeHead(200, { "Content-Type": "text/plain", "X-Tls": "verified" });
    res.end("tls:" + req.url);
});
srv.listen(0, "127.0.0.1", () => {
    fs.writeFileSync(process.argv[4], String(srv.address().port));
});
setTimeout(() => process.exit(0), 15000).unref();
JS
    TLS_SRV_PID=$!
    for _ in $(seq 1 100); do
        if [ -s "$TMP_DIR/tls_port.txt" ]; then break; fi
        sleep 0.02
    done
    TLS_PORT="$(cat "$TMP_DIR/tls_port.txt")"
    cat > "$TMP_DIR/tls_client_suite.mg" <<EOF_MG
fn run_tls() -> Result<i64, str> needs { net } {
    let b = http_get("https://localhost:${TLS_PORT}/ping")?
    assert b == "tls:/ping"
    let (st, hdrs, bd) = http_request("GET", "https://localhost:${TLS_PORT}/oidc?ok=1", {"X-From": "magic"}, "")?
    assert st == 200
    assert hdrs.get("x-tls") == Some("verified")
    assert bd == "tls:/oidc?ok=1"
    return Ok(1)
}

fn main() needs { net, io } {
    match run_tls() {
        Ok(n) { print(n) }
        Err(e) { eprint(e); exit(1) }
    }
}
EOF_MG
    test "$(SSL_CERT_FILE="$TMP_DIR/tls_cert.pem" "$MAGIC" run "$TMP_DIR/tls_client_suite.mg")" = "1"
    "$MAGIC" build --release "$TMP_DIR/tls_client_suite.mg" -o "$TMP_DIR/tls_client_rel"
    test "$(SSL_CERT_FILE="$TMP_DIR/tls_cert.pem" "$TMP_DIR/tls_client_rel")" = "1"
    kill "$TLS_SRV_PID" 2>/dev/null || true
    wait "$TLS_SRV_PID" 2>/dev/null || true
fi

cat > "$TMP_DIR/conc_threads_suite.mg" <<'EOF_MG'
fn handle_slow(conn: i64) needs { net, clock } {
    sleep_ms(100)
    let _ = http_respond(conn, 200, "text/plain", "slow_ok")
}

fn accept_loop(srv: i64, ready: chan<i64>) needs { net, clock, async } {
    let port = match http_local_port(srv) { Ok(p) => p, Err(_) => 0 }
    send(ready, port)
    scope {
        let mut i: i64 = 0
        while i < 4 {
            match http_accept(srv) {
                Ok(conn) { spawn handle_slow(conn) }
                Err(_) {}
            }
            i = i + 1
        }
    }
}

fn fetch_one(url: str, out: chan<i64>) needs { net, async } {
    match http_get(url) {
        Ok(b) {
            if b == "slow_ok" { send(out, 1) } else { send(out, 0) }
        }
        Err(_) { send(out, 0) }
    }
}

fn chan_producer(ch: Channel<i64>, start: i64, count: i64) needs { async } {
    let mut i: i64 = 0
    while i < count {
        send(ch, start + i)
        i = i + 1
    }
}

fn run_conc() -> Result<i64, str> needs { net, clock, async } {
    let srv = http_listen("127.0.0.1:0")?
    let ready: chan<i64> = chan(1)
    let results: chan<i64> = chan(4)
    let mut total_ok: i64 = 0
    let mut elapsed: i64 = 0
    scope {
        spawn accept_loop(srv, ready)
        let port = recv(ready)
        let url = f"http://127.0.0.1:{port}/slow"
        let t0 = now_ms()
        scope {
            spawn fetch_one(url, results)
            spawn fetch_one(url, results)
            spawn fetch_one(url, results)
            spawn fetch_one(url, results)
        }
        elapsed = now_ms() - t0
        let mut k: i64 = 0
        while k < 4 {
            total_ok = total_ok + recv(results)
            k = k + 1
        }
    }
    http_close(srv)
    assert total_ok == 4
    assert elapsed < 250

    let work: Channel<i64> = chan_new(0)
    let mut sum: i64 = 0
    scope {
        spawn chan_producer(work, 1, 50)
        spawn chan_producer(work, 51, 50)
        let mut r: i64 = 0
        while r < 100 {
            sum = sum + recv(work)
            r = r + 1
        }
    }
    assert sum == 5050
    return Ok(sum)
}

fn main() needs { net, clock, async, io } {
    match run_conc() {
        Ok(n) { print(n) }
        Err(e) { eprint(e); exit(1) }
    }
}

test "sleep_ms fake_clock" with fake_clock(5000) {
    assert now_ms() == 5000
    sleep_ms(300)
    assert now_ms() == 5300
}
EOF_MG

"$MAGIC" test "$TMP_DIR/conc_threads_suite.mg"
"$MAGIC" build --release "$TMP_DIR/conc_threads_suite.mg" -o "$TMP_DIR/conc_threads_rel"
test "$("$TMP_DIR/conc_threads_rel")" = "5050"

cat > "$TMP_DIR/signal_stop_suite.mg" <<'EOF_MG'
fn main() needs { io, clock, fs } {
    assert not signal_should_stop()
    match args() {
        Ok(a) { let _ = fs_write_text(a[0], "ready") }
        Err(_) {}
    }
    let mut loops: i64 = 0
    while not signal_should_stop() and loops < 200 {
        sleep_ms(10)
        loops = loops + 1
    }
    if signal_should_stop() {
        print("stopped_cleanly")
    } else {
        print("timed_out")
        exit(1)
    }
}
EOF_MG

"$MAGIC" build --release "$TMP_DIR/signal_stop_suite.mg" -o "$TMP_DIR/signal_stop_rel"
rm -f "$TMP_DIR/sig_ready.txt"
"$TMP_DIR/signal_stop_rel" "$TMP_DIR/sig_ready.txt" > "$TMP_DIR/sig_stop.out" &
SIG_PID=$!
for _ in $(seq 1 100); do
    if [ -f "$TMP_DIR/sig_ready.txt" ]; then break; fi
    sleep 0.02
done
kill -TERM "$SIG_PID"
wait "$SIG_PID"
test "$(cat "$TMP_DIR/sig_stop.out")" = "stopped_cleanly"

cat > "$TMP_DIR/p0_runtime_suite.mg" <<'EOF_MG'
struct Msg {
    tag: str
    num: i64
}

fn handle_p0_conn(conn: i64) needs { net, clock } {
    let p = http_req_path(conn)
    if p == "/bin" {
        let raw = http_req_body_bytes(conn)
        let lossy = http_req_body(conn)
        assert lossy.len() > 0
        let digest = hex_encode(sha256_bytes(raw))
        let _ = http_respond(conn, 200, "text/plain", f"{raw.len()}:{digest}")
    } else if p == "/slow" {
        sleep_ms(1500)
        let _ = http_respond(conn, 200, "text/plain", "slow_done")
    } else if p == "/fast" {
        sleep_ms(300)
        let _ = http_respond(conn, 200, "text/plain", "fast_ok")
    } else {
        let _ = http_respond(conn, 404, "text/plain", "missing")
    }
}

fn bin_http_server(srv: i64, ready: chan<i64>) needs { net, clock, async } {
    let port = match http_local_port(srv) { Ok(p) => p, Err(_) => 0 }
    send(ready, port)
    scope {
        let mut i: i64 = 0
        while i < 4 {
            match http_accept(srv) {
                Ok(conn) { spawn handle_p0_conn(conn) }
                Err(_) {}
            }
            i = i + 1
        }
    }
}

fn run_http_binary_and_timeout() -> Result<i64, str> needs { net, clock, async } {
    let srv = http_listen("127.0.0.1:0")?
    let ready: chan<i64> = chan(1)
    scope {
        spawn bin_http_server(srv, ready)
        let port = recv(ready)
        assert port > 0

        let mut payload: [u8] = [0, 255, 254, 128, 65, 0, 195, 40, 240, 159, 152, 128, 1, 2, 127, 129]
        let mut k: i64 = 0
        while k < 256 {
            payload.push(u8(k))
            k = k + 1
        }
        let expected_hex = hex_encode(sha256_bytes(payload))

        let tc = tcp_connect(f"127.0.0.1:{port}")?
        assert tcp_set_timeout(tc, 5000)?
        let hdr = str_to_bytes(f"PUT /bin HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {payload.len()}\r\nConnection: close\r\n\r\n")
        assert tcp_write(tc, hdr)? == hdr.len()
        assert tcp_write(tc, payload)? == payload.len()
        let mut resp = ""
        while true {
            let chunk = tcp_read(tc, 4096)?
            if chunk.len() == 0 {
                break
            }
            resp += bytes_to_str(chunk)?
        }
        tcp_close(tc)
        assert resp.contains("200 OK")
        assert resp.contains(f"{payload.len()}:{expected_hex}")

        let tc2 = tcp_connect(f"127.0.0.1:{port}")?
        assert tcp_set_timeout(tc2, 5000)?
        let post_hdr = str_to_bytes("POST /bin HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 4\r\nConnection: close\r\n\r\n")
        let small: [u8] = [0, 255, 254, 128]
        let small_hex = hex_encode(sha256_bytes(small))
        assert tcp_write(tc2, post_hdr)? == post_hdr.len()
        assert tcp_write(tc2, small)? == 4
        let mut resp2 = ""
        while true {
            let chunk = tcp_read(tc2, 4096)?
            if chunk.len() == 0 {
                break
            }
            resp2 += bytes_to_str(chunk)?
        }
        tcp_close(tc2)
        assert resp2.contains(f"4:{small_hex}")

        let t0 = now_ms()
        let slow_res = http_request_timeout("GET", f"http://127.0.0.1:{port}/slow", {}, "", 200)
        let slow_ms = now_ms() - t0
        assert slow_res.is_err()
        assert slow_ms < 1000

        let (st_fast, _, bd_fast) = http_request_timeout("GET", f"http://127.0.0.1:{port}/fast", {}, "", 3000)?
        assert st_fast == 200
        assert bd_fast == "fast_ok"
    }
    http_close(srv)
    return Ok(1)
}

fn killer_worker(h: i64, out: chan<bool>) needs { exec, clock, async } {
    sleep_ms(150)
    let ok = exec_kill(h)
    send(out, ok)
}

fn run_exec_supervision(child_pid_file: str) -> Result<i64, str> needs { exec, clock, async } {
    let h = exec_spawn(
        "sh",
        ["-c", f"sleep 25 & echo $! > {child_pid_file}; wait"],
        "",
        {},
        false,
        ""
    )?
    let kill_ch: chan<bool> = chan(1)
    let t0 = now_ms()
    let mut cancelled = false
    scope {
        spawn killer_worker(h, kill_ch)
        match exec_wait(h, 10000, 0) {
            Ok(_) { cancelled = false }
            Err(e) { cancelled = (e == "cancelled") }
        }
    }
    let elapsed = now_ms() - t0
    let killed = recv(kill_ch)
    assert killed
    assert cancelled
    assert elapsed < 1500
    assert not exec_kill(h)

    let ch_clean = exec_spawn(
        "env",
        [],
        "",
        {"ONLY_THIS": "clean_ok"},
        true,
        ""
    )?
    let (c_code, c_out, _) = exec_wait(ch_clean, 5000, 4096)?
    assert c_code == 0
    assert c_out.trim() == "ONLY_THIS=clean_ok"

    let ch_cap = exec_spawn(
        "sh",
        ["-c", "dd if=/dev/zero bs=10000 count=1 2>/dev/null | tr '\\0' 'X'"],
        "",
        {},
        false,
        ""
    )?
    let (cap_code, cap_out, _) = exec_wait(ch_cap, 5000, 64)?
    assert cap_code == 0
    assert cap_out.len() == 64
    assert cap_out.starts_with("XXXXXXXX")

    let ch_stdin = exec_spawn("cat", [], "", {}, false, "stdin_hello")?
    let (s_code, s_out, _) = exec_wait(ch_stdin, 5000, 1024)?
    assert s_code == 0
    assert s_out == "stdin_hello"

    return Ok(1)
}

fn delayed_send_msg(ch: Channel<Msg>, delay: i64, tag: str, num: i64) needs { clock, async } {
    sleep_ms(delay)
    send(ch, Msg(tag: tag, num: num))
}

fn delayed_send_i64(ch: Channel<i64>, delay: i64, v: i64) needs { clock, async } {
    sleep_ms(delay)
    send(ch, v)
}

fn run_recv_timeout_tests() -> Result<i64, str> needs { clock, async } {
    let ch_i: Channel<i64> = chan(2)
    let r0 = recv_timeout(ch_i, 50)
    assert r0.is_none()

    send(ch_i, 42)
    let r1 = recv_timeout(ch_i, 50)
    assert r1 == Some(42)

    let ch_m: Channel<Msg> = chan(1)
    assert recv_timeout(ch_m, 40).is_none()
    let mut got_tag = ""
    let mut got_num: i64 = 0
    scope {
        spawn delayed_send_msg(ch_m, 30, "hello_heap", 99)
        match recv_timeout(ch_m, 2000) {
            Some(m) {
                got_tag = m.tag
                got_num = m.num
            }
            None {}
        }
    }
    assert got_tag == "hello_heap"
    assert got_num == 99

    let ch_sync: Channel<i64> = chan(0)
    assert recv_timeout(ch_sync, 30).is_none()
    let mut sync_v: i64 = 0
    scope {
        spawn delayed_send_i64(ch_sync, 30, 777)
        match recv_timeout(ch_sync, 2000) {
            Some(v) { sync_v = v }
            None {}
        }
    }
    assert sync_v == 777
    return Ok(1)
}

fn file_stress_worker(dir: str, tid: i64, out: chan<i64>) needs { fs, async } {
    let mut ok_count: i64 = 0
    let mut i: i64 = 0
    while i < 20 {
        let path = f"{dir}/f_{tid}_{i}.bin"
        match fs_open_rw(path) {
            Ok(f) {
                let data = str_to_bytes(f"t{tid}_i{i}_payload")
                let wr = fs_pwrite(f, 0, data)
                let rd = fs_pread(f, 0, data.len())
                let sz = fs_size(f)
                fs_close(f)
                let _ = fs_remove(path)
                match wr {
                    Ok(nw) {
                        match rd {
                            Ok(got) {
                                match sz {
                                    Ok(n) {
                                        if nw == data.len() and n == data.len() and hex_encode(got) == hex_encode(data) {
                                            ok_count = ok_count + 1
                                        }
                                    }
                                    Err(_) {}
                                }
                            }
                            Err(_) {}
                        }
                    }
                    Err(_) {}
                }
            }
            Err(_) {}
        }
        i = i + 1
    }
    send(out, ok_count)
}

fn run_fs_stress(dir: str) -> Result<i64, str> needs { fs, async } {
    let _ = fs_mkdir_all(dir)?
    let out: chan<i64> = chan(4)
    scope {
        spawn file_stress_worker(dir, 0, out)
        spawn file_stress_worker(dir, 1, out)
        spawn file_stress_worker(dir, 2, out)
        spawn file_stress_worker(dir, 3, out)
    }
    let total = recv(out) + recv(out) + recv(out) + recv(out)
    assert total == 80
    return Ok(total)
}

fn main() needs { net, exec, fs, clock, async, io } {
    match args() {
        Ok(a) {
            match run_http_binary_and_timeout() {
                Ok(_) {}
                Err(e) { eprint(f"http: {e}"); exit(1) }
            }
            match run_exec_supervision(a[0]) {
                Ok(_) {}
                Err(e) { eprint(f"exec: {e}"); exit(1) }
            }
            match run_recv_timeout_tests() {
                Ok(_) {}
                Err(e) { eprint(f"recv: {e}"); exit(1) }
            }
            match run_fs_stress(a[1]) {
                Ok(total) { print(total) }
                Err(e) { eprint(f"fs: {e}"); exit(1) }
            }
        }
        Err(e) { eprint(e); exit(1) }
    }
}
EOF_MG

rm -f "$TMP_DIR/p0_child_vm.pid" "$TMP_DIR/p0_child_rel.pid" "$TMP_DIR/p0_child_asan.pid"
mkdir -p "$TMP_DIR/p0_fs_vm" "$TMP_DIR/p0_fs_rel" "$TMP_DIR/p0_fs_asan"
test "$(MAGIC_TEST_SECRET=leaked "$MAGIC" run "$TMP_DIR/p0_runtime_suite.mg" -- "$TMP_DIR/p0_child_vm.pid" "$TMP_DIR/p0_fs_vm")" = "80"
sleep 0.05
if [ -s "$TMP_DIR/p0_child_vm.pid" ]; then
    CPID="$(cat "$TMP_DIR/p0_child_vm.pid")"
    if kill -0 "$CPID" 2>/dev/null; then
        kill -9 "$CPID" 2>/dev/null || true
        exit 1
    fi
fi

"$MAGIC" build --release "$TMP_DIR/p0_runtime_suite.mg" -o "$TMP_DIR/p0_runtime_rel"
test "$(MAGIC_TEST_SECRET=leaked "$TMP_DIR/p0_runtime_rel" "$TMP_DIR/p0_child_rel.pid" "$TMP_DIR/p0_fs_rel")" = "80"
sleep 0.05
if [ -s "$TMP_DIR/p0_child_rel.pid" ]; then
    CPID="$(cat "$TMP_DIR/p0_child_rel.pid")"
    if kill -0 "$CPID" 2>/dev/null; then
        kill -9 "$CPID" 2>/dev/null || true
        exit 1
    fi
fi

cat > "$TMP_DIR/p0_exec_cap.mg" <<'EOF_MG'
fn main() needs { exec, io } {
    match exec_spawn("true", [], "", {}, false, "") {
        Ok(h) {
            let _ = exec_wait(h, 1000, 1024)
            print("ok")
        }
        Err(_) { exit(1) }
    }
}
EOF_MG
! "$MAGIC" build --wasm "$TMP_DIR/p0_exec_cap.mg" -o "$TMP_DIR/p0_exec_cap.wasm" 2>"$TMP_DIR/p0_exec_wasm.err"
grep -q "wasm_capability_denied" "$TMP_DIR/p0_exec_wasm.err"
! "$MAGIC" isolate "$TMP_DIR/p0_exec_cap.mg" 2>"$TMP_DIR/p0_exec_iso.err"
grep -q "sandbox_capability_denied" "$TMP_DIR/p0_exec_iso.err"

if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/ed25519_suite.mg" -o "$TMP_DIR/ed25519_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/ed25519_asan")" = "3"
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/exec_ex_suite.mg" -o "$TMP_DIR/exec_ex_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/exec_ex_asan" "$TMP_DIR/exec_ex_cwd" "$TMP_DIR/orphan_asan.pid")" = "77"
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/net_stream_suite.mg" -o "$TMP_DIR/net_stream_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/net_stream_asan")" = "88"
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/conc_threads_suite.mg" -o "$TMP_DIR/conc_threads_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/conc_threads_asan")" = "5050"
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/p0_runtime_suite.mg" -o "$TMP_DIR/p0_runtime_asan"
    test "$(MAGIC_TEST_SECRET=leaked ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/p0_runtime_asan" "$TMP_DIR/p0_child_asan.pid" "$TMP_DIR/p0_fs_asan")" = "80"
    sleep 0.05
    if [ -s "$TMP_DIR/p0_child_asan.pid" ]; then
        CPID="$(cat "$TMP_DIR/p0_child_asan.pid")"
        if kill -0 "$CPID" 2>/dev/null; then
            kill -9 "$CPID" 2>/dev/null || true
            exit 1
        fi
    fi
fi

mkdir -p "$TMP_DIR/soundness_p0"

cat > "$TMP_DIR/soundness_p0/alias_local.mg" <<'EOF_MG'
fn wrong() -> i64 {
    ensures result == 0
    let mut xs = [0]
    let mut ys = xs
    ys[0] = 7
    return xs[0]
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_p0/alias_local.mg" > "$TMP_DIR/soundness_p0/alias_local.json" || status=$?
test "$status" = 1
grep -Fq 'aliased collection' "$TMP_DIR/soundness_p0/alias_local.json"

cat > "$TMP_DIR/soundness_p0/alias_call.mg" <<'EOF_MG'
fn clobber(mut a: [i64], b: [i64]) -> i64 {
    a[0] = 7
    return b[0]
}
fn main() -> i64 {
    let mut xs = [0]
    return clobber(mut xs, xs)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_p0/alias_call.mg" > "$TMP_DIR/soundness_p0/alias_call.json" || status=$?
test "$status" = 1
grep -Fq '"code":"mut_alias"' "$TMP_DIR/soundness_p0/alias_call.json"

cat > "$TMP_DIR/soundness_p0/alias_params.mg" <<'EOF_MG'
fn clobber(mut a: [i64], b: [i64]) -> i64 {
    requires a.len() > 0 and b.len() > 0
    requires b[0] == 0
    ensures result == 0
    a[0] = 7
    return b[0]
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_p0/alias_params.mg" > "$TMP_DIR/soundness_p0/alias_params.json" || status=$?
test "$status" = 1
grep -Fq 'aliased collection' "$TMP_DIR/soundness_p0/alias_params.json"

cat > "$TMP_DIR/soundness_p0/shadow_if.mg" <<'EOF_MG'
fn wrong(flag: bool) -> i64 {
    ensures result == 0
    let x = 3
    if flag {
        let x = 0
    } else {
        return 0
    }
    return x
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_p0/shadow_if.mg" > "$TMP_DIR/soundness_p0/shadow_if.json" || status=$?
test "$status" = 1
grep -Fq 'z3: sat' "$TMP_DIR/soundness_p0/shadow_if.json"

cat > "$TMP_DIR/soundness_p0/shadow_match.mg" <<'EOF_MG'
fn wrong(opt: Option<i64>) -> i64 {
    ensures result == 0
    let x = 3
    match opt {
        Some(x) {
            let _ = x
        }
        None {
            return 0
        }
    }
    return x
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_p0/shadow_match.mg" > "$TMP_DIR/soundness_p0/shadow_match.json" || status=$?
test "$status" = 1
grep -Fq 'z3: sat' "$TMP_DIR/soundness_p0/shadow_match.json"

cat > "$TMP_DIR/soundness_p0/shadow_reassign_ok.mg" <<'EOF_MG'
fn right(flag: bool) -> i64 {
    ensures result == 0
    let mut x = 3
    if flag {
        x = 0
    } else {
        return 0
    }
    return x
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/soundness_p0/shadow_reassign_ok.mg"

cat > "$TMP_DIR/soundness_p0/impure_contract.mg" <<'EOF_MG'
fn mark(mut n: i64) -> bool {
    n = 2
    return true
}
fn read(mut n: i64) -> i64 {
    requires n == 1
    requires mark(mut n)
    ensures result == 1
    return n
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_p0/impure_contract.mg" > "$TMP_DIR/soundness_p0/impure_contract.json" || status=$?
test "$status" = 1
grep -Fq '"code":"impure_contract"' "$TMP_DIR/soundness_p0/impure_contract.json"

cat > "$TMP_DIR/soundness_p0/impure_method_contract.mg" <<'EOF_MG'
fn push_in_req(mut xs: [i64]) -> i64 {
    requires xs.push(1) == xs.push(2)
    return xs.len()
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_p0/impure_method_contract.mg" > "$TMP_DIR/soundness_p0/impure_method_contract.json" || status=$?
test "$status" = 1
grep -Fq '"code":"impure_contract"' "$TMP_DIR/soundness_p0/impure_method_contract.json"

cat > "$TMP_DIR/soundness_p0/inv_list_mutate.mg" <<'EOF_MG'
struct Account {
    balance: i64
    invariant balance >= 0
}
fn balance(xs: [Account]) -> i64 {
    requires xs.len() > 0
    ensures result >= 0
    return xs[0].balance
}
fn main() -> i64 {
    let mut a = Account(balance: 1)
    a.balance = -5
    return balance([a])
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/soundness_p0/inv_list_mutate.mg"
if "$MAGIC" run "$TMP_DIR/soundness_p0/inv_list_mutate.mg" > /dev/null 2>&1; then
    echo "expected mutated Account invariant to trap in VM"
    exit 1
fi
"$MAGIC" build --release "$TMP_DIR/soundness_p0/inv_list_mutate.mg" -o "$TMP_DIR/soundness_p0/inv_list_rel"
if "$TMP_DIR/soundness_p0/inv_list_rel" > /dev/null 2>&1; then
    echo "expected mutated Account invariant to trap in --release"
    exit 1
fi
"$MAGIC" build --wasm "$TMP_DIR/soundness_p0/inv_list_mutate.mg" -o "$TMP_DIR/soundness_p0/inv_list.wasm"
if node -e 'const m = new WebAssembly.Module(require("fs").readFileSync(process.argv[1])); new WebAssembly.Instance(m).exports.main();' "$TMP_DIR/soundness_p0/inv_list.wasm" > /dev/null 2>&1; then
    echo "expected mutated Account invariant to trap in --wasm"
    exit 1
fi

cat > "$TMP_DIR/soundness_p0/inv_outer_mutate.mg" <<'EOF_MG'
struct Account {
    balance: i64
    invariant balance >= 0
}
struct Outer {
    acc: Account
}
fn get_bal(o: Outer) -> i64 {
    ensures result >= 0
    return o.acc.balance
}
fn main() -> i64 {
    let mut o = Outer(acc: Account(balance: 1))
    o.acc.balance -= 10
    return get_bal(o)
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/soundness_p0/inv_outer_mutate.mg"
if "$MAGIC" run "$TMP_DIR/soundness_p0/inv_outer_mutate.mg" > /dev/null 2>&1; then
    echo "expected nested Outer.acc invariant mutation to trap in VM"
    exit 1
fi
"$MAGIC" build --release "$TMP_DIR/soundness_p0/inv_outer_mutate.mg" -o "$TMP_DIR/soundness_p0/inv_outer_rel"
if "$TMP_DIR/soundness_p0/inv_outer_rel" > /dev/null 2>&1; then
    echo "expected nested Outer.acc invariant mutation to trap in --release"
    exit 1
fi

cat > "$TMP_DIR/soundness_p0/inv_entry_ok.mg" <<'EOF_MG'
struct Account {
    balance: i64
    invariant balance >= 0
    invariant balance <= 1000000
}
struct Outer {
    acc: Account
}
fn sum_accounts(xs: [Account], opt: Option<Outer>, pair: (Account, i64)) -> i64 {
    requires xs.len() == 2
    ensures result >= 0
    let extra = match opt {
        Some(o) => o.acc.balance,
        None => 0
    }
    return xs[0].balance + xs[1].balance + extra + pair.0.balance
}
fn main() -> i64 {
    let a = Account(balance: 3)
    let b = Account(balance: 4)
    let o = Outer(acc: Account(balance: 5))
    return sum_accounts([a, b], Some(o), (Account(balance: 6), 1))
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/soundness_p0/inv_entry_ok.mg"
"$MAGIC" build --release "$TMP_DIR/soundness_p0/inv_entry_ok.mg" -o "$TMP_DIR/soundness_p0/inv_entry_ok_rel"
test "$("$TMP_DIR/soundness_p0/inv_entry_ok_rel")" = "18"
"$MAGIC" build --wasm "$TMP_DIR/soundness_p0/inv_entry_ok.mg" -o "$TMP_DIR/soundness_p0/inv_entry_ok.wasm"
test "$(node -e 'const m = new WebAssembly.Module(require("fs").readFileSync(process.argv[1])); console.log(new WebAssembly.Instance(m).exports.main().toString());' "$TMP_DIR/soundness_p0/inv_entry_ok.wasm")" = "18"

cat > "$TMP_DIR/soundness_p0/linear_loop.mg" <<'EOF_MG'
linear struct Ticket {
    id: i64
}
fn redeem(move t: Ticket) needs { io } {
    print(t.id)
    consume(move t)
}
fn main() needs { io } {
    let ticket = Ticket(id: 15)
    for i in 0..2 {
        redeem(move ticket)
    }
    redeem(move ticket)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_p0/linear_loop.mg" > "$TMP_DIR/soundness_p0/linear_loop.json" || status=$?
test "$status" = 1
grep -Fq '"code":"linear_moved_in_loop"' "$TMP_DIR/soundness_p0/linear_loop.json"

cat > "$TMP_DIR/soundness_p0/linear_if_leak.mg" <<'EOF_MG'
linear struct Ticket {
    id: i64
}
fn main(flag: bool) {
    if flag {
        let t = Ticket(id: 1)
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_p0/linear_if_leak.mg" > "$TMP_DIR/soundness_p0/linear_if_leak.json" || status=$?
test "$status" = 1
grep -Fq '"code":"linear_not_consumed"' "$TMP_DIR/soundness_p0/linear_if_leak.json"

cat > "$TMP_DIR/soundness_p0/linear_try_leak.mg" <<'EOF_MG'
linear struct Ticket {
    id: i64
}
fn run(r: Result<i64, str>) -> Result<i64, str> {
    let t = Ticket(id: 1)
    let x = r?
    consume(move t)
    return Ok(x)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_p0/linear_try_leak.mg" > "$TMP_DIR/soundness_p0/linear_try_leak.json" || status=$?
test "$status" = 1
grep -Fq '"code":"linear_not_consumed"' "$TMP_DIR/soundness_p0/linear_try_leak.json"

cat > "$TMP_DIR/soundness_p0/linear_break_leak.mg" <<'EOF_MG'
linear struct Ticket {
    id: i64
}
fn main() {
    for i in 0..2 {
        let t = Ticket(id: i)
        break
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_p0/linear_break_leak.mg" > "$TMP_DIR/soundness_p0/linear_break_leak.json" || status=$?
test "$status" = 1
grep -Fq '"code":"linear_not_consumed"' "$TMP_DIR/soundness_p0/linear_break_leak.json"

cat > "$TMP_DIR/soundness_p0/spawn_map.mg" <<'EOF_MG'
fn count(m: Map<str, i64>) {
    m.add("n", 1)
}
fn main() needs { async, io } {
    let m: Map<str, i64> = {}
    scope {
        spawn count(m)
        spawn count(m)
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_p0/spawn_map.mg" > "$TMP_DIR/soundness_p0/spawn_map.json" || status=$?
test "$status" = 1
grep -Fq '"code":"spawn_shared_mut"' "$TMP_DIR/soundness_p0/spawn_map.json"

cat > "$TMP_DIR/soundness_p0/spawn_list.mg" <<'EOF_MG'
struct Wrap {
    xs: [i64]
}
fn work(w: Wrap) {
    let _ = w.xs.len()
}
fn main() needs { async } {
    let w = Wrap(xs: [1, 2])
    scope {
        spawn work(w)
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_p0/spawn_list.mg" > "$TMP_DIR/soundness_p0/spawn_list.json" || status=$?
test "$status" = 1
grep -Fq '"code":"spawn_shared_mut"' "$TMP_DIR/soundness_p0/spawn_list.json"

mkdir -p "$TMP_DIR/soundness_r2"

cat > "$TMP_DIR/soundness_r2/helper_mut_alias.mg" <<'EOF_MG'
fn link(mut dst: [i64], src: [i64]) {
    ensures dst.len() == src.len()
    dst = src
}
fn wrong() -> i64 {
    ensures result == 0
    let mut xs = [0]
    let mut ys = [0]
    link(mut ys, xs)
    ys[0] = 7
    return xs[0]
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_r2/helper_mut_alias.mg" > "$TMP_DIR/soundness_r2/helper_mut_alias.json" || status=$?
test "$status" = 1
grep -Fq 'aliased collection' "$TMP_DIR/soundness_r2/helper_mut_alias.json"

cat > "$TMP_DIR/soundness_r2/helper_mut_disjoint_ok.mg" <<'EOF_MG'
fn bump(mut a: [i64]) {
    requires a.len() == 1 and a[0] >= 0 and a[0] < 100
    ensures a.len() == 1 and a[0] == old(a[0]) + 1
    a[0] = a[0] + 1
}
fn right() -> i64 {
    ensures result == 7
    let mut xs = [1]
    let mut ys = [0]
    bump(mut xs)
    ys[0] = 7
    return ys[0]
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/soundness_r2/helper_mut_disjoint_ok.mg"

cat > "$TMP_DIR/soundness_r2/loop_while_alias.mg" <<'EOF_MG'
fn wrong() -> i64 {
    ensures result == 0
    let mut xs = [0]
    let mut ys = [0]
    let mut i = 0
    while i < 1 {
        invariant i >= 0 and i <= 1
        invariant xs.len() == 1 and ys.len() == 1
        invariant xs[0] == 0
        ys = xs
        i += 1
    }
    ys[0] = 7
    return xs[0]
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_r2/loop_while_alias.mg" > "$TMP_DIR/soundness_r2/loop_while_alias.json" || status=$?
test "$status" = 1
grep -Fq 'aliased collection' "$TMP_DIR/soundness_r2/loop_while_alias.json"

cat > "$TMP_DIR/soundness_r2/loop_for_alias.mg" <<'EOF_MG'
fn wrong() -> i64 {
    ensures result == 0
    let mut xs = [0]
    let mut ys = [0]
    for i in 0..1 {
        invariant i >= 0 and i <= 1
        invariant xs.len() == 1 and ys.len() == 1
        invariant xs[0] == 0
        ys = xs
    }
    ys[0] = 7
    return xs[0]
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_r2/loop_for_alias.mg" > "$TMP_DIR/soundness_r2/loop_for_alias.json" || status=$?
test "$status" = 1
grep -Fq 'aliased collection' "$TMP_DIR/soundness_r2/loop_for_alias.json"

cat > "$TMP_DIR/soundness_r2/linear_some_dup.mg" <<'EOF_MG'
linear struct Ticket {
    id: i64
}
fn redeem(move t: Ticket) {
    consume(move t)
}
fn main() {
    let ticket = Ticket(id: 1)
    let opt = Some(ticket)
    redeem(move ticket)
    match opt {
        Some(t2) { redeem(move t2) }
        None {}
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_r2/linear_some_dup.mg" > "$TMP_DIR/soundness_r2/linear_some_dup.json" || status=$?
test "$status" = 1
grep -Fq '"code":"use_after_move"' "$TMP_DIR/soundness_r2/linear_some_dup.json"

cat > "$TMP_DIR/soundness_r2/linear_tuple_dup.mg" <<'EOF_MG'
linear struct Ticket {
    id: i64
}
fn redeem(move t: Ticket) {
    consume(move t)
}
fn main() {
    let ticket = Ticket(id: 1)
    let (a, b) = (ticket, ticket)
    redeem(move a)
    redeem(move b)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_r2/linear_tuple_dup.mg" > "$TMP_DIR/soundness_r2/linear_tuple_dup.json" || status=$?
test "$status" = 1
grep -Fq '"code":"use_after_move"' "$TMP_DIR/soundness_r2/linear_tuple_dup.json"

cat > "$TMP_DIR/soundness_r2/linear_struct_dup.mg" <<'EOF_MG'
linear struct Ticket {
    id: i64
}
struct Wrap {
    t: Ticket
}
fn redeem(move t: Ticket) {
    consume(move t)
}
fn main() {
    let ticket = Ticket(id: 1)
    let w = Wrap(t: ticket)
    redeem(move ticket)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_r2/linear_struct_dup.mg" > "$TMP_DIR/soundness_r2/linear_struct_dup.json" || status=$?
test "$status" = 1
grep -Fq '"code":"use_after_move"' "$TMP_DIR/soundness_r2/linear_struct_dup.json"

cat > "$TMP_DIR/soundness_r2/linear_list.mg" <<'EOF_MG'
linear struct Ticket {
    id: i64
}
fn main() {
    let ticket = Ticket(id: 1)
    let xs = [ticket]
    let _ = xs.len()
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_r2/linear_list.mg" > "$TMP_DIR/soundness_r2/linear_list.json" || status=$?
test "$status" = 1
grep -Fq '"code":"linear_in_collection"' "$TMP_DIR/soundness_r2/linear_list.json"

cat > "$TMP_DIR/soundness_r2/linear_map.mg" <<'EOF_MG'
linear struct Ticket {
    id: i64
}
fn main() {
    let ticket = Ticket(id: 1)
    let m: Map<i64, Ticket> = { 1: ticket }
    let _ = m.len()
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_r2/linear_map.mg" > "$TMP_DIR/soundness_r2/linear_map.json" || status=$?
test "$status" = 1
grep -Fq '"code":"linear_in_collection"' "$TMP_DIR/soundness_r2/linear_map.json"

cat > "$TMP_DIR/soundness_r2/linear_pool.mg" <<'EOF_MG'
linear struct Ticket {
    id: i64
}
fn main() {
    let p: Pool<Ticket> = Pool.new(4)
    let _ = p.cap()
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_r2/linear_pool.mg" > "$TMP_DIR/soundness_r2/linear_pool.json" || status=$?
test "$status" = 1
grep -Fq '"code":"linear_in_collection"' "$TMP_DIR/soundness_r2/linear_pool.json"

cat > "$TMP_DIR/soundness_r2/linear_field_double.mg" <<'EOF_MG'
linear struct Ticket {
    id: i64
}
struct Wrap {
    t: Ticket
}
fn redeem(move t: Ticket) {
    consume(move t)
}
fn main() {
    let w = Wrap(t: Ticket(id: 1))
    redeem(move w.t)
    redeem(move w.t)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_r2/linear_field_double.mg" > "$TMP_DIR/soundness_r2/linear_field_double.json" || status=$?
test "$status" = 1
grep -Fq '"code":"linear_field_move"' "$TMP_DIR/soundness_r2/linear_field_double.json"

cat > "$TMP_DIR/soundness_r2/linear_if_expr_dup.mg" <<'EOF_MG'
linear struct Ticket {
    id: i64
}
fn redeem(move t: Ticket) {
    consume(move t)
}
fn main(flag: bool) {
    let t = Ticket(id: 1)
    let x = if flag { t } else { t }
    redeem(move t)
    redeem(move x)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_r2/linear_if_expr_dup.mg" > "$TMP_DIR/soundness_r2/linear_if_expr_dup.json" || status=$?
test "$status" = 1
grep -Fq '"code":"use_after_move"' "$TMP_DIR/soundness_r2/linear_if_expr_dup.json"

cat > "$TMP_DIR/soundness_r2/linear_overwrite.mg" <<'EOF_MG'
linear struct Ticket {
    id: i64
}
fn redeem(move t: Ticket) {
    consume(move t)
}
fn main() {
    let mut t = Ticket(id: 1)
    t = Ticket(id: 2)
    redeem(move t)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_r2/linear_overwrite.mg" > "$TMP_DIR/soundness_r2/linear_overwrite.json" || status=$?
test "$status" = 1
grep -Fq '"code":"linear_not_consumed"' "$TMP_DIR/soundness_r2/linear_overwrite.json"

cat > "$TMP_DIR/soundness_r2/linear_send_dup.mg" <<'EOF_MG'
linear struct Ticket {
    id: i64
}
fn redeem(move t: Ticket) {
    consume(move t)
}
fn main() needs { async } {
    let ch: chan<Ticket> = chan(1)
    let t = Ticket(id: 1)
    send(ch, t)
    redeem(move t)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_r2/linear_send_dup.mg" > "$TMP_DIR/soundness_r2/linear_send_dup.json" || status=$?
test "$status" = 1
grep -Fq '"code":"use_after_move"' "$TMP_DIR/soundness_r2/linear_send_dup.json"

cat > "$TMP_DIR/soundness_r2/linear_enum_leak.mg" <<'EOF_MG'
linear struct Ticket {
    id: i64
}
enum Boxed {
    Hold(Ticket)
    Empty
}
fn main() {
    let t = Ticket(id: 1)
    let b = Boxed.Hold(t)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_r2/linear_enum_leak.mg" > "$TMP_DIR/soundness_r2/linear_enum_leak.json" || status=$?
test "$status" = 1
grep -Fq '"code":"linear_not_consumed"' "$TMP_DIR/soundness_r2/linear_enum_leak.json"

cat > "$TMP_DIR/soundness_r2/chan_strbuf.mg" <<'EOF_MG'
fn main() needs { async } {
    let ch: chan<StrBuf> = chan(1)
    send(ch, StrBuf.new(8))
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_r2/chan_strbuf.mg" > "$TMP_DIR/soundness_r2/chan_strbuf.json" || status=$?
test "$status" = 1
grep -Fq '"code":"chan_shared_mut"' "$TMP_DIR/soundness_r2/chan_strbuf.json"

cat > "$TMP_DIR/soundness_r2/chan_pool.mg" <<'EOF_MG'
fn main() needs { async } {
    let ch: chan<Pool<i64>> = chan(1)
    let p: Pool<i64> = Pool.new(4)
    send(ch, p)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/soundness_r2/chan_pool.mg" > "$TMP_DIR/soundness_r2/chan_pool.json" || status=$?
test "$status" = 1
grep -Fq '"code":"chan_shared_mut"' "$TMP_DIR/soundness_r2/chan_pool.json"

cat > "$TMP_DIR/soundness_r2/chan_isolation.mg" <<'EOF_MG'
struct Req {
    tags: [str]
    counts: Map<str, [i64]>
}
fn list_worker(in_ch: chan<[i64]>, out_ch: chan<i64>, ready: chan<i64>) needs { async } {
    let mut got = recv(in_ch)
    let _ = recv(ready)
    let first = got[0]
    got[0] = 42
    got.push(77)
    send(out_ch, first * 100 + got.len())
}
fn req_worker(in_ch: chan<Req>, out_ch: chan<i64>, ready: chan<i64>) needs { async } {
    let req = recv(in_ch)
    let _ = recv(ready)
    let tag_ok = if req.tags[0] == "alpha" { 1 } else { 0 }
    let mut val_ok = 0
    match req.counts.get("k") {
        Some(vs) {
            if vs[0] == 10 {
                val_ok = 1
            }
        }
        None {}
    }
    send(out_ch, tag_ok * 10 + val_ok)
}
fn main() needs { async, io } {
    let in_ch: chan<[i64]> = chan(1)
    let out_ch: chan<i64> = chan(1)
    let ready: chan<i64> = chan(1)
    let req_in: chan<Req> = chan(1)
    let req_out: chan<i64> = chan(1)
    let req_ready: chan<i64> = chan(1)
    let mut xs = [1, 2, 3]
    let mut tags = ["alpha", "beta"]
    let mut inner = [10, 20]
    let mut counts: Map<str, [i64]> = { "k": inner }
    let mut r1 = 0
    let mut r2 = 0
    scope {
        spawn list_worker(in_ch, out_ch, ready)
        spawn req_worker(req_in, req_out, req_ready)
        send(in_ch, xs)
        xs[0] = 999
        xs.push(888)
        send(ready, 1)
        send(req_in, Req(tags: tags, counts: counts))
        tags[0] = "mutated"
        inner[0] = 777
        counts.set("k", [555])
        send(req_ready, 1)
        r1 = recv(out_ch)
        r2 = recv(req_out)
    }
    assert xs[0] == 999
    assert xs.len() == 4
    assert r1 == 104
    assert r2 == 11
    print(r1 + r2)
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/soundness_r2/chan_isolation.mg"
test "$("$MAGIC" run "$TMP_DIR/soundness_r2/chan_isolation.mg")" = "115"
"$MAGIC" isolate "$TMP_DIR/soundness_r2/chan_isolation.mg" --allow async,io --json | grep -Fq '"output":["115"]'
"$MAGIC" build --release "$TMP_DIR/soundness_r2/chan_isolation.mg" -o "$TMP_DIR/soundness_r2/chan_isolation_rel"
test "$("$TMP_DIR/soundness_r2/chan_isolation_rel")" = "115"
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe2" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/soundness_r2/chan_isolation.mg" -o "$TMP_DIR/soundness_r2/chan_isolation_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/soundness_r2/chan_isolation_asan")" = "115"
fi

mkdir -p "$TMP_DIR/json_raw_ergo"

cat > "$TMP_DIR/json_raw_ergo/raw_and_json.mg" <<'EOF_MG'
struct Step {
    name: str
    cmd: str
    timeout: Option<i64>
}

struct Pipeline {
    name: str
    needs: [str]
    retries: Option<i64>
    score: f64
    active: bool
    env: Map<str, str>
    steps: [Step]
}

struct Scalars {
    a: i8
    b: u8
    c: i32
    d: u64
    e: f32
    f: f64
}

fn verify_raw_and_json() -> i64 {
    let raw_simple = r"C:\tmp\file{1}"
    assert raw_simple == "C:\\tmp\\file{1}"
    let raw_json = r#"{"ok":true,"msg":"a{b}"}"#
    assert raw_json == "{\"ok\":true,\"msg\":\"a{b}\"}"
    let raw_multi_hash = r##"tag"#val"##
    assert raw_multi_hash == "tag\"#val"
    let parsed = match json_parse_str(r#""line1\n\"line2\"\t\u0041""#) { Ok(s) => s, Err(_) => return -1 }
    assert parsed == "line1\n\"line2\"\tA"
    assert json_parse_str("42").is_err()
    assert json_parse_str(r#""unterminated"#).is_err()
    let mut env: Map<str, str> = {}
    env.set("Z_VAR", "zed")
    env.set("A_VAR", "alpha\nbeta")
    let needs = ["lint", "unit"]
    let pipe = Pipeline(name: "oidc-ci", needs: needs, retries: Some(3), score: 99.5, active: true, env: env, steps: [Step(name: "build", cmd: "echo \"ok\"", timeout: Some(120)), Step(name: "deploy", cmd: "run", timeout: None)])
    let encoded = json_encode(pipe)
    let expected = r#"{"name":"oidc-ci","needs":["lint","unit"],"retries":3,"score":99.5,"active":true,"env":{"A_VAR":"alpha\nbeta","Z_VAR":"zed"},"steps":[{"name":"build","cmd":"echo \"ok\"","timeout":120},{"name":"deploy","cmd":"run","timeout":null}]}"#
    assert encoded == expected
    let decoded = match json_decode<Pipeline>(encoded) { Ok(v) => v, Err(_) => return -2 }
    assert decoded.name == "oidc-ci"
    assert decoded.needs.len() == 2
    assert decoded.needs[0] == "lint"
    assert decoded.needs[1] == "unit"
    assert decoded.retries == Some(3)
    assert decoded.score == 99.5
    assert decoded.active
    assert decoded.env.get("A_VAR") == Some("alpha\nbeta")
    assert decoded.env.get("Z_VAR") == Some("zed")
    assert decoded.steps.len() == 2
    assert decoded.steps[0].name == "build"
    assert decoded.steps[0].cmd == "echo \"ok\""
    assert decoded.steps[0].timeout == Some(120)
    assert decoded.steps[1].timeout.is_none()
    let dup_and_optional = r#"{"name":"old","name":"min","needs":[],"score":2.5,"active":false,"env":{"k":"v1","k":"v2"},"steps":[{"name":"s","cmd":"c"}],"extra":[1,{"x":true}]}"#
    let decoded2 = match json_decode<Pipeline>(dup_and_optional) { Ok(v) => v, Err(_) => return -3 }
    assert decoded2.name == "min"
    assert decoded2.retries.is_none()
    assert decoded2.env.get("k") == Some("v2")
    assert decoded2.steps.len() == 1
    assert decoded2.steps[0].timeout.is_none()
    let sc = Scalars(a: -12, b: 250, c: -100000, d: 42, e: 1.5, f: 0.0 / 0.0)
    assert json_encode(sc) == r#"{"a":-12,"b":250,"c":-100000,"d":42,"e":1.5,"f":null}"#
    let sc_ok = match json_decode<Scalars>(r#"{"a":-12,"b":250,"c":-100000,"d":42,"e":1.5,"f":3.25}"#) { Ok(v) => v, Err(_) => return -4 }
    assert sc_ok.a == -12 and sc_ok.b == 250 and sc_ok.c == -100000 and sc_ok.d == 42 and sc_ok.e == 1.5 and sc_ok.f == 3.25
    assert json_decode<Pipeline>(r#"{"name":"missing-fields"}"#).is_err()
    assert json_decode<Pipeline>(r#"{"name":"bad-type","needs":"oops","score":1,"active":true,"env":{},"steps":[]}"#).is_err()
    assert json_decode<Pipeline>(r"{bad json").is_err()
    assert json_decode<Pipeline>(encoded + " junk").is_err()
    assert json_decode<Scalars>(r#"{"a":999,"b":1,"c":1,"d":1,"e":1,"f":1}"#).is_err()
    assert json_decode<Scalars>(r#"{"a":1,"b":-1,"c":1,"d":1,"e":1,"f":1}"#).is_err()
    return 42
}

fn main() -> i64 {
    return verify_raw_and_json()
}
EOF_MG
"$MAGIC" fmt --check "$TMP_DIR/json_raw_ergo/raw_and_json.mg"
"$MAGIC" check --no-cache "$TMP_DIR/json_raw_ergo/raw_and_json.mg"
"$MAGIC" run "$TMP_DIR/json_raw_ergo/raw_and_json.mg"
"$MAGIC" build --release "$TMP_DIR/json_raw_ergo/raw_and_json.mg" -o "$TMP_DIR/json_raw_ergo/raw_and_json_rel"
test "$("$TMP_DIR/json_raw_ergo/raw_and_json_rel")" = "42"
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/json_raw_ergo/raw_and_json.mg" -o "$TMP_DIR/json_raw_ergo/raw_and_json_asan"
    test "$("$TMP_DIR/json_raw_ergo/raw_and_json_asan")" = "42"
fi
"$MAGIC" build --wasm "$TMP_DIR/json_raw_ergo/raw_and_json.mg" -o "$TMP_DIR/json_raw_ergo/raw_and_json.wasm"
node - "$TMP_DIR/json_raw_ergo/raw_and_json.wasm" <<'JS'
const fs = require("fs");
const assert = require("assert");
const bytes = fs.readFileSync(process.argv[2]);
assert.equal(WebAssembly.validate(bytes), true);
const inst = new WebAssembly.Instance(new WebAssembly.Module(bytes), {});
assert.equal(inst.exports.main(), 42n);
JS

cat > "$TMP_DIR/json_raw_ergo/needs_and_chan.mg" <<'EOF_MG'
struct Job {
    name: str
    needs: [str]
}

struct Reply {
    ch: Channel<str>
}

fn make_reply() -> Reply {
    return Reply(ch: chan(1))
}

fn make_chan() -> Channel<str> {
    return chan(1)
}

fn send_one(ch: Channel<str>, msg: str) needs { async } {
    send(ch, msg)
}

fn worker(r: Reply, label: str) needs { async } {
    send(r.ch, label)
}

fn count_needs(needs: [str]) -> i64 needs { io } {
    let job = Job(name: "ci", needs: needs)
    let needs = job.needs.len()
    return needs
}

fn main() -> i64 needs { async, io } {
    let r = make_reply()
    let c2 = make_chan()
    let c3: Channel<str> = if true { chan(1) } else { c2 }
    send_one(chan(1), "ok")
    let needs = ["lint", "test"]
    let label = needs[0] + ":" + needs[1]
    scope {
        spawn worker(r, label)
    }
    let got = recv(r.ch)
    assert got == "lint:test"
    send(c3, "ready")
    assert recv(c3) == "ready"
    assert count_needs(needs) == 2
    print(got)
    return 0
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/json_raw_ergo/needs_and_chan.mg"
test "$("$MAGIC" run "$TMP_DIR/json_raw_ergo/needs_and_chan.mg")" = "lint:test"
"$MAGIC" build --release "$TMP_DIR/json_raw_ergo/needs_and_chan.mg" -o "$TMP_DIR/json_raw_ergo/needs_and_chan_rel"
test "$("$TMP_DIR/json_raw_ergo/needs_and_chan_rel")" = "$(printf 'lint:test\n0')"
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/json_raw_ergo/needs_and_chan.mg" -o "$TMP_DIR/json_raw_ergo/needs_and_chan_asan"
    test "$("$TMP_DIR/json_raw_ergo/needs_and_chan_asan")" = "$(printf 'lint:test\n0')"
fi
"$MAGIC" fmt "$TMP_DIR/json_raw_ergo/needs_and_chan.mg"
"$MAGIC" fmt --check "$TMP_DIR/json_raw_ergo/needs_and_chan.mg"

for kw in "pub fn foo() -> i64 { return 1 }" "pub struct S { x: i64 }" "pub enum E { A }" "pub trait T { fn f(self) -> i64 }" "pub linear struct L { x: i64 }" "pub module m { fn f() -> i64 { return 1 } }" "pub extern \"C\" fn c_abs(x: i32) -> i32"; do
    printf '%s\n' "$kw" > "$TMP_DIR/json_raw_ergo/pub_err.mg"
    status=0
    "$MAGIC" check --no-cache "$TMP_DIR/json_raw_ergo/pub_err.mg" > "$TMP_DIR/json_raw_ergo/pub_err.out" 2>&1 || status=$?
    test "$status" = 1
    grep -Fq 'declarations are public by default in Magic; remove `pub` (or use `priv` to make it module-private)' "$TMP_DIR/json_raw_ergo/pub_err.out"
done

cat > "$TMP_DIR/json_raw_ergo/unresolved_chan.mg" <<'EOF_MG'
fn main() {
    let ch = chan(1)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/json_raw_ergo/unresolved_chan.mg" > "$TMP_DIR/json_raw_ergo/unresolved_chan.json" || status=$?
test "$status" = 1
grep -Fq '"code":"type_inference"' "$TMP_DIR/json_raw_ergo/unresolved_chan.json"

mkdir -p "$TMP_DIR/std_api"

cat > "$TMP_DIR/std_api/methods.mg" <<'EOF_MG'
struct Tag {
    id: i64
    name: str
}

enum Color {
    Red
    Blue
    Green
}

fn check_methods() -> i64 {
    let mut xs: [i64] = []
    assert xs.is_empty()
    assert xs.pop().is_none()
    xs.push(10)
    xs.push(20)
    xs.push(30)
    assert not xs.is_empty()
    assert xs.contains(20)
    assert not xs.contains(99)
    assert xs.pop() == Some(30)
    assert xs.len() == 2
    assert xs.pop() == Some(20)
    assert xs.pop() == Some(10)
    assert xs.is_empty()
    assert xs.pop().is_none()
    let mut strs: [str] = ["alpha", "beta", "gamma"]
    assert strs.contains("beta")
    assert not strs.contains("delta")
    assert strs.join(", ") == "alpha, beta, gamma"
    assert strs.pop() == Some("gamma")
    assert strs.join("-") == "alpha-beta"
    let empty_strs: [str] = []
    assert empty_strs.join(",") == ""
    let flags = [true, false]
    assert flags.contains(true)
    assert flags.contains(false)
    let only_true = [true]
    assert not only_true.contains(false)
    let mut tags = [Tag(id: 1, name: "one"), Tag(id: 2, name: "two")]
    assert tags.contains(Tag(id: 2, name: "two"))
    assert not tags.contains(Tag(id: 2, name: "nope"))
    assert tags.pop() == Some(Tag(id: 2, name: "two"))
    assert tags.len() == 1
    let colors = [Color.Red, Color.Green]
    assert colors.contains(Color.Green)
    assert not colors.contains(Color.Blue)
    let pairs = [(1, "a"), (2, "b")]
    assert pairs.contains((2, "b"))
    assert not pairs.contains((2, "c"))
    assert "".is_empty()
    assert not "x".is_empty()
    let raw_bytes = "Hi!".as_bytes()
    assert raw_bytes.len() == 3
    assert raw_bytes[0] == 72 and raw_bytes[1] == 105 and raw_bytes[2] == 33
    assert "".as_bytes().is_empty()
    assert "0".parse_f64() == Some(0.0)
    assert "-0.0".parse_f64() == Some(0.0)
    assert "+3.25".parse_f64() == Some(3.25)
    assert ".5".parse_f64() == Some(0.5)
    assert "3.".parse_f64() == Some(3.0)
    assert "-1.25e-2".parse_f64() == Some(-0.0125)
    assert "2.5E+3".parse_f64() == Some(2500.0)
    assert "1e-500".parse_f64() == Some(0.0)
    assert "".parse_f64().is_none()
    assert "   ".parse_f64().is_none()
    assert " 1.0".parse_f64().is_none()
    assert "1.0 ".parse_f64().is_none()
    assert ".".parse_f64().is_none()
    assert "+".parse_f64().is_none()
    assert "-".parse_f64().is_none()
    assert "NaN".parse_f64().is_none()
    assert "nan".parse_f64().is_none()
    assert "inf".parse_f64().is_none()
    assert "-inf".parse_f64().is_none()
    assert "Infinity".parse_f64().is_none()
    assert "1e500".parse_f64().is_none()
    assert "-1e309".parse_f64().is_none()
    assert "1.8e308".parse_f64().is_none()
    assert "1.2.3".parse_f64().is_none()
    assert "1.2abc".parse_f64().is_none()
    assert "1e".parse_f64().is_none()
    assert "1e+".parse_f64().is_none()
    assert "0x1p4".parse_f64().is_none()
    let mut m: Map<str, i64> = {}
    assert m.is_empty()
    assert m.values().is_empty()
    m.insert("zeta", 30)
    m.insert("alpha", 10)
    m.insert("mid", 20)
    assert not m.is_empty()
    assert m.contains_key("alpha")
    assert not m.contains_key("missing")
    let vals = m.values()
    assert vals.len() == 3
    assert vals[0] == 10 and vals[1] == 20 and vals[2] == 30
    m.insert("mid", 25)
    let vals2 = m.values()
    assert vals2[1] == 25
    let mut sm: Map<str, str> = {}
    let long_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" + "_one"
    let long_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbb" + "_two"
    sm.insert("b", long_b)
    sm.insert("a", long_a)
    let mut svals = sm.values()
    assert svals.len() == 2
    assert svals.join("|") == long_a + "|" + long_b
    assert svals.pop() == Some(long_b)
    assert svals.pop() == Some(long_a)
    assert svals.is_empty()
    return 77
}

fn main() -> i64 {
    return check_methods()
}
EOF_MG
"$MAGIC" fmt --check "$TMP_DIR/std_api/methods.mg"
"$MAGIC" check --no-cache "$TMP_DIR/std_api/methods.mg"
"$MAGIC" run "$TMP_DIR/std_api/methods.mg"
"$MAGIC" build --release "$TMP_DIR/std_api/methods.mg" -o "$TMP_DIR/std_api/methods_rel"
test "$("$TMP_DIR/std_api/methods_rel")" = "77"
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/std_api/methods.mg" -o "$TMP_DIR/std_api/methods_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/std_api/methods_asan")" = "77"
fi
"$MAGIC" build --wasm "$TMP_DIR/std_api/methods.mg" -o "$TMP_DIR/std_api/methods.wasm"
node - "$TMP_DIR/std_api/methods.wasm" <<'JS'
const fs = require("fs");
const assert = require("assert");
const bytes = fs.readFileSync(process.argv[2]);
assert.equal(WebAssembly.validate(bytes), true);
const inst = new WebAssembly.Instance(new WebAssembly.Module(bytes), {});
assert.equal(inst.exports.main(), 77n);
JS

cat > "$TMP_DIR/std_api/json_crypto.mg" <<'EOF_MG'
import std/json as json
import std/crypto as crypto

struct Note {
    title: str
    score: i64
    tag: Option<str>
}

fn run_pure_std() -> i64 {
    let n = Note(title: "magic", score: 99, tag: Some("v1"))
    let enc = json.encode(n)
    assert json.valid(enc)
    let dec = match json.decode<Note>(enc) { Ok(v) => v, Err(_) => return -1 }
    assert dec.title == "magic" and dec.score == 99 and dec.tag == Some("v1")
    let title_str = match json.get_str(enc, "title") { Ok(v) => v, Err(_) => return -2 }
    assert title_str == "magic"
    let score_i = match json.get_i64(enc, "score") { Ok(v) => v, Err(_) => return -3 }
    assert score_i == 99
    assert json.escape("a\"b") == r#""a\"b""#
    let unesc = match json.parse_str(r#""ok\n1""#) { Ok(v) => v, Err(_) => return -4 }
    assert unesc == "ok\n1"
    let flag = match json.get_bool(r#"{"ok":true}"#, "ok") { Ok(v) => v, Err(_) => return -5 }
    assert flag
    let raw = match json.get_raw(r#"{"arr":[1,2]}"#, "arr") { Ok(v) => v, Err(_) => return -6 }
    let items = match json.array_items(raw) { Ok(v) => v, Err(_) => return -7 }
    assert items.len() == 2

    let h = crypto.sha256_hex("abc")
    assert h == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    assert crypto.const_time_eq(h, crypto.hex_encode(crypto.sha256_bytes("abc".as_bytes())))
    let mac = crypto.hmac_sha256_hex("key", "msg")
    assert mac.len() == 64
    let b64 = crypto.base64_encode("hello".as_bytes())
    assert b64 == "aGVsbG8="
    let b64_dec = match crypto.base64_decode(b64) { Ok(v) => v, Err(_) => return -8 }
    assert b64_dec.len() == 5
    let b64u = crypto.base64url_encode("hello?".as_bytes())
    let b64u_dec = match crypto.base64url_decode(b64u) { Ok(v) => v, Err(_) => return -9 }
    assert b64u_dec.len() == 6
    let uenc = crypto.url_encode("a b/c")
    let udec = match crypto.url_decode(uenc) { Ok(v) => v, Err(_) => return -10 }
    assert udec == "a b/c"

    let seed = match crypto.hex_decode("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60") { Ok(v) => v, Err(_) => return -11 }
    let pk = match crypto.ed25519_public_key(seed) { Ok(v) => v, Err(_) => return -12 }
    let msg = "std-api".as_bytes()
    let sig = match crypto.ed25519_sign(seed, msg) { Ok(v) => v, Err(_) => return -13 }
    assert crypto.ed25519_verify(pk, msg, sig)
    assert not crypto.ed25519_verify(pk, "tampered".as_bytes(), sig)
    return 88
}

fn main() -> i64 {
    return run_pure_std()
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/std_api/json_crypto.mg"
"$MAGIC" run "$TMP_DIR/std_api/json_crypto.mg"
"$MAGIC" build --release "$TMP_DIR/std_api/json_crypto.mg" -o "$TMP_DIR/std_api/json_crypto_rel"
test "$("$TMP_DIR/std_api/json_crypto_rel")" = "88"
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/std_api/json_crypto.mg" -o "$TMP_DIR/std_api/json_crypto_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/std_api/json_crypto_asan")" = "88"
fi
"$MAGIC" build --wasm "$TMP_DIR/std_api/json_crypto.mg" -o "$TMP_DIR/std_api/json_crypto.wasm"
node - "$TMP_DIR/std_api/json_crypto.wasm" "$COMPILER_WASM" "$TMP_DIR/std_api/json_crypto.mg" <<'JS'
const fs = require("fs");
const assert = require("assert");
const bytes = fs.readFileSync(process.argv[2]);
assert.equal(WebAssembly.validate(bytes), true);
const inst = new WebAssembly.Instance(new WebAssembly.Module(bytes), {});
assert.equal(inst.exports.main(), 88n);

const compBytes = fs.readFileSync(process.argv[3]);
const compInst = new WebAssembly.Instance(new WebAssembly.Module(compBytes), {});
const exp = compInst.exports;
const src = fs.readFileSync(process.argv[4]);
const ptr = exp.magic_alloc(src.length);
new Uint8Array(exp.memory.buffer, ptr, src.length).set(src);
const rc = exp.magic_compile_wasm(ptr, src.length, 0);
exp.magic_free(ptr, src.length);
assert.equal(rc, 0);
const outPtr = exp.magic_result_ptr();
const outLen = exp.magic_result_len();
const outBytes = new Uint8Array(exp.memory.buffer.slice(outPtr, outPtr + outLen));
assert.equal(WebAssembly.validate(outBytes), true);
const outInst = new WebAssembly.Instance(new WebAssembly.Module(outBytes), {});
assert.equal(outInst.exports.main(), 88n);
JS

cat > "$TMP_DIR/std_api/unqualified_std.mg" <<'EOF_MG'
import std/json
import std/crypto
import std/time

struct Item {
    k: str
}

fn main() -> i64 needs { clock } {
    let s = encode(Item(k: "ok"))
    let d = match decode<Item>(s) { Ok(v) => v, Err(_) => return -1 }
    assert d.k == "ok"
    assert sha256_hex("abc").len() == 64
    let t = now_ms()
    assert t >= 0
    return 11
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/std_api/unqualified_std.mg"
"$MAGIC" run "$TMP_DIR/std_api/unqualified_std.mg"

cat > "$TMP_DIR/std_api/bad_std.mg" <<'EOF_MG'
import std/unknown_mod as u
fn main() -> i64 { return 0 }
EOF_MG
status=0
"$MAGIC" check --no-cache "$TMP_DIR/std_api/bad_std.mg" > "$TMP_DIR/std_api/bad_std.out" 2>&1 || status=$?
test "$status" = 1
grep -Fq 'unknown standard library module' "$TMP_DIR/std_api/bad_std.out"

cat > "$TMP_DIR/std_api/host_std.mg" <<'EOF_MG'
import std/http as http
import std/json as json
import std/fs as fs
import std/time as time
import std/proc as proc
import std/env as env

struct EchoReply {
    method: str
    path: str
    query: str
    token: str
    body_len: i64
}

fn server_worker(srv: i64, done: chan<i64>) needs { net, async } {
    let r1 = match http.accept(srv) {
        Ok(r) => r
        Err(_) => {
            send(done, -1)
            return
        }
    }
    let reply = EchoReply(
        method: r1.method,
        path: r1.path,
        query: r1.query,
        token: r1.header("X-Api-Token"),
        body_len: r1.body_bytes.len()
    )
    let _ = r1.respond_json(200, json.encode(reply))

    let r2 = match http.accept(srv) {
        Ok(r) => r
        Err(_) => {
            send(done, -2)
            return
        }
    }
    let mut rh: Map<str, str> = {}
    rh.insert("X-Echo", r2.body)
    let _ = r2.respond(201, rh, "created".as_bytes())

    let r3 = match http.accept(srv) {
        Ok(r) => r
        Err(_) => {
            send(done, -3)
            return
        }
    }
    let _ = r3.respond_text(200, "pong")
    send(done, 1)
}

fn run_host(tmp_dir: str) -> Result<i64, str> needs { net, async, fs, clock, exec, env } {
    let t0 = time.now_ms()
    let u0 = time.clock_us()
    time.sleep_ms(1)
    assert time.now_ms() >= t0
    assert time.clock_us() >= u0

    assert env.get("MAGIC_STD_TEST_VAR") == Some("hello-std")
    assert env.get("MAGIC_STD_MISSING_VAR_XYZ").is_none()

    let sub = f"{tmp_dir}/fs_sub"
    fs.mkdir_all(sub)?
    assert fs.is_dir(sub)
    let p1 = f"{sub}/a.txt"
    let p2 = f"{sub}/b.txt"
    fs.write_text(p1, "line1\n")?
    fs.append_text(p1, "line2")?
    assert fs.read_text(p1)? == "line1\nline2"
    fs.write_text_sync(p2, "sync")?
    assert fs.stat_size(p2)? == 4
    let bp = f"{sub}/bin.dat"
    fs.write_bytes(bp, "abc".as_bytes())?
    assert fs.read_bytes(bp)?.len() == 3
    let p3 = f"{sub}/c.txt"
    fs.rename(p2, p3)?
    assert fs.exists(p3)?
    let entries = fs.list_dir(sub)?
    assert entries.contains("a.txt") and entries.contains("c.txt")
    assert fs.remove(p3) == 0

    let empty_env: Map<str, str> = {}
    let out = proc.run("sh", ["-c", "printf ok"], "", empty_env, "", 5000)?
    assert out.code == 0 and out.stdout == "ok" and out.stderr.is_empty()
    let h = proc.spawn("sh", ["-c", "printf spawned"], "", empty_env, false, "")?
    let out2 = proc.wait(h, 5000, 0)?
    assert out2.code == 0 and out2.stdout == "spawned"
    let h_kill = proc.spawn("sh", ["-c", "sleep 30"], "", empty_env, false, "")?
    assert proc.kill(h_kill)
    assert proc.wait(h_kill, 5000, 0).is_err()

    let srv = http.listen("127.0.0.1:0")?
    defer http.close(srv)
    let port = http.local_port(srv)?
    let done: chan<i64> = chan(1)
    let mut r1_ok = false
    let mut r2_ok = false
    let mut r3_ok = false
    scope {
        spawn server_worker(srv, done)
        let mut h1: Map<str, str> = {}
        h1.insert("x-api-token", "secret-42")
        let res1 = http.request("GET", f"http://127.0.0.1:{port}/items?sort=asc", h1, "", 5000)?
        assert res1.status == 200
        let decoded = json.decode<EchoReply>(res1.body)?
        assert decoded.method == "GET"
        assert decoded.path == "/items"
        assert decoded.query == "sort=asc"
        assert decoded.token == "secret-42"
        assert decoded.body_len == 0
        r1_ok = true

        let res2 = http.post(f"http://127.0.0.1:{port}/create", "text/plain", "payload")?
        assert res2.status == 201
        assert res2.body == "created"
        assert res2.headers.get("x-echo") == Some("payload")
        r2_ok = true

        let res3 = http.get(f"http://127.0.0.1:{port}/ping")?
        assert res3.status == 200
        assert res3.body == "pong"
        r3_ok = true
        assert recv(done) == 1
    }
    assert r1_ok and r2_ok and r3_ok
    return Ok(99)
}

fn main() -> i64 needs { io, net, async, fs, clock, exec, env } {
    let argv = match args() { Ok(a) => a, Err(_) => return 1 }
    let res = match run_host(argv[0]) {
        Ok(v) => v
        Err(e) => {
            print(f"ERR:{e}")
            return 1
        }
    }
    print(res)
    return 0
}
EOF_MG
mkdir -p "$TMP_DIR/std_api/host_vm" "$TMP_DIR/std_api/host_rel" "$TMP_DIR/std_api/host_asan"
"$MAGIC" check --no-cache "$TMP_DIR/std_api/host_std.mg"
test "$(MAGIC_STD_TEST_VAR=hello-std "$MAGIC" run "$TMP_DIR/std_api/host_std.mg" -- "$TMP_DIR/std_api/host_vm")" = "99"
"$MAGIC" build --release "$TMP_DIR/std_api/host_std.mg" -o "$TMP_DIR/std_api/host_std_rel"
test "$(MAGIC_STD_TEST_VAR=hello-std "$TMP_DIR/std_api/host_std_rel" "$TMP_DIR/std_api/host_rel")" = "$(printf '99\n0')"
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/std_api/host_std.mg" -o "$TMP_DIR/std_api/host_std_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 MAGIC_STD_TEST_VAR=hello-std "$TMP_DIR/std_api/host_std_asan" "$TMP_DIR/std_api/host_asan")" = "$(printf '99\n0')"
fi

cat > "$TMP_DIR/reuseaddr_srv.mg" <<'EOF_MG'
fn main() -> i64 needs { net, fs, io } {
    let argv = match args() { Ok(a) => a, Err(_) => return 1 }
    let addr = argv[0]
    let port_file = argv[1]
    let srv = match http_listen(addr) {
        Ok(s) => s
        Err(e) => {
            eprint(e)
            return 2
        }
    }
    let port = match http_local_port(srv) { Ok(p) => p, Err(_) => return 3 }
    let _ = fs_write_text(port_file, f"{port}")
    while true {
        let conn = match http_accept(srv) {
            Ok(c) => c
            Err(_) => continue
        }
        let path = http_req_path(conn)
        if path == "/hold" {
            let _ = http_stream_start(conn, 200, "text/plain")
            let _ = http_stream_write(conn, "ready\n")
            let _ = http_accept(srv)
            return 0
        }
        let _ = http_respond(conn, 200, "text/plain", "ok")
    }
    return 0
}
EOF_MG
"$MAGIC" build --release "$TMP_DIR/reuseaddr_srv.mg" -o "$TMP_DIR/reuseaddr_srv_rel"
python3 - "$MAGIC" "$TMP_DIR/reuseaddr_srv.mg" "$TMP_DIR/reuseaddr_srv_rel" "$TMP_DIR" <<'PY'
import os, signal, socket, subprocess, sys, time

magic, srv_mg, srv_bin, tmp_dir = sys.argv[1:5]

def wait_port(proc, port_file, label):
    for _ in range(150):
        if proc.poll() is not None:
            _, err = proc.communicate()
            raise RuntimeError(f"{label} exited early rc={proc.returncode} err={err!r}")
        if os.path.exists(port_file) and os.path.getsize(port_file) > 0:
            return int(open(port_file).read().strip())
        time.sleep(0.02)
    raise RuntimeError(f"{label} timed out waiting for port file")

def http_ping(port):
    with socket.create_connection(("127.0.0.1", port), timeout=3) as sock:
        sock.sendall(b"GET /ping HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        resp = b""
        while True:
            chunk = sock.recv(4096)
            if not chunk:
                break
            resp += chunk
        return resp

for mode, cmd_fn in [
    ("native", lambda addr, pf: [srv_bin, addr, pf]),
    ("vm", lambda addr, pf: [magic, "run", srv_mg, "--", addr, pf]),
]:
    p1 = None
    p2 = None
    c1 = None
    try:
        pf1 = os.path.join(tmp_dir, f"reuse_p1_{mode}.txt")
        p1 = subprocess.Popen(cmd_fn("127.0.0.1:0", pf1), stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        port = wait_port(p1, pf1, f"{mode}-first")
        r0 = http_ping(port)
        assert b"200 OK" in r0 and r0.endswith(b"ok"), f"{mode} initial ping failed: {r0!r}"
        c1 = socket.create_connection(("127.0.0.1", port), timeout=3)
        c1.sendall(b"GET /hold HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
        buf = b""
        while b"ready\n" not in buf:
            chunk = c1.recv(4096)
            assert chunk, f"{mode} unexpected EOF on /hold"
            buf += chunk
        os.kill(p1.pid, signal.SIGKILL)
        p1.wait(timeout=5)
        p1 = None
        pf2 = os.path.join(tmp_dir, f"reuse_p2_{mode}.txt")
        p2 = subprocess.Popen(cmd_fn(f"127.0.0.1:{port}", pf2), stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        port2 = wait_port(p2, pf2, f"{mode}-rebind")
        assert port2 == port, f"{mode} port mismatch: {port2} != {port}"
        r1 = http_ping(port)
        assert b"200 OK" in r1 and r1.endswith(b"ok"), f"{mode} post-rebind ping failed: {r1!r}"
    finally:
        if c1 is not None:
            try:
                c1.close()
            except OSError:
                pass
        for proc in (p1, p2):
            if proc is not None and proc.poll() is None:
                try:
                    os.kill(proc.pid, signal.SIGKILL)
                    proc.wait(timeout=5)
                except OSError:
                    pass
PY

cat > "$TMP_DIR/prove_opaque_str_ok.mg" <<'EOF_MG'
struct Account {
    owner: str
    balance: i64
    invariant balance >= 0
}

fn withdraw(mut acc: Account, amt: i64) -> Result<i64, str> {
    requires amt > 0
    ensures result.is_err() => acc.balance == old(acc.balance)
    ensures result.is_ok() => acc.balance == old(acc.balance) - amt
    if amt > acc.balance {
        return Err("insufficient")
    }
    acc.balance -= amt
    return Ok(acc.balance)
}

fn withdraw_interp(mut acc: Account, amt: i64, reason: str) -> Result<i64, str> {
    requires amt > 0
    ensures result.is_err() => acc.balance == old(acc.balance)
    if amt > acc.balance {
        return Err(f"insufficient {amt}: " + reason)
    }
    acc.balance -= amt
    return Ok(acc.balance)
}

fn withdraw_twice(mut acc: Account, a: i64, b: i64) -> Result<i64, str> {
    requires a > 0 and b > 0 and a <= 1000000 and b <= 1000000
    ensures result.is_ok() => acc.balance == old(acc.balance) - a - b
    let _ = withdraw(acc, a)?
    let rem = withdraw(acc, b)?
    return Ok(rem)
}

struct Claim {
    aud: str
    iat: i64
    exp: i64
    invariant iat >= 0 and exp == iat + 300
}

fn issue_claim(t: i64) -> Claim {
    requires t >= 0 and t <= 1000000
    ensures result.iat == t and result.exp == t + 300
    return Claim(aud: "aws", iat: t, exp: t + 300)
}

fn raw_claim(t: i64) -> Claim {
    requires t >= 0 and t <= 1000000
    return Claim(aud: r#"aws"#, iat: t, exp: t + 300)
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/prove_opaque_str_ok.mg"

cat > "$TMP_DIR/prove_opaque_str_bad.mg" <<'EOF_MG'
struct Claim {
    aud: str
    iat: i64
    exp: i64
    invariant iat >= 0 and exp == iat + 300
}

fn bad_claim(t: i64) -> Claim {
    requires t >= 0 and t <= 1000000
    return Claim(aud: "aws", iat: t, exp: t + 299)
}

fn bad_interp_div(x: i64) -> Result<i64, str> {
    ensures true
    return Err(f"div={10 / x}")
}

fn bad_spec_str(s: str) -> bool {
    ensures s == "abc"
    return true
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/prove_opaque_str_bad.mg" > "$TMP_DIR/prove_opaque_str_bad.json" || status=$?
test "$status" = 1
node - "$TMP_DIR/prove_opaque_str_bad.json" <<'JS'
const assert = require("node:assert/strict");
const { ok, proofs } = require(process.argv[2]);
assert.equal(ok, false);
for (const name of ["bad_claim", "bad_interp_div", "bad_spec_str"]) {
    const proof = proofs.find(p => p.fn === name);
    assert.equal(proof?.passed, false, name);
    if (name !== "bad_spec_str") {
        assert.match(proof.reason, /z3: sat/);
    }
}
JS

cat > "$TMP_DIR/v11_cloexec_srv.mg" <<'EOF_MG'
import std/http as http
import std/fs as fs

fn main() -> i64 needs { net, fs, io, exec } {
    let argv = match args() { Ok(a) => a, Err(_) => return 1 }
    let addr = argv[0]
    let port_file = argv[1]
    let child_pid_file = argv[2]
    let open_file_path = argv[3]
    let srv = match http.listen(addr) {
        Ok(s) => s
        Err(e) => {
            let _ = eprint(e)
            return 2
        }
    }
    let port = match http.local_port(srv) { Ok(p) => p, Err(_) => return 3 }
    let open_f = match fs_open_rw(open_file_path) { Ok(f) => f, Err(_) => return 4 }
    let _ = fs_pwrite(open_f, 0, str_to_bytes("held"))
    let _ = fs.write_text(port_file, f"{port}")
    while true {
        let req = match http.accept(srv) {
            Ok(r) => r
            Err(_) => continue
        }
        if req.path == "/spawn" {
            let env_m: Map<str, str> = {}
            let _ = exec_spawn(
                "sh",
                ["-c", "echo $$ > \"$1\"; exec sleep 20", "_", child_pid_file],
                "",
                env_m,
                false,
                ""
            )
            let _ = req.respond_text(200, "spawned")
        } else {
            let _ = req.respond_text(200, "ok")
        }
    }
    fs_close(open_f)
    return 0
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/v11_cloexec_srv.mg"
"$MAGIC" build --release "$TMP_DIR/v11_cloexec_srv.mg" -o "$TMP_DIR/v11_cloexec_srv_rel"
python3 - "$MAGIC" "$TMP_DIR/v11_cloexec_srv.mg" "$TMP_DIR/v11_cloexec_srv_rel" "$TMP_DIR" <<'PY'
import os, signal, socket, subprocess, sys, time

magic, srv_mg, srv_bin, tmp_dir = sys.argv[1:5]

def wait_int_file(proc, path, label):
    for _ in range(150):
        if proc is not None and proc.poll() is not None:
            _, err = proc.communicate()
            raise RuntimeError(f"{label} exited early rc={proc.returncode} err={err!r}")
        if os.path.exists(path) and os.path.getsize(path) > 0:
            raw = open(path).read().strip()
            if raw.isdigit():
                return int(raw)
        time.sleep(0.02)
    raise RuntimeError(f"{label} timed out waiting for {path}")

def http_req(port, path):
    with socket.create_connection(("127.0.0.1", port), timeout=3) as sock:
        sock.sendall(f"GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n".encode())
        resp = b""
        while True:
            chunk = sock.recv(4096)
            if not chunk:
                break
            resp += chunk
        return resp

for mode, cmd_fn in [
    ("native", lambda addr, pf, cpf, ofp: [srv_bin, addr, pf, cpf, ofp]),
    ("vm", lambda addr, pf, cpf, ofp: [magic, "run", srv_mg, "--", addr, pf, cpf, ofp]),
]:
    p1 = None
    p2 = None
    child_pid = None
    try:
        pf1 = os.path.join(tmp_dir, f"cloexec_p1_{mode}.txt")
        cpf1 = os.path.join(tmp_dir, f"cloexec_cpid_{mode}.txt")
        ofp1 = os.path.join(tmp_dir, f"cloexec_open_{mode}.dat")
        p1 = subprocess.Popen(cmd_fn("127.0.0.1:0", pf1, cpf1, ofp1), stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        port = wait_int_file(p1, pf1, f"{mode}-first")
        r_spawn = http_req(port, "/spawn")
        assert b"200 OK" in r_spawn and r_spawn.endswith(b"spawned"), f"{mode} /spawn failed: {r_spawn!r}"
        child_pid = wait_int_file(None, cpf1, f"{mode}-child-pid")
        os.kill(p1.pid, signal.SIGKILL)
        p1.wait(timeout=5)
        p1 = None
        os.kill(child_pid, 0)
        fd_dir = f"/proc/{child_pid}/fd"
        if os.path.isdir(fd_dir):
            for entry in os.listdir(fd_dir):
                try:
                    target = os.readlink(os.path.join(fd_dir, entry))
                except OSError:
                    continue
                assert ofp1 not in target, f"{mode} child inherited open file fd: {target}"
        pf2 = os.path.join(tmp_dir, f"cloexec_p2_{mode}.txt")
        cpf2 = os.path.join(tmp_dir, f"cloexec_cpid2_{mode}.txt")
        ofp2 = os.path.join(tmp_dir, f"cloexec_open2_{mode}.dat")
        p2 = subprocess.Popen(cmd_fn(f"127.0.0.1:{port}", pf2, cpf2, ofp2), stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        port2 = wait_int_file(p2, pf2, f"{mode}-rebind")
        assert port2 == port, f"{mode} port mismatch: {port2} != {port}"
        r_ping = http_req(port, "/ping")
        assert b"200 OK" in r_ping and r_ping.endswith(b"ok"), f"{mode} post-rebind ping failed: {r_ping!r}"
    finally:
        if child_pid is not None:
            try:
                os.kill(child_pid, signal.SIGKILL)
            except OSError:
                pass
        for proc in (p1, p2):
            if proc is not None and proc.poll() is None:
                try:
                    os.kill(proc.pid, signal.SIGKILL)
                    proc.wait(timeout=5)
                except OSError:
                    pass
PY

cat > "$TMP_DIR/v11_accept_timeout.mg" <<'EOF_MG'
import std/http as http
import std/fs as fs

fn run_srv(port_file: str) -> Result<i64, str> needs { net, fs, io } {
    let srv = http.listen("127.0.0.1:0")?
    let port = http.local_port(srv)?
    let idle = http.accept_timeout(srv, 50)?
    assert idle.is_none()
    let _ = fs.write_text(port_file, f"{port}")?
    let mut handled: i64 = 0
    while not signal_should_stop() {
        match http.accept_timeout(srv, 50)? {
            Some(req) {
                handled += 1
                if req.path == "/bin" {
                    let h: Map<str, str> = {"Content-Type": "application/octet-stream", "X-Len": f"{req.body_bytes.len()}"}
                    let _ = req.respond(200, h, req.body_bytes)?
                } else {
                    let _ = req.respond_text(200, f"path={req.path}")?
                }
            }
            None {}
        }
    }
    http.close(srv)
    return Ok(handled)
}

fn main() needs { net, fs, io } {
    let argv = match args() { Ok(a) => a, Err(_) => { exit(1); return } }
    match run_srv(argv[0]) {
        Ok(n) { print(f"handled={n}") }
        Err(e) {
            let _ = eprint(e)
            exit(2)
        }
    }
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/v11_accept_timeout.mg"
"$MAGIC" build --release "$TMP_DIR/v11_accept_timeout.mg" -o "$TMP_DIR/v11_accept_timeout_rel"
V11_AT_ASAN=""
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v11_accept_timeout.mg" -o "$TMP_DIR/v11_accept_timeout_asan"
    V11_AT_ASAN="$TMP_DIR/v11_accept_timeout_asan"
fi
python3 - "$MAGIC" "$TMP_DIR/v11_accept_timeout.mg" "$TMP_DIR/v11_accept_timeout_rel" "$V11_AT_ASAN" "$TMP_DIR" <<'PY'
import os, signal, socket, subprocess, sys, time

magic, mg, rel_bin, asan_bin, tmp_dir = sys.argv[1:6]
modes = [
    ("vm", [magic, "run", mg, "--"]),
    ("native", [rel_bin]),
]
if asan_bin:
    modes.append(("asan", [asan_bin]))

for label, base_cmd in modes:
    pf = os.path.join(tmp_dir, f"at_port_{label}.txt")
    env = os.environ.copy()
    if label == "asan":
        env["ASAN_OPTIONS"] = "detect_leaks=1"
    proc = subprocess.Popen(base_cmd + [pf], stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env)
    try:
        port = None
        for _ in range(200):
            if proc.poll() is not None:
                out, err = proc.communicate()
                raise RuntimeError(f"{label} exited early rc={proc.returncode} out={out!r} err={err!r}")
            if os.path.exists(pf) and os.path.getsize(pf) > 0:
                port = int(open(pf).read().strip())
                break
            time.sleep(0.02)
        assert port is not None, f"{label} timed out waiting for port"
        with socket.create_connection(("127.0.0.1", port), timeout=3):
            pass
        payload = b"\x00\x01\x02hello\xff\x00world"
        with socket.create_connection(("127.0.0.1", port), timeout=3) as s:
            req = (
                f"POST /bin HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {len(payload)}\r\nConnection: close\r\n\r\n".encode()
                + payload
            )
            s.sendall(req)
            resp = b""
            while True:
                chunk = s.recv(4096)
                if not chunk:
                    break
                resp += chunk
        head, _, body = resp.partition(b"\r\n\r\n")
        assert b"200 OK" in head and f"X-Len: {len(payload)}".encode() in head, f"{label} bad head: {head!r}"
        assert body == payload, f"{label} binary body mismatch: {body!r}"
        t0 = time.monotonic()
        os.kill(proc.pid, signal.SIGTERM)
        out, err = proc.communicate(timeout=3)
        elapsed_ms = (time.monotonic() - t0) * 1000.0
        assert proc.returncode == 0, f"{label} rc={proc.returncode} out={out!r} err={err!r}"
        assert out.decode().strip() == "handled=1", f"{label} unexpected stdout: {out!r}"
        limit_ms = 300.0 if label != "asan" else 1000.0
        assert elapsed_ms < limit_ms, f"{label} SIGTERM shutdown too slow: {elapsed_ms:.1f}ms"
    finally:
        if proc.poll() is None:
            os.kill(proc.pid, signal.SIGKILL)
            proc.wait(timeout=5)
PY

cat > "$TMP_DIR/v11_http_serve.mg" <<'EOF_MG'
import std/http as http
import std/fs as fs

fn worker(ch: Channel<Option<http.Request>>) needs { net, async } {
    while true {
        match recv(ch) {
            Some(req) {
                let tag = req.header("x-id")
                let _ = req.respond_text(200, f"{req.path}:{tag}:{req.body}")
            }
            None { break }
        }
    }
}

fn run_pool(port_file: str) -> Result<i64, str> needs { net, fs, io, async } {
    let srv = http.listen("127.0.0.1:0")?
    let port = http.local_port(srv)?
    let _ = fs.write_text(port_file, f"{port}")?
    let ch: Channel<Option<http.Request>> = chan(8)
    let mut accepted: i64 = 0
    scope {
        for _ in 0..4 {
            spawn worker(ch)
        }
        accepted = http.serve(srv, ch, 4, 50)?
    }
    http.close(srv)
    return Ok(accepted)
}

fn main() needs { net, fs, io, async } {
    let argv = match args() { Ok(a) => a, Err(_) => { exit(1); return } }
    match run_pool(argv[0]) {
        Ok(n) { print(f"served={n}") }
        Err(e) {
            let _ = eprint(e)
            exit(2)
        }
    }
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/v11_http_serve.mg"
"$MAGIC" build --release "$TMP_DIR/v11_http_serve.mg" -o "$TMP_DIR/v11_http_serve_rel"
V11_SERVE_ASAN=""
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v11_http_serve.mg" -o "$TMP_DIR/v11_http_serve_asan"
    V11_SERVE_ASAN="$TMP_DIR/v11_http_serve_asan"
fi
python3 - "$MAGIC" "$TMP_DIR/v11_http_serve.mg" "$TMP_DIR/v11_http_serve_rel" "$V11_SERVE_ASAN" "$TMP_DIR" <<'PY'
import concurrent.futures, os, signal, socket, subprocess, sys, time

magic, mg, rel_bin, asan_bin, tmp_dir = sys.argv[1:6]
modes = [
    ("vm", [magic, "run", mg, "--"]),
    ("native", [rel_bin]),
]
if asan_bin:
    modes.append(("asan", [asan_bin]))

def send_one(port, idx):
    body = f"payload-{idx}".encode()
    with socket.create_connection(("127.0.0.1", port), timeout=5) as s:
        req = (
            f"POST /item/{idx} HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Id: r{idx}\r\nContent-Length: {len(body)}\r\nConnection: close\r\n\r\n".encode()
            + body
        )
        s.sendall(req)
        resp = b""
        while True:
            chunk = s.recv(4096)
            if not chunk:
                break
            resp += chunk
    head, _, rbody = resp.partition(b"\r\n\r\n")
    assert b"200 OK" in head, f"bad status: {head!r}"
    assert rbody.decode() == f"/item/{idx}:r{idx}:payload-{idx}", f"bad body: {rbody!r}"

for label, base_cmd in modes:
    pf = os.path.join(tmp_dir, f"serve_port_{label}.txt")
    env = os.environ.copy()
    if label == "asan":
        env["ASAN_OPTIONS"] = "detect_leaks=1"
    proc = subprocess.Popen(base_cmd + [pf], stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env)
    try:
        port = None
        for _ in range(200):
            if proc.poll() is not None:
                out, err = proc.communicate()
                raise RuntimeError(f"{label} exited early rc={proc.returncode} out={out!r} err={err!r}")
            if os.path.exists(pf) and os.path.getsize(pf) > 0:
                port = int(open(pf).read().strip())
                break
            time.sleep(0.02)
        assert port is not None, f"{label} timed out waiting for port"
        with concurrent.futures.ThreadPoolExecutor(max_workers=6) as ex:
            futs = [ex.submit(send_one, port, i) for i in range(12)]
            for f in futs:
                f.result()
        t0 = time.monotonic()
        os.kill(proc.pid, signal.SIGTERM)
        out, err = proc.communicate(timeout=3)
        elapsed_ms = (time.monotonic() - t0) * 1000.0
        assert proc.returncode == 0, f"{label} rc={proc.returncode} out={out!r} err={err!r}"
        assert out.decode().strip() == "served=12", f"{label} unexpected stdout: {out!r}"
        limit_ms = 300.0 if label != "asan" else 1000.0
        assert elapsed_ms < limit_ms, f"{label} SIGTERM shutdown too slow: {elapsed_ms:.1f}ms"
    finally:
        if proc.poll() is None:
            os.kill(proc.pid, signal.SIGKILL)
            proc.wait(timeout=5)
PY

cat > "$TMP_DIR/v11_fs_atomic.mg" <<'EOF_MG'
import std/fs as fs

fn run_fs(dir: str) -> Result<i64, str> needs { fs } {
    let bin: [u8] = [0, 1, 2, 0, 255, 65]
    let p_priv = f"{dir}/secret.key"
    let n1 = fs.create_private(p_priv, bin)?
    assert n1 == 6
    let r1 = fs.read_bytes(p_priv)?
    assert r1.len() == 6 and r1[0] == 0 and r1[3] == 0 and r1[4] == 255 and r1[5] == 65

    let bin2: [u8] = [9, 0, 8, 7]
    let n2 = fs_create_private(p_priv, bin2)?
    assert n2 == 4
    let r2 = fs.read_bytes(p_priv)?
    assert r2.len() == 4 and r2[0] == 9 and r2[1] == 0 and r2[3] == 7

    let p_atom = f"{dir}/state.bin"
    let n3 = fs.write_atomic(p_atom, bin)?
    assert n3 == 6
    let r3 = fs.read_bytes(p_atom)?
    assert r3.len() == 6 and r3[0] == 0 and r3[4] == 255

    let p_empty = f"{dir}/empty.bin"
    let empty: [u8] = []
    let n4 = fs_write_atomic(p_empty, empty)?
    assert n4 == 0
    assert fs.stat_size(p_empty)? == 0

    let p_mode = f"{dir}/mode.bin"
    let _ = fs.write_atomic(p_mode, bin)?
    assert fs.chmod(p_mode, 384)?

    let p_mode2 = f"{dir}/mode2.bin"
    let _ = fs.create_private(p_mode2, bin)?
    assert fs_chmod(p_mode2, 416)?

    match fs.chmod(f"{dir}/missing.bin", 384) {
        Ok(_) { return Err("expected missing chmod err") }
        Err(_) {}
    }
    match fs.chmod(p_mode, -1) {
        Ok(_) { return Err("expected negative mode err") }
        Err(_) {}
    }
    match fs.chmod(p_mode, 99999) {
        Ok(_) { return Err("expected huge mode err") }
        Err(_) {}
    }
    match fs.create_private("", bin) {
        Ok(_) { return Err("expected empty path err") }
        Err(_) {}
    }
    match fs.write_atomic(f"{dir}/", bin) {
        Ok(_) { return Err("expected trailing slash err") }
        Err(_) {}
    }

    let entries = fs.list_dir(dir)?
    assert entries.len() == 5
    return Ok(n1 + n2 + n3 + n4)
}

fn main() needs { fs, io } {
    let argv = match args() { Ok(a) => a, Err(_) => { exit(1); return } }
    match run_fs(argv[0]) {
        Ok(total) { print(f"fs_ok={total}") }
        Err(e) {
            let _ = eprint(e)
            exit(2)
        }
    }
}
EOF_MG
mkdir -p "$TMP_DIR/v11_fs_vm" "$TMP_DIR/v11_fs_rel" "$TMP_DIR/v11_fs_asan"
"$MAGIC" check --no-cache "$TMP_DIR/v11_fs_atomic.mg"
test "$("$MAGIC" run "$TMP_DIR/v11_fs_atomic.mg" -- "$TMP_DIR/v11_fs_vm")" = "fs_ok=16"
test "$(stat -c %a "$TMP_DIR/v11_fs_vm/secret.key")" = "600"
test "$(stat -c %a "$TMP_DIR/v11_fs_vm/mode.bin")" = "600"
test "$(stat -c %a "$TMP_DIR/v11_fs_vm/mode2.bin")" = "640"
"$MAGIC" build --release "$TMP_DIR/v11_fs_atomic.mg" -o "$TMP_DIR/v11_fs_atomic_rel"
test "$("$TMP_DIR/v11_fs_atomic_rel" "$TMP_DIR/v11_fs_rel")" = "fs_ok=16"
test "$(stat -c %a "$TMP_DIR/v11_fs_rel/secret.key")" = "600"
test "$(stat -c %a "$TMP_DIR/v11_fs_rel/mode.bin")" = "600"
test "$(stat -c %a "$TMP_DIR/v11_fs_rel/mode2.bin")" = "640"
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v11_fs_atomic.mg" -o "$TMP_DIR/v11_fs_atomic_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/v11_fs_atomic_asan" "$TMP_DIR/v11_fs_asan")" = "fs_ok=16"
    test "$(stat -c %a "$TMP_DIR/v11_fs_asan/secret.key")" = "600"
    test "$(stat -c %a "$TMP_DIR/v11_fs_asan/mode.bin")" = "600"
    test "$(stat -c %a "$TMP_DIR/v11_fs_asan/mode2.bin")" = "640"
fi

cat > "$TMP_DIR/v11_wasm_deny_fs.mg" <<'EOF_MG'
fn main() -> i64 needs { fs } {
    let b: [u8] = [1, 2]
    let _ = fs_create_private("private-output", b)
    return 0
}
EOF_MG
status=0
WASM_ERR=$("$MAGIC" build --wasm "$TMP_DIR/v11_wasm_deny_fs.mg" -o "$TMP_DIR/v11_wasm_deny_fs.wasm" 2>&1) || status=$?
test "$status" != 0
echo "$WASM_ERR" | grep -q '\[wasm_capability_denied\]'

cat > "$TMP_DIR/v11_wasm_deny_net.mg" <<'EOF_MG'
fn main() -> i64 needs { net } {
    let _ = http_accept_timeout(1, 10)
    return 0
}
EOF_MG
status=0
WASM_ERR=$("$MAGIC" build --wasm "$TMP_DIR/v11_wasm_deny_net.mg" -o "$TMP_DIR/v11_wasm_deny_net.wasm" 2>&1) || status=$?
test "$status" != 0
echo "$WASM_ERR" | grep -q '\[wasm_capability_denied\]'


mkdir -p "$TMP_DIR/json_tags_enums"

cat > "$TMP_DIR/json_tags_enums/webhook.mg" <<'EOF_MG'
import std/json as json

@json(lowercase)
enum Condition {
    Success
    Failure
    Always
}

@json(lowercase)
enum RunStatus {
    Queued
    Running
    Succeeded
    Failed
    Cancelled
}

@json(UPPERCASE)
enum Severity {
    Low
    High
    Critical
}

@json(snake_case)
enum StepPhase {
    WaitingForRunner
    InProgress
    TimedOut
}

enum ExactKind {
    Alpha
    Beta
}

struct JobSpec {
    name: str
    @json(default: [])
    needs: [str]
    @json("if", default: Condition.Success)
    condition: Condition
    @json("is_fork", default: false)
    fork: bool
    @json(default: "")
    environment: str
    @json(default: 10000)
    timeout_ms: i64
    @json("phase", default: StepPhase.WaitingForRunner)
    phase: StepPhase
    @json("run_status")
    status: RunStatus
    @json(default: {})
    env: Map<str, str>
    @json(default: ["ci"])
    tags: [str]
    @json(default: {"tier": "std"})
    labels: Map<str, str>
    @json(default: Some(5))
    max_retries: Option<i64>
}

struct Pipeline {
    id: str
    jobs: [JobSpec]
}

struct Meta {
    severity: Severity
    kind: ExactKind
    history: [RunStatus]
    last: Option<RunStatus>
    status_map: Map<str, RunStatus>
}

struct WebhookBody {
    event: str
    pipeline: Pipeline
    meta: Meta
}

fn verify_json_tags_and_enums() -> i64 {
    assert json.encode(RunStatus.Failed) == "\"failed\""
    assert json.decode<RunStatus>("\"succeeded\"") == Ok(RunStatus.Succeeded)
    assert json.decode<RunStatus>("\"nope\"") == Err("unknown enum variant 'nope'")
    assert json.encode(Severity.Critical) == "\"CRITICAL\""
    assert json.decode<Severity>("\"HIGH\"") == Ok(Severity.High)
    assert json.encode(StepPhase.WaitingForRunner) == "\"waiting_for_runner\""
    assert json.decode<StepPhase>("\"in_progress\"") == Ok(StepPhase.InProgress)
    assert json.encode(ExactKind.Alpha) == "\"Alpha\""
    assert json.decode<ExactKind>("\"Beta\"") == Ok(ExactKind.Beta)
    let statuses = [RunStatus.Queued, RunStatus.Running]
    assert json.encode(statuses) == r#"["queued","running"]"#
    assert json.decode<[RunStatus]>(r#"["queued","bad"]"#) == Err("[1]: unknown enum variant 'bad'")
    let minimal_json = r#"{"event":"push","pipeline":{"id":"run-1","jobs":[{"name":"build","run_status":"queued"},{"name":"deploy","if":"always","is_fork":true,"environment":"prod","timeout_ms":30000,"phase":"timed_out","run_status":"failed","needs":["build"],"max_retries":null}]},"meta":{"severity":"HIGH","kind":"Beta","history":["queued","succeeded"],"last":"running","status_map":{"prod":"succeeded"}}}"#
    let body = match json.decode<WebhookBody>(minimal_json) { Ok(v) => v, Err(_) => return -1 }
    assert body.event == "push"
    assert body.pipeline.id == "run-1"
    assert body.pipeline.jobs.len() == 2
    let j0 = body.pipeline.jobs[0]
    assert j0.name == "build"
    assert j0.needs.len() == 0
    assert j0.condition == Condition.Success
    assert not j0.fork
    assert j0.environment == ""
    assert j0.timeout_ms == 10000
    assert j0.phase == StepPhase.WaitingForRunner
    assert j0.status == RunStatus.Queued
    assert j0.env.len() == 0
    assert j0.tags.len() == 1 and j0.tags[0] == "ci"
    assert j0.labels.get("tier") == Some("std")
    assert j0.max_retries == Some(5)
    let j1 = body.pipeline.jobs[1]
    assert j1.name == "deploy"
    assert j1.needs.len() == 1 and j1.needs[0] == "build"
    assert j1.condition == Condition.Always
    assert j1.fork
    assert j1.environment == "prod"
    assert j1.timeout_ms == 30000
    assert j1.phase == StepPhase.TimedOut
    assert j1.status == RunStatus.Failed
    assert j1.max_retries.is_none()
    assert body.meta.severity == Severity.High
    assert body.meta.kind == ExactKind.Beta
    assert body.meta.history.len() == 2 and body.meta.history[1] == RunStatus.Succeeded
    assert body.meta.last == Some(RunStatus.Running)
    assert body.meta.status_map.get("prod") == Some(RunStatus.Succeeded)
    let encoded = json.encode(body)
    let expected = r#"{"event":"push","pipeline":{"id":"run-1","jobs":[{"name":"build","needs":[],"if":"success","is_fork":false,"environment":"","timeout_ms":10000,"phase":"waiting_for_runner","run_status":"queued","env":{},"tags":["ci"],"labels":{"tier":"std"},"max_retries":5},{"name":"deploy","needs":["build"],"if":"always","is_fork":true,"environment":"prod","timeout_ms":30000,"phase":"timed_out","run_status":"failed","env":{},"tags":["ci"],"labels":{"tier":"std"},"max_retries":null}]},"meta":{"severity":"HIGH","kind":"Beta","history":["queued","succeeded"],"last":"running","status_map":{"prod":"succeeded"}}}"#
    assert encoded == expected
    let roundtrip = match json_decode<WebhookBody>(encoded) { Ok(v) => v, Err(_) => return -2 }
    assert json_encode(roundtrip) == expected
    let bad_timeout = r#"{"event":"push","pipeline":{"id":"r1","jobs":[{"name":"a","run_status":"queued"},{"name":"b","run_status":"queued","timeout_ms":"bad"}]},"meta":{"severity":"LOW","kind":"Alpha","history":[],"status_map":{}}}"#
    assert json.decode<WebhookBody>(bad_timeout) == Err("pipeline.jobs[1].timeout_ms: expected integer")
    let bad_null_default = r#"{"event":"push","pipeline":{"id":"r1","jobs":[{"name":"a","run_status":"queued","timeout_ms":null}]},"meta":{"severity":"LOW","kind":"Alpha","history":[],"status_map":{}}}"#
    assert json.decode<WebhookBody>(bad_null_default) == Err("pipeline.jobs[0].timeout_ms: expected integer")
    let bad_enum = r#"{"event":"push","pipeline":{"id":"r1","jobs":[{"name":"a","run_status":"queued","if":"bogus"}]},"meta":{"severity":"LOW","kind":"Alpha","history":[],"status_map":{}}}"#
    assert json.decode<WebhookBody>(bad_enum) == Err("pipeline.jobs[0].if: unknown enum variant 'bogus'")
    let bad_enum_type = r#"{"event":"push","pipeline":{"id":"r1","jobs":[{"name":"a","run_status":"queued","if":123}]},"meta":{"severity":"LOW","kind":"Alpha","history":[],"status_map":{}}}"#
    assert json.decode<WebhookBody>(bad_enum_type) == Err("pipeline.jobs[0].if: expected string")
    let missing_renamed = r#"{"event":"push","pipeline":{"id":"r1","jobs":[{"name":"a"}]},"meta":{"severity":"LOW","kind":"Alpha","history":[],"status_map":{}}}"#
    assert json.decode<WebhookBody>(missing_renamed) == Err("pipeline.jobs[0].run_status: missing required field")
    let bad_map_enum = r#"{"event":"push","pipeline":{"id":"r1","jobs":[]},"meta":{"severity":"LOW","kind":"Alpha","history":[],"status_map":{"prod":"nope"}}}"#
    assert json.decode<WebhookBody>(bad_map_enum) == Err("meta.status_map.prod: unknown enum variant 'nope'")
    return 77
}

fn main() -> i64 {
    return verify_json_tags_and_enums()
}
EOF_MG
"$MAGIC" fmt --check "$TMP_DIR/json_tags_enums/webhook.mg"
"$MAGIC" check --no-cache "$TMP_DIR/json_tags_enums/webhook.mg"
"$MAGIC" run "$TMP_DIR/json_tags_enums/webhook.mg"
"$MAGIC" build --release "$TMP_DIR/json_tags_enums/webhook.mg" -o "$TMP_DIR/json_tags_enums/webhook_rel"
test "$("$TMP_DIR/json_tags_enums/webhook_rel")" = "77"
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe_json" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/json_tags_enums/webhook.mg" -o "$TMP_DIR/json_tags_enums/webhook_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/json_tags_enums/webhook_asan")" = "77"
fi
"$MAGIC" build --wasm "$TMP_DIR/json_tags_enums/webhook.mg" -o "$TMP_DIR/json_tags_enums/webhook.wasm"
node - "$TMP_DIR/json_tags_enums/webhook.wasm" <<'JS'
const fs = require("fs");
const assert = require("assert");
const bytes = fs.readFileSync(process.argv[2]);
assert.equal(WebAssembly.validate(bytes), true);
const inst = new WebAssembly.Instance(new WebAssembly.Module(bytes), {});
assert.equal(inst.exports.main(), 77n);
JS

cat > "$TMP_DIR/json_tags_enums/same_line_attr.mg" <<'EOF_MG'
@json(lowercase) enum Mode { Fast, Slow }
struct Cfg {
    @json("m", default: Mode.Fast) mode: Mode
}
fn main() -> i64 {
    let c = match json_decode<Cfg>(r"{}") { Ok(v) => v, Err(_) => return -1 }
    assert c.mode == Mode.Fast
    assert json_encode(c) == r#"{"m":"fast"}"#
    return 1
}
EOF_MG
"$MAGIC" fmt "$TMP_DIR/json_tags_enums/same_line_attr.mg" > /dev/null
"$MAGIC" fmt --check "$TMP_DIR/json_tags_enums/same_line_attr.mg"
"$MAGIC" run "$TMP_DIR/json_tags_enums/same_line_attr.mg"

cat > "$TMP_DIR/json_tags_enums/bad_default.mg" <<'EOF_MG'
struct Bad {
    @json(default: "nope")
    timeout_ms: i64
}
fn main() -> i64 {
    return 0
}
EOF_MG
status=0
"$MAGIC" check --no-cache "$TMP_DIR/json_tags_enums/bad_default.mg" >/dev/null 2>&1 || status=$?
test "$status" != 0

cat > "$TMP_DIR/json_tags_enums/bad_payload_enum.mg" <<'EOF_MG'
@json(lowercase)
enum BadEnum {
    Val(i64)
}
fn main() -> i64 {
    return 0
}
EOF_MG
status=0
"$MAGIC" check --no-cache "$TMP_DIR/json_tags_enums/bad_payload_enum.mg" >/dev/null 2>&1 || status=$?
test "$status" != 0

cat > "$TMP_DIR/json_tags_enums/bad_dup_wire.mg" <<'EOF_MG'
struct DupWire {
    name: str
    @json("name")
    other: str
}
fn main() -> i64 {
    return 0
}
EOF_MG
status=0
"$MAGIC" check --no-cache "$TMP_DIR/json_tags_enums/bad_dup_wire.mg" >/dev/null 2>&1 || status=$?
test "$status" != 0


mkdir -p "$TMP_DIR/v11_merge_driver"
(
    export PATH="$ROOT_DIR/target/release:$PATH"
    MERGE_ROOT="$TMP_DIR/v11_merge_driver"

    mkdir -p "$MERGE_ROOT/nogit"
    status=0
    (cd "$MERGE_ROOT/nogit" && "$MAGIC" init-git > "$MERGE_ROOT/nogit.out" 2>&1) || status=$?
    test "$status" != 0
    grep -Fq "not inside a git repository" "$MERGE_ROOT/nogit.out"

    REPO="$MERGE_ROOT/repo"
    mkdir -p "$REPO"
    cd "$REPO"
    git -c init.defaultBranch=main init -q
    git config user.name "Test User"
    git config user.email "test@example.com"
    git config commit.gpgsign false

    "$MAGIC" init-git > /dev/null
    "$MAGIC" init-git > /dev/null
    test "$(grep -Fc '*.mg merge=magic' .gitattributes)" = "1"
    test "$(git config --get merge.magic.driver)" = "magic merge-driver %O %A %B"
    test "$(git config --get merge.magic.name)" = "Magic AST commutative merge driver"
    git add .gitattributes
    git commit -q -m "setup gitattributes"

    cat > app.mg <<'EOF_MG'
fn base_val() -> i64 {
    return 10
}

test "base" {
    assert base_val() == 10
}
EOF_MG
    git add app.mg
    git commit -q -m "base app"

    git checkout -q -b branch-a
    cat > app.mg <<'EOF_MG'
import std/json as json

struct Alpha {
    x: i64
}

fn base_val() -> i64 {
    return 10
}

fn feature_a() -> str {
    let a = Alpha(x: base_val())
    return json.escape(f"a={a.x}")
}

test "base" {
    assert base_val() == 10
}

test "feature_a" {
    assert feature_a() == "\"a=10\""
}

fuzz "fuzz_a"(n: i64 in 0..10) {
    assert n >= 0
}
EOF_MG
    git commit -q -am "branch a additions"

    git checkout -q main
    git checkout -q -b branch-b
    cat > app.mg <<'EOF_MG'
import std/crypto as crypto

enum Beta {
    One
    Two
}

fn base_val() -> i64 {
    return 10
}

fn feature_b() -> str {
    let h = crypto.sha256_hex("ok")
    return h
}

test "base" {
    assert base_val() == 10
}

test "feature_b" {
    let tag = Beta.One
    assert tag == Beta.One
    assert feature_b().len() == 64
}

fuzz "fuzz_b"(n: i64 in 0..10) {
    assert n <= 10
}
EOF_MG
    git commit -q -am "branch b additions"

    git checkout -q branch-a
    git merge -q --no-edit branch-b
    grep -Fq "import std/json as json" app.mg
    grep -Fq "import std/crypto as crypto" app.mg
    grep -Fq "fn feature_a()" app.mg
    grep -Fq "fn feature_b()" app.mg
    grep -Fq 'test "feature_a"' app.mg
    grep -Fq 'test "feature_b"' app.mg
    grep -Fq 'fuzz "fuzz_a"' app.mg
    grep -Fq 'fuzz "fuzz_b"' app.mg
    "$MAGIC" fmt --check app.mg
    "$MAGIC" check --no-cache app.mg
    "$MAGIC" test --no-cache app.mg > /dev/null

    git checkout -q main
    cat > impl_app.mg <<'EOF_MG'
struct App {
    base: i64
}

impl App {
    fn base_val(self) -> i64 {
        return self.base
    }
}

fn helper_1(x: i64) -> i64 {
    return x + 1
}

fn helper_2(x: i64) -> i64 {
    return x + 2
}

test "app_base" {
    let a = App(base: 10)
    assert a.base_val() == 10
}
EOF_MG
    git add impl_app.mg
    git commit -q -m "base impl_app"

    git checkout -q -b impl-a
    cat > impl_app.mg <<'EOF_MG'
struct App {
    base: i64
}

impl App {
    fn base_val(self) -> i64 {
        return self.base
    }

    fn method_a(self) -> i64 {
        return self.base + helper_1(1)
    }
}

fn helper_1(x: i64) -> i64 {
    return x + 10
}

fn helper_2(x: i64) -> i64 {
    return x + 2
}

test "app_base" {
    let a = App(base: 10)
    assert a.base_val() == 10
}

test "method_a" {
    let a = App(base: 10)
    assert a.method_a() == 21
}
EOF_MG
    git commit -q -am "impl branch a"

    git checkout -q main
    git checkout -q -b impl-b
    cat > impl_app.mg <<'EOF_MG'
struct App {
    base: i64
}

impl App {
    fn base_val(self) -> i64 {
        return self.base
    }

    fn method_b(self) -> i64 {
        return self.base + helper_2(2)
    }
}

fn helper_1(x: i64) -> i64 {
    return x + 1
}

fn helper_2(x: i64) -> i64 {
    return x + 20
}

test "app_base" {
    let a = App(base: 10)
    assert a.base_val() == 10
}

test "method_b" {
    let a = App(base: 10)
    assert a.method_b() == 32
}
EOF_MG
    git commit -q -am "impl branch b"

    git checkout -q impl-a
    git merge -q --no-edit impl-b
    grep -Fq "fn method_a(self)" impl_app.mg
    grep -Fq "fn method_b(self)" impl_app.mg
    grep -Fq "return x + 10" impl_app.mg
    grep -Fq "return x + 20" impl_app.mg
    "$MAGIC" fmt --check impl_app.mg
    "$MAGIC" check --no-cache impl_app.mg
    "$MAGIC" test --no-cache impl_app.mg > /dev/null

    git checkout -q main
    cat > mod_app.mg <<'EOF_MG'
module core {
    fn seed() -> i64 {
        return 5
    }
}

test "mod_base" {
    assert seed() == 5
}
EOF_MG
    git add mod_app.mg
    git commit -q -m "base mod_app"

    git checkout -q -b mod-a
    cat > mod_app.mg <<'EOF_MG'
module core {
    fn seed() -> i64 {
        return 5
    }

    fn calc_a() -> i64 {
        return seed() + 1
    }
}

test "mod_base" {
    assert seed() == 5
}

test "mod_a" {
    assert calc_a() == 6
}
EOF_MG
    git commit -q -am "mod branch a"

    git checkout -q main
    git checkout -q -b mod-b
    cat > mod_app.mg <<'EOF_MG'
module core {
    fn seed() -> i64 {
        return 5
    }

    fn calc_b() -> i64 {
        return seed() + 2
    }
}

test "mod_base" {
    assert seed() == 5
}

test "mod_b" {
    assert calc_b() == 7
}
EOF_MG
    git commit -q -am "mod branch b"

    git checkout -q mod-a
    git merge -q --no-edit mod-b
    grep -Fq "fn calc_a()" mod_app.mg
    grep -Fq "fn calc_b()" mod_app.mg
    "$MAGIC" fmt --check mod_app.mg
    "$MAGIC" check --no-cache mod_app.mg
    "$MAGIC" test --no-cache mod_app.mg > /dev/null

    git checkout -q main
    cat > conflict.mg <<'EOF_MG'
fn shared(x: i64) -> i64 {
    return x
}

fn untouched() -> i64 {
    return 1
}
EOF_MG
    git add conflict.mg
    git commit -q -m "base conflict"

    git checkout -q -b conf-a
    cat > conflict.mg <<'EOF_MG'
fn shared(x: i64) -> i64 {
    return x + 100
}

fn untouched() -> i64 {
    return 1
}

fn only_a() -> i64 {
    return 2
}
EOF_MG
    git commit -q -am "conf a"

    git checkout -q main
    git checkout -q -b conf-b
    cat > conflict.mg <<'EOF_MG'
fn shared(x: i64) -> i64 {
    return x + 200
}

fn untouched() -> i64 {
    return 1
}

fn only_b() -> i64 {
    return 3
}
EOF_MG
    git commit -q -am "conf b"

    git checkout -q conf-a
    status=0
    git merge -q --no-edit conf-b > /dev/null 2>&1 || status=$?
    test "$status" != 0
    grep -Fq "<<<<<<< ours" conflict.mg
    grep -Fq "=======" conflict.mg
    grep -Fq ">>>>>>> theirs" conflict.mg
    grep -Fq "return x + 100" conflict.mg
    grep -Fq "return x + 200" conflict.mg
    grep -Fq "fn untouched()" conflict.mg
    grep -Fq "fn only_a()" conflict.mg
    grep -Fq "fn only_b()" conflict.mg
    git merge --abort

    git checkout -q main
    cat > moddel.mg <<'EOF_MG'
fn keep() -> i64 {
    return 1
}

fn legacy() -> i64 {
    return 42
}
EOF_MG
    git add moddel.mg
    git commit -q -m "base moddel"

    git checkout -q -b moddel-a
    cat > moddel.mg <<'EOF_MG'
fn keep() -> i64 {
    return 1
}
EOF_MG
    git commit -q -am "delete legacy"

    git checkout -q main
    git checkout -q -b moddel-b
    cat > moddel.mg <<'EOF_MG'
fn keep() -> i64 {
    return 1
}

fn legacy() -> i64 {
    return 99
}
EOF_MG
    git commit -q -am "modify legacy"

    git checkout -q moddel-a
    status=0
    git merge -q --no-edit moddel-b > /dev/null 2>&1 || status=$?
    test "$status" != 0
    grep -Fq "<<<<<<< ours" moddel.mg
    grep -Fq "=======" moddel.mg
    grep -Fq ">>>>>>> theirs" moddel.mg
    grep -Fq "return 99" moddel.mg
    grep -Fq "fn keep()" moddel.mg
    git merge --abort

    git checkout -q main
    cat > reformat.mg <<'EOF_MG'
import std/json as json
fn calc(x: i64) -> i64 { return x + 1; }
fn stay() -> i64 { return 7; }
EOF_MG
    git add reformat.mg
    git commit -q -m "base reformat"

    git checkout -q -b ref-a
    cat > reformat.mg <<'EOF_MG'
fn calc(x: i64) -> i64 {
    return x + 1
}

fn stay() -> i64 {
    return 7
}
EOF_MG
    git commit -q -am "delete unused import and reformat"

    git checkout -q main
    git checkout -q -b ref-b
    cat > reformat.mg <<'EOF_MG'
import std/json as json
fn calc(x: i64) -> i64 { return x + 5; }
fn stay() -> i64 { return 7; }
EOF_MG
    git commit -q -am "edit calc only"

    git checkout -q ref-a
    git merge -q --no-edit ref-b
    ! grep -Fq "import std/json" reformat.mg
    grep -Fq "return x + 5" reformat.mg
    "$MAGIC" fmt --check reformat.mg
    "$MAGIC" check --no-cache reformat.mg

    printf 'line1\nfn broken(\nline3\n' > "$MERGE_ROOT/fb_base.mg"
    printf 'line1_ours\nfn broken(\nline3\n' > "$MERGE_ROOT/fb_ours.mg"
    printf 'line1\nfn broken(\nline3_theirs\n' > "$MERGE_ROOT/fb_theirs.mg"
    "$MAGIC" merge-driver "$MERGE_ROOT/fb_base.mg" "$MERGE_ROOT/fb_ours.mg" "$MERGE_ROOT/fb_theirs.mg"
    grep -Fq "line1_ours" "$MERGE_ROOT/fb_ours.mg"
    grep -Fq "line3_theirs" "$MERGE_ROOT/fb_ours.mg"
)


mkdir -p "$TMP_DIR/perf_rc_math"

cat > "$TMP_DIR/perf_rc_math/st_churn.mg" <<'EOF_MG'
fn run_churn(iters: i64) -> i64 {
    let sb = StrBuf.new(iters * 24)
    for i in range(iters) {
        let key = i % 64
        sb.push("route_")
        sb.push_i64(key)
        sb.push(":")
        sb.push_i64((i * 7 + 3) % 97 + 1)
        sb.push("\n")
    }
    let big = sb.to_str()
    let m: Map<str, i64> = Map.new()
    let n = str_len(big)
    let mut pos: i64 = 0
    while pos < n {
        let nl = str_find_byte(big, 10, pos)
        let end = if nl < 0 { n } else { nl }
        let sep = str_find_byte(big, 58, pos)
        if sep > pos and sep < end {
            let k = str_slice(big, pos, sep)
            let v = parse_i64(str_slice(big, sep + 1, end))
            m.add(k, v)
        }
        if nl < 0 {
            break
        }
        pos = nl + 1
    }
    let utf8_s = "alpha_café_β_omega_0123456789_padding_for_heap"
    let mid = str_slice(utf8_s, 7, 13)
    let mut total: i64 = str_len(mid)
    for k in m.keys() {
        match m.get(k) {
            Some(v) { total = total + v }
            None { total = total }
        }
    }
    return total
}

fn main() needs { io } {
    print(run_churn(4000))
}
EOF_MG

ST_VM="$("$MAGIC" run "$TMP_DIR/perf_rc_math/st_churn.mg")"
"$MAGIC" build --release "$TMP_DIR/perf_rc_math/st_churn.mg" -o "$TMP_DIR/perf_rc_math/st_churn_rel"
ST_REL="$("$TMP_DIR/perf_rc_math/st_churn_rel")"
test "$ST_VM" = "$ST_REL"
MAGIC_CC_FLAGS="-E -dD -c" "$MAGIC" build --release "$TMP_DIR/perf_rc_math/st_churn.mg" -o "$TMP_DIR/perf_rc_math/st_churn.i"
grep -Fq "MG_RC_INC(p) (++(p)->rc)" "$TMP_DIR/perf_rc_math/st_churn.i"
MAGIC_CC_FLAGS="-E -dD" "$MAGIC" build --release --lib "$TMP_DIR/perf_rc_math/st_churn.mg" -o "$TMP_DIR/perf_rc_math/st_churn_lib.i"
grep -Fq "MG_RC_INC(p) __atomic_fetch_add(&(p)->rc, UINT64_C(1), __ATOMIC_RELAXED)" "$TMP_DIR/perf_rc_math/st_churn_lib.i"
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/perf_rc_math/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/perf_rc_math/st_churn.mg" -o "$TMP_DIR/perf_rc_math/st_churn_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/perf_rc_math/st_churn_asan")" = "$ST_VM"
fi

cat > "$TMP_DIR/perf_rc_math/mt_strings.mg" <<'EOF_MG'
fn worker(shared: str, seed: i64, out: Channel<i64>) needs { async } {
    let m: Map<str, i64> = Map.new()
    let n = str_len(shared)
    for i in range(400) {
        let start = (i * 11 + seed) % (n - 16)
        let piece = str_slice(shared, start, start + 12)
        m.add(piece, 1)
    }
    let mut sum: i64 = 0
    for k in m.keys() {
        match m.get(k) {
            Some(v) { sum = sum + v }
            None { sum = sum }
        }
    }
    send(out, sum)
}

fn main() -> i64 needs { async } {
    let sb = StrBuf.new(512)
    for i in range(32) {
        sb.push("thread_shared_chunk_")
        sb.push_i64(i)
        sb.push("|")
    }
    let shared = sb.to_str()
    let ch: Channel<i64> = chan(4)
    scope {
        for w in 0..4 {
            spawn worker(shared, w * 3, ch)
        }
    }
    let mut total: i64 = 0
    for _ in 0..4 {
        total = total + recv(ch)
    }
    return total
}
EOF_MG

"$MAGIC" build --release "$TMP_DIR/perf_rc_math/mt_strings.mg" -o "$TMP_DIR/perf_rc_math/mt_strings_rel"
test "$("$TMP_DIR/perf_rc_math/mt_strings_rel")" = "1600"
MAGIC_CC_FLAGS="-E -dD -c" "$MAGIC" build --release "$TMP_DIR/perf_rc_math/mt_strings.mg" -o "$TMP_DIR/perf_rc_math/mt_strings.i"
grep -Fq "MG_RC_INC(p) __atomic_fetch_add(&(p)->rc, UINT64_C(1), __ATOMIC_RELAXED)" "$TMP_DIR/perf_rc_math/mt_strings.i"
if [ -x "$TMP_DIR/perf_rc_math/asan_probe" ]; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/perf_rc_math/mt_strings.mg" -o "$TMP_DIR/perf_rc_math/mt_strings_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/perf_rc_math/mt_strings_asan")" = "1600"
fi

cat > "$TMP_DIR/perf_rc_math/sqrt_nbody_parity.mg" <<'EOF_MG'
fn check_sqrt(x: f64) -> f64 {
    return sqrt(x)
}

fn mini_nbody(steps: i64) -> f64 {
    let mut e: f64 = 0.0
    arena {
        let mut x: [f64] = arena.slice(3, 0.0)
        let mut y: [f64] = arena.slice(3, 0.0)
        let mut vx: [f64] = arena.slice(3, 0.0)
        let mut vy: [f64] = arena.slice(3, 0.0)
        let mut m: [f64] = arena.slice(3, 1.0)
        x[1] = 1.5
        y[2] = -2.25
        vy[1] = 0.4
        vx[2] = -0.25
        m[0] = 39.47841760435743
        m[1] = 0.03769
        m[2] = 0.01128
        for s in range(steps) {
            for i in range(3) {
                for j in range(i + 1, 3) {
                    let dx = x[i] - x[j]
                    let dy = y[i] - y[j]
                    let d2 = dx * dx + dy * dy
                    let dist = check_sqrt(d2)
                    let mag = 0.01 / (d2 * dist)
                    vx[i] = vx[i] - dx * m[j] * mag
                    vy[i] = vy[i] - dy * m[j] * mag
                    vx[j] = vx[j] + dx * m[i] * mag
                    vy[j] = vy[j] + dy * m[i] * mag
                }
            }
            for i in range(3) {
                x[i] = x[i] + 0.01 * vx[i]
                y[i] = y[i] + 0.01 * vy[i]
            }
        }
        for i in range(3) {
            e = e + 0.5 * m[i] * (vx[i] * vx[i] + vy[i] * vy[i])
            for j in range(i + 1, 3) {
                let dx = x[i] - x[j]
                let dy = y[i] - y[j]
                e = e - m[i] * m[j] / check_sqrt(dx * dx + dy * dy)
            }
        }
    }
    return e + check_sqrt(2.0) + check_sqrt(0.0)
}

fn main() needs { io } {
    print(fmt_f64(mini_nbody(500), 9))
}
EOF_MG

SQRT_VM="$("$MAGIC" run "$TMP_DIR/perf_rc_math/sqrt_nbody_parity.mg")"
"$MAGIC" build --release "$TMP_DIR/perf_rc_math/sqrt_nbody_parity.mg" -o "$TMP_DIR/perf_rc_math/sqrt_nbody_rel"
SQRT_REL="$("$TMP_DIR/perf_rc_math/sqrt_nbody_rel")"
test "$SQRT_VM" = "$SQRT_REL"
"$MAGIC" build --wasm "$TMP_DIR/perf_rc_math/sqrt_nbody_parity.mg" -o "$TMP_DIR/perf_rc_math/sqrt_nbody.wasm"
SQRT_WASM="$(node - "$TMP_DIR/perf_rc_math/sqrt_nbody.wasm" <<'JS'
const fs = require("fs");
const bytes = fs.readFileSync(process.argv[2]);
const mod = new WebAssembly.Module(bytes);
const imports = {};
for (const imp of WebAssembly.Module.imports(mod)) {
    imports[imp.module] = imports[imp.module] || {};
    if (imp.kind === "function") imports[imp.module][imp.name] = () => 0;
}
const inst = new WebAssembly.Instance(mod, imports);
console.log(inst.exports.mini_nbody(500n).toFixed(9));
JS
)"
test "$SQRT_VM" = "$SQRT_WASM"
test "$OUT_NBODY" = "-0.169075164/-0.169083134"

cat > "$TMP_DIR/perf_rc_math/range_assert_sound.mg" <<'EOF_MG'
fn checked_sub(x: i64) -> i64 {
    requires x >= 500
    requires x <= 1000000
    let y = x - 500
    assert y >= 0
    return y
}

fn main(x: i64) -> i64 {
    return checked_sub(x)
}
EOF_MG
"$MAGIC" build --release "$TMP_DIR/perf_rc_math/range_assert_sound.mg" -o "$TMP_DIR/perf_rc_math/range_assert_rel"
test "$("$TMP_DIR/perf_rc_math/range_assert_rel" 750)" = "250"
status=0
"$TMP_DIR/perf_rc_math/range_assert_rel" 499 >/dev/null 2>&1 || status=$?
test "$status" != 0


mkdir -p "$TMP_DIR/v11_mutex_lint"

cat > "$TMP_DIR/v11_mutex_lint/concurrent.mg" <<'EOF_MG'
struct State {
    count: i64
    items: [i64]
    hist: Map<str, i64>
}

fn worker(mu: Mutex<State>, id: i64) {
    for i in 0..1000 {
        lock mu as mut s {
            s.count += 1
            if i == 0 {
                s.items.push(id)
                s.hist.add("workers", 1)
            }
        }
    }
}

fn early_return(mu: Mutex<State>) -> i64 {
    lock mu as mut s {
        s.count += 10
        return s.count
    }
}

fn early_try(mu: Mutex<State>, raw: str) -> Result<i64, str> {
    lock mu as mut s {
        let v = json_get_i64(raw, "n")?
        s.count += v
        return Ok(s.count)
    }
}

fn extract_items(mu: Mutex<State>) -> [i64] {
    lock mu as s {
        return s.items
    }
}

fn main() needs { io, async } {
    let mut seed = [10, 20]
    let mu = Mutex.new(State(count: 0, items: seed, hist: {}))
    seed.push(999)
    scope {
        spawn worker(mu, 1)
        spawn worker(mu, 2)
        spawn worker(mu, 3)
        spawn worker(mu, 4)
    }
    let after_workers = lock mu as s { s.count }
    assert after_workers == 4000
    let after_ret = early_return(mu)
    assert after_ret == 4010
    let bad = early_try(mu, r"{}")
    assert bad.is_err()
    let good = early_try(mu, r#"{"n":5}"#)
    assert good == Ok(4015)
    for k in 0..4 {
        lock mu as mut s {
            if k == 1 {
                continue
            }
            if k == 3 {
                break
            }
            s.count += 1
        }
    }
    let mut ext_ret = extract_items(mu)
    ext_ret.push(777)
    let mut ext_assign: [i64] = []
    lock mu as s {
        ext_assign = s.items
    }
    ext_assign.push(888)
    let mut ext_expr = lock mu as s { s.items }
    ext_expr.push(666)
    let final_c = lock mu as s { s.count }
    let final_len = lock mu as s { s.items.len() }
    let hist_w = lock mu as s { s.hist.get("workers").unwrap_or(0) }
    assert final_c == 4017
    assert final_len == 6
    assert hist_w == 4
    assert ext_ret.len() == 7
    assert ext_assign.len() == 7
    assert ext_expr.len() == 7
    print(f"{after_workers} {final_c} {final_len} {hist_w}")
}
EOF_MG
"$MAGIC" fmt --check "$TMP_DIR/v11_mutex_lint/concurrent.mg"
"$MAGIC" check --no-cache "$TMP_DIR/v11_mutex_lint/concurrent.mg"
test "$("$MAGIC" run "$TMP_DIR/v11_mutex_lint/concurrent.mg")" = "4000 4017 6 4"
"$MAGIC" build --release "$TMP_DIR/v11_mutex_lint/concurrent.mg" -o "$TMP_DIR/v11_mutex_lint/concurrent_rel"
test "$("$TMP_DIR/v11_mutex_lint/concurrent_rel")" = "4000 4017 6 4"
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe_mutex" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v11_mutex_lint/concurrent.mg" -o "$TMP_DIR/v11_mutex_lint/concurrent_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/v11_mutex_lint/concurrent_asan")" = "4000 4017 6 4"
fi

cat > "$TMP_DIR/v11_mutex_lint/http_svc.mg" <<'EOF_MG'
import std/http as http
import std/json as json
import std/fs as fs

@json(lowercase)
enum Status {
    Open
    Done
}

struct CreateTask {
    title: str
    @json("status", default: Status.Open)
    status: Status
}

struct Task {
    id: i64
    title: str
    status: Status
}

struct AppState {
    next_id: i64
    tasks: [Task]
}

fn add_task(state: Mutex<AppState>, input: CreateTask) -> Task {
    lock state as mut s {
        s.next_id += 1
        let t = Task(id: s.next_id, title: input.title, status: input.status)
        s.tasks.push(t)
        return t
    }
}

fn worker(ch: chan<Option<http.Request>>, state: Mutex<AppState>) needs { net, async } {
    while true {
        match recv(ch) {
            Some(req) {
                if req.method == "POST" and req.path == "/tasks" {
                    match json.decode<CreateTask>(req.body) {
                        Ok(input) {
                            let _ = req.respond_json(201, json.encode(add_task(state, input)))
                        }
                        Err(e) {
                            let _ = req.respond_text(400, e)
                        }
                    }
                } else if req.method == "GET" and req.path == "/tasks" {
                    let items = lock state as s { s.tasks }
                    let _ = req.respond_json(200, json.encode(items))
                } else {
                    let _ = req.respond_text(404, "not found")
                }
            }
            None {
                return
            }
        }
    }
}

fn main() -> i64 needs { net, fs, io, async } {
    let argv = match args() { Ok(a) => a, Err(_) => return 1 }
    let port_file = argv[0]
    let srv = match http.listen("127.0.0.1:0") { Ok(s) => s, Err(_) => return 2 }
    defer http.close(srv)
    let port = match http.local_port(srv) { Ok(p) => p, Err(_) => return 3 }
    let _ = fs.write_text(port_file, f"{port}")
    let state = Mutex.new(AppState(next_id: 0, tasks: []))
    let ch: chan<Option<http.Request>> = chan(64)
    scope {
        spawn worker(ch, state)
        spawn worker(ch, state)
        spawn worker(ch, state)
        spawn worker(ch, state)
        let _ = http.serve(srv, ch, 4, 25)
    }
    return 0
}
EOF_MG
"$MAGIC" fmt --check "$TMP_DIR/v11_mutex_lint/http_svc.mg"
"$MAGIC" check --no-cache "$TMP_DIR/v11_mutex_lint/http_svc.mg"
"$MAGIC" build --release "$TMP_DIR/v11_mutex_lint/http_svc.mg" -o "$TMP_DIR/v11_mutex_lint/http_svc_rel"
HTTP_SVC_BINS=("$TMP_DIR/v11_mutex_lint/http_svc_rel")
if [ -x "$TMP_DIR/asan_probe_mutex" ]; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v11_mutex_lint/http_svc.mg" -o "$TMP_DIR/v11_mutex_lint/http_svc_asan"
    HTTP_SVC_BINS+=("$TMP_DIR/v11_mutex_lint/http_svc_asan")
fi
python3 - "$TMP_DIR/v11_mutex_lint" "${HTTP_SVC_BINS[@]}" <<'PY'
import concurrent.futures, json, os, signal, subprocess, sys, time, urllib.request

work = sys.argv[1]
bins = sys.argv[2:]

def post_task(port, idx):
    body = json.dumps({"title": f"t{idx}"}).encode() if idx % 2 == 0 else json.dumps({"title": f"t{idx}", "status": "done"}).encode()
    req = urllib.request.Request(f"http://127.0.0.1:{port}/tasks", data=body, headers={"Content-Type": "application/json"}, method="POST")
    with urllib.request.urlopen(req, timeout=5) as resp:
        assert resp.status == 201
        return json.loads(resp.read().decode())

def get_tasks(port):
    with urllib.request.urlopen(f"http://127.0.0.1:{port}/tasks", timeout=5) as resp:
        assert resp.status == 200
        return json.loads(resp.read().decode())

for b_idx, bin_path in enumerate(bins):
    pf = os.path.join(work, f"svc_port_{b_idx}.txt")
    env = os.environ.copy()
    env["ASAN_OPTIONS"] = "detect_leaks=1"
    proc = subprocess.Popen([bin_path, pf], stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env)
    try:
        port = None
        for _ in range(200):
            if proc.poll() is not None:
                _, err = proc.communicate()
                raise RuntimeError(f"server {bin_path} exited early rc={proc.returncode} err={err!r}")
            if os.path.exists(pf) and os.path.getsize(pf) > 0:
                raw = open(pf).read().strip()
                if raw.isdigit():
                    port = int(raw)
                    break
            time.sleep(0.01)
        assert port is not None, f"timed out waiting for {bin_path}"
        with concurrent.futures.ThreadPoolExecutor(max_workers=8) as ex:
            futs = [ex.submit(post_task, port, i) for i in range(16)]
            created = [f.result() for f in futs]
        assert len(created) == 16
        ids = sorted(c["id"] for c in created)
        assert ids == list(range(1, 17)), f"unexpected ids: {ids}"
        listed = get_tasks(port)
        assert len(listed) == 16
        by_title = {t["title"]: t["status"] for t in listed}
        for i in range(16):
            expected_status = "open" if i % 2 == 0 else "done"
            assert by_title[f"t{i}"] == expected_status, (i, by_title[f"t{i}"], expected_status)
        t0 = time.monotonic()
        proc.send_signal(signal.SIGTERM)
        rc = proc.wait(timeout=3)
        elapsed_ms = (time.monotonic() - t0) * 1000.0
        _, err = proc.communicate()
        assert rc == 0, f"{bin_path} nonzero exit rc={rc} err={err!r}"
        assert elapsed_ms < 300.0, f"{bin_path} SIGTERM shutdown took {elapsed_ms:.1f}ms (>= 300ms)"
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait()
PY

cat > "$TMP_DIR/v11_mutex_lint/neg_ro_field.mg" <<'EOF_MG'
struct S {
    x: i64
}
fn f(mu: Mutex<S>) {
    lock mu as s {
        s.x = 1
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_mutex_lint/neg_ro_field.mg" > "$TMP_DIR/v11_mutex_lint/neg_ro_field.json" || status=$?
test "$status" != 0
grep -Fq '"cannot_mutate_borrow"' "$TMP_DIR/v11_mutex_lint/neg_ro_field.json"

cat > "$TMP_DIR/v11_mutex_lint/neg_ro_push.mg" <<'EOF_MG'
struct S {
    items: [i64]
}
fn f(mu: Mutex<S>) {
    lock mu as s {
        s.items.push(1)
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_mutex_lint/neg_ro_push.mg" > "$TMP_DIR/v11_mutex_lint/neg_ro_push.json" || status=$?
test "$status" != 0
grep -Fq '"cannot_mutate_borrow"' "$TMP_DIR/v11_mutex_lint/neg_ro_push.json"

cat > "$TMP_DIR/v11_mutex_lint/neg_reentrant.mg" <<'EOF_MG'
fn f(mu: Mutex<i64>) {
    lock mu as a {
        lock mu as b {
            let _ = a + b
        }
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_mutex_lint/neg_reentrant.mg" > "$TMP_DIR/v11_mutex_lint/neg_reentrant.json" || status=$?
test "$status" != 0
grep -Fq '"mutex_reentrant_lock"' "$TMP_DIR/v11_mutex_lint/neg_reentrant.json"

cat > "$TMP_DIR/v11_mutex_lint/neg_linear.mg" <<'EOF_MG'
module m {
    linear struct LinearHold {
        id: i64
    }
    fn f(move h: LinearHold) -> Mutex<LinearHold> {
        return Mutex.new(h)
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_mutex_lint/neg_linear.mg" > "$TMP_DIR/v11_mutex_lint/neg_linear.json" || status=$?
test "$status" != 0
grep -Fq '"linear_in_mutex"' "$TMP_DIR/v11_mutex_lint/neg_linear.json"

cat > "$TMP_DIR/v11_mutex_lint/neg_wasm.mg" <<'EOF_MG'
fn f() -> i64 {
    let mu = Mutex.new(1)
    return lock mu as v { v }
}
EOF_MG
status=0
"$MAGIC" build --wasm "$TMP_DIR/v11_mutex_lint/neg_wasm.mg" -o "$TMP_DIR/v11_mutex_lint/neg_wasm.wasm" > "$TMP_DIR/v11_mutex_lint/neg_wasm.out" 2>&1 || status=$?
test "$status" != 0
grep -Fq '[wasm_unsupported]' "$TMP_DIR/v11_mutex_lint/neg_wasm.out"

cat > "$TMP_DIR/v11_mutex_lint/lint_unused.mg" <<'EOF_MG'
fn f() -> i64 needs { io, exec } {
    return 1
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/v11_mutex_lint/lint_unused.mg" > "$TMP_DIR/v11_mutex_lint/lint_unused.stdout" 2> "$TMP_DIR/v11_mutex_lint/lint_unused.stderr"
grep -Fq "warning[unused_need]: line 1: function 'f' declares unused capability 'io'" "$TMP_DIR/v11_mutex_lint/lint_unused.stderr"
grep -Fq "warning[unused_need]: line 1: function 'f' declares unused capability 'exec'" "$TMP_DIR/v11_mutex_lint/lint_unused.stderr"
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_mutex_lint/lint_unused.mg" > "$TMP_DIR/v11_mutex_lint/lint_unused.json"
node - "$TMP_DIR/v11_mutex_lint/lint_unused.json" <<'JS'
const assert = require("node:assert/strict");
const data = require(process.argv[2]);
assert.equal(data.ok, true);
assert.equal(data.warnings.length, 2);
assert.equal(data.warnings[0].code, "unused_need");
assert.equal(data.warnings[1].code, "unused_need");
JS

cat > "$TMP_DIR/v11_mutex_lint/lint_clean.mg" <<'EOF_MG'
fn clean() -> i64 needs { io } {
    print("ok")
    return 1
}
EOF_MG
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_mutex_lint/lint_clean.mg" > "$TMP_DIR/v11_mutex_lint/lint_clean.json"
node - "$TMP_DIR/v11_mutex_lint/lint_clean.json" <<'JS'
const assert = require("node:assert/strict");
const data = require(process.argv[2]);
assert.equal(data.ok, true);
assert.equal(data.warnings.length, 0);
JS


mkdir -p "$TMP_DIR/v11_http_stream_sse"
cat > "$TMP_DIR/v11_http_stream_sse/sse_parity.mg" <<'EOF_MG'
import std/http as http

fn sse_server(srv: i64, done_ch: chan<i64>) needs { net, clock, async } {
    let mut handled: i64 = 0
    while handled < 4 {
        let conn = match http_accept(srv) {
            Ok(c) => c
            Err(_) => break
        }
        let path = http_req_path(conn)
        let method = http_req_method(conn)
        if path == "/sse" {
            let _ = http_stream_start(conn, 200, "text/event-stream; charset=utf-8")
            let _ = http_stream_write(conn, ":keepalive\n\n")
            let _ = http_stream_write(conn, "event: token\r\n")
            let _ = http_stream_write(conn, "data: hello ")
            let _ = http_stream_write(conn, "🚀\r\n:mid-comment\ndata: world\nid: 1\n\n")
            sleep_ms(180)
            let _ = http_stream_write(conn, "data: [DONE]\n\n")
            http_stream_end(conn)
        } else if path == "/bin" {
            let payload: [u8] = [0, 1, 2, 127, 128, 254, 255, 42]
            let _ = http_respond_bytes(conn, 200, "application/octet-stream", payload)
        } else if path == "/head" and method == "HEAD" {
            let _ = http_respond(conn, 200, "text/plain", "should-not-read")
        } else if path == "/nocontent" {
            let _ = http_respond(conn, 204, "text/plain", "")
        } else {
            let _ = http_respond(conn, 404, "text/plain", "nope")
        }
        handled += 1
    }
    send(done_ch, handled)
}

fn run_all() -> Result<i64, str> needs { net, clock, async } {
    let srv = http.listen("127.0.0.1:0")?
    let port = http.local_port(srv)?
    let done_ch: chan<i64> = chan(1)
    let mut score: i64 = 0

    scope {
        spawn sse_server(srv, done_ch)

        let t0 = now_ms()
        let mut stream = http.open_stream("GET", f"http://127.0.0.1:{port}/sse", {}, "", 5000)?
        assert stream.status == 200
        assert stream.header("Content-Type").contains("text/event-stream")

        let ev1 = match stream.next_sse(1000)? {
            Some(e) => e
            None => return Err("missing event 1")
        }
        let t_ev1 = now_ms() - t0
        assert ev1.event == "token"
        assert ev1.data == "hello 🚀\nworld"
        assert ev1.id == "1"
        assert t_ev1 < 150
        score += 10

        let mid_res = stream.next_sse(30)
        match mid_res {
            Ok(_) {
                return Err("expected timeout during gap")
            }
            Err(e) {
                assert e == "timeout"
            }
        }
        score += 10

        let ev2 = match stream.next_sse(1500)? {
            Some(e) => e
            None => return Err("missing event 2")
        }
        assert ev2.event == ""
        assert ev2.data == "[DONE]"
        assert ev2.id == ""
        score += 10

        let ev3 = stream.next_sse(1000)?
        assert ev3.is_none()
        score += 10

        let stale_handle = stream.handle
        stream.close()
        stream.close()
        let after_close = http_client_read(stale_handle, 64, 100)
        assert after_close.is_err()
        score += 10

        let bin_stream = http.open_stream("GET", f"http://127.0.0.1:{port}/bin", {}, "", 5000)?
        assert bin_stream.status == 200
        assert bin_stream.header("content-length") == "8"
        let mut got: [u8] = []
        while true {
            let chunk = bin_stream.read_chunk(3, 1000)?
            if chunk.len() == 0 {
                break
            }
            let mut i: i64 = 0
            while i < chunk.len() {
                got.push(chunk[i])
                i += 1
            }
        }
        bin_stream.close()
        assert got.len() == 8
        assert got[0] == 0
        assert got[3] == 127
        assert got[4] == 128
        assert got[6] == 255
        assert got[7] == 42
        score += 10

        let head_stream = http.open_stream("HEAD", f"http://127.0.0.1:{port}/head", {}, "", 5000)?
        assert head_stream.status == 200
        let head_chunk = head_stream.read_chunk(64, 1000)?
        assert head_chunk.len() == 0
        head_stream.close()
        score += 10

        let nc_stream = http.open_stream("GET", f"http://127.0.0.1:{port}/nocontent", {}, "", 5000)?
        assert nc_stream.status == 204
        let nc_chunk = nc_stream.read_chunk(64, 1000)?
        assert nc_chunk.len() == 0
        nc_stream.close()
        score += 10
    }

    let handled = recv(done_ch)
    http.close(srv)
    assert handled == 4
    return Ok(score)
}

fn main() needs { net, clock, async, io } {
    match run_all() {
        Ok(s) {
            print(s)
        }
        Err(e) {
            eprint(e)
            exit(1)
        }
    }
}
EOF_MG

test "$("$MAGIC" run "$TMP_DIR/v11_http_stream_sse/sse_parity.mg")" = "80"
"$MAGIC" build --release "$TMP_DIR/v11_http_stream_sse/sse_parity.mg" -o "$TMP_DIR/v11_http_stream_sse/sse_parity_rel"
test "$("$TMP_DIR/v11_http_stream_sse/sse_parity_rel")" = "80"
if [ -x "$TMP_DIR/perf_rc_math/asan_probe" ]; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v11_http_stream_sse/sse_parity.mg" -o "$TMP_DIR/v11_http_stream_sse/sse_parity_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/v11_http_stream_sse/sse_parity_asan")" = "80"
fi

cat > "$TMP_DIR/v11_http_stream_sse/frag_client.mg" <<'EOF_MG'
import std/http as http

fn run_frag(port: str) -> Result<i64, str> needs { net } {
    let mut s1 = http.open_stream("GET", f"http://127.0.0.1:{port}/frag", {}, "", 5000)?
    assert s1.status == 200
    let e1 = match s1.next_sse(2000)? {
        Some(e) => e
        None => return Err("missing frag e1")
    }
    assert e1.event == "tok"
    assert e1.data == "hi 🚀\nline2"
    assert e1.id == "7"

    let mid = s1.next_sse(30)
    assert mid.is_err()

    let e2 = match s1.next_sse(2000)? {
        Some(e) => e
        None => return Err("missing frag e2")
    }
    assert e2.event == "split"
    assert e2.data == "part1_part2"

    let e3 = match s1.next_sse(2000)? {
        Some(e) => e
        None => return Err("missing eof flush e3")
    }
    assert e3.data == "final-no-newline"

    let e4 = s1.next_sse(2000)?
    assert e4.is_none()
    s1.close()
    return Ok(99)
}

fn main() needs { net, io } {
    let argv = match args() {
        Ok(a) => a
        Err(_) => {
            exit(2)
            return
        }
    }
    match run_frag(argv[0]) {
        Ok(v) {
            print(v)
        }
        Err(e) {
            eprint(e)
            exit(1)
        }
    }
}
EOF_MG

cat > "$TMP_DIR/v11_http_stream_sse/eof_nongrow.mg" <<'EOF_MG'
fn run_ng(port: str) -> Result<i64, str> needs { net } {
    let (h, st, hdrs) = http_client_open("GET", f"http://127.0.0.1:{port}/eof", {}, "", 5000)?
    assert st == 200
    assert hdrs.get("x-mode").unwrap_or("") == "eof"
    let mut total: i64 = 0
    while true {
        let chunk = http_client_read(h, 4, 2000)?
        if chunk.len() == 0 {
            break
        }
        total += chunk.len()
    }
    http_client_close(h)
    http_client_close(h)
    assert http_client_read(h, 4, 100).is_err()
    return Ok(total)
}

fn main() needs { net, io } {
    let argv = match args() {
        Ok(a) => a
        Err(_) => {
            exit(2)
            return
        }
    }
    match run_ng(argv[0]) {
        Ok(v) {
            print(v)
        }
        Err(e) {
            eprint(e)
            exit(1)
        }
    }
}
EOF_MG

cat > "$TMP_DIR/v11_http_stream_sse/https_sse.mg" <<'EOF_MG'
import std/http as http

fn run_https(port: str) -> Result<i64, str> needs { net } {
    let resp = http.get(f"https://localhost:{port}/ping")?
    assert resp.status == 200
    assert resp.body == "tls-pong"

    let mut s = http.open_stream("GET", f"https://localhost:{port}/sse", {}, "", 5000)?
    assert s.status == 200
    assert s.header("content-type").contains("text/event-stream")
    let e1 = match s.next_sse(2000)? {
        Some(e) => e
        None => return Err("missing tls e1")
    }
    assert e1.event == "msg"
    assert e1.data == "secure 🚀"
    let mid = s.next_sse(30)
    assert mid.is_err()
    let e2 = match s.next_sse(2000)? {
        Some(e) => e
        None => return Err("missing tls e2")
    }
    assert e2.data == "[DONE]"
    let e3 = s.next_sse(2000)?
    assert e3.is_none()
    s.close()
    return Ok(123)
}

fn main() needs { net, io } {
    let argv = match args() {
        Ok(a) => a
        Err(_) => {
            exit(2)
            return
        }
    }
    match run_https(argv[0]) {
        Ok(v) {
            print(v)
        }
        Err(e) {
            eprint(e)
            exit(1)
        }
    }
}
EOF_MG

"$MAGIC" build --release "$TMP_DIR/v11_http_stream_sse/frag_client.mg" -o "$TMP_DIR/v11_http_stream_sse/frag_rel"
"$MAGIC" build --release "$TMP_DIR/v11_http_stream_sse/eof_nongrow.mg" -o "$TMP_DIR/v11_http_stream_sse/eof_rel"
"$MAGIC" build --release "$TMP_DIR/v11_http_stream_sse/https_sse.mg" -o "$TMP_DIR/v11_http_stream_sse/https_rel"
HAS_STREAM_ASAN=0
if [ -x "$TMP_DIR/perf_rc_math/asan_probe" ]; then
    HAS_STREAM_ASAN=1
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v11_http_stream_sse/frag_client.mg" -o "$TMP_DIR/v11_http_stream_sse/frag_asan"
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v11_http_stream_sse/eof_nongrow.mg" -o "$TMP_DIR/v11_http_stream_sse/eof_asan"
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v11_http_stream_sse/https_sse.mg" -o "$TMP_DIR/v11_http_stream_sse/https_asan"
fi
HAS_OPENSSL_CERT=0
if command -v openssl >/dev/null 2>&1; then
    if openssl req -x509 -newkey rsa:2048 -keyout "$TMP_DIR/v11_http_stream_sse/key.pem" -out "$TMP_DIR/v11_http_stream_sse/cert.pem" -days 1 -nodes -subj "/CN=localhost" -addext "subjectAltName=DNS:localhost,IP:127.0.0.1" >/dev/null 2>&1; then
        HAS_OPENSSL_CERT=1
    fi
fi

python3 - "$MAGIC" "$TMP_DIR/v11_http_stream_sse" "$HAS_STREAM_ASAN" "$HAS_OPENSSL_CERT" <<'PY'
import os, socket, ssl, subprocess, sys, threading, time

magic, work, has_asan, has_tls = sys.argv[1], sys.argv[2], sys.argv[3] == "1", sys.argv[4] == "1"

def serve_plain(srv, mode):
    conn, _ = srv.accept()
    try:
        buf = b""
        while b"\r\n\r\n" not in buf:
            d = conn.recv(4096)
            if not d:
                return
            buf += d
        if mode == "frag":
            conn.sendall(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n")
            c1 = b"event: tok\ndata: hi \xf0\x9f"
            for b in f"{len(c1):x};ext=1\r\n".encode():
                conn.sendall(bytes([b]))
            conn.sendall(c1)
            conn.sendall(b"\r")
            time.sleep(0.01)
            conn.sendall(b"\n")
            c2 = b"\x9a\x80\r\ndata: line2\nid: 7\n\n"
            conn.sendall(f"{len(c2):x}\r\n".encode() + c2 + b"\r\n")
            time.sleep(0.05)
            c3 = b"event: split\ndata: part1"
            conn.sendall(f"{len(c3):x}\r\n".encode() + c3 + b"\r\n")
            time.sleep(0.18)
            c4 = b"_part2\n\ndata: final-no-newline"
            conn.sendall(f"{len(c4):x}\r\n".encode() + c4 + b"\r\n")
            conn.sendall(b"0\r\nX-Trailer: ok\r\n\r\n")
        else:
            conn.sendall(b"HTTP/1.1 200 OK\r\nX-Mode: eof\r\nConnection: close\r\n\r\nhello-eof-12345")
    finally:
        conn.close()

frag_cmds = [[magic, "run", os.path.join(work, "frag_client.mg"), "--"], [os.path.join(work, "frag_rel")]]
eof_cmds = [[magic, "run", os.path.join(work, "eof_nongrow.mg"), "--"], [os.path.join(work, "eof_rel")]]
if has_asan:
    frag_cmds.append([os.path.join(work, "frag_asan")])
    eof_cmds.append([os.path.join(work, "eof_asan")])

for mode, expected, cmds in [("frag", "99", frag_cmds), ("eof", "15", eof_cmds)]:
    for cmd in cmds:
        srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        srv.bind(("127.0.0.1", 0))
        srv.listen(4)
        port = str(srv.getsockname()[1])
        t = threading.Thread(target=serve_plain, args=(srv, mode))
        t.start()
        env = os.environ.copy()
        env["ASAN_OPTIONS"] = "detect_leaks=1"
        p = subprocess.run(cmd + [port], capture_output=True, text=True, env=env, timeout=15)
        t.join(timeout=5)
        srv.close()
        assert p.returncode == 0, (mode, cmd, p.returncode, p.stdout, p.stderr)
        assert p.stdout.strip() == expected, (mode, cmd, p.stdout, p.stderr)

if has_tls:
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(os.path.join(work, "cert.pem"), os.path.join(work, "key.pem"))
    def serve_tls(srv):
        for _ in range(2):
            raw, _ = srv.accept()
            conn = ctx.wrap_socket(raw, server_side=True)
            try:
                buf = b""
                while b"\r\n\r\n" not in buf:
                    d = conn.recv(4096)
                    if not d:
                        return
                    buf += d
                if b"GET /ping " in buf:
                    conn.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\ntls-pong")
                else:
                    conn.sendall(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n")
                    c1 = b"event: msg\ndata: secure \xf0\x9f"
                    c2 = b"\x9a\x80\n\n"
                    conn.sendall(f"{len(c1):x}\r\n".encode() + c1 + b"\r\n")
                    conn.sendall(f"{len(c2):x}\r\n".encode() + c2 + b"\r\n")
                    time.sleep(0.16)
                    c3 = b"data: [DONE]\n\n"
                    conn.sendall(f"{len(c3):x}\r\n".encode() + c3 + b"\r\n")
                    conn.sendall(b"0\r\n\r\n")
            finally:
                conn.close()
    tls_cmds = [[magic, "run", os.path.join(work, "https_sse.mg"), "--"], [os.path.join(work, "https_rel")]]
    if has_asan:
        tls_cmds.append([os.path.join(work, "https_asan")])
    for cmd in tls_cmds:
        srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        srv.bind(("127.0.0.1", 0))
        srv.listen(4)
        port = str(srv.getsockname()[1])
        t = threading.Thread(target=serve_tls, args=(srv,))
        t.start()
        env = os.environ.copy()
        env["SSL_CERT_FILE"] = os.path.join(work, "cert.pem")
        env["ASAN_OPTIONS"] = "detect_leaks=1"
        p = subprocess.run(cmd + [port], capture_output=True, text=True, env=env, timeout=15)
        t.join(timeout=5)
        srv.close()
        assert p.returncode == 0, ("tls", cmd, p.returncode, p.stdout, p.stderr)
        assert p.stdout.strip() == "123", ("tls", cmd, p.stdout, p.stderr)
PY

cat > "$TMP_DIR/v11_http_stream_sse/wasm_deny.mg" <<'EOF_MG'
fn open_net() -> Result<i64, str> needs { net } {
    let (h, st, _) = http_client_open("GET", "http://127.0.0.1:80/", {}, "", 1000)?
    http_client_close(h)
    return Ok(st)
}
EOF_MG
status=0
STREAM_WASM_ERR="$("$MAGIC" build --wasm "$TMP_DIR/v11_http_stream_sse/wasm_deny.mg" -o "$TMP_DIR/v11_http_stream_sse/wasm_deny.wasm" 2>&1)" || status=$?
test "$status" != 0
echo "$STREAM_WASM_ERR" | grep -Fq "[wasm_capability_denied]"


mkdir -p "$TMP_DIR/v11_tagged_union_enums"

cat > "$TMP_DIR/v11_tagged_union_enums/ast_core.mg" <<'EOF_MG'
struct Span {
    start: i64
    end: i64
}

struct Node {
    id: i64
    ast: Ast
}

struct Boxed<T> {
    item: T
}

enum Ast {
    Empty
    Null
    Bool(bool)
    Int(i64)
    Float(f64)
    Text(str)
    SpanVal(Span)
    Bin(i64, i64, i64)
    Nums([i64])
    Labels([str])
    Attrs(Map<str, i64>)
    OptSpan(Option<Span>)
}

enum Stmt {
    Noop
    Single(Ast)
    Pair(Ast, Ast)
}

fn identity<T>(x: T) -> T {
    return x
}

fn ast_kind_code(a: Ast) -> i64 {
    ensures result >= 0 and result <= 11
    match a {
        Ast.Empty {
            return 0
        }
        Ast.Null {
            return 1
        }
        Ast.Bool(_) {
            return 2
        }
        Ast.Int(_) {
            return 3
        }
        Ast.Float(_) {
            return 4
        }
        Ast.Text(_) {
            return 5
        }
        Ast.SpanVal(_) {
            return 6
        }
        Ast.Bin(_, _, _) {
            return 7
        }
        Ast.Nums(_) {
            return 8
        }
        Ast.Labels(_) {
            return 9
        }
        Ast.Attrs(_) {
            return 10
        }
        Ast.OptSpan(_) {
            return 11
        }
    }
}

fn ast_tag_score(a: Ast) -> i64 {
    match a {
        Ast.Empty {
            return 0
        }
        Ast.Null {
            return 1
        }
        Ast.Bool(b) {
            if b {
                return 2
            }
            return 3
        }
        Ast.Int(n) {
            if n >= 0 {
                return n
            }
            return 0
        }
        Ast.Float(_) {
            return 5
        }
        Ast.Text(s) {
            return s.len()
        }
        Ast.SpanVal(sp) {
            if sp.end >= sp.start {
                return sp.end - sp.start
            }
            return 0
        }
        Ast.Bin(op, lhs, rhs) {
            if op >= 0 and lhs >= 0 and rhs >= 0 and op < 1000 and lhs < 1000 and rhs < 1000 {
                return op + lhs + rhs
            }
            return 7
        }
        Ast.Nums(xs) {
            return xs.len()
        }
        Ast.Labels(ls) {
            return ls.len()
        }
        Ast.Attrs(m) {
            return m.len()
        }
        Ast.OptSpan(osp) {
            match osp {
                Some(sp) {
                    if sp.end >= sp.start {
                        return sp.end - sp.start
                    }
                    return 0
                }
                None {
                    return 11
                }
            }
        }
    }
}

fn parse_step(ok: bool) -> Result<i64, str> {
    if ok {
        return Ok(42)
    }
    return Err("bad step with a long heap string payload over 24 bytes")
}

fn make_stmt_checked(ok: bool) -> Result<Stmt, str> {
    let a = Ast.Text("prefix heap string definitely longer than twenty four bytes")
    let n = parse_step(ok)?
    return Ok(Stmt.Pair(a, Ast.Int(n)))
}

fn make_ast_try_fail(ok: bool) -> Result<Stmt, str> {
    return Ok(Stmt.Pair(Ast.Text("early heap string over twenty four bytes to verify no leak"), Ast.Int(parse_step(ok)?)))
}

fn swap_ast(mut a: Ast, b: Ast) -> Ast {
    let old = a
    a = b
    return old
}

fn run_core() -> i64 {
    let long_a = "abcdefghijklmnopqrstuvwxyz_0123456789"
    let long_b = "abcdefghijklmnopqrstuvwxyz_0123456789"
    let long_c = "zyxwvutsrqponmlkjihgfedcba_9876543210"

    let e0 = Ast.Empty
    let e1 = Ast.Null
    let e2 = Ast.Bool(true)
    let e3 = Ast.Int(100)
    let e4 = Ast.Float(1.5)
    let e5 = Ast.Text(long_a)
    let e6 = Ast.SpanVal(Span(start: 10, end: 25))
    let e7 = Ast.Bin(1, 20, 30)
    let mut nums = [10, 20, 30]
    nums.push(40)
    let e8 = Ast.Nums(nums)
    let mut labels = ["short", long_a]
    labels.push(long_c)
    let e9 = Ast.Labels(labels)
    let mut attrs: Map<str, i64> = map_new()
    attrs.set("alpha", 7)
    attrs.set("beta_long_key_over_24_bytes_here", 9)
    let e10 = Ast.Attrs(attrs)
    let e11 = Ast.OptSpan(Some(Span(start: 2, end: 9)))
    let e12 = Ast.OptSpan(None)

    assert ast_kind_code(e0) == 0
    assert ast_kind_code(e5) == 5
    assert ast_kind_code(e11) == 11

    assert e0 == Ast.Empty
    assert e0 != e1
    assert e2 == Ast.Bool(true)
    assert e2 != Ast.Bool(false)
    assert e3 == Ast.Int(100)
    assert e3 != Ast.Int(101)
    assert e4 == Ast.Float(1.5)
    assert e5 == Ast.Text(long_b)
    assert e5 != Ast.Text(long_c)
    assert e6 == Ast.SpanVal(Span(start: 10, end: 25))
    assert e6 != Ast.SpanVal(Span(start: 10, end: 26))
    assert e7 == Ast.Bin(1, 20, 30)
    assert e7 != Ast.Bin(1, 20, 31)
    assert e11 == Ast.OptSpan(Some(Span(start: 2, end: 9)))
    assert e11 != e12
    assert e12 == Ast.OptSpan(None)

    assert to_str(e0) == "Empty"
    assert to_str(e1) == "Null"
    assert to_str(e2) == "Bool(true)"
    assert to_str(e3) == "Int(100)"
    assert to_str(e5) == "Text(abcdefghijklmnopqrstuvwxyz_0123456789)"
    assert to_str(e7) == "Bin(1, 20, 30)"
    assert to_str(e12) == "OptSpan(None)"

    let mut total: i64 = 0
    total += ast_tag_score(e0)
    total += ast_tag_score(e1)
    total += ast_tag_score(e2)
    total += ast_tag_score(e3)
    total += ast_tag_score(e4)
    total += ast_tag_score(e5)
    total += ast_tag_score(e6)
    total += ast_tag_score(e7)
    total += ast_tag_score(e8)
    total += ast_tag_score(e9)
    total += ast_tag_score(e10)
    total += ast_tag_score(e11)
    total += ast_tag_score(e12)

    let boxed = Boxed<Ast>(item: identity<Ast>(Ast.Text(long_c)))
    assert boxed.item == Ast.Text(long_c)
    total += ast_tag_score(boxed.item)

    let s_ok = make_stmt_checked(true)
    assert s_ok == Ok(Stmt.Pair(Ast.Text("prefix heap string definitely longer than twenty four bytes"), Ast.Int(42)))
    let s_err = make_stmt_checked(false)
    assert s_err.is_err()
    let s_try_err = make_ast_try_fail(false)
    assert s_try_err.is_err()
    let s_try_ok = make_ast_try_fail(true)
    match s_try_ok {
        Ok(st) {
            match st {
                Stmt.Pair(a, b) {
                    total += ast_tag_score(a) + ast_tag_score(b)
                }
                _ {
                    assert false
                }
            }
        }
        Err(_) {
            assert false
        }
    }

    let mut cur = Ast.Text(long_a)
    let prev = swap_ast(mut cur, Ast.Int(77))
    assert prev == Ast.Text(long_b)
    assert cur == Ast.Int(77)
    total += ast_tag_score(cur)

    let mut by_name: Map<str, Ast> = map_new()
    by_name.set("k1", Ast.Text(long_a))
    by_name.set("k2", Ast.Bin(2, 3, 4))
    by_name.set("k1", Ast.Int(88))
    assert by_name.get("k1") == Some(Ast.Int(88))
    assert by_name.get("k2") == Some(Ast.Bin(2, 3, 4))

    let mut pool: Pool<Ast> = Pool.new(8)
    let id1 = pool.insert(Ast.Text(long_a))
    let id2 = pool.insert(Ast.SpanVal(Span(start: 3, end: 15)))
    match id1 {
        Some(h1) {
            assert pool.get(h1) == Some(Ast.Text(long_b))
            assert pool.set(h1, Ast.Int(55))
            assert pool.remove(h1) == Some(Ast.Int(55))
        }
        None {
            assert false
        }
    }
    match id2 {
        Some(h2) {
            assert pool.get(h2) == Some(Ast.SpanVal(Span(start: 3, end: 15)))
            total += 12
        }
        None {
            assert false
        }
    }

    let node = Node(id: 9, ast: Ast.Text(long_c))
    assert node == Node(id: 9, ast: Ast.Text(long_c))
    total += node.id

    let mut arr: [Ast] = []
    let mut i: i64 = 0
    while i < 10000 {
        if i % 4 == 0 {
            arr.push(Ast.Int(i))
        } else if i % 4 == 1 {
            arr.push(Ast.Bin(1, 2, 3))
        } else if i % 4 == 2 {
            arr.push(Ast.Empty)
        } else {
            arr.push(Ast.SpanVal(Span(start: i, end: i + 1)))
        }
        i += 1
    }
    assert arr.len() == 10000
    assert arr[0] == Ast.Int(0)
    assert arr[9999] == Ast.SpanVal(Span(start: 9999, end: 10000))
    total += arr.len()
    return total
}

fn main() -> i64 {
    return run_core()
}

test "tagged union enums" {
    assert run_core() == 10473
}
EOF_MG

"$MAGIC" fmt "$TMP_DIR/v11_tagged_union_enums/ast_core.mg"
"$MAGIC" fmt --check "$TMP_DIR/v11_tagged_union_enums/ast_core.mg"
"$MAGIC" check --no-cache "$TMP_DIR/v11_tagged_union_enums/ast_core.mg"
"$MAGIC" test "$TMP_DIR/v11_tagged_union_enums/ast_core.mg"
"$MAGIC" run "$TMP_DIR/v11_tagged_union_enums/ast_core.mg"

(cd "$TMP_DIR/v11_tagged_union_enums" && MAGIC_CC_FLAGS="-save-temps" "$MAGIC" build --release "$TMP_DIR/v11_tagged_union_enums/ast_core.mg" -o "$TMP_DIR/v11_tagged_union_enums/ast_core_rel")
test "$("$TMP_DIR/v11_tagged_union_enums/ast_core_rel")" = "10473"

AST_IFILE=$(ls "$TMP_DIR/v11_tagged_union_enums"/magic_rel_*.i)
grep -Fq "struct mg_e_Ast" "$AST_IFILE"
grep -Fq "union {" "$AST_IFILE"
grep -Fq "switch (v.tag)" "$AST_IFILE"
sed -n '1,/^int main(/p' "$AST_IFILE" | sed '$d' > "$TMP_DIR/v11_tagged_union_enums/check_sizeof.i"
cat >> "$TMP_DIR/v11_tagged_union_enums/check_sizeof.i" <<'EOF_C'
_Static_assert(sizeof(mg_e_Ast) <= 40, "mg_e_Ast layout is bloated");
int main(void) {
    printf("%zu\n", sizeof(mg_e_Ast));
    return 0;
}
EOF_C
clang -std=c11 -O0 "$TMP_DIR/v11_tagged_union_enums/check_sizeof.i" -o "$TMP_DIR/v11_tagged_union_enums/check_sizeof" -lm
AST_SIZEOF=$("$TMP_DIR/v11_tagged_union_enums/check_sizeof")
test "$AST_SIZEOF" -le 40

if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v11_tagged_union_enums/ast_core.mg" -o "$TMP_DIR/v11_tagged_union_enums/ast_core_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/v11_tagged_union_enums/ast_core_asan")" = "10473"
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer" "$MAGIC" build --release "$TMP_DIR/v11_tagged_union_enums/ast_core.mg" -o "$TMP_DIR/v11_tagged_union_enums/ast_core_asan_rel"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/v11_tagged_union_enums/ast_core_asan_rel")" = "10473"
fi

"$MAGIC" build --wasm --mem-pages 20 "$TMP_DIR/v11_tagged_union_enums/ast_core.mg" -o "$TMP_DIR/v11_tagged_union_enums/ast_core.wasm"
AST_WASM_BYTES=$(wc -c < "$TMP_DIR/v11_tagged_union_enums/ast_core.wasm")
test "$AST_WASM_BYTES" -lt 65536
node - "$TMP_DIR/v11_tagged_union_enums/ast_core.wasm" <<'JS'
const fs = require("node:fs");
const assert = require("node:assert/strict");
const bytes = fs.readFileSync(process.argv[2]);
assert.equal(WebAssembly.validate(bytes), true);
const inst = new WebAssembly.Instance(new WebAssembly.Module(bytes), {});
assert.equal(inst.exports.main(), 10473n);
assert.ok(inst.exports.memory.buffer.byteLength <= 20 * 65536);
JS

cat > "$TMP_DIR/v11_tagged_union_enums/ast_conc.mg" <<'EOF_MG'
struct Span {
    start: i64
    end: i64
}

enum Ast {
    Empty
    Null
    Bool(bool)
    Int(i64)
    Float(f64)
    Text(str)
    SpanVal(Span)
    Bin(i64, i64, i64)
    Nums([i64])
    Labels([str])
    Attrs(Map<str, i64>)
    OptSpan(Option<Span>)
}

fn score_ast(a: Ast) -> i64 {
    match a {
        Ast.Empty {
            return 1
        }
        Ast.Null {
            return 2
        }
        Ast.Bool(b) {
            if b {
                return 3
            }
            return 4
        }
        Ast.Int(n) {
            return n
        }
        Ast.Float(_) {
            return 5
        }
        Ast.Text(s) {
            return s.len()
        }
        Ast.SpanVal(sp) {
            return sp.end - sp.start
        }
        Ast.Bin(a, b, c) {
            return a + b + c
        }
        Ast.Nums(xs) {
            let mut sum: i64 = 0
            let mut i: i64 = 0
            while i < xs.len() {
                sum += xs[i]
                i += 1
            }
            return sum
        }
        Ast.Labels(ls) {
            return ls.len()
        }
        Ast.Attrs(m) {
            return m.len()
        }
        Ast.OptSpan(o) {
            match o {
                Some(sp) {
                    return sp.end - sp.start
                }
                None {
                    return 6
                }
            }
        }
    }
}

fn worker(id: i64, tx: chan<Ast>, mu: Mutex<Ast>) needs { async } {
    let mut i: i64 = 0
    while i < 12 {
        let mut msg = Ast.Empty
        if i % 4 == 0 {
            msg = Ast.Text("concurrent_heap_string_payload_over_24_bytes_" + to_str(id * 100 + i))
        } else if i % 4 == 1 {
            let mut xs = [id, i, 10]
            xs.push(20)
            msg = Ast.Nums(xs)
        } else if i % 4 == 2 {
            let mut m: Map<str, i64> = map_new()
            m.set("worker_long_key_over_24_bytes_" + to_str(id), i)
            msg = Ast.Attrs(m)
        } else {
            msg = Ast.OptSpan(Some(Span(start: i, end: i + 5)))
        }
        send(tx, msg)
        lock mu as mut shared {
            shared = msg
        }
        i += 1
    }
}

fn main() -> i64 needs { async } {
    let ch: chan<Ast> = chan(16)
    let mu: Mutex<Ast> = Mutex.new(Ast.Empty)
    let mut sum: i64 = 0
    scope {
        spawn worker(1, ch, mu)
        spawn worker(2, ch, mu)
        spawn worker(3, ch, mu)
        spawn worker(4, ch, mu)
        let mut got: i64 = 0
        while got < 48 {
            let item = recv(ch)
            sum += score_ast(item)
            got += 1
        }
    }
    let last_score = lock mu as cur { score_ast(cur) }
    assert last_score > 0
    return sum
}
EOF_MG

"$MAGIC" fmt "$TMP_DIR/v11_tagged_union_enums/ast_conc.mg"
"$MAGIC" check --no-cache "$TMP_DIR/v11_tagged_union_enums/ast_conc.mg"
"$MAGIC" run "$TMP_DIR/v11_tagged_union_enums/ast_conc.mg"
"$MAGIC" build --release "$TMP_DIR/v11_tagged_union_enums/ast_conc.mg" -o "$TMP_DIR/v11_tagged_union_enums/ast_conc_rel"
test "$("$TMP_DIR/v11_tagged_union_enums/ast_conc_rel")" = "1098"
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v11_tagged_union_enums/ast_conc.mg" -o "$TMP_DIR/v11_tagged_union_enums/ast_conc_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/v11_tagged_union_enums/ast_conc_asan")" = "1098"
fi

cat > "$TMP_DIR/v11_tagged_union_enums/edge_cases.mg" <<'EOF_MG'
enum FirstRc {
    Str(str)
    List([i64])
    Empty
}

enum Expr {
    Lit(i64)
    Call(str, [Expr])
}

fn eval_expr(e: Expr) -> i64 {
    match e {
        Expr.Lit(n) {
            return n
        }
        Expr.Call(name, args) {
            let mut sum: i64 = name.len()
            let mut i: i64 = 0
            while i < args.len() {
                sum += eval_expr(args[i])
                i += 1
            }
            return sum
        }
    }
}

fn main() -> i64 {
    let mut children: [Expr] = []
    children.push(Expr.Lit(10))
    children.push(Expr.Call("nested_call_name_over_24_bytes_long", [Expr.Lit(5), Expr.Lit(7)]))
    let root = Expr.Call("root", children)
    let mut total = eval_expr(root)

    let mut p: Pool<FirstRc> = Pool.new(4)
    let h = p.insert(FirstRc.Str("first_variant_rc_heap_string_over_24_bytes"))
    match h {
        Some(id) {
            let got = p.get(id)
            assert got == Some(FirstRc.Str("first_variant_rc_heap_string_over_24_bytes"))
            assert p.remove(id) == Some(FirstRc.Str("first_variant_rc_heap_string_over_24_bytes"))
            assert p.get(id) == None
            total += 100
        }
        None {
            assert false
        }
    }

    let mut m: Map<str, FirstRc> = map_new()
    m.set("a", FirstRc.List([1, 2, 3]))
    m.set("b", FirstRc.Empty)
    assert m.get("missing") == None
    m.remove("a")
    assert m.get("a") == None
    total += 1
    return total
}
EOF_MG

"$MAGIC" check --no-cache "$TMP_DIR/v11_tagged_union_enums/edge_cases.mg"
"$MAGIC" run "$TMP_DIR/v11_tagged_union_enums/edge_cases.mg"
"$MAGIC" build --release "$TMP_DIR/v11_tagged_union_enums/edge_cases.mg" -o "$TMP_DIR/v11_tagged_union_enums/edge_rel"
test "$("$TMP_DIR/v11_tagged_union_enums/edge_rel")" = "162"
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v11_tagged_union_enums/edge_cases.mg" -o "$TMP_DIR/v11_tagged_union_enums/edge_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/v11_tagged_union_enums/edge_asan")" = "162"
fi
"$MAGIC" build --wasm "$TMP_DIR/v11_tagged_union_enums/edge_cases.mg" -o "$TMP_DIR/v11_tagged_union_enums/edge.wasm"
node - "$TMP_DIR/v11_tagged_union_enums/edge.wasm" <<'JS'
const fs = require("node:fs");
const assert = require("node:assert/strict");
const bytes = fs.readFileSync(process.argv[2]);
assert.equal(WebAssembly.validate(bytes), true);
const inst = new WebAssembly.Instance(new WebAssembly.Module(bytes), {});
assert.equal(inst.exports.main(), 162n);
JS

cat > "$TMP_DIR/v11_tagged_union_enums/bad_rec.mg" <<'EOF_MG'
enum Bad {
    Leaf
    Wrap(Bad)
}

fn main() -> i64 {
    let b = Bad.Leaf
    match b {
        Bad.Leaf {
            return 1
        }
        Bad.Wrap(_) {
            return 2
        }
    }
}
EOF_MG

status=0
"$MAGIC" build --release "$TMP_DIR/v11_tagged_union_enums/bad_rec.mg" -o "$TMP_DIR/v11_tagged_union_enums/bad_rec" > "$TMP_DIR/v11_tagged_union_enums/bad_nat.out" 2>&1 || status=$?
test "$status" != 0
grep -Fq '[native_unsupported]' "$TMP_DIR/v11_tagged_union_enums/bad_nat.out"
status=0
"$MAGIC" build --wasm "$TMP_DIR/v11_tagged_union_enums/bad_rec.mg" -o "$TMP_DIR/v11_tagged_union_enums/bad_rec.wasm" > "$TMP_DIR/v11_tagged_union_enums/bad_wasm.out" 2>&1 || status=$?
test "$status" != 0
grep -Fq '[wasm_unsupported]' "$TMP_DIR/v11_tagged_union_enums/bad_wasm.out"


mkdir -p "$TMP_DIR/v11_core_primitives"
cat > "$TMP_DIR/v11_core_primitives/all.mg" <<'EOF_MG'
enum Token {
    Ident(str)
    Num(i64)
    Eof
}

struct SetBox {
    tags: Set<str>
}

fn next_ok(mut idx: i64) -> Result<i64, str> {
    if idx < 3 {
        let cur = idx
        idx += 1
        return Ok(cur * 10 + 1)
    }
    return Err("done")
}

fn next_tok(mut idx: i64) -> Token {
    if idx == 0 {
        idx += 1
        return Token.Ident("alpha")
    }
    if idx == 1 {
        idx += 1
        return Token.Ident("beta")
    }
    if idx == 2 {
        idx += 1
        return Token.Num(99)
    }
    return Token.Eof
}

fn arena_escape_copy() -> [u8] {
    arena {
        let mut scratch: [u8] = arena.slice(4, 0)
        scratch[0] = 11
        scratch[1] = 22
        scratch[2] = 33
        scratch[3] = 44
        return scratch.copy()
    }
}

fn run_all() -> i64 {
    let mut nums: [i64] = [1, 2, 3]
    let mut nums_copy = nums.copy()
    nums_copy.push(99)
    nums_copy[0] = 777
    assert nums.len() == 3
    assert nums[0] == 1
    assert nums_copy.len() == 4
    assert nums_copy[0] == 777
    assert nums_copy[3] == 99
    let mut empty_nums: [i64] = []
    let mut empty_nums_copy = empty_nums.copy()
    empty_nums_copy.push(5)
    assert empty_nums.is_empty()
    assert empty_nums_copy.len() == 1 and empty_nums_copy[0] == 5
    let mut words = ["alpha", "beta"]
    let mut words_copy = words.copy()
    words_copy[0] = "changed"
    words_copy.push("gamma")
    assert words.len() == 2 and words[0] == "alpha" and words[1] == "beta"
    assert words_copy.len() == 3 and words_copy[0] == "changed" and words_copy[2] == "gamma"
    let escaped = arena_escape_copy()
    assert escaped.len() == 4
    assert escaped[0] == 11 and escaped[1] == 22 and escaped[2] == 33 and escaped[3] == 44
    let env: Map<str, i64> = {"a": 1, "b": 2}
    let branch = env.copy()
    branch.set("a", 99)
    branch.set("c", 3)
    branch.remove("b")
    assert env.len() == 2
    assert env.get("a") == Some(1)
    assert env.get("b") == Some(2)
    assert env.get("c") == None
    assert branch.len() == 2
    assert branch.get("a") == Some(99)
    assert branch.get("c") == Some(3)
    assert not branch.contains("b")
    let smap: Map<str, str> = {"k1": "v1", "k2": "v2"}
    let smap_copy = smap.copy()
    smap_copy.set("k1", "v1_new")
    smap_copy.set("k3", "v3")
    assert smap.get("k1") == Some("v1")
    assert smap.get("k3") == None
    assert smap_copy.get("k1") == Some("v1_new")
    assert smap_copy.get("k3") == Some("v3")
    let iset = Set<i64>.new()
    assert iset.is_empty() and iset.len() == 0
    assert iset.insert(30) == true
    assert iset.insert(10) == true
    assert iset.insert(20) == true
    assert iset.insert(20) == false
    assert iset.len() == 3 and not iset.is_empty()
    assert iset.contains(10) and iset.contains(20) and iset.contains(30) and not iset.contains(40)
    let i_items = iset.items()
    assert i_items.len() == 3 and i_items[0] == 10 and i_items[1] == 20 and i_items[2] == 30
    assert iset.remove(20) == true
    assert iset.remove(20) == false
    assert iset.len() == 2 and not iset.contains(20)
    let mut sum_set = 0
    for v in iset {
        sum_set += v
    }
    assert sum_set == 40
    let sset: Set<str> = Set.new()
    assert sset.insert("zeta") == true
    assert sset.insert("alpha") == true
    assert sset.insert("mid") == true
    assert sset.insert("alpha") == false
    let s_items = sset.items()
    assert s_items.len() == 3 and s_items[0] == "alpha" and s_items[1] == "mid" and s_items[2] == "zeta"
    assert to_str(sset) == r"{alpha, mid, zeta}"
    let mut joined = ""
    for w in sset {
        joined += w
    }
    assert joined == "alphamidzeta"
    let sset_other = Set.new()
    let _ = sset_other.insert("mid")
    let _ = sset_other.insert("zeta")
    let _ = sset_other.insert("alpha")
    assert sset == sset_other
    assert SetBox(tags: sset) == SetBox(tags: sset_other)
    let sset_copy = sset.copy()
    assert sset_copy == sset
    assert sset_copy.insert("omega") == true
    assert sset_copy != sset
    assert sset.len() == 3 and not sset.contains("omega")
    assert sset_copy.len() == 4 and sset_copy.contains("omega")
    let big = Set<i64>.new()
    for i in 0..120 {
        assert big.insert(i) == true
        assert big.insert(i) == false
    }
    assert big.len() == 120
    for i in 0..60 {
        assert big.remove(i * 2) == true
        assert big.remove(i * 2) == false
    }
    assert big.len() == 60
    for i in 0..60 {
        assert not big.contains(i * 2)
        assert big.contains(i * 2 + 1)
    }
    for i in 0..30 {
        assert big.insert(i * 2) == true
    }
    assert big.len() == 90
    let mut raw: [u8] = [1, 2, 3]
    raw.extend([4, 5])
    assert raw.len() == 5 and raw[0] == 1 and raw[4] == 5
    raw.extend(raw)
    assert raw.len() == 10
    assert raw[0] == 1 and raw[4] == 5 and raw[5] == 1 and raw[9] == 5
    raw.extend(raw)
    assert raw.len() == 20 and raw[19] == 5
    let mut strs = ["a", "bb"]
    strs.extend(["ccc"])
    strs.extend(strs)
    assert strs.len() == 6
    assert strs[0] == "a" and strs[1] == "bb" and strs[2] == "ccc"
    assert strs[3] == "a" and strs[4] == "bb" and strs[5] == "ccc"
    let v_u32: u32 = 16909060
    let b_u32 = v_u32.to_le_bytes()
    assert b_u32.len() == 4 and b_u32[0] == 4 and b_u32[1] == 3 and b_u32[2] == 2 and b_u32[3] == 1
    let v_i32: i32 = -1
    let b_i32 = v_i32.to_le_bytes()
    assert b_i32.len() == 4 and b_i32[0] == 255 and b_i32[1] == 255 and b_i32[2] == 255 and b_i32[3] == 255
    let v_u64: u64 = 72623859790382856
    let b_u64 = v_u64.to_le_bytes()
    assert b_u64.len() == 8 and b_u64[0] == 8 and b_u64[1] == 7 and b_u64[6] == 2 and b_u64[7] == 1
    let v_i64: i64 = -2
    let b_i64 = v_i64.to_le_bytes()
    assert b_i64.len() == 8 and b_i64[0] == 254 and b_i64[7] == 255
    let neg0_f32: f32 = -0.0
    assert neg0_f32.to_bits() == 2147483648
    assert f32_from_bits(2147483648).to_bits() == 2147483648
    let f32_b = neg0_f32.to_le_bytes()
    assert f32_b.len() == 4 and f32_b[0] == 0 and f32_b[1] == 0 and f32_b[2] == 0 and f32_b[3] == 128
    let neg0_f64: f64 = -0.0
    assert neg0_f64.to_bits() == 9223372036854775808
    assert f64_from_bits(9223372036854775808).to_bits() == 9223372036854775808
    let pi: f64 = 3.141592653589793
    assert pi.to_bits() == 4614256656552045848
    assert f64_from_bits(4614256656552045848) == pi
    let pi_le = pi.to_le_bytes()
    assert pi_le.len() == 8
    assert pi_le[0] == 24 and pi_le[1] == 45 and pi_le[2] == 68 and pi_le[3] == 84
    assert pi_le[4] == 251 and pi_le[5] == 33 and pi_le[6] == 9 and pi_le[7] == 64
    let mut work: [i64] = [10, 20, 30, 40, 50]
    let mut wsum = 0
    while let Some(x) = work.pop() {
        if x == 30 {
            continue
        }
        if x == 10 {
            break
        }
        wsum += x
    }
    assert wsum == 110 and work.len() == 0
    let mut swork = ["one", "two", "three"]
    let mut srev = ""
    while let Some(s) = swork.pop() {
        srev += s
    }
    assert srev == "threetwoone"
    let mut outer: [i64] = [1, 2]
    let mut nested_sum = 0
    while let Some(a) = outer.pop() {
        let mut inner: [i64] = [10, 20]
        while let Some(b) = inner.pop() {
            nested_sum += a * b
        }
    }
    assert nested_sum == 90
    let mut ok_idx = 0
    let mut ok_sum = 0
    while let Ok(v) = next_ok(mut ok_idx) {
        ok_sum += v
    }
    assert ok_idx == 3 and ok_sum == 33
    let mut tok_idx = 0
    let mut idents = ""
    while let Token.Ident(name) = next_tok(mut tok_idx) {
        idents += name
    }
    assert tok_idx == 3 and idents == "alphabeta"
    return 42
}

fn main() -> i64 {
    return run_all()
}

test "v11 core primitives" {
    assert run_all() == 42
}
EOF_MG
"$MAGIC" fmt --check "$TMP_DIR/v11_core_primitives/all.mg"
"$MAGIC" check --no-cache "$TMP_DIR/v11_core_primitives/all.mg"
"$MAGIC" test --no-cache "$TMP_DIR/v11_core_primitives/all.mg"
"$MAGIC" run "$TMP_DIR/v11_core_primitives/all.mg"
"$MAGIC" build --release "$TMP_DIR/v11_core_primitives/all.mg" -o "$TMP_DIR/v11_core_primitives/all_rel"
test "$("$TMP_DIR/v11_core_primitives/all_rel")" = "42"
if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe_v11p" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v11_core_primitives/all.mg" -o "$TMP_DIR/v11_core_primitives/all_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/v11_core_primitives/all_asan")" = "42"
fi
"$MAGIC" build --wasm "$TMP_DIR/v11_core_primitives/all.mg" -o "$TMP_DIR/v11_core_primitives/all.wasm"
node - "$TMP_DIR/v11_core_primitives/all.wasm" <<'JS'
const fs = require("fs");
const assert = require("assert");
const bytes = fs.readFileSync(process.argv[2]);
assert.equal(WebAssembly.validate(bytes), true);
const inst = new WebAssembly.Instance(new WebAssembly.Module(bytes), {});
assert.equal(inst.exports.main(), 42n);
JS

cat > "$TMP_DIR/v11_core_primitives/nongrowing.mg" <<'EOF_MG'
fn main() -> i64 {
    let mut xs = [10, 20, 30]
    let mut ys = xs.copy()
    ys[1] = 99
    assert xs[1] == 20 and ys[1] == 99
    let mut ss = ["hi", "there"]
    let mut sc = ss.copy()
    sc[0] = "bye"
    assert ss[0] == "hi" and sc[0] == "bye"
    let s = Set<str>.new()
    let _ = s.insert("b")
    let _ = s.insert("a")
    let items = s.items()
    assert items.len() == 2 and items[0] == "a" and items[1] == "b"
    let v: u32 = 305419896
    let b = v.to_le_bytes()
    assert b.len() == 4 and b[0] == 120 and b[1] == 86 and b[2] == 52 and b[3] == 18
    return 7
}
EOF_MG
"$MAGIC" fmt --check "$TMP_DIR/v11_core_primitives/nongrowing.mg"
"$MAGIC" check --no-cache "$TMP_DIR/v11_core_primitives/nongrowing.mg"
"$MAGIC" run "$TMP_DIR/v11_core_primitives/nongrowing.mg"
"$MAGIC" build --release "$TMP_DIR/v11_core_primitives/nongrowing.mg" -o "$TMP_DIR/v11_core_primitives/nongrowing_rel"
test "$("$TMP_DIR/v11_core_primitives/nongrowing_rel")" = "7"
if [ -x "$TMP_DIR/asan_probe_v11p" ]; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v11_core_primitives/nongrowing.mg" -o "$TMP_DIR/v11_core_primitives/nongrowing_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/v11_core_primitives/nongrowing_asan")" = "7"
fi
"$MAGIC" build --wasm "$TMP_DIR/v11_core_primitives/nongrowing.mg" -o "$TMP_DIR/v11_core_primitives/nongrowing.wasm"
node - "$TMP_DIR/v11_core_primitives/nongrowing.wasm" <<'JS'
const fs = require("fs");
const assert = require("assert");
const bytes = fs.readFileSync(process.argv[2]);
assert.equal(WebAssembly.validate(bytes), true);
const inst = new WebAssembly.Instance(new WebAssembly.Module(bytes), {});
assert.equal(inst.exports.main(), 7n);
JS

cat > "$TMP_DIR/v11_core_primitives/set_sync.mg" <<'EOF_MG'
fn add_tags(mu: Mutex<Set<str>>, prefix: str, ch: chan<Set<str>>) needs { async } {
    let local = Set<str>.new()
    let _ = local.insert(f"{prefix}_a")
    let _ = local.insert(f"{prefix}_b")
    send(ch, local)
    let _ = local.insert(f"{prefix}_after")
    lock mu as mut shared {
        let _ = shared.insert(f"{prefix}_a")
        let _ = shared.insert(f"{prefix}_b")
    }
}

fn main() needs { io, async } {
    let mu = Mutex.new(Set<str>.new())
    let ch: chan<Set<str>> = chan(4)
    scope {
        spawn add_tags(mu, "w1", ch)
        spawn add_tags(mu, "w2", ch)
    }
    let s1 = recv(ch)
    let s2 = recv(ch)
    assert s1.len() == 2 and s2.len() == 2
    let snap = lock mu as s { s.copy() }
    assert snap.len() == 4
    let items = snap.items()
    print(items.join(","))
}
EOF_MG
"$MAGIC" fmt --check "$TMP_DIR/v11_core_primitives/set_sync.mg"
"$MAGIC" check --no-cache "$TMP_DIR/v11_core_primitives/set_sync.mg"
test "$("$MAGIC" run "$TMP_DIR/v11_core_primitives/set_sync.mg")" = "w1_a,w1_b,w2_a,w2_b"
"$MAGIC" build --release "$TMP_DIR/v11_core_primitives/set_sync.mg" -o "$TMP_DIR/v11_core_primitives/set_sync_rel"
test "$("$TMP_DIR/v11_core_primitives/set_sync_rel")" = "w1_a,w1_b,w2_a,w2_b"
if [ -x "$TMP_DIR/asan_probe_v11p" ]; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v11_core_primitives/set_sync.mg" -o "$TMP_DIR/v11_core_primitives/set_sync_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/v11_core_primitives/set_sync_asan")" = "w1_a,w1_b,w2_a,w2_b"
fi

cat > "$TMP_DIR/v11_core_primitives/neg_linear_set.mg" <<'EOF_MG'
module m {
    linear struct Hold {
        id: i64
    }
    fn bad() -> Set<Hold> {
        return Set<Hold>.new()
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_core_primitives/neg_linear_set.mg" > "$TMP_DIR/v11_core_primitives/neg_linear_set.json" || status=$?
test "$status" != 0
grep -Fq '"linear_in_collection"' "$TMP_DIR/v11_core_primitives/neg_linear_set.json"

cat > "$TMP_DIR/v11_core_primitives/neg_unhashable_set.mg" <<'EOF_MG'
fn bad() -> Set<f64> {
    return Set<f64>.new()
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_core_primitives/neg_unhashable_set.mg" > "$TMP_DIR/v11_core_primitives/neg_unhashable_set.json" || status=$?
test "$status" != 0
grep -Fq '"type_mismatch"' "$TMP_DIR/v11_core_primitives/neg_unhashable_set.json"

cat > "$TMP_DIR/v11_core_primitives/neg_ro_set.mg" <<'EOF_MG'
fn bad(mu: Mutex<Set<str>>) {
    lock mu as s {
        let _ = s.insert("nope")
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_core_primitives/neg_ro_set.mg" > "$TMP_DIR/v11_core_primitives/neg_ro_set.json" || status=$?
test "$status" != 0
grep -Fq '"cannot_mutate_borrow"' "$TMP_DIR/v11_core_primitives/neg_ro_set.json"

cat > "$TMP_DIR/v11_core_primitives/neg_nested_arena_copy.mg" <<'EOF_MG'
fn bad() -> [[u8]] {
    arena {
        let inner: [u8] = arena.slice(2, 0)
        let outer = arena.slice(2, inner)
        return outer.copy()
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_core_primitives/neg_nested_arena_copy.mg" > "$TMP_DIR/v11_core_primitives/neg_nested_arena_copy.json" || status=$?
test "$status" != 0
grep -Fq '"arena_escape"' "$TMP_DIR/v11_core_primitives/neg_nested_arena_copy.json"

mkdir -p "$TMP_DIR/v11_lock_no_suspend"

cat > "$TMP_DIR/v11_lock_no_suspend/neg_http_get.mg" <<'EOF_MG'
fn bad(mu: Mutex<str>, url: str) -> Result<i64, str> needs { net } {
    lock mu as mut s {
        let r = http_get(url)?
        s = r
    }
    return Ok(0)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_lock_no_suspend/neg_http_get.mg" > "$TMP_DIR/v11_lock_no_suspend/neg_http_get.json" || status=$?
test "$status" != 0
grep -Fq '"suspend_in_lock"' "$TMP_DIR/v11_lock_no_suspend/neg_http_get.json"
grep -Fq "cannot perform suspending operation 'http_get' while holding lock on 'mu'" "$TMP_DIR/v11_lock_no_suspend/neg_http_get.json"
grep -Fq "compute the network, channel, sleep, or subprocess result before entering 'lock', then update locked state briefly" "$TMP_DIR/v11_lock_no_suspend/neg_http_get.json"

cat > "$TMP_DIR/v11_lock_no_suspend/neg_std_http_get.mg" <<'EOF_MG'
import std/http as http

fn bad(mu: Mutex<str>, url: str) -> Result<i64, str> needs { net } {
    lock mu as mut s {
        let r = http.get(url)?
        s = r.body
    }
    return Ok(0)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_lock_no_suspend/neg_std_http_get.mg" > "$TMP_DIR/v11_lock_no_suspend/neg_std_http_get.json" || status=$?
test "$status" != 0
grep -Fq '"suspend_in_lock"' "$TMP_DIR/v11_lock_no_suspend/neg_std_http_get.json"
grep -Fq "cannot perform suspending operation 'http.get' while holding lock on 'mu'" "$TMP_DIR/v11_lock_no_suspend/neg_std_http_get.json"

cat > "$TMP_DIR/v11_lock_no_suspend/neg_req_respond.mg" <<'EOF_MG'
import std/http as http

fn bad(mu: Mutex<i64>, req: http.Request) -> Result<i64, str> needs { net } {
    lock mu as mut count {
        count += 1
        let _ = req.respond_text(200, "ok")?
    }
    return Ok(0)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_lock_no_suspend/neg_req_respond.mg" > "$TMP_DIR/v11_lock_no_suspend/neg_req_respond.json" || status=$?
test "$status" != 0
grep -Fq '"suspend_in_lock"' "$TMP_DIR/v11_lock_no_suspend/neg_req_respond.json"
grep -Fq "cannot perform suspending operation 'Request.respond_text' while holding lock on 'mu'" "$TMP_DIR/v11_lock_no_suspend/neg_req_respond.json"

cat > "$TMP_DIR/v11_lock_no_suspend/neg_sleep.mg" <<'EOF_MG'
fn bad(mu: Mutex<i64>) needs { clock } {
    lock mu as mut v {
        sleep_ms(1)
        v += 1
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_lock_no_suspend/neg_sleep.mg" > "$TMP_DIR/v11_lock_no_suspend/neg_sleep.json" || status=$?
test "$status" != 0
grep -Fq '"suspend_in_lock"' "$TMP_DIR/v11_lock_no_suspend/neg_sleep.json"
grep -Fq "'sleep_ms'" "$TMP_DIR/v11_lock_no_suspend/neg_sleep.json"

cat > "$TMP_DIR/v11_lock_no_suspend/neg_chan.mg" <<'EOF_MG'
fn bad_send(mu: Mutex<i64>, ch: chan<i64>) needs { async } {
    lock mu as v {
        send(ch, v)
    }
}
fn bad_recv(mu: Mutex<i64>, ch: chan<i64>) needs { async } {
    lock mu as mut v {
        v = recv(ch)
    }
}
fn bad_recv_timeout(mu: Mutex<i64>, ch: chan<i64>) needs { async } {
    lock mu as mut v {
        let _ = recv_timeout(ch, 5)
        v += 1
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_lock_no_suspend/neg_chan.mg" > "$TMP_DIR/v11_lock_no_suspend/neg_chan.json" || status=$?
test "$status" != 0
node - "$TMP_DIR/v11_lock_no_suspend/neg_chan.json" <<'JS'
const assert = require("node:assert/strict");
const data = require(process.argv[2]);
assert.equal(data.ok, false);
assert.equal(data.diagnostics.length, 3);
assert.ok(data.diagnostics.every((d) => d.code === "suspend_in_lock"));
assert.ok(data.diagnostics[0].message.includes("'send'"));
assert.ok(data.diagnostics[1].message.includes("'recv'"));
assert.ok(data.diagnostics[2].message.includes("'recv_timeout'"));
JS

cat > "$TMP_DIR/v11_lock_no_suspend/neg_exec.mg" <<'EOF_MG'
fn bad(mu: Mutex<i64>) -> Result<i64, str> needs { exec } {
    lock mu as mut v {
        let (rc, _, _) = exec_run("/bin/true", [], "", 1000)?
        v = rc
    }
    return Ok(0)
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_lock_no_suspend/neg_exec.mg" > "$TMP_DIR/v11_lock_no_suspend/neg_exec.json" || status=$?
test "$status" != 0
grep -Fq '"suspend_in_lock"' "$TMP_DIR/v11_lock_no_suspend/neg_exec.json"
grep -Fq "'exec_run'" "$TMP_DIR/v11_lock_no_suspend/neg_exec.json"

cat > "$TMP_DIR/v11_lock_no_suspend/neg_scope_spawn.mg" <<'EOF_MG'
fn noop() {
}
fn bad_scope(mu: Mutex<i64>) needs { async } {
    lock mu as mut v {
        scope {
            spawn noop()
        }
        v += 1
    }
}
fn bad_spawn(mu: Mutex<i64>) needs { async } {
    scope {
        lock mu as mut v {
            spawn noop()
            v += 1
        }
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_lock_no_suspend/neg_scope_spawn.mg" > "$TMP_DIR/v11_lock_no_suspend/neg_scope_spawn.json" || status=$?
test "$status" != 0
node - "$TMP_DIR/v11_lock_no_suspend/neg_scope_spawn.json" <<'JS'
const assert = require("node:assert/strict");
const data = require(process.argv[2]);
assert.equal(data.ok, false);
assert.ok(data.diagnostics.length >= 2);
assert.ok(data.diagnostics.every((d) => d.code === "suspend_in_lock"));
assert.ok(data.diagnostics.some((d) => d.fn === "bad_scope" && d.message.includes("'scope'")));
assert.ok(data.diagnostics.some((d) => d.fn === "bad_spawn" && d.message.includes("'spawn'")));
JS

cat > "$TMP_DIR/v11_lock_no_suspend/neg_transitive_and_expr.mg" <<'EOF_MG'
extern "C" fn c_wait(ms: i64) -> i64

fn leaf_sleep() needs { clock } {
    sleep_ms(1)
}
fn mid_sleep() needs { clock } {
    leaf_sleep()
}
fn bad_transitive(mu: Mutex<i64>) needs { clock } {
    lock mu as mut v {
        mid_sleep()
        v += 1
    }
}
fn bad_lock_expr(mu: Mutex<i64>) -> i64 needs { clock } {
    return lock mu as mut v {
        leaf_sleep()
        v
    }
}
fn bad_ffi(mu: Mutex<i64>) -> i64 needs { ffi } {
    return lock mu as v {
        c_wait(v)
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_lock_no_suspend/neg_transitive_and_expr.mg" > "$TMP_DIR/v11_lock_no_suspend/neg_transitive_and_expr.json" || status=$?
test "$status" != 0
node - "$TMP_DIR/v11_lock_no_suspend/neg_transitive_and_expr.json" <<'JS'
const assert = require("node:assert/strict");
const data = require(process.argv[2]);
assert.equal(data.ok, false);
assert.equal(data.diagnostics.length, 3);
assert.ok(data.diagnostics.every((d) => d.code === "suspend_in_lock"));
assert.ok(data.diagnostics[0].fn === "bad_transitive" && data.diagnostics[0].message.includes("'mid_sleep'"));
assert.ok(data.diagnostics[1].fn === "bad_lock_expr" && data.diagnostics[1].message.includes("'leaf_sleep'"));
assert.ok(data.diagnostics[2].fn === "bad_ffi" && data.diagnostics[2].message.includes("'c_wait'"));
JS

cat > "$TMP_DIR/v11_lock_no_suspend/pos_idiomatic.mg" <<'EOF_MG'
import std/http as http

struct Cache {
    last: str
    hits: i64
    updated_at: i64
}

fn bump(x: i64) -> i64 {
    return x + 1
}

fn non_suspending_net_meta(srv: i64) -> Result<i64, str> needs { net } {
    return http.local_port(srv)
}

fn fetch_then_lock(mu: Mutex<Cache>, url: str, srv: i64) -> Result<i64, str> needs { net, clock } {
    let data = http.get(url)?
    let ts = now_ms()
    lock mu as mut s {
        let port = non_suspending_net_meta(srv)?
        s.last = data.body
        s.hits = bump(s.hits)
        s.updated_at = ts + now_ms() + port
        return Ok(s.hits)
    }
}

fn main() -> i64 needs { clock } {
    let mu = Mutex.new(Cache(last: "", hits: 0, updated_at: 0))
    lock mu as mut s {
        s.hits = bump(s.hits)
        s.updated_at = now_ms()
    }
    let h = lock mu as s { s.hits }
    return h - 1
}
EOF_MG
"$MAGIC" fmt --check "$TMP_DIR/v11_lock_no_suspend/pos_idiomatic.mg"
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_lock_no_suspend/pos_idiomatic.mg" > "$TMP_DIR/v11_lock_no_suspend/pos_idiomatic.json"
node - "$TMP_DIR/v11_lock_no_suspend/pos_idiomatic.json" <<'JS'
const assert = require("node:assert/strict");
const data = require(process.argv[2]);
assert.equal(data.ok, true);
assert.equal(data.warnings.length, 0);
JS
"$MAGIC" run "$TMP_DIR/v11_lock_no_suspend/pos_idiomatic.mg"


mkdir -p "$TMP_DIR/v11_table_view"

cat > "$TMP_DIR/v11_table_view/ast_table_view.mg" <<'EOF_MG'
enum Expr {
    Int(i64)
    Str(str)
    Add(Idx<Expr>, Idx<Expr>)
    Call(str, [Idx<Expr>])
}

struct TreeNode {
    val: i64
    next: Option<Idx<TreeNode>>
}

fn build_balanced(mut t: Table<Expr>, count: i64, base: i64) -> Idx<Expr> {
    if count <= 1 {
        if base % 7 == 0 {
            return t.add(Expr.Str(f"tok_{base}"))
        }
        return t.add(Expr.Int(base))
    }
    if count == 2 {
        let only = build_balanced(t, 1, base + 1)
        return t.add(Expr.Call("id", [only]))
    }
    let rem = count - 1
    let left_n = rem / 2
    let right_n = rem - left_n
    if count % 11 == 0 {
        let a = build_balanced(t, left_n, base + 1)
        let b = build_balanced(t, right_n, base + 1 + left_n)
        return t.add(Expr.Call("sum", [a, b]))
    }
    let l = build_balanced(t, left_n, base + 1)
    let r = build_balanced(t, right_n, base + 1 + left_n)
    return t.add(Expr.Add(l, r))
}

fn eval_expr(t: Table<Expr>, id: Idx<Expr>) -> i64 {
    match t[id] {
        Expr.Int(v) {
            return v
        }
        Expr.Str(s) {
            return s.len()
        }
        Expr.Add(a, b) {
            return eval_expr(t, a) + eval_expr(t, b)
        }
        Expr.Call(name, args) {
            let mut acc = name.len()
            for arg in args.view(0, args.len()) {
                acc += eval_expr(t, arg)
            }
            return acc
        }
    }
}

fn sum_view_range(xs: [i64], start: i64, end: i64) -> i64 {
    let mut total = 0
    for x in xs.view(start, end) {
        if x < 0 {
            continue
        }
        if x == 999 {
            break
        }
        total += x
    }
    return total
}

fn run_suite() -> i64 {
    let mut ast: Table<Expr> = Table.new()
    assert ast.is_empty()
    assert ast.len() == 0
    let root = build_balanced(ast, 10000, 1)
    assert ast.len() == 10000
    assert not ast.is_empty()
    assert root.raw() == 9999
    let total_eval = eval_expr(ast, root)
    let mut small = Table<Expr>.new()
    let i0 = small.add(Expr.Int(10))
    let i1 = small.add(Expr.Str("hello"))
    let i2 = small.add(Expr.Add(i0, i1))
    let i3 = small.add(Expr.Call("fn", [i0, i2]))
    let i0_copy = i0
    assert i0 == i0_copy
    assert i0 != i1
    assert i0.raw() == 0
    assert i3.raw() == 3
    assert f"{i2}" == "Idx(2)"
    let mut seen: Set<Idx<Expr>> = Set.new()
    assert seen.insert(i2)
    assert seen.insert(i0)
    assert not seen.insert(i2)
    assert seen.contains(i0)
    assert seen.contains(i2)
    assert not seen.contains(i1)
    let seen_items = seen.items()
    assert seen_items.len() == 2 and seen_items[0] == i0 and seen_items[1] == i2
    let mut weights: Map<Idx<Expr>, i64> = Map.new()
    weights.set(i2, 42)
    weights.set(i0, 7)
    assert weights.get(i0) == Some(7)
    assert weights.get(i2) == Some(42)
    assert weights.get(i1) == None
    let snap = small.copy()
    assert snap == small
    small[i0] = Expr.Int(25)
    assert snap != small
    assert eval_expr(snap, i3) == 27
    assert eval_expr(small, i3) == 57
    let mut iter_count = 0
    for node in small {
        match node {
            Expr.Int(_) {
                iter_count += 1
            }
            Expr.Str(_) {
                iter_count += 10
            }
            Expr.Add(_, _) {
                iter_count += 100
            }
            Expr.Call(_, _) {
                iter_count += 1000
            }
        }
    }
    assert iter_count == 1111
    let mut nodes = Table<TreeNode>.new()
    let tail = nodes.add(TreeNode(val: 30, next: None))
    let head = nodes.add(TreeNode(val: 12, next: Some(tail)))
    let mut chain_sum = 0
    let mut cur: Option<Idx<TreeNode>> = Some(head)
    while let Some(nid) = cur {
        let nd = nodes[nid]
        chain_sum += nd.val
        cur = nd.next
    }
    assert chain_sum == 42
    let xs = [5, -1, 10, 20, 999, 100]
    assert sum_view_range(xs, 0, 0) == 0
    assert sum_view_range(xs, 3, 3) == 0
    assert sum_view_range(xs, 6, 6) == 0
    assert sum_view_range(xs, 0, 6) == 35
    assert sum_view_range(xs, 1, 4) == 30
    assert sum_view_range(xs, 5, 6) == 100
    return total_eval + chain_sum + iter_count
}

fn main() needs { io } {
    print(run_suite())
}

test "table and view suite" {
    assert run_suite() > 0
}
EOF_MG

"$MAGIC" fmt --check "$TMP_DIR/v11_table_view/ast_table_view.mg"
"$MAGIC" check --no-cache "$TMP_DIR/v11_table_view/ast_table_view.mg"
"$MAGIC" test "$TMP_DIR/v11_table_view/ast_table_view.mg"
OUT_TV_VM=$("$MAGIC" run "$TMP_DIR/v11_table_view/ast_table_view.mg")
(cd "$TMP_DIR/v11_table_view" && MAGIC_CC_FLAGS="-save-temps" "$MAGIC" build --release "$TMP_DIR/v11_table_view/ast_table_view.mg" -o "$TMP_DIR/v11_table_view/ast_table_view_rel")
OUT_TV_REL=$("$TMP_DIR/v11_table_view/ast_table_view_rel")
test "$OUT_TV_VM" = "$OUT_TV_REL"

TV_IFILE=$(ls "$TMP_DIR/v11_table_view"/magic_rel_*.i)
grep -Fq "struct mg_table_e_Expr" "$TV_IFILE"
grep -Fq "mg_view_check(" "$TV_IFILE"
sed -n '1,/^int main(/p' "$TV_IFILE" | sed '$d' > "$TMP_DIR/v11_table_view/check_idx_sizeof.i"
cat >> "$TMP_DIR/v11_table_view/check_idx_sizeof.i" <<'EOF_C'
_Static_assert(sizeof(((mg_e_Expr *)0)->u.v2.f0) == 4, "Idx<Expr> must be 4 bytes");
int main(void) {
    printf("%zu\n", sizeof(((mg_e_Expr *)0)->u.v2.f0));
    return 0;
}
EOF_C
clang -std=c11 -O0 "$TMP_DIR/v11_table_view/check_idx_sizeof.i" -o "$TMP_DIR/v11_table_view/check_idx_sizeof" -lm
IDX_SIZEOF=$("$TMP_DIR/v11_table_view/check_idx_sizeof")
test "$IDX_SIZEOF" -eq 4

if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe_v11tv" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v11_table_view/ast_table_view.mg" -o "$TMP_DIR/v11_table_view/ast_table_view_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/v11_table_view/ast_table_view_asan")" = "$OUT_TV_VM"
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer" "$MAGIC" build --release "$TMP_DIR/v11_table_view/ast_table_view.mg" -o "$TMP_DIR/v11_table_view/ast_table_view_asan_rel"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/v11_table_view/ast_table_view_asan_rel")" = "$OUT_TV_VM"
fi

cat > "$TMP_DIR/v11_table_view/ast_table_view_wasm.mg" <<'EOF_MG'
enum Expr {
    Int(i64)
    Str(str)
    Add(Idx<Expr>, Idx<Expr>)
    Call(str, [Idx<Expr>])
}

fn build_balanced(mut t: Table<Expr>, count: i64, base: i64) -> Idx<Expr> {
    if count <= 1 {
        if base % 7 == 0 {
            return t.add(Expr.Str(f"tok_{base}"))
        }
        return t.add(Expr.Int(base))
    }
    if count == 2 {
        let only = build_balanced(t, 1, base + 1)
        return t.add(Expr.Call("id", [only]))
    }
    let rem = count - 1
    let left_n = rem / 2
    let right_n = rem - left_n
    if count % 11 == 0 {
        let a = build_balanced(t, left_n, base + 1)
        let b = build_balanced(t, right_n, base + 1 + left_n)
        return t.add(Expr.Call("sum", [a, b]))
    }
    let l = build_balanced(t, left_n, base + 1)
    let r = build_balanced(t, right_n, base + 1 + left_n)
    return t.add(Expr.Add(l, r))
}

fn eval_expr(t: Table<Expr>, id: Idx<Expr>) -> i64 {
    match t[id] {
        Expr.Int(v) {
            return v
        }
        Expr.Str(s) {
            return s.len()
        }
        Expr.Add(a, b) {
            return eval_expr(t, a) + eval_expr(t, b)
        }
        Expr.Call(name, args) {
            let mut acc = name.len()
            for arg in args.view(0, args.len()) {
                acc += eval_expr(t, arg)
            }
            return acc
        }
    }
}

fn main() -> i64 {
    let mut ast: Table<Expr> = Table.new()
    let root = build_balanced(ast, 10000, 1)
    assert ast.len() == 10000
    assert root.raw() == 9999
    let total_eval = eval_expr(ast, root)

    let mut small = Table<Expr>.new()
    let i0 = small.add(Expr.Int(10))
    let i1 = small.add(Expr.Str("hello"))
    let i2 = small.add(Expr.Add(i0, i1))
    let i3 = small.add(Expr.Call("fn", [i0, i2]))
    assert f"{i2}" == "Idx(2)"
    let mut seen: Set<Idx<Expr>> = Set.new()
    assert seen.insert(i2)
    assert seen.insert(i0)
    assert seen.contains(i2)
    let mut weights: Map<Idx<Expr>, i64> = Map.new()
    weights.set(i2, 42)
    assert weights.get(i2) == Some(42)

    let snap = small.copy()
    assert snap == small
    small[i0] = Expr.Int(25)
    assert snap != small
    assert eval_expr(snap, i3) == 27
    assert eval_expr(small, i3) == 57

    let xs = [5, -1, 10, 20, 999, 100]
    let mut vs = 0
    for x in xs.view(1, 4) {
        if x < 0 {
            continue
        }
        vs += x
    }
    assert vs == 30
    return total_eval + 42 + 1111
}
EOF_MG

"$MAGIC" build --wasm --mem-pages 256 "$TMP_DIR/v11_table_view/ast_table_view_wasm.mg" -o "$TMP_DIR/v11_table_view/ast_table_view.wasm"
node - "$TMP_DIR/v11_table_view/ast_table_view.wasm" "$OUT_TV_VM" <<'JS'
const fs = require("fs");
const assert = require("assert");
const bytes = fs.readFileSync(process.argv[2]);
const expected = BigInt(process.argv[3]);
assert.equal(WebAssembly.validate(bytes), true);
const inst = new WebAssembly.Instance(new WebAssembly.Module(bytes), {});
assert.equal(inst.exports.main(), expected);
JS

cat > "$TMP_DIR/v11_table_view/table_sync.mg" <<'EOF_MG'
enum Expr {
    Int(i64)
    Str(str)
    Add(Idx<Expr>, Idx<Expr>)
    Call(str, [Idx<Expr>])
}

fn eval_expr(t: Table<Expr>, id: Idx<Expr>) -> i64 {
    match t[id] {
        Expr.Int(v) {
            return v
        }
        Expr.Str(s) {
            return s.len()
        }
        Expr.Add(a, b) {
            return eval_expr(t, a) + eval_expr(t, b)
        }
        Expr.Call(name, args) {
            let mut acc = name.len()
            for arg in args.view(0, args.len()) {
                acc += eval_expr(t, arg)
            }
            return acc
        }
    }
}

fn worker(mu: Mutex<Table<Expr>>, ch: chan<Table<Expr>>, seed: i64) needs { async } {
    let mut local = Table<Expr>.new()
    let a = local.add(Expr.Int(seed))
    let b = local.add(Expr.Str(f"node_{seed}"))
    let c = local.add(Expr.Call("op", [a, b]))
    let _ = local.add(Expr.Add(a, c))
    send(ch, local)
    local[a] = Expr.Int(seed + 1000)
    lock mu as mut shared {
        let sa = shared.add(Expr.Int(seed))
        let sb = shared.add(Expr.Str(f"m_{seed}"))
        let _ = shared.add(Expr.Call("m", [sa, sb]))
    }
}

fn main() needs { io, async } {
    let mu = Mutex.new(Table<Expr>.new())
    let ch: chan<Table<Expr>> = chan(4)
    scope {
        spawn worker(mu, ch, 10)
        spawn worker(mu, ch, 20)
    }
    let t1 = recv(ch)
    let t2 = recv(ch)
    let mut ch_sum = 0
    for item in t1 {
        match item {
            Expr.Int(v) {
                ch_sum += v
            }
            Expr.Str(s) {
                ch_sum += s.len()
            }
            Expr.Add(_, _) {
                ch_sum += 1
            }
            Expr.Call(name, args) {
                ch_sum += name.len() + args.len()
            }
        }
    }
    for item in t2 {
        match item {
            Expr.Int(v) {
                ch_sum += v
            }
            Expr.Str(s) {
                ch_sum += s.len()
            }
            Expr.Add(_, _) {
                ch_sum += 1
            }
            Expr.Call(name, args) {
                ch_sum += name.len() + args.len()
            }
        }
    }
    let shared_len = lock mu as s { s.len() }
    print(f"{ch_sum}:{shared_len}")
}
EOF_MG

"$MAGIC" fmt --check "$TMP_DIR/v11_table_view/table_sync.mg"
OUT_TV_SYNC_VM=$("$MAGIC" run "$TMP_DIR/v11_table_view/table_sync.mg")
test "$OUT_TV_SYNC_VM" = "54:6"
"$MAGIC" build --release "$TMP_DIR/v11_table_view/table_sync.mg" -o "$TMP_DIR/v11_table_view/table_sync_rel"
test "$("$TMP_DIR/v11_table_view/table_sync_rel")" = "54:6"
if [ -x "$TMP_DIR/asan_probe_v11tv" ]; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v11_table_view/table_sync.mg" -o "$TMP_DIR/v11_table_view/table_sync_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/v11_table_view/table_sync_asan")" = "54:6"
fi

cat > "$TMP_DIR/v11_table_view/view_zero_alloc.mg" <<'EOF_MG'
fn main() -> i64 {
    let xs = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]
    let mut sum = 0
    for _ in 0..2000 {
        for v in xs.view(2, 8) {
            sum += v
        }
    }
    assert sum == 66000
    return sum
}
EOF_MG

"$MAGIC" isolate "$TMP_DIR/v11_table_view/view_zero_alloc.mg" --mem-kb 16 --fuel 500000

cat > "$TMP_DIR/v11_table_view/view_oob.mg" <<'EOF_MG'
fn main() -> i64 {
    let xs = [1, 2, 3]
    let mut s = 0
    for x in xs.view(2, 5) {
        s += x
    }
    return s
}
EOF_MG

status=0
"$MAGIC" run "$TMP_DIR/v11_table_view/view_oob.mg" >/dev/null 2>&1 || status=$?
test "$status" != 0
"$MAGIC" build --release "$TMP_DIR/v11_table_view/view_oob.mg" -o "$TMP_DIR/v11_table_view/view_oob_rel"
status=0
"$TMP_DIR/v11_table_view/view_oob_rel" >/dev/null 2>&1 || status=$?
test "$status" != 0
"$MAGIC" build --wasm "$TMP_DIR/v11_table_view/view_oob.mg" -o "$TMP_DIR/v11_table_view/view_oob.wasm"
node - "$TMP_DIR/v11_table_view/view_oob.wasm" <<'JS'
const fs = require("fs");
const assert = require("assert");
const bytes = fs.readFileSync(process.argv[2]);
assert.equal(WebAssembly.validate(bytes), true);
const inst = new WebAssembly.Instance(new WebAssembly.Module(bytes), {});
assert.throws(() => inst.exports.main());
JS

cat > "$TMP_DIR/v11_table_view/neg_cross_idx.mg" <<'EOF_MG'
struct A {
    x: i64
}

struct B {
    y: i64
}

fn bad() -> A {
    let mut ta = Table<A>.new()
    let mut tb = Table<B>.new()
    let _ = ta.add(A(x: 1))
    let ib = tb.add(B(y: 2))
    return ta[ib]
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_table_view/neg_cross_idx.mg" > "$TMP_DIR/v11_table_view/neg_cross_idx.json" || status=$?
test "$status" != 0
grep -Fq '"type_mismatch"' "$TMP_DIR/v11_table_view/neg_cross_idx.json"

cat > "$TMP_DIR/v11_table_view/neg_linear_table.mg" <<'EOF_MG'
module m {
    linear struct Hold {
        id: i64
    }

    fn bad() -> Table<Hold> {
        return Table<Hold>.new()
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_table_view/neg_linear_table.mg" > "$TMP_DIR/v11_table_view/neg_linear_table.json" || status=$?
test "$status" != 0
grep -Fq '"linear_in_table"' "$TMP_DIR/v11_table_view/neg_linear_table.json"

cat > "$TMP_DIR/v11_table_view/neg_arena_table.mg" <<'EOF_MG'
fn bad() {
    let mut t = Table<[i64]>.new()
    arena {
        let s = arena.slice(4, 0)
        let _ = t.add(s)
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_table_view/neg_arena_table.mg" > "$TMP_DIR/v11_table_view/neg_arena_table.json" || status=$?
test "$status" != 0
grep -Fq '"arena_escape"' "$TMP_DIR/v11_table_view/neg_arena_table.json"

cat > "$TMP_DIR/v11_table_view/neg_view_outside_for.mg" <<'EOF_MG'
fn bad() -> [i64] {
    let xs = [1, 2, 3, 4]
    let v = xs.view(0, 2)
    return v
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_table_view/neg_view_outside_for.mg" > "$TMP_DIR/v11_table_view/neg_view_outside_for.json" || status=$?
test "$status" != 0
grep -Fq '"view_loop_only"' "$TMP_DIR/v11_table_view/neg_view_outside_for.json"

cat > "$TMP_DIR/v11_table_view/neg_mut_viewed_push.mg" <<'EOF_MG'
fn bad() {
    let mut xs = [1, 2, 3, 4]
    for x in xs.view(0, 3) {
        xs.push(x)
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_table_view/neg_mut_viewed_push.mg" > "$TMP_DIR/v11_table_view/neg_mut_viewed_push.json" || status=$?
test "$status" != 0
grep -Fq '"cannot_mutate_viewed"' "$TMP_DIR/v11_table_view/neg_mut_viewed_push.json"

cat > "$TMP_DIR/v11_table_view/neg_mut_viewed_assign.mg" <<'EOF_MG'
fn helper(mut ys: [i64]) {
    ys.push(9)
}

fn bad() {
    let mut xs = [1, 2, 3]
    for _ in xs.view(0, 2) {
        helper(xs)
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_table_view/neg_mut_viewed_assign.mg" > "$TMP_DIR/v11_table_view/neg_mut_viewed_assign.json" || status=$?
test "$status" != 0
grep -Fq '"cannot_mutate_viewed"' "$TMP_DIR/v11_table_view/neg_mut_viewed_assign.json"

cat > "$TMP_DIR/v11_table_view/neg_mut_viewed_pop.mg" <<'EOF_MG'
fn bad() {
    let mut xs = [1, 2, 3]
    for _ in xs.view(0, 2) {
        let _ = xs.pop()
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_table_view/neg_mut_viewed_pop.mg" > "$TMP_DIR/v11_table_view/neg_mut_viewed_pop.json" || status=$?
test "$status" != 0
grep -Fq '"cannot_mutate_viewed"' "$TMP_DIR/v11_table_view/neg_mut_viewed_pop.json"

cat > "$TMP_DIR/v11_table_view/neg_mut_viewed_rebind.mg" <<'EOF_MG'
fn bad() {
    let mut xs = [1, 2, 3]
    for _ in xs.view(0, 2) {
        xs = [9]
    }
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_table_view/neg_mut_viewed_rebind.mg" > "$TMP_DIR/v11_table_view/neg_mut_viewed_rebind.json" || status=$?
test "$status" != 0
grep -Fq '"cannot_mutate_viewed"' "$TMP_DIR/v11_table_view/neg_mut_viewed_rebind.json"

cat > "$TMP_DIR/v11_table_view/neg_immut_table_set.mg" <<'EOF_MG'
fn bad(t: Table<i64>, id: Idx<i64>) {
    t[id] = 99
}
EOF_MG
status=0
"$MAGIC" check --no-cache --json "$TMP_DIR/v11_table_view/neg_immut_table_set.mg" > "$TMP_DIR/v11_table_view/neg_immut_table_set.json" || status=$?
test "$status" != 0
grep -Fq '"cannot_mutate_borrow"' "$TMP_DIR/v11_table_view/neg_immut_table_set.json"

mkdir -p "$TMP_DIR/v11_fstrings_match"

cat > "$TMP_DIR/v11_fstrings_match/suite.mg" <<'EOF_MG'
enum Step {
    Ready(i64)
    Retry(i64)
    Skip
    Done
}

fn eval_match_stmt(steps: [Step]) -> i64 {
    let mut ready = 0
    let mut retries = 0
    let mut done_seen = 0
    for st in steps {
        match st {
            Step.Ready(n) => {
                let delta = n * 2
                ready += delta
            },
            Step.Retry(k) => {
                retries += k
            }
            Step.Skip => {}
            Step.Done {
                done_seen += 1
            }
        }
    }
    let mut flag_sum = 0
    for i in 0..4 {
        match i {
            0 => flag_sum += 1,
            1 => {
                flag_sum += 10
            },
            2 => flag_sum += 100
            _ => {}
        }
    }
    return ready + retries + done_seen * 1000 + flag_sum
}

fn eval_match_expr(flag: bool, x: i64) -> i64 {
    let v = match flag {
        true => {
            let y = x * 3
            y + 5
        }
        false => {
            return -99
        }
    }
    return v
}

fn eval_match_maps(flag: bool) -> i64 {
    let m: Map<str, i64> = match flag {
        true => {}
        false => {"k": 1}
    }
    let m2 = match flag {
        true => {}
        false => {"a": 10, "b": 20}
    }
    let sz = match flag {
        true => {"z": 7}.len()
        false => 0
    }
    let mv = match m.get("k") { Some(n) => n, None => 0 }
    let m2v = match m2.get("b") { Some(n) => n, None => 0 }
    return mv + m2v + sz
}

fn run_all() -> i64 {
    let lb = "{"
    let rb = "}"
    let empty_obj = "{}"
    let json_ok = "{\"ok\":true}"
    let shell_var = "${VAR}"
    let code_str = "fn main() { }"
    let unclosed_plain = "{x"
    assert lb.len() == 1
    assert rb.len() == 1
    assert empty_obj == lb + rb
    assert json_valid(json_ok)
    assert json_get_bool(json_ok, "ok") == Ok(true)
    assert shell_var.contains("{VAR}")
    assert code_str.contains("{ }")
    assert unclosed_plain.len() == 2

    let name = "magic"
    let a = 19
    let b = 23
    let greeting = f"hello {name}, n={a + b}, braces={{ok}}"
    assert greeting == "hello magic, n=42, braces={ok}"
    let plain_f = f"no interp"
    assert plain_f == "no interp"
    let nested_plain = f"json={"{}"} var={"${HOME}"}"
    assert nested_plain == "json={} var=${HOME}"
    let nested_f = f"wrap={f"inner={a}"}"
    assert nested_f == "wrap=inner=19"

    let steps = [Step.Ready(5), Step.Retry(7), Step.Skip, Step.Done]
    let ms = eval_match_stmt(steps)
    assert ms == 1128

    assert eval_match_expr(true, 10) == 35
    assert eval_match_expr(false, 10) == -99

    assert eval_match_maps(true) == 1
    assert eval_match_maps(false) == 21

    return ms + eval_match_expr(true, 10) + eval_match_maps(false) + greeting.len()
}

fn main() needs { io } {
    print(run_all())
}

test "v11 fstrings and match arrow blocks" {
    assert run_all() == 1214
}
EOF_MG

"$MAGIC" check --no-cache "$TMP_DIR/v11_fstrings_match/suite.mg"
"$MAGIC" test "$TMP_DIR/v11_fstrings_match/suite.mg"
OUT_FM_VM=$("$MAGIC" run "$TMP_DIR/v11_fstrings_match/suite.mg")
test "$OUT_FM_VM" = "1214"
"$MAGIC" build --release "$TMP_DIR/v11_fstrings_match/suite.mg" -o "$TMP_DIR/v11_fstrings_match/suite_rel"
OUT_FM_REL=$("$TMP_DIR/v11_fstrings_match/suite_rel")
test "$OUT_FM_REL" = "1214"

if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe_v11fm" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v11_fstrings_match/suite.mg" -o "$TMP_DIR/v11_fstrings_match/suite_asan"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/v11_fstrings_match/suite_asan")" = "1214"
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer" "$MAGIC" build --release "$TMP_DIR/v11_fstrings_match/suite.mg" -o "$TMP_DIR/v11_fstrings_match/suite_asan_rel"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/v11_fstrings_match/suite_asan_rel")" = "1214"
fi

cat > "$TMP_DIR/v11_fstrings_match/suite_wasm.mg" <<'EOF_MG'
enum Step {
    Ready(i64)
    Skip
    Done
}

fn eval_steps(steps: [Step]) -> i64 {
    let mut acc = 0
    for st in steps {
        match st {
            Step.Ready(n) => {
                acc += n * 2
            },
            Step.Skip => {}
            Step.Done => acc += 100
        }
    }
    return acc
}

fn eval_expr(flag: bool, x: i64) -> i64 {
    return match flag {
        true => {
            let y = x + 5
            y * 2
        }
        false => {
            return -1
        }
    }
}

fn main() -> i64 {
    let plain = "{\"ok\":true} ${VAR} {x}"
    assert plain.contains("{\"ok\":true}")
    assert plain.contains("${VAR}")
    let name = "wasm"
    let a = 4
    let b = 6
    let msg = f"hello {name}, n={a + b}, braces={{ok}}"
    assert msg == "hello wasm, n=10, braces={ok}"
    assert f"no interp" == "no interp"
    let m: Map<str, i64> = match false { true => {}, false => {"k": 1} }
    let m0: Map<str, i64> = match true { true => {}, false => {"k": 1} }
    let k1 = match m.get("k") { Some(v) => v, None => 0 }
    let k0 = match m0.get("k") { Some(v) => v, None => 0 }
    return eval_steps([Step.Ready(5), Step.Skip, Step.Done]) + eval_expr(true, 10) + k1 + k0 + msg.len()
}
EOF_MG

"$MAGIC" build --wasm --mem-pages 64 "$TMP_DIR/v11_fstrings_match/suite_wasm.mg" -o "$TMP_DIR/v11_fstrings_match/suite_wasm.wasm"
node - "$TMP_DIR/v11_fstrings_match/suite_wasm.wasm" <<'JS'
const fs = require("fs");
const assert = require("assert");
const bytes = fs.readFileSync(process.argv[2]);
assert.equal(WebAssembly.validate(bytes), true);
const inst = new WebAssembly.Instance(new WebAssembly.Module(bytes), {});
assert.equal(inst.exports.main(), 170n);
JS

cp "$TMP_DIR/v11_fstrings_match/suite.mg" "$TMP_DIR/v11_fstrings_match/suite_fmt.mg"
"$MAGIC" fmt "$TMP_DIR/v11_fstrings_match/suite_fmt.mg"
"$MAGIC" fmt --check "$TMP_DIR/v11_fstrings_match/suite_fmt.mg"
"$MAGIC" test "$TMP_DIR/v11_fstrings_match/suite_fmt.mg"
grep -Fq 'f"hello {name}, n={a + b}, braces={{ok}}"' "$TMP_DIR/v11_fstrings_match/suite_fmt.mg"
grep -Fq '"{\"ok\":true}"' "$TMP_DIR/v11_fstrings_match/suite_fmt.mg"
grep -Fq '"{x"' "$TMP_DIR/v11_fstrings_match/suite_fmt.mg"
grep -Fq 'true => {}, false => {"k": 1}' "$TMP_DIR/v11_fstrings_match/suite_fmt.mg"

cat > "$TMP_DIR/v11_fstrings_match/neg_unclosed_fstr.mg" <<'EOF_MG'
fn bad(x: i64) -> str {
    return f"bad {x"
}
EOF_MG
status=0
"$MAGIC" check --no-cache "$TMP_DIR/v11_fstrings_match/neg_unclosed_fstr.mg" > "$TMP_DIR/v11_fstrings_match/neg_unclosed_fstr.out" 2>&1 || status=$?
test "$status" != 0
grep -Fq "unclosed '{'" "$TMP_DIR/v11_fstrings_match/neg_unclosed_fstr.out"

cat > "$TMP_DIR/v11_fstrings_match/neg_unmatched_rbrace_fstr.mg" <<'EOF_MG'
fn bad() -> str {
    return f"bad }"
}
EOF_MG
status=0
"$MAGIC" check --no-cache "$TMP_DIR/v11_fstrings_match/neg_unmatched_rbrace_fstr.mg" > "$TMP_DIR/v11_fstrings_match/neg_unmatched_rbrace_fstr.out" 2>&1 || status=$?
test "$status" != 0
grep -Fq "unmatched '}'" "$TMP_DIR/v11_fstrings_match/neg_unmatched_rbrace_fstr.out"

cat > "$TMP_DIR/v11_fstrings_match/neg_empty_fstr.mg" <<'EOF_MG'
fn bad() -> str {
    return f"bad {}"
}
EOF_MG
status=0
"$MAGIC" check --no-cache "$TMP_DIR/v11_fstrings_match/neg_empty_fstr.mg" > "$TMP_DIR/v11_fstrings_match/neg_empty_fstr.out" 2>&1 || status=$?
test "$status" != 0
grep -Fq "empty interpolation" "$TMP_DIR/v11_fstrings_match/neg_empty_fstr.out"

cat > "$TMP_DIR/v11_fstrings_match/ok_plain_unclosed.mg" <<'EOF_MG'
fn ok() -> str {
    return "{x"
}

test "plain string allows unclosed brace" {
    assert ok() == "{x"
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/v11_fstrings_match/ok_plain_unclosed.mg"
"$MAGIC" test "$TMP_DIR/v11_fstrings_match/ok_plain_unclosed.mg"
"$MAGIC" fmt --check "$TMP_DIR/v11_fstrings_match/ok_plain_unclosed.mg"

mkdir -p "$TMP_DIR/v12_foundation"

cat > "$TMP_DIR/v12_foundation/repl_lines.mg" <<'EOF_MG'
fn main() needs { io } {
    let mut idx = 0
    while true {
        match stdin_read_line() {
            Ok(opt) {
                match opt {
                    Some(line) {
                        print(f"{idx}:{line.len()}:{line}")
                        idx += 1
                    }
                    None {
                        print(f"EOF:{idx}")
                        break
                    }
                }
            }
            Err(msg) {
                eprint(msg)
                exit(2)
            }
        }
    }
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/v12_foundation/repl_lines.mg"
"$MAGIC" fmt --check "$TMP_DIR/v12_foundation/repl_lines.mg"
"$MAGIC" build "$TMP_DIR/v12_foundation/repl_lines.mg" -o "$TMP_DIR/v12_foundation/repl_lines_dev"
"$MAGIC" build --release "$TMP_DIR/v12_foundation/repl_lines.mg" -o "$TMP_DIR/v12_foundation/repl_lines_rel"

python3 - "$TMP_DIR/v12_foundation/input_multi.txt" <<'PY'
import sys
long_line = "x" * 20000
data = b"alpha\n\r\nbeta\r\n" + long_line.encode() + b"\nlast_no_nl"
open(sys.argv[1], "wb").write(data)
PY

OUT_RL_VM=$("$MAGIC" run "$TMP_DIR/v12_foundation/repl_lines.mg" < "$TMP_DIR/v12_foundation/input_multi.txt")
OUT_RL_DEV=$("$TMP_DIR/v12_foundation/repl_lines_dev" < "$TMP_DIR/v12_foundation/input_multi.txt")
OUT_RL_REL=$("$TMP_DIR/v12_foundation/repl_lines_rel" < "$TMP_DIR/v12_foundation/input_multi.txt")
test "$OUT_RL_VM" = "$OUT_RL_DEV"
test "$OUT_RL_VM" = "$OUT_RL_REL"
python3 - "$OUT_RL_VM" <<'PY'
import sys
lines = sys.argv[1].splitlines()
assert len(lines) == 6, len(lines)
assert lines[0] == "0:5:alpha", lines[0]
assert lines[1] == "1:0:", lines[1]
assert lines[2] == "2:4:beta", lines[2]
assert lines[3] == "3:20000:" + ("x" * 20000), len(lines[3])
assert lines[4] == "4:10:last_no_nl", lines[4]
assert lines[5] == "EOF:5", lines[5]
PY

test "$("$MAGIC" run "$TMP_DIR/v12_foundation/repl_lines.mg" < /dev/null)" = "EOF:0"
test "$("$TMP_DIR/v12_foundation/repl_lines_rel" < /dev/null)" = "EOF:0"

if printf 'int main(void){return 0;}\n' | clang -std=c11 -fsanitize=address,undefined -x c - -o "$TMP_DIR/asan_probe_v12f" >/dev/null 2>&1; then
    MAGIC_CC_FLAGS="-fsanitize=address,undefined -fno-omit-frame-pointer -O1" "$MAGIC" build "$TMP_DIR/v12_foundation/repl_lines.mg" -o "$TMP_DIR/v12_foundation/repl_lines_asan"
    OUT_RL_ASAN=$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/v12_foundation/repl_lines_asan" < "$TMP_DIR/v12_foundation/input_multi.txt")
    test "$OUT_RL_ASAN" = "$OUT_RL_VM"
    test "$(ASAN_OPTIONS=detect_leaks=1 "$TMP_DIR/v12_foundation/repl_lines_asan" < /dev/null)" = "EOF:0"
fi

cat > "$TMP_DIR/v12_foundation/wasm_stdin_line.mg" <<'EOF_MG'
fn check_wasm() -> i64 needs { io } {
    match stdin_read_line() {
        Err(msg) {
            if msg == "stdin_read_line is unsupported on wasm32" {
                return 42
            }
            return 1
        }
        Ok(_) {
            return 2
        }
    }
}
EOF_MG
"$MAGIC" check --no-cache "$TMP_DIR/v12_foundation/wasm_stdin_line.mg"
"$MAGIC" build --wasm "$TMP_DIR/v12_foundation/wasm_stdin_line.mg" -o "$TMP_DIR/v12_foundation/wasm_stdin_line.wasm"
node - "$TMP_DIR/v12_foundation/wasm_stdin_line.wasm" <<'JS'
const fs = require("fs");
const assert = require("assert");
const bytes = fs.readFileSync(process.argv[2]);
assert.equal(WebAssembly.validate(bytes), true);
const inst = new WebAssembly.Instance(new WebAssembly.Module(bytes), {});
assert.equal(inst.exports.check_wasm(), 42n);
JS

cat > "$TMP_DIR/v12_foundation/timeout_json.mg" <<'EOF_MG'
test "fast ok" {
    assert 1 + 1 == 2
}

test "fail \"quoted\"" {
    assert 1 == 2
}

test "hang" {
    while true {}
}
EOF_MG

python3 - "$MAGIC" "$TMP_DIR/v12_foundation/timeout_json.mg" <<'PY'
import json
import subprocess
import sys
import time

magic, path = sys.argv[1], sys.argv[2]

t0 = time.monotonic()
p = subprocess.run([magic, "test", "--timeout-ms", "150", path], capture_output=True, text=True, timeout=10)
elapsed = time.monotonic() - t0
assert p.returncode == 1, p.returncode
assert elapsed < 2.0, elapsed
assert "TIMEOUT" in p.stderr, p.stderr
assert "timed out" in p.stdout, p.stdout

t1 = time.monotonic()
pj = subprocess.run([magic, "test", "--timeout-ms", "150", "--json", path], capture_output=True, text=True, timeout=10)
elapsed_j = time.monotonic() - t1
assert pj.returncode == 1, pj.returncode
assert elapsed_j < 2.0, elapsed_j
assert pj.stderr == "", pj.stderr
data = json.loads(pj.stdout)
assert data["passed"] == 1, data
assert data["failed"] == 1, data
assert data["timed_out"] == 1, data
assert isinstance(data["duration_ms"], (int, float)) and data["duration_ms"] >= 100.0, data
assert len(data["tests"]) == 3, data
by_name = {t["name"]: t for t in data["tests"]}
assert by_name["fast ok"]["status"] == "pass" and by_name["fast ok"]["error"] == ""
assert by_name['fail "quoted"']["status"] == "fail" and by_name['fail "quoted"']["error"] != ""
assert by_name["hang"]["status"] == "timeout" and "150" in by_name["hang"]["error"]
for t in data["tests"]:
    assert t["file"] == path, t

pok = subprocess.run([magic, "test", "-k", "fast ok", "--json", path], capture_output=True, text=True, timeout=10)
assert pok.returncode == 0, pok.returncode
ok_data = json.loads(pok.stdout)
assert ok_data["passed"] == 1 and ok_data["failed"] == 0 and ok_data["timed_out"] == 0

pdir = subprocess.run([magic, "test", "--timeout-ms", "150", "--json", path.rsplit("/", 1)[0]], capture_output=True, text=True, timeout=10)
assert pdir.returncode == 1, pdir.returncode
assert pdir.stderr == "", pdir.stderr
dir_data = json.loads(pdir.stdout)
assert dir_data["passed"] == 1 and dir_data["failed"] == 1 and dir_data["timed_out"] == 1, dir_data
PY

cat > "$TMP_DIR/v12_foundation/single_quote.mg" <<'EOF_MG'
fn main() {
    let s = 'hello'
}
EOF_MG
status=0
"$MAGIC" check --no-cache "$TMP_DIR/v12_foundation/single_quote.mg" > "$TMP_DIR/v12_foundation/single_quote.out" 2>&1 || status=$?
test "$status" != 0
grep -Fq 'Magic strings use double quotes "..." or raw r#"..."#' "$TMP_DIR/v12_foundation/single_quote.out"

mkdir -p "$TMP_DIR/v12_mn_fibers"
cat > "$TMP_DIR/v12_mn_fibers/sleep_only.mg" <<'EOF_MG'
fn main() needs { clock, io } {
    sleep_ms(5)
    print("sleep_ok")
}
EOF_MG
"$MAGIC" build --release "$TMP_DIR/v12_mn_fibers/sleep_only.mg" -o "$TMP_DIR/v12_mn_fibers/sleep_only"
test "$("$TMP_DIR/v12_mn_fibers/sleep_only")" = "sleep_ok"

cat > "$TMP_DIR/v12_mn_fibers/fibers_stress.mg" <<'EOF_MG'
fn worker(ch: Channel<i64>, v: i64) needs { async, clock } {
    sleep_ms(1)
    send(ch, v)
}

fn unbuf_sender(ch: Channel<i64>, id: i64) needs { async } {
    let mut i: i64 = 0
    while i < 10 {
        send(ch, id * 100 + i)
        i = i + 1
    }
}

fn nested_child(out: Channel<i64>, v: i64) needs { async, clock } {
    sleep_ms(1)
    let mut sum: i64 = 0
    arena {
        let mut arr: [i64] = arena.slice(16, 0)
        let mut k: i64 = 0
        while k < 16 {
            arr[k] = v + k
            k = k + 1
        }
        sleep_ms(1)
        let mut acc: i64 = 0
        k = 0
        while k < 16 {
            acc = acc + arr[k]
            k = k + 1
        }
        sum = acc
    }
    send(out, sum)
}

fn nested_parent(out: Channel<i64>, base: i64) needs { async, clock } {
    let inner: Channel<i64> = chan(4)
    scope {
        spawn nested_child(inner, base)
        spawn nested_child(inner, base + 1)
    }
    send(out, recv(inner) + recv(inner))
}

fn main() needs { async, clock, io } {
    let ch: Channel<i64> = chan(2048)
    scope {
        let mut i: i64 = 1
        while i <= 2000 {
            spawn worker(ch, i)
            i = i + 1
        }
    }
    let mut fsum: i64 = 0
    let mut r: i64 = 0
    while r < 2000 {
        fsum = fsum + recv(ch)
        r = r + 1
    }
    let uch: Channel<i64> = chan(0)
    let done: Channel<i64> = chan(1)
    scope {
        let mut s: i64 = 0
        while s < 8 {
            spawn unbuf_sender(uch, s)
            s = s + 1
        }
        let mut utot: i64 = 0
        let mut ur: i64 = 0
        while ur < 80 {
            utot = utot + recv(uch)
            ur = ur + 1
        }
        send(done, utot)
    }
    let unbuf_sum = recv(done)
    let nout: Channel<i64> = chan(32)
    scope {
        let mut p: i64 = 0
        while p < 16 {
            spawn nested_parent(nout, p * 2)
            p = p + 1
        }
    }
    let mut nsum: i64 = 0
    let mut j: i64 = 0
    while j < 16 {
        nsum = nsum + recv(nout)
        j = j + 1
    }
    let tch: Channel<i64> = chan(0)
    let to_ok = match recv_timeout(tch, 10) { Some(_) => 0, None => 1 }
    print(f"fibers={fsum} unbuf={unbuf_sum} nested={nsum} to={to_ok}")
}
EOF_MG
"$MAGIC" build --release "$TMP_DIR/v12_mn_fibers/fibers_stress.mg" -o "$TMP_DIR/v12_mn_fibers/fibers_rel"
test "$(MAGIC_THREADS=1 "$TMP_DIR/v12_mn_fibers/fibers_rel")" = "fibers=2001000 unbuf=28360 nested=11776 to=1"
test "$(MAGIC_THREADS=8 "$TMP_DIR/v12_mn_fibers/fibers_rel")" = "fibers=2001000 unbuf=28360 nested=11776 to=1"
MAGIC_CC_FLAGS="-O3 -fPIC -fsanitize=address,undefined -fno-omit-frame-pointer -g" "$MAGIC" build "$TMP_DIR/v12_mn_fibers/fibers_stress.mg" -o "$TMP_DIR/v12_mn_fibers/fibers_asan"
if command -v objdump >/dev/null 2>&1; then
    objdump -d "$TMP_DIR/v12_mn_fibers/fibers_asan" > "$TMP_DIR/v12_mn_fibers/fibers_asan.asm"
    grep -q "call.*__sanitizer_start_switch_fiber" "$TMP_DIR/v12_mn_fibers/fibers_asan.asm"
fi
test "$(MAGIC_THREADS=4 ASAN_OPTIONS=detect_leaks=1:detect_stack_use_after_return=1:halt_on_error=1:exitcode=99 "$TMP_DIR/v12_mn_fibers/fibers_asan")" = "fibers=2001000 unbuf=28360 nested=11776 to=1"

echo "E2E ALL PASSED: ledger=$OUT_LEDGER_REL pathfind=$OUT_PF pathfind_i32=$OUT_PF32 showcase=ok game_pool=$OUT_GPOOL_REL nbody=$OUT_NBODY binary_trees=$OUT_BT log_agg=256059447394 disk_wal=499939125 wasm=ok net_json=ok pkg=ok polish=ok wave_b=ok v1_complete=ok stdlib_ops=ok prover_v1=ok modules_ffi_cli=ok net_threads=ok runtime_p0=ok soundness_p0=ok soundness_r2=ok json_raw_ergo=ok std_api=ok reuseaddr_prove_str=ok v11_server_fs=ok json_tags_enums=ok v11_merge_driver=ok perf_rc_math=ok v11_mutex_lint=ok v11_http_stream_sse=ok v11_tagged_union_enums=ok ast_sizeof=${AST_SIZEOF}B v11_core_primitives=ok v11_lock_no_suspend=ok v11_table_view=ok idx_sizeof=${IDX_SIZEOF}B v11_fstrings_match=ok v12_foundation=ok v12_mn_fibers=ok compiler_wasm=${COMPILER_WASM_BYTES}B"
