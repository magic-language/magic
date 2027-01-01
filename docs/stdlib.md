# Standard Library Reference

Many helpers work across the VM, native `--dev` and `--release` builds, and WebAssembly. The sections below call out target limits for host APIs and collections.

## Strings (`str`) and String Builders (`StrBuf`)

Strings are immutable UTF-8 byte sequences with byte-indexed operations. Comparisons (`<`, `<=`, `>`, `>=`, `==`, `!=`) use UTF-8 byte order.

| Operation | Return Type | Notes |
| --- | --- | --- |
| `s.len()` / `str_len(s)` | `i64` | Byte length |
| `s.is_empty()` | `bool` | `true` when `s.len() == 0` |
| `s.as_bytes()` / `str_to_bytes(s)` | `[u8]` | Copies UTF-8 string bytes into a `[u8]` list (pure, Wasm-safe) |
| `s.trim()` / `str_trim(s)` | `str` | Trims leading & trailing Unicode whitespace |
| `s.to_lower()` | `str` | ASCII lowercase (`A`–`Z` -> `a`–`z`) |
| `s.to_upper()` | `str` | ASCII uppercase (`a`–`z` -> `A`–`Z`) |
| `s.replace(from, to)` | `str` | Replaces all non-overlapping occurrences; if `from == ""`, returns `s` |
| `s.repeat(n)` | `str` | Repeats `s` `n` times (`""` when `n <= 0`; traps on overflow) |
| `s.starts_with(p)` / `str_starts_with(s, p)` | `bool` | Prefix check |
| `s.ends_with(suf)` | `bool` | Suffix check |
| `s.contains(sub)` / `str_contains(s, sub)` | `bool` | Substring check |
| `s.find(sub)` / `str_find(s, sub)` | `i64` | First byte offset or `-1` |
| `s.byte_at(i)` / `str_byte_at(s, i)` | `i64` | Unsigned byte value `0..=255` or `-1` out of range |
| `s.find_byte(b, start)` / `str_find_byte(s, b, start)` | `i64` | Byte offset from `start` or `-1` |
| `s.slice(start, end)` / `str_slice(s, start, end)` / `s[a..b]` / `s[a..]` / `s[..b]` | `str` | Clamped UTF-8 slice (replaces split code points with U+FFFD) |
| `s.concat(other)` / `str_concat(a, b)` | `str` | Concatenation (also `a + b` and `s += rhs`) |
| `s.lines()` | `[str]` | LF/CRLF lines without trailing empty line; zero-alloc in `for line in s.lines()` |
| `s.split(sep)` | `[str]` | Splits preserving empty fields; zero-alloc in `for p in s.split(sep)` and `s.split(sep)[0]` |
| `str_join(parts, sep)` | `str` | Joins `[str]` elements with `sep` (pure, full VM + Native + Wasm parity) |
| `s.parse_i64()` | `Option<i64>` | Strict optional-sign ASCII decimal; `None` on bad syntax/overflow |
| `s.parse_f64()` | `Option<f64>` | Strict finite ASCII decimal/scientific float; `None` on bad syntax, `NaN`, `inf`, or overflow |
| `s.to_int()` / `str_to_int(s)` | `i64` | Trimmed signed decimal; `-1` on failure |
| `parse_i64(s)` | `i64` | Prefix decimal parse with wrapping arithmetic |
| `to_str(x)` / `int_to_str(n)` | `str` | Formats any non-void value (structs, lists, sorted maps) |
| `fmt_f64(x, decimals)` | `str` | Fixed-precision decimal formatting |
| `str_to_bytes(s)` | `[u8]` | Copies UTF-8 string bytes into a `[u8]` list (pure, Wasm-safe) |
| `bytes_to_str(b)` | `Result<str, str>` | Validates UTF-8 bytes and returns `Ok(str)` or `Err("invalid utf-8")` (pure, Wasm-safe) |

`StrBuf` provides a growable UTF-8 builder:

- `StrBuf.new(cap: i64) -> StrBuf`
- `sb.push(s: str)`
- `sb.push_i64(n: i64)`
- `sb.push_byte(b: i64)`
- `sb.len() -> i64`
- `sb.to_str() -> str` (returns an immutable snapshot)

## Lists (`[T]`) and Arena Slices

Create growable lists with literals `[1, 2, 3]` or typed empty literals `let mut xs: [i64] = []`, or fixed-length scratch slices inside `arena { ... }` with `arena.slice(n, init)`.

