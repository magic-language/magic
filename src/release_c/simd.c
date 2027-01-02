#pragma STDC FP_CONTRACT OFF

typedef uint8_t mg_u8x16 __attribute__((ext_vector_type(16)));
typedef uint8_t mg_u8x32 __attribute__((ext_vector_type(32)));
typedef int64_t mg_i64x4 __attribute__((ext_vector_type(4)));
typedef float mg_f32x4 __attribute__((ext_vector_type(4)));
typedef float mg_f32x8 __attribute__((ext_vector_type(8)));
typedef double mg_f64x2 __attribute__((ext_vector_type(2)));

typedef uint16_t mg_u16x16 __attribute__((ext_vector_type(16)));
typedef uint64_t mg_u64x4 __attribute__((ext_vector_type(4)));
typedef __int128 mg_i128x4 __attribute__((ext_vector_type(4)));
typedef uint32_t mg_u32x4 __attribute__((ext_vector_type(4)));
typedef uint64_t mg_u64x2 __attribute__((ext_vector_type(2)));
typedef bool mg_boolx16 __attribute__((ext_vector_type(16)));
typedef bool mg_boolx32 __attribute__((ext_vector_type(32)));

#define MG_SIMD_INLINE static inline __attribute__((always_inline))
#ifdef __clang__
#define MG_SIMD_WIDE_CALL(...) \
    _Pragma("clang diagnostic push") \
    _Pragma("clang diagnostic ignored \"-Wpsabi\"") \
    __VA_ARGS__ \
    _Pragma("clang diagnostic pop")
#else
#define MG_SIMD_WIDE_CALL(...) __VA_ARGS__
#endif

MG_SIMD_INLINE int64_t mg_simd_access(
    int64_t len, int64_t lo, int64_t hi, int64_t offset, int64_t width,
    const char *file, int64_t line
) {
    if (__builtin_expect(lo < 0 || hi < lo || hi > len, 0))
        mg_panic_at(file, line, "SIMD window out of bounds");
    int64_t window = hi - lo;
    if (__builtin_expect(width > window || (uint64_t)offset > (uint64_t)(window - width), 0))
        mg_panic_at(file, line, "SIMD access out of bounds");
    return lo + offset;
}

#define MG_SIMD_MEMORY(V, T, W) \
    MG_SIMD_INLINE V V##_splat(T x) { return (V)x; } \
    MG_SIMD_INLINE T V##_extract(V v, int64_t i, const char *file, int64_t line) { \
        return v[mg_checked_index(i, W, file, line)]; \
    } \
    MG_SIMD_INLINE V V##_load(const void *data, int64_t len, int64_t lo, int64_t hi, \
                             int64_t offset, const char *file, int64_t line) { \
        int64_t at = mg_simd_access(len, lo, hi, offset, W, file, line); \
        V value; \
        memcpy(&value, (const unsigned char *)data + (size_t)at * sizeof(T), sizeof(value)); \
        return value; \
    } \
    MG_SIMD_INLINE void V##_store(V value, void *data, int64_t len, int64_t lo, int64_t hi, \
                                 int64_t offset, const char *file, int64_t line) { \
        int64_t at = mg_simd_access(len, lo, hi, offset, W, file, line); \
        memcpy((unsigned char *)data + (size_t)at * sizeof(T), &value, sizeof(value)); \
    }

MG_SIMD_MEMORY(mg_u8x16, uint8_t, 16)
MG_SIMD_MEMORY(mg_u8x32, uint8_t, 32)
MG_SIMD_MEMORY(mg_i64x4, int64_t, 4)
MG_SIMD_MEMORY(mg_f32x4, float, 4)
MG_SIMD_MEMORY(mg_f32x8, float, 8)
MG_SIMD_MEMORY(mg_f64x2, double, 2)
#undef MG_SIMD_MEMORY

#define MG_SIMD_MASK2(v) ((uint8_t)(((v)[0] & 1) | (((v)[1] & 1) << 1)))
#define MG_SIMD_MASK4(v) ((uint8_t)(MG_SIMD_MASK2(v) | (((v)[2] & 1) << 2) | (((v)[3] & 1) << 3)))

typedef uint64_t mg_u64x8 __attribute__((ext_vector_type(8)));
typedef uint32_t mg_u32x8 __attribute__((ext_vector_type(8)));
typedef int mg_i32x8 __attribute__((ext_vector_type(8)));

