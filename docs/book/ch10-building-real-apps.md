# Chapter 10: Building Real Apps

You now know every piece of Magic: safe control flow, errors with `?` and `defer`, GC-free memory, linear types, capabilities, monomorphized traits, Z3 proofs, fuzzing, and simulation. Here is how they come together in real production apps.

## Packages, `magic.toml`, and `magic.lock`

Start a project with `magic init`. The following example assumes you have a Magic package in `../ledger_core`.

```sh
magic init billing
cd billing
magic add ledger_core --path ../ledger_core
magic pkg check
```

Magic records each dependency in `magic.toml` and writes a deterministic **SHA-256 content hash** of all `.mg` files into `magic.lock`. Run `magic pkg check` in CI to catch any silent tampering or drift.

## Real HTTP/1.1 + Pure JSON APIs

Magic ships with a built-in HTTP/1.1 server and client (`needs { net }`) and a **pure** RFC-8259 JSON library (zero capabilities, full parity across VM, Native, and WebAssembly).

Keep your request router pure so every endpoint is unit-testable in milliseconds without opening a single socket:

```magic
struct Reply {
    status: i64
    body: str
}

fn route(method: str, path: str, body: str) -> Reply {
    if method == "GET" and path == "/health" {
        return Reply(status: 200, body: "{\"status\":\"ok\"}")
    }
    if method == "POST" and path == "/score" {
        let user = match json_get_str(body, "user") {
            Ok(v) => v
            Err(e) => return Reply(status: 400, body: f"{{\"error\":{json_escape(e)}}}")
        }
        let pts = match json_get_i64(body, "points") {
            Ok(v) => v
            Err(e) => return Reply(status: 400, body: f"{{\"error\":{json_escape(e)}}}")
        }
        return Reply(status: 200, body: f"{{\"user\":{json_escape(user)},\"bonus\":{pts * 2}}}")
    }
    return Reply(status: 404, body: "{\"error\":\"not_found\"}")
}

fn serve_once(addr: str) -> Result<i64, str> needs { net } {
    let srv = http_listen(addr)?
    defer http_close(srv)
    let conn = http_accept(srv)?
    let reply = route(http_req_method(conn), http_req_path(conn), http_req_body(conn))
    http_respond(conn, reply.status, "application/json", reply.body)?
    return Ok(reply.status)
}

test "pure router parses json and escapes replies" {
    let ok = route("POST", "/score", "{\"user\":\"ada\",\"points\":25}")
    assert ok.status == 200
    assert json_valid(ok.body)
    assert json_get_i64(ok.body, "bonus") == Ok(50)
    assert route("GET", "/nope", "").status == 404
}
```

For per-listener limits and worker loops using `http.next`, see the [HTTP reference](../stdlib.md#http-servers).

For services with path parameters, build a table with `std/router` and test
dispatch without a socket.

```magic
import std/router

test "route captures a user id" {
    let mut routes = router.new_router()
    router.add(mut routes, "GET", "/users/:id", "get_user")?
    let hit = router.dispatch(routes, "GET", "/users/42")
    assert hit.status == 200
    assert hit.handler == "get_user"
    assert hit.params.get("id") == Some("42")
}
```

Use `std/url` to parse URLs, forms, queries and cookies. Use `std/ws` to handle
WebSocket upgrades and frames over the transport you choose. `std/uuid` converts
UUIDv7 values to and from text or bytes, and `std/datetime` parses and formats
RFC 3339 timestamps. See the [standard library reference](../stdlib.md#web-and-timestamp-modules).

## Random-Access Binary Files

Need a write-ahead log, binary index, or paged storage engine? Magic gives you positioned binary reads and writes (`fs_open_rw`, `fs_pread`, `fs_pwrite`, `fs_size`, `fs_sync`) alongside pure UTF-8 conversion (`str_to_bytes`, `bytes_to_str`):

```magic
fn write_header(path: str, tag: str) -> Result<str, str> needs { fs } {
    let f = fs_open_rw(path)?
    defer fs_close(f)
    let raw = str_to_bytes(tag)
    fs_pwrite(f, 0, raw)?
    let _ = fs_sync(f)
    let back = fs_pread(f, 0, raw.len())?
    return bytes_to_str(back)
}

test "pure byte helpers round-trip utf-8" {
    let raw = str_to_bytes("MGDB01")
    assert raw.len() == 6
    assert bytes_to_str(raw) == Ok("MGDB01")
}
```

## Runnable Examples

The [HTTP service](../../examples/http_service.mg) uses `http.ServerConfig`
to set per-listener limits, `http.next` to dispatch reusable HTTP/1.1 exchanges
and `http.shutdown` to drain the listener. A request `Context` carries
cancellation to child operations. The [concurrent fetcher](../../examples/concurrent_fetcher.mg)
uses two scoped tasks and a shared result channel to collect whichever local
response finishes first.

For binary payloads, use `http_req_body_bytes` and `http_respond_bytes`.
TCP handles and byte-oriented reads and writes use the same API on the VM
and native builds. See the [example index](../../README.md#run-the-examples)
for all eight programs, including the [write-ahead log](../../examples/crash_safe_wal.mg).

## Shipping Native & WebAssembly

```sh
magic check main.mg --no-cache
magic test main.mg --seed 42
magic build --release main.mg -o app
magic build --wasm --fuel 500000 --mem-pages 32 lib.mg -o lib.wasm
```

One small language. Fast VM iteration while building, Z3 + `fuzz` + `magic sim` before merging, and tiny native or sandboxed WebAssembly binaries in production.
