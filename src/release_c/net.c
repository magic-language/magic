#include <arpa/inet.h>
#include <dlfcn.h>
#include <netdb.h>
#include <limits.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <poll.h>
#include <signal.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/uio.h>
#if defined(__linux__)
#include <sys/epoll.h>
#else
#include <sys/event.h>
#endif

#define MG_NET_IO_TIMEOUT_SEC 5
#define MG_NET_DEFAULT_HTTP_TIMEOUT_MS INT64_C(30000)
#define MG_NET_MAX_HEADER_BYTES 65536u
#define MG_NET_MAX_BODY_BYTES (16u * 1024u * 1024u)
#define MG_NET_MAX_HEADER_COUNT 100u
#define MG_NET_MAX_METHOD_LEN 32u
#define MG_NET_MAX_URI_LEN 8192u

#if defined(MG_FIBER_AVAILABLE)
#define MG_NET_FIBER 1
#endif

#if defined(MG_NET_FIBER)
typedef mg_fmutex mg_net_mu_t;
#define MG_NET_MU_INIT(m) mg_fmutex_init(m)
#define MG_NET_MU_DESTROY(m) mg_fmutex_destroy(m)
#define MG_NET_MU_LOCK(m) mg_fmutex_lock(m)
#define MG_NET_MU_UNLOCK(m) mg_fmutex_unlock(m)
#else
typedef pthread_mutex_t mg_net_mu_t;
#define MG_NET_MU_INIT(m) pthread_mutex_init((m), NULL)
#define MG_NET_MU_DESTROY(m) pthread_mutex_destroy(m)
#define MG_NET_MU_LOCK(m) pthread_mutex_lock(m)
#define MG_NET_MU_UNLOCK(m) pthread_mutex_unlock(m)
static inline bool mg_in_fiber(void) { return false; }
#endif

static bool mg_net_set_nonblock(int fd, bool nb);

static bool mg_net_await(int fd, int want_write, int64_t timeout_ms) {
#if defined(MG_NET_FIBER)
    return mg_await_fd(fd, want_write, timeout_ms);
#else
    int wait_ms = timeout_ms < 0 ? -1 : (int)(timeout_ms > 60000 ? 60000 : timeout_ms);
    struct pollfd pfd;
    pfd.fd = fd;
    pfd.events = (short)(want_write ? POLLOUT : POLLIN);
    pfd.revents = 0;
    int pr = poll(&pfd, 1u, wait_ms);
    if (pr < 0) return false;
    return pr > 0;
#endif
}

#if defined(MG_FIBER_NATIVE)
static MG_NOINLINE int mg_net_io_errno(void) {
    int value = errno;
    __asm__ __volatile__("" : "+r"(value) :: "memory");
    return value;
}
#else
static inline int mg_net_io_errno(void) { return errno; }
#endif

static inline void mg_net_nb_on(int fd) {
#if defined(MG_NET_FIBER)
    if (mg_in_fiber()) (void)mg_net_set_nonblock(fd, true);
#else
    (void)fd;
#endif
}

static void mg_net_close_fd(int fd) {
    if (fd < 0) return;
#if defined(MG_NET_FIBER)
    mg_netpoll_forget_fd(fd);
#endif
    close(fd);
}

typedef struct mg_net_gai {
    const char *host;
    const char *port;
    const struct addrinfo *hints;
    struct addrinfo *res;
    int rc;
} mg_net_gai;

#if defined(MG_FIBER_AVAILABLE) && defined(MG_FIBER_NATIVE)
static void mg_net_gai_task(void *raw) {
    mg_net_gai *g = (mg_net_gai *)raw;
    g->rc = getaddrinfo(g->host, g->port, g->hints, &g->res);
}
#endif

static int mg_net_resolve(const char *host, const char *port, const struct addrinfo *hints, struct addrinfo **out_res) {
#if defined(MG_FIBER_AVAILABLE) && defined(MG_FIBER_NATIVE)
    if (mg_in_fiber()) {
        mg_net_gai g;
        g.host = host;
        g.port = port;
        g.hints = hints;
        g.res = NULL;
        g.rc = EAI_FAIL;
        mg_blocking_run(mg_net_gai_task, &g);
        *out_res = g.res;
        return g.rc;
    }
#endif
    return getaddrinfo(host, port, hints, out_res);
}

typedef struct mg_resolve_job {
    mg_net_gai lookup;
    struct addrinfo hints;
    uint64_t refs;
    bool done;
} mg_resolve_job;

static void mg_resolve_release(mg_resolve_job *job) {
    if (__atomic_sub_fetch(&job->refs, 1u, __ATOMIC_ACQ_REL)) return;
    if (job->lookup.res) freeaddrinfo(job->lookup.res);
    free((char *)job->lookup.host);
    free((char *)job->lookup.port);
    free(job);
}

static void *mg_resolve_thread(void *raw) {
    mg_resolve_job *job = (mg_resolve_job *)raw;
    job->lookup.rc = getaddrinfo(job->lookup.host, job->lookup.port, &job->hints, &job->lookup.res);
    __atomic_store_n(&job->done, true, __ATOMIC_RELEASE);
    mg_resolve_release(job);
    return NULL;
}

static int mg_net_resolve_ctx(mg_context *ctx, const char *host, const char *port, const struct addrinfo *hints, struct addrinfo **out) {
    if (!ctx) return mg_net_resolve(host, port, hints, out);
    if (mg_context_error(ctx)) return EAI_AGAIN;
    struct addrinfo numeric = *hints;
    numeric.ai_flags |= AI_NUMERICHOST | AI_NUMERICSERV;
    int rc = getaddrinfo(host, port, &numeric, out);
    if (!rc) return 0;
    mg_resolve_job *job = (mg_resolve_job *)calloc(1u, sizeof(*job));
    if (!job) return EAI_MEMORY;
    job->lookup.host = strdup(host);
    job->lookup.port = strdup(port);
    job->hints = *hints;
    job->refs = 1;
    if (!job->lookup.host || !job->lookup.port) {
        mg_resolve_release(job);
        return EAI_MEMORY;
    }
    pthread_t thread;
    pthread_attr_t attr;
    pthread_attr_init(&attr);
    pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED);
    job->refs = 2;
    rc = pthread_create(&thread, &attr, mg_resolve_thread, job);
    pthread_attr_destroy(&attr);
    if (rc) {
        job->refs = 1;
        mg_resolve_release(job);
        return EAI_AGAIN;
    }
    rc = EAI_AGAIN;
    while (!__atomic_load_n(&job->done, __ATOMIC_ACQUIRE)) {
        if (mg_context_sleep(ctx, 5)) break;
    }
    if (__atomic_load_n(&job->done, __ATOMIC_ACQUIRE)) {
        *out = job->lookup.res;
        job->lookup.res = NULL;
        rc = job->lookup.rc;
    }
    mg_resolve_release(job);
    return rc;
}

static int64_t mg_net_wait_slice(mg_context *ctx, int64_t left) {
    return ctx && left > 5 ? 5 : left;
}

static const unsigned char MG_NET_URI_MAP[256] = {
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1
};

static const unsigned char MG_NET_HEADER_NAME_MAP[256] = {
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 1, 0, 1, 1, 1, 1, 1, 0, 0, 1, 1, 0, 1, 1, 0,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0,
    0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 1, 0, 1, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
};

static const unsigned char MG_NET_HEADER_VALUE_MAP[256] = {
    0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1
};

static inline bool mg_net_uri_token(unsigned char c) {
    return MG_NET_URI_MAP[c] != 0u;
}

static inline bool mg_net_header_name_token(unsigned char c) {
    return MG_NET_HEADER_NAME_MAP[c] != 0u;
}

static inline bool mg_net_header_value_token(unsigned char c) {
    return MG_NET_HEADER_VALUE_MAP[c] != 0u;
}

static inline bool mg_net_method_token(unsigned char c) {
    if (c >= (unsigned char)'A' && c <= (unsigned char)'Z') return true;
    return MG_NET_HEADER_NAME_MAP[c] != 0u;
}

static bool mg_net_validate_method(const char *s, size_t n) {
    if (n == 0u || n > (size_t)MG_NET_MAX_METHOD_LEN) return false;
    for (size_t i = 0; i < n; ++i) {
        if (!mg_net_method_token((unsigned char)s[i])) return false;
    }
    return true;
}

static bool mg_net_validate_uri(const char *s, size_t n) {
    if (n == 0u || n > (size_t)MG_NET_MAX_URI_LEN) return false;
    for (size_t i = 0; i < n; ++i) {
        if (!mg_net_uri_token((unsigned char)s[i])) return false;
    }
    return true;
}

static bool mg_net_validate_header_name(const char *s, size_t n) {
    if (n == 0u) return false;
    for (size_t i = 0; i < n; ++i) {
        if (!mg_net_header_name_token((unsigned char)s[i])) return false;
    }
    return true;
}

static bool mg_net_validate_header_value(const char *s, size_t n) {
    for (size_t i = 0; i < n; ++i) {
        if (!mg_net_header_value_token((unsigned char)s[i])) return false;
    }
    return true;
}

static bool mg_net_parse_u64_strict(const char *s, size_t n, uint64_t *out) {
    if (n == 0u) return false;
    size_t i = 0u;
    while (i < n && (s[i] == ' ' || s[i] == '\t')) i++;
    size_t end = n;
    while (end > i && (s[end - 1u] == ' ' || s[end - 1u] == '\t')) end--;
    if (end == i) return false;
    uint64_t v = 0;
    for (; i < end; ++i) {
        unsigned char c = (unsigned char)s[i];
        if (c < (unsigned char)'0' || c > (unsigned char)'9') return false;
        uint64_t d = (uint64_t)(c - (unsigned char)'0');
        if (v > (UINT64_MAX - d) / 10u) return false;
        v = v * 10u + d;
    }
    *out = v;
    return true;
}

static bool mg_net_ieq(const char *a, size_t alen, const char *b, size_t blen);

static bool mg_net_value_token_list_has(const char *s, size_t n, const char *tok) {
    size_t tlen = strlen(tok);
    size_t i = 0u;
    while (i < n) {
        while (i < n && (s[i] == ' ' || s[i] == '\t' || s[i] == ',')) i++;
        size_t start = i;
        while (i < n && s[i] != ',') i++;
        size_t stop = i;
        while (stop > start && (s[stop - 1u] == ' ' || s[stop - 1u] == '\t')) stop--;
        if (stop - start == tlen && mg_net_ieq(s + start, stop - start, tok, tlen)) return true;
    }
    return false;
}

typedef struct mg_net_hdr {
    char *key;
    size_t key_len;
    char *val;
    size_t val_len;
} mg_net_hdr;

typedef struct mg_http_conn mg_http_conn;
typedef struct mg_http_srv mg_http_srv;
typedef struct mg_http_owner mg_http_owner;

typedef struct mg_http_peer {
    mg_http_conn *parsing;
    struct mg_http_peer *idle_next;
    struct mg_http_peer *idle_prev;
    struct mg_http_peer *ready_next;
    struct mg_http_peer **ready_prev;
    int fd;
    char *pending;
    size_t pending_len;
    size_t pending_cap;
    int64_t expires;
    size_t timer;
    uint32_t generation;
    bool watched;
} mg_http_peer;

typedef struct mg_http_shard {
    mg_http_owner *owner;
    int fd;
    int wake[2];
    int ready;
    unsigned index;
    uint32_t generation;
    bool listener_ready;
    int64_t wake_until;
    unsigned ready_budget;
    size_t fd_cap;
    mg_http_peer **fds;
    mg_http_peer *idle_head;
    mg_http_peer *idle_tail;
    mg_http_peer *ready_head;
    mg_http_peer **ready_tail;
    mg_http_peer **timers;
    size_t timer_len;
    size_t timer_cap;
    mg_http_conn *current;
    mg_http_conn *deferred;
} mg_http_shard;

struct mg_http_srv {
    int ready;
    int64_t port;
    int64_t handle;
    unsigned count;
    bool closed;
    bool draining;
    size_t refs;
    uint64_t admitted;
    int64_t config_workers;
    int64_t dispatch_limit;
    uint64_t dispatched;
    size_t body_limit;
    int64_t read_ms;
    int64_t write_ms;
    int64_t idle_ms;
    uint64_t connection_limit;
    mg_http_shard shards[];
};

struct mg_http_conn {
    int fd;
    mg_http_srv *server;
    mg_http_shard *shard;
    mg_http_peer *peer;
    mg_http_conn *next;
    mg_http_conn **prev;
    int64_t handle;
    size_t refs;
    mg_context *context;
    bool dispatched;
    bool dispatch_slot;
    bool writing;
    bool keep_alive;
    bool response_reusable;
    bool http11;
    char *pending;
    size_t pending_len;
    size_t pending_cap;
    char *raw;
    size_t raw_cap;
    const char *method;
    size_t method_len;
    const char *path;
    size_t path_len;
    const char *query;
    size_t query_len;
    size_t header_start;
    size_t header_end;
    size_t header_count;
    uint8_t *body;
    size_t body_len;
    bool body_in_raw;
    bool streaming;
    bool stream_reuse;
    bool stream_suppress_body;
    bool deferred;
    bool deferred_continue;
    int64_t parse_deadline_ms;
    size_t body_received;
    size_t body_cap;
    size_t chunk_pos;
    size_t chunk_remaining;
    size_t trailer_bytes;
    enum { MG_REQ_FIXED, MG_REQ_CHUNK_SIZE, MG_REQ_CHUNK_DATA, MG_REQ_CHUNK_END, MG_REQ_TRAILERS } parse_state;
};

typedef struct mg_tcp_socket {
    int fd;
    char *pending;
    size_t pending_len;
    size_t pending_pos;
    int64_t timeout_ms;
    uint64_t refs;
    bool listener;
    bool closed;
} mg_tcp_socket;

typedef struct mg_net_slot {
    uint32_t gen;
    bool alive;
    uint32_t next_free;
    void *item;
} mg_net_slot;

typedef struct mg_net_pool {
    mg_net_slot *slots;
    size_t cap;
    size_t len;
    uint32_t free_head;
    int64_t alive;
    uint32_t tag;
} mg_net_pool;

typedef struct mg_http_server_slot {
    int64_t handle;
    mg_http_srv *server;
} mg_http_server_slot;

struct mg_http_owner {
    _Alignas(64) pthread_mutex_t mu;
    mg_net_pool connections;
    mg_http_server_slot *servers;
    size_t server_cap;
};

static pthread_once_t mg_http_owners_once = PTHREAD_ONCE_INIT;
static mg_http_owner mg_http_owners[256];

static void mg_http_owners_init(void) {
    for (unsigned i = 0; i < 256; ++i) {
        pthread_mutex_init(&mg_http_owners[i].mu, NULL);
        mg_http_owners[i].connections.tag = 3u;
    }
}

static pthread_mutex_t mg_net_mu = PTHREAD_MUTEX_INITIALIZER;
static mg_net_pool mg_http_srvs = { .tag = 2u };
static mg_net_pool mg_tcp_sockets = { .tag = 1u };
static mg_net_pool mg_http_streams;
static mg_net_pool mg_keepalive;

static inline void mg_net_lock(void) {
    pthread_mutex_lock(&mg_net_mu);
}

static inline void mg_net_unlock(void) {
    pthread_mutex_unlock(&mg_net_mu);
}

static inline uint32_t mg_pool_low(int64_t h) {
    return (uint32_t)((uint64_t)h & UINT64_C(0xffffffff));
}

static inline uint32_t mg_pool_high(int64_t h) {
    return (uint32_t)(((uint64_t)h >> 32) & UINT64_C(0x1fffffff));
}

static inline int64_t mg_pool_handle(uint32_t tag, uint32_t idx, uint32_t gen) {
    return (int64_t)(((uint64_t)(tag & 3u) << 61)
        | ((uint64_t)(gen & 0x1fffffffu) << 32) | (uint64_t)idx);
}

static inline void *mg_pool_get(const mg_net_pool *p, int64_t h) {
    if (h <= 0 || ((uint64_t)h >> 61) != (uint64_t)p->tag) return NULL;
    uint32_t idx = mg_pool_low(h);
    uint32_t gen = mg_pool_high(h);
    if (idx == 0u || gen == 0u || (size_t)idx > p->len) return NULL;
    const mg_net_slot *s = &p->slots[idx - 1u];
    if (!s->alive || s->gen != gen) return NULL;
    return s->item;
}

static inline void *mg_pool_take(mg_net_pool *p, int64_t h) {
    if (h <= 0 || ((uint64_t)h >> 61) != (uint64_t)p->tag) return NULL;
    uint32_t idx = mg_pool_low(h);
    uint32_t gen = mg_pool_high(h);
    if (idx == 0u || gen == 0u || (size_t)idx > p->len) return NULL;
    mg_net_slot *s = &p->slots[idx - 1u];
    if (!s->alive || s->gen != gen) return NULL;
    void *item = s->item;
    s->item = NULL;
    s->alive = false;
    if (s->gen < 0x1fffffffu) {
        s->gen++;
        s->next_free = p->free_head;
        p->free_head = idx;
    }
    p->alive--;
    return item;
}

static inline bool mg_pool_put(mg_net_pool *p, void *item, int64_t *out_handle) {
    uint32_t idx = 0u;
    if (p->free_head != 0u) {
        idx = p->free_head;
        p->free_head = p->slots[idx - 1u].next_free;
    } else {
        if (p->len >= 0x7fffffffu) return false;
        if (p->len == p->cap) {
            size_t ncap = p->cap ? p->cap * 2u : 64u;
            if (ncap > 0x7fffffffu) ncap = 0x7fffffffu;
            if (ncap <= p->len) return false;
            mg_net_slot *ns = (mg_net_slot *)realloc(p->slots, ncap * sizeof(mg_net_slot));
            if (!ns) return false;
            memset(ns + p->cap, 0, (ncap - p->cap) * sizeof(mg_net_slot));
            p->slots = ns;
            p->cap = ncap;
        }
        idx = (uint32_t)(p->len + 1u);
        p->len++;
        if (p->slots[idx - 1u].gen == 0u) p->slots[idx - 1u].gen = 1u;
    }
    mg_net_slot *s = &p->slots[idx - 1u];
    s->item = item;
    s->alive = true;
    s->next_free = 0u;
    p->alive++;
    if (out_handle) *out_handle = mg_pool_handle(p->tag, idx, s->gen);
    return true;
}

static inline int64_t mg_net_handle_rebind(int64_t h) {
    if (h <= 0) return 0;
    uint32_t idx = mg_pool_low(h);
    uint32_t gen = mg_pool_high(h);
    if (idx == 0u || gen == 0u) return 0;
    return h;
}

static void mg_http_client_cleanup_locked(void);
static void mg_keepalive_cleanup_locked(void);
static void mg_http_client_stream_destroy(void *raw);
static const char *mg_http_write(mg_http_conn *c, const void *prefix, size_t prefix_len, const void *body, size_t body_len, const void *suffix, size_t suffix_len);

static void mg_http_conn_free(mg_http_conn *c) {
    if (!c) return;
    mg_net_close_fd(c->fd);
    if (!c->body_in_raw) free(c->body);
    free(c->raw);
    free(c->pending);
    mg_release_context(c->context);
    free(c);
}

static bool mg_net_shutting_down = false;
MG_API void mg_net_cleanup(void);

static inline int64_t mg_net_mono_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * INT64_C(1000) + (int64_t)(ts.tv_nsec / 1000000L);
}

static int64_t mg_net_after_ms(int64_t ms) {
    int64_t now = mg_net_mono_ms();
    return ms > INT64_MAX - now ? INT64_MAX : now + ms;
}

static inline int64_t mg_net_mono_us(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * INT64_C(1000000) + (int64_t)(ts.tv_nsec / 1000L);
}

static bool mg_net_apply_deadline(int fd, int64_t deadline_ms) {
    int64_t rem = deadline_ms - mg_net_mono_ms();
    if (rem <= 0) return false;
    struct timeval tv;
    tv.tv_sec = (time_t)(rem / INT64_C(1000));
    tv.tv_usec = (suseconds_t)((rem % INT64_C(1000)) * INT64_C(1000));
    if (tv.tv_sec == 0 && tv.tv_usec == 0) tv.tv_usec = 1000;
    (void)setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
    (void)setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));
    return true;
}

static bool mg_net_write_all_ctx(mg_context *ctx, int fd, const void *buf, size_t len, int64_t deadline_ms, bool *timed_out, size_t *sent_out) {
    const char *p = (const char *)buf;
    size_t sent = 0;
    if (sent_out) *sent_out = 0;
    while (sent < len) {
        if (mg_context_error(ctx)) return false;
        if (deadline_ms > 0 && !mg_net_apply_deadline(fd, deadline_ms)) {
            *timed_out = true;
            return false;
        }
        ssize_t n = write(fd, p + sent, len - sent);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) {
            if (errno == EAGAIN || errno == EWOULDBLOCK) {
                mg_net_nb_on(fd);
                int64_t left = deadline_ms == 0 ? 60000 : deadline_ms - mg_net_mono_ms();
                if (left <= 0) {
                    *timed_out = true;
                    return false;
                }
                (void)mg_net_await(fd, 1, mg_net_wait_slice(ctx, left));
                continue;
            }
            if (deadline_ms > 0 && mg_net_mono_ms() >= deadline_ms) *timed_out = true;
            return false;
        }
        if (n == 0) return false;
        sent += (size_t)n;
        if (sent_out) *sent_out = sent;
    }
    return true;
}

static bool mg_net_write_all_deadline(int fd, const void *buf, size_t len, int64_t deadline_ms, bool *timed_out) {
    return mg_net_write_all_ctx(NULL, fd, buf, len, deadline_ms, timed_out, NULL);
}

static inline void mg_net_set_cloexec(int fd) {
    if (fd >= 0) {
        int flags = fcntl(fd, F_GETFD, 0);
        if (flags >= 0) (void)fcntl(fd, F_SETFD, flags | FD_CLOEXEC);
    }
}

static int mg_net_socket_cloexec(int domain, int type, int protocol) {
#ifdef SOCK_CLOEXEC
    int s = socket(domain, type | SOCK_CLOEXEC, protocol);
    if (s >= 0) return s;
    if (errno != EINVAL && errno != EPROTOTYPE) return -1;
#endif
    int fd = socket(domain, type, protocol);
    if (fd >= 0) mg_net_set_cloexec(fd);
    return fd;
}

static int mg_net_connect_deadline(mg_context *ctx, struct addrinfo *res, int64_t deadline_ms, bool *timed_out) {
    *timed_out = false;
    for (struct addrinfo *ai = res; ai; ai = ai->ai_next) {
        int64_t rem = deadline_ms - mg_net_mono_ms();
        if (rem <= 0 || mg_context_error(ctx)) {
            *timed_out = true;
            return -1;
        }
        int s = mg_net_socket_cloexec(ai->ai_family, ai->ai_socktype, ai->ai_protocol);
        if (s < 0) continue;
        int flags = fcntl(s, F_GETFL, 0);
        if (flags >= 0) (void)fcntl(s, F_SETFL, flags | O_NONBLOCK);
        int rc = connect(s, ai->ai_addr, ai->ai_addrlen);
        bool connected = false;
        if (rc == 0) {
            connected = true;
        } else if (errno == EINPROGRESS || errno == EAGAIN || errno == EWOULDBLOCK) {
            for (;;) {
                int64_t left = deadline_ms - mg_net_mono_ms();
                if (left <= 0 || mg_context_error(ctx)) {
                    *timed_out = true;
                    break;
                }
                int64_t chunk = left > INT64_C(60000) ? INT64_C(60000) : left;
                if (!mg_net_await(s, 1, mg_net_wait_slice(ctx, chunk))) {
                    if (mg_net_mono_ms() >= deadline_ms) {
                        *timed_out = true;
                        break;
                    }
                    continue;
                }
                if (mg_context_error(ctx)) { *timed_out = true; break; }
                int so_err = 0;
                socklen_t slen = sizeof(so_err);
                if (getsockopt(s, SOL_SOCKET, SO_ERROR, &so_err, &slen) == 0 && so_err == 0) {
                    connected = true;
                }
                break;
            }
        }
        if (connected && !mg_context_error(ctx)) {
            if (flags >= 0) (void)fcntl(s, F_SETFL, mg_in_fiber() ? (flags | O_NONBLOCK) : (flags & ~O_NONBLOCK));
            int one = 1;
            (void)setsockopt(s, IPPROTO_TCP, TCP_NODELAY, &one, sizeof(one));
            if (!mg_net_apply_deadline(s, deadline_ms)) {
                mg_net_close_fd(s);
                *timed_out = true;
                return -1;
            }
            return s;
        }
        mg_net_close_fd(s);
        if (*timed_out) return -1;
    }
    return -1;
}

static bool mg_net_buf_append(char **buf, size_t *len, size_t *cap, const char *src, size_t n);

static mg_str mg_net_utf8_lossy(const uint8_t *s, size_t len) {
    if (len == 0) return mg_str_from_static("", 0);
    if (mg_valid_utf8((const char *)s, len)) {
        return mg_str_from_bytes((const char *)s, (int64_t)len);
    }
    char *out = NULL;
    size_t olen = 0, ocap = 0;
    size_t i = 0;
    while (i < len) {
        uint8_t c = s[i];
        if (c < 0x80u) {
            if (!mg_net_buf_append(&out, &olen, &ocap, (const char *)&c, 1u)) { free(out); mg_panic("out of memory"); }
            i += 1u;
            continue;
        }
        size_t seq = 0;
        if (c >= 0xc2u && c <= 0xdfu && i + 1u < len && (s[i + 1u] & 0xc0u) == 0x80u) {
            seq = 2u;
        } else if (c >= 0xe0u && c <= 0xefu && i + 2u < len
            && !(c == 0xe0u && s[i + 1u] < 0xa0u)
            && !(c == 0xedu && s[i + 1u] > 0x9fu)
            && (s[i + 1u] & 0xc0u) == 0x80u
            && (s[i + 2u] & 0xc0u) == 0x80u) {
            seq = 3u;
        } else if (c >= 0xf0u && c <= 0xf4u && i + 3u < len
            && !(c == 0xf0u && s[i + 1u] < 0x90u)
            && !(c == 0xf4u && s[i + 1u] > 0x8fu)
            && (s[i + 1u] & 0xc0u) == 0x80u
            && (s[i + 2u] & 0xc0u) == 0x80u
            && (s[i + 3u] & 0xc0u) == 0x80u) {
            seq = 4u;
        }
        if (seq > 0u) {
            if (!mg_net_buf_append(&out, &olen, &ocap, (const char *)(s + i), seq)) { free(out); mg_panic("out of memory"); }
            i += seq;
        } else {
            static const char rep[3] = { '\xef', '\xbf', '\xbd' };
            if (!mg_net_buf_append(&out, &olen, &ocap, rep, 3u)) { free(out); mg_panic("out of memory"); }
            i += 1u;
        }
    }
    mg_str res = mg_str_from_bytes(out ? out : "", (int64_t)olen);
    free(out);
    return res;
}

static bool mg_net_has_ctl(const char *s, size_t len) {
    for (size_t i = 0; i < len; ++i) {
        if (s[i] == '\r' || s[i] == '\n' || s[i] == '\0') return true;
    }
    return false;
}

static const char *mg_net_find_mem(const char *hay, size_t hlen, const char *ndl, size_t nlen) {
    if (nlen == 0 || nlen > hlen) return NULL;
    for (size_t i = 0; i + nlen <= hlen; ++i) {
        if (memcmp(hay + i, ndl, nlen) == 0) return hay + i;
    }
    return NULL;
}

static inline char mg_net_lower(char c) {
    return (c >= 'A' && c <= 'Z') ? (char)(c - 'A' + 'a') : c;
}

static bool mg_net_ieq(const char *a, size_t alen, const char *b, size_t blen) {
    if (alen != blen) return false;
    for (size_t i = 0; i < alen; ++i) {
        if (mg_net_lower(a[i]) != mg_net_lower(b[i])) return false;
    }
    return true;
}

static bool mg_net_icontains(const char *hay, size_t hlen, const char *ndl, size_t nlen) {
    if (nlen == 0 || nlen > hlen) return false;
    for (size_t i = 0; i + nlen <= hlen; ++i) {
        if (mg_net_ieq(hay + i, nlen, ndl, nlen)) return true;
    }
    return false;
}

static const char *mg_http_reason(int64_t status) {
    switch (status) {
        case 200: return "OK";
        case 201: return "Created";
        case 202: return "Accepted";
        case 204: return "No Content";
        case 206: return "Partial Content";
        case 301: return "Moved Permanently";
        case 302: return "Found";
        case 304: return "Not Modified";
        case 400: return "Bad Request";
        case 401: return "Unauthorized";
        case 403: return "Forbidden";
        case 404: return "Not Found";
        case 405: return "Method Not Allowed";
        case 409: return "Conflict";
        case 422: return "Unprocessable Entity";
        case 429: return "Too Many Requests";
        case 500: return "Internal Server Error";
        case 502: return "Bad Gateway";
        case 503: return "Service Unavailable";
        default: return "OK";
    }
}

