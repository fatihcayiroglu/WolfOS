/* A window for a Linux program, by Wayland's own messages and nothing else. It
 * shows a red window with a blue part of its own, opens a yellow menu where the
 * right button is pressed, and copies what is typed. It ends with 45 when it is
 * closed, if it was told all of that as it happened. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

enum { RED = 0xffcc2020, BLUE = 0xff2040cc, YELLOW = 0xffe0c020 };
/* The objects, by numbers of our own. */
enum { DISPLAY = 1, REGISTRY, SYNC, COMPOSITOR, SUBCOMPOSITOR, SHM, SEAT, BASE, MANAGER, POINTER, KEYBOARD, DEVICE, SOURCE,
       SURFACE = 20, XDG, TOPLEVEL, PART, SUBSURFACE, MENU, MENU_XDG, POPUP, POSITIONER, FRAME,
       POOL = 40, BUFFERS };

static int line, wrong;
static int files[8], file_count;
static uint32_t out[256];
static void ask(int right, const char *what, int at)
{
    if (right) return;
    wrong++;
    printf("window: line %d: %s (errno %d)\n", at, what, errno);
}
#define ASK(what) ask((what) != 0, #what, __LINE__)

/* One request: its words, a text after `text` of them, and a file. */
static void say(uint32_t object, uint32_t code, const uint32_t *words, int count, const char *text, const uint32_t *more, int after, int file)
{
    int n = 2;
    for (int i = 0; i < count; i++) out[n++] = words[i];
    if (text) {
        uint32_t size = strlen(text) + 1;
        out[n++] = size;
        out[n + (size - 1) / 4] = 0;
        memcpy(out + n, text, size);
        n += (size + 3) / 4;
    }
    for (int i = 0; i < after; i++) out[n++] = more[i];
    out[0] = object;
    out[1] = (uint32_t)n * 4 << 16 | code;
    char control[CMSG_SPACE(sizeof file)] = {0};
    struct iovec piece = {out, (size_t)n * 4};
    struct msghdr message = {.msg_iov = &piece, .msg_iovlen = 1};
    if (file >= 0) {
        message.msg_control = control;
        message.msg_controllen = sizeof control;
        struct cmsghdr *head = CMSG_FIRSTHDR(&message);
        *head = (struct cmsghdr){.cmsg_level = SOL_SOCKET, .cmsg_type = SCM_RIGHTS, .cmsg_len = CMSG_LEN(sizeof file)};
        memcpy(CMSG_DATA(head), &file, sizeof file);
    }
    ASK(sendmsg(line, &message, MSG_NOSIGNAL) == n * 4);
}
#define SAY(object, code, ...) say(object, code, (uint32_t[]){__VA_ARGS__}, sizeof((uint32_t[]){__VA_ARGS__}) / 4, NULL, NULL, 0, -1)
#define ASKS(object, code) say(object, code, NULL, 0, NULL, NULL, 0, -1)

/* What was told. */
static uint32_t heard[16 * 1024];
static size_t held;
static int globals, formats, configured, synced, entered, keys, pressed, menu_shown, frames, waits, released, copied, pasted, closed, offers;
static int width = 300, height = 200, wanted_width, wanted_height;
static uint32_t key_map_size, offer, last_serial;
static char typed[8];
static int pointer_x, pointer_y, over;

static uint32_t *pixels;
/* A pool as large as any window here; pictures lie in it behind each other. */
static void draw(uint32_t *to, int count, uint32_t colour)
{
    while (count--) *to++ = colour;
}
static void show(uint32_t surface, uint32_t buffer, int w, int h)
{
    SAY(surface, 1, buffer, 0, 0);
    SAY(surface, 2, 0, 0, w, h);
    ASKS(surface, 6);
}
static uint32_t next_buffer = BUFFERS;
static uint32_t buffer_of(int at, int w, int h)
{
    SAY(POOL, 0, next_buffer, at * 4, w, h, w * 4, 1);
    return next_buffer++;
}
static void window(void)
{
    draw(pixels, width * height, RED);
    uint32_t buffer = buffer_of(0, width, height);
    /* Two sizes can come before the first is shown: the number is free only then. */
    if (!waits) SAY(SURFACE, 3, FRAME);
    waits = 1;
    show(SURFACE, buffer, width, height);
    SAY(buffer, 0);
}
static const int MENU_AT = 1024 * 768, PART_AT = 1024 * 768 + 100 * 60;

