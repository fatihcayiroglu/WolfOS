/* The WolfOS C runtime (ADR-0353): terminal output, strings, formatted
 * output, an allocator over MEM_MAP, folders and WolfGFX lists. */
#include "wolfos.h"

void wolf_exit(int status) {
    wolf_call(SYS_EXIT_STATUS, (u64)(u32)status, 0, 0);
    __builtin_unreachable();
}

void wolf_putc(char c) { wolf_call(SYS_PUTC, (u8)c, 0, 0); }

void wolf_puts(const char *s) {
    while (*s) wolf_putc(*s++);
}

void wolf_put_u64(u64 value) {
    char digits[20];
    int n = 0;
    do {
        digits[n++] = (char)('0' + value % 10);
        value /= 10;
    } while (value);
    while (n) wolf_putc(digits[--n]);
}

/* ---- strings ---- */

void *memset(void *dst, int c, size_t n) {
    u8 *d = dst;
    while (n--) *d++ = (u8)c;
    return dst;
}

void *memcpy(void *dst, const void *src, size_t n) {
    u8 *d = dst;
    const u8 *s = src;
    while (n--) *d++ = *s++;
    return dst;
}

void *memmove(void *dst, const void *src, size_t n) {
    u8 *d = dst;
    const u8 *s = src;
    if (d < s) {
        while (n--) *d++ = *s++;
    } else {
        while (n--) d[n] = s[n];
    }
    return dst;
}

int memcmp(const void *a, const void *b, size_t n) {
    const u8 *x = a, *y = b;
    for (; n; n--, x++, y++)
        if (*x != *y) return *x < *y ? -1 : 1;
    return 0;
}

size_t strlen(const char *s) {
    size_t n = 0;
    while (s[n]) n++;
    return n;
}

int strcmp(const char *a, const char *b) {
    while (*a && *a == *b) a++, b++;
    return (u8)*a - (u8)*b;
}

int strncmp(const char *a, const char *b, size_t n) {
    for (; n; n--, a++, b++) {
        if (*a != *b || !*a) return (u8)*a - (u8)*b;
    }
    return 0;
}

char *strcpy(char *dst, const char *src) {
    char *d = dst;
    while ((*d++ = *src++)) {}
    return dst;
}

char *strncpy(char *dst, const char *src, size_t n) {
    size_t i = 0;
    for (; i < n && src[i]; i++) dst[i] = src[i];
    for (; i < n; i++) dst[i] = 0;
    return dst;
}

char *strcat(char *dst, const char *src) {
    strcpy(dst + strlen(dst), src);
    return dst;
}

char *strchr(const char *s, int c) {
    for (;; s++) {
        if (*s == (char)c) return (char *)s;
        if (!*s) return 0;
    }
}

long atol(const char *s) {
    long sign = 1, n = 0;
    while (*s == ' ') s++;
    if (*s == '-' || *s == '+') sign = *s++ == '-' ? -1 : 1;
    while (*s >= '0' && *s <= '9') n = n * 10 + (*s++ - '0');
    return sign * n;
}

int atoi(const char *s) { return (int)atol(s); }

/* ---- formatted output ---- */

struct sink {
    char *buf;
    size_t size, len;
    int terminal;
};

static void put(struct sink *o, char c) {
    if (o->terminal) {
        wolf_putc(c);
    } else if (o->len + 1 < o->size) {
        o->buf[o->len] = c;
    }
    o->len++;
}

static void put_number(struct sink *o, u64 value, unsigned base, int negative, int width, char pad, int left) {
    char digits[24];
    int n = 0;
    do {
        unsigned d = (unsigned)(value % base);
        digits[n++] = (char)(d < 10 ? '0' + d : 'a' + d - 10);
        value /= base;
    } while (value);
    int length = n + negative;
    if (!left && pad == '0' && negative) put(o, '-');
    for (; !left && width > length; width--) put(o, pad);
    if (negative && !(pad == '0' && !left)) put(o, '-');
    while (n) put(o, digits[--n]);
    for (; left && width > length; width--) put(o, ' ');
}