static bool mg_net_parse_host_port(const char *addr, size_t len, char **out_host, char **out_port) {
    if (len == 0 || memchr(addr, 0, len)) return false;
    const char *colon = NULL;
    size_t hstart = 0, hlen = 0;
    if (addr[0] == '[') {
        const char *rb = (const char *)memchr(addr, ']', len);
        if (!rb || (size_t)(rb - addr) + 2u > len || rb[1] != ':') return false;
        hstart = 1u;
        hlen = (size_t)(rb - addr) - 1u;
        colon = rb + 1u;
    } else {
        for (size_t i = len; i > 0; --i) {
            if (addr[i - 1u] == ':') { colon = addr + i - 1u; break; }
        }
        if (!colon) return false;
        hlen = (size_t)(colon - addr);
    }
    size_t plen = len - (size_t)(colon - addr) - 1u;
    if (hlen == 0 || plen == 0) return false;
    for (size_t i = 0; i < plen; ++i) {
        if (colon[1u + i] < '0' || colon[1u + i] > '9') return false;
    }
    char *h = (char *)malloc(hlen + 1u);
    char *p = (char *)malloc(plen + 1u);
    if (!h || !p) { free(h); free(p); return false; }
    memcpy(h, addr + hstart, hlen);
    h[hlen] = '\0';
    memcpy(p, colon + 1u, plen);
    p[plen] = '\0';
    *out_host = h;
    *out_port = p;
    return true;
}

static bool mg_net_parse_usize(const char *s, size_t len, size_t *out) {
    if (len == 0) return false;
    size_t acc = 0;
    for (size_t i = 0; i < len; ++i) {
        if (s[i] < '0' || s[i] > '9') return false;
        size_t d = (size_t)(s[i] - '0');
        if (acc > (SIZE_MAX - d) / 10u) return false;
        acc = acc * 10u + d;
    }
    *out = acc;
    return true;
}

static void mg_net_tcp_release(mg_tcp_socket *socket) {
    if (__atomic_sub_fetch(&socket->refs, 1u, __ATOMIC_ACQ_REL) == 0u) {
        mg_net_close_fd(socket->fd);
        free(socket->pending);
        free(socket);
    }
}

static mg_tcp_socket *mg_net_tcp_acquire(int64_t handle, bool listener) {
    mg_net_lock();
    mg_tcp_socket *socket = (mg_tcp_socket *)mg_pool_get(&mg_tcp_sockets, handle);
    if (socket && socket->listener == listener) {
        __atomic_add_fetch(&socket->refs, 1u, __ATOMIC_RELAXED);
    } else {
        socket = NULL;
    }
    mg_net_unlock();
    return socket;
}

static int64_t mg_net_tcp_register(int fd, bool listener, const mg_tcp_socket *parent) {
    mg_tcp_socket *socket = (mg_tcp_socket *)malloc(sizeof(*socket));
    if (!socket) {
        mg_net_close_fd(fd);
        mg_panic("out of memory");
    }
    *socket = (mg_tcp_socket){
        .fd = fd, .timeout_ms = (int64_t)MG_NET_IO_TIMEOUT_SEC * INT64_C(1000),
        .refs = 1u, .listener = listener
    };
    if (!listener) {
        int one = 1;
        (void)setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof(one));
    }
    int64_t handle = -1;
    mg_net_lock();
    bool added = !mg_net_shutting_down && (!parent || !__atomic_load_n(&parent->closed, __ATOMIC_ACQUIRE))
        && mg_pool_put(&mg_tcp_sockets, socket, &handle);
    mg_net_unlock();
    if (!added) mg_net_tcp_release(socket);
    return handle;
}

MG_API int64_t mg_net_tcp_listen(int64_t port) {
    if (port < 0 || port > UINT16_MAX) return -1;
    int fd = mg_net_socket_cloexec(AF_INET, SOCK_STREAM, 0);
    if (fd < 0) return -1;
    int one = 1;
    (void)setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof(one));
    struct sockaddr_in addr = { .sin_family = AF_INET, .sin_port = htons((uint16_t)port),
        .sin_addr = { .s_addr = htonl(INADDR_LOOPBACK) } };
    if (!mg_net_set_nonblock(fd, true) || bind(fd, (const struct sockaddr *)&addr, sizeof(addr)) < 0
        || listen(fd, SOMAXCONN) < 0) {
        mg_net_close_fd(fd);
        return -1;
    }
    return mg_net_tcp_register(fd, true, NULL);
}

MG_API const char *mg_net_tcp_local_port(int64_t handle, int64_t *out) {
    mg_tcp_socket *listener = mg_net_tcp_acquire(handle, true);
    if (!listener) return "invalid listener handle";
    struct sockaddr_in addr;
    socklen_t size = sizeof(addr);
    int rc = getsockname(listener->fd, (struct sockaddr *)&addr, &size);
    mg_net_tcp_release(listener);
    if (rc < 0) return "invalid listener handle";
    *out = ntohs(addr.sin_port);
    return NULL;
}

MG_API int64_t mg_net_tcp_accept(int64_t handle) {
    mg_tcp_socket *listener = mg_net_tcp_acquire(handle, true);
    if (!listener) return -1;
    int64_t result = -1;
    while (!__atomic_load_n(&listener->closed, __ATOMIC_ACQUIRE)) {
        int fd = accept(listener->fd, NULL, NULL);
        if (fd >= 0) {
            mg_net_set_cloexec(fd);
            if (mg_net_set_nonblock(fd, true)) result = mg_net_tcp_register(fd, false, listener);
            else mg_net_close_fd(fd);
            break;
        }
        if (errno == EINTR) continue;
        if (errno != EAGAIN && errno != EWOULDBLOCK) break;
        (void)mg_net_await(listener->fd, 0, 10);
    }
    mg_net_tcp_release(listener);
    return result;
}

MG_API const char *mg_net_tcp_connect_ctx(mg_context *ctx, mg_str addr, int64_t *out) {
    const char *error = mg_context_error(ctx);
    if (error) return error;
    char *host = NULL, *port = NULL;
    if (!mg_net_parse_host_port(mg_str_ptr(&addr), (size_t)mg_str_len(addr), &host, &port)) {
        return "invalid address";
    }
    struct addrinfo hints;
    memset(&hints, 0, sizeof(hints));
    hints.ai_family = AF_UNSPEC;
    hints.ai_socktype = SOCK_STREAM;
    struct addrinfo *res = NULL;
    int gai = mg_net_resolve_ctx(ctx, host, port, &hints, &res);
    free(host);
    free(port);
    error = mg_context_error(ctx);
    if (error || gai != 0 || !res) {
        if (res) freeaddrinfo(res);
        return error ? error : "dns resolution failed";
    }
    int64_t remaining = mg_context_remaining(ctx);
    int64_t budget = remaining < 0 ? 5000 : remaining < INT64_MAX ? remaining + 1 : remaining;
    bool timed = false;
    int fd = mg_net_connect_deadline(ctx, res, mg_net_after_ms(budget), &timed);
    freeaddrinfo(res);
    if (fd < 0) {
        error = mg_context_error(ctx);
        return error ? error : "connect failed";
    }
    if (!mg_net_set_nonblock(fd, true)) {
        mg_net_close_fd(fd);
        return "connect failed";
    }
    int64_t id = mg_net_tcp_register(fd, false, NULL);
    if (id < 0) return "connection table full";
    *out = id;
    return NULL;
}

MG_API const char *mg_net_tcp_connect(mg_str addr, int64_t *out) {
    return mg_net_tcp_connect_ctx(NULL, addr, out);
}

static int64_t mg_net_tcp_deadline(const mg_tcp_socket *socket) {
    int64_t ms = __atomic_load_n(&socket->timeout_ms, __ATOMIC_RELAXED);
    return ms > 0 ? mg_net_after_ms(ms) : 0;
}

static size_t mg_tcp_read_pending(mg_tcp_socket *socket, void *buf, size_t want) {
    size_t pos = __atomic_load_n(&socket->pending_pos, __ATOMIC_RELAXED);
    while (pos < socket->pending_len) {
        size_t available = socket->pending_len - pos;
        size_t take = want < available ? want : available;
        size_t next = pos + take;
        if (__atomic_compare_exchange_n(&socket->pending_pos, &pos, next, false, __ATOMIC_RELAXED, __ATOMIC_RELAXED)) {
            memcpy(buf, socket->pending + pos, take);
            return take;
        }
    }
    return 0;
}

static const char *mg_net_tcp_receive(mg_context *ctx, mg_tcp_socket *socket, void *buf, size_t want,
        int64_t deadline, size_t *got) {
    for (;;) {
        if (ctx) mg_context_lock();
        const char *error = mg_context_error_locked(ctx);
        int64_t left = deadline == 0 ? 60000 : deadline - mg_net_mono_ms();
        ssize_t n = -1;
        if (!error && left > 0) {
            size_t buffered = socket->pending_len ? mg_tcp_read_pending(socket, buf, want) : 0;
            n = buffered ? (ssize_t)buffered : recv(socket->fd, buf, want, 0);
        }
        int io_error = n < 0 ? mg_net_io_errno() : 0;
        if (ctx) mg_context_unlock();
        if (error) return error;
        if (left <= 0) return "timeout";
        if (n >= 0) {
            *got = (size_t)n;
            return NULL;
        }
        if (io_error == EINTR) continue;
        if (io_error != EAGAIN && io_error != EWOULDBLOCK) return "read failed";
        (void)mg_net_await(socket->fd, 0, mg_net_wait_slice(ctx, left));
    }
}

MG_API const char *mg_net_tcp_read_ctx_raw(mg_context *ctx, int64_t conn_id, int64_t max_bytes, uint8_t **out_data, int64_t *out_len) {
    const char *error = mg_context_error(ctx);
    if (error) return error;
    if (max_bytes < 0) return "invalid max_bytes";
    mg_tcp_socket *socket = mg_net_tcp_acquire(conn_id, false);
    if (!socket) return "invalid connection handle";
    *out_data = NULL;
    *out_len = 0;
    if (max_bytes > 0) {
        size_t want = max_bytes > MG_NET_MAX_BODY_BYTES ? MG_NET_MAX_BODY_BYTES : (size_t)max_bytes;
        uint8_t *buf = (uint8_t *)malloc(want);
        if (!buf) {
            error = "out of memory";
        } else {
            size_t got = 0;
            error = mg_net_tcp_receive(ctx, socket, buf, want, mg_net_tcp_deadline(socket), &got);
            if (!error && got > 0) {
                *out_data = buf;
                *out_len = (int64_t)got;
            } else {
                free(buf);
            }
        }
    }
    mg_net_tcp_release(socket);
    return error;
}

MG_API const char *mg_net_tcp_read_raw(int64_t conn_id, int64_t max_bytes, uint8_t **out_data, int64_t *out_len) {
    return mg_net_tcp_read_ctx_raw(NULL, conn_id, max_bytes, out_data, out_len);
}

MG_API const char *mg_net_tcp_write_raw(int64_t conn_id, const uint8_t *data, int64_t len, int64_t *out) {
    mg_tcp_socket *socket = mg_net_tcp_acquire(conn_id, false);
    if (!socket) return "invalid connection handle";
    size_t n = len > 0 ? (size_t)len : 0u;
    bool timed_out = false;
    bool sent = mg_net_write_all_deadline(socket->fd, data, n, mg_net_tcp_deadline(socket), &timed_out);
    mg_net_tcp_release(socket);
    if (!sent) return timed_out ? "timeout" : "write failed";
    *out = (int64_t)n;
    return NULL;
}

MG_API const char *mg_net_tcp_set_timeout(int64_t conn_id, int64_t ms) {
    mg_tcp_socket *socket = mg_net_tcp_acquire(conn_id, false);
    if (!socket) return "invalid connection handle";
    __atomic_store_n(&socket->timeout_ms, ms > 0 ? ms : 0, __ATOMIC_RELAXED);
    mg_net_tcp_release(socket);
    return NULL;
}

MG_API void mg_net_tcp_close(int64_t handle) {
    mg_net_lock();
    mg_tcp_socket *socket = (mg_tcp_socket *)mg_pool_take(&mg_tcp_sockets, handle);
    if (socket) __atomic_store_n(&socket->closed, true, __ATOMIC_RELEASE);
    mg_net_unlock();
    if (socket) {
        (void)shutdown(socket->fd, SHUT_RDWR);
        mg_net_tcp_release(socket);
    }
}

MG_API int64_t mg_net_tcp_write_text(int64_t conn, mg_str text) {
    int64_t written = -1;
    (void)mg_net_tcp_write_raw(conn, (const uint8_t *)mg_str_ptr(&text), mg_str_len(text), &written);
    return written;
}

static bool mg_http_watch(int ready, int fd, uint64_t key, bool once, bool watched) {
#if defined(__linux__)
    struct epoll_event event = { .events = EPOLLIN | (once ? EPOLLONESHOT : 0u), .data.u64 = key };
    return epoll_ctl(ready, watched ? EPOLL_CTL_MOD : EPOLL_CTL_ADD, fd, &event) == 0;
#else
    (void)watched;
    struct kevent event;
    EV_SET(&event, (uintptr_t)fd, EVFILT_READ, EV_ADD | (once ? EV_ONESHOT : 0), 0, 0, (void *)(uintptr_t)key);
    return kevent(ready, &event, 1, NULL, 0, NULL) == 0;
#endif
}

static void mg_http_unwatch(int ready, int fd) {
#if defined(__linux__)
    (void)epoll_ctl(ready, EPOLL_CTL_DEL, fd, NULL);
#else
    struct kevent event;
    EV_SET(&event, (uintptr_t)fd, EVFILT_READ, EV_DELETE, 0, 0, NULL);
    (void)kevent(ready, &event, 1, NULL, 0, NULL);
#endif
}

static int mg_http_poller(void) {
#if defined(__linux__)
    return epoll_create1(EPOLL_CLOEXEC);
#else
    int fd = kqueue();
    if (fd >= 0) mg_net_set_cloexec(fd);
    return fd;
#endif
}

static bool mg_http_pipe(int wake[2]) {
#if defined(__linux__)
    return pipe2(wake, O_NONBLOCK | O_CLOEXEC) == 0;
#else
    if (pipe(wake) != 0) return false;
    mg_net_set_cloexec(wake[0]);
    mg_net_set_cloexec(wake[1]);
    return mg_net_set_nonblock(wake[0], true) && mg_net_set_nonblock(wake[1], true);
#endif
}

static int mg_http_listener(int family, int protocol, const struct sockaddr *addr, socklen_t len, bool reuse_port) {
    int fd = mg_net_socket_cloexec(family, SOCK_STREAM, protocol);
    if (fd < 0) return -1;
    int one = 1;
    (void)setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof(one));
    if ((reuse_port && setsockopt(fd, SOL_SOCKET, SO_REUSEPORT, &one, sizeof(one)) != 0)
        || bind(fd, addr, len) != 0 || listen(fd, 4096) != 0 || !mg_net_set_nonblock(fd, true)) {
        close(fd);
        return -1;
    }
    return fd;
}

static void mg_http_srv_release(mg_http_srv *srv) {
    if (__atomic_sub_fetch(&srv->refs, 1u, __ATOMIC_ACQ_REL)) return;
    mg_net_close_fd(srv->ready);
    for (unsigned i = 0; i < srv->count; ++i) {
        mg_http_shard *sh = &srv->shards[i];
        mg_net_close_fd(sh->ready);
        if (sh->fd >= 0) close(sh->fd);
        if (sh->wake[0] >= 0) close(sh->wake[0]);
        if (sh->wake[1] >= 0) close(sh->wake[1]);
        free(sh->fds);
        free(sh->timers);
    }
    free(srv);
}

static mg_http_srv *mg_http_srv_acquire(int64_t handle) {
    mg_net_lock();
    mg_http_srv *srv = (mg_http_srv *)mg_pool_get(&mg_http_srvs, handle);
    if (srv) __atomic_add_fetch(&srv->refs, 1u, __ATOMIC_RELAXED);
    mg_net_unlock();
    return srv;
}

static mg_http_srv *mg_http_shard_acquire(int64_t handle, unsigned shard) {
    size_t idx = mg_pool_low(handle);
    if ((uint64_t)handle >> 61 != 2u || !idx || shard >= 256u) return NULL;
    pthread_once(&mg_http_owners_once, mg_http_owners_init);
    mg_http_owner *owner = &mg_http_owners[shard];
    pthread_mutex_lock(&owner->mu);
    mg_http_srv *srv = NULL;
    if (idx < owner->server_cap && owner->servers[idx].handle == handle) {
        srv = owner->servers[idx].server;
        __atomic_add_fetch(&srv->refs, 1u, __ATOMIC_RELAXED);
    }
    pthread_mutex_unlock(&owner->mu);
    return srv;
}

static void mg_http_publish(mg_http_srv *srv) {
    size_t idx = mg_pool_low(srv->handle);
    for (unsigned i = 0; i < srv->count; ++i) {
        mg_http_owner *owner = srv->shards[i].owner;
        pthread_mutex_lock(&owner->mu);
        if (idx >= owner->server_cap) {
            size_t cap = owner->server_cap ? owner->server_cap : 16u;
            while (cap <= idx) cap *= 2u;
            mg_http_server_slot *slots = (mg_http_server_slot *)realloc(owner->servers, cap * sizeof(*slots));
            if (!slots) mg_panic("out of memory");
            memset(slots + owner->server_cap, 0, (cap - owner->server_cap) * sizeof(*slots));
            owner->servers = slots;
            owner->server_cap = cap;
        }
        if (!__atomic_load_n(&srv->closed, __ATOMIC_ACQUIRE)) {
            owner->servers[idx] = (mg_http_server_slot){ .handle = srv->handle, .server = srv };
        }
        pthread_mutex_unlock(&owner->mu);
    }
}

MG_API int64_t mg_net_http_shards(int64_t srv_id) {
    mg_http_srv *srv = mg_http_srv_acquire(srv_id);
    if (!srv) return 1;
    int64_t count = srv->count;
    mg_http_srv_release(srv);
    return count;
}

static bool mg_http_draining(mg_http_srv *srv) {
    return __atomic_load_n(&srv->draining, __ATOMIC_ACQUIRE);
}

MG_API const char *mg_net_http_listen_config(mg_str addr, int64_t body, int64_t read_ms, int64_t write_ms, int64_t idle_ms, int64_t max_connections, int64_t workers, int64_t *out) {
    if (body < 0 || read_ms <= 0 || write_ms <= 0 || idle_ms <= 0 || max_connections <= 0) return "invalid server config";
    if (workers < 0 || workers > 256) return "invalid workers";
    char *host = NULL, *port = NULL;
    if (!mg_net_parse_host_port(mg_str_ptr(&addr), (size_t)mg_str_len(addr), &host, &port)) return "cannot bind address";
    struct addrinfo hints = { .ai_family = AF_UNSPEC, .ai_socktype = SOCK_STREAM, .ai_flags = AI_PASSIVE };
    struct addrinfo *res = NULL;
    int gai = mg_net_resolve(host, port, &hints, &res);
    free(host);
    free(port);
    if (gai != 0 || !res) return "cannot bind address";

    unsigned count = 1;
#if defined(MG_NET_FIBER)
    count = (unsigned)mg_sched_worker_count();
#endif
    mg_http_srv *srv = (mg_http_srv *)calloc(1u, sizeof(*srv) + count * sizeof(mg_http_shard));
    if (!srv) mg_panic("out of memory");
    pthread_once(&mg_http_owners_once, mg_http_owners_init);
    srv->count = count;
    srv->refs = 1;
    srv->ready = -1;
    srv->body_limit = (uint64_t)body > SIZE_MAX ? SIZE_MAX : (size_t)body;
    srv->read_ms = read_ms;
    srv->write_ms = write_ms;
    srv->idle_ms = idle_ms;
    srv->connection_limit = (uint64_t)max_connections;
    srv->config_workers = workers;
    for (unsigned i = 0; i < count; ++i) {
        mg_http_shard *sh = &srv->shards[i];
        sh->owner = &mg_http_owners[i];
        sh->index = i;
        sh->fd = sh->ready = sh->wake[0] = sh->wake[1] = -1;
        sh->ready_tail = &sh->ready_head;
    }

    struct sockaddr_storage bound;
    socklen_t bound_len = sizeof(bound);
    int protocol = 0;
    for (struct addrinfo *ai = res; ai; ai = ai->ai_next) {
        srv->shards[0].fd = mg_http_listener(ai->ai_family, ai->ai_protocol, ai->ai_addr, ai->ai_addrlen, count > 1u);
        if (srv->shards[0].fd >= 0) {
            protocol = ai->ai_protocol;
            break;
        }
    }
    freeaddrinfo(res);
    const char *error = "cannot bind address";
    if (srv->shards[0].fd < 0 || getsockname(srv->shards[0].fd, (struct sockaddr *)&bound, &bound_len) != 0) goto fail;
    srv->port = bound.ss_family == AF_INET ? ntohs(((struct sockaddr_in *)&bound)->sin_port)
        : ntohs(((struct sockaddr_in6 *)&bound)->sin6_port);
#if defined(__linux__)
    if (count > 1u && (srv->ready = mg_http_poller()) < 0) goto fail;
#endif
    for (unsigned i = 0; i < count; ++i) {
        mg_http_shard *sh = &srv->shards[i];
        if (i) sh->fd = mg_http_listener(bound.ss_family, protocol, (struct sockaddr *)&bound, bound_len, true);
        if (sh->fd < 0) goto fail;
        error = "cannot configure server readiness";
        sh->ready = mg_http_poller();
        if (sh->ready < 0 || !mg_http_pipe(sh->wake)
            || !mg_http_watch(sh->ready, sh->fd, 1u, false, false)
            || !mg_http_watch(sh->ready, sh->wake[0], 0u, false, false)
            || (srv->ready >= 0 && !mg_http_watch(srv->ready, sh->ready, i, false, false))) goto fail;
    }
    mg_net_lock();
    bool registered = !mg_net_shutting_down && mg_pool_put(&mg_http_srvs, srv, &srv->handle);
    if (registered) __atomic_add_fetch(&srv->refs, 1u, __ATOMIC_RELAXED);
    mg_net_unlock();
    if (registered) {
        mg_http_publish(srv);
        *out = srv->handle;
        mg_http_srv_release(srv);
        return NULL;
    }
    error = "cannot bind address";
fail:
    mg_http_srv_release(srv);
    return error;
}

MG_API const char *mg_net_http_listen(mg_str addr, int64_t *out) {
    return mg_net_http_listen_config(addr, MG_NET_MAX_BODY_BYTES, 10000, 5000, 30000, 1024, 0, out);
}

MG_API const char *mg_net_http_serve_start(int64_t srv_id, int64_t workers, int64_t *out) {
    if (workers < 0 || workers > 256) return "invalid workers";
    mg_http_srv *srv = mg_http_srv_acquire(srv_id);
    if (!srv) return "invalid server handle";
    int64_t effective = workers > 0 ? workers : (srv->config_workers > 0 ? srv->config_workers : 1);
    if (__atomic_load_n(&srv->closed, __ATOMIC_ACQUIRE)) {
        mg_http_srv_release(srv);
        return "invalid server handle";
    }
    __atomic_store_n(&srv->dispatch_limit, effective, __ATOMIC_RELEASE);
    *out = effective;
    mg_http_srv_release(srv);
    return NULL;
}

MG_API const char *mg_net_http_local_port(int64_t srv_id, int64_t *out) {
    mg_http_srv *srv = mg_http_srv_acquire(srv_id);
    if (!srv) return "invalid server handle";
    *out = srv->port;
    mg_http_srv_release(srv);
    return NULL;
}

static ssize_t mg_http_read_available(int fd, void *buf, size_t len, unsigned *reads) {
    if (!*reads) return -2;
    --*reads;
    ssize_t n;
    do { n = read(fd, buf, len); } while (n < 0 && errno == EINTR);
    if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) return -2;
    return n;
}

static void mg_http_parse_reply(int fd, const char *status) {
    char reply[128];
    int len = snprintf(reply, sizeof(reply), "HTTP/1.1 %s\r\nConnection: close\r\nContent-Length: 0\r\n\r\n", status);
    if (len > 0 && (size_t)len < sizeof(reply)) {
        ssize_t n;
        do { n = send(fd, reply, (size_t)len, 0); } while (n < 0 && errno == EINTR);
    }
    (void)shutdown(fd, SHUT_RDWR);
}

