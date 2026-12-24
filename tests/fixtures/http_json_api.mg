struct Reply {
    status: i64
    body: str
}

fn build_echo(body: str) -> Result<str, str> {
    let name = json_get_str(body, "name")?
    let score = json_get_i64(body, "score")?
    return Ok(f"{{\"echo\":{json_escape(name)},\"score\":{score},\"doubled\":{score * 2}}}")
}

fn route(method: str, path: str, body: str) -> Reply {
    if method == "GET" and path == "/health" {
        return Reply(status: 200, body: "{\"status\":\"ok\"}")
    }
    if method == "POST" and path == "/echo" {
        match build_echo(body) {
            Ok(payload) {
                return Reply(status: 200, body: payload)
            }
            Err(msg) {
                return Reply(status: 400, body: f"{{\"error\":{json_escape(msg)}}}")
            }
        }
    }
    return Reply(status: 404, body: f"{{\"error\":\"not_found\",\"path\":{json_escape(path)}}}")
}

fn serve(addr: str) -> Result<i64, str> needs { net, io } {
    let srv = http_listen(addr)?
    let port = http_local_port(srv)?
    print(f"listening on http://127.0.0.1:{port}")
    while true {
        let conn = http_accept(srv)?
        let method = http_req_method(conn)
        let path = http_req_path(conn)
        let body = http_req_body(conn)
        let reply = route(method, path, body)
        http_respond(conn, reply.status, "application/json", reply.body)?
    }
    http_close(srv)
    return Ok(0)
}

fn main() needs { net, io } {
    match serve("127.0.0.1:18080") {
        Ok(code) {
            print(f"exited {code}")
        }
        Err(msg) {
            print(f"server error: {msg}")
        }
    }
}

test "GET /health returns ok json" {
    let r = route("GET", "/health", "")
    assert r.status == 200
    assert json_valid(r.body)
    assert json_get_str(r.body, "status") == Ok("ok")
}

test "POST /echo parses json and escapes reply" {
    let payload = "{\"name\":\"Ada \\\"L\\\"\",\"score\":21}"
    let r = route("POST", "/echo", payload)
    assert r.status == 200
    assert json_valid(r.body)
    assert json_get_str(r.body, "echo") == Ok("Ada \"L\"")
    assert json_get_i64(r.body, "score") == Ok(21)
    assert json_get_i64(r.body, "doubled") == Ok(42)
}

test "POST /echo rejects invalid json" {
    let r = route("POST", "/echo", "{bad")
    assert r.status == 400
    assert json_get_str(r.body, "error") == Ok("invalid json")
}

test "unknown route returns 404 json" {
    let r = route("GET", "/missing", "")
    assert r.status == 404
    assert json_get_str(r.body, "error") == Ok("not_found")
    assert json_get_str(r.body, "path") == Ok("/missing")
}