static int format(struct sink *o, const char *f, __builtin_va_list args) {
    for (; *f; f++) {
        if (*f != '%') {
            put(o, *f);
            continue;
        }
        f++;
        int left = 0, width = 0, wide = 0;
        char pad = ' ';
        if (*f == '-') left = 1, f++;
        if (*f == '0') pad = '0', f++;
        while (*f >= '0' && *f <= '9') width = width * 10 + (*f++ - '0');
        while (*f == 'l') wide = 1, f++;
        switch (*f) {
        case 'd':
        case 'i': {
            i64 v = wide ? __builtin_va_arg(args, long) : __builtin_va_arg(args, int);
            put_number(o, v < 0 ? (u64)-v : (u64)v, 10, v < 0, width, pad, left);
            break;
        }
        case 'u':
            put_number(o, wide ? __builtin_va_arg(args, unsigned long) : __builtin_va_arg(args, unsigned), 10, 0, width, pad, left);
            break;
        case 'x':
            put_number(o, wide ? __builtin_va_arg(args, unsigned long) : __builtin_va_arg(args, unsigned), 16, 0, width, pad, left);
            break;
        case 'p':
            put(o, '0'), put(o, 'x');
            put_number(o, (u64)__builtin_va_arg(args, void *), 16, 0, width, pad, left);
            break;
        case 's': {
            const char *s = __builtin_va_arg(args, const char *);
            if (!s) s = "(null)";
            int n = (int)strlen(s);
            for (; !left && width > n; width--) put(o, ' ');
            while (*s) put(o, *s++);
            for (; left && width > n; width--) put(o, ' ');
            break;
        }
        case 'c':
            put(o, (char)__builtin_va_arg(args, int));
            break;
        case '%':
            put(o, '%');
            break;
        case 0:
            f--;
            break;
        default:
            put(o, '%'), put(o, *f);
        }
    }
    return (int)o->len;
}

int snprintf(char *buf, size_t size, const char *f, ...) {
    struct sink o = { buf, size, 0, 0 };
    __builtin_va_list args;
    __builtin_va_start(args, f);
    int n = format(&o, f, args);
    __builtin_va_end(args);
    if (size) buf[o.len < size ? o.len : size - 1] = 0;
    return n;
}

int wolf_printf(const char *f, ...) {
    struct sink o = { 0, 0, 0, 1 };
    __builtin_va_list args;
    __builtin_va_start(args, f);
    int n = format(&o, f, args);
    __builtin_va_end(args);
    return n;
}

/* ---- memory ----
 * Blocks carry a 16-byte header: their size (a multiple of 16) and a
 * magic word that says whether they are free, in use, or a mapping of
 * their own. Small blocks live in arenas of ARENA pages, first fit, with
 * free neighbours merged; a block too large for an arena is mapped by
 * itself. Every arena and mapping has the kernel's guard pages around it. */

#define PAGE 4096UL
#define ARENA 8UL
#define USED 0x776f6c66757365UL
#define FREE 0x776f6c66667265UL
#define MAPPED 0x776f6c666d6170UL

struct header {
    u64 size;  /* bytes after the header */
    u64 magic;
};

#define ARENAS 64
static struct header *arenas[ARENAS];

static struct header *next_block(struct header *h) {
    return (struct header *)((u8 *)(h + 1) + h->size);
}

static void *from_arena(struct header *a, size_t size) {
    struct header *end = (struct header *)((u8 *)a + ARENA * PAGE);
    for (struct header *h = a; h < end; h = next_block(h)) {
        if (h->magic != FREE) continue;
        /* Merge free neighbours first. */
        while (next_block(h) < end && next_block(h)->magic == FREE)
            h->size += sizeof(struct header) + next_block(h)->size;
        if (h->size < size) continue;
        if (h->size >= size + 2 * sizeof(struct header)) {
            struct header *rest = (struct header *)((u8 *)(h + 1) + size);
            rest->size = h->size - size - sizeof(struct header);
            rest->magic = FREE;
            h->size = size;
        }
        h->magic = USED;
        return h + 1;
    }
    return 0;
}

