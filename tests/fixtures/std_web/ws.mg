import std/ws

fn filled(n: i64, value: u8) -> [u8] {
    let mut out: [u8] = []
    for i in 0..n {
        out.push(value)
    }
    return out
}

fn counted(n: i64) -> [u8] {
    let mut out: [u8] = []
    for i in 0..n {
        out.push(u8(i % 251))
    }
    return out
}

fn headers(pairs: [str]) -> Map<str, str> {
    let m: Map<str, str> = {}
    for p in pairs {
        let eq = p.find("=")
        m.set(p.slice(0, eq), p.slice(eq + 1, p.len()))
    }
    return m
}

test "rfc6455 accept key vector" {
    assert ws.accept_key("dGhlIHNhbXBsZSBub25jZQ==") == "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
}

test "sha1 matches known digests" {
    assert hex_encode(ws.sha1("abc".as_bytes())) == "a9993e364706816aba3e25717850c26c9cd0d89d"
    assert hex_encode(ws.sha1("".as_bytes())) == "da39a3ee5e6b4b0d3255bfef95601890afd80709"
    assert hex_encode(ws.sha1("The quick brown fox jumps over the lazy dog".as_bytes())) == "2fd4e1c67a2d28fced849ee1bb76e7391b93eb12"
    assert hex_encode(ws.sha1("a".repeat(1000).as_bytes())) == "291e9a6c66994949b57ba5e650361e98fc36b1ba"
    assert hex_encode(ws.sha1("abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq".as_bytes())) == "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
}

test "handshake parses a real upgrade request" {
    let request = "GET /rooms/7/ws?since=42 HTTP/1.1\r\nHost: api.example.com\r\nUpgrade: WebSocket\r\nConnection: keep-alive, Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nOrigin: https:/" + "/example.com\r\n\r\n"
    let hs = ws.parse_handshake(request)?
    assert hs.path == "/rooms/7/ws?since=42"
    assert hs.key == "dGhlIHNhbXBsZSBub25jZQ=="
    assert ws.is_websocket_upgrade(hs.headers)
    assert ws.header_get(hs.headers, "origin") == "https:/" + "/example.com"
    let reply = ws.handshake_reply(hs.key, "")
    assert reply.status == 101
    assert ws.header_get(reply.headers, "Upgrade") == "websocket"
    assert ws.header_get(reply.headers, "Connection") == "Upgrade"
    assert ws.header_get(reply.headers, "Sec-WebSocket-Accept") == "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
    assert reply.headers.contains("sec-websocket-protocol") == false
}

test "handshake rejects bad requests" {
    let missing = "GET /ws HTTP/1.1\r\nHost: a\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    assert ws.parse_handshake(missing).is_err()
    let old = "GET /ws HTTP/1.1\r\nHost: a\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 8\r\n\r\n"
    assert ws.parse_handshake(old).is_err()
    let short = "GET /ws HTTP/1.1\r\nHost: a\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: c2hvcnQ=\r\nSec-WebSocket-Version: 13\r\n\r\n"
    assert ws.parse_handshake(short).is_err()
    let post = "POST /ws HTTP/1.1\r\nHost: a\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    assert ws.parse_handshake(post).is_err()
    let reply = ws.handshake_reply("dGhlIHNhbXBsZSBub25jZQ==", "chat.v1")
    assert ws.header_get(reply.headers, "sec-websocket-protocol") == "chat.v1"
}

test "client handshake emits the required headers" {
    let text = ws.client_handshake("api.example.com", "/v1/ws", "dGhlIHNhbXBsZSBub25jZQ==", headers(["Origin=https:/" + "/example.com"]))
    assert text.starts_with("GET /v1/ws HTTP/1.1\r\n")
    assert text.contains("Host: api.example.com\r\n")
    assert text.contains("Upgrade: websocket\r\n")
    assert text.contains("Connection: Upgrade\r\n")
    assert text.contains("Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n")
    assert text.contains("Sec-WebSocket-Version: 13\r\n")
    assert text.contains("Origin: https:/" + "/example.com\r\n")
    assert text.ends_with("\r\n\r\n")
}

