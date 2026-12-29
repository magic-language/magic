const { spawnSync } = require('node:child_process')
const { readFileSync, writeFileSync } = require('node:fs')
const { join } = require('node:path')
const { runInNewContext } = require('node:vm')
const [magic, tmp] = process.argv.slice(2)

function run(cmd, ...args) {
    const p = spawnSync(cmd, args, { cwd: tmp, encoding: 'utf8', timeout: 15000 })
    if (p.error) throw p.error
    return p
}

function build(file, mode, out) {
    const p = run(magic, 'build', '--' + mode, file, '-o', out)
    if (p.status !== 0) throw Error(p.stderr || p.stdout || p.signal)
}

function execute(file, mode, allow) {
    if (mode === 'vm') {
        const p = run(magic, 'isolate', file, '--json', '--allow', allow, '--fuel', '100000000', '--mem-kb', '4096')
        const result = JSON.parse(p.stdout || p.stderr)
        if (p.status === 0 && result.ok) return result.result
        if (p.status === 1 && result.code === 'runtime_error') return 'trap'
        if (p.status === 1 && ['assert_failed', 'arena_oom'].includes(result.code)) return result.code
        throw Error(p.stderr || p.stdout)
    }
    const out = file + '.' + mode
    build(file, mode, out)
    if (mode === 'wasm') {
        const module = new WebAssembly.Module(readFileSync(out))
        const { main } = new WebAssembly.Instance(module).exports
        try {
            return String(runInNewContext('main()', { main }, { timeout: 5000 }))
        } catch (error) {
            if (error instanceof WebAssembly.RuntimeError) return 'trap'
            throw error
        }
    }
    const p = run(out)
    if (p.status === 101 || p.signal === 'SIGILL') return 'trap'
    if (p.status !== 0) throw Error(p.stderr || p.signal || p.status)
    return p.stdout.trim()
}

let checked = 0
let nativeChecked = 0
function compare(name, expected, src, modes = ['vm', 'dev', 'release', 'wasm'], allow = 'io,clock') {
    const file = join(tmp, name + '.mg')
    writeFileSync(file, src.trim() + '\n')
    for (const mode of modes) {
        try {
            const got = execute(file, mode, allow)
            const want = mode !== 'vm' && ['assert_failed', 'arena_oom'].includes(expected) ? 'trap' : String(expected)
            if (got !== want) throw Error('expected ' + want + ', got ' + got)
        } catch (error) {
            console.error(name + ' (' + mode + ') ' + error.message)
            process.exitCode = 1
        }
    }
    if (modes.includes('wasm')) checked += 1
    else nativeChecked += 1
}

compare('line_views', 3, `
fn main() -> i64 {
    let input = "first\\r\\n\\nthird\\r"
    let parts = input.lines()
    assert parts.len() == 3
    assert parts[0] == "first"
    assert parts[1] == ""
    assert parts[2] == "third\\r"
    assert "".lines().len() == 0
    assert "a\\n".lines().len() == 1
    let mut count = 0
    for line in input.lines() {
        assert parts[count] == line
        count = count + 1
    }
    return count
}
`)

compare('split_views', 4, `
fn main() -> i64 {
    let input = "🥖é🥖🥖"
    let parts = input.split("🥖")
    assert parts.len() == 4
    assert parts[0] == ""
    assert parts[1] == "é"
    assert parts[2] == ""
    assert parts[3] == ""
    assert "".split(",").len() == 1
    assert "éx".split("")[0] == ""
    assert "abc".split("::")[0] == "abc"
    assert "1::2::3".split("::")[0] == "1"
    assert "a::b::::c".split("::")[2] == ""
    let mut count = 0
    for field in input.split("🥖") {
        assert parts[count] == field
        count = count + 1
    }
    let chars = "🥖é".split("")
    assert chars.len() == 4
    assert chars[1] == "🥖"
    assert chars[2] == "é"
    return count
}
`)

compare('text_method_views', 2, `
fn main() -> i64 {
    let raw = "  雪β\\t"
    let label = raw.trim()
    assert label.starts_with("雪")
    assert label.ends_with("β")
    assert label.ends_with("")
    assert not label.ends_with("雪")
    assert label.contains("β")
    assert label.find("β") == 3
    assert "x".concat(label) == "x雪β"
    assert label.find_byte(206, 2) == 3
    assert label.byte_at(-1) == -1
    assert label.slice(0, 3) == "雪"
    let counts: Map<str, i64> = Map.new()
    counts.add(label, 1)
    counts.add("x雪β!".slice(1, 6), 1)
    assert counts.get("雪β") == Some(2)
    assert counts.len() == 1
    return label.slice(3, 5).len()
}
`)

compare('shared_text_library', 42, `
fn main() -> i64 {
    let s = " +42 "
    assert str_contains(s, "42") and s.contains(" ")
    assert s.contains("") and not str_contains("snow", "雪")
    assert s.to_int() == str_to_int(s)
    return s.to_int()
}
`)

compare('declared_text_functions', 123, `
fn str_to_int(s: str) -> i64 {
    return 123
}

fn str_contains(n: i64) -> bool {
    return n == 123
}

fn main() -> i64 {
    let n = str_to_int("abc")
    assert str_contains(n)
    assert "abc".to_int() == -1 and "abc".contains("b")
    return n
}
`)

compare('checked_text_intrinsic', 1, `
fn str_find(text: str, part: str) -> i64 {
    return 99
}

fn main() -> i64 {
    return str_find("abc", "b")
}
`)

compare('parse_integer_option', 1, `
fn main() -> i64 {
    assert "0".parse_i64() == Some(0)
    assert "-1".parse_i64() == Some(-1)
    assert "+0030".parse_i64() == Some(30)
    assert "9223372036854775807".parse_i64() == Some(9223372036854775807)
    assert "-9223372036854775808".parse_i64() == Some(-9223372036854775808)
    assert "9223372036854775808".parse_i64().is_none()
    assert "-9223372036854775809".parse_i64().is_none()
    assert "18446744073709551616".parse_i64().is_none()
    for s in ["", "+", "-", " --5", "1 ", "1.2", "7x", "٢"] {
        assert s.parse_i64().is_none()
    }
    return 1
}
`)

compare('interpolation_quoted', 17, String.raw`
fn main() -> i64 {
    assert f"{str_to_int("x")}" == "-1"
    assert f"one={"a b".split(" ")[0]}!" == "one=a!"
    assert f"one={str_to_int(\"3\")}" == "one=3"
    assert f"nested={f"x{str_to_int("7")}"}" == "nested=x7"
    assert f"braces={"{a}"}" == "braces={a}"
    assert f"quote={"\""}" == "quote=\""
    assert f"x={({"a": 9}).get("a")}" == "x=Some(9)"
    return 17
}
`)

compare('text_order_utf8', 1, `
fn main() -> i64 {
    assert "" < "a"
    assert "a" <= "a"
    assert "a" < "ab"
    assert "A" < "a"
    assert "z" < "é"
    assert "👋" >= "雪"
    assert not ("é" > "é")
    assert "és".slice(0, 2) <= "é"
    let mut names = "🦉,雪,z,a,é,aA,,A".split(",")
    names.sort()
    let map = {"🦉": 1, "雪": 2, "z": 3, "a": 4, "é": 5, "aA": 6, "": 7, "A": 8}
    let keys = map.keys()
    for i in range(names.len()) {
        assert names[i] == keys[i]
    }
    return 1
}
`)

compare('sort_views', 13, `
fn main() -> i64 {
    let mut values: [i32] = [5, -7, 13, 0, 5, 2]
    let alias = values
    values.sort()
    assert alias[0] == -7
    assert alias[1] == 0
    assert alias[2] == 2
    assert alias[3] == 5
    assert alias[4] == 5
    let mut empty: [i32] = []
    empty.sort()
    let mut one: [i32] = [4]
    one.sort()
    assert one[0] == 4
    let mut flags = [true, false, true, false]
    flags.sort()
    assert not flags[0] and not flags[1] and flags[2] and flags[3]
    return i64(values[5])
}
`)

compare('sort_records', 8, `
struct Row {
    name: str
    n: i64
}

fn earlier(a: Row, b: Row) -> bool {
    if a.n == b.n {
        return a.name < b.name
    }
    return a.n > b.n
}

fn main() -> i64 {
    let mut rows = [Row(name: "z", n: 6), Row(name: "c", n: 2), Row(name: "a", n: 6), Row(name: "b", n: 1)]
    rows.sort_by(earlier)
    assert rows[0].name == "a"
    assert rows[1].name == "z"
    assert rows[2].name == "c"
    assert rows[3].name == "b"
    return rows[0].n + rows[2].n
}
`)

compare('sort_arena', 65535, `
fn descending(a: u16, b: u16) -> bool {
    return a > b
}

fn main() -> i64 {
    arena {
        let mut xs = arena.slice(180, u16(65535))
        for i in range(179) {
            xs[i] = u16((i * 23 + 9) % 100)
        }
        xs.sort_by(descending)
        for i in range(1, xs.len()) {
            assert xs[i - 1] >= xs[i]
        }
        xs.sort()
        for i in range(1, xs.len()) {
            assert xs[i - 1] <= xs[i]
        }
        return i64(xs[179])
    }
}
`)

compare('sort_floats', 1, `
fn main() -> i64 {
    let zero = black_box(0.0)
    let nan = zero / zero
    let mut nums = [nan, 9.0, -0.5, 1.0, 0.0, nan]
    nums.sort()
    assert nums[0] == -0.5
    assert nums[1] == 0.0
    assert nums[2] == 1.0
    assert nums[3] == 9.0
    assert nums[4] != nums[4]
    assert nums[5] != nums[5]
    return 1
}
`)

compare('split_calls_once', 14, `
fn value(mut n: i64) -> str {
    n = n + 1
    return "a::b::c"
}

fn separator(mut n: i64) -> str {
    n = n + 10
    return "::"
}

fn main() -> i64 {
    let mut n = 0
    for part in value(n).split(separator(n)) {
        n = n + 1
        if part == "b" {
            continue
        }
        if part == "c" {
            break
        }
        assert part == "a"
    }
    return n
}
`)

compare('split_saved_source', 2, `
fn main() -> i64 {
    let mut source = "a\\nb\\n"
    let mut n = 0
    for line in source.lines() {
        source = ""
        assert line.len() == 1
        n = n + 1
    }
    return n
}
`)

