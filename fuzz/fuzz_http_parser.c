#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <pthread.h>
#include <stdbool.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

static __attribute__((cold, noreturn, noinline)) void mg_panic(const char *msg) {
    fprintf(stderr, "panic: %s\n", msg);
    _exit(101);
}

#ifndef MG_API
#define MG_API
#endif

#include "../src/utf8.h"

typedef struct mg_str_hdr {
    uint64_t rc;
    int64_t cap;
    char data[];
} mg_str_hdr;

#define MG_SSO_BIT (UINT64_C(1) << 63)
#define MG_SSO_MAX 24

typedef struct mg_str {
    uint64_t meta;
    union {
        struct {
            const char *ptr;
            mg_str_hdr *owner;
        } h;
        char buf[MG_SSO_MAX];
    } u;
} mg_str;

static inline int64_t mg_str_len(mg_str s) { return (int64_t)(s.meta & ~MG_SSO_BIT); }
static inline const char *mg_str_ptr(const mg_str *s) { return (s->meta & MG_SSO_BIT) ? s->u.buf : s->u.h.ptr; }
static inline mg_str mg_str_from_static(const char *p, int64_t n) { return (mg_str){ (uint64_t)n, .u.h = { p, NULL } }; }
static inline mg_str mg_str_from_cstr(const char *p) { return mg_str_from_static(p, (int64_t)strlen(p)); }
static inline mg_str mg_str_make_sso(const char *p, int64_t n) {
    mg_str s;
    s.meta = MG_SSO_BIT | (uint64_t)n;
    if (n > 0) memcpy(s.u.buf, p, (size_t)n);
    return s;
}
static inline mg_str mg_str_from_bytes(const char *p, int64_t n) {
    if (n <= 0) return mg_str_from_static("", 0);
    if (n <= MG_SSO_MAX) return mg_str_make_sso(p, n);
    mg_str_hdr *h = (mg_str_hdr *)malloc(sizeof(mg_str_hdr) + (size_t)n + 1u);
    if (!h) mg_panic("out of memory");
    h->rc = 1;
    h->cap = n;
    memcpy(h->data, p, (size_t)n);
    h->data[n] = '\0';
    return (mg_str){ (uint64_t)n, .u.h = { h->data, h } };
}
static inline void mg_release_str(mg_str s) {
    if (!(s.meta & MG_SSO_BIT) && s.u.h.owner) {
        if (--s.u.h.owner->rc == 0) free(s.u.h.owner);
    }
}

static void mg_sleep_ms(int64_t ms) {
    if (ms <= 0) return;
    struct timespec remaining = { .tv_sec = ms / 1000, .tv_nsec = (ms % 1000) * 1000000 };
    while (nanosleep(&remaining, &remaining) < 0 && errno == EINTR) {}
}

#include "../src/release_c/context.c"
#include "../src/release_c/net.c"

static uint64_t g_state = 0x9E3779B97F4A7C15ULL;
static uint64_t g_accepted = 0;
static uint64_t g_rejected = 0;
static uint64_t g_adv_checked = 0;
static uint64_t g_adv_failed = 0;

static uint64_t xs64(void) {
    uint64_t x = g_state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    g_state = x;
    return x;
}

static uint32_t pick(uint32_t n) {
    return (uint32_t)(xs64() % (uint64_t)(n ? n : 1u));
}

