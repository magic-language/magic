#if defined(__SANITIZE_ADDRESS__) || (defined(__has_feature) && __has_feature(address_sanitizer))
extern void __sanitizer_start_switch_fiber(void **fake_stack_save, const void *bottom, size_t size);
extern void __sanitizer_finish_switch_fiber(void *fake_stack_save, const void **bottom_old, size_t *size_old);
#define MG_FIBER_ASAN 1
#define MG_NO_ASAN __attribute__((no_sanitize("address")))
#else
#define MG_NO_ASAN
#endif

#include <poll.h>

#define MG_UNUSED __attribute__((unused))
#define MG_FIBER_AVAILABLE 1

#if defined(__linux__) && defined(__x86_64__) && !defined(MG_FORCE_PTHREAD_FALLBACK) && (!defined(MG_NATIVE_FIBERS) || MG_NATIVE_FIBERS)
#define MG_FIBER_NATIVE 1
#include <sys/epoll.h>
#include <sys/eventfd.h>
#include <sys/mman.h>
extern void mg_ctx_switch(void **save_sp, void *new_sp);
__asm__(".text\n"
        ".local mg_ctx_switch\n"
        ".type mg_ctx_switch,@function\n"
        "mg_ctx_switch:\n"
        "pushq %rbp\n"
        "pushq %rbx\n"
        "pushq %r12\n"
        "pushq %r13\n"
        "pushq %r14\n"
        "pushq %r15\n"
        "subq $8, %rsp\n"
        "stmxcsr 0(%rsp)\n"
        "fnstcw 4(%rsp)\n"
        "movq %rsp, (%rdi)\n"
        "movq %rsi, %rsp\n"
        "fldcw 4(%rsp)\n"
        "ldmxcsr 0(%rsp)\n"
        "addq $8, %rsp\n"
        "popq %r15\n"
        "popq %r14\n"
        "popq %r13\n"
        "popq %r12\n"
        "popq %rbx\n"
        "popq %rbp\n"
        "ret\n"
        ".size mg_ctx_switch,.-mg_ctx_switch\n");
#endif

#ifndef MG_COND_CLOCK
#if defined(__linux__)
#define MG_COND_CLOCK CLOCK_MONOTONIC
#else
#define MG_COND_CLOCK CLOCK_REALTIME
#endif
#endif

#define MG_FIBER_STACK_BYTES (64u * 1024u)
#define MG_FIBER_GUARD_BYTES 4096u
#define MG_STACK_POOL_MAX 256
#define MG_FIBER_STACK_MAP_BYTES ((size_t)MG_FIBER_STACK_BYTES + (size_t)MG_FIBER_GUARD_BYTES)

enum { MG_F_RUNNABLE = 0, MG_F_PARKED = 1, MG_F_DONE = 2, MG_F_PARKING = 3 };

#ifndef MG_MULTI_TU
typedef struct mg_fiber mg_fiber;

typedef struct mg_waitq {
    mg_fiber *head;
    mg_fiber *tail;
} mg_waitq;
#endif

struct mg_fiber {
    void *sp;
    char *stack;
    size_t stack_size;
    char *map;
    size_t map_size;
    uint8_t *arena;
    size_t arena_pos;
    mg_buffer *arena_growth;
    void *(*fn)(void *);
    void *arg;
    int state;
    int in_flight;
    int exiting;
    int timed_out;
    int pending_wake;
    int owner_worker;
    uint64_t park_id;
    uint64_t timer_pid;
    int64_t wake_at;
    mg_waitq *waitq;
    mg_fiber *q_prev;
    mg_fiber *q_next;
    int timer_idx;
    mg_waitq join_wq;
    int join_refs;
    int cancel;
    int64_t block_deadline_ns;
    pthread_t tid;
    pthread_cond_t cv;
    pthread_cond_t done_cv;
    void *fake_stack;
};

typedef struct mg_runq {
    mg_fiber **items;
    size_t head;
    size_t len;
    size_t cap;
} mg_runq;

typedef struct mg_fdwait mg_fdwait;

#define MG_DEQUE_CAP 256u
#define MG_DEQUE_MASK (MG_DEQUE_CAP - 1u)
#define MG_DEQUE_STEAL_BATCH 64u
#define MG_GLOBAL_POLL_STRIDE 61
#define MG_LOCAL_SOFT_CAP 184u
#define MG_STEAL_SPINS 24

typedef struct mg_wsdeque {
    _Alignas(64) size_t top;
    _Alignas(64) size_t bottom;
    mg_fiber *ring[MG_DEQUE_CAP];
} mg_wsdeque;

typedef struct mg_worker {
    _Alignas(64) mg_wsdeque deque;
    _Alignas(64) mg_fiber *runnext;
    int sleeping;
    long long last_active;
    char pad[64 - ((int)sizeof(int) + (int)sizeof(long long)) % 64];
} mg_worker;

#if defined(MG_FIBER_NATIVE)
typedef struct mg_sched {
    void *sp;
    void *fake_stack;
    const void *stack_bottom;
    size_t stack_size;
    mg_fiber *cur;
    uint8_t *arena_buf;
    size_t arena_pos;
    mg_buffer *arena_growth;
    int wid;
    uint32_t poll;
} mg_sched;

static struct {
    mg_runq q;
    pthread_mutex_t mu;
    pthread_cond_t *conds;
    mg_worker *workers;
    uint64_t wmask[4];
    int n;
    int next_worker;
    mg_fiber **timers;
    size_t timer_len;
    size_t timer_cap;
    size_t expired_n;
    mg_fiber *expired_head;
    mg_fiber *expired_tail;
    uint64_t expired_seq;
    int pending_wakes;
    int qlen;
    uint64_t rng;
    int woken;
} mg_pool;
#endif

#if defined(MG_FIBER_NATIVE)
typedef struct mg_stack_hdr {
    size_t map_size;
    size_t stack_size;
    size_t guard;
} mg_stack_hdr;

#define MG_STACK_HDR_BYTES 64u

static struct {
    pthread_mutex_t mu;
    char *items[MG_STACK_POOL_MAX];
    int len;
    int live;
    int inited;
} mg_stack_pool = { PTHREAD_MUTEX_INITIALIZER, { NULL }, 0, 0, 0 };
#endif

static pthread_mutex_t mg_pool_mu = PTHREAD_MUTEX_INITIALIZER;

#if defined(MG_FIBER_NATIVE)
#define MG_POOL_LOCK() pthread_mutex_lock(&mg_pool.mu)
#define MG_POOL_UNLOCK() pthread_mutex_unlock(&mg_pool.mu)
#else
#define MG_POOL_LOCK() pthread_mutex_lock(&mg_pool_mu)
#define MG_POOL_UNLOCK() pthread_mutex_unlock(&mg_pool_mu)
#endif
static pthread_once_t mg_pool_once = PTHREAD_ONCE_INIT;

#if defined(__GNUC__) || defined(__clang__)
#define MG_NOINLINE __attribute__((noinline))
#else
#define MG_NOINLINE
#endif

MG_API _Thread_local mg_fiber *mg_cur_fiber;
static MG_NO_ASAN MG_NOINLINE mg_fiber *mg_tls_cur_fiber(void) {
    mg_fiber *f = mg_cur_fiber;
#if defined(__GNUC__) || defined(__clang__)
    __asm__ __volatile__("" : "+r"(f) :: "memory");
#endif
    return f;
}
#if defined(MG_FIBER_NATIVE)
static _Thread_local mg_sched *mg_cur_sched;
static MG_NO_ASAN MG_NOINLINE mg_sched *mg_tls_cur_sched(void) {
    mg_sched *s = mg_cur_sched;
#if defined(__GNUC__) || defined(__clang__)
    __asm__ __volatile__("" : "+r"(s) :: "memory");
#endif
    return s;
}
#endif

#ifndef MG_MULTI_TU
static inline bool mg_in_fiber(void) { return mg_tls_cur_fiber() != NULL; }

static inline int64_t mg_mono_now_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * INT64_C(1000000000) + (int64_t)ts.tv_nsec;
}

static inline int64_t mg_mono_now_ms(void) { return mg_mono_now_ns() / INT64_C(1000000); }

static inline int64_t mg_clock_ns(void) {
    struct timespec ts;
    clock_gettime(MG_COND_CLOCK, &ts);
    return (int64_t)ts.tv_sec * INT64_C(1000000000) + (int64_t)ts.tv_nsec;
}

static inline struct timespec mg_ns_to_ts(int64_t ns) {
    struct timespec ts;
    if (ns < 0) ns = 0;
    ts.tv_sec = (time_t)(ns / INT64_C(1000000000));
    ts.tv_nsec = (long)(ns % INT64_C(1000000000));
    return ts;
}
#endif

static inline void mg_cond_init(pthread_cond_t *cv) {
#if defined(__linux__)
    pthread_condattr_t attr;
    pthread_condattr_init(&attr);
    pthread_condattr_setclock(&attr, CLOCK_MONOTONIC);
    pthread_cond_init(cv, &attr);
    pthread_condattr_destroy(&attr);
#else
    pthread_cond_init(cv, NULL);
#endif
}

static void mg_waitq_remove_locked(mg_waitq *wq, mg_fiber *f) {
    if (f->q_prev) f->q_prev->q_next = f->q_next;
    else if (wq->head == f) wq->head = f->q_next;
    if (f->q_next) f->q_next->q_prev = f->q_prev;
    else if (wq->tail == f) wq->tail = f->q_prev;
    f->q_prev = NULL;
    f->q_next = NULL;
    if (f->waitq == wq) f->waitq = NULL;
}

static void mg_waitq_push_locked(mg_waitq *wq, mg_fiber *f) {
    f->q_prev = wq->tail;
    f->q_next = NULL;
    if (wq->tail) wq->tail->q_next = f;
    else wq->head = f;
    wq->tail = f;
    f->waitq = wq;
}