static const char *mg_http_parse_headers(mg_http_conn *conn, bool ignore_empty_eof, bool *empty, bool *waiting, unsigned *reads) {
    int cfd = conn->fd;
    size_t scan_pos = 0;
    const char *hend = NULL;
#define MG_PARSE_REPLY(status, msg) do { mg_http_parse_reply(cfd, status); return (msg); } while (0)
    for (;;) {
        if (mg_net_mono_ms() >= conn->parse_deadline_ms) {
            MG_PARSE_REPLY("408 Request Timeout", "slowloris header timeout");
        }
        size_t len = conn->pending_len;
        if (len >= 4u) {
            hend = mg_net_find_mem(conn->pending + scan_pos, len - scan_pos, "\r\n\r\n", 4u);
            if (hend) break;
            scan_pos = len - 3u;
        }
        if (len >= MG_NET_MAX_HEADER_BYTES) {
            MG_PARSE_REPLY("431 Request Header Fields Too Large", "request headers too large");
        }
        if (len == conn->pending_cap) {
            size_t cap = len ? len * 2u : 4096u;
            char *next = (char *)realloc(conn->pending, cap);
            if (!next) return "read failed";
            conn->pending = next;
            conn->pending_cap = cap;
        }
        size_t want = conn->pending_cap - len;
        ssize_t n = mg_http_read_available(cfd, conn->pending + len, want < 4096u ? want : 4096u, reads);
        if (n == -2) {
            *waiting = true;
            return NULL;
        }
        if (n < 0 && !(errno == ECONNRESET && len == 0 && ignore_empty_eof)) return "read failed";
        if (n <= 0) {
            if (len != 0) MG_PARSE_REPLY("400 Bad Request", "unexpected eof");
            *empty = ignore_empty_eof;
            return ignore_empty_eof ? NULL : "unexpected eof";
        }
        conn->pending_len += (size_t)n;
    }
    char *raw = conn->pending;
    size_t rlen = conn->pending_len;
    size_t hlen = (size_t)(hend - raw);
    if (hlen + 4u > (size_t)MG_NET_MAX_HEADER_BYTES) {
        MG_PARSE_REPLY("431 Request Header Fields Too Large", "request headers too large");
    }
    if (!mg_valid_utf8(raw, hlen)) {
        MG_PARSE_REPLY("400 Bad Request", "invalid UTF-8");
    }
    const char *line_end = mg_net_find_mem(raw, hlen, "\r\n", 2u);
    size_t rl_len = line_end ? (size_t)(line_end - raw) : hlen;
    const char *sp1 = (const char *)memchr(raw, ' ', rl_len);
    if (!sp1 || sp1 == raw) { MG_PARSE_REPLY("400 Bad Request", "invalid http request"); }
    size_t mlen = (size_t)(sp1 - raw);
    if (!mg_net_validate_method(raw, mlen)) { MG_PARSE_REPLY("400 Bad Request", "invalid http request"); }
    const char *pstart = sp1 + 1u;
    size_t rem = rl_len - mlen - 1u;
    const char *sp2 = (const char *)memchr(pstart, ' ', rem);
    if (!sp2 || sp2 == pstart) { MG_PARSE_REPLY("400 Bad Request", "invalid http request"); }
    size_t tlen = (size_t)(sp2 - pstart);
    if (!mg_net_validate_uri(pstart, tlen)) { MG_PARSE_REPLY("400 Bad Request", "invalid http request"); }
    const char *vstart = sp2 + 1u;
    size_t vlen = rl_len - (size_t)(vstart - raw);
    if (vlen != 8u || memcmp(vstart, "HTTP/1.", 7u) != 0 || (vstart[7] != '0' && vstart[7] != '1')) {
        if (vlen >= 5u && memcmp(vstart, "HTTP/", 5u) == 0) {
            MG_PARSE_REPLY("505 HTTP Version Not Supported", "unsupported http version");
        }
        MG_PARSE_REPLY("400 Bad Request", "invalid http request");
    }
    const char *qmark = (const char *)memchr(pstart, '?', tlen);
    size_t plen = qmark ? (size_t)(qmark - pstart) : tlen;
    const char *qstart = qmark ? (qmark + 1u) : "";
    size_t qlen = qmark ? (tlen - plen - 1u) : 0u;

    uint64_t content_len_u64 = 0;
    bool has_cl = false;
    bool has_te = false;
    bool te_chunked = false;
    bool te_unsupported = false;
    bool expects_100 = false;
    bool bad_expect = false;
    bool wants_close = false;
    bool wants_keep_alive = false;
    bool smuggled = false;
    bool bad_header = false;
    size_t header_lines = 0;
    size_t host_count = 0;
    if (line_end) {
        const char *cur = line_end + 2u;
        const char *limit = raw + hlen;
        while (cur < limit) {
            const char *nl = mg_net_find_mem(cur, (size_t)(limit - cur), "\r\n", 2u);
            size_t llen = nl ? (size_t)(nl - cur) : (size_t)(limit - cur);
            if (llen > 0) {
                header_lines++;
                if (header_lines > (size_t)MG_NET_MAX_HEADER_COUNT) {
                    MG_PARSE_REPLY("431 Request Header Fields Too Large", "request headers too large");
                }
                if (cur[0] == ' ' || cur[0] == '\t') { bad_header = true; break; }
                const char *col = (const char *)memchr(cur, ':', llen);
                if (!col) { bad_header = true; break; }
                if (col == cur) { bad_header = true; break; }
                if (col[-1] == ' ' || col[-1] == '\t') { bad_header = true; break; }
                const char *ks = cur;
                const char *ke = col;
                const char *vs = col + 1u;
                const char *ve = cur + llen;
                while (vs < ve && (*vs == ' ' || *vs == '\t')) vs++;
                while (ve > vs && (ve[-1] == ' ' || ve[-1] == '\t')) ve--;
                size_t kl = (size_t)(ke - ks);
                size_t vl = (size_t)(ve - vs);
                if (!mg_net_validate_header_name(ks, kl)) { bad_header = true; break; }
                if (!mg_net_validate_header_value(vs, vl)) { bad_header = true; break; }
                if (mg_net_ieq(ks, kl, "content-length", 14u)) {
                    uint64_t cv64 = 0;
                    if (!mg_net_parse_u64_strict(vs, vl, &cv64)) { smuggled = true; break; }
                    if (has_cl && cv64 != content_len_u64) { smuggled = true; break; }
                    has_cl = true;
                    content_len_u64 = cv64;
                } else if (mg_net_ieq(ks, kl, "transfer-encoding", 17u)) {
                    if (has_cl) { smuggled = true; break; }
                    has_te = true;
                    bool saw_tok = false;
                    const char *tp = vs;
                    const char *tend = vs + vl;
                    while (tp < tend) {
                        const char *comma = (const char *)memchr(tp, ',', (size_t)(tend - tp));
                        const char *ts = tp;
                        const char *te = comma ? comma : tend;
                        while (ts < te && (*ts == ' ' || *ts == '\t')) ts++;
                        while (te > ts && (te[-1] == ' ' || te[-1] == '\t')) te--;
                        if (te > ts) {
                            saw_tok = true;
                            if (mg_net_ieq(ts, (size_t)(te - ts), "chunked", 7u)) {
                                if (te_chunked) smuggled = true;
                                else te_chunked = true;
                            } else {
                                te_unsupported = true;
                            }
                        }
                        if (!comma) break;
                        tp = comma + 1u;
                    }
                    if (!saw_tok) smuggled = true;
                } else if (mg_net_ieq(ks, kl, "expect", 6u)) {
                    if (vl > 0u) {
                        if (mg_net_ieq(vs, vl, "100-continue", 12u)) expects_100 = true;
                        else bad_expect = true;
                    }
                } else if (mg_net_ieq(ks, kl, "host", 4u)) {
                    host_count++;
                } else if (mg_net_ieq(ks, kl, "connection", 10u)) {
                    wants_close |= mg_net_value_token_list_has(vs, vl, "close");
                    wants_keep_alive |= mg_net_value_token_list_has(vs, vl, "keep-alive");
                }
                if (has_cl && has_te) { smuggled = true; break; }

            }
            if (!nl) break;
            cur = nl + 2u;
        }
    }
    if (smuggled || bad_header || (vstart[7] == '1' && host_count != 1u)) {
        MG_PARSE_REPLY("400 Bad Request", smuggled ? "smuggled request rejected" : "invalid http header");
    }
    if (bad_expect) {
        MG_PARSE_REPLY("417 Expectation Failed", "expectation failed");
    }
    if (content_len_u64 > (uint64_t)conn->server->body_limit) {
        MG_PARSE_REPLY("413 Payload Too Large", "request body too large");
    }
    if (has_te && (!te_chunked || te_unsupported)) {
        MG_PARSE_REPLY("501 Not Implemented", "transfer-encoding not supported");
    }
    size_t content_len = (size_t)content_len_u64;

    conn->header_start = line_end ? (size_t)(line_end - raw) + 2u : hlen;
    conn->header_end = hlen;
    conn->header_count = header_lines;
    conn->method = raw;
    conn->method_len = mlen;
    conn->path = pstart;
    conn->path_len = plen;
    conn->query = qmark ? qstart : NULL;
    conn->query_len = qlen;

    size_t body_offset = hlen + 4u;
    size_t have = rlen - body_offset;
    conn->http11 = vstart[7] == '1';
    conn->keep_alive = !wants_close && (conn->http11 || wants_keep_alive);
    if (expects_100 && conn->http11 && have == 0u && (has_te || content_len > 0u)) {
        if (conn->server && __atomic_load_n(&conn->server->dispatch_limit, __ATOMIC_ACQUIRE) > 0) {
            const char reply[] = "HTTP/1.1 100 Continue\r\n\r\n";
            ssize_t n;
            do { n = send(cfd, reply, sizeof(reply) - 1u, 0); } while (n < 0 && errno == EINTR);
            if (n != (ssize_t)(sizeof(reply) - 1u)) return "write failed";
        } else {
            conn->deferred = true;
            conn->deferred_continue = true;
        }
    }
    if (has_te) {
        conn->raw = (char *)malloc(body_offset);
        if (!conn->raw) return "read failed";
        memcpy(conn->raw, raw, body_offset);
        conn->raw_cap = body_offset;
        conn->method = conn->raw;
        conn->path = conn->raw + (pstart - raw);
        if (qmark) conn->query = conn->raw + (qstart - raw);
        conn->chunk_pos = body_offset;
        conn->parse_state = MG_REQ_CHUNK_SIZE;
        return NULL;
    }
    conn->raw = raw;
    conn->raw_cap = conn->pending_cap;
    conn->pending = NULL;
    conn->pending_len = 0;
    conn->pending_cap = 0;
    conn->body_len = content_len;
    if (have >= content_len) {
        conn->body = (uint8_t *)(raw + body_offset);
        conn->body_in_raw = true;
        conn->body_received = content_len;
        size_t extra = have - content_len;
        if (extra &&
            !mg_net_buf_append(&conn->pending, &conn->pending_len, &conn->pending_cap, raw + body_offset + content_len, extra)) return "read failed";
    } else if (have) {
        conn->body = (uint8_t *)malloc(have);
        if (!conn->body) return "read failed";
        memcpy(conn->body, raw + body_offset, have);
        conn->body_cap = conn->body_received = have;
    }
    return NULL;
#undef MG_PARSE_REPLY
}

static bool mg_http_body_append(mg_http_conn *c, size_t *len, const char *data, size_t count) {
    char *body = (char *)c->body;
    if (!mg_net_buf_append(&body, len, &c->body_cap, data, count)) return false;
    c->body = (uint8_t *)body;
    return true;
}

static bool mg_http_chunk_size(const char *part, size_t len, size_t *out) {
    const char *semi = (const char *)memchr(part, ';', len);
    if (semi) len = (size_t)(semi - part);
    while (len && (*part == ' ' || *part == '\t')) { ++part; --len; }
    while (len && (part[len - 1u] == ' ' || part[len - 1u] == '\t')) --len;
    if (!len) return false;
    size_t size = 0;
    for (size_t i = 0; i < len; ++i) {
        char ch = mg_net_lower(part[i]);
        size_t d = ch >= '0' && ch <= '9' ? (size_t)(ch - '0') :
            ch >= 'a' && ch <= 'f' ? (size_t)(ch - 'a' + 10) : 16u;
        if (d >= 16u || size > (SIZE_MAX - d) / 16u) return false;
        size = size * 16u + d;
    }
    *out = size;
    return true;
}

static const char *mg_http_parse_body(mg_http_conn *c, bool *waiting, unsigned *reads) {
    char tmp[4096];
#define MG_BODY_REPLY(status, msg) do { mg_http_parse_reply(c->fd, status); return (msg); } while (0)
    for (;;) {
        if (mg_net_mono_ms() >= c->parse_deadline_ms) MG_BODY_REPLY("408 Request Timeout", "slowloris body timeout");
        size_t want = sizeof(tmp);
        if (c->parse_state == MG_REQ_FIXED) {
            size_t remaining = c->body_len - c->body_received;
            if (remaining == 0) return NULL;
            if (want > remaining) want = remaining;
        } else {
            size_t avail = c->pending_len - c->chunk_pos;
            const char *part = c->pending + c->chunk_pos;
            if (c->parse_state == MG_REQ_CHUNK_DATA && avail) {
                size_t take = avail < c->chunk_remaining ? avail : c->chunk_remaining;
                if (!mg_http_body_append(c, &c->body_len, part, take)) return "read failed";
                c->chunk_pos += take;
                c->chunk_remaining -= take;
                if (!c->chunk_remaining) c->parse_state = MG_REQ_CHUNK_END;
                continue;
            }
            if (c->parse_state == MG_REQ_CHUNK_END && avail >= 2u) {
                if (memcmp(part, "\r\n", 2u) != 0) break;
                c->chunk_pos += 2u;
                c->parse_state = MG_REQ_CHUNK_SIZE;
                continue;
            }
            if (c->parse_state == MG_REQ_CHUNK_SIZE || c->parse_state == MG_REQ_TRAILERS) {
                const char *nl = mg_net_find_mem(part, avail, "\r\n", 2u);
                size_t len = nl ? (size_t)(nl - part) : avail;
                if (c->parse_state == MG_REQ_TRAILERS) {
                    if (c->trailer_bytes + len + (nl ? 2u : 0u) > MG_NET_MAX_HEADER_BYTES)
                        MG_BODY_REPLY("431 Request Header Fields Too Large", "request trailers too large");
                    if (nl) {
                        c->chunk_pos += len + 2u;
                        c->trailer_bytes += len + 2u;
                        if (len) continue;
                        size_t extra = c->pending_len - c->chunk_pos;
                        if (extra) memmove(c->pending, c->pending + c->chunk_pos, extra);
                        else {
                            free(c->pending);
                            c->pending = NULL;
                            c->pending_cap = 0;
                        }
                        c->pending_len = extra;
                        return NULL;
                    }
                } else if (nl) {
                    size_t size;
                    if (!mg_http_chunk_size(part, len, &size)) break;
                    if (size > c->server->body_limit - c->body_len)
                        MG_BODY_REPLY("413 Payload Too Large", "request body too large");
                    c->chunk_pos += len + 2u;
                    c->chunk_remaining = size;
                    c->parse_state = size ? MG_REQ_CHUNK_DATA : MG_REQ_TRAILERS;
                    continue;
                } else if (avail > 4096u) {
                    break;
                }
            }
            if (c->chunk_pos && (c->chunk_pos >= 4096u || c->chunk_pos == c->pending_len)) {
                memmove(c->pending, part, avail);
                c->pending_len = avail;
                c->chunk_pos = 0;
            }
        }
        ssize_t n = mg_http_read_available(c->fd, tmp, want, reads);
        if (n == -2) {
            *waiting = true;
            return NULL;
        }
        if (n < 0) return "read failed";
        if (n == 0) MG_BODY_REPLY("400 Bad Request", "unexpected eof");
        if (c->parse_state == MG_REQ_FIXED) {
            if (!mg_http_body_append(c, &c->body_received, tmp, (size_t)n)) return "read failed";
        } else if (!mg_net_buf_append(&c->pending, &c->pending_len, &c->pending_cap, tmp, (size_t)n)) {
            return "read failed";
        }
    }
    MG_BODY_REPLY("400 Bad Request", "invalid chunked request");
#undef MG_BODY_REPLY
}

static const char *mg_net_http_parse_conn_handle(mg_http_conn *c, bool ignore_empty_eof, bool *empty, bool *waiting) {
    unsigned reads = 16;
    if (!c->raw) {
        const char *error = mg_http_parse_headers(c, ignore_empty_eof, empty, waiting, &reads);
        if (error || *empty || *waiting) return error;
    }
    if (c->deferred) return NULL;
    if (c->parse_state == MG_REQ_FIXED && c->body_received == c->body_len) return NULL;
    return mg_http_parse_body(c, waiting, &reads);
}

static int64_t mg_http_local_handle(int64_t id) {
    return (id & ~INT64_C(0xffffffff)) | (mg_pool_low(id) >> 8);
}

static mg_http_owner *mg_http_handle_owner(int64_t id) {
    if ((uint64_t)id >> 61 != 3u || mg_pool_low(id) < 256u) return NULL;
    pthread_once(&mg_http_owners_once, mg_http_owners_init);
    return &mg_http_owners[mg_pool_low(id) & 255u];
}

static mg_http_conn *mg_http_handle_get(mg_http_owner *owner, int64_t id) {
    return (mg_http_conn *)mg_pool_get(&owner->connections, mg_http_local_handle(id));
}

static bool mg_http_handle_put(mg_http_conn *c) {
    mg_net_pool *pool = &c->shard->owner->connections;
    int64_t id;
    if ((pool->len == 0xffffffu && !pool->free_head) || !mg_pool_put(pool, c, &id)) return false;
    c->handle = (id & ~INT64_C(0xffffffff)) | ((uint64_t)mg_pool_low(id) << 8) | c->shard->index;
    return true;
}

static void mg_http_handle_remove(mg_http_conn *c) {
    if (c->handle) (void)mg_pool_take(&c->shard->owner->connections, mg_http_local_handle(c->handle));
    c->handle = 0;
}

static void mg_http_shard_wake(mg_http_shard *sh) {
    ssize_t n;
    do { n = write(sh->wake[1], "x", 1u); } while (n < 0 && errno == EINTR);
}

static void mg_http_ready_push(mg_http_shard *sh, mg_http_peer *peer) {
    if (peer->ready_prev) return;
    peer->ready_prev = sh->ready_tail;
    *sh->ready_tail = peer;
    sh->ready_tail = &peer->ready_next;
}

static void mg_http_ready_remove(mg_http_shard *sh, mg_http_peer *peer) {
    if (!peer->ready_prev) return;
    *peer->ready_prev = peer->ready_next;
    if (peer->ready_next) peer->ready_next->ready_prev = peer->ready_prev;
    else sh->ready_tail = peer->ready_prev;
    peer->ready_prev = NULL;
    peer->ready_next = NULL;
}

static void mg_http_timer_sift(mg_http_shard *sh, size_t n) {
    mg_http_peer **heap = sh->timers;
    mg_http_peer *peer = heap[n];
    while (n > 1u && peer->expires < heap[n / 2u]->expires) {
        heap[n] = heap[n / 2u];
        heap[n]->timer = n;
        n /= 2u;
    }
    while (n <= sh->timer_len / 2u) {
        size_t child = n * 2u;
        if (child < sh->timer_len && heap[child + 1u]->expires < heap[child]->expires) ++child;
        if (peer->expires <= heap[child]->expires) break;
        heap[n] = heap[child];
        heap[n]->timer = n;
        n = child;
    }
    heap[n] = peer;
    peer->timer = n;
}

static void mg_http_timer_push(mg_http_shard *sh, mg_http_peer *peer) {
    if (sh->timer_len + 1u >= sh->timer_cap) {
        size_t cap = sh->timer_cap ? sh->timer_cap * 2u : 16u;
        mg_http_peer **heap = (mg_http_peer **)realloc(sh->timers, cap * sizeof(*heap));
        if (!heap) mg_panic("out of memory");
        sh->timers = heap;
        sh->timer_cap = cap;
    }
    sh->timers[++sh->timer_len] = peer;
    mg_http_timer_sift(sh, sh->timer_len);
}

static void mg_http_idle_remove(mg_http_shard *sh, mg_http_peer *peer) {
    sh->fds[peer->fd] = NULL;
    mg_http_ready_remove(sh, peer);
    if (peer->timer) {
        size_t n = peer->timer;
        peer->timer = 0;
        mg_http_peer *last = sh->timers[sh->timer_len--];
        if (n <= sh->timer_len) {
            sh->timers[n] = last;
            mg_http_timer_sift(sh, n);
        }
        return;
    }
    if (peer->idle_prev) peer->idle_prev->idle_next = peer->idle_next;
    else sh->idle_head = peer->idle_next;
    if (peer->idle_next) peer->idle_next->idle_prev = peer->idle_prev;
    else sh->idle_tail = peer->idle_prev;
    peer->idle_next = peer->idle_prev = NULL;
}

static bool mg_http_idle_register(mg_http_shard *sh, mg_http_peer *peer) {
    size_t fd = (size_t)peer->fd;
    if (fd >= sh->fd_cap) {
        size_t cap = sh->fd_cap ? sh->fd_cap : 64u;
        while (cap <= fd) cap *= 2u;
        mg_http_peer **fds = (mg_http_peer **)realloc(sh->fds, cap * sizeof(*fds));
        if (!fds) return false;
        memset(fds + sh->fd_cap, 0, (cap - sh->fd_cap) * sizeof(*fds));
        sh->fds = fds;
        sh->fd_cap = cap;
    }
    if (++sh->generation == 0) ++sh->generation;
    peer->generation = sh->generation;
    uint64_t key = ((uint64_t)peer->generation << 32) | (uint32_t)fd;
    if (!mg_http_watch(sh->ready, peer->fd, key, true, peer->watched)) return false;
    peer->watched = true;
    sh->fds[fd] = peer;
    bool earlier = (!sh->idle_head || peer->expires < sh->idle_head->expires)
        && (!sh->timer_len || peer->expires < sh->timers[1]->expires);
    if (peer->parsing) {
        mg_http_timer_push(sh, peer);
    } else {
        peer->idle_prev = sh->idle_tail;
        if (sh->idle_tail) sh->idle_tail->idle_next = peer;
        else sh->idle_head = peer;
        sh->idle_tail = peer;
    }
    if (peer->pending_len) mg_http_ready_push(sh, peer);
    if (peer->pending_len || (earlier && peer->expires < sh->wake_until)) {
        sh->wake_until = 0;
        mg_http_shard_wake(sh);
    }
    return true;
}

static void mg_http_conn_release(mg_http_conn *c) {
    if (__atomic_sub_fetch(&c->refs, 1u, __ATOMIC_ACQ_REL) == 0) mg_http_conn_free(c);
}

static void mg_http_cancel_context(mg_http_conn *c, bool detach) {
    if (!c->context) return;
    mg_context_cancel(c->context);
    if (detach) {
        mg_context_lock();
        c->context->fd = -1;
        mg_context_unlock();
    }
}

static void mg_http_unlink_locked(mg_http_conn *c) {
    mg_http_cancel_context(c, true);
    mg_http_handle_remove(c);
    *c->prev = c->next;
    if (c->next) c->next->prev = c->prev;
}

static void mg_http_peer_close(mg_http_srv *srv, mg_http_peer *peer) {
    if (peer->fd >= 0) {
        (void)shutdown(peer->fd, SHUT_RDWR);
        mg_net_close_fd(peer->fd);
    }
    free(peer->pending);
    free(peer);
    __atomic_sub_fetch(&srv->admitted, 1u, __ATOMIC_RELEASE);
}

static void mg_http_dispatch_release(mg_http_srv *srv);

static void mg_http_finish_locked(mg_http_conn *c, bool reuse) {
    mg_http_srv *srv = c->server;
    mg_http_peer *peer = c->peer;
    bool slot = c->dispatch_slot;
    c->dispatch_slot = false;
    reuse = reuse && c->handle && !mg_http_draining(srv);
    mg_http_unlink_locked(c);
    if (reuse) {
        bool move_raw = !c->pending && __atomic_load_n(&c->refs, __ATOMIC_ACQUIRE) == 1u && c->raw_cap <= 4096u;
        peer->parsing = NULL;
        peer->pending = move_raw ? c->raw : c->pending;
        peer->pending_len = c->pending_len;
        peer->pending_cap = move_raw ? c->raw_cap : c->pending_cap;
        peer->expires = mg_net_after_ms(srv->idle_ms);
        if (move_raw) c->raw = NULL;
        c->pending = NULL;
        reuse = mg_http_idle_register(c->shard, peer);
    }
    if (!reuse) mg_http_peer_close(srv, peer);
    c->fd = -1;
    mg_http_conn_release(c);
    if (slot) mg_http_dispatch_release(srv);
    mg_http_srv_release(srv);
}

static void mg_http_finish_response(mg_http_conn *c, bool reuse) {
    mg_http_owner *owner = c->shard->owner;
    pthread_mutex_lock(&owner->mu);
    mg_http_finish_locked(c, reuse);
    pthread_mutex_unlock(&owner->mu);
}

static void mg_http_idle_close(mg_http_srv *srv, mg_http_shard *sh, mg_http_peer *peer) {
    mg_http_idle_remove(sh, peer);
    if (peer->parsing) mg_http_finish_locked(peer->parsing, false);
    else mg_http_peer_close(srv, peer);
}

static void mg_http_srv_drain(mg_http_srv *srv, bool force) {
    __atomic_store_n(&srv->draining, true, __ATOMIC_RELEASE);
    for (unsigned i = 0; i < srv->count; ++i) {
        mg_http_shard *sh = &srv->shards[i];
        pthread_mutex_lock(&sh->owner->mu);
        if (__atomic_load_n(&srv->closed, __ATOMIC_ACQUIRE)) {
            size_t idx = mg_pool_low(srv->handle);
            if (idx < sh->owner->server_cap && sh->owner->servers[idx].handle == srv->handle) {
                sh->owner->servers[idx] = (mg_http_server_slot){0};
            }
        }
        if (sh->fd >= 0) {
            close(sh->fd);
            sh->fd = -1;
        }
        pthread_mutex_unlock(&sh->owner->mu);
    }
    for (unsigned i = 0; i < srv->count; ++i) {
        mg_http_shard *sh = &srv->shards[i];
        pthread_mutex_lock(&sh->owner->mu);
        while (sh->idle_head) mg_http_idle_close(srv, sh, sh->idle_head);
        while (sh->timer_len) mg_http_idle_close(srv, sh, sh->timers[1]);
        for (mg_http_conn *c = sh->current, *next; c; c = next) {
            next = c->next;
            mg_http_cancel_context(c, false);
            if (!force && c->dispatched) continue;
            if (c->dispatched && !c->writing) {
                mg_http_finish_locked(c, false);
            } else {
                if (force) mg_http_handle_remove(c);
                (void)shutdown(c->fd, SHUT_RDWR);
            }
        }
        mg_http_shard_wake(sh);
        pthread_mutex_unlock(&sh->owner->mu);
    }
}

static void mg_http_srv_close(mg_http_srv *srv) {
    __atomic_store_n(&srv->closed, true, __ATOMIC_RELEASE);
    mg_http_srv_drain(srv, true);
    mg_http_srv_release(srv);
}

static void mg_http_sleep(int64_t ms) {
#if defined(MG_NET_FIBER)
    mg_fiber_sleep_ms(ms);
#else
    nanosleep(&(struct timespec){ .tv_nsec = (long)ms * 1000000L }, NULL);
#endif
}

MG_API const char *mg_net_http_shutdown(int64_t srv_id, int64_t grace) {
    if (grace < 0) return "invalid grace";
    int64_t deadline = mg_net_after_ms(grace);
    mg_http_srv *srv = mg_http_srv_acquire(srv_id);
    if (!srv) return "invalid server handle";
    mg_http_srv_drain(srv, false);
    while (__atomic_load_n(&srv->admitted, __ATOMIC_ACQUIRE)) {
        int64_t remaining = deadline - mg_net_mono_ms();
        if (remaining <= 0) break;
        mg_http_sleep(remaining < 2 ? remaining : 2);
    }
    bool timed_out = __atomic_load_n(&srv->admitted, __ATOMIC_ACQUIRE) != 0;
    if (timed_out) mg_http_srv_drain(srv, true);
    mg_http_srv_release(srv);
    return timed_out ? "drain timeout" : NULL;
}

static mg_http_conn *mg_http_conn_attach(mg_http_srv *srv, mg_http_shard *sh, mg_http_peer *peer) {
    mg_http_conn *c = (mg_http_conn *)calloc(1u, sizeof(*c));
    if (!c) mg_panic("out of memory");
    c->refs = 1;
    c->server = srv;
    c->shard = sh;
    c->peer = peer;
    c->fd = peer->fd;
    c->pending = peer->pending;
    c->pending_len = peer->pending_len;
    c->pending_cap = peer->pending_cap;
    peer->pending = NULL;
    peer->pending_len = peer->pending_cap = 0;
    c->parse_deadline_ms = mg_net_after_ms(srv->read_ms);
    c->next = sh->current;
    c->prev = &sh->current;
    if (c->next) c->next->prev = &c->next;
    sh->current = c;
    __atomic_add_fetch(&srv->refs, 1u, __ATOMIC_RELAXED);
    return c;
}

static void mg_http_collect(mg_http_shard *sh) {
#if defined(__linux__)
    struct epoll_event events[32];
    int count = epoll_wait(sh->ready, events, 32, 0);
#else
    struct kevent events[32];
    int count = kevent(sh->ready, NULL, 0, events, 32, &(struct timespec){0});
#endif
    for (int i = 0; i < count; ++i) {
#if defined(__linux__)
        uint64_t key = events[i].data.u64;
#else
        uint64_t key = (uintptr_t)events[i].udata;
#endif
        if (key == 1u) {
            sh->listener_ready = true;
        } else if (!key) {
            char buf[256];
            while (read(sh->wake[0], buf, sizeof(buf)) > 0) {}
        } else {
            uint32_t fd = (uint32_t)key;
            mg_http_peer *peer = fd < sh->fd_cap ? sh->fds[fd] : NULL;
            if (peer && peer->generation == (uint32_t)(key >> 32)) mg_http_ready_push(sh, peer);
        }
    }
}

static mg_http_peer *mg_http_accept_peer(mg_http_srv *srv, mg_http_shard *sh, const char **error) {
#if defined(__linux__)
    int fd = accept4(sh->fd, NULL, NULL, SOCK_NONBLOCK | SOCK_CLOEXEC);
#else
    int fd = accept(sh->fd, NULL, NULL);
#endif
    if (fd < 0) {
        sh->listener_ready = false;
        if (errno != EINTR && errno != EAGAIN && errno != EWOULDBLOCK && errno != ECONNABORTED && errno != ECONNRESET) {
            *error = "accept failed";
        }
        return NULL;
    }
#if !defined(__linux__)
    mg_net_set_cloexec(fd);
    if (!mg_net_set_nonblock(fd, true)) {
        close(fd);
        *error = "accept failed";
        return NULL;
    }
    int no_sigpipe = 1;
    (void)setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &no_sigpipe, sizeof(no_sigpipe));
#endif
    int one = 1;
    (void)setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof(one));
    uint64_t count = __atomic_load_n(&srv->admitted, __ATOMIC_RELAXED);
    while (count < srv->connection_limit) {
        if (__atomic_compare_exchange_n(&srv->admitted, &count, count + 1u, true, __ATOMIC_ACQ_REL, __ATOMIC_RELAXED)) {
            mg_http_peer *peer = (mg_http_peer *)calloc(1u, sizeof(*peer));
            if (!peer) mg_panic("out of memory");
            peer->fd = fd;
            return peer;
        }
    }
    const char busy[] = "HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";
    (void)send(fd, busy, sizeof(busy) - 1u, 0);
    (void)shutdown(fd, SHUT_RDWR);
    close(fd);
    return NULL;
}

static bool mg_http_dispatch_available(mg_http_srv *srv) {
    uint64_t limit = (uint64_t)__atomic_load_n(&srv->dispatch_limit, __ATOMIC_ACQUIRE);
    return !limit || __atomic_load_n(&srv->dispatched, __ATOMIC_RELAXED) < limit;
}

static bool mg_http_dispatch_acquire(mg_http_srv *srv) {
    uint64_t limit = (uint64_t)__atomic_load_n(&srv->dispatch_limit, __ATOMIC_ACQUIRE);
    if (!limit) {
        __atomic_add_fetch(&srv->dispatched, 1u, __ATOMIC_ACQ_REL);
        return true;
    }
    uint64_t count = __atomic_load_n(&srv->dispatched, __ATOMIC_RELAXED);
    while (count < limit) {
        if (__atomic_compare_exchange_n(&srv->dispatched, &count, count + 1u, true, __ATOMIC_ACQ_REL, __ATOMIC_RELAXED)) return true;
    }
    return false;
}

static void mg_http_dispatch_release(mg_http_srv *srv) {
    uint64_t count = __atomic_load_n(&srv->dispatched, __ATOMIC_RELAXED);
    while (count > 0) {
        if (__atomic_compare_exchange_n(&srv->dispatched, &count, count - 1u, true, __ATOMIC_ACQ_REL, __ATOMIC_RELAXED)) break;
    }
    for (unsigned i = 0; i < srv->count; ++i) mg_http_shard_wake(&srv->shards[i]);
}

