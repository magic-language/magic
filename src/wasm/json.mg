fn json_push_raw(b: i64, v: i64) {
    store_byte(reserve(b, 1), v)
    store_word(b, load_word(b) + 1)
}

fn json_push_utf8(b: i64, cp: i64) {
    if cp < 128 {
        json_push_raw(b, cp)
    } else if cp < 2048 {
        json_push_raw(b, 192 + cp / 64)
        json_push_raw(b, 128 + cp % 64)
    } else if cp < 65536 {
        json_push_raw(b, 224 + cp / 4096)
        json_push_raw(b, 128 + cp / 64 % 64)
        json_push_raw(b, 128 + cp % 64)
    } else {
        json_push_raw(b, 240 + cp / 262144)
        json_push_raw(b, 128 + cp / 4096 % 64)
        json_push_raw(b, 128 + cp / 64 % 64)
        json_push_raw(b, 128 + cp % 64)
    }
}

fn json_is_ws(b: i64) -> bool {
    return b == 32 or b == 9 or b == 10 or b == 13
}

fn json_skip_ws(p: i64, n: i64, start: i64) -> i64 {
    let mut i = start
    while i < n and json_is_ws(load_byte(p + i)) {
        i = i + 1
    }
    return i
}

fn json_hex_val(b: i64) -> i64 {
    if b >= 48 and b <= 57 {
        return b - 48
    }
    if b >= 97 and b <= 102 {
        return b - 87
    }
    if b >= 65 and b <= 70 {
        return b - 55
    }
    return -1
}

fn json_hex4(p: i64, n: i64, pos: i64) -> i64 {
    if pos + 4 > n {
        return -1
    }
    let a = json_hex_val(load_byte(p + pos))
    let b = json_hex_val(load_byte(p + pos + 1))
    let c = json_hex_val(load_byte(p + pos + 2))
    let d = json_hex_val(load_byte(p + pos + 3))
    if a < 0 or b < 0 or c < 0 or d < 0 {
        return -1
    }
    return a * 4096 + b * 256 + c * 16 + d
}

fn json_scan_string(p: i64, n: i64, start: i64, out: i64) -> i64 {
    if start >= n or load_byte(p + start) != 34 {
        return -1
    }
    let mut i = start + 1
    while i < n {
        let b = load_byte(p + i)
        if b == 34 {
            return i + 1
        }
        if b < 32 {
            return -1
        }
        if b == 92 {
            i = i + 1
            if i >= n {
                return -1
            }
            let esc = load_byte(p + i)
            i = i + 1
            let mut cp = -1
            if esc == 34 {
                cp = 34
            } else if esc == 92 {
                cp = 92
            } else if esc == 47 {
                cp = 47
            } else if esc == 98 {
                cp = 8
            } else if esc == 102 {
                cp = 12
            } else if esc == 110 {
                cp = 10
            } else if esc == 114 {
                cp = 13
            } else if esc == 116 {
                cp = 9
            } else if esc == 117 {
                let u1 = json_hex4(p, n, i)
                if u1 < 0 {
                    return -1
                }
                i = i + 4
                if u1 >= 55296 and u1 <= 56319 {
                    if i + 2 > n or load_byte(p + i) != 92 or load_byte(p + i + 1) != 117 {
                        return -1
                    }
                    i = i + 2
                    let u2 = json_hex4(p, n, i)
                    if u2 < 56320 or u2 > 57343 {
                        return -1
                    }
                    i = i + 4
                    cp = 65536 + (u1 - 55296) * 1024 + (u2 - 56320)
                } else if u1 >= 56320 and u1 <= 57343 {
                    return -1
                } else {
                    cp = u1
                }
            } else {
                return -1
            }
            if out != 0 {
                json_push_utf8(out, cp)
            }
        } else {
            if out != 0 {
                json_push_raw(out, b)
            }
            i = i + 1
        }
    }
    return -1
}

fn json_scan_number(p: i64, n: i64, start: i64) -> i64 {
    let mut i = start
    if i < n and load_byte(p + i) == 45 {
        i = i + 1
    }
    if i >= n {
        return -1
    }
    let first = load_byte(p + i)
    if first == 48 {
        i = i + 1
    } else if first >= 49 and first <= 57 {
        i = i + 1
        while i < n and load_byte(p + i) >= 48 and load_byte(p + i) <= 57 {
            i = i + 1
        }
    } else {
        return -1
    }
    if i < n and load_byte(p + i) == 46 {
        i = i + 1
        if i >= n or load_byte(p + i) < 48 or load_byte(p + i) > 57 {
            return -1
        }
        while i < n and load_byte(p + i) >= 48 and load_byte(p + i) <= 57 {
            i = i + 1
        }
    }
    if i < n and (load_byte(p + i) == 101 or load_byte(p + i) == 69) {
        i = i + 1
        if i < n and (load_byte(p + i) == 43 or load_byte(p + i) == 45) {
            i = i + 1
        }
        if i >= n or load_byte(p + i) < 48 or load_byte(p + i) > 57 {
            return -1
        }
        while i < n and load_byte(p + i) >= 48 and load_byte(p + i) <= 57 {
            i = i + 1
        }
    }
    return i
}

