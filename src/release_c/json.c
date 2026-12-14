#ifndef MG_MULTI_TU
#define MG_JSON_MAX_DEPTH 128

typedef struct {
    char *data;
    size_t len;
    size_t cap;
} mg_jbuf;
#endif

MG_API void mg_jbuf_free(mg_jbuf *b) {
    free(b->data);
    b->data = NULL;
    b->len = 0;
    b->cap = 0;
}

static bool mg_jbuf_reserve(mg_jbuf *b, size_t extra) {
    if (extra > SIZE_MAX - b->len) return false;
    size_t need = b->len + extra;
    if (need <= b->cap) return true;
    size_t ncap = b->cap ? b->cap * 2u : 64u;
    while (ncap < need) {
        if (ncap > SIZE_MAX / 2u) { ncap = need; break; }
        ncap *= 2u;
    }
    char *next = (char *)realloc(b->data, ncap);
    if (!next) return false;
    b->data = next;
    b->cap = ncap;
    return true;
}

static bool mg_jbuf_push_byte(mg_jbuf *b, uint8_t c) {
    if (!mg_jbuf_reserve(b, 1u)) return false;
    b->data[b->len++] = (char)c;
    return true;
}

static bool mg_jbuf_push_bytes(mg_jbuf *b, const char *p, size_t n) {
    if (n == 0) return true;
    if (!mg_jbuf_reserve(b, n)) return false;
    memcpy(b->data + b->len, p, n);
    b->len += n;
    return true;
}

static bool mg_jbuf_push_utf8(mg_jbuf *b, uint32_t cp) {
    if (cp < 0x80u) {
        return mg_jbuf_push_byte(b, (uint8_t)cp);
    } else if (cp < 0x800u) {
        return mg_jbuf_push_byte(b, (uint8_t)(0xC0u | (cp >> 6)))
            && mg_jbuf_push_byte(b, (uint8_t)(0x80u | (cp & 0x3Fu)));
    } else if (cp < 0x10000u) {
        return mg_jbuf_push_byte(b, (uint8_t)(0xE0u | (cp >> 12)))
            && mg_jbuf_push_byte(b, (uint8_t)(0x80u | ((cp >> 6) & 0x3Fu)))
            && mg_jbuf_push_byte(b, (uint8_t)(0x80u | (cp & 0x3Fu)));
    } else {
        return mg_jbuf_push_byte(b, (uint8_t)(0xF0u | (cp >> 18)))
            && mg_jbuf_push_byte(b, (uint8_t)(0x80u | ((cp >> 12) & 0x3Fu)))
            && mg_jbuf_push_byte(b, (uint8_t)(0x80u | ((cp >> 6) & 0x3Fu)))
            && mg_jbuf_push_byte(b, (uint8_t)(0x80u | (cp & 0x3Fu)));
    }
}

#ifndef MG_MULTI_TU
static inline bool mg_json_is_ws(uint8_t b) {
    return b == ' ' || b == '\t' || b == '\n' || b == '\r';
}

static inline void mg_json_skip_ws(const uint8_t *s, size_t n, size_t *pos) {
    while (*pos < n && mg_json_is_ws(s[*pos])) (*pos)++;
}
#endif

static inline int mg_json_hex(uint8_t b) {
    if (b >= '0' && b <= '9') return (int)(b - '0');
    if (b >= 'a' && b <= 'f') return (int)(b - 'a' + 10);
    if (b >= 'A' && b <= 'F') return (int)(b - 'A' + 10);
    return -1;
}

static bool mg_json_hex4(const uint8_t *s, size_t n, size_t *pos, uint32_t *out) {
    if (*pos + 4u > n) return false;
    int a = mg_json_hex(s[*pos]);
    int b = mg_json_hex(s[*pos + 1u]);
    int c = mg_json_hex(s[*pos + 2u]);
    int d = mg_json_hex(s[*pos + 3u]);
    if (a < 0 || b < 0 || c < 0 || d < 0) return false;
    *pos += 4u;
    *out = ((uint32_t)a << 12) | ((uint32_t)b << 8) | ((uint32_t)c << 4) | (uint32_t)d;
    return true;
}

