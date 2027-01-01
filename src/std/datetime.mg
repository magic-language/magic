enum TimeError {
    BadShape
    BadDigits
    OutOfRange(str)
    BadOffset
}

struct Timestamp {
    year: i64
    month: i64
    day: i64
    hour: i64
    minute: i64
    second: i64
    nanos: i64
}

fn is_leap_year(year: i64) -> bool {
    return year % 4 == 0 and year % 100 != 0 or year % 400 == 0
}

fn days_in_month(year: i64, month: i64) -> i64 {
    if month == 2 {
        if is_leap_year(year) {
            return 29
        }
        return 28
    }
    if month == 4 or month == 6 or month == 9 or month == 11 {
        return 30
    }
    return 31
}

priv fn days_before_year(year: i64) -> i64 {
    let y = year - 1
    return y * 365 + y / 4 - y / 100 + y / 400
}

priv fn days_before_month(year: i64, month: i64) -> i64 {
    let mut total = 0
    let mut m = 1
    while m < month {
        total += days_in_month(year, m)
        m += 1
    }
    return total
}

fn epoch_seconds(ts: Timestamp) -> Result<i64, TimeError> {
    if ts.year < 1970 or ts.year > 9999 {
        return Err(TimeError.OutOfRange("year"))
    }
    if ts.month < 1 or ts.month > 12 {
        return Err(TimeError.OutOfRange("month"))
    }
    if ts.day < 1 or ts.day > days_in_month(ts.year, ts.month) {
        return Err(TimeError.OutOfRange("day"))
    }
    if ts.hour < 0 or ts.hour > 23 {
        return Err(TimeError.OutOfRange("hour"))
    }
    if ts.minute < 0 or ts.minute > 59 {
        return Err(TimeError.OutOfRange("minute"))
    }
    if ts.second < 0 or ts.second > 59 {
        return Err(TimeError.OutOfRange("second"))
    }
    let days = days_before_year(ts.year) - days_before_year(1970) + days_before_month(ts.year, ts.month) + ts.day - 1
    return Ok(days * 86400 + ts.hour * 3600 + ts.minute * 60 + ts.second)
}

fn from_epoch(epoch_s: i64) -> Result<Timestamp, TimeError> {
    if not epoch_in_range(epoch_s) {
        return Err(TimeError.OutOfRange("epoch"))
    }
    let days = epoch_s / 86400
    let rem = epoch_s % 86400
    let mut year = 1970 + days / 366
    let mut start = days_before_year(year) - days_before_year(1970)
    while start > days {
        year -= 1
        start = days_before_year(year) - days_before_year(1970)
    }
    while start + (if is_leap_year(year) { 366 } else { 365 }) <= days {
        start += if is_leap_year(year) { 366 } else { 365 }
        year += 1
    }
    let mut month = 1
    let mut month_start = start
    while month < 12 and month_start + days_in_month(year, month) <= days {
        month_start += days_in_month(year, month)
        month += 1
    }
    let day = days - month_start + 1
    return Ok(Timestamp(year: year, month: month, day: day, hour: rem / 3600, minute: rem % 3600 / 60, second: rem % 60, nanos: 0))
}

priv fn pad2(n: i64) -> str {
    if n < 0 {
        return "00"
    }
    if n < 10 {
        return f"0{n}"
    }
    return f"{n}"
}

priv fn pad3(n: i64) -> str {
    if n < 0 {
        return "000"
    }
    if n < 10 {
        return f"00{n}"
    }
    if n < 100 {
        return f"0{n}"
    }
    return f"{n}"
}

priv fn pad4(n: i64) -> str {
    if n < 0 {
        return "0000"
    }
    if n < 10 {
        return f"000{n}"
    }
    if n < 100 {
        return f"00{n}"
    }
    if n < 1000 {
        return f"0{n}"
    }
    return f"{n}"
}

fn rfc3339_seconds(epoch_s: i64) -> str {
    let ts = match from_epoch(epoch_s) { Ok(t) => t, Err(e) => Timestamp(year: 1970, month: 1, day: 1, hour: 0, minute: 0, second: 0, nanos: 0) }
    return f"{pad4(ts.year)}-{pad2(ts.month)}-{pad2(ts.day)}T{pad2(ts.hour)}:{pad2(ts.minute)}:{pad2(ts.second)}Z"
}

