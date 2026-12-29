fn next_rng(s: i64) -> i64 {
    let mut x = s
    if x == 0 {
        x = 88172645463325252
    }
    x = x ^ (x << 13)
    x = x ^ ((x >> 7) & 72057594037927935)
    x = x ^ (x << 17)
    if x < 0 {
        return 0 - x
    }
    return x
}

fn mutate_json(seed: i64, base: str) -> str {
    let mut s = next_rng(seed)
    let mode = s % 8
    let b = str_to_bytes(base)
    let n = b.len()
    if mode == 0 and n > 1 {
        let cut = (next_rng(s + 3) % n)
        return base.slice(0, cut)
    }
    if mode == 1 {
        let sb = StrBuf.new(256)
        let depth = (s % 40) + 1
        let mut i = 0
        while i < depth {
            sb.push("[{\"a\":")
            i += 1
        }
        sb.push("1")
        i = 0
        while i < depth {
            sb.push("}]")
            i += 1
        }
        return sb.to_str()
    }
    if mode == 2 {
        return f"{base}{base}"
    }
    if mode == 3 {
        return f"{{\"k\":\"\\u00{s % 99}\",\"k\":{s},\"arr\":[1,2,,3]}}"
    }
    if mode == 4 {
        return f"{{\"num\":99999999999999999999999999999999999999e9999,\"s\":\"abc\\x00def\"}}"
    }
    if mode == 5 {
        let mut out: [u8] = []
        let mut i = 0
        while i < n {
            s = next_rng(s + i + 1)
            if (s % 5) == 0 {
                out.push(u8(32 + (s % 95)))
            } else {
                out.push(b[i])
            }
            i += 1
        }
        return match bytes_to_str(out) {
            Ok(res) => res
            Err(_) => base
        }
    }
    if mode == 6 {
        return f"\"unterminated \\\" escape {s}"
    }
    return f"{{\"a\":{base},\"b\":[true,false,null,-0,1e-309]}}"
}

fn main() needs { io } {
    let seeds: [str] = [
        "{}",
        "[]",
        "{\"a\":1,\"b\":\"hello\\nworld\",\"c\":[true,false,null]}",
        "{\"nested\":{\"k\":[1,2,3,{\"z\":\"\\u0041\"}]}}",
        "\"simple\"",
        "-1234567890.123e+12",
        "{\"dup\":1,\"dup\":2}",
        "[[[[[]]]]]"
    ]
    let mut valid_cnt: i64 = 0
    let mut invalid_cnt: i64 = 0
    let mut state: i64 = 123456789
    let mut i: i64 = 0
    while i < 5000 {
        state = next_rng(state + i)
        let base = seeds[state % seeds.len()]
        let input = mutate_json(state, base)
        if json_valid(input) {
            valid_cnt += 1
            let _ = json_get_raw(input, "a")
            let _ = json_get_str(input, "k")
            let _ = json_get_i64(input, "dup")
            let _ = json_get_raw(input, "nested")
        } else {
            invalid_cnt += 1
            let _ = json_get_raw(input, "a")
            let _ = json_get_str(input, "k")
        }
        i += 1
    }
    print(f"FUZZ_JSON_OK total=5000 valid={valid_cnt} invalid={invalid_cnt}")
    assert valid_cnt + invalid_cnt == 5000
}
