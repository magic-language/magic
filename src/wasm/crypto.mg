fn crypto_hex_val(b: i64) -> i64 {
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

fn crypto_hex_u32(s: i64, idx: i64) -> u32 {
    let p = address(s) + idx * 8
    let mut v: u32 = 0
    let mut j = 0
    while j < 8 {
        v = v << u32(4) | u32(crypto_hex_val(load_byte(p + j)))
        j = j + 1
    }
    return v
}

fn crypto_rotr32(x: u32, n: u32) -> u32 {
    return x >> n | x << u32(32) - n
}

fn crypto_sha256_compress(state: i64, k_tbl: i64, w_tbl: i64, bp: i64) {
    let mut i = 0
    while i < 16 {
        let off = bp + i * 4
        let w = u32(load_byte(off)) << u32(24) | u32(load_byte(off + 1)) << u32(16) | u32(load_byte(off + 2)) << u32(8) | u32(load_byte(off + 3))
        store_word(w_tbl + i * 8, i64(w))
        i = i + 1
    }
    while i < 64 {
        let w15 = u32(load_word(w_tbl + (i - 15) * 8))
        let w2 = u32(load_word(w_tbl + (i - 2) * 8))
        let w16 = u32(load_word(w_tbl + (i - 16) * 8))
        let w7 = u32(load_word(w_tbl + (i - 7) * 8))
        let s0 = crypto_rotr32(w15, u32(7)) ^ crypto_rotr32(w15, u32(18)) ^ w15 >> u32(3)
        let s1 = crypto_rotr32(w2, u32(17)) ^ crypto_rotr32(w2, u32(19)) ^ w2 >> u32(10)
        let w = wrapping_add(wrapping_add(w16, s0), wrapping_add(w7, s1))
        store_word(w_tbl + i * 8, i64(w))
        i = i + 1
    }
    let mut a = u32(load_word(state))
    let mut b = u32(load_word(state + 8))
    let mut c = u32(load_word(state + 16))
    let mut d = u32(load_word(state + 24))
    let mut e = u32(load_word(state + 32))
    let mut f = u32(load_word(state + 40))
    let mut g = u32(load_word(state + 48))
    let mut h = u32(load_word(state + 56))
    let mask: u32 = 4294967295
    i = 0
    while i < 64 {
        let s1 = crypto_rotr32(e, u32(6)) ^ crypto_rotr32(e, u32(11)) ^ crypto_rotr32(e, u32(25))
        let ch = e & f ^ (e ^ mask) & g
        let ki = u32(load_word(k_tbl + i * 8))
        let wi = u32(load_word(w_tbl + i * 8))
        let t1 = wrapping_add(wrapping_add(wrapping_add(h, s1), wrapping_add(ch, ki)), wi)
        let s0 = crypto_rotr32(a, u32(2)) ^ crypto_rotr32(a, u32(13)) ^ crypto_rotr32(a, u32(22))
        let maj = a & b ^ a & c ^ b & c
        let t2 = wrapping_add(s0, maj)
        h = g
        g = f
        f = e
        e = wrapping_add(d, t1)
        d = c
        c = b
        b = a
        a = wrapping_add(t1, t2)
        i = i + 1
    }
    store_word(state, i64(wrapping_add(u32(load_word(state)), a)))
    store_word(state + 8, i64(wrapping_add(u32(load_word(state + 8)), b)))
    store_word(state + 16, i64(wrapping_add(u32(load_word(state + 16)), c)))
    store_word(state + 24, i64(wrapping_add(u32(load_word(state + 24)), d)))
    store_word(state + 32, i64(wrapping_add(u32(load_word(state + 32)), e)))
    store_word(state + 40, i64(wrapping_add(u32(load_word(state + 40)), f)))
    store_word(state + 48, i64(wrapping_add(u32(load_word(state + 48)), g)))
    store_word(state + 56, i64(wrapping_add(u32(load_word(state + 56)), h)))
}

fn crypto_sha256_core(msg_p: i64, msg_n: i64, out_p: i64) {
    let iv_hex = raw_text("6a09e667bb67ae853c6ef372a54ff53a510e527f9b05688c1f83d9ab5be0cd19")
    let k_hex = raw_text("428a2f9871374491b5c0fbcfe9b5dba53956c25b59f111f1923f82a4ab1c5ed5d807aa9812835b01243185be550c7dc372be5d7480deb1fe9bdc06a7c19bf174e49b69c1efbe47860fc19dc6240ca1cc2de92c6f4a7484aa5cb0a9dc76f988da983e5152a831c66db00327c8bf597fc7c6e00bf3d5a7914706ca63511429296727b70a852e1b21384d2c6dfc53380d13650a7354766a0abb81c2c92e92722c85a2bfe8a1a81a664bc24b8b70c76c51a3d192e819d6990624f40e3585106aa07019a4c1161e376c082748774c34b0bcb5391c0cb34ed8aa4a5b9cca4f682e6ff3748f82ee78a5636f84c878148cc7020890befffaa4506cebbef9a3f7c67178f2")
    let state = heap(64)
    let k_tbl = heap(512)
    let w_tbl = heap(512)
    let blk = heap(64)
    let mut i = 0
    while i < 8 {
        store_word(state + i * 8, i64(crypto_hex_u32(iv_hex, i)))
        i = i + 1
    }
    i = 0
    while i < 64 {
        store_word(k_tbl + i * 8, i64(crypto_hex_u32(k_hex, i)))
        i = i + 1
    }
    let mut off = 0
    while off + 64 <= msg_n {
        crypto_sha256_compress(state, k_tbl, w_tbl, msg_p + off)
        off = off + 64
    }
    let rem = msg_n - off
    copy_bytes(blk, msg_p + off, rem)
    store_byte(blk + rem, 128)
    let mut pos = rem + 1
    if pos > 56 {
        while pos < 64 {
            store_byte(blk + pos, 0)
            pos = pos + 1
        }
        crypto_sha256_compress(state, k_tbl, w_tbl, blk)
        pos = 0
    }
    while pos < 56 {
        store_byte(blk + pos, 0)
        pos = pos + 1
    }
    let bits = msg_n * 8
    store_byte(blk + 56, bits >> 56 & 255)
    store_byte(blk + 57, bits >> 48 & 255)
    store_byte(blk + 58, bits >> 40 & 255)
    store_byte(blk + 59, bits >> 32 & 255)
    store_byte(blk + 60, bits >> 24 & 255)
    store_byte(blk + 61, bits >> 16 & 255)
    store_byte(blk + 62, bits >> 8 & 255)
    store_byte(blk + 63, bits & 255)
    crypto_sha256_compress(state, k_tbl, w_tbl, blk)
    i = 0
    while i < 8 {
        let w = load_word(state + i * 8)
        store_byte(out_p + i * 4, w >> 24 & 255)
        store_byte(out_p + i * 4 + 1, w >> 16 & 255)
        store_byte(out_p + i * 4 + 2, w >> 8 & 255)
        store_byte(out_p + i * 4 + 3, w & 255)
        i = i + 1
    }
}

fn crypto_hmac_sha256_core(kp: i64, kn: i64, mp: i64, mn: i64, out_p: i64) {
    let kblk = heap(64)
    let mut i = 0
    while i < 64 {
        store_byte(kblk + i, 0)
        i = i + 1
    }
    if kn > 64 {
        crypto_sha256_core(kp, kn, kblk)
    } else {
        copy_bytes(kblk, kp, kn)
    }
    let inner_buf = heap(64 + mn)
    let outer_buf = heap(96)
    i = 0
    while i < 64 {
        let kb = load_byte(kblk + i)
        store_byte(inner_buf + i, kb ^ 54)
        store_byte(outer_buf + i, kb ^ 92)
        i = i + 1
    }
    copy_bytes(inner_buf + 64, mp, mn)
    crypto_sha256_core(inner_buf, 64 + mn, outer_buf + 64)
    crypto_sha256_core(outer_buf, 96, out_p)
}

fn crypto_hex_encode_buf(p: i64, n: i64) -> i64 {
    if n <= 0 {
        return span(0, 0)
    }
    let digits = address(raw_text("0123456789abcdef"))
    let out = heap(n * 2)
    let mut i = 0
    while i < n {
        let b = load_byte(p + i)
        store_byte(out + i * 2, load_byte(digits + (b >> 4)))
        store_byte(out + i * 2 + 1, load_byte(digits + (b & 15)))
        i = i + 1
    }
    return span(out, n * 2)
}

fn rt_sha256_bytes(b: i64, shared: bool) -> i64 {
    let mut view = b
    if shared {
        view = list_view(b, 1)
    }
    let out = heap(32)
    crypto_sha256_core(address(view), length(view), out)
    let v = span(out, 32)
    if shared {
        return list_init(v, 1, heap(24))
    }
    return v
}

fn rt_sha256_hex(s: i64) -> i64 {
    let dig = heap(32)
    crypto_sha256_core(address(s), length(s), dig)
    return crypto_hex_encode_buf(dig, 32)
}

fn rt_hmac_sha256(k: i64, m: i64, shared: bool) -> i64 {
    let mut kv = k
    let mut mv = m
    if shared {
        kv = list_view(k, 1)
        mv = list_view(m, 1)
    }
    let out = heap(32)
    crypto_hmac_sha256_core(address(kv), length(kv), address(mv), length(mv), out)
    let v = span(out, 32)
    if shared {
        return list_init(v, 1, heap(24))
    }
    return v
}

fn rt_hmac_sha256_hex(k: i64, m: i64) -> i64 {
    let dig = heap(32)
    crypto_hmac_sha256_core(address(k), length(k), address(m), length(m), dig)
    return crypto_hex_encode_buf(dig, 32)
}

fn rt_const_time_eq(a: i64, b: i64) -> bool {
    let la = length(a)
    let lb = length(b)
    let pa = address(a)
    let pb = address(b)
    let mut diff = 0
    if la != lb {
        diff = 1
    }
    let n = min(la, lb)
    let mut i = 0
    while i < n {
        diff = diff | load_byte(pa + i) ^ load_byte(pb + i)
        i = i + 1
    }
    return diff == 0
}

fn rt_hex_encode(b: i64, shared: bool) -> i64 {
    let mut view = b
    if shared {
        view = list_view(b, 1)
    }
    return crypto_hex_encode_buf(address(view), length(view))
}

fn rt_hex_decode(s: i64, shared: bool) -> Result<i64, str> {
    let n = length(s)
    if n & 1 != 0 {
        return Err("invalid hex length")
    }
    let p = address(s)
    let out_len = n / 2
    let mut v = span(0, 0)
    if out_len > 0 {
        let out = heap(out_len)
        let mut i = 0
        while i < out_len {
            let hi = crypto_hex_val(load_byte(p + i * 2))
            let lo = crypto_hex_val(load_byte(p + i * 2 + 1))
            if hi < 0 or lo < 0 {
                return Err("invalid hex character")
            }
            store_byte(out + i, hi << 4 | lo)
            i = i + 1
        }
        v = span(out, out_len)
    }
    if shared {
        return Ok(list_init(v, 1, heap(24)))
    }
    return Ok(v)
}

fn crypto_b64_encode_buf(p: i64, n: i64, url_safe: bool) -> i64 {
    if n <= 0 {
        return span(0, 0)
    }
    let mut tbl = address(raw_text("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"))
    if url_safe {
        tbl = address(raw_text("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"))
    }
    let cap = (n + 2) / 3 * 4
    let out = heap(cap)
    let mut pos = 0
    let mut i = 0
    while i + 3 <= n {
        let v = load_byte(p + i) << 16 | load_byte(p + i + 1) << 8 | load_byte(p + i + 2)
        store_byte(out + pos, load_byte(tbl + (v >> 18 & 63)))
        store_byte(out + pos + 1, load_byte(tbl + (v >> 12 & 63)))
        store_byte(out + pos + 2, load_byte(tbl + (v >> 6 & 63)))
        store_byte(out + pos + 3, load_byte(tbl + (v & 63)))
        pos = pos + 4
        i = i + 3
    }
    let rem = n - i
    if rem == 1 {
        let v = load_byte(p + i) << 16
        store_byte(out + pos, load_byte(tbl + (v >> 18 & 63)))
        store_byte(out + pos + 1, load_byte(tbl + (v >> 12 & 63)))
        pos = pos + 2
        if not url_safe {
            store_byte(out + pos, 61)
            store_byte(out + pos + 1, 61)
            pos = pos + 2
        }
    } else if rem == 2 {
        let v = load_byte(p + i) << 16 | load_byte(p + i + 1) << 8
        store_byte(out + pos, load_byte(tbl + (v >> 18 & 63)))
        store_byte(out + pos + 1, load_byte(tbl + (v >> 12 & 63)))
        store_byte(out + pos + 2, load_byte(tbl + (v >> 6 & 63)))
        pos = pos + 3
        if not url_safe {
            store_byte(out + pos, 61)
            pos = pos + 1
        }
    }
    return span(out, pos)
}

fn rt_base64_encode(b: i64, shared: bool) -> i64 {
    let mut view = b
    if shared {
        view = list_view(b, 1)
    }
    return crypto_b64_encode_buf(address(view), length(view), false)
}

fn rt_base64url_encode(b: i64, shared: bool) -> i64 {
    let mut view = b
    if shared {
        view = list_view(b, 1)
    }
    return crypto_b64_encode_buf(address(view), length(view), true)
}

fn crypto_b64_val(c: i64, url_safe: bool) -> i64 {
    if c >= 65 and c <= 90 {
        return c - 65
    }
    if c >= 97 and c <= 122 {
        return c - 97 + 26
    }
    if c >= 48 and c <= 57 {
        return c - 48 + 52
    }
    if url_safe {
        if c == 45 {
            return 62
        }
        if c == 95 {
            return 63
        }
    } else {
        if c == 43 {
            return 62
        }
        if c == 47 {
            return 63
        }
    }
    return -1
}

fn rt_base64_decode(s: i64, shared: bool) -> Result<i64, str> {
    let n = length(s)
    if n == 0 {
        let v = span(0, 0)
        if shared {
            return Ok(list_init(v, 1, heap(24)))
        }
        return Ok(v)
    }
    if n & 3 != 0 {
        return Err("invalid base64 length")
    }
    let p = address(s)
    let out = heap(n / 4 * 3)
    let mut pos = 0
    let mut i = 0
    while i < n {
        let last = i + 4 == n
        let c0 = load_byte(p + i)
        let c1 = load_byte(p + i + 1)
        let c2 = load_byte(p + i + 2)
        let c3 = load_byte(p + i + 3)
        if c0 == 61 or c1 == 61 {
            return Err("invalid base64 padding")
        }
        let v0 = crypto_b64_val(c0, false)
        let v1 = crypto_b64_val(c1, false)
        if v0 < 0 or v1 < 0 {
            return Err("invalid base64 character")
        }
        if c2 == 61 {
            if not last or c3 != 61 or v1 & 15 != 0 {
                return Err("invalid base64 padding")
            }
            store_byte(out + pos, v0 << 2 | v1 >> 4)
            pos = pos + 1
        } else if c3 == 61 {
            if not last {
                return Err("invalid base64 padding")
            }
            let v2 = crypto_b64_val(c2, false)
            if v2 < 0 {
                return Err("invalid base64 character")
            }
            if v2 & 3 != 0 {
                return Err("invalid base64 padding")
            }
            store_byte(out + pos, v0 << 2 | v1 >> 4)
            store_byte(out + pos + 1, (v1 & 15) << 4 | v2 >> 2)
            pos = pos + 2
        } else {
            let v2 = crypto_b64_val(c2, false)
            let v3 = crypto_b64_val(c3, false)
            if v2 < 0 or v3 < 0 {
                return Err("invalid base64 character")
            }
            let w = v0 << 18 | v1 << 12 | v2 << 6 | v3
            store_byte(out + pos, w >> 16 & 255)
            store_byte(out + pos + 1, w >> 8 & 255)
            store_byte(out + pos + 2, w & 255)
            pos = pos + 3
        }
        i = i + 4
    }
    let v = span(out, pos)
    if shared {
        return Ok(list_init(v, 1, heap(24)))
    }
    return Ok(v)
}

fn rt_base64url_decode(s: i64, shared: bool) -> Result<i64, str> {
    let n = length(s)
    if n == 0 {
        let v = span(0, 0)
        if shared {
            return Ok(list_init(v, 1, heap(24)))
        }
        return Ok(v)
    }
    let rem = n & 3
    if rem == 1 {
        return Err("invalid base64url length")
    }
    let p = address(s)
    let out = heap(n * 3 / 4 + 1)
    let full = n - rem
    let mut pos = 0
    let mut i = 0
    while i < full {
        let v0 = crypto_b64_val(load_byte(p + i), true)
        let v1 = crypto_b64_val(load_byte(p + i + 1), true)
        let v2 = crypto_b64_val(load_byte(p + i + 2), true)
        let v3 = crypto_b64_val(load_byte(p + i + 3), true)
        if v0 < 0 or v1 < 0 or v2 < 0 or v3 < 0 {
            return Err("invalid base64url character")
        }
        let w = v0 << 18 | v1 << 12 | v2 << 6 | v3
        store_byte(out + pos, w >> 16 & 255)
        store_byte(out + pos + 1, w >> 8 & 255)
        store_byte(out + pos + 2, w & 255)
        pos = pos + 3
        i = i + 4
    }
    if rem == 2 {
        let v0 = crypto_b64_val(load_byte(p + full), true)
        let v1 = crypto_b64_val(load_byte(p + full + 1), true)
        if v0 < 0 or v1 < 0 {
            return Err("invalid base64url character")
        }
        if v1 & 15 != 0 {
            return Err("invalid base64url padding")
        }
        store_byte(out + pos, v0 << 2 | v1 >> 4)
        pos = pos + 1
    } else if rem == 3 {
        let v0 = crypto_b64_val(load_byte(p + full), true)
        let v1 = crypto_b64_val(load_byte(p + full + 1), true)
        let v2 = crypto_b64_val(load_byte(p + full + 2), true)
        if v0 < 0 or v1 < 0 or v2 < 0 {
            return Err("invalid base64url character")
        }
        if v2 & 3 != 0 {
            return Err("invalid base64url padding")
        }
        store_byte(out + pos, v0 << 2 | v1 >> 4)
        store_byte(out + pos + 1, (v1 & 15) << 4 | v2 >> 2)
        pos = pos + 2
    }
    let v = span(out, pos)
    if shared {
        return Ok(list_init(v, 1, heap(24)))
    }
    return Ok(v)
}

fn crypto_url_unreserved(c: i64) -> bool {
    if c >= 65 and c <= 90 {
        return true
    }
    if c >= 97 and c <= 122 {
        return true
    }
    if c >= 48 and c <= 57 {
        return true
    }
    return c == 45 or c == 46 or c == 95 or c == 126
}

fn rt_url_encode(s: i64) -> i64 {
    let n = length(s)
    if n == 0 {
        return span(0, 0)
    }
    let p = address(s)
    let digits = address(raw_text("0123456789ABCDEF"))
    let out = heap(n * 3)
    let mut pos = 0
    let mut i = 0
    while i < n {
        let b = load_byte(p + i)
        if crypto_url_unreserved(b) {
            store_byte(out + pos, b)
            pos = pos + 1
        } else {
            store_byte(out + pos, 37)
            store_byte(out + pos + 1, load_byte(digits + (b >> 4)))
            store_byte(out + pos + 2, load_byte(digits + (b & 15)))
            pos = pos + 3
        }
        i = i + 1
    }
    return span(out, pos)
}

fn rt_url_decode(s: i64) -> Result<i64, str> {
    let n = length(s)
    if n == 0 {
        return Ok(span(0, 0))
    }
    let p = address(s)
    let out = heap(n)
    let mut pos = 0
    let mut i = 0
    while i < n {
        let b = load_byte(p + i)
        if b == 37 {
            if i + 2 >= n {
                return Err("invalid percent encoding")
            }
            let hi = crypto_hex_val(load_byte(p + i + 1))
            let lo = crypto_hex_val(load_byte(p + i + 2))
            if hi < 0 or lo < 0 {
                return Err("invalid percent encoding")
            }
            store_byte(out + pos, hi << 4 | lo)
            pos = pos + 1
            i = i + 3
        } else {
            store_byte(out + pos, b)
            pos = pos + 1
            i = i + 1
        }
    }
    if not rt_valid_utf8(out, pos) {
        return Err("invalid utf-8")
    }
    return Ok(span(out, pos))
}

fn crypto_hex_u64(s: i64, idx: i64) -> u64 {
    let p = address(s) + idx * 16
    let mut v: u64 = 0
    let mut j = 0
    while j < 16 {
        v = v << u64(4) | u64(crypto_hex_val(load_byte(p + j)))
        j = j + 1
    }
    return v
}

fn crypto_rotr64(x: u64, n: u64) -> u64 {
    return x >> n | x << u64(64) - n
}

fn crypto_sha512_compress(state: i64, k_tbl: i64, w_tbl: i64, bp: i64) {
    let mut i = 0
    while i < 16 {
        let off = bp + i * 8
        let w = u64(load_byte(off)) << u64(56) | u64(load_byte(off + 1)) << u64(48) | u64(load_byte(off + 2)) << u64(40) | u64(load_byte(off + 3)) << u64(32) | u64(load_byte(off + 4)) << u64(24) | u64(load_byte(off + 5)) << u64(16) | u64(load_byte(off + 6)) << u64(8) | u64(load_byte(off + 7))
        store_word(w_tbl + i * 8, i64(w))
        i = i + 1
    }
    while i < 80 {
        let w15 = u64(load_word(w_tbl + (i - 15) * 8))
        let w2 = u64(load_word(w_tbl + (i - 2) * 8))
        let w16 = u64(load_word(w_tbl + (i - 16) * 8))
        let w7 = u64(load_word(w_tbl + (i - 7) * 8))
        let s0 = crypto_rotr64(w15, u64(1)) ^ crypto_rotr64(w15, u64(8)) ^ w15 >> u64(7)
        let s1 = crypto_rotr64(w2, u64(19)) ^ crypto_rotr64(w2, u64(61)) ^ w2 >> u64(6)
        let w = wrapping_add(wrapping_add(w16, s0), wrapping_add(w7, s1))
        store_word(w_tbl + i * 8, i64(w))
        i = i + 1
    }
    let mut a = u64(load_word(state))
    let mut b = u64(load_word(state + 8))
    let mut c = u64(load_word(state + 16))
    let mut d = u64(load_word(state + 24))
    let mut e = u64(load_word(state + 32))
    let mut f = u64(load_word(state + 40))
    let mut g = u64(load_word(state + 48))
    let mut h = u64(load_word(state + 56))
    let neg1: i64 = -1
    let mask = u64(neg1)
    i = 0
    while i < 80 {
        let s1 = crypto_rotr64(e, u64(14)) ^ crypto_rotr64(e, u64(18)) ^ crypto_rotr64(e, u64(41))
        let ch = e & f ^ (e ^ mask) & g
        let ki = u64(load_word(k_tbl + i * 8))
        let wi = u64(load_word(w_tbl + i * 8))
        let t1 = wrapping_add(wrapping_add(wrapping_add(h, s1), wrapping_add(ch, ki)), wi)
        let s0 = crypto_rotr64(a, u64(28)) ^ crypto_rotr64(a, u64(34)) ^ crypto_rotr64(a, u64(39))
        let maj = a & b ^ a & c ^ b & c
        let t2 = wrapping_add(s0, maj)
        h = g
        g = f
        f = e
        e = wrapping_add(d, t1)
        d = c
        c = b
        b = a
        a = wrapping_add(t1, t2)
        i = i + 1
    }
    store_word(state, i64(wrapping_add(u64(load_word(state)), a)))
    store_word(state + 8, i64(wrapping_add(u64(load_word(state + 8)), b)))
    store_word(state + 16, i64(wrapping_add(u64(load_word(state + 16)), c)))
    store_word(state + 24, i64(wrapping_add(u64(load_word(state + 24)), d)))
    store_word(state + 32, i64(wrapping_add(u64(load_word(state + 32)), e)))
    store_word(state + 40, i64(wrapping_add(u64(load_word(state + 40)), f)))
    store_word(state + 48, i64(wrapping_add(u64(load_word(state + 48)), g)))
    store_word(state + 56, i64(wrapping_add(u64(load_word(state + 56)), h)))
}

fn crypto_sha512_core(msg_p: i64, msg_n: i64, out_p: i64) {
    let iv_hex = raw_text("6a09e667f3bcc908bb67ae8584caa73b3c6ef372fe94f82ba54ff53a5f1d36f1510e527fade682d19b05688c2b3e6c1f1f83d9abfb41bd6b5be0cd19137e2179")
    let k0 = raw_text("428a2f98d728ae227137449123ef65cdb5c0fbcfec4d3b2fe9b5dba58189dbbc3956c25bf348b53859f111f1b605d019923f82a4af194f9bab1c5ed5da6d8118d807aa98a303024212835b0145706fbe243185be4ee4b28c550c7dc3d5ffb4e272be5d74f27b896f80deb1fe3b1696b19bdc06a725c71235c19bf174cf692694e49b69c19ef14ad2efbe4786384f25e30fc19dc68b8cd5b5240ca1cc77ac9c65")
    let k1 = raw_text("2de92c6f592b02754a7484aa6ea6e4835cb0a9dcbd41fbd476f988da831153b5983e5152ee66dfaba831c66d2db43210b00327c898fb213fbf597fc7beef0ee4c6e00bf33da88fc2d5a79147930aa72506ca6351e003826f142929670a0e6e7027b70a8546d22ffc2e1b21385c26c9264d2c6dfc5ac42aed53380d139d95b3df650a73548baf63de766a0abb3c77b2a881c2c92e47edaee692722c851482353b")
    let k2 = raw_text("a2bfe8a14cf10364a81a664bbc423001c24b8b70d0f89791c76c51a30654be30d192e819d6ef5218d69906245565a910f40e35855771202a106aa07032bbd1b819a4c116b8d2d0c81e376c085141ab532748774cdf8eeb9934b0bcb5e19b48a8391c0cb3c5c95a634ed8aa4ae3418acb5b9cca4f7763e373682e6ff3d6b2b8a3748f82ee5defb2fc78a5636f43172f6084c87814a1f0ab728cc702081a6439ec")
    let k3 = raw_text("90befffa23631e28a4506cebde82bde9bef9a3f7b2c67915c67178f2e372532bca273eceea26619cd186b8c721c0c207eada7dd6cde0eb1ef57d4f7fee6ed17806f067aa72176fba0a637dc5a2c898a6113f9804bef90dae1b710b35131c471b28db77f523047d8432caab7b40c724933c9ebe0a15c9bebc431d67c49c100d4c4cc5d4becb3e42b6597f299cfc657e2a5fcb6fab3ad6faec6c44198c4a475817")
    let state = heap(64)
    let k_tbl = heap(640)
    let w_tbl = heap(640)
    let blk = heap(128)
    let mut i = 0
    while i < 8 {
        store_word(state + i * 8, i64(crypto_hex_u64(iv_hex, i)))
        i = i + 1
    }
    i = 0
    while i < 20 {
        store_word(k_tbl + i * 8, i64(crypto_hex_u64(k0, i)))
        store_word(k_tbl + (i + 20) * 8, i64(crypto_hex_u64(k1, i)))
        store_word(k_tbl + (i + 40) * 8, i64(crypto_hex_u64(k2, i)))
        store_word(k_tbl + (i + 60) * 8, i64(crypto_hex_u64(k3, i)))
        i = i + 1
    }
    let mut off = 0
    while off + 128 <= msg_n {
        crypto_sha512_compress(state, k_tbl, w_tbl, msg_p + off)
        off = off + 128
    }
    let rem = msg_n - off
    copy_bytes(blk, msg_p + off, rem)
    store_byte(blk + rem, 128)
    let mut pos = rem + 1
    if pos > 112 {
        while pos < 128 {
            store_byte(blk + pos, 0)
            pos = pos + 1
        }
        crypto_sha512_compress(state, k_tbl, w_tbl, blk)
        pos = 0
    }
    while pos < 120 {
        store_byte(blk + pos, 0)
        pos = pos + 1
    }
    let bits = u64(msg_n) * u64(8)
    store_byte(blk + 120, i64(bits >> u64(56) & u64(255)))
    store_byte(blk + 121, i64(bits >> u64(48) & u64(255)))
    store_byte(blk + 122, i64(bits >> u64(40) & u64(255)))
    store_byte(blk + 123, i64(bits >> u64(32) & u64(255)))
    store_byte(blk + 124, i64(bits >> u64(24) & u64(255)))
    store_byte(blk + 125, i64(bits >> u64(16) & u64(255)))
    store_byte(blk + 126, i64(bits >> u64(8) & u64(255)))
    store_byte(blk + 127, i64(bits & u64(255)))
    crypto_sha512_compress(state, k_tbl, w_tbl, blk)
    i = 0
    while i < 8 {
        let w = u64(load_word(state + i * 8))
        store_byte(out_p + i * 8, i64(w >> u64(56) & u64(255)))
        store_byte(out_p + i * 8 + 1, i64(w >> u64(48) & u64(255)))
        store_byte(out_p + i * 8 + 2, i64(w >> u64(40) & u64(255)))
        store_byte(out_p + i * 8 + 3, i64(w >> u64(32) & u64(255)))
        store_byte(out_p + i * 8 + 4, i64(w >> u64(24) & u64(255)))
        store_byte(out_p + i * 8 + 5, i64(w >> u64(16) & u64(255)))
        store_byte(out_p + i * 8 + 6, i64(w >> u64(8) & u64(255)))
        store_byte(out_p + i * 8 + 7, i64(w & u64(255)))
        i = i + 1
    }
}

fn ed_load_gf_hex(dst: i64, hex: i64) {
    let p = address(hex)
    let mut i = 0
    while i < 16 {
        let off = p + i * 4
        let v = crypto_hex_val(load_byte(off)) << 12 | crypto_hex_val(load_byte(off + 1)) << 8 | crypto_hex_val(load_byte(off + 2)) << 4 | crypto_hex_val(load_byte(off + 3))
        store_word(dst + i * 8, v)
        i = i + 1
    }
}

fn ed_load_l(dst: i64) {
    let hex = raw_text("edd3f55c1a631258d69cf7a2def9de1400000000000000000000000000000010")
    let p = address(hex)
    let mut i = 0
    while i < 32 {
        let hi = crypto_hex_val(load_byte(p + i * 2))
        let lo = crypto_hex_val(load_byte(p + i * 2 + 1))
        store_byte(dst + i, hi << 4 | lo)
        i = i + 1
    }
}

fn ed_gf_zero(o: i64) {
    let mut i = 0
    while i < 16 {
        store_word(o + i * 8, 0)
        i = i + 1
    }
}

fn ed_gf_one(o: i64) {
    store_word(o, 1)
    let mut i = 1
    while i < 16 {
        store_word(o + i * 8, 0)
        i = i + 1
    }
}

fn ed_gf_copy(dst: i64, src: i64) {
    copy_bytes(dst, src, 128)
}

fn ed_car25519(o: i64) {
    let mut i = 0
    while i < 16 {
        let v = load_word(o + i * 8) + 65536
        let c = v >> 16
        let next_idx = if i < 15 { i + 1 } else { 0 }
        let mult = if i == 15 { 38 } else { 1 }
        let nv = load_word(o + next_idx * 8) + (c - 1) * mult
        store_word(o + next_idx * 8, nv)
        store_word(o + i * 8, v - c * 65536)
        i = i + 1
    }
}

fn ed_sel25519(p: i64, q: i64, b: i64) {
    let neg1: i64 = -1
    let c = b - 1 ^ neg1
    let mut i = 0
    while i < 16 {
        let pv = load_word(p + i * 8)
        let qv = load_word(q + i * 8)
        let t = c & (pv ^ qv)
        store_word(p + i * 8, pv ^ t)
        store_word(q + i * 8, qv ^ t)
        i = i + 1
    }
}

fn ed_gf_add(o: i64, a: i64, b: i64) {
    let mut i = 0
    while i < 16 {
        store_word(o + i * 8, load_word(a + i * 8) + load_word(b + i * 8))
        i = i + 1
    }
}

fn ed_gf_sub(o: i64, a: i64, b: i64) {
    let mut i = 0
    while i < 16 {
        store_word(o + i * 8, load_word(a + i * 8) - load_word(b + i * 8))
        i = i + 1
    }
}

fn ed_gf_mul(o: i64, a: i64, b: i64, tbuf: i64) {
    let mut i = 0
    while i < 31 {
        store_word(tbuf + i * 8, 0)
        i = i + 1
    }
    i = 0
    while i < 16 {
        let ai = load_word(a + i * 8)
        let mut j = 0
        while j < 16 {
            let idx = (i + j) * 8
            store_word(tbuf + idx, load_word(tbuf + idx) + ai * load_word(b + j * 8))
            j = j + 1
        }
        i = i + 1
    }
    i = 0
    while i < 15 {
        store_word(tbuf + i * 8, load_word(tbuf + i * 8) + 38 * load_word(tbuf + (i + 16) * 8))
        i = i + 1
    }
    i = 0
    while i < 16 {
        store_word(o + i * 8, load_word(tbuf + i * 8))
        i = i + 1
    }
    ed_car25519(o)
    ed_car25519(o)
}

fn ed_gf_sq(o: i64, a: i64, tbuf: i64) {
    ed_gf_mul(o, a, a, tbuf)
}

fn ed_gf_inv(o: i64, inp: i64, tbuf: i64, tmp: i64) {
    ed_gf_copy(tmp, inp)
    let mut a = 253
    while a >= 0 {
        ed_gf_sq(tmp, tmp, tbuf)
        if a != 2 and a != 4 {
            ed_gf_mul(tmp, tmp, inp, tbuf)
        }
        a = a - 1
    }
    ed_gf_copy(o, tmp)
}

fn ed_pow2523(o: i64, inp: i64, tbuf: i64, tmp: i64) {
    ed_gf_copy(tmp, inp)
    let mut a = 250
    while a >= 0 {
        ed_gf_sq(tmp, tmp, tbuf)
        if a != 1 {
            ed_gf_mul(tmp, tmp, inp, tbuf)
        }
        a = a - 1
    }
    ed_gf_copy(o, tmp)
}

fn ed_pack25519(o: i64, n: i64, t: i64, m: i64) {
    ed_gf_copy(t, n)
    ed_car25519(t)
    ed_car25519(t)
    ed_car25519(t)
    let mut j = 0
    while j < 2 {
        store_word(m, load_word(t) - 65517)
        let mut i = 1
        while i < 15 {
            let prev = load_word(m + (i - 1) * 8)
            store_word(m + i * 8, load_word(t + i * 8) - 65535 - (prev >> 16 & 1))
            store_word(m + (i - 1) * 8, prev & 65535)
            i = i + 1
        }
        let prev14 = load_word(m + 14 * 8)
        let m15 = load_word(t + 15 * 8) - 32767 - (prev14 >> 16 & 1)
        store_word(m + 15 * 8, m15)
        let b = m15 >> 16 & 1
        store_word(m + 14 * 8, prev14 & 65535)
        ed_sel25519(t, m, 1 - b)
        j = j + 1
    }
    let mut i = 0
    while i < 16 {
        let v = load_word(t + i * 8)
        store_byte(o + 2 * i, v & 255)
        store_byte(o + 2 * i + 1, v >> 8 & 255)
        i = i + 1
    }
}

fn ed_unpack25519(o: i64, n: i64) {
    let mut i = 0
    while i < 16 {
        store_word(o + i * 8, load_byte(n + 2 * i) + load_byte(n + 2 * i + 1) * 256)
        i = i + 1
    }
    store_word(o + 15 * 8, load_word(o + 15 * 8) & 32767)
}

fn ed_bytes_eq32(a: i64, b: i64) -> bool {
    let mut i = 0
    while i < 32 {
        if load_byte(a + i) != load_byte(b + i) {
            return false
        }
        i = i + 1
    }
    return true
}

fn ed_pt_add(p: i64, q: i64, d2: i64, scr: i64) {
    let a = scr
    let b = scr + 128
    let c = scr + 256
    let d = scr + 384
    let t = scr + 512
    let e = scr + 640
    let f = scr + 768
    let g = scr + 896
    let h = scr + 1024
    let tbuf = scr + 1152
    ed_gf_sub(a, p + 128, p)
    ed_gf_sub(t, q + 128, q)
    ed_gf_mul(a, a, t, tbuf)
    ed_gf_add(b, p, p + 128)
    ed_gf_add(t, q, q + 128)
    ed_gf_mul(b, b, t, tbuf)
    ed_gf_mul(c, p + 384, q + 384, tbuf)
    ed_gf_mul(c, c, d2, tbuf)
    ed_gf_mul(d, p + 256, q + 256, tbuf)
    ed_gf_add(d, d, d)
    ed_gf_sub(e, b, a)
    ed_gf_sub(f, d, c)
    ed_gf_add(g, d, c)
    ed_gf_add(h, b, a)
    ed_gf_mul(p, e, f, tbuf)
    ed_gf_mul(p + 128, h, g, tbuf)
    ed_gf_mul(p + 256, g, f, tbuf)
    ed_gf_mul(p + 384, e, h, tbuf)
}

fn ed_pt_cswap(p: i64, q: i64, b: i64) {
    ed_sel25519(p, q, b)
    ed_sel25519(p + 128, q + 128, b)
    ed_sel25519(p + 256, q + 256, b)
    ed_sel25519(p + 384, q + 384, b)
}

fn ed_scalarmult(p: i64, q_in: i64, s: i64, d2: i64, q_work: i64, scr: i64) {
    copy_bytes(q_work, q_in, 512)
    ed_gf_zero(p)
    ed_gf_one(p + 128)
    ed_gf_one(p + 256)
    ed_gf_zero(p + 384)
    let mut i = 255
    while i >= 0 {
        let b = load_byte(s + (i >> 3)) >> (i & 7) & 1
        ed_pt_cswap(p, q_work, b)
        ed_pt_add(q_work, p, d2, scr)
        ed_pt_add(p, p, d2, scr)
        ed_pt_cswap(p, q_work, b)
        i = i - 1
    }
}

fn ed_scalarbase(p: i64, s: i64, bx: i64, by: i64, d2: i64, q_tmp: i64, q_work: i64, scr: i64) {
    ed_gf_copy(q_tmp, bx)
    ed_gf_copy(q_tmp + 128, by)
    ed_gf_one(q_tmp + 256)
    ed_gf_mul(q_tmp + 384, bx, by, scr + 1152)
    ed_scalarmult(p, q_tmp, s, d2, q_work, scr)
}

fn ed_pack_point(r: i64, p: i64, scr: i64) {
    let zi = scr
    let tx = scr + 128
    let ty = scr + 256
    let tmp = scr + 384
    let m = scr + 512
    let pb = scr + 640
    let tbuf = scr + 1152
    ed_gf_inv(zi, p + 256, tbuf, tmp)
    ed_gf_mul(tx, p, zi, tbuf)
    ed_gf_mul(ty, p + 128, zi, tbuf)
    ed_pack25519(r, ty, tmp, m)
    ed_pack25519(pb, tx, tmp, m)
    let par = load_byte(pb) & 1
    store_byte(r + 31, load_byte(r + 31) ^ par << 7)
}

fn ed_canonical_fe(s: i64) -> bool {
    if load_byte(s + 31) & 127 != 127 {
        return true
    }
    let mut i = 1
    while i < 31 {
        if load_byte(s + i) != 255 {
            return true
        }
        i = i + 1
    }
    return load_byte(s) < 237
}

fn ed_canonical_scalar(s: i64, l_tbl: i64) -> bool {
    let mut i = 31
    while i >= 0 {
        let sb = load_byte(s + i)
        let lb = load_byte(l_tbl + i)
        if sb < lb {
            return true
        }
        if sb > lb {
            return false
        }
        i = i - 1
    }
    return false
}

fn ed_unpack_point(r: i64, s: i64, d_gf: i64, i_gf: i64, scr: i64) -> bool {
    if not ed_canonical_fe(s) {
        return false
    }
    let y = r + 128
    let y2 = scr
    let u = scr + 128
    let v = scr + 256
    let v2 = scr + 384
    let v3 = scr + 512
    let v4 = scr + 640
    let v7 = scr + 768
    let x = scr + 896
    let chk = scr + 1024
    let tbuf = scr + 1152
    let gf1 = scr + 1408
    let tmp = scr + 1536
    let m = scr + 1664
    let b1 = scr + 1792
    let b2 = scr + 1824
    ed_gf_one(gf1)
    ed_unpack25519(y, s)
    let sign = load_byte(s + 31) >> 7 & 1
    ed_gf_sq(y2, y, tbuf)
    ed_gf_sub(u, y2, gf1)
    ed_gf_mul(v, y2, d_gf, tbuf)
    ed_gf_add(v, v, gf1)
    ed_gf_sq(v2, v, tbuf)
    ed_gf_mul(v3, v2, v, tbuf)
    ed_gf_sq(v4, v2, tbuf)
    ed_gf_mul(v7, v4, v3, tbuf)
    ed_gf_mul(x, u, v7, tbuf)
    ed_pow2523(x, x, tbuf, tmp)
    ed_gf_mul(x, x, v3, tbuf)
    ed_gf_mul(x, x, u, tbuf)
    ed_gf_sq(chk, x, tbuf)
    ed_gf_mul(chk, chk, v, tbuf)
    ed_pack25519(b1, chk, tmp, m)
    ed_pack25519(b2, u, tmp, m)
    if not ed_bytes_eq32(b1, b2) {
        ed_gf_mul(x, x, i_gf, tbuf)
        ed_gf_sq(chk, x, tbuf)
        ed_gf_mul(chk, chk, v, tbuf)
        ed_pack25519(b1, chk, tmp, m)
        if not ed_bytes_eq32(b1, b2) {
            return false
        }
    }
    ed_pack25519(b1, x, tmp, m)
    let mut is_zero = true
    let mut idx = 0
    while idx < 32 {
        if load_byte(b1 + idx) != 0 {
            is_zero = false
        }
        idx = idx + 1
    }
    if sign == 1 and is_zero {
        return false
    }
    if load_byte(b1) & 1 != sign {
        ed_gf_zero(tmp)
        ed_gf_sub(x, tmp, x)
    }
    ed_gf_copy(r, x)
    ed_gf_one(r + 256)
    ed_gf_mul(r + 384, x, y, tbuf)
    return true
}

fn ed_mod_l(r: i64, x: i64, l_tbl: i64) {
    let mut i = 63
    while i >= 32 {
        let mut carry = 0
        let xi = load_word(x + i * 8)
        let mut j = i - 32
        while j < i - 12 {
            let v = load_word(x + j * 8) + carry - 16 * xi * load_byte(l_tbl + j - (i - 32))
            carry = v + 128 >> 8
            store_word(x + j * 8, v - carry * 256)
            j = j + 1
        }
        store_word(x + (i - 12) * 8, load_word(x + (i - 12) * 8) + carry)
        store_word(x + i * 8, 0)
        i = i - 1
    }
    let mut carry = 0
    let top = load_word(x + 31 * 8) >> 4
    let mut j = 0
    while j < 32 {
        let v = load_word(x + j * 8) + carry - top * load_byte(l_tbl + j)
        carry = v >> 8
        store_word(x + j * 8, v & 255)
        j = j + 1
    }
    j = 0
    while j < 32 {
        store_word(x + j * 8, load_word(x + j * 8) - carry * load_byte(l_tbl + j))
        j = j + 1
    }
    i = 0
    while i < 32 {
        let v = load_word(x + i * 8)
        store_word(x + (i + 1) * 8, load_word(x + (i + 1) * 8) + (v >> 8))
        store_byte(r + i, v & 255)
        i = i + 1
    }
    while not ed_canonical_scalar(r, l_tbl) {
        let mut borrow = 0
        i = 0
        while i < 32 {
            let v = load_byte(r + i) - load_byte(l_tbl + i) - borrow
            if v < 0 {
                store_byte(r + i, v + 256)
                borrow = 1
            } else {
                store_byte(r + i, v)
                borrow = 0
            }
            i = i + 1
        }
    }
}

fn ed_reduce64(r: i64, h: i64, l_tbl: i64, x: i64) {
    let mut i = 0
    while i < 64 {
        store_word(x + i * 8, load_byte(h + i))
        i = i + 1
    }
    ed_mod_l(r, x, l_tbl)
}

fn rt_ed25519_public_key(seed: i64, shared: bool) -> Result<i64, str> {
    let mut sv = seed
    if shared {
        sv = list_view(seed, 1)
    }
    if length(sv) != 32 {
        return Err("invalid ed25519 seed length")
    }
    let h = heap(64)
    crypto_sha512_core(address(sv), 32, h)
    store_byte(h, load_byte(h) & 248)
    store_byte(h + 31, load_byte(h + 31) & 127 | 64)
    let bx = heap(128)
    let by = heap(128)
    let d2 = heap(128)
    ed_load_gf_hex(bx, raw_text("d51a8f252d60c956a7b29525c760692cdc5cfdd6e231c0a453fecd6e36d32169"))
    ed_load_gf_hex(by, raw_text("6658666666666666666666666666666666666666666666666666666666666666"))
    ed_load_gf_hex(d2, raw_text("f15926b29b94ebd6b1568283149a00e0d130eef380f2198efce756dfd9dc2406"))
    let p = heap(512)
    let q_tmp = heap(512)
    let q_work = heap(512)
    let scr = heap(2048)
    ed_scalarbase(p, h, bx, by, d2, q_tmp, q_work, scr)
    let out = heap(32)
    ed_pack_point(out, p, scr)
    let v = span(out, 32)
    if shared {
        return Ok(list_init(v, 1, heap(24)))
    }
    return Ok(v)
}

fn rt_ed25519_sign(seed: i64, msg: i64, shared: bool) -> Result<i64, str> {
    let mut sv = seed
    let mut mv = msg
    if shared {
        sv = list_view(seed, 1)
        mv = list_view(msg, 1)
    }
    if length(sv) != 32 {
        return Err("invalid ed25519 seed length")
    }
    let mp = address(mv)
    let mn = length(mv)
    let h = heap(64)
    crypto_sha512_core(address(sv), 32, h)
    store_byte(h, load_byte(h) & 248)
    store_byte(h + 31, load_byte(h + 31) & 127 | 64)
    let bx = heap(128)
    let by = heap(128)
    let d2 = heap(128)
    let l_tbl = heap(32)
    ed_load_gf_hex(bx, raw_text("d51a8f252d60c956a7b29525c760692cdc5cfdd6e231c0a453fecd6e36d32169"))
    ed_load_gf_hex(by, raw_text("6658666666666666666666666666666666666666666666666666666666666666"))
    ed_load_gf_hex(d2, raw_text("f15926b29b94ebd6b1568283149a00e0d130eef380f2198efce756dfd9dc2406"))
    ed_load_l(l_tbl)
    let p = heap(512)
    let q_tmp = heap(512)
    let q_work = heap(512)
    let scr = heap(2048)
    let pk = heap(32)
    ed_scalarbase(p, h, bx, by, d2, q_tmp, q_work, scr)
    ed_pack_point(pk, p, scr)
    let r_in = heap(32 + mn)
    copy_bytes(r_in, h + 32, 32)
    copy_bytes(r_in + 32, mp, mn)
    let r_hash = heap(64)
    let r_sc = heap(32)
    let x = heap(520)
    crypto_sha512_core(r_in, 32 + mn, r_hash)
    ed_reduce64(r_sc, r_hash, l_tbl, x)
    let out = heap(64)
    ed_scalarbase(p, r_sc, bx, by, d2, q_tmp, q_work, scr)
    ed_pack_point(out, p, scr)
    let k_in = heap(64 + mn)
    copy_bytes(k_in, out, 32)
    copy_bytes(k_in + 32, pk, 32)
    copy_bytes(k_in + 64, mp, mn)
    let k_hash = heap(64)
    let k_sc = heap(32)
    crypto_sha512_core(k_in, 64 + mn, k_hash)
    ed_reduce64(k_sc, k_hash, l_tbl, x)
    let mut i = 0
    while i < 64 {
        store_word(x + i * 8, 0)
        i = i + 1
    }
    i = 0
    while i < 32 {
        store_word(x + i * 8, load_byte(r_sc + i))
        i = i + 1
    }
    i = 0
    while i < 32 {
        let ki = load_byte(k_sc + i)
        let mut j = 0
        while j < 32 {
            let idx = (i + j) * 8
            store_word(x + idx, load_word(x + idx) + ki * load_byte(h + j))
            j = j + 1
        }
        i = i + 1
    }
    ed_mod_l(out + 32, x, l_tbl)
    let v = span(out, 64)
    if shared {
        return Ok(list_init(v, 1, heap(24)))
    }
    return Ok(v)
}

fn ed_mul_by_cofactor(p: i64, d2: i64, scr: i64) {
    ed_pt_add(p, p, d2, scr)
    ed_pt_add(p, p, d2, scr)
    ed_pt_add(p, p, d2, scr)
}

fn ed_is_identity(p: i64, scr: i64) -> bool {
    let encoded = scr
    ed_pack_point(encoded, p, scr + 32)
    if load_byte(encoded) != 1 {
        return false
    }
    let mut i = 1
    while i < 32 {
        if load_byte(encoded + i) != 0 {
            return false
        }
        i = i + 1
    }
    return true
}

fn rt_ed25519_verify(pk: i64, msg: i64, sig: i64, shared: bool) -> bool {
    let mut pv = pk
    let mut mv = msg
    let mut sv = sig
    if shared {
        pv = list_view(pk, 1)
        mv = list_view(msg, 1)
        sv = list_view(sig, 1)
    }
    if length(pv) != 32 or length(sv) != 64 {
        return false
    }
    let pp = address(pv)
    let mp = address(mv)
    let mn = length(mv)
    let sp = address(sv)
    let l_tbl = heap(32)
    ed_load_l(l_tbl)
    if not ed_canonical_scalar(sp + 32, l_tbl) {
        return false
    }
    let d_gf = heap(128)
    let d2 = heap(128)
    let bx = heap(128)
    let by = heap(128)
    let i_gf = heap(128)
    ed_load_gf_hex(d_gf, raw_text("78a313594dca75ebd8ab41410a4d0070e898777940798cc7fe732b6f6cee5203"))
    ed_load_gf_hex(d2, raw_text("f15926b29b94ebd6b1568283149a00e0d130eef380f2198efce756dfd9dc2406"))
    ed_load_gf_hex(bx, raw_text("d51a8f252d60c956a7b29525c760692cdc5cfdd6e231c0a453fecd6e36d32169"))
    ed_load_gf_hex(by, raw_text("6658666666666666666666666666666666666666666666666666666666666666"))
    ed_load_gf_hex(i_gf, raw_text("a0b04a0e1b27c4eee478ad2f18062f43d7a73dfb00992b4ddf0b4fc124802b83"))
    let scr = heap(2048)
    let a_pt = heap(512)
    let r_pt = heap(512)
    if not ed_unpack_point(a_pt, pp, d_gf, i_gf, scr) {
        return false
    }
    ed_mul_by_cofactor(a_pt, d2, scr)
    if ed_is_identity(a_pt, scr) {
        return false
    }
    if not ed_unpack_point(r_pt, sp, d_gf, i_gf, scr) {
        return false
    }
    let k_in = heap(64 + mn)
    copy_bytes(k_in, sp, 32)
    copy_bytes(k_in + 32, pp, 32)
    copy_bytes(k_in + 64, mp, mn)
    let k_hash = heap(64)
    let k_sc = heap(32)
    let x = heap(520)
    crypto_sha512_core(k_in, 64 + mn, k_hash)
    ed_reduce64(k_sc, k_hash, l_tbl, x)
    let lhs = heap(512)
    let ka = heap(512)
    let q_tmp = heap(512)
    let q_work = heap(512)
    ed_scalarbase(lhs, sp + 32, bx, by, d2, q_tmp, q_work, scr)
    ed_scalarmult(ka, a_pt, k_sc, d2, q_work, scr)
    ed_mul_by_cofactor(lhs, d2, scr)
    ed_mul_by_cofactor(r_pt, d2, scr)
    ed_pt_add(r_pt, ka, d2, scr)
    let lhs_enc = heap(32)
    let rhs_enc = heap(32)
    ed_pack_point(lhs_enc, lhs, scr)
    ed_pack_point(rhs_enc, r_pt, scr)
    return ed_bytes_eq32(lhs_enc, rhs_enc)
}
