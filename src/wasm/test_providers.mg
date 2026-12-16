fn test_advance(state: i64, delta: i64) {
    store_word(state, load_word(state) + delta)
}

fn test_time(state: i64) -> i64 {
    return load_word(state)
}

fn test_print(state: i64, line: i64) {
    let mut output = load_word(state + 8)
    if output == 0 {
        output = buffer(32)
        store_word(state + 8, output)
    } else {
        append_byte(output, 10)
    }
    append_text(output, line)
}

fn test_output(state: i64) -> i64 {
    let output = load_word(state + 8)
    if output == 0 {
        return 0
    }
    return snapshot(output)
}
