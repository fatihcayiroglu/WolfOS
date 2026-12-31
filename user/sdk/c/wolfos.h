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
typedef short i16;
typedef int i32;
typedef unsigned int u32;
typedef unsigned long u64;
typedef long i64;
typedef unsigned long size_t;

enum {
    SYS_PUTC = 4, SYS_OPEN = 6, SYS_READ = 7, SYS_CLOSE = 8, SYS_EXIT_STATUS = 9,
    SYS_YIELD = 20, SYS_GETPID = 21, SYS_TICKS = 22, SYS_SLEEP = 23,
    SYS_CREATE = 24, SYS_WRITE = 25, SYS_SEEK = 26, SYS_LIST = 27,
    SYS_WIN_CREATE = 30, SYS_WIN_DRAW = 31, SYS_WIN_EVENT = 32, SYS_WIN_DESTROY = 33, SYS_WIN_NOTICE = 37,
    SYS_IMAGE_CREATE = 34, SYS_IMAGE_WRITE = 35, SYS_IMAGE_DESTROY = 36,
    SYS_MEM_MAP = 40, SYS_MEM_UNMAP = 41, SYS_MEM_PROTECT = 42,
    SYS_SHM_CREATE = 43, SYS_SHM_GRANT = 44, SYS_SHM_ATTACH = 45, SYS_SHM_DETACH = 46,
    SYS_PORT_CREATE = 50, SYS_PORT_LOOKUP = 51, SYS_PORT_SEND = 52,
    SYS_PORT_RECEIVE = 53, SYS_PORT_CLOSE = 54,
    SYS_AFFINITY_GET = 60, SYS_AFFINITY_SET = 61, SYS_CPU = 62,
    SYS_AUDIO_STATUS = 63, SYS_AUDIO_OPEN = 64, SYS_AUDIO_WRITE = 65, SYS_AUDIO_READ = 66, SYS_AUDIO_CLOSE = 67,
    SYS_NET_STATUS = 68, SYS_NET_CONNECT = 69, SYS_NET_SEND = 70, SYS_NET_RECEIVE = 71, SYS_NET_CLOSE = 72,
    SYS_TIME = 73,
    SYS_SPAWN = 74, SYS_WAIT = 75, SYS_KILL = 76,
    SYS_TRAPS = 38, SYS_TRAP_RETURN = 39, SYS_REMOVE = 77, SYS_RENAME = 78, SYS_MAKE_FOLDER = 79, SYS_FILE_INFO = 80, SYS_SYNC = 88, SYS_WIN_ACCESS = 81,
    SYS_RANDOM = 82, SYS_WIN_TITLE = 93, SYS_WIN_SIZE = 94, SYS_FONTS = 95, SYS_ASK = 96, SYS_FS_BASE = 97,
    SYS_TERM_READ = 98, SYS_TERM_MODE = 99, SYS_TERM_WRITE = 100, SYS_CLIP_SET = 101, SYS_CLIP_GET = 102,
    SYS_MEM_LIMIT = 103, SYS_WIN_MOST = 104, SYS_VOLUME_ROOM = 105, SYS_REST = 106, SYS_PART = 107, SYS_DRAG = 108, SYS_DROPPED = 109,
    SYS_CAMERA_STATUS = 89, SYS_CAMERA_OPEN = 90, SYS_CAMERA_READ = 91, SYS_CAMERA_CLOSE = 92,
    SYS_NET_DATAGRAM = 83, SYS_NET_LISTEN = 84, SYS_NET_ACCEPT = 85, SYS_NET_SEND_TO = 86, SYS_NET_RECEIVE_FROM = 87,
};

enum {
    ENOENT = 2, EIO = 5, ENOEXEC = 8, EBADF = 9, ECHILD = 10, EAGAIN = 11, ENOMEM = 12, EACCES = 13,
    EFAULT = 14, EBUSY = 16, EEXIST = 17, ENODEV = 19, EISDIR = 21, EINVAL = 22, EMFILE = 24,
    ENETDOWN = 100, ENETUNREACH = 101, ECONNRESET = 104, ETIMEDOUT = 110,
    EFBIG = 27, ENOSPC = 28, ENOSYS = 38, ENOTEMPTY = 39,
};

enum { PROT_READ = 1, PROT_WRITE = 2 };

#ifdef WOLFOS_HOST_TEST
/* The SDK's host tests answer the calls themselves (tests/c_sdk). */
i64 wolf_call(u64 number, u64 a, u64 b, u64 c);
#else
static inline i64 wolf_call(u64 number, u64 a, u64 b, u64 c) {
    i64 result;
    __asm__ volatile("int $0x80"
                     : "=a"(result)
                     : "a"(number), "D"(a), "S"(b), "d"(c)
                     : "memory");
    return result;
}
#endif