static const char *mg_http_try_accept(mg_http_srv *srv, mg_http_shard *sh, bool skip_bad,
        int64_t deadline, int64_t *next, int64_t *out) {
    pthread_mutex_lock(&sh->owner->mu);
    const char *result = NULL;
    bool limit_blocked = false;
    for (unsigned budget = 0; budget < 32u; ++budget) {
        if (mg_http_draining(srv)) {
            result = __atomic_load_n(&srv->closed, __ATOMIC_ACQUIRE) ? "invalid server handle" : "server shut down";
            break;
        }
        int64_t now = mg_net_mono_ms();
        while (sh->idle_head && sh->idle_head->expires <= now) mg_http_idle_close(srv, sh, sh->idle_head);
        while (sh->timer_len && sh->timers[1]->expires <= now) {
            mg_http_peer *peer = sh->timers[1];
            mg_http_parse_reply(peer->fd, "408 Request Timeout");
            mg_http_idle_close(srv, sh, peer);
            if (!skip_bad) {
                result = "read timeout";
                goto done;
            }
        }
        if (sh->deferred) {
            if (!mg_http_dispatch_acquire(srv)) {
                limit_blocked = true;
                break;
            }
            mg_http_conn *ready = sh->deferred;
            sh->deferred = NULL;
            ready->dispatched = true;
            ready->dispatch_slot = true;
            *out = ready->handle;
            break;
        }
        if (!mg_http_dispatch_available(srv)) {
            limit_blocked = true;
            break;
        }
        if (!sh->ready_head || ++sh->ready_budget == 16u) {
            mg_http_collect(sh);
            sh->ready_budget = 0;
        }
        mg_http_peer *peer = sh->ready_head;
        if (sh->listener_ready && (!peer || sh->ready_budget % 4u == 0)) {
            peer = mg_http_accept_peer(srv, sh, &result);
            if (!peer && !result && now < deadline) continue;
        } else if (peer) {
            mg_http_idle_remove(sh, peer);
        }
        if (!peer) {
            if (sh->idle_head && sh->idle_head->expires < *next) *next = sh->idle_head->expires;
            if (sh->timer_len && sh->timers[1]->expires < *next) *next = sh->timers[1]->expires;
            break;
        }
        mg_http_conn *c = peer->parsing ? peer->parsing : mg_http_conn_attach(srv, sh, peer);
        pthread_mutex_unlock(&sh->owner->mu);
        bool empty = false;
        bool waiting = false;
        const char *error = mg_net_http_parse_conn_handle(c, skip_bad, &empty, &waiting);
        pthread_mutex_lock(&sh->owner->mu);
        if (!mg_http_draining(srv)) {
            if (waiting) {
                peer->parsing = c;
                peer->expires = c->parse_deadline_ms;
                if (mg_http_idle_register(sh, peer)) {
                    if (now >= deadline) break;
                    continue;
                }
                error = "read failed";
            } else if (!error && !empty) {
                if (mg_http_handle_put(c)) {
                    if (!mg_http_dispatch_acquire(srv)) {
                        c->dispatched = true;
                        sh->deferred = c;
                        limit_blocked = true;
                        break;
                    }
                    c->dispatched = true;
                    c->dispatch_slot = true;
                    *out = c->handle;
                    break;
                }
                error = "connection table full";
            }
        }
        mg_http_finish_locked(c, false);
        if (error && !skip_bad) {
            result = error;
            break;
        }
        if (now >= deadline) break;
        if (budget == 31u) *next = now;
    }
done:
    if (limit_blocked) {
        *next = deadline;
    } else {
        if (sh->ready_head || sh->listener_ready) *next = 0;
        if (!result && !*out && *next > sh->wake_until) sh->wake_until = *next;
    }
    pthread_mutex_unlock(&sh->owner->mu);
    return result;
}

static const char *mg_http_accept(int64_t srv_id, int64_t shard, bool timed, int64_t timeout_ms, bool skip_bad, int64_t *out) {
    *out = 0;
    int64_t deadline = timed ? mg_net_after_ms(timeout_ms > 0 ? timeout_ms : 0) : INT64_MAX;
    if (shard >= 256) return "invalid server handle";
    mg_http_srv *srv = shard < 0 ? mg_http_srv_acquire(srv_id) : mg_http_shard_acquire(srv_id, (unsigned)shard);
    if (!srv) return "invalid server handle";
    unsigned first = shard >= 0 && (uint64_t)shard < srv->count ? (unsigned)shard : 0;
    unsigned width = shard >= 0 ? 1u : srv->count;
    const char *error = NULL;
    for (;;) {
        int64_t next = deadline;
        for (unsigned i = 0; i < width; ++i) {
            error = mg_http_try_accept(srv, &srv->shards[first + i], skip_bad, deadline, &next, out);
            if (error || *out) break;
        }
        if (error || *out) break;
        int64_t now = mg_net_mono_ms();
        if (now >= deadline) break;
        int64_t wait = next == INT64_MAX ? -1 : next - now;
        if (next != INT64_MAX && wait <= 0) continue;
#if !defined(__linux__)
        if (width > 1u) {
            struct pollfd fds[256];
            for (unsigned i = 0; i < width; ++i) fds[i] = (struct pollfd){ .fd = srv->shards[i].ready, .events = POLLIN };
            int ms = wait < 0 ? -1 : (int)(wait > 60000 ? 60000 : wait);
            if (poll(fds, width, ms) < 0 && errno == EINTR && timed) break;
            continue;
        }
#endif
        int fd = width > 1u ? srv->ready : srv->shards[first].ready;
        (void)mg_net_await(fd, 0, wait);
    }
    mg_http_srv_release(srv);
    return error;
}

MG_API const char *mg_net_http_accept(int64_t srv_id, int64_t *out) {
    return mg_http_accept(srv_id, -1, false, 0, false, out);
}

MG_API const char *mg_net_http_next(int64_t srv_id, int64_t *out) {
    return mg_http_accept(srv_id, -1, false, 0, true, out);
}

MG_API const char *mg_net_http_accept_timeout(int64_t srv_id, int64_t timeout_ms, int64_t shard, bool *out_some, int64_t *out_conn) {
    const char *err = mg_http_accept(srv_id, shard, true, timeout_ms, true, out_conn);
    *out_some = *out_conn != 0;
    return err;
}

MG_API mg_context *mg_net_http_req_context(int64_t id) {
    mg_http_owner *owner = mg_http_handle_owner(id);
    mg_context *ctx = NULL;
    if (owner) {
        pthread_mutex_lock(&owner->mu);
        mg_http_conn *c = mg_http_handle_get(owner, id);
        if (c) {
            if (!c->context) {
                c->context = mg_context_new(NULL, false, 0);
                c->context->fd = c->fd;
                if (mg_http_draining(c->server)) mg_context_cancel(c->context);
            }
            ctx = mg_retain_context(c->context);
        }
        pthread_mutex_unlock(&owner->mu);
    }
    if (!ctx) {
        ctx = mg_context_new(NULL, false, 0);
        mg_context_cancel(ctx);
    }
    return ctx;
}

static mg_http_conn *mg_http_conn_acquire(int64_t id) {
    mg_http_owner *owner = mg_http_handle_owner(id);
    if (!owner) return NULL;
    pthread_mutex_lock(&owner->mu);
    mg_http_conn *c = mg_http_handle_get(owner, id);
    if (c) __atomic_add_fetch(&c->refs, 1u, __ATOMIC_RELAXED);
    pthread_mutex_unlock(&owner->mu);
    return c;
}

static void mg_http_conn_drop(mg_http_conn *c) {
    if (c) mg_http_conn_release(c);
}

MG_API mg_str mg_net_http_req_method(int64_t id) {
    mg_http_conn *c = mg_http_conn_acquire(id);
    mg_str val = c ? mg_str_from_bytes(c->method, c->method_len) : mg_str_from_static("", 0);
    mg_http_conn_drop(c);
    return val;
}

MG_API mg_str mg_net_http_req_path(int64_t id) {
    mg_http_conn *c = mg_http_conn_acquire(id);
    mg_str val = c ? mg_str_from_bytes(c->path, c->path_len) : mg_str_from_static("", 0);
    mg_http_conn_drop(c);
    return val;
}

MG_API mg_str mg_net_http_req_query(int64_t id) {
    mg_http_conn *c = mg_http_conn_acquire(id);
    mg_str val = c && c->query_len ? mg_str_from_bytes(c->query, c->query_len) : mg_str_from_static("", 0);
    mg_http_conn_drop(c);
    return val;
}

static const char *mg_http_deferred_read(mg_http_conn *c) {
    if (!c->deferred) return NULL;
    if (c->deferred_continue) {
        const char reply[] = "HTTP/1.1 100 Continue\r\n\r\n";
        const char *error = mg_http_write(c, reply, sizeof(reply) - 1u, NULL, 0, NULL, 0);
        if (error) return error;
        c->deferred_continue = false;
    }
    c->deferred = false;
    c->parse_deadline_ms = mg_net_after_ms(c->server->read_ms);
    for (;;) {
        bool waiting = false;
        unsigned reads = 16;
        const char *error = mg_http_parse_body(c, &waiting, &reads);
        if (!waiting) return error;
        int64_t left = c->parse_deadline_ms - mg_net_mono_ms();
        if (left <= 0) return "read timeout";
        if (!mg_net_await(c->fd, 0, left)) return "read timeout";
    }
}

MG_API mg_str mg_net_http_req_body(int64_t id) {
    mg_http_conn *c = mg_http_conn_acquire(id);
    if (c && c->deferred) (void)mg_http_deferred_read(c);
    mg_str val = c && c->body_len ? mg_net_utf8_lossy(c->body, c->body_len) : mg_str_from_static("", 0);
    mg_http_conn_drop(c);
    return val;
}

MG_API void *mg_net_http_req_body_view(int64_t id, const uint8_t **out_data, int64_t *out_len) {
    mg_http_conn *c = mg_http_conn_acquire(id);
    if (c && c->deferred) (void)mg_http_deferred_read(c);
    *out_data = c ? c->body : NULL;
    *out_len = c ? (int64_t)c->body_len : 0;
    return c;
}

MG_API void mg_net_http_req_body_release(void *raw) {
    mg_http_conn_drop((mg_http_conn *)raw);
}

static mg_net_hdr mg_http_header_next(const char **start, const char *limit) {
    const char *cur = *start;
    const char *nl = mg_net_find_mem(cur, (size_t)(limit - cur), "\r\n", 2u);
    const char *end = nl ? nl : limit;
    const char *colon = (const char *)memchr(cur, ':', (size_t)(end - cur));
    const char *val = colon + 1u;
    while (val < end && (*val == ' ' || *val == '\t')) ++val;
    *start = nl ? nl + 2u : limit;
    while (end > val && (end[-1] == ' ' || end[-1] == '\t')) --end;
    return (mg_net_hdr){ (char *)cur, (size_t)(colon - cur), (char *)val, (size_t)(end - val) };
}

MG_API mg_str mg_net_http_req_header(int64_t id, mg_str name) {
    mg_http_conn *c = mg_http_conn_acquire(id);
    mg_str val = mg_str_from_static("", 0);
    if (c) {
        const char *start = c->raw + c->header_start;
        const char *limit = c->raw + c->header_end;
        while (start < limit) {
            mg_net_hdr h = mg_http_header_next(&start, limit);
            if (mg_net_ieq(h.key, h.key_len, mg_str_ptr(&name), (size_t)mg_str_len(name))) {
                val = mg_str_from_bytes(h.val, (int64_t)h.val_len);
                break;
            }
        }
    }
    mg_http_conn_drop(c);
    return val;
}

MG_API void mg_net_http_req_headers_raw(int64_t id, mg_str **out_keys, mg_str **out_vals, int64_t *out_count) {
    mg_http_conn *c = mg_http_conn_acquire(id);
    size_t count = c ? c->header_count : 0;
    mg_str *keys = count ? (mg_str *)malloc(count * sizeof(*keys)) : NULL;
    mg_str *vals = count ? (mg_str *)malloc(count * sizeof(*vals)) : NULL;
    if (count && (!keys || !vals)) mg_panic("out of memory");
    if (count) {
        const char *start = c->raw + c->header_start;
        const char *limit = c->raw + c->header_end;
        for (size_t i = 0; i < count; ++i) {
            mg_net_hdr h = mg_http_header_next(&start, limit);
            char local[128];
            char *lower = h.key_len <= sizeof(local) ? local : (char *)malloc(h.key_len);
            if (!lower) mg_panic("out of memory");
            for (size_t k = 0; k < h.key_len; ++k) lower[k] = mg_net_lower(h.key[k]);
            keys[i] = mg_str_from_bytes(lower, (int64_t)h.key_len);
            vals[i] = mg_str_from_bytes(h.val, (int64_t)h.val_len);
            if (lower != local) free(lower);
        }
    }
    mg_http_conn_drop(c);
    *out_keys = keys;
    *out_vals = vals;
    *out_count = (int64_t)count;
}

static mg_http_conn *mg_http_claim(int64_t id, bool streaming, const char **error, const char *wrong_state) {
    mg_http_owner *owner = mg_http_handle_owner(id);
    if (!owner) {
        *error = "invalid connection handle";
        return NULL;
    }
    pthread_mutex_lock(&owner->mu);
    mg_http_conn *c = mg_http_handle_get(owner, id);
    if (c && !c->writing && c->streaming == streaming) {
        c->writing = true;
        c->response_reusable = !c->deferred && c->keep_alive && !mg_http_draining(c->server);
    } else {
        *error = c && !c->writing ? wrong_state : "invalid connection handle";
        c = NULL;
    }
    pthread_mutex_unlock(&owner->mu);
    return c;
}

static const char *mg_http_write(mg_http_conn *c, const void *prefix, size_t prefix_len, const void *body, size_t body_len, const void *suffix, size_t suffix_len) {
    struct iovec vec[3] = {
        { .iov_base = (void *)prefix, .iov_len = prefix_len },
        { .iov_base = (void *)body, .iov_len = body_len },
        { .iov_base = (void *)suffix, .iov_len = suffix_len },
    };
    size_t index = 0;
    size_t count = suffix_len ? 3u : body_len ? 2u : 1u;
    int64_t deadline = mg_net_after_ms(c->server->write_ms);
    while (index < count) {
        int64_t left = deadline - mg_net_mono_ms();
        if (left <= 0) return "write timeout";
        ssize_t sent = writev(c->fd, vec + index, (int)(count - index));
        int io_error = sent < 0 ? mg_net_io_errno() : 0;
        if (io_error == EINTR) continue;
        if (io_error == EAGAIN || io_error == EWOULDBLOCK) {
            (void)mg_net_await(c->fd, 1, left);
            continue;
        }
        if (sent <= 0) return "write failed";
        size_t used = (size_t)sent;
        while (index < count && used >= vec[index].iov_len) used -= vec[index++].iov_len;
        if (index < count) {
            vec[index].iov_base = (char *)vec[index].iov_base + used;
            vec[index].iov_len -= used;
        }
    }
    return NULL;
}

static const char *mg_net_http_respond_raw(
    int64_t conn_id,
    int64_t status,
    mg_str ct,
    const void *bp,
    size_t blen,
    int64_t *out
) {
    const char *ctp = mg_str_ptr(&ct);
    size_t ctlen = (size_t)mg_str_len(ct);
    if (ctlen > INT_MAX || mg_net_has_ctl(ctp, ctlen)) return "invalid header";
    const char *error = NULL;
    mg_http_conn *c = mg_http_claim(conn_id, false, &error, "invalid connection handle");
    if (!c) return error;

    bool is_head = c->method && c->method_len == 4 && memcmp(c->method, "HEAD", 4) == 0;
    bool no_body_status = (status == 204 || status == 304 || (status >= 100 && status < 200));
    size_t wire_body_len = (is_head || no_body_status) ? 0u : blen;
    const char *reason = mg_http_reason(status);

    bool reuse = c->response_reusable;
    const char *connection = reuse ? "keep-alive" : "close";
    char head_buf[512];
    int h_needed = no_body_status
        ? snprintf(
            head_buf,
            sizeof(head_buf),
            "HTTP/1.1 %lld %s\r\nContent-Type: %.*s\r\nConnection: %s\r\n\r\n",
            (long long)status,
            reason,
            (int)ctlen,
            ctp,
            connection
        )
        : snprintf(
            head_buf,
            sizeof(head_buf),
            "HTTP/1.1 %lld %s\r\nContent-Type: %.*s\r\nContent-Length: %zu\r\nConnection: %s\r\n\r\n",
            (long long)status,
            reason,
            (int)ctlen,
            ctp,
            blen,
            connection
        );
    error = "write failed";
    size_t total = 0;
    if (h_needed > 0 && (size_t)h_needed < sizeof(head_buf)) {
        error = mg_http_write(c, head_buf, (size_t)h_needed, bp, wire_body_len, NULL, 0);
        total = (size_t)h_needed;
    } else if (h_needed > 0) {
        char *halloc = (char *)malloc((size_t)h_needed + 1u);
        if (halloc) {
            if (no_body_status) {
                snprintf(
                    halloc,
                    (size_t)h_needed + 1u,
                    "HTTP/1.1 %lld %s\r\nContent-Type: %.*s\r\nConnection: %s\r\n\r\n",
                    (long long)status,
                    reason,
                    (int)ctlen,
                    ctp,
                    connection
                );
            } else {
                snprintf(
                    halloc,
                    (size_t)h_needed + 1u,
                    "HTTP/1.1 %lld %s\r\nContent-Type: %.*s\r\nContent-Length: %zu\r\nConnection: %s\r\n\r\n",
                    (long long)status,
                    reason,
                    (int)ctlen,
                    ctp,
                    blen,
                    connection
                );
            }
            error = mg_http_write(c, halloc, (size_t)h_needed, bp, wire_body_len, NULL, 0);
            total = (size_t)h_needed;
            free(halloc);
        }
    }
    mg_http_finish_response(c, !error && reuse);
    if (error) return error;
    *out = (int64_t)(total + wire_body_len);
    return NULL;
}

MG_API const char *mg_net_http_respond(int64_t conn_id, int64_t status, mg_str ct, mg_str body, int64_t *out) {
    return mg_net_http_respond_raw(conn_id, status, ct, mg_str_ptr(&body), (size_t)mg_str_len(body), out);
}

MG_API const char *mg_net_http_respond_bytes(
    int64_t conn_id,
    int64_t status,
    mg_str ct,
    const uint8_t *data,
    int64_t len,
    int64_t *out
) {
    return mg_net_http_respond_raw(conn_id, status, ct, data, len > 0 ? (size_t)len : 0u, out);
}

static bool mg_net_buf_append(char **buf, size_t *len, size_t *cap, const char *src, size_t n) {
    if (n == 0) return true;
    if (*len + n > *cap) {
        size_t ncap = *cap ? *cap : 512u;
        while (ncap < *len + n) ncap *= 2u;
        char *next = (char *)realloc(*buf, ncap);
        if (!next) return false;
        *buf = next;
        *cap = ncap;
    }
    memcpy(*buf + *len, src, n);
    *len += n;
    return true;
}

MG_API mg_str mg_net_tcp_read_text(int64_t conn) {
    mg_tcp_socket *socket = mg_net_tcp_acquire(conn, false);
    if (!socket) return mg_str_from_static("", 0);
    const size_t limit = 1048576u;
    size_t len = 0, cap = 0, target = limit;
    bool has_head = false;
    int64_t deadline = mg_net_tcp_deadline(socket);
    char *buf = NULL, chunk[4096];
    while (len < target) {
        size_t want = target - len;
        if (want > sizeof(chunk)) want = sizeof(chunk);
        size_t got = 0;
        if (mg_net_tcp_receive(NULL, socket, chunk, want, deadline, &got) || got == 0) break;
        size_t start = len > 3u ? len - 3u : 0u;
        if (!mg_net_buf_append(&buf, &len, &cap, chunk, got)) break;
        if (!has_head) {
            const char *end = mg_net_find_mem(buf + start, len - start, "\r\n\r\n", 4u);
            if (end) {
                has_head = true;
                target = (size_t)(end - buf) + 4u;
                for (const char *line = buf; line < end;) {
                    const char *next = mg_net_find_mem(line, (size_t)(end - line) + 2u, "\r\n", 2u);
                    const char *colon = next ? memchr(line, ':', (size_t)(next - line)) : NULL;
                    uint64_t body_len = 0;
                    if (colon && mg_net_ieq(line, (size_t)(colon - line), "content-length", 14u)
                        && mg_net_parse_u64_strict(colon + 1u, (size_t)(next - colon - 1u), &body_len)) {
                        target += body_len < limit - target ? (size_t)body_len : limit - target;
                        break;
                    }
                    if (!next) break;
                    line = next + 2u;
                }
            }
        }
    }
    mg_str result = len ? mg_net_utf8_lossy((const uint8_t *)buf, len) : mg_str_from_static("", 0);
    free(buf);
    mg_net_tcp_release(socket);
    return result;
}

MG_API const char *mg_net_http_respond_headers(
    int64_t conn_id,
    int64_t status,
    const mg_str *hkeys,
    const mg_str *hvals,
    int64_t hcount,
    const uint8_t *data,
    int64_t len,
    int64_t *out
) {
    bool has_connection = false, explicit_close = false;
    for (int64_t i = 0; i < hcount; ++i) {
        const char *kp = mg_str_ptr(&hkeys[i]);
        size_t kl = (size_t)mg_str_len(hkeys[i]);
        const char *vp = mg_str_ptr(&hvals[i]);
        size_t vl = (size_t)mg_str_len(hvals[i]);
        if (!mg_net_validate_header_name(kp, kl) || mg_net_has_ctl(vp, vl)) {
            return "invalid header";
        }
        if (mg_net_ieq(kp, kl, "connection", 10u)) {
            has_connection = true;
            explicit_close |= mg_net_value_token_list_has(vp, vl, "close");
        }
    }
    const char *error = NULL;
    mg_http_conn *c = mg_http_claim(conn_id, false, &error, "invalid connection handle");
    if (!c) return error;

    bool is_head = c->method && c->method_len == 4 && memcmp(c->method, "HEAD", 4) == 0;
    bool no_body_status = (status == 204 || status == 304 || (status >= 100 && status < 200));
    size_t blen = len > 0 ? (size_t)len : 0u;
    size_t wire_body_len = (is_head || no_body_status) ? 0u : blen;
    const char *reason = mg_http_reason(status);
    bool reuse = !explicit_close && c->response_reusable;
    char *head = NULL;
    size_t hlen = 0, hcap = 0;
    char sline[128];
    int sn = snprintf(sline, sizeof(sline), "HTTP/1.1 %lld %s\r\n", (long long)status, reason);
    bool ok = sn > 0 && mg_net_buf_append(&head, &hlen, &hcap, sline, (size_t)sn);
    for (int64_t i = 0; ok && i < hcount; ++i) {
        const char *kp = mg_str_ptr(&hkeys[i]);
        size_t kl = (size_t)mg_str_len(hkeys[i]);
        const char *vp = mg_str_ptr(&hvals[i]);
        size_t vl = (size_t)mg_str_len(hvals[i]);
        if (mg_net_ieq(kp, kl, "content-length", 14u)) continue;
        if (mg_net_ieq(kp, kl, "transfer-encoding", 17u)) continue;
        if (mg_net_ieq(kp, kl, "connection", 10u) && !reuse && !explicit_close) continue;
        ok = mg_net_buf_append(&head, &hlen, &hcap, kp, kl)
            && mg_net_buf_append(&head, &hlen, &hcap, ": ", 2u)
            && mg_net_buf_append(&head, &hlen, &hcap, vp, vl)
            && mg_net_buf_append(&head, &hlen, &hcap, "\r\n", 2u);
    }
    if (ok && !no_body_status) {
        char length[64];
        int n = snprintf(length, sizeof(length), "Content-Length: %zu\r\n", blen);
        ok = n > 0 && mg_net_buf_append(&head, &hlen, &hcap, length, (size_t)n);
    }
    if (ok && (!has_connection || (!reuse && !explicit_close))) {
        const char *connection = reuse ? "Connection: keep-alive\r\n" : "Connection: close\r\n";
        ok = mg_net_buf_append(&head, &hlen, &hcap, connection, strlen(connection));
    }
    if (ok) ok = mg_net_buf_append(&head, &hlen, &hcap, "\r\n", 2u);
    error = ok ? mg_http_write(c, head, hlen, data, wire_body_len, NULL, 0) : "write failed";
    free(head);
    mg_http_finish_response(c, !error && reuse);
    if (error) return error;
    *out = (int64_t)(hlen + wire_body_len);
    return NULL;
}

MG_API const char *mg_net_http_req_upgrade(int64_t id, const mg_str *keys, const mg_str *values, int64_t count, int64_t *out) {
    char *head = NULL;
    size_t len = 0, cap = 0;
    const char status[] = "HTTP/1.1 101 Switching Protocols\r\n";
    bool ok = mg_net_buf_append(&head, &len, &cap, status, sizeof(status) - 1u);
    for (int64_t i = 0; ok && i < count; ++i) {
        const char *key = mg_str_ptr(&keys[i]), *value = mg_str_ptr(&values[i]);
        size_t key_len = (size_t)mg_str_len(keys[i]), value_len = (size_t)mg_str_len(values[i]);
        if (!mg_net_validate_header_name(key, key_len) || mg_net_has_ctl(value, value_len)) {
            free(head);
            return "invalid header";
        }
        if (mg_net_ieq(key, key_len, "content-length", 14u) || mg_net_ieq(key, key_len, "transfer-encoding", 17u)) continue;
        ok = mg_net_buf_append(&head, &len, &cap, key, key_len)
            && mg_net_buf_append(&head, &len, &cap, ": ", 2u)
            && mg_net_buf_append(&head, &len, &cap, value, value_len)
            && mg_net_buf_append(&head, &len, &cap, "\r\n", 2u);
    }
    if (!ok || !mg_net_buf_append(&head, &len, &cap, "\r\n", 2u)) {
        free(head);
        return "out of memory";
    }
    const char *error = NULL;
    mg_http_conn *c = mg_http_claim(id, false, &error, "invalid connection handle");
    if (!c) {
        free(head);
        return error;
    }
    mg_tcp_socket *socket = (mg_tcp_socket *)calloc(1u, sizeof(*socket));
    error = socket ? mg_http_write(c, head, len, NULL, 0, NULL, 0) : "out of memory";
    free(head);

    mg_http_owner *owner = c->shard->owner;
    pthread_mutex_lock(&owner->mu);
    if (!error && !c->handle) error = "invalid connection handle";
    if (!error) {
        mg_net_lock();
        if (mg_net_shutting_down) error = "invalid connection handle";
        else if (!mg_pool_put(&mg_tcp_sockets, socket, out)) error = "connection table full";
        else {
            mg_http_peer *peer = c->peer;
            if (peer->watched) mg_http_unwatch(c->shard->ready, c->fd);
#if defined(MG_NET_FIBER)
            mg_netpoll_forget_fd(c->fd);
#endif
            *socket = (mg_tcp_socket){
                .fd = c->fd,
                .pending = c->pending,
                .pending_len = c->pending_len,
                .timeout_ms = (int64_t)MG_NET_IO_TIMEOUT_SEC * INT64_C(1000),
                .refs = 1u,
            };
            peer->fd = -1;
            c->fd = -1;
            c->pending = NULL;
        }
        mg_net_unlock();
    }
    if (error) free(socket);
    mg_http_finish_locked(c, false);
    pthread_mutex_unlock(&owner->mu);
    return error;
}

static const char *mg_http_stream_start(int64_t id, int64_t status, mg_str ct, bool keep_alive) {
    const char *type = mg_str_ptr(&ct);
    size_t type_len = (size_t)mg_str_len(ct);
    if (type_len > INT_MAX || mg_net_has_ctl(type, type_len)) return "invalid header";
    const char *error = NULL;
    mg_http_conn *c = mg_http_claim(id, false, &error, "stream already started");
    if (!c) return error;
    bool no_body = status == 204 || status == 304 || (status >= 100 && status < 200);
    bool head = c->method_len == 4 && memcmp(c->method, "HEAD", 4) == 0;
    bool suppress_body = head || no_body;
    bool reuse = keep_alive && c->http11 && c->response_reusable;
    const char *framing = suppress_body ? "" : "Transfer-Encoding: chunked\r\n";
    const char *connection = reuse ? "keep-alive" : "close";
    const char *format = "HTTP/1.1 %lld %s\r\nContent-Type: %.*s\r\n%sCache-Control: no-cache\r\nConnection: %s\r\n\r\n";
    char local[512];
    int n = snprintf(local, sizeof(local), format, (long long)status, mg_http_reason(status), (int)type_len, type, framing, connection);
    char *buf = local;
    if (n >= (int)sizeof(local)) {
        buf = (char *)malloc((size_t)n + 1u);
        if (buf) snprintf(buf, (size_t)n + 1u, format, (long long)status, mg_http_reason(status), (int)type_len, type, framing, connection);
    }
    error = buf && n > 0 ? mg_http_write(c, buf, (size_t)n, NULL, 0, NULL, 0) : "write failed";
    if (buf != local) free(buf);
    mg_http_owner *owner = c->shard->owner;
    pthread_mutex_lock(&owner->mu);
    if (!c->handle && !error) error = "invalid connection handle";
    if (error) mg_http_finish_locked(c, false);
    else {
        c->streaming = true;
        c->stream_reuse = reuse;
        c->stream_suppress_body = suppress_body;
        c->writing = false;
    }
    pthread_mutex_unlock(&owner->mu);
    return error;
}

MG_API const char *mg_net_http_stream_start(int64_t id, int64_t status, mg_str ct) {
    return mg_http_stream_start(id, status, ct, false);
}

MG_API const char *mg_net_http_stream_start_keep_alive(int64_t id, int64_t status, mg_str ct) {
    return mg_http_stream_start(id, status, ct, true);
}

static const char *mg_http_stream_write(int64_t id, const void *data, size_t len, bool detect_disconnect, int64_t *out) {
    const char *error = NULL;
    mg_http_conn *c = mg_http_claim(id, true, &error, "stream not started");
    if (!c) return error;
    if (len && !c->stream_suppress_body) {
        if (detect_disconnect && mg_context_peer_closed(c->fd)) error = "write failed";
        else {
            char prefix[32];
            int n = snprintf(prefix, sizeof(prefix), "%zx\r\n", len);
            error = mg_http_write(c, prefix, (size_t)n, data, len, "\r\n", 2u);
        }
    }
    mg_http_owner *owner = c->shard->owner;
    pthread_mutex_lock(&owner->mu);
    if (!c->handle && !error) error = "invalid connection handle";
    if (error) mg_http_finish_locked(c, false);
    else c->writing = false;
    pthread_mutex_unlock(&owner->mu);
    if (!error) *out = (int64_t)len;
    return error;
}

