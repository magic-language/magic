fn address(s: i64) -> i64 {
    return s % 4294967296
}

fn length(s: i64) -> i64 {
    return s / 4294967296
}

fn span(p: i64, n: i64) -> i64 {
    return n * 4294967296 + p
}

fn copy_bytes(dst: i64, src: i64, n: i64) {
    let mut i = 0
    while i + 8 <= n {
        store_word(dst + i, load_word(src + i))
        i = i + 8
    }
    while i < n {
        store_byte(dst + i, load_byte(src + i))
        i = i + 1
    }
}

fn text_compare(a: i64, b: i64) -> i64 {
    if a == b {
        return 0
    }
    let x = address(a)
    let y = address(b)
    let n = min(length(a), length(b))
    for i in range(n) {
        let d = load_byte(x + i) - load_byte(y + i)
        if d != 0 {
            return d
        }
    }
    return length(a) - length(b)
}

fn text_equal(a: i64, b: i64) -> bool {
    return length(a) == length(b) and text_compare(a, b) == 0
}

fn text_join(a: i64, b: i64) -> i64 {
    let n = length(a) + length(b)
    let p = heap(n)
    copy_bytes(p, address(a), length(a))
    copy_bytes(p + length(a), address(b), length(b))
    return span(p, n)
}

fn text_byte(s: i64, i: i64) -> i64 {
    if i < 0 or i >= length(s) {
        return -1
    }
    return load_byte(address(s) + i)
}

fn low_byte(n: i64) -> i64 {
    return (n % 256 + 256) % 256
}

fn text_find_byte(s: i64, value: i64, start: i64) -> i64 {
    let p = address(s)
    let n = length(s)
    let b = low_byte(value)
    let mut i = max(0, start)
    while i < n {
        if load_byte(p + i) == b {
            return i
        }
        i = i + 1
    }
    return -1
}

fn text_prefix(s: i64, prefix: i64) -> bool {
    return length(s) >= length(prefix) and text_equal(span(address(s), length(prefix)), prefix)
}

fn text_find(s: i64, needle: i64) -> i64 {
    let n = length(needle)
    let end = length(s) - n
    let p = address(s)
    let mut i = 0
    while i <= end {
        if text_equal(span(p + i, n), needle) {
            return i
        }
        i = i + 1
    }
    return -1
}

fn continuation(b: i64) -> bool {
    return b >= 128 and b < 192
}

fn replacement(p: i64) {
    store_byte(p, 239)
    store_byte(p + 1, 191)
    store_byte(p + 2, 189)
}

fn text_slice(s: i64, start: i64, stop: i64) -> i64 {
    let n = length(s)
    let p = address(s)
    let a = min(n, max(0, start))
    let b = min(n, max(a, stop))
    let mut first = a
    while first < b and continuation(load_byte(p + first)) {
        first = first + 1
    }
    let mut last = b
    if b < n {
        while last > first and continuation(load_byte(p + last)) {
            last = last - 1
        }
    }
    if first == a and last == b {
        return span(p + a, b - a)
    }
    let prefix = 3 * (first - a)
    let mut size = prefix + last - first
    if last < b {
        size = size + 3
    }
    let out = heap(size)
    for i in range(first - a) {
        replacement(out + 3 * i)
    }
    copy_bytes(out + prefix, p + first, last - first)
    if last < b {
        replacement(out + size - 3)
    }
    return span(out, size)
}

fn space_width(s: i64, i: i64) -> i64 {
    let a = text_byte(s, i)
    if a == 32 or a >= 9 and a <= 13 {
        return 1
    }
    if a < 128 {
        return 0
    }
    let b = text_byte(s, i + 1)
    if a == 194 and (b == 133 or b == 160) {
        return 2
    }
    let c = text_byte(s, i + 2)
    if a == 225 and b == 154 and c == 128 {
        return 3
    }
    if a == 226 and b == 128 and (c >= 128 and c <= 138 or c == 168 or c == 169 or c == 175) {
        return 3
    }
    if a == 226 and b == 129 and c == 159 or a == 227 and b == 128 and c == 128 {
        return 3
    }
    return 0
}

fn text_trim(s: i64) -> i64 {
    let mut a = 0
    let mut b = length(s)
    while a < b {
        let width = space_width(s, a)
        if width == 0 {
            break
        }
        a = a + width
    }
    while b > a {
        let mut i = b - 1
        while i > a and continuation(text_byte(s, i)) {
            i = i - 1
        }
        if space_width(s, i) == 0 {
            break
        }
        b = i
    }
    return span(address(s) + a, b - a)
}

fn text_to_lower(s: i64) -> i64 {
    let n = length(s)
    if n == 0 {
        return span(0, 0)
    }
    let p = address(s)
    let out = heap(n)
    let mut i = 0
    while i < n {
        let mut b = load_byte(p + i)
        if b >= 65 and b <= 90 {
            b = b + 32
        }
        store_byte(out + i, b)
        i = i + 1
    }
    return span(out, n)
}

fn text_to_upper(s: i64) -> i64 {
    let n = length(s)
    if n == 0 {
        return span(0, 0)
    }
    let p = address(s)
    let out = heap(n)
    let mut i = 0
    while i < n {
        let mut b = load_byte(p + i)
        if b >= 97 and b <= 122 {
            b = b - 32
        }
        store_byte(out + i, b)
        i = i + 1
    }
    return span(out, n)
}

fn text_repeat(s: i64, n: i64) -> i64 {
    let slen = length(s)
    if n <= 0 or slen == 0 {
        return span(0, 0)
    }
    let total = slen * n
    let out = heap(total)
    let sp = address(s)
    let mut i = 0
    while i < n {
        copy_bytes(out + i * slen, sp, slen)
        i = i + 1
    }
    return span(out, total)
}

