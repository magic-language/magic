import std/http as http

struct Health {
    status: str
}

fn serve(listener: i64) -> Result<bool, str> needs { net, async, clock } {
    for _ in 0..2 {
        let request = http.next(listener)?
        let deadline = ctx_with_timeout(http_req_context(request), 500)
        if ctx_is_done(deadline) {
            http_close(request)
            return Err("request cancelled")
        }
        if http_req_method(request) == "GET" and http_req_path(request) == "/health" {
            let _ = http_respond(request, 200, "application/json", json_encode(Health(status: "ok")))?
        } else {
            let _ = http_respond(request, 404, "application/json", json_encode(Health(status: "missing")))?
        }
    }
    return http.shutdown(listener, 1000)
}

fn probe(url: str, done: chan<bool>) needs { net, async, clock } {
    let deadline: Context = ctx_with_timeout(ctx_background(), 2000)
    let healthy = http_request_ctx(deadline, "GET", url + "/health", {}, "")
    let missing = http_request_ctx(deadline, "GET", url + "/missing", {}, "")
    match healthy {
        Ok(first) {
            let (status, _, body) = first
            match missing {
                Ok(second) {
                    let (missing_status, _, _) = second
                    send(done, status == 200 and body == json_encode(Health(status: "ok")) and missing_status == 404)
                }
                Err(_) {
                    send(done, false)
                }
            }
        }
        Err(_) {
            send(done, false)
        }
    }
}

fn exercise() -> Result<bool, str> needs { net, async, clock } {
    let mut config: http.ServerConfig = http.default_config()
    config.max_body_bytes = 4096
    config.max_connections = 16
    let listener = http.listen_with("127.0.0.1:0", config)?
    defer http.close(listener)
    let port = http.local_port(listener)?
    let slash = "/"
    let url = f"http:{slash}{slash}127.0.0.1:{port}"
    let done: chan<bool> = chan(1)
    scope {
        spawn probe(url, done)
        assert serve(listener) == Ok(true)
    }
    return Ok(recv(done))
}

fn main() needs { net, async, clock, io } {
    assert exercise() == Ok(true)
    print("health=200 missing=404")
}
