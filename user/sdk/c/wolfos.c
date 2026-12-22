/* The WolfOS C runtime's few functions (ADR-0353). */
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

/* Each block is its own mapping: a header page-aligned at its start says
 * how many pages it has, so free hands them all back. Simple, and every
 * block keeps the kernel's guard pages around it. */
struct block {
    u64 pages;
    u64 magic;
};
#define PAGE 4096UL
#define MAGIC 0x776f6c666d656dUL

void *malloc(size_t size) {
    if (size == 0 || size > 32 * PAGE - sizeof(struct block)) return 0;
    u64 pages = (size + sizeof(struct block) + PAGE - 1) / PAGE;
    i64 at = wolf_map(pages, PROT_READ | PROT_WRITE);
    if (at < 0) return 0;
    struct block *b = (struct block *)at;
    b->pages = pages;
    b->magic = MAGIC;
    return b + 1;
}

void free(void *p) {
    if (!p) return;
    struct block *b = (struct block *)p - 1;
    if (((u64)b & (PAGE - 1)) != 0 || b->magic != MAGIC) return;
    b->magic = 0;
    wolf_unmap(b, b->pages);
}