fn text_replace(s: i64, from: i64, to: i64) -> i64 {
    let flen = length(from)
    let slen = length(s)
    if flen == 0 or flen > slen {
        return s
    }
    let sp = address(s)
    let buf = buffer(slen)
    let mut pos = 0
    while pos <= slen - flen {
        let rem = span(sp + pos, slen - pos)
        let idx = text_find(rem, from)
        if idx < 0 {
            break
        }
        if idx > 0 {
            append_text(buf, span(sp + pos, idx))
        }
        append_text(buf, to)
        pos = pos + idx + flen
    }
    if pos < slen {
        append_text(buf, span(sp + pos, slen - pos))
    }
    return snapshot(buf)
}

fn text_parse(s: i64) -> i64 {
    let negative = text_byte(s, 0) == 45
    let mut i = 0
    if negative {
        i = 1
    }
    let mut value = 0
    while i < length(s) {
        let d = text_byte(s, i) - 48
        if d < 0 or d > 9 {
            break
        }
        value = wrap_add(wrap_mul(value, 10), d)
        i = i + 1
    }
    if negative {
        return wrap_mul(value, -1)
    }
    return value
}

fn buffer(capacity: i64) -> i64 {
    let b = heap(24)
    let cap = max(0, capacity)
    store_word(b + 8, heap(cap))
    store_word(b + 16, cap)
    return b
}

fn reserve(b: i64, extra: i64) -> i64 {
    let n = load_word(b)
    let p = load_word(b + 8)
    let cap = load_word(b + 16)
    if cap < 0 {
        assert extra <= -1 - cap - n
        return p + n
    }
    if n + extra <= cap {
        return p + n
    }
    let size = max(n + extra, max(16, 2 * cap))
    let dst = heap(size)
    copy_bytes(dst, p, n)
    store_word(b + 8, dst)
    store_word(b + 16, size)
    return dst + n
}

fn list_init(items: i64, width: i64, b: i64) -> i64 {
    let used = length(items) * width
    store_word(b, used)
    store_word(b + 8, address(items))
    store_word(b + 16, used)
    return b
}

fn list_equal(a: i64, b: i64) -> bool {
    return a == b or load_word(a) == 0 and load_word(b) == 0
}

fn list_view(b: i64, width: i64) -> i64 {
    return span(load_word(b + 8), load_word(b) / width)
}

fn list_at(b: i64, i: i64, width: i64) -> i64 {
    assert i >= 0 and i < load_word(b) / width
    return load_word(b + 8) + i * width
}

fn list_append(b: i64, width: i64) -> i64 {
    let slot = reserve(b, width)
    store_word(b, load_word(b) + width)
    return slot
}

fn list_pop(b: i64, width: i64) -> i64 {
    let used = load_word(b)
    if used == 0 {
        return 0
    }
    let next = used - width
    store_word(b, next)
    return load_word(b + 8) + next
}

fn append_text(b: i64, s: i64) {
    let n = length(s)
    let dst = reserve(b, n)
    copy_bytes(dst, address(s), n)
    store_word(b, load_word(b) + n)
}

fn append_byte(b: i64, value: i64) {
    let v = low_byte(value)
    if v < 128 {
        store_byte(reserve(b, 1), v)
        store_word(b, load_word(b) + 1)
    } else {
        let p = reserve(b, 2)
        store_byte(p, 192 + v / 64)
        store_byte(p + 1, 128 + v % 64)
        store_word(b, load_word(b) + 2)
    }
}

fn snapshot(b: i64) -> i64 {
    return span(load_word(b + 8), load_word(b))
}

fn append_unsigned(b: i64, value: u64) {
    let mut digits = 1
    let mut number = value
    while number >= 10 {
        digits = digits + 1
        number = number / 10
    }
    let start = reserve(b, digits)
    let mut end = start + digits
    number = value
    while end > start {
        end = end - 1
        store_byte(end, 48 + i64(number % 10))
        number = number / 10
    }
    store_word(b, load_word(b) + digits)
}

fn append_signed(b: i64, value: i64) {
    if value < 0 {
        append_byte(b, 45)
        append_unsigned(b, u64(-(value + 1)) + 1)
    } else {
        append_unsigned(b, u64(value))
    }
}

fn table_new() -> i64 {
    let table = heap(32)
    store_word(table + 8, heap(64))
    store_word(table + 16, 8)
    return table
}

fn key_compare(a: i64, b: i64, kind: i64) -> i64 {
    if kind == 2 {
        return text_compare(a, b)
    }
    if a == b {
        return 0
    }
    if kind == 1 and u64(a) < u64(b) or kind == 0 and a < b {
        return -1
    }
    return 1
}

fn bucket(table: i64, key: i64, kind: i64) -> i64 {
    let mut h = key
    if kind == 2 {
        h = 0
        let p = address(key)
        for i in range(length(key)) {
            h = wrap_add(wrap_mul(h, 65599), load_byte(p + i))
        }
    }
    let cap = load_word(table + 16)
    return load_word(table + 8) + 8 * ((h % cap + cap) % cap)
}

fn table_grow(table: i64, kind: i64) {
    let old = load_word(table + 8)
    let cap = load_word(table + 16)
    store_word(table + 8, heap(cap * 16))
    store_word(table + 16, cap * 2)
    for i in range(cap) {
        let mut entry = load_word(old + 8 * i)
        while entry != 0 {
            let next = load_word(entry)
            let slot = bucket(table, load_word(entry + 8), kind)
            store_word(entry, load_word(slot))
            store_word(slot, entry)
            entry = next
        }
    }
}