fn json_scan_value(p: i64, n: i64, start: i64, depth: i64) -> i64 {
    if depth > 128 {
        return -1
    }
    let mut i = json_skip_ws(p, n, start)
    if i >= n {
        return -1
    }
    let b = load_byte(p + i)
    if b == 34 {
        return json_scan_string(p, n, i, 0)
    }
    if b == 123 {
        i = json_skip_ws(p, n, i + 1)
        if i < n and load_byte(p + i) == 125 {
            return i + 1
        }
        while true {
            i = json_skip_ws(p, n, i)
            i = json_scan_string(p, n, i, 0)
            if i < 0 {
                return -1
            }
            i = json_skip_ws(p, n, i)
            if i >= n or load_byte(p + i) != 58 {
                return -1
            }
            i = json_scan_value(p, n, i + 1, depth + 1)
            if i < 0 {
                return -1
            }
            i = json_skip_ws(p, n, i)
            if i >= n {
                return -1
            }
            let sep = load_byte(p + i)
            if sep == 44 {
                i = i + 1
            } else if sep == 125 {
                return i + 1
            } else {
                return -1
            }
        }
    }
    if b == 91 {
        i = json_skip_ws(p, n, i + 1)
        if i < n and load_byte(p + i) == 93 {
            return i + 1
        }
        while true {
            i = json_scan_value(p, n, i, depth + 1)
            if i < 0 {
                return -1
            }
            i = json_skip_ws(p, n, i)
            if i >= n {
                return -1
            }
            let sep = load_byte(p + i)
            if sep == 44 {
                i = i + 1
            } else if sep == 93 {
                return i + 1
            } else {
                return -1
            }
        }
    }
    if b == 116 {
        if i + 4 <= n and load_byte(p + i + 1) == 114 and load_byte(p + i + 2) == 117 and load_byte(p + i + 3) == 101 {
            return i + 4
        }
        return -1
    }
    if b == 102 {
        if i + 5 <= n and load_byte(p + i + 1) == 97 and load_byte(p + i + 2) == 108 and load_byte(p + i + 3) == 115 and load_byte(p + i + 4) == 101 {
            return i + 5
        }
        return -1
    }
    if b == 110 {
        if i + 4 <= n and load_byte(p + i + 1) == 117 and load_byte(p + i + 2) == 108 and load_byte(p + i + 3) == 108 {
            return i + 4
        }
        return -1
    }
    if b == 45 or b >= 48 and b <= 57 {
        return json_scan_number(p, n, i)
    }
    return -1
}

fn rt_json_valid(s: i64) -> bool {
    let p = address(s)
    let n = length(s)
    let end = json_scan_value(p, n, 0, 0)
    if end < 0 {
        return false
    }
    return json_skip_ws(p, n, end) == n
}

fn json_find_field(obj: i64, key: i64) -> i64 {
    let p = address(obj)
    let n = length(obj)
    let mut i = json_skip_ws(p, n, 0)
    if i >= n {
        return -1
    }
    if load_byte(p + i) != 123 {
        if rt_json_valid(obj) {
            return -2
        }
        return -1
    }
    i = json_skip_ws(p, n, i + 1)
    let mut found = -3
    if i < n and load_byte(p + i) == 125 {
        i = i + 1
    } else {
        let kbuf = buffer(32)
        while true {
            i = json_skip_ws(p, n, i)
            store_word(kbuf, 0)
            i = json_scan_string(p, n, i, kbuf)
            if i < 0 {
                return -1
            }
            i = json_skip_ws(p, n, i)
            if i >= n or load_byte(p + i) != 58 {
                return -1
            }
            i = json_skip_ws(p, n, i + 1)
            let vs = i
            i = json_scan_value(p, n, i, 1)
            if i < 0 {
                return -1
            }
            let ve = i
            if text_equal(snapshot(kbuf), key) {
                found = span(p + vs, ve - vs)
            }
            i = json_skip_ws(p, n, i)
            if i >= n {
                return -1
            }
            let sep = load_byte(p + i)
            if sep == 44 {
                i = i + 1
            } else if sep == 125 {
                i = i + 1
                break
            } else {
                return -1
            }
        }
    }
    if json_skip_ws(p, n, i) != n {
        return -1
    }
    return found
}

fn rt_json_get_raw(obj: i64, key: i64) -> Result<i64, str> {
    let raw = json_find_field(obj, key)
    if raw == -1 {
        return Err("invalid json")
    }
    if raw == -2 {
        return Err("expected json object")
    }
    if raw == -3 {
        return Err("missing key")
    }
    return Ok(raw)
}

