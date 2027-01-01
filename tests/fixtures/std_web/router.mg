import std/router

fn site() -> str {
    return "https:/" + "/app.example"
}

fn policy() -> router.Cors {
    return router.Cors(origins: [site(), "https:/" + "/admin.example"], credentials: true, methods: ["GET", "POST", "PATCH"], headers: ["x-id", "content-type"], max_age: 600)
}

fn original() -> router.Response {
    return router.Response(status: 201, headers: {"vary": "Accept", "x-id": "77"}, body: "created")
}

test "root and case sensitive literals" {
    let mut r = router.new_router()
    router.add(mut r, "GET", "/", "home")?
    router.add(mut r, "GET", "/News", "news")?
    assert router.dispatch(r, "GET", "/?q=a").handler == "home"
    assert router.dispatch(r, "GET", "/News").handler == "news"
    assert router.dispatch(r, "GET", "/news").status == 404
    assert router.dispatch(r, "GET", "/News/").status == 404
}

test "one route per method with explicit head and options" {
    let mut r = router.new_router()
    let verbs = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"]
    for verb in verbs {
        router.add(mut r, verb, "/items", verb)?
    }
    for verb in verbs {
        let hit = router.dispatch(r, verb, "/items")
        assert hit.status == 200 and hit.handler == verb
        assert hit.params.is_empty() and hit.headers.is_empty()
    }
}

test "static wins over param which wins over tail" {
    let mut r = router.new_router()
    router.add(mut r, "GET", "/files/" + "*path", "file")?
    router.add(mut r, "GET", "/files/:id", "item")?
    router.add(mut r, "GET", "/files/new", "new")?
    let fixed = router.dispatch(r, "GET", "/files/new")
    assert fixed.handler == "new" and fixed.params.is_empty()
    let one = router.dispatch(r, "GET", "/files/22")
    assert one.handler == "item" and one.params.get("id") == Some("22")
    let many = router.dispatch(r, "GET", "/files/sub/dir/file")
    assert many.handler == "file" and many.params.len() == 1
    assert many.params.get("path") == Some("sub/dir/file")
}

test "literal precedence is independent of method and insertion order" {
    let mut r = router.new_router()
    router.add(mut r, "POST", "/u/new", "new")?
    router.add(mut r, "GET", "/u/:user", "view")?
    let hit = router.dispatch(r, "GET", "/u/new")
    assert hit.status == 405 and hit.headers.get("allow") == Some("POST")
    assert hit.handler == "" and hit.params.is_empty()
}

test "non backtracking trie stops at the most specific edge" {
    let mut r = router.new_router()
    router.add(mut r, "GET", "/x/:id/a", "generic")?
    router.add(mut r, "GET", "/x/special/b", "specific")?
    assert router.dispatch(r, "GET", "/x/special/a").status == 404
    assert router.dispatch(r, "GET", "/x/other/a").handler == "generic"
}

test "route specific names survive shared param nodes" {
    let mut r = router.new_router()
    router.add(mut r, "GET", "/org/:org/user/:uid", "read")?
    router.add(mut r, "DELETE", "/org/:tenant/user/:id", "remove")?
    let a = router.dispatch(r, "GET", "/org/a+b/user/%E9%9B%AA?uid=bad")
    let b = router.dispatch(r, "DELETE", "/org/B/user/33")
    assert a.params.get("org") == Some("a+b") and a.params.get("uid") == Some("雪")
    assert b.params.get("tenant") == Some("B") and b.params.get("id") == Some("33")
    assert a.params.len() == 2 and b.params.len() == 2
}

test "wildcard covers the remaining path only" {
    let mut r = router.new_router()
    router.add(mut r, "GET", "/assets/" + "*file", "asset")?
    let hit = router.dispatch(r, "GET", "/assets/a/b%20c/d?raw=1")
    assert hit.status == 200 and hit.params.get("file") == Some("a/b c/d")
    assert router.dispatch(r, "GET", "/assets").status == 404
    assert router.dispatch(r, "GET", "/assets/").status == 404
}

test "reject invalid targets before matching" {
    let mut r = router.new_router()
    router.add(mut r, "GET", "/u/:id", "view")?
    for p in ["u/x", "/u/%", "/u/%FF", "/u/%2F", "/u/%5c", "/u/%00", "/u/..", "/u/%2E", "/u/x#f", "/u/x\r"] {
        let d = router.dispatch(r, "GET", p)
        assert d.status == 400 and d.params.is_empty() and d.handler == ""
    }
    assert router.dispatch(r, "GET", "/u/").status == 404
}

