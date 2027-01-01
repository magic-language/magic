import std/url

test "rfc 3986 section 3.2 authority" {
    let u = url.parse("foo:/" + "/example.com:8042/over/there?name=ferret#nose")?
    assert u.scheme == "foo" and u.host == "example.com" and u.port == Some(8042)
    assert u.path == "/over/there" and u.query == "name=ferret" and u.fragment == "nose"
}

test "authority split precedes decoding and path remains escaped" {
    let u = url.parse("HTTPS:/" + "/u%40x:p%3A%2F+@EXAMPLE.Org/a%2Fb?x=%23?z#f?g")?
    assert u.user == "u@x" and u.password == "p:/+"
    assert u.host == "example.org" and u.scheme == "https" and u.port == None
    assert u.path == "/a%2Fb" and u.query == "x=%23?z" and u.fragment == "f?g"
}

test "bracketed ipv6 and omitted path" {
    let u = url.parse("http:/" + "/[2001:db8::1]:65535?x=1")?
    assert u.host == "2001:db8::1" and u.port == Some(65535)
    assert u.path == "/" and u.query == "x=1" and u.fragment == ""
    assert u.user == "" and u.password == ""
}

test "scheme grammar and empty query" {
    let u = url.parse("A+3.b-c:/" + "/host?#anchor")?
    assert u.scheme == "a+3.b-c" and u.query == "" and u.fragment == "anchor"
    assert url.parse("1a:/" + "/host") == Err("invalid url")
    assert url.parse("/relative") == Err("invalid url")
}

test "invalid authorities are never truncated" {
    for part in ["", "/a", "a b", "u@@h", "a\\b", "a\r\nb", "[::1", "::1", "[]", "h:", "h:0", "h:65536", "h:+4", "h:1x", "h:9999999999999999999999", "%xx@h", "a%00@h"] {
        assert url.parse("https:/" + "/" + part) == Err("invalid url")
    }
}

test "rfc 3986 unreserved octets are invariant" {
    let plain = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~"
    assert url.percent_encode(plain) == plain
    assert url.percent_encode(":/?#[]@!$&'()*+,;=") == "%3A%2F%3F%23%5B%5D%40%21%24%26%27%28%29%2A%2B%2C%3B%3D"
}

test "percent codec uses utf8 bytes and one decoding pass" {
    assert url.percent_encode("Café 雪\0%") == "Caf%C3%A9%20%E9%9B%AA%00%25"
    assert url.percent_decode("Caf%c3%a9%20%E9%9b%aa%00%25")? == "Café 雪\0%"
    assert url.percent_decode("%252F+a%2bb")? == "%2F+a+b"
    assert url.percent_decode("")? == ""
}

test "malformed percent and invalid utf8 are distinguished" {
    for s in ["%", "ok%0", "a%20%g0", "%+0", "%0Z"] {
        assert url.percent_decode(s) == Err("invalid escape")
    }
    for s in ["%FF", "%C0%AF", "%E2%82", "%ED%A0%80"] {
        assert url.percent_decode(s) == Err("invalid utf-8")
    }
}

test "query keeps duplicates order empty keys flags and literal plus" {
    let fields = url.parse_query("&&a=1&a=two+words&flag&=blank&b=x=y&z=&")?
    assert fields.len() == 6
    assert fields[0] == url.Pair(key: "a", value: "1")
    assert fields[1] == url.Pair(key: "a", value: "two+words")
    assert fields[2] == url.Pair(key: "flag", value: "")
    assert fields[3] == url.Pair(key: "", value: "blank")
    assert fields[4].value == "x=y" and fields[5].value == ""
    assert url.parse_query("")?.is_empty()
}

test "encoded query delimiters do not create extra fields" {
    let fields = url.parse_query("a%26b=%3D%26%2B%23;ok&k=%2526")?
    assert fields.len() == 2 and fields[0] == url.Pair(key: "a&b", value: "=&+#;ok")
    assert fields[1].value == "%26"
}

test "urlencoded form space plus and star rules" {
    let fields = url.parse_form("first+name=A%2BB+%26+%E2%98%83&x=*-._%7E&x=")?
    assert fields.len() == 3 and fields[0] == url.Pair(key: "first name", value: "A+B & ☃")
    assert fields[1].value == "*-._~" and fields[2].value == ""
    assert url.encode_form(fields) == "first+name=A%2BB+%26+%E2%98%83&x=*-._%7E&x="
    assert url.encode_form([]) == "" and url.parse_form("&&")?.is_empty()
}

test "malformed fields fail the entire parse" {
    assert url.parse_form("valid=ok&bad=%GG") == Err("invalid escape")
    assert url.parse_query("valid=ok&%FF=x") == Err("invalid utf-8")
    assert url.parse_form("x=%ED%A0%80") == Err("invalid utf-8")
}

test "large form round trip preserves multibyte boundaries" {
    let fields = url.parse_form("a=%C3%A9&".repeat(2048))?
    assert fields.len() == 2048 and fields[2047].value == "é"
    assert url.encode_form(fields) == "a=%C3%A9&".repeat(2047) + "a=%C3%A9"
}

test "path clean clamps rooted parents and removes empty segments" {
    assert url.path_clean("/a/" + "/b/./../c/") == "/a/c"
    assert url.path_clean("/../../etc/..") == "/"
    assert url.path_clean("/a/b/c/./../../g") == "/a/g"
    assert url.path_clean("/%2e/%2E%2e/file") == "/%2e/%2E%2e/file"
}