compare('empty_lines_index', 'trap', `
fn main() -> i64 {
    return "".lines()[0].len()
}
`)

compare('split_trap', 'trap', `
fn main() -> i64 {
    return "one".split(",")[1].len()
}
`)

compare('sort_user_check', 'assert_failed', `
fn lower(a: i64, b: i64) -> bool {
    assert a != b
    return a < b
}

fn main() -> i64 {
    let mut xs = [4, 4]
    xs.sort_by(lower)
    return xs[0]
}
`)

compare('payload_command', 19, `
enum Cmd {
    Buy(str, i64)
    Quit
}

fn price(cmd: Cmd) -> i64 {
    match cmd {
        Buy(name, amount) {
            if name == "cake" {
                return amount
            }
            return 0
        }
        Quit { return 1 }
    }
}

fn main() -> i64 {
    let command = Cmd.Buy("cake", 18)
    assert command == Cmd.Buy("cake", 18)
    assert command != Cmd.Buy("tea", 18)
    assert command != Cmd.Quit
    assert f"{command}" == "Buy(cake, 18)"
    assert f"{Cmd.Quit}" == "Quit"
    return price(command) + price(Cmd.Quit)
}
`)

compare('payload_nested', 37, `
struct Entry {
    word: str
    count: i64
}

enum Item {
    Text(str)
    Count(Entry)
    Missing
}

enum Message {
    ItemValue(Item)
    Done
}

fn decode(event: Message) -> i64 {
    match event {
        ItemValue(item) {
            match item {
                Count(entry) { return entry.count }
                Text(s) { return s.len() }
                Missing { return 0 }
            }
        }
        Done { return 0 }
    }
}

fn main() -> i64 {
    let events = [Message.Done, Message.ItemValue(Item.Count(Entry(word: "fruit", count: 34))), Message.ItemValue(Item.Text("abc"))]
    let mut sum = 0
    for event in events {
        sum = sum + decode(event)
    }
    assert to_str(events) == "[Done, ItemValue(Count((fruit, 34))), ItemValue(Text(abc))]"
    return sum
}
`)
compare('payload_rebind', 11, `
enum State {
    Ready(i64, i64)
    Empty
}

fn load(mut count: i64) -> State {
    count = count + 1
    return State.Ready(count, count + 9)
}

fn main() -> i64 {
    let mut n = 0
    let mut value = load(n)
    match value {
        Ready(a, b) {
            value = State.Empty
            assert a == 1
            assert b == 10
        }
        Empty { return 0 }
    }
    assert value == State.Empty
    match load(n) {
        Ready(a, b) {
            assert n == 2
            return b
        }
        _ { return 0 }
    }
}
`)

compare('payload_slices_and_options', 10, `
enum Cache {
    Hit([i32], Option<i64>)
    Label(str)
    Miss
}

fn inspect_value(c: Cache) -> i64 {
    match c {
        Hit(xs, age) {
            assert age == Some(5)
            return i64(xs[0])
        }
        Label(s) { return s.len() }
        Miss { return 0 }
    }
}

fn main() -> i64 {
    let xs: [i32] = [7]
    let item = Cache.Hit(xs, Some(5))
    let entries: Map<str, Cache> = {"a": item, "b": Cache.Label("abc"), "c": Cache.Miss}
    xs.push(2)
    assert entries.get("a") == Some(item)
    assert to_str(item) == "Hit([7, 2], Some(5))"
    let mut total = 0
    for key in entries.keys() {
        match entries.get(key) {
            Some(v) { total = total + inspect_value(v) }
            None { return -1 }
        }
    }
    return total
}
`)

compare('payload_in_result', 41, `
enum Fault {
    Bad(i64, str)
    Lost
}

fn read(n: i64) -> Result<i64, Fault> {
    if n <= 0 {
        return Err(Fault.Bad(n, "expected a positive number"))
    }
    return Ok(n)
}

fn double(n: i64) -> Result<i64, Fault> {
    return Ok(2 * read(n)?)
}

fn main() -> i64 {
    let got = double(-41)
    assert got != Err(Fault.Lost)
    assert got == Err(Fault.Bad(-41, "expected a positive number"))
    assert double(3) == Ok(6)
    match got {
        Ok(v) { return v }
        Err(fault) {
            match fault {
                Bad(n, reason) {
                    assert reason.starts_with("expected")
                    return -n
                }
                Lost { return 0 }
            }
        }
    }
}
`)

compare('payload_narrow', 19, `
enum Bit {
    Byte(u8)
    Small(i8)
    Wide(u64)
    Stop
}

fn main() -> i64 {
    let cells = [Bit.Byte(255), Bit.Small(-1), Bit.Wide(18446744073709551615), Bit.Stop]
    let mut sum = 0
    for cell in cells {
        match cell {
            Byte(x) {
                assert x == 255
                sum = sum + 9
            }
            Small(x) {
                assert x == -1
                sum = sum + 1
            }
            Wide(x) {
                assert x == 18446744073709551615
                sum = sum + 8
            }
            Stop { sum = sum + 1 }
        }
    }
    return sum
}
`)

compare('payload_heap_link', 12, `
enum Tree {
    Leaf(i64)
    Branch([Tree])
}

fn weight(node: Tree) -> i64 {
    match node {
        Leaf(n) { return n }
        Branch(nodes) {
            let mut n = 0
            for child in nodes {
                n = n + weight(child)
            }
            return n
        }
    }
}

fn main() -> i64 {
    let t = Tree.Branch([Tree.Leaf(4), Tree.Branch([Tree.Leaf(8)])])
    assert to_str(t) == "Branch([Leaf(4), Branch([Leaf(8)])])"
    return weight(t)
}
`)

compare('payload_pool_and_mut', 13, `
enum Event {
    Delta(i16)
    Flag(bool, u8)
    Clear
}

fn change(mut e: Event) {
    match e {
        Delta(n) { e = Event.Flag(true, u8(n)) }
        _ { e = Event.Clear }
    }
}

fn main() -> i64 {
    let p: Pool<Event> = Pool.new(1)
    let mut x = Event.Delta(13)
    change(x)
    match p.insert(x) {
        Some(id) {
            change(x)
            assert x == Event.Clear
            match p.get(id) {
                Some(e) {
                    match e {
                        Flag(active, num) {
                            assert active
                            return i64(num)
                        }
                        _ { return 0 }
                    }
                }
                None { return -1 }
            }
        }
        None { return -2 }
    }
}
`)

compare('sum_slice', 15, `
fn sum_slice(xs: [i32]) -> i64 {
    let mut total: i64 = 0
    for i in range(xs.len()) {
        total = total + i64(xs[i])
    }
    return total
}

fn main() -> i64 {
    let xs: [i32] = [3, 4, 8]
    return sum_slice(xs)
}
`)

compare('brace_layout', 11, `
struct Pair { left: i64, right: i64 }

fn main() -> i64 needs {
   io,
}
{
   let row = Pair(left: 3, right: 8)
      let counts = {
 "key": row.right,
   "sum": row.left + row.right,
 }
	if false {
return 100
    }
else if (counts.get("key") == Some(8)) {
       return row.left + row.right
} else { return 0 }
}
`)

for (const [name, cmp] of [['positive', '>'], ['negative', '<']]) {
    compare('guard_div_' + name, name === 'positive' ? 14 : 0, `
fn narrow(a: i8, b: i8) -> i8 {
    if b ${cmp} 0 {
        return a / b
    }
    return 0
}

fn residue(a: i8, b: i8) -> i8 {
    if b ${cmp} 0 {
        return a % b
    }
    return 0
}

fn main() -> i64 {
    let b: i8 = black_box(3)
    return i64(narrow(38, b)) + i64(residue(38, b))
}
`)
}

for (const [name, op] of [['div', '/'], ['mod', '%']]) {
    compare('guard_min_' + name, 'trap', `
fn checked(a: i64, b: i64) -> i64 {
    if b == 0 {
        return 0
    }
    return a ${op} b
}

fn main() -> i64 {
    return checked(black_box(-9223372036854775808), black_box(-1))
}
`)
    compare('guard_mut_' + name, 'trap', `
fn reset(mut b: i32) {
    b = 0
}

fn checked(a: i32, b: i32) -> i32 {
    let mut divisor = b
    if divisor > 0 {
        reset(divisor)
        return a ${op} divisor
    }
    return 1
}

fn main() -> i64 {
    return i64(checked(11, black_box(3)))
}
`)
}

compare('guard_unsigned', 3, `
fn large(a: u64, b: u64) -> u64 {
    if 0 != b {
        return a / b + a % b
    }
    return 0
}

fn main() -> i64 {
    return i64(large(18446744073709551615, 9223372036854775807))
}
`)

compare('guard_join', 'trap', `
fn checked(a: i64, b: i64) -> i64 {
    if b != 0 {
        assert a == 4
    }
    return a / b
}

fn main() -> i64 {
    return checked(4, black_box(0))
}
`)

compare('guard_loop_mutation', 'trap', `
fn reduce(b: i64) -> i64 {
    let mut divisor = b
    let mut total = 0
    if divisor > 0 {
        for i in range(2) {
            total = total + 5 % divisor
            divisor = 0
        }
    }
    return total
}

fn main() -> i64 {
    return reduce(black_box(4))
}
`)

compare('guard_option_mutation', 17, `
fn clear(mut x: Option<i64>) {
    x = None
}

fn read(x: Option<i64>) -> Option<i64> {
    let mut y = x
    if y.is_some() {
        clear(y)
        return Some(y? + 2)
    }
    return x
}

fn main() -> i64 {
    match read(Some(8)) {
        None { return 17 }
        Some(n) { return n }
    }
}
`)

compare('guard_option_fuel', 192, `
fn sum_known(x: Option<i64>) -> Option<i64> {
    let mut total = 0
    if x.is_some() {
        for i in range(64) {
            total = total + x?
        }
    }
    return Some(total)
}

fn sum_other(x: Option<i64>, y: Option<i64>) -> Option<i64> {
    let mut total = 0
    if y.is_some() {
        for i in range(64) {
            total = total + x?
        }
    }
    return Some(total)
}

fn main() -> i64 {
    match sum_known(Some(3)) {
        Some(n) { return n }
        None { return -1 }
    }
}

fn other() -> i64 {
    match sum_other(None, Some(3)) {
        Some(n) { return n }
        None { return -1 }
    }
}
`)

