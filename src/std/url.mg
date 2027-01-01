struct Url {
    scheme: str
    user: str
    password: str
    host: str
    port: Option<i64>
    path: str
    query: str
    fragment: str
}

struct Pair {
    key: str
    value: str
}

enum SameSite {
    Omit
    Lax
    Strict
    Unrestricted
}

struct Cookie {
    name: str
    value: str
    path: str
    domain: str
    max_age: Option<i64>
    secure: bool
    http_only: bool
    same_site: SameSite
}

priv fn ascii_letter(b: i64) -> bool {
    return b >= 65 and b <= 90 or b >= 97 and b <= 122
}

priv fn ascii_digit(b: i64) -> bool {
    return b >= 48 and b <= 57
}

priv fn alphanumeric(b: i64) -> bool {
    return ascii_letter(b) or ascii_digit(b)
}

priv fn hex_digit(b: i64) -> bool {
    return ascii_digit(b) or b >= 65 and b <= 70 or b >= 97 and b <= 102
}

priv fn ipv4_literal(value: str) -> bool {
    let parts = value.split(".")
    if parts.len() != 4 {
        return false
    }
    for part in parts {
        if part.is_empty() or part.len() > 3 or part.len() > 1 and part.byte_at(0) == 48 {
            return false
        }
        let mut number = 0
        for i in 0..part.len() {
            let b = part.byte_at(i)
            if not ascii_digit(b) {
                return false
            }
            number = number * 10 + b - 48
        }
        if number > 255 {
            return false
        }
    }
    return true
}

priv fn ipv6_units(value: str, allow_ipv4: bool) -> i64 {
    if value.is_empty() {
        return 0
    }
    let parts = value.split(":")
    let mut count = 0
    for i in 0..parts.len() {
        let part = parts[i]
        if allow_ipv4 and i == parts.len() - 1 and part.contains(".") {
            if not ipv4_literal(part) {
                return -1
            }
            count += 2
        } else {
            if part.is_empty() or part.len() > 4 {
                return -1
            }
            for j in 0..part.len() {
                if not hex_digit(part.byte_at(j)) {
                    return -1
                }
            }
            count += 1
        }
    }
    return count
}

priv fn ipv6_literal(value: str) -> bool {
    if value.len() > 45 {
        return false
    }
    let compressed = value.find("::")
    if compressed < 0 {
        return ipv6_units(value, true) == 8
    }
    let left = ipv6_units(value[..compressed], false)
    let right = ipv6_units(value[compressed + 2..], true)
    return left >= 0 and right >= 0 and left + right < 8
}

priv fn raw_url_ok(value: str) -> bool {
    for i in 0..value.len() {
        let b = value.byte_at(i)
        if b <= 32 or b == 92 or b == 127 {
            return false
        }
        if b == 194 {
            let next = value.byte_at(i + 1)
            if next >= 128 and next <= 160 {
                return false
            }
        }
        if b == 225 and value.byte_at(i + 1) == 154 and value.byte_at(i + 2) == 128 {
            return false
        }
        if b == 226 {
            let middle = value.byte_at(i + 1)
            let next = value.byte_at(i + 2)
            if middle == 128 and (next >= 128 and next <= 138 or next == 168 or next == 169 or next == 175) {
                return false
            }
            if middle == 129 and next == 159 {
                return false
            }
        }
        if b == 227 and value.byte_at(i + 1) == 128 and value.byte_at(i + 2) == 128 {
            return false
        }
    }
    return true
}

priv fn reg_name_byte(b: i64) -> bool {
    return alphanumeric(b) or b == 45 or b == 46 or b == 95 or b == 126 or "!$&'()*+,;=".find_byte(b, 0) >= 0
}

priv fn valid_decoded(value: str, path_segment: bool) -> bool {
    for i in 0..value.len() {
        let b = value.byte_at(i)
        if b < 32 or b == 127 or b == 92 or path_segment and b == 47 {
            return false
        }
        if path_segment and b == 37 and hex_digit(value.byte_at(i + 1)) and hex_digit(value.byte_at(i + 2)) {
            return false
        }
    }
    return not path_segment or value != "." and value != ".."
}

