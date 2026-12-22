/* WolfOS SDK for desktop programs in C (ADR-0353).
 *
 * The same system call ABI as wolfos.inc (ADR-0347): INT 0x80, the number
 * in EAX, arguments in RDI, RSI, RDX, the result in RAX; a result from
 * -1 to -4095 is a negative errno. No libc, no floating point: build
 * with -ffreestanding -mgeneral-regs-only and link crt0.o and wolfos.o
 * with wolfos.ld.
 */
#ifndef WOLFOS_H
#define WOLFOS_H

typedef unsigned char u8;
typedef unsigned short u16;
typedef unsigned int u32;
typedef unsigned long u64;
typedef long i64;
typedef unsigned long size_t;

enum {
    SYS_PUTC = 4, SYS_OPEN = 6, SYS_READ = 7, SYS_CLOSE = 8, SYS_EXIT_STATUS = 9,
    SYS_YIELD = 20, SYS_GETPID = 21, SYS_TICKS = 22, SYS_SLEEP = 23,
    SYS_CREATE = 24, SYS_WRITE = 25, SYS_SEEK = 26, SYS_LIST = 27,
    SYS_WIN_CREATE = 30, SYS_WIN_DRAW = 31, SYS_WIN_EVENT = 32, SYS_WIN_DESTROY = 33,
    SYS_MEM_MAP = 40, SYS_MEM_UNMAP = 41, SYS_MEM_PROTECT = 42,
    SYS_PORT_CREATE = 50, SYS_PORT_LOOKUP = 51, SYS_PORT_SEND = 52,
    SYS_PORT_RECEIVE = 53, SYS_PORT_CLOSE = 54,
};

enum {
    ENOENT = 2, EIO = 5, EBADF = 9, EAGAIN = 11, ENOMEM = 12, EACCES = 13,
    EFAULT = 14, EEXIST = 17, EISDIR = 21, EINVAL = 22, EMFILE = 24,
    EFBIG = 27, ENOSPC = 28, ENOSYS = 38,
};

enum { PROT_READ = 1, PROT_WRITE = 2 };

static inline i64 wolf_call(u64 number, u64 a, u64 b, u64 c) {
    i64 result;
    __asm__ volatile("int $0x80"
                     : "=a"(result)
                     : "a"(number), "D"(a), "S"(b), "d"(c)
                     : "memory");
    return result;
}

/* Processes and time. */
__attribute__((noreturn)) void wolf_exit(int status);
static inline u64 wolf_getpid(void) { return (u64)wolf_call(SYS_GETPID, 0, 0, 0); }
static inline u64 wolf_ticks(void) { return (u64)wolf_call(SYS_TICKS, 0, 0, 0); }
static inline i64 wolf_sleep(u64 ticks) { return wolf_call(SYS_SLEEP, ticks, 0, 0); }
static inline i64 wolf_yield(void) { return wolf_call(SYS_YIELD, 0, 0, 0); }

/* Files: read anywhere, write only in data/PROGRAM/. */
static inline i64 wolf_open(const char *path, size_t len) { return wolf_call(SYS_OPEN, (u64)path, len, 0); }
static inline i64 wolf_create(const char *name, size_t len) { return wolf_call(SYS_CREATE, (u64)name, len, 0); }
static inline i64 wolf_read(i64 fd, void *buf, size_t n) { return wolf_call(SYS_READ, (u64)fd, (u64)buf, n); }
static inline i64 wolf_write(i64 fd, const void *buf, size_t n) { return wolf_call(SYS_WRITE, (u64)fd, (u64)buf, n); }
static inline i64 wolf_close(i64 fd) { return wolf_call(SYS_CLOSE, (u64)fd, 0, 0); }
enum { SEEK_SET = 0, SEEK_CUR = 1, SEEK_END = 2 };
/* A reader's new position (ADR-0354). */
static inline i64 wolf_seek(i64 fd, i64 offset, int whence) { return wolf_call(SYS_SEEK, (u64)fd, (u64)offset, (u64)whence); }
/* A folder's entries from the `first`-th on, a line each, a folder's
 * ending in '/', whole lines into a 256-byte buffer: the bytes written.
 * "/" is the volume's root (ADR-0354). */
static inline i64 wolf_list(const char *path, size_t len, u64 first, char *buf256) {
    return wolf_call(SYS_LIST, (u64)path, len | (first << 16), (u64)buf256);
}

/* Memory (ADR-0350). */
static inline i64 wolf_map(u64 pages, u64 prot) { return wolf_call(SYS_MEM_MAP, pages, prot, 0); }
static inline i64 wolf_unmap(void *at, u64 pages) { return wolf_call(SYS_MEM_UNMAP, (u64)at, pages, 0); }
static inline i64 wolf_protect(void *at, u64 pages, u64 prot) { return wolf_call(SYS_MEM_PROTECT, (u64)at, pages, prot); }

/* Windows (ADR-0349) and message ports (ADR-0351). */
static inline i64 wolf_win_create(u32 w, u32 h, const char *title, size_t len) {
    return wolf_call(SYS_WIN_CREATE, ((u64)w << 16) | h, (u64)title, len);
}
static inline i64 wolf_win_draw(i64 win, const void *list, size_t len) { return wolf_call(SYS_WIN_DRAW, (u64)win, (u64)list, len); }
static inline i64 wolf_win_event(i64 win, void *record16, u64 timeout) { return wolf_call(SYS_WIN_EVENT, (u64)win, (u64)record16, timeout); }
static inline i64 wolf_win_destroy(i64 win) { return wolf_call(SYS_WIN_DESTROY, (u64)win, 0, 0); }
static inline i64 wolf_port_create(const char *name, size_t len) { return wolf_call(SYS_PORT_CREATE, (u64)name, len, 0); }
static inline i64 wolf_port_lookup(const char *name, size_t len) { return wolf_call(SYS_PORT_LOOKUP, (u64)name, len, 0); }
static inline i64 wolf_port_send(i64 port, const void *msg, size_t len) { return wolf_call(SYS_PORT_SEND, (u64)port, (u64)msg, len); }
static inline i64 wolf_port_receive(i64 port, void *record80, u64 timeout) { return wolf_call(SYS_PORT_RECEIVE, (u64)port, (u64)record80, timeout); }
static inline i64 wolf_port_close(i64 port) { return wolf_call(SYS_PORT_CLOSE, (u64)port, 0, 0); }

/* WolfTerminal output: printable ASCII and newline. */
void wolf_putc(char c);
void wolf_puts(const char *s);
void wolf_put_u64(u64 value);

/* A small allocator over MEM_MAP pages: blocks up to 32 pages, freed
 * whole when the program ends. Returns 0 when memory runs out. */
void *malloc(size_t size);
void free(void *p);

/* What the compiler may call by name. */
void *memset(void *dst, int c, size_t n);
void *memcpy(void *dst, const void *src, size_t n);
int memcmp(const void *a, const void *b, size_t n);
size_t strlen(const char *s);

#endif
