#include "monocypher.h"
#include "monocypher-ed25519.h"
#include "inner.h"

MG_API void mg_sha256_raw(const uint8_t *data, int64_t len, uint8_t out[32]) {
    br_sha256_context ctx;
    br_sha256_init(&ctx);
    if (len > 0) br_sha256_update(&ctx, data, (size_t)len);
    br_sha256_out(&ctx, out);
}

MG_API void mg_hmac_sha256_raw(const uint8_t *key, int64_t key_len, const uint8_t *msg, int64_t msg_len, uint8_t out[32]) {
    br_hmac_key_context key_ctx;
    br_hmac_context ctx;
    if (key_len <= 0) {
        key = (const uint8_t *)"";
        key_len = 0;
    }
    br_hmac_key_init(&key_ctx, &br_sha256_vtable, key, (size_t)key_len);
    br_hmac_init(&ctx, &key_ctx, 0);
    if (msg_len > 0) br_hmac_update(&ctx, msg, (size_t)msg_len);
    br_hmac_out(&ctx, out);
    crypto_wipe(&ctx, sizeof(ctx));
    crypto_wipe(&key_ctx, sizeof(key_ctx));
}

MG_API mg_str mg_hex_encode_raw(const uint8_t *data, int64_t len) {
    static const char hex_lower[16] = "0123456789abcdef";
    if (len <= 0) return mg_str_from_bytes("", 0);
    int64_t out_len = len * 2;
    char *buf = (char *)malloc((size_t)out_len);
    if (__builtin_expect(!buf, 0)) mg_panic("out of memory");
    for (int64_t i = 0; i < len; ++i) {
        uint8_t b = data[i];
        buf[i * 2] = hex_lower[b >> 4];
        buf[i * 2 + 1] = hex_lower[b & 0x0fu];
    }
    mg_str res = mg_str_from_bytes(buf, out_len);
    free(buf);
    return res;
}

MG_API mg_str mg_sha256_hex_str(mg_str s) {
    uint8_t digest[32];
    mg_sha256_raw((const uint8_t *)mg_str_ptr(&s), mg_str_len(s), digest);
    return mg_hex_encode_raw(digest, 32);
}

MG_API mg_str mg_hmac_sha256_hex_str(mg_str key, mg_str msg) {
    uint8_t digest[32];
    mg_hmac_sha256_raw(
        (const uint8_t *)mg_str_ptr(&key), mg_str_len(key),
        (const uint8_t *)mg_str_ptr(&msg), mg_str_len(msg),
        digest
    );
    return mg_hex_encode_raw(digest, 32);
}

static bool mg_crypto_bytes_eq(const uint8_t *a, const uint8_t *b, size_t len) {
    int diff = 0;
    while (len >= 64) {
        diff |= crypto_verify64(a, b);
        a += 64;
        b += 64;
        len -= 64;
    }
    if (len != 0) {
        uint8_t tail_a[64] = {0}, tail_b[64] = {0};
        memcpy(tail_a, a, len);
        memcpy(tail_b, b, len);
        diff |= crypto_verify64(tail_a, tail_b);
        crypto_wipe(tail_a, sizeof(tail_a));
        crypto_wipe(tail_b, sizeof(tail_b));
    }
    return diff == 0;
}

MG_API bool mg_const_time_eq(mg_str a, mg_str b) {
    int64_t len = mg_str_len(a);
    return len == mg_str_len(b)
        && mg_crypto_bytes_eq((const uint8_t *)mg_str_ptr(&a), (const uint8_t *)mg_str_ptr(&b), (size_t)len);
}

static inline int mg_crypto_hex_val(uint8_t c) {
    if (c >= '0' && c <= '9') return (int)(c - '0');
    if (c >= 'a' && c <= 'f') return (int)(c - 'a' + 10);
    if (c >= 'A' && c <= 'F') return (int)(c - 'A' + 10);
    return -1;
}

