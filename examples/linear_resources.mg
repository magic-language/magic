linear struct Listener {
    raw: i64
}

drop Listener(move listener) needs { net } {
    http_close(listener.raw)
    consume(move listener)
}

fn monitor(raw: i64, configured: Result<bool, str>) -> Result<bool, str> needs { net } {
    scoped let listener = Listener(raw: raw)
    assert http_local_port(listener.raw)? > 0
    let enabled = configured?
    return Ok(enabled)
}

fn exercise() -> Result<bool, str> needs { net } {
    let failed = http_listen("127.0.0.1:0")?
    assert monitor(failed, Err("probe setup failed")) == Err("probe setup failed")
    assert http_local_port(failed).is_err()
    let healthy = http_listen("127.0.0.1:0")?
    assert monitor(healthy, Ok(true))?
    assert http_local_port(healthy).is_err()
    return Ok(true)
}

fn main() needs { net, io } {
    assert exercise() == Ok(true)
    print("listeners closed on success and error")
}