fn table_link(table: i64, key: i64, kind: i64) -> i64 {
    let mut slot = bucket(table, key, kind)
    while load_word(slot) != 0 {
        let entry = load_word(slot)
        if key_compare(load_word(entry + 8), key, kind) == 0 {
            break
        }
        slot = entry
    }
    return slot
}

fn table_lookup(table: i64, key: i64, kind: i64) -> i64 {
    let entry = load_word(table_link(table, key, kind))
    if entry == 0 {
        return 0
    }
    return entry + 16
}

fn table_insert(table: i64, key: i64, kind: i64, size: i64) -> i64 {
    let slot = table_link(table, key, kind)
    if load_word(slot) != 0 {
        return load_word(slot) + 16
    }
    let mut entry = load_word(table + 24)
    if entry == 0 {
        entry = heap(16 + max(size, 8))
    } else {
        store_word(table + 24, load_word(entry))
        store_word(entry, 0)
        store_word(entry + 16, 0)
    }
    store_word(entry + 8, key)
    store_word(slot, entry)
    store_word(table, load_word(table) + 1)
    if load_word(table) >= load_word(table + 16) {
        table_grow(table, kind)
    }
    return entry + 16
}

fn table_remove(table: i64, key: i64, kind: i64) {
    let slot = table_link(table, key, kind)
    let entry = load_word(slot)
    if entry != 0 {
        store_word(slot, load_word(entry))
        store_word(entry, load_word(table + 24))
        store_word(table + 24, entry)
        store_word(table, load_word(table) - 1)
    }
}

fn sift_keys(keys: i64, start: i64, count: i64, kind: i64) {
    let mut parent = start
    let value = load_word(keys + 8 * parent)
    while 2 * parent + 1 < count {
        let mut child = 2 * parent + 1
        let at = keys + 8 * child
        if child + 1 < count and key_compare(load_word(at), load_word(at + 8), kind) < 0 {
            child = child + 1
        }
        let candidate = load_word(keys + 8 * child)
        if key_compare(value, candidate, kind) >= 0 {
            break
        }
        store_word(keys + 8 * parent, candidate)
        parent = child
    }
    store_word(keys + 8 * parent, value)
}

fn table_keys(table: i64, kind: i64, width: i64) -> i64 {
    let n = load_word(table)
    if n == 0 {
        return 0
    }
    let keys = heap(n * 8)
    let mut dst = keys
    let buckets = load_word(table + 8)
    for i in range(load_word(table + 16)) {
        let mut entry = load_word(buckets + i * 8)
        while entry != 0 {
            store_word(dst, load_word(entry + 8))
            dst = dst + 8
            entry = load_word(entry)
        }
    }
    let mut i = n / 2
    while i > 0 {
        i = i - 1
        sift_keys(keys, i, n, kind)
    }
    let mut end = n
    while end > 1 {
        end = end - 1
        let top = load_word(keys)
        store_word(keys, load_word(keys + end * 8))
        store_word(keys + end * 8, top)
        sift_keys(keys, 0, end, kind)
    }
    if width < 8 {
        for j in range(n) {
            store_word(keys + j * width, load_word(keys + j * 8))
        }
    }
    return span(keys, n)
}

fn sift_entries(entries: i64, start: i64, count: i64, kind: i64) {
    let mut parent = start
    let entry = load_word(entries + 8 * parent)
    let key = load_word(entry + 8)
    while 2 * parent + 1 < count {
        let mut child = 2 * parent + 1
        let at = entries + 8 * child
        let mut child_entry = load_word(at)
        if child + 1 < count {
            let right_entry = load_word(at + 8)
            if key_compare(load_word(child_entry + 8), load_word(right_entry + 8), kind) < 0 {
                child = child + 1
                child_entry = right_entry
            }
        }
        if key_compare(key, load_word(child_entry + 8), kind) >= 0 {
            break
        }
        store_word(entries + 8 * parent, child_entry)
        parent = child
    }
    store_word(entries + 8 * parent, entry)
}

fn table_values(table: i64, kind: i64, width: i64) -> i64 {
    let n = load_word(table)
    if n == 0 {
        return 0
    }
    let entries = heap(n * 8)
    let mut dst = entries
    let buckets = load_word(table + 8)
    for i in range(load_word(table + 16)) {
        let mut entry = load_word(buckets + i * 8)
        while entry != 0 {
            store_word(dst, entry)
            dst = dst + 8
            entry = load_word(entry)
        }
    }
    let mut i = n / 2
    while i > 0 {
        i = i - 1
        sift_entries(entries, i, n, kind)
    }
    let mut end = n
    while end > 1 {
        end = end - 1
        let top = load_word(entries)
        store_word(entries, load_word(entries + end * 8))
        store_word(entries + end * 8, top)
        sift_entries(entries, 0, end, kind)
    }
    let vals = heap(n * width)
    for j in range(n) {
        copy_bytes(vals + j * width, load_word(entries + j * 8) + 16, width)
    }
    return span(vals, n)
}

fn math_sin_poly(r: f64) -> f64 {
    let r2 = r * r
    return r * (1.0 + r2 * (-0.16666666666666666 + r2 * (0.008333333333333333 + r2 * (-0.0001984126984126984 + r2 * (0.0000027557319223985893 + r2 * (-0.00000002505210838544172 + r2 * (0.00000000016059043836821613 + r2 * (-0.0000000000007647163731819816 + r2 * 0.0000000000000028114572543455206))))))))
}