static const char *METHODS[] = { "GET", "POST", "PUT", "DELETE", "HEAD", "OPTIONS", "PATCH", "TRACE", "CONNECT", "PRI", "X", "G ET" };
static const char *PATHS[] = { "/", "/a/b", "/a?x=1&y=2", "//", "/%2e%2e%2f", "/\x00x", "/" };
static const char *HDRS[] = {
    "Host: x", "Content-Length: 0", "Content-Length: 5", "Content-Length: 99999999999999999999",
    "Content-Length: -1", "Content-Length: 1e3", "Transfer-Encoding: chunked",
    "Transfer-Encoding: identity", "Transfer-Encoding: gzip, chunked", "Content-Length: 5\r\nTransfer-Encoding: chunked",
    "Transfer-Encoding: chunked\r\nContent-Length: 5", "Connection: keep-alive", "Connection: close",
    "X-Junk: " "\x00\x01\x02", "X: ", ": value", "NoColonHere", "X-Space:   spaced   ",
    "X-Fold: a\r\n\tb", "X-Unicode: \xc3\x28", "X-Long: ", "Host : x", "X-Bare\rIn: a", "X-Nul: a\x00b"
};
static const char *LINES[] = { "HTTP/1.1", "HTTP/1.0", "HTTP/9.9", "HTTP/1.", "HTTP/2.0", "HTTP/1.11", "http/1.1", "HTTP/1.1 extra" };
static const char *BODIES[] = { "", "a", "hello", "5\r\nhello\r\n0\r\n\r\n", "-1\r\nx\r\n", "zz\r\nx\r\n", "0\r\n", "ffffffffffffffffff\r\n" };
static const char *TAILS[] = { "\r\n\r\n", "\n\n", "\r\n", "\r\n\r\n\r\n", "\r\n \r\n\r\n", "" };

static size_t build_request(uint8_t *out, size_t cap) {
    size_t n = 0;
    if (pick(24u) == 0u) {
        size_t len = pick(200u) + 1u;
        if (len > cap - 8u) len = cap - 8u;
        for (size_t i = 0; i < len; ++i) out[n++] = (uint8_t)(xs64() & 0xFFu);
        return n;
    }
    const char *m = METHODS[pick((uint32_t)(sizeof(METHODS) / sizeof(METHODS[0])))];
    n += (size_t)snprintf((char *)out + n, cap - n, "%s", m);
    if (pick(12u) == 0u) out[n++] = ' ';
    out[n++] = ' ';
    uint32_t pidx = pick((uint32_t)(sizeof(PATHS) / sizeof(PATHS[0])));
    if (pidx == 5u) {
        out[n++] = '/';
        out[n++] = '\0';
        out[n++] = 'x';
    } else {
        const char *p = PATHS[pidx];
        size_t plen = strlen(p);
        memcpy(out + n, p, plen);
        n += plen;
    }
    out[n++] = ' ';
    const char *v = LINES[pick((uint32_t)(sizeof(LINES) / sizeof(LINES[0])))];
    n += (size_t)snprintf((char *)out + n, cap - n, "%s", v);
    out[n++] = '\r';
    out[n++] = '\n';
    uint32_t nh = pick(8u);
    if (pick(64u) == 0u) nh = 120u;
    for (uint32_t i = 0; i < nh; ++i) {
        const char *h = HDRS[pick((uint32_t)(sizeof(HDRS) / sizeof(HDRS[0])))];
        size_t hl = strlen(h);
        if (n + hl + 8u >= cap) break;
        memcpy(out + n, h, hl);
        n += hl;
        if (strcmp(h, "X-Long: ") == 0) {
            uint32_t rep = pick(4000u) + 8u;
            for (uint32_t k = 0; k < rep && n + 2u < cap; ++k) out[n++] = (uint8_t)('a' + (k % 26u));
        }
        out[n++] = '\r';
        out[n++] = '\n';
    }
    const char *t = TAILS[pick((uint32_t)(sizeof(TAILS) / sizeof(TAILS[0])))];
    size_t tl = strlen(t);
    if (n + tl < cap) { memcpy(out + n, t, tl); n += tl; }
    const char *b = BODIES[pick((uint32_t)(sizeof(BODIES) / sizeof(BODIES[0])))];
    size_t bl = strlen(b);
    if (n + bl < cap) { memcpy(out + n, b, bl); n += bl; }
    if (pick(16u) == 0u && n < cap) out[n++] = (uint8_t)(xs64() & 0xFFu);
    return n;
}