| Operation | Return Type | Notes |
| --- | --- | --- |
| `xs[i]`, `xs[i] = v` | `T` / `void` | Bounds-checked indexing; aliases see mutations |
| `xs[a..b]`, `xs[a..]`, `xs[..b]` | `[T]` | Returns a fresh `[T]` copy of `a..b`; traps cleanly on `a < 0`, `a > len`, `b < a`, or `b > len` |
| `for x in xs.view(start, end)` |  -  | Zero-copy, zero-allocation loop over `xs[start..end]` with a single upfront bounds check; mutating `xs` inside the loop is statically rejected (`[cannot_mutate_viewed]`), and calling `.view(...)` outside a `for` iterable is rejected (`[view_loop_only]`) |
| `xs.len()` / `len(xs)` | `i64` | Element count |
| `xs.is_empty()` | `bool` | `true` when `xs.len() == 0` |
| `xs.push(v)` | `void` | Appends in place; aliases observe new length |
| `xs.extend(other)` | `void` | Bulk-appends all elements of `other` in place (safe for `xs.extend(xs)`) |
| `xs.copy()` | `[T]` | Returns an independent shallow heap copy (mutations do not alias `xs`; scalar arena slices copy safely out of `arena`) |
| `xs.pop()` | `Option<T>` | Removes and returns `Some(last)`, or `None` if empty |
| `xs.contains(v)` | `bool` | Value equality search across scalars, `bool`, `str`, structs, enums, tuples |
| `xs.join(sep)` / `str_join(xs, sep)` | `str` | Joins `[str]` elements with `sep` (pure, VM + Native + Wasm parity) |
| `xs.sort()` | `void` | In-place ascending sort for numbers, `bool`, `str` (NaNs last) |
| `xs.sort_by(cmp)` | `void` | In-place sort using a pure named `fn cmp(a: T, b: T) -> bool` |
| `xs.map(f)` / `xs.filter(f)` | `[U]` / `[T]` | VM higher-order transforms with lambda or named fn |
| `xs.any(f)` / `xs.sum()` | `bool` / `i64` | Predicate check / checked integer sum |

## Borrowed text and bytes

`bytes_view(data)` returns a `BytesView` over `[u8]`. `str_view(text)`
returns a `StrView` over a string. Use `slice(start, end)`, `split_once(byte)`
or `find_byte(byte, start)` to parse without copying. `BytesView.utf8()`
validates a byte span and returns `Option<StrView>`. Both types use byte offsets.
Preserve the lifetime of the backing value, or call `to_owned()` before
returning the contents. See the [log analyzer](../examples/log_analyzer_cli.mg).

## Maps (`Map<K, V>`)

Keys may be any integer type, `str`, `bool`, or `Idx<T>`. Create with `{"a": 1}`, `let m: Map<str, i64> = {}`, or `Map.new()`.

| Operation | Return Type | Notes |
| --- | --- | --- |
| `m.set(k, v)` / `m.insert(k, v)` | `void` | Insert or overwrite |
| `m.add(k, delta)` | `void` | Single-probe checked increment for integer values |
| `m.get(k)` | `Option<V>` | `Some(v)` if present, `None` otherwise |
| `m.contains(k)` / `m.contains_key(k)` | `bool` | Key presence test |
| `m.remove(k)` | `void` | Removes entry if present |
| `m.len()` | `i64` | Live entry count |
| `m.is_empty()` | `bool` | `true` when `m.len() == 0` |
| `m.keys()` | `[K]` | Sorted ascending snapshot (UTF-8 byte order for `str`) |
| `m.values()` | `[V]` | Values snapshot in deterministic ascending key order matching `m.keys()` |
| `m.copy()` | `Map<K, V>` | Returns an independent shallow copy preserving all live entries |
| `m.reserve(total)` | `Result<bool, str>` | Ensures room for at least `total` live entries and returns `Ok(true)`. Existing entries and aliases are preserved. Invalid or unallocatable capacities return an error. |
| `m.capacity()` | `i64` | Total live entries the map can hold before it needs to grow. |

`reserve` and `capacity` are available on the VM and native targets. An existing allocation is kept when `total` is smaller than its capacity.

## Sets (`Set<T>`)

Elements may be any integer type, `str`, `bool`, or `Idx<T>` (the same hashable key types supported by `Map`). Create with `let s: Set<str> = Set.new()`, `Set<i64>.new()`, or `Set.new()` (inferred from context or first `.insert(...)`). Supports structural equality (`==`, `!=`), `for x in s`, `Channel<T>` / `Mutex<T>` deep-clone, and formatting across VM, Native, and Wasm.

| Operation | Return Type | Notes |
| --- | --- | --- |
| `s.insert(v)` | `bool` | Single-probe insert; returns `true` if newly inserted, `false` if already present |
| `s.contains(v)` | `bool` | Element membership test |
| `s.remove(v)` | `bool` | Removes element if present; returns `true` if removed, `false` otherwise |
| `s.len()` / `len(s)` | `i64` | Live element count |
| `s.is_empty()` | `bool` | `true` when `s.len() == 0` |
| `s.items()` | `[T]` | Sorted ascending snapshot (deterministic order matching `Map.keys()`) |
| `s.copy()` | `Set<T>` | Returns an independent shallow copy |
| `for x in s { ... }` |  -  | Iterates over `s.items()` in deterministic ascending order |

## Typed Tables (`Table<T>` & `Idx<T>`)

Append-only contiguous growable slab storage indexed by compact 4-byte `u32` typed handles (`Idx<T>`). Ideal for ASTs, IRs, graphs, and scene trees without `Option` unwrapping, raw integer ID mixups, or fixed capacities:

| Operation | Return Type | Notes |
| --- | --- | --- |
| `Table.new()` / `Table<T>.new()` | `Table<T>` | Creates an empty growable typed table (rejects `linear` types with `[linear_in_table]` and arena-scoped values with `[arena_escape]`) |
| `t.add(val)` | `Idx<T>` | Appends `val` to contiguous storage and returns its 4-byte `Idx<T>` handle (traps cleanly at `u32::MAX`) |
| `t[idx]` | `T` | Direct O(1) bounds-checked read (no `Option`; indexing with `Idx<U>` for `U != T` fails with `[type_mismatch]`) |
| `t[idx] = val` | `void` | O(1) bounds-checked in-place update (requires mutable `t`) |
| `t.len()` / `len(t)` | `i64` | Element count |
| `t.is_empty()` | `bool` | `true` when `t.len() == 0` |
| `t.copy()` | `Table<T>` | Independent shallow snapshot |
| `for item in t { ... }` |  -  | Iterates elements `0..t.len()` |
| `t1 == t2`, `t1 != t2` | `bool` | Structural element-by-element equality |
| `idx.raw()` | `u32` | Read-only raw 32-bit index; `Idx<T>` is copyable (4 bytes, allowed in recursive `enum`/`struct`), supports `==`/`!=`, displays as `Idx(n)`, and works as a `Map`/`Set` key |

