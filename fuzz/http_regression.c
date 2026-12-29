#define _GNU_SOURCE
#include <arpa/inet.h>
#include <dirent.h>
#include <errno.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>

static int g_port = 0;
static pid_t g_server_pid = 0;

static int64_t mono_us(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000000LL + (int64_t)(ts.tv_nsec / 1000L);
}

static int count_proc_fds(pid_t pid) {
    char path[128];
    snprintf(path, sizeof(path), "/proc/%d/fd", (int)pid);
    DIR *d = opendir(path);
    if (!d) return -1;
    int n = 0;
    struct dirent *ent;
    while ((ent = readdir(d)) != NULL) {
        if (ent->d_name[0] == '.') continue;
        n++;
    }
    closedir(d);
    return n;
}

static long read_proc_rss_kb(pid_t pid) {
    char path[128];
    snprintf(path, sizeof(path), "/proc/%d/status", (int)pid);
    FILE *f = fopen(path, "r");
    if (!f) return -1;
    char line[256];
    long rss = -1;
    while (fgets(line, sizeof(line), f)) {
        if (strncmp(line, "VmRSS:", 6) == 0) {
            if (sscanf(line + 6, "%ld", &rss) == 1) break;
        }
    }
    fclose(f);
    return rss;
}

static int dial_server(int timeout_ms) {
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0) return -1;
    int one = 1;
    (void)setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof(one));
    struct timeval tv;
    tv.tv_sec = timeout_ms / 1000;
    tv.tv_usec = (timeout_ms % 1000) * 1000;
    (void)setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
    (void)setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));
    struct sockaddr_in sa;
    memset(&sa, 0, sizeof(sa));
    sa.sin_family = AF_INET;
    sa.sin_port = htons((uint16_t)g_port);
    sa.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    if (connect(fd, (struct sockaddr *)&sa, sizeof(sa)) != 0) {
        close(fd);
        return -1;
    }
    return fd;
}

static bool write_all(int fd, const uint8_t *buf, size_t len) {
    size_t off = 0;
    while (off < len) {
        ssize_t n = send(fd, buf + off, len - off, MSG_NOSIGNAL);
        if (n < 0) {
            if (errno == EINTR) continue;
            return false;
        }
        if (n == 0) return false;
        off += (size_t)n;
    }
    return true;
}

typedef struct {
    int status;
    uint8_t *raw;
    size_t raw_len;
    size_t body_off;
    size_t body_len;
} HttpResp;

static void resp_free(HttpResp *r) {
    free(r->raw);
    memset(r, 0, sizeof(*r));
}

static bool send_raw_and_read(const uint8_t *req, size_t req_len, bool one_byte, int timeout_ms, HttpResp *out) {
    memset(out, 0, sizeof(*out));
    int fd = dial_server(timeout_ms);
    if (fd < 0) return false;
    if (one_byte) {
        for (size_t i = 0; i < req_len; ++i) {
            if (!write_all(fd, req + i, 1)) {
                close(fd);
                return false;
            }
            usleep(100);
        }
    } else if (req_len > 0) {
        (void)write_all(fd, req, req_len);
    }
    size_t cap = 4096;
    uint8_t *buf = (uint8_t *)malloc(cap);
    if (!buf) {
        close(fd);
        return false;
    }
    size_t len = 0;
    for (;;) {
        if (len + 4096 > cap) {
            cap *= 2;
            uint8_t *nb = (uint8_t *)realloc(buf, cap);
            if (!nb) {
                free(buf);
                close(fd);
                return false;
            }
            buf = nb;
        }
        ssize_t n = recv(fd, buf + len, cap - len - 1, 0);
        if (n < 0) {
            if (errno == EINTR) continue;
            break;
        }
        if (n == 0) break;
        len += (size_t)n;
    }
    close(fd);
    buf[len] = '\0';
    out->raw = buf;
    out->raw_len = len;
    if (len >= 12 && memcmp(buf, "HTTP/1.", 7) == 0) {
        out->status = atoi((const char *)buf + 9);
    } else {
        out->status = -1;
    }
    for (size_t i = 0; i + 3 < len; ++i) {
        if (buf[i] == '\r' && buf[i + 1] == '\n' && buf[i + 2] == '\r' && buf[i + 3] == '\n') {
            out->body_off = i + 4;
            out->body_len = len - out->body_off;
            break;
        }
    }
    return true;
}

