static const uint32_t mg_sha256_k[64] = {
    0x428a2f98u, 0x71374491u, 0xb5c0fbcfu, 0xe9b5dba5u, 0x3956c25bu, 0x59f111f1u, 0x923f82a4u, 0xab1c5ed5u,
    0xd807aa98u, 0x12835b01u, 0x243185beu, 0x550c7dc3u, 0x72be5d74u, 0x80deb1feu, 0x9bdc06a7u, 0xc19bf174u,
    0xe49b69c1u, 0xefbe4786u, 0x0fc19dc6u, 0x240ca1ccu, 0x2de92c6fu, 0x4a7484aau, 0x5cb0a9dcu, 0x76f988dau,
    0x983e5152u, 0xa831c66du, 0xb00327c8u, 0xbf597fc7u, 0xc6e00bf3u, 0xd5a79147u, 0x06ca6351u, 0x14292967u,
    0x27b70a85u, 0x2e1b2138u, 0x4d2c6dfcu, 0x53380d13u, 0x650a7354u, 0x766a0abbu, 0x81c2c92eu, 0x92722c85u,
    0xa2bfe8a1u, 0xa81a664bu, 0xc24b8b70u, 0xc76c51a3u, 0xd192e819u, 0xd6990624u, 0xf40e3585u, 0x106aa070u,
    0x19a4c116u, 0x1e376c08u, 0x2748774cu, 0x34b0bcb5u, 0x391c0cb3u, 0x4ed8aa4au, 0x5b9cca4fu, 0x682e6ff3u,
    0x748f82eeu, 0x78a5636fu, 0x84c87814u, 0x8cc70208u, 0x90befffau, 0xa4506cebu, 0xbef9a3f7u, 0xc67178f2u
};

typedef struct mg_sha256_ctx {
    uint32_t state[8];
    uint8_t buf[64];
    size_t buf_len;
    uint64_t total_len;
} mg_sha256_ctx;

static inline uint32_t mg_rotr32(uint32_t x, uint32_t n) {
    return (x >> n) | (x << (32u - n));
}

static void mg_sha256_init(mg_sha256_ctx *ctx) {
    ctx->state[0] = 0x6a09e667u;
    ctx->state[1] = 0xbb67ae85u;
    ctx->state[2] = 0x3c6ef372u;
    ctx->state[3] = 0xa54ff53au;
    ctx->state[4] = 0x510e527fu;
    ctx->state[5] = 0x9b05688cu;
    ctx->state[6] = 0x1f83d9abu;
    ctx->state[7] = 0x5be0cd19u;
    ctx->buf_len = 0;
    ctx->total_len = 0;
}

static void mg_sha256_compress(mg_sha256_ctx *ctx, const uint8_t block[64]) {
    uint32_t w[64];
    for (int i = 0; i < 16; ++i) {
        w[i] = ((uint32_t)block[i * 4] << 24)
             | ((uint32_t)block[i * 4 + 1] << 16)
             | ((uint32_t)block[i * 4 + 2] << 8)
             | (uint32_t)block[i * 4 + 3];
    }
    for (int i = 16; i < 64; ++i) {
        uint32_t s0 = mg_rotr32(w[i - 15], 7u) ^ mg_rotr32(w[i - 15], 18u) ^ (w[i - 15] >> 3);
        uint32_t s1 = mg_rotr32(w[i - 2], 17u) ^ mg_rotr32(w[i - 2], 19u) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16] + s0 + w[i - 7] + s1;
    }
    uint32_t a = ctx->state[0], b = ctx->state[1], c = ctx->state[2], d = ctx->state[3];
    uint32_t e = ctx->state[4], f = ctx->state[5], g = ctx->state[6], h = ctx->state[7];
    for (int i = 0; i < 64; ++i) {
        uint32_t s1 = mg_rotr32(e, 6u) ^ mg_rotr32(e, 11u) ^ mg_rotr32(e, 25u);
        uint32_t ch = (e & f) ^ ((~e) & g);
        uint32_t t1 = h + s1 + ch + mg_sha256_k[i] + w[i];
        uint32_t s0 = mg_rotr32(a, 2u) ^ mg_rotr32(a, 13u) ^ mg_rotr32(a, 22u);
        uint32_t maj = (a & b) ^ (a & c) ^ (b & c);
        uint32_t t2 = s0 + maj;
        h = g; g = f; f = e; e = d + t1;
        d = c; c = b; b = a; a = t1 + t2;
    }
    ctx->state[0] += a; ctx->state[1] += b; ctx->state[2] += c; ctx->state[3] += d;
    ctx->state[4] += e; ctx->state[5] += f; ctx->state[6] += g; ctx->state[7] += h;
}