test "small masked text frame round trips" {
    let mask = ws.mask_key("board".as_bytes(), 11)
    assert mask.len() == 4
    let wire = ws.encode_text("hello", mask)
    assert wire.len() == 2 + 4 + 5
    assert wire[0] == 129
    assert wire[1] == 133
    assert wire[2] == mask[0]
    assert wire[6] == u8(i64("h".as_bytes()[0]) ^ i64(mask[0]))
    let decoded = ws.decode_frame(wire, ws.Role.Server, 1024)?
    assert decoded.consumed == wire.len()
    assert decoded.fin
    match ws.frame_from(decoded)? {
        Text(text) {
            assert text == "hello"
        }
        _ {
            assert false
        }
    }
}

test "small unmasked server frame round trips" {
    let wire = ws.encode_unmasked(ws.op_text(), "snapshot".as_bytes(), true)
    assert wire[1] == 8
    let decoded = ws.decode_frame(wire, ws.Role.Client, 1024)?
    match ws.frame_from(decoded)? {
        Text(text) {
            assert text == "snapshot"
        }
        _ {
            assert false
        }
    }
    let masked = ws.encode_text("nope", ws.mask_key([], 1))
    assert ws.decode_frame(masked, ws.Role.Client, 1024).is_err()
    let unmasked = ws.encode_unmasked(ws.op_text(), "nope".as_bytes(), true)
    assert ws.decode_frame(unmasked, ws.Role.Server, 1024).is_err()
}

test "sixteen bit length frames" {
    let mask = ws.mask_key("x".as_bytes(), 3)
    let payload = counted(300)
    let wire = ws.encode_binary(payload, mask)
    assert wire[0] == 130
    assert wire[1] == 254
    assert i64(wire[2]) * 256 + i64(wire[3]) == 300
    assert wire.len() == 2 + 2 + 4 + 300
    let decoded = ws.decode_frame(wire, ws.Role.Server, 4096)?
    assert decoded.consumed == wire.len()
    match ws.frame_from(decoded)? {
        Binary(bytes) {
            assert bytes.len() == 300
            assert bytes[0] == payload[0]
            assert bytes[299] == payload[299]
            for i in 0..300 {
                assert bytes[i] == payload[i]
            }
        }
        _ {
            assert false
        }
    }
    let at_limit = ws.encode_binary(filled(65535, 7), mask)
    assert at_limit[1] == 254
    assert i64(at_limit[2]) * 256 + i64(at_limit[3]) == 65535
    let decoded_limit = ws.decode_frame(at_limit, ws.Role.Server, 131072)?
    match ws.frame_from(decoded_limit)? {
        Binary(bytes) {
            assert bytes.len() == 65535
            assert bytes[65534] == 7
        }
        _ {
            assert false
        }
    }
}

test "sixty four bit length frames" {
    let mask = ws.mask_key("long".as_bytes(), 5)
    let payload = counted(70000)
    let wire = ws.encode_binary(payload, mask)
    assert wire[0] == 130
    assert wire[1] == 255
    let mut declared: i64 = 0
    for i in 2..10 {
        declared = declared * 256 + i64(wire[i])
    }
    assert declared == 70000
    assert wire.len() == 2 + 8 + 4 + 70000
    let decoded = ws.decode_frame(wire, ws.Role.Server, 131072)?
    assert decoded.consumed == wire.len()
    match ws.frame_from(decoded)? {
        Binary(bytes) {
            assert bytes.len() == 70000
            for i in 0..70000 {
                assert bytes[i] == payload[i]
            }
        }
        _ {
            assert false
        }
    }
    let boundary = ws.encode_unmasked(ws.op_binary(), filled(65536, 9), true)
    assert boundary[1] == 127
    let mut wide: i64 = 0
    for i in 2..10 {
        wide = wide * 256 + i64(boundary[i])
    }
    assert wide == 65536
}