MG_API bool mg_json_scan_string(const uint8_t *s, size_t n, size_t *pos, mg_jbuf *out) {
    if (*pos >= n || s[*pos] != '"') return false;
    (*pos)++;
    while (*pos < n) {
        uint8_t b = s[*pos];
        if (b == '"') {
            (*pos)++;
            return true;
        }
        if (b < 0x20u) return false;
        if (b == '\\') {
            (*pos)++;
            if (*pos >= n) return false;
            uint8_t esc = s[(*pos)++];
            uint32_t cp = 0;
            switch (esc) {
                case '"': cp = '"'; break;
                case '\\': cp = '\\'; break;
                case '/': cp = '/'; break;
                case 'b': cp = 0x08u; break;
                case 'f': cp = 0x0Cu; break;
                case 'n': cp = '\n'; break;
                case 'r': cp = '\r'; break;
                case 't': cp = '\t'; break;
                case 'u': {
                    uint32_t u1 = 0;
                    if (!mg_json_hex4(s, n, pos, &u1)) return false;
                    if (u1 >= 0xD800u && u1 <= 0xDBFFu) {
                        if (*pos + 2u > n || s[*pos] != '\\' || s[*pos + 1u] != 'u') return false;
                        *pos += 2u;
                        uint32_t u2 = 0;
                        if (!mg_json_hex4(s, n, pos, &u2)) return false;
                        if (u2 < 0xDC00u || u2 > 0xDFFFu) return false;
                        cp = 0x10000u + ((u1 - 0xD800u) << 10) + (u2 - 0xDC00u);
                    } else if (u1 >= 0xDC00u && u1 <= 0xDFFFu) {
                        return false;
                    } else {
                        cp = u1;
                    }
                    break;
                }
                default:
                    return false;
            }
            if (out && !mg_jbuf_push_utf8(out, cp)) return false;
        } else {
            size_t start = *pos;
            (*pos)++;
            while (*pos < n && s[*pos] >= 0x20u && s[*pos] != '"' && s[*pos] != '\\') (*pos)++;
            if (out && !mg_jbuf_push_bytes(out, (const char *)(s + start), *pos - start)) return false;
        }
    }
    return false;
}

static bool mg_json_scan_number(const uint8_t *s, size_t n, size_t *pos) {
    if (*pos < n && s[*pos] == '-') (*pos)++;
    if (*pos >= n) return false;
    if (s[*pos] == '0') {
        (*pos)++;
    } else if (s[*pos] >= '1' && s[*pos] <= '9') {
        (*pos)++;
        while (*pos < n && s[*pos] >= '0' && s[*pos] <= '9') (*pos)++;
    } else {
        return false;
    }
    if (*pos < n && s[*pos] == '.') {
        (*pos)++;
        if (*pos >= n || s[*pos] < '0' || s[*pos] > '9') return false;
        while (*pos < n && s[*pos] >= '0' && s[*pos] <= '9') (*pos)++;
    }
    if (*pos < n && (s[*pos] == 'e' || s[*pos] == 'E')) {
        (*pos)++;
        if (*pos < n && (s[*pos] == '+' || s[*pos] == '-')) (*pos)++;
        if (*pos >= n || s[*pos] < '0' || s[*pos] > '9') return false;
        while (*pos < n && s[*pos] >= '0' && s[*pos] <= '9') (*pos)++;
    }
    return true;
}