fn rfc3339_millis(epoch_ms: i64) -> str {
    let secs = epoch_ms / 1000
    let millis = epoch_ms % 1000
    let ts = match from_epoch(secs) { Ok(t) => t, Err(e) => Timestamp(year: 1970, month: 1, day: 1, hour: 0, minute: 0, second: 0, nanos: 0) }
    return f"{pad4(ts.year)}-{pad2(ts.month)}-{pad2(ts.day)}T{pad2(ts.hour)}:{pad2(ts.minute)}:{pad2(ts.second)}.{pad3(millis)}Z"
}

fn rfc3339_utc(epoch_s: i64) -> str {
    return rfc3339_seconds(epoch_s)
}

fn rfc3339_checked(epoch_s: i64) -> Result<str, TimeError> {
    if not epoch_in_range(epoch_s) {
        return Err(TimeError.OutOfRange("epoch"))
    }
    return Ok(rfc3339_seconds(epoch_s))
}

priv fn epoch_in_range(epoch_s: i64) -> bool {
    return epoch_s >= 0 and epoch_s <= 253402300799
}

priv fn parse_digits(s: str) -> Result<i64, TimeError> {
    if s.len() == 0 {
        return Err(TimeError.BadDigits)
    }
    let mut acc: i64 = 0
    for i in 0..s.len() {
        let c = s.byte_at(i)
        if c < 48 or c > 57 {
            return Err(TimeError.BadDigits)
        }
        acc = acc * 10 + (c - 48)
    }
    return Ok(acc)
}

fn rfc3339_parse(text: str) -> Result<i64, TimeError> {
    let t = text.trim()
    if t.len() < 20 {
        return Err(TimeError.BadShape)
    }
    if t.byte_at(4) != 45 or t.byte_at(7) != 45 {
        return Err(TimeError.BadShape)
    }
    let sep = t.byte_at(10)
    if sep != 84 and sep != 116 {
        return Err(TimeError.BadShape)
    }
    if t.byte_at(13) != 58 or t.byte_at(16) != 58 {
        return Err(TimeError.BadShape)
    }
    let year = parse_digits(t.slice(0, 4))?
    let month = parse_digits(t.slice(5, 7))?
    let day = parse_digits(t.slice(8, 10))?
    let hour = parse_digits(t.slice(11, 13))?
    let minute = parse_digits(t.slice(14, 16))?
    let second = parse_digits(t.slice(17, 19))?
    let mut zone_start = 19
    if t.byte_at(zone_start) == 46 {
        zone_start += 1
        let fraction_start = zone_start
        while zone_start < t.len() {
            let digit = t.byte_at(zone_start)
            if digit < 48 or digit > 57 {
                break
            }
            zone_start += 1
        }
        if zone_start == fraction_start {
            return Err(TimeError.BadDigits)
        }
    }
    let tail = t.slice(zone_start, t.len())
    let sign = tail.byte_at(0)
    let mut offset = 0
    if sign == 90 or sign == 122 {
        if tail.len() != 1 {
            return Err(TimeError.BadShape)
        }
    } else if sign == 43 or sign == 45 {
        if tail.len() != 6 or tail.byte_at(3) != 58 {
            return Err(TimeError.BadShape)
        }
        let oh = parse_digits(tail.slice(1, 3))?
        let om = parse_digits(tail.slice(4, 6))?
        if oh > 23 or om > 59 {
            return Err(TimeError.BadOffset)
        }
        let delta = oh * 3600 + om * 60
        offset = if sign == 43 { delta } else { -delta }
    } else {
        return Err(TimeError.BadShape)
    }
    let ts = Timestamp(year: year, month: month, day: day, hour: hour, minute: minute, second: second, nanos: 0)
    let secs = epoch_seconds(ts)?
    let adjusted = secs - offset
    if not epoch_in_range(adjusted) {
        return Err(TimeError.OutOfRange("epoch"))
    }
    return Ok(adjusted)
}