test "masking is symmetric over every length class" {
    for n in [0, 1, 5, 125, 126, 127, 65535, 65536] {
        let payload = counted(n)
        let mask = ws.mask_key(counted(4), n)
        let wire = ws.encode_binary(payload, mask)
        let decoded = ws.decode_frame(wire, ws.Role.Server, 131072)?
        match ws.frame_from(decoded)? {
            Binary(bytes) {
                assert bytes.len() == n
                for i in 0..n {
                    assert bytes[i] == payload[i]
                }
            }
            _ {
                assert false
            }
        }
    }
}

test "frame decoder asks for more bytes when short" {
    let wire = ws.encode_text("partial", ws.mask_key([], 2))
    for cut in 0..wire.len() {
        let mut prefix: [u8] = []
        for i in 0..cut {
            prefix.push(wire[i])
        }
        match ws.decode_frame(prefix, ws.Role.Server, 1024) {
            Ok(d) {
                assert false
            }
            Err(e) {
                assert e == ws.WsError.Incomplete
            }
        }
    }
    assert ws.decode_frame(wire, ws.Role.Server, 1024).is_ok()
}

test "ping and pong frames" {
    let mask = ws.mask_key("p".as_bytes(), 9)
    let ping = ws.encode_ping("ka".as_bytes(), mask)
    assert ping[0] == 137
    let decoded = ws.decode_frame(ping, ws.Role.Server, 1024)?
    let frame = ws.frame_from(decoded)?
    assert ws.frame_is_control(frame)
    match frame {
        Ping(bytes) {
            assert bytes.len() == 2
            assert bytes_to_str(bytes) == Ok("ka")
        }
        _ {
            assert false
        }
    }
    let pong = ws.encode_pong("ka".as_bytes(), mask)
    assert pong[0] == 138
    match ws.frame_from(ws.decode_frame(pong, ws.Role.Server, 1024)?)? {
        Pong(bytes) {
            assert bytes_to_str(bytes) == Ok("ka")
        }
        _ {
            assert false
        }
    }
    let too_long = ws.encode_ping(filled(200, 1), mask)
    assert ws.decode_frame(too_long, ws.Role.Server, 4096).is_err()
}

test "close frames carry code and reason" {
    let mask = ws.mask_key([], 4)
    let wire = ws.encode_close(ws.status_restarting(), "restart", mask)
    assert wire[0] == 136
    let decoded = ws.decode_frame(wire, ws.Role.Server, 1024)?
    match ws.frame_from(decoded)? {
        Close(code, reason) {
            assert code == 1012
            assert reason == "restart"
        }
        _ {
            assert false
        }
    }
    let empty = ws.encode_close(ws.status_normal(), "", mask)
    match ws.frame_from(ws.decode_frame(empty, ws.Role.Server, 1024)?)? {
        Close(code, reason) {
            assert code == 1000
            assert reason == ""
        }
        _ {
            assert false
        }
    }
    let reserved: [u8] = [136, 130, 0, 0, 0, 0, 0, 5]
    assert ws.decode_frame(reserved, ws.Role.Server, 1024).is_err()
    let one_byte: [u8] = [136, 129, 0, 0, 0, 0, 3]
    assert ws.decode_frame(one_byte, ws.Role.Server, 1024).is_err()
    let mut bad_utf8: [u8] = [136, 131, 0, 0, 0, 0]
    bad_utf8.push(3)
    bad_utf8.push(232)
    bad_utf8.push(255)
    assert ws.decode_frame(bad_utf8, ws.Role.Server, 1024).is_err()
}

