fn guid() -> str {
    return "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
}

fn op_continuation() -> i64 {
    return 0
}

fn op_text() -> i64 {
    return 1
}

fn op_binary() -> i64 {
    return 2
}

fn op_close() -> i64 {
    return 8
}

fn op_ping() -> i64 {
    return 9
}

fn op_pong() -> i64 {
    return 10
}

fn status_normal() -> i64 {
    return 1000
}

fn status_going_away() -> i64 {
    return 1001
}

fn status_protocol_error() -> i64 {
    return 1002
}

fn status_unsupported_data() -> i64 {
    return 1003
}

fn status_invalid_payload() -> i64 {
    return 1007
}

fn status_policy() -> i64 {
    return 1008
}

fn status_too_large() -> i64 {
    return 1009
}

fn status_internal() -> i64 {
    return 1011
}

fn status_restarting() -> i64 {
    return 1012
}

fn max_control_payload() -> i64 {
    return 125
}

fn max_message_bytes() -> i64 {
    return 2097152
}

enum WsError {
    BadHandshake(str)
    BadFrame(str)
    BadUtf8
    PayloadTooLarge(i64)
    ProtocolError(str)
    Incomplete
}

enum Frame {
    Text(str)
    Binary([u8])
    Ping([u8])
    Pong([u8])
    Close(i64, str)
    Continuation([u8])
}

enum Role {
    Client
    Server
}

struct Handshake {
    path: str
    headers: Map<str, str>
    key: str
}

struct HandshakeReply {
    status: i64
    headers: Map<str, str>
}

struct Decoded {
    opcode: i64
    fin: bool
    payload: [u8]
    consumed: i64
}

priv fn rotl32(x: u32, n: u32) -> u32 {
    if n == 0 {
        return x
    }
    return x << n | x >> 32 - n
}

priv fn be_word(b: [u8], at: i64) -> u32 {
    let a = u32(b[at])
    let c = u32(b[at + 1])
    let d = u32(b[at + 2])
    let e = u32(b[at + 3])
    return a << 24 | c << 16 | d << 8 | e
}

priv fn sha1_block(h: [u32], blk: [u8], at: i64) -> [u32] {
    let mut w: [u32] = []
    for i in 0..16 {
        w.push(be_word(blk, at + i * 4))
    }
    for i in 16..80 {
        w.push(rotl32(w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16], 1))
    }
    let mut a = h[0]
    let mut b = h[1]
    let mut c = h[2]
    let mut d = h[3]
    let mut e = h[4]
    for i in 0..80 {
        let f = if i < 20 { b & c | (b ^ 4294967295) & d } else if i < 40 { b ^ c ^ d } else if i < 60 { b & c | b & d | c & d } else { b ^ c ^ d }
        let k = if i < 20 { 1518500249 } else if i < 40 { 1859775393 } else if i < 60 { 2400959708 } else { 3395469782 }
        let t = wrapping_add(wrapping_add(wrapping_add(rotl32(a, 5), f), wrapping_add(e, u32(k))), w[i])
        e = d
        d = c
        c = rotl32(b, 30)
        b = a
        a = t
    }
    return [wrapping_add(h[0], a), wrapping_add(h[1], b), wrapping_add(h[2], c), wrapping_add(h[3], d), wrapping_add(h[4], e)]
}

fn sha1(data: [u8]) -> [u8] {
    let mut msg: [u8] = []
    for i in 0..data.len() {
        msg.push(data[i])
    }
    let bit_len = u64(data.len()) * 8
    msg.push(128)
    while msg.len() % 64 != 56 {
        msg.push(0)
    }
    for i in 0..8 {
        msg.push(u8(bit_len >> (7 - u64(i)) * 8 & 255))
    }
    let mut h: [u32] = [1732584193, 4023233417, 2562383102, 271733878, 3285377520]
    let mut at = 0
    while at < msg.len() {
        h = sha1_block(h, msg, at)
        at += 64
    }
    let mut out: [u8] = []
    for i in 0..5 {
        let v = h[i]
        out.push(u8(v >> 24 & 255))
        out.push(u8(v >> 16 & 255))
        out.push(u8(v >> 8 & 255))
        out.push(u8(v & 255))
    }
    return out
}

