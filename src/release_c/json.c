#include "yyjson.h"

#ifndef MG_MULTI_TU
#define MG_JSON_MAX_DEPTH 128
typedef struct { char *data; size_t len; size_t cap; } mg_jbuf;
typedef struct { mg_jbuf path; mg_str err; bool has_err; } mg_jdec;
#endif

static inline bool mg_json_is_ws(uint8_t b) { return b == ' ' || b == '\t' || b == '\n' || b == '\r'; }
static inline void mg_json_skip_ws(const uint8_t *s, size_t n, size_t *pos) { while (*pos < n && mg_json_is_ws(s[*pos])) (*pos)++; }

static void mg_jbuf_free(mg_jbuf *b) {
    free(b->data);
    b->data = NULL;
    b->len = 0;
    b->cap = 0;
}

static bool mg_jbuf_reserve(mg_jbuf *b, size_t extra) {
    if (extra > SIZE_MAX - b->len) return false;
    size_t need = b->len + extra;
    if (need <= b->cap) return true;
    size_t ncap = b->cap ? b->cap : 64u;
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

static bool mg_jbuf_push_bytes(mg_jbuf *b, const char *p, size_t n) {
    if (n == 0) return true;
    if (!mg_jbuf_reserve(b, n)) return false;
    memcpy(b->data + b->len, p, n);
    b->len += n;
    return true;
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

static bool mg_json_depth_ok(yyjson_val *val, size_t depth) {
    const yyjson_val *ends[MG_JSON_MAX_DEPTH];
    size_t base = depth;
    for (;;) {
        if (yyjson_is_ctn(val)) {
            yyjson_val *end = (yyjson_val *)((char *)val + val->uni.ofs);
            if (depth == MG_JSON_MAX_DEPTH && yyjson_get_len(val)) return false;
            if ((size_t)(end - val) > MG_JSON_MAX_DEPTH - depth + 1u) {
                ends[depth++] = end;
                ++val;
                continue;
            }
            val = end;
        } else {
            ++val;
        }
        while (depth > base && val == ends[depth - 1]) --depth;
        if (depth == base) return true;
    }
}

static yyjson_doc *mg_json_read(const char *s, size_t n, yyjson_read_flag flags, yyjson_read_err *err) {
    return yyjson_read_opts((char *)s, n, YYJSON_READ_BIGNUM_AS_RAW | flags, NULL, err);
}

MG_API yyjson_doc *mg_json_read_text(mg_str text) {
    size_t n = (size_t)mg_str_len(text);
    yyjson_doc *doc = mg_json_read(mg_str_ptr(&text), n, 0, NULL);
    if (doc && n >= 2u * (MG_JSON_MAX_DEPTH + 1u) && !mg_json_depth_ok(yyjson_doc_get_root(doc), 0)) {
        yyjson_doc_free(doc);
        return NULL;
    }
    return doc;
}

MG_API bool mg_json_valid(mg_str text) {
    yyjson_doc *doc = mg_json_read_text(text);
    if (!doc) return false;
    yyjson_doc_free(doc);
    return true;
}

static yyjson_doc *mg_json_prefix(const uint8_t *s, size_t n, size_t *pos) {
    mg_json_skip_ws(s, n, pos);
    size_t start = *pos;
    size_t rem = n - start;
    for (size_t len = rem < 64 ? rem : 64;; len = len <= rem / 2 ? len * 2 : rem) {
        yyjson_read_err err;
        yyjson_doc *doc = mg_json_read((const char *)s + start, len, YYJSON_READ_STOP_WHEN_DONE, &err);
        if (doc) {
            size_t used = yyjson_doc_get_read_size(doc);
            yyjson_val *val = yyjson_doc_get_root(doc);
            if (used < len || len == rem || (!yyjson_is_num(val) && !yyjson_is_raw(val))) {
                *pos += used;
                return doc;
            }
            yyjson_doc_free(doc);
        } else if (len == rem || (err.code != YYJSON_READ_ERROR_UNEXPECTED_END && err.pos + 8 < len)) {
            return NULL;
        }
    }
}

MG_API const char *mg_json_val_bool(yyjson_val *val, bool *out) {
    if (!yyjson_is_bool(val)) return "expected bool";
    *out = yyjson_get_bool(val);
    return NULL;
}

MG_API const char *mg_json_val_str(yyjson_val *val, mg_str *out) {
    if (!yyjson_is_str(val)) return "expected string";
    *out = mg_str_from_bytes(yyjson_get_str(val), (int64_t)yyjson_get_len(val));
    return NULL;
}

MG_API const char *mg_json_val_i64_range(yyjson_val *val, int64_t lo, int64_t hi, int64_t *out) {
    if (!yyjson_is_int(val) || (yyjson_is_uint(val) && yyjson_get_uint(val) > INT64_MAX)) {
        return "expected integer";
    }
    int64_t v = yyjson_get_sint(val);
    if (v < lo || v > hi) return "integer out of range";
    *out = v;
    return NULL;
}

MG_API const char *mg_json_val_u64_range(yyjson_val *val, uint64_t hi, uint64_t *out) {
    if (!yyjson_is_uint(val)) return "expected unsigned integer";
    uint64_t v = yyjson_get_uint(val);
    if (v > hi) return "integer out of range";
    *out = v;
    return NULL;
}

MG_API const char *mg_json_val_f64(yyjson_val *val, double *out) {
    yyjson_val number;
    if (yyjson_is_raw(val)) {
        if (!yyjson_read_number(yyjson_get_raw(val), &number, 0, NULL, NULL)) return "number out of range";
        val = &number;
    }
    if (!yyjson_is_num(val)) return "expected number";
    double v = yyjson_is_sint(val) && yyjson_get_sint(val) == 0 ? -0.0 : yyjson_get_num(val);
    if (!isfinite(v)) return "number out of range";
    *out = v;
    return NULL;
}

MG_API const char *mg_json_val_f32(yyjson_val *val, float *out) {
    double v;
    const char *err = mg_json_val_f64(val, &v);
    if (err) return err;
    float f = (float)v;
    if (!isfinite(f)) return "number out of range";
    *out = f;
    return NULL;
}

static const char *mg_json_field(mg_str obj, mg_str key, yyjson_doc **doc, yyjson_val **out) {
    *doc = mg_json_read_text(obj);
    if (!*doc) return "invalid json";
    yyjson_val *root = yyjson_doc_get_root(*doc);
    if (!yyjson_is_obj(root)) return "expected json object";
    yyjson_obj_iter iter = yyjson_obj_iter_with(root);
    yyjson_val *field;
    *out = NULL;
    while ((field = yyjson_obj_iter_next(&iter))) {
        if (yyjson_equals_strn(field, mg_str_ptr(&key), (size_t)mg_str_len(key))) {
            *out = yyjson_obj_iter_get_val(field);
        }
    }
    return *out ? NULL : "missing key";
}

MG_API const char *mg_json_get_str(mg_str obj, mg_str key, mg_str *out) {
    yyjson_doc *doc;
    yyjson_val *val;
    const char *err = mg_json_field(obj, key, &doc, &val);
    if (!err) err = mg_json_val_str(val, out);
    yyjson_doc_free(doc);
    return err;
}

MG_API const char *mg_json_get_i64(mg_str obj, mg_str key, int64_t *out) {
    yyjson_doc *doc;
    yyjson_val *val;
    const char *err = mg_json_field(obj, key, &doc, &val);
    if (!err && mg_json_val_i64_range(val, INT64_MIN, INT64_MAX, out)) err = "expected i64";
    yyjson_doc_free(doc);
    return err;
}

MG_API const char *mg_json_get_bool(mg_str obj, mg_str key, bool *out) {
    yyjson_doc *doc;
    yyjson_val *val;
    const char *err = mg_json_field(obj, key, &doc, &val);
    if (!err) err = mg_json_val_bool(val, out);
    yyjson_doc_free(doc);
    return err;
}

static bool mg_json_measure(const uint8_t *s, size_t n, size_t *pos) {
    yyjson_doc *doc = mg_json_prefix(s, n, pos);
    if (!doc) return false;
    yyjson_doc_free(doc);
    return true;
}

MG_API const char *mg_json_get_raw(mg_str obj, mg_str key, mg_str *out) {
    yyjson_doc *doc;
    yyjson_val *val;
    const char *err = mg_json_field(obj, key, &doc, &val);
    if (!err) {
        const uint8_t *s = (const uint8_t *)mg_str_ptr(&obj);
        size_t n = (size_t)mg_str_len(obj), pos = 0;
        yyjson_obj_iter iter = yyjson_obj_iter_with(yyjson_doc_get_root(doc));
        yyjson_val *field;
        mg_json_skip_ws(s, n, &pos);
        while ((field = yyjson_obj_iter_next(&iter))) {
            ++pos;
            if (!mg_json_measure(s, n, &pos)) { err = "invalid json"; break; }
            mg_json_skip_ws(s, n, &pos);
            ++pos;
            mg_json_skip_ws(s, n, &pos);
            size_t start = pos;
            if (!mg_json_measure(s, n, &pos)) { err = "invalid json"; break; }
            if (yyjson_obj_iter_get_val(field) == val) {
                *out = mg_str_from_bytes((const char *)s + start, (int64_t)(pos - start));
                break;
            }
            mg_json_skip_ws(s, n, &pos);
        }
    }
    yyjson_doc_free(doc);
    return err;
}

MG_API const char *mg_json_array_items_raw(mg_str arr, mg_str **out_items, int64_t *out_len) {
    *out_items = NULL;
    *out_len = 0;
    yyjson_doc *doc = mg_json_read_text(arr);
    if (!doc) return "invalid json";
    yyjson_val *root = yyjson_doc_get_root(doc);
    if (!yyjson_is_arr(root)) {
        yyjson_doc_free(doc);
        return "expected json array";
    }
    size_t count = yyjson_arr_size(root);
    yyjson_doc_free(doc);
    if (!count) return NULL;

    const uint8_t *s = (const uint8_t *)mg_str_ptr(&arr);
    size_t n = (size_t)mg_str_len(arr), pos = 0;
    mg_str *items = calloc(count, sizeof(*items));
    if (!items) mg_panic("out of memory");
    mg_json_skip_ws(s, n, &pos);
    for (size_t i = 0; i < count; ++i) {
        ++pos;
        mg_json_skip_ws(s, n, &pos);
        size_t start = pos;
        if (!mg_json_measure(s, n, &pos)) {
            for (size_t j = 0; j < i; ++j) mg_release_str(items[j]);
            free(items);
            return "invalid json";
        }
        items[i] = mg_str_from_bytes((const char *)s + start, (int64_t)(pos - start));
        mg_json_skip_ws(s, n, &pos);
    }
    *out_items = items;
    *out_len = (int64_t)count;
    return NULL;
}

MG_API const char *mg_json_parse_str(mg_str raw, mg_str *out) {
    yyjson_doc *doc = mg_json_read_text(raw);
    if (!doc) return "invalid json";
    const char *err = mg_json_val_str(yyjson_doc_get_root(doc), out);
    yyjson_doc_free(doc);
    return err;
}

#ifndef MG_MULTI_TU
static inline void mg_json_push_bytes(mg_strbuf *out, const char *s, size_t n) {
    mg_strbuf_reserve(out, (int64_t)n);
    memcpy(out->hdr->data + out->len, s, n);
    out->len += (int64_t)n;
}

#endif

MG_API void mg_json_buf_push_escaped(mg_strbuf *out, mg_str input) {
    static const char hex[] = "0123456789abcdef";
    static const char esc[] = { [8] = 'b', [9] = 't', [10] = 'n', [12] = 'f', [13] = 'r' };
    size_t n = (size_t)mg_str_len(input);
    const unsigned char *s = (const unsigned char *)mg_str_ptr(&input);
    mg_strbuf_reserve(out, (int64_t)(n + 2));
    out->hdr->data[out->len++] = '"';
    size_t start = 0;
    for (size_t i = 0; i < n; ++i) {
        unsigned char ch = s[i];
        if (ch >= 32 && ch != '"' && ch != '\\') continue;
        if (i > start) mg_json_push_bytes(out, (const char *)s + start, i - start);
        char escaped[6] = { '\\', 'u', '0', '0', hex[ch >> 4], hex[ch & 15] };
        if (ch == '"' || ch == '\\' || (ch < sizeof(esc) && esc[ch])) {
            escaped[1] = ch < sizeof(esc) ? esc[ch] : (char)ch;
            mg_json_push_bytes(out, escaped, 2);
        } else {
            mg_json_push_bytes(out, escaped, sizeof(escaped));
        }
        start = i + 1;
    }
    if (n > start) mg_json_push_bytes(out, (const char *)s + start, n - start);
    mg_strbuf_push_byte(out, '"');
}

MG_API mg_str mg_json_escape(mg_str input) {
    mg_strbuf buf = { 0 };
    mg_json_buf_push_escaped(&buf, input);
    return mg_strbuf_take_str(&buf);
}

static bool mg_json_should_round_tie_up(double v, bool single, const char *digits, int len, int exp10) {
    if (len <= 0 || len > 17) return false;
    int last = digits[len - 1] - '0';
    if ((last & 1) != 0) return false;
    uint64_t sig;
    int bexp;
    if (single) {
        float fv = (float)v;
        uint32_t bits = 0;
        memcpy(&bits, &fv, 4);
        uint32_t eb = (bits >> 23) & 0xffu;
        sig = (uint64_t)(bits & 0x7fffffu);
        if (eb == 0) {
            if (!sig) return false;
            bexp = -149;
        } else {
            sig |= (1ull << 23);
            bexp = (int)eb - 150;
        }
    } else {
        uint64_t bits = 0;
        memcpy(&bits, &v, 8);
        uint64_t eb = (bits >> 52) & 0x7ffu;
        sig = bits & 0xfffffffffffffull;
        if (eb == 0) {
            if (!sig) return false;
            bexp = -1074;
        } else {
            sig |= (1ull << 52);
            bexp = (int)eb - 1075;
        }
    }
    int tz = __builtin_ctzll(sig);
    uint64_t sig_odd = sig >> tz;
    int p2 = bexp + tz;
    if (p2 != exp10 - 1) return false;
    if (exp10 < -27 || exp10 > 27) return false;
    uint64_t m = 0;
    for (int i = 0; i < len; ++i) m = m * 10u + (uint64_t)(digits[i] - '0');
    __uint128_t p5 = 1;
    int ae = exp10 < 0 ? -exp10 : exp10;
    for (int i = 0; i < ae; ++i) p5 *= 5u;
    __uint128_t lhs = (exp10 < 0) ? ((__uint128_t)sig_odd * p5) : (__uint128_t)sig_odd;
    __uint128_t rhs = (exp10 >= 0) ? ((__uint128_t)(2u * m + 1u) * p5) : (__uint128_t)(2u * m + 1u);
    if (lhs != rhs) return false;
    char cand[64];
    int clen = snprintf(cand, sizeof(cand), "%llue%d", (unsigned long long)(m + 1u), exp10);
    if (clen <= 0 || (size_t)clen >= sizeof(cand)) return false;
    double parsed = single ? (double)strtof(cand, NULL) : strtod(cand, NULL);
    double target = single ? (double)fabsf((float)v) : fabs(v);
    return parsed == target;
}

MG_API void mg_json_buf_push_float(mg_strbuf *out, double v, bool single) {
    if (!isfinite(v)) { mg_json_push_bytes(out, "null", 4); return; }
    yyjson_val val = { 0 };
    if (single) yyjson_set_float(&val, (float)v);
    else yyjson_set_real(&val, v);
    char buf[64];
    char *end = yyjson_write_number(&val, buf);
    if (!end) mg_panic("json float encode failed");
    char *exp = memchr(buf, 'e', (size_t)(end - buf));
    if (!exp) {
        if (end - buf >= 2 && end[-2] == '.' && end[-1] == '0') end -= 2;
        char *start = buf + (buf[0] == '-');
        char *dot = memchr(start, '.', (size_t)(end - start));
        char *last_p = end - 1;
        while (last_p > start && (*last_p == '0' || *last_p == '.')) --last_p;
        if (last_p >= start && ((*last_p - '0') & 1) == 0) {
            char dtmp[32];
            int dlen = 0;
            int point = (int)((dot ? dot : end) - start);
            for (char *q = start; q <= last_p && dlen < 32; ++q) {
                if (*q != '.') dtmp[dlen++] = *q;
            }
            int lead = 0;
            while (lead < dlen && dtmp[lead] == '0') { ++lead; --point; }
            if (lead < dlen && mg_json_should_round_tie_up(v, single, dtmp + lead, dlen - lead, point - (dlen - lead))) {
                *last_p = (char)(*last_p + 1);
            }
        }
        mg_json_push_bytes(out, buf, (size_t)(end - buf));
        return;
    }

    char *start = buf + (buf[0] == '-');
    char *dot = memchr(start, '.', (size_t)(exp - start));
    int point = (int)((dot ? dot : exp) - start) + atoi(exp + 1);
    if (dot) memmove(dot, dot + 1, (size_t)(exp - dot - 1));
    int digits = (int)(exp - start) - (dot != NULL);
    while (digits > 1 && start[digits - 1] == '0') --digits;
    if (mg_json_should_round_tie_up(v, single, start, digits, point - digits)) {
        start[digits - 1] = (char)(start[digits - 1] + 1);
    }
    char plain[384];
    char *p = plain;
    if (buf[0] == '-') *p++ = '-';
    if (point <= 0) {
        *p++ = '0';
        *p++ = '.';
        memset(p, '0', (size_t)-point);
        p -= point;
        memcpy(p, start, (size_t)digits);
        p += digits;
    } else if (point >= digits) {
        memcpy(p, start, (size_t)digits);
        memset(p + digits, '0', (size_t)(point - digits));
        p += point;
    } else {
        memcpy(p, start, (size_t)point);
        p += point;
        *p++ = '.';
        memcpy(p, start + point, (size_t)(digits - point));
        p += digits - point;
    }
    mg_json_push_bytes(out, plain, (size_t)(p - plain));
}

static void mg_jdec_add_path(mg_jdec *jd, const char *text, size_t len, bool index) {
    size_t tag = (len << 1) | (size_t)index;
    if (!mg_jbuf_push_bytes(&jd->path, text, len) ||
        !mg_jbuf_push_bytes(&jd->path, (const char *)&tag, sizeof(tag))) mg_panic("out of memory");
}

MG_API void mg_jdec_prepend_field(mg_jdec *jd, const char *name, size_t len) {
    mg_jdec_add_path(jd, name, len, false);
}

MG_API void mg_jdec_prepend_index(mg_jdec *jd, size_t idx) {
    char tmp[3 * sizeof(idx) + 2];
    char *p = tmp + sizeof(tmp);
    *--p = ']';
    do {
        *--p = (char)('0' + idx % 10);
        idx /= 10;
    } while (idx);
    *--p = '[';
    mg_jdec_add_path(jd, p, (size_t)(tmp + sizeof(tmp) - p), true);
}

MG_API void mg_jdec_set_err(mg_jdec *jd, const char *reason) {
    if (jd->has_err) return;
    jd->err = mg_str_from_cstr(reason);
    jd->has_err = true;
}

MG_API void mg_jdec_set_err_enum(mg_jdec *jd, const char *bad, size_t len) {
    if (jd->has_err) return;
    mg_strbuf msg = { 0 };
    mg_json_push_bytes(&msg, "unknown enum variant '", sizeof("unknown enum variant '") - 1);
    if (len) mg_json_push_bytes(&msg, bad, len);
    mg_strbuf_push_byte(&msg, '\'');
    jd->err = mg_strbuf_take_str(&msg);
    jd->has_err = true;
}

MG_API void mg_jdec_finish(mg_jdec *jd) {
    if (!jd->path.len) return;
    mg_strbuf msg = { 0 };
    size_t pos = jd->path.len;
    while (pos) {
        size_t tag;
        pos -= sizeof(tag);
        memcpy(&tag, jd->path.data + pos, sizeof(tag));
        size_t len = tag >> 1;
        pos -= len;
        if (!(tag & 1u) && msg.len) mg_strbuf_push_byte(&msg, '.');
        if (len) mg_json_push_bytes(&msg, jd->path.data + pos, len);
    }
    if (msg.len) {
        mg_json_push_bytes(&msg, ": ", 2);
        mg_strbuf_push(&msg, jd->err);
        mg_release_str(jd->err);
        jd->err = mg_strbuf_take_str(&msg);
    }
    mg_jbuf_free(&jd->path);
}

MG_API yyjson_doc *mg_json_diag_value(const uint8_t *s, size_t n, size_t *pos, int depth) {
    if (depth > MG_JSON_MAX_DEPTH) return NULL;
    yyjson_doc *doc = mg_json_prefix(s, n, pos);
    if (!doc && *pos < n) {
        size_t digit = *pos + (s[*pos] == '-');
        if (n - digit >= 2 && s[digit] == '0' && s[digit + 1] >= '0' && s[digit + 1] <= '9') {
            size_t end = digit + 1;
            doc = mg_json_read((const char *)s + *pos, end - *pos, 0, NULL);
            if (doc) *pos = end;
        }
    }
    if (doc && !mg_json_depth_ok(yyjson_doc_get_root(doc), (size_t)depth)) {
        yyjson_doc_free(doc);
        return NULL;
    }
    return doc;
}

MG_API bool mg_json_diag_skip(const uint8_t *s, size_t n, size_t *pos, int depth) {
    yyjson_doc *doc = mg_json_diag_value(s, n, pos, depth);
    if (!doc) return false;
    yyjson_doc_free(doc);
    return true;
}

MG_API bool mg_json_diag_open(const uint8_t *s, size_t n, size_t *pos, uint8_t open,
                             const char *expected, mg_jdec *jd, int depth) {
    mg_json_skip_ws(s, n, pos);
    if (*pos < n && s[*pos] == open) {
        ++*pos;
        return true;
    }
    mg_jdec_set_err(jd, mg_json_diag_skip(s, n, pos, depth) ? expected : "invalid json");
    return false;
}

MG_API yyjson_doc *mg_json_diag_key(const uint8_t *s, size_t n, size_t *pos, mg_jdec *jd) {
    mg_json_skip_ws(s, n, pos);
    if (*pos < n && s[*pos] == '"') {
        yyjson_doc *doc = mg_json_prefix(s, n, pos);
        if (doc) {
            mg_json_skip_ws(s, n, pos);
            if (*pos < n && s[*pos] == ':') {
                ++*pos;
                return doc;
            }
            yyjson_doc_free(doc);
        }
    }
    mg_jdec_set_err(jd, "invalid json");
    return NULL;
}

MG_API bool mg_json_diag_empty(const uint8_t *s, size_t n, size_t *pos, uint8_t close) {
    mg_json_skip_ws(s, n, pos);
    if (*pos == n || s[*pos] != close) return false;
    ++*pos;
    return true;
}

MG_API bool mg_json_diag_more(const uint8_t *s, size_t n, size_t *pos, uint8_t close, mg_jdec *jd) {
    if (mg_json_diag_empty(s, n, pos, close)) return false;
    if (*pos < n && s[*pos] == ',') {
        ++*pos;
        return true;
    }
    mg_jdec_set_err(jd, "invalid json");
    return false;
}

MG_API bool mg_json_diag_null(const uint8_t *s, size_t n, size_t *pos) {
    mg_json_skip_ws(s, n, pos);
    if (n - *pos < 4 || memcmp(s + *pos, "null", 4) != 0) return false;
    *pos += 4;
    return true;
}