MG_API bool mg_json_scan_value(const uint8_t *s, size_t n, size_t *pos, int depth) {
    if (depth > MG_JSON_MAX_DEPTH) return false;
    mg_json_skip_ws(s, n, pos);
    if (*pos >= n) return false;
    uint8_t b = s[*pos];
    if (b == '"') return mg_json_scan_string(s, n, pos, NULL);
    if (b == '{') {
        (*pos)++;
        mg_json_skip_ws(s, n, pos);
        if (*pos < n && s[*pos] == '}') { (*pos)++; return true; }
        for (;;) {
            mg_json_skip_ws(s, n, pos);
            if (!mg_json_scan_string(s, n, pos, NULL)) return false;
            mg_json_skip_ws(s, n, pos);
            if (*pos >= n || s[*pos] != ':') return false;
            (*pos)++;
            if (!mg_json_scan_value(s, n, pos, depth + 1)) return false;
            mg_json_skip_ws(s, n, pos);
            if (*pos >= n) return false;
            if (s[*pos] == ',') { (*pos)++; continue; }
            if (s[*pos] == '}') { (*pos)++; return true; }
            return false;
        }
    }
    if (b == '[') {
        (*pos)++;
        mg_json_skip_ws(s, n, pos);
        if (*pos < n && s[*pos] == ']') { (*pos)++; return true; }
        for (;;) {
            if (!mg_json_scan_value(s, n, pos, depth + 1)) return false;
            mg_json_skip_ws(s, n, pos);
            if (*pos >= n) return false;
            if (s[*pos] == ',') { (*pos)++; continue; }
            if (s[*pos] == ']') { (*pos)++; return true; }
            return false;
        }
    }
    if (b == 't') {
        if (*pos + 4u <= n && memcmp(s + *pos, "true", 4u) == 0) { *pos += 4u; return true; }
        return false;
    }
    if (b == 'f') {
        if (*pos + 5u <= n && memcmp(s + *pos, "false", 5u) == 0) { *pos += 5u; return true; }
        return false;
    }
    if (b == 'n') {
        if (*pos + 4u <= n && memcmp(s + *pos, "null", 4u) == 0) { *pos += 4u; return true; }
        return false;
    }
    if (b == '-' || (b >= '0' && b <= '9')) return mg_json_scan_number(s, n, pos);
    return false;
}

MG_API bool mg_json_valid(mg_str text) {
    size_t n = (size_t)mg_str_len(text);
    const uint8_t *s = (const uint8_t *)mg_str_ptr(&text);
    size_t pos = 0;
    if (!mg_json_scan_value(s, n, &pos, 0)) return false;
    mg_json_skip_ws(s, n, &pos);
    return pos == n;
}

static const char *mg_json_find_field(mg_str obj, mg_str key, size_t *out_start, size_t *out_end) {
    size_t n = (size_t)mg_str_len(obj);
    const uint8_t *s = (const uint8_t *)mg_str_ptr(&obj);
    size_t klen = (size_t)mg_str_len(key);
    const char *kptr = mg_str_ptr(&key);
    size_t pos = 0;
    mg_json_skip_ws(s, n, &pos);
    if (pos >= n) return "invalid json";
    if (s[pos] != '{') return mg_json_valid(obj) ? "expected json object" : "invalid json";
    pos++;
    mg_json_skip_ws(s, n, &pos);
    bool found = false;
    size_t fstart = 0, fend = 0;
    if (pos < n && s[pos] == '}') {
        pos++;
    } else {
        mg_jbuf kbuf = { 0 };
        for (;;) {
            mg_json_skip_ws(s, n, &pos);
            kbuf.len = 0;
            if (!mg_json_scan_string(s, n, &pos, &kbuf)) {
                mg_jbuf_free(&kbuf);
                return "invalid json";
            }
            mg_json_skip_ws(s, n, &pos);
            if (pos >= n || s[pos] != ':') {
                mg_jbuf_free(&kbuf);
                return "invalid json";
            }
            pos++;
            mg_json_skip_ws(s, n, &pos);
            size_t vs = pos;
            if (!mg_json_scan_value(s, n, &pos, 1)) {
                mg_jbuf_free(&kbuf);
                return "invalid json";
            }
            size_t ve = pos;
            if (kbuf.len == klen && (klen == 0 || memcmp(kbuf.data, kptr, klen) == 0)) {
                found = true;
                fstart = vs;
                fend = ve;
            }
            mg_json_skip_ws(s, n, &pos);
            if (pos >= n) {
                mg_jbuf_free(&kbuf);
                return "invalid json";
            }
            if (s[pos] == ',') { pos++; continue; }
            if (s[pos] == '}') { pos++; break; }
            mg_jbuf_free(&kbuf);
            return "invalid json";
        }
        mg_jbuf_free(&kbuf);
    }
    mg_json_skip_ws(s, n, &pos);
    if (pos != n) return "invalid json";
    if (!found) return "missing key";
    *out_start = fstart;
    *out_end = fend;
    return NULL;
}

