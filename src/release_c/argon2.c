static const uint64_t mg_blake2_iv[8] = {
    UINT64_C(0x6a09e667f3bcc908), UINT64_C(0xbb67ae8584caa73b),
    UINT64_C(0x3c6ef372fe94f82b), UINT64_C(0xa54ff53a5f1d36f1),
    UINT64_C(0x510e527fade682d1), UINT64_C(0x9b05688c2b3e6c1f),
    UINT64_C(0x1f83d9abfb41bd6b), UINT64_C(0x5be0cd19137e2179)
};

static const uint8_t mg_blake2_sigma[10][16] = {
    {0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15},
    {14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3},
    {11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4},
    {7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8},
    {9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13},
    {2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9},
    {12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11},
    {13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10},
    {6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5},
    {10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0}
};

typedef struct {
    uint64_t state[8];
    uint64_t count;
    uint8_t buf[128];
    size_t buffered;
} mg_blake2b;

static uint64_t mg_argon_load64(const uint8_t *in) {
    uint64_t word = 0;
    for (unsigned i = 0; i < 8; ++i) word |= (uint64_t)in[i] << (8 * i);
    return word;
}

static void mg_argon_store64(uint8_t *out, uint64_t word) {
    for (unsigned i = 0; i < 8; ++i) out[i] = (uint8_t)(word >> (8 * i));
}

static void mg_argon_store32(uint8_t *out, uint32_t word) {
    for (unsigned i = 0; i < 4; ++i) out[i] = (uint8_t)(word >> (8 * i));
}

static void mg_blake2_init(mg_blake2b *hash, size_t out_len) {
    memcpy(hash->state, mg_blake2_iv, sizeof(hash->state));
    hash->state[0] ^= UINT64_C(0x01010000) | out_len;
    hash->count = 0;
    hash->buffered = 0;
}

static inline void mg_blake2_mix(uint64_t *a, uint64_t *b, uint64_t *c, uint64_t *d, uint64_t x, uint64_t y) {
    *a += *b + x;
    *d = mg_rotr64(*d ^ *a, 32);
    *c += *d;
    *b = mg_rotr64(*b ^ *c, 24);
    *a += *b + y;
    *d = mg_rotr64(*d ^ *a, 16);
    *c += *d;
    *b = mg_rotr64(*b ^ *c, 63);
}

static void mg_blake2_compress(mg_blake2b *hash, bool last) {
    uint64_t words[16], v[16];
    for (unsigned i = 0; i < 16; ++i) words[i] = mg_argon_load64(hash->buf + 8 * i);
    memcpy(v, hash->state, sizeof(hash->state));
    memcpy(v + 8, mg_blake2_iv, sizeof(mg_blake2_iv));
    hash->count += hash->buffered;
    v[12] ^= hash->count;
    if (last) v[14] = ~v[14];
    for (unsigned round = 0; round < 12; ++round) {
        const uint8_t *s = mg_blake2_sigma[round % 10];
        mg_blake2_mix(v, v+4, v+8, v+12, words[s[0]], words[s[1]]);
        mg_blake2_mix(v+1, v+5, v+9, v+13, words[s[2]], words[s[3]]);
        mg_blake2_mix(v+2, v+6, v+10, v+14, words[s[4]], words[s[5]]);
        mg_blake2_mix(v+3, v+7, v+11, v+15, words[s[6]], words[s[7]]);
        mg_blake2_mix(v, v+5, v+10, v+15, words[s[8]], words[s[9]]);
        mg_blake2_mix(v+1, v+6, v+11, v+12, words[s[10]], words[s[11]]);
        mg_blake2_mix(v+2, v+7, v+8, v+13, words[s[12]], words[s[13]]);
        mg_blake2_mix(v+3, v+4, v+9, v+14, words[s[14]], words[s[15]]);
    }
    for (unsigned i = 0; i < 8; ++i) hash->state[i] ^= v[i] ^ v[i + 8];
}