fn rt_json_get_str(obj: i64, key: i64) -> Result<i64, str> {
    let raw = json_find_field(obj, key)
    if raw == -1 {
        return Err("invalid json")
    }
    if raw == -2 {
        return Err("expected json object")
    }
    if raw == -3 {
        return Err("missing key")
    }
    let p = address(raw)
    let n = length(raw)
    if n == 0 or load_byte(p) != 34 {
        return Err("expected string")
    }
    let out = buffer(n)
    let end = json_scan_string(p, n, 0, out)
    if end != n {
        return Err("invalid json")
    }
    return Ok(snapshot(out))
}

fn rt_json_get_i64(obj: i64, key: i64) -> Result<i64, str> {
    let raw = json_find_field(obj, key)
    if raw == -1 {
        return Err("invalid json")
    }
    if raw == -2 {
        return Err("expected json object")
    }
    if raw == -3 {
        return Err("missing key")
    }
    let p = address(raw)
    let n = length(raw)
    if n == 0 {
        return Err("expected i64")
    }
    let mut neg = false
    let mut i = 0
    if load_byte(p) == 45 {
        neg = true
        i = 1
    }
    if i >= n {
        return Err("expected i64")
    }
    if load_byte(p + i) == 48 and i + 1 < n {
        return Err("expected i64")
    }
    let max_pos: u64 = u64(9223372036854775807)
    let limit: u64 = if neg { max_pos + u64(1) } else { max_pos }
    let limit_div: u64 = limit / u64(10)
    let limit_rem: u64 = limit % u64(10)
    let mut acc: u64 = u64(0)
    while i < n {
        let b = load_byte(p + i)
        if b < 48 or b > 57 {
            return Err("expected i64")
        }
        let d: u64 = u64(b - 48)
        if acc > limit_div or acc == limit_div and d > limit_rem {
            return Err("expected i64")
        }
        acc = acc * u64(10) + d
        i = i + 1
    }
    if neg {
        if acc == max_pos + u64(1) {
            return Ok(-9223372036854775807 - 1)
        }
        return Ok(-i64(acc))
    }
    return Ok(i64(acc))
}

fn rt_json_get_bool(obj: i64, key: i64) -> Result<bool, str> {
    let raw = json_find_field(obj, key)
    if raw == -1 {
        return Err("invalid json")
    }
    if raw == -2 {
        return Err("expected json object")
    }
    if raw == -3 {
        return Err("missing key")
    }
    let p = address(raw)
    let n = length(raw)
    if n == 4 and load_byte(p) == 116 and load_byte(p + 1) == 114 and load_byte(p + 2) == 117 and load_byte(p + 3) == 101 {
        return Ok(true)
    }
    if n == 5 and load_byte(p) == 102 and load_byte(p + 1) == 97 and load_byte(p + 2) == 108 and load_byte(p + 3) == 115 and load_byte(p + 4) == 101 {
        return Ok(false)
    }
    return Err("expected bool")
}

fn rt_json_array_items(arr: i64, shared: bool) -> Result<i64, str> {
    let p = address(arr)
    let n = length(arr)
    let mut i = json_skip_ws(p, n, 0)
    if i >= n {
        return Err("invalid json")
    }
    if load_byte(p + i) != 91 {
        if rt_json_valid(arr) {
            return Err("expected json array")
        }
        return Err("invalid json")
    }
    i = json_skip_ws(p, n, i + 1)
    let items = buffer(64)
    if i < n and load_byte(p + i) == 93 {
        i = i + 1
    } else {
        while true {
            i = json_skip_ws(p, n, i)
            let vs = i
            i = json_scan_value(p, n, i, 1)
            if i < 0 {
                return Err("invalid json")
            }
            let slot = list_append(items, 8)
            store_word(slot, span(p + vs, i - vs))
            i = json_skip_ws(p, n, i)
            if i >= n {
                return Err("invalid json")
            }
            let sep = load_byte(p + i)
            if sep == 44 {
                i = i + 1
            } else if sep == 93 {
                i = i + 1
                break
            } else {
                return Err("invalid json")
            }
        }
    }
    if json_skip_ws(p, n, i) != n {
        return Err("invalid json")
    }
    let values = list_view(items, 8)
    if shared {
        return Ok(list_init(values, 8, heap(24)))
    }
    return Ok(values)
}

fn json_hex_digit(v: i64) -> i64 {
    if v < 10 {
        return 48 + v
    }
    return 87 + v
}

