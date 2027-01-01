#include <dirent.h>
#include <poll.h>
#include <signal.h>
#include <spawn.h>
#include <sys/wait.h>

extern char **environ;

static volatile sig_atomic_t mg_stop_flag = 0;
static int mg_stop_installed = 0;

static void mg_stop_signal_handler(int sig) {
    (void)sig;
    mg_stop_flag = 1;
}

MG_API bool mg_signal_should_stop(void) {
    if (__atomic_exchange_n(&mg_stop_installed, 1, __ATOMIC_ACQ_REL) == 0) {
        struct sigaction sa;
        memset(&sa, 0, sizeof(sa));
        sa.sa_handler = mg_stop_signal_handler;
        sigemptyset(&sa.sa_mask);
        sa.sa_flags = SA_RESETHAND;
        (void)sigaction(SIGINT, &sa, NULL);
        (void)sigaction(SIGTERM, &sa, NULL);
    }
    return mg_stop_flag != 0;
}

static const char *mg_rand_fill(uint8_t *buf, size_t n) {
    if (n == 0) return NULL;
    int fd = open("/dev/urandom", O_RDONLY | O_CLOEXEC);
    if (fd < 0) return "urandom open failed";
    size_t got = 0;
    while (got < n) {
        ssize_t r = read(fd, buf + got, n - got);
        if (r < 0 && errno == EINTR) continue;
        if (r <= 0) {
            close(fd);
            return "urandom read failed";
        }
        got += (size_t)r;
    }
    close(fd);
    return NULL;
}

MG_API const char *mg_rand_bytes_raw(int64_t n, uint8_t **out_data, int64_t *out_len) {
    if (n < 0 || n > 1048576) return "rand_bytes length out of range (0..=1048576)";
    if (n == 0) {
        *out_data = NULL;
        *out_len = 0;
        return NULL;
    }
    uint8_t *buf = (uint8_t *)malloc((size_t)n);
    if (__builtin_expect(!buf, 0)) return "out of memory";
    const char *err = mg_rand_fill(buf, (size_t)n);
    if (err) {
        free(buf);
        return err;
    }
    *out_data = buf;
    *out_len = n;
    return NULL;
}

MG_API uint64_t mg_rand_u64(void) {
    uint8_t buf[8];
    const char *err = mg_rand_fill(buf, 8u);
    if (__builtin_expect(err != NULL, 0)) mg_panic(err);
    uint64_t v = 0;
    for (int i = 0; i < 8; ++i) {
        v |= ((uint64_t)buf[i]) << (i * 8);
    }
    return v;
}

MG_API const char *mg_fs_mkdir_all(mg_str path) {
    int64_t len = mg_str_len(path);
    if (len <= 0) return "invalid path";
    char *p = mg_path(path);
    if (!p) return "invalid path";
    size_t slen = strlen(p);
    while (slen > 1u && p[slen - 1u] == '/') {
        p[--slen] = '\0';
    }
    for (size_t i = 1u; i <= slen; ++i) {
        if (p[i] == '/' || p[i] == '\0') {
            char saved = p[i];
            p[i] = '\0';
            if (mkdir(p, 0755) != 0) {
                if (errno == EEXIST) {
                    struct stat st;
                    if (stat(p, &st) != 0 || !S_ISDIR(st.st_mode)) {
                        free(p);
                        return "mkdir failed";
                    }
                } else {
                    free(p);
                    return "mkdir failed";
                }
            }
            p[i] = saved;
        }
    }
    free(p);
    return NULL;
}

static int mg_sys_str_cmp(const void *x, const void *y) {
    mg_str a = *(const mg_str *)x;
    mg_str b = *(const mg_str *)y;
    return mg_str_compare(a, b);
}

MG_API const char *mg_fs_list_dir_raw(mg_str path, mg_str **out_items, int64_t *out_len) {
    int64_t plen = mg_str_len(path);
    if (plen <= 0) return "cannot read directory";
    char *p = mg_path(path);
    if (!p) return "cannot read directory";
    DIR *dir = opendir(p);
    free(p);
    if (!dir) return "cannot read directory";
    mg_str *items = NULL;
    size_t len = 0, cap = 0;
    for (;;) {
        errno = 0;
        struct dirent *ent = readdir(dir);
        if (!ent) {
            if (errno != 0) {
                for (size_t j = 0; j < len; ++j) mg_release_str(items[j]);
                free(items);
                closedir(dir);
                return "cannot read directory";
            }
            break;
        }
        const char *name = ent->d_name;
        if ((name[0] == '.' && name[1] == '\0') || (name[0] == '.' && name[1] == '.' && name[2] == '\0')) {
            continue;
        }
        if (len == cap) {
            size_t next_cap = cap ? cap * 2u : 16u;
            mg_str *next = (mg_str *)realloc(items, next_cap * sizeof(mg_str));
            if (!next) {
                for (size_t j = 0; j < len; ++j) mg_release_str(items[j]);
                free(items);
                closedir(dir);
                return "out of memory";
            }
            items = next;
            cap = next_cap;
        }
        items[len++] = mg_str_from_bytes(name, (int64_t)strlen(name));
    }
    closedir(dir);
    if (len > 1u) {
        qsort(items, len, sizeof(mg_str), mg_sys_str_cmp);
    }
    *out_items = items;
    *out_len = (int64_t)len;
    return NULL;
}

MG_API bool mg_fs_is_dir(mg_str path) {
    if (mg_str_len(path) <= 0) return false;
    char *p = mg_path(path);
    if (!p) return false;
    struct stat st;
    bool ok = (stat(p, &st) == 0) && S_ISDIR(st.st_mode);
    free(p);
    return ok;
}

MG_API const char *mg_fs_stat_size(mg_str path, int64_t *out) {
    if (mg_str_len(path) <= 0) return "stat failed";
    char *p = mg_path(path);
    if (!p) return "stat failed";
    struct stat st;
    int rc = stat(p, &st);
    free(p);
    if (rc != 0) return "stat failed";
    *out = (int64_t)st.st_size;
    return NULL;
}

MG_API const char *mg_fs_chmod(mg_str path, int64_t mode) {
    if (mg_str_len(path) <= 0) return "invalid path";
    if (mode < 0 || mode > 07777) return "invalid mode";
    char *p = mg_path(path);
    if (!p) return "invalid path";
    int rc = chmod(p, (mode_t)mode);
    free(p);
    if (rc != 0) return "chmod failed";
    return NULL;
}

static uint64_t mg_fs_tmp_seq = 0;