static void mg_blake2_update(mg_blake2b *hash, const uint8_t *data, size_t len) {
    while (len) {
        if (hash->buffered == 128) {
            mg_blake2_compress(hash, false);
            hash->buffered = 0;
        }
        size_t take = 128 - hash->buffered;
        if (take > len) take = len;
        memcpy(hash->buf + hash->buffered, data, take);
        hash->buffered += take;
        data += take;
        len -= take;
    }
}

static void mg_blake2_update_u32(mg_blake2b *hash, uint32_t word) {
    uint8_t bytes[4];
    mg_argon_store32(bytes, word);
    mg_blake2_update(hash, bytes, sizeof(bytes));
}

static void mg_blake2_final(mg_blake2b *hash, uint8_t *out, size_t len) {
    memset(hash->buf + hash->buffered, 0, 128 - hash->buffered);
    mg_blake2_compress(hash, true);
    for (size_t i = 0; i < len; ++i) out[i] = (uint8_t)(hash->state[i / 8] >> (8 * (i % 8)));
}

static void mg_argon_variable_hash(const uint8_t *input, size_t input_len, uint8_t *out, size_t out_len) {
    mg_blake2b hash;
    mg_blake2_init(&hash, out_len < 64 ? out_len : 64);
    mg_blake2_update_u32(&hash, (uint32_t)out_len);
    mg_blake2_update(&hash, input, input_len);
    if (out_len <= 64) {
        mg_blake2_final(&hash, out, out_len);
        return;
    }
    uint8_t chain[64];
    mg_blake2_final(&hash, chain, sizeof(chain));
    for (;;) {
        memcpy(out, chain, 32);
        out += 32;
        out_len -= 32;
        mg_blake2_init(&hash, out_len < 64 ? out_len : 64);
        mg_blake2_update(&hash, chain, sizeof(chain));
        if (out_len <= 64) {
            mg_blake2_final(&hash, out, out_len);
            return;
        }
        mg_blake2_final(&hash, chain, sizeof(chain));
    }
}

typedef struct { uint64_t words[128]; } mg_argon_block;

static inline uint64_t mg_argon_blamka(uint64_t a, uint64_t b) {
    return a + b + 2 * (uint64_t)(uint32_t)a * (uint32_t)b;
}

static inline void mg_argon_mix(uint64_t *a, uint64_t *b, uint64_t *c, uint64_t *d) {
    *a = mg_argon_blamka(*a, *b);
    *d = mg_rotr64(*d ^ *a, 32);
    *c = mg_argon_blamka(*c, *d);
    *b = mg_rotr64(*b ^ *c, 24);
    *a = mg_argon_blamka(*a, *b);
    *d = mg_rotr64(*d ^ *a, 16);
    *c = mg_argon_blamka(*c, *d);
    *b = mg_rotr64(*b ^ *c, 63);
}

static inline void mg_argon_permute(uint64_t *v) {
    mg_argon_mix(v, v+4, v+8, v+12);
    mg_argon_mix(v+1, v+5, v+9, v+13);
    mg_argon_mix(v+2, v+6, v+10, v+14);
    mg_argon_mix(v+3, v+7, v+11, v+15);
    mg_argon_mix(v, v+5, v+10, v+15);
    mg_argon_mix(v+1, v+6, v+11, v+12);
    mg_argon_mix(v+2, v+7, v+8, v+13);
    mg_argon_mix(v+3, v+4, v+9, v+14);
}