fn rt_json_escape(s: i64) -> i64 {
    let p = address(s)
    let n = length(s)
    let out = buffer(n + 2)
    json_push_raw(out, 34)
    for i in range(n) {
        let b = load_byte(p + i)
        if b == 34 {
            json_push_raw(out, 92)
            json_push_raw(out, 34)
        } else if b == 92 {
            json_push_raw(out, 92)
            json_push_raw(out, 92)
        } else if b == 8 {
            json_push_raw(out, 92)
            json_push_raw(out, 98)
        } else if b == 12 {
            json_push_raw(out, 92)
            json_push_raw(out, 102)
        } else if b == 10 {
            json_push_raw(out, 92)
            json_push_raw(out, 110)
        } else if b == 13 {
            json_push_raw(out, 92)
            json_push_raw(out, 114)
        } else if b == 9 {
            json_push_raw(out, 92)
            json_push_raw(out, 116)
        } else if b < 32 {
            json_push_raw(out, 92)
            json_push_raw(out, 117)
            json_push_raw(out, 48)
            json_push_raw(out, 48)
            json_push_raw(out, json_hex_digit(b / 16))
            json_push_raw(out, json_hex_digit(b % 16))
        } else {
            json_push_raw(out, b)
        }
    }
    json_push_raw(out, 34)
    return snapshot(out)
}

fn rt_json_parse_str(raw: i64) -> Result<i64, str> {
    let p = address(raw)
    let n = length(raw)
    let mut i = json_skip_ws(p, n, 0)
    if i >= n {
        return Err("invalid json")
    }
    if load_byte(p + i) != 34 {
        if rt_json_valid(raw) {
            return Err("expected string")
        }
        return Err("invalid json")
    }
    let out = buffer(n)
    i = json_scan_string(p, n, i, out)
    if i < 0 {
        return Err("invalid json")
    }
    if json_skip_ws(p, n, i) != n {
        return Err("invalid json")
    }
    return Ok(snapshot(out))
}

fn json_append_escaped(b: i64, s: i64) {
    append_text(b, rt_json_escape(s))
}

fn json_append_f32(b: i64, v: f32) {
    let d = f64(v)
    if d == d and d - d == 0.0 {
        append_f32(b, v)
    } else {
        append_text(b, raw_text("null"))
    }
}

fn json_append_f64(b: i64, v: f64) {
    if v == v and v - v == 0.0 {
        append_f64(b, v)
    } else {
        append_text(b, raw_text("null"))
    }
}

fn rt_json_alloc_zero(n: i64) -> i64 {
    let p = heap(n)
    for i in range(n) {
        store_byte(p + i, 0)
    }
    return p
}

fn rt_json_finish_list(buf: i64, width: i64, shared: bool) -> i64 {
    let values = list_view(buf, width)
    if shared {
        return list_init(values, width, heap(24))
    }
    return values
}

fn rt_json_check_eof(s: i64, pos: i64) -> i64 {
    if json_skip_ws(address(s), length(s), pos) == length(s) {
        return 0
    }
    return raw_text("invalid json")
}

fn rt_json_dec_null(s: i64, pos_ptr: i64) -> bool {
    let p = address(s)
    let n = length(s)
    let i = json_skip_ws(p, n, load_word(pos_ptr))
    if i + 4 <= n and load_byte(p + i) == 110 and load_byte(p + i + 1) == 117 and load_byte(p + i + 2) == 108 and load_byte(p + i + 3) == 108 {
        store_word(pos_ptr, i + 4)
        return true
    }
    return false
}

fn rt_json_dec_bool(s: i64, pos_ptr: i64, out_ptr: i64, depth: i64) -> i64 {
    let p = address(s)
    let n = length(s)
    let i = json_skip_ws(p, n, load_word(pos_ptr))
    if i >= n {
        return raw_text("invalid json")
    }
    if i + 4 <= n and load_byte(p + i) == 116 and load_byte(p + i + 1) == 114 and load_byte(p + i + 2) == 117 and load_byte(p + i + 3) == 101 {
        store_byte(out_ptr, 1)
        store_word(pos_ptr, i + 4)
        return 0
    }
    if i + 5 <= n and load_byte(p + i) == 102 and load_byte(p + i + 1) == 97 and load_byte(p + i + 2) == 108 and load_byte(p + i + 3) == 115 and load_byte(p + i + 4) == 101 {
        store_byte(out_ptr, 0)
        store_word(pos_ptr, i + 5)
        return 0
    }
    if json_scan_value(p, n, i, depth) >= 0 {
        return raw_text("expected bool")
    }
    return raw_text("invalid json")
}

fn rt_json_dec_str(s: i64, pos_ptr: i64, out_ptr: i64, depth: i64) -> i64 {
    let p = address(s)
    let n = length(s)
    let i = json_skip_ws(p, n, load_word(pos_ptr))
    if i >= n {
        return raw_text("invalid json")
    }
    if load_byte(p + i) != 34 {
        if json_scan_value(p, n, i, depth) >= 0 {
            return raw_text("expected string")
        }
        return raw_text("invalid json")
    }
    let out = buffer(32)
    let end = json_scan_string(p, n, i, out)
    if end < 0 {
        return raw_text("invalid json")
    }
    store_word(out_ptr, snapshot(out))
    store_word(pos_ptr, end)
    return 0
}