compare('result_receipt', 42, `
enum Fault {
    Low
    High
}

fn rate(n: i64) -> Result<i8, Fault> {
    if n < 0 { return Err(Fault.Low) }
    if n > 10 { return Err(Fault.High) }
    return Ok(i8(n))
}

fn adjust(n: i64) -> Result<i64, Fault> {
    return Ok(42 / i64(rate(n)?))
}

fn main() -> i64 {
    let bad = adjust(20)
    assert bad.is_err()
    assert bad == Err(Fault.High)
    assert to_str(bad) == "Err(High)"
    assert adjust(-1) != bad
    let good = adjust(2)
    assert good.is_ok()
    assert good == Ok(21)
    assert to_str(good) == "Ok(21)"
    match bad {
        Ok(v) { return v }
        Err(f) {
            match f {
                Low { return -1 }
                High { return 42 }
            }
        }
    }
}
`)

compare('result_sizes', 73, `
struct Pair {
    code: i64
    label: str
}

fn large(x: bool) -> Result<Pair, u8> {
    if x { return Ok(Pair(code: 31, label: "x")) }
    return Err(11)
}

fn small(x: bool) -> Result<i8, u8> {
    let pair = large(x)?
    return Ok(i8(pair.code))
}

fn main() -> i64 {
    let a = large(true)
    let b = small(false)
    let c = small(true)
    assert a == large(true)
    assert b == Err(11)
    assert c == Ok(31)
    match a {
        Ok(v) { return v.code + 42 }
        Err(e) { return i64(e) }
    }
}
`)

compare('result_error_payload', 37, `
struct Problem {
    code: i32
    label: str
}

fn parse(valid: bool) -> Result<i16, Problem> {
    if valid { return Ok(10) }
    return Err(Problem(code: 37, label: "missing"))
}

fn recover(valid: bool) -> Result<str, Problem> {
    let n = parse(valid)?
    return Ok(to_str(n))
}

fn main() -> i64 {
    let problem = recover(false)
    assert problem == recover(false)
    assert problem != recover(true)
    assert to_str(problem) == "Err((37, missing))"
    match problem {
        Ok(v) { return -1 }
        Err(e) { return i64(e.code) }
    }
}
`)

compare('result_collections', 13, `
fn load(key: i64) -> Result<i64, str> {
    if key < 0 { return Err("bad") }
    return Ok(key)
}

fn main() -> i64 {
    let a = load(13)
    let b = load(-1)
    let values: Map<str, Result<i64, str>> = Map.new()
    values.set("first", a)
    values.set("second", b)
    let found = values.get("second")
    assert found == Some(b)
    assert to_str(found) == "Some(Err(bad))"
    let p: Pool<Result<i64, str>> = Pool.new(3)
    match p.insert(a) {
        None { return -1 }
        Some(id) {
            assert p.get(id) == Some(a)
            assert p.set(id, b)
            assert p.remove(id) == Some(b)
        }
    }
    arena {
        let xs = arena.slice(2, a)
        xs[0] = b
        assert xs[0] == b
        match xs[1] {
            Ok(n) { return n }
            Err(message) { return -2 }
        }
    }
}
`)

compare('result_mutation', 55, `
fn replace(mut x: Result<i64, i64>) {
    x = Err(55)
}

fn read(x: Result<i64, i64>) -> Result<i64, i64> {
    let mut y = x
    if y.is_ok() {
        replace(y)
        return Ok(y? + 2)
    }
    return x
}

fn main() -> i64 {
    match read(Ok(8)) {
        Err(e) { return e }
        Ok(n) { return n }
    }
}
`)

compare('result_guard_fuel', 192, `
fn sum_known(x: Result<i64, i64>) -> Result<i64, i64> {
    if x.is_err() { return x }
    let mut total = 0
    for i in range(64) {
        total = total + x?
    }
    return Ok(total)
}

fn main() -> i64 {
    match sum_known(Ok(3)) {
        Ok(n) { return n }
        Err(e) { return e }
    }
}
`)

compare('result_mixed', 20, `
fn maybe(input: bool) -> Result<Option<i32>, str> {
    if input { return Ok(Some(20)) }
    return Ok(None)
}

fn use_value(input: bool) -> Result<i64, str> {
    match maybe(input)? {
        Some(n) { return Ok(i64(n)) }
        None { return Err("empty") }
    }
}

fn main() -> i64 {
    let a = maybe(true)
    let b = maybe(false)
    assert to_str(a) == "Ok(Some(20))"
    assert to_str(b) == "Ok(None)"
    assert a != b
    assert use_value(false) == Err("empty")
    match use_value(true) {
        Ok(n) { return n }
        Err(e) { return -1 }
    }
}
`)

compare('result_arena_unwind', 250, `
fn parse(n: i64) -> Result<i64, str> {
    if n == 0 { return Err("empty") }
    return Ok(n)
}

fn with_temp(n: i64) -> Result<i32, str> {
    arena {
        let xs = arena.slice(4096, n)
        let value = parse(xs[2])?
        return Ok(i32(value))
    }
}

fn main() -> i64 {
    let mut count = 0
    for i in range(250) {
        match with_temp(i % 2) {
            Err(problem) {
                assert problem == "empty"
                count = count + 1
            }
            Ok(n) { count = count + i64(n) }
        }
    }
    return count
}
`)

compare('discarded_read', 'trap', `
fn lookup(xs: [i64], i: i64) -> i64 {
    return xs[i]
}

fn main() -> i64 {
    arena {
        let xs = arena.slice(1, 13)
        lookup(xs, 1)
        return 12
    }
}
`)

compare('dead_product', 'trap', `
fn main() -> i64 {
    arena {
        let xs = arena.slice(1, 13)
        let unused = 0 * xs[1]
        return 12
    }
}
`)

compare('before_mutation', 7, `
fn change(mut xs: [i64]) -> i64 {
    xs[0] = 1
    return 2
}

fn main() -> i64 {
    arena {
        let mut xs = arena.slice(1, 5)
        return xs[0] + change(xs)
    }
}
`)

compare('index_before_mutation', 'trap', `
fn change(mut xs: [i64]) -> i64 {
    xs[0] = 0
    return 2
}

fn main() -> i64 {
    arena {
        let mut xs = arena.slice(1, 1)
        return xs[xs[0]] + change(xs)
    }
}
`)

compare('skip_unreachable', 7, `
fn bad(xs: [i64]) -> bool {
    return xs[1] == 0
}

fn main() -> i64 {
    arena {
        let xs = arena.slice(1, 5)
        if false and bad(xs) {
            return 0
        }
        if true or bad(xs) {
            return 7
        }
        return 0
    }
}
`)

compare('skip_implication', 7, `
fn main() -> i64 {
    arena {
        let xs = arena.slice(1, 5)
        if false => xs[1] == 0 {
            return 7
        }
        return 0
    }
}
`)

compare('round_each_f32', 0, `
fn main() -> i64 {
    let large: f32 = 16777216.0
    let one: f32 = 1.0
    let sum = large + one
    return i64(sum - large)
}
`)

compare('argument_order', 52, `
fn change(mut xs: [i64]) -> i64 {
    xs[0] = 1
    return 2
}

fn combine(x: i64, y: i64) -> i64 {
    return 10 * x + y
}

fn main() -> i64 {
    arena {
        let mut xs = arena.slice(1, 5)
        return combine(xs[0], change(xs))
    }
}
`)

compare('store_order', 9, `
fn change(mut xs: [i64]) -> i64 {
    xs[0] = 0
    return 9
}

fn main() -> i64 {
    arena {
        let mut xs = arena.slice(2, 1)
        xs[xs[0]] = change(xs)
        return xs[1]
    }
}
`)

compare('violated_precondition', 'assert_failed', `
fn increment(x: i8) -> i8 {
    requires x >= 0 and x < 127
    ensures result > x
    return x + 1
}

fn main() -> i64 {
    let n: i8 = -1
    return i64(increment(n))
}
`)

compare('valid_precondition', 127, `
fn increment(x: i8) -> i8 {
    requires x >= 0 and x < 127
    ensures result > x
    return x + 1
}

fn main() -> i64 {
    let n: i8 = 126
    return i64(increment(n))
}
`)

compare('guarded_assertion', 'assert_failed', `
fn positive(n: i64) -> i64 {
    requires n > 0
    assert n > 0
    return n
}

fn main() -> i64 {
    return positive(0)
}
`)

compare('contract_in_branch', 9, `
fn reciprocal(n: i64) -> i64 {
    requires n > 0
    return 100 / n
}

fn main() -> i64 {
    if false and reciprocal(0) > 0 {
        return 1
    }
    return 9
}
`)

function integer(name, ty, value, expr, expected = 'trap') {
    compare(name + '_' + ty, expected, `
fn calculate(x: ${ty}) -> ${ty} {
    return ${expr}
}

fn main() -> i64 {
    let x: ${ty} = ${value}
    return i64(calculate(x))
}
`)
}

for (const bits of [8, 16, 32, 64]) {
    const signed = 'i' + bits
    const unsigned = 'u' + bits
    const min = -(1n << BigInt(bits - 1))
    const max = -min - 1n
    const umax = (1n << BigInt(bits)) - 1n
    integer('add', signed, max, 'x + 1')
    if (bits < 32) {
        const path = join(tmp, 'add_' + signed + '.mg.wasm')
        const { calculate } = new WebAssembly.Instance(new WebAssembly.Module(readFileSync(path))).exports
        require('node:assert/strict').throws(() => calculate(Number(max + 1n)), WebAssembly.RuntimeError)
    }
    integer('subtract', signed, min, 'x - 1')
    integer('multiply', signed, max, 'x * 2')
    integer('divide', signed, min, 'x / -1')
    integer('remainder', signed, min, 'x % -1')
    integer('negate', signed, min, '-x')
    integer('absolute', signed, min, 'abs(x)')
    integer('add', unsigned, umax, 'x + 1')
    integer('subtract', unsigned, 0, 'x - 1')
    integer('multiply', unsigned, umax, 'x * 2')
    integer('exact_min', signed, min / 2n, 'x * 2', min)
    integer('exact_max', unsigned, umax - 1n, 'x + 1', BigInt.asIntN(64, umax))
}
integer('negative_product', 'i64', -7, 'x * -3', 21)
integer('negative_overflow', 'i64', -4611686018427387905n, 'x * -2')
integer('zero_product', 'i64', -9223372036854775808n, 'x * 0', 0)
integer('zero_divisor', 'i32', 1, 'x / 0')
integer('zero_remainder', 'u64', 1, 'x % 0')