#if defined(MG_FIBER_NATIVE)
static void mg_stack_pool_release_all(void) {
    pthread_mutex_lock(&mg_stack_pool.mu);
    int n = mg_stack_pool.len;
    mg_stack_pool.len = 0;
    char *maps[MG_STACK_POOL_MAX];
    for (int i = 0; i < n; ++i) maps[i] = mg_stack_pool.items[i];
    pthread_mutex_unlock(&mg_stack_pool.mu);
    for (int i = 0; i < n; ++i) {
        if (!maps[i]) continue;
        munmap(maps[i], MG_FIBER_STACK_MAP_BYTES);
    }
}

typedef struct mg_arena_pool_t {
    pthread_mutex_t mu;
    uint8_t *items[MG_STACK_POOL_MAX];
    int len;
    int inited;
} mg_arena_pool_t;

static mg_arena_pool_t mg_arena_pool = { PTHREAD_MUTEX_INITIALIZER, { NULL }, 0, 0 };

static void mg_arena_pool_release_all(void) {
    pthread_mutex_lock(&mg_arena_pool.mu);
    int n = mg_arena_pool.len;
    mg_arena_pool.len = 0;
    uint8_t *maps[MG_STACK_POOL_MAX];
    for (int i = 0; i < n; ++i) maps[i] = mg_arena_pool.items[i];
    pthread_mutex_unlock(&mg_arena_pool.mu);
    for (int i = 0; i < n; ++i) {
        if (!maps[i]) continue;
        munmap(maps[i], (size_t)MG_ARENA_CAP);
    }
}

static void mg_stack_pool_atexit(void) MG_UNUSED;

static void mg_stack_pool_atexit(void) {
    mg_stack_pool_release_all();
    mg_arena_pool_release_all();
}

static void mg_stack_pool_ensure_locked(void) {
    if (mg_stack_pool.inited) return;
    mg_stack_pool.inited = 1;
    (void)atexit(mg_stack_pool_atexit);
}