test "relative paths retain unresolved parents" {
    assert url.path_clean("") == "." and url.path_clean("a/..") == "."
    assert url.path_clean("./../a/../../b/") == "../../b"
    assert url.path_clean(".../a.b/雪") == ".../a.b/雪"
}

test "redirect retains safe original location" {
    for p in ["/", "/boards/42?x=1&return=%2Ffoo#step", "/a%20b/c", "/résumé", "/foo?site=https:/" + "/example.org"] {
        assert url.safe_next(p) == p
    }
}

test "redirect refuses authority schemes and control characters" {
    for p in ["", "relative", "https:/" + "/bad", "/" + "/bad", "/\\bad", " /ok", "/x y", "/a\nb", "/x\r", "/x\t", "/x\0", "/a?b=\\evil"] {
        assert url.safe_next(p) == "/"
    }
}

test "redirect rejects disguised separators traversal and malformed escapes" {
    for p in ["/%2fevil", "/%5Cevil", "/%252fevil", "/%255Cevil", "/a/../b", "/%2e./evil", "/x%0D%0AInjected", "/x?y=%00", "/bad%", "/%FF"] {
        assert url.safe_next(p) == "/"
    }
}

test "html text escapes markup without changing quotes" {
    assert url.html_text("<tag>\"' & café") == "&lt;tag&gt;\"' &amp; café"
    assert url.html_text("&lt;") == "&amp;lt;"
}

test "quoted html attributes escape both delimiters" {
    assert url.html_attr("x\" onload='&<>'") == "x&quot; onload=&#39;&amp;&lt;&gt;&#39;"
    assert url.html_attr("雪") == "雪" and url.html_attr("") == ""
}

test "rfc 6265 cookie header preserves order case and base64 padding" {
    let pairs = url.parse_cookies("SID=31d4d96e407aad42; lang=en-US;\tSID=abc==; sid=\"hi%20+\"; empty=")?
    assert pairs.len() == 5 and pairs[0].key == "SID" and pairs[1].value == "en-US"
    assert pairs[2] == url.Pair(key: "SID", value: "abc==")
    assert pairs[3] == url.Pair(key: "sid", value: "hi%20+")
    assert pairs[4].value == "" and url.parse_cookies("")?.is_empty()
}

test "cookie syntax rejects malformed pairs and header splitting" {
    for s in ["flag", "=v", "a=b; bad", "a=b c", "x=a,b", "a=\"b", "a=x\r\nb=y", "a b=v", "a=x\\y"] {
        assert url.parse_cookies(s) == Err("invalid cookie")
    }
}

test "set cookie emits stable attributes and preserves deletion age" {
    let c = url.Cookie(name: "SID", value: "q==", path: "/", domain: "example.org", max_age: Some(0), secure: true, http_only: true, same_site: url.SameSite.Lax)
    assert url.set_cookie(c)? == "SID=q==; Path=/; Domain=example.org; Max-Age=0; Secure; HttpOnly; SameSite=Lax"
}

test "session cookie omits absent attributes" {
    let c = url.Cookie(name: "lang", value: "", path: "", domain: "", max_age: None, secure: false, http_only: false, same_site: url.SameSite.Omit)
    assert url.set_cookie(c)? == "lang="
}

test "host cookie and strict same site" {
    let c = url.Cookie(name: "__Host-s", value: "ok", path: "/", domain: "", max_age: Some(60), secure: true, http_only: false, same_site: url.SameSite.Strict)
    assert url.set_cookie(c)? == "__Host-s=ok; Path=/; Max-Age=60; Secure; SameSite=Strict"
    assert url.set_cookie(url.Cookie(name: "__Host-s", value: "ok", path: "/", domain: "x.org", max_age: None, secure: true, http_only: false, same_site: url.SameSite.Strict)).is_err()
}

test "unrestricted same site requires secure" {
    let mut c = url.Cookie(name: "x", value: "v", path: "/", domain: "", max_age: None, secure: false, http_only: true, same_site: url.SameSite.Unrestricted)
    assert url.set_cookie(c) == Err("invalid cookie")
    c.secure = true
    assert url.set_cookie(c)? == "x=v; Path=/; Secure; HttpOnly; SameSite=None"
}

test "cookie formatting validates every untrusted component" {
    let mut c = url.Cookie(name: "__Secure-s", value: "v", path: "/", domain: "", max_age: None, secure: false, http_only: false, same_site: url.SameSite.Lax)
    assert url.set_cookie(c).is_err()
    c.name = "bad name"
    assert url.set_cookie(c).is_err()
    c.name = "s"
    c.value = "v;admin=1"
    assert url.set_cookie(c).is_err()
    c.value = "v"
    c.path = "/\r\nInjected: true"
    assert url.set_cookie(c).is_err()
    c.path = "/"
    c.domain = "example.org; Secure"
    assert url.set_cookie(c).is_err()
}

test "format preserves parsed URL fields" {
    let original = "https:/" + "/u%40x:p%3A%2F%2B@[2001:db8::1]:8443/a%2Fb?x=1#part"
    let parsed = url.parse(original)?
    assert url.format(parsed) == original
    assert url.parse(url.format(parsed))? == parsed
    assert url.format(url.parse("HTTPS:/" + "/EXAMPLE.COM")?) == "https:/" + "/example.com/"
}