compare('proved_arithmetic', -1, readFileSync(join(tmp, 'proof_good.mg'), 'utf8'))

compare('rounded_slice_index', 'trap', `
fn idx(x: f64) -> i64 {
    if x + 1.0 > x {
        return 3
    }
    return 100000
}

fn main() -> i64 {
    arena {
        let xs = arena.slice(4, 7)
        return xs[idx(black_box(100000000000000000000.0))]
    }
}
`)

for (const type of ['i8', 'i16', 'i32', 'i64', 'u8', 'u16', 'u32', 'u64']) {
    compare(`typed_slice_` + type, 42, `
fn update(mut xs: [${type}]) {
    xs[u16(1)] = xs[0] + 1
}

fn main() -> i64 {
    arena {
        let mut xs: [${type}] = arena.slice(2, 41)
        let alias = xs
        update(xs)
        return i64(alias[1])
    }
}
`)
    compare(`typed_slice_adjacent_` + type, 'trap', `
fn main() -> i64 {
    arena {
        let a: [${type}] = arena.slice(1, 0)
        let b: [${type}] = arena.slice(1, 42)
        return i64(a[1])
    }
}
`)
}

compare('typed_slice_reuse', 0, `
fn main() -> i64 {
    let sum = 0
    for i in range(100) {
        arena {
            let mut xs = arena.slice(8192, 0)
            sum = sum + xs[0]
            xs[0] = 42
        }
    }
    return sum
}
`)

compare('typed_slice_scope', 44, `
fn main() -> i64 {
    arena {
        let mut xs = arena.slice(3, 0)
        xs[2] = 44
        arena {
            let mut inner: [i32] = arena.slice(2, 0)
            inner[1] = 55
        }
        return xs[2]
    }
}
`)

compare('typed_slice_invalid_length', 'arena_oom', `
fn main() -> i64 {
    arena {
        let xs = arena.slice(9223372036854775807, 0)
        return xs.len()
    }
}
`)

compare('typed_slice_negative_length', 'arena_oom', `
fn main() -> i64 {
    arena {
        let xs: [i32] = arena.slice(-1, 0)
        return xs.len()
    }
}
`)

compare('typed_slice_try_return', 42, `
fn missing() -> Option<i64> {
    return None
}

fn early() -> Option<i64> {
    arena {
        let first = arena.slice(8192, 123)
        let x = missing()?
        return Some(first[0] + x)
    }
}

fn main() -> i64 {
    for i in range(100) {
        assert early().is_none()
    }
    arena {
        let last = arena.slice(8192, 42)
        return last[8191]
    }
}
`)

for (const f of ['f32', 'f64']) {
    for (const type of ['i8', 'u8', 'i16', 'u16', 'i32', 'u32', 'i64', 'u64']) {
        const bits = BigInt(type.slice(1))
        const signed = type.startsWith('i')
        const high = (1n << (signed ? bits - 1n : bits)) - 1n
        const low = signed ? -high - 1n : 0n
        const min = low < 0n ? `-${type}(${high}) - ${type}(1)` : `${type}(0)`
        compare(`cast_${f}_${type}`, 4, `
fn main() -> i64 {
    let v: ${f} = black_box(${f}(1.0))
    let z: ${f} = black_box(${f}(0.0))
    let total = 0
    if ${type}(v / z) == ${type}(${high}) {
        total = total + 1
    }
    if ${type}(-v / z) == ${min} {
        total = total + 1
    }
    if ${type}(z / z) == ${type}(0) {
        total = total + 1
    }
    if ${type}(v * ${f}(17.75)) == ${type}(17) {
        total = total + 1
    }
    return total
}
`)
    }
    compare('cast_finite_' + f, 2, `
fn main() -> i64 {
    let x = black_box(${f}(257.125))
    let y = black_box(${f}(-133.25))
    return i64(u8(x)) + i64(i8(y)) - 125
}
`)
    compare('nan_min_max_' + f, 14, `
fn main() -> i64 {
    let x = black_box(${f}(0.0))
    let y = black_box(${f}(7.0))
    let nan = x / x
    return i64(min(y, nan)) + i64(max(nan, y))
}
`)
    compare('signed_zero_' + f, 2, `
fn main() -> i64 {
    let x = black_box(${f}(0.0))
    let one = ${f}(1.0)
    let total = 0
    if one / min(-x, x) < x {
        total = total + 1
    }
    if one / max(x, -x) > x {
        total = total + 1
    }
    return total
}
`)
}

compare('separate_multiply_add', 1, `
fn main() -> i64 {
    let a = black_box(1.0000000000000002)
    let b = black_box(0.9999999999999998)
    if a * b - 1.0 == 0.0 {
        return 1
    }
    return 0
}
`)

compare('text_operations', 1, `
fn main() -> i64 {
    let a = "🦉"
    let b = str_trim("　" + str_concat("owl", a) + " ")
    assert b == "owl🦉"
    assert str_starts_with(b, "ow") and not str_starts_with(b, "owl🦉!")
    assert str_contains(b, "l🦉") and str_find(b, "🦉") == 3
    assert str_find(b, "") == 0 and str_find(b, "xyz") == -1
    assert str_byte_at(b, -1) == -1 and str_byte_at(b, 7) == -1
    assert str_find_byte(b, -16, -1) == 3 and str_find_byte(b, 240, 4) == -1
    assert str_slice(b, 4, 7) == "���" and str_slice(b, 3, 6) == "�"
    assert str_slice(b, 7, 3) == "" and str_slice(b, -1, 99) == b
    assert parse_i64("18446744073709551617more") == 1
    assert str_to_int("9223372036854775808") == -1
    assert str_to_int("-9223372036854775809") == -1
    return 1
}
`)

compare('buffer_alias', 1, `
fn main() -> i64 {
    let b = StrBuf.new(64)
    b.push("owl")
    let alias = b
    let old = b.to_str()
    alias.push(old)
    b.push_byte(233)
    assert b.len() == 8 and old == "owl" and b.to_str() == "owlowlé"
    b.push_i64(-9223372036854775808)
    return str_find(b.to_str(), "-9223372036854775808") - 7
}
`)

compare('float_roundtrip_text', 1, `
fn main() -> i64 {
    assert fmt_f64(0.5, 0) == "0" and fmt_f64(1.5, 0) == "2"
    assert fmt_f64(-2.5, 0) == "-2" and fmt_f64(-0.0, 3) == "-0.000"
    assert fmt_f64(9.99, 1) == "10.0" and fmt_f64(0.125, 2) == "0.12"
    assert to_str(1.0 / 0.0) == "inf" and to_str(-1.0 / 0.0) == "-inf"
    return 1
}
`)

compare('list_aliases', 119, `
struct Book {
    id: i64
    title: str
}

fn append(books: [Book], book: Book) {
    books.push(book)
}

fn main() -> i64 {
    let books = [Book(id: 7, title: "first")]
    let copy = books
    for i in range(120) {
        append(books, Book(id: i, title: "added"))
    }
    assert copy.len() == 121 and books == copy
    assert books[0].title == "first"
    copy.push(copy[90])
    assert books[121].id == 89
    return copy[120].id
}
`)

compare('list_empty', 15, `
fn main() -> i64 {
    let xs = []
    let ys = xs
    let zs: [i64] = []
    assert xs == zs
    ys.push(5)
    assert xs != zs
    zs.push(5)
    assert xs == zs
    let groups = [xs]
    groups.push(zs)
    groups[0].push(10)
    assert to_str(groups) == "[[5, 10], [5]]"
    return groups[0][1] + ys[0]
}
`)

compare('list_keys', 4, `
fn main() -> i64 {
    let m: Map<str, i64> = Map.new()
    let empty = m.keys()
    empty.push("first")
    m.set("z", 3)
    m.set("a", 7)
    let keys = m.keys()
    keys.push("new")
    assert to_str(keys) == "[a, z, new]" and to_str(m) == "{a: 7, z: 3}"
    assert m.len() == 2 and empty[0] == "first"
    return keys.len() + empty.len()
}
`)

compare('list_write_order', 42, `
fn add(xs: [i64]) -> i64 {
    xs.push(8)
    return 1
}

fn main() -> i64 {
    let xs = [6]
    xs[1] = add(xs)
    assert xs[1] == 1
    xs[add(xs)] = add(xs) + 41
    assert xs.len() == 4
    return xs[1]
}
`)

compare('list_arena', 201, `
fn main() -> i64 {
    arena {
        let xs = arena.slice(2, i8(-7))
        let ys = xs
        arena {
            for i in range(100) {
                ys.push(i8(i))
            }
        }
        let other = arena.slice(100, i8(9))
        assert ys[0] == -7 and other[35] == 9
        return xs.len() + i64(xs[101])
    }
}
`)

compare('list_growth_bounds', 'trap', `
fn main() -> i64 {
    arena {
        let xs = arena.slice(2, 9)
        let ys = xs
        let other = arena.slice(3, i32(1))
        ys.push(7)
        return i64(other[xs.len()])
    }
}
`)

compare('list_growth_overflow', 'trap', `
fn main() -> i64 {
    arena {
        let xs = arena.slice(1, 9)
        let ys = xs
        ys.push(7)
        return 9223372036854775806 + xs.len()
    }
}
`)

compare('list_growth_negative', 'trap', `
fn main() -> i64 {
    let xs = [1]
    xs.push(2)
    xs[-1] = 3
    return xs[1]
}
`)

compare('map_resize_and_snapshot', 1, `
fn main() -> i64 {
    let counts: Map<i64, i64> = Map.new()
    for i in range(100) {
        counts.set(i * 64, i)
    }
    let alias = counts
    let old = counts.keys()
    for i in range(100) {
        counts.remove(i * 64)
        alias.add(-1 - i, 2)
        alias.add(-1 - i, 3)
    }
    assert old[99] == 6336 and counts.len() == 100
    assert counts.keys()[0] == -100 and counts.get(-1) == Some(5)
    assert counts.get(64) == None and not counts.contains(64)
    counts.remove(64)
    return counts.len() - 99
}
`)