MG_API const char *mg_json_get_str(mg_str obj, mg_str key, mg_str *out) {
    size_t vs = 0, ve = 0;
    const char *err = mg_json_find_field(obj, key, &vs, &ve);
    if (err) return err;
    const uint8_t *s = (const uint8_t *)mg_str_ptr(&obj);
    if (vs >= ve || s[vs] != '"') return "expected string";
    mg_jbuf buf = { 0 };
    size_t pos = vs;
    if (!mg_json_scan_string(s, ve, &pos, &buf) || pos != ve) {
        mg_jbuf_free(&buf);
        return "invalid json";
    }
    *out = mg_str_from_bytes(buf.data ? buf.data : "", (int64_t)buf.len);
    mg_jbuf_free(&buf);
    return NULL;
}

MG_API const char *mg_json_get_i64(mg_str obj, mg_str key, int64_t *out) {
    size_t vs = 0, ve = 0;
    const char *err = mg_json_find_field(obj, key, &vs, &ve);
    if (err) return err;
    const uint8_t *s = (const uint8_t *)mg_str_ptr(&obj) + vs;
    size_t len = ve - vs;
    if (len == 0) return "expected i64";
    bool neg = false;
    size_t i = 0;
    if (s[0] == '-') { neg = true; i = 1; }
    if (i >= len) return "expected i64";
    if (s[i] == '0' && i + 1u < len) return "expected i64";
    uint64_t limit = neg ? (uint64_t)INT64_MAX + 1u : (uint64_t)INT64_MAX;
    uint64_t acc = 0;
    for (; i < len; ++i) {
        if (s[i] < '0' || s[i] > '9') return "expected i64";
        uint64_t d = (uint64_t)(s[i] - '0');
        if (acc > limit / 10u || (acc == limit / 10u && d > limit % 10u)) return "expected i64";
        acc = acc * 10u + d;
    }
    if (neg) {
        *out = acc == (uint64_t)INT64_MAX + 1u ? INT64_MIN : -(int64_t)acc;
    } else {
        *out = (int64_t)acc;
    }
    return NULL;
}

MG_API const char *mg_json_get_bool(mg_str obj, mg_str key, bool *out) {
    size_t vs = 0, ve = 0;
    const char *err = mg_json_find_field(obj, key, &vs, &ve);
    if (err) return err;
    const char *s = mg_str_ptr(&obj) + vs;
    size_t len = ve - vs;
    if (len == 4u && memcmp(s, "true", 4u) == 0) { *out = true; return NULL; }
    if (len == 5u && memcmp(s, "false", 5u) == 0) { *out = false; return NULL; }
    return "expected bool";
}

MG_API const char *mg_json_get_raw(mg_str obj, mg_str key, mg_str *out) {
    size_t vs = 0, ve = 0;
    const char *err = mg_json_find_field(obj, key, &vs, &ve);
    if (err) return err;
    const char *s = mg_str_ptr(&obj) + vs;
    *out = mg_str_from_bytes(s, (int64_t)(ve - vs));
    return NULL;
}