static const char *mg_fs_write_atomic_mode(mg_str path, const uint8_t *data, int64_t len, mode_t mode, int64_t *out) {
    int64_t plen = mg_str_len(path);
    if (plen <= 0) return "invalid path";
    char *dst = mg_path(path);
    if (!dst) return "invalid path";
    size_t dlen = strlen(dst);
    if (dlen == 0 || dst[dlen - 1u] == '/') {
        free(dst);
        return "invalid path";
    }
    const char *slash = strrchr(dst, '/');
    size_t dir_len = slash ? (size_t)(slash - dst) + 1u : 0u;
    const char *base = slash ? (slash + 1u) : dst;
    if (base[0] == '\0' || (base[0] == '.' && (base[1] == '\0' || (base[1] == '.' && base[2] == '\0')))) {
        free(dst);
        return "invalid path";
    }
    char *tmp = (char *)malloc(dir_len + 80u);
    if (!tmp) {
        free(dst);
        return "out of memory";
    }
    int fd = -1;
    pid_t pid = getpid();
    for (int attempt = 0; attempt < 64; ++attempt) {
        uint64_t seq = __atomic_fetch_add(&mg_fs_tmp_seq, 1u, __ATOMIC_RELAXED);
        uint64_t rnd = 0;
        if (mg_rand_fill((uint8_t *)&rnd, sizeof(rnd)) != NULL) {
            struct timespec ts;
            clock_gettime(CLOCK_MONOTONIC, &ts);
            rnd = ((uint64_t)ts.tv_sec << 32) ^ (uint64_t)ts.tv_nsec ^ seq;
        }
        if (dir_len > 0) memcpy(tmp, dst, dir_len);
        snprintf(
            tmp + dir_len,
            80u,
            ".mg_tmp_%lld_%llu_%016llx",
            (long long)pid,
            (unsigned long long)seq,
            (unsigned long long)rnd
        );
        fd = open(tmp, O_CREAT | O_EXCL | O_RDWR | O_CLOEXEC, mode);
        if (fd >= 0) break;
        if (errno == EEXIST) continue;
        free(tmp);
        free(dst);
        return "cannot create file";
    }
    if (fd < 0) {
        free(tmp);
        free(dst);
        return "cannot create file";
    }
    int64_t written = 0;
    while (written < len) {
        ssize_t w = write(fd, data + written, (size_t)(len - written));
        if (w < 0 && errno == EINTR) continue;
        if (w <= 0) {
            close(fd);
            (void)unlink(tmp);
            free(tmp);
            free(dst);
            return "cannot write file";
        }
        written += (int64_t)w;
    }
    if (fsync(fd) != 0) {
        close(fd);
        (void)unlink(tmp);
        free(tmp);
        free(dst);
        return "fsync failed";
    }
    if (close(fd) != 0) {
        (void)unlink(tmp);
        free(tmp);
        free(dst);
        return "cannot write file";
    }
    if (rename(tmp, dst) != 0) {
        (void)unlink(tmp);
        free(tmp);
        free(dst);
        return "cannot rename file";
    }
    free(tmp);
    free(dst);
    *out = written;
    return NULL;
}

MG_API const char *mg_fs_create_private(mg_str path, const uint8_t *data, int64_t len, int64_t *out) {
    return mg_fs_write_atomic_mode(path, data, len, 0600, out);
}

MG_API const char *mg_fs_write_atomic(mg_str path, const uint8_t *data, int64_t len, int64_t *out) {
    return mg_fs_write_atomic_mode(path, data, len, 0644, out);
}

#define MG_EXEC_DEFAULT_MAX_BYTES (16u * 1024u * 1024u)

static inline int64_t mg_exec_now_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * INT64_C(1000000000) + (int64_t)ts.tv_nsec;
}

static inline int64_t mg_exec_deadline_ns(int64_t timeout_ms) {
    if (timeout_ms <= 0) return 0;
    int64_t now = mg_exec_now_ns();
    if (timeout_ms > (INT64_MAX - now) / INT64_C(1000000)) return INT64_MAX;
    return now + timeout_ms * INT64_C(1000000);
}

static bool mg_exec_append_bounded(uint8_t **buf, size_t *len, size_t *cap, const uint8_t *src, size_t n, size_t max_bytes) {
    if (n == 0 || *len >= max_bytes) return true;
    size_t avail = max_bytes - *len;
    size_t take = n < avail ? n : avail;
    if (*len + take > *cap) {
        size_t next_cap = *cap ? *cap : 4096u;
        while (next_cap < *len + take) {
            if (next_cap > (size_t)INT64_MAX / 2u) return false;
            next_cap *= 2u;
        }
        if (next_cap > max_bytes) next_cap = max_bytes;
        uint8_t *next = (uint8_t *)realloc(*buf, next_cap);
        if (!next) return false;
        *buf = next;
        *cap = next_cap;
    }
    memcpy(*buf + *len, src, take);
    *len += take;
    return true;
}

static char **mg_exec_build_envp(const mg_str *env_keys, const mg_str *env_vals, int64_t env_count, bool clean_env) {
    if (!clean_env && env_count <= 0) return NULL;
    size_t existing = 0;
    if (!clean_env && environ) {
        while (environ[existing]) existing++;
    }
    char **envp = (char **)calloc(existing + (size_t)env_count + 1u, sizeof(char *));
    if (!envp) return NULL;
    size_t out = 0;
    if (!clean_env) {
        for (size_t i = 0; i < existing; ++i) {
            const char *entry = environ[i];
            const char *eq = strchr(entry, '=');
            size_t eklen = eq ? (size_t)(eq - entry) : strlen(entry);
            bool overridden = false;
            for (int64_t j = 0; j < env_count; ++j) {
                if ((size_t)mg_str_len(env_keys[j]) == eklen && memcmp(entry, mg_str_ptr(&env_keys[j]), eklen) == 0) {
                    overridden = true;
                    break;
                }
            }
            if (!overridden) {
                size_t elen = strlen(entry);
                char *copy = (char *)malloc(elen + 1u);
                if (!copy) {
                    for (size_t k = 0; k < out; ++k) free(envp[k]);
                    free(envp);
                    return NULL;
                }
                memcpy(copy, entry, elen + 1u);
                envp[out++] = copy;
            }
        }
    }
    for (int64_t j = 0; j < env_count; ++j) {
        size_t kl = (size_t)mg_str_len(env_keys[j]);
        size_t vl = (size_t)mg_str_len(env_vals[j]);
        char *kv = (char *)malloc(kl + 1u + vl + 1u);
        if (!kv) {
            for (size_t k = 0; k < out; ++k) free(envp[k]);
            free(envp);
            return NULL;
        }
        memcpy(kv, mg_str_ptr(&env_keys[j]), kl);
        kv[kl] = '=';
        if (vl > 0) memcpy(kv + kl + 1u, mg_str_ptr(&env_vals[j]), vl);
        kv[kl + 1u + vl] = '\0';
        envp[out++] = kv;
    }
    envp[out] = NULL;
    return envp;
}

static void mg_exec_free_strv(char **v) {
    if (!v) return;
    for (size_t i = 0; v[i]; ++i) free(v[i]);
    free(v);
}

typedef struct mg_exec_proc {
    int64_t id;
    pid_t pid;
    pid_t pgid;
    int in_fd;
    int out_fd;
    int err_fd;
    int wake_r;
    int wake_w;
    uint8_t *stdin_buf;
    size_t stdin_len;
    size_t stdin_off;
    uint8_t *out_keep;
    size_t out_keep_len;
    size_t out_keep_cap;
    uint8_t *err_keep;
    size_t err_keep_len;
    size_t err_keep_cap;
    bool killed;
    bool waiting;
    bool exited;
    bool reaped;
    bool retired;
    bool reap_lost;
    int wait_status;
    struct mg_exec_proc *next;
    struct mg_exec_proc *rprev;
    struct mg_exec_proc *rnext;
} mg_exec_proc;

#define MG_EXEC_RETIRED_MAX 4096