static void mg_argon_compress(mg_argon_block *dst, const mg_argon_block *left, const mg_argon_block *right, bool with_xor) {
    uint64_t r[128], z[128];
    for (unsigned i = 0; i < 128; ++i) z[i] = r[i] = left->words[i] ^ right->words[i];
    for (unsigned row = 0; row < 8; ++row) mg_argon_permute(z + 16 * row);
    for (unsigned col = 0; col < 8; ++col) {
        uint64_t column[16];
        for (unsigned row = 0; row < 8; ++row) {
            column[2 * row] = z[16 * row + 2 * col];
            column[2 * row + 1] = z[16 * row + 2 * col + 1];
        }
        mg_argon_permute(column);
        for (unsigned row = 0; row < 8; ++row) {
            z[16 * row + 2 * col] = column[2 * row];
            z[16 * row + 2 * col + 1] = column[2 * row + 1];
        }
    }
    if (with_xor) {
        for (unsigned i = 0; i < 128; ++i) dst->words[i] ^= r[i] ^ z[i];
    } else {
        for (unsigned i = 0; i < 128; ++i) dst->words[i] = r[i] ^ z[i];
    }
}

typedef struct {
    size_t lanes;
    size_t segment_len;
    size_t blocks;
    uint32_t passes;
} mg_argon_layout;

static void mg_argon_fill_segment(mg_argon_block *memory, mg_argon_layout layout, uint32_t pass, size_t slice, size_t lane) {
    static const mg_argon_block zero = {0};
    size_t lane_len = 4 * layout.segment_len;
    bool first_slice = pass == 0 && slice == 0;
    bool independent = pass == 0 && slice < 2;
    size_t start = first_slice ? 2 : 0;
    mg_argon_block address_input = { .words = { pass, lane, slice, layout.blocks, layout.passes, 2 } };
    mg_argon_block addresses;
    for (size_t index = start; index < layout.segment_len; ++index) {
        size_t position = slice * layout.segment_len + index;
        size_t current = lane * lane_len + position;
        size_t previous = position ? current - 1 : current + lane_len - 1;
        uint64_t random;
        if (independent) {
            if (index == start || index % 128 == 0) {
                ++address_input.words[6];
                mg_argon_compress(&addresses, &zero, &address_input, false);
                mg_argon_compress(&addresses, &zero, &addresses, false);
            }
            random = addresses.words[index % 128];
        } else {
            random = memory[previous].words[0];
        }
        size_t ref_lane = first_slice ? lane : (random >> 32) % layout.lanes;
        size_t base = pass == 0 ? slice * layout.segment_len : lane_len - layout.segment_len;
        size_t area = ref_lane == lane ? base + index - 1 : base - (index == 0);
        uint64_t j1 = (uint32_t)random;
        uint64_t squared = (j1 * j1) >> 32;
        size_t relative = area - 1 - (size_t)(((uint64_t)area * squared) >> 32);
        size_t offset = pass == 0 || slice == 3 ? 0 : (slice + 1) * layout.segment_len;
        size_t reference = ref_lane * lane_len + (offset + relative) % lane_len;
        mg_argon_compress(&memory[current], &memory[previous], &memory[reference], pass != 0);
    }
}

static void mg_argon_clear(void *ptr, size_t len) {
    volatile unsigned char *bytes = ptr;
    for (size_t i = 0; i < len; ++i) bytes[i] = 0;
}

