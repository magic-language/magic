fn order(mut xs: [i64]) {
    xs.sort()
}

fn fields(text: str, sep: str) -> i64 {
    let mut value = 0
    for part in text.split(sep) {
        value = (value * 257 + part.len() + 1) % 1000000007
        for i in range(part.len()) {
            value = (value * 257 + part.byte_at(i)) % 1000000007
        }
    }
    return value
}

fn lines(text: str) -> i64 {
    let mut value = 0
    for line in text.lines() {
        value = (value * 257 + line.len() + 1) % 1000000007
        for i in range(line.len()) {
            value = (value * 257 + line.byte_at(i)) % 1000000007
        }
    }
    return value
}

fn parse_as(text: str, want: i64) -> bool {
    return text.parse_i64() == Some(want)
}

fn invalid(text: str) -> bool {
    return text.parse_i64().is_none()
}
