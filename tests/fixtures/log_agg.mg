fn build_logs(n: i64) -> str {
    let sb = StrBuf.new(n * 24)
    for i in range(n) {
        let rid = (i * 37 + 13) % 256
        let mut status: i64 = 200
        if i % 19 == 0 {
            status = 500
        }
        let latency = (i * 17 + 5) % 250 + 1
        sb.push("/api/v1/r")
        sb.push_i64(rid)
        sb.push(" ")
        sb.push_i64(status)
        sb.push(" ")
        sb.push_i64(latency)
        sb.push("\n")
    }
    return sb.to_str()
}

fn aggregate_logs(buf: str) -> i64 {
    let counts: Map<str, i64> = Map.new()
    let total_len = str_len(buf)
    let mut pos: i64 = 0
    while pos < total_len {
        let nl = str_find_byte(buf, 10, pos)
        let mut line_end = nl
        if line_end < 0 {
            line_end = total_len
        }
        let sp1 = str_find_byte(buf, 32, pos)
        if sp1 > pos and sp1 < line_end {
            let sp2 = str_find_byte(buf, 32, sp1 + 1)
            if sp2 > sp1 + 1 and sp2 < line_end {
                let status = parse_i64(str_slice(buf, sp1 + 1, sp2))
                if status == 200 {
                    let route = str_slice(buf, pos, sp1)
                    let latency = parse_i64(str_slice(buf, sp2 + 1, line_end))
                    counts.add(route, latency)
                }
            }
        }
        if nl < 0 {
            break
        }
        pos = nl + 1
    }
    let unique_keys = counts.len()
    let mut sum_vals: i64 = 0
    for k in counts.keys() {
        match counts.get(k) {
            Some(v) {
                sum_vals = sum_vals + v
            }
            None {
                sum_vals = sum_vals
            }
        }
    }
    return unique_keys * 1000000000 + sum_vals
}

fn main() needs { io } {
    let buf = build_logs(500000)
    let t0 = clock_us()
    let checksum = aggregate_logs(buf)
    let t1 = clock_us()
    let elapsed_ms = f64(t1 - t0) / 1000.0
    print(f"checksum={checksum}")
    print(f"elapsed_ms={fmt_f64(elapsed_ms, 2)}")
}

test "log_agg parses slices and aggregates 200 responses accurately" {
    let sample = build_logs(1000)
    assert str_byte_at(sample, 0) == 47
    let cs = aggregate_logs(sample)
    let keys = cs / 1000000000
    assert keys == 256
    assert cs == 256000118838
}