fn accept_key(client_key: str) -> str {
    return base64_encode(sha1(str_to_bytes(client_key.trim() + guid())))
}

fn header_get(headers: Map<str, str>, name: str) -> str {
    match headers.get(name.to_lower()) {
        Some(v) {
            return v.trim()
        }
        None {
            return ""
        }
    }
}

fn header_tokens(headers: Map<str, str>, name: str) -> [str] {
    let raw = header_get(headers, name)
    let mut out: [str] = []
    for part in raw.split(",") {
        let t = part.trim().to_lower()
        if t.len() > 0 {
            out.push(t)
        }
    }
    return out
}

priv fn token_present(tokens: [str], want: str) -> bool {
    for t in tokens {
        if t == want {
            return true
        }
    }
    return false
}

fn is_websocket_upgrade(headers: Map<str, str>) -> bool {
    return token_present(header_tokens(headers, "upgrade"), "websocket") and token_present(header_tokens(headers, "connection"), "upgrade")
}

fn handshake_reply(client_key: str, subprotocol: str) -> HandshakeReply {
    let headers: Map<str, str> = {}
    headers.set("upgrade", "websocket")
    headers.set("connection", "Upgrade")
    headers.set("sec-websocket-accept", accept_key(client_key))
    if subprotocol.len() > 0 {
        headers.set("sec-websocket-protocol", subprotocol)
    }
    return HandshakeReply(status: 101, headers: headers)
}

fn parse_handshake(request: str) -> Result<Handshake, WsError> {
    let lines = request.split("\r\n")
    if lines.len() == 0 {
        return Err(WsError.BadHandshake("empty request"))
    }
    let parts = lines[0].split(" ")
    if parts.len() < 3 {
        return Err(WsError.BadHandshake("bad request line"))
    }
    if parts[0] != "GET" {
        return Err(WsError.BadHandshake("method is not GET"))
    }
    if parts[2] != "HTTP/1.1" {
        return Err(WsError.BadHandshake("version is not HTTP/1.1"))
    }
    let headers: Map<str, str> = {}
    for i in 1..lines.len() {
        let line = lines[i]
        if line.len() == 0 {
            continue
        }
        let colon = line.find(":")
        if colon < 0 {
            return Err(WsError.BadHandshake("header without a colon"))
        }
        let name = line.slice(0, colon).trim().to_lower()
        let value = line.slice(colon + 1, line.len()).trim()
        if name.len() == 0 {
            return Err(WsError.BadHandshake("empty header name"))
        }
        let existing = match headers.get(name) { Some(v) => v, None => "" }
        if existing.len() == 0 {
            headers.set(name, value)
        } else {
            headers.set(name, existing + ", " + value)
        }
    }
    if not is_websocket_upgrade(headers) {
        return Err(WsError.BadHandshake("missing upgrade headers"))
    }
    if header_get(headers, "sec-websocket-version") != "13" {
        return Err(WsError.BadHandshake("unsupported websocket version"))
    }
    let key = header_get(headers, "sec-websocket-key")
    if key.len() == 0 {
        return Err(WsError.BadHandshake("missing sec-websocket-key"))
    }
    match base64_decode(key) {
        Ok(raw) {
            if raw.len() != 16 {
                return Err(WsError.BadHandshake("key is not 16 bytes"))
            }
        }
        Err(e) {
            return Err(WsError.BadHandshake("key is not base64"))
        }
    }
    return Ok(Handshake(path: parts[1], headers: headers, key: key))
}

fn client_handshake(host: str, path: str, key: str, extra: Map<str, str>) -> str {
    let sb = StrBuf.new(256)
    sb.push(f"GET {path} HTTP/1.1\r\n")
    sb.push(f"Host: {host}\r\n")
    sb.push("Upgrade: websocket\r\n")
    sb.push("Connection: Upgrade\r\n")
    sb.push(f"Sec-WebSocket-Key: {key}\r\n")
    sb.push("Sec-WebSocket-Version: 13\r\n")
    for name in extra.keys() {
        match extra.get(name) {
            Some(v) {
                sb.push(f"{name}: {v}\r\n")
            }
            None {
                continue
            }
        }
    }
    sb.push("\r\n")
    return sb.to_str()
}