void *malloc(size_t size) {
    if (size == 0) return 0;
    size = (size + 15) & ~15UL;
    if (size <= ARENA * PAGE / 2) {
        for (int i = 0; i < ARENAS; i++) {
            if (!arenas[i]) {
                i64 at = wolf_map(ARENA, PROT_READ | PROT_WRITE);
                if (at < 0) break;
                arenas[i] = (struct header *)at;
                arenas[i]->size = ARENA * PAGE - sizeof(struct header);
                arenas[i]->magic = FREE;
            }
            void *p = from_arena(arenas[i], size);
            if (p) return p;
        }
    }
    if (size > 4096 * PAGE - sizeof(struct header)) return 0; /* one MEM_MAP's most */
    u64 pages = (size + sizeof(struct header) + PAGE - 1) / PAGE;
    i64 at = wolf_map(pages, PROT_READ | PROT_WRITE);
    if (at < 0) return 0;
    struct header *h = (struct header *)at;
    h->size = pages * PAGE - sizeof(struct header);
    h->magic = MAPPED;
    return h + 1;
}

void *calloc(size_t count, size_t size) {
    if (size && count > (size_t)-1 / size) return 0;
    void *p = malloc(count * size);
    if (p) memset(p, 0, count * size);
    return p;
}

void free(void *p) {
    if (!p) return;
    struct header *h = (struct header *)p - 1;
    if (h->magic == USED) {
        h->magic = FREE;
    } else if (h->magic == MAPPED && ((u64)h & (PAGE - 1)) == 0) {
        h->magic = 0;
        wolf_unmap(h, (h->size + sizeof(struct header)) / PAGE);
    }
}

void *realloc(void *p, size_t size) {
    if (!p) return malloc(size);
    if (!size) {
        free(p);
        return 0;
    }
    struct header *h = (struct header *)p - 1;
    if (h->magic != USED && h->magic != MAPPED) return 0;
    if (size <= h->size) return p;
    void *q = malloc(size);
    if (!q) return 0;
    memcpy(q, p, h->size);
    free(p);
    return q;
}

/* ---- other programs ---- */

i64 wolf_spawn(int argc, const char *const *argv) {
    char command[192];
    size_t at = 0;
    for (int i = 0; i < argc; i++) {
        size_t n = strlen(argv[i]) + 1;
        if (n > sizeof command - at) return -EINVAL;
        memcpy(command + at, argv[i], n);
        at += n;
    }
    return wolf_call(SYS_SPAWN, (u64)command, at, 0);
}

/* ---- folders ---- */

i64 wolf_remove(const char *name) { return wolf_call(SYS_REMOVE, (u64)name, strlen(name), 0); }
i64 wolf_make_folder(const char *name) { return wolf_call(SYS_MAKE_FOLDER, (u64)name, strlen(name), 0); }
i64 wolf_dated_file_info(const char *path, struct wolf_dated_info *out) { return wolf_call(SYS_FILE_INFO, (u64)path, strlen(path) | 1 << 16, (u64)out); }
i64 wolf_file_info(const char *path, struct wolf_info *out) { return wolf_call(SYS_FILE_INFO, (u64)path, strlen(path), (u64)out); }

i64 wolf_rename(const char *from, const char *to) {
    size_t a = strlen(from), b = strlen(to);
    if (a > 0xffff || b > 0xffff) return -EINVAL;
    return wolf_call(SYS_RENAME, (u64)from, a | (u64)b << 16, (u64)to);
}

