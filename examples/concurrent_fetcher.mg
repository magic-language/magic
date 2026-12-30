import std/http as http

fn mock(listener: i64) needs { net } {
    for _ in 0..2 {
        let request = http.next(listener).unwrap_or(-1)
        assert request >= 0
        let body = if http_req_path(request) == "/stock" { "18" } else { "2" }
        assert http_respond(request, 200, "text/plain", body).is_ok()
    }
}

fn fetch(parent: Context, url: str, results: chan<Result<str, str>>) needs { net, async, clock } {
    let deadline = ctx_with_timeout(parent, 1500)
    let response = http_request_ctx(deadline, "GET", url, {}, "")
    match response {
        Ok(value) {
            let (status, _, body) = value
            if status == 200 {
                let _ = chan_send_ctx(parent, results, Ok(body))
            } else {
                let _ = chan_send_ctx(parent, results, Err("unexpected status"))
            }
        }
        Err(err) {
            let _ = chan_send_ctx(parent, results, Err(err))
        }
    }
}

fn select_results(deadline: Context, results: chan<Result<str, str>>) -> Result<i64, str> needs { async } {
    let mut total = 0
    for _ in 0..2 {
        let response = chan_recv_ctx(deadline, results)?
        let text = response?
        match str_view(text).parse_i64() {
            Some(value) {
                total += value
            }
            None {
                return Err("invalid quantity")
            }
        }
    }
    return Ok(total)
}

fn exercise() -> Result<i64, str> needs { net, async, clock } {
    let mut config = http.default_config()
    config.read_timeout_ms = 1000
    let listener = http.listen_with("127.0.0.1:0", config)?
    defer http.close(listener)
    let port = http.local_port(listener)?
    let slash = "/"
    let base = f"http:{slash}{slash}127.0.0.1:{port}"
    let deadline = ctx_with_timeout(ctx_background(), 2000)
    let results: chan<Result<str, str>> = chan(2)
    let mut total: Result<i64, str> = Err("no responses")
    scope {
        spawn mock(listener)
        spawn fetch(deadline, base + "/stock", results)
        spawn fetch(deadline, base + "/reserved", results)
        total = select_results(deadline, results)
        let inherited = ctx_with_cancel(deadline)
        ctx_cancel(deadline)
        assert ctx_err(inherited) == Some("cancelled")
        let _ = http.shutdown(listener, 1000)
    }
    return total
}

fn main() needs { io, net, async, clock } {
    assert exercise() == Ok(20)
    print("stock plus reserved=20")
}