static mg_http_srv parser_server(void) {
    return (mg_http_srv){
        .fd = -1,
        .wake = { -1, -1 },
#if defined(__linux__)
        .ready = -1,
#endif
        .refs = 1,
        .admitted = 1,
        .body_limit = MG_NET_MAX_BODY_BYTES,
        .read_ms = MG_NET_SLOWLORIS_DEADLINE_MS,
        .write_ms = 5000,
    };
}

static const char *parse_request(mg_http_conn *c, int64_t *handle) {
    bool empty = false;
    bool waiting;
    const char *error;
    do {
        waiting = false;
        error = mg_net_http_parse_conn_handle(c, true, &empty, &waiting);
        int64_t remaining = c->parse_deadline_ms - mg_net_mono_ms();
        if (waiting && remaining > 0) (void)mg_net_await(c->fd, 0, remaining);
    } while (!error && waiting);

    mg_net_lock();
    if (!error && !empty) {
        if (mg_pool_put(&mg_http_conns, c, handle)) {
            c->handle = *handle;
            c->dispatched = true;
        } else {
            error = "connection table full";
        }
    }
    if (!*handle) mg_http_finish_locked(c, false);
    mg_net_unlock();
    return error;
}

static bool response_matches(int fd, const char *expected, size_t len) {
    size_t off = 0;
    for (;;) {
        char buf[256];
        ssize_t n = recv(fd, buf, sizeof(buf), MSG_DONTWAIT);
        if (n < 0 && errno == EINTR) continue;
        if (n == 0 || (n < 0 && errno == ECONNRESET && len > 0)) return off == len;
        if (n < 0 || (size_t)n > len - off || memcmp(buf, expected + off, (size_t)n) != 0) return false;
        off += (size_t)n;
    }
}

static int feed_and_parse(const uint8_t *data, size_t len, const char *response, const char *timeout_error) {
    int sv[2];
    if (socketpair(AF_UNIX, SOCK_STREAM, 0, sv) != 0) return -1;
    bool timed_out = false;
    if (!mg_net_set_nonblock(sv[1], true) ||
        !mg_net_write_all_deadline(sv[0], data, len, mg_net_after_ms(1000), &timed_out)) {
        close(sv[0]);
        close(sv[1]);
        return -1;
    }
    mg_http_srv server = parser_server();
    mg_http_conn *c = mg_http_conn_attach(&server, (mg_http_idle){ .fd = sv[1] });
    if (timeout_error) {
        c->parse_deadline_ms = mg_net_after_ms(250);
    } else {
        shutdown(sv[0], SHUT_WR);
    }
    int64_t id = 0;
    const char *err = parse_request(c, &id);
    int rc = err ? 1 : 0;
    if (err) {
        g_rejected++;
        if (id != 0 || server.current != NULL || server.admitted != 0) rc = -1;
    } else {
        g_accepted++;
        if (id != 0) {
            mg_str m = mg_net_http_req_method(id);
            mg_str p = mg_net_http_req_path(id);
            mg_str q = mg_net_http_req_query(id);
            mg_str b = mg_net_http_req_body(id);
            mg_str h = mg_net_http_req_header(id, mg_str_from_cstr("content-length"));
            (void)mg_str_len(m); (void)mg_str_len(p); (void)mg_str_len(q);
            (void)mg_str_len(b); (void)mg_str_len(h);
            mg_release_str(m); mg_release_str(p); mg_release_str(q);
            mg_release_str(b); mg_release_str(h);
            mg_net_http_close(id);
        }
    }
    if (response && !response_matches(sv[0], response, strlen(response))) rc = -1;
    if (timeout_error && (!err || strcmp(err, timeout_error) != 0)) rc = -1;
    close(sv[0]);
    return rc;
}

