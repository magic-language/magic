#include <dirent.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/statvfs.h>

#ifndef MG_TELEMETRY_ENABLED
#define MG_TELEMETRY_ENABLED 1
#endif
#define MG_TELEM_MAX_SHARDS 128u
#define MG_TELEM_BUCKETS 32u

typedef struct mg_telem_shard {
    _Alignas(64) _Atomic uint64_t fibers_spawned;
    _Atomic uint64_t fibers_done;
    _Atomic uint64_t alloc_calls;
    _Atomic uint64_t alloc_bytes;
    _Atomic uint64_t net_reqs;
    _Atomic uint64_t net_lat_us;
    _Atomic uint64_t hist_us[MG_TELEM_BUCKETS];
} mg_telem_shard;

static _Alignas(64) mg_telem_shard mg_telem_shards[MG_TELEM_MAX_SHARDS];
static _Atomic uint32_t mg_telem_shard_count = ATOMIC_VAR_INIT(UINT32_C(0));
static _Thread_local mg_telem_shard *mg_telem_self = NULL;

static inline uint64_t mg_telem_sat_add(uint64_t a, uint64_t b) {
    uint64_t sum = a + b;
    if (sum < a) return UINT64_MAX;
    return sum;
}

static inline uint64_t mg_telem_load(_Atomic uint64_t *slot) {
    return atomic_load_explicit(slot, memory_order_relaxed);
}

static inline void mg_telem_sat_inc(_Atomic uint64_t *slot) {
    uint64_t cur = atomic_load_explicit(slot, memory_order_relaxed);
    for (;;) {
        if (cur == UINT64_MAX) return;
        if (atomic_compare_exchange_weak_explicit(slot, &cur, cur + UINT64_C(1), memory_order_relaxed, memory_order_relaxed)) return;
    }
}

static inline void mg_telem_sat_add_to(_Atomic uint64_t *slot, uint64_t n) {
    if (!n) return;
    uint64_t cur = atomic_load_explicit(slot, memory_order_relaxed);
    for (;;) {
        uint64_t next = mg_telem_sat_add(cur, n);
        if (next == cur) return;
        if (atomic_compare_exchange_weak_explicit(slot, &cur, next, memory_order_relaxed, memory_order_relaxed)) return;
    }
}

static inline mg_telem_shard *mg_telem_self_shard(void) {
    mg_telem_shard *s = mg_telem_self;
    if (__builtin_expect(!s, 0)) {
        uint32_t idx = atomic_fetch_add_explicit(&mg_telem_shard_count, UINT32_C(1), memory_order_relaxed);
        s = &mg_telem_shards[idx % MG_TELEM_MAX_SHARDS];
        mg_telem_self = s;
    }
    return s;
}

static inline uint32_t mg_telem_lat_bucket(uint64_t us) {
    uint32_t b = us ? (63u - (uint32_t)__builtin_clzll(us)) : 0u;
    return b < MG_TELEM_BUCKETS ? b : MG_TELEM_BUCKETS - 1u;
}

static inline void mg_telem_record_lat_us(uint64_t us) {
    mg_telem_shard *shard = mg_telem_self_shard();
    uint32_t slot = mg_telem_lat_bucket(us);
    mg_telem_sat_inc(&shard->hist_us[slot]);
}

static inline void mg_telem_count_fiber_spawned(void) {
    mg_telem_sat_inc(&mg_telem_self_shard()->fibers_spawned);
}

static inline void mg_telem_count_fiber_done(void) {
    mg_telem_sat_inc(&mg_telem_self_shard()->fibers_done);
}

static inline void mg_telem_count_alloc(uint64_t bytes) {
    mg_telem_shard *shard = mg_telem_self_shard();
    mg_telem_sat_inc(&shard->alloc_calls);
    mg_telem_sat_add_to(&shard->alloc_bytes, bytes);
}

static inline void mg_telem_count_net_req(uint64_t latency_us) {
    mg_telem_shard *shard = mg_telem_self_shard();
    mg_telem_sat_inc(&shard->net_reqs);
    mg_telem_sat_add_to(&shard->net_lat_us, latency_us);
}

MG_API void mg_rt_record_alloc(uint64_t bytes) {
    mg_telem_count_alloc(bytes);
}

