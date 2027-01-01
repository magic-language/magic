struct Route {
    handler: str
    names: [str]
}

struct Node {
    literals: Map<str, i64>
    param: i64
    tail: i64
    methods: Map<str, Route>
}

struct Router {
    nodes: [Node]
}

struct Dispatch {
    status: i64
    handler: str
    params: Map<str, str>
    headers: Map<str, str>
}

struct Cors {
    origins: [str]
    credentials: bool
    methods: [str]
    headers: [str]
    max_age: i64
}

struct Response {
    status: i64
    headers: Map<str, str>
    body: str
}

struct ApiError {
    status: i64
    code: str
    message: str
    request_id: str
}

priv fn route_methods() -> [str] {
    return ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"]
}

priv fn empty_node() -> Node {
    return Node(literals: {}, param: -1, tail: -1, methods: {})
}

fn new_router() -> Router {
    return Router(nodes: [empty_node()])
}

priv fn ascii_letter(b: i64) -> bool {
    return b >= 65 and b <= 90 or b >= 97 and b <= 122
}

priv fn ascii_digit(b: i64) -> bool {
    return b >= 48 and b <= 57
}

priv fn valid_capture(name: str) -> bool {
    let first = name.byte_at(0)
    if not ascii_letter(first) and first != 95 {
        return false
    }
    for i in 1..name.len() {
        let b = name.byte_at(i)
        if not ascii_letter(b) and not ascii_digit(b) and b != 95 {
            return false
        }
    }
    return true
}

priv fn invalid_segment(value: str) -> bool {
    if value == "." or value == ".." {
        return true
    }
    for i in 0..value.len() {
        let b = value.byte_at(i)
        if b < 32 or b == 127 or b == 92 or b == 47 {
            return true
        }
    }
    return false
}

fn add(mut router: Router, method: str, pattern: str, handler: str) -> Result<void, str> {
    if not route_methods().contains(method) {
        return Err("invalid method")
    }
    if handler.is_empty() or not pattern.starts_with("/") or pattern.contains("?") or pattern.contains("#") {
        return Err("invalid route")
    }
    let mut segments: [str] = []
    if pattern != "/" {
        segments = pattern[1..].split("/")
    }
    let seen: Set<str> = Set.new()
    let mut names: [str] = []
    for i in 0..segments.len() {
        let segment = segments[i]
        if segment.is_empty() or invalid_segment(segment) {
            return Err("invalid route")
        }
        let head = segment.byte_at(0)
        if head == 58 or head == 42 {
            let name = segment[1..]
            if not valid_capture(name) or not seen.insert(name) or head == 42 and i != segments.len() - 1 {
                return Err("invalid route")
            }
            names.push(name)
        }
    }
    if router.nodes.is_empty() {
        router.nodes.push(empty_node())
    }
    let mut index = 0
    for segment in segments {
        let mut node = router.nodes[index]
        let head = segment.byte_at(0)
        let mut next = -1
        if head == 58 {
            next = node.param
        } else if head == 42 {
            next = node.tail
        } else {
            next = node.literals.get(segment).unwrap_or(-1)
        }
        if next < 0 {
            next = router.nodes.len()
            if head == 58 {
                node.param = next
            } else if head == 42 {
                node.tail = next
            } else {
                node.literals.set(segment, next)
            }
            router.nodes[index] = node
            router.nodes.push(empty_node())
        }
        index = next
    }
    let leaf = router.nodes[index].methods
    if leaf.contains(method) {
        return Err("duplicate route")
    }
    leaf.set(method, Route(handler: handler, names: names))
    return Ok()
}

priv fn error_dispatch(status: i64) -> Dispatch {
    return Dispatch(status: status, handler: "", params: {}, headers: {})
}

priv fn target_path(target: str) -> Result<[str], i64> {
    if not target.starts_with("/") {
        return Err(400)
    }
    let mut end = target.len()
    for i in 0..target.len() {
        let b = target.byte_at(i)
        if b < 32 or b == 127 or b == 35 {
            return Err(400)
        }
        if b == 63 and end == target.len() {
            end = i
        }
    }
    let mut segments: [str] = []
    if end == 1 {
        return Ok(segments)
    }
    let mut empty = false
    for segment in target[1..end].split("/") {
        if segment.is_empty() {
            empty = true
            continue
        }
        if segment.contains(" ") {
            return Err(400)
        }
        match url_decode(segment) {
            Ok(decoded) {
                if invalid_segment(decoded) {
                    return Err(400)
                }
                segments.push(decoded)
            }
            Err(_) {
                return Err(400)
            }
        }
    }
    if empty {
        return Err(404)
    }
    return Ok(segments)
}

