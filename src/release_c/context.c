#include <poll.h>
#include <sys/socket.h>

typedef struct mg_context {
    uint64_t refs;
    struct mg_context *parent;
    int64_t deadline;
    int64_t cancelled_at;
    bool inherited_deadline;
    bool has_deadline;
    int fd;
} mg_context;

static pthread_mutex_t mg_context_mu = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t mg_context_cv;
static pthread_once_t mg_context_once = PTHREAD_ONCE_INIT;
#if defined(MG_FIBER_AVAILABLE)
static mg_waitq mg_context_waiters;
typedef struct mg_context_parked {
    mg_fiber *fiber;
    uint64_t id;
    struct mg_context_parked *next;
    struct mg_context_parked **prev;
} mg_context_parked;
static mg_context_parked *mg_context_channel_waiters;
#endif

static void mg_context_init(void) {
    pthread_condattr_t attr;
    pthread_condattr_init(&attr);
#if defined(__linux__)
    pthread_condattr_setclock(&attr, CLOCK_MONOTONIC);
#endif
    pthread_cond_init(&mg_context_cv, &attr);
    pthread_condattr_destroy(&attr);
}

MG_API void mg_context_lock(void) { pthread_mutex_lock(&mg_context_mu); }
MG_API void mg_context_unlock(void) { pthread_mutex_unlock(&mg_context_mu); }

static int64_t mg_context_now(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * INT64_C(1000000000) + ts.tv_nsec;
}

static int64_t mg_context_after(int64_t now, int64_t ms) {
    if (ms <= 0) return now;
    if (ms > (INT64_MAX - now) / INT64_C(1000000)) return INT64_MAX;
    return now + ms * INT64_C(1000000);
}

static bool mg_context_peer_closed(int fd) {
    if (fd < 0) return false;
    short events = 0;
#if defined(POLLRDHUP)
    events = POLLRDHUP;
#else
    events = POLLIN;
#endif
    struct pollfd pfd = { .fd = fd, .events = events };
    if (poll(&pfd, 1u, 0) <= 0) return false;
    if (pfd.revents & (POLLHUP | POLLERR | POLLNVAL)) return true;
#if defined(POLLRDHUP)
    return (pfd.revents & POLLRDHUP) != 0;
#else
    char byte;
    return recv(fd, &byte, 1u, MSG_PEEK | MSG_DONTWAIT) == 0;
#endif
}

static const char *mg_context_status(mg_context *ctx, int64_t now) {
    int64_t cutoff = ctx ? ctx->deadline : INT64_MAX;
    int64_t cancelled = INT64_MAX;
    for (mg_context *c = ctx; c; c = c->parent) {
        if (c->inherited_deadline) return "deadline exceeded";
        if (!c->cancelled_at && mg_context_peer_closed(c->fd)) c->cancelled_at = now;
        if (c->cancelled_at && c->cancelled_at < cancelled) cancelled = c->cancelled_at;
    }
    if (cutoff != INT64_MAX && cutoff <= now && cutoff <= cancelled) return "deadline exceeded";
    if (cancelled != INT64_MAX) return "cancelled";
    return NULL;
}

MG_API const char *mg_context_error_locked(mg_context *ctx) {
    return ctx ? mg_context_status(ctx, mg_context_now()) : NULL;
}

MG_API const char *mg_context_error(mg_context *ctx) {
    if (!ctx) return NULL;
    mg_context_lock();
    const char *error = mg_context_error_locked(ctx);
    mg_context_unlock();
    return error;
}

MG_API mg_context *mg_retain_context(mg_context *ctx) {
    if (ctx) (void)__atomic_add_fetch(&ctx->refs, 1u, __ATOMIC_RELAXED);
    return ctx;
}

MG_API void mg_release_context(mg_context *ctx) {
    while (ctx && __atomic_sub_fetch(&ctx->refs, 1u, __ATOMIC_ACQ_REL) == 0) {
        mg_context *parent = ctx->parent;
        free(ctx);
        ctx = parent;
    }
}

#if !defined(MG_MULTI_TU)
static inline void mg_drop_context(mg_context **ctx) { mg_release_context(*ctx); }
#endif

MG_API mg_context *mg_context_new(mg_context *parent, bool timed, int64_t ms) {
    mg_context *ctx = (mg_context *)calloc(1u, sizeof(*ctx));
    if (!ctx) mg_panic("out of memory");
    ctx->refs = 1;
    ctx->fd = -1;
    int64_t now = mg_context_now();
    mg_context_lock();
    const char *inherited = mg_context_status(parent, now);
    if (inherited) {
        if (*inherited == 'c') ctx->cancelled_at = now;
        else ctx->inherited_deadline = true;
        ctx->deadline = INT64_MAX;
    } else {
        ctx->parent = mg_retain_context(parent);
        ctx->deadline = parent ? parent->deadline : INT64_MAX;
        ctx->has_deadline = timed || (parent && parent->has_deadline);
        if (timed) {
            int64_t own = mg_context_after(now, ms);
            if (own < ctx->deadline) ctx->deadline = own;
        }
    }
    mg_context_unlock();
    return ctx;
}