priv fn masked_frame(opcode: i64, payload: [u8], mask: [u8], fin: bool) -> [u8] {
    let mut out: [u8] = []
    out.push(if fin { u8(128 | opcode) } else { u8(opcode) })
    let n = payload.len()
    let bit = if mask.len() == 4 { 128 } else { 0 }
    if n < 126 {
        out.push(u8(bit | n))
    } else if n <= 65535 {
        out.push(u8(bit | 126))
        out.push(u8(n >> 8 & 255))
        out.push(u8(n & 255))
    } else {
        out.push(u8(bit | 127))
        let wide = u64(n)
        for i in 0..8 {
            out.push(u8(wide >> (7 - u64(i)) * 8 & 255))
        }
    }
    if mask.len() == 4 {
        for i in 0..4 {
            out.push(mask[i])
        }
        for i in 0..n {
            out.push(payload[i] ^ mask[i % 4])
        }
    } else {
        for i in 0..n {
            out.push(payload[i])
        }
    }
    return out
}

fn mask_key(material: [u8], seed: i64) -> [u8] {
    let mut key: [u8] = []
    let mut acc = u32(wrapping_add(i64(seed), 1) & 4294967295)
    let mut i = 0
    while key.len() < 4 {
        let b = if material.len() > 0 { material[i % material.len()] } else { 0 }
        acc = wrapping_add(wrapping_mul(acc, 16777619), u32(wrapping_add(i64(b), i + 1)))
        key.push(u8(acc & 255))
        i += 1
    }
    return key
}

fn encode_text(text: str, mask: [u8]) -> [u8] {
    return masked_frame(op_text(), str_to_bytes(text), mask, true)
}

fn encode_binary(data: [u8], mask: [u8]) -> [u8] {
    return masked_frame(op_binary(), data, mask, true)
}

fn encode_ping(data: [u8], mask: [u8]) -> [u8] {
    return masked_frame(op_ping(), data, mask, true)
}

fn encode_pong(data: [u8], mask: [u8]) -> [u8] {
    return masked_frame(op_pong(), data, mask, true)
}

fn encode_close(code: i64, reason: str, mask: [u8]) -> [u8] {
    let mut payload: [u8] = []
    payload.push(u8(code >> 8 & 255))
    payload.push(u8(code & 255))
    let raw = str_to_bytes(reason)
    for i in 0..raw.len() {
        if i >= 123 {
            break
        }
        payload.push(raw[i])
    }
    return masked_frame(op_close(), payload, mask, true)
}

fn encode_fragment(opcode: i64, payload: [u8], mask: [u8], fin: bool) -> [u8] {
    return masked_frame(opcode, payload, mask, fin)
}

fn encode_unmasked(opcode: i64, payload: [u8], fin: bool) -> [u8] {
    let empty: [u8] = []
    return masked_frame(opcode, payload, empty, fin)
}

priv fn close_code_valid(code: i64) -> bool {
    if code >= 3000 and code <= 4999 {
        return true
    }
    return code == 1000 or code == 1001 or code == 1002 or code == 1003 or code == 1007 or code == 1008 or code == 1009 or code == 1010 or code == 1011 or code == 1012 or code == 1013 or code == 1014
}

priv fn decode_close(payload: [u8]) -> Result<Frame, WsError> {
    if payload.len() == 0 {
        return Ok(Frame.Close(status_normal(), ""))
    }
    if payload.len() == 1 {
        return Err(WsError.BadFrame("close payload is one byte"))
    }
    let code = i64(payload[0]) * 256 + i64(payload[1])
    if not close_code_valid(code) {
        return Err(WsError.BadFrame("close code is reserved"))
    }
    let mut reason_bytes: [u8] = []
    for i in 2..payload.len() {
        reason_bytes.push(payload[i])
    }
    match bytes_to_str(reason_bytes) {
        Ok(reason) {
            return Ok(Frame.Close(code, reason))
        }
        Err(e) {
            return Err(WsError.BadUtf8)
        }
    }
}

