struct Request {
    conn: i64
    method: str
    path: str
    query: str
    headers: Map<str, str>
    body: str
    body_bytes: [u8]
}

impl Request {
    fn context(self) -> Context needs { net } {
        return http_req_context(self.conn)
    }

    fn header(self, name: str) -> str {
        return self.headers.get(name.to_lower()).unwrap_or("")
    }

    fn respond(self, status: i64, headers: Map<str, str>, body: [u8]) -> Result<i64, str> needs { net } {
        return http_respond_full(self.conn, status, headers, body)
    }

    fn respond_text(self, status: i64, text: str) -> Result<i64, str> needs { net } {
        return http_respond(self.conn, status, "text/plain; charset=utf-8", text)
    }

    fn respond_json(self, status: i64, json_body: str) -> Result<i64, str> needs { net } {
        return http_respond(self.conn, status, "application/json", json_body)
    }
}

fn upgrade(req: Request, headers: Map<str, str>) -> Result<i64, str> needs { net } {
    return http_req_upgrade(req.conn, headers)
}

struct Response {
    status: i64
    headers: Map<str, str>
    body: str
}

struct ServerConfig {
    max_body_bytes: i64
    read_timeout_ms: i64
    write_timeout_ms: i64
    idle_timeout_ms: i64
    max_connections: i64
    workers: i64
}

fn default_config() -> ServerConfig {
    return ServerConfig(max_body_bytes: 16777216, read_timeout_ms: 10000, write_timeout_ms: 5000, idle_timeout_ms: 30000, max_connections: 1024, workers: 0)
}

fn listen_with(addr: str, config: ServerConfig) -> Result<i64, str> needs { net } {
    if config.workers < 0 or config.workers > 256 {
        return Err("invalid workers")
    }
    return http_listen_config(addr, config.max_body_bytes, config.read_timeout_ms, config.write_timeout_ms, config.idle_timeout_ms, config.max_connections, config.workers)
}

fn shutdown(srv: i64, grace_ms: i64) -> Result<bool, str> needs { net } {
    return http_shutdown(srv, grace_ms)
}

fn next(srv: i64) -> Result<i64, str> needs { net } {
    return http_next(srv)
}

fn listen(addr: str) -> Result<i64, str> needs { net } {
    return http_listen(addr)
}

fn local_port(srv: i64) -> Result<i64, str> needs { net } {
    return http_local_port(srv)
}

priv fn request_from_conn(conn: i64) -> Request needs { net } {
    return Request(conn: conn, method: http_req_method(conn), path: http_req_path(conn), query: http_req_query(conn), headers: http_req_headers(conn), body: http_req_body(conn), body_bytes: http_req_body_bytes(conn))
}

fn accept(srv: i64) -> Result<Request, str> needs { net } {
    return Ok(request_from_conn(http_accept(srv)?))
}

fn accept_timeout(srv: i64, timeout_ms: i64) -> Result<Option<Request>, str> needs { net } {
    match http_accept_timeout(srv, timeout_ms)? {
        Some(conn) {
            return Ok(Some(request_from_conn(conn)))
        }
        None {
            return Ok(None)
        }
    }
}

priv fn serve_producer(srv: i64, ch: chan<Option<Request>>, wait_ms: i64, shard: i64, out: chan<i64>) needs { net, io, async } {
    let mut accepted = 0
    let mut invalid = false
    while not signal_should_stop() {
        match http_accept_timeout(srv, wait_ms, shard) {
            Ok(maybe) {
                match maybe {
                    Some(conn) {
                        http_dispatch_request(ch, Some(request_from_conn(conn)))
                        accepted += 1
                    }
                    None {
                    }
                }
            }
            Err(e) {
                if e == "server shut down" {
                    break
                }
                if e == "invalid server handle" {
                    invalid = true
                    break
                }
            }
        }
    }
    if invalid {
        send(out, -1)
    } else {
        send(out, accepted)
    }
}

fn serve(srv: i64, ch: chan<Option<Request>>, workers: i64, poll_ms: i64) -> Result<i64, str> needs { net, io, async } {
    let wait_ms = if poll_ms > 0 { poll_ms } else { 50 }
    let limit = if workers > 0 { workers } else { 1 }
    let producers = http_shards(srv)
    let results: chan<i64> = chan(producers)
    if producers == 1 {
        serve_producer(srv, ch, wait_ms, 0, results)
    } else {
        scope {
            for i in 0..producers {
                spawn serve_producer(srv, ch, wait_ms, i, results)
            }
        }
    }
    let mut accepted = 0
    let mut invalid = false
    for i in 0..producers {
        let part = recv(results)
        if part < 0 {
            invalid = true
        } else {
            accepted += part
        }
    }
    for i in 0..limit {
        send(ch, None)
    }
    if invalid {
        return Err("invalid server handle")
    }
    return Ok(accepted)
}

fn close(srv: i64) needs { net } {
    http_close(srv)
}

fn request(method: str, url: str, headers: Map<str, str>, body: str, timeout_ms: i64) -> Result<Response, str> needs { net } {
    let (status, resp_headers, resp_body) = http_request_timeout(method, url, headers, body, timeout_ms)?
    return Ok(Response(status: status, headers: resp_headers, body: resp_body))
}

fn get(url: str) -> Result<Response, str> needs { net } {
    let headers: Map<str, str> = {}
    return request("GET", url, headers, "", 30000)
}

fn post(url: str, content_type: str, body: str) -> Result<Response, str> needs { net } {
    let headers: Map<str, str> = {"Content-Type": content_type}
    return request("POST", url, headers, body, 30000)
}

struct SseEvent {
    event: str
    data: str
    id: str
}

