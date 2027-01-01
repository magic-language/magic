import std/datetime

test "rfc3339 formats the epoch and leap days" {
    assert datetime.rfc3339_utc(0) == "1970-01-01T00:00:00Z"
    assert datetime.rfc3339_utc(1) == "1970-01-01T00:00:01Z"
    assert datetime.rfc3339_utc(86399) == "1970-01-01T23:59:59Z"
    assert datetime.rfc3339_utc(86400) == "1970-01-02T00:00:00Z"
    assert datetime.rfc3339_utc(1700000000) == "2023-11-14T22:13:20Z"
    assert datetime.rfc3339_utc(951782400) == "2000-02-29T00:00:00Z"
    assert datetime.rfc3339_utc(1078012800) == "2004-02-29T00:00:00Z"
    assert datetime.rfc3339_utc(4107542400) == "2100-03-01T00:00:00Z"
    assert datetime.rfc3339_utc(253402300799) == "9999-12-31T23:59:59Z"
    assert datetime.rfc3339_millis(1700000000123) == "2023-11-14T22:13:20.123Z"
    assert datetime.rfc3339_millis(0) == "1970-01-01T00:00:00.000Z"
    assert datetime.rfc3339_millis(1700000000999) == "2023-11-14T22:13:20.999Z"
}

test "rfc3339 parses what it prints" {
    for epoch in [0, 1, 86399, 86400, 951782400, 1078012800, 1700000000, 4107542400, 253402300799] {
        let text = datetime.rfc3339_utc(epoch)
        assert datetime.rfc3339_parse(text)? == epoch
    }
    assert datetime.rfc3339_parse("2023-11-14T22:13:20Z")? == 1700000000
    assert datetime.rfc3339_parse("2023-11-14T22:13:20+00:00")? == 1700000000
    assert datetime.rfc3339_parse("2023-11-14T23:13:20+01:00")? == 1700000000
    assert datetime.rfc3339_parse("2023-11-14T21:13:20-01:00")? == 1700000000
    assert datetime.rfc3339_parse("2023-11-14t22:13:20z")? == 1700000000
    assert datetime.rfc3339_parse("  2023-11-14T22:13:20Z  ")? == 1700000000
}

test "rfc3339 rejects bad shapes and impossible dates" {
    assert datetime.rfc3339_parse("2023-11-14").is_err()
    assert datetime.rfc3339_parse("2023-13-01T00:00:00Z").is_err()
    assert datetime.rfc3339_parse("2023-02-29T00:00:00Z").is_err()
    assert datetime.rfc3339_parse("2024-02-30T00:00:00Z").is_err()
    assert datetime.rfc3339_parse("2023-11-14T24:00:00Z").is_err()
    assert datetime.rfc3339_parse("2023-11-14T22:60:00Z").is_err()
    assert datetime.rfc3339_parse("2023-11-14T22:13:61Z").is_err()
    assert datetime.rfc3339_parse("2023-11-14T22:13:20+24:00").is_err()
    assert datetime.rfc3339_parse("2023-11-14T22:13:20X").is_err()
    assert datetime.rfc3339_parse("1969-12-31T23:59:59Z").is_err()
    assert datetime.rfc3339_parse("2024-02-29T00:00:00Z")? == 1709164800
    assert datetime.is_leap_year(2000)
    assert datetime.is_leap_year(2024) == true
    assert datetime.is_leap_year(1900) == false
    assert datetime.is_leap_year(2023) == false
    assert datetime.days_in_month(2024, 2) == 29
    assert datetime.days_in_month(2023, 2) == 28
    assert datetime.days_in_month(2023, 4) == 30
    assert datetime.days_in_month(2023, 12) == 31
}

test "rfc3339 millis keeps sub second precision" {
    assert datetime.rfc3339_millis(1700000000000) == "2023-11-14T22:13:20.000Z"
    assert datetime.rfc3339_millis(1700000000001) == "2023-11-14T22:13:20.001Z"
    assert datetime.rfc3339_millis(1700000000010) == "2023-11-14T22:13:20.010Z"
    assert datetime.rfc3339_millis(1700000000100) == "2023-11-14T22:13:20.100Z"
    assert datetime.rfc3339_checked(1700000000)? == "2023-11-14T22:13:20Z"
    assert datetime.rfc3339_checked(-1) == Err(datetime.TimeError.OutOfRange("epoch"))
}

test "rfc3339 accepts fractional seconds before each zone form" {
    assert datetime.rfc3339_parse("1970-01-01T00:00:00.1Z")? == 0
    assert datetime.rfc3339_parse("2023-11-14T23:43:20.123456789+01:30")? == 1700000000
    assert datetime.rfc3339_parse("2023-11-14T21:43:20.123-00:30")? == 1700000000
    assert datetime.rfc3339_parse(datetime.rfc3339_millis(1700000000123))? == 1700000000
    assert datetime.rfc3339_parse("1970-01-01T00:00:00.Z").is_err()
    assert datetime.rfc3339_parse("1970-01-01T00:00:00.5").is_err()
    assert datetime.rfc3339_parse("1970-01-01T00:00:00.5xZ").is_err()
}

test "epoch conversion checks the UTC range" {
    let first = datetime.from_epoch(0)?
    assert first == datetime.Timestamp(year: 1970, month: 1, day: 1, hour: 0, minute: 0, second: 0, nanos: 0)
    let last = datetime.from_epoch(253402300799)?
    assert datetime.epoch_seconds(last)? == 253402300799
    assert datetime.from_epoch(-1) == Err(datetime.TimeError.OutOfRange("epoch"))
    assert datetime.from_epoch(253402300800) == Err(datetime.TimeError.OutOfRange("epoch"))
    assert datetime.rfc3339_parse("1970-01-01T00:59:59+01:00").is_err()
    assert datetime.rfc3339_parse("9999-12-31T23:59:59-00:01").is_err()
}