fn json_store_int(out_ptr: i64, val: i64, width: i64) {
    if width == 8 {
        store_word(out_ptr, val)
        return
    }
    let mut u = u64(val)
    for k in range(width) {
        store_byte(out_ptr + k, i64(u % u64(256)))
        u = u / u64(256)
    }
}

fn rt_json_dec_i64(s: i64, pos_ptr: i64, out_ptr: i64, lo: i64, hi: i64, width: i64, depth: i64) -> i64 {
    let p = address(s)
    let n = length(s)
    let start = json_skip_ws(p, n, load_word(pos_ptr))
    if start >= n {
        return raw_text("invalid json")
    }
    let end = json_scan_number(p, n, start)
    if end < 0 {
        if json_scan_value(p, n, start, depth) >= 0 {
            return raw_text("expected integer")
        }
        return raw_text("invalid json")
    }
    let mut i = start
    let mut neg = false
    if load_byte(p + i) == 45 {
        neg = true
        i = i + 1
    }
    if i >= end {
        return raw_text("expected integer")
    }
    if load_byte(p + i) == 48 and i + 1 < end {
        return raw_text("expected integer")
    }
    let max_pos: u64 = u64(9223372036854775807)
    let limit: u64 = if neg { max_pos + u64(1) } else { max_pos }
    let limit_div: u64 = limit / u64(10)
    let limit_rem: u64 = limit % u64(10)
    let mut acc: u64 = u64(0)
    while i < end {
        let b = load_byte(p + i)
        if b < 48 or b > 57 {
            return raw_text("expected integer")
        }
        let d: u64 = u64(b - 48)
        if acc > limit_div or acc == limit_div and d > limit_rem {
            return raw_text("expected integer")
        }
        acc = acc * u64(10) + d
        i = i + 1
    }
    let mut v: i64 = 0
    if neg {
        if acc == max_pos + u64(1) {
            v = -9223372036854775807 - 1
        } else {
            v = -i64(acc)
        }
    } else {
        v = i64(acc)
    }
    if v < lo or v > hi {
        return raw_text("integer out of range")
    }
    json_store_int(out_ptr, v, width)
    store_word(pos_ptr, end)
    return 0
}

fn rt_json_dec_u64(s: i64, pos_ptr: i64, out_ptr: i64, hi_bits: i64, width: i64, depth: i64) -> i64 {
    let p = address(s)
    let n = length(s)
    let start = json_skip_ws(p, n, load_word(pos_ptr))
    if start >= n {
        return raw_text("invalid json")
    }
    let end = json_scan_number(p, n, start)
    if end < 0 {
        if json_scan_value(p, n, start, depth) >= 0 {
            return raw_text("expected unsigned integer")
        }
        return raw_text("invalid json")
    }
    let mut i = start
    if load_byte(p + i) == 45 {
        return raw_text("expected unsigned integer")
    }
    if load_byte(p + i) == 48 and i + 1 < end {
        return raw_text("expected unsigned integer")
    }
    let hi: u64 = u64(hi_bits)
    let max_u: u64 = 18446744073709551615
    let limit_div: u64 = max_u / u64(10)
    let limit_rem: u64 = max_u % u64(10)
    let mut acc: u64 = u64(0)
    while i < end {
        let b = load_byte(p + i)
        if b < 48 or b > 57 {
            return raw_text("expected unsigned integer")
        }
        let d: u64 = u64(b - 48)
        if acc > limit_div or acc == limit_div and d > limit_rem {
            return raw_text("expected unsigned integer")
        }
        acc = acc * u64(10) + d
        i = i + 1
    }
    if acc > hi {
        return raw_text("integer out of range")
    }
    json_store_int(out_ptr, i64(acc), width)
    store_word(pos_ptr, end)
    return 0
}

fn json_pow10_exact(e: i64) -> f64 {
    if e == 0 {
        return 1.0
    }
    if e == 1 {
        return 10.0
    }
    if e == 2 {
        return 100.0
    }
    if e == 3 {
        return 1000.0
    }
    if e == 4 {
        return 10000.0
    }
    if e == 5 {
        return 100000.0
    }
    if e == 6 {
        return 1000000.0
    }
    if e == 7 {
        return 10000000.0
    }
    if e == 8 {
        return 100000000.0
    }
    if e == 9 {
        return 1000000000.0
    }
    if e == 10 {
        return 10000000000.0
    }
    if e == 11 {
        return 100000000000.0
    }
    if e == 12 {
        return 1000000000000.0
    }
    if e == 13 {
        return 10000000000000.0
    }
    if e == 14 {
        return 100000000000000.0
    }
    if e == 15 {
        return 1000000000000000.0
    }
    if e == 16 {
        return 10000000000000000.0
    }
    if e == 17 {
        return 100000000000000000.0
    }
    if e == 18 {
        return 1000000000000000000.0
    }
    if e == 19 {
        return 10000000000000000000.0
    }
    if e == 20 {
        return 100000000000000000000.0
    }
    if e == 21 {
        return 1000000000000000000000.0
    }
    return 10000000000000000000000.0
}

