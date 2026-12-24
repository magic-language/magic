import std/http as http

struct Change {
    id: str
    sku: str
    delta: i64
}

struct Entry {
    id: str
    sku: str
    delta: i64
    after: i64
}

struct Inventory {
    stock: Map<str, i64>
    seen: Map<str, Entry>
    failed: bool
}

struct Reply {
    code: i64
    body: str
}

fn apply_delta(current: i64, delta: i64) -> Result<i64, str> {
    requires current >= 0 and current <= 1000000
    requires delta >= -1000000 and delta <= 1000000
    ensures result.is_ok() => result.unwrap_or(0) == current + delta
    ensures result.is_ok() => result.unwrap_or(0) >= 0
    ensures result.is_ok() => result.unwrap_or(0) <= 1000000
    ensures result.is_err() => current + delta < 0 or current + delta > 1000000
    let proposed = current + delta
    if proposed < 0 or proposed > 1000000 {
        return Err("out of stock or capacity")
    }
    return Ok(proposed)
}

fn empty() -> Inventory {
    return Inventory(stock: {}, seen: {}, failed: false)
}

fn replay(data: str) -> Result<Inventory, str> {
    let s = empty()
    for line in data.lines() {
        let event = json_decode<Entry>(line)?
        if s.seen.contains(event.id) or event.id == "" or event.sku == "" or event.delta == 0 or event.delta < -1000000 or event.delta > 1000000 {
            return Err("invalid journal entry")
        }
        let after = apply_delta(s.stock.get(event.sku).unwrap_or(0), event.delta)?
        if after != event.after {
            return Err("journal balance mismatch")
        }
        s.stock.set(event.sku, after)
        s.seen.set(event.id, event)
    }
    return Ok(s)
}

fn problem(code: i64, message: str) -> Reply {
    return Reply(code: code, body: json_encode({"error": message}))
}

fn change(state: Mutex<Inventory>, c: Change, path: str) -> Reply needs { fs } {
    if c.id == "" or c.sku == "" or c.delta == 0 or c.delta < -1000000 or c.delta > 1000000 {
        return problem(422, "invalid movement")
    }
    lock state as mut s {
        if s.failed {
            return problem(503, "journal unavailable")
        }
        match s.seen.get(c.id) {
            Some(prev) {
                if prev.sku == c.sku and prev.delta == c.delta {
                    return Reply(code: 200, body: json_encode(prev))
                }
                return problem(409, "id reused")
            }
            None {
            }
        }
        match apply_delta(s.stock.get(c.sku).unwrap_or(0), c.delta) {
            Err(e) {
                return problem(409, e)
            }
            Ok(after) {
                let entry = Entry(id: c.id, sku: c.sku, delta: c.delta, after: after)
                let body = json_encode(entry)
                match fs_append_text(path, body + "\n") {
                    Err(e) {
                        s.failed = true
                        return problem(503, "journal unavailable")
                    }
                    Ok(n) {
                        s.stock.set(c.sku, after)
                        s.seen.set(c.id, entry)
                        return Reply(code: 201, body: body)
                    }
                }
            }
        }
    }
}

fn route(state: Mutex<Inventory>, method: str, uri: str, body: str, path: str) -> Reply needs { fs } {
    if method == "POST" and uri == "/moves" {
        match json_decode<Change>(body) {
            Ok(c) {
                return change(state, c, path)
            }
            Err(e) {
                return problem(400, e)
            }
        }
    }
    if method == "GET" and uri == "/stock" {
        let snapshot = lock state as s { s.stock }
        return Reply(code: 200, body: json_encode(snapshot))
    }
    return problem(404, "not found")
}

fn worker(ch: chan<Option<http.Request>>, state: Mutex<Inventory>, path: str) needs { net, async, io, fs } {
    while true {
        match recv(ch) {
            None {
                return
            }
            Some(req) {
                let r = route(state, req.method, req.path, req.body, path)
                match req.respond_json(r.code, r.body) {
                    Ok(n) {
                    }
                    Err(e) {
                        let _ = eprint(e)
                    }
                }
            }
        }
    }
}

fn serve(path: str) -> Result<i64, str> needs { net, io, async, fs } {
    let mut data = ""
    if fs_exists(path)? {
        data = fs_read_text(path)?
        if data != "" and not data.ends_with("\n") {
            return Err("truncated journal")
        }
    }
    let state = Mutex.new(replay(data)?)
    let srv = http.listen("127.0.0.1:0")?
    defer http.close(srv)
    let port = http.local_port(srv)?
    let ch: chan<Option<http.Request>> = chan(32)
    print(port)
    let mut accepted = 0
    scope {
        for i in 0..4 {
            spawn worker(ch, state, path)
        }
        accepted = http.serve(srv, ch, 4, 50)?
    }
    return Ok(accepted)
}

fn main() needs { net, io, async, fs } {
    match serve("stock.ndjson") {
        Ok(n) {
            print(f"accepted {n}")
        }
        Err(e) {
            let _ = eprint(e)
            exit(1)
        }
    }
}

test "bounds are inclusive" {
    assert apply_delta(5, -5) == Ok(0)
    assert apply_delta(5, -6).is_err()
    assert apply_delta(999999, 1) == Ok(1000000)
    assert apply_delta(1000000, 1).is_err()
}

test "recovery catches duplicated or inconsistent entries" {
    let line = "{\"id\":\"x\",\"sku\":\"z\",\"delta\":4,\"after\":4}\n"
    assert replay(line).is_ok()
    assert replay(line + line).is_err()
    assert replay("{\"id\":\"x\",\"sku\":\"z\",\"delta\":4,\"after\":3}").is_err()
}