test "get provides implicit head but explicit head overrides" {
    let mut r = router.new_router()
    router.add(mut r, "GET", "/s/:id", "read")?
    assert router.dispatch(r, "HEAD", "/s/7").handler == "read"
    router.add(mut r, "HEAD", "/s/:key", "inspect")?
    let d = router.dispatch(r, "HEAD", "/s/7")
    assert d.handler == "inspect" and d.params.get("key") == Some("7")
}

test "405 includes deterministic allow with no invented options" {
    let mut r = router.new_router()
    for v in ["PATCH", "POST", "GET", "DELETE"] {
        router.add(mut r, v, "/s", v)?
    }
    for v in ["PUT", "OPTIONS", "get", "TRACE"] {
        let d = router.dispatch(r, v, "/s")
        assert d.status == 405 and d.headers.get("allow") == Some("GET, HEAD, POST, PATCH, DELETE")
    }
    router.add(mut r, "OPTIONS", "/s", "opts")?
    router.add(mut r, "HEAD", "/s", "head")?
    assert router.dispatch(r, "PUT", "/s").headers.get("allow") == Some("GET, HEAD, POST, PATCH, DELETE, OPTIONS")
}

test "404 does not disclose allowed methods or captures" {
    let mut r = router.new_router()
    router.add(mut r, "GET", "/a/:id/b", "thing")?
    let d = router.dispatch(r, "POST", "/a/1")
    assert d.status == 404 and d.headers.is_empty() and d.params.is_empty() and d.handler == ""
}

test "duplicate shapes fail atomically" {
    let mut r = router.new_router()
    router.add(mut r, "POST", "/a/:id", "first")?
    assert router.add(mut r, "POST", "/a/:other", "second") == Err("duplicate route")
    let d = router.dispatch(r, "POST", "/a/1")
    assert d.handler == "first" and d.params.get("id") == Some("1")
}

test "invalid patterns methods and labels fail without publishing partial routes" {
    let mut r = router.new_router()
    for p in ["", "a", "/a/", "/a/" + "/b", "/:", "/:1a", "/:a/:a", "/:a/" + "*a", "/a/" + "*x/y", "/a/" + "*", "/x?y", "/a#b", "/.."] {
        assert router.add(mut r, "GET", p, "bad") == Err("invalid route")
    }
    assert router.add(mut r, "TRACE", "/a", "bad") == Err("invalid method")
    assert router.add(mut r, "GET", "/a", "") == Err("invalid route")
    assert router.dispatch(r, "GET", "/a").status == 404
}

test "wide trie keeps independent endpoints" {
    let mut r = router.new_router()
    for i in 0..2048 {
        router.add(mut r, "GET", f"/v/{i}/:id", to_str(i))?
    }
    for i in [0, 1, 1024, 2047] {
        let d = router.dispatch(r, "GET", f"/v/{i}/last")
        assert d.handler == to_str(i) and d.params.get("id") == Some("last")
    }
    assert router.dispatch(r, "GET", "/v/2048/last").status == 404
}

test "cors reflects allowlisted origin preserves response and merges vary" {
    let base = original()
    let res = router.cors(policy(), "POST", {"origin": site()}, base)
    assert res.status == 201 and res.body == "created" and res.headers.get("x-id") == Some("77")
    assert res.headers.get("access-control-allow-origin") == Some(site())
    assert res.headers.get("access-control-allow-credentials") == Some("true")
    assert res.headers.get("vary") == Some("Accept, Origin")
    assert base.headers.get("vary") == Some("Accept") and base.headers.len() == 2
    assert router.cors(policy(), "POST", {"origin": site()}, res).headers.get("vary") == Some("Accept, Origin")
}

test "cors simple requests without a matching origin omit grants" {
    let absent = router.cors(policy(), "GET", {}, original())
    assert absent.status == 201 and absent.body == "created"
    assert absent.headers.len() == 2 and absent.headers.get("vary") == Some("Accept")
    assert absent.headers.get("x-id") == Some("77")
    for origin in ["null", site() + ".evil", site() + "/", site() + "\r\nx: 1"] {
        let d = router.cors(policy(), "GET", {"origin": origin}, original())
        assert d.status == 201 and not d.headers.contains("access-control-allow-origin")
        assert not d.headers.contains("access-control-allow-credentials")
        assert d.headers.get("vary") == Some("Accept, Origin")
    }
}

test "cors wildcard never grants credentials" {
    let mut p = policy()
    p.origins = ["*"]
    let h = {"origin": site()}
    assert not router.cors(p, "GET", h, original()).headers.contains("access-control-allow-origin")
    p.credentials = false
    let res = router.cors(p, "GET", h, original())
    assert res.headers.get("access-control-allow-origin") == Some("*")
    assert not res.headers.contains("access-control-allow-credentials")
}