MG_API const char *mg_hex_decode_raw(mg_str s, uint8_t **out_data, int64_t *out_len) {
    int64_t len = mg_str_len(s);
    const uint8_t *p = (const uint8_t *)mg_str_ptr(&s);
    if ((len & 1) != 0) return "invalid hex length";
    int64_t n = len / 2;
    if (n == 0) {
        *out_data = NULL;
        *out_len = 0;
        return NULL;
    }
    uint8_t *buf = (uint8_t *)malloc((size_t)n);
    if (__builtin_expect(!buf, 0)) return "out of memory";
    for (int64_t i = 0; i < n; ++i) {
        int hi = mg_crypto_hex_val(p[i * 2]);
        int lo = mg_crypto_hex_val(p[i * 2 + 1]);
        if (hi < 0 || lo < 0) {
            free(buf);
            return "invalid hex character";
        }
        buf[i] = (uint8_t)((hi << 4) | lo);
    }
    *out_data = buf;
    *out_len = n;
    return NULL;
}

MG_API mg_str mg_base64_encode_raw(const uint8_t *data, int64_t len, bool url_safe) {
    static const char b64_std[65] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    static const char b64_url[65] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    if (len <= 0) return mg_str_from_bytes("", 0);
    const char *tbl = url_safe ? b64_url : b64_std;
    size_t cap = (((size_t)len + 2u) / 3u) * 4u;
    char *buf = (char *)malloc(cap);
    if (__builtin_expect(!buf, 0)) mg_panic("out of memory");
    size_t out = 0;
    int64_t i = 0;
    while (i + 3 <= len) {
        uint32_t n = ((uint32_t)data[i] << 16) | ((uint32_t)data[i + 1] << 8) | (uint32_t)data[i + 2];
        buf[out++] = tbl[(n >> 18) & 63u];
        buf[out++] = tbl[(n >> 12) & 63u];
        buf[out++] = tbl[(n >> 6) & 63u];
        buf[out++] = tbl[n & 63u];
        i += 3;
    }
    int64_t rem = len - i;
    if (rem == 1) {
        uint32_t n = (uint32_t)data[i] << 16;
        buf[out++] = tbl[(n >> 18) & 63u];
        buf[out++] = tbl[(n >> 12) & 63u];
        if (!url_safe) {
            buf[out++] = '=';
            buf[out++] = '=';
        }
    } else if (rem == 2) {
        uint32_t n = ((uint32_t)data[i] << 16) | ((uint32_t)data[i + 1] << 8);
        buf[out++] = tbl[(n >> 18) & 63u];
        buf[out++] = tbl[(n >> 12) & 63u];
        buf[out++] = tbl[(n >> 6) & 63u];
        if (!url_safe) {
            buf[out++] = '=';
        }
    }
    mg_str res = mg_str_from_bytes(buf, (int64_t)out);
    free(buf);
    return res;
}

static inline int mg_b64_val(uint8_t c, bool url_safe) {
    if (c >= 'A' && c <= 'Z') return (int)(c - 'A');
    if (c >= 'a' && c <= 'z') return (int)(c - 'a' + 26);
    if (c >= '0' && c <= '9') return (int)(c - '0' + 52);
    if (url_safe) {
        if (c == '-') return 62;
        if (c == '_') return 63;
    } else {
        if (c == '+') return 62;
        if (c == '/') return 63;
    }
    return -1;
}