MG_API const char *mg_argon2id_hash_raw(
    mg_str password, const uint8_t *salt, int64_t salt_len,
    const uint8_t *secret, int64_t secret_len, const uint8_t *ad, int64_t ad_len,
    int64_t memory_kib, int64_t passes, int64_t lanes, int64_t tag_len, uint8_t **out
) {
    int64_t password_len = mg_str_len(password);
    if (lanes < 1 || lanes > 0xffffff || memory_kib < 8 * lanes || memory_kib > UINT32_MAX
        || passes < 1 || passes > UINT32_MAX || tag_len < 4 || tag_len > UINT32_MAX
        || salt_len < 8 || salt_len > UINT32_MAX || password_len < 0 || password_len > UINT32_MAX
        || secret_len < 0 || secret_len > UINT32_MAX || ad_len < 0 || ad_len > UINT32_MAX) {
        return "invalid Argon2id parameters";
    }

    mg_argon_layout layout = {
        (size_t)lanes, (size_t)(memory_kib / (4 * lanes)), 0, (uint32_t)passes
    };
    layout.blocks = 4 * layout.lanes * layout.segment_len;
    if (layout.blocks > SIZE_MAX / sizeof(mg_argon_block)) return "out of memory";
    mg_argon_block *memory = malloc(layout.blocks * sizeof(*memory));
    uint8_t *tag = malloc((size_t)tag_len);
    if (!memory || !tag) {
        free(memory);
        free(tag);
        return "out of memory";
    }

    mg_blake2b initial;
    mg_blake2_init(&initial, 64);
    const uint32_t params[] = { (uint32_t)lanes, (uint32_t)tag_len, (uint32_t)memory_kib, (uint32_t)passes, 0x13, 2 };
    for (size_t i = 0; i < sizeof(params) / sizeof(*params); ++i) mg_blake2_update_u32(&initial, params[i]);
    const uint8_t *parts[] = { (const uint8_t *)mg_str_ptr(&password), salt, secret, ad };
    const uint32_t lengths[] = { (uint32_t)password_len, (uint32_t)salt_len, (uint32_t)secret_len, (uint32_t)ad_len };
    for (size_t i = 0; i < sizeof(lengths) / sizeof(*lengths); ++i) {
        mg_blake2_update_u32(&initial, lengths[i]);
        mg_blake2_update(&initial, parts[i], lengths[i]);
    }
    uint8_t seed[72], block_bytes[1024];
    mg_blake2_final(&initial, seed, 64);
    mg_argon_clear(&initial, sizeof(initial));

    size_t lane_len = 4 * layout.segment_len;
    for (size_t lane = 0; lane < layout.lanes; ++lane) {
        mg_argon_store32(seed + 68, (uint32_t)lane);
        for (unsigned i = 0; i < 2; ++i) {
            mg_argon_store32(seed + 64, i);
            mg_argon_variable_hash(seed, sizeof(seed), block_bytes, sizeof(block_bytes));
            for (unsigned word = 0; word < 128; ++word) {
                memory[lane * lane_len + i].words[word] = mg_argon_load64(block_bytes + 8 * word);
            }
        }
    }
    mg_argon_clear(seed, sizeof(seed));

    for (uint32_t pass = 0; pass < layout.passes; ++pass) {
        for (size_t slice = 0; slice < 4; ++slice) {
            for (size_t lane = 0; lane < layout.lanes; ++lane) {
                mg_argon_fill_segment(memory, layout, pass, slice, lane);
            }
        }
    }
    for (unsigned i = 0; i < 128; ++i) {
        uint64_t word = 0;
        for (size_t lane = 0; lane < layout.lanes; ++lane) word ^= memory[(lane + 1) * lane_len - 1].words[i];
        mg_argon_store64(block_bytes + 8 * i, word);
    }
    mg_argon_variable_hash(block_bytes, sizeof(block_bytes), tag, (size_t)tag_len);
    mg_argon_clear(block_bytes, sizeof(block_bytes));
    mg_argon_clear(memory, layout.blocks * sizeof(*memory));
    free(memory);
    *out = tag;
    return NULL;
}

MG_API const char *mg_argon2id_verify_raw(
    mg_str password, const uint8_t *salt, int64_t salt_len,
    int64_t memory_kib, int64_t passes, int64_t lanes, const uint8_t *expected, int64_t tag_len, bool *out
) {
    uint8_t *tag = NULL;
    const char *error = mg_argon2id_hash_raw(password, salt, salt_len, NULL, 0, NULL, 0, memory_kib, passes, lanes, tag_len, &tag);
    if (error) return error;
    volatile uint8_t diff = 0;
    for (int64_t i = 0; i < tag_len; ++i) diff |= tag[i] ^ expected[i];
    *out = diff == 0;
    mg_argon_clear(tag, (size_t)tag_len);
    free(tag);
    return NULL;
}