static void run_one(const uint8_t *data, size_t len) {
    int rc = feed_and_parse(data, len, NULL, NULL);
    if (rc < 0) {
        g_adv_failed++;
        fprintf(stderr, "fuzz case failed: state retained after parse failure\n");
    }
}

static const char BODY_INTERRUPTED[] = "POST /admin/delete HTTP/1.1\r\nHost: x\r\nContent-Length: 64\r\n\r\npartial";

static const char ADV_SPACE_COLON[] = "GET / HTTP/1.1\r\nHost : x\r\n\r\n";
static const char ADV_TAB_COLON[] = "GET / HTTP/1.1\r\nHost\t: x\r\n\r\n";
static const char ADV_FOLD_SP[] = "GET / HTTP/1.1\r\nHost: x\r\nX: a\r\n b\r\n\r\n";
static const char ADV_FOLD_TAB[] = "GET / HTTP/1.1\r\nHost: x\r\nX: a\r\n\tb\r\n\r\n";
static const char ADV_LEAD_SP[] = "GET / HTTP/1.1\r\n Host: x\r\n\r\n";
static const char ADV_BARE_CR[] = "GET / HTTP/1.1\r\nHost: a\rb\r\n\r\n";
static const char ADV_BARE_LF[] = "GET / HTTP/1.1\r\nHost: a\nX: b\r\n\r\n";
static const char ADV_NAME_NUL[] = "GET / HTTP/1.1\r\nHo\0st: x\r\n\r\n";
static const char ADV_VALUE_NUL[] = "GET / HTTP/1.1\r\nHost: a\0b\r\n\r\n";
static const char ADV_METHOD_NUL[] = "G\0T / HTTP/1.1\r\nHost: x\r\n\r\n";
static const char ADV_URI_NUL[] = "GET /a\0b HTTP/1.1\r\nHost: x\r\n\r\n";
static const char ADV_VALUE_DEL[] = "GET / HTTP/1.1\r\nHost: a\x7f" "b\r\n\r\n";
static const char ADV_VALUE_CTL[] = "GET / HTTP/1.1\r\nHost: a\x01" "b\r\n\r\n";
static const char ADV_NAME_CTL[] = "GET / HTTP/1.1\r\nHo\x01st: x\r\n\r\n";
static const char ADV_NAME_SEP[] = "GET / HTTP/1.1\r\nHo(st: x\r\n\r\n";
static const char ADV_EMPTY_NAME[] = "GET / HTTP/1.1\r\n: value\r\n\r\n";
static const char ADV_NO_COLON[] = "GET / HTTP/1.1\r\nNoColonHere\r\n\r\n";
static const char ADV_DUP_CL_CONFLICT[] = "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\nhello";
static const char ADV_CL_TE[] = "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n";
static const char ADV_TE_CL[] = "POST / HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\nContent-Length: 5\r\n\r\n0\r\n\r\n";
static const char ADV_CL_NEG[] = "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: -1\r\n\r\n";
static const char ADV_CL_SCI[] = "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 1e3\r\n\r\n";
static const char ADV_CL_PLUS[] = "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: +5\r\n\r\nhello";
static const char ADV_CL_OVERFLOW[] = "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 99999999999999999999\r\n\r\n";
static const char ADV_CL_EMPTY[] = "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: \r\n\r\n";
static const char ADV_CL_HUGE[] = "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 999999999\r\n\r\n";
static const char ADV_TE_DUP_BAD[] = "POST / HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: gzip\r\nTransfer-Encoding: gzip\r\n\r\n";
static const char ADV_METHOD_DELIM[] = "G(T / HTTP/1.1\r\n\r\n";
static const char ADV_METHOD_CTL[] = "GE\x01T / HTTP/1.1\r\n\r\n";
static const char ADV_METHOD_SPACE[] = "GE T / HTTP/1.1\r\n\r\n";
static const char ADV_URI_CTL[] = "GET /a\x01" "b HTTP/1.1\r\n\r\n";
static const char ADV_URI_DEL[] = "GET /a\x7f" "b HTTP/1.1\r\n\r\n";
static const char ADV_VER_111[] = "GET / HTTP/1.11\r\nHost: x\r\n\r\n";
static const char ADV_VER_20[] = "GET / HTTP/2.0\r\nHost: x\r\n\r\n";
static const char ADV_VER_LOWER[] = "GET / http/1.1\r\nHost: x\r\n\r\n";
static const char ADV_RL_DOUBLE_SP[] = "GET  / HTTP/1.1\r\nHost: x\r\n\r\n";
static const char ADV_MISSING_HOST[] = "GET / HTTP/1.1\r\n\r\n";
static const char ADV_DUP_HOST[] = "GET / HTTP/1.1\r\nHost: x\r\nhOsT: x\r\n\r\n";
static const char ADV_HTTP10_NO_HOST[] = "GET / HTTP/1.0\r\n\r\n";
static const char ADV_CHUNKED_NO_BODY[] = "POST / HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n";
static const char ADV_HEADER_UTF8[] = "GET / HTTP/1.1\r\nHost: x\r\nX: \xc3\x28\r\n\r\n";
static const char ADV_OK_SIMPLE[] = "GET /a?b=c HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n";
static const char ADV_OK_DUP_CL_SAME[] = "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nContent-Length: 5\r\n\r\nhello";
static const char ADV_OK_TAB_VALUE[] = "GET / HTTP/1.1\r\nHost: x\r\nX-T: a\tb\r\nConnection: close\r\n\r\n";