static bool expect_status_body(const char *name, const uint8_t *req, size_t req_len, bool one_byte, int want_status, const uint8_t *want_body, size_t want_body_len, bool check_body) {
    HttpResp r;
    if (!send_raw_and_read(req, req_len, one_byte, 5000, &r)) {
        fprintf(stderr, "CONFORMANCE FAIL [%s]: transport failed\n", name);
        return false;
    }
    bool ok = (r.status == want_status);
    if (ok && check_body) {
        ok = (r.body_len == want_body_len && (want_body_len == 0 || memcmp(r.raw + r.body_off, want_body, want_body_len) == 0));
    }
    if (!ok) {
        fprintf(stderr, "CONFORMANCE FAIL [%s]: want status=%d body_len=%zu got status=%d body_len=%zu raw_len=%zu\n",
                name, want_status, want_body_len, r.status, r.body_len, r.raw_len);
    }
    resp_free(&r);
    return ok;
}

static bool run_conformance(void) {
    int passed = 0;
    const char *r1 = "GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    if (!expect_status_body("get_http11", (const uint8_t *)r1, strlen(r1), false, 200, (const uint8_t *)"ok", 2, true)) return false;
    passed++;

    const char *r2 = "GET /health HTTP/1.0\r\n\r\n";
    if (!expect_status_body("get_http10_no_host", (const uint8_t *)r2, strlen(r2), false, 200, (const uint8_t *)"ok", 2, true)) return false;
    passed++;

    const char *r3 = "HEAD /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    HttpResp hr;
    if (!send_raw_and_read((const uint8_t *)r3, strlen(r3), false, 5000, &hr)) return false;
    bool head_ok = (hr.status == 200 && hr.body_len == 0 && strstr((const char *)hr.raw, "Content-Length: 2") != NULL);
    resp_free(&hr);
    if (!head_ok) {
        fprintf(stderr, "CONFORMANCE FAIL [head_no_body]\n");
        return false;
    }
    passed++;

    const uint8_t bin_body[5] = { 0x00, 0xff, 0x01, 0x41, 0x00 };
    uint8_t r4[256];
    int h4 = snprintf((char *)r4, sizeof(r4), "POST /echo HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\nConnection: close\r\n\r\n");
    memcpy(r4 + h4, bin_body, 5);
    if (!expect_status_body("post_binary_echo", r4, (size_t)h4 + 5, false, 200, bin_body, 5, true)) return false;
    passed++;

    const char *r5 = "GET /query?a=1&b=two HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    if (!expect_status_body("get_query", (const uint8_t *)r5, strlen(r5), false, 200, (const uint8_t *)"a=1&b=two", 9, true)) return false;
    passed++;

    const char *r6 = "GET /hdr HTTP/1.1\r\nHost: localhost\r\nX-Test: hello\r\nConnection: close\r\n\r\n";
    if (!expect_status_body("get_hdr", (const uint8_t *)r6, strlen(r6), false, 200, (const uint8_t *)"hello", 5, true)) return false;
    passed++;

    const char *r7 = "GET /health HTTP/1.1\r\n\r\n";
    if (!expect_status_body("http11_missing_host", (const uint8_t *)r7, strlen(r7), false, 400, NULL, 0, false)) return false;
    passed++;

    const char *r8 = "GET /health HTTP/1.1\r\nHost: a\r\nHost: b\r\n\r\n";
    if (!expect_status_body("http11_dup_host", (const uint8_t *)r8, strlen(r8), false, 400, NULL, 0, false)) return false;
    passed++;

    const char *r9 = "POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n";
    if (!expect_status_body("cl_te_smuggle", (const uint8_t *)r9, strlen(r9), false, 400, NULL, 0, false)) return false;
    passed++;

    const char *r10 = "POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\nhello";
    if (!expect_status_body("dup_mismatch_cl", (const uint8_t *)r10, strlen(r10), false, 400, NULL, 0, false)) return false;
    passed++;

    const char *r11 = "GET /health HTTP/1.1\r\nHost: x\r\nX-A: 1\r\n 2\r\n\r\n";
    if (!expect_status_body("obs_fold", (const uint8_t *)r11, strlen(r11), false, 400, NULL, 0, false)) return false;
    passed++;

    const char *r12 = "POST /echo HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n0\r\n\r\n";
    if (!expect_status_body("te_chunked_empty_echo", (const uint8_t *)r12, strlen(r12), false, 200, NULL, 0, true)) return false;
    passed++;

    const char *r13 = "GET /health HTTP/2.0\r\nHost: x\r\n\r\n";
    if (!expect_status_body("http20_505", (const uint8_t *)r13, strlen(r13), false, 505, NULL, 0, false)) return false;
    passed++;

    const char *r14 = "BADLINE\r\nHost: x\r\n\r\n";
    if (!expect_status_body("malformed_req_line", (const uint8_t *)r14, strlen(r14), false, 400, NULL, 0, false)) return false;
    passed++;

    const uint8_t r15[] = "GET /health HTTP/1.1\r\nHost: x\r\nX-Bad: \xc3\x28\r\n\r\n";
    if (!expect_status_body("invalid_utf8_hdr", r15, sizeof(r15) - 1, false, 400, NULL, 0, false)) return false;
    passed++;

    size_t big_sz = 70000;
    uint8_t *r16 = (uint8_t *)malloc(big_sz + 128);
    if (!r16) return false;
    int p16 = snprintf((char *)r16, 128, "GET /health HTTP/1.1\r\nHost: x\r\nX-Big: ");
    memset(r16 + p16, 'a', big_sz);
    memcpy(r16 + p16 + big_sz, "\r\n\r\n", 4);
    bool ok16 = expect_status_body("oversized_headers_431", r16, (size_t)p16 + big_sz + 4, false, 431, NULL, 0, false);
    free(r16);
    if (!ok16) return false;
    passed++;

    const char *r17 = "POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 20000000\r\n\r\n";
    if (!expect_status_body("oversized_body_413", (const uint8_t *)r17, strlen(r17), false, 413, NULL, 0, false)) return false;
    passed++;

    int efd = dial_server(3000);
    if (efd < 0) return false;
    shutdown(efd, SHUT_WR);
    usleep(20000);
    close(efd);
    if (!expect_status_body("post_empty_eof_healthy", (const uint8_t *)r1, strlen(r1), false, 200, (const uint8_t *)"ok", 2, true)) return false;
    passed++;

    const char *r19 = "POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 4\r\nConnection: close\r\n\r\nping";
    if (!expect_status_body("split_1byte_request", (const uint8_t *)r19, strlen(r19), true, 200, (const uint8_t *)"ping", 4, true)) return false;
    passed++;

    printf("HTTP_CONFORMANCE_OK passed=%d/19\n", passed);
    return true;
}