fn math_cos_poly(r: f64) -> f64 {
    let r2 = r * r
    return 1.0 + r2 * (-0.5 + r2 * (0.041666666666666664 + r2 * (-0.001388888888888889 + r2 * (0.0000248015873015873 + r2 * (-0.0000002755731922398589 + r2 * (0.00000000208767569878681 + r2 * (-0.000000000011470745597729725 + r2 * 0.00000000000004779477332387385)))))))
}

fn math_trig(x: f64, is_cos: bool) -> f64 {
    let exp_mask: i64 = 9218868437227405312
    if bits64(x) & exp_mask == exp_mask {
        return 0.0 / 0.0
    }
    if x == 0.0 {
        return if is_cos { 1.0 } else { x }
    }
    let inv_pi2 = 0.6366197723675814
    let pi2_1 = 1.5707963109016418
    let pi2_2 = 0.000000015893254712295857
    let pi2_3 = 0.00000000000000006123233932053594
    let pi2_4 = 0.000000000000000000000000636831716351095
    let kf = x * inv_pi2
    let k: i64 = if kf >= 0.0 { i64(kf + 0.5) } else { i64(kf - 0.5) }
    let kd = f64(k)
    let r = x - kd * pi2_1 - kd * pi2_2 - kd * pi2_3 - kd * pi2_4
    let q = k + (if is_cos { 1 } else { 0 }) & 3
    if q == 0 {
        return math_sin_poly(r)
    }
    if q == 1 {
        return math_cos_poly(r)
    }
    if q == 2 {
        return -math_sin_poly(r)
    }
    return -math_cos_poly(r)
}

fn math_sin(x: f64) -> f64 {
    return math_trig(x, false)
}

fn math_cos(x: f64) -> f64 {
    return math_trig(x, true)
}