test "preflight verifies requested headers case insensitively" {
    let h = {"origin": site(), "access-control-request-method": "PATCH", "access-control-request-headers": "Content-Type, X-ID"}
    let res = router.cors(policy(), "OPTIONS", h, original())
    assert res.status == 204 and res.body == ""
    assert res.headers.get("access-control-allow-origin") == Some(site())
    assert res.headers.get("access-control-allow-credentials") == Some("true")
    assert res.headers.get("access-control-allow-methods") == Some("GET, POST, PATCH")
    assert res.headers.get("access-control-allow-headers") == Some("x-id, content-type")
    assert res.headers.get("access-control-max-age") == Some("600")
    assert res.headers.get("vary") == Some("Origin, Access-Control-Request-Method, Access-Control-Request-Headers")
}

test "preflight denial does not leak a grant" {
    for h in [{"origin": "null", "access-control-request-method": "GET"}, {"origin": site(), "access-control-request-method": "PUT"}, {"origin": site(), "access-control-request-method": "POST", "access-control-request-headers": "x-id, x-other"}] {
        let res = router.cors(policy(), "OPTIONS", h, original())
        assert res.status == 403 and res.body == "" and not res.headers.contains("access-control-allow-origin")
    }
    assert router.cors(policy(), "OPTIONS", {"origin": site()}, original()).status == 201
}

test "csrf read methods pass without browser metadata" {
    for verb in ["GET", "HEAD", "OPTIONS"] {
        assert router.csrf_ok(verb, {"sec-fetch-site": "cross-site"}, [])
    }
}

test "csrf requires exact origin when supplied and rejects conflicting metadata" {
    for verb in ["POST", "PUT", "PATCH", "DELETE"] {
        assert router.csrf_ok(verb, {"origin": site()}, [site()])
        assert router.csrf_ok(verb, {"origin": site(), "sec-fetch-site": "same-site"}, [site()])
        assert not router.csrf_ok(verb, {"origin": site(), "sec-fetch-site": "cross-site"}, [site()])
        assert not router.csrf_ok(verb, {"origin": site() + ".evil", "sec-fetch-site": "same-origin"}, [site()])
        assert not router.csrf_ok(verb, {"origin": "null"}, [site()])
    }
}

test "csrf absent origin needs affirmative same origin signal" {
    assert router.csrf_ok("POST", {"sec-fetch-site": "same-origin"}, [])
    assert not router.csrf_ok("POST", {}, [site()])
    assert not router.csrf_ok("POST", {"sec-fetch-site": "same-site"}, [site()])
    assert not router.csrf_ok("POST", {"sec-fetch-site": "none"}, [site()])
}

test "proxy trust counts from the right and cannot be disabled by a spoofed prefix" {
    let h = {"x-forwarded-for": "192.0.2.99, 198.51.100.1, 10.0.0.2 ", "x-real-ip": "192.0.2.33"}
    assert router.client_ip("10.0.0.3", h, 0) == "10.0.0.3"
    assert router.client_ip("10.0.0.3", h, -1) == "10.0.0.3"
    assert router.client_ip("10.0.0.3", h, 1) == "10.0.0.2"
    assert router.client_ip("10.0.0.3", h, 2) == "198.51.100.1"
    assert router.client_ip("10.0.0.3", h, 4) == "10.0.0.3"
}

test "real ip is a single trusted hop fallback including ipv6" {
    let h = {"x-real-ip": " 2001:db8::5 "}
    assert router.client_ip("::1", h, 1) == "2001:db8::5"
    assert router.client_ip("::1", h, 2) == "::1"
    assert router.client_ip("::1", h, 0) == "::1"
    assert router.client_ip("::1", {"x-forwarded-for": "bad, 2001:db8::2"}, 1) == "2001:db8::2"
}

test "invalid forwarded address falls back to socket peer" {
    for x in ["", "x", "256.0.0.1", "1.2.3.4:80", "1.2.3.4,", "1::2::3", "::zz", "1.2.3.4\r\nx:1"] {
        assert router.client_ip("::1", {"x-forwarded-for": x, "x-real-ip": "10.0.0.1"}, 1) == "::1"
        assert router.client_ip("::1", {"x-real-ip": x}, 1) == "::1"
    }
}

test "structured api errors encode strings as data" {
    let e = router.ApiError(status: 422, code: "bad_field", message: "bad \"x\"\n雪\\", request_id: "trace-3")
    let res = router.api_error(e)
    assert res.status == 422 and res.headers.get("content-type") == Some("application/json")
    assert json_valid(res.body)
    let obj = json_get_raw(res.body, "error")?
    assert json_get_str(obj, "code")? == e.code and json_get_str(obj, "message")? == e.message
    assert json_get_str(obj, "request_id")? == e.request_id
    assert res.body == "{\"error\":{\"code\":\"bad_field\",\"message\":\"bad \\\"x\\\"\\n雪\\\\\",\"request_id\":\"trace-3\"}}"
}
