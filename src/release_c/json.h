#include "yyjson.h"
#define MG_JSON_MAX_DEPTH 128
typedef struct { char *data; size_t len; size_t cap; } mg_jbuf;
typedef struct { mg_jbuf path; mg_str err; bool has_err; } mg_jdec;
extern bool mg_json_valid(mg_str text);
extern const char *mg_json_get_str(mg_str obj, mg_str key, mg_str *out);
extern const char *mg_json_get_i64(mg_str obj, mg_str key, int64_t *out);
extern const char *mg_json_get_bool(mg_str obj, mg_str key, bool *out);
extern const char *mg_json_get_raw(mg_str obj, mg_str key, mg_str *out);
extern const char *mg_json_array_items_raw(mg_str arr, mg_str **out_items, int64_t *out_len);
extern mg_str mg_json_escape(mg_str input);
extern const char *mg_json_parse_str(mg_str raw, mg_str *out);
extern int mg_json_str_cmp(const void *a, const void *b);
extern void mg_json_buf_push_escaped(mg_strbuf *out, mg_str input);
extern void mg_jdec_set_err(mg_jdec *jd, const char *reason);
extern void mg_jdec_set_err_enum(mg_jdec *jd, const char *bad, size_t blen);
extern yyjson_doc *mg_json_read_text(mg_str text);
extern const char *mg_json_val_bool(yyjson_val *val, bool *out);
extern const char *mg_json_val_str(yyjson_val *val, mg_str *out);
extern const char *mg_json_val_i64_range(yyjson_val *val, int64_t lo, int64_t hi, int64_t *out);
extern const char *mg_json_val_u64_range(yyjson_val *val, uint64_t hi, uint64_t *out);
extern const char *mg_json_val_f64(yyjson_val *val, double *out);
extern const char *mg_json_val_f32(yyjson_val *val, float *out);
extern void mg_json_buf_push_float(mg_strbuf *out, double v, bool single);
static inline void mg_json_push_bytes(mg_strbuf *out, const char *s, size_t n) {
    mg_strbuf_reserve(out, (int64_t)n);
    memcpy(out->hdr->data + out->len, s, n);
    out->len += (int64_t)n;
}
extern void mg_jdec_prepend_field(mg_jdec *jd, const char *name, size_t len);
extern void mg_jdec_prepend_index(mg_jdec *jd, size_t idx);
extern void mg_jdec_finish(mg_jdec *jd);
extern yyjson_doc *mg_json_diag_value(const uint8_t *s, size_t n, size_t *pos, int depth);
extern bool mg_json_diag_skip(const uint8_t *s, size_t n, size_t *pos, int depth);
extern bool mg_json_diag_open(const uint8_t *s, size_t n, size_t *pos, uint8_t open, const char *expected, mg_jdec *jd, int depth);
extern yyjson_doc *mg_json_diag_key(const uint8_t *s, size_t n, size_t *pos, mg_jdec *jd);
extern bool mg_json_diag_empty(const uint8_t *s, size_t n, size_t *pos, uint8_t close);
extern bool mg_json_diag_more(const uint8_t *s, size_t n, size_t *pos, uint8_t close, mg_jdec *jd);
extern bool mg_json_diag_null(const uint8_t *s, size_t n, size_t *pos);