static char *mg_stack_acquire(size_t *out_stack_size) {
    char *m = NULL;
    pthread_mutex_lock(&mg_stack_pool.mu);
    mg_stack_pool_ensure_locked();
    if (mg_stack_pool.len > 0) {
        m = mg_stack_pool.items[--mg_stack_pool.len];
        mg_stack_pool.live++;
    }
    pthread_mutex_unlock(&mg_stack_pool.mu);
    if (!m) {
        m = (char *)mmap(NULL, MG_FIBER_STACK_MAP_BYTES, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (__builtin_expect(m == MAP_FAILED, 0)) mg_panic("out of memory");
        if (__builtin_expect(mprotect(m + (size_t)MG_FIBER_GUARD_BYTES, (size_t)MG_FIBER_STACK_BYTES,
                                      PROT_READ | PROT_WRITE) != 0, 0)) {
            (void)munmap(m, MG_FIBER_STACK_MAP_BYTES);
            mg_panic("out of memory");
        }
        pthread_mutex_lock(&mg_stack_pool.mu);
        mg_stack_pool.live++;
        pthread_mutex_unlock(&mg_stack_pool.mu);
    }
    *out_stack_size = (size_t)MG_FIBER_STACK_BYTES;
    return m + (size_t)MG_FIBER_GUARD_BYTES;
}

static void mg_stack_release(char *stack) {
    if (!stack) return;
    char *m = stack - (size_t)MG_FIBER_GUARD_BYTES;
    int pooled = 0;
    pthread_mutex_lock(&mg_stack_pool.mu);
    if (mg_stack_pool.len < MG_STACK_POOL_MAX) {
        mg_stack_pool.items[mg_stack_pool.len++] = m;
        pooled = 1;
    }
    if (mg_stack_pool.live > 0) mg_stack_pool.live--;
    pthread_mutex_unlock(&mg_stack_pool.mu);
    if (!pooled) {
        munmap(m, MG_FIBER_STACK_MAP_BYTES);
    }
}

static void mg_fiber_arena_release(uint8_t *arena) {
    if (!arena) return;
    int pooled = 0;
    pthread_mutex_lock(&mg_arena_pool.mu);
    if (mg_arena_pool.len < MG_STACK_POOL_MAX) {
        mg_arena_pool.items[mg_arena_pool.len++] = arena;
        pooled = 1;
    }
    pthread_mutex_unlock(&mg_arena_pool.mu);
    if (!pooled) {
        munmap(arena, (size_t)MG_ARENA_CAP);
    }
}
#endif

static uint8_t *mg_fiber_arena_new(void) {
#if defined(MG_FIBER_NATIVE)
    uint8_t *p = NULL;
    pthread_mutex_lock(&mg_arena_pool.mu);
    if (mg_arena_pool.len > 0) {
        p = mg_arena_pool.items[--mg_arena_pool.len];
    }
    pthread_mutex_unlock(&mg_arena_pool.mu);
    if (p) return p;
    void *raw = mmap(NULL, (size_t)MG_ARENA_CAP, PROT_READ | PROT_WRITE,
                     MAP_PRIVATE | MAP_ANONYMOUS
#if defined(MAP_NORESERVE)
                         | MAP_NORESERVE
#endif
                     ,
                     -1, 0);
    if (__builtin_expect(raw == MAP_FAILED, 0)) mg_panic("out of memory");
    return (uint8_t *)raw;
#else
    uint8_t *p = (uint8_t *)malloc((size_t)MG_ARENA_CAP);
    if (__builtin_expect(!p, 0)) mg_panic("out of memory");
    return p;
#endif
}

static void mg_arena_release(mg_buffer **chain) {
    while (*chain) {
        mg_buffer *cur = *chain;
        *chain = cur->prev;
        if (cur->drop) cur->drop(cur);
        free(cur->heap);
    }
}

#if defined(MG_FIBER_NATIVE)

static void mg_timer_heap_sift_up(size_t i) {
    mg_fiber *f = mg_pool.timers[i];
    while (i > 0u) {
        size_t parent = (i - 1u) / 2u;
        mg_fiber *pf = mg_pool.timers[parent];
        if (pf->wake_at <= f->wake_at) break;
        mg_pool.timers[i] = pf;
        pf->timer_idx = (int)i;
        i = parent;
    }
    mg_pool.timers[i] = f;
    f->timer_idx = (int)i;
}

static void mg_timer_heap_sift_down(size_t i) {
    size_t len = mg_pool.timer_len;
    mg_fiber *f = mg_pool.timers[i];
    for (;;) {
        size_t l = i * 2u + 1u;
        if (l >= len) break;
        size_t r = l + 1u;
        size_t best = l;
        if (r < len && mg_pool.timers[r]->wake_at < mg_pool.timers[l]->wake_at) best = r;
        mg_fiber *cf = mg_pool.timers[best];
        if (cf->wake_at >= f->wake_at) break;
        mg_pool.timers[i] = cf;
        cf->timer_idx = (int)i;
        i = best;
    }
    mg_pool.timers[i] = f;
    f->timer_idx = (int)i;
}

static void mg_timer_unlink_locked(mg_fiber *f) {
    int idx = f->timer_idx;
    if (idx < 0 || (size_t)idx >= mg_pool.timer_len) {
        f->timer_idx = -1;
        return;
    }
    size_t i = (size_t)idx;
    size_t last = mg_pool.timer_len - 1u;
    f->timer_idx = -1;
    mg_pool.timer_len = last;
    if (i != last) {
        mg_fiber *mv = mg_pool.timers[last];
        mg_pool.timers[i] = mv;
        mv->timer_idx = (int)i;
        size_t up = i;
        while (up > 0u) {
            size_t parent = (up - 1u) / 2u;
            mg_fiber *pf = mg_pool.timers[parent];
            if (pf->wake_at <= mv->wake_at) break;
            mg_pool.timers[up] = pf;
            pf->timer_idx = (int)up;
            up = parent;
        }
        mg_pool.timers[up] = mv;
        mv->timer_idx = (int)up;
        if (up == i) mg_timer_heap_sift_down(i);
    }
}

static void mg_timer_insert_locked(mg_fiber *f) {
    if (f->timer_idx >= 0) mg_timer_unlink_locked(f);
    if (mg_pool.timer_len == mg_pool.timer_cap) {
        size_t ncap = mg_pool.timer_cap ? mg_pool.timer_cap * 2u : 64u;
        mg_fiber **next = (mg_fiber **)realloc(mg_pool.timers, ncap * sizeof(mg_fiber *));
        if (__builtin_expect(!next, 0)) mg_panic("out of memory");
        mg_pool.timers = next;
        mg_pool.timer_cap = ncap;
    }
    size_t i = mg_pool.timer_len++;
    mg_pool.timers[i] = f;
    f->timer_idx = (int)i;
    f->timer_pid = f->park_id;
    mg_timer_heap_sift_up(i);
    if (mg_pool.timers[0] == f && mg_pool.n > 0) {
        (void)pthread_cond_signal(&mg_pool.conds[f->owner_worker]);
    }
}

static void mg_timer_clear_locked(mg_fiber *f) {
    if (f->timer_idx >= 0) mg_timer_unlink_locked(f);
    f->wake_at = INT64_MAX;
}

static void mg_runq_push(mg_runq *q, mg_fiber *f) {
    if (q->len == q->cap) {
        size_t ncap = q->cap ? q->cap * 2u : 64u;
        mg_fiber **next = (mg_fiber **)malloc(ncap * sizeof(mg_fiber *));
        if (__builtin_expect(!next, 0)) mg_panic("out of memory");
        if (q->len > 0u) {
            size_t mask = q->cap - 1u;
            for (size_t i = 0u; i < q->len; ++i) {
                next[i] = q->items[(q->head + i) & mask];
            }
        }
        free(q->items);
        q->items = next;
        q->head = 0u;
        q->cap = ncap;
    }
    q->items[(q->head + q->len) & (q->cap - 1u)] = f;
    q->len++;
}

static mg_fiber *mg_runq_pop(mg_runq *q) {
    mg_fiber *f = q->items[q->head];
    q->head = (q->head + 1u) & (q->cap - 1u);
    q->len--;
    if (q->len == 0u) q->head = 0u;
    return f;
}

#endif

#if defined(MG_FIBER_NATIVE)

static inline void mg_spin_pause(void) {
#if defined(__x86_64__) || defined(__i386__)
    __builtin_ia32_pause();
#elif defined(__aarch64__)
    __asm__ __volatile__("yield" ::: "memory");
#endif
}

static inline void mg_cpu_relax(void) {
    for (int i = 0; i < 64; ++i) mg_spin_pause();
}

static inline int mg_deque_len(const mg_wsdeque *d) {
    size_t t = __atomic_load_n(&d->top, __ATOMIC_ACQUIRE);
    size_t b = __atomic_load_n(&d->bottom, __ATOMIC_ACQUIRE);
    intptr_t diff = (intptr_t)(b - t);
    return diff > 0 ? (int)diff : 0;
}

static inline int mg_deque_stealable(const mg_wsdeque *d) {
    size_t t = __atomic_load_n(&d->top, __ATOMIC_ACQUIRE);
    size_t b = __atomic_load_n(&d->bottom, __ATOMIC_ACQUIRE);
    return (intptr_t)(b - t) > 0;
}

static inline int mg_deque_push(mg_wsdeque *d, mg_fiber *f) {
    size_t b = __atomic_load_n(&d->bottom, __ATOMIC_RELAXED);
    size_t t = __atomic_load_n(&d->top, __ATOMIC_ACQUIRE);
    if (__builtin_expect((intptr_t)(b - t) >= (intptr_t)(MG_DEQUE_CAP - 1u), 0)) return 0;
    __atomic_store_n(&d->ring[b & MG_DEQUE_MASK], f, __ATOMIC_RELAXED);
    __atomic_thread_fence(__ATOMIC_RELEASE);
    __atomic_store_n(&d->bottom, b + 1u, __ATOMIC_RELAXED);
    return 1;
}

static inline mg_fiber *mg_deque_pop(mg_wsdeque *d) {
    size_t b = __atomic_load_n(&d->bottom, __ATOMIC_RELAXED);
    if (b == 0u) return NULL;
    b--;
    __atomic_store_n(&d->bottom, b, __ATOMIC_RELAXED);
    __atomic_thread_fence(__ATOMIC_SEQ_CST);
    size_t t = __atomic_load_n(&d->top, __ATOMIC_RELAXED);
    intptr_t diff = (intptr_t)(b - t);
    if (diff < 0) {
        __atomic_store_n(&d->bottom, b + 1u, __ATOMIC_RELAXED);
        return NULL;
    }
    mg_fiber *f = __atomic_load_n(&d->ring[b & MG_DEQUE_MASK], __ATOMIC_RELAXED);
    if (diff == 0) {
        if (!__atomic_compare_exchange_n(&d->top, &t, t + 1u, 0, __ATOMIC_SEQ_CST, __ATOMIC_RELAXED)) {
            f = NULL;
        }
        __atomic_store_n(&d->bottom, b + 1u, __ATOMIC_RELAXED);
    }
    return f;
}

static inline mg_fiber *mg_deque_steal(mg_wsdeque *d) {
    for (int attempt = 0; attempt < 4; ++attempt) {
        size_t t = __atomic_load_n(&d->top, __ATOMIC_ACQUIRE);
        __atomic_thread_fence(__ATOMIC_SEQ_CST);
        size_t b = __atomic_load_n(&d->bottom, __ATOMIC_ACQUIRE);
        if ((intptr_t)(b - t) <= 0) return NULL;
        mg_fiber *f = __atomic_load_n(&d->ring[t & MG_DEQUE_MASK], __ATOMIC_RELAXED);
        if (__atomic_compare_exchange_n(&d->top, &t, t + 1u, 0, __ATOMIC_SEQ_CST, __ATOMIC_RELAXED)) {
            return f;
        }
    }
    return NULL;
}

static inline mg_fiber *mg_worker_next_slot(mg_worker *w) {
    return __atomic_exchange_n(&w->runnext, NULL, __ATOMIC_ACQ_REL);
}

static inline void mg_wmask_set(int wid) {
    if (wid >= 0 && wid < 256) __atomic_or_fetch(&mg_pool.wmask[wid >> 6], (1ULL << (wid & 63)), __ATOMIC_SEQ_CST);
}

static inline void mg_wmask_clear(int wid) {
    if (wid >= 0 && wid < 256) __atomic_and_fetch(&mg_pool.wmask[wid >> 6], ~(1ULL << (wid & 63)), __ATOMIC_SEQ_CST);
}

static inline bool mg_wmask_any(void) {
    for (int i = 0; i < 4; ++i) {
        if (__atomic_load_n(&mg_pool.wmask[i], __ATOMIC_RELAXED) != 0u) return true;
    }
    return false;
}

static void mg_pool_wake_locked(int wid) {
    if (wid >= 0 && wid < mg_pool.n && wid < 256 && (mg_pool.wmask[wid >> 6] & (1ULL << (wid & 63))) != 0u) {
        (void)pthread_cond_signal(&mg_pool.conds[wid]);
    }
}

static void mg_pool_wake_any_locked(void) {
    for (int i = 0; i < 4; ++i) {
        uint64_t m = mg_pool.wmask[i];
        if (m != 0u) {
            int wid = (i << 6) + __builtin_ctzll(m);
            if (wid < mg_pool.n) (void)pthread_cond_signal(&mg_pool.conds[wid]);
            return;
        }
    }
}

static inline void mg_pool_global_push_locked(mg_fiber *f) {
    mg_runq_push(&mg_pool.q, f);
    __atomic_add_fetch(&mg_pool.qlen, 1, __ATOMIC_RELEASE);
    __atomic_add_fetch(&mg_pool.woken, 1, __ATOMIC_SEQ_CST);
    mg_pool_wake_any_locked();
}

static void mg_pool_overflow_push(mg_fiber *f) {
    pthread_mutex_lock(&mg_pool.mu);
    mg_pool_global_push_locked(f);
    pthread_mutex_unlock(&mg_pool.mu);
}

static inline void mg_local_push(mg_worker *w, mg_fiber *f) {
    f->state = MG_F_RUNNABLE;
    if (__builtin_expect(mg_deque_len(&w->deque) >= (int)MG_LOCAL_SOFT_CAP, 0)) {
        mg_pool_overflow_push(f);
        return;
    }
    if (__builtin_expect(!mg_deque_push(&w->deque, f), 0)) mg_pool_overflow_push(f);
}

static inline void mg_runnext_put(mg_worker *w, mg_fiber *f) {
    f->state = MG_F_RUNNABLE;
    mg_fiber *prev = __atomic_exchange_n(&w->runnext, f, __ATOMIC_ACQ_REL);
    if (__builtin_expect(prev != NULL, 0)) mg_local_push(w, prev);
}

static void mg_global_push(mg_fiber *f) {
    f->state = MG_F_RUNNABLE;
    mg_sched *s = mg_tls_cur_sched();
    if (s && mg_pool.workers && s->wid >= 0 && s->wid < mg_pool.n) {
        mg_worker *w = &mg_pool.workers[s->wid];
        f->owner_worker = s->wid;
        mg_runnext_put(w, f);
        if (mg_wmask_any() && mg_deque_stealable(&w->deque)) {
            pthread_mutex_lock(&mg_pool.mu);
            mg_pool_wake_any_locked();
            pthread_mutex_unlock(&mg_pool.mu);
        }
        return;
    }
    mg_pool_overflow_push(f);
}

#else

static void mg_pool_enqueue_locked(mg_fiber *f) {
    f->state = MG_F_RUNNABLE;
    (void)pthread_cond_signal(&f->cv);
}

#endif

static void mg_global_push_any(mg_fiber *f) {
#if defined(MG_FIBER_NATIVE)
    mg_global_push(f);
#else
    MG_POOL_LOCK();
    mg_pool_enqueue_locked(f);
    MG_POOL_UNLOCK();
#endif
}

static void mg_fiber_queue(mg_fiber *f) { mg_global_push_any(f); }

static void mg_fiber_wake_locked(mg_fiber *f) {
#if defined(MG_FIBER_NATIVE)
    if (f->state == MG_F_PARKING) {
        __atomic_store_n(&f->pending_wake, 1, __ATOMIC_RELEASE);
        return;
    }
    if (f->state == MG_F_PARKED) {
        f->state = MG_F_RUNNABLE;
        mg_pool_global_push_locked(f);
    }
#else
    if (f->state == MG_F_PARKED) {
        f->state = MG_F_RUNNABLE;
        (void)pthread_cond_signal(&f->cv);
    }
#endif
}

#if defined(MG_FIBER_NATIVE)

static void mg_pool_expire_locked(void) {
    int64_t now = mg_mono_now_ns();
    while (mg_pool.timer_len > 0u && mg_pool.timers[0]->wake_at <= now) {
        mg_fiber *f = mg_pool.timers[0];
        mg_timer_unlink_locked(f);
        if (f->timer_pid != f->park_id) continue;
        if (f->state != MG_F_PARKED && f->state != MG_F_PARKING) continue;
        f->timed_out = 1;
        if (f->waitq) mg_waitq_remove_locked(f->waitq, f);
        mg_fiber_wake_locked(f);
    }
}

static inline mg_fiber *mg_pool_expired_pop_locked(void) {
    mg_fiber *f = mg_pool.expired_head;
    if (!f) return NULL;
    mg_pool.expired_head = f->q_next;
    if (!mg_pool.expired_head) mg_pool.expired_tail = NULL;
    f->q_next = NULL;
    if (mg_pool.expired_n > 0) mg_pool.expired_n--;
    return f;
}

static inline void mg_pool_expired_push_locked(mg_fiber *f) {
    f->q_next = NULL;
    if (mg_pool.expired_tail) mg_pool.expired_tail->q_next = f;
    else mg_pool.expired_head = f;
    mg_pool.expired_tail = f;
    mg_pool.expired_n++;
}

static inline int mg_cur_wid(void) {
    mg_sched *s = mg_tls_cur_sched();
    return s ? s->wid : -1;
}

static inline int mg_is_owner(mg_worker *w) {
    mg_sched *s = mg_tls_cur_sched();
    return s && mg_pool.workers && w == &mg_pool.workers[s->wid];
}



static mg_fiber *mg_global_pop_batch(mg_worker *w) {
    mg_fiber *f = NULL;
    pthread_mutex_lock(&mg_pool.mu);
    mg_pool_expire_locked();
    if (mg_pool.q.len) {
        f = mg_runq_pop(&mg_pool.q);
        __atomic_sub_fetch(&mg_pool.qlen, 1, __ATOMIC_RELEASE);
        if (w && mg_pool.q.len > 0u) {
            size_t batch = mg_pool.q.len / (size_t)(mg_pool.n > 0 ? mg_pool.n : 1);
            if (batch > 31u) batch = 31u;
            for (size_t i = 0; i < batch && mg_pool.q.len > 0u; ++i) {
                mg_fiber *extra = mg_runq_pop(&mg_pool.q);
                __atomic_sub_fetch(&mg_pool.qlen, 1, __ATOMIC_RELEASE);
                if (!mg_deque_push(&w->deque, extra)) {
                    mg_runq_push(&mg_pool.q, extra);
                    __atomic_add_fetch(&mg_pool.qlen, 1, __ATOMIC_RELEASE);
                    break;
                }
            }
        }
    }
    pthread_mutex_unlock(&mg_pool.mu);
    return f;
}

static mg_fiber *mg_global_pop(void) {
    return mg_global_pop_batch(NULL);
}

static inline mg_fiber *mg_worker_pop(mg_worker *w) {
    mg_fiber *f = mg_worker_next_slot(w);
    if (f) return f;
    return mg_deque_pop(&w->deque);
}

static int mg_worker_collect_expired(mg_worker *w) {
    int got = 0;
    pthread_mutex_lock(&mg_pool.mu);
    mg_pool_expire_locked();
    for (;;) {
        mg_fiber *f = mg_pool_expired_pop_locked();
        if (!f) break;
        if (mg_deque_push(&w->deque, f)) got++;
        else mg_pool_global_push_locked(f);
    }
    pthread_mutex_unlock(&mg_pool.mu);
    return got;
}

static mg_fiber *mg_worker_steal(int wid, uint64_t *seed) {
    int n = mg_pool.n;
    if (n <= 1) return NULL;
    uint64_t s = *seed;
    int start = (int)(s % (uint64_t)n);
    s = s * 6364136223846793005ull + 1442695040888963407ull;
    for (int i = 0; i < n; ++i) {
        int c = (start + i) % n;
        if (c == wid) continue;
        if (!mg_deque_stealable(&mg_pool.workers[c].deque)) continue;
        mg_fiber *f = mg_deque_steal(&mg_pool.workers[c].deque);
        if (f) {
            *seed = s;
            return f;
        }
    }
    *seed = s;
    return NULL;
}

static mg_fiber *mg_worker_poll(int wid, mg_sched *s) {
    mg_worker *w = &mg_pool.workers[wid];
    mg_fiber *f;
    uint32_t poll = s->poll;
    if (__builtin_expect(poll != 0u && (poll % (uint32_t)MG_GLOBAL_POLL_STRIDE) == 0u, 0)) {
        f = mg_global_pop();
        if (f) return f;
    }
    f = mg_worker_pop(w);
    if (f) return f;
    if (__atomic_load_n(&mg_pool.qlen, __ATOMIC_ACQUIRE) > 0) {
        f = mg_global_pop_batch(w);
        if (f) return f;
    }
    uint64_t seed = __atomic_load_n(&mg_pool.rng, __ATOMIC_RELAXED) + (uint64_t)wid * 2654435761ull + (uint64_t)poll;
    seed ^= seed >> 33;
    seed *= 0xff51afd7ed558ccdull;
    for (int spin = 0; spin < MG_STEAL_SPINS; ++spin) {
        f = mg_worker_steal(wid, &seed);
        if (f) {
            __atomic_store_n(&mg_pool.rng, seed, __ATOMIC_RELAXED);
            return f;
        }
        f = mg_worker_pop(w);
        if (f) {
            __atomic_store_n(&mg_pool.rng, seed, __ATOMIC_RELAXED);
            return f;
        }
        if (__atomic_load_n(&mg_pool.qlen, __ATOMIC_ACQUIRE) > 0) {
            f = mg_global_pop();
            if (f) {
                __atomic_store_n(&mg_pool.rng, seed, __ATOMIC_RELAXED);
                return f;
            }
        }
        if (mg_worker_collect_expired(w) > 0) {
            f = mg_worker_pop(w);
            if (f) {
                __atomic_store_n(&mg_pool.rng, seed, __ATOMIC_RELAXED);
                return f;
            }
        }
        if ((spin & 7) == 7) mg_cpu_relax();
    }
    __atomic_store_n(&mg_pool.rng, seed, __ATOMIC_RELAXED);
    for (;;) {
        pthread_mutex_lock(&mg_pool.mu);
        mg_pool_expire_locked();
        for (;;) {
            mg_fiber *g = mg_pool_expired_pop_locked();
            if (!g) break;
            if (!mg_deque_push(&w->deque, g)) mg_pool_global_push_locked(g);
        }
        if (mg_pool.q.len) {
            f = mg_runq_pop(&mg_pool.q);
            __atomic_sub_fetch(&mg_pool.qlen, 1, __ATOMIC_RELEASE);
            pthread_mutex_unlock(&mg_pool.mu);
            return f;
        }
        int64_t waitns = -1;
        if (mg_pool.timer_len > 0u) {
            int64_t delta = mg_pool.timers[0]->wake_at - mg_mono_now_ns();
            if (delta <= 0) {
                pthread_mutex_unlock(&mg_pool.mu);
                goto recheck;
            }
            waitns = delta;
        }
        __atomic_store_n(&w->sleeping, 1, __ATOMIC_SEQ_CST);
        bool any_work = (__atomic_load_n(&w->runnext, __ATOMIC_ACQUIRE) != NULL) || (mg_pool.q.len > 0u);
        if (!any_work) {
            for (int k = 0; k < mg_pool.n; ++k) {
                if (mg_deque_stealable(&mg_pool.workers[k].deque)) {
                    any_work = true;
                    break;
                }
            }
        }
        if (any_work) {
            __atomic_store_n(&w->sleeping, 0, __ATOMIC_RELAXED);
            pthread_mutex_unlock(&mg_pool.mu);
            goto recheck;
        }
        mg_wmask_set(wid);
        if (waitns >= 0) {
            struct timespec ts = mg_ns_to_ts(mg_clock_ns() + waitns);
            (void)pthread_cond_timedwait(&mg_pool.conds[wid], &mg_pool.mu, &ts);
        } else {
            (void)pthread_cond_wait(&mg_pool.conds[wid], &mg_pool.mu);
        }
        mg_wmask_clear(wid);
        __atomic_store_n(&w->sleeping, 0, __ATOMIC_RELAXED);
        pthread_mutex_unlock(&mg_pool.mu);
    recheck:
        f = mg_worker_pop(w);
        if (f) return f;
        if (__atomic_load_n(&mg_pool.qlen, __ATOMIC_ACQUIRE) > 0) {
            f = mg_global_pop_batch(w);
            if (f) return f;
        }
        f = mg_worker_steal(wid, &seed);
        if (f) return f;
    }
}

static void mg_pool_settle_park(mg_sched *s, mg_fiber *f) {
    int wid = s->wid;
    mg_worker *w = &mg_pool.workers[wid];
    pthread_mutex_lock(&mg_pool.mu);
    int woke = __atomic_exchange_n(&f->pending_wake, 0, __ATOMIC_ACQ_REL);
    if (woke) {
        mg_timer_unlink_locked(f);
        f->wake_at = INT64_MAX;
        f->state = MG_F_RUNNABLE;
        pthread_mutex_unlock(&mg_pool.mu);
        mg_runnext_put(w, f);
        return;
    }
    if (f->wake_at != INT64_MAX) {
        int64_t now = mg_mono_now_ns();
        if (f->wake_at <= now) {
            mg_timer_unlink_locked(f);
            f->wake_at = INT64_MAX;
            f->timed_out = 1;
            if (f->waitq) mg_waitq_remove_locked(f->waitq, f);
            f->state = MG_F_RUNNABLE;
            pthread_mutex_unlock(&mg_pool.mu);
            mg_runnext_put(w, f);
            return;
        }
        f->state = MG_F_PARKED;
        mg_timer_insert_locked(f);
        pthread_mutex_unlock(&mg_pool.mu);
        return;
    }
    mg_timer_unlink_locked(f);
    f->state = MG_F_PARKED;
    pthread_mutex_unlock(&mg_pool.mu);
}

static void mg_fiber_trampoline(void);
static void mg_sched_stack_bounds(mg_sched *s);
static void mg_sched_switch_in(mg_sched *s, mg_fiber *f);
static void mg_fiber_reap(mg_fiber *f);

static void *mg_worker_main(void *raw) {
    int wid = (int)(intptr_t)raw;
    mg_sched sched;
    memset(&sched, 0, sizeof(sched));
    sched.wid = wid;
    mg_sched_stack_bounds(&sched);
    for (;;) {
        mg_fiber *f = mg_worker_poll(wid, &sched);
        sched.poll++;
        if (!f) continue;
        mg_sched_switch_in(&sched, f);
        if (f->exiting) mg_fiber_reap(f);
        else mg_pool_settle_park(&sched, f);
    }
    return NULL;
}

#endif

MG_API uint64_t mg_rt_fibers_spawned = 0;
MG_API uint64_t mg_rt_fibers_done = 0;

#if defined(MG_FIBER_NATIVE)

static MG_NO_ASAN MG_NOINLINE void mg_sched_switch_in(mg_sched *s, mg_fiber *f) {
    s->arena_buf = mg_arena_buf;
    s->arena_pos = mg_arena_pos;
    s->arena_growth = mg_growth;
    mg_arena_buf = f->arena;
    mg_arena_pos = f->arena_pos;
    mg_growth = f->arena_growth;
    s->cur = f;
    mg_cur_fiber = f;
    mg_cur_sched = s;
#if defined(MG_FIBER_ASAN)
    __sanitizer_start_switch_fiber(&s->fake_stack, f->stack, f->stack_size);
#endif
    mg_ctx_switch(&s->sp, f->sp);
#if defined(MG_FIBER_ASAN)
    __sanitizer_finish_switch_fiber(s->fake_stack, NULL, NULL);
#endif
    f->arena = mg_arena_buf;
    f->arena_pos = mg_arena_pos;
    f->arena_growth = mg_growth;
    mg_arena_buf = s->arena_buf;
    mg_arena_pos = s->arena_pos;
    mg_growth = s->arena_growth;
    mg_cur_fiber = NULL;
    mg_cur_sched = NULL;
    s->cur = NULL;
}

static MG_NO_ASAN MG_NOINLINE void mg_fiber_park(void) {
    mg_fiber *f = mg_tls_cur_fiber();
    mg_sched *s = mg_tls_cur_sched();
#if defined(MG_FIBER_ASAN)
    __sanitizer_start_switch_fiber(&f->fake_stack, s->stack_bottom, s->stack_size);
#endif
    mg_ctx_switch(&f->sp, s->sp);
#if defined(MG_FIBER_ASAN)
    __sanitizer_finish_switch_fiber(f->fake_stack, NULL, NULL);
#endif
}

static MG_NO_ASAN MG_NOINLINE void mg_fiber_finish(void) {
    mg_fiber *f = mg_tls_cur_fiber();
    mg_sched *s = mg_tls_cur_sched();
    f->exiting = 1;
#if defined(MG_FIBER_ASAN)
    f->fake_stack = NULL;
    __sanitizer_start_switch_fiber(NULL, s->stack_bottom, s->stack_size);
#endif
    mg_ctx_switch(&f->sp, s->sp);
    for (;;) {
    }
}

static MG_NO_ASAN MG_NOINLINE void mg_fiber_trampoline(void) {
    mg_fiber *f = mg_tls_cur_fiber();
#if defined(MG_FIBER_ASAN)
    __sanitizer_finish_switch_fiber(NULL, NULL, NULL);
#endif
    (void)f->fn(f->arg);
    mg_fiber_finish();
}

static void mg_sched_stack_bounds(mg_sched *s) {
    pthread_attr_t attr;
    void *base = NULL;
    size_t size = 0;
    s->stack_bottom = NULL;
    s->stack_size = 0;
    if (pthread_getattr_np(pthread_self(), &attr) != 0) return;
    if (pthread_attr_getstack(&attr, &base, &size) == 0) {
        s->stack_bottom = base;
        s->stack_size = size;
    }
    pthread_attr_destroy(&attr);
}

static void mg_fiber_reap(mg_fiber *f) {
    __atomic_fetch_add(&mg_rt_fibers_done, UINT64_C(1), __ATOMIC_RELAXED);
#if defined(MG_TELEMETRY_ENABLED)
    mg_rt_fiber_done();
#endif
    mg_arena_release(&f->arena_growth);
    f->arena_growth = NULL;
    if (f->arena) {
        mg_fiber_arena_release(f->arena);
        f->arena = NULL;
    }
    f->arena_pos = 0;
    if (f->stack) {
        mg_stack_release(f->stack);
        f->stack = NULL;
        f->map = NULL;
        f->stack_size = 0;
        f->map_size = 0;
    }
    pthread_mutex_lock(&mg_pool.mu);
    mg_timer_unlink_locked(f);
    f->wake_at = INT64_MAX;
    while (f->join_wq.head) {
        mg_fiber *w = f->join_wq.head;
        mg_waitq_remove_locked(&f->join_wq, w);
        w->timed_out = 0;
        w->owner_worker = f->owner_worker;
        mg_fiber_wake_locked(w);
    }
    f->state = MG_F_DONE;
    (void)pthread_cond_broadcast(&f->done_cv);
    pthread_mutex_unlock(&mg_pool.mu);
}

#else

static void mg_timer_unlink_locked(mg_fiber *f) { (void)f; }

static void mg_fiber_park(void) {
    mg_fiber *f = mg_cur_fiber;
    MG_POOL_LOCK();
    while (f->state == MG_F_PARKED) {
        if (f->wake_at != INT64_MAX) {
            int64_t now = mg_mono_now_ns();
            if (f->wake_at <= now) {
                f->timed_out = 1;
                break;
            }
            struct timespec ts = mg_ns_to_ts(mg_clock_ns() + (f->wake_at - now));
            if (pthread_cond_timedwait(&f->cv, &mg_pool_mu, &ts) == ETIMEDOUT && f->state == MG_F_PARKED) {
                f->timed_out = 1;
                break;
            }
        } else {
            (void)pthread_cond_wait(&f->cv, &mg_pool_mu);
        }
    }
    if (f->timed_out) {
        if (f->waitq) mg_waitq_remove_locked(f->waitq, f);
        f->state = MG_F_RUNNABLE;
    }
    MG_POOL_UNLOCK();
}

static void *mg_fiber_thread_main(void *raw) {
    mg_fiber *f = (mg_fiber *)raw;
    mg_cur_fiber = f;
    (void)f->fn(f->arg);
    mg_arena_release(&mg_growth);
    mg_growth = NULL;
    if (mg_arena_buf) {
        free(mg_arena_buf);
        mg_arena_buf = NULL;
        mg_arena_pos = 0;
    }
    mg_cur_fiber = NULL;
    MG_POOL_LOCK();
    f->exiting = 1;
    f->state = MG_F_DONE;
    (void)pthread_cond_broadcast(&f->done_cv);
    MG_POOL_UNLOCK();
    __atomic_fetch_add(&mg_rt_fibers_done, UINT64_C(1), __ATOMIC_RELAXED);
#if defined(MG_TELEMETRY_ENABLED)
    mg_rt_fiber_done();
#endif
    return NULL;
}

#endif

static int mg_pool_thread_count(void) {
    const char *env = getenv("MAGIC_THREADS");
    if (env && *env) {
        long v = strtol(env, NULL, 10);
        if (v >= 1 && v <= 256) return (int)v;
    }
    long n = sysconf(_SC_NPROCESSORS_ONLN);
    if (n < 1) n = 1;
    if (n > 8) n = 8;
    return (int)n;
}

#if defined(MG_FIBER_NATIVE)
static void mg_pool_init(void) {
    int n = mg_pool_thread_count();
    mg_pool.workers = (mg_worker *)calloc((size_t)n + 1u, sizeof(mg_worker));
    mg_pool.conds = (pthread_cond_t *)calloc((size_t)n, sizeof(pthread_cond_t));
    if (__builtin_expect(!mg_pool.workers || !mg_pool.conds, 0)) mg_panic("out of memory");
    mg_pool.n = n;
    mg_pool.next_worker = 0;
    for (int i = 0; i < 4; ++i) mg_pool.wmask[i] = 0u;
    pthread_mutex_init(&mg_pool.mu, NULL);
    __atomic_store_n(&mg_pool.rng, 0x9e3779b97f4a7c15ull, __ATOMIC_RELAXED);
    for (int i = 0; i < n; ++i) {
        mg_cond_init(&mg_pool.conds[i]);
        mg_worker *w = &mg_pool.workers[i];
        __atomic_store_n(&w->deque.top, 0u, __ATOMIC_RELAXED);
        __atomic_store_n(&w->deque.bottom, 0u, __ATOMIC_RELAXED);
        __atomic_store_n(&w->runnext, NULL, __ATOMIC_RELAXED);
        __atomic_store_n(&w->sleeping, 0, __ATOMIC_RELAXED);
    }
    for (int i = 0; i < n; ++i) {
        pthread_t tid;
        pthread_attr_t attr;
        pthread_attr_init(&attr);
        pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED);
        if (pthread_create(&tid, &attr, mg_worker_main, (void *)(intptr_t)i) != 0) {
            mg_panic("cannot spawn thread");
        }
        pthread_attr_destroy(&attr);
    }
}
#else
static void mg_pool_init(void) {}
#endif