/* Processes and time. */
__attribute__((noreturn)) void wolf_exit(int status);
static inline u64 wolf_getpid(void) { return (u64)wolf_call(SYS_GETPID, 0, 0, 0); }
static inline u64 wolf_ticks(void) { return (u64)wolf_call(SYS_TICKS, 0, 0, 0); }
static inline i64 wolf_sleep(u64 ticks) { return wolf_call(SYS_SLEEP, ticks, 0, 0); }
static inline i64 wolf_yield(void) { return wolf_call(SYS_YIELD, 0, 0, 0); }

/* CPUs (ADR-0365): the CPUs this program may run on, bit per CPU (bit 0
 * the boot processor); a new mask for itself, which must allow a CPU that
 * runs programs (-EINVAL otherwise); and the CPU it runs on now. */
static inline u64 wolf_affinity(void) { return (u64)wolf_call(SYS_AFFINITY_GET, 0, 0, 0); }
static inline i64 wolf_set_affinity(u64 mask) { return wolf_call(SYS_AFFINITY_SET, 0, mask, 0); }
static inline u64 wolf_cpu(void) { return (u64)wolf_call(SYS_CPU, 0, 0, 0); }

/* WolfAudio: fixed signed 16-bit LE stereo, 48 kHz. Byte counts
 * 4..1024, whole frames only; negative errno on refusal. */
enum { AUDIO_PCM16_STEREO_48K = 1, AUDIO_VOLUME_MASK = 127,
       AUDIO_MUTED = 256, AUDIO_OUTPUT = 512, AUDIO_INPUT = 1024, AUDIO_MIC_ALLOWED = 2048 };
static inline i64 wolf_audio_status(void) { return wolf_call(SYS_AUDIO_STATUS, 0, 0, 0); }
static inline i64 wolf_audio_open(int capture) { return wolf_call(SYS_AUDIO_OPEN, (u64)capture, AUDIO_PCM16_STEREO_48K, 0); }
static inline i64 wolf_audio_write(i64 handle, const void *buf, size_t bytes) { return wolf_call(SYS_AUDIO_WRITE, (u64)handle, (u64)buf, bytes); }
static inline i64 wolf_audio_read(i64 handle, void *buf, size_t bytes) { return wolf_call(SYS_AUDIO_READ, (u64)handle, (u64)buf, bytes); }
static inline i64 wolf_audio_close(i64 handle) { return wolf_call(SYS_AUDIO_CLOSE, (u64)handle, 0, 0); }
/* The program's own volume and AUDIO_MUTED, set by the user under the
 * master volume; the bytes waiting in a stream's queue (192 are a
 * millisecond); and how often it ran dry, or lost unread input. */
static inline i64 wolf_audio_volume(void) { return wolf_call(SYS_AUDIO_STATUS, 1, 0, 0); }
static inline i64 wolf_audio_queued(i64 handle) { return wolf_call(SYS_AUDIO_STATUS, 2, (u64)handle, 0); }
static inline i64 wolf_audio_xruns(i64 handle) { return wolf_call(SYS_AUDIO_STATUS, 3, (u64)handle, 0); }
/* Play or record `bytes` whole frames, sleeping while the queue is full
 * or empty: 0, or a negative errno. Drain waits until the queue has gone
 * to the device; closing sooner drops what is still in it. */
i64 wolf_audio_play(i64 handle, const void *pcm, size_t bytes);
i64 wolf_audio_record(i64 handle, void *pcm, size_t bytes);
i64 wolf_audio_drain(i64 handle);

/* Ask the person (ADR-0536): the desktop shows them a question in a window of
 * its own, and only they answer it. 0, -EAGAIN while there is no answer, or
 * why not. `name` is of a package to install, a file of the program's own
 * folder, or to remove; else it is "". wolf_ask_wait waits up to `ticks`. */
enum { ASK_NETWORK = 1, ASK_SERVE = 2, ASK_MICROPHONE = 3, ASK_CAMERA = 4, ASK_INSTALL = 5, ASK_REMOVE = 6 };
i64 wolf_ask(u64 kind, const char *name);
i64 wolf_ask_wait(u64 kind, const char *name, u64 ticks);

/* Network (ADR-0431): byte streams to a host's TCP port, by name or
 * address, once the user typed `net allow PID`. At most six at a time, 1024
 * bytes a call. These never wait: -EAGAIN means no data or no room now. */