typedef struct mg_adv {
    const char *name;
    const char *data;
    size_t len;
    int status;
} mg_adv;

static const mg_adv ADVERSARIAL[] = {
    { "space-before-colon", ADV_SPACE_COLON, sizeof(ADV_SPACE_COLON) - 1u, 400 },
    { "tab-before-colon", ADV_TAB_COLON, sizeof(ADV_TAB_COLON) - 1u, 400 },
    { "obs-fold-space", ADV_FOLD_SP, sizeof(ADV_FOLD_SP) - 1u, 400 },
    { "obs-fold-tab", ADV_FOLD_TAB, sizeof(ADV_FOLD_TAB) - 1u, 400 },
    { "space-before-first-header", ADV_LEAD_SP, sizeof(ADV_LEAD_SP) - 1u, 400 },
    { "bare-cr-in-value", ADV_BARE_CR, sizeof(ADV_BARE_CR) - 1u, 400 },
    { "bare-lf-in-value", ADV_BARE_LF, sizeof(ADV_BARE_LF) - 1u, 400 },
    { "nul-in-header-name", ADV_NAME_NUL, sizeof(ADV_NAME_NUL) - 1u, 400 },
    { "nul-in-header-value", ADV_VALUE_NUL, sizeof(ADV_VALUE_NUL) - 1u, 400 },
    { "nul-in-method", ADV_METHOD_NUL, sizeof(ADV_METHOD_NUL) - 1u, 400 },
    { "nul-in-uri", ADV_URI_NUL, sizeof(ADV_URI_NUL) - 1u, 400 },
    { "del-in-header-value", ADV_VALUE_DEL, sizeof(ADV_VALUE_DEL) - 1u, 400 },
    { "ctl-in-header-value", ADV_VALUE_CTL, sizeof(ADV_VALUE_CTL) - 1u, 400 },
    { "ctl-in-header-name", ADV_NAME_CTL, sizeof(ADV_NAME_CTL) - 1u, 400 },
    { "separator-in-header-name", ADV_NAME_SEP, sizeof(ADV_NAME_SEP) - 1u, 400 },
    { "empty-header-name", ADV_EMPTY_NAME, sizeof(ADV_EMPTY_NAME) - 1u, 400 },
    { "header-without-colon", ADV_NO_COLON, sizeof(ADV_NO_COLON) - 1u, 400 },
    { "dup-conflicting-content-length", ADV_DUP_CL_CONFLICT, sizeof(ADV_DUP_CL_CONFLICT) - 1u, 400 },
    { "content-length-plus-te", ADV_CL_TE, sizeof(ADV_CL_TE) - 1u, 400 },
    { "te-plus-content-length", ADV_TE_CL, sizeof(ADV_TE_CL) - 1u, 400 },
    { "content-length-negative", ADV_CL_NEG, sizeof(ADV_CL_NEG) - 1u, 400 },
    { "content-length-scientific", ADV_CL_SCI, sizeof(ADV_CL_SCI) - 1u, 400 },
    { "content-length-plus-sign", ADV_CL_PLUS, sizeof(ADV_CL_PLUS) - 1u, 400 },
    { "content-length-overflow", ADV_CL_OVERFLOW, sizeof(ADV_CL_OVERFLOW) - 1u, 400 },
    { "content-length-empty", ADV_CL_EMPTY, sizeof(ADV_CL_EMPTY) - 1u, 400 },
    { "content-length-above-body-cap", ADV_CL_HUGE, sizeof(ADV_CL_HUGE) - 1u, 413 },
    { "duplicate-te-without-chunked", ADV_TE_DUP_BAD, sizeof(ADV_TE_DUP_BAD) - 1u, 501 },
    { "method-delimiter-char", ADV_METHOD_DELIM, sizeof(ADV_METHOD_DELIM) - 1u, 400 },
    { "method-ctl-char", ADV_METHOD_CTL, sizeof(ADV_METHOD_CTL) - 1u, 400 },
    { "method-with-space", ADV_METHOD_SPACE, sizeof(ADV_METHOD_SPACE) - 1u, 400 },
    { "uri-ctl-char", ADV_URI_CTL, sizeof(ADV_URI_CTL) - 1u, 400 },
    { "uri-del-char", ADV_URI_DEL, sizeof(ADV_URI_DEL) - 1u, 400 },
    { "version-1-11", ADV_VER_111, sizeof(ADV_VER_111) - 1u, 505 },
    { "version-http2", ADV_VER_20, sizeof(ADV_VER_20) - 1u, 505 },
    { "version-lowercase", ADV_VER_LOWER, sizeof(ADV_VER_LOWER) - 1u, 400 },
    { "request-line-double-space", ADV_RL_DOUBLE_SP, sizeof(ADV_RL_DOUBLE_SP) - 1u, 400 },
    { "http11-missing-host", ADV_MISSING_HOST, sizeof(ADV_MISSING_HOST) - 1u, 400 },
    { "http11-duplicate-host", ADV_DUP_HOST, sizeof(ADV_DUP_HOST) - 1u, 400 },
    { "http10-without-host", ADV_HTTP10_NO_HOST, sizeof(ADV_HTTP10_NO_HOST) - 1u, 0 },
    { "truncated-chunked-body", ADV_CHUNKED_NO_BODY, sizeof(ADV_CHUNKED_NO_BODY) - 1u, 400 },
    { "invalid-header-utf8", ADV_HEADER_UTF8, sizeof(ADV_HEADER_UTF8) - 1u, 400 },
    { "ok-simple", ADV_OK_SIMPLE, sizeof(ADV_OK_SIMPLE) - 1u, 0 },
    { "ok-duplicate-same-content-length", ADV_OK_DUP_CL_SAME, sizeof(ADV_OK_DUP_CL_SAME) - 1u, 0 },
    { "ok-tab-in-header-value", ADV_OK_TAB_VALUE, sizeof(ADV_OK_TAB_VALUE) - 1u, 0 }
};

