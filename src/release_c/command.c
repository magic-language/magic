#include <signal.h>
#include <sys/stat.h>

MG_API int mg_argc;
MG_API char **mg_argv;

#define MG_CLI_MAX_LINE_BYTES (64u * 1024u * 1024u)
#define MG_CLI_MAX_TEXT_BYTES (64u * 1024u * 1024u)

MG_API const char *mg_cli_args_fill(mg_str *data) {
    for (int i = 0; i < mg_argc; ++i) {
        size_t len = strlen(mg_argv[i]);
        if (!mg_valid_utf8(mg_argv[i], len)) {
            return "invalid UTF-8";
        }
        data[i] = mg_str_from_static(mg_argv[i], (int64_t)len);
    }
    return NULL;
}

static const char *mg_read_text(int fd, mg_str *out) {
    mg_str_hdr *buffer = NULL;
    size_t len = 0, cap = 0;
    struct stat st;
    size_t first_cap = 8192u;
    if (fstat(fd, &st) == 0 && S_ISREG(st.st_mode) && st.st_size > 0
        && (uint64_t)st.st_size <= MG_CLI_MAX_TEXT_BYTES) {
        first_cap = (size_t)st.st_size + 1u;
    }
    for (;;) {
        if (len == cap) {
            if (cap > MG_CLI_MAX_TEXT_BYTES) {
                free(buffer);
                return "cannot read text";
            }
            size_t next_cap = cap ? cap * 2u : first_cap;
            if (next_cap > MG_CLI_MAX_TEXT_BYTES + 1u) next_cap = MG_CLI_MAX_TEXT_BYTES + 1u;
            mg_str_hdr *next = realloc(buffer, sizeof(mg_str_hdr) + next_cap);
            if (!next) {
                free(buffer);
                return "out of memory";
            }
            buffer = next;
            cap = next_cap;
        }
        ssize_t n = read(fd, buffer->data + len, cap - len);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) {
            free(buffer);
            return "cannot read text";
        }
        if (!n) break;
        len += (size_t)n;
    }
    if (!mg_valid_utf8(buffer->data, len)) {
        free(buffer);
        return "invalid UTF-8";
    }
    if (len <= MG_SSO_MAX) {
        *out = mg_str_from_bytes(buffer->data, (int64_t)len);
        free(buffer);
    } else {
        buffer->rc = 1;
        buffer->cap = (int64_t)cap - 1;
        buffer->data[len] = '\0';
        *out = (mg_str){ (uint64_t)len, .u.h = { buffer->data, buffer } };
    }
    return NULL;
}

MG_API const char *mg_cli_read_stdin(mg_str *out) {
    return mg_read_text(STDIN_FILENO, out);
}

static bool mg_line_reserve(char **buf, size_t *cap, size_t need) {
    if (need <= *cap) return true;
    if (*cap >= MG_CLI_MAX_LINE_BYTES) return false;
    size_t next_cap = *cap ? *cap : 128u;
    while (next_cap < need) {
        if (next_cap > MG_CLI_MAX_LINE_BYTES / 2u) {
            next_cap = MG_CLI_MAX_LINE_BYTES;
            break;
        }
        next_cap *= 2u;
    }
    if (next_cap > MG_CLI_MAX_LINE_BYTES) next_cap = MG_CLI_MAX_LINE_BYTES;
    char *next = realloc(*buf, next_cap + 1u);
    if (!next) return false;
    *buf = next;
    *cap = next_cap;
    return true;
}

static size_t mg_utf8_seq(const char *src, size_t len, size_t i) {
    unsigned char c = (unsigned char)src[i];
    if (c < 0x80u) return 1u;
    size_t need;
    if (c >= 0xc2u && c <= 0xdfu) {
        need = 1u;
    } else if (c >= 0xe0u && c <= 0xefu) {
        need = 2u;
    } else if (c >= 0xf0u && c <= 0xf4u) {
        need = 3u;
    } else {
        return 0u;
    }
    if (len - i - 1u < need) return 0u;
    for (size_t k = 1u; k <= need; ++k) {
        if (((unsigned char)src[i + k] & 0xc0u) != 0x80u) return 0u;
    }
    unsigned char c1 = (unsigned char)src[i + 1u];
    if (c == 0xe0u && c1 < 0xa0u) return 0u;
    if (c == 0xedu && c1 > 0x9fu) return 0u;
    if (c == 0xf0u && c1 < 0x90u) return 0u;
    if (c == 0xf4u && c1 > 0x8fu) return 0u;
    return need + 1u;
}

static bool mg_utf8_sanitize(const char *src, size_t len, mg_str *out) {
    char *buf = NULL;
    size_t cap = 0;
    size_t o = 0;
    size_t i = 0;
    while (i < len) {
        size_t seq = mg_utf8_seq(src, len, i);
        size_t add = seq ? seq : 3u;
        if (o + add + 1u > cap) {
            if (cap > (size_t)INT64_MAX / 4u) {
                free(buf);
                return false;
            }
            size_t next = cap ? cap * 2u : 256u;
            while (next < o + add + 1u) {
                if (next > (size_t)INT64_MAX / 4u) {
                    free(buf);
                    return false;
                }
                next *= 2u;
            }
            char *grown = (char *)realloc(buf, next);
            if (!grown) {
                free(buf);
                return false;
            }
            buf = grown;
            cap = next;
        }
        if (seq) {
            memcpy(buf + o, src + i, seq);
            o += seq;
            i += seq;
        } else {
            buf[o++] = (char)0xef;
            buf[o++] = (char)0xbf;
            buf[o++] = (char)0xbd;
            i++;
        }
    }
    if (!buf) return false;
    buf[o] = '\0';
    *out = mg_str_from_bytes(buf, (int64_t)o);
    free(buf);
    return true;
}

