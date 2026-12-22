static inline int64_t mg_checked_index(int64_t i, int64_t len, const char *file, int64_t line) {
    if (__builtin_expect((uint64_t)i >= (uint64_t)len, 0)) mg_panic_at(file, line, "index out of bounds");
    return i;
}

typedef struct { const uint8_t *data; int64_t len; } mg_view;

static inline bool mg_view_eq(mg_view a, mg_view b) {
    return a.len == b.len && (a.len == 0 || memcmp(a.data, b.data, (size_t)a.len) == 0);
}

static inline bool mg_view_starts_with(mg_view a, mg_view b) {
    return a.len >= b.len && (b.len == 0 || memcmp(a.data, b.data, (size_t)b.len) == 0);
}

static inline bool mg_view_ends_with(mg_view a, mg_view b) {
    return a.len >= b.len && (b.len == 0 || memcmp(a.data + (a.len - b.len), b.data, (size_t)b.len) == 0);
}

static inline int64_t mg_view_find_byte(mg_view a, uint8_t byte, int64_t start) {
    if ((uint64_t)start >= (uint64_t)a.len) return -1;
    const uint8_t *at = memchr(a.data + start, byte, (size_t)(a.len - start));
    return at ? at - a.data : -1;
}

static inline bool mg_view_boundary(mg_view a, int64_t i) {
    return i == a.len || (a.data[i] & 0xc0u) != 0x80u;
}

static inline mg_view mg_view_slice(mg_view a, int64_t lo, int64_t hi, bool text, const char *file, int64_t line) {
    if (__builtin_expect(lo < 0 || hi < lo || hi > a.len, 0)) mg_panic_at(file, line, "view slice out of bounds");
    if (text && (!mg_view_boundary(a, lo) || !mg_view_boundary(a, hi))) {
        mg_panic_at(file, line, "view slice must start and end at a UTF-8 boundary");
    }
    return (mg_view){ lo == 0 ? a.data : a.data + lo, hi - lo };
}

static inline bool mg_view_parse_i64(mg_view a, int64_t *out) {
    if (a.len == 0) return false;
    const uint8_t *data = a.data;
    const bool negative = *data == '-';
    size_t start = negative || *data == '+';
    size_t len = (size_t)a.len;
    if (start == len) return false;
    uint64_t value = 0;
    if (len - start <= 18) {
        for (size_t i = start; i < len; ++i) {
            unsigned digit = (unsigned)data[i] - '0';
            if (digit > 9) return false;
            value = 10 * value + digit;
        }
    } else {
        const uint64_t limit = (uint64_t)INT64_MAX + negative;
        for (size_t i = start; i < len; ++i) {
            unsigned digit = (unsigned)data[i] - '0';
            if (digit > 9 || value > (limit - digit) / 10) return false;
            value = 10 * value + digit;
        }
    }
    *out = negative ? (value == UINT64_C(9223372036854775808) ? INT64_MIN : -(int64_t)value) : (int64_t)value;
    return true;
}