static bool run_partial_requests(void) {
    usleep(100000);
    int base_fds = count_proc_fds(g_server_pid);
    if (base_fds < 0) {
        fprintf(stderr, "PARTIAL_REQUESTS FAIL: cannot inspect /proc/%d/fd\n", (int)g_server_pid);
        return false;
    }
    int slow_fds[12];
    const char *partial = "GET /health HTTP/1.1\r\nHost: slow\r\n";
    for (int i = 0; i < 12; ++i) {
        slow_fds[i] = dial_server(3000);
        if (slow_fds[i] < 0) {
            fprintf(stderr, "PARTIAL_REQUESTS FAIL: slowloris dial %d failed\n", i);
            for (int j = 0; j < i; ++j) close(slow_fds[j]);
            return false;
        }
        (void)write_all(slow_fds[i], (const uint8_t *)partial, strlen(partial));
    }
    const char *healthy = "GET /health HTTP/1.1\r\nHost: ok\r\nConnection: close\r\n\r\n";
    for (int i = 0; i < 20; ++i) {
        if (!expect_status_body("slowloris_concurrent_healthy", (const uint8_t *)healthy, strlen(healthy), false, 200, (const uint8_t *)"ok", 2, true)) {
            for (int j = 0; j < 12; ++j) close(slow_fds[j]);
            return false;
        }
    }
    for (int i = 0; i < 12; ++i) {
        close(slow_fds[i]);
    }
    int after_fds = -1;
    for (int attempt = 0; attempt < 40; ++attempt) {
        usleep(50000);
        after_fds = count_proc_fds(g_server_pid);
        if (after_fds >= 0 && after_fds <= base_fds + 2) break;
    }
    if (after_fds < 0 || after_fds > base_fds + 2) {
        fprintf(stderr, "PARTIAL_REQUESTS FAIL: fd leak base=%d after=%d\n", base_fds, after_fds);
        return false;
    }
    printf("HTTP_PARTIAL_REQUESTS_OK slow_conns=12 healthy_ok=20 base_fds=%d after_fds=%d\n", base_fds, after_fds);
    return true;
}