fn decode_frame(buffer: [u8], role: Role, max_bytes: i64) -> Result<Decoded, WsError> {
    if buffer.len() < 2 {
        return Err(WsError.Incomplete)
    }
    let b0 = buffer[0]
    let b1 = buffer[1]
    let fin = b0 & 128 != 0
    let opcode = i64(b0 & 15)
    let masked = b1 & 128 != 0
    if b0 & 112 != 0 {
        return Err(WsError.ProtocolError("reserved bits set"))
    }
    match role {
        Client {
            if masked {
                return Err(WsError.ProtocolError("server frames must not be masked"))
            }
        }
        Server {
            if not masked {
                return Err(WsError.ProtocolError("client frames must be masked"))
            }
        }
    }
    let control = opcode >= 8
    if control {
        if opcode != op_close() and opcode != op_ping() and opcode != op_pong() {
            return Err(WsError.ProtocolError("unknown control opcode"))
        }
        if not fin {
            return Err(WsError.ProtocolError("fragmented control frame"))
        }
    } else if opcode != op_continuation() and opcode != op_text() and opcode != op_binary() {
        return Err(WsError.ProtocolError("unknown data opcode"))
    }
    let short = i64(b1 & 127)
    let mut at = 2
    let mut length = short
    if short == 126 {
        if buffer.len() < 4 {
            return Err(WsError.Incomplete)
        }
        length = i64(buffer[2]) * 256 + i64(buffer[3])
        at = 4
        if length < 126 {
            return Err(WsError.ProtocolError("length not minimally encoded"))
        }
    } else if short == 127 {
        if buffer.len() < 10 {
            return Err(WsError.Incomplete)
        }
        if buffer[2] != 0 {
            return Err(WsError.ProtocolError("64-bit length has the high bit set"))
        }
        let mut wide: i64 = 0
        for i in 2..10 {
            wide = wide * 256 + i64(buffer[i])
        }
        length = wide
        at = 10
        if length <= 65535 {
            return Err(WsError.ProtocolError("length not minimally encoded"))
        }
    }
    if control and length > max_control_payload() {
        return Err(WsError.ProtocolError("control payload above 125 bytes"))
    }
    if length > max_bytes {
        return Err(WsError.PayloadTooLarge(length))
    }
    let mut mask: [u8] = []
    if masked {
        if buffer.len() < at + 4 {
            return Err(WsError.Incomplete)
        }
        for i in 0..4 {
            mask.push(buffer[at + i])
        }
        at += 4
    }
    if buffer.len() < at + length {
        return Err(WsError.Incomplete)
    }
    let mut payload: [u8] = []
    for i in 0..length {
        if masked {
            payload.push(buffer[at + i] ^ mask[i % 4])
        } else {
            payload.push(buffer[at + i])
        }
    }
    if opcode == op_close() {
        let _ = decode_close(payload)?
    }
    if opcode == op_text() and fin {
        match bytes_to_str(payload) {
            Ok(text) {
                return Ok(Decoded(opcode: opcode, fin: fin, payload: payload, consumed: at + length))
            }
            Err(e) {
                return Err(WsError.BadUtf8)
            }
        }
    }
    return Ok(Decoded(opcode: opcode, fin: fin, payload: payload, consumed: at + length))
}

fn frame_from(decoded: Decoded) -> Result<Frame, WsError> {
    if decoded.opcode == op_close() {
        return decode_close(decoded.payload)
    }
    if decoded.opcode == op_ping() {
        return Ok(Frame.Ping(decoded.payload))
    }
    if decoded.opcode == op_pong() {
        return Ok(Frame.Pong(decoded.payload))
    }
    if decoded.opcode == op_continuation() {
        return Ok(Frame.Continuation(decoded.payload))
    }
    if decoded.opcode == op_binary() {
        return Ok(Frame.Binary(decoded.payload))
    }
    match bytes_to_str(decoded.payload) {
        Ok(text) {
            return Ok(Frame.Text(text))
        }
        Err(e) {
            return Err(WsError.BadUtf8)
        }
    }
}