static void mg_pool_start(void) { pthread_once(&mg_pool_once, mg_pool_init); }

static void mg_fiber_park_prep_locked(mg_fiber *f) {
#if defined(MG_FIBER_NATIVE)
    f->state = MG_F_PARKING;
#else
    f->state = MG_F_PARKED;
#endif
}

static void mg_park_prep_locked(mg_fiber *f, mg_waitq *wq, int64_t deadline_ns) {
    if (wq) mg_waitq_push_locked(wq, f);
    f->pending_wake = 0;
    f->timed_out = 0;
    f->park_id++;
    mg_fiber_park_prep_locked(f);
    f->wake_at = deadline_ns;
}

static void mg_waiter_enqueue_ns(mg_waitq *wq, int64_t deadline_ns) {
    mg_fiber *f = mg_tls_cur_fiber();
    MG_POOL_LOCK();
    mg_park_prep_locked(f, wq, deadline_ns);
    MG_POOL_UNLOCK();
}

static void mg_waiter_enqueue(mg_waitq *wq, int64_t timeout_ms) {
    int64_t deadline_ns = INT64_MAX;
    if (timeout_ms >= 0) {
        int64_t now = mg_mono_now_ns();
        int64_t add = timeout_ms > (INT64_MAX / INT64_C(1000000)) ? (INT64_MAX - now) : timeout_ms * INT64_C(1000000);
        deadline_ns = (add > INT64_MAX - now) ? INT64_MAX : (now + add);
    }
    mg_waiter_enqueue_ns(wq, deadline_ns);
}