static void mg_sha256_update(mg_sha256_ctx *ctx, const uint8_t *data, size_t len) {
    if (len == 0) return;
    ctx->total_len += (uint64_t)len;
    if (ctx->buf_len > 0) {
        size_t take = 64u - ctx->buf_len;
        if (take > len) take = len;
        memcpy(ctx->buf + ctx->buf_len, data, take);
        ctx->buf_len += take;
        data += take;
        len -= take;
        if (ctx->buf_len == 64u) {
            mg_sha256_compress(ctx, ctx->buf);
            ctx->buf_len = 0;
        }
    }
    while (len >= 64u) {
        mg_sha256_compress(ctx, data);
        data += 64u;
        len -= 64u;
    }
    if (len > 0) {
        memcpy(ctx->buf, data, len);
        ctx->buf_len = len;
    }
}

static void mg_sha256_final(mg_sha256_ctx *ctx, uint8_t out[32]) {
    uint64_t bit_len = ctx->total_len * UINT64_C(8);
    ctx->buf[ctx->buf_len++] = 0x80u;
    if (ctx->buf_len > 56u) {
        memset(ctx->buf + ctx->buf_len, 0, 64u - ctx->buf_len);
        mg_sha256_compress(ctx, ctx->buf);
        ctx->buf_len = 0;
    }
    memset(ctx->buf + ctx->buf_len, 0, 56u - ctx->buf_len);
    for (int i = 0; i < 8; ++i) {
        ctx->buf[56 + i] = (uint8_t)(bit_len >> (56 - i * 8));
    }
    mg_sha256_compress(ctx, ctx->buf);
    for (int i = 0; i < 8; ++i) {
        out[i * 4]     = (uint8_t)(ctx->state[i] >> 24);
        out[i * 4 + 1] = (uint8_t)(ctx->state[i] >> 16);
        out[i * 4 + 2] = (uint8_t)(ctx->state[i] >> 8);
        out[i * 4 + 3] = (uint8_t)(ctx->state[i]);
    }
}

MG_API void mg_sha256_raw(const uint8_t *data, int64_t len, uint8_t out[32]) {
    mg_sha256_ctx ctx;
    mg_sha256_init(&ctx);
    if (len > 0) mg_sha256_update(&ctx, data, (size_t)len);
    mg_sha256_final(&ctx, out);
}