static void mg_context_wake(void) {
    (void)pthread_once(&mg_context_once, mg_context_init);
#if defined(MG_FIBER_AVAILABLE)
    mg_chan_wake(&mg_context_waiters, &mg_context_cv);
    for (mg_context_parked *waiter = mg_context_channel_waiters; waiter; waiter = waiter->next) {
        mg_waiter_interrupt(waiter->fiber, waiter->id);
    }
#else
    pthread_cond_broadcast(&mg_context_cv);
#endif
}

MG_API void mg_context_cancel(mg_context *ctx) {
    if (!ctx) return;
    mg_context_lock();
    int64_t now = mg_context_now();
    if (!mg_context_status(ctx, now)) {
        ctx->cancelled_at = now;
        mg_context_wake();
    }
    mg_context_unlock();
}

MG_API int64_t mg_context_remaining(mg_context *ctx) {
    if (!ctx) return -1;
    mg_context_lock();
    int64_t now = mg_context_now();
    int64_t result = 0;
    if (!mg_context_status(ctx, now)) {
        int64_t remaining = ctx->deadline - now;
        result = !ctx->has_deadline ? -1 : (remaining - 1) / INT64_C(1000000) + 1;
    }
    mg_context_unlock();
    return result;
}

static struct timespec mg_context_abstime(int64_t deadline) {
#if !defined(__linux__)
    struct timespec wall;
    clock_gettime(CLOCK_REALTIME, &wall);
    int64_t now = (int64_t)wall.tv_sec * INT64_C(1000000000) + wall.tv_nsec;
    int64_t left = deadline - mg_context_now();
    deadline = left > INT64_MAX - now ? INT64_MAX : now + left;
#endif
    return (struct timespec){ .tv_sec = (time_t)(deadline / INT64_C(1000000000)), .tv_nsec = (long)(deadline % INT64_C(1000000000)) };
}

static int64_t mg_context_probe_deadline(mg_context *ctx, int64_t now, int64_t deadline) {
    for (mg_context *c = ctx; c; c = c->parent) {
        if (c->fd >= 0) {
            int64_t check = mg_context_after(now, 5);
            return check < deadline ? check : deadline;
        }
    }
    return deadline;
}

MG_API const char *mg_context_sleep(mg_context *ctx, int64_t ms) {
    if (!ctx) {
        mg_sleep_ms(ms);
        return NULL;
    }
    int64_t deadline = mg_context_after(mg_context_now(), ms);
    (void)pthread_once(&mg_context_once, mg_context_init);
    mg_context_lock();
    const char *error;
    for (;;) {
        int64_t now = mg_context_now();
        error = mg_context_status(ctx, now);
        if (error || now >= deadline) break;
        int64_t wait = deadline < ctx->deadline ? deadline : ctx->deadline;
        wait = mg_context_probe_deadline(ctx, now, wait);
#if defined(MG_FIBER_AVAILABLE)
        if (mg_in_fiber()) {
            (void)mg_chan_park_until(&mg_context_mu, &mg_context_waiters, wait);
            continue;
        }
#endif
        struct timespec time = mg_context_abstime(wait);
        (void)pthread_cond_timedwait(&mg_context_cv, &mg_context_mu, &time);
    }
    mg_context_unlock();
    return error;
}

#if defined(MG_FIBER_AVAILABLE)
MG_API void mg_context_park(mg_context *ctx, pthread_mutex_t *mu, mg_waitq *queue) {
    if (!mg_in_fiber()) {
        pthread_mutex_unlock(mu);
        (void)mg_context_sleep(ctx, 5);
        pthread_mutex_lock(mu);
        return;
    }
    mg_context_lock();
    int64_t now = mg_context_now();
    if (mg_context_status(ctx, now)) {
        mg_context_unlock();
        return;
    }
    mg_fiber *fiber = mg_tls_cur_fiber();
    mg_context_parked waiter = { .fiber = fiber, .next = mg_context_channel_waiters, .prev = &mg_context_channel_waiters };
    int64_t deadline = mg_context_probe_deadline(ctx, now, ctx->deadline);
    MG_POOL_LOCK();
    mg_park_prep_locked(fiber, queue, deadline);
    waiter.id = fiber->park_id;
    MG_POOL_UNLOCK();
    if (waiter.next) waiter.next->prev = &waiter.next;
    mg_context_channel_waiters = &waiter;
    mg_context_unlock();
    pthread_mutex_unlock(mu);
    (void)mg_waiter_suspend();
    mg_context_lock();
    *waiter.prev = waiter.next;
    if (waiter.next) waiter.next->prev = waiter.prev;
    mg_context_unlock();
    pthread_mutex_lock(mu);
}
#endif
