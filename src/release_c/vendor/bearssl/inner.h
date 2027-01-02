#ifndef MG_BEARSSL_INNER_H
#define MG_BEARSSL_INNER_H

#include <stddef.h>
#include <stdint.h>
#include <string.h>

#define BR_HASHDESC_ID(id)           ((uint32_t)(id) << 0)
#define BR_HASHDESC_ID_OFF           0
#define BR_HASHDESC_ID_MASK          0xFF
#define BR_HASHDESC_OUT(size)        ((uint32_t)(size) << 8)
#define BR_HASHDESC_OUT_OFF          8
#define BR_HASHDESC_OUT_MASK         0x7F
#define BR_HASHDESC_STATE(size)      ((uint32_t)(size) << 15)
#define BR_HASHDESC_STATE_OFF        15
#define BR_HASHDESC_STATE_MASK       0xFF
#define BR_HASHDESC_LBLEN(ls)        ((uint32_t)(ls) << 23)
#define BR_HASHDESC_LBLEN_OFF        23
#define BR_HASHDESC_LBLEN_MASK       0x0F
#define BR_HASHDESC_MD_PADDING       ((uint32_t)1 << 28)
#define BR_HASHDESC_MD_PADDING_128   ((uint32_t)1 << 29)
#define BR_HASHDESC_MD_PADDING_BE    ((uint32_t)1 << 30)

#define br_sha224_ID   3
#define br_sha256_ID   4
#define br_sha224_SIZE 28
#define br_sha256_SIZE 32

typedef struct br_hash_class_ br_hash_class;
struct br_hash_class_ {
    size_t context_size;
    uint32_t desc;
    void (*init)(const br_hash_class **ctx);
    void (*update)(const br_hash_class **ctx, const void *data, size_t len);
    void (*out)(const br_hash_class *const *ctx, void *dst);
    uint64_t (*state)(const br_hash_class *const *ctx, void *dst);
    void (*set_state)(const br_hash_class **ctx, const void *stb, uint64_t count);
};

static inline size_t br_digest_size(const br_hash_class *digest_class) {
    return (size_t)((digest_class->desc >> BR_HASHDESC_OUT_OFF) & BR_HASHDESC_OUT_MASK);
}

typedef struct {
    const br_hash_class *vtable;
    unsigned char buf[64];
    uint64_t count;
    uint32_t val[8];
} br_sha224_context;

typedef br_sha224_context br_sha256_context;

typedef union {
    const br_hash_class *vtable;
    br_sha224_context sha224;
    br_sha256_context sha256;
} br_hash_compat_context;

typedef struct {
    const br_hash_class *dig_vtable;
    unsigned char ksi[64];
    unsigned char kso[64];
} br_hmac_key_context;

typedef struct {
    br_hash_compat_context dig;
    unsigned char kso[64];
    size_t out_len;
} br_hmac_context;

static inline uint32_t br_dec32be(const void *src) {
    const unsigned char *buf = (const unsigned char *)src;
    return ((uint32_t)buf[0] << 24)
        | ((uint32_t)buf[1] << 16)
        | ((uint32_t)buf[2] << 8)
        | (uint32_t)buf[3];
}

static inline void br_enc32be(void *dst, uint32_t x) {
    unsigned char *buf = (unsigned char *)dst;
    buf[0] = (unsigned char)(x >> 24);
    buf[1] = (unsigned char)(x >> 16);
    buf[2] = (unsigned char)(x >> 8);
    buf[3] = (unsigned char)x;
}

static inline void br_enc64be(void *dst, uint64_t x) {
    br_enc32be(dst, (uint32_t)(x >> 32));
    br_enc32be((unsigned char *)dst + 4, (uint32_t)x);
}

static inline void br_range_dec32be(uint32_t *v, size_t num, const void *src) {
    const unsigned char *buf = (const unsigned char *)src;
    while (num -- > 0) {
        *v ++ = br_dec32be(buf);
        buf += 4;
    }
}

static inline void br_range_enc32be(void *dst, const uint32_t *v, size_t num) {
    unsigned char *buf = (unsigned char *)dst;
    while (num -- > 0) {
        br_enc32be(buf, *v ++);
        buf += 4;
    }
}

extern const uint32_t br_sha224_IV[8];
extern const uint32_t br_sha256_IV[8];
extern const br_hash_class br_sha224_vtable;
extern const br_hash_class br_sha256_vtable;

void br_sha2small_round(const unsigned char *buf, uint32_t *val);
void br_sha224_init(br_sha224_context *cc);
void br_sha224_update(br_sha224_context *cc, const void *data, size_t len);
void br_sha224_out(const br_sha224_context *cc, void *dst);
uint64_t br_sha224_state(const br_sha224_context *cc, void *dst);
void br_sha224_set_state(br_sha224_context *cc, const void *stb, uint64_t count);

void br_sha256_init(br_sha256_context *cc);
#define br_sha256_update br_sha224_update
void br_sha256_out(const br_sha256_context *cc, void *dst);
#define br_sha256_state br_sha224_state
#define br_sha256_set_state br_sha224_set_state

void br_hmac_key_init(br_hmac_key_context *kc, const br_hash_class *dig, const void *key, size_t key_len);
void br_hmac_init(br_hmac_context *ctx, const br_hmac_key_context *kc, size_t out_len);
void br_hmac_update(br_hmac_context *ctx, const void *data, size_t len);
size_t br_hmac_out(const br_hmac_context *ctx, void *out);

#endif
