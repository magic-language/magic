import std/http as http
import std/env as env

fn route(req: http.Request) needs { net } {
    if req.path == "/health" and (req.method == "GET" or req.method == "HEAD") {
        let _ = req.respond_text(200, "ok")
    } else if req.path == "/echo" and req.method == "POST" {
        let _ = req.respond(200, {"Content-Type": "application/octet-stream"}, req.body_bytes)
    } else if req.path == "/query" and req.method == "GET" {
        let _ = req.respond_text(200, req.query)
    } else if req.path == "/hdr" and req.method == "GET" {
        let _ = req.respond_text(200, req.header("X-Test"))
    } else {
        let _ = req.respond_text(404, "not found")
    }
}

fn worker(ch: Channel<Option<http.Request>>) needs { net, async } {
    let mut running = true
    while running {
        match recv(ch) {
            Some(req) { route(req) }
            None { running = false }
        }
    }
}

fn run(srv: i64) -> i64 needs { net, io, async } {
    match http.local_port(srv) {
        Ok(port) { print("READY:" + int_to_str(port)) }
        Err(err) {
            print(err)
            http.close(srv)
            return 1
        }
    }
    let ch: Channel<Option<http.Request>> = chan(16)
    let mut status: i64 = 0
    scope {
        let mut i: i64 = 0
        while i < 16 {
            spawn worker(ch)
            i += 1
        }
        match http.serve(srv, ch, 16, 25) {
            Ok(_) {}
            Err(err) {
                print(err)
                status = 1
            }
        }
        http.close(srv)
    }
    return status
}

fn main() -> i64 needs { net, io, async, env } {
    let addr = env.get("HTTP_TEST_LISTEN_ADDR").unwrap_or("127.0.0.1:0")
    match http.listen(addr) {
        Ok(srv) { return run(srv) }
        Err(err) {
            print(err)
            return 1
        }
    }
}