MG_API const char *mg_net_http_stream_write(int64_t id, mg_str chunk, int64_t *out) {
    return mg_http_stream_write(id, mg_str_ptr(&chunk), (size_t)mg_str_len(chunk), false, out);
}

MG_API const char *mg_net_http_stream_write_bytes(int64_t id, const uint8_t *data, int64_t len, int64_t *out) {
    return mg_http_stream_write(id, data, len > 0 ? (size_t)len : 0u, true, out);
}

MG_API void mg_net_http_stream_end(int64_t id) {
    const char *error = NULL;
    mg_http_conn *c = mg_http_claim(id, true, &error, NULL);
    if (!c) {
        if (!error) {
            c = mg_http_claim(id, false, &error, NULL);
            if (c) mg_http_finish_response(c, false);
        }
        return;
    }
    error = c->stream_suppress_body ? NULL : mg_http_write(c, "0\r\n\r\n", 5u, NULL, 0, NULL, 0);
    bool reuse = !error && c->stream_reuse;
    if (reuse && c->pending_len == 0 && mg_context_peer_closed(c->fd)) {
        char next;
        reuse = recv(c->fd, &next, 1u, MSG_PEEK | MSG_DONTWAIT) > 0;
    }
    mg_http_finish_response(c, reuse);
}

MG_API void mg_net_http_close(int64_t handle) {
    if ((uint64_t)handle >> 61 == 2u) {
        mg_net_lock();
        mg_http_srv *srv = (mg_http_srv *)mg_pool_take(&mg_http_srvs, handle);
        mg_net_unlock();
        if (srv) mg_http_srv_close(srv);
        return;
    }
    mg_http_owner *owner = mg_http_handle_owner(handle);
    if (!owner) return;
    pthread_mutex_lock(&owner->mu);
    mg_http_conn *c = mg_http_handle_get(owner, handle);
    if (c && c->writing) {
        mg_http_handle_remove(c);
        (void)shutdown(c->fd, SHUT_RDWR);
    } else if (c) {
        mg_http_finish_locked(c, false);
    }
    pthread_mutex_unlock(&owner->mu);
}

static bool mg_net_decode_chunked(const char *data, size_t len, char **out_buf, size_t *out_len) {
    char *out = NULL;
    size_t olen = 0, ocap = 0;
    size_t pos = 0;
    for (;;) {
        const char *nl = mg_net_find_mem(data + pos, len - pos, "\r\n", 2u);
        if (!nl) { free(out); return false; }
        size_t llen = (size_t)(nl - (data + pos));
        const char *semi = (const char *)memchr(data + pos, ';', llen);
        size_t hlen = semi ? (size_t)(semi - (data + pos)) : llen;
        const char *hs = data + pos;
        while (hlen > 0 && (*hs == ' ' || *hs == '\t')) { hs++; hlen--; }
        while (hlen > 0 && (hs[hlen - 1u] == ' ' || hs[hlen - 1u] == '\t')) hlen--;
        if (hlen == 0) { free(out); return false; }
        size_t chunk = 0;
        for (size_t i = 0; i < hlen; ++i) {
            char c = hs[i];
            size_t d = 0;
            if (c >= '0' && c <= '9') d = (size_t)(c - '0');
            else if (c >= 'a' && c <= 'f') d = (size_t)(c - 'a' + 10);
            else if (c >= 'A' && c <= 'F') d = (size_t)(c - 'A' + 10);
            else { free(out); return false; }
            if (chunk > (SIZE_MAX - d) / 16u) { free(out); return false; }
            chunk = chunk * 16u + d;
        }
        pos = (size_t)(nl - data) + 2u;
        if (chunk == 0) {
            for (;;) {
                const char *tnl = mg_net_find_mem(data + pos, len - pos, "\r\n", 2u);
                if (!tnl) { free(out); return false; }
                size_t tlen = (size_t)(tnl - (data + pos));
                pos = (size_t)(tnl - data) + 2u;
                if (tlen == 0u) break;
            }
            break;
        }
        if (chunk > len - pos || len - pos - chunk < 2u || olen + chunk > MG_NET_MAX_BODY_BYTES) {
            free(out);
            return false;
        }
        if (data[pos + chunk] != '\r' || data[pos + chunk + 1u] != '\n') {
            free(out);
            return false;
        }
        if (olen + chunk > ocap) {
            size_t ncap = ocap ? ocap * 2u : 1024u;
            while (ncap < olen + chunk) ncap *= 2u;
            char *next = (char *)realloc(out, ncap);
            if (!next) { free(out); return false; }
            out = next;
            ocap = ncap;
        }
        memcpy(out + olen, data + pos, chunk);
        olen += chunk;
        pos += chunk + 2u;
    }
    *out_buf = out;
    *out_len = olen;
    return true;
}

typedef struct mg_ssl_api {
    bool ok;
    const void *(*tls_client_method)(void);
    void *(*ctx_new)(const void *);
    void (*ctx_free)(void *);
    int (*ctx_def_verify)(void *);
    void (*ctx_set_verify)(void *, int, const void *);
    long (*ctx_ctrl)(void *, int, long, void *);
    void *(*ssl_new)(void *);
    void (*ssl_free)(void *);
    int (*ssl_set_fd)(void *, int);
    long (*ssl_ctrl)(void *, int, long, void *);
    int (*ssl_set1_host)(void *, const char *);
    int (*ssl_connect)(void *);
    int (*ssl_write)(void *, const void *, int);
    int (*ssl_read)(void *, void *, int);
    int (*ssl_shutdown)(void *);
    int (*ssl_get_error)(const void *, int);
    int (*ssl_pending)(const void *);
    int (*ssl_peek)(void *, void *, int);
    void *(*ssl_get0_param)(void *);
    int (*x509_param_set1_host)(void *, const char *, size_t);
    int (*x509_param_set1_ip_asc)(void *, const char *);
    void (*x509_param_set_hostflags)(void *, unsigned int);
} mg_ssl_api;

static mg_ssl_api mg_ssl_tbl;
static pthread_once_t mg_tls_once = PTHREAD_ONCE_INIT;
static void *mg_tls_shared_ctx = NULL;

static void mg_tls_init_once(void) {
    static const char *libs[5] = {
        "libssl.so.3", "libssl.so", "libssl.so.1.1", "libssl.3.dylib", "libssl.dylib"
    };
    void *h = NULL;
    for (int i = 0; i < 5; ++i) {
        h = dlopen(libs[i], RTLD_LAZY);
        if (h) break;
    }
    if (!h) return;
    *(void **)&mg_ssl_tbl.tls_client_method = dlsym(h, "TLS_client_method");
    *(void **)&mg_ssl_tbl.ctx_new = dlsym(h, "SSL_CTX_new");
    *(void **)&mg_ssl_tbl.ctx_free = dlsym(h, "SSL_CTX_free");
    *(void **)&mg_ssl_tbl.ctx_def_verify = dlsym(h, "SSL_CTX_set_default_verify_paths");
    *(void **)&mg_ssl_tbl.ctx_set_verify = dlsym(h, "SSL_CTX_set_verify");
    *(void **)&mg_ssl_tbl.ctx_ctrl = dlsym(h, "SSL_CTX_ctrl");
    *(void **)&mg_ssl_tbl.ssl_new = dlsym(h, "SSL_new");
    *(void **)&mg_ssl_tbl.ssl_free = dlsym(h, "SSL_free");
    *(void **)&mg_ssl_tbl.ssl_set_fd = dlsym(h, "SSL_set_fd");
    *(void **)&mg_ssl_tbl.ssl_ctrl = dlsym(h, "SSL_ctrl");
    *(void **)&mg_ssl_tbl.ssl_set1_host = dlsym(h, "SSL_set1_host");
    *(void **)&mg_ssl_tbl.ssl_connect = dlsym(h, "SSL_connect");
    *(void **)&mg_ssl_tbl.ssl_write = dlsym(h, "SSL_write");
    *(void **)&mg_ssl_tbl.ssl_read = dlsym(h, "SSL_read");
    *(void **)&mg_ssl_tbl.ssl_shutdown = dlsym(h, "SSL_shutdown");
    *(void **)&mg_ssl_tbl.ssl_get_error = dlsym(h, "SSL_get_error");
    *(void **)&mg_ssl_tbl.ssl_pending = dlsym(h, "SSL_pending");
    *(void **)&mg_ssl_tbl.ssl_peek = dlsym(h, "SSL_peek");
    *(void **)&mg_ssl_tbl.ssl_get0_param = dlsym(h, "SSL_get0_param");
    *(void **)&mg_ssl_tbl.x509_param_set1_host = dlsym(h, "X509_VERIFY_PARAM_set1_host");
    *(void **)&mg_ssl_tbl.x509_param_set1_ip_asc = dlsym(h, "X509_VERIFY_PARAM_set1_ip_asc");
    *(void **)&mg_ssl_tbl.x509_param_set_hostflags = dlsym(h, "X509_VERIFY_PARAM_set_hostflags");
    mg_ssl_tbl.ok = mg_ssl_tbl.tls_client_method && mg_ssl_tbl.ctx_new && mg_ssl_tbl.ctx_free
        && mg_ssl_tbl.ctx_def_verify && mg_ssl_tbl.ctx_set_verify && mg_ssl_tbl.ssl_new
        && mg_ssl_tbl.ssl_free && mg_ssl_tbl.ssl_set_fd && mg_ssl_tbl.ssl_ctrl
        && mg_ssl_tbl.ssl_set1_host && mg_ssl_tbl.ssl_get0_param
        && mg_ssl_tbl.x509_param_set1_host && mg_ssl_tbl.x509_param_set1_ip_asc && mg_ssl_tbl.x509_param_set_hostflags
        && mg_ssl_tbl.ssl_connect && mg_ssl_tbl.ssl_write && mg_ssl_tbl.ssl_read
        && mg_ssl_tbl.ssl_shutdown && mg_ssl_tbl.ssl_get_error;
    if (!mg_ssl_tbl.ok) return;
    const void *method = mg_ssl_tbl.tls_client_method();
    if (!method) return;
    void *ctx = mg_ssl_tbl.ctx_new(method);
    if (!ctx) return;
    (void)mg_ssl_tbl.ctx_def_verify(ctx);
    mg_ssl_tbl.ctx_set_verify(ctx, 1, NULL);
    if (mg_ssl_tbl.ctx_ctrl) {
        (void)mg_ssl_tbl.ctx_ctrl(ctx, 33, 0x10L | 0x4L, NULL);
    }
    mg_tls_shared_ctx = ctx;
}

static void *mg_tls_get_shared_ctx(const char **out_err) {
    pthread_once(&mg_tls_once, mg_tls_init_once);
    if (!mg_ssl_tbl.ok) {
        *out_err = "tls unavailable: libssl not found";
        return NULL;
    }
    if (!mg_tls_shared_ctx) {
        *out_err = "tls init failed";
        return NULL;
    }
    return mg_tls_shared_ctx;
}

static bool mg_net_is_ip_literal(const char *host) {
    struct in_addr a4;
    struct in6_addr a6;
    if (!host || !*host) return false;
    return inet_pton(AF_INET, host, &a4) == 1 || inet_pton(AF_INET6, host, &a6) == 1;
}

static const char *mg_tls_set_expect_host(void *ssl, const char *host) {
    const unsigned int never_check_subject = 0x20u;
    if (!mg_ssl_tbl.ssl_get0_param || !mg_ssl_tbl.x509_param_set1_host || !mg_ssl_tbl.x509_param_set1_ip_asc) {
        return "tls unavailable: hostname verification unavailable";
    }
    void *param = mg_ssl_tbl.ssl_get0_param(ssl);
    if (!param) return "tls init failed";
    if (mg_net_is_ip_literal(host)) {
        if (mg_ssl_tbl.x509_param_set1_ip_asc(param, host) != 1) return "tls hostname verify setup failed";
        return NULL;
    }
    mg_ssl_tbl.x509_param_set_hostflags(param, never_check_subject);
    if (mg_ssl_tbl.x509_param_set1_host(param, host, 0u) != 1) return "tls hostname verify setup failed";
    return NULL;
}

static bool mg_net_http_buffered_complete(const char *raw, size_t raw_len, bool is_head, bool *reusable) {
    if (reusable) *reusable = false;
    if (!raw_len) return false;
    size_t offset = 0;
    size_t interim_count = 0;
    const char *hdr_base = NULL;
    const char *hend = NULL;
    const char *line_end = NULL;
    size_t hlen = 0;
    size_t status = 0;
    bool clean = true;
    bool chunked, has_te, has_cl;
    size_t cl;
    for (;;) {
        hdr_base = raw + offset;
        size_t rem_len = raw_len - offset;
        hend = mg_net_find_mem(hdr_base, rem_len, "\r\n\r\n", 4u);
        if (!hend) return false;
        hlen = (size_t)(hend - hdr_base);
        if (!mg_valid_utf8(hdr_base, hlen)) return true;
        line_end = mg_net_find_mem(hdr_base, hlen, "\r\n", 2u);
        size_t sl_len = line_end ? (size_t)(line_end - hdr_base) : hlen;
        if (sl_len < 12u || memcmp(hdr_base, "HTTP/1.", 7u) != 0) return true;
        const char *sp1 = (const char *)memchr(hdr_base, ' ', sl_len);
        if (!sp1) return true;
        const char *st_start = sp1 + 1u;
        size_t st_rem = sl_len - (size_t)(st_start - hdr_base);
        const char *sp2 = (const char *)memchr(st_start, ' ', st_rem);
        size_t st_len = sp2 ? (size_t)(sp2 - st_start) : st_rem;
        status = 0;
        if (!mg_net_parse_usize(st_start, st_len, &status)) return true;
        bool interim = status >= 100u && status < 200u && status != 101u;
        clean = clean && memcmp(hdr_base, "HTTP/1.1 ", 9u) == 0 && status >= 100u && status <= 599u;
        chunked = false;
        has_te = false;
        has_cl = false;
        cl = 0;
        if (line_end) {
            const char *cur = line_end + 2u;
            const char *limit = hdr_base + hlen;
            while (cur < limit) {
                const char *nl = mg_net_find_mem(cur, (size_t)(limit - cur), "\r\n", 2u);
                size_t llen = nl ? (size_t)(nl - cur) : (size_t)(limit - cur);
                const char *col = (const char *)memchr(cur, ':', llen);
                if (col) {
                    const char *ks = cur, *ke = col;
                    while (ks < ke && (*ks == ' ' || *ks == '\t')) ks++;
                    while (ke > ks && (ke[-1] == ' ' || ke[-1] == '\t')) ke--;
                    const char *vs = col + 1u, *ve = cur + llen;
                    while (vs < ve && (*vs == ' ' || *vs == '\t')) vs++;
                    while (ve > vs && (ve[-1] == ' ' || ve[-1] == '\t')) ve--;
                    size_t kl = (size_t)(ke - ks);
                    size_t vl = (size_t)(ve - vs);
                    clean = clean && ks == cur && ke == col && mg_net_validate_header_name(ks, kl) && mg_net_validate_header_value(vs, vl);
                    if (mg_net_ieq(ks, kl, "transfer-encoding", 17u)) {
                        clean = clean && !has_te && mg_net_ieq(vs, vl, "chunked", 7u);
                        has_te = true;
                        chunked |= mg_net_icontains(vs, vl, "chunked", 7u);
                    } else if (mg_net_ieq(ks, kl, "connection", 10u)) {
                        clean = clean && !mg_net_value_token_list_has(vs, vl, "close") && !mg_net_value_token_list_has(vs, vl, "upgrade");
                    } else if (mg_net_ieq(ks, kl, "content-length", 14u)) {
                        size_t cv = 0;
                        if (!interim && (!mg_net_parse_usize(vs, vl, &cv) || (has_cl && cv != cl))) return true;
                        has_cl = true;
                        cl = cv;
                    }
                } else {
                    clean = false;
                }
                if (!nl) break;
                cur = nl + 2u;
            }
        }

        clean = clean && !(has_te && has_cl);
        if (interim) {
            clean = clean && !has_te && !has_cl;
            if (++interim_count > 16u) return true;
            offset = (size_t)(hend - raw) + 4u;
            continue;
        }
        break;
    }

    clean = clean && status >= 200u;
    const char *body = hend + 4u;
    size_t body_len = raw_len - (size_t)(body - raw);
    if (is_head || status == 204u || status == 304u || (status >= 100u && status < 200u)) {
        if (reusable) *reusable = clean && body_len == 0 && (status != 204u || (!has_te && (!has_cl || cl == 0)));
        return true;
    }
    if (chunked) {
        size_t pos = 0;
        for (;;) {
            const char *nl = mg_net_find_mem(body + pos, body_len - pos, "\r\n", 2u);
            if (!nl) return false;
            size_t chunk_sz = 0;
            if (!mg_http_chunk_size(body + pos, (size_t)(nl - (body + pos)), &chunk_sz)) return true;
            pos = (size_t)(nl - body) + 2u;
            if (chunk_sz == 0u) {
                for (;;) {
                    const char *tnl = mg_net_find_mem(body + pos, body_len - pos, "\r\n", 2u);
                    if (!tnl) return false;
                    size_t tlen = (size_t)(tnl - (body + pos));
                    pos = (size_t)(tnl - body) + 2u;
                    if (tlen == 0u) {
                        if (reusable) *reusable = clean && pos == body_len;
                        return true;
                    }
                }
            }
            if (chunk_sz > body_len - pos || body_len - pos - chunk_sz < 2u) return false;
            if (body[pos + chunk_sz] != '\r' || body[pos + chunk_sz + 1u] != '\n') return true;
            pos += chunk_sz + 2u;
        }
    }
    if (has_cl) {
        if (reusable) *reusable = clean && body_len == cl;
        return body_len >= cl;
    }
    return false;
}

static const char *mg_tls_exchange(
    mg_context *cancel,
    int fd,
    const char *host,
    const char *req,
    size_t req_len,
    int64_t deadline_ms,
    bool is_head,
    char **out_raw,
    size_t *out_len,
    void **session
) {
    void *ssl = *session;
    *session = NULL;
    if (!ssl) {
        const char *init_err = NULL;
        void *ctx = mg_tls_get_shared_ctx(&init_err);
        if (!ctx) return init_err;
        ssl = mg_ssl_tbl.ssl_new(ctx);
        if (!ssl) return "tls init failed";
        if (mg_ssl_tbl.ssl_set_fd(ssl, fd) != 1) {
            mg_ssl_tbl.ssl_free(ssl);
            return "tls init failed";
        }
        if (!mg_net_is_ip_literal(host)) (void)mg_ssl_tbl.ssl_ctrl(ssl, 55, 0L, (void *)host);
        const char *host_err = mg_tls_set_expect_host(ssl, host);
        if (host_err) {
            mg_ssl_tbl.ssl_free(ssl);
            return host_err;
        }
        mg_net_nb_on(fd);
        if (cancel) (void)mg_net_set_nonblock(fd, true);
        for (;;) {
            if (mg_context_error(cancel) || !mg_net_apply_deadline(fd, deadline_ms)) {
                mg_ssl_tbl.ssl_free(ssl);
                return "timeout";
            }
            int cr = mg_ssl_tbl.ssl_connect(ssl);
            if (cr == 1) break;
            int64_t left = deadline_ms - mg_net_mono_ms();
            if (left <= 0) {
                mg_ssl_tbl.ssl_free(ssl);
                return "timeout";
            }
            int err = mg_ssl_tbl.ssl_get_error(ssl, cr);
            if (err == 2 || err == 3) {
                (void)mg_net_await(fd, err == 3 ? 1 : 0, mg_net_wait_slice(cancel, left));
                continue;
            }
            mg_ssl_tbl.ssl_free(ssl);
            return "tls handshake failed";
        }
    }
    size_t sent = 0;
    while (sent < req_len) {
        if (mg_context_error(cancel) || !mg_net_apply_deadline(fd, deadline_ms)) {
            (void)mg_ssl_tbl.ssl_shutdown(ssl);
            mg_ssl_tbl.ssl_free(ssl);
            return "timeout";
        }
        size_t rem = req_len - sent;
        int chunk = rem > 16384u ? 16384 : (int)rem;
        int w = mg_ssl_tbl.ssl_write(ssl, req + sent, chunk);
        if (w > 0) {
            sent += (size_t)w;
        } else {
            int64_t left = deadline_ms - mg_net_mono_ms();
            if (left <= 0) {
                (void)mg_ssl_tbl.ssl_shutdown(ssl);
                mg_ssl_tbl.ssl_free(ssl);
                return "timeout";
            }
            int err = mg_ssl_tbl.ssl_get_error(ssl, w);
            if (err == 2 || err == 3) {
                (void)mg_net_await(fd, err == 3 ? 1 : 0, mg_net_wait_slice(cancel, left));
                continue;
            }
            (void)mg_ssl_tbl.ssl_shutdown(ssl);
            mg_ssl_tbl.ssl_free(ssl);
            return "write failed";
        }
    }
    char *raw = NULL;
    size_t rlen = 0, rcap = 0;
    char tmp[4096];
    for (;;) {
        if (mg_context_error(cancel) || !mg_net_apply_deadline(fd, deadline_ms)) {
            free(raw);
            (void)mg_ssl_tbl.ssl_shutdown(ssl);
            mg_ssl_tbl.ssl_free(ssl);
            return "timeout";
        }
        int r = mg_ssl_tbl.ssl_read(ssl, tmp, (int)sizeof(tmp));
        if (r > 0) {
            if (rlen + (size_t)r > MG_NET_MAX_HEADER_BYTES + MG_NET_MAX_BODY_BYTES) {
                free(raw);
                (void)mg_ssl_tbl.ssl_shutdown(ssl);
                mg_ssl_tbl.ssl_free(ssl);
                return "response too large";
            }
            if (!mg_net_buf_append(&raw, &rlen, &rcap, tmp, (size_t)r)) {
                free(raw);
                (void)mg_ssl_tbl.ssl_shutdown(ssl);
                mg_ssl_tbl.ssl_free(ssl);
                return "read failed";
            }
            if (mg_net_http_buffered_complete(raw, rlen, is_head, NULL)) break;
        } else {
            int err = mg_ssl_tbl.ssl_get_error(ssl, r);
            if (r == 0 || err == 6) break;
            int64_t left = deadline_ms - mg_net_mono_ms();
            if (left <= 0) {
                free(raw);
                (void)mg_ssl_tbl.ssl_shutdown(ssl);
                mg_ssl_tbl.ssl_free(ssl);
                return "timeout";
            }
            if (err == 2 || err == 3) {
                (void)mg_net_await(fd, err == 3 ? 1 : 0, mg_net_wait_slice(cancel, left));
                continue;
            }
            free(raw);
            (void)mg_ssl_tbl.ssl_shutdown(ssl);
            mg_ssl_tbl.ssl_free(ssl);
            return "read failed";
        }
    }
    *session = ssl;
    *out_raw = raw;
    *out_len = rlen;
    return NULL;
}

#define MG_KA_MAX_IDLE 64u
#define MG_KA_IDLE_MS INT64_C(60000)

typedef struct mg_ka_conn {
    char *key;
    int fd;
    void *ssl;
    int64_t idle_since_ms;
    bool in_use;
} mg_ka_conn;

static mg_ka_conn **mg_ka_cache = NULL;
static size_t mg_ka_count = 0;

static void mg_ka_conn_destroy(mg_ka_conn *kc) {
    if (!kc) return;
    if (kc->ssl) {
        (void)mg_ssl_tbl.ssl_shutdown(kc->ssl);
        mg_ssl_tbl.ssl_free(kc->ssl);
        kc->ssl = NULL;
    }
    if (kc->fd >= 0) {
        (void)shutdown(kc->fd, SHUT_RDWR);
        mg_net_close_fd(kc->fd);
        kc->fd = -1;
    }
    free(kc->key);
    free(kc);
}

static mg_ka_conn **mg_ka_evict_dead_locked(int64_t now_ms, size_t *out_count) {
    size_t w = 0;
    size_t dead_count = 0;
    size_t dead_cap = 0;
    mg_ka_conn **dead = NULL;
    for (size_t i = 0; i < mg_ka_count; ++i) {
        mg_ka_conn *kc = mg_ka_cache[i];
        bool is_dead = false;
        if (!kc || kc->in_use) is_dead = false;
        else if (now_ms - kc->idle_since_ms > MG_KA_IDLE_MS) is_dead = true;
        if (is_dead) {
            if (dead_count == dead_cap) {
                size_t ncap = dead_cap ? dead_cap * 2u : 8u;
                mg_ka_conn **nd = (mg_ka_conn **)realloc(dead, ncap * sizeof(mg_ka_conn *));
                if (__builtin_expect(!nd, 0)) {
                    mg_ka_conn_destroy(kc);
                    continue;
                }
                dead = nd;
                dead_cap = ncap;
            }
            dead[dead_count++] = kc;
            continue;
        }
        mg_ka_cache[w++] = kc;
    }
    mg_ka_count = w;
    if (out_count) *out_count = dead_count;
    return dead;
}

static void mg_ka_destroy_list(mg_ka_conn **list, size_t count) {
    for (size_t i = 0; i < count; ++i) mg_ka_conn_destroy(list[i]);
    free(list);
}

static bool mg_ka_key_match(const char *a, const char *b) {
    return a && b && strcmp(a, b) == 0;
}

static mg_ka_conn *mg_ka_acquire(const char *key, int64_t now_ms) {
    mg_ka_conn *got = NULL;
    size_t dead_n = 0;
    mg_net_lock();
    mg_ka_conn **dead = mg_ka_evict_dead_locked(now_ms, &dead_n);
    for (size_t i = 0; i < mg_ka_count; ++i) {
        mg_ka_conn *kc = mg_ka_cache[i];
        if (!kc) continue;
        if (!mg_ka_key_match(kc->key, key)) continue;
        got = kc;
        mg_ka_cache[i] = mg_ka_cache[mg_ka_count - 1u];
        mg_ka_count--;
        got->in_use = true;
        break;
    }
    mg_net_unlock();
    mg_ka_destroy_list(dead, dead_n);
    return got;
}

static void mg_ka_release(mg_ka_conn *kc, bool reuse, int64_t now_ms) {
    if (!kc) return;
    if (!reuse || kc->fd < 0 || !kc->key) {
        mg_ka_conn_destroy(kc);
        return;
    }
    mg_ka_conn *evicted = NULL;
    size_t dead_n = 0;
    bool stored = false;
    mg_net_lock();
    mg_ka_conn **dead = mg_ka_evict_dead_locked(now_ms, &dead_n);
    kc->in_use = false;
    kc->idle_since_ms = now_ms;
    if (mg_net_shutting_down) {
        stored = false;
    } else if (mg_ka_count >= MG_KA_MAX_IDLE) {
        evicted = mg_ka_cache[0];
        mg_ka_cache[0] = kc;
        stored = true;
    } else {
        mg_ka_conn **next = (mg_ka_conn **)realloc(mg_ka_cache, (mg_ka_count + 1u) * sizeof(mg_ka_conn *));
        if (next) {
            mg_ka_cache = next;
            mg_ka_cache[mg_ka_count++] = kc;
            stored = true;
        }
    }
    mg_net_unlock();
    mg_ka_destroy_list(dead, dead_n);
    if (evicted) mg_ka_conn_destroy(evicted);
    if (!stored) mg_ka_conn_destroy(kc);
}

static bool mg_ka_peer_alive(int fd) {
    if (fd < 0) return false;
    struct pollfd pfd;
    pfd.fd = fd;
    pfd.events = POLLIN;
    pfd.revents = 0;
    int pr = poll(&pfd, 1u, 0);
    if (pr < 0) return errno == EINTR;
    if (pr == 0) return true;
    if ((pfd.revents & POLLNVAL) != 0) return false;
    if ((pfd.revents & (POLLERR | POLLHUP)) != 0) return false;
    if ((pfd.revents & POLLIN) == 0) return true;
    char b = 0;
    ssize_t n = recv(fd, &b, 1u, MSG_PEEK | MSG_DONTWAIT);
    if (n == 0) return false;
    if (n < 0 && errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR) return false;
    return true;
}

typedef struct mg_client_resp {
    size_t status;
    bool chunked;
    bool has_cl;
    size_t cl;
    bool conn_close;
    bool complete;
    size_t total_len;
    mg_str *rkeys;
    mg_str *rvals;
    size_t rcnt;
    char *decoded;
    size_t decoded_len;
    const char *body_ptr;
    size_t body_len;
} mg_client_resp;

static void mg_client_resp_clear(mg_client_resp *r) {
    if (!r) return;
    for (size_t i = 0; i < r->rcnt; ++i) {
        mg_release_str(r->rkeys[i]);
        mg_release_str(r->rvals[i]);
    }
    free(r->rkeys);
    free(r->rvals);
    free(r->decoded);
    memset(r, 0, sizeof(*r));
}

