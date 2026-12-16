fn command_stdin() -> Result<i64, str> {
    let n = input_stdin(0)
    if n == -1 {
        return Err("invalid UTF-8")
    }
    if n < 0 {
        return Err("stdin unavailable")
    }
    if n == 0 {
        return Ok(0)
    }
    let text = span(heap(n), n)
    if input_stdin(text) != n {
        return Err("cannot read text")
    }
    return Ok(text)
}

fn command_stdin_read_line() -> Result<Option<str>, str> {
    return Err("stdin_read_line is unsupported on wasm32")
}

fn command_args(shared: bool) -> Result<i64, str> {
    let n = input_args(0)
    if n == -1 {
        return Err("invalid UTF-8")
    }
    if n < 0 {
        return Err("arguments unavailable")
    }
    let data = heap(n)
    if n > 0 and input_args(span(data, n)) != n {
        return Err("arguments unavailable")
    }
    let mut count = 0
    for i in range(n) {
        if load_byte(data + i) == 0 {
            count = count + 1
        }
    }
    let items = heap(count * 8)
    let mut start = 0
    let mut index = 0
    for i in range(n) {
        if load_byte(data + i) == 0 {
            store_word(items + index * 8, span(data + start, i - start))
            start = i + 1
            index = index + 1
        }
    }
    if start != n {
        return Err("arguments unavailable")
    }
    let values = span(items, count)
    if shared {
        return Ok(list_init(values, 8, heap(24)))
    }
    return Ok(values)
}

fn command_eprint(text: i64) -> Result<i64, str> {
    let status = output_stderr(text)
    if status == -2 {
        return Err("stderr unavailable")
    }
    if status != 0 {
        return Err("cannot write stderr")
    }
    return Ok(length(text) + 1)
}