MG_API const char *mg_cli_stdin_read_line(mg_str *out, bool *has_line) {
    *has_line = false;
    *out = mg_str_from_static("", 0);
    char *line = NULL;
    size_t cap = 0, len = 0;
    bool eof = false, failed = false, too_long = false, oom = false;
    for (;;) {
        errno = 0;
        bool eof_before = feof(stdin) != 0;
        int c = getc(stdin);
        if (c == EOF) {
            if (errno == EINTR) {
                clearerr(stdin);
                if (eof_before) {
                    eof = true;
                    break;
                }
                continue;
            }
            if (ferror(stdin)) {
                failed = true;
            } else {
                eof = true;
            }
            break;
        }
        if (c == '\n') break;
        if (len >= MG_CLI_MAX_LINE_BYTES) {
            too_long = true;
            continue;
        }
        if (!mg_line_reserve(&line, &cap, len + 1u)) {
            oom = true;
            continue;
        }
        line[len++] = (char)c;
    }
    if (failed) {
        free(line);
        return "cannot read text";
    }
    if (oom) {
        free(line);
        return "out of memory";
    }
    if (too_long) {
        free(line);
        return "line too long";
    }
    if (len == 0 && eof) {
        free(line);
        return NULL;
    }
    if (len > 0 && line[len - 1u] == '\r') len -= 1u;
    mg_str sanitized;
    mg_str value;
    if (len > 0 && !mg_valid_utf8(line, len)) {
        if (!mg_utf8_sanitize(line, len, &sanitized)) {
            free(line);
            return "out of memory";
        }
        value = sanitized;
    } else {
        value = mg_str_from_bytes(line, (int64_t)len);
    }
    free(line);
    *out = value;
    *has_line = true;
    return NULL;
}

MG_API const char *mg_cli_eprint(mg_str text, int64_t *out) {
    int64_t tlen = mg_str_len(text);
    const char *tp = mg_str_ptr(&text);
    flockfile(stderr);
    bool ok = (!tlen || fwrite(tp, 1, (size_t)tlen, stderr) == (size_t)tlen)
        && fputc('\n', stderr) != EOF && fflush(stderr) == 0;
    funlockfile(stderr);
    if (!ok) return "cannot write stderr";
    *out = tlen + 1;
    return NULL;
}

MG_API const char *mg_cli_fs_read_text(mg_str path, mg_str *out) {
    char *name = mg_path(path);
    if (!name) return "cannot open file";
    int fd = open(name, O_RDONLY | O_CLOEXEC);
    free(name);
    if (fd < 0) return "cannot open file";
    const char *error = mg_read_text(fd, out);
    if (close(fd) && !error) {
        mg_release_str(*out);
        *out = mg_str_from_static("", 0);
        return "cannot read text";
    }
    return error;
}

static const char *mg_write_text(mg_str path, mg_str text, bool append, bool sync, int64_t *out) {
    char *name = mg_path(path);
    if (!name) return "cannot open file";
    int fd = open(name, O_WRONLY | O_CREAT | O_CLOEXEC | (append ? O_APPEND : O_TRUNC), 0666);
    free(name);
    if (fd < 0) return "cannot open file";
    int64_t tlen = mg_str_len(text);
    const char *tp = mg_str_ptr(&text);
    int64_t pos = 0;
    while (pos < tlen) {
        ssize_t n = write(fd, tp + pos, (size_t)(tlen - pos));
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) break;
        pos += n;
    }
    bool ok = pos == tlen && (!sync || fsync(fd) == 0);
    if (close(fd) || !ok) return "cannot write file";
    *out = pos;
    return NULL;
}

MG_API const char *mg_cli_fs_write_text(mg_str path, mg_str text, int64_t *out) {
    return mg_write_text(path, text, false, false, out);
}

MG_API const char *mg_cli_fs_write_text_sync(mg_str path, mg_str text, int64_t *out) {
    return mg_write_text(path, text, false, true, out);
}

MG_API const char *mg_cli_fs_append_text(mg_str path, mg_str text, int64_t *out) {
    return mg_write_text(path, text, true, true, out);
}

MG_API const char *mg_cli_fs_rename(mg_str from, mg_str to, bool *out) {
    char *src = mg_path(from), *dst = mg_path(to);
    bool ok = src && dst && rename(src, dst) == 0;
    free(src);
    free(dst);
    *out = ok;
    return ok ? NULL : "cannot rename file";
}

MG_API const char *mg_cli_fs_hard_link(mg_str src, mg_str dst, bool *out) {
    char *from = mg_path(src), *to = mg_path(dst);
    bool ok = from && to && link(from, to) == 0;
    free(from);
    free(to);
    *out = ok;
    return ok ? NULL : "cannot create hard link";
}

MG_API const char *mg_cli_fs_exists(mg_str path, bool *out) {
    char *name = mg_path(path);
    if (!name) return "cannot check file";
    struct stat info;
    *out = stat(name, &info) == 0;
    int code = errno;
    free(name);
    return *out || code == ENOENT ? NULL : "cannot check file";
}

MG_API const char *mg_cli_fs_mtime_ms(mg_str path, int64_t *out) {
    const char *error = "cannot read modification time";
    char *name = mg_path(path);
    if (!name) return error;
    struct stat info;
    int result = stat(name, &info);
    free(name);
    if (result != 0) return error;
#if defined(__APPLE__)
    struct timespec stamp = info.st_mtimespec;
#else
    struct timespec stamp = info.st_mtim;
#endif
    __int128 ms = (__int128)stamp.tv_sec * 1000 + stamp.tv_nsec / 1000000;
    if (ms < INT64_MIN || ms > INT64_MAX) return error;
    *out = (int64_t)ms;
    return NULL;
}
