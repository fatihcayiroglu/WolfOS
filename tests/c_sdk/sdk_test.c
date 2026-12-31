/* Host tests for the WolfOS C runtime (ADR-0353): the allocator, strings,
 * formatted output, folder listing and WolfGFX lists, with the system
 * calls answered here: MEM_MAP from a pool of pages, LIST from a fixed
 * folder, PUTC into a buffer. */
#include "wolfos.h"

/* No system headers: the runtime's own functions stand in for libc's. */
long write(int fd, const void *buf, unsigned long n);
static void fail(const char *what, int line) {
    char buf[96];
    int n = snprintf(buf, sizeof buf, "c_sdk: FAILED line %d: %s\n", line, what);
    write(2, buf, (unsigned long)n);
    __builtin_trap();
}
#define assert(x) ((x) ? (void)0 : fail(#x, __LINE__))

static _Alignas(4096) u8 pool[8192 * 4096];
static int pages_used, maps, unmaps;
static char out[256];
static int out_len;
static u64 affinity = 0xffff;
static u8 audio_bytes[4096];
static char command[192];
static size_t command_len;
static size_t audio_len, audio_at;
static i64 audio_queued = 3;
static int audio_calls, sleeps;
static u64 named[4];
static u64 asked[2], asks;
static char asked_name[33];
static char clip[32768];
static size_t clip_len;

static u8 described[ACCESS_BYTES];
static u64 described_len;

i64 wolf_call(u64 number, u64 a, u64 b, u64 c) {
    switch (number) {
    case SYS_MEM_MAP:
        if (b != (PROT_READ | PROT_WRITE) || a == 0 || a > 4096 || pages_used + (int)a > 8192) return -ENOMEM;
        maps++;
        pages_used += (int)a;
        memset(pool + (pages_used - (int)a) * 4096, 0, a * 4096);
        return (i64)(pool + (pages_used - (int)a) * 4096);
    case SYS_SPAWN:
        memcpy(command, (const void *)a, b);
        command_len = b;
        return c ? -EINVAL : 7;
    case SYS_WAIT:
        return a == 7 ? (i64)(7UL << 32 | (u32)-9) : a == 8 ? 0 : -ECHILD;
    case SYS_MEM_UNMAP:
        unmaps++;
        return 0;
    case SYS_PUTC:
        if (out_len < (int)sizeof out - 1) out[out_len++] = (char)a;
        return 0;
    case SYS_LIST: {
        const char *all = "docs/\nhello.txt\nnotes/\n";
        assert(b >> 32 == 1); /* The wide buffer (ADR-0564). */
        u64 first = b >> 16 & 0xffff;
        const char *p = all;
        for (u64 i = 0; i < first && *p; i++) p = strchr(p, '\n') + 1;
        size_t n = strlen(p) > 12 ? (size_t)(strchr(p, '\n') - p + 1) : strlen(p);
        memcpy((char *)c, p, n);
        return (i64)n;
    }
    case SYS_AUDIO_STATUS:
        if (a == 1) return (b || c) ? -EINVAL : AUDIO_MUTED | 60;
        if (a == 2) return b == 17 && !c ? (audio_queued ? audio_queued-- : 0) : -EBADF;
        if (a == 3) return b == 17 && !c ? 9 : -EBADF;
        return (a || b || c) ? -EINVAL : AUDIO_MUTED | 35;
    case SYS_TIME:
        return (a > 1 || b || c) ? -EINVAL : 4107542400 - (i64)a;
    case SYS_SLEEP:
        sleeps++;
        return a == 1 ? 0 : -EINVAL;
    case SYS_AUDIO_OPEN:
        return (b != AUDIO_PCM16_STEREO_48K || c || a > 1) ? -EINVAL : a ? -EACCES : -ENODEV;
    case SYS_AUDIO_WRITE:
        /* Stream 19 is full every other time and takes half at most. */
        if (a == 19) {
            if (c == 0 || c > 1024 || c % 4) return -EINVAL;
            if (audio_calls++ % 2 == 0) return -EAGAIN;
            if (c > 512) c = 512;
            memcpy(audio_bytes + audio_len, (const void *)b, c);
            audio_len += c;
            return (i64)c;
        }
        return a == 17 && b && c == 4 ? 4 : -EINVAL;
    case SYS_AUDIO_READ:
        if (a == 19) {
            if (c == 0 || c > 1024 || c % 4) return -EINVAL;
            if (audio_calls++ % 2 == 0) return -EAGAIN;
            if (c > 700) c = 700;
            memcpy((void *)b, audio_bytes + audio_at, c);
            audio_at += c;
            return (i64)c;
        }
        if (a == 20) return 0;
        if (a != 18 || !b || c != 4) return -EINVAL;
        memcpy((void *)b, "PCM!", 4);
        return 4;
    case SYS_AUDIO_CLOSE:
        return (a != 17 || b || c) ? -EBADF : 0;
    case SYS_AFFINITY_GET:
    case SYS_CPU:
        return (a || b || c) ? -EINVAL : (number == SYS_CPU ? 3 : (i64)affinity);
    case SYS_AFFINITY_SET:
        if (a != 0 || c != 0) return -EACCES;
        if (b == 0) return -EINVAL;
        affinity = b;
        return 0;
    case SYS_REMOVE:
    case SYS_RENAME:
    case SYS_MAKE_FOLDER:
        named[0] = number, named[1] = a, named[2] = b, named[3] = c;
        return 0;
    case SYS_FILE_INFO:
        if (b != 9 || memcmp((const char *)a, "docs/a.md", 9)) return -ENOENT;
        *(struct wolf_info *)c = (struct wolf_info){ 1234, INFO_OWN };
        return 0;
    case SYS_WIN_ACCESS:
        assert(a == 7 && c <= sizeof described);
        memcpy(described, (const void *)b, c);
        described_len = c;
        return 0;
    case SYS_CLIP_SET:
        if ((c >> 32) != clip_len && c >> 32) return -EINVAL;
        assert(a == 7 && (c & 0xffffffff) <= 4096);
        clip_len = c >> 32;
        memcpy(clip + clip_len, (const void *)b, c & 0xffffffff);
        return (i64)(clip_len += c & 0xffffffff);
    case SYS_CLIP_GET: {
        size_t at = c >> 32, room = c & 0xffffffff;
        if (a != 7) return -EACCES;
        assert(room && room <= 4096 && at <= clip_len);
        if (room > clip_len - at) room = clip_len - at;
        memcpy((void *)b, clip + at, room);
        return (i64)room;
    }
    case SYS_ASK:
        /* The third answer is the last. */
        asked[0] = a, asked[1] = c;
        memcpy(asked_name, (const void *)b, c);
        return ++asks < 3 ? -EAGAIN : a == ASK_REMOVE ? -EACCES : 0;
    default:
        return -ENOSYS;
    }
}

