enum UuidError {
    BadLength(i64)
    BadHyphen(i64)
    BadHex(i64)
    BadVersion(i64)
    BadVariant(i64)
}

struct Uuid {
    ms: i64
    rand_a: i64
    rand_b: i64
}

priv fn hex_digit(v: i64) -> str {
    let table = "0123456789abcdef"
    if v < 0 or v > 15 {
        return "?"
    }
    return table.slice(v, v + 1)
}

priv fn hex_value(c: i64) -> i64 {
    if c >= 48 and c <= 57 {
        return c - 48
    }
    if c >= 97 and c <= 102 {
        return c - 87
    }
    if c >= 65 and c <= 70 {
        return c - 55
    }
    return -1
}

priv fn nibbles_from(s: str) -> Result<[i64], UuidError> {
    let mut out: [i64] = []
    for i in 0..s.len() {
        let v = hex_value(s.byte_at(i))
        if v < 0 {
            return Err(UuidError.BadHex(i))
        }
        out.push(v)
    }
    return Ok(out)
}

priv fn group_hex(s: str) -> Result<i64, UuidError> {
    let digits = nibbles_from(s)?
    let mut acc: i64 = 0
    for d in digits {
        acc = acc * 16 + d
    }
    return Ok(acc)
}

priv fn push_hex(sb: StrBuf, value: i64, digits: i64) {
    let mut shift = (digits - 1) * 4
    while shift >= 0 {
        sb.push(hex_digit(value >> shift & 15))
        shift -= 4
    }
}

fn to_string(u: Uuid) -> str {
    let sb = StrBuf.new(36)
    push_hex(sb, u.ms >> 16, 8)
    sb.push("-")
    push_hex(sb, u.ms & 65535, 4)
    sb.push("-")
    push_hex(sb, 28672 | u.rand_a, 4)
    sb.push("-")
    push_hex(sb, 32768 | u.rand_b >> 48 & 16383, 4)
    sb.push("-")
    push_hex(sb, u.rand_b & 281474976710655, 12)
    return sb.to_str()
}

fn v7(ms: i64, rand_a: i64, rand_b: i64) -> Uuid {
    requires ms >= 0
    requires ms <= 281474976710655
    requires rand_a >= 0
    requires rand_a <= 4095
    requires rand_b >= 0
    requires rand_b <= 4611686018427387903
    ensures result.ms == ms
    ensures result.rand_a == rand_a
    ensures result.rand_b == rand_b
    return Uuid(ms: ms, rand_a: rand_a, rand_b: rand_b)
}

fn from_bytes(bytes: [u8]) -> Result<Uuid, UuidError> {
    if bytes.len() != 16 {
        return Err(UuidError.BadLength(bytes.len()))
    }
    let version = i64(bytes[6]) >> 4
    if version != 7 {
        return Err(UuidError.BadVersion(version))
    }
    let variant_byte = i64(bytes[8])
    if variant_byte >> 6 != 2 {
        return Err(UuidError.BadVariant(variant_byte >> 4))
    }
    let mut ms: i64 = 0
    for i in 0..6 {
        ms = ms * 256 + i64(bytes[i])
    }
    let rand_a = (i64(bytes[6]) & 15) * 256 + i64(bytes[7])
    let mut rand_b: i64 = variant_byte & 63
    for i in 9..16 {
        rand_b = rand_b * 256 + i64(bytes[i])
    }
    return Ok(Uuid(ms: ms, rand_a: rand_a, rand_b: rand_b))
}

fn to_bytes(u: Uuid) -> [u8] {
    let mut out: [u8] = []
    let mut shift = 40
    while shift >= 0 {
        out.push(u8(u.ms >> shift & 255))
        shift -= 8
    }
    out.push(u8(112 | u.rand_a >> 8 & 15))
    out.push(u8(u.rand_a & 255))
    out.push(u8(128 | u.rand_b >> 56 & 63))
    let mut k = 48
    while k >= 0 {
        out.push(u8(u.rand_b >> k & 255))
        k -= 8
    }
    return out
}

fn parse(text: str) -> Result<Uuid, UuidError> {
    let t = text.trim()
    if t.len() != 36 {
        return Err(UuidError.BadLength(t.len()))
    }
    for at in 0..36 {
        if at == 8 or at == 13 or at == 18 or at == 23 {
            if t.byte_at(at) != 45 {
                return Err(UuidError.BadHyphen(at))
            }
        } else if hex_value(t.byte_at(at)) < 0 {
            return Err(UuidError.BadHex(at))
        }
    }
    let version = hex_value(t.byte_at(14))
    if version != 7 {
        return Err(UuidError.BadVersion(version))
    }
    let variant = hex_value(t.byte_at(19))
    if variant < 8 or variant > 11 {
        return Err(UuidError.BadVariant(variant))
    }
    let ms = group_hex(t.slice(0, 8))? * 65536 + group_hex(t.slice(9, 13))?
    let rand_a = group_hex(t.slice(15, 18))?
    let high = group_hex(t.slice(19, 23))?
    let rand_b = (high & 16383) * 281474976710656 + group_hex(t.slice(24, 36))?
    return Ok(Uuid(ms: ms, rand_a: rand_a, rand_b: rand_b))
}

fn validate(text: str) -> bool {
    match parse(text) {
        Ok(u) {
            return true
        }
        Err(e) {
            return false
        }
    }
}

fn version(u: Uuid) -> i64 {
    return 7
}

fn variant(u: Uuid) -> i64 {
    return 2
}

fn nil() -> Uuid {
    return Uuid(ms: 0, rand_a: 0, rand_b: 0)
}

fn same(a: Uuid, b: Uuid) -> bool {
    return a.ms == b.ms and a.rand_a == b.rand_a and a.rand_b == b.rand_b
}

fn compare(a: Uuid, b: Uuid) -> i64 {
    if a.ms != b.ms {
        return a.ms - b.ms
    }
    if a.rand_a != b.rand_a {
        return a.rand_a - b.rand_a
    }
    return a.rand_b - b.rand_b
}

fn monotonic_next(prev: Uuid, ms: i64, rand_b: i64) -> Uuid {
    requires ms >= prev.ms
    requires prev.rand_a >= 0
    requires prev.rand_a <= 4095
    requires prev.rand_b >= 0
    requires prev.rand_b < 4611686018427387903
    requires rand_b >= 0
    requires rand_b <= 4611686018427387903
    ensures result.ms >= prev.ms
    ensures result.rand_b >= 0
    ensures result.rand_b <= 4611686018427387903
    if ms > prev.ms {
        return Uuid(ms: ms, rand_a: 0, rand_b: rand_b)
    }
    if prev.rand_a < 4095 {
        return Uuid(ms: ms, rand_a: prev.rand_a + 1, rand_b: rand_b)
    }
    return Uuid(ms: ms, rand_a: 4095, rand_b: prev.rand_b + 1)
}
