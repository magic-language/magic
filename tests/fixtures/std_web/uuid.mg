import std/uuid

test "uuidv7 text carries version and variant bits" {
    let u = uuid.v7(1700000000123, 1, 123456789)
    let text = uuid.to_string(u)
    assert text.len() == 36
    assert text.slice(8, 9) == "-"
    assert text.slice(13, 14) == "-"
    assert text.slice(18, 19) == "-"
    assert text.slice(23, 24) == "-"
    assert text.slice(14, 15) == "7"
    assert text.slice(19, 20) == "8"
    assert uuid.version(u) == 7
    assert uuid.variant(u) == 2
    assert text == "018bcfe5-687b-7001-8000-0000075bcd15"
}

test "uuidv7 round trips through text and bytes" {
    let u = uuid.v7(1700000000123, 7, 987654321)
    let text = uuid.to_string(u)
    let parsed = uuid.parse(text)?
    assert uuid.same(parsed, u)
    assert uuid.compare(parsed, u) == 0
    let bytes = uuid.to_bytes(u)
    assert bytes.len() == 16
    assert bytes[6] == 112 or bytes[6] == 119
    assert bytes[8] >= 128 and bytes[8] <= 191
    let from_bytes = uuid.from_bytes(bytes)?
    assert uuid.same(from_bytes, u)
    assert uuid.to_string(from_bytes) == text
}

test "uuidv7 embeds the millisecond timestamp" {
    let u = uuid.v7(1700000000123, 0, 0)
    assert u.ms == 1700000000123
    let bytes = uuid.to_bytes(u)
    let mut rebuilt: i64 = 0
    for i in 0..6 {
        rebuilt = rebuilt * 256 + i64(bytes[i])
    }
    assert rebuilt == 1700000000123
    assert uuid.to_string(u).starts_with("018bcfe5-687b-7")
}

test "uuid validation rejects malformed input" {
    assert uuid.validate("018bcfe5-687b-7001-8000-0000075bcd15")
    assert uuid.validate("018bcfe5-687b-7001-8000-0000075bcd15".to_upper())
    assert uuid.validate("018bcfe5-687b-4001-8000-0000075bcd15") == false
    assert uuid.validate("018bcfe5-687b-7001-0000-0000075bcd15") == false
    assert uuid.validate("018bcfe5x687b-7001-8000-0000075bcd15") == false
    assert uuid.validate("018bcfe5-687b-7001-8000-0000075bcd1") == false
    assert uuid.validate("g18bcfe5-687b-7001-8000-0000075bcd15") == false
    match uuid.parse("018bcfe5-687b-4001-8000-0000075bcd15") {
        Ok(u) {
            assert false
        }
        Err(e) {
            assert e == uuid.UuidError.BadVersion(4)
        }
    }
    match uuid.parse("018bcfe5-687b-7001-c000-0000075bcd15") {
        Ok(u) {
            assert false
        }
        Err(e) {
            assert e == uuid.UuidError.BadVariant(12)
        }
    }
}

test "uuidv7 stays monotonic within one millisecond" {
    let mut prev = uuid.v7(1700000000000, 0, 0)
    for i in 0..4096 {
        let next = uuid.monotonic_next(prev, prev.ms, i64(i) * 7)
        assert uuid.compare(next, prev) > 0
        prev = next
    }
    assert prev.rand_a == 4095
    let rolled = uuid.monotonic_next(prev, prev.ms, 5)
    assert uuid.compare(rolled, prev) > 0
    assert rolled.ms == prev.ms
    let later = uuid.monotonic_next(prev, prev.ms + 1, 0)
    assert later.ms == prev.ms + 1
    assert later.rand_a == 0
    assert uuid.compare(later, prev) > 0
}

test "uuidv7 sort order follows time" {
    let early = uuid.v7(1000, 0, 0)
    let late = uuid.v7(2000, 0, 0)
    assert uuid.compare(late, early) > 0
    assert uuid.to_string(early) < uuid.to_string(late)
    let same_ms_low = uuid.v7(1000, 1, 0)
    assert uuid.compare(same_ms_low, early) > 0
    let same_ms_high = uuid.v7(1000, 1, 1)
    assert uuid.compare(same_ms_high, same_ms_low) > 0
}

test "uuid byte helpers reject wrong lengths" {
    assert uuid.from_bytes([1, 2, 3]) == Err(uuid.UuidError.BadLength(3))
    let u = uuid.nil()
    assert uuid.to_bytes(u).len() == 16
    assert uuid.to_string(u) == "00000000-0000-7000-8000-000000000000"
    assert uuid.version(u) == 7
    assert uuid.variant(u) == 2
    match uuid.parse("not-a-uuid") {
        Ok(v) {
            assert false
        }
        Err(e) {
            assert e == uuid.UuidError.BadLength(10)
        }
    }
    match uuid.parse("018bcfe5-687b-7001-8000-0000075bcdzz") {
        Ok(v) {
            assert false
        }
        Err(e) {
            assert e == uuid.UuidError.BadHex(34)
        }
    }
}

test "uuid retains every RFC variant nibble through text and bytes" {
    let groups = ["8abc", "9abc", "aabc", "babc"]
    let first_bytes: [u8] = [138, 154, 170, 186]
    for i in 0..groups.len() {
        let text = "018bcfe5-687b-7def-" + groups[i] + "-0123456789ab"
        let from_text = uuid.parse(text)?
        let expected_bytes: [u8] = [1, 139, 207, 229, 104, 123, 125, 239, first_bytes[i], 188, 1, 35, 69, 103, 137, 171]
        assert uuid.to_string(from_text) == text
        assert uuid.to_bytes(from_text) == expected_bytes
        let from_bytes = uuid.from_bytes(expected_bytes)?
        assert uuid.same(from_text, from_bytes)
        assert uuid.to_bytes(from_bytes) == expected_bytes
        assert uuid.to_string(from_bytes) == text
    }
}

test "uuid byte decoding checks version and variant" {
    let mut bytes = uuid.to_bytes(uuid.nil())
    bytes[6] = 64
    assert uuid.from_bytes(bytes) == Err(uuid.UuidError.BadVersion(4))
    bytes[6] = 112
    for bad in [u8(0), u8(64), u8(192)] {
        bytes[8] = bad
        assert uuid.from_bytes(bytes) == Err(uuid.UuidError.BadVariant(i64(bad) >> 4))
    }
}