static bool mg_waiter_suspend(void) {
    mg_fiber *f = mg_tls_cur_fiber();
    mg_fiber_park();
    return f->timed_out != 0;
}

static void mg_waiter_park(mg_waitq *wq) {
    mg_waiter_enqueue(wq, -1);
    (void)mg_waiter_suspend();
}

static void mg_waiter_interrupt(mg_fiber *f, uint64_t id) {
    MG_POOL_LOCK();
    bool parked = f->state == MG_F_PARKED;
#if defined(MG_FIBER_NATIVE)
    parked |= f->state == MG_F_PARKING;
#endif
    if (f->park_id == id && parked) {
        if (f->waitq) mg_waitq_remove_locked(f->waitq, f);
        mg_timer_unlink_locked(f);
        f->park_id++;
        f->wake_at = INT64_MAX;
        f->timed_out = 0;
        mg_fiber_wake_locked(f);
    }
    MG_POOL_UNLOCK();
}

static void mg_waiter_wake_one(mg_waitq *wq) {
    MG_POOL_LOCK();
    mg_fiber *f = wq->head;
    if (f) {
        mg_waitq_remove_locked(wq, f);
        mg_timer_unlink_locked(f);
        f->park_id++;
        f->wake_at = INT64_MAX;
        f->timed_out = 0;
        mg_fiber_wake_locked(f);
    }
    MG_POOL_UNLOCK();
}