enum { NET_DEVICE = 1, NET_LINK = 2, NET_ONLINE = 4, NET_ALLOWED = 8, NET_SERVE = 16, NET_SERVE_ALL = 32 };
enum { NET_CONNECTING = 0, NET_OPEN = 1, NET_FINISHED = 2 };
static inline i64 wolf_net_status(void) { return wolf_call(SYS_NET_STATUS, 0, 0, 0); }
static inline i64 wolf_net_connect(const char *host, size_t len, u32 port) { return wolf_call(SYS_NET_CONNECT, (u64)host, len, port); }
/* NET_CONNECTING, NET_OPEN, NET_FINISHED (the other side sent everything),
 * or why it failed; and the bytes not yet acknowledged. */
static inline i64 wolf_net_state(i64 net) { return wolf_call(SYS_NET_STATUS, 1, (u64)net, 0); }
static inline i64 wolf_net_unsent(i64 net) { return wolf_call(SYS_NET_STATUS, 2, (u64)net, 0); }
static inline i64 wolf_net_send(i64 net, const void *buf, size_t n) { return wolf_call(SYS_NET_SEND, (u64)net, (u64)buf, n); }
static inline i64 wolf_net_receive(i64 net, void *buf, size_t n) { return wolf_call(SYS_NET_RECEIVE, (u64)net, (u64)buf, n); }
static inline i64 wolf_net_close(i64 net) { return wolf_call(SYS_NET_CLOSE, (u64)net, 0, 0); }
/* These sleep while they have to wait. Ask the user, by name, for the
 * network and wait up to `ticks` for it: 0, or -EACCES. Open: a connected
 * handle, or a negative errno. Send all of it: 0, or a negative errno.
 * Read: 1 to 1024 bytes, 0 at the end, or a negative errno. */
i64 wolf_net_ask(const char *program, u64 ticks);
i64 wolf_net_open(const char *host, u32 port);
i64 wolf_net_write(i64 net, const void *buf, size_t n);
i64 wolf_net_read(i64 net, void *buf, size_t n);
/* A short reason for a negative errno of these calls. */
const char *wolf_net_error(i64 error);
/* Datagrams, and being called (ADR-0463), without waiting. A datagram handle
 * speaks to one host only; wolf_net_send and wolf_net_receive move one whole
 * datagram, and a buffer to receive one has room for NET_DATAGRAM bytes.
 * To be called the user must have typed `net serve PID`, for this network,
 * or `net serve PID all`. */
enum { NET_STREAM = 0, NET_DATAGRAMS = 1, NET_DATAGRAM = 1232 };
struct wolf_address { u8 family /* 4 or 6 */, zero; u16 port; u32 zeros; u8 ip[16]; };
struct wolf_letter { struct wolf_address peer; u8 data[NET_DATAGRAM]; };
static inline i64 wolf_net_datagram(const char *host, size_t len, u32 port) { return wolf_call(SYS_NET_DATAGRAM, (u64)host, len, port); }
static inline i64 wolf_net_listen(int kind, u32 port) { return wolf_call(SYS_NET_LISTEN, (u64)kind, port, 0); }
/* Who is at the other side (ADR-0519), its name's n-th address, 0 the one in
 * use: 0, -EAGAIN while the name is looked up, -ENOENT if there are not so
 * many. And this side's. */
static inline i64 wolf_net_other(i64 net, u8 n, struct wolf_address *who) { return wolf_call(SYS_NET_STATUS, 3 | (u64)n << 8, (u64)net, (u64)who); }
static inline i64 wolf_net_own(i64 net, struct wolf_address *who) { return wolf_call(SYS_NET_STATUS, 4, (u64)net, (u64)who); }
/* This side of a stream has sent everything; it still hears the other. */
static inline i64 wolf_net_finish(i64 net) { return wolf_call(SYS_NET_CLOSE, (u64)net, 1, 0); }
/* The next caller's handle, and who it is unless `who` is 0. */
static inline i64 wolf_net_accept(i64 net, struct wolf_address *who) { return wolf_call(SYS_NET_ACCEPT, (u64)net, (u64)who, 0); }
/* For a listener of datagrams: n bytes of `letter->data`; how many came. */
static inline i64 wolf_net_send_to(i64 net, const struct wolf_letter *letter, size_t n) { return wolf_call(SYS_NET_SEND_TO, (u64)net, (u64)letter, sizeof letter->peer + n); }
static inline i64 wolf_net_receive_from(i64 net, struct wolf_letter *letter) { return wolf_call(SYS_NET_RECEIVE_FROM, (u64)net, (u64)letter, sizeof *letter); }