fn json_dec_add_small(mut a: [i64], d: i64) {
    let mut carry = d
    let mut i = 1
    while carry != 0 and i <= a[0] {
        let n = a[i] + carry
        a[i] = n % 1000000000
        carry = n / 1000000000
        i = i + 1
    }
    if carry != 0 {
        a[i] = carry
        a[0] = i
    }
}

fn json_dec_scale_pow10(mut a: [i64], exp: i64) {
    let mut left = exp
    while left >= 9 {
        decimal_scale(a, 1000000000)
        left = left - 9
    }
    if left > 0 {
        let mut mul = 1
        let mut k = 0
        while k < left {
            mul = mul * 10
            k = k + 1
        }
        decimal_scale(a, mul)
    }
}

fn json_parse_f64_exact(p: i64, start: i64, end: i64, neg: bool) -> f64 {
    arena {
        let mut num = arena.slice(140, 0)
        let mut den = arena.slice(140, 0)
        num[0] = 1
        num[1] = 0
        den[0] = 1
        den[1] = 1
        let mut i = start
        if i < end and load_byte(p + i) == 45 {
            i = i + 1
        }
        let mut sig_digits = 0
        let mut e10 = 0
        let mut sticky = false
        while i < end {
            let b = load_byte(p + i)
            if b < 48 or b > 57 {
                break
            }
            let d = b - 48
            if sig_digits == 0 and d == 0 {
                i = i + 1
                continue
            }
            if sig_digits < 770 {
                decimal_scale(num, 10)
                json_dec_add_small(num, d)
                sig_digits = sig_digits + 1
            } else {
                e10 = e10 + 1
                if d != 0 {
                    sticky = true
                }
            }
            i = i + 1
        }
        if i < end and load_byte(p + i) == 46 {
            i = i + 1
            while i < end {
                let b = load_byte(p + i)
                if b < 48 or b > 57 {
                    break
                }
                let d = b - 48
                if sig_digits == 0 and d == 0 {
                    e10 = e10 - 1
                    i = i + 1
                    continue
                }
                if sig_digits < 770 {
                    decimal_scale(num, 10)
                    json_dec_add_small(num, d)
                    sig_digits = sig_digits + 1
                    e10 = e10 - 1
                } else if d != 0 {
                    sticky = true
                }
                i = i + 1
            }
        }
        if sig_digits == 0 {
            if neg {
                return -0.0
            }
            return 0.0
        }
        if sticky {
            decimal_scale(num, 10)
            json_dec_add_small(num, 1)
            sig_digits = sig_digits + 1
            e10 = e10 - 1
        }
        let mut exp_part = 0
        if i < end and (load_byte(p + i) == 101 or load_byte(p + i) == 69) {
            i = i + 1
            let mut eneg = false
            if i < end and load_byte(p + i) == 45 {
                eneg = true
                i = i + 1
            } else if i < end and load_byte(p + i) == 43 {
                i = i + 1
            }
            while i < end {
                let b = load_byte(p + i)
                if b < 48 or b > 57 {
                    break
                }
                if exp_part < 100000 {
                    exp_part = exp_part * 10 + (b - 48)
                }
                i = i + 1
            }
            if eneg {
                exp_part = -exp_part
            }
        }
        let total_e10 = e10 + exp_part
        let mag10 = sig_digits + total_e10 - 1
        if mag10 > 309 {
            if neg {
                return -1.0 / 0.0
            }
            return 1.0 / 0.0
        }
        if mag10 < -326 {
            if neg {
                return -0.0
            }
            return 0.0
        }
        if total_e10 > 0 {
            json_dec_scale_pow10(num, total_e10)
        } else if total_e10 < 0 {
            json_dec_scale_pow10(den, -total_e10)
        }
        let mut e = mag10 * 3321928 / 1000000
        if e < -1022 {
            e = -1022
        }
        if e > 1023 {
            e = 1023
        }
        if e > 0 {
            decimal_shift(den, e)
        } else if e < 0 {
            decimal_shift(num, -e)
        }
        if decimal_compare(num, den) < 0 {
            while e > -1022 and decimal_compare(num, den) < 0 {
                decimal_scale(num, 2)
                e = e - 1
            }
        } else {
            while e <= 1023 and decimal_compare(num, den) >= 0 {
                decimal_scale(den, 2)
                e = e + 1
            }
            if decimal_compare(num, den) < 0 {
                decimal_scale(num, 2)
                e = e - 1
            }
        }
        if e > 1023 {
            if neg {
                return -1.0 / 0.0
            }
            return 1.0 / 0.0
        }
        let mut q = 0
        let mut bit = 52
        while bit >= 0 {
            q = q * 2
            if decimal_compare(num, den) >= 0 {
                decimal_subtract(num, den)
                q = q + 1
            }
            if bit > 0 {
                decimal_scale(num, 2)
            }
            bit = bit - 1
        }
        decimal_scale(num, 2)
        let cmp = decimal_compare(num, den)
        if cmp > 0 or cmp == 0 and q % 2 != 0 {
            q = q + 1
        }
        if q == 9007199254740992 {
            q = 4503599627370496
            e = e + 1
            if e > 1023 {
                if neg {
                    return -1.0 / 0.0
                }
                return 1.0 / 0.0
            }
        }
        let mut bits = 0
        if q >= 4503599627370496 {
            bits = (e + 1023) * 4503599627370496 + (q - 4503599627370496)
        } else {
            bits = q
        }
        let mut v = from_bits64(bits)
        if neg {
            v = -v
        }
        return v
    }
}