static void mg_waiter_wake_all(mg_waitq *wq) {
    MG_POOL_LOCK();
    while (wq->head) {
        mg_fiber *f = wq->head;
        mg_waitq_remove_locked(wq, f);
        mg_timer_unlink_locked(f);
        f->park_id++;
        f->wake_at = INT64_MAX;
        f->timed_out = 0;
        mg_fiber_wake_locked(f);
    }
    MG_POOL_UNLOCK();
}

MG_API void mg_chan_wake(mg_waitq *wq, pthread_cond_t *cv) {
    MG_POOL_LOCK();
    while (wq->head) {
        mg_fiber *f = wq->head;
        mg_waitq_remove_locked(wq, f);
        mg_timer_unlink_locked(f);
        f->park_id++;
        f->wake_at = INT64_MAX;
        f->timed_out = 0;
        mg_fiber_wake_locked(f);
    }
    MG_POOL_UNLOCK();
    (void)pthread_cond_broadcast(cv);
}

MG_API void mg_chan_park(pthread_mutex_t *mu, mg_waitq *wq) {
    mg_waiter_enqueue(wq, -1);
    pthread_mutex_unlock(mu);
    (void)mg_waiter_suspend();
    pthread_mutex_lock(mu);
}

MG_API bool mg_chan_park_until(pthread_mutex_t *mu, mg_waitq *wq, int64_t deadline_ns) {
    if (deadline_ns <= mg_mono_now_ns()) return true;
    mg_waiter_enqueue_ns(wq, deadline_ns);
    pthread_mutex_unlock(mu);
    bool timed_out = mg_waiter_suspend();
    pthread_mutex_lock(mu);
    return timed_out;
}

MG_API void mg_fiber_sleep_ms(int64_t ms) {
    if (ms <= 0) return;
    if (!mg_in_fiber()) {
        struct timespec req;
        req.tv_sec = (time_t)(ms / INT64_C(1000));
        req.tv_nsec = (long)((ms % INT64_C(1000)) * INT64_C(1000000));
        struct timespec rem;
        while (nanosleep(&req, &rem) < 0 && errno == EINTR) req = rem;
        return;
    }
    mg_waiter_enqueue(NULL, ms);
    (void)mg_waiter_suspend();
}

#ifndef MG_MULTI_TU
static inline void mg_sleep_ms(int64_t ms) { mg_fiber_sleep_ms(ms); }
#endif

#if defined(MG_FIBER_NATIVE)

static pthread_once_t mg_netpoll_once = PTHREAD_ONCE_INIT;


typedef struct mg_fdwait {
    int fd;
    uint32_t events;
    int delivered;
    mg_waitq wq;
    struct mg_fdwait *next;
} mg_fdwait;

static struct {
    pthread_mutex_t mu;
    int epfd;
    int wakefd;
    pthread_t tid;
    int started;
    int stop;
    mg_fdwait **fd_slots;
    size_t fd_cap;
} mg_netpoll = { PTHREAD_MUTEX_INITIALIZER, -1, -1, 0, 0, 0, NULL, 0u };

static void mg_netpoll_lock(void) { pthread_mutex_lock(&mg_netpoll.mu); }
static void mg_netpoll_unlock(void) { pthread_mutex_unlock(&mg_netpoll.mu); }

static void mg_netpoll_ensure_slot_locked(int fd) {
    if (fd < 0) return;
    size_t need = (size_t)fd + 1u;
    if (need <= mg_netpoll.fd_cap) return;
    size_t ncap = mg_netpoll.fd_cap ? mg_netpoll.fd_cap : 64u;
    while (ncap < need) ncap *= 2u;
    mg_fdwait **next = (mg_fdwait **)realloc(mg_netpoll.fd_slots, ncap * sizeof(mg_fdwait *));
    if (__builtin_expect(!next, 0)) mg_panic("out of memory");
    memset(next + mg_netpoll.fd_cap, 0, (ncap - mg_netpoll.fd_cap) * sizeof(mg_fdwait *));
    mg_netpoll.fd_slots = next;
    mg_netpoll.fd_cap = ncap;
}

static void mg_netpoll_arm_locked(int fd) {
    if (!mg_netpoll.started || fd < 0 || (size_t)fd >= mg_netpoll.fd_cap) return;
    uint32_t mask = 0u;
    for (mg_fdwait *it = mg_netpoll.fd_slots[fd]; it; it = it->next) {
        if (!it->delivered) mask |= it->events;
    }
    if (mask == 0u) return;
    struct epoll_event ev;
    memset(&ev, 0, sizeof(ev));
    ev.events = mask | (uint32_t)EPOLLONESHOT;
    ev.data.fd = fd;
    if (epoll_ctl(mg_netpoll.epfd, EPOLL_CTL_MOD, fd, &ev) != 0 && errno == ENOENT) {
        (void)epoll_ctl(mg_netpoll.epfd, EPOLL_CTL_ADD, fd, &ev);
    }
}

static void mg_netpoll_deliver(int fd, uint32_t events) {
    mg_netpoll_lock();
    if (fd < 0 || (size_t)fd >= mg_netpoll.fd_cap) {
        mg_netpoll_unlock();
        return;
    }
    if (events & (uint32_t)(EPOLLERR | EPOLLHUP)) {
        (void)epoll_ctl(mg_netpoll.epfd, EPOLL_CTL_DEL, fd, NULL);
    }
    int woke_any = 0;
    int remain = 0;
    pthread_mutex_lock(&mg_pool.mu);
    for (mg_fdwait *it = mg_netpoll.fd_slots[fd]; it; it = it->next) {
        if (it->delivered) continue;
        if ((events & it->events) || (events & (uint32_t)(EPOLLERR | EPOLLHUP | EPOLLRDHUP))) {
            it->delivered = 1;
            woke_any = 1;
            while (it->wq.head) {
                mg_fiber *f = it->wq.head;
                mg_waitq_remove_locked(&it->wq, f);
                mg_timer_clear_locked(f);
                f->park_id++;
                f->timed_out = 0;
                mg_fiber_wake_locked(f);
            }
        } else {
            remain = 1;
        }
    }
    pthread_mutex_unlock(&mg_pool.mu);
    if (remain && !(events & (uint32_t)(EPOLLERR | EPOLLHUP))) {
        mg_netpoll_arm_locked(fd);
    }
    (void)woke_any;
    mg_netpoll_unlock();
}

static MG_UNUSED void *mg_netpoll_main(void *raw) {
    (void)raw;
    struct epoll_event evs[64];
    for (;;) {
        int n = epoll_wait(mg_netpoll.epfd, evs, 64, -1);
        if (n < 0) {
            if (errno == EINTR) continue;
            break;
        }
        for (int i = 0; i < n; ++i) {
            int fd = evs[i].data.fd;
            if (fd == mg_netpoll.wakefd) {
                uint64_t tmp = 0u;
                ssize_t r = read(mg_netpoll.wakefd, &tmp, sizeof(tmp));
                (void)r;
                continue;
            }
            mg_netpoll_deliver(fd, evs[i].events);
        }
        mg_netpoll_lock();
        int stopping = mg_netpoll.stop;
        mg_netpoll_unlock();
        if (stopping) break;
    }
    return NULL;
}

static void mg_netpoll_init(void) {
    int epfd = epoll_create1(EPOLL_CLOEXEC);
    if (epfd < 0) return;
    int wakefd = eventfd(0, EFD_NONBLOCK | EFD_CLOEXEC);
    if (wakefd < 0) {
        close(epfd);
        return;
    }
    struct epoll_event ev;
    memset(&ev, 0, sizeof(ev));
    ev.events = (uint32_t)(EPOLLIN | EPOLLERR | EPOLLHUP);
    ev.data.fd = wakefd;
    if (epoll_ctl(epfd, EPOLL_CTL_ADD, wakefd, &ev) != 0) {
        close(wakefd);
        close(epfd);
        return;
    }
    mg_netpoll.epfd = epfd;
    mg_netpoll.wakefd = wakefd;
    mg_netpoll.stop = 0;
    pthread_attr_t attr;
    pthread_attr_init(&attr);
    pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED);
    if (pthread_create(&mg_netpoll.tid, &attr, mg_netpoll_main, NULL) != 0) {
        pthread_attr_destroy(&attr);
        close(wakefd);
        close(epfd);
        mg_netpoll.epfd = -1;
        mg_netpoll.wakefd = -1;
        return;
    }
    pthread_attr_destroy(&attr);
    mg_netpoll.started = 1;
}

