value struct Summary {
    buckets: [i64; 3]
    invalid: i64
}

fn classify(readonly line: StrView, noalias readonly levels: [i64; 3]) -> i64 {
    if line.starts_with(str_view("INFO ")) {
        return levels[0]
    }
    if line.starts_with(str_view("WARN ")) {
        return levels[1]
    }
    if line.starts_with(str_view("ERROR ")) {
        return levels[2]
    }
    return -1
}

fn count_record(readonly line: StrView, readonly levels: [i64; 3], mut report: Summary) {
    let bucket = classify(line, levels)
    if bucket >= 0 {
        report.buckets[bucket] += 1
    } else {
        report.invalid += 1
    }
}

fn read_records() -> Result<Summary, str> needs { io } {
    let levels: [i64; 3] = [0, 1, 2]
    let mut report = Summary(buckets: [0; 3], invalid: 0)
    while let Some(line) = stdin_read_line()? {
        count_record(str_view(line), levels, mut report)
    }
    return Ok(report)
}

fn analyze(readonly input: [u8]) -> Summary {
    let data: BytesView = bytes_view(input)
    let levels: [i64; 3] = [0, 1, 2]
    let mut report = Summary(buckets: [0; 3], invalid: 0)
    let mut start = 0
    while start < data.len() {
        let newline = data.find_byte(10, start)
        let end = if newline == -1 { data.len() } else { newline }
        match data.slice(start, end).utf8() {
            Some(line) {
                count_record(line, levels, mut report)
            }
            None {
                report.invalid += 1
            }
        }
        start = end + 1
    }
    return report
}

fn run() -> Result<bool, str> needs { io } {
    let flags = args()?
    let sample = "INFO service ready\nWARN queue depth\nERROR upstream timeout\nINFO request finished"
    let report = if flags.len() == 1 and flags[0] == "--stdin" { read_records()? } else { analyze(str_to_bytes(sample)) }
    let counts = report.buckets
    print(f"info={counts[0]} warn={counts[1]} error={counts[2]} invalid={report.invalid}")
    return Ok(true)
}

fn main() needs { io } {
    assert run() == Ok(true)
}