/* The clipboard's text goes in parts and ends at a whole letter (ADR-0553). */
static void the_clipboard_goes_in_parts(void) {
    static char text[32769], back[32769];
    for (size_t n = 0; n < sizeof text; n++) text[n] = (char)('a' + n % 23);
    assert(wolf_clip_copy(7, text, 32769) == -EINVAL && clip_len == 0);
    assert(wolf_clip_copy(7, text, 32768) == 0 && clip_len == 32768);
    assert(wolf_clip_paste(7, back, sizeof back) == 32768 && !memcmp(text, back, 32768) && !back[32768]);
    assert(wolf_clip_paste(8, back, sizeof back) == -EACCES && wolf_clip_paste(7, back, 0) == -EINVAL);
    assert(wolf_clip_copy(7, "a\xc3\xbc\xe2\x82\xac", 6) == 0);
    const i64 whole[] = { 0, 1, 1, 3, 3, 3, 6, 6 };
    for (size_t room = 1; room <= 8; room++) {
        assert(wolf_clip_paste(7, back, room) == whole[room - 1] && !back[whole[room - 1]]);
    }
    assert(wolf_clip_copy(7, "", 0) == 0 && wolf_clip_paste(7, back, 9) == 0 && !*back);
}

/* A question waits for its answer and gives it on (ADR-0536). */
static void a_question_waits_for_the_person(void) {
    assert(wolf_ask(ASK_INSTALL, "plot.wpkg") == -EAGAIN);
    assert(asked[0] == ASK_INSTALL && asked[1] == 9 && !strcmp(asked_name, "plot.wpkg"));
    assert(wolf_ask_wait(ASK_INSTALL, "plot.wpkg", 1) == 0 && asks == 3);
    asks = 0;
    assert(wolf_ask_wait(ASK_REMOVE, "plot", 1) == -EACCES && asks == 3 && asked[1] == 4);
    asks = 0;
    assert(wolf_ask_wait(ASK_NETWORK, "", 1) == 0 && asked[1] == 0);
    sleeps = 0;
}