static pthread_mutex_t mg_exec_mu = PTHREAD_MUTEX_INITIALIZER;
static pthread_mutex_t mg_exec_reap_mu = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t mg_exec_reap_cv = PTHREAD_COND_INITIALIZER;
static mg_exec_proc *mg_exec_procs = NULL;
static mg_exec_proc *mg_exec_retired_head = NULL;
static mg_exec_proc *mg_exec_retired_tail = NULL;
static size_t mg_exec_retired_count = 0;
static int64_t mg_exec_next_id = 0;
static int mg_exec_reaper_state = 0;

static void mg_exec_proc_free(mg_exec_proc *p);
static void mg_exec_unlink_locked(mg_exec_proc *target);
static void mg_exec_group_kill(pid_t pgid, pid_t pid);
static void mg_exec_retire_remove_locked(mg_exec_proc *p);
static void mg_exec_retired_trim_locked(void);

static void mg_exec_keep_drain(int fd, uint8_t **buf, size_t *len, size_t *cap) {
    if (fd < 0) return;
    uint8_t tmp[4096];
    for (;;) {
        ssize_t r = read(fd, tmp, sizeof(tmp));
        if (r > 0) {
            if (!mg_exec_append_bounded(buf, len, cap, tmp, (size_t)r, (size_t)MG_EXEC_DEFAULT_MAX_BYTES)) return;
            continue;
        }
        if (r < 0 && errno == EINTR) continue;
        return;
    }
}

static void mg_exec_retire_locked(mg_exec_proc *p) {
    if (p->in_fd >= 0) {
        close(p->in_fd);
        p->in_fd = -1;
    }
    if (p->out_fd >= 0) {
        mg_exec_keep_drain(p->out_fd, &p->out_keep, &p->out_keep_len, &p->out_keep_cap);
        close(p->out_fd);
        p->out_fd = -1;
    }
    if (p->err_fd >= 0) {
        mg_exec_keep_drain(p->err_fd, &p->err_keep, &p->err_keep_len, &p->err_keep_cap);
        close(p->err_fd);
        p->err_fd = -1;
    }
    free(p->stdin_buf);
    p->stdin_buf = NULL;
    p->stdin_len = 0;
    p->stdin_off = 0;
    if (p->wake_r >= 0) {
        close(p->wake_r);
        p->wake_r = -1;
    }
    if (p->wake_w >= 0) {
        close(p->wake_w);
        p->wake_w = -1;
    }
    if (p->retired) return;
    p->retired = true;
    p->rprev = NULL;
    p->rnext = mg_exec_retired_head;
    if (mg_exec_retired_head) {
        mg_exec_retired_head->rprev = p;
    } else {
        mg_exec_retired_tail = p;
    }
    mg_exec_retired_head = p;
    mg_exec_retired_count++;
}

static void mg_exec_retire_remove_locked(mg_exec_proc *p) {
    if (!p->retired) return;
    p->retired = false;
    if (p->rprev) {
        p->rprev->rnext = p->rnext;
    } else {
        mg_exec_retired_head = p->rnext;
    }
    if (p->rnext) {
        p->rnext->rprev = p->rprev;
    } else {
        mg_exec_retired_tail = p->rprev;
    }
    p->rprev = NULL;
    p->rnext = NULL;
    if (mg_exec_retired_count > 0) mg_exec_retired_count--;
}

static void mg_exec_retired_trim_locked(void) {
    while (mg_exec_retired_count > MG_EXEC_RETIRED_MAX) {
        mg_exec_proc *victim = NULL;
        for (mg_exec_proc *cur = mg_exec_retired_tail; cur; cur = cur->rprev) {
            if (!cur->waiting) {
                victim = cur;
                break;
            }
        }
        if (!victim) return;
        mg_exec_retire_remove_locked(victim);
        mg_exec_unlink_locked(victim);
        mg_exec_proc_free(victim);
    }
}

static void mg_exec_reap_probe_locked(mg_exec_proc *proc) {
    if (proc->reaped || proc->reap_lost || proc->pid <= 0) return;
    int st = 0;
    pid_t w = waitpid(proc->pid, &st, WNOHANG);
    if (w == proc->pid) {
        proc->reaped = true;
        proc->wait_status = st;
        proc->exited = true;
        if (!proc->waiting) mg_exec_retire_locked(proc);
    } else if (w < 0 && errno == ECHILD) {
        proc->reap_lost = true;
    }
}

static int mg_exec_reap_poll(mg_exec_proc *proc, int *out_status) {
    pthread_mutex_lock(&mg_exec_mu);
    mg_exec_reap_probe_locked(proc);
    int state = proc->reaped ? 1 : (proc->reap_lost ? -1 : 0);
    *out_status = proc->wait_status;
    pthread_mutex_unlock(&mg_exec_mu);
    return state;
}

static void *mg_exec_reaper_main(void *raw) {
    (void)raw;
    for (;;) {
        pthread_mutex_lock(&mg_exec_mu);
        for (mg_exec_proc *p = mg_exec_procs; p; p = p->next) {
            if (!p->waiting) mg_exec_reap_probe_locked(p);
        }
        mg_exec_retired_trim_locked();
        pthread_mutex_unlock(&mg_exec_mu);
        struct timespec ts;
        if (clock_gettime(CLOCK_REALTIME, &ts) != 0) {
            ts.tv_sec = 0;
            ts.tv_nsec = 2000000L;
        } else {
            ts.tv_nsec += 2000000L;
            if (ts.tv_nsec >= 1000000000L) {
                ts.tv_sec += 1;
                ts.tv_nsec -= 1000000000L;
            }
        }
        pthread_mutex_lock(&mg_exec_reap_mu);
        (void)pthread_cond_timedwait(&mg_exec_reap_cv, &mg_exec_reap_mu, &ts);
        pthread_mutex_unlock(&mg_exec_reap_mu);
    }
    return NULL;
}

