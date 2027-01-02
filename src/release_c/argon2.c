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

    size_t blocks = (size_t)(memory_kib - memory_kib % (4 * lanes));
    if (blocks > SIZE_MAX / 1024) return "out of memory";
    size_t work_bytes = blocks * 1024;
    void *memory = malloc(work_bytes);
    uint8_t *tag = malloc((size_t)tag_len);
    if (!memory || !tag) {
        free(memory);
        free(tag);
        return "out of memory";
    }

    crypto_argon2_config config = {
        CRYPTO_ARGON2_ID, (uint32_t)memory_kib, (uint32_t)passes, (uint32_t)lanes,
    };
    crypto_argon2_inputs inputs = {
        (const uint8_t *)mg_str_ptr(&password), salt, (uint32_t)password_len, (uint32_t)salt_len,
    };
    crypto_argon2_extras extras = {
        secret, ad, (uint32_t)secret_len, (uint32_t)ad_len,
    };
    crypto_argon2(tag, (uint32_t)tag_len, memory, config, inputs, extras);
    crypto_wipe(memory, work_bytes);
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
    *out = mg_crypto_bytes_eq(tag, expected, (size_t)tag_len);
    crypto_wipe(tag, (size_t)tag_len);
    free(tag);
    return NULL;
}