/* Files as large as the disk has room for (ADR-0532): read anywhere, write
 * only in data/PROGRAM/. A read or write moves up to 4096 bytes and returns how
 * many (ADR-0440). Opening a large one takes as long as reading it once: it is
 * checked against its checksum first. */
static inline i64 wolf_open(const char *path, size_t len) { return wolf_call(SYS_OPEN, (u64)path, len, 0); }
static inline i64 wolf_create(const char *name, size_t len) { return wolf_call(SYS_CREATE, (u64)name, len, 0); }
static inline i64 wolf_read(i64 fd, void *buf, size_t n) { return wolf_call(SYS_READ, (u64)fd, (u64)buf, n); }
static inline i64 wolf_write(i64 fd, const void *buf, size_t n) { return wolf_call(SYS_WRITE, (u64)fd, (u64)buf, n); }
static inline i64 wolf_close(i64 fd) { return wolf_call(SYS_CLOSE, (u64)fd, 0, 0); }
enum { SEEK_SET = 0, SEEK_CUR = 1, SEEK_END = 2 };
/* A reader's new position (ADR-0354). */
static inline i64 wolf_seek(i64 fd, i64 offset, int whence) { return wolf_call(SYS_SEEK, (u64)fd, (u64)offset, (u64)whence); }
/* What is in the program's own folder, data/PROGRAM/ (ADR-0442); names are
 * relative to it and may have folders in them. Each is one transaction. */
i64 wolf_remove(const char *name);                    /* a file, or an empty folder */
i64 wolf_rename(const char *from, const char *to);    /* a file at `to` is replaced */
i64 wolf_make_folder(const char *name);
struct wolf_info {
    u64 size;                  /* 0 for a folder */
    u64 bits;                  /* INFO_FOLDER, INFO_OWN */
};
enum { INFO_FOLDER = 1, INFO_OWN = 2 };
/* About the file or folder at `path`, anywhere on the volume. */
i64 wolf_file_info(const char *path, struct wolf_info *out);
struct wolf_dated_info {
    struct wolf_info info;
    u64 date;                  /* last written, seconds since 1970; 0: not known */
};
i64 wolf_dated_file_info(const char *path, struct wolf_dated_info *out);
/* 0 once every file saved before is on the disk and stays there if the power
 * goes; closing one only makes sure that a reader finds the old or the new one.
 * -EAGAIN if that takes over `ticks` (0 to 1000, 100 a second), -EIO if the
 * disk failed, -ENODEV if files are only in memory (ADR-0482). */
static inline i64 wolf_sync(u64 ticks) { return wolf_call(SYS_SYNC, ticks, 0, 0); }
/* KiB of the volume programs write on: all, or only what is free (ADR-0563). */
static inline i64 wolf_volume_room(int only_free) { return wolf_call(SYS_VOLUME_ROOM, only_free != 0, 0, 0); }
/* A folder's entries from the `first`-th on, a line each, a folder's
 * ending in '/', whole lines into a 256-byte buffer: the bytes written.
 * "/" is the volume's root (ADR-0354). A name with no room there is -EFBIG:
 * `wolf_list_wide` takes 1024 bytes, enough for any (ADR-0564). */
static inline i64 wolf_list(const char *path, size_t len, u64 first, char *buf256) {
    return wolf_call(SYS_LIST, (u64)path, len | (first << 16), (u64)buf256);
}
static inline i64 wolf_list_wide(const char *path, size_t len, u64 first, char *buf1024) {
    return wolf_call(SYS_LIST, (u64)path, len | (first << 16) | 1ull << 32, (u64)buf1024);
}

/* Memory (ADR-0350). */
/* How many pages the program may have mapped at once (ADR-0561). */
static inline i64 wolf_map_limit(void) { return wolf_call(SYS_MEM_LIMIT, 0, 0, 0); }
static inline i64 wolf_map(u64 pages, u64 prot) { return wolf_call(SYS_MEM_MAP, pages, prot, 0); }
static inline i64 wolf_unmap(void *at, u64 pages) { return wolf_call(SYS_MEM_UNMAP, (u64)at, pages, 0); }
static inline i64 wolf_protect(void *at, u64 pages, u64 prot) { return wolf_call(SYS_MEM_PROTECT, (u64)at, pages, prot); }
/* Shared memory (ADR-0357): the owner creates a region and grants other
 * processes PROT_READ or PROT_READ | PROT_WRITE (0 takes it back); a
 * process attaches what it was granted into its own heap window. */