MG_API const char *mg_base64_decode_raw(mg_str s, uint8_t **out_data, int64_t *out_len) {
    int64_t len = mg_str_len(s);
    const uint8_t *p = (const uint8_t *)mg_str_ptr(&s);
    if (len == 0) {
        *out_data = NULL;
        *out_len = 0;
        return NULL;
    }
    if ((len & 3) != 0) return "invalid base64 length";
    size_t cap = ((size_t)len / 4u) * 3u;
    uint8_t *buf = (uint8_t *)malloc(cap);
    if (__builtin_expect(!buf, 0)) return "out of memory";
    int64_t out = 0;
    for (int64_t i = 0; i < len; i += 4) {
        bool last = (i + 4 == len);
        uint8_t c0 = p[i], c1 = p[i + 1], c2 = p[i + 2], c3 = p[i + 3];
        if (c0 == '=' || c1 == '=') { free(buf); return "invalid base64 padding"; }
        int v0 = mg_b64_val(c0, false), v1 = mg_b64_val(c1, false);
        if (v0 < 0 || v1 < 0) { free(buf); return "invalid base64 character"; }
        if (c2 == '=') {
            if (!last || c3 != '=' || (v1 & 0x0f) != 0) { free(buf); return "invalid base64 padding"; }
            buf[out++] = (uint8_t)(((uint32_t)v0 << 2) | ((uint32_t)v1 >> 4));
        } else if (c3 == '=') {
            if (!last) { free(buf); return "invalid base64 padding"; }
            int v2 = mg_b64_val(c2, false);
            if (v2 < 0) { free(buf); return "invalid base64 character"; }
            if ((v2 & 0x03) != 0) { free(buf); return "invalid base64 padding"; }
            buf[out++] = (uint8_t)(((uint32_t)v0 << 2) | ((uint32_t)v1 >> 4));
            buf[out++] = (uint8_t)((((uint32_t)v1 & 0x0fu) << 4) | ((uint32_t)v2 >> 2));
        } else {
            int v2 = mg_b64_val(c2, false), v3 = mg_b64_val(c3, false);
            if (v2 < 0 || v3 < 0) { free(buf); return "invalid base64 character"; }
            uint32_t n = ((uint32_t)v0 << 18) | ((uint32_t)v1 << 12) | ((uint32_t)v2 << 6) | (uint32_t)v3;
            buf[out++] = (uint8_t)((n >> 16) & 0xffu);
            buf[out++] = (uint8_t)((n >> 8) & 0xffu);
            buf[out++] = (uint8_t)(n & 0xffu);
        }
    }
    *out_data = buf;
    *out_len = out;
    return NULL;
}

MG_API const char *mg_base64url_decode_raw(mg_str s, uint8_t **out_data, int64_t *out_len) {
    int64_t len = mg_str_len(s);
    const uint8_t *p = (const uint8_t *)mg_str_ptr(&s);
    if (len == 0) {
        *out_data = NULL;
        *out_len = 0;
        return NULL;
    }
    int64_t rem = len & 3;
    if (rem == 1) return "invalid base64url length";
    size_t cap = ((size_t)len * 3u) / 4u + 1u;
    uint8_t *buf = (uint8_t *)malloc(cap);
    if (__builtin_expect(!buf, 0)) return "out of memory";
    int64_t full = len - rem;
    int64_t out = 0;
    for (int64_t i = 0; i < full; i += 4) {
        int v0 = mg_b64_val(p[i], true), v1 = mg_b64_val(p[i + 1], true);
        int v2 = mg_b64_val(p[i + 2], true), v3 = mg_b64_val(p[i + 3], true);
        if (v0 < 0 || v1 < 0 || v2 < 0 || v3 < 0) { free(buf); return "invalid base64url character"; }
        uint32_t n = ((uint32_t)v0 << 18) | ((uint32_t)v1 << 12) | ((uint32_t)v2 << 6) | (uint32_t)v3;
        buf[out++] = (uint8_t)((n >> 16) & 0xffu);
        buf[out++] = (uint8_t)((n >> 8) & 0xffu);
        buf[out++] = (uint8_t)(n & 0xffu);
    }
    if (rem == 2) {
        int v0 = mg_b64_val(p[full], true), v1 = mg_b64_val(p[full + 1], true);
        if (v0 < 0 || v1 < 0) { free(buf); return "invalid base64url character"; }
        if ((v1 & 0x0f) != 0) { free(buf); return "invalid base64url padding"; }
        buf[out++] = (uint8_t)(((uint32_t)v0 << 2) | ((uint32_t)v1 >> 4));
    } else if (rem == 3) {
        int v0 = mg_b64_val(p[full], true), v1 = mg_b64_val(p[full + 1], true), v2 = mg_b64_val(p[full + 2], true);
        if (v0 < 0 || v1 < 0 || v2 < 0) { free(buf); return "invalid base64url character"; }
        if ((v2 & 0x03) != 0) { free(buf); return "invalid base64url padding"; }
        buf[out++] = (uint8_t)(((uint32_t)v0 << 2) | ((uint32_t)v1 >> 4));
        buf[out++] = (uint8_t)((((uint32_t)v1 & 0x0fu) << 4) | ((uint32_t)v2 >> 2));
    }
    *out_data = buf;
    *out_len = out;
    return NULL;
}