fn frame_is_control(frame: Frame) -> bool {
    return match frame { Close(_, _) => true, Ping(_) => true, Pong(_) => true, _ => false }
}

fn frame_opcode(frame: Frame) -> i64 {
    return match frame { Text(_) => op_text(), Binary(_) => op_binary(), Ping(_) => op_ping(), Pong(_) => op_pong(), Close(_, _) => op_close(), Continuation(_) => op_continuation() }
}

fn encode(frame: Frame, mask: [u8]) -> [u8] {
    let fin = true
    return match frame { Text(t) => encode_text(t, mask), Binary(b) => encode_binary(b, mask), Ping(b) => encode_ping(b, mask), Pong(b) => encode_pong(b, mask), Close(code, reason) => encode_close(code, reason, mask), Continuation(b) => encode_fragment(op_continuation(), b, mask, fin) }
}

fn decode(buffer: [u8], role: Role, max_bytes: i64) -> Result<Frame, WsError> {
    let decoded = decode_frame(buffer, role, max_bytes)?
    return frame_from(decoded)
}

fn reply_to(frame: Frame, mask: [u8]) -> Option<[u8]> {
    return match frame { Ping(payload) => Some(encode_pong(payload, mask)), Close(code, reason) => Some(encode_close(code, reason, mask)), _ => None }
}

fn frame_payload(frame: Frame) -> [u8] {
    return match frame {
    Text(t) => str_to_bytes(t)
    Binary(b) => b
    Ping(b) => b
    Pong(b) => b
    Continuation(b) => b
    Close(code, reason) => {
        let mut out: [u8] = []
        out.push(u8(code >> 8 & 255))
        out.push(u8(code & 255))
        for b in str_to_bytes(reason) {
            out.push(b)
        }
        out
    }
}
}

struct Assembler {
    opcode: i64
    parts: [u8]
    bytes: i64
    open: bool
}

impl Assembler {
    fn new() -> Assembler {
        return Assembler(opcode: 0, parts: [], bytes: 0, open: false)
    }

    fn push(mut self, decoded: Decoded, max_bytes: i64) -> Result<Option<Frame>, WsError> {
        if decoded.opcode >= 8 {
            return Ok(Some(frame_from(decoded)?))
        }
        if decoded.opcode == op_continuation() {
            if not self.open {
                return Err(WsError.ProtocolError("continuation without a start frame"))
            }
            self.bytes += decoded.payload.len()
            if self.bytes > max_bytes {
                return Err(WsError.PayloadTooLarge(self.bytes))
            }
            for b in decoded.payload {
                self.parts.push(b)
            }
            if not decoded.fin {
                return Ok(None)
            }
            let done = self.parts.copy()
            let op = self.opcode
            self.open = false
            self.opcode = 0
            self.parts = []
            self.bytes = 0
            if op == op_text() {
                match bytes_to_str(done) {
                    Ok(text) {
                        return Ok(Some(Frame.Text(text)))
                    }
                    Err(e) {
                        return Err(WsError.BadUtf8)
                    }
                }
            }
            return Ok(Some(Frame.Binary(done)))
        }
        if self.open {
            return Err(WsError.ProtocolError("expected a continuation frame"))
        }
        if decoded.fin {
            return Ok(Some(frame_from(decoded)?))
        }
        self.opcode = decoded.opcode
        self.open = true
        self.bytes = decoded.payload.len()
        for b in decoded.payload {
            self.parts.push(b)
        }
        return Ok(None)
    }

    fn is_open(self) -> bool {
        return self.open
    }
}

fn error_code(err: WsError) -> i64 {
    return match err { BadHandshake(_) => 400, BadFrame(_) => status_protocol_error(), BadUtf8 => status_invalid_payload(), PayloadTooLarge(_) => status_too_large(), ProtocolError(_) => status_protocol_error(), Incomplete => status_internal() }
}

fn close_reply(err: WsError) -> [u8] {
    return encode_close(error_code(err), "error", mask_key([], 7))
}
