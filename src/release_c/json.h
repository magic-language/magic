#define MG_JSON_MAX_DEPTH 128
typedef struct { char *data; size_t len; size_t cap; } mg_jbuf;
static inline bool mg_json_is_ws(uint8_t b) { return b == ' ' || b == '\t' || b == '\n' || b == '\r'; }
static inline void mg_json_skip_ws(const uint8_t *s, size_t n, size_t *pos) { while (*pos < n && mg_json_is_ws(s[*pos])) (*pos)++; }
typedef struct { mg_jbuf path; mg_str err; bool has_err; } mg_jdec;
extern void mg_jbuf_free(mg_jbuf *b);
extern bool mg_json_scan_string(const uint8_t *s, size_t n, size_t *pos, mg_jbuf *out);
extern bool mg_json_scan_value(const uint8_t *s, size_t n, size_t *pos, int depth);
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
extern bool mg_json_dec_null(const uint8_t *s, size_t n, size_t *pos);
extern const char *mg_json_dec_bool(const uint8_t *s, size_t n, size_t *pos, bool *out, int depth);
extern const char *mg_json_dec_str(const uint8_t *s, size_t n, size_t *pos, mg_str *out, int depth);
extern const char *mg_json_dec_i64_range(const uint8_t *s, size_t n, size_t *pos, int64_t lo, int64_t hi, int64_t *out, int depth);
extern const char *mg_json_dec_u64_range(const uint8_t *s, size_t n, size_t *pos, uint64_t hi, uint64_t *out, int depth);
extern const char *mg_json_dec_f64(const uint8_t *s, size_t n, size_t *pos, double *out, int depth);
extern const char *mg_json_dec_f32(const uint8_t *s, size_t n, size_t *pos, float *out, int depth);
extern size_t mg_jdec_push_field(mg_jdec *jd, const char *name, size_t len);
extern size_t mg_jdec_push_index(mg_jdec *jd, size_t idx);
extern void mg_jdec_pop(mg_jdec *jd, size_t mark);
extern void mg_jdec_set_err(mg_jdec *jd, const char *reason);
extern void mg_jdec_set_err_enum(mg_jdec *jd, const char *bad, size_t blen);