typedef struct {
    int tid;
    int iters;
    int64_t *lats_us;
    atomic_int *errors;
    atomic_int *done_count;
} SoakArg;

static int cmp_i64(const void *a, const void *b) {
    int64_t x = *(const int64_t *)a;
    int64_t y = *(const int64_t *)b;
    return (x > y) - (x < y);
}

static void *soak_worker(void *arg) {
    SoakArg *sa = (SoakArg *)arg;
    const char *get_req = "GET /health HTTP/1.1\r\nHost: soak\r\nConnection: close\r\n\r\n";
    const char *post_req = "POST /echo HTTP/1.1\r\nHost: soak\r\nContent-Length: 16\r\nConnection: close\r\n\r\n0123456789abcdef";
    for (int i = 0; i < sa->iters; ++i) {
        bool is_post = ((i + sa->tid) & 1) != 0;
        const char *req = is_post ? post_req : get_req;
        const char *want = is_post ? "0123456789abcdef" : "ok";
        size_t want_len = is_post ? 16u : 2u;
        int64_t t0 = mono_us();
        HttpResp r;
        bool ok = send_raw_and_read((const uint8_t *)req, strlen(req), false, 10000, &r);
        int64_t dt = mono_us() - t0;
        sa->lats_us[i] = dt;
        if (!ok || r.status != 200 || r.body_len != want_len || memcmp(r.raw + r.body_off, want, want_len) != 0) {
            atomic_fetch_add(sa->errors, 1);
        }
        resp_free(&r);
        atomic_fetch_add(sa->done_count, 1);
    }
    return NULL;
}