compare('map_string_content', 1, `
fn main() -> i64 {
    let m = {"owl": 2, "bird": 4, "owl": 3}
    m.add(str_slice("_owl", 1, 4), 5)
    let keys = m.keys()
    m.remove("b" + "ird")
    assert m.len() == 1 and keys.len() == 2
    assert keys[0] == "bird" and keys[1] == "owl"
    assert m.get(str_concat("ow", "l")) == Some(8)
    return 1
}
`)

compare('map_struct_copy', 1, `
struct Message {
    text: str
    id: i64
}

fn main() -> i64 {
    let by_id: Map<i64, Message> = Map.new()
    let mut first = Message(text: "one", id: 1)
    by_id.set(1, first)
    let old = by_id.get(1)
    first.text = "two"
    assert old == Some(Message(text: "o" + "ne", id: 1))
    by_id.set(1, first)
    assert old != by_id.get(1)
    return by_id.len()
}
`)

compare('map_unsigned_keys', 1, `
fn main() -> i64 {
    let m: Map<u64, str> = Map.new()
    let top: u64 = 18446744073709551615
    m.set(top, "high")
    m.set(0, "low")
    m.set(1, "mid")
    let keys = m.keys()
    assert keys[0] == 0 and keys[1] == 1 and keys[2] == top
    assert m.get(top) == Some("high")
    return 1
}
`)

compare('map_narrow_keys', 1, `
fn main() -> i64 {
    let m: Map<i8, i32> = Map.new()
    m.set(-1, 1)
    m.add(-128, 2)
    m.set(127, 3)
    let keys = m.keys()
    assert keys[0] == -128 and keys[1] == -1 and keys[2] == 127
    let flags: Map<bool, str> = Map.new()
    flags.set(true, "T")
    flags.set(false, "F")
    assert to_str(flags) == "{false: F, true: T}"
    return 1
}
`)

compare('map_values', 1, `
fn main() -> i64 {
    let maps: Map<str, Map<str, i64>> = Map.new()
    let cities = {"Lisbon": 3, "Tokyo": 5}
    maps.set("counts", cities)
    cities.add("Tokyo", 2)
    assert to_str(maps) == "{counts: {Lisbon: 3, Tokyo: 7}}"
    return maps.len()
}
`)

compare('runtime_names_are_local', 42, `
fn heap(n: i64) -> i64 {
    return n + 1
}

fn main() -> i64 {
    return heap(40) + str_len("x")
}
`)

compare('inferred_map', 7, `
fn main() -> i64 {
    let counts = Map.new()
    counts.add("owl", 2)
    counts.add("owl", 5)
    match counts.get("owl") {
        Some(n) {
            return n
        }
        None {
            return 0
        }
    }
}
`)

compare('inferred_map_loop', 3, `
fn count(words: [str]) -> Map<str, i64> {
    let counts = Map.new()
    let alias = counts
    for word in words {
        if word != "" {
            alias.add(word, 1)
        }
    }
    return counts
}

fn main() -> i64 {
    let counts = count(["one", "", "two", "one"])
    match counts.get("one") {
        Some(n) {
            return n + count(["one"]).len()
        }
        None {
            return 0
        }
    }
}
`)

compare('unicode_hex', 5, `
fn main() -> i64 {
    return str_len("éabc")
}
`)

compare('unicode_escape', 2, String.raw`
fn main() -> i64 {
    return str_len("\é")
}
`)

compare('unicode_slices', 17, `
fn main() -> i64 {
    let s = "😀"
    let a = str_len(str_slice(s, 1, 4))
    let b = str_len(str_slice(s, 0, 3))
    let c = str_len(str_slice("éXYZ", -3, 10))
    return a + b + c + str_len(str_slice(s, -5, -2))
}
`)

compare('unicode_trim', 42, `
fn main() -> i64 {
    return str_to_int(" +42 ")
}
`)

compare('byte_character', 2, `
fn main() -> i64 {
    let sb = StrBuf.new(4)
    sb.push_byte(255)
    return str_len(sb.to_str())
}
`)

compare('strict_integer', -1, `
fn main() -> i64 {
    return str_to_int("9223372036854775808")
}
`)

compare('integer_strings', 23, `
fn main() -> i64 {
    let a = str_to_int(" -9223372036854775808 ")
    let b = str_to_int("+9223372036854775807")
    return a + b + parse_i64("24suffix")
}
`)

compare('decimal_text', 1, `
fn main() -> i64 {
    let x: f32 = 0.1
    let y = 1.0000000000000002
    if f"{x}/{y}" == "0.1/1.0000000000000002" {
        return 1
    }
    return 0
}
`)

compare('decimal_exponent', 1, `
fn main() -> i64 {
    if to_str(1.0e-7) == "0.0000001" and to_str(1.0e20) == "100000000000000000000" {
        return 1
    }
    return 0
}
`)

compare('not_a_number', 1, `
fn main() -> i64 {
    let x = sqrt(-1.0)
    if fmt_f64(x, 2) == "NaN" and to_str(x) == "NaN" {
        return 1
    }
    return 0
}
`)

compare('wide_float_format', 1, `
fn main() -> i64 {
    let s = fmt_f64(1.0e100, 2)
    if str_len(s) == 104 and str_slice(s, 101, 104) == ".00" {
        return 1
    }
    return 0
}
`)

compare('strbuf_snapshot', 1, `
fn main() -> i64 {
    let sb = StrBuf.new(1)
    sb.push("first")
    let s = sb.to_str()
    let alias = sb
    for i in range(1500) {
        alias.push(s)
    }
    if s == "first" and str_len(sb.to_str()) == 7505 {
        return 1
    }
    return 0
}
`)

compare('shortest_decimal_tie', 1, `
fn main() -> i64 {
    let x: f32 = 175036.625
    if to_str(x) == "175036.63" {
        return 1
    }
    return 0
}
`)

for (const [type, limit] of Object.entries({ i8: 127, i16: 32767, i32: 2147483647, i64: '9223372036854775807', u8: 255, u16: 65535, u32: 4294967295, u64: 'u64(9223372036854775807) * 2 + 1' })) {
    compare('map_overflow_' + type, 'trap', `
fn main() -> i64 {
    let counts: Map<str, ${type}> = Map.new()
    counts.set("x", ${limit})
    counts.add("x", 1)
    return counts.len()
}
`)
}

compare('map_key_order', 234, `
fn main() -> i64 {
    let m: Map<i64, i64> = Map.new()
    m.set(4, 1)
    m.set(1, 1)
    m.set(3, 1)
    m.remove(1)
    m.set(2, 1)
    let keys = m.keys()
    return keys[0] * 100 + keys[1] * 10 + keys[2]
}
`)

compare('map_text_order', 1234, `
fn main() -> i64 {
    let m: Map<str, i64> = Map.new()
    m.set("é", 4)
    m.set("ab", 3)
    m.set("", 1)
    m.set("a", 2)
    let answer = 0
    for key in m.keys() {
        match m.get(key) {
            Some(v) {
                answer = answer * 10 + v
            }
            None {
                return -1
            }
        }
    }
    return answer
}
`)

compare('map_value_width', 312, `
fn main() -> i64 {
    let m: Map<i64, u16> = Map.new()
    m.add(0, 300)
    m.add(0, 12)
    match m.get(0) {
        Some(v) {
            return i64(v)
        }
        None {
            return -1
        }
    }
}
`)

for (const cap of ['-1', '4294967296', '4294967297']) {
    compare('pool_bad_size_' + cap, 'arena_oom', `
fn main() -> i64 {
    let p: Pool<i64> = Pool.new(${cap})
    return p.cap()
}
`)
}

compare('empty_pool', 5, `
fn main() -> i64 {
    let mut p: Pool<i64> = Pool.new(0)
    if p.insert(6).is_none() and p.cap() == 0 and p.len() == 0 {
        return 5
    }
    return 0
}
`)

compare('pool_new_after_arena', 11, `
fn main() -> i64 {
    arena {
        let xs = arena.slice(150, 41)
        assert xs[12] == 41
    }
    let mut p: Pool<i64> = Pool.new(20)
    match p.insert(11) {
        Some(id) {
            match p.get(id) {
                Some(n) {
                    return n
                }
                None {
                    return 0
                }
            }
        }
        None {
            return -1
        }
    }
}
`)

compare('unreachable_after_branches', 5, `
fn main() -> i64 {
    if true {
        return 5
    } else {
        return 7
    }
    return missing
}
`)

compare('unreachable_after_control_flow', 6, `
fn main() -> i64 {
    let count = 0
    for i in range(4) {
        count = count + i
        arena {
            if i == 3 {
                break
            }
            continue
        }
        count = missing()
    }
    match count == 6 {
        true {
            return count
        }
        false {
            return 0
        }
    }
    return missing
}
`)

compare('read_shorter_slice', 15, `
fn read_into(mut out: [i64], temp: [i64]) {
    out[0] = temp[0] + temp[1]
}

fn main() -> i64 {
    arena {
        let mut output = arena.slice(1, 0)
        arena {
            let mut temp = arena.slice(2, 7)
            temp[0] = 8
            read_into(output, temp)
        }
        return output[0]
    }
}
`)

compare('borrow_for_inner_scope', 3, `
fn copy(mut dst: [i64], src: [i64]) {
    dst = src
}

fn main() -> i64 {
    arena {
        let outer = arena.slice(1, 3)
        arena {
            let mut inner = arena.slice(1, 1)
            copy(inner, outer)
            return inner[0]
        }
    }
}
`)

compare('mut_scalar_field', 8, `
struct A {
    n: i64
}

fn bump(mut n: i64, count: i64) {
    if count > 0 {
        n = n + 1
        bump(n, count - 1)
    }
}

fn main() -> i64 {
    let mut a = A(n: 5)
    bump(a.n, 3)
    return a.n
}
`)

compare('struct_copy_call', 5, `
struct A {
    n: i64
}

fn read_saved(saved: A, mut a: A, depth: i64) -> i64 {
    if depth > 0 {
        a.n = 12
        return read_saved(saved, a, depth - 1)
    }
    return saved.n
}

fn main() -> i64 {
    let mut a = A(n: 5)
    return read_saved(a, a, 1)
}
`)

compare('struct_swap', 72, `
struct XY {
    x: i64
    y: i64
}

fn main() -> i64 {
    let p = XY(x: 2, y: 7)
    p = XY(x: p.y, y: p.x)
    return p.x * 10 + p.y
}
`)