priv fn url_userinfo(raw: str) -> Result<str, str> {
    for i in 0..raw.len() {
        let b = raw.byte_at(i)
        if not reg_name_byte(b) and b != 37 and b != 58 {
            return Err("invalid url")
        }
    }
    match percent_decode(raw) {
        Ok(value) {
            for i in 0..value.len() {
                let b = value.byte_at(i)
                if b < 32 or b == 127 {
                    return Err("invalid url")
                }
            }
            return Ok(value)
        }
        Err(_) {
        }
    }
    return Err("invalid url")
}

priv fn url_port(raw: str) -> Result<i64, str> {
    let mut port = 0
    for i in 0..raw.len() {
        let b = raw.byte_at(i)
        if not ascii_digit(b) {
            return Err("invalid url")
        }
        port = port * 10 + b - 48
        if port > 65535 {
            return Err("invalid url")
        }
    }
    if port == 0 {
        return Err("invalid url")
    }
    return Ok(port)
}

fn parse(input: str) -> Result<Url, str> {
    let colon = input.find(":")
    if colon < 1 or not ascii_letter(input.byte_at(0)) or not raw_url_ok(input) {
        return Err("invalid url")
    }
    for i in 1..colon {
        let b = input.byte_at(i)
        if not alphanumeric(b) and b != 43 and b != 45 and b != 46 {
            return Err("invalid url")
        }
    }
    if input.byte_at(colon + 1) != 47 or input.byte_at(colon + 2) != 47 {
        return Err("invalid url")
    }
    let authority_start = colon + 3
    let mut authority_end = authority_start
    while authority_end < input.len() {
        let b = input.byte_at(authority_end)
        if b == 47 or b == 63 or b == 35 {
            break
        }
        authority_end += 1
    }
    let authority = input[authority_start..authority_end]
    let mut user = ""
    let mut password = ""
    let mut address = authority
    let at = authority.find("@")
    if at >= 0 {
        let info = authority[..at]
        let separator = info.find(":")
        if separator >= 0 {
            user = url_userinfo(info[..separator])?
            password = url_userinfo(info[separator + 1..])?
        } else {
            user = url_userinfo(info)?
        }
        address = authority[at + 1..]
    }
    let mut host = ""
    let mut port: Option<i64> = None
    if address.starts_with("[") {
        let closing = address.find("]")
        if closing < 0 {
            return Err("invalid url")
        }
        host = address[1..closing]
        if not ipv6_literal(host) {
            return Err("invalid url")
        }
        if closing + 1 < address.len() {
            if address.byte_at(closing + 1) != 58 {
                return Err("invalid url")
            }
            port = Some(url_port(address[closing + 2..])?)
        }
    } else {
        let separator = address.find(":")
        host = address
        if separator >= 0 {
            host = address[..separator]
            port = Some(url_port(address[separator + 1..])?)
        }
        if host.is_empty() {
            return Err("invalid url")
        }
        for i in 0..host.len() {
            if not reg_name_byte(host.byte_at(i)) {
                return Err("invalid url")
            }
        }
    }
    let suffix = input[authority_end..]
    let hash = suffix.find("#")
    let mut fragment = ""
    let mut before_fragment = suffix
    if hash >= 0 {
        fragment = suffix[hash + 1..]
        before_fragment = suffix[..hash]
    }
    let question = before_fragment.find("?")
    let mut query = ""
    let mut path = before_fragment
    if question >= 0 {
        query = before_fragment[question + 1..]
        path = before_fragment[..question]
    }
    if path.is_empty() {
        path = "/"
    }
    return Ok(Url(scheme: input[..colon].to_lower(), user: user, password: password, host: host.to_lower(), port: port, path: path, query: query, fragment: fragment))
}

fn format(value: Url) -> str {
    let output = StrBuf.new(64)
    output.push(value.scheme)
    output.push(":/")
    output.push("/")
    if not value.user.is_empty() or not value.password.is_empty() {
        output.push(percent_encode(value.user))
        if not value.password.is_empty() {
            output.push(":")
            output.push(percent_encode(value.password))
        }
        output.push("@")
    }
    if value.host.contains(":") {
        output.push("[")
        output.push(value.host)
        output.push("]")
    } else {
        output.push(value.host)
    }
    match value.port {
        Some(port) {
            output.push(":")
            output.push_i64(port)
        }
        None {
        }
    }
    if value.path.is_empty() {
        output.push("/")
    } else {
        output.push(value.path)
    }
    if not value.query.is_empty() {
        output.push("?")
        output.push(value.query)
    }
    if not value.fragment.is_empty() {
        output.push("#")
        output.push(value.fragment)
    }
    return output.to_str()
}