static inline i64 wolf_shm_create(u64 pages) { return wolf_call(SYS_SHM_CREATE, pages, 0, 0); }
static inline i64 wolf_shm_grant(i64 region, u64 pid, u64 prot) { return wolf_call(SYS_SHM_GRANT, (u64)region, pid, prot); }
static inline i64 wolf_shm_attach(i64 region, u64 prot) { return wolf_call(SYS_SHM_ATTACH, (u64)region, prot, 0); }
static inline i64 wolf_shm_detach(void *at) { return wolf_call(SYS_SHM_DETACH, (u64)at, 0, 0); }

/* Windows (ADR-0349) and message ports (ADR-0351). */
static inline i64 wolf_win_create(u32 w, u32 h, const char *title, size_t len) {
    return wolf_call(SYS_WIN_CREATE, ((u64)w << 16) | h, (u64)title, len);
}
static inline i64 wolf_win_draw(i64 win, const void *list, size_t len) { return wolf_call(SYS_WIN_DRAW, (u64)win, (u64)list, len); }
static inline i64 wolf_win_event(i64 win, void *record16, u64 timeout) { return wolf_call(SYS_WIN_EVENT, (u64)win, (u64)record16, timeout); }
/* Tell the person something under the window's title (ADR-0505), one line of
 * up to 96 bytes; -EAGAIN within five seconds of the last. */
static inline i64 wolf_win_notice(i64 win, const char *text, size_t len) { return wolf_call(SYS_WIN_NOTICE, (u64)win, (u64)text, len); }
/* Another title, of 1 to 32 bytes, or another size: the window shows what
 * it did until it is drawn again, and an EV_RESIZE says how large it became
 * (ADR-0517). */
static inline i64 wolf_win_title(i64 win, const char *title, size_t len) { return wolf_call(SYS_WIN_TITLE, (u64)win, (u64)title, len); }
static inline i64 wolf_win_size(i64 win, u32 w, u32 h) { return wolf_call(SYS_WIN_SIZE, (u64)win, ((u64)w << 16) | h, 0); }
/* Rest until something happens: input for a window or the terminal, a message, the end of a
 * program this one started, something from the network; or for `ticks`, at most 1000.
 * `known` is what the last call gave, 0 at first. Look at everything after each. */
static inline i64 wolf_rest(u64 ticks, i64 known) { return wolf_call(SYS_REST, ticks, (u64)known, 0); }
/* The largest a window can be now, width << 16 | height (ADR-0563). */
static inline i64 wolf_win_most(void) { return wolf_call(SYS_WIN_MOST, 0, 0, 0); }
/* The desktop's clipboard (ADR-0553). Copy a text after the person did something
 * in the window: 0. Paste, once they pressed Ctrl+V or Shift+Insert there: the
 * text, ended by a zero, in `room` bytes, cut at a whole letter; its length.
 * -EACCES if they did not. */
i64 wolf_clip_copy(i64 win, const char *text, size_t length);
i64 wolf_clip_paste(i64 win, char *to, size_t room);
/* Part of the TrueType collection WolfOS starts with, at most 64 KiB; with
 * nothing but zeros the size of it (ADR-0517). */
static inline i64 wolf_fonts(u64 offset, void *to, size_t len) { return wolf_call(SYS_FONTS, offset, (u64)to, len); }
static inline i64 wolf_win_destroy(i64 win) { return wolf_call(SYS_WIN_DESTROY, (u64)win, 0, 0); }

/* What a window is made of, told to the screen reader and the magnifier, and
 * the keyboard's way through it (ADR-0460). List the parts each time they
 * change and send them with wolf_access_send; draw which one the keyboard is
 * on yourself. A password's value stays in the program. */
enum wolf_role {
    ROLE_GROUP = 1, ROLE_LABEL, ROLE_BUTTON, ROLE_EDIT, ROLE_PASSWORD, ROLE_CHECK,
    ROLE_LIST, ROLE_ITEM, ROLE_MENU, ROLE_SLIDER, ROLE_HEADING, ROLE_PICTURE,
};
enum { PART_CHECKED = 1, PART_DISABLED = 2, PART_SELECTED = 4, PART_LIVE = 8 };
enum { ACCESS_PARTS = 64, ACCESS_NONE = 0xff, ACCESS_TEXTS = 4 + 16 * ACCESS_PARTS, ACCESS_BYTES = ACCESS_TEXTS + 2048 };
struct wolf_access {
    unsigned char bytes[ACCESS_BYTES];
    int count, text;
    int focus;                                   /* the part the keyboard is on */
    unsigned char shift;
};
void wolf_access_reset(struct wolf_access *a);   /* no parts; the focus stays */
/* One more part and its number, or -1 without room; state is PART_* bits,
 * parent a part added before it or -1. */