static size_t build_many_headers(uint8_t *out, size_t cap, unsigned extra) {
    size_t n = (size_t)snprintf((char *)out, cap, "GET / HTTP/1.1\r\nHost: x\r\n");
    for (unsigned i = 0; i < extra && n + 32u < cap; ++i) {
        n += (size_t)snprintf((char *)out + n, cap - n, "X-H-%03u: v\r\n", i);
    }
    n += (size_t)snprintf((char *)out + n, cap - n, "\r\n");
    return n;
}

static size_t build_large_header(uint8_t *out, size_t size, bool complete) {
    static const char prefix[] = "GET / HTTP/1.1\r\nHost: x\r\nX-Pad: ";
    memcpy(out, prefix, sizeof(prefix) - 1u);
    memset(out + sizeof(prefix) - 1u, 'a', size - (sizeof(prefix) - 1u));
    if (complete) memcpy(out + size - 4u, "\r\n\r\n", 4u);
    return size;
}

#define ERROR_REPLY(status) "HTTP/1.1 " status "\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"

static void check_case(const char *name, const uint8_t *data, size_t len, int status, const char *timeout_error) {
    const char *response;
    switch (status) {
        case 0: response = ""; break;
        case 400: response = ERROR_REPLY("400 Bad Request"); break;
        case 408: response = ERROR_REPLY("408 Request Timeout"); break;
        case 413: response = ERROR_REPLY("413 Payload Too Large"); break;
        case 431: response = ERROR_REPLY("431 Request Header Fields Too Large"); break;
        case 501: response = ERROR_REPLY("501 Not Implemented"); break;
        case 505: response = ERROR_REPLY("505 HTTP Version Not Supported"); break;
        default: mg_panic("unknown expected HTTP status");
    }
    int got = feed_and_parse(data, len, response, timeout_error);
    g_adv_checked++;
    if (got != (status != 0)) {
        g_adv_failed++;
        fprintf(stderr, "adversarial case failed: %s (expected %d, parse result %d)\n", name, status, got);
    }
}