MG_API const char *mg_json_array_items_raw(mg_str arr, mg_str **out_items, int64_t *out_len) {
    *out_items = NULL;
    *out_len = 0;
    size_t n = (size_t)mg_str_len(arr);
    const uint8_t *s = (const uint8_t *)mg_str_ptr(&arr);
    size_t pos = 0;
    mg_json_skip_ws(s, n, &pos);
    if (pos >= n) return "invalid json";
    if (s[pos] != '[') return mg_json_valid(arr) ? "expected json array" : "invalid json";
    pos++;
    mg_json_skip_ws(s, n, &pos);
    size_t *starts = NULL;
    size_t *ends = NULL;
    size_t count = 0, cap = 0;
    if (pos < n && s[pos] == ']') {
        pos++;
    } else {
        for (;;) {
            mg_json_skip_ws(s, n, &pos);
            size_t vs = pos;
            if (!mg_json_scan_value(s, n, &pos, 1)) {
                free(starts);
                free(ends);
                return "invalid json";
            }
            size_t ve = pos;
            if (count == cap) {
                size_t ncap = cap ? cap * 2u : 8u;
                size_t *ns = (size_t *)realloc(starts, ncap * sizeof(size_t));
                size_t *ne = (size_t *)realloc(ends, ncap * sizeof(size_t));
                if (!ns || !ne) {
                    free(ns ? ns : starts);
                    free(ne ? ne : ends);
                    return "invalid json";
                }
                starts = ns;
                ends = ne;
                cap = ncap;
            }
            starts[count] = vs;
            ends[count] = ve;
            count++;
            mg_json_skip_ws(s, n, &pos);
            if (pos >= n) {
                free(starts);
                free(ends);
                return "invalid json";
            }
            if (s[pos] == ',') { pos++; continue; }
            if (s[pos] == ']') { pos++; break; }
            free(starts);
            free(ends);
            return "invalid json";
        }
    }
    mg_json_skip_ws(s, n, &pos);
    if (pos != n) {
        free(starts);
        free(ends);
        return "invalid json";
    }
    if (count > 0) {
        mg_str *items = (mg_str *)calloc(count, sizeof(mg_str));
        if (__builtin_expect(!items, 0)) mg_panic("out of memory");
        for (size_t i = 0; i < count; ++i) {
            items[i] = mg_str_from_bytes((const char *)(s + starts[i]), (int64_t)(ends[i] - starts[i]));
        }
        *out_items = items;
        *out_len = (int64_t)count;
    }
    free(starts);
    free(ends);
    return NULL;
}

MG_API mg_str mg_json_escape(mg_str input) {
    static const char hex[16] = "0123456789abcdef";
    size_t n = (size_t)mg_str_len(input);
    const uint8_t *s = (const uint8_t *)mg_str_ptr(&input);
    mg_jbuf buf = { 0 };
    if (__builtin_expect(!mg_jbuf_reserve(&buf, n + 2u), 0)) mg_panic("out of memory");
    if (__builtin_expect(!mg_jbuf_push_byte(&buf, '"'), 0)) mg_panic("out of memory");
    for (size_t i = 0; i < n; ++i) {
        uint8_t b = s[i];
        switch (b) {
            case '"': if (__builtin_expect(!mg_jbuf_push_bytes(&buf, "\\\"", 2u), 0)) mg_panic("out of memory"); break;
            case '\\': if (__builtin_expect(!mg_jbuf_push_bytes(&buf, "\\\\", 2u), 0)) mg_panic("out of memory"); break;
            case 0x08u: if (__builtin_expect(!mg_jbuf_push_bytes(&buf, "\\b", 2u), 0)) mg_panic("out of memory"); break;
            case 0x0Cu: if (__builtin_expect(!mg_jbuf_push_bytes(&buf, "\\f", 2u), 0)) mg_panic("out of memory"); break;
            case '\n': if (__builtin_expect(!mg_jbuf_push_bytes(&buf, "\\n", 2u), 0)) mg_panic("out of memory"); break;
            case '\r': if (__builtin_expect(!mg_jbuf_push_bytes(&buf, "\\r", 2u), 0)) mg_panic("out of memory"); break;
            case '\t': if (__builtin_expect(!mg_jbuf_push_bytes(&buf, "\\t", 2u), 0)) mg_panic("out of memory"); break;
            default:
                if (b < 0x20u) {
                    char u[6] = { '\\', 'u', '0', '0', hex[b >> 4], hex[b & 0x0Fu] };
                    if (__builtin_expect(!mg_jbuf_push_bytes(&buf, u, 6u), 0)) mg_panic("out of memory");
                } else {
                    if (__builtin_expect(!mg_jbuf_push_byte(&buf, b), 0)) mg_panic("out of memory");
                }
                break;
        }
    }
    if (__builtin_expect(!mg_jbuf_push_byte(&buf, '"'), 0)) mg_panic("out of memory");
    mg_str res = mg_str_from_bytes(buf.data, (int64_t)buf.len);
    mg_jbuf_free(&buf);
    return res;
}