i64 wolf_each_entry(const char *path, void (*each)(const char *, int, void *), void *ctx) {
    char buf[1024];
    char name[256];
    i64 count = 0;
    for (;;) {
        i64 n = wolf_list_wide(path, strlen(path), (u64)count, buf);
        if (n < 0) return n;
        if (n == 0) return count;
        i64 start = 0;
        for (i64 i = 0; i < n; i++) {
            if (buf[i] != '\n') continue;
            i64 len = i - start;
            int folder = len > 0 && buf[i - 1] == '/';
            if (folder) len--;
            if (len > 255) len = 255;
            memcpy(name, buf + start, (size_t)len);
            name[len] = 0;
            each(name, folder, ctx);
            count++;
            start = i + 1;
        }
    }
}

/* ---- WolfGFX lists ---- */

static void bytes(struct gfx_list *l, const void *p, u32 n) {
    if (l->len + n > sizeof l->bytes) return;
    memcpy(l->bytes + l->len, p, n);
    l->len += n;
}
static void op(struct gfx_list *l, u8 code) { bytes(l, &code, 1); }
static void s16(struct gfx_list *l, int v) {
    i16 x = (i16)v;
    bytes(l, &x, 2);
}
static void c32(struct gfx_list *l, u32 v) { bytes(l, &v, 4); }

void gfx_reset(struct gfx_list *l) { l->len = 0; }
void gfx_clear(struct gfx_list *l, u32 colour) { op(l, 1), c32(l, colour); }
void gfx_rect(struct gfx_list *l, int x, int y, int w, int h, u32 colour) {
    op(l, 2), s16(l, x), s16(l, y), s16(l, w), s16(l, h), c32(l, colour);
}
void gfx_line(struct gfx_list *l, int x0, int y0, int x1, int y1, u32 colour) {
    op(l, 3), s16(l, x0), s16(l, y0), s16(l, x1), s16(l, y1), c32(l, colour);
}
void gfx_text(struct gfx_list *l, int x, int y, u32 colour, int scale, const char *text) {
    u32 n = (u32)strlen(text);
    if (n > 255) n = 255;
    if (l->len + 11 + n > sizeof l->bytes) return;
    op(l, 4), s16(l, x), s16(l, y), c32(l, colour);
    u8 meta[2] = { (u8)scale, (u8)n };
    bytes(l, meta, 2);
    bytes(l, text, n);
}
void gfx_clip(struct gfx_list *l, int x, int y, int w, int h) {
    op(l, 6), s16(l, x), s16(l, y), s16(l, w), s16(l, h);
}
static int room(const struct gfx_list *l, u32 n) { return l->len + n <= sizeof l->bytes; }
void gfx_depth(struct gfx_list *l, int on) {
    if (room(l, 2)) op(l, 7), op(l, on ? 1 : 0);
}
void gfx_triangle(struct gfx_list *l, int model, const struct gfx_vertex v[3]) {
    if (!room(l, 37)) return;
    op(l, model ? 13 : 8);
    for (int i = 0; i < 3; i++) {
        s16(l, v[i].x), s16(l, v[i].y), s16(l, v[i].z), c32(l, v[i].colour);
        op(l, v[i].u), op(l, v[i].v);
    }
}
void gfx_texture(struct gfx_list *l, int slot, int w, int h, const u32 *colours) {
    u32 n = (u32)(w * h);
    if (w < 1 || h < 1 || w > 16 || h > 16 || !room(l, 4 + 4 * n)) return;
    op(l, 9), op(l, (u8)slot), op(l, (u8)w), op(l, (u8)h);
    bytes(l, colours, 4 * n);
}
void gfx_shader(struct gfx_list *l, const u8 *program, u32 instructions) {
    if (instructions > 64 || !room(l, 2 + 4 * instructions)) return;
    op(l, 10), op(l, (u8)instructions);
    bytes(l, program, 4 * instructions);
}
void gfx_matrix(struct gfx_list *l, const i32 m[12]) {
    if (!room(l, 49)) return;
    op(l, 11);
    bytes(l, m, 48);
}
void gfx_view(struct gfx_list *l, int cx, int cy, int focal) {
    if (room(l, 7)) op(l, 12), s16(l, cx), s16(l, cy), s16(l, focal);
}
void gfx_raster(struct gfx_list *l, int flags) {
    if (room(l, 2)) op(l, 14), op(l, (u8)flags);
}
static void image_part(struct gfx_list *l, int code, i64 image, int sx, int sy, int w, int h, int x, int y) {
    u32 id = (u32)image;
    op(l, (u8)code);
    bytes(l, &id, 4);
    s16(l, sx), s16(l, sy), s16(l, w), s16(l, h), s16(l, x), s16(l, y);
}
void gfx_image(struct gfx_list *l, i64 image, int sx, int sy, int w, int h, int x, int y) {
    if (room(l, 17)) image_part(l, 15, image, sx, sy, w, h, x, y);
}
void gfx_stretch(struct gfx_list *l, i64 image, int sx, int sy, int w, int h, int x, int y, int dw, int dh) {
    if (!room(l, 21)) return;
    image_part(l, 16, image, sx, sy, w, h, x, y);
    s16(l, dw), s16(l, dh);
}