MG_SIMD_INLINE uint32_t mg_simd_mask32(mg_u8x32 lanes) {
    uint32_t bits = __builtin_bit_cast(uint32_t, __builtin_convertvector(lanes, mg_boolx32));
#if __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
    return __builtin_bitreverse32(bits);
#else
    return bits;
#endif
}

MG_SIMD_INLINE uint8_t mg_simd_mask8(mg_i32x8 bits) {
    uint8_t acc = 0;
    for (int i = 0; i < 8; ++i)
        acc = (uint8_t)(acc | (uint8_t)((bits[i] & 1) << i));
    return acc;
}

MG_SIMD_INLINE uint16_t mg_simd_mask16(mg_u8x16 lanes) {
    uint16_t bits = __builtin_bit_cast(uint16_t, __builtin_convertvector(lanes, mg_boolx16));
#if __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
    return __builtin_bitreverse16(bits);
#else
    return bits;
#endif
}

#define MG_SIMD_COMPARE(V, M, T, PACK) \
    MG_SIMD_INLINE T V##_eq(V a, V b) { return PACK(__builtin_convertvector(a == b, M)); } \
    MG_SIMD_INLINE T V##_lt(V a, V b) { return PACK(__builtin_convertvector(a < b, M)); }

MG_SIMD_COMPARE(mg_u8x16, mg_u8x16, uint16_t, mg_simd_mask16)
MG_SIMD_COMPARE(mg_u8x32, mg_u8x32, uint32_t, mg_simd_mask32)
MG_SIMD_COMPARE(mg_i64x4, mg_u64x4, uint8_t, MG_SIMD_MASK4)
MG_SIMD_COMPARE(mg_f32x4, mg_u32x4, uint8_t, MG_SIMD_MASK4)
MG_SIMD_COMPARE(mg_f32x8, mg_i32x8, uint8_t, mg_simd_mask8)
MG_SIMD_COMPARE(mg_f64x2, mg_u64x2, uint8_t, MG_SIMD_MASK2)
#undef MG_SIMD_COMPARE

#define MG_SIMD_INT_MINMAX(V) \
    MG_SIMD_INLINE V V##_min(V a, V b) { return a < b ? a : b; } \
    MG_SIMD_INLINE V V##_max(V a, V b) { return a > b ? a : b; }

MG_SIMD_INT_MINMAX(mg_u8x16)
MG_SIMD_INT_MINMAX(mg_u8x32)
MG_SIMD_INT_MINMAX(mg_i64x4)
#undef MG_SIMD_INT_MINMAX

MG_SIMD_INLINE mg_u8x16 mg_u8x16_add(mg_u8x16 a, mg_u8x16 b, const char *file, int64_t line) {
    mg_u8x16 result = a + b;
    if (__builtin_expect(mg_u8x16_lt(result, a) != 0, 0))
        mg_panic_at(file, line, "integer overflow");
    return result;
}

MG_SIMD_INLINE mg_u8x16 mg_u8x16_sub(mg_u8x16 a, mg_u8x16 b, const char *file, int64_t line) {
    if (__builtin_expect(mg_u8x16_lt(a, b) != 0, 0))
        mg_panic_at(file, line, "integer overflow");
    return a - b;
}

MG_SIMD_INLINE mg_u8x16 mg_u8x16_mul(mg_u8x16 a, mg_u8x16 b, const char *file, int64_t line) {
    mg_u16x16 product = __builtin_convertvector(a, mg_u16x16) * __builtin_convertvector(b, mg_u16x16);
    mg_u8x16 overflow = __builtin_convertvector(product > UINT8_MAX, mg_u8x16);
    if (__builtin_expect(mg_simd_mask16(overflow) != 0, 0))
        mg_panic_at(file, line, "integer overflow");
    return __builtin_convertvector(product, mg_u8x16);
}

typedef uint16_t mg_u16x32 __attribute__((ext_vector_type(32)));

MG_SIMD_INLINE mg_u8x32 mg_u8x32_add(mg_u8x32 a, mg_u8x32 b, const char *file, int64_t line) {
    mg_u8x32 result = a + b;
    if (__builtin_expect(mg_u8x32_lt(result, a) != 0, 0))
        mg_panic_at(file, line, "integer overflow");
    return result;
}

MG_SIMD_INLINE mg_u8x32 mg_u8x32_sub(mg_u8x32 a, mg_u8x32 b, const char *file, int64_t line) {
    if (__builtin_expect(mg_u8x32_lt(a, b) != 0, 0))
        mg_panic_at(file, line, "integer overflow");
    return a - b;
}