## Generational Pools (`Pool<T>` & `Id<T>`)

Fixed-capacity generational arenas for safe long-lived handles without GC or lifetimes:

- `Pool.new(cap)` / `Pool<T>.new(cap)` -> `Pool<T>`
- `pool.insert(val) -> Option<Id<T>>` (`None` when full; reuses freed slots with incremented generation)
- `pool.get(id) -> Option<T>` (`None` on stale handles)
- `pool.set(id, val) -> bool` (updates live slot in place; `false` if stale)
- `pool.remove(id) -> Option<T>`
- `pool.len() -> i64`, `pool.cap() -> i64`
- `id.index -> i64`, `id.gen -> i64`, `id1 == id2`

## Math, Bitwise, and Wrapping Arithmetic

- **Math:** `sqrt(x)` (`f32`/`f64`), `sin(x: f64) -> f64`, `cos(x: f64) -> f64`, `abs(x)` (signed int or float), `min(a, b)`, `max(a, b)`, `clamp(x, lo, hi)` (polymorphic numeric).
- **Bitwise:** `&`, `|`, `^`, `<<`, `>>` (arithmetic shift on signed ints, logical on unsigned; traps on shift `< 0` or `>= bit_width`).
- **Wrapping integer ops** (`i32`, `i64`, `u32`, `u64`  -  never trap, exact 2's-complement wrap across VM, native C, and Wasm):
  - `wrapping_add(a, b)`
  - `wrapping_sub(a, b)`
  - `wrapping_mul(a, b)`
- **Exact binary bit & little-endian helpers** (pure, 0 capabilities, 100% VM + Native + Wasm parity):
  - `u32.to_le_bytes() -> [u8]`, `u64.to_le_bytes() -> [u8]`, `i32.to_le_bytes() -> [u8]`, `i64.to_le_bytes() -> [u8]`
  - `f32.to_le_bytes() -> [u8]`, `f64.to_le_bytes() -> [u8]`
  - `f32.to_bits() -> u32`, `f64.to_bits() -> u64`
  - `f32_from_bits(bits: u32) -> f32`, `f64_from_bits(bits: u64) -> f64`
- **Optimization barrier:** `black_box(x)` (all numeric types).

## Command Line & Standard I/O (`needs { io }`)

| Call | Return Type | Notes |
| --- | --- | --- |
| `args()` | `Result<[str], str>` | Arguments excluding executable name |
| `read_stdin()` | `Result<str, str>` | Reads remaining UTF-8 stdin through EOF |
| `stdin_read_line()` | `Result<Option<str>, str>` | Reads one UTF-8 line from stdin with trailing `\n`/`\r\n` stripped; returns `Ok(None)` on EOF (`Err` on wasm32) |
| `print(a, b, ...)` | `void` | Space-separated values + newline to stdout |
| `eprint(msg)` | `Result<i64, str>` | Writes line + newline to stderr, returns bytes written |
| `exit(code: u8)` | `void` | Exits immediately with status code |
| `signal_should_stop()` | `bool` | Installs `SIGINT`/`SIGTERM` handler once; returns `true` after stop signal (host-only) |

## Filesystem (`needs { fs }`  -  Host Only, Forbidden in Wasm)

High-level text & atomic checkpoint helpers:

| Call | Return Type | Notes |
| --- | --- | --- |
| `fs_read_text(path)` | `Result<str, str>` | Reads entire UTF-8 file |
| `fs_write_text(path, text)` | `Result<i64, str>` | Creates or truncates file; returns bytes written |
| `fs_write_text_sync(path, text)` | `Result<i64, str>` | Creates or truncates file and calls `fsync` before closing |
| `fs_append_text(path, text)` | `Result<i64, str>` | Appends and calls `fsync` before closing |
| `fs_read_bytes(path)` | `Result<[u8], str>` | Reads entire file as raw bytes `[u8]` without UTF-8 validation |
| `fs_write_bytes(path, data)` | `Result<i64, str>` | Creates or truncates file and writes all bytes from `data`; returns bytes written |
| `fs_rename(from, to)` | `Result<bool, str>` | Atomic POSIX rename (`Ok(true)` on success) |
| `fs_exists(path)` | `Result<bool, str>` | `Ok(false)` if missing; lookup errors return `Err` |
| `fs_remove(path)` | `i64` | Removes file; returns `0` on success, `-1` on failure |
| `fs_mkdir_all(path)` | `Result<bool, str>` | Creates directory and missing parents recursively (`Ok(true)`) |
| `fs_list_dir(path)` | `Result<[str], str>` | Deterministically sorted entry names excluding `.` and `..` |
| `fs_is_dir(path)` | `bool` | Returns `true` if `path` exists and is a directory |
| `fs_stat_size(path)` | `Result<i64, str>` | Returns file byte size via `stat` without opening a handle |
| `fs_chmod(path, mode)` | `Result<bool, str>` | Sets POSIX file permissions (`0..=0o7777`; `Ok(true)` on success) |
| `fs_create_private(path, data)` | `Result<i64, str>` | Atomically creates a `0600` temp file (`O_CREAT \| O_EXCL \| O_RDWR`), writes `data`, calls `fsync`, and renames onto `path` |
| `fs_write_atomic(path, data)` | `Result<i64, str>` | Atomically writes `data` to a `0644` temp file in the same directory, calls `fsync`, and renames onto `path` |

Random-access binary `File` I/O (`needs { fs }`, `[u8]` buffers):

| Call | Return Type | Notes |
| --- | --- | --- |
| `fs_open_rw(path)` | `Result<File, str>` | Opens or creates file for read/write without truncating (`O_RDWR \| O_CREAT`, mode `0644`) |
| `fs_pread(f, offset, len)` | `Result<[u8], str>` | Reads up to `len` bytes at `offset` (empty `[u8]` at EOF; `Err` on negative offset/len or closed file) |
| `fs_pwrite(f, offset, data)` | `Result<i64, str>` | Writes all bytes of `data` at `offset`; returns bytes written |
| `fs_size(f)` | `Result<i64, str>` | Returns current file byte size via `fstat` |

Low-level buffered `File` handle operations:

- `fs_open_write(path) -> File`, `fs_open_read(path) -> File`
- `fs_write_i64_buf(f, buf: [i64], count: i64) -> i64`
- `fs_read_i64_buf(f, buf: [i64], max_count: i64) -> i64`
- `fs_sync(f) -> i64` (calls `fsync`; returns `0` on success, `-1` on closed file)
- `fs_close(f)`

## Environment (`needs { env }`  -  Host Only, Forbidden in Wasm)

- `env_get(key: str) -> Option<str>`  -  reads process environment variable (`Some(val)` if set, `None` if unset; rejected by `magic isolate` unless `--allow env` and always rejected by `--wasm` with `[wasm_capability_denied]`).

## Clocks (`needs { clock }`)

- `now_ms() -> i64`  -  wall/deterministic test clock in milliseconds (controllable via `test "..." with fake_clock(start_ms)` and `advance_clock(delta_ms)`).
- `sleep_ms(ms: i64) -> void`  -  sleeps for `ms` milliseconds (advances deterministic `fake_clock` in `test` blocks without blocking).
- `clock_us() -> i64`  -  monotonic microsecond timer for benchmarking.

## Pure RFC-8259 JSON (No Capabilities, Full VM + Native + Wasm Parity)

| Call | Return Type | Notes |
| --- | --- | --- |
| `json_valid(s)` | `bool` | Strict RFC-8259 JSON validation |
| `json_get_str(obj, key)` | `Result<str, str>` | Unescapes string value for `key` |
| `json_get_i64(obj, key)` | `Result<i64, str>` | Extracts exact `i64` integer for `key` |
| `json_get_bool(obj, key)` | `Result<bool, str>` | Extracts boolean value for `key` |
| `json_get_raw(obj, key)` | `Result<str, str>` | Extracts raw JSON slice for nested object/array |
| `json_array_items(arr)` | `Result<[str], str>` | Splits a JSON array into raw element strings |
| `json_escape(s)` | `str` | Produces a quoted RFC-8259 JSON string literal |
| `json_parse_str(raw)` | `Result<str, str>` | Unescapes a raw RFC-8259 JSON string literal |
| `json_encode(val)` | `str` | Serializes scalars, `str`, unit `enum` (`@json(lowercase\|UPPERCASE\|snake_case)` or exact), `Option<T>`, `[T]`, `Map<str, V>` (sorted keys), and `struct` values (declaration field order, respecting `@json("wire")` renames) to deterministic RFC-8259 JSON |
| `json_decode<T>(s)` | `Result<T, str>` | Parses strict RFC-8259 JSON into `T` with `@json("wire", default: expr)` renames and missing-field defaults (`Option<U>` defaults to `None` when absent or `null`), unit enum codecs, and nested path error diagnostics (e.g. `pipeline.jobs[1].timeout_ms: expected integer`) |

## TCP and HTTP

Network operations require `net` and use the same API on the VM and native
targets. The [HTTP service](../examples/http_service.mg) binds loopback and
exercises JSON responses and graceful shutdown. Use `http_client_open_bytes`
for streaming a response to a request with a binary body. It accepts the
same arguments as `http_client_open`, with a `[u8]` body. Use
`http_client_read` to read response bytes and `http_client_close` to release
the client handle.

- **Raw TCP:** `tcp_connect(addr: str) -> Result<i64, str>` (`host:port`), `tcp_read(conn: i64, max_bytes: i64) -> Result<[u8], str>` (empty `[u8]` on EOF), `tcp_write(conn: i64, data: [u8]) -> Result<i64, str>`, `tcp_set_timeout(conn: i64, ms: i64) -> Result<bool, str>` (`<= 0` clears timeout), `tcp_close(conn: i64)`.
- **Server:** `http_listen(addr) -> Result<i64, str>` (supports `"127.0.0.1:0"`, sets `SO_REUSEADDR` and `FD_CLOEXEC`), `http_local_port(srv) -> Result<i64, str>`, `http_accept(srv) -> Result<i64, str>` (accepts arbitrary binary request bodies), `http_accept_timeout(srv, timeout_ms) -> Result<Option<i64>, str>` (polls listener up to `timeout_ms`; returns `Ok(None)` on timeout or signal interrupt and ignores empty speculative preconnect closes), `http_req_method(conn) -> str`, `http_req_path(conn) -> str` (path before `?`), `http_req_query(conn) -> str` (query string after `?`, empty if none), `http_req_body(conn) -> str` (UTF-8 lossy if binary), `http_req_body_bytes(conn) -> [u8]` (lossless raw body bytes), `http_req_header(conn, name) -> str` (case-insensitive), `http_req_headers(conn) -> Map<str, str>` (all headers, lowercased keys), `http_respond(conn, status, content_type, body) -> Result<i64, str>`, `http_respond_bytes(conn, status, content_type, body: [u8]) -> Result<i64, str>`, `http_respond_full(conn, status, headers: Map<str, str>, body: [u8]) -> Result<i64, str>` (custom headers + binary body), `http_close(srv)`.
- **SSE / Chunked Streaming:** `http_stream_start(conn, status, content_type) -> Result<bool, str>` (sends `Transfer-Encoding: chunked` and `Cache-Control: no-cache`, flushes immediately), `http_stream_write(conn, chunk: str) -> Result<i64, str>` (writes and flushes one HTTP chunk), `http_stream_end(conn)` (ends the response by writing `0\r\n\r\n` when the response has a chunked body). Use `http_stream_start_keep_alive(conn, status, content_type)` to allow reuse after the final chunk on an eligible HTTP/1.1 connection. The regular `http_stream_start` closes the connection when the response ends.
- **Client (HTTP & HTTPS via shared thread-safe OpenSSL `SSL_CTX` with `SSL_MODE_RELEASE_BUFFERS`, SNI + cert verification):** `http_get(url) -> Result<str, str>`, `http_post(url, content_type, body) -> Result<str, str>`, `http_request(method, url, headers: Map<str, str>, body) -> Result<(i64, Map<str, str>, str), str>` (30s default end-to-end deadline), `http_request_timeout(method, url, headers: Map<str, str>, body, timeout_ms: i64) -> Result<(i64, Map<str, str>, str), str>` (enforces an overall wall-clock deadline across connect, TLS handshake, write, and read; `<= 0` defaults to 30000ms).
- **Streaming Client (`needs { net }`):** `http_client_open(method, url, headers: Map<str, str>, body, timeout_ms: i64) -> Result<(i64, i64, Map<str, str>), str>` (opens HTTP/HTTPS stream, reads only through response headers, detects chunked/`Content-Length`/EOF/HEAD/204/304 framing, returns `(handle, status, lowercased_headers)`), `http_client_read(handle: i64, max_bytes: i64, timeout_ms: i64) -> Result<[u8], str>` (returns as soon as `>= 1` decoded body byte is available, `Ok([])` on clean EOF, `Err("timeout")` without closing or corrupting the stream), `http_client_close(handle: i64)` (idempotent close; frees per-connection `SSL *`, socket, and buffer).

### HTTP servers

Import `std/http as http`. `http.default_config()` returns an `http.ServerConfig` with these fields, all of type `i64`.

| Field | Default | Behavior |
| --- | --- | --- |
| `max_body_bytes` | 16,777,216 | Maximum decoded request body size. Zero permits requests with an empty body. |
| `read_timeout_ms` | 10,000 | Read budget for the request. Progress does not restart the budget. |
| `write_timeout_ms` | 5,000 | Write budget for a response. |
| `idle_timeout_ms` | 30,000 | Time to wait for another request on a reusable connection. |
| `max_connections` | 1,024 | Maximum live connections, including idle connections. |

`http.listen_with(addr, config) -> Result<i64, str>` binds a listener with those limits. Timeouts and the connection limit must be positive. `http.listen(addr)` uses the defaults, and `http.local_port(srv)` reports the port bound by the listener.

- `http.next(srv) -> Result<i64, str>` waits for a complete request and returns its exchange handle. Run it directly in workers and use the `http_req_*` accessors to read the fields you need. Respond or call `http_close(conn)` to release the exchange.
- `http.serve(srv, ch, workers, poll_ms) -> Result<i64, str>` sends `Some(Request)` values to a `Channel<Option<http.Request>>` and one `None` per worker when it exits. It requires `net`, `io`, and `async`. A slow upload can wait while ready requests on fresh or reused sockets are dispatched.
- `http.shutdown(srv, grace_ms) -> Result<bool, str>` stops admission, closes idle sockets, and lets dispatched responses finish. A grace period of zero skips the wait. At expiry it closes unfinished exchanges and returns `Err("drain timeout")` if dispatched work remained. Blocked workers can exit on `Err("server shut down")`. Call `http.close(srv)` after shutdown to release the listener handle.
- `http.listen_owned(addr) -> Result<http.Listener, str>` and `http.accept_owned(mut listener) -> Result<http.Connection, str>` give you linear handles with default listener settings. Use `port_owned` and `path_owned` to read their fields. Pass the listener as `move listener` to `http.close_listener`. Pass a connection as `move conn` to `http.respond_owned` or `http.close_connection`. The checker requires a consuming path for each handle.

### Outbound keep-alive

Buffered helpers such as `http.request`, `http.get`, `http.post`, and `http_request_ctx` can reuse an HTTP or HTTPS connection in the same process. The pool matches the scheme, host and port. It keeps up to 64 idle connections and checks a 60-second idle limit on pool access. Reuse requires a fully read, cleanly framed response that permits persistence. `Connection: close`, EOF-delimited bodies and failed exchanges close the connection. HTTPS reuse keeps the established TLS session and still verifies the host and certificate on new connections. Use `http.open_stream` for incremental reads and call `stream.close()` when finished.

## Pure Crypto & Encodings (No Capabilities, Full VM + Native + Wasm Parity)

| Call | Return Type | Notes |
| --- | --- | --- |
| `sha256_bytes(data: [u8])` | `[u8]` | 32-byte raw FIPS 180-4 SHA-256 digest |
| `sha256_hex(s: str)` | `str` | 64-char lowercase hex SHA-256 digest of UTF-8 `s` |
| `hmac_sha256(key: [u8], msg: [u8])` | `[u8]` | 32-byte raw RFC 2104 / RFC 4231 HMAC-SHA256 |
| `hmac_sha256_hex(key: str, msg: str)` | `str` | 64-char lowercase hex HMAC-SHA256 |
| `const_time_eq(a: str, b: str)` | `bool` | Constant-time byte comparison |
| `ed25519_public_key(seed: [u8])` | `Result<[u8], str>` | Derives 32-byte RFC 8032 Ed25519 public key from 32-byte seed |
| `ed25519_sign(seed: [u8], msg: [u8])` | `Result<[u8], str>` | Signs `msg` with 32-byte RFC 8032 seed, returning 64-byte signature |
| `ed25519_verify(pubkey: [u8], msg: [u8], sig: [u8])` | `bool` | Strict RFC 8032 Ed25519 verification (never traps on bad lengths or encodings) |
| `hex_encode(data: [u8])` | `str` | Lowercase hexadecimal encoding |
| `hex_decode(s: str)` | `Result<[u8], str>` | Case-insensitive hex decoding; rejects odd length or bad chars |
| `base64_encode(data: [u8])` | `str` | Standard RFC 4648 Base64 with `=` padding |
| `base64_decode(s: str)` | `Result<[u8], str>` | Strict RFC 4648 Base64 decoding with canonical padding check |
| `base64url_encode(data: [u8])` | `str` | URL-safe RFC 4648 Base64 (`-`, `_`) without `=` padding |
| `base64url_decode(s: str)` | `Result<[u8], str>` | Strict unpadded URL-safe Base64 decoding |
| `url_encode(s: str)` | `str` | RFC 3986 percent-encoding (unreserved `A-Za-z0-9-._~`) |
| `url_decode(s: str)` | `Result<str, str>` | RFC 3986 percent-decoding with UTF-8 validation |

## OS CSPRNG (`needs { rand }`  -  Host Only, Forbidden in Wasm)

Rejected by `--wasm` with `[wasm_capability_denied]` and by `magic isolate` unless `--allow rand`. In `test` blocks, use `with rand` for OS random or `with rand(seed)` for deterministic seeded streams.

| Call | Return Type | Notes |
| --- | --- | --- |
| `rand_bytes(n: i64)` | `Result<[u8], str>` | Reads `n` (`0..=1048576`) cryptographically secure bytes from `/dev/urandom` / `BCryptGenRandom` |
| `rand_u64()` | `u64` | Reads 8 cryptographically secure bytes as `u64` |

## Subprocesses (`needs { exec }`  -  Host Only, Forbidden in Wasm)

Rejected by `--wasm` with `[wasm_capability_denied]` and by `magic isolate` unless `--allow exec`. In `test` blocks, use `with exec`.

| Call | Return Type | Notes |
| --- | --- | --- |
| `exec_run(cmd, args, stdin_text, timeout_ms)` | `Result<(i64, str, str), str>` | Direct `execvp` spawn in its own process group (`setpgid`), feeds `stdin_text` then closes stdin, captures `(exit_code, stdout, stderr)` (capped at 16 MiB per stream) without pipe deadlocks; `timeout_ms > 0` kills entire process group (`kill(-pid, SIGKILL)`) and returns `Err("timeout")` (`<= 0` = no timeout) |
| `exec_run_ex(cmd, args, cwd, env_map, stdin_text, timeout_ms)` | `Result<(i64, str, str), str>` | Like `exec_run`, with optional working directory `cwd` (when non-empty) and `Map<str, str>` environment overrides |
| `exec_spawn(cmd, args, cwd, env_map, clean_env, stdin_text)` | `Result<i64, str>` | Spawns `cmd` in its own process group with optional `cwd`, clean (`clean_env == true`) or overlaid environment, writes stdin, and returns a thread-safe handle |
| `exec_kill(handle)` | `bool` | Thread-safe immediate `SIGKILL` to the spawned process group (`true` if signaled, `false` if finished/unknown) |
| `exec_wait(handle, timeout_ms, max_bytes)` | `Result<(i64, str, str), str>` | Captures up to `max_bytes` per stream (`<= 0` defaults to 16 MiB), enforces `timeout_ms` (`Err("timeout")`) and `exec_kill` (`Err("cancelled")`), and reaps cleanly |

## Structured Concurrency and Cancellation

`scope { spawn worker(args...) }` joins its child tasks before leaving the scope. The VM schedules green tasks. Native builds on Linux x86-64 normally schedule stackful fibers on a work-stealing POSIX thread pool. Set `MAGIC_THREADS` to choose the worker count. Fiber waits for socket readiness, channels and timers yield to other tasks. Socket readiness uses `epoll`, and operations such as blocking DNS lookup can use a separate thread pool. Other native targets and builds with the pthread fallback enabled use a thread per task. Wasm does not support scoped tasks or contexts.

`chan(cap)` creates a bounded `Channel<T>` when `cap > 0` and a rendezvous channel when `cap == 0`. Use `send(ch, val)`, `recv(ch)`, or `recv_timeout(ch, timeout_ms)` inside a function with `async`.

For completion-order dispatch, write results from multiple producers to
one channel, as in the [concurrent fetcher](../examples/concurrent_fetcher.mg).
A `Context` can be passed between tasks. Children inherit cancellation and the earliest deadline in the parent chain. Cancelling a child leaves its parent and siblings live.

| Call | Capabilities | Result or effect |
| --- | --- | --- |
| `ctx_background()` | None | Permanent root `Context` |
| `ctx_with_cancel(parent)` | `async` | Child `Context` |
| `ctx_with_timeout(parent, ms)` | `async, clock` | Child `Context` with a deadline. A nonpositive timeout expires immediately. |
| `ctx_cancel(ctx)` | `async` | Cancels the context and its children. Cancelling the root has no effect. |
| `ctx_is_done(ctx)`, `ctx_err(ctx)` | `async` | Completion flag and first cause as `Option<str>`. The cause is `"cancelled"` or `"deadline exceeded"`. |
| `ctx_remaining_ms(ctx)` | `async, clock` | Remaining milliseconds. Returns zero when done or `-1` for a live context with no deadline. |
| `sleep_ctx(ctx, ms)` | `async, clock` | `Result<bool, str>` |
| `chan_recv_ctx(ctx, ch)`, `chan_send_ctx(ctx, ch, value)` | `async` | `Result<T, str>` and `Result<bool, str>` |
| `tcp_connect_ctx(ctx, addr)`, `tcp_read_ctx(ctx, conn, max_bytes)` | `async, net` | `Result<i64, str>` and `Result<[u8], str>` |
| `http_request_ctx(ctx, method, url, headers, body)` | `async, net` | `Result<(i64, Map<str, str>, str), str>` |
| `http_req_context(conn)`, `req.context()` | `net` | `Context` tied to the inbound exchange |

Context-aware operations can stop while waiting and return the cancellation or deadline cause. An inbound HTTP context is cancelled when its exchange ends, the server detects that its peer disconnected, or the listener starts shutdown.

## Embedded `std/*` Namespace Modules

The compiler resolves embedded modules on the CLI, in the LSP and in the browser
compiler. Use `import std/<name> as <alias>` to choose a namespace. The
[web and timestamp modules](#web-and-timestamp-modules) use the module name by
default. The modules below also support flat imports with `import std/<name>`.

- `import std/log as log` provides `log.write(level: str, event: str, fields: Map<str, str>) -> Result<i64, str>` with `io`. Valid levels are `debug`, `info`, `warn`, and `error`. Each successful call emits one flushed JSON line on stderr with `level`, `event`, and `fields`, and returns the UTF-8 byte count including the newline. An unrecognized level returns `Err("invalid log level")`.
- `import std/fs as fs` (`needs { fs }`): `read_text`, `write_text`, `write_text_sync`, `append_text`, `read_bytes`, `write_bytes`, `rename`, `exists`, `remove`, `mkdir_all`, `list_dir`, `is_dir`, `stat_size`, `mtime_ms`, `chmod`, `create_private`, `write_atomic`.
- `import std/http as http` (`needs { net }`):
  - See [HTTP servers](#http-servers) for `ServerConfig`, worker loops, shutdown and linear handles.
  - `struct Request { conn: i64, method: str, path: str, query: str, headers: Map<str, str>, body: str, body_bytes: [u8] }` with `req.header(name: str) -> str` (case-insensitive), `req.respond(status, headers, body)`, `req.respond_text(status, text)`, `req.respond_json(status, json_body)`.
  - `struct Response { status: i64, headers: Map<str, str>, body: str }`.
  - `struct SseEvent { event: str, data: str, id: str }` and `struct StreamResponse { handle: i64, status: i64, headers: Map<str, str>, pending: [u8], eof: bool }` with `stream.header(name: str) -> str`, `stream.read_chunk(max_bytes: i64, timeout_ms: i64) -> Result<[u8], str>`, `stream.next_sse(timeout_ms: i64) -> Result<Option<SseEvent>, str>` (incremental lossless-UTF-8 WHATWG SSE parser supporting `\r\n`/`\n`, `:comment`, multi-line `data:`, `event:`, `id:`, keep-alive blank blocks, and clean timeout resumption), and `stream.close()`.
  - `http.accept(srv) -> Result<Request, str>`, `http.accept_timeout(srv, timeout_ms) -> Result<Option<Request>, str>`, `http.upgrade(req, headers) -> Result<i64, str>` (sends `101 Switching Protocols` and transfers the underlying socket plus any buffered bytes to raw TCP), `http_stream_write_bytes(conn, chunk)` and `http_stream_finish(conn)` (non-buffering binary chunked streaming), `http.request(method, url, headers, body, timeout_ms) -> Result<Response, str>`, `http.get(url) -> Result<Response, str>`, `http.post(url, content_type, body) -> Result<Response, str>`, `http.open_stream(method, url, headers, body, timeout_ms) -> Result<StreamResponse, str>`.

Bounded concurrent HTTP server pattern (`scope { spawn ... }` + `Channel<Option<http.Request>>` + `http.serve`):

```magic
import std/http as http

fn worker(ch: Channel<Option<http.Request>>) needs { net, async } {
    while true {
        match recv(ch) {
            Some(req) {
                let _ = req.respond_text(200, "ok")
            }
            None { break }
        }
    }
}

fn serve_all(srv: i64) -> Result<i64, str> needs { net, io, async } {
    let ch: Channel<Option<http.Request>> = chan(32)
    let mut accepted: i64 = 0
    scope {
        for _ in 0..4 {
            spawn worker(ch)
        }
        accepted = http.serve(srv, ch, 4, 50)?
    }
    return Ok(accepted)
}
```
- `import std/json as json` (pure, Wasm-safe): `valid`, `escape`, `parse_str`, `get_str`, `get_i64`, `get_bool`, `get_raw`, `array_items`, `encode(val)`, `decode<T>(s)`.
- `import std/crypto as crypto` (pure, Wasm-safe): `sha256_bytes`, `sha256_hex`, `sha512_bytes`, `sha512_hex`, `hmac_sha256`, `hmac_sha256_hex`, `argon2id_hash`, `argon2id_hash_ex`, `argon2id_verify`, `const_time_eq`, `ed25519_public_key`, `ed25519_sign`, `ed25519_verify`, `hex_encode`, `hex_decode`, `base64_encode`, `base64_decode`, `base64url_encode`, `base64url_decode`, `url_encode`, `url_decode`.
- `import std/env as env` (`needs { env }`): `env.get(key) -> Option<str>`.
- `import std/time as time` (`needs { clock }`): `time.now_ms()`, `time.clock_us()`, `time.sleep_ms(ms)`.
- `import std/proc as proc` (`needs { exec }`): `struct Output { code: i64, stdout: str, stderr: str }`, `proc.run(...) -> Result<Output, str>`, `proc.exec_run_ctx(ctx, ...) -> Result<Output, str>` (terminates and reaps the child on context cancellation or deadline), `proc.spawn(...) -> Result<i64, str>`, `proc.exec_kill(handle) -> Result<bool, str>`, `proc.kill(handle) -> bool`, `proc.wait(handle, timeout_ms, max_bytes) -> Result<Output, str>`.

### Web and timestamp modules

These modules work on data supplied by the caller and require no capabilities.

| Import | API |
| --- | --- |
| `import std/url` | `parse` and `format` convert between absolute URLs and `Url` records. `percent_encode` and `percent_decode` handle URL components. `parse_query`, `parse_form` and `encode_form` use ordered `Pair` lists. `parse_cookies` reads a Cookie header, and `set_cookie` renders a `Cookie` with its `SameSite` and other attributes. `path_clean`, `safe_next`, `html_text` and `html_attr` handle path, redirect and escaping tasks. |
| `import std/router` | `new_router`, `add` and `dispatch` register routes and match method and path. Literal segments take precedence over parameters, then trailing wildcards. `Dispatch` carries status, handler, captures and headers. `cors`, `csrf_ok`, `client_ip` and `api_error` handle CORS, origin checks, trusted proxy headers and JSON error responses. |
| `import std/ws` | `accept_key`, `parse_handshake`, `client_handshake` and `handshake_reply` handle the RFC 6455 upgrade. `encode_text` and `encode_binary` produce wire bytes. `decode_frame` reports the frame and consumed length, or a `WsError`. Use `Assembler` for messages spread across frames. The application owns transport I/O and supplies frame masks. |
| `import std/uuid` | `v7` takes a Unix timestamp in milliseconds and two caller-supplied random fields. `parse` and `from_bytes` validate version and variant. `to_string` and `to_bytes` emit canonical lowercase text and 16 wire bytes. `validate`, `version`, `variant`, `nil`, `same`, `compare` and `monotonic_next` provide validation, comparison and ordered generation. |
| `import std/datetime` | `from_epoch` and `epoch_seconds` convert between whole Unix seconds and a UTC `Timestamp`. `is_leap_year` and `days_in_month` handle the Gregorian calendar. `rfc3339_seconds`, `rfc3339_utc`, `rfc3339_millis` and `rfc3339_checked` format UTC text. `rfc3339_parse` accepts optional fractional seconds and a `Z` or numeric zone, then returns whole UTC seconds. |

UUIDv7 uses 48 bits for milliseconds, 12 bits for `rand_a` and 62 bits for
`rand_b`. `uuid.nil()` returns the v7 value with all three fields set to zero.
Datetime uses the range from the Unix epoch through the last second of year 9999.
Use `rfc3339_checked` when formatting an unchecked count of seconds.

## C FFI (`extern "C"` & `needs { ffi }`  -  Native Host Only, Forbidden in Wasm)

Declare native C functions with `extern "C" fn name(x: i32, s: str) -> i64` (or `priv extern "C" fn ...`). Supported ABI types: `i8`..`u64`, `f32`, `f64`, `bool`, `str` (safely marshaled to NUL-terminated `const char *` without leaks or UB), and `void` return. Calling any `extern "C"` function requires `needs { ffi }`, is rejected in `--wasm` with `[wasm_capability_denied]` and `magic isolate` unless `--allow ffi`, and links libraries via `[link] libs = [...]` / `lib_dirs = [...]` in `magic.toml` or `--link <lib>`.