static bool mg_http_resp_headers_parse(const char *raw, size_t raw_len, mg_client_resp *r, const char **out_err) {
    const char *hend = mg_net_find_mem(raw, raw_len, "\r\n\r\n", 4u);
    if (!hend) {
        *out_err = "invalid http response";
        return false;
    }
    size_t hlen = (size_t)(hend - raw);
    if (!mg_valid_utf8(raw, hlen)) {
        *out_err = "invalid UTF-8";
        return false;
    }
    const char *line_end = mg_net_find_mem(raw, hlen, "\r\n", 2u);
    size_t sl_len = line_end ? (size_t)(line_end - raw) : hlen;
    if (sl_len < 12u || memcmp(raw, "HTTP/1.", 7u) != 0) {
        *out_err = "invalid http response";
        return false;
    }
    const char *sp1 = (const char *)memchr(raw, ' ', sl_len);
    if (!sp1) {
        *out_err = "invalid http response";
        return false;
    }
    const char *st_start = sp1 + 1u;
    size_t st_rem = sl_len - (size_t)(st_start - raw);
    const char *sp2 = (const char *)memchr(st_start, ' ', st_rem);
    size_t st_len = sp2 ? (size_t)(sp2 - st_start) : st_rem;
    if (!mg_net_parse_usize(st_start, st_len, &r->status)) {
        *out_err = "invalid http response";
        return false;
    }
    size_t rcap_h = 0;
    if (line_end) {
        const char *cur = line_end + 2u;
        const char *limit = raw + hlen;
        while (cur < limit) {
            const char *nl = mg_net_find_mem(cur, (size_t)(limit - cur), "\r\n", 2u);
            size_t llen = nl ? (size_t)(nl - cur) : (size_t)(limit - cur);
            const char *col = (const char *)memchr(cur, ':', llen);
            if (col) {
                const char *ks = cur, *ke = col;
                while (ks < ke && (*ks == ' ' || *ks == '\t')) ks++;
                while (ke > ks && (ke[-1] == ' ' || ke[-1] == '\t')) ke--;
                const char *vs = col + 1u, *ve = cur + llen;
                while (vs < ve && (*vs == ' ' || *vs == '\t')) vs++;
                while (ve > vs && (ve[-1] == ' ' || ve[-1] == '\t')) ve--;
                size_t kl = (size_t)(ke - ks);
                size_t vl = (size_t)(ve - vs);
                if (mg_net_ieq(ks, kl, "transfer-encoding", 17u) && mg_net_icontains(vs, vl, "chunked", 7u)) {
                    r->chunked = true;
                } else if (mg_net_ieq(ks, kl, "content-length", 14u)) {
                    size_t cv = 0;
                    if (mg_net_parse_usize(vs, vl, &cv)) {
                        r->has_cl = true;
                        r->cl = cv;
                    }
                } else if (mg_net_ieq(ks, kl, "connection", 10u)) {
                    if (mg_net_icontains(vs, vl, "close", 5u)) r->conn_close = true;
                }
                if (r->rcnt == rcap_h) {
                    size_t ncap = rcap_h ? rcap_h * 2u : 8u;
                    mg_str *nk = (mg_str *)realloc(r->rkeys, ncap * sizeof(mg_str));
                    mg_str *nv = (mg_str *)realloc(r->rvals, ncap * sizeof(mg_str));
                    if (!nk || !nv) {
                        if (nk) r->rkeys = nk;
                        if (nv) r->rvals = nv;
                        *out_err = "out of memory";
                        return false;
                    }
                    r->rkeys = nk;
                    r->rvals = nv;
                    rcap_h = ncap;
                }
                char *klbuf = (char *)malloc(kl + 1u);
                if (__builtin_expect(!klbuf, 0)) mg_panic("out of memory");
                for (size_t i = 0; i < kl; ++i) klbuf[i] = mg_net_lower(ks[i]);
                klbuf[kl] = '\0';
                r->rkeys[r->rcnt] = mg_str_from_bytes(klbuf, (int64_t)kl);
                free(klbuf);
                r->rvals[r->rcnt] = mg_str_from_bytes(vs, (int64_t)vl);
                r->rcnt++;
            }
            if (!nl) break;
            cur = nl + 2u;
        }
    }
    return true;
}

static bool mg_http_resp_finish(
    mg_client_resp *r,
    const char *hdr_base,
    size_t hdr_len,
    const char *raw,
    size_t raw_len,
    size_t hdr_total,
    bool is_head
) {
    char *decoded = NULL;
    size_t decoded_len = 0;
    const char *body_ptr = raw + hdr_total;
    size_t body_len = raw_len - hdr_total;
    if (is_head) {
        body_ptr = "";
        body_len = 0;
        r->complete = true;
    } else if (r->chunked) {
        if (!mg_net_decode_chunked(body_ptr, body_len, &decoded, &decoded_len)) return false;
        r->complete = true;
        r->decoded = decoded;
        r->decoded_len = decoded_len;
        body_ptr = decoded ? decoded : "";
        body_len = decoded_len;
    } else if (r->has_cl) {
        if (r->cl > body_len) return true;
        body_len = r->cl;
        r->complete = true;
    } else {
        body_ptr = raw + hdr_total;
        body_len = raw_len - hdr_total;
        r->complete = true;
    }
    (void)hdr_base;
    (void)hdr_len;
    if (!mg_valid_utf8(body_ptr, body_len)) return false;
    r->body_ptr = body_ptr;
    r->body_len = body_len;
    r->total_len = hdr_total + (r->chunked && r->decoded ? raw_len - hdr_total : body_len);
    return true;
}

static bool mg_net_http_resp_complete_scan(const char *raw, size_t raw_len, bool is_head, size_t *out_used) {
    const char *hend = mg_net_find_mem(raw, raw_len, "\r\n\r\n", 4u);
    if (!hend) return false;
    size_t hlen = (size_t)(hend - raw);
    size_t hdr_total = hlen + 4u;
    const char *line_end = mg_net_find_mem(raw, hlen, "\r\n", 2u);
    const char *cur = line_end ? line_end + 2u : raw + hlen;
    const char *limit = raw + hlen;
    bool chunked = false;
    bool has_cl = false;
    size_t cl = 0;
    while (cur < limit) {
        const char *nl = mg_net_find_mem(cur, (size_t)(limit - cur), "\r\n", 2u);
        size_t llen = nl ? (size_t)(nl - cur) : (size_t)(limit - cur);
        const char *col = (const char *)memchr(cur, ':', llen);
        if (col) {
            const char *ks = cur, *ke = col;
            while (ks < ke && (*ks == ' ' || *ks == '\t')) ks++;
            while (ke > ks && (ke[-1] == ' ' || ke[-1] == '\t')) ke--;
            const char *vs = col + 1u, *ve = cur + llen;
            while (vs < ve && (*vs == ' ' || *vs == '\t')) vs++;
            while (ve > vs && (ve[-1] == ' ' || ve[-1] == '\t')) ve--;
            size_t kl = (size_t)(ke - ks);
            size_t vl = (size_t)(ve - vs);
            if (mg_net_ieq(ks, kl, "transfer-encoding", 17u) && mg_net_icontains(vs, vl, "chunked", 7u)) {
                chunked = true;
            } else if (mg_net_ieq(ks, kl, "content-length", 14u)) {
                size_t cv = 0;
                if (mg_net_parse_usize(vs, vl, &cv)) { has_cl = true; cl = cv; }
            }
        }
        if (!nl) break;
        cur = nl + 2u;
    }
    if (is_head) { *out_used = hdr_total; return true; }
    if (chunked) {
        const char *p = raw + hdr_total;
        const char *end = raw + raw_len;
        for (;;) {
            const char *nl = NULL;
            for (const char *q = p; q + 2u <= end; ++q) {
                if (q[0] == '\r' && q[1] == '\n') { nl = q; break; }
            }
            if (!nl) return false;
            size_t hsz = 0;
            bool ok_hex = true;
            const char *hs = p;
            size_t hlen2 = (size_t)(nl - p);
            const char *semi = (const char *)memchr(hs, ';', hlen2);
            if (semi) hlen2 = (size_t)(semi - hs);
            while (hlen2 > 0u && (*hs == ' ' || *hs == '\t')) { hs++; hlen2--; }
            while (hlen2 > 0u && (hs[hlen2 - 1u] == ' ' || hs[hlen2 - 1u] == '\t')) hlen2--;
            if (hlen2 == 0u) ok_hex = false;
            for (size_t i = 0; ok_hex && i < hlen2; ++i) {
                char c = hs[i];
                size_t d = 0;
                if (c >= '0' && c <= '9') d = (size_t)(c - '0');
                else if (c >= 'a' && c <= 'f') d = (size_t)(c - 'a' + 10);
                else if (c >= 'A' && c <= 'F') d = (size_t)(c - 'A' + 10);
                else { ok_hex = false; break; }
                if (hsz > (SIZE_MAX - d) / 16u) { ok_hex = false; break; }
                hsz = hsz * 16u + d;
            }
            if (!ok_hex) return false;
            p = nl + 2u;
            if (hsz == 0u) {
                for (;;) {
                    const char *nl2 = NULL;
                    for (const char *q = p; q + 2u <= end; ++q) {
                        if (q[0] == '\r' && q[1] == '\n') { nl2 = q; break; }
                    }
                    if (!nl2) return false;
                    size_t tlen = (size_t)(nl2 - p);
                    p = nl2 + 2u;
                    if (tlen == 0u) { *out_used = (size_t)(p - raw); return true; }
                }
            }
            if ((size_t)(end - p) < hsz + 2u) return false;
            p += hsz;
            if (p[0] != '\r' || p[1] != '\n') return false;
            p += 2u;
        }
    }
    if (has_cl) {
        if (raw_len - hdr_total < cl) return false;
        *out_used = hdr_total + cl;
        return true;
    }
    *out_used = raw_len;
    return true;
}

static bool mg_ka_buffered_clean(mg_ka_conn *connection) {
    if (!mg_net_set_nonblock(connection->fd, true)) return false;
    char byte;
    if (connection->ssl) {
        if (!mg_ssl_tbl.ssl_peek) return false;
        int n = mg_ssl_tbl.ssl_peek(connection->ssl, &byte, 1);
        return n <= 0 && mg_ssl_tbl.ssl_get_error(connection->ssl, n) == 2;
    }
    ssize_t n;
    do { n = recv(connection->fd, &byte, 1u, MSG_PEEK); } while (n < 0 && errno == EINTR);
    return n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK);
}

static const char *mg_http_buffered_exchange(
    mg_context *ctx, const char *host, const char *port, const char *key, bool https,
    const char *req, size_t req_len, int64_t deadline, bool head, bool retry_eof, bool retry_unwritten,
    char **raw, size_t *raw_len, mg_ka_conn **out
) {
    mg_ka_conn *connection = key ? mg_ka_acquire(key, mg_net_mono_ms()) : NULL;
    while (connection && !mg_ka_buffered_clean(connection)) {
        mg_ka_conn_destroy(connection);
        connection = mg_ka_acquire(key, mg_net_mono_ms());
    }
    for (;;) {
        bool reused = connection != NULL;
        if (!connection) {
            struct addrinfo hints = { .ai_family = AF_UNSPEC, .ai_socktype = SOCK_STREAM };
            struct addrinfo *res = NULL;
            if (mg_net_resolve_ctx(ctx, host, port, &hints, &res) != 0 || !res) return "dns resolution failed";
            bool timed_out = false;
            int fd = mg_net_connect_deadline(ctx, res, deadline, &timed_out);
            freeaddrinfo(res);
            if (fd < 0) return timed_out ? "timeout" : "connect failed";
            connection = (mg_ka_conn *)calloc(1u, sizeof(*connection));
            if (!connection) mg_panic("out of memory");
            connection->fd = fd;
            connection->key = key ? strdup(key) : NULL;
        }
        int fd = connection->fd;
        const char *error = NULL;
        size_t sent = 0;
        bool eof = false;
        if (https) {
            error = mg_tls_exchange(ctx, fd, host, req, req_len, deadline, head, raw, raw_len, &connection->ssl);
            eof = !error && !*raw_len;
        } else {
            if (ctx) (void)mg_net_set_nonblock(fd, true);
            bool timed_out = false;
            if (!mg_net_write_all_ctx(ctx, fd, req, req_len, deadline, &timed_out, &sent)) {
                error = timed_out ? "timeout" : "write failed";
            } else {
                mg_net_nb_on(fd);
                size_t cap = 0;
                char tmp[4096];
                for (;;) {
                    if (mg_context_error(ctx) || !mg_net_apply_deadline(fd, deadline)) {
                        error = "timeout";
                        break;
                    }
                    ssize_t n = read(fd, tmp, sizeof(tmp));
                    if (n < 0 && errno == EINTR) continue;
                    if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
                        int64_t left = deadline - mg_net_mono_ms();
                        if (left <= 0) { error = "timeout"; break; }
                        (void)mg_net_await(fd, 0, mg_net_wait_slice(ctx, left));
                        continue;
                    }
                    if (n < 0) {
                        eof = errno == ECONNRESET;
                        error = mg_net_mono_ms() >= deadline ? "timeout" : "read failed";
                        break;
                    }
                    if (n == 0) {
                        eof = true;
                        break;
                    }
                    if (*raw_len + (size_t)n > MG_NET_MAX_HEADER_BYTES + MG_NET_MAX_BODY_BYTES) {
                        error = "response too large";
                        break;
                    }
                    if (!mg_net_buf_append(raw, raw_len, &cap, tmp, (size_t)n)) {
                        error = "read failed";
                        break;
                    }
                    if (mg_net_http_buffered_complete(*raw, *raw_len, head, NULL)) break;
                }
            }
        }
        bool unwritten = !https && !sent && error && strcmp(error, "write failed") == 0;
        if (reused && !*raw_len && !mg_context_error(ctx) && mg_net_mono_ms() < deadline &&
            ((unwritten && retry_unwritten) || (eof && retry_eof))) {
            mg_ka_conn_destroy(connection);
            connection = NULL;
            continue;
        }
        if (error) {
            free(*raw);
            *raw = NULL;
            mg_ka_conn_destroy(connection);
            return error;
        }
        *out = connection;
        return NULL;
    }
}

typedef struct mg_http_outbound {
    char *host;
    char port[8];
    size_t port_number;
    bool https;
    char *request;
    size_t length;
    bool allow_reuse;
    bool connection_close;
} mg_http_outbound;

static const char *mg_http_build_request(mg_str method, mg_str url, const mg_str *hkeys,
        const mg_str *hvals, int64_t hcount, const char *bp, size_t blen, bool binary,
        bool streaming, mg_http_outbound *out) {
    const char *mp = mg_str_ptr(&method);
    size_t mlen = (size_t)mg_str_len(method);
    if (mlen == 0) return "invalid http method";
    for (size_t i = 0; i < mlen; ++i) {
        uint8_t c = (uint8_t)mp[i];
        if (c <= ' ' || c > '~' || (binary && !mg_net_header_name_token(c))) return "invalid http method";
    }
    bool has_host = false, has_cl = false, has_conn = false, has_ae = false;
    bool allow_reuse = !mg_net_ieq(mp, mlen, "CONNECT", 7u);
    bool req_conn_close = binary;
    for (int64_t i = 0; i < hcount; ++i) {
        const char *kp = mg_str_ptr(&hkeys[i]);
        size_t kl = (size_t)mg_str_len(hkeys[i]);
        const char *vp = mg_str_ptr(&hvals[i]);
        size_t vl = (size_t)mg_str_len(hvals[i]);
        bool valid = binary
            ? mg_net_validate_header_name(kp, kl) && mg_net_validate_header_value(vp, vl)
            : kl > 0 && !mg_net_has_ctl(kp, kl) && !memchr(kp, ':', kl) && !mg_net_has_ctl(vp, vl);
        if (!valid) return "invalid header";
        if (mg_net_ieq(kp, kl, "host", 4u)) {
            has_host = true;
        } else if (mg_net_ieq(kp, kl, "content-length", 14u)) {
            uint64_t length = 0;
            bool matches = mg_net_parse_u64_strict(vp, vl, &length) && length == blen;
            if (binary && (has_cl || !matches)) return "invalid content length";
            allow_reuse = allow_reuse && matches;
            has_cl = true;
        } else if (mg_net_ieq(kp, kl, "connection", 10u)) {
            has_conn = true;
            req_conn_close |= mg_net_icontains(vp, vl, "close", 5u);
            allow_reuse = allow_reuse && !mg_net_value_token_list_has(vp, vl, "close")
                && !mg_net_value_token_list_has(vp, vl, "upgrade");
        } else if (mg_net_ieq(kp, kl, "transfer-encoding", 17u)) {
            if (binary) return "invalid header";
            allow_reuse = false;
        } else if (mg_net_ieq(kp, kl, "accept-encoding", 15u)) {
            has_ae = true;
        }
    }
    const char *u = mg_str_ptr(&url);
    size_t ulen = (size_t)mg_str_len(url);
    if (binary) {
        for (size_t i = 0; i < ulen; ++i) {
            unsigned char c = (unsigned char)u[i];
            if (c <= ' ' || c == 127u) return "invalid url";
        }
    }
    bool is_https = false;
    size_t pref = 0;
    const char *default_port = "80";
    if (ulen > 8u && memcmp(u, "https://", 8u) == 0) {
        is_https = true;
        pref = 8u;
        default_port = "443";
    } else if (ulen > 7u && memcmp(u, "http://", 7u) == 0) {
        is_https = false;
        pref = 7u;
        default_port = "80";
    } else {
        return "invalid url";
    }
    const char *rest = u + pref;
    size_t rlen = ulen - pref;
    if (rlen == 0 || mg_net_has_ctl(rest, rlen)) {
        return "invalid url";
    }
    const char *slash = NULL;
    for (size_t i = 0; i < rlen; ++i) {
        if (rest[i] == '/' || rest[i] == '?') { slash = rest + i; break; }
    }
    const char *auth = rest;
    size_t auth_len = slash ? (size_t)(slash - rest) : rlen;
    bool prepend_slash = slash && *slash == '?';
    const char *path = slash ? slash : "/";
    size_t path_len = slash ? (rlen - auth_len) : 1u;
    if (auth_len == 0) {
        return "invalid url";
    }

    const char *host_p = auth;
    size_t host_len = 0;
    const char *port_p = default_port;
    size_t port_len = strlen(default_port);
    if (auth[0] == '[') {
        const char *rb = (const char *)memchr(auth, ']', auth_len);
        if (!rb) {
            return "invalid url";
        }
        host_p = auth + 1u;
        host_len = (size_t)(rb - host_p);
        size_t after = auth_len - (size_t)(rb - auth) - 1u;
        if (after > 0) {
            if (rb[1] != ':' || after < 2u) {
                return "invalid url";
            }
            port_p = rb + 2u;
            port_len = after - 1u;
        }
    } else {
        const char *colon = NULL;
        for (size_t i = auth_len; i > 0; --i) {
            if (auth[i - 1u] == ':') { colon = auth + i - 1u; break; }
        }
        host_len = colon ? (size_t)(colon - auth) : auth_len;
        if (colon) {
            port_p = colon + 1u;
            port_len = auth_len - host_len - 1u;
        }
    }
    size_t port_num = 0;
    if (host_len == 0 || port_len == 0 || port_len > 5u
        || !mg_net_parse_usize(port_p, port_len, &port_num) || port_num > 65535u) {
        return "invalid url";
    }
    char *req = NULL;
    size_t req_len = 0, req_cap = 0;
    bool built = mg_net_buf_append(&req, &req_len, &req_cap, mp, mlen)
        && mg_net_buf_append(&req, &req_len, &req_cap, " ", 1u)
        && (!prepend_slash || mg_net_buf_append(&req, &req_len, &req_cap, "/", 1u))
        && mg_net_buf_append(&req, &req_len, &req_cap, path, path_len)
        && mg_net_buf_append(&req, &req_len, &req_cap, " HTTP/1.1\r\n", 11u);
    if (built && !has_host) {
        built = mg_net_buf_append(&req, &req_len, &req_cap, "Host: ", 6u)
            && mg_net_buf_append(&req, &req_len, &req_cap, auth, auth_len)
            && mg_net_buf_append(&req, &req_len, &req_cap, "\r\n", 2u);
    }
    for (int64_t i = 0; built && i < hcount; ++i) {
        built = mg_net_buf_append(&req, &req_len, &req_cap, mg_str_ptr(&hkeys[i]), (size_t)mg_str_len(hkeys[i]))
            && mg_net_buf_append(&req, &req_len, &req_cap, ": ", 2u)
            && mg_net_buf_append(&req, &req_len, &req_cap, mg_str_ptr(&hvals[i]), (size_t)mg_str_len(hvals[i]))
            && mg_net_buf_append(&req, &req_len, &req_cap, "\r\n", 2u);
    }
    if (built && streaming && !has_ae) {
        built = mg_net_buf_append(&req, &req_len, &req_cap, "Accept-Encoding: identity\r\n", 27u);
    }
    bool sends_len = blen > 0
        || mg_net_ieq(mp, mlen, "POST", 4u)
        || mg_net_ieq(mp, mlen, "PUT", 3u)
        || mg_net_ieq(mp, mlen, "PATCH", 5u);
    if (built && !has_cl && sends_len) {
        char clb[64];
        int cln = snprintf(clb, sizeof(clb), "Content-Length: %zu\r\n", blen);
        built = cln > 0 && mg_net_buf_append(&req, &req_len, &req_cap, clb, (size_t)cln);
    }
    if (built && streaming && !has_conn) {
        const char *connection = binary ? "Connection: close\r\n" : "Connection: keep-alive\r\n";
        built = mg_net_buf_append(&req, &req_len, &req_cap, connection, strlen(connection));
    }
    if (built) {
        built = mg_net_buf_append(&req, &req_len, &req_cap, "\r\n", 2u)
            && (blen == 0 || mg_net_buf_append(&req, &req_len, &req_cap, bp, blen));
    }
    if (!built) {
        free(req);
        return "out of memory";
    }
    out->host = (char *)malloc(host_len + 1u);
    if (!out->host) {
        free(req);
        return "out of memory";
    }
    memcpy(out->host, host_p, host_len);
    out->host[host_len] = '\0';
    memcpy(out->port, port_p, port_len);
    out->port[port_len] = '\0';
    out->port_number = port_num;
    out->https = is_https;
    out->request = req;
    out->length = req_len;
    out->allow_reuse = allow_reuse;
    out->connection_close = req_conn_close;
    return NULL;
}

static bool mg_net_http_request_full_impl(
    mg_context *ctx,
    mg_str method,
    mg_str url,
    const mg_str *hkeys,
    const mg_str *hvals,
    int64_t hcount,
    const char *bp,
    size_t blen,
    int64_t timeout_ms,
    int64_t *out_status,
    mg_str **out_rkeys,
    mg_str **out_rvals,
    int64_t *out_rcount,
    mg_str *out_body,
    uint8_t **out_bytes,
    int64_t *out_len,
    mg_str *out_err
) {
    *out_rkeys = NULL;
    *out_rvals = NULL;
    *out_rcount = 0;
    bool binary = out_bytes != NULL;
    if (binary) {
        *out_bytes = NULL;
        *out_len = 0;
    }

    const char *cancelled = mg_context_error(ctx);
    if (cancelled) { *out_err = mg_str_from_cstr(cancelled); return false; }
    int64_t effective_ms = timeout_ms > 0 ? timeout_ms : MG_NET_DEFAULT_HTTP_TIMEOUT_MS;
    int64_t remaining = mg_context_remaining(ctx);
    int64_t deadline_ms = mg_net_after_ms(remaining >= 0 && remaining < INT64_MAX ? remaining + 1 : remaining < 0 ? effective_ms : remaining);

    const char *mp = mg_str_ptr(&method);
    size_t mlen = (size_t)mg_str_len(method);
    mg_http_outbound request;
    const char *build_error = mg_http_build_request(method, url, hkeys, hvals, hcount, bp, blen, binary, false, &request);
    if (build_error) {
        *out_err = mg_str_from_cstr(build_error);
        return false;
    }
    char *key = NULL;
    if (request.allow_reuse) {
        size_t host_len = strlen(request.host);
        key = (char *)malloc(host_len + 40u);
        if (!key) mg_panic("out of memory");
        (void)snprintf(key, host_len + 40u, "buffered:%s:[%s]:%zu", request.https ? "https" : "http", request.host, request.port_number);
        for (char *c = key; *c; ++c) *c = mg_net_lower(*c);
    }
    bool is_head = mg_net_ieq(mp, mlen, "HEAD", 4u);
    bool retry_eof = blen == 0 && (is_head || mg_net_ieq(mp, mlen, "GET", 3u) || mg_net_ieq(mp, mlen, "OPTIONS", 7u));
    char *raw = NULL;
    size_t raw_len = 0;
    mg_ka_conn *connection = NULL;
    const char *exchange_error = mg_http_buffered_exchange(ctx, request.host, request.port, key, request.https,
        request.request, request.length, deadline_ms, is_head, retry_eof, !binary || blen == 0,
        &raw, &raw_len, &connection);
    free(key);
    free(request.host);
    free(request.request);
    if (exchange_error || !raw_len) {
        mg_ka_conn_destroy(connection);
        free(raw);
        *out_err = mg_str_from_cstr(exchange_error ? exchange_error : "invalid http response");
        return false;
    }

    size_t offset = 0;
    size_t interim_count = 0;
    const char *hdr_base = NULL;
    const char *hend = NULL;
    const char *line_end = NULL;
    size_t hlen = 0;
    size_t status = 0;
    for (;;) {
        hdr_base = raw + offset;
        size_t rem_len = raw_len - offset;
        hend = mg_net_find_mem(hdr_base, rem_len, "\r\n\r\n", 4u);
        if (!hend) {
            free(raw); mg_ka_conn_destroy(connection);
            *out_err = mg_str_from_static("invalid http response", 21);
            return false;
        }
        hlen = (size_t)(hend - hdr_base);
        if (!mg_valid_utf8(hdr_base, hlen)) {
            free(raw); mg_ka_conn_destroy(connection);
            *out_err = mg_str_from_static("invalid UTF-8", 13);
            return false;
        }
        line_end = mg_net_find_mem(hdr_base, hlen, "\r\n", 2u);
        size_t sl_len = line_end ? (size_t)(line_end - hdr_base) : hlen;
        if (sl_len < 12u || memcmp(hdr_base, "HTTP/1.", 7u) != 0) {
            free(raw); mg_ka_conn_destroy(connection);
            *out_err = mg_str_from_static("invalid http response", 21);
            return false;
        }
        const char *sp1 = (const char *)memchr(hdr_base, ' ', sl_len);
        if (!sp1) {
            free(raw); mg_ka_conn_destroy(connection);
            *out_err = mg_str_from_static("invalid http response", 21);
            return false;
        }
        const char *st_start = sp1 + 1u;
        size_t st_rem = sl_len - (size_t)(st_start - hdr_base);
        const char *sp2 = (const char *)memchr(st_start, ' ', st_rem);
        size_t st_len = sp2 ? (size_t)(sp2 - st_start) : st_rem;
        status = 0;
        if (!mg_net_parse_usize(st_start, st_len, &status)) {
            free(raw); mg_ka_conn_destroy(connection);
            *out_err = mg_str_from_static("invalid http response", 21);
            return false;
        }
        if (status >= 100u && status < 200u && status != 101u) {
            interim_count++;
            if (interim_count > 16u) {
                free(raw); mg_ka_conn_destroy(connection);
                *out_err = mg_str_from_static("too many interim responses", 26);
                return false;
            }
            offset = (size_t)(hend - raw) + 4u;
            continue;
        }
        break;
    }

    bool chunked = false;
    bool has_cl_resp = false;
    size_t cl = 0;
    mg_str *rkeys = NULL, *rvals = NULL;
    size_t rcnt = 0, rcap_h = 0;
    if (line_end) {
        const char *cur = line_end + 2u;
        const char *limit = hdr_base + hlen;
        while (cur < limit) {
            const char *nl = mg_net_find_mem(cur, (size_t)(limit - cur), "\r\n", 2u);
            size_t llen = nl ? (size_t)(nl - cur) : (size_t)(limit - cur);
            const char *col = (const char *)memchr(cur, ':', llen);
            if (col) {
                const char *ks = cur, *ke = col;
                while (ks < ke && (*ks == ' ' || *ks == '\t')) ks++;
                while (ke > ks && (ke[-1] == ' ' || ke[-1] == '\t')) ke--;
                const char *vs = col + 1u, *ve = cur + llen;
                while (vs < ve && (*vs == ' ' || *vs == '\t')) vs++;
                while (ve > vs && (ve[-1] == ' ' || ve[-1] == '\t')) ve--;
                size_t kl = (size_t)(ke - ks);
                size_t vl = (size_t)(ve - vs);
                if (mg_net_ieq(ks, kl, "transfer-encoding", 17u) && mg_net_icontains(vs, vl, "chunked", 7u)) {
                    chunked = true;
                } else if (mg_net_ieq(ks, kl, "content-length", 14u)) {
                    size_t cv = 0;
                    if (!mg_net_parse_usize(vs, vl, &cv) || (has_cl_resp && cv != cl)) {
                        for (size_t i = 0; i < rcnt; ++i) { mg_release_str(rkeys[i]); mg_release_str(rvals[i]); }
                        free(rkeys); free(rvals); free(raw); mg_ka_conn_destroy(connection);
                        *out_err = mg_str_from_static("invalid http response", 21);
                        return false;
                    }
                    has_cl_resp = true;
                    cl = cv;
                }
                if (rcnt == rcap_h) {
                    size_t ncap = rcap_h ? rcap_h * 2u : 8u;
                    mg_str *nk = (mg_str *)realloc(rkeys, ncap * sizeof(mg_str));
                    mg_str *nv = (mg_str *)realloc(rvals, ncap * sizeof(mg_str));
                    if (!nk || !nv) {
                        if (nk) rkeys = nk;
                        if (nv) rvals = nv;
                        for (size_t i = 0; i < rcnt; ++i) { mg_release_str(rkeys[i]); mg_release_str(rvals[i]); }
                        free(rkeys); free(rvals); free(raw); mg_ka_conn_destroy(connection);
                        *out_err = mg_str_from_static("out of memory", 13);
                        return false;
                    }
                    rkeys = nk;
                    rvals = nv;
                    rcap_h = ncap;
                }
                char *klbuf = (char *)malloc(kl + 1u);
                if (__builtin_expect(!klbuf, 0)) mg_panic("out of memory");
                for (size_t i = 0; i < kl; ++i) klbuf[i] = mg_net_lower(ks[i]);
                klbuf[kl] = '\0';
                rkeys[rcnt] = mg_str_from_bytes(klbuf, (int64_t)kl);
                free(klbuf);
                rvals[rcnt] = mg_str_from_bytes(vs, (int64_t)vl);
                rcnt++;
            }
            if (!nl) break;
            cur = nl + 2u;
        }
    }

    const char *raw_body = hend + 4u;
    size_t raw_body_len = raw_len - (size_t)(raw_body - raw);
    char *decoded = NULL;
    const char *final_body = raw_body;
    size_t final_len = raw_body_len;
    bool no_body = mg_net_ieq(mp, mlen, "HEAD", 4u)
        || status == 204u
        || status == 304u
        || (status >= 100u && status < 200u);
    if (no_body) {
        final_body = "";
        final_len = 0;
    } else if (chunked) {
        if (!mg_net_decode_chunked(raw_body, raw_body_len, &decoded, &final_len)) {
            for (size_t i = 0; i < rcnt; ++i) { mg_release_str(rkeys[i]); mg_release_str(rvals[i]); }
            free(rkeys); free(rvals); free(raw); mg_ka_conn_destroy(connection);
            *out_err = mg_str_from_static("invalid chunked response", 24);
            return false;
        }
        final_body = decoded ? decoded : "";
    } else if (has_cl_resp) {
        if (raw_body_len < cl) {
            for (size_t i = 0; i < rcnt; ++i) { mg_release_str(rkeys[i]); mg_release_str(rvals[i]); }
            free(rkeys); free(rvals); free(raw); mg_ka_conn_destroy(connection);
            *out_err = mg_str_from_static("truncated http response", 23);
            return false;
        }
        final_len = cl;
    }

    const char *error = mg_context_error(ctx);
    if (!error && !binary && !mg_valid_utf8(final_body, final_len)) error = "invalid UTF-8";
    if (error) {
        for (size_t i = 0; i < rcnt; ++i) { mg_release_str(rkeys[i]); mg_release_str(rvals[i]); }
        free(rkeys); free(rvals); free(decoded); free(raw); mg_ka_conn_destroy(connection);
        *out_err = mg_str_from_cstr(error);
        return false;
    }
    *out_status = (int64_t)status;
    *out_rkeys = rkeys;
    *out_rvals = rvals;
    *out_rcount = (int64_t)rcnt;
    bool reusable = false;
    if (request.allow_reuse && !mg_context_error(ctx)) {
        (void)mg_net_http_buffered_complete(raw, raw_len, is_head, &reusable);
        reusable = reusable && mg_ka_buffered_clean(connection) && !mg_context_error(ctx);
    }
    if (binary) {
        if (decoded) {
            *out_bytes = (uint8_t *)decoded;
            decoded = NULL;
        } else if (final_len > 0) {
            memmove(raw, final_body, final_len);
            *out_bytes = (uint8_t *)raw;
        }
        *out_len = (int64_t)final_len;
    } else {
        *out_body = mg_str_from_bytes(final_body, (int64_t)final_len);
    }
    mg_ka_release(connection, reusable, mg_net_mono_ms());
    free(decoded);
    if (!binary || *out_bytes != (uint8_t *)raw) free(raw);
    return true;
}