static bool run_soak(void) {
    const int threads = 32;
    const int per_thread = 625;
    const int total = threads * per_thread;
    usleep(100000);
    int base_fds = count_proc_fds(g_server_pid);
    long rss_before = read_proc_rss_kb(g_server_pid);
    int64_t *all_lats = (int64_t *)calloc((size_t)total, sizeof(int64_t));
    if (!all_lats) return false;
    atomic_int errors = 0;
    atomic_int done_count = 0;
    pthread_t th[32];
    SoakArg args[32];
    int64_t t0 = mono_us();
    for (int i = 0; i < threads; ++i) {
        args[i].tid = i;
        args[i].iters = per_thread;
        args[i].lats_us = all_lats + (size_t)i * (size_t)per_thread;
        args[i].errors = &errors;
        args[i].done_count = &done_count;
        if (pthread_create(&th[i], NULL, soak_worker, &args[i]) != 0) {
            free(all_lats);
            return false;
        }
    }
    long rss_mid = rss_before;
    while (atomic_load(&done_count) < total / 2) {
        usleep(10000);
    }
    rss_mid = read_proc_rss_kb(g_server_pid);
    for (int i = 0; i < threads; ++i) {
        pthread_join(th[i], NULL);
    }
    int64_t elapsed_us = mono_us() - t0;
    int errs = atomic_load(&errors);
    int after_fds = -1;
    for (int attempt = 0; attempt < 40; ++attempt) {
        usleep(50000);
        after_fds = count_proc_fds(g_server_pid);
        if (after_fds >= 0 && after_fds <= base_fds + 2) break;
    }
    long rss_after = read_proc_rss_kb(g_server_pid);
    qsort(all_lats, (size_t)total, sizeof(int64_t), cmp_i64);
    int64_t p50 = all_lats[(size_t)(total * 50 / 100)];
    int64_t p95 = all_lats[(size_t)(total * 95 / 100)];
    int64_t p99 = all_lats[(size_t)(total * 99 / 100)];
    free(all_lats);
    double rps = (elapsed_us > 0) ? ((double)total * 1000000.0 / (double)elapsed_us) : 0.0;
    long rss_growth = (rss_after >= 0 && rss_before >= 0) ? (rss_after - rss_before) : 0;
    printf("HTTP_SOAK total=%d errors=%d rps=%.1f p50_us=%lld p95_us=%lld p99_us=%lld base_fds=%d after_fds=%d rss_before_kb=%ld rss_mid_kb=%ld rss_after_kb=%ld rss_growth_kb=%ld\n",
           total, errs, rps, (long long)p50, (long long)p95, (long long)p99,
           base_fds, after_fds, rss_before, rss_mid, rss_after, rss_growth);
    if (errs != 0) {
        fprintf(stderr, "SOAK FAIL: errors=%d\n", errs);
        return false;
    }
    if (after_fds < 0 || after_fds > base_fds + 2) {
        fprintf(stderr, "SOAK FAIL: fd leak base=%d after=%d\n", base_fds, after_fds);
        return false;
    }
    if (rss_growth >= 32768) {
        fprintf(stderr, "SOAK FAIL: rss growth too high (%ld kB)\n", rss_growth);
        return false;
    }
    return true;
}

static bool run_shutdown(void) {
    int fds[4];
    const char *partial = "GET /health HTTP/1.1\r\nHost: stop\r\n";
    for (int i = 0; i < 4; ++i) {
        fds[i] = dial_server(3000);
        if (fds[i] >= 0) {
            (void)write_all(fds[i], (const uint8_t *)partial, strlen(partial));
        }
    }
    int64_t t0 = mono_us();
    if (kill(g_server_pid, SIGTERM) != 0) {
        fprintf(stderr, "SHUTDOWN FAIL: kill SIGTERM failed\n");
        for (int i = 0; i < 4; ++i) if (fds[i] >= 0) close(fds[i]);
        return false;
    }
    for (int i = 0; i < 4; ++i) {
        if (fds[i] >= 0) close(fds[i]);
    }
    bool exited = false;
    for (int attempt = 0; attempt < 250; ++attempt) {
        if (kill(g_server_pid, 0) != 0 && errno == ESRCH) {
            exited = true;
            break;
        }
        usleep(20000);
    }
    int64_t dt_ms = (mono_us() - t0) / 1000;
    if (!exited) {
        fprintf(stderr, "SHUTDOWN FAIL: server still alive after %lld ms\n", (long long)dt_ms);
        return false;
    }
    printf("HTTP_SHUTDOWN_OK exit_ms=%lld\n", (long long)dt_ms);
    return true;
}

int main(int argc, char **argv) {
    if (argc < 3) {
        fprintf(stderr, "usage: %s <port> <server_pid>\n", argv[0]);
        return 2;
    }
    g_port = atoi(argv[1]);
    g_server_pid = (pid_t)atoi(argv[2]);
    if (g_port <= 0 || g_server_pid <= 0) {
        fprintf(stderr, "invalid port or pid\n");
        return 2;
    }
    if (!run_conformance()) return 1;
    if (!run_partial_requests()) return 1;
    if (!run_soak()) return 1;
    if (!run_shutdown()) return 1;
    printf("HTTP_CHECKS_PASSED\n");
    return 0;
}