fn dispatch(router: Router, method: str, target: str) -> Dispatch {
    let mut segments: [str] = []
    match target_path(target) {
        Ok(path) {
            segments = path
        }
        Err(status) {
            return error_dispatch(status)
        }
    }
    if router.nodes.is_empty() {
        return error_dispatch(404)
    }
    let mut index = 0
    let mut captures: [str] = []
    let mut tail_index = -1
    let mut tail_start = 0
    let mut tail_prefix = 0
    for i in 0..segments.len() {
        let node = router.nodes[index]
        if node.tail >= 0 {
            tail_index = node.tail
            tail_start = i
            tail_prefix = captures.len()
        }
        let literal = node.literals.get(segments[i]).unwrap_or(-1)
        if literal >= 0 {
            index = literal
        } else if node.param >= 0 {
            captures.push(segments[i])
            index = node.param
        } else {
            index = -1
            break
        }
    }
    if index < 0 or router.nodes[index].methods.is_empty() {
        if tail_index < 0 {
            return error_dispatch(404)
        }
        index = tail_index
        while captures.len() > tail_prefix {
            let _ = captures.pop()
        }
        captures.push(segments[tail_start..].join("/"))
    }
    let methods = router.nodes[index].methods
    let mut matched = methods.get(method)
    if method == "HEAD" and matched == None {
        matched = methods.get("GET")
    }
    match matched {
        Some(route) {
            let params: Map<str, str> = {}
            for i in 0..route.names.len() {
                params.set(route.names[i], captures[i])
            }
            return Dispatch(status: 200, handler: route.handler, params: params, headers: {})
        }
        None {
            let mut allowed: [str] = []
            for verb in route_methods() {
                if methods.contains(verb) or verb == "HEAD" and methods.contains("GET") {
                    allowed.push(verb)
                }
            }
            return Dispatch(status: 405, handler: "", params: {}, headers: {"allow": allowed.join(", ")})
        }
    }
}

priv fn trim_ows(value: str) -> str {
    let mut start = 0
    let mut end = value.len()
    while start < end and (value.byte_at(start) == 32 or value.byte_at(start) == 9) {
        start += 1
    }
    while end > start and (value.byte_at(end - 1) == 32 or value.byte_at(end - 1) == 9) {
        end -= 1
    }
    return value[start..end]
}

priv fn valid_origin(origin: str) -> bool {
    let colon = origin.find(":")
    if colon <= 0 or not ascii_letter(origin.byte_at(0)) {
        return false
    }
    for i in 1..colon {
        let b = origin.byte_at(i)
        if not ascii_letter(b) and not ascii_digit(b) and b != 43 and b != 45 and b != 46 {
            return false
        }
    }
    if origin.byte_at(colon + 1) != 47 or origin.byte_at(colon + 2) != 47 {
        return false
    }
    let authority = origin[colon + 3..]
    let mut port_start = -1
    if authority.starts_with("[") {
        let close = authority.find("]")
        if close < 0 or not ipv6_literal(authority[1..close]) {
            return false
        }
        if close == authority.len() - 1 {
            return true
        }
        if authority.byte_at(close + 1) != 58 {
            return false
        }
        port_start = close + 2
    } else {
        let separator = authority.find(":")
        let mut host = authority
        if separator >= 0 {
            host = authority[..separator]
            port_start = separator + 1
        }
        if host.is_empty() or host.starts_with(".") or host.contains("..") {
            return false
        }
        for i in 0..host.len() {
            let b = host.byte_at(i)
            if not ascii_letter(b) and not ascii_digit(b) and b != 45 and b != 46 and b != 95 {
                return false
            }
        }
    }
    if port_start < 0 {
        return true
    }
    if port_start == authority.len() {
        return false
    }
    let mut port = 0
    for i in port_start..authority.len() {
        let b = authority.byte_at(i)
        if not ascii_digit(b) {
            return false
        }
        port = port * 10 + b - 48
        if port > 65535 {
            return false
        }
    }
    return true
}

priv fn allowed_request_headers(requested: str, configured: [str]) -> bool {
    if trim_ows(requested).is_empty() {
        return true
    }
    let allowed: Set<str> = Set.new()
    for name in configured {
        let _ = allowed.insert(trim_ows(name).to_lower())
    }
    for name in requested.split(",") {
        let key = trim_ows(name).to_lower()
        if key.is_empty() or not allowed.contains(key) {
            return false
        }
    }
    return true
}

priv fn vary_origin(value: str) -> str {
    for key in value.split(",") {
        if trim_ows(key).to_lower() == "origin" {
            return value
        }
    }
    if trim_ows(value).is_empty() {
        return "Origin"
    }
    let output = StrBuf.new(value.len() + 8)
    output.push(value)
    output.push(", Origin")
    return output.to_str()
}

priv fn origin_grant(headers: Map<str, str>, grant: str, credentials: bool) {
    headers.set("access-control-allow-origin", grant)
    if credentials {
        headers.set("access-control-allow-credentials", "true")
    }
}