static void open_menu(void)
{
    /* The numbers may be used again once they were given back. */
    SAY(COMPOSITOR, 0, MENU);
    SAY(BASE, 2, MENU_XDG, MENU);
    SAY(BASE, 1, POSITIONER);
    SAY(POSITIONER, 1, 100, 60);
    SAY(POSITIONER, 2, pointer_x, pointer_y, 1, 1);
    SAY(POSITIONER, 3, 8);
    SAY(POSITIONER, 4, 8);
    SAY(POSITIONER, 5, 1 | 2);
    SAY(MENU_XDG, 2, POPUP, XDG, POSITIONER);
    SAY(POPUP, 1, SEAT, last_serial);
    ASKS(POSITIONER, 0);
    ASKS(MENU, 6);
}
static void close_menu(void)
{
    ASKS(POPUP, 0);
    ASKS(MENU_XDG, 0);
    ASKS(MENU, 0);
    menu_shown = 0;
}

static void copy(void)
{
    SAY(MANAGER, 0, SOURCE);
    say(SOURCE, 0, NULL, 0, "text/plain;charset=utf-8", NULL, 0, -1);
    SAY(DEVICE, 1, SOURCE, last_serial);
}
static void paste(void)
{
    int ends[2];
    char text[64] = "";
    ASK(pipe(ends) == 0);
    say(offer, 1, NULL, 0, "text/plain", NULL, 0, ends[1]);
    close(ends[1]);
    size_t got = 0;
    ssize_t now;
    while ((now = read(ends[0], text + got, sizeof text - 1 - got)) > 0) got += now;
    close(ends[0]);
    ASK(!strcmp(text, "Kurt ulur"));
    pasted++;
}

static void told(uint32_t object, uint32_t code, uint32_t *w)
{
    if (object == DISPLAY && code == 0) {
        printf("window: object %u is wrong (%u): %s\n", w[0], w[1], (char *)(w + 3));
        exit(3);
    } else if (object == REGISTRY && code == 0) {
        static const struct { const char *name; uint32_t as; } known[] = {
            {"wl_compositor", COMPOSITOR}, {"wl_subcompositor", SUBCOMPOSITOR}, {"wl_shm", SHM}, {"wl_seat", SEAT},
            {"xdg_wm_base", BASE}, {"wl_data_device_manager", MANAGER}};
        const char *name = (char *)(w + 2);
        uint32_t version = w[2 + (w[1] + 3) / 4];
        for (size_t i = 0; i < sizeof known / sizeof *known; i++)
            if (!strcmp(name, known[i].name)) {
                globals++;
                say(REGISTRY, 0, w, 1, name, (uint32_t[]){version, known[i].as}, 2, -1);
            }
    } else if (object == SYNC && code == 0) {
        synced++;
    } else if (object == SHM) {
        formats |= 1 << w[0];
    } else if (object == TOPLEVEL && code == 0) {
        wanted_width = w[0];
        wanted_height = w[1];
    } else if (object == TOPLEVEL && code == 1) {
        closed++;
    } else if (object == XDG) {
        SAY(XDG, 4, w[0]);
        if (wanted_width) {
            width = wanted_width;
            height = wanted_height;
        }
        configured++;
        window();
    } else if (object == MENU_XDG) {
        SAY(MENU_XDG, 4, w[0]);
        uint32_t buffer = buffer_of(MENU_AT, 100, 60);
        show(MENU, buffer, 100, 60);
        ASKS(buffer, 0);
        menu_shown = 1;
    } else if (object == POPUP && code == 1) {
        close_menu();
    } else if (object == FRAME) {
        frames++;
        waits = 0;
    } else if (object >= BUFFERS && object < 0xff000000) {
        released++;
    } else if (object == KEYBOARD && code == 0) {
        ASK(w[0] == 1 && file_count > 0);
        key_map_size = w[1];
        char *map = mmap(NULL, w[1], PROT_READ, MAP_PRIVATE, files[0], 0);
        ASK(map != MAP_FAILED && !strncmp(map, "xkb_keymap {", 12) && map[w[1] - 1] == 0);
        close(files[0]);
        memmove(files, files + 1, --file_count * sizeof *files);
    } else if (object == KEYBOARD && code == 1) {
        entered = w[1];
    } else if (object == KEYBOARD && code == 3 && w[3]) {
        last_serial = w[0];
        /* Linux' numbers for W, O and L, C, V and Escape. */
        char letter = w[2] == 17 ? 'w' : w[2] == 24 ? 'o' : w[2] == 38 ? 'l' : w[2] == 33 ? 'f' : 0;
        if (letter && keys < 7) typed[keys++] = letter;
        if (w[2] == 46) copy();
        if (w[2] == 47 && offers) paste();
    } else if (object == POINTER && (code == 0 || code == 2)) {
        if (code == 0) over = w[1];
        uint32_t *at = w + (code == 0 ? 2 : 1);
        pointer_x = (int32_t)at[0] / 256;
        pointer_y = (int32_t)at[1] / 256;
    } else if (object == POINTER && code == 3 && w[3]) {
        last_serial = w[0];
        if (w[2] == 0x111 && !menu_shown) open_menu();
        if (w[2] == 0x110) {
            if (over == MENU) pressed |= 1;
            if (over == PART) pressed |= 2;
            if (over == SURFACE) pressed |= 4;
            if (menu_shown) close_menu();
        }
    } else if (object == SOURCE && code == 1) {
        ASK(file_count > 0 && write(files[0], "Kurt ulur", 9) == 9);
        close(files[0]);
        memmove(files, files + 1, --file_count * sizeof *files);
        copied++;
    } else if (object == DEVICE && code == 5) {
        offer = w[0];
        offers++;
    }
}