int wolf_access_add(struct wolf_access *a, enum wolf_role role, int state, int parent, const char *name, const char *value,
                    int x, int y, int w, int h);
/* Where in the value of a part the cursor is, in bytes; at its end until told. */
void wolf_access_cursor(struct wolf_access *a, int part, int at);
i64 wolf_access_send(i64 win, struct wolf_access *a);
/* A key of the window: Tab, Shift+Tab and the arrows move the focus. */
enum { ACCESS_NOTHING = -1, ACCESS_MOVED = -2 };
int wolf_access_key(struct wolf_access *a, u32 usage, int down);  /* or the part that Enter or Space pressed */
int wolf_access_at(const struct wolf_access *a, int x, int y);    /* the part a click is on, or -1 */
/* Images kept in WolfGPU (ADR-0382): up to 256x256, clear until written,
 * whole rows at a time (at most 1024 pixels a call); only the program's
 * own lists draw them, with gfx_image. */
static inline i64 wolf_image_create(u32 w, u32 h) { return wolf_call(SYS_IMAGE_CREATE, ((u64)w << 16) | h, 0, 0); }
static inline i64 wolf_image_write(i64 image, u32 y, const u32 *rows, u32 count) {
    return wolf_call(SYS_IMAGE_WRITE, (u64)image, (u64)rows, ((u64)y << 16) | count);
}
static inline i64 wolf_image_destroy(i64 image) { return wolf_call(SYS_IMAGE_DESTROY, (u64)image, 0, 0); }
static inline i64 wolf_port_create(const char *name, size_t len) { return wolf_call(SYS_PORT_CREATE, (u64)name, len, 0); }
static inline i64 wolf_port_lookup(const char *name, size_t len) { return wolf_call(SYS_PORT_LOOKUP, (u64)name, len, 0); }
static inline i64 wolf_port_send(i64 port, const void *msg, size_t len) { return wolf_call(SYS_PORT_SEND, (u64)port, (u64)msg, len); }
static inline i64 wolf_port_receive(i64 port, void *record80, u64 timeout) { return wolf_call(SYS_PORT_RECEIVE, (u64)port, (u64)record80, timeout); }
static inline i64 wolf_port_close(i64 port) { return wolf_call(SYS_PORT_CLOSE, (u64)port, 0, 0); }

/* WolfTerminal output: printable ASCII and newline. */
void wolf_putc(char c);
void wolf_puts(const char *s);
void wolf_put_u64(u64 value);

/* Memory: small blocks come from 8-page arenas mapped with MEM_MAP, large
 * ones are mappings of their own; all of it goes back when the program
 * ends. Returns 0 when memory runs out. */
void *malloc(size_t size);
void *calloc(size_t count, size_t size);
void *realloc(void *p, size_t size);
void free(void *p);

/* Strings and memory. */
void *memset(void *dst, int c, size_t n);
void *memcpy(void *dst, const void *src, size_t n);
void *memmove(void *dst, const void *src, size_t n);
int memcmp(const void *a, const void *b, size_t n);
size_t strlen(const char *s);
int strcmp(const char *a, const char *b);
int strncmp(const char *a, const char *b, size_t n);
char *strcpy(char *dst, const char *src);
char *strncpy(char *dst, const char *src, size_t n);
char *strcat(char *dst, const char *src);
char *strchr(const char *s, int c);
long atol(const char *s);
int atoi(const char *s);

/* Formatted output: %d %i %u %x %p %s %c %%, with an optional width and
 * 0 or - flag, and l for long. */
int snprintf(char *buf, size_t size, const char *format, ...);
int wolf_printf(const char *format, ...);
#define printf wolf_printf

/* Time: the desktop's clock ticks 100 times a second. */
#define WOLF_HZ 100
static inline u64 wolf_millis(void) { return wolf_ticks() * (1000 / WOLF_HZ); }
static inline i64 wolf_sleep_ms(u64 ms) { return wolf_sleep(ms / (1000 / WOLF_HZ) ? ms / (1000 / WOLF_HZ) : 1); }

/* Other programs (ADR-0439). Start a built-in program by name, or an
 * installed one as "apps/NAME.elf": its pid, or a negative errno. argv[0]
 * is the program; at most 4 at a time. */
i64 wolf_spawn(int argc, const char *const *argv);
/* Wait up to `ticks` (0 to 1000) for a child, or for any with pid 0: its
 * pid once it ended, told once, with its exit status in *status (-9 killed,
 * -1 a fault); 0 if none did; -ECHILD without such a child. */