compare('aliased_slice_copy', 9, `
struct XY {
    x: i64
    y: i64
}

fn main() -> i64 {
    arena {
        let mut p = arena.slice(1, XY(x: 2, y: 7))
        p[0] = XY(x: p[0].y, y: p[0].x)
        return p[0].x + p[0].y
    }
}
`)

compare('mut_arg_evaluation', 8, `
fn set(mut n: i64) -> i64 {
    n = 7
    return 1
}

fn step(mut n: i64, amount: i64) -> i64 {
    n = n + amount
    return n
}

fn main() -> i64 {
    let mut n = 4
    return step(n, set(n))
}
`)

compare('recursive_mut_arg_after_write', 8, `
fn reset(mut n: i64, depth: i64) -> i64 {
    if depth > 0 {
        return reset(n, depth - 1)
    }
    n = 7
    return 1
}

fn step(mut n: i64, amount: i64) -> i64 {
    if amount > 1 {
        return step(n, amount - 1)
    }
    n = n + amount
    return n
}

fn main() -> i64 {
    let mut n = 4
    return step(n, reset(n, 1))
}
`)

compare('mut_nested_field', 92, `
struct Inner {
    n: i32
}

struct Outer {
    value: Inner
}

fn grow(mut n: i32, count: i32) -> Inner {
    if count > 0 {
        n = n + 1
        return grow(n, count - 1)
    }
    return Inner(n: n - 7)
}

fn main() -> i64 {
    let mut a = Outer(value: Inner(n: 5))
    let b = grow(a.value.n, 4)
    return i64(a.value.n * 10 + b.n)
}
`)

compare('struct_swap_live', 72, `
struct XY {
    x: i64
    y: i64
}

fn flip(mut p: XY, n: i64) {
    if n > 0 {
        p = XY(x: p.y, y: p.x)
        flip(p, n - 1)
    }
}

fn main() -> i64 {
    let mut p = XY(x: 2, y: 7)
    flip(p, 1)
    return p.x * 10 + p.y
}
`)

compare('compare_before_change', 7, `
struct Value {
    n: i64
    other: i64
    last: i64
}

fn change(mut a: Value, depth: i64) -> Value {
    if depth > 0 {
        return change(a, depth - 1)
    }
    a.n = 8
    return a
}

fn main() -> i64 {
    let mut a = Value(n: 7, other: 1, last: 0)
    if a == change(a, 1) {
        return 8
    }
    return 7
}
`)

compare('saved_wide_arg', 5, `
struct Wide {
    n: i64
    x: i64
    y: i64
    z: i64
}

fn change(mut a: Wide, depth: i64) -> i64 {
    if depth > 0 {
        return change(a, depth - 1)
    }
    a.n = 12
    return 1
}

fn take(saved: Wide, depth: i64) -> i64 {
    if depth > 0 {
        return take(saved, depth - 1)
    }
    return saved.n
}

fn main() -> i64 {
    let mut a = Wide(n: 5, x: 1, y: 2, z: 3)
    return take(a, change(a, 1))
}
`)

compare('mut_arg_trap', 'trap', `
fn set(mut n: i64, depth: i64) -> i64 {
    if depth > 0 {
        return set(n, depth - 1)
    }
    n = 1
    return 0
}

fn lookup(mut i: i64, unused: i64) -> i64 {
    arena {
        let xs = arena.slice(1, 5)
        return xs[i]
    }
}

fn main() -> i64 {
    let mut i = 0
    return lookup(i, set(i, 1))
}
`)

compare('field_assignment_keeps_effects', 18, `
struct XY {
    x: i64
    y: i64
}

fn change(mut p: XY) -> i64 {
    p.y = 8
    return 1
}

fn main() -> i64 {
    let mut p = XY(x: 2, y: 7)
    p.x = change(p)
    return p.x * 10 + p.y
}
`)

compare('slice_assignment_saved_target', 32, `
fn replace(mut xs: [i64], other: [i64], n: i64) -> i64 {
    if n > 0 {
        return replace(xs, other, n - 1)
    }
    xs = other
    return 3
}

fn main() -> i64 {
    arena {
        let mut xs = arena.slice(1, 1)
        let orig = xs
        let other = arena.slice(1, 2)
        xs[0] = replace(xs, other, 1)
        return orig[0] * 10 + xs[0]
    }
}
`)

compare('slice_read_saved_target', 1, `
fn move_to(mut xs: [i64], other: [i64], n: i64) -> i64 {
    if n > 0 {
        return move_to(xs, other, n - 1)
    }
    xs = other
    return 0
}

fn main() -> i64 {
    arena {
        let mut xs = arena.slice(1, 1)
        let other = arena.slice(1, 2)
        return xs[move_to(xs, other, 1)]
    }
}
`)

compare('slice_read_traps_on_saved_target', 'trap', `
fn replace(mut xs: [i64], other: [i64], n: i64) -> i64 {
    if n > 0 {
        return replace(xs, other, n - 1)
    }
    xs = other
    return 1
}

fn main() -> i64 {
    arena {
        let mut xs = arena.slice(1, 1)
        let other = arena.slice(2, 2)
        return xs[replace(xs, other, 1)]
    }
}
`)

compare('slice_equality', 1, `
fn main() -> i64 {
    arena {
        let a = arena.slice(2, 5)
        let b = a
        let c = arena.slice(2, 5)
        let d = arena.slice(2, 6)
        if b == a and c == a and d != a {
            return 1
        }
        return 0
    }
}
`)

compare('pool_equality', 1, `
fn main() -> i64 {
    let a: Pool<i64> = Pool.new(2)
    let b = a
    let c: Pool<i64> = Pool.new(2)
    if b == a and c != a {
        return 1
    }
    return 0
}
`)

compare('empty_slice_equality', 1, `
fn main() -> i64 {
    arena {
        let a = arena.slice(0, 5)
        let middle = arena.slice(2, 5)
        let b = arena.slice(0, 7)
        if b == a and middle != a {
            return 1
        }
        return 0
    }
}
`)

compare('nested_slice_equality', 1, `
struct Row {
    data: [i64]
}

fn main() -> i64 {
    arena {
        let a = Row(data: arena.slice(2, 5))
        let b = a
        let c = Row(data: arena.slice(2, 5))
        let d = Row(data: arena.slice(2, 6))
        if b == a and c == a and d != a {
            return 1
        }
        return 0
    }
}
`)

compare('slice_compare_once', 2, `
fn select(xs: [i64], mut n: i64, depth: i64) -> [i64] {
    if depth > 0 {
        return select(xs, n, depth - 1)
    }
    n = n + 1
    return xs
}

fn main() -> i64 {
    arena {
        let a = arena.slice(1, 3)
        let n = 0
        if select(a, n, 1) == select(a, n, 1) {
            return n
        }
        return -1
    }
}
`)

compare('map_equality', 1, `
fn main() -> i64 {
    let a: Map<str, i64> = Map.new()
    let b = a
    let c: Map<str, i64> = Map.new()
    if b == a and c != a {
        return 1
    }
    return 0
}
`)

compare('buffer_equality', 1, `
fn main() -> i64 {
    let a = StrBuf.new(2)
    let b = a
    let c = StrBuf.new(2)
    if b == a and c != a {
        return 1
    }
    return 0
}
`)

compare('recursive_structure', 27, `
struct Tree {
    value: i64
    children: [Option<Tree>]
}

struct Parent {
    value: i64
    nodes: Pool<Parent>
}

struct Cell<T> {
    value: T
    next: Option<Id<Cell<T>>>
}

fn main() -> i64 {
    arena {
        let empty: [Option<Tree>] = arena.slice(1, None)
        let leaf = Tree(value: 3, children: empty)
        let root = Tree(value: 6, children: arena.slice(1, Some(leaf)))
        let nodes: Pool<Parent> = Pool.new(2)
        let p = Parent(value: 7, nodes: nodes)
        let cell = Cell<i64>(value: 11, next: None)
        match root.children[0] {
            Some(child) {
                return child.value + root.value + p.value + cell.value
            }
            None {
                return 0
            }
        }
    }
}
`)

compare('indirect_layout', 9, `
struct Items {
    values: [Item]
}

struct Item {
    children: Items
    x: i64
}

fn main() -> i64 {
    let empty: [Item] = []
    let a = Item(children: Items(values: empty), x: 9)
    let b = Items(values: [a])
    assert b.values[0] == a
    return b.values[0].x
}
`, ['vm', 'dev', 'release'])

compare('map_cycle', 9, `
struct Item {
    children: Map<i64, Item>
    x: i64
}

fn main() -> i64 {
    let values: Map<i64, Item> = Map.new()
    let a = Item(children: values, x: 9)
    return a.x
}
`)

compare('recursive_signature', 4, `
struct Node {
    data: i64
    children: [Node]
}

fn count(node: Node) -> i64 {
    return node.children.len()
}

fn main() -> i64 {
    return 4
}
`)

compare('entry_and_main', 13, `
fn entry() -> i64 {
    return 42
}

fn main() -> i64 {
    return 13
}
`)

compare('bench_and_trapping_main', 'trap', `
fn bench_ledger(n: i64) -> i64 {
    return 31
}

fn main() -> i64 {
    arena {
        return arena.slice(2, 88)[3]
    }
}
`)

compare('benchmark_parameters', 41, `
fn bench_pathfind(n: i64) -> i64 {
    return n * 2
}

fn main() -> i64 {
    return 41
}
`)

for (const size of [3, 4]) {
    compare('loop_bounds_' + size, size === 4 ? 10 : 'trap', `
fn main() -> i64 {
    let mut sum = 0
    arena {
        let mut xs = arena.slice(${size}, 0)
        for i in range(4) {
            xs[i] = i + 1
            sum = sum + xs[i]
        }
    }
    return sum
}
`)
}

for (const [name, op] of [['strict', '<'], ['inclusive', '<=']]) {
    compare('length_guard_' + name, 4, `
fn read(xs: [i64], i: i64) -> i64 {
    if i >= 0 and i ${op} xs.len() {
        return xs[i]
    }
    return 0
}

fn main() -> i64 {
    let xs = [8, 4, 7]
    return read(xs, black_box(1))
}
`)
}