fn json_parse_f64_span(p: i64, start: i64, end: i64) -> f64 {
    let mut i = start
    let mut neg = false
    if i < end and load_byte(p + i) == 45 {
        neg = true
        i = i + 1
    }
    let mut mant: u64 = u64(0)
    let mut digits = 0
    let mut exp_adj = 0
    let mut has_extra = false
    while i < end {
        let b = load_byte(p + i)
        if b < 48 or b > 57 {
            break
        }
        let d = b - 48
        if digits < 19 {
            mant = mant * u64(10) + u64(d)
            if mant != u64(0) {
                digits = digits + 1
            }
        } else {
            exp_adj = exp_adj + 1
            if d != 0 {
                has_extra = true
            }
        }
        i = i + 1
    }
    if i < end and load_byte(p + i) == 46 {
        i = i + 1
        while i < end {
            let b = load_byte(p + i)
            if b < 48 or b > 57 {
                break
            }
            let d = b - 48
            if digits < 19 {
                mant = mant * u64(10) + u64(d)
                exp_adj = exp_adj - 1
                if mant != u64(0) {
                    digits = digits + 1
                }
            } else if d != 0 {
                has_extra = true
            }
            i = i + 1
        }
    }
    let mut exp_part = 0
    if i < end and (load_byte(p + i) == 101 or load_byte(p + i) == 69) {
        i = i + 1
        let mut eneg = false
        if i < end and load_byte(p + i) == 45 {
            eneg = true
            i = i + 1
        } else if i < end and load_byte(p + i) == 43 {
            i = i + 1
        }
        while i < end {
            let b = load_byte(p + i)
            if b < 48 or b > 57 {
                break
            }
            if exp_part < 100000 {
                exp_part = exp_part * 10 + (b - 48)
            }
            i = i + 1
        }
        if eneg {
            exp_part = -exp_part
        }
    }
    if mant == u64(0) {
        if neg {
            return -0.0
        }
        return 0.0
    }
    let total_exp = exp_part + exp_adj
    if not has_extra and mant <= u64(9007199254740992) and total_exp >= -22 and total_exp <= 22 {
        let mut val = f64(mant)
        if total_exp > 0 {
            val = val * json_pow10_exact(total_exp)
        } else if total_exp < 0 {
            val = val / json_pow10_exact(-total_exp)
        }
        if neg {
            val = -val
        }
        return val
    }
    return json_parse_f64_exact(p, start, end, neg)
}

fn rt_json_dec_f64(s: i64, pos_ptr: i64, out_ptr: i64, depth: i64) -> i64 {
    let p = address(s)
    let n = length(s)
    let start = json_skip_ws(p, n, load_word(pos_ptr))
    if start >= n {
        return raw_text("invalid json")
    }
    let end = json_scan_number(p, n, start)
    if end < 0 {
        if json_scan_value(p, n, start, depth) >= 0 {
            return raw_text("expected number")
        }
        return raw_text("invalid json")
    }
    let v = json_parse_f64_span(p, start, end)
    if not (v == v and v - v == 0.0) {
        return raw_text("number out of range")
    }
    store_word(out_ptr, bits64(v))
    store_word(pos_ptr, end)
    return 0
}

fn rt_json_dec_f32(s: i64, pos_ptr: i64, out_ptr: i64, depth: i64) -> i64 {
    let p = address(s)
    let n = length(s)
    let start = json_skip_ws(p, n, load_word(pos_ptr))
    if start >= n {
        return raw_text("invalid json")
    }
    let end = json_scan_number(p, n, start)
    if end < 0 {
        if json_scan_value(p, n, start, depth) >= 0 {
            return raw_text("expected number")
        }
        return raw_text("invalid json")
    }
    let d = json_parse_f64_span(p, start, end)
    let f = f32(d)
    let fd = f64(f)
    if not (fd == fd and fd - fd == 0.0) {
        return raw_text("number out of range")
    }
    json_store_int(out_ptr, bits32(f), 4)
    store_word(pos_ptr, end)
    return 0
}