MG_API const char *mg_json_parse_str(mg_str raw, mg_str *out) {
    size_t n = (size_t)mg_str_len(raw);
    const uint8_t *s = (const uint8_t *)mg_str_ptr(&raw);
    size_t pos = 0;
    mg_json_skip_ws(s, n, &pos);
    if (pos >= n) return "invalid json";
    if (s[pos] != '"') return mg_json_valid(raw) ? "expected string" : "invalid json";
    mg_jbuf buf = { 0 };
    if (!mg_json_scan_string(s, n, &pos, &buf)) {
        mg_jbuf_free(&buf);
        return "invalid json";
    }
    mg_json_skip_ws(s, n, &pos);
    if (pos != n) {
        mg_jbuf_free(&buf);
        return "invalid json";
    }
    *out = mg_str_from_bytes(buf.data ? buf.data : "", (int64_t)buf.len);
    mg_jbuf_free(&buf);
    return NULL;
}

MG_API int mg_json_str_cmp(const void *a, const void *b) {
    const mg_str *sa = (const mg_str *)a;
    const mg_str *sb = (const mg_str *)b;
    int64_t la = mg_str_len(*sa);
    int64_t lb = mg_str_len(*sb);
    int64_t mn = la < lb ? la : lb;
    int c = mn > 0 ? memcmp(mg_str_ptr(sa), mg_str_ptr(sb), (size_t)mn) : 0;
    if (c != 0) return c;
    return (la > lb) - (la < lb);
}

MG_API void mg_json_buf_push_escaped(mg_strbuf *out, mg_str input) {
    mg_str esc = mg_json_escape(input);
    mg_strbuf_push(out, esc);
    mg_release_str(esc);
}

MG_API bool mg_json_dec_null(const uint8_t *s, size_t n, size_t *pos) {
    mg_json_skip_ws(s, n, pos);
    if (*pos + 4u <= n && memcmp(s + *pos, "null", 4u) == 0) {
        *pos += 4u;
        return true;
    }
    return false;
}

MG_API const char *mg_json_dec_bool(const uint8_t *s, size_t n, size_t *pos, bool *out, int depth) {
    if (depth > MG_JSON_MAX_DEPTH) return "json depth limit exceeded";
    mg_json_skip_ws(s, n, pos);
    if (*pos >= n) return "invalid json";
    if (*pos + 4u <= n && memcmp(s + *pos, "true", 4u) == 0) {
        *pos += 4u;
        *out = true;
        return NULL;
    }
    if (*pos + 5u <= n && memcmp(s + *pos, "false", 5u) == 0) {
        *pos += 5u;
        *out = false;
        return NULL;
    }
    size_t probe = *pos;
    return mg_json_scan_value(s, n, &probe, depth) ? "expected bool" : "invalid json";
}