#undef ERROR_REPLY

static void check_head_response(bool with_headers) {
    static const char request[] = "HEAD / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n";
    static const char expected[] = "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 5\r\nConnection: close\r\n\r\n";
    static const uint8_t body[] = "hello";
    int sv[2];
    bool ok = false;
    if (socketpair(AF_UNIX, SOCK_STREAM, 0, sv) == 0) {
        int64_t id = 0;
        bool timed_out = false;
        if (mg_net_write_all_deadline(sv[0], request, sizeof(request) - 1u, mg_net_after_ms(1000), &timed_out)) {
            mg_http_srv server = parser_server();
            mg_http_conn *c = mg_http_conn_attach(&server, (mg_http_idle){ .fd = sv[1] });
            ok = !parse_request(c, &id) && id != 0;
            mg_str method = mg_net_http_req_method(id);
            if (ok && mg_str_len(method) == 4 && memcmp(mg_str_ptr(&method), "HEAD", 4u) == 0) {
                int64_t written = 0;
                mg_str key = mg_str_from_cstr("Content-Type");
                mg_str type = mg_str_from_cstr("text/plain");
                const char *err = with_headers
                    ? mg_net_http_respond_headers(id, 200, &key, &type, 1, body, sizeof(body) - 1u, &written)
                    : mg_net_http_respond_bytes(id, 200, type, body, sizeof(body) - 1u, &written);
                ok = !err && written == (int64_t)(sizeof(expected) - 1u)
                    && response_matches(sv[0], expected, sizeof(expected) - 1u);
            } else {
                ok = false;
            }
            mg_release_str(method);
            mg_net_http_close(id);
        } else {
            close(sv[1]);
        }
        close(sv[0]);
    }
    g_adv_checked++;
    if (!ok) {
        g_adv_failed++;
        fprintf(stderr, "adversarial case failed: HEAD response (%s)\n", with_headers ? "custom headers" : "raw");
    }
}