/* WolfAudio (ADR-0425). */
static i64 audio_all(i64 (*move)(i64, char *, size_t), i64 handle, char *pcm, size_t bytes) {
    while (bytes) {
        i64 n = move(handle, pcm, bytes < 1024 ? bytes : 1024);
        if (n == -EAGAIN) {
            wolf_sleep(1);
        } else if (n <= 0) {
            return n ? n : -EIO;
        } else {
            pcm += n;
            bytes -= (size_t)n;
        }
    }
    return 0;
}
static i64 audio_write(i64 handle, char *pcm, size_t n) { return wolf_audio_write(handle, pcm, n); }
static i64 audio_read(i64 handle, char *pcm, size_t n) { return wolf_audio_read(handle, pcm, n); }
i64 wolf_audio_play(i64 handle, const void *pcm, size_t bytes) { return audio_all(audio_write, handle, (char *)pcm, bytes); }
i64 wolf_audio_record(i64 handle, void *pcm, size_t bytes) { return audio_all(audio_read, handle, pcm, bytes); }
i64 wolf_audio_drain(i64 handle) {
    i64 queued;
    while ((queued = wolf_audio_queued(handle)) > 0) wolf_sleep(1);
    return queued;
}

/* The desktop's clipboard (ADR-0553). */
i64 wolf_clip_copy(i64 win, const char *text, size_t length) {
    size_t at = 0;
    if (length > 32768) return -EINVAL;
    do {
        size_t part = length - at < 4096 ? length - at : 4096;
        i64 given = wolf_call(SYS_CLIP_SET, (u64)win, (u64)(text + at), (u64)at << 32 | part);
        if (given < 0) return given;
        at += part;
    } while (at < length);
    return 0;
}
i64 wolf_clip_paste(i64 win, char *to, size_t room) {
    size_t at = 0;
    if (!room) return -EINVAL;
    while (at + 1 < room) {
        size_t part = room - 1 - at < 4096 ? room - 1 - at : 4096;
        i64 got = wolf_call(SYS_CLIP_GET, (u64)win, (u64)(to + at), (u64)at << 32 | part);
        if (got < 0) return got;
        if (!got) break;
        at += (size_t)got;
    }
    /* Not the first bytes of a letter whose end did not fit. */
    if (at + 1 == room) {
        size_t start = at;
        while (start && ((unsigned char)to[start - 1] & 0xc0) == 0x80) start--;
        if (start && (unsigned char)to[start - 1] >= 0xc0) {
            unsigned char first = (unsigned char)to[start - 1];
            if (at - start + 1 < (first >= 0xf0 ? 4u : first >= 0xe0 ? 3u : 2u)) at = start - 1;
        }
    }
    to[at] = 0;
    return (i64)at;
}