static inline i64 wolf_wait(i64 pid, u64 ticks, int *status) {
    i64 ended = wolf_call(SYS_WAIT, (u64)pid, ticks, 0);
    if (ended <= 0) return ended;
    if (status) *status = (int)(u32)ended;
    return ended >> 32;
}
static inline i64 wolf_kill(i64 pid) { return wolf_call(SYS_KILL, (u64)pid, 0, 0); }

/* The day and time (ADR-0433): seconds since 1970 in UTC, or as clocks
 * where the user is show them; -ENODEV without a clock. The user may set
 * the zone at any time, so measure how long something took with wolf_ticks. */
static inline i64 wolf_time(void) { return wolf_call(SYS_TIME, 0, 0, 0); }
static inline i64 wolf_local_time(void) { return wolf_call(SYS_TIME, 1, 0, 0); }
/* Fill 1 to 256 bytes with random numbers fit for keys: how many, or
 * -ENODEV on a processor without a source of them. */
static inline i64 wolf_random(void *out, size_t length) { return wolf_call(SYS_RANDOM, (u64)out, length, 0); }

/* What the user types in WolfTerminal (ADR-0551), for the program it waits
 * for and those that one started; -ENOTTY for others. read: up to a line, 0 at
 * the end (Ctrl-D), -EAGAIN if nothing came in `ticks` (up to 1000), -EINTR
 * after a Ctrl-C the program said it hears of; a length of 0 only tells how
 * much there is. mode: what the mode then is, columns << 16, rows << 32 and
 * how often Ctrl-C was pressed << 48. write: up to 1024 bytes, also colours
 * and the cursor's movements; it says where the cursor then is, its column and
 * its row << 16, from 0 on. */
enum { WOLF_TERM_LINES = 1, WOLF_TERM_ECHO = 2, WOLF_TERM_NOTICE = 4, WOLF_TERM_KEY = 8, WOLF_TERM_PLAIN = 16 };
#define WOLF_TERM_KEEP (~0ull)
static inline i64 wolf_term_read(void *to, size_t length, u64 ticks) { return wolf_call(SYS_TERM_READ, (u64)to, length, ticks); }
static inline i64 wolf_term_mode(u64 mode) { return wolf_call(SYS_TERM_MODE, mode, 0, 0); }
static inline i64 wolf_term_write(const void *from, size_t length) { return wolf_call(SYS_TERM_WRITE, (u64)from, length, 0); }

/* The camera (ADR-0486), once the user typed `camera allow PID`; one program
 * at a time has it. open: its largest pictures within this size, or its
 * smallest, as width | height << 16. read: the newest picture in YUY2, 2 bytes
 * a pixel, and its number from 1; -EAGAIN while there is none after `last`. */
enum { CAMERA_PRESENT = 1, CAMERA_ALLOWED = 2, CAMERA_IN_USE = 4 };
static inline i64 wolf_camera_status(void) { return wolf_call(SYS_CAMERA_STATUS, 0, 0, 0); }
static inline i64 wolf_camera_open(u32 width, u32 height) { return wolf_call(SYS_CAMERA_OPEN, width, height, 0); }
static inline i64 wolf_camera_read(void *yuyv, size_t size, u64 last) { return wolf_call(SYS_CAMERA_READ, (u64)yuyv, size, last); }
static inline i64 wolf_camera_close(void) { return wolf_call(SYS_CAMERA_CLOSE, 0, 0, 0); }
struct wolf_date {
    int year, month, day;      /* 2026, 1 to 12, 1 to 31 */
    int hour, minute, second;
    int weekday;               /* 0 Monday to 6 Sunday */
};
/* What such seconds are on a calendar; 0, or -EINVAL if negative or past
 * the year 9999. */
int wolf_date_at(i64 seconds, struct wolf_date *out);

/* A folder's entries: calls `each` with every name and whether it is a
 * folder; the count, or a negative errno. */
i64 wolf_each_entry(const char *path, void (*each)(const char *name, int folder, void *ctx), void *ctx);

