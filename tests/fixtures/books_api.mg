module pagination {
    fn clamp_limit(limit: i64, total: i64) -> i64 {
        requires total >= 0
        requires total <= 1000000
        requires limit >= 0
        requires limit <= 1000000
        ensures result >= 0
        ensures result <= total
        ensures result <= 100
        if limit == 0 {
            return min(total, 100)
        }
        return min(min(limit, 100), total)
    }
}

module net_conn {
    linear struct ClientConn {
        fd: i64
    }

    fn accept_client(listener: i64) -> ClientConn needs { net } {
        let fd = tcp_accept(listener)
        return ClientConn(fd: fd)
    }

    fn send_and_close(move client: ClientConn, status: i64, body: str) needs { net } {
        if client.fd >= 0 {
            http_respond(client.fd, status, body)
            tcp_close(client.fd)
        }
        consume(move client)
    }

    fn close_failed_client(move client: ClientConn) {
        consume(move client)
    }
}

struct Book {
    id: i64
    title: str
}

struct ApiResponse {
    status: i64
    body: str
}

fn seed_books() -> [Book] {
    return [Book(id: 1, title: "Structure and Interpretation of Computer Programs"), Book(id: 2, title: "Types and Programming Languages"), Book(id: 3, title: "Designing Data-Intensive Applications")]
}

fn book_to_json(book: Book) -> str {
    return f"{{\"id\":{book.id},\"title\":\"{book.title}\"}}"
}

fn books_to_json(books: [Book], limit: i64) -> str {
    let total = books.len()
    let safe_total = min(max(total, 0), 1000000)
    let safe_limit = min(max(limit, 0), 1000000)
    let count = clamp_limit(safe_limit, safe_total)
    let out = "["
    let i = 0
    while i < count {
        if i > 0 {
            out = out + ","
        }
        out = out + book_to_json(books[i])
        i = i + 1
    }
    return out + "]"
}

fn extract_first_line(raw: str) -> str {
    let crlf = str_find(raw, "\r\n")
    if crlf >= 0 {
        return str_slice(raw, 0, crlf)
    }
    let lf = str_find(raw, "\n")
    if lf >= 0 {
        return str_slice(raw, 0, lf)
    }
    return raw
}

fn extract_method(req_line: str) -> str {
    let sp = str_find(req_line, " ")
    if sp < 0 {
        return ""
    }
    return str_slice(req_line, 0, sp)
}

fn extract_target(req_line: str) -> str {
    let sp1 = str_find(req_line, " ")
    if sp1 < 0 {
        return ""
    }
    let rest = str_slice(req_line, sp1 + 1, str_len(req_line))
    let sp2 = str_find(rest, " ")
    if sp2 < 0 {
        return str_trim(rest)
    }
    return str_slice(rest, 0, sp2)
}

fn strip_query(target: str) -> str {
    let q = str_find(target, "?")
    if q >= 0 {
        return str_slice(target, 0, q)
    }
    return target
}

fn parse_limit_query(target: str) -> i64 {
    let pos = str_find(target, "limit=")
    if pos < 0 {
        return 0
    }
    let rest = str_slice(target, pos + 6, str_len(target))
    let amp = str_find(rest, "&")
    let raw_val = rest
    if amp >= 0 {
        raw_val = str_slice(rest, 0, amp)
    }
    let parsed = str_to_int(raw_val)
    if parsed <= 0 {
        return 0
    }
    return min(parsed, 1000000)
}

fn extract_body(raw: str) -> str {
    let sep = str_find(raw, "\r\n\r\n")
    if sep >= 0 {
        return str_slice(raw, sep + 4, str_len(raw))
    }
    let sep2 = str_find(raw, "\n\n")
    if sep2 >= 0 {
        return str_slice(raw, sep2 + 2, str_len(raw))
    }
    return ""
}

fn extract_json_title(body: str) -> str {
    let key_pos = str_find(body, "\"title\"")
    if key_pos < 0 {
        return ""
    }
    let after_key = str_slice(body, key_pos + 7, str_len(body))
    let colon = str_find(after_key, ":")
    if colon < 0 {
        return ""
    }
    let after_colon = str_slice(after_key, colon + 1, str_len(after_key))
    let q1 = str_find(after_colon, "\"")
    if q1 < 0 {
        return ""
    }
    let after_q1 = str_slice(after_colon, q1 + 1, str_len(after_colon))
    let q2 = str_find(after_q1, "\"")
    if q2 < 0 {
        return ""
    }
    return str_slice(after_q1, 0, q2)
}

fn find_book_by_id(books: [Book], id: i64) -> Option<Book> {
    let i = 0
    let n = books.len()
    while i < n {
        let b = books[i]
        if b.id == id {
            return Some(b)
        }
        i = i + 1
    }
    return None
}