#endif

static void mg_netpoll_stop_atexit(void) MG_UNUSED;

static void mg_netpoll_stop_atexit(void) {
#if defined(MG_FIBER_NATIVE)
    mg_netpoll_lock();
    if (mg_netpoll.started) {
        mg_netpoll.stop = 1;
        if (mg_netpoll.wakefd >= 0) {
            uint64_t one = 1u;
            ssize_t n = write(mg_netpoll.wakefd, &one, sizeof(one));
            (void)n;
        }
    }
    mg_netpoll_unlock();
#endif
}

static void mg_netpoll_start(void) MG_UNUSED;
static void mg_netpoll_forget_fd(int fd) MG_UNUSED;
static bool mg_await_fd(int fd, int want_write, int64_t timeout_ms) MG_UNUSED;

static void mg_netpoll_start(void) {
#if defined(MG_FIBER_NATIVE)
    pthread_once(&mg_netpoll_once, mg_netpoll_init);
#endif
}

static void mg_netpoll_forget_fd(int fd) {
#if defined(MG_FIBER_NATIVE)
    if (fd < 0) return;
    mg_netpoll_lock();
    if (mg_netpoll.started && mg_netpoll.epfd >= 0) {
        (void)epoll_ctl(mg_netpoll.epfd, EPOLL_CTL_DEL, fd, NULL);
    }
    if ((size_t)fd < mg_netpoll.fd_cap) {
        pthread_mutex_lock(&mg_pool.mu);
        for (mg_fdwait *it = mg_netpoll.fd_slots[fd]; it; it = it->next) {
            if (it->delivered) continue;
            it->delivered = 1;
            while (it->wq.head) {
                mg_fiber *f = it->wq.head;
                mg_waitq_remove_locked(&it->wq, f);
                mg_timer_clear_locked(f);
                f->park_id++;
                f->timed_out = 0;
                mg_fiber_wake_locked(f);
            }
        }
        pthread_mutex_unlock(&mg_pool.mu);
    }
    mg_netpoll_unlock();
#else
    (void)fd;
#endif
}

static bool mg_await_fd(int fd, int want_write, int64_t timeout_ms) {
    if (fd < 0) return false;
#if defined(MG_FIBER_NATIVE)
    if (mg_in_fiber()) {
        mg_netpoll_start();
        if (mg_netpoll.started) {
            mg_fdwait w;
            memset(&w, 0, sizeof(w));
            w.fd = fd;
            w.events = (uint32_t)(want_write ? EPOLLOUT : EPOLLIN)
                | (uint32_t)(EPOLLRDHUP | EPOLLERR | EPOLLHUP);
            int64_t deadline_ns = INT64_MAX;
            if (timeout_ms >= 0) {
                int64_t now = mg_mono_now_ns();
                int64_t add = timeout_ms > (INT64_MAX / INT64_C(1000000))
                    ? (INT64_MAX - now)
                    : timeout_ms * INT64_C(1000000);
                deadline_ns = (add > INT64_MAX - now) ? INT64_MAX : (now + add);
            }
            mg_waiter_enqueue_ns(&w.wq, deadline_ns);
            mg_netpoll_lock();
            mg_netpoll_ensure_slot_locked(fd);
            w.next = mg_netpoll.fd_slots[fd];
            mg_netpoll.fd_slots[fd] = &w;
            mg_netpoll_arm_locked(fd);
            mg_netpoll_unlock();
            (void)mg_waiter_suspend();
            int delivered = 0;
            mg_netpoll_lock();
            if ((size_t)fd < mg_netpoll.fd_cap) {
                for (mg_fdwait **ps = &mg_netpoll.fd_slots[fd]; *ps; ps = &(*ps)->next) {
                    if (*ps == &w) { *ps = w.next; break; }
                }
            }
            pthread_mutex_lock(&mg_pool.mu);
            delivered = w.delivered;
            while (w.wq.head) mg_waitq_remove_locked(&w.wq, w.wq.head);
            pthread_mutex_unlock(&mg_pool.mu);
            if (!delivered && (size_t)fd < mg_netpoll.fd_cap && mg_netpoll.fd_slots[fd]) {
                mg_netpoll_arm_locked(fd);
            }
            mg_netpoll_unlock();
            return delivered != 0;
        }
    }
#else
    (void)want_write;
#endif
    int64_t deadline_ns = INT64_MAX;
    if (timeout_ms >= 0) {
        int64_t now = mg_mono_now_ns();
        int64_t add = timeout_ms > (INT64_MAX / INT64_C(1000000))
            ? (INT64_MAX - now)
            : timeout_ms * INT64_C(1000000);
        deadline_ns = (add > INT64_MAX - now) ? INT64_MAX : (now + add);
    }
    for (;;) {
        int wait_ms = -1;
        if (deadline_ns != INT64_MAX) {
            int64_t rem = deadline_ns - mg_mono_now_ns();
            if (rem <= 0) return false;
            int64_t rem_ms = (rem + INT64_C(999999)) / INT64_C(1000000);
            wait_ms = rem_ms > 60000 ? 60000 : (int)rem_ms;
        }
        struct pollfd pfd;
        pfd.fd = fd;
        pfd.events = (short)(want_write ? POLLOUT : POLLIN);
        pfd.revents = 0;
        int pr = poll(&pfd, 1u, wait_ms);
        if (pr < 0) {
            if (errno == EINTR) continue;
            return false;
        }
        if (pr == 0) {
            if (deadline_ns != INT64_MAX && mg_mono_now_ns() >= deadline_ns) return false;
            continue;
        }
        if ((pfd.revents & POLLNVAL) != 0) return false;
        return true;
    }
}

MG_API mg_fiber *mg_fiber_spawn(void *(*entry)(void *), void *arg, const char *file, int64_t line) {
    (void)file;
    (void)line;
    mg_pool_start();
    __atomic_fetch_add(&mg_rt_fibers_spawned, UINT64_C(1), __ATOMIC_RELAXED);
#if defined(MG_TELEMETRY_ENABLED)
    mg_rt_fiber_spawned();
#endif
    mg_fiber *f = (mg_fiber *)calloc(1u, sizeof(mg_fiber));
    if (__builtin_expect(!f, 0)) mg_panic("out of memory");
    f->fn = entry;
    f->arg = arg;
    f->wake_at = INT64_MAX;
    f->timer_idx = -1;
    f->state = MG_F_RUNNABLE;
    mg_cond_init(&f->cv);
    mg_cond_init(&f->done_cv);
    f->arena = NULL;
    f->arena_pos = 0;
    f->arena_growth = NULL;
#if defined(MG_FIBER_NATIVE)
    size_t size = 0u;
    f->stack = mg_stack_acquire(&size);
    f->map = f->stack - (size_t)MG_FIBER_GUARD_BYTES;
    f->map_size = MG_FIBER_STACK_MAP_BYTES;
    f->stack_size = size;
    uintptr_t top = ((uintptr_t)(f->stack + size)) & ~(uintptr_t)15u;
    uint64_t *frame = (uint64_t *)(top - 72u);
    for (int i = 0; i < 9; ++i) frame[i] = 0u;
    frame[0] = ((uint64_t)0x037Fu << 32) | (uint64_t)0x1F80u;
    frame[7] = (uint64_t)(uintptr_t)&mg_fiber_trampoline;
    f->sp = (void *)frame;
    mg_fiber_queue(f);
#else
    if (pthread_create(&f->tid, NULL, mg_fiber_thread_main, f) != 0) mg_panic("cannot spawn thread");
#endif
    return f;
}

MG_API void mg_fiber_join(mg_fiber *f) {
    if (!f) return;
    __atomic_fetch_add(&f->join_refs, 1, __ATOMIC_ACQ_REL);
#if defined(MG_FIBER_NATIVE)
    if (mg_in_fiber()) {
        mg_fiber *me = mg_tls_cur_fiber();
        for (;;) {
            pthread_mutex_lock(&mg_pool.mu);
            if (f->state == MG_F_DONE) {
                pthread_mutex_unlock(&mg_pool.mu);
                break;
            }
            mg_waitq_push_locked(&f->join_wq, me);
            me->pending_wake = 0;
            me->timed_out = 0;
            me->wake_at = INT64_MAX;
            me->park_id++;
            mg_fiber_park_prep_locked(me);
            pthread_mutex_unlock(&mg_pool.mu);
            mg_fiber_park();
        }
    } else {
        pthread_mutex_lock(&mg_pool.mu);
        while (f->state != MG_F_DONE) (void)pthread_cond_wait(&f->done_cv, &mg_pool.mu);
        pthread_mutex_unlock(&mg_pool.mu);
    }
#else
    (void)pthread_join(f->tid, NULL);
    free(f->arena);
    f->arena = NULL;
#endif
    if (__atomic_sub_fetch(&f->join_refs, 1, __ATOMIC_ACQ_REL) != 0) return;
    pthread_cond_destroy(&f->cv);
    pthread_cond_destroy(&f->done_cv);
    free(f);
}

#if !defined(MAGIC_BLOCKING_THREADS)
#define MAGIC_BLOCKING_THREADS (-1)
#endif

typedef struct mg_block_job {
    void (*fn)(void *);
    void *arg;
    mg_waitq wq;
    int inflight;
    int done;
    struct mg_block_job *next;
} mg_block_job;

#define MG_BLOCKING_MAX_QUEUE 256
#define MG_BLOCKING_RETRY_NS INT64_C(10000000)

static struct {
    pthread_mutex_t mu;
    pthread_cond_t cv;
    pthread_cond_t space_cv;
    mg_waitq space_wq;
    mg_block_job *head;
    mg_block_job *tail;
    int queued;
    int started;
    int nthreads;
} mg_blocking = { PTHREAD_MUTEX_INITIALIZER, PTHREAD_COND_INITIALIZER, PTHREAD_COND_INITIALIZER, { NULL, NULL }, NULL, NULL, 0, 0, 0 };