MG_API bool mg_net_http_request_full(
    mg_str method,
    mg_str url,
    const mg_str *hkeys,
    const mg_str *hvals,
    int64_t hcount,
    mg_str body,
    int64_t timeout_ms,
    int64_t *out_status,
    mg_str **out_rkeys,
    mg_str **out_rvals,
    int64_t *out_rcount,
    mg_str *out_body,
    mg_str *out_err
) {
    int64_t t0_us = mg_net_mono_us();
    bool ok = mg_net_http_request_full_impl(
        NULL, method, url, hkeys, hvals, hcount, mg_str_ptr(&body), (size_t)mg_str_len(body), timeout_ms,
        out_status, out_rkeys, out_rvals, out_rcount, out_body, NULL, NULL, out_err
    );
#if defined(MG_TELEMETRY_ENABLED)
    {
        int64_t elapsed_us = mg_net_mono_us() - t0_us;
        uint64_t lat_us = (uint64_t)(elapsed_us > 0 ? elapsed_us : 1);
        mg_rt_record_net_req(lat_us);
    }
#else
    (void)t0_us;
#endif
    return ok;
}

MG_API bool mg_net_http_request_ctx(
    mg_context *ctx, mg_str method, mg_str url, const mg_str *keys, const mg_str *vals,
    int64_t count, mg_str body, int64_t timeout, int64_t *status, mg_str **out_keys,
    mg_str **out_vals, int64_t *out_count, mg_str *result, mg_str *failure
) {
    bool ok = mg_net_http_request_full_impl(ctx, method, url, keys, vals, count,
        mg_str_ptr(&body), (size_t)mg_str_len(body), timeout,
        status, out_keys, out_vals, out_count, result, NULL, NULL, failure);
    if (!ok) {
        const char *error = mg_context_error(ctx);
        if (error) {
            mg_release_str(*failure);
            *failure = mg_str_from_cstr(error);
        }
    }
    return ok;
}

MG_API bool mg_net_http_request_ctx_bytes(
    mg_context *ctx, mg_str method, mg_str url, const mg_str *keys, const mg_str *vals,
    int64_t count, const uint8_t *body, int64_t len, int64_t timeout, int64_t *status,
    mg_str **out_keys, mg_str **out_vals, int64_t *out_count, uint8_t **result, int64_t *result_len,
    mg_str *failure
) {
    bool ok = mg_net_http_request_full_impl(ctx, method, url, keys, vals, count,
        (const char *)body, (size_t)len, timeout, status, out_keys, out_vals, out_count,
        NULL, result, result_len, failure);
    if (!ok) {
        const char *error = mg_context_error(ctx);
        if (error) {
            mg_release_str(*failure);
            *failure = mg_str_from_cstr(error);
        }
    }
    return ok;
}

static bool mg_net_http_simple(
    const char *method,
    mg_str url,
    bool has_ct,
    mg_str ct,
    mg_str body,
    mg_str *out_ok,
    mg_str *out_err
) {
    mg_str hk[1];
    mg_str hv[1];
    int64_t hcount = 0;
    if (has_ct) {
        hk[0] = mg_str_from_static("Content-Type", 12);
        hv[0] = ct;
        hcount = 1;
    }
    int64_t status = 0;
    mg_str *rkeys = NULL, *rvals = NULL;
    int64_t rcount = 0;
    mg_str rbody = mg_str_from_static("", 0);
    bool ok = mg_net_http_request_full(
        mg_str_from_cstr(method), url, hk, hv, hcount, body, MG_NET_DEFAULT_HTTP_TIMEOUT_MS,
        &status, &rkeys, &rvals, &rcount, &rbody, out_err
    );
    (void)ok;
    for (int64_t i = 0; i < rcount; ++i) {
        mg_release_str(rkeys[i]);
        mg_release_str(rvals[i]);
    }
    free(rkeys);
    free(rvals);
    if (!ok) return false;
    if (status < 200 || status >= 300) {
        mg_release_str(rbody);
        char ebuf[32];
        int en = snprintf(ebuf, sizeof(ebuf), "http %lld", (long long)status);
        *out_err = mg_str_from_bytes(ebuf, (int64_t)(en > 0 ? en : 0));
        return false;
    }
    *out_ok = rbody;
    return true;
}

MG_API bool mg_net_http_get(mg_str url, mg_str *out_ok, mg_str *out_err) {
    return mg_net_http_simple("GET", url, false, mg_str_from_static("", 0), mg_str_from_static("", 0), out_ok, out_err);
}

MG_API bool mg_net_http_post(mg_str url, mg_str ct, mg_str body, mg_str *out_ok, mg_str *out_err) {
    return mg_net_http_simple("POST", url, true, ct, body, out_ok, out_err);
}

#define MG_HTTP_CLIENT_DEFAULT_READ_BYTES 16384u
#define MG_HTTP_CLIENT_MAX_READ_BYTES (1024u * 1024u)

typedef enum mg_http_framing {
    MG_HTTP_FRAME_EOF = 0,
    MG_HTTP_FRAME_CONTENT_LENGTH = 1,
    MG_HTTP_FRAME_CHUNKED = 2,
    MG_HTTP_FRAME_NONE = 3
} mg_http_framing;

typedef enum mg_chunk_state {
    MG_CHUNK_SIZE_LINE = 0,
    MG_CHUNK_DATA = 1,
    MG_CHUNK_DATA_CRLF = 2,
    MG_CHUNK_TRAILERS = 3,
    MG_CHUNK_DONE = 4
} mg_chunk_state;

typedef enum mg_stream_io_res {
    MG_IO_OK = 0,
    MG_IO_EOF = 1,
    MG_IO_TIMEOUT = 2,
    MG_IO_ERR = 3
} mg_stream_io_res;

typedef struct mg_http_client_stream {
    int fd;
    void *ssl;
    char *ka_key;
    bool keep_alive;
    bool closed;
    mg_http_framing framing;
    size_t remaining;
    mg_chunk_state chunk_state;
    size_t chunk_rem;
    bool eof;
    uint8_t *raw;
    size_t raw_pos;
    size_t raw_len;
    size_t raw_cap;
    mg_net_mu_t io_mu;
} mg_http_client_stream;

typedef struct mg_http_client_slot {
    uint32_t gen;
    uint32_t refs;
    bool active;
    bool free_listed;
    size_t next_free;
    mg_http_client_stream *stream;
} mg_http_client_slot;

static mg_http_client_slot *mg_client_slots = NULL;
static size_t mg_client_slot_cap = 0;
static size_t mg_client_free_head = SIZE_MAX;

static void mg_http_client_slot_push_free_locked(size_t idx) {
    if (idx >= mg_client_slot_cap) return;
    mg_http_client_slot *s = &mg_client_slots[idx];
    if (s->free_listed || s->active || s->refs != 0u || s->stream || s->gen >= 0x20000000u) return;
    s->next_free = mg_client_free_head;
    s->free_listed = true;
    mg_client_free_head = idx;
}

static void mg_http_client_stream_free(mg_http_client_stream *st) {
    if (!st) return;
    if (!mg_net_shutting_down && st->keep_alive && st->eof && st->raw_pos == st->raw_len && st->fd >= 0 && st->ka_key) {
        mg_ka_conn *kc = (mg_ka_conn *)calloc(1u, sizeof(mg_ka_conn));
        if (kc) {
            kc->key = st->ka_key;
            kc->fd = st->fd;
            kc->ssl = st->ssl;
            kc->in_use = true;
            st->ka_key = NULL;
            st->fd = -1;
            st->ssl = NULL;
            mg_ka_release(kc, true, mg_net_mono_ms());
        }
    }
    free(st->ka_key);
    st->ka_key = NULL;
    if (st->ssl) {
        (void)mg_ssl_tbl.ssl_shutdown(st->ssl);
        mg_ssl_tbl.ssl_free(st->ssl);
        st->ssl = NULL;
    }
    if (st->fd >= 0) {
        (void)shutdown(st->fd, SHUT_RDWR);
        mg_net_close_fd(st->fd);
        st->fd = -1;
    }
    free(st->raw);
    MG_NET_MU_DESTROY(&st->io_mu);
    free(st);
}

static void mg_http_client_stream_destroy(void *raw) {
    mg_http_client_stream_free((mg_http_client_stream *)raw);
}

static int64_t mg_http_client_insert(mg_http_client_stream *st) {
    mg_net_lock();
    size_t chosen = SIZE_MAX;
    while (mg_client_free_head != SIZE_MAX) {
        size_t idx = mg_client_free_head;
        mg_http_client_slot *s = &mg_client_slots[idx];
        mg_client_free_head = s->next_free;
        s->next_free = SIZE_MAX;
        s->free_listed = false;
        if (!s->active && s->refs == 0u && !s->stream) {
            chosen = idx;
            break;
        }
    }
    if (chosen == SIZE_MAX) {
        size_t ncap = mg_client_slot_cap ? mg_client_slot_cap * 2u : 16u;
        if (ncap <= mg_client_slot_cap) {
            mg_net_unlock();
            return -1;
        }
        mg_http_client_slot *next = (mg_http_client_slot *)realloc(mg_client_slots, ncap * sizeof(mg_http_client_slot));
        if (!next) {
            mg_net_unlock();
            return -1;
        }
        memset(next + mg_client_slot_cap, 0, (ncap - mg_client_slot_cap) * sizeof(mg_http_client_slot));
        for (size_t i = mg_client_slot_cap; i < ncap; ++i) next[i].next_free = SIZE_MAX;
        mg_client_slots = next;
        chosen = mg_client_slot_cap;
        size_t old_cap = mg_client_slot_cap;
        mg_client_slot_cap = ncap;
        for (size_t i = ncap; i > old_cap + 1u; --i) {
            mg_http_client_slot_push_free_locked(i - 1u);
        }
    }
    mg_client_slots[chosen].free_listed = false;
    mg_client_slots[chosen].next_free = SIZE_MAX;
    if (mg_client_slots[chosen].gen == 0u) mg_client_slots[chosen].gen = 1u;
    mg_client_slots[chosen].active = true;
    mg_client_slots[chosen].refs = 0u;
    mg_client_slots[chosen].stream = st;
    int64_t handle = ((int64_t)mg_client_slots[chosen].gen << 32) | (int64_t)(chosen + 1u);
    mg_net_unlock();
    return handle;
}

static mg_http_client_stream *mg_http_client_acquire(int64_t handle, size_t *out_idx) {
    if (handle <= 0) return NULL;
    uint32_t low = (uint32_t)((uint64_t)handle & UINT64_C(0xffffffff));
    uint32_t gen = (uint32_t)((uint64_t)handle >> 32);
    if (low == 0u || gen == 0u) return NULL;
    size_t idx = (size_t)(low - 1u);
    mg_http_client_stream *st = NULL;
    mg_net_lock();
    if (idx < mg_client_slot_cap && mg_client_slots[idx].active && mg_client_slots[idx].gen == gen && mg_client_slots[idx].stream) {
        mg_client_slots[idx].refs++;
        st = mg_client_slots[idx].stream;
        *out_idx = idx;
    }
    mg_net_unlock();
    return st;
}

static void mg_http_client_release(size_t idx) {
    mg_http_client_stream *to_free = NULL;
    mg_net_lock();
    if (idx < mg_client_slot_cap && mg_client_slots[idx].refs > 0u) {
        mg_client_slots[idx].refs--;
        if (!mg_client_slots[idx].active && mg_client_slots[idx].refs == 0u && mg_client_slots[idx].stream) {
            to_free = mg_client_slots[idx].stream;
            mg_client_slots[idx].stream = NULL;
        }
        mg_http_client_slot_push_free_locked(idx);
    }
    mg_net_unlock();
    if (to_free) mg_http_client_stream_free(to_free);
}

MG_API void mg_net_http_client_close(int64_t handle) {
    if (handle <= 0) return;
    uint32_t low = (uint32_t)((uint64_t)handle & UINT64_C(0xffffffff));
    uint32_t gen = (uint32_t)((uint64_t)handle >> 32);
    if (low == 0u || gen == 0u) return;
    size_t idx = (size_t)(low - 1u);
    mg_http_client_stream *to_free = NULL;
    mg_net_lock();
    if (idx < mg_client_slot_cap && mg_client_slots[idx].active && mg_client_slots[idx].gen == gen) {
        mg_client_slots[idx].active = false;
        mg_client_slots[idx].gen++;
        if (mg_client_slots[idx].stream) {
            __atomic_store_n(&mg_client_slots[idx].stream->closed, true, __ATOMIC_RELEASE);
            if (mg_client_slots[idx].refs == 0u) {
                to_free = mg_client_slots[idx].stream;
                mg_client_slots[idx].stream = NULL;
            }
        }
        mg_http_client_slot_push_free_locked(idx);
    }
    mg_net_unlock();
    if (to_free) mg_http_client_stream_free(to_free);
}

static bool mg_net_set_nonblock(int fd, bool nb) {
    int flags = fcntl(fd, F_GETFL, 0);
    if (flags < 0) return false;
    int next = nb ? (flags | O_NONBLOCK) : (flags & ~O_NONBLOCK);
    return fcntl(fd, F_SETFL, next) == 0;
}

static int mg_net_poll_fd(int fd, short events, int64_t deadline_ms) {
    for (;;) {
        int64_t rem = deadline_ms - mg_net_mono_ms();
        if (rem <= 0) return 0;
        int wait_ms = rem > 60000 ? 60000 : (int)rem;
#if defined(MG_NET_FIBER)
        if (mg_in_fiber()) {
            bool ok = mg_await_fd(fd, (events & POLLOUT) != 0, (int64_t)wait_ms);
            if (ok) return 1;
            if (mg_net_mono_ms() >= deadline_ms) return 0;
            continue;
        }
#endif
        struct pollfd pfd;
        pfd.fd = fd;
        pfd.events = events;
        pfd.revents = 0;
        int pr = poll(&pfd, 1u, wait_ms);
        if (pr < 0) {
            if (errno == EINTR) continue;
            return -1;
        }
        if (pr == 0) {
            if (mg_net_mono_ms() >= deadline_ms) return 0;
            continue;
        }
        return 1;
    }
}

static const char *mg_http_stream_tls_handshake(void *ssl, int fd, int64_t deadline_ms) {
    for (;;) {
        int cr = mg_ssl_tbl.ssl_connect(ssl);
        if (cr == 1) return NULL;
        int err = mg_ssl_tbl.ssl_get_error(ssl, cr);
        if (err == 2 || err == 3) {
            int pr = mg_net_poll_fd(fd, err == 2 ? POLLIN : POLLOUT, deadline_ms);
            if (pr == 0) return "timeout";
            if (pr < 0) return "tls handshake failed";
            continue;
        }
        if (err == 5 && (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK)) {
            int pr = mg_net_poll_fd(fd, POLLIN, deadline_ms);
            if (pr == 0) return "timeout";
            if (pr < 0) return "tls handshake failed";
            continue;
        }
        if (mg_net_mono_ms() >= deadline_ms) return "timeout";
        return "tls handshake failed";
    }
}

static const char *mg_http_stream_write_all(int fd, void *ssl, const char *buf, size_t len, int64_t deadline_ms) {
    size_t sent = 0;
    while (sent < len) {
        if (ssl) {
            size_t rem = len - sent;
            int chunk = rem > 16384u ? 16384 : (int)rem;
            int w = mg_ssl_tbl.ssl_write(ssl, buf + sent, chunk);
            if (w > 0) {
                sent += (size_t)w;
                continue;
            }
            int err = mg_ssl_tbl.ssl_get_error(ssl, w);
            if (err == 2 || err == 3) {
                int pr = mg_net_poll_fd(fd, err == 2 ? POLLIN : POLLOUT, deadline_ms);
                if (pr == 0) return "timeout";
                if (pr < 0) return "write failed";
                continue;
            }
            if (err == 5 && (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK)) {
                int pr = mg_net_poll_fd(fd, POLLOUT, deadline_ms);
                if (pr == 0) return "timeout";
                if (pr < 0) return "write failed";
                continue;
            }
            if (mg_net_mono_ms() >= deadline_ms) return "timeout";
            return "write failed";
        } else {
            ssize_t n = write(fd, buf + sent, len - sent);
            if (n > 0) {
                sent += (size_t)n;
                continue;
            }
            if (n < 0 && errno == EINTR) continue;
            if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
                int pr = mg_net_poll_fd(fd, POLLOUT, deadline_ms);
                if (pr == 0) return "timeout";
                if (pr < 0) return "write failed";
                continue;
            }
            return "write failed";
        }
    }
    return NULL;
}

static mg_stream_io_res mg_http_stream_read_some(
    int fd,
    void *ssl,
    uint8_t *buf,
    size_t cap,
    int64_t deadline_ms,
    size_t *out_n
) {
    *out_n = 0;
    if (ssl) {
        for (;;) {
            bool has_pending = mg_ssl_tbl.ssl_pending && mg_ssl_tbl.ssl_pending(ssl) > 0;
            int r = mg_ssl_tbl.ssl_read(ssl, buf, (int)cap);
            if (r > 0) {
                *out_n = (size_t)r;
                return MG_IO_OK;
            }
            int err = mg_ssl_tbl.ssl_get_error(ssl, r);
            if (err == 6) return MG_IO_EOF;
            if (err == 2 || err == 3) {
                if (has_pending && err == 2) continue;
                int pr = mg_net_poll_fd(fd, err == 2 ? POLLIN : POLLOUT, deadline_ms);
                if (pr == 0) return MG_IO_TIMEOUT;
                if (pr < 0) return MG_IO_ERR;
                continue;
            }
            if (err == 5) {
                if (r == 0) return MG_IO_EOF;
                if (errno == EINTR) continue;
                if (errno == EAGAIN || errno == EWOULDBLOCK) {
                    int pr = mg_net_poll_fd(fd, POLLIN, deadline_ms);
                    if (pr == 0) return MG_IO_TIMEOUT;
                    if (pr < 0) return MG_IO_ERR;
                    continue;
                }
                return MG_IO_ERR;
            }
            return MG_IO_ERR;
        }
    } else {
        for (;;) {
            ssize_t n = read(fd, buf, cap);
            if (n > 0) {
                *out_n = (size_t)n;
                return MG_IO_OK;
            }
            if (n == 0) return MG_IO_EOF;
            if (errno == EINTR) continue;
            if (errno == EAGAIN || errno == EWOULDBLOCK) {
                int pr = mg_net_poll_fd(fd, POLLIN, deadline_ms);
                if (pr == 0) return MG_IO_TIMEOUT;
                if (pr < 0) return MG_IO_ERR;
                continue;
            }
            return MG_IO_ERR;
        }
    }
}

static bool mg_http_stream_u8_append(uint8_t **buf, size_t *len, size_t *cap, const uint8_t *src, size_t n) {
    if (n == 0) return true;
    if (*len + n > *cap) {
        size_t ncap = *cap ? *cap : 4096u;
        while (ncap < *len + n) ncap *= 2u;
        uint8_t *next = (uint8_t *)realloc(*buf, ncap);
        if (!next) return false;
        *buf = next;
        *cap = ncap;
    }
    memcpy(*buf + *len, src, n);
    *len += n;
    return true;
}

static mg_stream_io_res mg_http_stream_fill_raw(mg_http_client_stream *st, int64_t deadline_ms) {
    if (st->raw_pos == st->raw_len) {
        st->raw_pos = 0;
        st->raw_len = 0;
    } else if (st->raw_pos > 0 && (st->raw_pos >= 4096u || st->raw_len + 4096u > st->raw_cap)) {
        size_t avail = st->raw_len - st->raw_pos;
        memmove(st->raw, st->raw + st->raw_pos, avail);
        st->raw_pos = 0;
        st->raw_len = avail;
    }
    uint8_t tmp[4096];
    size_t got = 0;
    mg_stream_io_res res = mg_http_stream_read_some(st->fd, st->ssl, tmp, sizeof(tmp), deadline_ms, &got);
    if (res != MG_IO_OK) return res;
    if (!mg_http_stream_u8_append(&st->raw, &st->raw_len, &st->raw_cap, tmp, got)) return MG_IO_ERR;
    return MG_IO_OK;
}