/* The parts of a window and the keyboard's way through them (ADR-0460): the
 * same window as in the tests of user/sdk/rust/access.rs. */
static void a_window_is_described(void) {
    static struct wolf_access a;
    static const char *const names[] = { "a", "b", "c", "d", "e", "f", "g", "h" };
    static const int order[] = { 1, 2, 3, 4, 5, 7, 8, 0 };
    static const int ways[][2] = { { 0x4f, 2 }, { 0x51, 5 }, { 0x4f, 7 }, { 0x4f, 8 }, { 0x4f, 8 }, { 0x52, 4 }, { 0x50, 3 }, { 0x52, 0 }, { 0x4f, 0 }, { 0x51, 3 } };
    wolf_access_reset(&a);
    assert(wolf_access_add(&a, ROLE_EDIT, 0, -1, "Sum", "1+2", 0, 0, 200, 40) == 0);
    for (int n = 0; n < 8; n++)
        assert(wolf_access_add(&a, ROLE_BUTTON, n == 5 ? PART_DISABLED : 0, -1, names[n], "", n % 4 * 50, 50 + n / 4 * 50, 40, 40) == n + 1);
    for (int n = 0; n < 8; n++) {
        assert(wolf_access_key(&a, 0x2b, 1) == ACCESS_MOVED && wolf_access_key(&a, 0x2b, 0) == ACCESS_NOTHING);
        assert(a.focus == order[n]);
    }
    wolf_access_key(&a, 0xe5, 1);
    wolf_access_key(&a, 0x2b, 1);
    assert(a.focus == 8);
    wolf_access_key(&a, 0xe5, 0);
    a.focus = 1;
    for (int n = 0; n < 10; n++) {
        wolf_access_key(&a, (u32)ways[n][0], 1);
        assert(a.focus == ways[n][1]);
    }
    assert(wolf_access_key(&a, 0x28, 1) == 3 && wolf_access_key(&a, 0x2c, 1) == 3 && wolf_access_key(&a, 0x04, 1) == ACCESS_NOTHING);
    assert(wolf_access_at(&a, 55, 60) == 2 && wolf_access_at(&a, 45, 60) == -1 && wolf_access_at(&a, 60, 110) == -1);
    a.focus = 0;
    assert(wolf_access_key(&a, 0x28, 1) == ACCESS_NOTHING);
    /* Byte by byte, a password without what was typed into it. */
    wolf_access_reset(&a);
    wolf_access_add(&a, ROLE_EDIT, PART_LIVE, -1, "Ad", "Ay", -2, 300, 5, 6);
    wolf_access_add(&a, ROLE_PASSWORD, 0, 0, "P", "1234", 0, 0, 1, 1);
    wolf_access_cursor(&a, 0, 1);
    a.focus = 1;
    static const u8 list[] = { 2, 1, 0, 0, 4, 8, 0xff, 2, 2, 0, 0xfe, 0xff, 0x2c, 1, 5, 0, 6, 0, 1, 0,
                               5, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 0, 0, 'A', 'd', 'A', 'y', 'P' };
    for (int n = 0; n < 2; n++) {
        described_len = 0;
        assert(wolf_access_send(7, &a) == 0 && described_len == sizeof list && !memcmp(described, list, sizeof list));
    }
    /* No room: left out whole. Text is cut between characters. */
    char text[301];
    for (int n = 0; n < 300; n += 2) text[n] = (char)0xc5, text[n + 1] = (char)0x9f;
    text[300] = 0;
    wolf_access_reset(&a);
    int added = 0;
    while (wolf_access_add(&a, ROLE_LABEL, 0, -1, "", text, 0, 0, 1, 1) >= 0) added++;
    assert(added == 8 && a.bytes[4 + 4] == 254);
}