fn cors(policy: Cors, method: str, headers: Map<str, str>, response: Response) -> Response {
    if not headers.contains("origin") {
        return response
    }
    let origin = headers.get("origin").unwrap_or("")
    let wildcard = policy.origins.len() == 1 and policy.origins[0] == "*"
    let mut grant = ""
    if valid_origin(origin) {
        if wildcard and not policy.credentials {
            grant = "*"
        } else if not wildcard and policy.origins.contains(origin) {
            grant = origin
        }
    }
    let requested_method = headers.get("access-control-request-method")
    if method == "OPTIONS" and requested_method != None {
        let out = {"vary": "Origin, Access-Control-Request-Method, Access-Control-Request-Headers"}
        let allowed_method = policy.methods.contains(requested_method.unwrap_or(""))
        let allowed_headers = allowed_request_headers(headers.get("access-control-request-headers").unwrap_or(""), policy.headers)
        if grant.is_empty() or not allowed_method or not allowed_headers {
            return Response(status: 403, headers: out, body: "")
        }
        origin_grant(out, grant, policy.credentials)
        out.set("access-control-allow-methods", policy.methods.join(", "))
        out.set("access-control-allow-headers", policy.headers.join(", "))
        out.set("access-control-max-age", to_str(policy.max_age))
        return Response(status: 204, headers: out, body: "")
    }
    let out = response.headers.copy()
    for key in ["access-control-allow-origin", "access-control-allow-credentials", "access-control-allow-methods", "access-control-allow-headers", "access-control-max-age", "access-control-expose-headers", "access-control-allow-private-network"] {
        out.remove(key)
    }
    if not wildcard {
        out.set("vary", vary_origin(out.get("vary").unwrap_or("")))
    }
    if grant != "" {
        origin_grant(out, grant, policy.credentials)
    }
    return Response(status: response.status, headers: out, body: response.body)
}

fn csrf_ok(method: str, headers: Map<str, str>, origins: [str]) -> bool {
    if method == "GET" or method == "HEAD" or method == "OPTIONS" {
        return true
    }
    let site = headers.get("sec-fetch-site")
    match headers.get("origin") {
        Some(origin) {
            let acceptable_site = site == None or site == Some("same-origin") or site == Some("same-site") or site == Some("none")
            return acceptable_site and valid_origin(origin) and origins.contains(origin)
        }
        None {
            return site == Some("same-origin")
        }
    }
}

fn client_ip(peer: str, headers: Map<str, str>, trusted_hops: i64) -> str {
    if trusted_hops <= 0 {
        return peer
    }
    let mut selected = ""
    match headers.get("x-forwarded-for") {
        Some(chain) {
            let mut end = chain.len()
            let mut remaining = trusted_hops
            let mut i = end
            while i > 0 {
                i -= 1
                if chain.byte_at(i) == 44 {
                    remaining -= 1
                    if remaining == 0 {
                        selected = chain[i + 1..end]
                        break
                    }
                    end = i
                }
            }
            if remaining == 1 {
                selected = chain[..end]
            }
        }
        None {
            if trusted_hops == 1 {
                selected = headers.get("x-real-ip").unwrap_or("")
            }
        }
    }
    let address = trim_ows(selected)
    if address.contains(":") {
        if ipv6_literal(address) {
            return address
        }
    } else if ipv4_literal(address) {
        return address
    }
    return peer
}

fn api_error(error: ApiError) -> Response {
    let output = StrBuf.new(error.code.len() + error.message.len() + error.request_id.len() + 51)
    output.push("{\"error\":{\"code\":")
    output.push(json_escape(error.code))
    output.push(",\"message\":")
    output.push(json_escape(error.message))
    output.push(",\"request_id\":")
    output.push(json_escape(error.request_id))
    output.push("}}")
    return Response(status: error.status, headers: {"content-type": "application/json"}, body: output.to_str())
}

priv fn hex_digit(b: i64) -> bool {
    return ascii_digit(b) or b >= 65 and b <= 70 or b >= 97 and b <= 102
}

priv fn ipv4_literal(value: str) -> bool {
    let parts = value.split(".")
    if parts.len() != 4 {
        return false
    }
    for part in parts {
        if part.is_empty() or part.len() > 3 or part.len() > 1 and part.byte_at(0) == 48 {
            return false
        }
        let mut number = 0
        for i in 0..part.len() {
            let b = part.byte_at(i)
            if not ascii_digit(b) {
                return false
            }
            number = number * 10 + b - 48
        }
        if number > 255 {
            return false
        }
    }
    return true
}

priv fn ipv6_units(value: str, allow_ipv4: bool) -> i64 {
    if value.is_empty() {
        return 0
    }
    let parts = value.split(":")
    let mut count = 0
    for i in 0..parts.len() {
        let part = parts[i]
        if allow_ipv4 and i == parts.len() - 1 and part.contains(".") {
            if not ipv4_literal(part) {
                return -1
            }
            count += 2
        } else {
            if part.is_empty() or part.len() > 4 {
                return -1
            }
            for j in 0..part.len() {
                if not hex_digit(part.byte_at(j)) {
                    return -1
                }
            }
            count += 1
        }
    }
    return count
}

priv fn ipv6_literal(value: str) -> bool {
    if value.len() > 45 {
        return false
    }
    let compressed = value.find("::")
    if compressed < 0 {
        return ipv6_units(value, true) == 8
    }
    let left = ipv6_units(value[..compressed], false)
    let right = ipv6_units(value[compressed + 2..], true)
    return left >= 0 and right >= 0 and left + right < 8
}