static bool mg_net_http_client_open_impl(
    mg_str method,
    mg_str url,
    const mg_str *hkeys,
    const mg_str *hvals,
    int64_t hcount,
    const char *body,
    size_t blen,
    bool binary,
    int64_t timeout_ms,
    int64_t *out_handle,
    int64_t *out_status,
    mg_str **out_rkeys,
    mg_str **out_rvals,
    int64_t *out_rcount,
    mg_str *out_err
) {
    *out_handle = 0;
    *out_status = 0;
    *out_rkeys = NULL;
    *out_rvals = NULL;
    *out_rcount = 0;

    int64_t effective_ms = timeout_ms > 0 ? timeout_ms : MG_NET_DEFAULT_HTTP_TIMEOUT_MS;
    int64_t deadline_ms = mg_net_after_ms(effective_ms);
    int64_t t0_us = mg_net_mono_us();

    const char *mp = mg_str_ptr(&method);
    size_t mlen = (size_t)mg_str_len(method);
    mg_http_outbound request;
    const char *build_error = mg_http_build_request(method, url, hkeys, hvals, hcount, body, blen, binary, true, &request);
    if (build_error) {
        *out_err = mg_str_from_cstr(build_error);
        return false;
    }
    char *req = request.request;
    size_t req_len = request.length;
    char *host_z = request.host;
    bool is_https = request.https;
    char *ka_key = NULL;
    if (!binary) {
        size_t key_len = strlen(host_z) + strlen(request.port) + 10u;
        ka_key = (char *)malloc(key_len);
        if (!ka_key) mg_panic("out of memory");
        (void)snprintf(ka_key, key_len, "%s://%s:%s", is_https ? "https" : "http", host_z, request.port);
    }
    bool req_conn_close = request.connection_close;

    bool method_idempotent = mg_net_ieq(mp, mlen, "GET", 3u)
        || mg_net_ieq(mp, mlen, "HEAD", 4u)
        || mg_net_ieq(mp, mlen, "OPTIONS", 7u)
        || mg_net_ieq(mp, mlen, "PUT", 3u)
        || mg_net_ieq(mp, mlen, "DELETE", 6u);
    int fd = -1;
    void *ssl = NULL;
    uint8_t *raw = NULL;
    size_t raw_len = 0, raw_cap = 0;
    const char *hend = NULL;
    for (int ka_try = 0; ka_try < 2; ++ka_try) {
        bool reused = false;
        fd = -1;
        ssl = NULL;
        raw = NULL;
        raw_len = 0;
        raw_cap = 0;
        hend = NULL;
        if (ka_try == 0 && !req_conn_close) {
            mg_ka_conn *kc = mg_ka_acquire(ka_key, mg_net_mono_ms());
            while (kc && !mg_ka_peer_alive(kc->fd)) {
                mg_ka_release(kc, false, mg_net_mono_ms());
                kc = mg_ka_acquire(ka_key, mg_net_mono_ms());
            }
            if (kc) {
                fd = kc->fd;
                ssl = kc->ssl;
                kc->fd = -1;
                kc->ssl = NULL;
                mg_ka_conn_destroy(kc);
                reused = true;
            }
        }
        if (!reused) {
            struct addrinfo hints;
            memset(&hints, 0, sizeof(hints));
            hints.ai_family = AF_UNSPEC;
            hints.ai_socktype = SOCK_STREAM;
            struct addrinfo *res = NULL;
            int gai = mg_net_resolve(host_z, request.port, &hints, &res);
            if (gai != 0 || !res) {
                free(req);
                free(host_z);
                free(ka_key);
                *out_err = mg_str_from_static("dns resolution failed", 21);
                return false;
            }
            bool conn_timed_out = false;
            fd = mg_net_connect_deadline(NULL, res, deadline_ms, &conn_timed_out);
            freeaddrinfo(res);
            if (fd < 0) {
                free(req);
                free(host_z);
                free(ka_key);
                *out_err = conn_timed_out ? mg_str_from_static("timeout", 7) : mg_str_from_static("connect failed", 14);
                return false;
            }
            if (!mg_net_set_nonblock(fd, true)) {
                free(req);
                free(host_z);
                free(ka_key);
                mg_net_close_fd(fd);
                *out_err = mg_str_from_static("connect failed", 14);
                return false;
            }
            if (is_https) {
                const char *terr = NULL;
                void *ctx = mg_tls_get_shared_ctx(&terr);
                if (!ctx) {
                    free(req);
                    free(host_z);
                    free(ka_key);
                    mg_net_close_fd(fd);
                    *out_err = mg_str_from_cstr(terr);
                    return false;
                }
                ssl = mg_ssl_tbl.ssl_new(ctx);
                if (!ssl || mg_ssl_tbl.ssl_set_fd(ssl, fd) != 1) {
                    if (ssl) mg_ssl_tbl.ssl_free(ssl);
                    free(req);
                    free(host_z);
                    free(ka_key);
                    mg_net_close_fd(fd);
                    *out_err = mg_str_from_static("tls init failed", 15);
                    return false;
                }
                if (!mg_net_is_ip_literal(host_z)) (void)mg_ssl_tbl.ssl_ctrl(ssl, 55, 0L, (void *)host_z);
                const char *host_err = mg_tls_set_expect_host(ssl, host_z);
                if (host_err) {
                    mg_ssl_tbl.ssl_free(ssl);
                    free(req);
                    free(host_z);
                    free(ka_key);
                    mg_net_close_fd(fd);
                    *out_err = mg_str_from_cstr(host_err);
                    return false;
                }
                const char *herr = mg_http_stream_tls_handshake(ssl, fd, deadline_ms);
                if (herr) {
                    (void)mg_ssl_tbl.ssl_shutdown(ssl);
                    mg_ssl_tbl.ssl_free(ssl);
                    free(req);
                    free(host_z);
                    free(ka_key);
                    (void)shutdown(fd, SHUT_RDWR);
                    mg_net_close_fd(fd);
                    *out_err = mg_str_from_cstr(herr);
                    return false;
                }
            }
        }
        const char *werr = mg_http_stream_write_all(fd, ssl, req, req_len, deadline_ms);
        if (werr) {
            if (ssl) {
                (void)mg_ssl_tbl.ssl_shutdown(ssl);
                mg_ssl_tbl.ssl_free(ssl);
            }
            (void)shutdown(fd, SHUT_RDWR);
            mg_net_close_fd(fd);
            if (reused && method_idempotent) continue;
            free(req);
            free(host_z);
            free(ka_key);
            *out_err = mg_str_from_cstr(werr);
            return false;
        }
        uint8_t tmp[4096];
        bool retry_stale = false;
        for (;;) {
            hend = mg_net_find_mem((const char *)raw, raw_len, "\r\n\r\n", 4u);
            if (hend) break;
            if (raw_len >= MG_NET_MAX_HEADER_BYTES) {
                free(raw);
                free(req);
                free(host_z);
                free(ka_key);
                if (ssl) { (void)mg_ssl_tbl.ssl_shutdown(ssl); mg_ssl_tbl.ssl_free(ssl); }
                (void)shutdown(fd, SHUT_RDWR);
                mg_net_close_fd(fd);
                *out_err = mg_str_from_static("response headers too large", 26);
                return false;
            }
            size_t got = 0;
            mg_stream_io_res rres = mg_http_stream_read_some(fd, ssl, tmp, sizeof(tmp), deadline_ms, &got);
            if (rres != MG_IO_OK) {
                free(raw);
                raw = NULL;
                if (ssl) { (void)mg_ssl_tbl.ssl_shutdown(ssl); mg_ssl_tbl.ssl_free(ssl); }
                (void)shutdown(fd, SHUT_RDWR);
                mg_net_close_fd(fd);
                if (reused && method_idempotent && raw_len == 0u && rres != MG_IO_TIMEOUT) {
                    retry_stale = true;
                    break;
                }
                free(req);
                free(host_z);
                free(ka_key);
                if (rres == MG_IO_TIMEOUT) *out_err = mg_str_from_static("timeout", 7);
                else if (rres == MG_IO_EOF) *out_err = mg_str_from_static("invalid http response", 21);
                else *out_err = mg_str_from_static("read failed", 11);
                return false;
            }
            if (!mg_http_stream_u8_append(&raw, &raw_len, &raw_cap, tmp, got)) {
                free(raw);
                free(req);
                free(host_z);
                free(ka_key);
                if (ssl) { (void)mg_ssl_tbl.ssl_shutdown(ssl); mg_ssl_tbl.ssl_free(ssl); }
                (void)shutdown(fd, SHUT_RDWR);
                mg_net_close_fd(fd);
                *out_err = mg_str_from_static("out of memory", 13);
                return false;
            }
        }
        if (retry_stale) continue;
        break;
    }
    free(req);
    free(host_z);

    size_t interim_count = 0;
    size_t hlen = 0;
    const char *line_end = NULL;
    bool resp_http11 = false;
    size_t status = 0;
    for (;;) {
        hlen = (size_t)(hend - (const char *)raw);
        if (!mg_valid_utf8((const char *)raw, hlen)) {
            free(raw);
            free(ka_key);
            if (ssl) { (void)mg_ssl_tbl.ssl_shutdown(ssl); mg_ssl_tbl.ssl_free(ssl); }
            (void)shutdown(fd, SHUT_RDWR);
            mg_net_close_fd(fd);
            *out_err = mg_str_from_static("invalid UTF-8", 13);
            return false;
        }
        line_end = mg_net_find_mem((const char *)raw, hlen, "\r\n", 2u);
        size_t sl_len = line_end ? (size_t)(line_end - (const char *)raw) : hlen;
        if (sl_len < 12u || memcmp(raw, "HTTP/1.", 7u) != 0) {
            free(raw);
            free(ka_key);
            if (ssl) { (void)mg_ssl_tbl.ssl_shutdown(ssl); mg_ssl_tbl.ssl_free(ssl); }
            (void)shutdown(fd, SHUT_RDWR);
            mg_net_close_fd(fd);
            *out_err = mg_str_from_static("invalid http response", 21);
            return false;
        }
        resp_http11 = (raw[7] == '1');
        const char *sp1 = (const char *)memchr(raw, ' ', sl_len);
        if (!sp1) {
            free(raw);
            free(ka_key);
            if (ssl) { (void)mg_ssl_tbl.ssl_shutdown(ssl); mg_ssl_tbl.ssl_free(ssl); }
            (void)shutdown(fd, SHUT_RDWR);
            mg_net_close_fd(fd);
            *out_err = mg_str_from_static("invalid http response", 21);
            return false;
        }
        const char *st_start = sp1 + 1u;
        size_t st_rem = sl_len - (size_t)(st_start - (const char *)raw);
        const char *sp2 = (const char *)memchr(st_start, ' ', st_rem);
        size_t st_len = sp2 ? (size_t)(sp2 - st_start) : st_rem;
        status = 0;
        if (!mg_net_parse_usize(st_start, st_len, &status)) {
            free(raw);
            free(ka_key);
            if (ssl) { (void)mg_ssl_tbl.ssl_shutdown(ssl); mg_ssl_tbl.ssl_free(ssl); }
            (void)shutdown(fd, SHUT_RDWR);
            mg_net_close_fd(fd);
            *out_err = mg_str_from_static("invalid http response", 21);
            return false;
        }
        if (status >= 100u && status < 200u && status != 101u) {
            interim_count++;
            if (interim_count > 16u) {
                free(raw);
                free(ka_key);
                if (ssl) { (void)mg_ssl_tbl.ssl_shutdown(ssl); mg_ssl_tbl.ssl_free(ssl); }
                (void)shutdown(fd, SHUT_RDWR);
                mg_net_close_fd(fd);
                *out_err = mg_str_from_static("too many interim responses", 26);
                return false;
            }
            size_t consume = hlen + 4u;
            size_t rem = raw_len - consume;
            if (rem > 0u) memmove(raw, raw + consume, rem);
            raw_len = rem;
            uint8_t tmp[4096];
            for (;;) {
                hend = mg_net_find_mem((const char *)raw, raw_len, "\r\n\r\n", 4u);
                if (hend) break;
                if (raw_len >= MG_NET_MAX_HEADER_BYTES) {
                    free(raw);
                    free(ka_key);
                    if (ssl) { (void)mg_ssl_tbl.ssl_shutdown(ssl); mg_ssl_tbl.ssl_free(ssl); }
                    (void)shutdown(fd, SHUT_RDWR);
                    mg_net_close_fd(fd);
                    *out_err = mg_str_from_static("response headers too large", 26);
                    return false;
                }
                size_t got = 0;
                mg_stream_io_res rres = mg_http_stream_read_some(fd, ssl, tmp, sizeof(tmp), deadline_ms, &got);
                if (rres != MG_IO_OK) {
                    free(raw);
                    free(ka_key);
                    if (ssl) { (void)mg_ssl_tbl.ssl_shutdown(ssl); mg_ssl_tbl.ssl_free(ssl); }
                    (void)shutdown(fd, SHUT_RDWR);
                    mg_net_close_fd(fd);
                    if (rres == MG_IO_TIMEOUT) *out_err = mg_str_from_static("timeout", 7);
                    else if (rres == MG_IO_EOF) *out_err = mg_str_from_static("invalid http response", 21);
                    else *out_err = mg_str_from_static("read failed", 11);
                    return false;
                }
                if (!mg_http_stream_u8_append(&raw, &raw_len, &raw_cap, tmp, got)) {
                    free(raw);
                    free(ka_key);
                    if (ssl) { (void)mg_ssl_tbl.ssl_shutdown(ssl); mg_ssl_tbl.ssl_free(ssl); }
                    (void)shutdown(fd, SHUT_RDWR);
                    mg_net_close_fd(fd);
                    *out_err = mg_str_from_static("out of memory", 13);
                    return false;
                }
            }
            continue;
        }
        break;
    }

    bool chunked = false;
    bool has_cl_resp = false;
    bool resp_conn_close = false;
    bool resp_conn_ka = false;
    size_t cl = 0;
    mg_str *rkeys = NULL, *rvals = NULL;
    size_t rcnt = 0, rcap_h = 0;
    if (line_end) {
        const char *cur = line_end + 2u;
        const char *limit = (const char *)raw + hlen;
        while (cur < limit) {
            const char *nl = mg_net_find_mem(cur, (size_t)(limit - cur), "\r\n", 2u);
            size_t llen = nl ? (size_t)(nl - cur) : (size_t)(limit - cur);
            const char *col = (const char *)memchr(cur, ':', llen);
            if (col) {
                const char *ks = cur, *ke = col;
                while (ks < ke && (*ks == ' ' || *ks == '\t')) ks++;
                while (ke > ks && (ke[-1] == ' ' || ke[-1] == '\t')) ke--;
                const char *vs = col + 1u, *ve = cur + llen;
                while (vs < ve && (*vs == ' ' || *vs == '\t')) vs++;
                while (ve > vs && (ve[-1] == ' ' || ve[-1] == '\t')) ve--;
                size_t kl = (size_t)(ke - ks);
                size_t vl = (size_t)(ve - vs);
                if (mg_net_ieq(ks, kl, "transfer-encoding", 17u) && mg_net_icontains(vs, vl, "chunked", 7u)) {
                    chunked = true;
                } else if (mg_net_ieq(ks, kl, "content-length", 14u)) {
                    size_t cv = 0;
                    if (!mg_net_parse_usize(vs, vl, &cv) || (has_cl_resp && cv != cl)) {
                        for (size_t i = 0; i < rcnt; ++i) { mg_release_str(rkeys[i]); mg_release_str(rvals[i]); }
                        free(rkeys); free(rvals); free(raw); free(ka_key);
                        if (ssl) { (void)mg_ssl_tbl.ssl_shutdown(ssl); mg_ssl_tbl.ssl_free(ssl); }
                        (void)shutdown(fd, SHUT_RDWR);
                        mg_net_close_fd(fd);
                        *out_err = mg_str_from_static("invalid http response", 21);
                        return false;
                    }
                    has_cl_resp = true;
                    cl = cv;
                } else if (mg_net_ieq(ks, kl, "connection", 10u)) {
                    if (mg_net_icontains(vs, vl, "close", 5u)) resp_conn_close = true;
                    else if (mg_net_icontains(vs, vl, "keep-alive", 10u)) resp_conn_ka = true;
                }
                if (rcnt == rcap_h) {
                    size_t ncap = rcap_h ? rcap_h * 2u : 8u;
                    mg_str *nk = (mg_str *)realloc(rkeys, ncap * sizeof(mg_str));
                    mg_str *nv = (mg_str *)realloc(rvals, ncap * sizeof(mg_str));
                    if (!nk || !nv) {
                        if (nk) rkeys = nk;
                        if (nv) rvals = nv;
                        for (size_t i = 0; i < rcnt; ++i) { mg_release_str(rkeys[i]); mg_release_str(rvals[i]); }
                        free(rkeys); free(rvals); free(raw); free(ka_key);
                        if (ssl) { (void)mg_ssl_tbl.ssl_shutdown(ssl); mg_ssl_tbl.ssl_free(ssl); }
                        (void)shutdown(fd, SHUT_RDWR);
                        mg_net_close_fd(fd);
                        *out_err = mg_str_from_static("out of memory", 13);
                        return false;
                    }
                    rkeys = nk;
                    rvals = nv;
                    rcap_h = ncap;
                }
                char *klbuf = (char *)malloc(kl + 1u);
                if (__builtin_expect(!klbuf, 0)) mg_panic("out of memory");
                for (size_t i = 0; i < kl; ++i) klbuf[i] = mg_net_lower(ks[i]);
                klbuf[kl] = '\0';
                rkeys[rcnt] = mg_str_from_bytes(klbuf, (int64_t)kl);
                free(klbuf);
                rvals[rcnt] = mg_str_from_bytes(vs, (int64_t)vl);
                rcnt++;
            }
            if (!nl) break;
            cur = nl + 2u;
        }
    }

    mg_http_client_stream *st = (mg_http_client_stream *)calloc(1u, sizeof(mg_http_client_stream));
    if (!st) {
        for (size_t i = 0; i < rcnt; ++i) { mg_release_str(rkeys[i]); mg_release_str(rvals[i]); }
        free(rkeys); free(rvals); free(raw); free(ka_key);
        if (ssl) { (void)mg_ssl_tbl.ssl_shutdown(ssl); mg_ssl_tbl.ssl_free(ssl); }
        (void)shutdown(fd, SHUT_RDWR);
        mg_net_close_fd(fd);
        *out_err = mg_str_from_static("out of memory", 13);
        return false;
    }
    MG_NET_MU_INIT(&st->io_mu);
    st->fd = fd;
    st->ssl = ssl;
    st->ka_key = ka_key;
    st->raw = raw;
    st->raw_pos = hlen + 4u;
    st->raw_len = raw_len;
    st->raw_cap = raw_cap;
    if (st->raw_pos >= st->raw_len) {
        st->raw_pos = 0;
        st->raw_len = 0;
    }
    if (mg_net_ieq(mp, mlen, "HEAD", 4u) || status == 204u || status == 304u || (status >= 100u && status < 200u)) {
        st->framing = MG_HTTP_FRAME_NONE;
        st->eof = true;
        st->raw_pos = 0;
        st->raw_len = 0;
    } else if (chunked) {
        st->framing = MG_HTTP_FRAME_CHUNKED;
        st->chunk_state = MG_CHUNK_SIZE_LINE;
    } else if (has_cl_resp) {
        st->framing = MG_HTTP_FRAME_CONTENT_LENGTH;
        st->remaining = cl;
        if (cl == 0u) st->eof = true;
    } else {
        st->framing = MG_HTTP_FRAME_EOF;
    }
    st->keep_alive = !req_conn_close && !resp_conn_close && (resp_http11 || resp_conn_ka) && (st->framing != MG_HTTP_FRAME_EOF);

    int64_t handle = mg_http_client_insert(st);
    if (handle <= 0) {
        mg_http_client_stream_free(st);
        for (size_t i = 0; i < rcnt; ++i) { mg_release_str(rkeys[i]); mg_release_str(rvals[i]); }
        free(rkeys); free(rvals);
        *out_err = mg_str_from_static("out of memory", 13);
        return false;
    }

    *out_handle = handle;
    *out_status = (int64_t)status;
    *out_rkeys = rkeys;
    *out_rvals = rvals;
    *out_rcount = (int64_t)rcnt;
#if defined(MG_TELEMETRY_ENABLED)
    {
        int64_t elapsed_us = mg_net_mono_us() - t0_us;
        uint64_t lat_us = (uint64_t)(elapsed_us > 0 ? elapsed_us : 1);
        mg_rt_record_net_req(lat_us);
    }
#endif
    return true;
}

MG_API bool mg_net_http_client_open(
    mg_str method, mg_str url, const mg_str *keys, const mg_str *vals, int64_t count,
    mg_str body, int64_t timeout, int64_t *handle, int64_t *status, mg_str **reply_keys,
    mg_str **reply_vals, int64_t *reply_count, mg_str *error
) {
    return mg_net_http_client_open_impl(method, url, keys, vals, count, mg_str_ptr(&body),
        (size_t)mg_str_len(body), false, timeout, handle, status, reply_keys, reply_vals, reply_count, error);
}

MG_API bool mg_net_http_client_open_bytes(
    mg_str method, mg_str url, const mg_str *keys, const mg_str *vals, int64_t count,
    const uint8_t *body, int64_t len, int64_t timeout, int64_t *handle, int64_t *status,
    mg_str **reply_keys, mg_str **reply_vals, int64_t *reply_count, mg_str *error
) {
    return mg_net_http_client_open_impl(method, url, keys, vals, count, (const char *)body,
        (size_t)len, true, timeout, handle, status, reply_keys, reply_vals, reply_count, error);
}

MG_API const char *mg_net_http_client_read_raw(
    int64_t handle,
    int64_t max_bytes,
    int64_t timeout_ms,
    uint8_t **out_data,
    int64_t *out_len
) {
    *out_data = NULL;
    *out_len = 0;

    size_t want = max_bytes <= 0 ? MG_HTTP_CLIENT_DEFAULT_READ_BYTES : (size_t)max_bytes;
    if (want > MG_HTTP_CLIENT_MAX_READ_BYTES) want = MG_HTTP_CLIENT_MAX_READ_BYTES;
    int64_t effective_ms = timeout_ms > 0 ? timeout_ms : MG_NET_DEFAULT_HTTP_TIMEOUT_MS;
    int64_t deadline_ms = mg_net_mono_ms() + effective_ms;

    size_t slot_idx = 0;
    mg_http_client_stream *st = mg_http_client_acquire(handle, &slot_idx);
    if (!st) return "invalid stream handle";

    const char *err = NULL;
    uint8_t *out = NULL;
    size_t olen = 0, ocap = 0;

    MG_NET_MU_LOCK(&st->io_mu);
    if (__atomic_load_n(&st->closed, __ATOMIC_ACQUIRE)) {
        err = "invalid stream handle";
    } else if (st->eof || st->framing == MG_HTTP_FRAME_NONE) {
        st->eof = true;
    } else if (st->framing == MG_HTTP_FRAME_CONTENT_LENGTH) {
        if (st->remaining == 0u) {
            st->eof = true;
        } else {
            if (st->raw_pos == st->raw_len) {
                mg_stream_io_res rres = mg_http_stream_fill_raw(st, deadline_ms);
                if (rres == MG_IO_TIMEOUT) err = "timeout";
                else if (rres == MG_IO_EOF) err = "unexpected eof";
                else if (rres != MG_IO_OK) err = "read failed";
            }
            if (!err) {
                size_t avail = st->raw_len - st->raw_pos;
                size_t take = avail;
                if (take > want) take = want;
                if (take > st->remaining) take = st->remaining;
                if (take > 0u) {
                    out = (uint8_t *)malloc(take);
                    if (!out) {
                        err = "out of memory";
                    } else {
                        memcpy(out, st->raw + st->raw_pos, take);
                        st->raw_pos += take;
                        st->remaining -= take;
                        olen = take;
                        if (st->remaining == 0u) st->eof = true;
                    }
                }
            }
        }
    } else if (st->framing == MG_HTTP_FRAME_EOF) {
        if (st->raw_pos == st->raw_len) {
            mg_stream_io_res rres = mg_http_stream_fill_raw(st, deadline_ms);
            if (rres == MG_IO_TIMEOUT) err = "timeout";
            else if (rres == MG_IO_EOF) st->eof = true;
            else if (rres != MG_IO_OK) err = "read failed";
        }
        if (!err && !st->eof) {
            size_t avail = st->raw_len - st->raw_pos;
            size_t take = avail > want ? want : avail;
            if (take > 0u) {
                out = (uint8_t *)malloc(take);
                if (!out) {
                    err = "out of memory";
                } else {
                    memcpy(out, st->raw + st->raw_pos, take);
                    st->raw_pos += take;
                    olen = take;
                }
            }
        }
    } else if (st->framing == MG_HTTP_FRAME_CHUNKED) {
        for (;;) {
            if (st->chunk_state == MG_CHUNK_DONE) {
                st->eof = true;
                break;
            }
            if (st->chunk_state == MG_CHUNK_SIZE_LINE) {
                size_t avail = st->raw_len - st->raw_pos;
                const char *nl = avail >= 2u
                    ? mg_net_find_mem((const char *)(st->raw + st->raw_pos), avail, "\r\n", 2u)
                    : NULL;
                if (!nl) {
                    if (avail > 4096u) { err = "invalid chunked response"; break; }
                    if (olen > 0u) break;
                    mg_stream_io_res rres = mg_http_stream_fill_raw(st, deadline_ms);
                    if (rres == MG_IO_TIMEOUT) { err = "timeout"; break; }
                    if (rres == MG_IO_EOF) { err = "unexpected eof"; break; }
                    if (rres != MG_IO_OK) { err = "read failed"; break; }
                    continue;
                }
                const char *line = (const char *)(st->raw + st->raw_pos);
                size_t llen = (size_t)(nl - line);
                const char *semi = (const char *)memchr(line, ';', llen);
                size_t hlen = semi ? (size_t)(semi - line) : llen;
                const char *hs = line;
                while (hlen > 0u && (*hs == ' ' || *hs == '\t')) { hs++; hlen--; }
                while (hlen > 0u && (hs[hlen - 1u] == ' ' || hs[hlen - 1u] == '\t')) hlen--;
                if (hlen == 0u) { err = "invalid chunked response"; break; }
                size_t chunk_sz = 0;
                bool ok_hex = true;
                for (size_t i = 0; i < hlen; ++i) {
                    char c = hs[i];
                    size_t d = 0;
                    if (c >= '0' && c <= '9') d = (size_t)(c - '0');
                    else if (c >= 'a' && c <= 'f') d = (size_t)(c - 'a' + 10);
                    else if (c >= 'A' && c <= 'F') d = (size_t)(c - 'A' + 10);
                    else { ok_hex = false; break; }
                    if (chunk_sz > (SIZE_MAX - d) / 16u) { ok_hex = false; break; }
                    chunk_sz = chunk_sz * 16u + d;
                }
                if (!ok_hex) { err = "invalid chunked response"; break; }
                st->raw_pos += llen + 2u;
                if (chunk_sz == 0u) {
                    st->chunk_state = MG_CHUNK_TRAILERS;
                } else {
                    st->chunk_rem = chunk_sz;
                    st->chunk_state = MG_CHUNK_DATA;
                }
            } else if (st->chunk_state == MG_CHUNK_DATA) {
                if (olen >= want) break;
                size_t avail = st->raw_len - st->raw_pos;
                if (avail == 0u) {
                    if (olen > 0u) break;
                    mg_stream_io_res rres = mg_http_stream_fill_raw(st, deadline_ms);
                    if (rres == MG_IO_TIMEOUT) { err = "timeout"; break; }
                    if (rres == MG_IO_EOF) { err = "unexpected eof"; break; }
                    if (rres != MG_IO_OK) { err = "read failed"; break; }
                    continue;
                }
                size_t take = avail;
                if (take > st->chunk_rem) take = st->chunk_rem;
                if (take > want - olen) take = want - olen;
                if (!mg_http_stream_u8_append(&out, &olen, &ocap, st->raw + st->raw_pos, take)) {
                    err = "out of memory";
                    break;
                }
                st->raw_pos += take;
                st->chunk_rem -= take;
                if (st->chunk_rem == 0u) {
                    st->chunk_state = MG_CHUNK_DATA_CRLF;
                }
            } else if (st->chunk_state == MG_CHUNK_DATA_CRLF) {
                size_t avail = st->raw_len - st->raw_pos;
                if (avail < 2u) {
                    if (olen > 0u) break;
                    mg_stream_io_res rres = mg_http_stream_fill_raw(st, deadline_ms);
                    if (rres == MG_IO_TIMEOUT) { err = "timeout"; break; }
                    if (rres == MG_IO_EOF) { err = "unexpected eof"; break; }
                    if (rres != MG_IO_OK) { err = "read failed"; break; }
                    continue;
                }
                if (st->raw[st->raw_pos] != '\r' || st->raw[st->raw_pos + 1u] != '\n') {
                    err = "invalid chunked response";
                    break;
                }
                st->raw_pos += 2u;
                st->chunk_state = MG_CHUNK_SIZE_LINE;
            } else if (st->chunk_state == MG_CHUNK_TRAILERS) {
                size_t avail = st->raw_len - st->raw_pos;
                const char *nl = avail >= 2u
                    ? mg_net_find_mem((const char *)(st->raw + st->raw_pos), avail, "\r\n", 2u)
                    : NULL;
                if (!nl) {
                    if (avail > MG_NET_MAX_HEADER_BYTES) { err = "invalid chunked response"; break; }
                    if (olen > 0u) break;
                    mg_stream_io_res rres = mg_http_stream_fill_raw(st, deadline_ms);
                    if (rres == MG_IO_TIMEOUT) { err = "timeout"; break; }
                    if (rres == MG_IO_EOF) {
                        if (st->raw_len == st->raw_pos) {
                            st->chunk_state = MG_CHUNK_DONE;
                            st->eof = true;
                        } else {
                            err = "unexpected eof";
                        }
                        break;
                    }
                    if (rres != MG_IO_OK) { err = "read failed"; break; }
                    continue;
                }
                size_t llen = (size_t)(nl - (const char *)(st->raw + st->raw_pos));
                st->raw_pos += llen + 2u;
                if (llen == 0u) {
                    st->chunk_state = MG_CHUNK_DONE;
                    st->eof = true;
                    break;
                }
            }
        }
    }

    if (st->raw_pos == st->raw_len) {
        st->raw_pos = 0;
        st->raw_len = 0;
    }
    MG_NET_MU_UNLOCK(&st->io_mu);
    mg_http_client_release(slot_idx);

    if (err) {
        free(out);
        return err;
    }
    if (olen == 0u) {
        free(out);
        return NULL;
    }
    *out_data = out;
    *out_len = (int64_t)olen;
    return NULL;
}

MG_API void mg_net_cleanup(void) {
    mg_net_lock();
    mg_net_shutting_down = true;
    mg_net_pool servers = mg_http_srvs;
    mg_http_srvs = (mg_net_pool){ .tag = mg_http_srvs.tag };
    mg_net_unlock();
    for (size_t i = 0; i < servers.len; ++i) {
        mg_net_slot *slot = &servers.slots[i];
        if (slot->alive && slot->item) mg_http_srv_close((mg_http_srv *)slot->item);
    }
    free(servers.slots);
    mg_net_lock();
    for (size_t i = 0; i < mg_tcp_sockets.len; ++i) {
        mg_net_slot *slot = &mg_tcp_sockets.slots[i];
        if (slot->alive && slot->item) {
            mg_tcp_socket *socket = (mg_tcp_socket *)slot->item;
            __atomic_store_n(&socket->closed, true, __ATOMIC_RELEASE);
            (void)shutdown(socket->fd, SHUT_RDWR);
            mg_net_tcp_release(socket);
        }
    }
    free(mg_tcp_sockets.slots);
    mg_tcp_sockets = (mg_net_pool){ .tag = mg_tcp_sockets.tag };
    mg_http_client_stream *stack_streams[64];
    mg_http_client_stream **streams_to_free = stack_streams;
    size_t streams_count = 0;
    size_t streams_cap = 64u;
    size_t needed_streams = mg_http_streams.len + mg_client_slot_cap;
    bool streams_heap = false;
    if (needed_streams > streams_cap) {
        mg_http_client_stream **heap_buf = (mg_http_client_stream **)malloc(needed_streams * sizeof(mg_http_client_stream *));
        if (heap_buf) {
            streams_to_free = heap_buf;
            streams_cap = needed_streams;
            streams_heap = true;
        }
    }
    for (;;) {
        streams_count = 0;
        bool more = false;
        for (size_t i = 0; i < mg_http_streams.len; ++i) {
            mg_net_slot *s = &mg_http_streams.slots[i];
            if (s->item) {
                if (streams_count < streams_cap) {
                    mg_http_client_stream *st = (mg_http_client_stream *)s->item;
                    st->keep_alive = false;
                    streams_to_free[streams_count++] = st;
                    s->item = NULL;
                    s->alive = false;
                } else {
                    more = true;
                }
            } else {
                s->alive = false;
            }
        }
        for (size_t i = 0; i < mg_client_slot_cap; ++i) {
            if (mg_client_slots[i].stream) {
                if (streams_count < streams_cap) {
                    mg_client_slots[i].stream->keep_alive = false;
                    streams_to_free[streams_count++] = mg_client_slots[i].stream;
                    mg_client_slots[i].stream = NULL;
                    mg_client_slots[i].active = false;
                    mg_client_slots[i].refs = 0;
                } else {
                    more = true;
                }
            } else {
                mg_client_slots[i].active = false;
                mg_client_slots[i].refs = 0;
            }
        }
        if (!more) {
            free(mg_http_streams.slots);
            memset(&mg_http_streams, 0, sizeof(mg_http_streams));
            free(mg_client_slots);
            mg_client_slots = NULL;
            mg_client_slot_cap = 0;
            mg_client_free_head = SIZE_MAX;
            mg_ka_conn **ka_to_free = mg_ka_cache;
            size_t ka_count = mg_ka_count;
            mg_ka_cache = NULL;
            mg_ka_count = 0;
            mg_net_unlock();
            for (size_t i = 0; i < streams_count; ++i) mg_http_client_stream_free(streams_to_free[i]);
            if (streams_heap) free(streams_to_free);
            for (size_t i = 0; i < ka_count; ++i) mg_ka_conn_destroy(ka_to_free[i]);
            free(ka_to_free);
            break;
        }
        mg_net_unlock();
        for (size_t i = 0; i < streams_count; ++i) mg_http_client_stream_free(streams_to_free[i]);
        mg_net_lock();
    }
}