MG_API void mg_rt_record_net_req(uint64_t latency_us) {
    mg_telem_count_net_req(latency_us);
    mg_telem_record_lat_us(latency_us);
}

MG_API void mg_rt_record_latency_us(uint64_t us) {
    mg_telem_record_lat_us(us);
}

MG_API void mg_rt_fiber_spawned(void) {
    mg_telem_count_fiber_spawned();
}

MG_API void mg_rt_fiber_done(void) {
    mg_telem_count_fiber_done();
}

static __attribute__((cold)) uint64_t mg_telem_status_kb(const char *key) {
    FILE *f = fopen("/proc/self/status", "r");
    if (!f) return 0;
    char line[256];
    uint64_t val = 0;
    size_t klen = strlen(key);
    while (fgets(line, (int)sizeof line, f)) {
        if (strncmp(line, key, klen) != 0) continue;
        const char *p = line + klen;
        while (*p == ' ' || *p == '\t' || *p == ':') p++;
        val = (uint64_t)strtoull(p, NULL, 10);
        break;
    }
    fclose(f);
    return val;
}

static __attribute__((cold)) void mg_telem_mem_kb(uint64_t *rss_kb, uint64_t *peak_rss_kb) {
    uint64_t rss = mg_telem_status_kb("VmRSS:");
    uint64_t hwm = mg_telem_status_kb("VmHWM:");
    if (!rss || !hwm) {
        struct rusage ru;
        if (getrusage(RUSAGE_SELF, &ru) == 0 && ru.ru_maxrss > 0) {
            if (!rss) rss = (uint64_t)ru.ru_maxrss;
            if (!hwm) hwm = (uint64_t)ru.ru_maxrss;
        }
    }
    *rss_kb = rss;
    *peak_rss_kb = hwm;
}

static __attribute__((cold)) void mg_telem_cpu_ms(uint64_t *user_ms, uint64_t *sys_ms) {
    struct rusage ru;
    if (getrusage(RUSAGE_SELF, &ru) != 0) {
        *user_ms = 0;
        *sys_ms = 0;
        return;
    }
    *user_ms = (uint64_t)ru.ru_utime.tv_sec * UINT64_C(1000) + (uint64_t)((unsigned long)ru.ru_utime.tv_usec / 1000uL);
    *sys_ms = (uint64_t)ru.ru_stime.tv_sec * UINT64_C(1000) + (uint64_t)((unsigned long)ru.ru_stime.tv_usec / 1000uL);
}

static __attribute__((cold)) uint64_t mg_telem_open_fds(void) {
    DIR *d = opendir("/proc/self/fd");
    if (!d) return 0;
    uint64_t n = 0;
    struct dirent *e;
    while ((e = readdir(d)) != NULL) {
        if (e->d_name[0] == '.') continue;
        n++;
    }
    closedir(d);
    return n > 0 ? n - 1u : 0u;
}

static __attribute__((cold)) uint64_t mg_telem_fd_limit(void) {
    struct rlimit rl;
    if (getrlimit(RLIMIT_NOFILE, &rl) != 0) return 0;
    if (rl.rlim_cur == RLIM_INFINITY) return 0;
    return (uint64_t)rl.rlim_cur;
}

static __attribute__((cold)) void mg_telem_disk_mb(uint64_t *free_mb, uint64_t *total_mb) {
    struct statvfs sv;
    if (statvfs(".", &sv) != 0) {
        *free_mb = 0;
        *total_mb = 0;
        return;
    }
    uint64_t unit = sv.f_frsize ? (uint64_t)sv.f_frsize : UINT64_C(4096);
    *free_mb = (uint64_t)sv.f_bavail * unit / UINT64_C(1048576);
    *total_mb = (uint64_t)sv.f_blocks * unit / UINT64_C(1048576);
}

static __attribute__((cold)) uint64_t mg_telem_percentile_us(const uint64_t *hist, uint64_t total, uint64_t num, uint64_t den) {
    if (!total || !num || !den) return 0;
    uint64_t q = total / den;
    uint64_t r = total % den;
    uint64_t target = q * num + (r * num + den - 1u) / den;
    if (!target) target = 1;
    uint64_t acc = 0;
    for (uint32_t b = 0; b < MG_TELEM_BUCKETS; ++b) {
        acc = mg_telem_sat_add(acc, hist[b]);
        if (acc >= target) {
            if (b >= 63u) return UINT64_MAX;
            return (UINT64_C(1) << (b + 1u)) - 1u;
        }
    }
    return (UINT64_C(1) << MG_TELEM_BUCKETS) - 1u;
}