compare('length_guard_bound', 42, `
fn fill(mut xs: [i32], delta: i32) {
    if delta < 0 or delta > 999 or xs.len() > 1000000 {
        return
    }
    for i in range(xs.len()) {
        xs[i] = i32(i) + delta
    }
}

fn main() -> i64 {
    arena {
        let mut xs = arena.slice(black_box(33), i32(0))
        fill(xs, 10)
        return i64(xs[32])
    }
}
`)

compare('length_guard_signed', 'trap', `
fn main() -> i64 {
    let xs = [1, 2]
    let i = black_box(-1)
    if i < xs.len() {
        return xs[i]
    }
    return 0
}
`)

compare('length_guard_other', 'trap', `
fn main() -> i64 {
    let xs = [1, 2]
    let ys = [3]
    let i = black_box(1)
    if i >= 0 and xs.len() > i {
        return ys[i]
    }
    return 0
}
`)

compare('length_guard_exit', 16, `
fn read(xs: [i64], i: i64) -> i64 {
    if i < 0 or i >= xs.len() {
        return 0
    }
    return xs[i]
}

fn main() -> i64 {
    let xs = [16]
    return read(xs, -1) + read(xs, 0) + read(xs, 1)
}
`)

compare('length_guard_saved', 'trap', `
fn main() -> i64 {
    let mut xs = [1, 2]
    let n = xs.len()
    xs = [9]
    for i in range(n) {
        xs[i] = 4
    }
    return xs[0]
}
`)

compare('length_guard_loop_rebind', 'trap', `
fn main() -> i64 {
    let mut xs = [1, 2]
    for i in range(xs.len()) {
        xs[i] = 4
        xs = [3]
    }
    return xs[0]
}
`)

compare('length_guard_index_rebind', 'trap', `
fn update(mut n: i64) {
    n = 2
}

fn main() -> i64 {
    let xs = [1, 2]
    let mut i = black_box(1)
    if i >= 0 and i < xs.len() {
        update(i)
        return xs[i]
    }
    return 0
}
`)

compare('length_guard_count_rebind', 'trap', `
fn main() -> i64 {
    let xs = [11]
    let mut n = xs.len()
    n = 2
    let i = black_box(1)
    if i >= 0 and i < n {
        return xs[i]
    }
    return 0
}
`)

compare('length_guard_param_rebind', 'trap', `
fn shorten(mut ys: [i64]) {
    ys = [1]
}

fn read(mut xs: [i64], i: i64) -> i64 {
    if i >= 0 and i < xs.len() {
        shorten(xs)
        return xs[i]
    }
    return 0
}

fn main() -> i64 {
    let mut xs = [4, 5]
    return read(xs, black_box(1))
}
`)

compare('length_guard_mutating_condition', 'trap', `
fn reset(mut i: i64, xs: [i64]) -> [i64] {
    i = -1
    return xs
}

fn main() -> i64 {
    arena {
        let xs = arena.slice(1, 9)
        let mut i = 0
        while i < reset(i, xs).len() {
            if i < 1 {
                return xs[i]
            }
            i = i + 1
        }
        return 0
    }
}
`)

compare('length_guard_value_overflow', 'trap', `
fn fill(mut xs: [i32], delta: i32) {
    if xs.len() <= 256 {
        for i in range(xs.len()) {
            xs[i] = i32(i) + delta
        }
    }
}

fn main() -> i64 {
    let mut xs: [i32] = [1, 2, 3]
    fill(xs, 2147483647)
    return i64(xs[0])
}
`)

compare('loop_bounds_nested', 20, `
fn main() -> i64 {
    let mut sum = 0
    arena {
        let mut xs = arena.slice(5, 2)
        for i in range(5) {
            for j in range(i + 1, 5) {
                sum = sum + xs[j]
            }
        }
    }
    return sum
}
`)

compare('loop_bounds_zero_trip', 9, `
fn main() -> i64 {
    arena {
        let mut xs = arena.slice(0, 0)
        for i in range(2, 1) {
            xs[i] = 4
        }
    }
    return 9
}
`)

compare('loop_bounds_negative_start', 'trap', `
fn main() -> i64 {
    arena {
        let mut xs = arena.slice(4, 5)
        for i in range(-1, 4) {
            xs[i] = 7
        }
    }
    return 0
}
`)

compare('loop_bounds_other_slice', 'trap', `
fn main() -> i64 {
    arena {
        let a = arena.slice(2, 2)
        let mut b = arena.slice(1, 0)
        for i in range(2) {
            b[i] = a[i]
        }
    }
    return 0
}
`)

compare('loop_bounds_offset', 'trap', `
fn main() -> i64 {
    arena {
        let a = arena.slice(3, 2)
        let mut total = 0
        for i in range(3) {
            total = total + a[i + 1]
        }
        return total
    }
}
`)

compare('loop_bounds_rebind', 'trap', `
fn shrink(mut xs: [i64], n: i64) -> i64 {
    if n > 0 {
        return shrink(xs, n - 1)
    }
    xs = [0]
    return 0
}

fn main() -> i64 {
    arena {
        let mut xs = arena.slice(4, 9)
        for i in range(4) {
            shrink(xs, 1)
            xs[i] = 2
        }
    }
    return 0
}
`)

compare('loop_bounds_rebind_branch', 'trap', `
fn main() -> i64 {
    arena {
        let mut xs = arena.slice(4, 1)
        let other = arena.slice(1, 2)
        if black_box(1) == 1 {
            xs = other
        }
        return xs[3]
    }
}
`)

compare('loop_bounds_changed_index', 'trap', `
fn change(mut i: i64) -> i64 {
    i = -1
    return i
}

fn main() -> i64 {
    arena {
        let xs = arena.slice(1, 2)
        let mut i = 0
        while i < 1 {
            change(i)
            return xs[i]
        }
    }
    return 0
}
`)

compare('loop_bounds_next_iteration', 'trap', `
fn main() -> i64 {
    arena {
        let mut xs = arena.slice(2, 2)
        let other = arena.slice(1, 9)
        for i in range(2) {
            xs[i] = 5
            xs = other
        }
    }
    return 0
}
`)

compare('loop_width_overflow', 'trap', `
fn main() -> i64 {
    let end: i8 = 127
    for i in range(end) {
        let n: i8 = i + 2
        if n < 0 {
            return 5
        }
    }
    return 1
}
`)

compare('loop_width_unsigned', 'trap', `
fn main() -> i64 {
    let end: u8 = 255
    for i in range(end) {
        let n: u8 = i * 2
        if n == 254 {
            continue
        }
    }
    return 1
}
`)

compare('loop_index_after_exit', 'trap', `
fn main() -> i64 {
    arena {
        let xs = arena.slice(2, 1)
        let mut i = 0
        while i < 2 {
            i = i + 1
        }
        return xs[i]
    }
}
`)

for (const top of [4, 5]) {
    compare('guarded_access_' + top, 11, `
fn main() -> i64 {
    let i = black_box(3)
    arena {
        let xs = arena.slice(4, 11)
        if i >= 0 and i < ${top} {
            return xs[i]
        }
    }
    return 0
}
`)
}

compare('guarded_rebind', 'trap', `
fn main() -> i64 {
    let mut i = black_box(0)
    arena {
        let xs = arena.slice(1, 4)
        assert i >= 0 and i < 1
        i = 1
        return xs[i]
    }
}
`)

compare('guarded_disjunction', 'trap', `
fn main() -> i64 {
    let i = black_box(-1)
    arena {
        let xs = arena.slice(1, 4)
        if i >= 0 or i < 1 {
            return xs[i]
        }
    }
    return 1
}
`)

compare('guarded_mutation', 'trap', `
fn change(mut i: i64, n: i64) -> bool {
    if n > 0 {
        return change(i, n - 1)
    }
    i = 1
    return true
}

fn main() -> i64 {
    let mut i = black_box(0)
    arena {
        let xs = arena.slice(1, 3)
        if i >= 0 and i < 1 and change(i, 2) {
            return xs[i]
        }
    }
    return 1
}
`)

compare('guarded_mutable_parameter', 'trap', `
fn update(mut i: i64, n: i64) -> i64 {
    if n > 0 {
        return update(i, n - 1)
    }
    assert i <= 4
    i = 9223372036854775807
    return i + 1
}

fn main() -> i64 {
    let mut i = 4
    return update(i, 2)
}
`)

compare('guarded_failed_add', 'trap', `
fn main() -> i64 {
    let a = black_box(9223372036854775807)
    let b = black_box(2)
    assert a + b <= 200
    return 0
}
`)

compare('guarded_negative_term', 'trap', `
fn main() -> i64 {
    let a = black_box(9223372036854775807)
    let b = black_box(-9223372036854775807)
    assert a + b <= 200
    return a + 1
}
`)

compare('guarded_branch_scope', 'trap', `
fn main() -> i64 {
    let x = black_box(9223372036854775807)
    if x <= 100 {
        return x
    }
    return x + 1
}
`)

compare('guarded_wrong_width', 'trap', `
fn main() -> i64 {
    let x = black_box(127)
    assert x >= 0 and x <= 200
    let y = i8(x)
    return i64(y + 1)
}
`)

compare('guarded_high_unsigned', 'trap', `
fn main() -> i64 {
    let top: u64 = 18446744073709551615
    let x = black_box(top)
    if x > 0 and x <= top {
        return i64(x + 1)
    }
    return 0
}
`)

compare('guarded_sum_limit', 33, `
fn main() -> i64 {
    let x = black_box(30)
    let y = black_box(70)
    assert x >= 0 and y >= 0 and x + y <= 100
    return x + 3
}
`)

compare('match_wildcard_first', 55, `
fn main() -> i64 {
    let x = black_box(3)
    match x {
        _ {
            return 55
        }
        3 {
            return 44
        }
    }
}
`)

compare('match_wildcard_middle', 30, `
fn main() -> i64 {
    let i: i32 = 7
    match i {
        4 {
            return 12
        }
        _ {
            return 30
        }
        7 {
            return 0
        }
    }
}
`)

compare('match_full_u64', 1, `
fn main() -> i64 {
    let x: u64 = 18446744073709551615
    match x {
        18446744073709551614 {
            return 2
        }
        18446744073709551615 {
            return 1
        }
        _ {
            return 3
        }
    }
}
`)