/* The same looks as user/sdk/rust/look.rs, and nothing from other events. */
static void a_look_is_told(void) {
    struct wolf_look look = wolf_look(0);
    assert(look.theme == THEME_DARK && !look.still && look.text == 100 && look.ink == 0xfff0f0f0);
    struct wolf_event e = { .kind = EV_LOOK, .code = 1 | 4, .x = 150 };
    look = wolf_look(&e);
    assert(look.theme == THEME_LIGHT && look.still && look.text == 150 && look.field == 0xffffffff && look.on_accent == 0xffffffff);
    e.code = 2;
    e.x = 0;
    look = wolf_look(&e);
    assert(look.theme == THEME_STRONG && !look.still && look.text == 100 && look.accent == 0xffffff00);
    e.kind = EV_SCALE;
    assert(wolf_look(&e).theme == THEME_DARK);
}

static int entries;
static void count(const char *name, int folder, void *ctx) {
    (void)ctx;
    entries++;
    if (!strcmp(name, "docs") || !strcmp(name, "notes")) assert(folder);
    if (!strcmp(name, "hello.txt")) assert(!folder);
}

int main(void) {
    a_window_is_described();
    a_question_waits_for_the_person();
    the_clipboard_goes_in_parts();
    a_look_is_told();
    /* Small blocks share an arena; freed ones are reused. */
    char *a = malloc(10), *b = malloc(100);
    assert(a && b && a != b && maps == 1);
    strcpy(a, "wolf");
    free(a);
    char *c = malloc(8);
    assert(c == a);
    /* calloc zeroes and refuses an overflowing count. */
    u8 *z = calloc(1000, 4);
    for (int i = 0; i < 4000; i++) assert(z[i] == 0);
    assert(!calloc((size_t)-1, 2));
    /* realloc keeps the contents. */
    char *r = malloc(16);
    strcpy(r, "kept");
    r = realloc(r, 9000);
    assert(r && !strcmp(r, "kept"));
    /* A large block is a mapping of its own, unmapped on free. */
    int before = unmaps;
    void *big = malloc(20 * 4096);
    assert(big);
    free(big);
    assert(unmaps == before + 1);
    assert(!malloc(4096 * 4096));
    big = malloc(4096 * 4096 - 16);
    assert(big);
    free(big);
    /* Many small blocks: 1.5 MiB of them, each its own. */
    static u8 *many[1536];
    for (int i = 0; i < 1536; i++) {
        many[i] = malloc(1000);
        assert(many[i]);
        memset(many[i], i, 1000);
    }
    for (int i = 0; i < 1536; i++) {
        assert(many[i][0] == (u8)i && many[i][999] == (u8)i);
        free(many[i]);
    }

    /* A command is its words, each with its NUL; a wait's answer. */
    const char *const words[] = { "reader", "a b", "c" };
    assert(wolf_spawn(3, words) == 7);
    assert(command_len == 13 && !memcmp(command, "reader\0a b\0c", 13));
    static char longest[193];
    memset(longest, 'x', 191);
    const char *const one[] = { longest, "" };
    assert(wolf_spawn(1, one) == 7 && command_len == 192);
    assert(wolf_spawn(2, one) == -EINVAL);
    int status = 1;
    assert(wolf_wait(8, 0, &status) == 0 && wolf_wait(9, 0, &status) == -ECHILD && status == 1);
    assert(wolf_wait(7, 0, &status) == 7 && status == -9 && wolf_wait(7, 0, 0) == 7);

    /* Strings. */
    char s[32] = "ab";
    strcat(s, "cd");
    assert(!strcmp(s, "abcd") && strcmp("a", "b") < 0 && !strncmp("abc", "abd", 2));
    assert(strchr(s, 'c') == s + 2 && !strchr(s, 'x') && atoi(" -42") == -42);
    memmove(s + 1, s, 3);
    assert(!memcmp(s, "aabc", 4));

    /* Formatted output. */
    char buf[64];
    snprintf(buf, sizeof buf, "%d|%5u|%-4s|%x|%03d|%c|%%|%ld", -7, 42u, "ab", 255u, 7, 'z', -1234567890123L);
    assert(!strcmp(buf, "-7|   42|ab  |ff|007|z|%|-1234567890123"));
    assert(snprintf(buf, 4, "%s", "truncate") == 8 && !strcmp(buf, "tru"));
    wolf_printf("pid %u\n", 9u);
    out[out_len] = 0;
    assert(!strcmp(out, "pid 9\n"));

    /* Folders, a call at a time. */
    assert(wolf_each_entry("/", count, 0) == 3 && entries == 3);

    /* WolfGFX lists. */
    static struct gfx_list l;
    gfx_reset(&l);
    gfx_clear(&l, 0xff102030);
    gfx_rect(&l, -2, 3, 4, 5, 0x80ff0000);
    gfx_text(&l, 1, 2, 0xffffffff, 1, "hi");
    const u8 want[] = { 1, 0x30, 0x20, 0x10, 0xff, 2, 0xfe, 0xff, 3, 0, 4, 0, 5, 0, 0, 0, 0xff, 0x80,
                        4, 1, 0, 2, 0, 0xff, 0xff, 0xff, 0xff, 1, 2, 'h', 'i' };
    assert(l.len == sizeof want && !memcmp(l.bytes, want, sizeof want));

    /* 3D commands (ADR-0359), byte for byte. */
    gfx_reset(&l);
    gfx_depth(&l, 1);
    struct gfx_vertex v[3] = { { 1, -1, 2, 0xff00ff00, 0, 255 }, { 3, 4, 5, 0, 6, 7 }, { 0, 0, 0, 0, 0, 0 } };
    gfx_triangle(&l, 1, v);
    const u32 texels[2] = { 0x11223344, 0x55667788 };
    gfx_texture(&l, 2, 2, 1, texels);
    const u8 shader[4] = { 10, 0, 1, 2 };
    gfx_shader(&l, shader, 1);
    const i32 m[12] = { 65536, 0, 0, 0, 0, 65536, 0, 0, 0, 0, 65536, -1 };
    gfx_matrix(&l, m);
    gfx_view(&l, 120, -3, 150);
    assert(l.len == 2 + 37 + 12 + 6 + 49 + 7);
    const u8 tri[] = { 7, 1, 13, 1, 0, 0xff, 0xff, 2, 0, 0, 0xff, 0, 0xff, 0, 0xff, 3, 0, 4, 0, 5, 0, 0, 0, 0, 0, 6, 7 };
    assert(!memcmp(l.bytes, tri, sizeof tri));
    assert(l.bytes[39] == 9 && l.bytes[40] == 2 && l.bytes[41] == 2 && l.bytes[42] == 1 && l.bytes[43] == 0x44);
    assert(l.bytes[51] == 10 && l.bytes[52] == 1 && l.bytes[53] == 10);
    assert(l.bytes[57] == 11 && l.bytes[58 + 44] == 0xff && l.bytes[106] == 12 && l.bytes[107] == 120);
    /* A command that would not fit, or a texture too large, is left out whole. */
    l.len = sizeof l.bytes - 30;
    gfx_triangle(&l, 0, v);
    gfx_texture(&l, 0, 17, 1, texels);
    assert(l.len == sizeof l.bytes - 30);
    /* An image (ADR-0382): id, part and place, byte for byte. */
    gfx_reset(&l);
    gfx_image(&l, 0x10002, 1, 2, 30, 40, -5, 6);
    const u8 pic[] = { 15, 2, 0, 1, 0, 1, 0, 2, 0, 30, 0, 40, 0, 0xfb, 0xff, 6, 0 };
    assert(l.len == sizeof pic && !memcmp(l.bytes, pic, sizeof pic));
    l.len = sizeof l.bytes - 16;
    gfx_image(&l, 1, 0, 0, 1, 1, 0, 0);
    assert(l.len == sizeof l.bytes - 16);
    /* Stretched over units (ADR-0457), and the pixels a window has there. */
    gfx_reset(&l);
    gfx_stretch(&l, 0x10002, 1, 2, 30, 40, -5, 6, 20, 300);
    const u8 over[] = { 16, 2, 0, 1, 0, 1, 0, 2, 0, 30, 0, 40, 0, 0xfb, 0xff, 6, 0, 20, 0, 0x2c, 1 };
    assert(l.len == sizeof over && !memcmp(l.bytes, over, sizeof over));
    l.len = sizeof l.bytes - 20;
    gfx_stretch(&l, 1, 0, 0, 1, 1, 0, 0, 1, 1);
    assert(l.len == sizeof l.bytes - 20);
    assert(wolf_pixel(7, 100) == 7 && wolf_pixel(7, 150) == 11 && wolf_pixel(4, 75) == 3 && wolf_pixel(1024, 400) == 4096);
    /* CPU affinity (ADR-0365): the calls and their arguments. */
    assert(wolf_affinity() == 0xffff && wolf_cpu() == 3);
    assert(wolf_set_affinity(0x6) == 0 && wolf_affinity() == 0x6);
    assert(wolf_set_affinity(0) == -EINVAL && wolf_affinity() == 0x6);
    /* Audio calls preserve byte lengths, pointers, format and errno. */
    char pcm[4] = {0};
    assert(wolf_audio_status() == (AUDIO_MUTED | 35));
    assert(wolf_audio_open(0) == -ENODEV && wolf_audio_open(1) == -EACCES);
    assert(wolf_audio_write(17, pcm, 4) == 4);
    assert(wolf_audio_read(18, pcm, 4) == 4 && !memcmp(pcm, "PCM!", 4));
    assert(wolf_audio_close(17) == 0 && wolf_audio_close(18) == -EBADF);
    assert(wolf_audio_volume() == (AUDIO_MUTED | 60) && wolf_audio_xruns(17) == 9);
    /* Whole transfers: short counts go on, a full queue sleeps a tick. */
    static u8 sent[2600], got[2600];
    for (size_t i = 0; i < sizeof sent; i++) sent[i] = (u8)(i * 7);
    assert(wolf_audio_play(19, sent, sizeof sent) == 0 && audio_len == sizeof sent);
    assert(!memcmp(audio_bytes, sent, sizeof sent) && sleeps == 6);
    audio_calls = sleeps = 0;
    assert(wolf_audio_record(19, got, sizeof got) == 0 && !memcmp(got, sent, sizeof got) && sleeps == 4);
    assert(wolf_audio_play(19, sent, 0) == 0 && wolf_audio_play(21, sent, 8) == -EINVAL);
    assert(wolf_audio_record(20, got, 8) == -EIO);
    sleeps = 0;
    assert(wolf_audio_drain(17) == 0 && sleeps == 3 && wolf_audio_drain(21) == -EBADF);
    /* Dates (ADR-0433): the calls and the calendar. */
    struct wolf_date d;
    assert(wolf_time() == 4107542400 && wolf_local_time() == 4107542399);
    assert(!wolf_date_at(wolf_time(), &d) && d.year == 2100 && d.month == 3 && d.day == 1 && d.weekday == 0);
    assert(!wolf_date_at(wolf_local_time(), &d) && d.month == 2 && d.day == 28 && d.hour == 23 && d.minute == 59 && d.second == 59 && d.weekday == 6);
    assert(!wolf_date_at(951782400, &d) && d.year == 2000 && d.month == 2 && d.day == 29 && d.weekday == 1);
    assert(!wolf_date_at(0, &d) && d.year == 1970 && d.month == 1 && d.day == 1 && d.weekday == 3);
    assert(wolf_date_at(-ENODEV, &d) == -EINVAL && wolf_date_at(253402300800, &d) == -EINVAL);
    /* Files in the program's own folder (ADR-0442). */
    const char *from = "old.txt", *to = "docs/new.txt";
    assert(!wolf_rename(from, to) && named[0] == SYS_RENAME && named[1] == (u64)from && named[2] == (7 | 12 << 16) && named[3] == (u64)to);
    assert(!wolf_remove(from) && named[0] == SYS_REMOVE && named[1] == (u64)from && named[2] == 7 && named[3] == 0);
    assert(!wolf_make_folder("docs") && named[0] == SYS_MAKE_FOLDER && named[2] == 4 && named[3] == 0);
    static char endless[65537];
    memset(endless, 'x', 65536);
    named[0] = 0;
    assert(wolf_rename(endless, to) == -EINVAL && wolf_rename(from, endless) == -EINVAL && named[0] == 0);
    struct wolf_info info;
    assert(wolf_file_info("gone", &info) == -ENOENT);
    assert(!wolf_file_info("docs/a.md", &info) && info.size == 1234 && info.bits == INFO_OWN);
    const char *ok = "c_sdk: all tests passed\n";
    write(1, ok, strlen(ok));
    return 0;
}