MG_API const char *mg_json_dec_str(const uint8_t *s, size_t n, size_t *pos, mg_str *out, int depth) {
    if (depth > MG_JSON_MAX_DEPTH) return "json depth limit exceeded";
    mg_json_skip_ws(s, n, pos);
    if (*pos >= n) return "invalid json";
    if (s[*pos] != '"') {
        size_t probe = *pos;
        return mg_json_scan_value(s, n, &probe, depth) ? "expected string" : "invalid json";
    }
    mg_jbuf buf = { 0 };
    if (!mg_json_scan_string(s, n, pos, &buf)) {
        mg_jbuf_free(&buf);
        return "invalid json";
    }
    *out = mg_str_from_bytes(buf.data ? buf.data : "", (int64_t)buf.len);
    mg_jbuf_free(&buf);
    return NULL;
}

MG_API const char *mg_json_dec_i64_range(const uint8_t *s, size_t n, size_t *pos, int64_t lo, int64_t hi, int64_t *out, int depth) {
    if (depth > MG_JSON_MAX_DEPTH) return "json depth limit exceeded";
    mg_json_skip_ws(s, n, pos);
    if (*pos >= n) return "invalid json";
    size_t start = *pos;
    if (!mg_json_scan_number(s, n, pos)) {
        size_t probe = start;
        return mg_json_scan_value(s, n, &probe, depth) ? "expected integer" : "invalid json";
    }
    const uint8_t *p = s + start;
    size_t len = *pos - start;
    bool neg = false;
    size_t i = 0;
    if (p[0] == '-') { neg = true; i = 1; }
    if (i >= len) return "expected integer";
    if (p[i] == '0' && i + 1u < len) return "expected integer";
    uint64_t limit = neg ? (uint64_t)INT64_MAX + 1u : (uint64_t)INT64_MAX;
    uint64_t acc = 0;
    for (; i < len; ++i) {
        if (p[i] < '0' || p[i] > '9') return "expected integer";
        uint64_t d = (uint64_t)(p[i] - '0');
        if (acc > limit / 10u || (acc == limit / 10u && d > limit % 10u)) return "expected integer";
        acc = acc * 10u + d;
    }
    int64_t v = neg ? (acc == (uint64_t)INT64_MAX + 1u ? INT64_MIN : -(int64_t)acc) : (int64_t)acc;
    if (v < lo || v > hi) return "integer out of range";
    *out = v;
    return NULL;
}

MG_API const char *mg_json_dec_u64_range(const uint8_t *s, size_t n, size_t *pos, uint64_t hi, uint64_t *out, int depth) {
    if (depth > MG_JSON_MAX_DEPTH) return "json depth limit exceeded";
    mg_json_skip_ws(s, n, pos);
    if (*pos >= n) return "invalid json";
    size_t start = *pos;
    if (!mg_json_scan_number(s, n, pos)) {
        size_t probe = start;
        return mg_json_scan_value(s, n, &probe, depth) ? "expected unsigned integer" : "invalid json";
    }
    const uint8_t *p = s + start;
    size_t len = *pos - start;
    if (len == 0 || p[0] == '-') return "expected unsigned integer";
    if (p[0] == '0' && len > 1u) return "expected unsigned integer";
    uint64_t acc = 0;
    for (size_t i = 0; i < len; ++i) {
        if (p[i] < '0' || p[i] > '9') return "expected unsigned integer";
        uint64_t d = (uint64_t)(p[i] - '0');
        if (acc > UINT64_MAX / 10u || (acc == UINT64_MAX / 10u && d > UINT64_MAX % 10u)) return "expected unsigned integer";
        acc = acc * 10u + d;
    }
    if (acc > hi) return "integer out of range";
    *out = acc;
    return NULL;
}