fn percent_encode(value: str) -> str {
    let output = StrBuf.new(value.len())
    append_encoded(output, value, false)
    return output.to_str()
}

fn percent_decode(value: str) -> Result<str, str> {
    match url_decode(value) {
        Ok(decoded) {
            return Ok(decoded)
        }
        Err(error) {
            if error == "invalid utf-8" {
                return Err(error)
            }
            return Err("invalid escape")
        }
    }
}

priv fn decode_field(value: str, form: bool) -> Result<str, str> {
    if form {
        return percent_decode(value.replace("+", " "))
    }
    return percent_decode(value)
}

priv fn parse_fields(raw: str, form: bool) -> Result<[Pair], str> {
    let mut fields: [Pair] = []
    for field in raw.split("&") {
        if field.is_empty() {
            continue
        }
        let equals = field.find("=")
        if equals < 0 {
            fields.push(Pair(key: decode_field(field, form)?, value: ""))
        } else {
            fields.push(Pair(key: decode_field(field[..equals], form)?, value: decode_field(field[equals + 1..], form)?))
        }
    }
    return Ok(fields)
}

fn parse_query(raw: str) -> Result<[Pair], str> {
    return parse_fields(raw, false)
}

fn parse_form(body: str) -> Result<[Pair], str> {
    return parse_fields(body, true)
}

priv fn append_encoded(output: StrBuf, value: str, form: bool) {
    let hex = "0123456789ABCDEF"
    for i in 0..value.len() {
        let b = value.byte_at(i)
        let literal = alphanumeric(b) or b == 45 or b == 46 or b == 95 or form and b == 42 or not form and b == 126
        if literal {
            output.push_byte(b)
        } else if form and b == 32 {
            output.push_byte(43)
        } else {
            output.push_byte(37)
            output.push_byte(hex.byte_at(b / 16))
            output.push_byte(hex.byte_at(b % 16))
        }
    }
}

fn encode_form(fields: [Pair]) -> str {
    let mut capacity = fields.len() * 2
    for field in fields {
        capacity += field.key.len() + field.value.len()
    }
    let output = StrBuf.new(capacity)
    for i in 0..fields.len() {
        if i > 0 {
            output.push_byte(38)
        }
        append_encoded(output, fields[i].key, true)
        output.push_byte(61)
        append_encoded(output, fields[i].value, true)
    }
    return output.to_str()
}

fn path_clean(path: str) -> str {
    let rooted = path.starts_with("/")
    let mut segments: [str] = []
    for part in path.split("/") {
        if part.is_empty() or part == "." {
            continue
        }
        if part == ".." {
            if not segments.is_empty() and segments[segments.len() - 1] != ".." {
                let _ = segments.pop()
                continue
            }
            if rooted {
                continue
            }
        }
        segments.push(part)
    }
    let output = StrBuf.new(path.len())
    if rooted {
        output.push_byte(47)
    }
    for i in 0..segments.len() {
        if i > 0 {
            output.push_byte(47)
        }
        output.push(segments[i])
    }
    if output.len() == 0 {
        return "."
    }
    return output.to_str()
}

fn safe_next(target: str) -> str {
    if target.byte_at(0) != 47 or target.byte_at(1) == 47 {
        return "/"
    }
    let mut end = target.len()
    for i in 0..target.len() {
        let b = target.byte_at(i)
        if b <= 32 or b == 127 or b == 92 {
            return "/"
        }
        if end == target.len() and (b == 63 or b == 35) {
            end = i
        }
    }
    for segment in target[..end].split("/") {
        match percent_decode(segment) {
            Ok(decoded) {
                if not valid_decoded(decoded, true) {
                    return "/"
                }
            }
            Err(_) {
                return "/"
            }
        }
    }
    match percent_decode(target[end..]) {
        Ok(decoded) {
            if not valid_decoded(decoded, false) {
                return "/"
            }
        }
        Err(_) {
            return "/"
        }
    }
    return target
}

priv fn escape_html(value: str, attribute: bool) -> str {
    let output = StrBuf.new(value.len())
    let mut start = 0
    for i in 0..value.len() {
        let b = value.byte_at(i)
        let mut entity = ""
        if b == 38 {
            entity = "&amp;"
        } else if b == 60 {
            entity = "&lt;"
        } else if b == 62 {
            entity = "&gt;"
        } else if attribute and b == 34 {
            entity = "&quot;"
        } else if attribute and b == 39 {
            entity = "&#39;"
        }
        if entity != "" {
            output.push(value[start..i])
            output.push(entity)
            start = i + 1
        }
    }
    output.push(value[start..])
    return output.to_str()
}