static inline bool mg_url_unreserved(uint8_t c) {
    return (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9')
        || c == '-' || c == '.' || c == '_' || c == '~';
}

MG_API mg_str mg_url_encode_str(mg_str s) {
    static const char hex_upper[16] = "0123456789ABCDEF";
    int64_t len = mg_str_len(s);
    const uint8_t *p = (const uint8_t *)mg_str_ptr(&s);
    if (len <= 0) return mg_str_from_bytes("", 0);
    size_t cap = (size_t)len * 3u;
    char *buf = (char *)malloc(cap);
    if (__builtin_expect(!buf, 0)) mg_panic("out of memory");
    size_t out = 0;
    for (int64_t i = 0; i < len; ++i) {
        uint8_t b = p[i];
        if (mg_url_unreserved(b)) {
            buf[out++] = (char)b;
        } else {
            buf[out++] = '%';
            buf[out++] = hex_upper[b >> 4];
            buf[out++] = hex_upper[b & 0x0fu];
        }
    }
    mg_str res = mg_str_from_bytes(buf, (int64_t)out);
    free(buf);
    return res;
}

MG_API const char *mg_url_decode_str(mg_str s, mg_str *out_str) {
    int64_t len = mg_str_len(s);
    const uint8_t *p = (const uint8_t *)mg_str_ptr(&s);
    if (len <= 0) {
        *out_str = mg_str_from_bytes("", 0);
        return NULL;
    }
    char *buf = (char *)malloc((size_t)len);
    if (__builtin_expect(!buf, 0)) return "out of memory";
    size_t out = 0;
    for (int64_t i = 0; i < len; ) {
        if (p[i] == '%') {
            if (i + 2 >= len) {
                free(buf);
                return "invalid percent encoding";
            }
            int hi = mg_crypto_hex_val(p[i + 1]);
            int lo = mg_crypto_hex_val(p[i + 2]);
            if (hi < 0 || lo < 0) {
                free(buf);
                return "invalid percent encoding";
            }
            buf[out++] = (char)((hi << 4) | lo);
            i += 3;
        } else {
            buf[out++] = (char)p[i];
            i += 1;
        }
    }
    if (!mg_valid_utf8(buf, out)) {
        free(buf);
        return "invalid utf-8";
    }
    *out_str = mg_str_from_bytes(buf, (int64_t)out);
    free(buf);
    return NULL;
}

MG_API void mg_sha512_raw(const uint8_t *data, int64_t len, uint8_t out[64]) {
    crypto_sha512(out, data, len > 0 ? (size_t)len : 0);
}

MG_API mg_str mg_sha512_hex_str(mg_str input) {
    uint8_t digest[64];
    mg_sha512_raw((const uint8_t *)mg_str_ptr(&input), mg_str_len(input), digest);
    return mg_hex_encode_raw(digest, sizeof(digest));
}

static const uint8_t mg_ed_identity_y[32] = {1};
static const uint8_t mg_ed_minus_one_y[32] = {
    0xec, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f,
};

static bool mg_ed_canonical_point(const uint8_t y[32], bool negative) {
    for (int i = 31; i > 0; --i) {
        if (y[i] != mg_ed_minus_one_y[i]) {
            return !negative || memcmp(y, mg_ed_identity_y, 32) != 0;
        }
    }
    return y[0] <= mg_ed_minus_one_y[0] && !(negative && y[0] == mg_ed_minus_one_y[0]);
}

static bool mg_ed_small_order(const uint8_t y[32]) {
    static const uint8_t small_order_y[][32] = {
        {0},
        {
            0x26, 0xe8, 0x95, 0x8f, 0xc2, 0xb2, 0x27, 0xb0,
            0x45, 0xc3, 0xf4, 0x89, 0xf2, 0xef, 0x98, 0xf0,
            0xd5, 0xdf, 0xac, 0x05, 0xd3, 0xc6, 0x33, 0x39,
            0xb1, 0x38, 0x02, 0x88, 0x6d, 0x53, 0xfc, 0x05,
        },
        {
            0xc7, 0x17, 0x6a, 0x70, 0x3d, 0x4d, 0xd8, 0x4f,
            0xba, 0x3c, 0x0b, 0x76, 0x0d, 0x10, 0x67, 0x0f,
            0x2a, 0x20, 0x53, 0xfa, 0x2c, 0x39, 0xcc, 0xc6,
            0x4e, 0xc7, 0xfd, 0x77, 0x92, 0xac, 0x03, 0x7a,
        },
    };
    if (memcmp(y, mg_ed_identity_y, 32) == 0 || memcmp(y, mg_ed_minus_one_y, 32) == 0) {
        return true;
    }
    for (size_t i = 0; i < sizeof(small_order_y) / sizeof(small_order_y[0]); ++i) {
        if (memcmp(y, small_order_y[i], 32) == 0) return true;
    }
    return false;
}

MG_API const char *mg_ed25519_public_key_raw(const uint8_t *seed, int64_t seed_len, uint8_t out_pk[32]) {
    if (seed_len != 32) return "invalid ed25519 seed length";
    uint8_t seed_copy[32], secret_key[64];
    memcpy(seed_copy, seed, sizeof(seed_copy));
    crypto_ed25519_key_pair(secret_key, out_pk, seed_copy);
    crypto_wipe(secret_key, sizeof(secret_key));
    return NULL;
}

MG_API const char *mg_ed25519_sign_raw(
    const uint8_t *seed, int64_t seed_len, const uint8_t *msg, int64_t msg_len, uint8_t out_sig[64]
) {
    if (seed_len != 32) return "invalid ed25519 seed length";
    uint8_t seed_copy[32], secret_key[64], public_key[32];
    memcpy(seed_copy, seed, sizeof(seed_copy));
    crypto_ed25519_key_pair(secret_key, public_key, seed_copy);
    crypto_ed25519_sign(out_sig, secret_key, msg, msg_len > 0 ? (size_t)msg_len : 0);
    crypto_wipe(secret_key, sizeof(secret_key));
    return NULL;
}

MG_API bool mg_ed25519_verify_raw(
    const uint8_t *pk, int64_t pk_len, const uint8_t *msg, int64_t msg_len, const uint8_t *sig, int64_t sig_len
) {
    if (pk_len != 32 || sig_len != 64) return false;
    uint8_t a_y[32], r_y[32];
    memcpy(a_y, pk, sizeof(a_y));
    memcpy(r_y, sig, sizeof(r_y));
    a_y[31] &= 0x7f;
    r_y[31] &= 0x7f;
    if (!mg_ed_canonical_point(a_y, pk[31] >> 7) || !mg_ed_canonical_point(r_y, sig[31] >> 7)
        || mg_ed_small_order(a_y)) return false;
    return crypto_ed25519_check(sig, pk, msg, msg_len > 0 ? (size_t)msg_len : 0) == 0;
}
