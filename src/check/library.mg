fn next_line(text: str, mut pos: i64) -> str {
    let start = pos
    let end = text.find_byte(10, start)
    if end < 0 {
        pos = text.len()
        return text.slice(start, pos)
    }
    pos = end + 1
    if end > start and text.byte_at(end - 1) == 13 {
        return text.slice(start, end - 1)
    }
    return text.slice(start, end)
}

fn next_part(text: str, separator: str, mut pos: i64) -> str {
    if separator.len() == 0 {
        let start = pos - 1
        if start < 0 {
            pos = 1
            return ""
        }
        if start == text.len() {
            pos = -1
            return ""
        }
        let mut end = start + 1
        while end < text.len() and text.byte_at(end) >= 128 and text.byte_at(end) < 192 {
            end = end + 1
        }
        pos = end + 1
        return text.slice(start, end)
    }
    let rest = text.slice(pos, text.len())
    let end = rest.find(separator)
    if end < 0 {
        pos = -1
        return rest
    }
    pos = pos + end + separator.len()
    return rest.slice(0, end)
}

fn lines(text: str) -> [str] {
    let parts: [str] = []
    for line in text.lines() {
        parts.push(line)
    }
    return parts
}

fn split(text: str, separator: str) -> [str] {
    let parts: [str] = []
    for part in text.split(separator) {
        parts.push(part)
    }
    return parts
}

fn first_part(text: str, separator: str) -> str {
    for part in text.split(separator) {
        return part
    }
    return text
}

fn contains(text: str, part: str) -> bool {
    return text.find(part) >= 0
}

fn to_int(text: str) -> i64 {
    match text.trim().parse_i64() {
        Some(n) {
            return n
        }
        None {
            return -1
        }
    }
}

fn ends_with(text: str, suffix: str) -> bool {
    return suffix.len() <= text.len() and text.slice(text.len() - suffix.len(), text.len()) == suffix
}

fn join(parts: [str], separator: str) -> str {
    let mut sb = StrBuf.new(64)
    let mut i = 0
    while i < parts.len() {
        if i > 0 {
            sb.push(separator)
        }
        sb.push(parts[i])
        i = i + 1
    }
    return sb.to_str()
}

fn decimal(text: str) -> Option<i64> {
    let negative = text.starts_with("-")
    let mut pos = 0
    if negative or text.starts_with("+") {
        pos = 1
    }
    if pos == text.len() {
        return None
    }
    let mut limit = -9223372036854775807
    if negative {
        limit = -9223372036854775808
    }
    let mut value = 0
    while pos < text.len() {
        let digit = text.byte_at(pos) - 48
        if digit < 0 or digit > 9 or value < -922337203685477580 {
            return None
        }
        value = value * 10
        if value < limit + digit {
            return None
        }
        value = value - digit
        pos = pos + 1
    }
    if negative {
        return Some(value)
    }
    return Some(-value)
}

fn less<T>(a: T, b: T) -> bool {
    return a < b
}

fn float_less<T>(a: T, b: T) -> bool {
    return a == a and (b != b or a < b)
}

fn bool_less(a: bool, b: bool) -> bool {
    return not a and b
}

fn list_contains<T>(xs: [T], target: T) -> bool {
    let mut i = 0
    while i < xs.len() {
        if xs[i] == target {
            return true
        }
        i = i + 1
    }
    return false
}