struct StreamResponse {
    handle: i64
    status: i64
    headers: Map<str, str>
    pending: [u8]
    eof: bool
}

priv fn sse_find_nl(buf: [u8], start: i64) -> i64 {
    let n = buf.len()
    let mut i = start
    while i < n {
        if buf[i] == 10 {
            return i
        }
        i += 1
    }
    return -1
}

priv fn sse_parse_line(line: str) -> (str, str) {
    let n = line.len()
    if n == 0 or str_byte_at(line, 0) == 58 {
        return ("", "")
    }
    let colon = str_find_byte(line, 58, 0)
    if colon < 0 {
        return (line, "")
    }
    let field = str_slice(line, 0, colon)
    let mut vstart = colon + 1
    if vstart < n and str_byte_at(line, vstart) == 32 {
        vstart += 1
    }
    let val = str_slice(line, vstart, n)
    return (field, val)
}

fn open_stream(method: str, url: str, headers: Map<str, str>, body: str, timeout_ms: i64) -> Result<StreamResponse, str> needs { net } {
    let (handle, status, resp_headers) = http_client_open(method, url, headers, body, timeout_ms)?
    let empty_buf: [u8] = []
    return Ok(StreamResponse(handle: handle, status: status, headers: resp_headers, pending: empty_buf, eof: false))
}

impl StreamResponse {
    fn header(self, name: str) -> str {
        return self.headers.get(name.to_lower()).unwrap_or("")
    }

    fn read_chunk(self, max_bytes: i64, timeout_ms: i64) -> Result<[u8], str> needs { net } {
        return http_client_read(self.handle, max_bytes, timeout_ms)
    }

    fn next_sse(mut self, timeout_ms: i64) -> Result<Option<SseEvent>, str> needs { net } {
        while true {
            let mut pos: i64 = 0
            let mut ev_name = ""
            let mut ev_id = ""
            let mut has_data = false
            let mut has_event = false
            let mut data_buf = StrBuf.new(64)
            let mut complete = false
            let mut consumed: i64 = 0
            while pos < self.pending.len() {
                let nl = sse_find_nl(self.pending, pos)
                if nl < 0 {
                    break
                }
                let mut line_end = nl
                if line_end > pos and self.pending[line_end - 1] == 13 {
                    line_end -= 1
                }
                let line_start = pos
                pos = nl + 1
                if line_end == line_start {
                    if has_data or has_event {
                        consumed = pos
                        complete = true
                        break
                    }
                    self.pending = self.pending[pos..]
                    pos = 0
                    ev_name = ""
                    ev_id = ""
                    has_data = false
                    has_event = false
                    data_buf = StrBuf.new(64)
                    continue
                }
                let line = bytes_to_str(self.pending[line_start..line_end])?
                let (field, val) = sse_parse_line(line)
                if field == "data" {
                    if has_data {
                        data_buf.push("\n")
                    }
                    data_buf.push(val)
                    has_data = true
                } else if field == "event" {
                    ev_name = val
                    has_event = true
                } else if field == "id" {
                    ev_id = val
                }
            }
            if complete {
                self.pending = self.pending[consumed..]
                return Ok(Some(SseEvent(event: ev_name, data: data_buf.to_str(), id: ev_id)))
            }
            if self.eof {
                let rem_len = self.pending.len()
                if pos < rem_len {
                    let mut line_end = rem_len
                    if line_end > pos and self.pending[line_end - 1] == 13 {
                        line_end -= 1
                    }
                    if line_end > pos {
                        let line = bytes_to_str(self.pending[pos..line_end])?
                        let (field, val) = sse_parse_line(line)
                        if field == "data" {
                            if has_data {
                                data_buf.push("\n")
                            }
                            data_buf.push(val)
                            has_data = true
                        } else if field == "event" {
                            ev_name = val
                            has_event = true
                        } else if field == "id" {
                            ev_id = val
                        }
                    }
                }
                let empty_buf: [u8] = []
                self.pending = empty_buf
                if has_data {
                    return Ok(Some(SseEvent(event: ev_name, data: data_buf.to_str(), id: ev_id)))
                }
                return Ok(None)
            }
            let chunk = http_client_read(self.handle, 8192, timeout_ms)?
            if chunk.len() == 0 {
                self.eof = true
            } else {
                let mut i: i64 = 0
                let cn = chunk.len()
                while i < cn {
                    self.pending.push(chunk[i])
                    i += 1
                }
            }
        }
        return Ok(None)
    }

    fn close(self) needs { net } {
        http_client_close(self.handle)
    }
}

module owned {
    linear struct Listener {
        handle: i64
    }

    linear struct Connection {
        handle: i64
    }

    fn listen_owned(addr: str) -> Result<Listener, str> needs { net } {
        let handle = http_listen(addr)?
        return Ok(Listener(handle: handle))
    }

    fn port_owned(mut listener: Listener) -> Result<i64, str> needs { net } {
        return http_local_port(listener.handle)
    }

    fn accept_owned(mut listener: Listener) -> Result<Connection, str> needs { net } {
        let handle = http_accept(listener.handle)?
        return Ok(Connection(handle: handle))
    }

    fn path_owned(mut conn: Connection) -> str needs { net } {
        return http_req_path(conn.handle)
    }

    fn close_listener(move listener: Listener) needs { net } {
        http_close(listener.handle)
        consume(move listener)
    }

    fn close_connection(move conn: Connection) needs { net } {
        http_close(conn.handle)
        consume(move conn)
    }

    fn respond_owned(move conn: Connection, status: i64, content_type: str, body: str) -> Result<i64, str> needs { net } {
        let handle = conn.handle
        consume(move conn)
        let result = http_respond(handle, status, content_type, body)
        if result.is_err() {
            http_close(handle)
        }
        return result
    }
}
