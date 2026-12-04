static inline bool mg_valid_utf8(const char *text, size_t len) {
    const unsigned char *s = (const unsigned char *)text;
    for (size_t i = 0; i < len;) {
        unsigned char c = s[i++];
        if (c < 0x80) continue;
        if (c < 0xc2 || c > 0xf4) return false;
        size_t n = c < 0xe0 ? 1 : c < 0xf0 ? 2 : 3;
        if (n > len - i) return false;
        if ((c == 0xe0 && s[i] < 0xa0) || (c == 0xed && s[i] > 0x9f)) return false;
        if ((c == 0xf0 && s[i] < 0x90) || (c == 0xf4 && s[i] > 0x8f)) return false;
        while (n--) {
            if ((s[i++] & 0xc0) != 0x80) return false;
        }
    }
    return true;
}