fn rt_json_arr_open(s: i64, pos_ptr: i64, depth: i64) -> i64 {
    let p = address(s)
    let n = length(s)
    let mut i = json_skip_ws(p, n, load_word(pos_ptr))
    if i >= n {
        return raw_text("invalid json")
    }
    if load_byte(p + i) != 91 {
        if json_scan_value(p, n, i, depth) >= 0 {
            return raw_text("expected json array")
        }
        return raw_text("invalid json")
    }
    i = json_skip_ws(p, n, i + 1)
    if i < n and load_byte(p + i) == 93 {
        store_word(pos_ptr, i + 1)
        return 0
    }
    store_word(pos_ptr, i)
    return 1
}

fn rt_json_arr_sep(s: i64, pos_ptr: i64) -> i64 {
    let p = address(s)
    let n = length(s)
    let i = json_skip_ws(p, n, load_word(pos_ptr))
    if i >= n {
        return raw_text("invalid json")
    }
    let b = load_byte(p + i)
    if b == 44 {
        store_word(pos_ptr, i + 1)
        return 1
    }
    if b == 93 {
        store_word(pos_ptr, i + 1)
        return 0
    }
    return raw_text("invalid json")
}

fn rt_json_obj_open(s: i64, pos_ptr: i64, depth: i64) -> i64 {
    let p = address(s)
    let n = length(s)
    let mut i = json_skip_ws(p, n, load_word(pos_ptr))
    if i >= n {
        return raw_text("invalid json")
    }
    if load_byte(p + i) != 123 {
        if json_scan_value(p, n, i, depth) >= 0 {
            return raw_text("expected json object")
        }
        return raw_text("invalid json")
    }
    i = json_skip_ws(p, n, i + 1)
    if i < n and load_byte(p + i) == 125 {
        store_word(pos_ptr, i + 1)
        return 0
    }
    store_word(pos_ptr, i)
    return 1
}

fn rt_json_obj_key(s: i64, pos_ptr: i64, key_out: i64) -> i64 {
    let p = address(s)
    let n = length(s)
    let mut i = json_skip_ws(p, n, load_word(pos_ptr))
    let kbuf = buffer(32)
    i = json_scan_string(p, n, i, kbuf)
    if i < 0 {
        return raw_text("invalid json")
    }
    i = json_skip_ws(p, n, i)
    if i >= n or load_byte(p + i) != 58 {
        return raw_text("invalid json")
    }
    store_word(key_out, snapshot(kbuf))
    store_word(pos_ptr, i + 1)
    return 0
}

fn rt_json_obj_sep(s: i64, pos_ptr: i64) -> i64 {
    let p = address(s)
    let n = length(s)
    let i = json_skip_ws(p, n, load_word(pos_ptr))
    if i >= n {
        return raw_text("invalid json")
    }
    let b = load_byte(p + i)
    if b == 44 {
        store_word(pos_ptr, i + 1)
        return 1
    }
    if b == 125 {
        store_word(pos_ptr, i + 1)
        return 0
    }
    return raw_text("invalid json")
}

fn rt_json_skip_val(s: i64, pos_ptr: i64, depth: i64) -> i64 {
    let p = address(s)
    let n = length(s)
    let end = json_scan_value(p, n, load_word(pos_ptr), depth)
    if end < 0 {
        return raw_text("invalid json")
    }
    store_word(pos_ptr, end)
    return 0
}

fn rt_json_empty_list(width: i64, shared: bool) -> i64 {
    if shared {
        return list_init(0, width, heap(24))
    }
    return 0
}

fn rt_json_path_push_field(path: i64, name: i64) -> i64 {
    let mark = load_word(path)
    if mark > 0 {
        json_push_raw(path, 46)
    }
    append_text(path, name)
    return mark
}

fn rt_json_path_push_index(path: i64, idx: i64) -> i64 {
    let mark = load_word(path)
    json_push_raw(path, 91)
    append_signed(path, idx)
    json_push_raw(path, 93)
    return mark
}

fn rt_json_path_pop(path: i64, mark: i64) {
    store_word(path, mark)
}

fn rt_json_fmt_err(path: i64, msg: i64) -> i64 {
    let plen = load_word(path)
    if plen == 0 {
        return msg
    }
    let out = buffer(plen + length(msg) + 2)
    append_text(out, snapshot(path))
    json_push_raw(out, 58)
    json_push_raw(out, 32)
    append_text(out, msg)
    return snapshot(out)
}

fn rt_json_err_enum(path: i64, bad: i64) -> i64 {
    let out = buffer(length(bad) + 24)
    append_text(out, raw_text("unknown enum variant '"))
    append_text(out, bad)
    json_push_raw(out, 39)
    return rt_json_fmt_err(path, snapshot(out))
}