compare('match_min_i64', 1, `
fn main() -> i64 {
    let x: i64 = -9223372036854775808
    match x {
        -9223372036854775808 {
            return 1
        }
        _ {
            return 2
        }
    }
}
`)

compare('match_boolean_return', 4, `
fn main() -> i64 {
    let x = black_box(3)
    match x == 3 {
        false {
            return 7
        }
        true {
            return 4
        }
    }
}
`)

compare('match_optional_return', 6, `
fn main() -> i64 {
    let x: Option<i64> = Some(5)
    match x {
        None {
            return 2
        }
        Some(n) {
            return n + 1
        }
    }
}
`)

function fileCase(name, expected, src) {
    compare(name, expected, src, ['vm', 'dev', 'release'], 'fs')
}

fileCase('file_growing_buffer', 18, `
fn append(xs: [i64]) -> i64 {
    xs.push(18)
    return xs.len()
}

fn main() -> i64 needs { fs } {
    let file = fs_open_write("growth.bin")
    let xs = [6]
    assert fs_write_i64_buf(file, xs, append(xs)) == 2
    fs_close(file)
    let input = fs_open_read("growth.bin")
    let ys: [i64] = []
    ys.push(0)
    assert fs_read_i64_buf(input, ys, append(ys)) == 2
    fs_close(input)
    assert ys[0] == 6
    return ys[1]
}
`)

fileCase('file_identity', 1, `
fn main() -> i64 needs { fs } {
    let first = fs_open_write("identity.bin")
    let alias = first
    fs_close(first)
    let next = fs_open_write("identity.bin")
    if first != alias or next == alias {
        return 0
    }
    fs_close(alias)
    let synced = fs_sync(next)
    fs_close(next)
    return 1 + synced
}
`)

fileCase('file_stale_sync', -1, `
fn main() -> i64 needs { fs } {
    let file = fs_open_write("stale.bin")
    fs_close(file)
    let fresh = fs_open_write("stale.bin")
    let rc = fs_sync(file)
    fs_close(fresh)
    return rc
}
`)

fileCase('file_closed_write', 'trap', `
fn main() -> i64 needs { fs } {
    let file = fs_open_write("closed.bin")
    fs_close(file)
    let fresh = fs_open_write("closed.bin")
    arena {
        let xs = arena.slice(1, 23)
        return fs_write_i64_buf(file, xs, 1)
    }
}
`)

fileCase('file_closed_empty', 'trap', `
fn main() -> i64 needs { fs } {
    let file = fs_open_write("empty.bin")
    fs_close(file)
    arena {
        let mut xs = arena.slice(1, 0)
        return fs_read_i64_buf(file, xs, 0)
    }
}
`)

fileCase('file_single_evaluation', 1, `
fn selected(xs: [i64], mut calls: i64) -> [i64] {
    calls = calls + 1
    return xs
}

fn main() -> i64 needs { fs } {
    let file = fs_open_write("single.bin")
    arena {
        let mut calls: i64 = 0
        let xs = arena.slice(1, 3)
        assert fs_write_i64_buf(file, selected(xs, calls), 1) == 1
        fs_close(file)
        return calls
    }
}
`)

writeFileSync(join(tmp, 'partial.bin'), Buffer.from([2, 0, 0, 0, 0, 0, 0, 0, 9]))
fileCase('file_partial_word', 25, `
fn main() -> i64 needs { fs } {
    let file = fs_open_read("partial.bin")
    arena {
        let mut xs = arena.slice(2, 23)
        assert fs_read_i64_buf(file, xs, 2) == 1
        fs_close(file)
        return xs[0] + xs[1]
    }
}
`)

fileCase('file_path_nul', -1, `
fn main() -> i64 needs { fs } {
    let file = fs_open_write("path.bin")
    fs_close(file)
    let sb = StrBuf.new(16)
    sb.push("path.bin")
    sb.push_byte(0)
    sb.push("suffix")
    return fs_remove(sb.to_str())
}
`)

fileCase('file_close_again', 0, `
fn main() -> i64 needs { fs } {
    let old = fs_open_write("old.bin")
    fs_close(old)
    let current = fs_open_write("current.bin")
    fs_close(old)
    let rc = fs_sync(current)
    fs_close(current)
    return rc
}
`)

fileCase('file_nul_open', 'trap', `
fn main() -> i64 needs { fs } {
    let sb = StrBuf.new(16)
    sb.push("invalid.bin")
    sb.push_byte(0)
    let file = fs_open_write(sb.to_str())
    fs_close(file)
    return 0
}
`)

const spanning = Buffer.alloc(8193 * 8 + 3, 255)
spanning.writeBigInt64LE(70n, 8192 * 8)
writeFileSync(join(tmp, 'spanning.bin'), spanning)
fileCase('file_larger_than_buffer', 92, `
fn main() -> i64 needs { fs } {
    let f = fs_open_read("spanning.bin")
    arena {
        let mut xs = arena.slice(8194, 23)
        assert fs_read_i64_buf(f, xs, 10000) == 8193
        assert fs_read_i64_buf(f, xs, 1) == 0
        fs_close(f)
        return xs[8191] + xs[8192] + xs[8193]
    }
}
`)

compare('unit_local', 12, `
fn step(mut n: i64) {
    n = n + 1
}

fn main() -> i64 {
    let mut n: i64 = 10
    let a = step(n)
    let b = step(n)
    if a == b {
        return n
    }
    return 0
}
`)

compare('unit_array', 3, `
fn step(mut n: i64) {
    n = n + 1
}

fn main() -> i64 {
    let mut n: i64 = 0
    arena {
        let mut xs = arena.slice(2, step(n))
        xs[1] = step(n)
        return xs.len() + n - 1
    }
}
`)

compare('unit_read', 'trap', `
fn step(mut n: i64) {
    n = n + 1
}

fn main() -> i64 {
    let mut n: i64 = 0
    arena {
        let xs = arena.slice(2, step(n))
        let unused = xs[2]
        return n
    }
}
`)

compare('unit_arguments', 2, `
fn step(mut n: i64) {
    n = n + 1
}

fn pass(v: void) {
    return v
}

fn main() -> i64 {
    let mut n: i64 = 0
    let v = pass(step(n))
    let result: Option<void> = Some(v)
    let other = step(n)
    if result == Some(other) {
        return n
    }
    return 0
}
`)

compare('unit_slice_effect', 5, `
fn step(mut n: i64) {
    n = n + 1
}

fn main() -> i64 {
    let mut n: i64 = 0
    arena {
        let mut xs = arena.slice(2, step(n))
        xs[0] = step(n)
        let v = xs[1]
        v
        if v == xs[0] {
            return n + 3
        }
        return 0
    }
}
`)

compare('unsigned_int_to_str', 1, `
fn main() -> i64 {
    let n: u64 = 18446744073709551615
    if int_to_str(n) == "18446744073709551615" {
        return 1
    }
    return 0
}
`)

compare('format_trapping_argument', 'trap', `
struct Item {
    value: i64
}

fn main() -> i64 {
    arena {
        let xs = arena.slice(1, Item(value: 4))
        return str_len(to_str(xs[1]))
    }
}
`)

compare('format_aggregates', 1, `
struct Message {
    id: i64
    text: str
    active: bool
}

fn main() -> i64 {
    let values: [Option<Message>] = [Some(Message(id: 2, text: "🦉", active: true)), None]
    let text = "[Some((2, 🦉, true)), None]"
    if to_str(values) == text and f"{values}" == text {
        return 1
    }
    return 0
}
`)

compare('format_map', 1, `
fn main() -> i64 {
    let values: Map<str, i64> = Map.new()
    values.set("z", 9)
    values.set("a", 3)
    if to_str(values) == "{a: 3, z: 9}" {
        return 1
    }
    return 0
}
`)

compare('format_pool', 1, `
fn main() -> i64 {
    let mut pool: Pool<i64> = Pool.new(2)
    let id = pool.insert(3)
    if f"{pool}/{id}" == "<pool:1/2>/Some(Id(0#1))" {
        return 1
    }
    return 0
}
`)

compare('format_builder', 1, `
fn main() -> i64 {
    let sb = StrBuf.new(1)
    sb.push("text")
    let snapshot = to_str(sb)
    sb.push("s")
    if snapshot == "text" and f"{sb}" == "texts" {
        return 1
    }
    return 0
}
`)

compare('format_recursive_map', 'trap', `
struct Cell {
    children: Map<i64, Cell>
}

fn main() -> i64 {
    let cells: Map<i64, Cell> = Map.new()
    let item = Cell(children: cells)
    cells.set(1, item)
    return str_len(to_str(item))
}
`)

compare('format_expr_once', 1, `
struct Item {
    value: i64
}

fn next(mut count: i64) -> Item {
    count = count + 1
    return Item(value: count)
}

fn main() -> i64 {
    let mut n: i64 = 12
    if to_str(next(n)) == "(13)" and n == 13 {
        return 1
    }
    return 0
}
`)

fileCase('format_closed_file', 1, `
fn main() -> i64 needs { fs } {
    let f = fs_open_write("format.bin")
    fs_close(f)
    if to_str(f) == "<file>" and f"{f}" == "<file>" {
        return 1
    }
    return 0
}
`)

function example(name, call, expected) {
    const funcs = readFileSync('tests/fixtures/' + name + '.mg', 'utf8').split('\nfn main(')[0]
    compare('example_' + name, expected, funcs + '\nfn main() -> i64 {\n    return ' + call + '\n}\n')
}

example('log_agg', 'aggregate_logs(build_logs(1000))', 256000118838)
example('binary_trees', 'bench_binary_trees(8)', 25774)
example('game_pool', 'bench_game_pool(60)', 230459)
example('isolate_demo', 'transform_batch(64)', 95069)
example('ledger', 'bench_ledger(1000)', 100000)
example('seats', 'i64(reserve(12, 4))', 8)
example('shop', 'totals([Order(item: "tea", qty: 2), Order(item: "tea", qty: 3)]).len()', 1)
example('nbody', 'i64(bench_nbody(1000) * 1000000000.0)', -169087605)
example('pathfind_i32', 'bench_pathfind(1)', 1910)
example('pathfind', 'bench_pathfind(1)', 1910)
example('core_showcase', 'entry()', 145444)

if (!process.exitCode) {
    console.log('VM, dev, release and Wasm agree on ' + checked + ' programs')
    console.log('VM, dev and release agree on ' + nativeChecked + ' additional programs')
}