fn html_text(value: str) -> str {
    return escape_html(value, false)
}

fn html_attr(value: str) -> str {
    return escape_html(value, true)
}

priv fn trim_ows(value: str) -> str {
    let mut start = 0
    let mut end = value.len()
    while start < end and (value.byte_at(start) == 32 or value.byte_at(start) == 9) {
        start += 1
    }
    while end > start and (value.byte_at(end - 1) == 32 or value.byte_at(end - 1) == 9) {
        end -= 1
    }
    return value[start..end]
}

priv fn cookie_name(value: str) -> bool {
    if value.is_empty() {
        return false
    }
    for i in 0..value.len() {
        let b = value.byte_at(i)
        if not alphanumeric(b) and "!#$%&'*+-.^`_|~".find_byte(b, 0) < 0 {
            return false
        }
    }
    return true
}

priv fn cookie_value(value: str) -> bool {
    for i in 0..value.len() {
        let b = value.byte_at(i)
        if b < 33 or b > 126 or b == 34 or b == 44 or b == 59 or b == 92 {
            return false
        }
    }
    return true
}

fn parse_cookies(header: str) -> Result<[Pair], str> {
    let mut pairs: [Pair] = []
    if header.is_empty() {
        return Ok(pairs)
    }
    for raw in header.split(";") {
        let field = trim_ows(raw)
        let equals = field.find("=")
        if equals < 1 {
            return Err("invalid cookie")
        }
        let name = field[..equals]
        let mut value = field[equals + 1..]
        if value.len() >= 2 and value.starts_with("\"") and value.ends_with("\"") {
            value = value[1..value.len() - 1]
        }
        if not cookie_name(name) or not cookie_value(value) {
            return Err("invalid cookie")
        }
        pairs.push(Pair(key: name, value: value))
    }
    return Ok(pairs)
}

priv fn dns_name(value: str) -> bool {
    if value.len() > 253 {
        return false
    }
    for label in value.split(".") {
        if label.is_empty() or label.len() > 63 or label.starts_with("-") or label.ends_with("-") {
            return false
        }
        for i in 0..label.len() {
            let b = label.byte_at(i)
            if not alphanumeric(b) and b != 45 {
                return false
            }
        }
    }
    return true
}

fn set_cookie(cookie: Cookie) -> Result<str, str> {
    if not cookie_name(cookie.name) or not cookie_value(cookie.value) {
        return Err("invalid cookie")
    }
    if not cookie.secure and (cookie.name.starts_with("__Secure-") or cookie.same_site == SameSite.Unrestricted) {
        return Err("invalid cookie")
    }
    if cookie.name.starts_with("__Host-") and (not cookie.secure or cookie.path != "/" or cookie.domain != "") {
        return Err("invalid cookie")
    }
    if cookie.path != "" {
        if not cookie.path.starts_with("/") {
            return Err("invalid cookie")
        }
        for i in 0..cookie.path.len() {
            let b = cookie.path.byte_at(i)
            if b < 32 or b == 127 or b == 59 {
                return Err("invalid cookie")
            }
        }
    }
    if cookie.domain != "" and not dns_name(cookie.domain) {
        return Err("invalid cookie")
    }
    let output = StrBuf.new(cookie.name.len() + cookie.value.len() + cookie.path.len() + cookie.domain.len() + 96)
    output.push(cookie.name)
    output.push("=")
    output.push(cookie.value)
    if cookie.path != "" {
        output.push("; Path=")
        output.push(cookie.path)
    }
    if cookie.domain != "" {
        output.push("; Domain=")
        output.push(cookie.domain)
    }
    match cookie.max_age {
        Some(age) {
            output.push("; Max-Age=")
            output.push_i64(age)
        }
        None {
        }
    }
    if cookie.secure {
        output.push("; Secure")
    }
    if cookie.http_only {
        output.push("; HttpOnly")
    }
    match cookie.same_site {
        SameSite.Omit {
        }
        SameSite.Lax {
            output.push("; SameSite=Lax")
        }
        SameSite.Strict {
            output.push("; SameSite=Strict")
        }
        SameSite.Unrestricted {
            output.push("; SameSite=None")
        }
    }
    return Ok(output.to_str())
}