static void mg_exec_reaper_ensure(void) {
    if (__atomic_load_n(&mg_exec_reaper_state, __ATOMIC_ACQUIRE) == 2) return;
    int expected = 0;
    if (__atomic_compare_exchange_n(&mg_exec_reaper_state, &expected, 1, false, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) {
        pthread_t tid;
        pthread_attr_t ta;
        bool started = false;
        if (pthread_attr_init(&ta) == 0) {
            (void)pthread_attr_setdetachstate(&ta, PTHREAD_CREATE_DETACHED);
            started = pthread_create(&tid, &ta, mg_exec_reaper_main, NULL) == 0;
            pthread_attr_destroy(&ta);
        }
        __atomic_store_n(&mg_exec_reaper_state, started ? 2 : 0, __ATOMIC_RELEASE);
        return;
    }
    while (__atomic_load_n(&mg_exec_reaper_state, __ATOMIC_ACQUIRE) == 1) {
        struct timespec ts;
        ts.tv_sec = 0;
        ts.tv_nsec = 100000;
        nanosleep(&ts, NULL);
    }
}

static void mg_exec_reaper_wake(void) {
    pthread_mutex_lock(&mg_exec_reap_mu);
    pthread_cond_broadcast(&mg_exec_reap_cv);
    pthread_mutex_unlock(&mg_exec_reap_mu);
}

static void mg_exec_dead_drain(void) {
    pthread_mutex_lock(&mg_exec_mu);
    mg_exec_retired_trim_locked();
    pthread_mutex_unlock(&mg_exec_mu);
}

static void mg_exec_group_kill(pid_t pgid, pid_t pid) {
    bool grouped = false;
    if (pgid > 0 && pgid == pid && kill(-pgid, SIGKILL) == 0) grouped = true;
    if (!grouped && pid > 0) (void)kill(pid, SIGKILL);
}

static void mg_exec_kill_unregistered(pid_t pgid, pid_t pid) {
    if (pid <= 0) return;
    mg_exec_group_kill(pgid, pid);
    while (waitpid(pid, NULL, 0) < 0 && errno == EINTR) {}
}

static void mg_exec_kill_locked(mg_exec_proc *proc) {
    if (!proc || proc->reaped || proc->reap_lost || proc->pid <= 0) return;
    mg_exec_group_kill(proc->pgid, proc->pid);
}

static void mg_exec_kill_proc(mg_exec_proc *proc) {
    if (!proc) return;
    pthread_mutex_lock(&mg_exec_mu);
    mg_exec_kill_locked(proc);
    pthread_mutex_unlock(&mg_exec_mu);
}

static const char *mg_exec_reap_bounded(mg_exec_proc *proc, int64_t grace_ms, int *out_status) {
    int64_t deadline = mg_exec_now_ns() + grace_ms * INT64_C(1000000);
    for (;;) {
        int st = 0;
        int state = mg_exec_reap_poll(proc, &st);
        if (state > 0) {
            mg_exec_dead_drain();
            *out_status = st;
            return NULL;
        }
        if (state < 0) return "cannot reap process";
        if (mg_exec_now_ns() >= deadline) break;
        struct timespec ts;
        ts.tv_sec = 0;
        ts.tv_nsec = 1000000;
        nanosleep(&ts, NULL);
    }
    mg_exec_kill_proc(proc);
    int64_t final_deadline = mg_exec_now_ns() + INT64_C(250000000);
    for (;;) {
        int st = 0;
        int state = mg_exec_reap_poll(proc, &st);
        if (state > 0) {
            mg_exec_dead_drain();
            *out_status = st;
            return NULL;
        }
        if (state < 0) return "cannot reap process";
        if (mg_exec_now_ns() >= final_deadline) break;
        struct timespec ts;
        ts.tv_sec = 0;
        ts.tv_nsec = 1000000;
        nanosleep(&ts, NULL);
    }
    return "cannot reap process";
}

static void mg_exec_proc_free(mg_exec_proc *p) {
    if (!p) return;
    if (p->in_fd >= 0) close(p->in_fd);
    if (p->out_fd >= 0) close(p->out_fd);
    if (p->err_fd >= 0) close(p->err_fd);
    if (p->wake_r >= 0) close(p->wake_r);
    if (p->wake_w >= 0) close(p->wake_w);
    free(p->stdin_buf);
    free(p->out_keep);
    free(p->err_keep);
    free(p);
}

MG_API void mg_sysops_cleanup(void) {
    pthread_mutex_lock(&mg_exec_mu);
    mg_exec_proc *head = mg_exec_procs;
    mg_exec_procs = NULL;
    mg_exec_retired_head = NULL;
    mg_exec_retired_tail = NULL;
    mg_exec_retired_count = 0;
    pthread_mutex_unlock(&mg_exec_mu);
    while (head) {
        mg_exec_proc *cur = head;
        head = cur->next;
        cur->next = NULL;
        cur->retired = false;
        cur->rprev = NULL;
        cur->rnext = NULL;
        if (cur->pid > 0 && !cur->reaped && !cur->reap_lost) {
            mg_exec_group_kill(cur->pgid, cur->pid);
            int64_t deadline = mg_exec_now_ns() + INT64_C(200000000);
            for (;;) {
                int st = 0;
                pid_t w = waitpid(cur->pid, &st, WNOHANG);
                if (w == cur->pid) break;
                if (w < 0 && errno == ECHILD) break;
                if (w < 0 && errno != EINTR) break;
                if (mg_exec_now_ns() >= deadline) break;
                struct timespec ts;
                ts.tv_sec = 0;
                ts.tv_nsec = 1000000;
                nanosleep(&ts, NULL);
            }
        }
        mg_exec_proc_free(cur);
    }
}

static void mg_exec_unlink_locked(mg_exec_proc *target) {
    mg_exec_proc **slot = &mg_exec_procs;
    while (*slot && *slot != target) slot = &(*slot)->next;
    if (*slot) *slot = target->next;
    target->next = NULL;
}

static const char *mg_exec_spawn_raw_impl(
    mg_str cmd,
    const mg_str *args,
    int64_t argc,
    mg_str cwd,
    const mg_str *env_keys,
    const mg_str *env_vals,
    int64_t env_count,
    bool clean_env,
    mg_str stdin_text,
    bool reserve_wait,
    int64_t *out_handle
) {
    int64_t clen = mg_str_len(cmd);
    if (clen <= 0) return "empty command";
    const char *cp = mg_str_ptr(&cmd);
    if (memchr(cp, '\0', (size_t)clen) != NULL) return "invalid argument: contains null byte";
    for (int64_t i = 0; i < argc; ++i) {
        int64_t alen = mg_str_len(args[i]);
        if (alen > 0 && memchr(mg_str_ptr(&args[i]), '\0', (size_t)alen) != NULL) {
            return "invalid argument: contains null byte";
        }
    }
    int64_t cwd_len = mg_str_len(cwd);
    char *cwd_z = NULL;
    if (cwd_len > 0) {
        const char *cwd_p = mg_str_ptr(&cwd);
        if (memchr(cwd_p, '\0', (size_t)cwd_len) != NULL) return "invalid argument: contains null byte";
        cwd_z = (char *)malloc((size_t)cwd_len + 1u);
        if (!cwd_z) return "out of memory";
        memcpy(cwd_z, cwd_p, (size_t)cwd_len);
        cwd_z[cwd_len] = '\0';
    }
    for (int64_t i = 0; i < env_count; ++i) {
        int64_t kl = mg_str_len(env_keys[i]);
        int64_t vl = mg_str_len(env_vals[i]);
        if (kl <= 0
            || memchr(mg_str_ptr(&env_keys[i]), '\0', (size_t)kl) != NULL
            || memchr(mg_str_ptr(&env_keys[i]), '=', (size_t)kl) != NULL
            || (vl > 0 && memchr(mg_str_ptr(&env_vals[i]), '\0', (size_t)vl) != NULL)) {
            free(cwd_z);
            return "invalid argument: contains null byte";
        }
    }
    char **child_env = NULL;
    if (clean_env || env_count > 0) {
        child_env = mg_exec_build_envp(env_keys, env_vals, env_count, clean_env);
        if (!child_env) {
            free(cwd_z);
            return "out of memory";
        }
    }
    char **argv = (char **)calloc((size_t)argc + 2u, sizeof(char *));
    if (!argv) {
        free(cwd_z);
        mg_exec_free_strv(child_env);
        return "out of memory";
    }
    argv[0] = (char *)malloc((size_t)clen + 1u);
    if (!argv[0]) {
        free(argv);
        free(cwd_z);
        mg_exec_free_strv(child_env);
        return "out of memory";
    }
    memcpy(argv[0], cp, (size_t)clen);
    argv[0][clen] = '\0';
    for (int64_t i = 0; i < argc; ++i) {
        int64_t alen = mg_str_len(args[i]);
        argv[i + 1] = (char *)malloc((size_t)alen + 1u);
        if (!argv[i + 1]) {
            for (int64_t j = 0; j <= i; ++j) free(argv[j]);
            free(argv);
            free(cwd_z);
            mg_exec_free_strv(child_env);
            return "out of memory";
        }
        if (alen > 0) memcpy(argv[i + 1], mg_str_ptr(&args[i]), (size_t)alen);
        argv[i + 1][alen] = '\0';
    }
    argv[argc + 1] = NULL;

    int in_pipe[2] = { -1, -1 };
    int out_pipe[2] = { -1, -1 };
    int err_pipe[2] = { -1, -1 };
    int wake_pipe[2] = { -1, -1 };
    if (pipe2(in_pipe, O_CLOEXEC) != 0 || pipe2(out_pipe, O_CLOEXEC) != 0
        || pipe2(err_pipe, O_CLOEXEC) != 0 || pipe2(wake_pipe, O_CLOEXEC) != 0) {
        if (in_pipe[0] >= 0) { close(in_pipe[0]); close(in_pipe[1]); }
        if (out_pipe[0] >= 0) { close(out_pipe[0]); close(out_pipe[1]); }
        if (err_pipe[0] >= 0) { close(err_pipe[0]); close(err_pipe[1]); }
        if (wake_pipe[0] >= 0) { close(wake_pipe[0]); close(wake_pipe[1]); }
        for (int64_t j = 0; j <= argc; ++j) free(argv[j]);
        free(argv);
        free(cwd_z);
        mg_exec_free_strv(child_env);
        return "pipe failed";
    }
    int *pipe_fdp[8];
    pipe_fdp[0] = &in_pipe[0];
    pipe_fdp[1] = &in_pipe[1];
    pipe_fdp[2] = &out_pipe[0];
    pipe_fdp[3] = &out_pipe[1];
    pipe_fdp[4] = &err_pipe[0];
    pipe_fdp[5] = &err_pipe[1];
    pipe_fdp[6] = &wake_pipe[0];
    pipe_fdp[7] = &wake_pipe[1];
    for (int i = 0; i < 8; ++i) {
        if (*pipe_fdp[i] > STDERR_FILENO) continue;
        int moved = fcntl(*pipe_fdp[i], F_DUPFD_CLOEXEC, 3);
        if (moved < 0) {
            close(in_pipe[0]); close(in_pipe[1]);
            close(out_pipe[0]); close(out_pipe[1]);
            close(err_pipe[0]); close(err_pipe[1]);
            close(wake_pipe[0]); close(wake_pipe[1]);
            for (int64_t j = 0; j <= argc; ++j) free(argv[j]);
            free(argv);
            free(cwd_z);
            mg_exec_free_strv(child_env);
            return "pipe failed";
        }
        close(*pipe_fdp[i]);
        *pipe_fdp[i] = moved;
    }
    posix_spawn_file_actions_t fa;
    posix_spawnattr_t attr;
    bool fa_ready = posix_spawn_file_actions_init(&fa) == 0;
    bool attr_ready = fa_ready && posix_spawnattr_init(&attr) == 0;
    int spawn_rc = 0;
    if (!fa_ready) {
        spawn_rc = ENOMEM;
    } else if (!attr_ready) {
        spawn_rc = ENOMEM;
    } else if (cwd_z) {
        spawn_rc = posix_spawn_file_actions_addchdir_np(&fa, cwd_z);
        if (spawn_rc != 0) {
            posix_spawnattr_destroy(&attr);
            posix_spawn_file_actions_destroy(&fa);
            close(in_pipe[0]); close(in_pipe[1]);
            close(out_pipe[0]); close(out_pipe[1]);
            close(err_pipe[0]); close(err_pipe[1]);
            close(wake_pipe[0]); close(wake_pipe[1]);
            for (int64_t j = 0; j <= argc; ++j) free(argv[j]);
            free(argv);
            free(cwd_z);
            mg_exec_free_strv(child_env);
            return "cannot change directory";
        }
    }
    if (spawn_rc == 0) {
        spawn_rc = posix_spawn_file_actions_adddup2(&fa, in_pipe[0], STDIN_FILENO);
        if (spawn_rc == 0) spawn_rc = posix_spawn_file_actions_adddup2(&fa, out_pipe[1], STDOUT_FILENO);
        if (spawn_rc == 0) spawn_rc = posix_spawn_file_actions_adddup2(&fa, err_pipe[1], STDERR_FILENO);
        if (spawn_rc == 0) spawn_rc = posix_spawn_file_actions_addclose(&fa, in_pipe[0]);
        if (spawn_rc == 0) spawn_rc = posix_spawn_file_actions_addclose(&fa, out_pipe[1]);
        if (spawn_rc == 0) spawn_rc = posix_spawn_file_actions_addclose(&fa, err_pipe[1]);
        if (spawn_rc == 0) spawn_rc = posix_spawn_file_actions_addclose(&fa, in_pipe[1]);
        if (spawn_rc == 0) spawn_rc = posix_spawn_file_actions_addclose(&fa, out_pipe[0]);
        if (spawn_rc == 0) spawn_rc = posix_spawn_file_actions_addclose(&fa, err_pipe[0]);
        if (spawn_rc == 0) spawn_rc = posix_spawn_file_actions_addclose(&fa, wake_pipe[0]);
        if (spawn_rc == 0) spawn_rc = posix_spawn_file_actions_addclose(&fa, wake_pipe[1]);
        if (spawn_rc == 0) {
            sigset_t none;
            sigset_t defaults;
            sigemptyset(&none);
            sigemptyset(&defaults);
            sigaddset(&defaults, SIGPIPE);
            spawn_rc = posix_spawnattr_setflags(
                &attr,
                (short)(POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_SETSIGDEF | POSIX_SPAWN_SETSIGMASK)
            );
            if (spawn_rc == 0) spawn_rc = posix_spawnattr_setpgroup(&attr, 0);
            if (spawn_rc == 0) spawn_rc = posix_spawnattr_setsigmask(&attr, &none);
            if (spawn_rc == 0) spawn_rc = posix_spawnattr_setsigdefault(&attr, &defaults);
        }
    }
    pid_t pid = 0;
    if (spawn_rc == 0) {
        spawn_rc = posix_spawnp(
            &pid,
            argv[0],
            &fa,
            &attr,
            argv,
            child_env ? child_env : environ
        );
    }
    if (attr_ready) posix_spawnattr_destroy(&attr);
    if (fa_ready) posix_spawn_file_actions_destroy(&fa);
    for (int64_t j = 0; j <= argc; ++j) free(argv[j]);
    free(argv);
    free(cwd_z);
    mg_exec_free_strv(child_env);
    pid_t verified_pgid = 0;
    if (spawn_rc == 0 && pid > 0) {
        if (getpgid(pid) != pid && setpgid(pid, pid) != 0 && getpgid(pid) != pid) {
            verified_pgid = 0;
        } else {
            verified_pgid = pid;
        }
    }
    if (spawn_rc != 0 || pid <= 0) {
        close(in_pipe[0]); close(in_pipe[1]);
        close(out_pipe[0]); close(out_pipe[1]);
        close(err_pipe[0]); close(err_pipe[1]);
        close(wake_pipe[0]); close(wake_pipe[1]);
        return "exec failed";
    }
    close(in_pipe[0]);
    close(out_pipe[1]);
    close(err_pipe[1]);
    int in_fd = in_pipe[1];
    int out_fd = out_pipe[0];
    int err_fd = err_pipe[0];
    int block_fds[5];
    block_fds[0] = in_fd;
    block_fds[1] = out_fd;
    block_fds[2] = err_fd;
    block_fds[3] = wake_pipe[0];
    block_fds[4] = wake_pipe[1];
    for (int i = 0; i < 5; ++i) {
        int flags = fcntl(block_fds[i], F_GETFL);
        if (flags < 0 || fcntl(block_fds[i], F_SETFL, flags | O_NONBLOCK) != 0) {
            close(in_pipe[1]);
            close(out_pipe[0]);
            close(err_pipe[0]);
            close(wake_pipe[0]);
            close(wake_pipe[1]);
            mg_exec_kill_unregistered(verified_pgid, pid);
            mg_exec_reaper_ensure();
            mg_exec_reaper_wake();
            return "pipe failed";
        }
    }

    const uint8_t *in_ptr = (const uint8_t *)mg_str_ptr(&stdin_text);
    int64_t in_len = mg_str_len(stdin_text);
    size_t in_off = 0;
    uint8_t *rem_stdin = NULL;
    size_t rem_len = 0;
    if (in_len <= 0) {
        close(in_fd);
        in_fd = -1;
    } else {
        while (in_off < (size_t)in_len) {
            ssize_t w = write(in_fd, in_ptr + in_off, (size_t)in_len - in_off);
            if (w > 0) {
                in_off += (size_t)w;
            } else if (w < 0 && errno == EINTR) {
                continue;
            } else if (w < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
                rem_len = (size_t)in_len - in_off;
                rem_stdin = (uint8_t *)malloc(rem_len);
                if (!rem_stdin) {
                    close(in_fd);
                    close(out_fd);
                    close(err_fd);
                    close(wake_pipe[0]);
                    close(wake_pipe[1]);
                    mg_exec_kill_unregistered(verified_pgid, pid);
                    mg_exec_reaper_ensure();
                    mg_exec_reaper_wake();
                    return "out of memory";
                }
                memcpy(rem_stdin, in_ptr + in_off, rem_len);
                break;
            } else {
                close(in_fd);
                in_fd = -1;
                break;
            }
        }
        if (!rem_stdin && in_fd >= 0) {
            close(in_fd);
            in_fd = -1;
        }
    }

    mg_exec_proc *proc = (mg_exec_proc *)calloc(1u, sizeof(mg_exec_proc));
    if (!proc) {
        free(rem_stdin);
        if (in_fd >= 0) close(in_fd);
        close(out_fd);
        close(err_fd);
        close(wake_pipe[0]);
        close(wake_pipe[1]);
        mg_exec_kill_unregistered(verified_pgid, pid);
        mg_exec_reaper_ensure();
        mg_exec_reaper_wake();
        return "out of memory";
    }
    proc->pid = pid;
    proc->pgid = verified_pgid;
    proc->in_fd = in_fd;
    proc->out_fd = out_fd;
    proc->err_fd = err_fd;
    proc->wake_r = wake_pipe[0];
    proc->wake_w = wake_pipe[1];
    proc->stdin_buf = rem_stdin;
    proc->stdin_len = rem_len;
    proc->stdin_off = 0;

    proc->waiting = reserve_wait;
    pthread_mutex_lock(&mg_exec_mu);
    proc->id = ++mg_exec_next_id;
    proc->next = mg_exec_procs;
    mg_exec_procs = proc;
    int64_t handle_id = proc->id;
    pthread_mutex_unlock(&mg_exec_mu);
    mg_exec_reaper_ensure();
    mg_exec_reaper_wake();
    *out_handle = handle_id;
    return NULL;
}

MG_API const char *mg_exec_spawn_raw(
    mg_str cmd,
    const mg_str *args,
    int64_t argc,
    mg_str cwd,
    const mg_str *env_keys,
    const mg_str *env_vals,
    int64_t env_count,
    bool clean_env,
    mg_str stdin_text,
    int64_t *out_handle
) {
    return mg_exec_spawn_raw_impl(cmd, args, argc, cwd, env_keys, env_vals, env_count, clean_env, stdin_text, false, out_handle);
}

static bool mg_exec_kill_handle(int64_t handle, bool reap_now) {
    bool signaled = false;
    int wake_w = -1;
    pthread_mutex_lock(&mg_exec_mu);
    for (mg_exec_proc *p = mg_exec_procs; p; p = p->next) {
        if (p->id == handle) {
            if (reap_now) mg_exec_reap_probe_locked(p);
            if (!p->reaped && !p->reap_lost && (!reap_now || !p->killed)) {
                p->killed = true;
                mg_exec_kill_locked(p);
                signaled = true;
                if (reap_now) {
                    pid_t result;
                    do {
                        result = waitpid(p->pid, &p->wait_status, 0);
                    } while (result < 0 && errno == EINTR);
                    signaled = result == p->pid;
                    p->reaped = signaled;
                    p->reap_lost = !signaled;
                    p->exited = signaled;
                    if (signaled && !p->waiting) mg_exec_retire_locked(p);
                }
                wake_w = p->wake_w;
            }
            break;
        }
    }
    if (wake_w >= 0) {
        uint8_t b = 1u;
        ssize_t ignored = write(wake_w, &b, 1u);
        (void)ignored;
    }
    pthread_mutex_unlock(&mg_exec_mu);
    if (signaled) mg_exec_reaper_wake();
    return signaled;
}

MG_API bool mg_exec_kill(int64_t handle) {
    return mg_exec_kill_handle(handle, false);
}

MG_API bool mg_proc_exec_kill(int64_t handle) {
    return mg_exec_kill_handle(handle, true);
}

static const char *mg_exec_context_error(mg_context *context) {
    const char *reason = mg_context_error(context);
    if (!reason) return NULL;
    return strcmp(reason, "deadline exceeded") == 0 ? "deadline_exceeded" : "canceled";
}

static const char *mg_exec_wait_raw_impl(
    int64_t handle,
    int64_t deadline_ns,
    int64_t max_bytes,
    mg_context *context,
    bool reserved_wait,
    int64_t *out_code,
    mg_str *out_stdout,
    mg_str *out_stderr
) {
    mg_exec_proc *proc = NULL;
    pthread_mutex_lock(&mg_exec_mu);
    for (mg_exec_proc *p = mg_exec_procs; p; p = p->next) {
        if (p->id == handle) {
            if (p->waiting && !reserved_wait) {
                pthread_mutex_unlock(&mg_exec_mu);
                return "exec handle already being waited";
            }
            p->waiting = true;
            proc = p;
            break;
        }
    }
    pthread_mutex_unlock(&mg_exec_mu);
    if (!proc) return "invalid exec handle";

    size_t limit = max_bytes > 0 ? (size_t)max_bytes : (size_t)MG_EXEC_DEFAULT_MAX_BYTES;
    pthread_mutex_lock(&mg_exec_mu);
    int in_fd = proc->in_fd;
    int out_fd = proc->out_fd;
    int err_fd = proc->err_fd;
    uint8_t *out_buf = proc->out_keep;
    size_t out_len = proc->out_keep_len, out_cap = proc->out_keep_cap;
    uint8_t *err_buf = proc->err_keep;
    size_t err_len = proc->err_keep_len, err_cap = proc->err_keep_cap;
    proc->in_fd = -1;
    proc->out_fd = -1;
    proc->err_fd = -1;
    proc->out_keep = NULL;
    proc->out_keep_len = 0;
    proc->out_keep_cap = 0;
    proc->err_keep = NULL;
    proc->err_keep_len = 0;
    proc->err_keep_cap = 0;
    int wake_r = proc->wake_r;
    pthread_mutex_unlock(&mg_exec_mu);
    if (out_len > limit) out_len = limit;
    if (err_len > limit) err_len = limit;
    bool timed_out = deadline_ns > 0 && mg_exec_now_ns() >= deadline_ns;
    bool cancelled = false;
    bool oom = false;
    const char *context_error = NULL;

    while (in_fd >= 0 || out_fd >= 0 || err_fd >= 0) {
        context_error = mg_exec_context_error(context);
        if (context_error) break;
        pthread_mutex_lock(&mg_exec_mu);
        bool k = proc->killed;
        pthread_mutex_unlock(&mg_exec_mu);
        if (k) {
            cancelled = true;
            break;
        }
        if (deadline_ns > 0 && mg_exec_now_ns() >= deadline_ns) {
            timed_out = true;
            break;
        }
        struct pollfd pfds[4];
        int idx_in = -1, idx_out = -1, idx_err = -1, idx_wake = -1;
        nfds_t nfds = 0;
        if (in_fd >= 0) {
            idx_in = (int)nfds;
            pfds[nfds].fd = in_fd;
            pfds[nfds].events = POLLOUT;
            pfds[nfds].revents = 0;
            nfds++;
        }
        if (out_fd >= 0) {
            idx_out = (int)nfds;
            pfds[nfds].fd = out_fd;
            pfds[nfds].events = POLLIN;
            pfds[nfds].revents = 0;
            nfds++;
        }
        if (err_fd >= 0) {
            idx_err = (int)nfds;
            pfds[nfds].fd = err_fd;
            pfds[nfds].events = POLLIN;
            pfds[nfds].revents = 0;
            nfds++;
        }
        if (wake_r >= 0) {
            idx_wake = (int)nfds;
            pfds[nfds].fd = wake_r;
            pfds[nfds].events = POLLIN;
            pfds[nfds].revents = 0;
            nfds++;
        }
        int poll_ms = context ? 5 : -1;
        if (deadline_ns > 0) {
            int64_t rem = deadline_ns - mg_exec_now_ns();
            if (rem <= 0) {
                timed_out = true;
                break;
            }
            int64_t rem_ms = rem / INT64_C(1000000);
            poll_ms = rem_ms > 50 ? 50 : (int)rem_ms;
        }
        int pr = poll(pfds, nfds, poll_ms);
        if (pr < 0 && errno == EINTR) continue;
        if (pr < 0) break;
        if (idx_wake >= 0 && pfds[idx_wake].revents != 0) {
            uint8_t drain[32];
            while (read(wake_r, drain, sizeof(drain)) > 0) {}
            pthread_mutex_lock(&mg_exec_mu);
            bool k2 = proc->killed;
            pthread_mutex_unlock(&mg_exec_mu);
            if (k2) {
                cancelled = true;
                break;
            }
        }
        if (pr == 0) {
            if (deadline_ns > 0 && mg_exec_now_ns() >= deadline_ns) {
                timed_out = true;
                break;
            }
            continue;
        }
        if (idx_in >= 0 && pfds[idx_in].revents != 0) {
            if (pfds[idx_in].revents & (POLLERR | POLLHUP | POLLNVAL)) {
                close(in_fd);
                in_fd = -1;
            } else if (pfds[idx_in].revents & POLLOUT) {
                ssize_t w = write(in_fd, proc->stdin_buf + proc->stdin_off, proc->stdin_len - proc->stdin_off);
                if (w > 0) {
                    proc->stdin_off += (size_t)w;
                    if (proc->stdin_off >= proc->stdin_len) {
                        close(in_fd);
                        in_fd = -1;
                    }
                } else if (w < 0 && errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR) {
                    close(in_fd);
                    in_fd = -1;
                }
            }
        }
        if (idx_out >= 0 && pfds[idx_out].revents != 0) {
            uint8_t tmp[4096];
            for (;;) {
                context_error = mg_exec_context_error(context);
                if (context_error) break;
                ssize_t r = read(out_fd, tmp, sizeof(tmp));
                if (r > 0) {
                    if (!mg_exec_append_bounded(&out_buf, &out_len, &out_cap, tmp, (size_t)r, limit)) {
                        oom = true;
                        break;
                    }
                } else if (r == 0) {
                    close(out_fd);
                    out_fd = -1;
                    break;
                } else if (errno == EAGAIN || errno == EWOULDBLOCK) {
                    break;
                } else if (errno == EINTR) {
                    continue;
                } else {
                    close(out_fd);
                    out_fd = -1;
                    break;
                }
            }
            if (oom || context_error) break;
        }
        if (idx_err >= 0 && pfds[idx_err].revents != 0) {
            uint8_t tmp[4096];
            for (;;) {
                context_error = mg_exec_context_error(context);
                if (context_error) break;
                ssize_t r = read(err_fd, tmp, sizeof(tmp));
                if (r > 0) {
                    if (!mg_exec_append_bounded(&err_buf, &err_len, &err_cap, tmp, (size_t)r, limit)) {
                        oom = true;
                        break;
                    }
                } else if (r == 0) {
                    close(err_fd);
                    err_fd = -1;
                    break;
                } else if (errno == EAGAIN || errno == EWOULDBLOCK) {
                    break;
                } else if (errno == EINTR) {
                    continue;
                } else {
                    close(err_fd);
                    err_fd = -1;
                    break;
                }
            }
            if (oom || context_error) break;
        }
    }

    if (in_fd >= 0) close(in_fd);
    if (out_fd >= 0) close(out_fd);
    if (err_fd >= 0) close(err_fd);

    int status = 0;
    bool reap_failed = false;
    bool child_done = false;

    if (!cancelled && !timed_out && !oom && !context_error) {
        for (;;) {
            context_error = mg_exec_context_error(context);
            if (context_error) break;
            pthread_mutex_lock(&mg_exec_mu);
            bool killed_now = proc->killed;
            pthread_mutex_unlock(&mg_exec_mu);
            if (killed_now) {
                cancelled = true;
                break;
            }
            int st = 0;
            int rstate = mg_exec_reap_poll(proc, &st);
            if (rstate > 0) {
                status = st;
                child_done = true;
                break;
            }
            if (rstate < 0) {
                reap_failed = true;
                break;
            }
            if (deadline_ns > 0 && mg_exec_now_ns() >= deadline_ns) {
                timed_out = true;
                break;
            }
            struct pollfd wpfd;
            wpfd.fd = wake_r;
            wpfd.events = POLLIN;
            wpfd.revents = 0;
            int wait_ms = 2;
            if (deadline_ns > 0) {
                int64_t rem = deadline_ns - mg_exec_now_ns();
                if (rem <= 0) continue;
                int64_t rem_ms = rem / INT64_C(1000000);
                if (rem_ms < wait_ms) wait_ms = (int)rem_ms;
            }
            (void)poll(&wpfd, 1u, wait_ms);
        }
    }

    if (!child_done && !reap_failed) {
        pthread_mutex_lock(&mg_exec_mu);
        proc->killed = true;
        mg_exec_kill_locked(proc);
        pthread_mutex_unlock(&mg_exec_mu);
        mg_exec_reaper_wake();
        const char *rerr = mg_exec_reap_bounded(proc, INT64_C(200), &status);
        if (rerr) reap_failed = true;
    }

    pthread_mutex_lock(&mg_exec_mu);
    bool finished = proc->reaped || proc->reap_lost;
    if (finished) {
        mg_exec_retire_remove_locked(proc);
        mg_exec_unlink_locked(proc);
    } else {
        proc->waiting = false;
    }
    pthread_mutex_unlock(&mg_exec_mu);
    if (finished) {
        mg_exec_proc_free(proc);
    } else {
        mg_exec_reaper_ensure();
        mg_exec_reaper_wake();
    }
    if (reap_failed) {
        free(out_buf);
        free(err_buf);
        return "cannot reap process";
    }
    if (context_error) {
        free(out_buf);
        free(err_buf);
        return context_error;
    }
    if (cancelled) {
        free(out_buf);
        free(err_buf);
        return "cancelled";
    }
    if (timed_out) {
        free(out_buf);
        free(err_buf);
        return "timeout";
    }
    if (oom) {
        free(out_buf);
        free(err_buf);
        return "out of memory";
    }

    if (WIFEXITED(status)) {
        *out_code = (int64_t)WEXITSTATUS(status);
    } else if (WIFSIGNALED(status)) {
        *out_code = INT64_C(128) + (int64_t)WTERMSIG(status);
    } else {
        *out_code = INT64_C(-1);
    }
    *out_stdout = out_len > 0 ? mg_str_from_bytes((const char *)out_buf, (int64_t)out_len) : mg_str_from_bytes("", 0);
    *out_stderr = err_len > 0 ? mg_str_from_bytes((const char *)err_buf, (int64_t)err_len) : mg_str_from_bytes("", 0);
    free(out_buf);
    free(err_buf);
    return NULL;
}

#if defined(MG_FIBER_AVAILABLE) && defined(MG_FIBER_NATIVE)
typedef struct mg_exec_wait_job {
    int64_t handle;
    int64_t deadline_ns;
    int64_t max_bytes;
    mg_context *context;
    bool reserved_wait;
    int64_t *out_code;
    mg_str *out_stdout;
    mg_str *out_stderr;
    const char *err;
} mg_exec_wait_job;

static void mg_exec_wait_blocking_task(void *raw) {
    mg_exec_wait_job *j = (mg_exec_wait_job *)raw;
    j->err = mg_exec_wait_raw_impl(j->handle, j->deadline_ns, j->max_bytes, j->context, j->reserved_wait, j->out_code, j->out_stdout, j->out_stderr);
}
#endif

static const char *mg_exec_wait_dispatch(
    int64_t handle,
    int64_t timeout_ms,
    int64_t max_bytes,
    mg_context *context,
    bool reserved_wait,
    int64_t *out_code,
    mg_str *out_stdout,
    mg_str *out_stderr
) {
    int64_t deadline_ns = mg_exec_deadline_ns(timeout_ms);
#if defined(MG_FIBER_AVAILABLE) && defined(MG_FIBER_NATIVE)
    if (mg_in_fiber()) {
        mg_exec_wait_job j;
        j.handle = handle;
        j.deadline_ns = deadline_ns;
        j.max_bytes = max_bytes;
        j.context = context;
        j.reserved_wait = reserved_wait;
        j.out_code = out_code;
        j.out_stdout = out_stdout;
        j.out_stderr = out_stderr;
        j.err = NULL;
        mg_blocking_run(mg_exec_wait_blocking_task, &j);
        return j.err;
    }
#endif
    return mg_exec_wait_raw_impl(handle, deadline_ns, max_bytes, context, reserved_wait, out_code, out_stdout, out_stderr);
}

MG_API const char *mg_exec_wait_raw(
    int64_t handle,
    int64_t timeout_ms,
    int64_t max_bytes,
    int64_t *out_code,
    mg_str *out_stdout,
    mg_str *out_stderr
) {
    return mg_exec_wait_dispatch(handle, timeout_ms, max_bytes, NULL, false, out_code, out_stdout, out_stderr);
}

static const char *mg_exec_run_impl(
    mg_context *context,
    mg_str cmd,
    const mg_str *args,
    int64_t argc,
    mg_str cwd,
    const mg_str *env_keys,
    const mg_str *env_vals,
    int64_t env_count,
    mg_str stdin_text,
    int64_t timeout_ms,
    int64_t *out_code,
    mg_str *out_stdout,
    mg_str *out_stderr
) {
    const char *error = mg_exec_context_error(context);
    if (error) return error;
    int64_t handle = 0;
    error = mg_exec_spawn_raw_impl(
        cmd, args, argc, cwd, env_keys, env_vals, env_count, false, stdin_text, true, &handle
    );
    if (error) return error;
    return mg_exec_wait_dispatch(handle, timeout_ms, (int64_t)MG_EXEC_DEFAULT_MAX_BYTES, context, true, out_code, out_stdout, out_stderr);
}

MG_API const char *mg_exec_run_ex_raw(
    mg_str cmd,
    const mg_str *args,
    int64_t argc,
    mg_str cwd,
    const mg_str *env_keys,
    const mg_str *env_vals,
    int64_t env_count,
    mg_str stdin_text,
    int64_t timeout_ms,
    int64_t *out_code,
    mg_str *out_stdout,
    mg_str *out_stderr
) {
    return mg_exec_run_impl(NULL, cmd, args, argc, cwd, env_keys, env_vals, env_count,
        stdin_text, timeout_ms, out_code, out_stdout, out_stderr);
}

MG_API const char *mg_exec_run_ctx_raw(
    mg_context *context,
    mg_str cmd,
    const mg_str *args,
    int64_t argc,
    mg_str cwd,
    const mg_str *env_keys,
    const mg_str *env_vals,
    int64_t env_count,
    mg_str stdin_text,
    int64_t *out_code,
    mg_str *out_stdout,
    mg_str *out_stderr
) {
    return mg_exec_run_impl(context, cmd, args, argc, cwd, env_keys, env_vals, env_count,
        stdin_text, 0, out_code, out_stdout, out_stderr);
}

MG_API const char *mg_exec_run_raw(
    mg_str cmd,
    const mg_str *args,
    int64_t argc,
    mg_str stdin_text,
    int64_t timeout_ms,
    int64_t *out_code,
    mg_str *out_stdout,
    mg_str *out_stderr
) {
    return mg_exec_run_ex_raw(
        cmd, args, argc, mg_str_from_static("", 0), NULL, NULL, 0,
        stdin_text, timeout_ms, out_code, out_stdout, out_stderr
    );
}