/* What the person allows (ADR-0536). */
i64 wolf_ask(u64 kind, const char *name) { return wolf_call(SYS_ASK, kind, (u64)name, strlen(name)); }
i64 wolf_ask_wait(u64 kind, const char *name, u64 ticks) {
    u64 start = wolf_ticks();
    i64 answer;
    while ((answer = wolf_ask(kind, name)) == -EAGAIN && wolf_ticks() - start <= ticks) wolf_sleep(10);
    return answer;
}

/* Network (ADR-0431). */
i64 wolf_net_ask(const char *program, u64 ticks) {
    if (wolf_net_status() & NET_ALLOWED) return 0;
    printf("%s: answer the question, or type net allow %d\n", program, (int)wolf_getpid());
    return wolf_ask_wait(ASK_NETWORK, "", ticks) ? -EACCES : 0;
}
i64 wolf_net_open(const char *host, u32 port) {
    i64 net = wolf_net_connect(host, strlen(host), port);
    if (net < 0) return net;
    i64 state;
    while ((state = wolf_net_state(net)) == NET_CONNECTING) wolf_sleep(1);
    if (state < 0) {
        wolf_net_close(net);
        return state;
    }
    return net;
}
i64 wolf_net_write(i64 net, const void *buf, size_t n) {
    const char *at = buf;
    while (n) {
        i64 sent = wolf_net_send(net, at, n < 1024 ? n : 1024);
        if (sent == -EAGAIN) {
            wolf_sleep(1);
        } else if (sent <= 0) {
            return sent ? sent : -EIO;
        } else {
            at += sent;
            n -= (size_t)sent;
        }
    }
    return 0;
}
i64 wolf_net_read(i64 net, void *buf, size_t n) {
    i64 got;
    while ((got = wolf_net_receive(net, buf, n < 1024 ? n : 1024)) == -EAGAIN) wolf_sleep(1);
    return got;
}
const char *wolf_net_error(i64 error) {
    switch (error) {
    case -ENOENT: return "no such host";
    case -EACCES: return "not allowed";
    case -EBUSY: return "too many connections, or the port is taken";
    case -ENODEV: return "no network device";
    case -ENETDOWN: return "offline";
    case -ENETUNREACH: return "host unreachable";
    case -ECONNRESET: return "connection refused or reset";
    case -ETIMEDOUT: return "no answer in time";
    default: return "failed";
    }
}

int wolf_date_at(i64 seconds, struct wolf_date *out) {
    if (seconds < 0 || seconds >= 253402300800) return -EINVAL;
    u64 days = (u64)seconds / 86400, rest = (u64)seconds % 86400;
    /* Years counted from March end with the leap day. Day 0 is 0000-03-01;
     * 400 years are 146097 days. */
    u64 z = days + 719468, era = z / 146097, doe = z % 146097;
    u64 yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    u64 doy = doe - (365 * yoe + yoe / 4 - yoe / 100), m = (5 * doy + 2) / 153;
    out->day = (int)(doy - (153 * m + 2) / 5) + 1;
    out->month = (int)(m < 10 ? m + 3 : m - 9);
    out->year = (int)(yoe + era * 400) + (out->month <= 2);
    out->hour = (int)(rest / 3600);
    out->minute = (int)(rest / 60 % 60);
    out->second = (int)(rest % 60);
    out->weekday = (int)((days + 3) % 7);
    return 0;
}

/* What a window is made of (ADR-0460); the list's form is in the SDK's
 * README. */
static unsigned char *part_of(const struct wolf_access *a, int n) {
    return n >= 0 && n < a->count ? (unsigned char *)a->bytes + 4 + 16 * n : 0;
}

static void two(unsigned char *at, int value) {
    at[0] = (unsigned char)value;
    at[1] = (unsigned char)(value >> 8);
}

static int within(int value, int least, int most) { return value < least ? least : value > most ? most : value; }

/* The bytes of the beginning of text that fit in 255, whole characters. */
static int beginning(const char *text) {
    size_t n = strlen(text);
    if (n > 255) {
        n = 255;
        while (n && ((unsigned char)text[n] & 0xc0) == 0x80) n--;
    }
    return (int)n;
}