fn math_fma64(a: f64, b: f64, c: f64) -> f64 {
    let qnan = 9221120237041090560
    let inf_bits = 9218868437227405312
    let mask52 = 4503599627370495
    let bit52 = 4503599627370496
    let bit53 = 9007199254740992
    let half52 = 2251799813685248
    let mask26 = 67108863
    let sign_mask = bits64(-0.0)
    if a != a or b != b or c != c {
        return from_bits64(qnan)
    }
    let ab = bits64(a)
    let bb = bits64(b)
    let cb = bits64(c)
    let sa = if ab < 0 { 1 } else { 0 }
    let ea = (ab >> 52) & 2047
    let fa = ab & mask52
    let sb = if bb < 0 { 1 } else { 0 }
    let eb = (bb >> 52) & 2047
    let fb = bb & mask52
    let sc = if cb < 0 { 1 } else { 0 }
    let ec = (cb >> 52) & 2047
    let fc = cb & mask52
    let psign = sa ^ sb
    if ea == 2047 or eb == 2047 {
        if (ea == 0 and fa == 0) or (eb == 0 and fb == 0) {
            return from_bits64(qnan)
        }
        if ec == 2047 and sc != psign {
            return from_bits64(qnan)
        }
        return from_bits64((if psign == 1 { sign_mask } else { 0 }) | inf_bits)
    }
    if ec == 2047 {
        return c
    }
    if (ea == 0 and fa == 0) or (eb == 0 and fb == 0) {
        let pz = if psign == 1 { -0.0 } else { 0.0 }
        return pz + c
    }
    if ec == 0 and fc == 0 {
        return a * b
    }
    let mut ma = if ea == 0 { fa } else { fa | bit52 }
    let mut e_a = if ea == 0 { -1074 } else { ea - 1075 }
    while ma < bit52 {
        ma = ma << 1
        e_a = e_a - 1
    }
    let mut mb = if eb == 0 { fb } else { fb | bit52 }
    let mut e_b = if eb == 0 { -1074 } else { eb - 1075 }
    while mb < bit52 {
        mb = mb << 1
        e_b = e_b - 1
    }
    let mut mc = if ec == 0 { fc } else { fc | bit52 }
    let mut e_c = if ec == 0 { -1074 } else { ec - 1075 }
    while mc < bit52 {
        mc = mc << 1
        e_c = e_c - 1
    }
    let ah = ma >> 26
    let al = ma & mask26
    let bh = mb >> 26
    let bl = mb & mask26
    let t0 = al * bl
    let t1 = ah * bl + al * bh
    let t2 = ah * bh
    let mid = (t0 >> 26) + t1
    let p_lo = (t0 & mask26) + ((mid & mask26) << 26)
    let p_hi = t2 + (mid >> 26)
    let ep = e_a + e_b
    let top_p = ep + (if p_hi >= bit53 { 105 } else { 104 })
    let top_c = e_c + 52
    let top_max = if top_p > top_c { top_p } else { top_c }
    let ebase = top_max - 155
    let mut p2 = p_hi >> 52
    let mut p1 = p_hi & mask52
    let mut p0 = p_lo
    let mut pstk = 0
    let psh = ep - ebase
    if psh >= 0 {
        let mut s = psh
        while s >= 52 {
            p2 = p1
            p1 = p0
            p0 = 0
            s = s - 52
        }
        if s > 0 {
            let keep = (1 << (52 - s)) - 1
            let k0 = p0 >> (52 - s)
            let k1 = p1 >> (52 - s)
            p0 = (p0 & keep) << s
            p1 = ((p1 & keep) << s) | k0
            p2 = (p2 << s) | k1
        }
    } else {
        let mut d = 0 - psh
        if d >= 160 {
            if p2 != 0 or p1 != 0 or p0 != 0 {
                pstk = 1
            }
            p2 = 0
            p1 = 0
            p0 = 0
        } else {
            while d >= 52 {
                if p0 != 0 {
                    pstk = 1
                }
                p0 = p1
                p1 = p2
                p2 = 0
                d = d - 52
            }
            if d > 0 {
                let low = (1 << d) - 1
                if (p0 & low) != 0 {
                    pstk = 1
                }
                p0 = (p0 >> d) | ((p1 & low) << (52 - d))
                p1 = (p1 >> d) | ((p2 & low) << (52 - d))
                p2 = p2 >> d
            }
        }
    }
    let mut c2 = 0
    let mut c1 = mc >> 52
    let mut c0 = mc & mask52
    let mut cstk = 0
    let csh = e_c - ebase
    if csh >= 0 {
        let mut s = csh
        while s >= 52 {
            c2 = c1
            c1 = c0
            c0 = 0
            s = s - 52
        }
        if s > 0 {
            let keep = (1 << (52 - s)) - 1
            let k0 = c0 >> (52 - s)
            let k1 = c1 >> (52 - s)
            c0 = (c0 & keep) << s
            c1 = ((c1 & keep) << s) | k0
            c2 = (c2 << s) | k1
        }
    } else {
        let mut d = 0 - csh
        if d >= 160 {
            if c2 != 0 or c1 != 0 or c0 != 0 {
                cstk = 1
            }
            c2 = 0
            c1 = 0
            c0 = 0
        } else {
            while d >= 52 {
                if c0 != 0 {
                    cstk = 1
                }
                c0 = c1
                c1 = c2
                c2 = 0
                d = d - 52
            }
            if d > 0 {
                let low = (1 << d) - 1
                if (c0 & low) != 0 {
                    cstk = 1
                }
                c0 = (c0 >> d) | ((c1 & low) << (52 - d))
                c1 = (c1 >> d) | ((c2 & low) << (52 - d))
                c2 = c2 >> d
            }
        }
    }
    let mut r2 = 0
    let mut r1 = 0
    let mut r0 = 0
    let mut rstk = 0
    let mut rsign = psign
    if psign == sc {
        let s0 = p0 + c0
        r0 = s0 & mask52
        let s1 = p1 + c1 + (s0 >> 52)
        r1 = s1 & mask52
        r2 = p2 + c2 + (s1 >> 52)
        rstk = pstk | cstk
    } else {
        let mut cmp = 0
        if p2 != c2 {
            cmp = if p2 > c2 { 1 } else { -1 }
        } else if p1 != c1 {
            cmp = if p1 > c1 { 1 } else { -1 }
        } else if p0 != c0 {
            cmp = if p0 > c0 { 1 } else { -1 }
        } else if pstk != cstk {
            cmp = if pstk > cstk { 1 } else { -1 }
        }
        if cmp == 0 {
            return 0.0
        }
        let mut a2 = p2
        let mut a1 = p1
        let mut a0 = p0
        let mut astk = pstk
        let mut b2 = c2
        let mut b1 = c1
        let mut b0 = c0
        let mut bstk = cstk
        if cmp < 0 {
            rsign = sc
            a2 = c2
            a1 = c1
            a0 = c0
            astk = cstk
            b2 = p2
            b1 = p1
            b0 = p0
            bstk = pstk
        }
        let borrow0 = bstk
        rstk = astk | bstk
        let mut d0 = a0 - b0 - borrow0
        let mut borrow1 = 0
        if d0 < 0 {
            d0 = d0 + bit52
            borrow1 = 1
        }
        let mut d1 = a1 - b1 - borrow1
        let mut borrow2 = 0
        if d1 < 0 {
            d1 = d1 + bit52
            borrow2 = 1
        }
        r0 = d0
        r1 = d1
        r2 = a2 - b2 - borrow2
    }
    let mut exp_out = ebase + 104
    while r2 >= bit53 {
        if (r0 & 1) != 0 {
            rstk = 1
        }
        r0 = (r0 >> 1) | ((r1 & 1) << 51)
        r1 = (r1 >> 1) | ((r2 & 1) << 51)
        r2 = r2 >> 1
        exp_out = exp_out + 1
    }
    while r2 < bit52 {
        if r2 == 0 {
            r2 = r1
            r1 = r0
            r0 = 0
            exp_out = exp_out - 52
        } else {
            r2 = (r2 << 1) | (r1 >> 51)
            r1 = ((r1 << 1) & mask52) | (r0 >> 51)
            r0 = (r0 << 1) & mask52
            exp_out = exp_out - 1
        }
    }
    if exp_out < -1074 {
        let mut sub = -1074 - exp_out
        if sub >= 55 {
            return if rsign == 1 { -0.0 } else { 0.0 }
        }
        if sub >= 52 {
            if r0 != 0 {
                rstk = 1
            }
            r0 = r1
            r1 = r2 & mask52
            r2 = r2 >> 52
            sub = sub - 52
        }
        if sub > 0 {
            let low = (1 << sub) - 1
            if (r0 & low) != 0 {
                rstk = 1
            }
            r0 = (r0 >> sub) | ((r1 & low) << (52 - sub))
            r1 = (r1 >> sub) | ((r2 & low) << (52 - sub))
            r2 = r2 >> sub
        }
        exp_out = -1074
    }
    let guard = (r1 >> 51) & 1
    let rem = if (r1 & (half52 - 1)) != 0 or r0 != 0 or rstk != 0 { 1 } else { 0 }
    if guard == 1 and (rem == 1 or (r2 & 1) == 1) {
        r2 = r2 + 1
        if r2 == bit53 {
            r2 = bit52
            exp_out = exp_out + 1
        }
    }
    let sbits = if rsign == 1 { sign_mask } else { 0 }
    if exp_out > 971 {
        return from_bits64(sbits | inf_bits)
    }
    if exp_out == -1074 and r2 < bit52 {
        return from_bits64(sbits | r2)
    }
    let biased = exp_out + 1075
    return from_bits64(sbits | (biased << 52) | (r2 & mask52))
}