MG_API const char *mg_json_dec_f64(const uint8_t *s, size_t n, size_t *pos, double *out, int depth) {
    if (depth > MG_JSON_MAX_DEPTH) return "json depth limit exceeded";
    mg_json_skip_ws(s, n, pos);
    if (*pos >= n) return "invalid json";
    size_t start = *pos;
    if (!mg_json_scan_number(s, n, pos)) {
        size_t probe = start;
        return mg_json_scan_value(s, n, &probe, depth) ? "expected number" : "invalid json";
    }
    size_t len = *pos - start;
    char stack_buf[128];
    char *tmp = len < sizeof(stack_buf) ? stack_buf : (char *)malloc(len + 1u);
    if (!tmp) mg_panic("out of memory");
    memcpy(tmp, s + start, len);
    tmp[len] = '\0';
    char *endp = NULL;
    double v = strtod(tmp, &endp);
    bool ok = endp == tmp + len && isfinite(v);
    if (tmp != stack_buf) free(tmp);
    if (!ok) return "number out of range";
    *out = v;
    return NULL;
}

MG_API const char *mg_json_dec_f32(const uint8_t *s, size_t n, size_t *pos, float *out, int depth) {
    double dv = 0.0;
    const char *err = mg_json_dec_f64(s, n, pos, &dv, depth);
    if (err) return err;
    float fv = (float)dv;
    if (!isfinite(fv)) return "number out of range";
    *out = fv;
    return NULL;
}

#ifndef MG_MULTI_TU
typedef struct {
    mg_jbuf path;
    mg_str err;
    bool has_err;
} mg_jdec;
#endif

MG_API size_t mg_jdec_push_field(mg_jdec *jd, const char *name, size_t len) {
    size_t mark = jd->path.len;
    if (mark > 0u) {
        if (__builtin_expect(!mg_jbuf_push_byte(&jd->path, '.'), 0)) mg_panic("out of memory");
    }
    if (__builtin_expect(!mg_jbuf_push_bytes(&jd->path, name, len), 0)) mg_panic("out of memory");
    return mark;
}

MG_API size_t mg_jdec_push_index(mg_jdec *jd, size_t idx) {
    size_t mark = jd->path.len;
    char tmp[32];
    int n = snprintf(tmp, sizeof(tmp), "[%zu]", idx);
    if (n > 0) {
        if (__builtin_expect(!mg_jbuf_push_bytes(&jd->path, tmp, (size_t)n), 0)) mg_panic("out of memory");
    }
    return mark;
}

MG_API void mg_jdec_pop(mg_jdec *jd, size_t mark) {
    jd->path.len = mark;
}

static void mg_jdec_set_err_parts(mg_jdec *jd, const char *a, size_t alen, const char *b, size_t blen, const char *c, size_t clen) {
    if (jd->has_err) return;
    mg_jbuf msg = { 0 };
    if (jd->path.len > 0u) {
        if (__builtin_expect(!mg_jbuf_push_bytes(&msg, jd->path.data, jd->path.len), 0)) mg_panic("out of memory");
        if (__builtin_expect(!mg_jbuf_push_bytes(&msg, ": ", 2u), 0)) mg_panic("out of memory");
    }
    if (alen > 0u && __builtin_expect(!mg_jbuf_push_bytes(&msg, a, alen), 0)) mg_panic("out of memory");
    if (blen > 0u && __builtin_expect(!mg_jbuf_push_bytes(&msg, b, blen), 0)) mg_panic("out of memory");
    if (clen > 0u && __builtin_expect(!mg_jbuf_push_bytes(&msg, c, clen), 0)) mg_panic("out of memory");
    jd->err = mg_str_from_bytes(msg.data ? msg.data : "", (int64_t)msg.len);
    mg_jbuf_free(&msg);
    jd->has_err = true;
}

MG_API void mg_jdec_set_err(mg_jdec *jd, const char *reason) {
    mg_jdec_set_err_parts(jd, reason, strlen(reason), NULL, 0u, NULL, 0u);
}

MG_API void mg_jdec_set_err_enum(mg_jdec *jd, const char *bad, size_t blen) {
    mg_jdec_set_err_parts(jd, "unknown enum variant '", 22u, bad, blen, "'", 1u);
}