MG_API __attribute__((cold)) mg_str mg_runtime_stats_json(void) {
    uint64_t fibers_spawned = 0, fibers_done = 0, alloc_calls = 0, alloc_bytes = 0, net_reqs = 0;
    uint64_t hist[MG_TELEM_BUCKETS];
    memset(hist, 0, sizeof hist);
    uint32_t active = atomic_load_explicit(&mg_telem_shard_count, memory_order_relaxed);
    if (active > MG_TELEM_MAX_SHARDS) active = MG_TELEM_MAX_SHARDS;
    for (uint32_t i = 0; i < active; ++i) {
        mg_telem_shard *s = &mg_telem_shards[i];
        fibers_spawned = mg_telem_sat_add(fibers_spawned, mg_telem_load(&s->fibers_spawned));
        fibers_done = mg_telem_sat_add(fibers_done, mg_telem_load(&s->fibers_done));
        alloc_calls = mg_telem_sat_add(alloc_calls, mg_telem_load(&s->alloc_calls));
        alloc_bytes = mg_telem_sat_add(alloc_bytes, mg_telem_load(&s->alloc_bytes));
        net_reqs = mg_telem_sat_add(net_reqs, mg_telem_load(&s->net_reqs));
        for (uint32_t b = 0; b < MG_TELEM_BUCKETS; ++b) {
            hist[b] = mg_telem_sat_add(hist[b], mg_telem_load(&s->hist_us[b]));
        }
    }
    uint64_t total_lat = 0;
    for (uint32_t b = 0; b < MG_TELEM_BUCKETS; ++b) total_lat = mg_telem_sat_add(total_lat, hist[b]);
    uint64_t lat_p50 = mg_telem_percentile_us(hist, total_lat, 50u, 100u);
    uint64_t lat_p99 = mg_telem_percentile_us(hist, total_lat, 99u, 100u);
    uint64_t rss_kb = 0, peak_rss_kb = 0, cpu_user_ms = 0, cpu_sys_ms = 0, disk_free_mb = 0, disk_total_mb = 0;
    mg_telem_mem_kb(&rss_kb, &peak_rss_kb);
    mg_telem_cpu_ms(&cpu_user_ms, &cpu_sys_ms);
    uint64_t open_fds = mg_telem_open_fds();
    uint64_t fd_limit = mg_telem_fd_limit();
    mg_telem_disk_mb(&disk_free_mb, &disk_total_mb);
    char buf[768];
    int written = snprintf(
        buf,
        sizeof buf,
        "{\"rss_kb\":%llu,\"peak_rss_kb\":%llu,\"cpu_user_ms\":%llu,\"cpu_sys_ms\":%llu,\"open_fds\":%llu,\"fd_limit\":%llu,"
        "\"disk_free_mb\":%llu,\"disk_total_mb\":%llu,\"fibers_spawned\":%llu,\"fibers_done\":%llu,\"alloc_calls\":%llu,"
        "\"alloc_bytes\":%llu,\"net_reqs\":%llu,\"lat_p50_us\":%llu,\"lat_p99_us\":%llu}",
        (unsigned long long)rss_kb,
        (unsigned long long)peak_rss_kb,
        (unsigned long long)cpu_user_ms,
        (unsigned long long)cpu_sys_ms,
        (unsigned long long)open_fds,
        (unsigned long long)fd_limit,
        (unsigned long long)disk_free_mb,
        (unsigned long long)disk_total_mb,
        (unsigned long long)fibers_spawned,
        (unsigned long long)fibers_done,
        (unsigned long long)alloc_calls,
        (unsigned long long)alloc_bytes,
        (unsigned long long)net_reqs,
        (unsigned long long)lat_p50,
        (unsigned long long)lat_p99);
    if (written < 0) return mg_str_from_static("{}", 2);
    int64_t len = (int64_t)written;
    if (len > (int64_t)sizeof buf - 1) len = (int64_t)sizeof buf - 1;
    return mg_str_from_bytes(buf, len);
}