MG_SIMD_INLINE mg_u8x32 mg_u8x32_mul(mg_u8x32 a, mg_u8x32 b, const char *file, int64_t line) {
    mg_u16x32 product = __builtin_convertvector(a, mg_u16x32) * __builtin_convertvector(b, mg_u16x32);
    mg_u8x32 overflow = __builtin_convertvector(product > UINT8_MAX, mg_u8x32);
    if (__builtin_expect(mg_simd_mask32(overflow) != 0, 0))
        mg_panic_at(file, line, "integer overflow");
    return __builtin_convertvector(product, mg_u8x32);
}

MG_SIMD_INLINE mg_i64x4 mg_i64x4_add(mg_i64x4 a, mg_i64x4 b, const char *file, int64_t line) {
    mg_u64x4 x = (mg_u64x4)a, y = (mg_u64x4)b;
    mg_u64x4 result = x + y;
    mg_u64x4 overflow = ((x ^ result) & (y ^ result)) >> 63;
    if (__builtin_expect(MG_SIMD_MASK4(overflow) != 0, 0))
        mg_panic_at(file, line, "integer overflow");
    return (mg_i64x4)result;
}

MG_SIMD_INLINE mg_i64x4 mg_i64x4_sub(mg_i64x4 a, mg_i64x4 b, const char *file, int64_t line) {
    mg_u64x4 x = (mg_u64x4)a, y = (mg_u64x4)b;
    mg_u64x4 result = x - y;
    mg_u64x4 overflow = ((x ^ y) & (x ^ result)) >> 63;
    if (__builtin_expect(MG_SIMD_MASK4(overflow) != 0, 0))
        mg_panic_at(file, line, "integer overflow");
    return (mg_i64x4)result;
}

MG_SIMD_INLINE mg_i64x4 mg_i64x4_mul(mg_i64x4 a, mg_i64x4 b, const char *file, int64_t line) {
    mg_i128x4 product = __builtin_convertvector(a, mg_i128x4) * __builtin_convertvector(b, mg_i128x4);
    mg_u64x4 overflow = __builtin_convertvector((product < INT64_MIN) | (product > INT64_MAX), mg_u64x4);
    if (__builtin_expect(MG_SIMD_MASK4(overflow) != 0, 0))
        mg_panic_at(file, line, "integer overflow");
    return __builtin_convertvector(product, mg_i64x4);
}

#define MG_SIMD_FLOAT(V, U, QNAN) \
    MG_SIMD_INLINE V V##_canonical(V v) { \
        return (v == v) ? v : (V)((U)QNAN); \
    } \
    MG_SIMD_INLINE V V##_add_raw(V a, V b) { return a + b; } \
    MG_SIMD_INLINE V V##_sub_raw(V a, V b) { return a - b; } \
    MG_SIMD_INLINE V V##_mul_raw(V a, V b) { return a * b; } \
    MG_SIMD_INLINE V V##_fma_raw(V a, V b, V c) { return __builtin_elementwise_fma(a, b, c); } \
    MG_SIMD_INLINE V V##_add(V a, V b) { return V##_canonical(a + b); } \
    MG_SIMD_INLINE V V##_sub(V a, V b) { return V##_canonical(a - b); } \
    MG_SIMD_INLINE V V##_mul(V a, V b) { return V##_canonical(a * b); } \
    MG_SIMD_INLINE V V##_fma(V a, V b, V c) { \
        return V##_canonical(__builtin_elementwise_fma(a, b, c)); \
    } \
    MG_SIMD_INLINE V V##_min(V a, V b) { \
        V numeric = a < b ? a : b < a ? b : (V)((U)a | (U)b); \
        return a != a ? (b != b ? (V)((U)QNAN) : b) : (b != b ? a : numeric); \
    } \
    MG_SIMD_INLINE V V##_max(V a, V b) { \
        V numeric = a > b ? a : b > a ? b : (V)((U)a & (U)b); \
        return a != a ? (b != b ? (V)((U)QNAN) : b) : (b != b ? a : numeric); \
    }

MG_SIMD_FLOAT(mg_f32x4, mg_u32x4, 0x7fc00000u)
MG_SIMD_FLOAT(mg_f32x8, mg_u32x8, 0x7fc00000u)
MG_SIMD_FLOAT(mg_f64x2, mg_u64x2, 0x7ff8000000000000ULL)
#undef MG_SIMD_FLOAT
#undef MG_SIMD_MASK4
#undef MG_SIMD_MASK2
#undef MG_SIMD_INLINE