test "control frames reject reserved bits and fragmentation" {
    let mut rsv: [u8] = [201, 128, 0, 0, 0, 0]
    assert ws.decode_frame(rsv, ws.Role.Server, 1024).is_err()
    let mut fragmented: [u8] = [9, 128, 0, 0, 0, 0]
    assert ws.decode_frame(fragmented, ws.Role.Server, 1024).is_err()
    let mut unknown: [u8] = [139, 128, 0, 0, 0, 0]
    assert ws.decode_frame(unknown, ws.Role.Server, 1024).is_err()
    let mut data_unknown: [u8] = [131, 128, 0, 0, 0, 0]
    assert ws.decode_frame(data_unknown, ws.Role.Server, 1024).is_err()
    let mut high_bit: [u8] = [130, 255, 128, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    assert ws.decode_frame(high_bit, ws.Role.Server, 131072).is_err()
    let mut not_minimal: [u8] = [130, 254, 0, 5, 0, 0, 0, 0, 0, 0, 0]
    assert ws.decode_frame(not_minimal, ws.Role.Server, 131072).is_err()
}

test "payload limit is enforced" {
    let wire = ws.encode_binary(counted(600), ws.mask_key([], 1))
    match ws.decode_frame(wire, ws.Role.Server, 256) {
        Ok(d) {
            assert false
        }
        Err(e) {
            assert e == ws.WsError.PayloadTooLarge(600)
        }
    }
    assert ws.decode_frame(wire, ws.Role.Server, 600).is_ok()
    assert ws.error_code(ws.WsError.PayloadTooLarge(600)) == 1009
    assert ws.error_code(ws.WsError.BadUtf8) == 1007
    assert ws.error_code(ws.WsError.ProtocolError("x")) == 1002
}

test "fragmented messages assemble in order" {
    let mask = ws.mask_key("frag".as_bytes(), 12)
    let first = ws.encode_fragment(ws.op_text(), "hello ".as_bytes(), mask, false)
    let second = ws.encode_fragment(ws.op_continuation(), "frag".as_bytes(), mask, false)
    let third = ws.encode_fragment(ws.op_continuation(), "mented".as_bytes(), mask, true)
    let a = ws.decode_frame(first, ws.Role.Server, 1024)?
    assert a.fin == false
    assert a.opcode == 1
    let b = ws.decode_frame(second, ws.Role.Server, 1024)?
    assert b.fin == false
    assert b.opcode == 0
    let c = ws.decode_frame(third, ws.Role.Server, 1024)?
    assert c.fin
    let mut assembler = ws.Assembler.new()
    assert assembler.push(a, 1024)? == None
    assert assembler.is_open()
    assert assembler.push(b, 1024)? == None
    let done = assembler.push(c, 1024)?
    assert not assembler.is_open()
    assert done.is_some()
    match done.unwrap_or(ws.Frame.Ping([])) {
        Text(text) {
            assert text == "hello fragmented"
        }
        _ {
            assert false
        }
    }
}

test "fragmented binary and interleaved control frames" {
    let mask = ws.mask_key([], 21)
    let mut assembler = ws.Assembler.new()
    let start = ws.decode_frame(ws.encode_fragment(ws.op_binary(), counted(10), mask, false), ws.Role.Server, 4096)?
    assert assembler.push(start, 4096)? == None
    let ping = ws.decode_frame(ws.encode_ping("mid".as_bytes(), mask), ws.Role.Server, 4096)?
    let echoed = assembler.push(ping, 4096)?
    assert echoed.is_some()
    match echoed.unwrap_or(ws.Frame.Close(0, "")) {
        Ping(bytes) {
            assert bytes_to_str(bytes) == Ok("mid")
        }
        _ {
            assert false
        }
    }
    let rest = ws.decode_frame(ws.encode_fragment(ws.op_continuation(), counted(5), mask, true), ws.Role.Server, 4096)?
    let joined = assembler.push(rest, 4096)?
    assert joined.is_some()
    match joined.unwrap_or(ws.Frame.Close(0, "")) {
        Binary(bytes) {
            assert bytes.len() == 15
        }
        _ {
            assert false
        }
    }
    let orphan = ws.decode_frame(ws.encode_fragment(ws.op_continuation(), counted(2), mask, true), ws.Role.Server, 4096)?
    let fresh = ws.Assembler.new()
    assert fresh.push(orphan, 4096).is_err()
}

test "fragmented utf8 is validated once complete" {
    let mask = ws.mask_key([], 33)
    let mut assembler = ws.Assembler.new()
    let raw = "é".as_bytes()
    let mut head: [u8] = []
    head.push(raw[0])
    let mut tail: [u8] = []
    tail.push(raw[1])
    let a = ws.decode_frame(ws.encode_fragment(ws.op_text(), head, mask, false), ws.Role.Server, 4096)?
    assert assembler.push(a, 4096)? == None
    let b = ws.decode_frame(ws.encode_fragment(ws.op_continuation(), tail, mask, true), ws.Role.Server, 4096)?
    let whole = assembler.push(b, 4096)?
    assert whole.is_some()
    match whole.unwrap_or(ws.Frame.Close(0, "")) {
        Text(text) {
            assert text == "é"
        }
        _ {
            assert false
        }
    }
    let mut broken = ws.Assembler.new()
    let start = ws.decode_frame(ws.encode_fragment(ws.op_text(), [195], mask, false), ws.Role.Server, 4096)?
    assert broken.push(start, 4096)? == None
    let bad = ws.decode_frame(ws.encode_fragment(ws.op_continuation(), [40], mask, true), ws.Role.Server, 4096)?
    assert broken.push(bad, 4096).is_err()
}

test "invalid utf8 text frames are refused" {
    let mask = ws.mask_key([], 44)
    let mut wire: [u8] = [129, 130, 0, 0, 0, 0]
    wire.push(255)
    wire.push(254)
    match ws.decode_frame(wire, ws.Role.Server, 1024) {
        Ok(d) {
            assert false
        }
        Err(e) {
            assert e == ws.WsError.BadUtf8
        }
    }
    assert ws.close_reply(ws.WsError.BadUtf8).len() == 2 + 4 + 2 + 5
}

test "frame helpers describe every variant" {
    assert ws.frame_opcode(ws.Frame.Text("a")) == 1
    assert ws.frame_opcode(ws.Frame.Binary([1])) == 2
    assert ws.frame_opcode(ws.Frame.Ping([])) == 9
    assert ws.frame_opcode(ws.Frame.Pong([])) == 10
    assert ws.frame_opcode(ws.Frame.Close(1000, "")) == 8
    assert ws.frame_opcode(ws.Frame.Continuation([])) == 0
    assert ws.frame_is_control(ws.Frame.Close(1000, ""))
    assert ws.frame_is_control(ws.Frame.Ping([]))
    assert ws.frame_is_control(ws.Frame.Text("a")) == false
    assert ws.frame_payload(ws.Frame.Close(1000, "bye")) == [3, 232, 98, 121, 101]
    assert ws.frame_payload(ws.Frame.Text("ab")) == [97, 98]
}

test "one shot encode and decode helpers agree" {
    let mask = ws.mask_key("loop".as_bytes(), 77)
    for frame in [ws.Frame.Text("hello"), ws.Frame.Binary([1, 2, 3]), ws.Frame.Ping([9]), ws.Frame.Pong([8]), ws.Frame.Close(1000, "done")] {
        let wire = ws.encode(frame, mask)
        let back = ws.decode(wire, ws.Role.Server, 4096)?
        assert ws.frame_opcode(back) == ws.frame_opcode(frame)
        assert ws.frame_payload(back) == ws.frame_payload(frame)
    }
}

test "control frames produce the required replies" {
    let mask = ws.mask_key([], 5)
    let pong = ws.reply_to(ws.Frame.Ping("hi".as_bytes()), mask)
    assert pong.is_some()
    match ws.decode(reply_bytes(pong), ws.Role.Server, 4096)? {
        Pong(bytes) {
            assert bytes_to_str(bytes) == Ok("hi")
        }
        _ {
            assert false
        }
    }
    let echo = ws.reply_to(ws.Frame.Close(ws.status_normal(), "bye"), mask)
    assert echo.is_some()
    match ws.decode(reply_bytes(echo), ws.Role.Server, 4096)? {
        Close(code, reason) {
            assert code == 1000
            assert reason == "bye"
        }
        _ {
            assert false
        }
    }
    assert ws.reply_to(ws.Frame.Text("data"), mask).is_none()
}

fn reply_bytes(reply: Option<[u8]>) -> [u8] {
    match reply {
        Some(bytes) {
            return bytes
        }
        None {
            return []
        }
    }
}