void wolf_access_reset(struct wolf_access *a) { a->count = a->text = 0; }

int wolf_access_add(struct wolf_access *a, enum wolf_role role, int state, int parent, const char *name, const char *value,
                    int x, int y, int w, int h) {
    int names = beginning(name), values = role == ROLE_PASSWORD ? 0 : beginning(value);
    if (a->count == ACCESS_PARTS || a->text + names + values > ACCESS_BYTES - ACCESS_TEXTS) return -1;
    unsigned char *part = a->bytes + 4 + 16 * a->count;
    part[0] = (unsigned char)role;
    part[1] = (unsigned char)(state & (PART_CHECKED | PART_DISABLED | PART_SELECTED | PART_LIVE));
    part[2] = parent >= 0 && parent < a->count ? (unsigned char)parent : ACCESS_NONE;
    part[3] = (unsigned char)names;
    part[4] = (unsigned char)values;
    part[5] = 0;
    two(part + 6, within(x, -32768, 32767));
    two(part + 8, within(y, -32768, 32767));
    two(part + 10, within(w, 0, 65535));
    two(part + 12, within(h, 0, 65535));
    two(part + 14, values);
    memcpy(a->bytes + ACCESS_TEXTS + a->text, name, (size_t)names);
    memcpy(a->bytes + ACCESS_TEXTS + a->text + names, value, (size_t)values);
    a->text += names + values;
    return a->count++;
}

void wolf_access_cursor(struct wolf_access *a, int n, int at) {
    unsigned char *part = part_of(a, n);
    if (part && at >= 0 && at <= part[4]) two(part + 14, at);
}

static int takes_focus(const struct wolf_access *a, int n) {
    const unsigned char *part = part_of(a, n);
    return part && !(part[1] & PART_DISABLED) &&
           (part[0] == ROLE_BUTTON || part[0] == ROLE_EDIT || part[0] == ROLE_PASSWORD || part[0] == ROLE_CHECK ||
            part[0] == ROLE_ITEM || part[0] == ROLE_SLIDER);
}

i64 wolf_access_send(i64 win, struct wolf_access *a) {
    unsigned char *list = a->bytes;
    int parts = 4 + 16 * a->count;
    /* The texts go right behind the parts there are, and back again. */
    memmove(list + parts, list + ACCESS_TEXTS, (size_t)a->text);
    list[0] = (unsigned char)a->count;
    list[1] = takes_focus(a, a->focus) ? (unsigned char)a->focus : ACCESS_NONE;
    list[2] = list[3] = 0;
    i64 done = wolf_call(SYS_WIN_ACCESS, (u64)win, (u64)list, (u64)(parts + a->text));
    memmove(list + ACCESS_TEXTS, list + parts, (size_t)a->text);
    return done;
}

static void place_of(const struct wolf_access *a, int n, int *x, int *y, int *w, int *h) {
    const unsigned char *part = part_of(a, n);
    *x = (short)(part[6] | part[7] << 8);
    *y = (short)(part[8] | part[9] << 8);
    *w = part[10] | part[11] << 8;
    *h = part[12] | part[13] << 8;
}

int wolf_access_at(const struct wolf_access *a, int x, int y) {
    for (int n = a->count - 1; n >= 0; n--) {
        int left, top, w, h;
        place_of(a, n, &left, &top, &w, &h);
        if (takes_focus(a, n) && x >= left && x < left + w && y >= top && y < top + h) return n;
    }
    return -1;
}

static int far(int value) { return value < 0 ? -value : value; }