static void run_adversarial(uint8_t *big) {
    signal(SIGPIPE, SIG_IGN);
    for (size_t i = 0; i < sizeof(ADVERSARIAL) / sizeof(ADVERSARIAL[0]); ++i) {
        check_case(ADVERSARIAL[i].name, (const uint8_t *)ADVERSARIAL[i].data,
                   ADVERSARIAL[i].len, ADVERSARIAL[i].status, NULL);
    }
    size_t n100 = build_many_headers(big, 65536u, 99u);
    check_case("exactly-100-headers-accepted", big, n100, 0, NULL);
    size_t n101 = build_many_headers(big, 65536u, 100u);
    check_case("101-headers-rejected", big, n101, 431, NULL);
    size_t nbig = build_large_header(big, MG_NET_MAX_HEADER_BYTES + 4u, true);
    check_case("oversized-header-block-rejected", big, nbig, 431, NULL);
    nbig = build_large_header(big, MG_NET_MAX_HEADER_BYTES, false);
    check_case("unterminated-header-block-at-cap", big, nbig, 431, NULL);
    check_case("empty-input-eof", big, 0u, 0, NULL);
    static const uint8_t partial_header[] = "GET / HTTP/1.1\r\n";
    check_case("header-timeout", partial_header, sizeof(partial_header) - 1u, 408, "slowloris header timeout");
    check_case("body-timeout", (const uint8_t *)BODY_INTERRUPTED, sizeof(BODY_INTERRUPTED) - 1u,
               408, "slowloris body timeout");
    check_case("interrupted-body", (const uint8_t *)BODY_INTERRUPTED, sizeof(BODY_INTERRUPTED) - 1u, 400, NULL);
    check_head_response(false);
    check_head_response(true);
}

#if defined(FUZZ_STANDALONE) || defined(FUZZ_HTTP_STANDALONE)
int main(int argc, char **argv) {
    signal(SIGPIPE, SIG_IGN);
    uint64_t iters = 5000;
    if (argc > 1) {
        uint64_t v = strtoull(argv[1], NULL, 10);
        if (v > 0) iters = v;
    }
    if (argc > 2) g_state = strtoull(argv[2], NULL, 10) | 1ULL;
    uint8_t *buf = (uint8_t *)malloc(90000u);
    if (!buf) return 2;
    run_adversarial(buf);
    signal(SIGPIPE, SIG_IGN);
    for (uint64_t i = 0; i < iters; ++i) {
        size_t n = build_request(buf, 90000u);
        run_one(buf, n);
    }
    mg_net_cleanup();
    free(buf);
    printf("fuzz_http_parser: iterations=%llu accepted=%llu rejected=%llu adversarial=%llu failed=%llu\n",
           (unsigned long long)iters, (unsigned long long)g_accepted, (unsigned long long)g_rejected,
           (unsigned long long)g_adv_checked, (unsigned long long)g_adv_failed);
    return g_adv_failed == 0u ? 0 : 1;
}
#else
int LLVMFuzzerTestOneInput(const uint8_t *data, size_t size) {
    if (size > 131072u) return 0;
    run_one(data, size);
    return 0;
}

__attribute__((weak)) int main(int argc, char **argv) {
    int glyph_count = argc;
    const char *why = argv[0];
    if (glyph_count > 0 && why && why[0] == '\0') return 2;
    uint8_t *buf = (uint8_t *)malloc(90000u);
    if (!buf) return 2;
    run_adversarial(buf);
    signal(SIGPIPE, SIG_IGN);
    for (uint64_t i = 0; i < 5000u; ++i) {
        size_t n = build_request(buf, 90000u);
        run_one(buf, n);
    }
    mg_net_cleanup();
    free(buf);
    printf("fuzz_http_parser: iterations=5000 accepted=%llu rejected=%llu adversarial=%llu failed=%llu\n",
           (unsigned long long)g_accepted, (unsigned long long)g_rejected,
           (unsigned long long)g_adv_checked, (unsigned long long)g_adv_failed);
    return g_adv_failed == 0u ? 0 : 1;
}
#endif