/* Hear what there is, waiting for it; 0 when the line is gone. */
static int hear(void)
{
    char control[CMSG_SPACE(4 * sizeof(int))];
    struct iovec piece = {(char *)heard + held, sizeof heard - held};
    struct msghdr message = {.msg_iov = &piece, .msg_iovlen = 1, .msg_control = control, .msg_controllen = sizeof control};
    struct pollfd wait = {line, POLLIN, 0};
    ASK(poll(&wait, 1, -1) == 1);
    ssize_t count = recvmsg(line, &message, MSG_CMSG_CLOEXEC);
    if (count <= 0) return 0;
    struct cmsghdr *head = CMSG_FIRSTHDR(&message);
    if (head) {
        int came = (head->cmsg_len - CMSG_LEN(0)) / sizeof(int);
        memcpy(files + file_count, CMSG_DATA(head), came * sizeof(int));
        file_count += came;
    }
    held += count;
    size_t at = 0;
    while (held - at >= 8 && held - at >= heard[at / 4 + 1] >> 16) {
        size_t size = heard[at / 4 + 1] >> 16;
        told(heard[at / 4], heard[at / 4 + 1] & 0xffff, heard + at / 4 + 2);
        at += size;
    }
    memmove(heard, (char *)heard + at, held - at);
    held -= at;
    return 1;
}

int main(void)
{
    setvbuf(stdout, NULL, _IOLBF, 0);
    struct sockaddr_un there = {.sun_family = AF_UNIX};
    const char *folder = getenv("XDG_RUNTIME_DIR"), *name = getenv("WAYLAND_DISPLAY");
    snprintf(there.sun_path, sizeof there.sun_path, "%s/%s", folder ? folder : "", name ? name : "");
    line = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (connect(line, (struct sockaddr *)&there, sizeof there)) {
        perror(there.sun_path);
        return 2;
    }
    SAY(DISPLAY, 1, REGISTRY);
    SAY(DISPLAY, 0, SYNC);
    while (!synced && hear());
    ASK(globals == 6);
    size_t size = (1024 * 768 + 100 * 60 + 50 * 40) * 4;
    int file = memfd_create("window", MFD_CLOEXEC);
    ASK(ftruncate(file, size) == 0);
    pixels = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, file, 0);
    ASK(pixels != MAP_FAILED);
    draw(pixels + MENU_AT, 100 * 60, YELLOW);
    draw(pixels + PART_AT, 50 * 40, BLUE);
    say(SHM, 0, (uint32_t[]){POOL}, 1, NULL, (uint32_t[]){size}, 1, file);
    SAY(SEAT, 0, POINTER);
    SAY(SEAT, 1, KEYBOARD);
    SAY(MANAGER, 1, DEVICE, SEAT);
    SAY(COMPOSITOR, 0, SURFACE);
    SAY(BASE, 2, XDG, SURFACE);
    SAY(XDG, 1, TOPLEVEL);
    say(TOPLEVEL, 2, NULL, 0, "Linux window", NULL, 0, -1);
    SAY(COMPOSITOR, 0, PART);
    SAY(SUBCOMPOSITOR, 1, SUBSURFACE, PART, SURFACE);
    SAY(SUBSURFACE, 1, 20, 30);
    show(PART, buffer_of(PART_AT, 50, 40), 50, 40);
    ASKS(SURFACE, 6);
    while (!closed && hear());
    ASK(closed && formats == 3 && configured >= 1 && entered == SURFACE && frames >= 1 && released >= 3);
    ASK(!strcmp(typed, "wolf") && pressed == 7 && copied == 1 && pasted == 1);
    ASK(key_map_size > 1000 && file_count == 0);
    printf("window: %d keys, places %d, %d wrong\n", keys, pressed, wrong);
    return wrong ? 1 : 45;
}