/* WolfGFX command lists (ADR-0348), built in a buffer of up to 4096 bytes. */
struct gfx_list {
    u8 bytes[4096];
    u32 len;
};
void gfx_reset(struct gfx_list *l);
void gfx_clear(struct gfx_list *l, u32 colour);
void gfx_rect(struct gfx_list *l, int x, int y, int w, int h, u32 colour);
void gfx_line(struct gfx_list *l, int x0, int y0, int x1, int y1, u32 colour);
void gfx_text(struct gfx_list *l, int x, int y, u32 colour, int scale, const char *text);
void gfx_clip(struct gfx_list *l, int x, int y, int w, int h);
static inline i64 gfx_draw(i64 win, struct gfx_list *l) { return wolf_win_draw(win, l->bytes, l->len); }
/* 3D (ADR-0359): depth testing on (buffer cleared to far) or off;
 * triangles on the window (z a depth) or in model space (through the
 * matrix, 16.16 fixed point row by row, and the view); textures in slots
 * 0 to 3 of up to 16x16; a WolfIR fragment program (n instructions of 4
 * bytes, 0 for the mixed colours). A command that does not fit the list
 * is left out whole. */
struct gfx_vertex {
    i16 x, y, z;
    u32 colour;
    u8 u, v;
};
void gfx_depth(struct gfx_list *l, int on);
void gfx_triangle(struct gfx_list *l, int model, const struct gfx_vertex v[3]);
void gfx_texture(struct gfx_list *l, int slot, int w, int h, const u32 *colours);
void gfx_shader(struct gfx_list *l, const u8 *program, u32 instructions);
void gfx_matrix(struct gfx_list *l, const i32 m[12]);
void gfx_view(struct gfx_list *l, int cx, int cy, int focal);
/* ADR-0380: how triangles are drawn from now on; 0 draws as ADR-0359.
 * CLIP cuts model-space triangles at the near plane, PERSPECTIVE mixes
 * their attributes correctly for perspective, BLEND draws triangles over
 * what is behind them with their vertices' alpha. */
#define GFX_RASTER_CLIP 1
#define GFX_RASTER_PERSPECTIVE 2
#define GFX_RASTER_BLEND 4
void gfx_raster(struct gfx_list *l, int flags);
/* ADR-0382: the w x h part at (sx, sy) of an image, drawn at (x, y). */
void gfx_image(struct gfx_list *l, i64 image, int sx, int sy, int w, int h, int x, int y);
/* ADR-0457: the same drawn over dw x dh units, larger or smaller; copied
 * pixel by pixel where it has as many pixels as the window has there. */
void gfx_stretch(struct gfx_list *l, i64 image, int sx, int sy, int w, int h, int x, int y, int dw, int dh);

/* An event record (WIN_EVENT) and its kinds. */
struct wolf_event {
    u8 kind, down;
    u16 code;
    i16 x, y;
    u8 buttons, text_len;
    char text[4];
    u8 dropped, waiting;
};
enum { EV_KEY = 1, EV_POINTER = 2, EV_BUTTON = 3, EV_CLOSE = 4, EV_RESIZE = 5, EV_FOCUS = 6, EV_SCALE = 7, EV_WHEEL = 8, EV_LOOK = 9, EV_DRAG = 10 };
/* EV_KEY and EV_FOCUS: `buttons` has the modifiers held, a bit for each as USB
 * has them, from the left Ctrl on. */
/* EV_SCALE (ADR-0457): the window has x pixels to a hundred units now, 100
 * until told. What was drawn stays; drawn again, it has the new detail. */
/* EV_WHEEL (ADR-0468): (i16)code steps, positive towards the user, at x, y. */
/* EV_DRAG (ADR-0585): what the person drags from one window to another. */
enum { DRAG_OVER = 0, DRAG_GIVEN = 1, DRAG_LEFT = 2, DRAG_ENDED = 3 }; /* code & 0xff; code >> 8: files, or of DRAG_ENDED given */
/* EV_LOOK (ADR-0505): the desktop looks as wolf_look says now. Start with
 * wolf_look(0): dark, moving, text at 100 percent. */
/* More may come: a language a program does not have is written in English. */
enum wolf_language { LANGUAGE_ENGLISH, LANGUAGE_TURKISH };
enum wolf_theme { THEME_DARK, THEME_LIGHT, THEME_STRONG };
struct wolf_look {
    enum wolf_theme theme;
    int still; /* nothing should move by itself */
    int text;  /* how large the person wants text, in percent */
    /* Colours that can be read on each other: text on ground, field, button
     * and other; dim on ground and field; on_accent on accent. */
    u32 ground, field, button, other, accent, ink, dim, on_accent;
    enum wolf_language language; /* what the desktop is written in (ADR-0533) */
};
struct wolf_look wolf_look(const struct wolf_event *event);
/* The first pixel of unit `at` in such a window. */
static inline u32 wolf_pixel(u32 at, u32 percent) { return (u32)(((u64)at * percent + 99) / 100); }

#endif
