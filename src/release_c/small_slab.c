#include <stddef.h>

#ifndef __has_feature
#define __has_feature(x) 0
#endif

#if defined(__SANITIZE_ADDRESS__) || __has_feature(address_sanitizer)
#define mg_small_reserve(bytes) NULL
#define mg_small_alloc malloc
#define mg_small_free(p, bytes) free(p)
#else
enum {
    MG_SMALL_ALIGN = _Alignof(max_align_t),
    MG_SMALL_MAX = 128,
    MG_SMALL_CLASSES = MG_SMALL_MAX / MG_SMALL_ALIGN,
    MG_SMALL_SLAB_BYTES = 16 * 1024,
    MG_SMALL_LIMIT = 16 * 1024 * 1024
};

typedef struct mg_small_slab {
    struct mg_small_slab *next;
} mg_small_slab;

typedef struct {
    void *head;
    unsigned char *next;
    size_t remaining;
    size_t live;
    mg_small_slab *first;
    mg_small_slab *current;
} mg_small_class;

typedef struct {
    unsigned char *base;
    size_t used;
    mg_small_class classes[MG_SMALL_CLASSES];
} mg_small_pool;

#if defined(MG_STATIC_SMALL_SLAB)
static mg_small_pool mg_small;
#elif defined(MG_DEFINE_SMALL_SLAB)
mg_small_pool mg_small;
#else
extern mg_small_pool mg_small;
#endif

static inline mg_small_class *mg_small_class_for(size_t bytes) {
    return &mg_small.classes[(bytes - 1) / MG_SMALL_ALIGN];
}

static __attribute__((noinline, cold)) void *mg_small_refill(mg_small_class *slot, size_t bytes) {
    mg_small_slab *slab = slot->current ? slot->current->next : slot->first;
    if (!slab) {
        if (mg_small.used == MG_SMALL_LIMIT) return NULL;
        if (!mg_small.base) {
            mg_small.base = malloc(MG_SMALL_LIMIT);
            if (!mg_small.base) return NULL;
        }
        slab = (mg_small_slab *)(mg_small.base + mg_small.used);
        mg_small.used += MG_SMALL_SLAB_BYTES;
        slab->next = NULL;
        if (slot->current) slot->current->next = slab;
        else slot->first = slab;
    }
    slot->current = slab;
    size_t header = (sizeof(*slab) + MG_SMALL_ALIGN - 1) / MG_SMALL_ALIGN * MG_SMALL_ALIGN;
    size_t stride = ((bytes - 1) / MG_SMALL_ALIGN + 1) * MG_SMALL_ALIGN;
    unsigned char *block = (unsigned char *)slab + header;
    slot->remaining = (MG_SMALL_SLAB_BYTES - header) / stride - 1;
    slot->next = block + stride;
    ++slot->live;
    return block;
}

static inline void *mg_small_reserve(size_t bytes) {
    if (bytes > MG_SMALL_MAX) return NULL;
    mg_small_class *slot = mg_small_class_for(bytes);
    void *p = slot->head;
    if (p) {
        memcpy(&slot->head, p, sizeof(slot->head));
        ++slot->live;
        return p;
    }
    if (__builtin_expect(slot->remaining == 0, 0)) return mg_small_refill(slot, bytes);
    size_t stride = ((bytes - 1) / MG_SMALL_ALIGN + 1) * MG_SMALL_ALIGN;
    p = slot->next;
    slot->next += stride;
    --slot->remaining;
    ++slot->live;
    return p;
}

static inline void *mg_small_alloc(size_t bytes) {
    void *p = mg_small_reserve(bytes);
    return p ? p : malloc(bytes);
}

static inline void mg_small_free(void *p, size_t bytes) {
    if (bytes > MG_SMALL_MAX || (uintptr_t)p - (uintptr_t)mg_small.base >= mg_small.used) {
        free(p);
        return;
    }
    mg_small_class *slot = mg_small_class_for(bytes);
    if (--slot->live == 0) {
        slot->head = NULL;
        slot->current = NULL;
        slot->remaining = 0;
        return;
    }
    memcpy(p, &slot->head, sizeof(slot->head));
    slot->head = p;
}
#endif