fn math_fma32(a: f64, b: f64, c: f64) -> f64 {
    let qnan = 9221120237041090560
    if a != a or b != b or c != c {
        return from_bits64(qnan)
    }
    let p = a * b
    let s = p + c
    if s != s {
        return from_bits64(qnan)
    }
    let sb = bits64(s)
    if ((sb >> 52) & 2047) == 2047 or s == 0.0 {
        return s
    }
    let bv = s - p
    let e = (p - (s - bv)) + (c - bv)
    if e != 0.0 and (sb & 1) == 0 {
        let eb = bits64(e)
        if (sb ^ eb) >= 0 {
            return from_bits64(sb + 1)
        }
        return from_bits64(sb - 1)
    }
    return s
}

fn rt_valid_utf8(p: i64, n: i64) -> bool {
    let mut i = 0
    while i < n {
        let c = load_byte(p + i)
        i = i + 1
        if c < 128 {
            continue
        }
        if c < 194 or c > 244 {
            return false
        }
        let mut need = 3
        if c < 224 {
            need = 1
        } else if c < 240 {
            need = 2
        }
        if need > n - i {
            return false
        }
        let b1 = load_byte(p + i)
        if c == 224 and b1 < 160 or c == 237 and b1 > 159 {
            return false
        }
        if c == 240 and b1 < 144 or c == 244 and b1 > 143 {
            return false
        }
        let mut k = 0
        while k < need {
            let b = load_byte(p + i)
            i = i + 1
            if b < 128 or b >= 192 {
                return false
            }
            k = k + 1
        }
    }
    return true
}

fn rt_str_to_bytes(s: i64, shared: bool) -> i64 {
    let n = length(s)
    let p = heap(n)
    copy_bytes(p, address(s), n)
    let v = span(p, n)
    if shared {
        return list_init(v, 1, heap(24))
    }
    return v
}

fn rt_bytes_to_str(b: i64, shared: bool) -> Result<i64, str> {
    let mut view = b
    if shared {
        view = list_view(b, 1)
    }
    let p = address(view)
    let n = length(view)
    if not rt_valid_utf8(p, n) {
        return Err("invalid utf-8")
    }
    if n == 0 {
        return Ok(span(0, 0))
    }
    let out = heap(n)
    copy_bytes(out, p, n)
    return Ok(span(out, n))
}

fn rt_list_slice(list: i64, start: i64, stop: i64, width: i64, shared: bool) -> i64 {
    let mut view = list
    if shared {
        view = list_view(list, width)
    }
    let n = length(view)
    assert start >= 0 and start <= n and stop >= start and stop <= n
    let count = stop - start
    let mut out = span(0, 0)
    if count > 0 {
        let p = heap(count * width)
        copy_bytes(p, address(view) + start * width, count * width)
        out = span(p, count)
    }
    if shared {
        return list_init(out, width, heap(24))
    }
    return out
}

fn rt_scale_pow10(val: f64, exp10: i64) -> f64 {
    let mut x = val
    let mut e = exp10
    if e > 0 {
        let mut base = 10.0
        while e > 0 {
            if e % 2 == 1 {
                x = x * base
            }
            e = e / 2
            if e > 0 {
                base = base * base
            }
        }
    } else if e < 0 {
        let mut pos_e = -e
        let mut base = 10.0
        while pos_e > 0 {
            if pos_e % 2 == 1 {
                x = x / base
            }
            pos_e = pos_e / 2
            if pos_e > 0 {
                base = base * base
            }
        }
    }
    return x
}

fn rt_str_parse_f64(s: i64) -> Option<f64> {
    let n = length(s)
    if n <= 0 {
        return None
    }
    let p = address(s)
    let mut i = 0
    let mut neg = false
    let first = load_byte(p)
    if first == 45 {
        neg = true
        i = 1
    } else if first == 43 {
        i = 1
    }
    let mut mant: u64 = u64(0)
    let mut sig_digits = 0
    let mut kept = 0
    let mut exp_adj = 0
    while i < n {
        let b = load_byte(p + i)
        if b < 48 or b > 57 {
            break
        }
        sig_digits = sig_digits + 1
        if kept < 19 {
            mant = mant * u64(10) + u64(b - 48)
            if mant != u64(0) {
                kept = kept + 1
            }
        } else {
            exp_adj = exp_adj + 1
        }
        i = i + 1
    }
    if i < n and load_byte(p + i) == 46 {
        i = i + 1
        while i < n {
            let b = load_byte(p + i)
            if b < 48 or b > 57 {
                break
            }
            sig_digits = sig_digits + 1
            if kept < 19 {
                mant = mant * u64(10) + u64(b - 48)
                exp_adj = exp_adj - 1
                if mant != u64(0) {
                    kept = kept + 1
                }
            }
            i = i + 1
        }
    }
    if sig_digits == 0 {
        return None
    }
    let mut exp_part = 0
    if i < n and (load_byte(p + i) == 101 or load_byte(p + i) == 69) {
        i = i + 1
        let mut eneg = false
        if i < n and load_byte(p + i) == 45 {
            eneg = true
            i = i + 1
        } else if i < n and load_byte(p + i) == 43 {
            i = i + 1
        }
        let mut exp_digits = 0
        while i < n {
            let b = load_byte(p + i)
            if b < 48 or b > 57 {
                break
            }
            exp_digits = exp_digits + 1
            if exp_part < 10000 {
                exp_part = exp_part * 10 + (b - 48)
            }
            i = i + 1
        }
        if exp_digits == 0 {
            return None
        }
        if eneg {
            exp_part = -exp_part
        }
    }
    if i != n {
        return None
    }
    let mut val = f64(mant)
    if mant == u64(0) {
        val = 0.0
    } else {
        let total_exp = exp_part + exp_adj
        if total_exp > 308 {
            return None
        }
        if total_exp < -345 {
            val = 0.0
        } else {
            let mut rem = total_exp
            while rem < -300 {
                val = rt_scale_pow10(val, -300)
                rem = rem + 300
            }
            val = rt_scale_pow10(val, rem)
        }
    }
    if not (val == val and val - val == 0.0) {
        return None
    }
    if neg {
        val = -val
    }
    return Some(val)
}