static void mg_blocking_space_wake_one(void) {
    bool woke = false;
    MG_POOL_LOCK();
    mg_fiber *f = mg_blocking.space_wq.head;
    if (f) {
        mg_waitq_remove_locked(&mg_blocking.space_wq, f);
        mg_timer_unlink_locked(f);
        f->park_id++;
        f->wake_at = INT64_MAX;
        f->timed_out = 0;
        mg_fiber_wake_locked(f);
        woke = true;
    }
    MG_POOL_UNLOCK();
    if (!woke) (void)pthread_cond_signal(&mg_blocking.space_cv);
}

static int mg_blocking_thread_count(void) {
    int configured = (int)(MAGIC_BLOCKING_THREADS);
    if (configured > 0) return configured;
    long n = sysconf(_SC_NPROCESSORS_ONLN);
    if (n < 4) n = 4;
    if (n > 16) n = 16;
    return (int)n;
}

static void *mg_blocking_main(void *raw) {
    (void)raw;
    for (;;) {
        pthread_mutex_lock(&mg_blocking.mu);
        while (!mg_blocking.head) (void)pthread_cond_wait(&mg_blocking.cv, &mg_blocking.mu);
        mg_block_job *j = mg_blocking.head;
        mg_blocking.head = j->next;
        if (!mg_blocking.head) mg_blocking.tail = NULL;
        if (mg_blocking.queued > 0) mg_blocking.queued--;
        pthread_mutex_unlock(&mg_blocking.mu);
        mg_blocking_space_wake_one();
        j->fn(j->arg);
        MG_POOL_LOCK();
        j->done = 1;
        while (j->wq.head) {
            mg_fiber *f = j->wq.head;
            mg_waitq_remove_locked(&j->wq, f);
            mg_timer_unlink_locked(f);
            f->park_id++;
            f->timed_out = 0;
            f->wake_at = INT64_MAX;
            mg_fiber_wake_locked(f);
        }
        MG_POOL_UNLOCK();
        if (__atomic_sub_fetch(&j->inflight, 1, __ATOMIC_ACQ_REL) == 0) free(j);
    }
    return NULL;
}

static void mg_blocking_start(void) {
    if (__atomic_load_n(&mg_blocking.started, __ATOMIC_ACQUIRE)) return;
    pthread_mutex_lock(&mg_blocking.mu);
    if (!mg_blocking.started) {
        int want = mg_blocking_thread_count();
        mg_blocking.nthreads = want;
        for (int i = 0; i < want; ++i) {
            pthread_t tid;
            pthread_attr_t attr;
            pthread_attr_init(&attr);
            pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED);
            if (pthread_create(&tid, &attr, mg_blocking_main, NULL) != 0) mg_panic("cannot spawn thread");
            pthread_attr_destroy(&attr);
        }
        __atomic_store_n(&mg_blocking.started, 1, __ATOMIC_RELEASE);
    }
    pthread_mutex_unlock(&mg_blocking.mu);
}

static inline int64_t mg_block_deadline(mg_fiber *f) {
    int64_t d = f ? __atomic_load_n(&f->block_deadline_ns, __ATOMIC_ACQUIRE) : 0;
    return d > 0 ? d : INT64_MAX;
}

static inline bool mg_block_aborted(mg_fiber *f, int64_t deadline_ns) {
    if (__atomic_load_n(&f->cancel, __ATOMIC_ACQUIRE) != 0) return true;
    if (deadline_ns != INT64_MAX && mg_mono_now_ns() >= deadline_ns) return true;
    return false;
}

static inline int64_t mg_block_retry_deadline(int64_t deadline_ns) {
    int64_t retry = mg_mono_now_ns() + MG_BLOCKING_RETRY_NS;
    return retry < deadline_ns ? retry : deadline_ns;
}

MG_API void mg_fiber_cancel(mg_fiber *f) {
    if (!f) return;
    __atomic_store_n(&f->cancel, 1, __ATOMIC_RELEASE);
    MG_POOL_LOCK();
    mg_timer_unlink_locked(f);
    f->wake_at = INT64_MAX;
    f->timed_out = 1;
    f->park_id++;
    if (f->waitq) mg_waitq_remove_locked(f->waitq, f);
    mg_fiber_wake_locked(f);
    MG_POOL_UNLOCK();
}

MG_API void mg_fiber_set_deadline(mg_fiber *f, int64_t deadline_ns) {
    if (!f) return;
    __atomic_store_n(&f->block_deadline_ns, deadline_ns, __ATOMIC_RELEASE);
}

static mg_block_job *mg_blocking_unqueue(mg_block_job *target) {
    mg_block_job *found = NULL;
    pthread_mutex_lock(&mg_blocking.mu);
    mg_block_job *prev = NULL;
    mg_block_job *cur = mg_blocking.head;
    while (cur && cur != target) {
        prev = cur;
        cur = cur->next;
    }
    if (cur) {
        found = cur;
        if (prev) prev->next = cur->next;
        else mg_blocking.head = cur->next;
        if (mg_blocking.tail == cur) mg_blocking.tail = prev;
        if (mg_blocking.queued > 0) mg_blocking.queued--;
        cur->next = NULL;
    }
    pthread_mutex_unlock(&mg_blocking.mu);
    return found;
}

static void mg_blocking_run(void (*fn)(void *), void *arg) {
    if (!fn) return;
    if (!mg_in_fiber()) {
        fn(arg);
        return;
    }
    mg_fiber *self = mg_tls_cur_fiber();
    int64_t deadline_ns = mg_block_deadline(self);
    if (mg_block_aborted(self, deadline_ns)) {
        __atomic_store_n(&self->cancel, 0, __ATOMIC_RELEASE);
        return;
    }
    mg_blocking_start();
    mg_block_job *j = (mg_block_job *)calloc(1u, sizeof(mg_block_job));
    if (!j) mg_panic("out of memory");
    j->fn = fn;
    j->arg = arg;
    j->inflight = 2;
    bool queued = false;
    for (;;) {
        if (mg_block_aborted(self, deadline_ns)) break;
        MG_POOL_LOCK();
        pthread_mutex_lock(&mg_blocking.mu);
        if (mg_blocking.queued < MG_BLOCKING_MAX_QUEUE) {
            if (mg_blocking.tail) mg_blocking.tail->next = j;
            else mg_blocking.head = j;
            mg_blocking.tail = j;
            mg_blocking.queued++;
            (void)pthread_cond_signal(&mg_blocking.cv);
            pthread_mutex_unlock(&mg_blocking.mu);
            MG_POOL_UNLOCK();
            queued = true;
            break;
        }
        pthread_mutex_unlock(&mg_blocking.mu);
        mg_park_prep_locked(self, &mg_blocking.space_wq, mg_block_retry_deadline(deadline_ns));
        MG_POOL_UNLOCK();
        mg_fiber_park();
    }
    if (!queued) {
        free(j);
        __atomic_store_n(&self->cancel, 0, __ATOMIC_RELEASE);
        return;
    }
    for (;;) {
        MG_POOL_LOCK();
        if (j->done) {
            if (self && self->waitq == &j->wq) mg_waitq_remove_locked(&j->wq, self);
            while (j->wq.head) mg_waitq_remove_locked(&j->wq, j->wq.head);
            MG_POOL_UNLOCK();
            break;
        }
        MG_POOL_UNLOCK();
        if (mg_block_aborted(self, deadline_ns) && mg_blocking_unqueue(j)) {
            MG_POOL_LOCK();
            if (self && self->waitq == &j->wq) mg_waitq_remove_locked(&j->wq, self);
            MG_POOL_UNLOCK();
            free(j);
            __atomic_store_n(&self->cancel, 0, __ATOMIC_RELEASE);
            return;
        }
        MG_POOL_LOCK();
        mg_park_prep_locked(self, &j->wq, mg_block_retry_deadline(deadline_ns));
        MG_POOL_UNLOCK();
        mg_fiber_park();
    }
    __atomic_store_n(&self->cancel, 0, __ATOMIC_RELEASE);
    if (__atomic_sub_fetch(&j->inflight, 1, __ATOMIC_ACQ_REL) == 0) free(j);
}

struct mg_fmutex {
    pthread_mutex_t mu;
    bool locked;
    mg_waitq wq;
    pthread_cond_t cv;
};

typedef struct mg_fmutex mg_fmutex;

static void mg_fmutex_init(mg_fmutex *m) {
    pthread_mutex_init(&m->mu, NULL);
    m->locked = false;
    m->wq.head = NULL;
    m->wq.tail = NULL;
    mg_cond_init(&m->cv);
}

static void mg_fmutex_destroy(mg_fmutex *m) {
    pthread_mutex_destroy(&m->mu);
    pthread_cond_destroy(&m->cv);
}

static void mg_fmutex_lock(mg_fmutex *m) {
    pthread_mutex_lock(&m->mu);
    while (m->locked) {
        if (mg_in_fiber()) mg_chan_park(&m->mu, &m->wq);
        else (void)pthread_cond_wait(&m->cv, &m->mu);
    }
    m->locked = true;
    pthread_mutex_unlock(&m->mu);
}

MG_API void mg_chan_wake_one(mg_waitq *wq, pthread_cond_t *cv) {
    bool woke_fiber = false;
    MG_POOL_LOCK();
    mg_fiber *f = wq->head;
    if (f) {
        mg_waitq_remove_locked(wq, f);
        mg_timer_unlink_locked(f);
        f->park_id++;
        f->wake_at = INT64_MAX;
        f->timed_out = 0;
        mg_fiber_wake_locked(f);
        woke_fiber = true;
    }
    MG_POOL_UNLOCK();
    if (!woke_fiber) (void)pthread_cond_signal(cv);
}

static void mg_fmutex_unlock(mg_fmutex *m) {
    pthread_mutex_lock(&m->mu);
    m->locked = false;
    mg_chan_wake_one(&m->wq, &m->cv);
    pthread_mutex_unlock(&m->mu);
}