fn route_request(raw: str, books: [Book]) -> ApiResponse {
    let line = extract_first_line(raw)
    let method = extract_method(line)
    let target = extract_target(line)
    let path = strip_query(target)
    if str_eq(method, "GET") and str_eq(path, "/health") {
        return ApiResponse(status: 200, body: "{\"ok\":true,\"lang\":\"magic\"}")
    }
    if str_eq(method, "GET") and str_eq(path, "/books") {
        let limit = parse_limit_query(target)
        return ApiResponse(status: 200, body: books_to_json(books, limit))
    }
    if str_eq(method, "GET") and str_starts_with(path, "/books/") {
        let id_str = str_slice(path, 7, str_len(path))
        let id = str_to_int(id_str)
        if id > 0 {
            match find_book_by_id(books, id) {
                Some(book) {
                    return ApiResponse(status: 200, body: book_to_json(book))
                }
                None {
                    return ApiResponse(status: 404, body: "{\"error\":\"not_found\"}")
                }
            }
        }
        return ApiResponse(status: 404, body: "{\"error\":\"not_found\"}")
    }
    if str_eq(method, "POST") and str_eq(path, "/books") {
        let body = extract_body(raw)
        let title = str_trim(extract_json_title(body))
        if str_len(title) == 0 {
            return ApiResponse(status: 400, body: "{\"error\":\"missing_title\"}")
        }
        let next_id = books.len() + 1
        let created = Book(id: next_id, title: title)
        books.push(created)
        return ApiResponse(status: 201, body: book_to_json(created))
    }
    return ApiResponse(status: 404, body: "{\"error\":\"not_found\"}")
}

fn serve_books(port: i64) needs { net, io } {
    let books = seed_books()
    let listener = tcp_listen(port)
    if listener < 0 {
        print("failed to bind port", port)
        return
    }
    print("magic books api listening on http://127.0.0.1:" + int_to_str(port))
    while true {
        let client = accept_client(listener)
        if client.fd < 0 {
            close_failed_client(move client)
            return
        }
        let raw = tcp_read(client.fd)
        if str_len(raw) > 0 {
            let resp = route_request(raw, books)
            send_and_close(move client, resp.status, resp.body)
        } else {
            send_and_close(move client, 400, "{\"error\":\"empty_request\"}")
        }
    }
}

fn main() needs { net, io } {
    serve_books(18765)
}

test "Z3-proved clamp_limit bounds pagination safely" {
    assert clamp_limit(0, 3) == 3
    assert clamp_limit(2, 3) == 2
    assert clamp_limit(50, 3) == 3
    assert clamp_limit(500, 250) == 100
    assert clamp_limit(0, 250) == 100
}

test "GET /health returns 200 ok" {
    let books = seed_books()
    let resp = route_request("GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n", books)
    assert resp.status == 200
    assert str_eq(resp.body, "{\"ok\":true,\"lang\":\"magic\"}")
}

test "GET /books and GET /books?limit=2 respect pagination" {
    let books = seed_books()
    let all_resp = route_request("GET /books HTTP/1.1\r\nHost: localhost\r\n\r\n", books)
    assert all_resp.status == 200
    assert str_contains(all_resp.body, "\"id\":1")
    assert str_contains(all_resp.body, "\"id\":3")
    let lim_resp = route_request("GET /books?limit=2 HTTP/1.1\r\nHost: localhost\r\n\r\n", books)
    assert lim_resp.status == 200
    assert str_contains(lim_resp.body, "\"id\":2")
    assert not str_contains(lim_resp.body, "\"id\":3")
}

test "GET /books/:id returns 200 or 404" {
    let books = seed_books()
    let hit = route_request("GET /books/2 HTTP/1.1\r\nHost: localhost\r\n\r\n", books)
    assert hit.status == 200
    assert str_contains(hit.body, "Types and Programming Languages")
    let miss = route_request("GET /books/999 HTTP/1.1\r\nHost: localhost\r\n\r\n", books)
    assert miss.status == 404
    assert str_eq(miss.body, "{\"error\":\"not_found\"}")
}

test "POST /books appends a book and returns 201" {
    let books = seed_books()
    let req = "POST /books HTTP/1.1\r\nHost: localhost\r\nContent-Length: 31\r\n\r\n{\"title\":\"Crafting Interpreters\"}"
    let created = route_request(req, books)
    assert created.status == 201
    assert str_eq(created.body, "{\"id\":4,\"title\":\"Crafting Interpreters\"}")
    let fetched = route_request("GET /books/4 HTTP/1.1\r\nHost: localhost\r\n\r\n", books)
    assert fetched.status == 200
    assert str_contains(fetched.body, "Crafting Interpreters")
}