fn rt_list_copy(list: i64, width: i64, shared: bool) -> i64 {
    let mut view = list
    if shared {
        view = list_view(list, width)
    }
    let n = length(view)
    let mut out = span(0, 0)
    if n > 0 {
        let bytes = n * width
        let p = heap(bytes)
        copy_bytes(p, address(view), bytes)
        out = span(p, n)
    }
    if shared {
        return list_init(out, width, heap(24))
    }
    return out
}

fn list_extend(dst: i64, src: i64) {
    let add_bytes = load_word(src)
    if add_bytes <= 0 {
        return
    }
    let old_bytes = load_word(dst)
    let out = reserve(dst, add_bytes)
    let src_ptr = load_word(src + 8)
    copy_bytes(out, src_ptr, add_bytes)
    store_word(dst, old_bytes + add_bytes)
}

fn table_copy(table: i64, kind: i64, size: i64) -> i64 {
    let dst = table_new()
    let buckets = load_word(table + 8)
    let cap = load_word(table + 16)
    for i in range(cap) {
        let mut entry = load_word(buckets + i * 8)
        while entry != 0 {
            let k = load_word(entry + 8)
            let slot = table_insert(dst, k, kind, size)
            copy_bytes(slot, entry + 16, size)
            entry = load_word(entry)
        }
    }
    return dst
}

fn set_hash(key: i64, kind: i64) -> i64 {
    if kind == 2 {
        let mut h = 0
        let p = address(key)
        for i in range(length(key)) {
            h = wrap_add(wrap_mul(h, 65599), load_byte(p + i))
        }
        return h
    }
    let mut x = wrap_add(key, 1)
    x = wrap_mul(x ^ x >> 30, -4658895280553007687)
    x = wrap_mul(x ^ x >> 27, -7723592293110705685)
    return x ^ x >> 31
}

fn set_new() -> i64 {
    let s = heap(48)
    let cap = 64
    store_word(s + 8, cap)
    store_word(s + 24, heap(cap))
    store_word(s + 32, heap(cap * 8))
    store_word(s + 40, heap(cap * 8))
    return s
}

fn set_rehash(s: i64) {
    let old_cap = load_word(s + 8)
    let len = load_word(s)
    let mut new_cap = old_cap
    if len > old_cap / 2 {
        new_cap = old_cap * 2
    }
    let mask = new_cap - 1
    let old_states = load_word(s + 24)
    let old_hashes = load_word(s + 32)
    let old_keys = load_word(s + 40)
    let ns = heap(new_cap)
    let nh = heap(new_cap * 8)
    let nk = heap(new_cap * 8)
    for i in range(old_cap) {
        if load_byte(old_states + i) == 1 {
            let h = load_word(old_hashes + i * 8)
            let mut idx = h & mask
            while load_byte(ns + idx) == 1 {
                idx = idx + 1 & mask
            }
            store_byte(ns + idx, 1)
            store_word(nh + idx * 8, h)
            store_word(nk + idx * 8, load_word(old_keys + i * 8))
        }
    }
    store_word(s + 8, new_cap)
    store_word(s + 16, len)
    store_word(s + 24, ns)
    store_word(s + 32, nh)
    store_word(s + 40, nk)
}

fn set_insert(s: i64, key: i64, kind: i64) -> bool {
    if (load_word(s + 16) + 1) * 10 >= load_word(s + 8) * 7 {
        set_rehash(s)
    }
    let h = set_hash(key, kind)
    let mask = load_word(s + 8) - 1
    let states = load_word(s + 24)
    let hashes = load_word(s + 32)
    let keys = load_word(s + 40)
    let mut idx = h & mask
    let mut first_tomb = -1
    while true {
        let st = load_byte(states + idx)
        if st == 0 {
            let mut dst = idx
            if first_tomb >= 0 {
                dst = first_tomb
            } else {
                store_word(s + 16, load_word(s + 16) + 1)
            }
            store_byte(states + dst, 1)
            store_word(hashes + dst * 8, h)
            store_word(keys + dst * 8, key)
            store_word(s, load_word(s) + 1)
            return true
        }
        if st == 2 {
            if first_tomb < 0 {
                first_tomb = idx
            }
        } else if load_word(hashes + idx * 8) == h and key_compare(load_word(keys + idx * 8), key, kind) == 0 {
            return false
        }
        idx = idx + 1 & mask
    }
    return false
}

fn set_contains(s: i64, key: i64, kind: i64) -> bool {
    let h = set_hash(key, kind)
    let mask = load_word(s + 8) - 1
    let states = load_word(s + 24)
    let hashes = load_word(s + 32)
    let keys = load_word(s + 40)
    let mut idx = h & mask
    while true {
        let st = load_byte(states + idx)
        if st == 0 {
            return false
        }
        if st == 1 and load_word(hashes + idx * 8) == h and key_compare(load_word(keys + idx * 8), key, kind) == 0 {
            return true
        }
        idx = idx + 1 & mask
    }
    return false
}