MG_API void mg_hmac_sha256_raw(const uint8_t *key, int64_t key_len, const uint8_t *msg, int64_t msg_len, uint8_t out[32]) {
    uint8_t key_block[64];
    memset(key_block, 0, sizeof(key_block));
    if (key_len > 64) {
        mg_sha256_raw(key, key_len, key_block);
    } else if (key_len > 0) {
        memcpy(key_block, key, (size_t)key_len);
    }
    uint8_t ipad[64], opad[64];
    for (int i = 0; i < 64; ++i) {
        ipad[i] = key_block[i] ^ 0x36u;
        opad[i] = key_block[i] ^ 0x5cu;
    }
    uint8_t inner_digest[32];
    mg_sha256_ctx ctx;
    mg_sha256_init(&ctx);
    mg_sha256_update(&ctx, ipad, 64u);
    if (msg_len > 0) mg_sha256_update(&ctx, msg, (size_t)msg_len);
    mg_sha256_final(&ctx, inner_digest);
    mg_sha256_init(&ctx);
    mg_sha256_update(&ctx, opad, 64u);
    mg_sha256_update(&ctx, inner_digest, 32u);
    mg_sha256_final(&ctx, out);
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

MG_API bool mg_const_time_eq(mg_str a, mg_str b) {
    int64_t la = mg_str_len(a);
    int64_t lb = mg_str_len(b);
    const uint8_t *pa = (const uint8_t *)mg_str_ptr(&a);
    const uint8_t *pb = (const uint8_t *)mg_str_ptr(&b);
    volatile uint8_t diff = (la == lb) ? 0u : 1u;
    int64_t n = la < lb ? la : lb;
    for (int64_t i = 0; i < n; ++i) {
        diff = (uint8_t)(diff | (uint8_t)(pa[i] ^ pb[i]));
    }
    return diff == 0u;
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

static const uint64_t mg_sha512_k[80] = {
    UINT64_C(0x428a2f98d728ae22), UINT64_C(0x7137449123ef65cd), UINT64_C(0xb5c0fbcfec4d3b2f), UINT64_C(0xe9b5dba58189dbbc),
    UINT64_C(0x3956c25bf348b538), UINT64_C(0x59f111f1b605d019), UINT64_C(0x923f82a4af194f9b), UINT64_C(0xab1c5ed5da6d8118),
    UINT64_C(0xd807aa98a3030242), UINT64_C(0x12835b0145706fbe), UINT64_C(0x243185be4ee4b28c), UINT64_C(0x550c7dc3d5ffb4e2),
    UINT64_C(0x72be5d74f27b896f), UINT64_C(0x80deb1fe3b1696b1), UINT64_C(0x9bdc06a725c71235), UINT64_C(0xc19bf174cf692694),
    UINT64_C(0xe49b69c19ef14ad2), UINT64_C(0xefbe4786384f25e3), UINT64_C(0x0fc19dc68b8cd5b5), UINT64_C(0x240ca1cc77ac9c65),
    UINT64_C(0x2de92c6f592b0275), UINT64_C(0x4a7484aa6ea6e483), UINT64_C(0x5cb0a9dcbd41fbd4), UINT64_C(0x76f988da831153b5),
    UINT64_C(0x983e5152ee66dfab), UINT64_C(0xa831c66d2db43210), UINT64_C(0xb00327c898fb213f), UINT64_C(0xbf597fc7beef0ee4),
    UINT64_C(0xc6e00bf33da88fc2), UINT64_C(0xd5a79147930aa725), UINT64_C(0x06ca6351e003826f), UINT64_C(0x142929670a0e6e70),
    UINT64_C(0x27b70a8546d22ffc), UINT64_C(0x2e1b21385c26c926), UINT64_C(0x4d2c6dfc5ac42aed), UINT64_C(0x53380d139d95b3df),
    UINT64_C(0x650a73548baf63de), UINT64_C(0x766a0abb3c77b2a8), UINT64_C(0x81c2c92e47edaee6), UINT64_C(0x92722c851482353b),
    UINT64_C(0xa2bfe8a14cf10364), UINT64_C(0xa81a664bbc423001), UINT64_C(0xc24b8b70d0f89791), UINT64_C(0xc76c51a30654be30),
    UINT64_C(0xd192e819d6ef5218), UINT64_C(0xd69906245565a910), UINT64_C(0xf40e35855771202a), UINT64_C(0x106aa07032bbd1b8),
    UINT64_C(0x19a4c116b8d2d0c8), UINT64_C(0x1e376c085141ab53), UINT64_C(0x2748774cdf8eeb99), UINT64_C(0x34b0bcb5e19b48a8),
    UINT64_C(0x391c0cb3c5c95a63), UINT64_C(0x4ed8aa4ae3418acb), UINT64_C(0x5b9cca4f7763e373), UINT64_C(0x682e6ff3d6b2b8a3),
    UINT64_C(0x748f82ee5defb2fc), UINT64_C(0x78a5636f43172f60), UINT64_C(0x84c87814a1f0ab72), UINT64_C(0x8cc702081a6439ec),
    UINT64_C(0x90befffa23631e28), UINT64_C(0xa4506cebde82bde9), UINT64_C(0xbef9a3f7b2c67915), UINT64_C(0xc67178f2e372532b),
    UINT64_C(0xca273eceea26619c), UINT64_C(0xd186b8c721c0c207), UINT64_C(0xeada7dd6cde0eb1e), UINT64_C(0xf57d4f7fee6ed178),
    UINT64_C(0x06f067aa72176fba), UINT64_C(0x0a637dc5a2c898a6), UINT64_C(0x113f9804bef90dae), UINT64_C(0x1b710b35131c471b),
    UINT64_C(0x28db77f523047d84), UINT64_C(0x32caab7b40c72493), UINT64_C(0x3c9ebe0a15c9bebc), UINT64_C(0x431d67c49c100d4c),
    UINT64_C(0x4cc5d4becb3e42b6), UINT64_C(0x597f299cfc657e2a), UINT64_C(0x5fcb6fab3ad6faec), UINT64_C(0x6c44198c4a475817)
};

typedef struct mg_sha512_ctx {
    uint64_t state[8];
    uint8_t buf[128];
    size_t buf_len;
    uint64_t total_lo;
    uint64_t total_hi;
} mg_sha512_ctx;

static inline uint64_t mg_rotr64(uint64_t x, unsigned n) {
    return (x >> n) | (x << (64u - n));
}

static void mg_sha512_init(mg_sha512_ctx *ctx) {
    ctx->state[0] = UINT64_C(0x6a09e667f3bcc908);
    ctx->state[1] = UINT64_C(0xbb67ae8584caa73b);
    ctx->state[2] = UINT64_C(0x3c6ef372fe94f82b);
    ctx->state[3] = UINT64_C(0xa54ff53a5f1d36f1);
    ctx->state[4] = UINT64_C(0x510e527fade682d1);
    ctx->state[5] = UINT64_C(0x9b05688c2b3e6c1f);
    ctx->state[6] = UINT64_C(0x1f83d9abfb41bd6b);
    ctx->state[7] = UINT64_C(0x5be0cd19137e2179);
    ctx->buf_len = 0;
    ctx->total_lo = 0;
    ctx->total_hi = 0;
}

static void mg_sha512_compress(mg_sha512_ctx *ctx, const uint8_t block[128]) {
    uint64_t w[80];
    for (int i = 0; i < 16; ++i) {
        w[i] = ((uint64_t)block[i * 8] << 56)
             | ((uint64_t)block[i * 8 + 1] << 48)
             | ((uint64_t)block[i * 8 + 2] << 40)
             | ((uint64_t)block[i * 8 + 3] << 32)
             | ((uint64_t)block[i * 8 + 4] << 24)
             | ((uint64_t)block[i * 8 + 5] << 16)
             | ((uint64_t)block[i * 8 + 6] << 8)
             | ((uint64_t)block[i * 8 + 7]);
    }
    for (int i = 16; i < 80; ++i) {
        uint64_t s0 = mg_rotr64(w[i - 15], 1u) ^ mg_rotr64(w[i - 15], 8u) ^ (w[i - 15] >> 7);
        uint64_t s1 = mg_rotr64(w[i - 2], 19u) ^ mg_rotr64(w[i - 2], 61u) ^ (w[i - 2] >> 6);
        w[i] = w[i - 16] + s0 + w[i - 7] + s1;
    }
    uint64_t a = ctx->state[0], b = ctx->state[1], c = ctx->state[2], d = ctx->state[3];
    uint64_t e = ctx->state[4], f = ctx->state[5], g = ctx->state[6], h = ctx->state[7];
    for (int i = 0; i < 80; ++i) {
        uint64_t s1 = mg_rotr64(e, 14u) ^ mg_rotr64(e, 18u) ^ mg_rotr64(e, 41u);
        uint64_t ch = (e & f) ^ ((~e) & g);
        uint64_t t1 = h + s1 + ch + mg_sha512_k[i] + w[i];
        uint64_t s0 = mg_rotr64(a, 28u) ^ mg_rotr64(a, 34u) ^ mg_rotr64(a, 39u);
        uint64_t maj = (a & b) ^ (a & c) ^ (b & c);
        uint64_t t2 = s0 + maj;
        h = g; g = f; f = e; e = d + t1;
        d = c; c = b; b = a; a = t1 + t2;
    }
    ctx->state[0] += a; ctx->state[1] += b; ctx->state[2] += c; ctx->state[3] += d;
    ctx->state[4] += e; ctx->state[5] += f; ctx->state[6] += g; ctx->state[7] += h;
}

static void mg_sha512_update(mg_sha512_ctx *ctx, const uint8_t *data, size_t len) {
    if (len == 0) return;
    uint64_t add = (uint64_t)len;
    uint64_t next_lo = ctx->total_lo + add;
    if (next_lo < ctx->total_lo) ctx->total_hi++;
    ctx->total_lo = next_lo;
    if (ctx->buf_len > 0) {
        size_t take = 128u - ctx->buf_len;
        if (take > len) take = len;
        memcpy(ctx->buf + ctx->buf_len, data, take);
        ctx->buf_len += take;
        data += take;
        len -= take;
        if (ctx->buf_len == 128u) {
            mg_sha512_compress(ctx, ctx->buf);
            ctx->buf_len = 0;
        }
    }
    while (len >= 128u) {
        mg_sha512_compress(ctx, data);
        data += 128u;
        len -= 128u;
    }
    if (len > 0) {
        memcpy(ctx->buf, data, len);
        ctx->buf_len = len;
    }
}

static void mg_sha512_final(mg_sha512_ctx *ctx, uint8_t out[64]) {
    uint64_t bit_hi = (ctx->total_hi << 3) | (ctx->total_lo >> 61);
    uint64_t bit_lo = ctx->total_lo << 3;
    ctx->buf[ctx->buf_len++] = 0x80u;
    if (ctx->buf_len > 112u) {
        memset(ctx->buf + ctx->buf_len, 0, 128u - ctx->buf_len);
        mg_sha512_compress(ctx, ctx->buf);
        ctx->buf_len = 0;
    }
    memset(ctx->buf + ctx->buf_len, 0, 112u - ctx->buf_len);
    for (int i = 0; i < 8; ++i) {
        ctx->buf[112 + i] = (uint8_t)(bit_hi >> (56 - i * 8));
        ctx->buf[120 + i] = (uint8_t)(bit_lo >> (56 - i * 8));
    }
    mg_sha512_compress(ctx, ctx->buf);
    for (int i = 0; i < 8; ++i) {
        out[i * 8]     = (uint8_t)(ctx->state[i] >> 56);
        out[i * 8 + 1] = (uint8_t)(ctx->state[i] >> 48);
        out[i * 8 + 2] = (uint8_t)(ctx->state[i] >> 40);
        out[i * 8 + 3] = (uint8_t)(ctx->state[i] >> 32);
        out[i * 8 + 4] = (uint8_t)(ctx->state[i] >> 24);
        out[i * 8 + 5] = (uint8_t)(ctx->state[i] >> 16);
        out[i * 8 + 6] = (uint8_t)(ctx->state[i] >> 8);
        out[i * 8 + 7] = (uint8_t)(ctx->state[i]);
    }
}

MG_API void mg_sha512_raw(const uint8_t *data, int64_t len, uint8_t out[64]) {
    mg_sha512_ctx hash;
    mg_sha512_init(&hash);
    if (len > 0) mg_sha512_update(&hash, data, (size_t)len);
    mg_sha512_final(&hash, out);
}

MG_API mg_str mg_sha512_hex_str(mg_str input) {
    uint8_t digest[64];
    mg_sha512_raw((const uint8_t *)mg_str_ptr(&input), mg_str_len(input), digest);
    return mg_hex_encode_raw(digest, sizeof(digest));
}


typedef int64_t mg_ed_gf[16];

static const mg_ed_gf mg_ed_gf0 = { 0 };
static const mg_ed_gf mg_ed_gf1 = { 1 };
static const mg_ed_gf mg_ed_d = {
    0x78a3, 0x1359, 0x4dca, 0x75eb, 0xd8ab, 0x4141, 0x0a4d, 0x0070,
    0xe898, 0x7779, 0x4079, 0x8cc7, 0xfe73, 0x2b6f, 0x6cee, 0x5203
};
static const mg_ed_gf mg_ed_d2 = {
    0xf159, 0x26b2, 0x9b94, 0xebd6, 0xb156, 0x8283, 0x149a, 0x00e0,
    0xd130, 0xeef3, 0x80f2, 0x198e, 0xfce7, 0x56df, 0xd9dc, 0x2406
};
static const mg_ed_gf mg_ed_bx = {
    0xd51a, 0x8f25, 0x2d60, 0xc956, 0xa7b2, 0x9525, 0xc760, 0x692c,
    0xdc5c, 0xfdd6, 0xe231, 0xc0a4, 0x53fe, 0xcd6e, 0x36d3, 0x2169
};
static const mg_ed_gf mg_ed_by = {
    0x6658, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666,
    0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666, 0x6666
};
static const mg_ed_gf mg_ed_i = {
    0xa0b0, 0x4a0e, 0x1b27, 0xc4ee, 0xe478, 0xad2f, 0x1806, 0x2f43,
    0xd7a7, 0x3dfb, 0x0099, 0x2b4d, 0xdf0b, 0x4fc1, 0x2480, 0x2b83
};
static const uint8_t mg_ed_l[32] = {
    0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58,
    0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde, 0x14,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10
};

static inline int64_t mg_ed_asr64(int64_t x, unsigned s) {
    uint64_t u = (uint64_t)x;
    uint64_t fill = x < 0 ? (~UINT64_C(0) << (64u - s)) : UINT64_C(0);
    return (int64_t)((u >> s) | fill);
}

static void mg_ed_car25519(mg_ed_gf o) {
    for (int i = 0; i < 16; ++i) {
        o[i] += INT64_C(65536);
        int64_t c = mg_ed_asr64(o[i], 16u);
        o[(i + 1) * (i < 15)] += c - 1 + 37 * (c - 1) * (i == 15);
        o[i] -= c * INT64_C(65536);
    }
}

static void mg_ed_sel25519(mg_ed_gf p, mg_ed_gf q, int b) {
    uint64_t c = ~(uint64_t)(b - 1);
    for (int i = 0; i < 16; ++i) {
        uint64_t pv = (uint64_t)p[i];
        uint64_t qv = (uint64_t)q[i];
        uint64_t t = c & (pv ^ qv);
        p[i] = (int64_t)(pv ^ t);
        q[i] = (int64_t)(qv ^ t);
    }
}

static void mg_ed_add(mg_ed_gf o, const mg_ed_gf a, const mg_ed_gf b) {
    for (int i = 0; i < 16; ++i) o[i] = a[i] + b[i];
}

static void mg_ed_sub(mg_ed_gf o, const mg_ed_gf a, const mg_ed_gf b) {
    for (int i = 0; i < 16; ++i) o[i] = a[i] - b[i];
}

static void mg_ed_mul(mg_ed_gf o, const mg_ed_gf a, const mg_ed_gf b) {
    int64_t t[31];
    for (int i = 0; i < 31; ++i) t[i] = 0;
    for (int i = 0; i < 16; ++i) {
        for (int j = 0; j < 16; ++j) t[i + j] += a[i] * b[j];
    }
    for (int i = 0; i < 15; ++i) t[i] += 38 * t[i + 16];
    for (int i = 0; i < 16; ++i) o[i] = t[i];
    mg_ed_car25519(o);
    mg_ed_car25519(o);
}

static void mg_ed_sq(mg_ed_gf o, const mg_ed_gf a) {
    mg_ed_mul(o, a, a);
}

static void mg_ed_inv(mg_ed_gf o, const mg_ed_gf i) {
    mg_ed_gf c;
    memcpy(c, i, sizeof(mg_ed_gf));
    for (int a = 253; a >= 0; --a) {
        mg_ed_sq(c, c);
        if (a != 2 && a != 4) mg_ed_mul(c, c, i);
    }
    memcpy(o, c, sizeof(mg_ed_gf));
}

static void mg_ed_pow2523(mg_ed_gf o, const mg_ed_gf i) {
    mg_ed_gf c;
    memcpy(c, i, sizeof(mg_ed_gf));
    for (int a = 250; a >= 0; --a) {
        mg_ed_sq(c, c);
        if (a != 1) mg_ed_mul(c, c, i);
    }
    memcpy(o, c, sizeof(mg_ed_gf));
}

static void mg_ed_pack25519(uint8_t o[32], const mg_ed_gf n) {
    mg_ed_gf m, t;
    memcpy(t, n, sizeof(mg_ed_gf));
    mg_ed_car25519(t);
    mg_ed_car25519(t);
    mg_ed_car25519(t);
    for (int j = 0; j < 2; ++j) {
        m[0] = t[0] - 0xffed;
        for (int i = 1; i < 15; ++i) {
            m[i] = t[i] - 0xffff - (mg_ed_asr64(m[i - 1], 16u) & 1);
            m[i - 1] = (int64_t)((uint64_t)m[i - 1] & UINT64_C(0xffff));
        }
        m[15] = t[15] - 0x7fff - (mg_ed_asr64(m[14], 16u) & 1);
        int b = (int)(mg_ed_asr64(m[15], 16u) & 1);
        m[14] = (int64_t)((uint64_t)m[14] & UINT64_C(0xffff));
        mg_ed_sel25519(t, m, 1 - b);
    }
    for (int i = 0; i < 16; ++i) {
        o[2 * i] = (uint8_t)((uint64_t)t[i] & 0xffu);
        o[2 * i + 1] = (uint8_t)(((uint64_t)t[i] >> 8) & 0xffu);
    }
}

static void mg_ed_unpack25519(mg_ed_gf o, const uint8_t n[32]) {
    for (int i = 0; i < 16; ++i) {
        o[i] = (int64_t)n[2 * i] + ((int64_t)n[2 * i + 1] * INT64_C(256));
    }
    o[15] = (int64_t)((uint64_t)o[15] & UINT64_C(0x7fff));
}

static bool mg_ed_neq25519(const mg_ed_gf a, const mg_ed_gf b) {
    uint8_t c[32], d[32];
    mg_ed_pack25519(c, a);
    mg_ed_pack25519(d, b);
    return memcmp(c, d, 32u) != 0;
}

static uint8_t mg_ed_par25519(const mg_ed_gf a) {
    uint8_t d[32];
    mg_ed_pack25519(d, a);
    return d[0] & 1u;
}

static void mg_ed_pt_add(mg_ed_gf p[4], mg_ed_gf q[4]) {
    mg_ed_gf a, b, c, d, t, e, f, g, h;
    mg_ed_sub(a, p[1], p[0]);
    mg_ed_sub(t, q[1], q[0]);
    mg_ed_mul(a, a, t);
    mg_ed_add(b, p[0], p[1]);
    mg_ed_add(t, q[0], q[1]);
    mg_ed_mul(b, b, t);
    mg_ed_mul(c, p[3], q[3]);
    mg_ed_mul(c, c, mg_ed_d2);
    mg_ed_mul(d, p[2], q[2]);
    mg_ed_add(d, d, d);
    mg_ed_sub(e, b, a);
    mg_ed_sub(f, d, c);
    mg_ed_add(g, d, c);
    mg_ed_add(h, b, a);
    mg_ed_mul(p[0], e, f);
    mg_ed_mul(p[1], h, g);
    mg_ed_mul(p[2], g, f);
    mg_ed_mul(p[3], e, h);
}

static void mg_ed_cswap(mg_ed_gf p[4], mg_ed_gf q[4], int b) {
    for (int i = 0; i < 4; ++i) mg_ed_sel25519(p[i], q[i], b);
}

static void mg_ed_scalarmult(mg_ed_gf p[4], mg_ed_gf q_in[4], const uint8_t s[32]) {
    mg_ed_gf q[4];
    memcpy(q, q_in, sizeof(q));
    memcpy(p[0], mg_ed_gf0, sizeof(mg_ed_gf));
    memcpy(p[1], mg_ed_gf1, sizeof(mg_ed_gf));
    memcpy(p[2], mg_ed_gf1, sizeof(mg_ed_gf));
    memcpy(p[3], mg_ed_gf0, sizeof(mg_ed_gf));
    for (int i = 255; i >= 0; --i) {
        int b = (s[i >> 3] >> (i & 7)) & 1;
        mg_ed_cswap(p, q, b);
        mg_ed_pt_add(q, p);
        mg_ed_pt_add(p, p);
        mg_ed_cswap(p, q, b);
    }
}

static void mg_ed_scalarbase(mg_ed_gf p[4], const uint8_t s[32]) {
    mg_ed_gf q[4];
    memcpy(q[0], mg_ed_bx, sizeof(mg_ed_gf));
    memcpy(q[1], mg_ed_by, sizeof(mg_ed_gf));
    memcpy(q[2], mg_ed_gf1, sizeof(mg_ed_gf));
    mg_ed_mul(q[3], mg_ed_bx, mg_ed_by);
    mg_ed_scalarmult(p, q, s);
}

static void mg_ed_pack_point(uint8_t r[32], mg_ed_gf p[4]) {
    mg_ed_gf tx, ty, zi;
    mg_ed_inv(zi, p[2]);
    mg_ed_mul(tx, p[0], zi);
    mg_ed_mul(ty, p[1], zi);
    mg_ed_pack25519(r, ty);
    r[31] ^= (uint8_t)(mg_ed_par25519(tx) << 7);
}

static bool mg_ed_canonical_fe(const uint8_t s[32]) {
    if ((s[31] & 0x7fu) != 0x7fu) return true;
    for (int i = 1; i < 31; ++i) {
        if (s[i] != 0xffu) return true;
    }
    return s[0] < 0xedu;
}

static bool mg_ed_canonical_scalar(const uint8_t s[32]) {
    for (int i = 31; i >= 0; --i) {
        if (s[i] < mg_ed_l[i]) return true;
        if (s[i] > mg_ed_l[i]) return false;
    }
    return false;
}

static bool mg_ed_unpack_point(mg_ed_gf r[4], const uint8_t s[32]) {
    if (!mg_ed_canonical_fe(s)) return false;
    mg_ed_gf y, y2, u, v, v2, v3, v4, v7, uv7, x, chk;
    mg_ed_unpack25519(y, s);
    uint8_t sign = (uint8_t)((s[31] >> 7) & 1u);
    mg_ed_sq(y2, y);
    mg_ed_sub(u, y2, mg_ed_gf1);
    mg_ed_mul(v, y2, mg_ed_d);
    mg_ed_add(v, v, mg_ed_gf1);
    mg_ed_sq(v2, v);
    mg_ed_mul(v3, v2, v);
    mg_ed_sq(v4, v2);
    mg_ed_mul(v7, v4, v3);
    mg_ed_mul(uv7, u, v7);
    mg_ed_pow2523(x, uv7);
    mg_ed_mul(x, x, v3);
    mg_ed_mul(x, x, u);
    mg_ed_sq(chk, x);
    mg_ed_mul(chk, chk, v);
    if (mg_ed_neq25519(chk, u)) {
        mg_ed_mul(x, x, mg_ed_i);
        mg_ed_sq(chk, x);
        mg_ed_mul(chk, chk, v);
        if (mg_ed_neq25519(chk, u)) return false;
    }
    uint8_t xb[32];
    mg_ed_pack25519(xb, x);
    bool is_zero = true;
    for (int i = 0; i < 32; ++i) {
        if (xb[i] != 0) { is_zero = false; break; }
    }
    if (sign == 1u && is_zero) return false;
    if ((xb[0] & 1u) != sign) mg_ed_sub(x, mg_ed_gf0, x);
    memcpy(r[0], x, sizeof(mg_ed_gf));
    memcpy(r[1], y, sizeof(mg_ed_gf));
    memcpy(r[2], mg_ed_gf1, sizeof(mg_ed_gf));
    mg_ed_mul(r[3], x, y);
    return true;
}

static void mg_ed_mod_l(uint8_t r[32], int64_t x[64]) {
    for (int i = 63; i >= 32; --i) {
        int64_t carry = 0;
        for (int j = i - 32; j < i - 12; ++j) {
            x[j] += carry - INT64_C(16) * x[i] * (int64_t)mg_ed_l[j - (i - 32)];
            carry = mg_ed_asr64(x[j] + 128, 8u);
            x[j] -= carry * INT64_C(256);
        }
        x[i - 12] += carry;
        x[i] = 0;
    }
    int64_t carry = 0;
    for (int j = 0; j < 32; ++j) {
        x[j] += carry - mg_ed_asr64(x[31], 4u) * (int64_t)mg_ed_l[j];
        carry = mg_ed_asr64(x[j], 8u);
        x[j] = (int64_t)((uint64_t)x[j] & UINT64_C(255));
    }
    for (int j = 0; j < 32; ++j) {
        x[j] -= carry * (int64_t)mg_ed_l[j];
    }
    for (int i = 0; i < 32; ++i) {
        x[i + 1] += mg_ed_asr64(x[i], 8u);
        r[i] = (uint8_t)((uint64_t)x[i] & 255u);
    }
    while (!mg_ed_canonical_scalar(r)) {
        int borrow = 0;
        for (int i = 0; i < 32; ++i) {
            int v = (int)r[i] - (int)mg_ed_l[i] - borrow;
            if (v < 0) {
                r[i] = (uint8_t)(v + 256);
                borrow = 1;
            } else {
                r[i] = (uint8_t)v;
                borrow = 0;
            }
        }
    }
}

static void mg_ed_reduce64(uint8_t r[32], const uint8_t h[64]) {
    int64_t x[64];
    for (int i = 0; i < 64; ++i) x[i] = (int64_t)h[i];
    mg_ed_mod_l(r, x);
}

MG_API const char *mg_ed25519_public_key_raw(const uint8_t *seed, int64_t seed_len, uint8_t out_pk[32]) {
    if (seed_len != 32) return "invalid ed25519 seed length";
    uint8_t h[64];
    mg_sha512_ctx ctx;
    mg_sha512_init(&ctx);
    mg_sha512_update(&ctx, seed, 32u);
    mg_sha512_final(&ctx, h);
    h[0] &= 248u;
    h[31] &= 127u;
    h[31] |= 64u;
    mg_ed_gf p[4];
    mg_ed_scalarbase(p, h);
    mg_ed_pack_point(out_pk, p);
    return NULL;
}

MG_API const char *mg_ed25519_sign_raw(
    const uint8_t *seed,
    int64_t seed_len,
    const uint8_t *msg,
    int64_t msg_len,
    uint8_t out_sig[64]
) {
    if (seed_len != 32) return "invalid ed25519 seed length";
    uint8_t h[64];
    mg_sha512_ctx ctx;
    mg_sha512_init(&ctx);
    mg_sha512_update(&ctx, seed, 32u);
    mg_sha512_final(&ctx, h);
    h[0] &= 248u;
    h[31] &= 127u;
    h[31] |= 64u;
    uint8_t pk[32];
    mg_ed_gf p[4];
    mg_ed_scalarbase(p, h);
    mg_ed_pack_point(pk, p);

    uint8_t r_hash[64], r_sc[32], r_enc[32];
    mg_sha512_init(&ctx);
    mg_sha512_update(&ctx, h + 32, 32u);
    if (msg_len > 0) mg_sha512_update(&ctx, msg, (size_t)msg_len);
    mg_sha512_final(&ctx, r_hash);
    mg_ed_reduce64(r_sc, r_hash);
    mg_ed_scalarbase(p, r_sc);
    mg_ed_pack_point(r_enc, p);

    uint8_t k_hash[64], k_sc[32];
    mg_sha512_init(&ctx);
    mg_sha512_update(&ctx, r_enc, 32u);
    mg_sha512_update(&ctx, pk, 32u);
    if (msg_len > 0) mg_sha512_update(&ctx, msg, (size_t)msg_len);
    mg_sha512_final(&ctx, k_hash);
    mg_ed_reduce64(k_sc, k_hash);

    int64_t x[64];
    for (int i = 0; i < 64; ++i) x[i] = 0;
    for (int i = 0; i < 32; ++i) x[i] = (int64_t)r_sc[i];
    for (int i = 0; i < 32; ++i) {
        for (int j = 0; j < 32; ++j) {
            x[i + j] += (int64_t)k_sc[i] * (int64_t)h[j];
        }
    }
    uint8_t s_sc[32];
    mg_ed_mod_l(s_sc, x);
    memcpy(out_sig, r_enc, 32u);
    memcpy(out_sig + 32, s_sc, 32u);
    return NULL;
}

MG_API bool mg_ed25519_verify_raw(
    const uint8_t *pk,
    int64_t pk_len,
    const uint8_t *msg,
    int64_t msg_len,
    const uint8_t *sig,
    int64_t sig_len
) {
    if (pk_len != 32 || sig_len != 64) return false;
    if (!mg_ed_canonical_scalar(sig + 32)) return false;
    mg_ed_gf a_pt[4], r_pt[4];
    if (!mg_ed_unpack_point(a_pt, pk)) return false;
    if (!mg_ed_unpack_point(r_pt, sig)) return false;
    uint8_t k_hash[64], k_sc[32];
    mg_sha512_ctx ctx;
    mg_sha512_init(&ctx);
    mg_sha512_update(&ctx, sig, 32u);
    mg_sha512_update(&ctx, pk, 32u);
    if (msg_len > 0) mg_sha512_update(&ctx, msg, (size_t)msg_len);
    mg_sha512_final(&ctx, k_hash);
    mg_ed_reduce64(k_sc, k_hash);

    mg_ed_gf lhs[4], ka[4];
    mg_ed_scalarbase(lhs, sig + 32);
    mg_ed_scalarmult(ka, a_pt, k_sc);
    mg_ed_pt_add(r_pt, ka);
    uint8_t lhs_enc[32], rhs_enc[32];
    mg_ed_pack_point(lhs_enc, lhs);
    mg_ed_pack_point(rhs_enc, r_pt);
    return memcmp(lhs_enc, rhs_enc, 32u) == 0;
}