/* The nearest part in a direction; one straight ahead before others. */
static int beside(const struct wolf_access *a, int dx, int dy) {
    int x, y, w, h, best = -1, least = 0;
    if (!part_of(a, a->focus)) return -1;
    place_of(a, a->focus, &x, &y, &w, &h);
    int mx = 2 * x + w, my = 2 * y + h;
    for (int n = 0; n < a->count; n++) {
        if (n == a->focus || !takes_focus(a, n)) continue;
        place_of(a, n, &x, &y, &w, &h);
        int tx = 2 * x + w - mx, ty = 2 * y + h - my;
        int ahead = tx * dx + ty * dy, aside = far(tx * dy) + far(ty * dx);
        if (ahead > 0 && aside <= 4 * ahead && (best < 0 || ahead + 3 * aside < least)) {
            best = n;
            least = ahead + 3 * aside;
        }
    }
    return best;
}

int wolf_access_key(struct wolf_access *a, u32 usage, int down) {
    unsigned char held = usage == 0xe1 ? 1 : usage == 0xe5 ? 2 : 0;
    if (held) {
        a->shift = down ? a->shift | held : (unsigned char)(a->shift & ~held);
        return ACCESS_NOTHING;
    }
    if (!down || !a->count) return ACCESS_NOTHING;
    const unsigned char *part = part_of(a, a->focus);
    int writes = part && (part[0] == ROLE_EDIT || part[0] == ROLE_PASSWORD), to = -1;
    switch (usage) {
    case 0x2b: {
        int next = part ? a->focus : 0;
        for (int n = 0; n < a->count && to < 0; n++) {
            next = (next + (a->shift ? a->count - 1 : 1)) % a->count;
            if (takes_focus(a, next)) to = next;
        }
        break;
    }
    case 0x4f: to = writes ? -1 : beside(a, 1, 0); break;
    case 0x50: to = writes ? -1 : beside(a, -1, 0); break;
    case 0x51: to = beside(a, 0, 1); break;
    case 0x52: to = beside(a, 0, -1); break;
    case 0x28: case 0x58: case 0x2c:
        return !writes && takes_focus(a, a->focus) ? a->focus : ACCESS_NOTHING;
    default: break;
    }
    if (to < 0 || to == a->focus) return ACCESS_NOTHING;
    a->focus = to;
    return ACCESS_MOVED;
}

/* The accents (ADR-0629), in the dark theme and in the light one. */
static const u32 accents[6][2] = {
    { 0xfff5a742, 0xff965200 }, { 0xff6fb4ff, 0xff1f5fb8 }, { 0xff57cf98, 0xff117048 },
    { 0xffb59cff, 0xff6544c2 }, { 0xffff8aa8, 0xffb32a57 }, { 0xffa9b8cc, 0xff4a5a70 },
};

struct wolf_look wolf_look(const struct wolf_event *event) {
    struct wolf_look look = {
        THEME_DARK, 0, 100,
        0xff181f2c, 0xff10151f, 0xff242d3e, 0xff344056, 0xfff5a742, 0xffebf0f7, 0xffa9b5c8, 0xff121722, LANGUAGE_ENGLISH,
    };
    if (!event || event->kind != EV_LOOK) return look;
    if ((event->code & 3) == THEME_LIGHT) {
        look = (struct wolf_look){
            THEME_LIGHT, 0, 100,
            0xfff8fafc, 0xffeef2f7, 0xffe6ebf2, 0xffcfd9e6, 0xff965200, 0xff171f2c, 0xff4b576a, 0xffffffff, LANGUAGE_ENGLISH,
        };
    } else if ((event->code & 3) == THEME_STRONG) {
        look = (struct wolf_look){
            THEME_STRONG, 0, 100,
            0xff000000, 0xff000000, 0xff000000, 0xff000000, 0xffffff00, 0xffffffff, 0xffffffff, 0xff000000, LANGUAGE_ENGLISH,
        };
    }
    if (look.theme != THEME_STRONG && (event->code >> 7 & 7) < 6)
        look.accent = accents[event->code >> 7 & 7][look.theme == THEME_LIGHT];
    if ((event->code >> 3 & 15) == LANGUAGE_TURKISH) look.language = LANGUAGE_TURKISH;
    look.still = (event->code & 4) != 0;
    if (event->x > 0) look.text = event->x;
    return look;
}