fn set_remove(s: i64, key: i64, kind: i64) -> bool {
    let h = set_hash(key, kind)
    let mask = load_word(s + 8) - 1
    let states = load_word(s + 24)
    let hashes = load_word(s + 32)
    let keys = load_word(s + 40)
    let mut idx = h & mask
    while true {
        let st = load_byte(states + idx)
        if st == 0 {
            return false
        }
        if st == 1 and load_word(hashes + idx * 8) == h and key_compare(load_word(keys + idx * 8), key, kind) == 0 {
            store_byte(states + idx, 2)
            store_word(s, load_word(s) - 1)
            return true
        }
        idx = idx + 1 & mask
    }
    return false
}

fn set_items(s: i64, kind: i64, width: i64) -> i64 {
    let n = load_word(s)
    if n == 0 {
        return 0
    }
    let out = heap(n * 8)
    let mut dst = out
    let cap = load_word(s + 8)
    let states = load_word(s + 24)
    let keys = load_word(s + 40)
    for i in range(cap) {
        if load_byte(states + i) == 1 {
            store_word(dst, load_word(keys + i * 8))
            dst = dst + 8
        }
    }
    let mut i = n / 2
    while i > 0 {
        i = i - 1
        sift_keys(out, i, n, kind)
    }
    let mut end = n
    while end > 1 {
        end = end - 1
        let top = load_word(out)
        store_word(out, load_word(out + end * 8))
        store_word(out + end * 8, top)
        sift_keys(out, 0, end, kind)
    }
    if width < 8 {
        for j in range(n) {
            store_word(out + j * width, load_word(out + j * 8))
        }
    }
    return span(out, n)
}

fn set_copy(s: i64) -> i64 {
    let len = load_word(s)
    if len == 0 {
        return set_new()
    }
    let cap = load_word(s + 8)
    let dst = heap(48)
    let ns = heap(cap)
    let nh = heap(cap * 8)
    let nk = heap(cap * 8)
    copy_bytes(ns, load_word(s + 24), cap)
    copy_bytes(nh, load_word(s + 32), cap * 8)
    copy_bytes(nk, load_word(s + 40), cap * 8)
    store_word(dst, len)
    store_word(dst + 8, cap)
    store_word(dst + 16, load_word(s + 16))
    store_word(dst + 24, ns)
    store_word(dst + 32, nh)
    store_word(dst + 40, nk)
    return dst
}

fn set_equal(a: i64, b: i64, kind: i64) -> bool {
    if a == b {
        return true
    }
    if load_word(a) != load_word(b) {
        return false
    }
    let cap = load_word(a + 8)
    let states = load_word(a + 24)
    let keys = load_word(a + 40)
    for i in range(cap) {
        if load_byte(states + i) == 1 and not set_contains(b, load_word(keys + i * 8), kind) {
            return false
        }
    }
    return true
}

fn rt_to_le_bytes(bits: i64, n: i64, shared: bool) -> i64 {
    let p = heap(n)
    if n == 4 {
        store_byte(p, bits & 255)
        store_byte(p + 1, bits >> 8 & 255)
        store_byte(p + 2, bits >> 16 & 255)
        store_byte(p + 3, bits >> 24 & 255)
    } else {
        store_word(p, bits)
    }
    let v = span(p, n)
    if shared {
        return list_init(v, 1, heap(24))
    }
    return v
}

fn rt_table_new() -> i64 {
    return buffer(0)
}

fn rt_table_add(t: i64, width: i64) -> i64 {
    let n = load_word(t) / width
    assert n < 4294967295
    return list_append(t, width)
}

fn rt_table_copy(t: i64, width: i64) -> i64 {
    return rt_list_copy(t, width, true)
}

fn rt_view_check(n: i64, start: i64, stop: i64) {
    assert start >= 0 and start <= n and stop >= start and stop <= n
}

fn rt_byte_view_slice(view: i64, lo: i64, hi: i64, text: bool) -> i64 {
    let n = length(view)
    rt_view_check(n, lo, hi)
    let p = address(view)
    if text {
        assert lo == n or not continuation(load_byte(p + lo))
        assert hi == n or not continuation(load_byte(p + hi))
    }
    return span(p + lo, hi - lo)
}

fn rt_byte_view_suffix(view: i64, suffix: i64) -> bool {
    let at = length(view) - length(suffix)
    return at >= 0 and text_equal(span(address(view) + at, length(suffix)), suffix)
}

fn rt_byte_view_find(view: i64, value: i64, start: i64) -> i64 {
    if start < 0 {
        return -1
    }
    return text_find_byte(view, value, start)
}

fn rt_byte_view_split(view: i64, value: i64, text: bool) -> i64 {
    if text and value > 127 {
        return -1
    }
    return text_find_byte(view, value, 0)
}

fn rt_byte_view_utf8(view: i64) -> Option<i64> {
    if rt_valid_utf8(address(view), length(view)) {
        return Some(view)
    }
    return None
}

fn rt_byte_view_parse(view: i64) -> Option<i64> {
    let n = length(view)
    let first = text_byte(view, 0)
    let negative = first == 45
    let mut i = 0
    if negative or first == 43 {
        i = 1
    }
    if i == n {
        return None
    }
    let mut value = 0
    while i < n {
        let digit = text_byte(view, i) - 48
        if digit < 0 or digit > 9 or value < -922337203685477580 {
            return None
        }
        if value == -922337203685477580 and (digit > 8 or digit == 8 and not negative) {
            return None
        }
        value = value * 10 - digit
        i = i + 1
    }
    if negative {
        return Some(value)
    }
    return Some(-value)
}
