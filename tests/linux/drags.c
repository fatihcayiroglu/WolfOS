/* A window that things are dragged out of and into, by Wayland's own messages (ADR-0585).
 * Its upper left part gives a text, its lower left part a file, and its right half takes
 * both. What it got, and what became of what it gave, is written to a file; it ends with 46
 * when it is closed. */
#include "wire.h"

enum { RED = 0xffcc2020, YELLOW = 0xffe0c020, BLUE = 0xff2040cc, GREEN = 0xff20a040 };
enum { DISPLAY = 1, REGISTRY, SYNC, COMPOSITOR, SHM, SEAT, BASE, MANAGER, POINTER, DEVICE, SURFACE, XDG, TOPLEVEL, POOL, FIRST };
enum { WIDTH = 240, HEIGHT = 100 };
static const char TEXT[] = "linux kurdu ığ", ADDRESS[] = "file:///home/kurt%20%C5%9Fark%C4%B1.txt\r\n";
static const char PLAIN[] = "text/plain;charset=utf-8", FILES[] = "text/uri-list";

static uint32_t next = FIRST, *pixels;
static int synced, closed, dropped, taken, pointer_x, pointer_y, drag_x;
/* What is over the window, and what is given. */
static uint32_t offer, came, coming, source;
static int offers_files, coming_files, gives_file;
static FILE *said;

static void show(void)
{
    for (int y = 0; y < HEIGHT; y++)
        for (int x = 0; x < WIDTH; x++)
            pixels[y * WIDTH + x] = x >= WIDTH / 2 ? (taken % 2 ? GREEN : BLUE) : y < HEIGHT / 2 ? RED : YELLOW;
    uint32_t buffer = next++;
    SAY(POOL, 0, buffer, 0, WIDTH, HEIGHT, WIDTH * 4, 1);
    SAY(SURFACE, 1, buffer, 0, 0);
    SAY(SURFACE, 2, 0, 0, WIDTH, HEIGHT);
    ASKS(SURFACE, 6);
}
static void offers(const char *kind)
{
    say(source, 0, NULL, 0, kind, NULL, 0, -1);
}
static void give(uint32_t serial)
{
    source = next++;
    gives_file = pointer_y >= HEIGHT / 2;
    SAY(MANAGER, 0, source);
    offers(gives_file ? FILES : PLAIN);
    SAY(source, 2, 1);
    SAY(DEVICE, 0, source, SURFACE, 0, serial);
}
/* A path as it is, from an address. */
static void plain(char *path)
{
    char *to = path;
    for (char *at = path; *at && *at != '\r' && *at != '\n'; at++) {
        unsigned byte = *at;
        if (*at == '%' && sscanf(at + 1, "%2x", &byte) == 1) at += 2;
        *to++ = byte;
    }
    *to = 0;
}
static void take(void)
{
    char got[4096] = "";
    int ends[2];
    size_t count = 0;
    ssize_t now;
    ASK(pipe(ends) == 0);
    say(offer, 1, NULL, 0, offers_files ? FILES : PLAIN, NULL, 0, ends[1]);
    close(ends[1]);
    /* It may be this program that is asked for it. */
    struct pollfd both[2] = {{ends[0], POLLIN, 0}, {line, POLLIN, 0}};
    for (;;) {
        ASK(poll(both, 2, -1) > 0);
        if (both[1].revents && !hear()) break;
        if (!both[0].revents) continue;
        now = read(ends[0], got + count, sizeof got - 1 - count);
        if (now <= 0) break;
        count += now;
    }
    close(ends[0]);
    if (offers_files) {
        ASK(!strncmp(got, "file://", 7));
        plain(got);
        FILE *file = fopen(got + 7, "r");
        ASK(file);
        got[0] = 0;
        if (file) {
            ASK(fgets(got, sizeof got, file));
            fclose(file);
        }
        fprintf(said, "file %s\n", got);
    } else {
        fprintf(said, "text %s\n", got);
    }
    ASKS(offer, 3);
    ASKS(offer, 2);
    offer = 0;
    taken++;
    show();
}

static void told(uint32_t object, uint32_t code, uint32_t *w)
{
    if (object == DISPLAY && code == 0) {
        printf("drags: object %u is wrong (%u): %s\n", w[0], w[1], (char *)(w + 3));
        exit(3);
    } else if (object == REGISTRY && code == 0) {
        static const struct { const char *name; uint32_t version, as; } known[] = {
            {"wl_compositor", 4, COMPOSITOR}, {"wl_shm", 1, SHM}, {"wl_seat", 5, SEAT}, {"xdg_wm_base", 1, BASE}, {"wl_data_device_manager", 3, MANAGER}};
        const char *name = (char *)(w + 2);
        for (size_t i = 0; i < sizeof known / sizeof *known; i++)
            if (!strcmp(name, known[i].name)) say(REGISTRY, 0, w, 1, name, (uint32_t[]){known[i].version, known[i].as}, 2, -1);
    } else if (object == SYNC && code == 0) {
        synced++;
    } else if (object == TOPLEVEL && code == 1) {
        closed++;
    } else if (object == XDG) {
        SAY(XDG, 4, w[0]);
        show();
    } else if (object == POINTER && (code == 0 || code == 2)) {
        uint32_t *at = w + (code == 0 ? 2 : 1);
        pointer_x = (int32_t)at[0] / 256;
        pointer_y = (int32_t)at[1] / 256;
    } else if (object == POINTER && code == 3 && w[2] == 0x110 && w[3] && pointer_x < WIDTH / 2) {
        give(w[0]);
    } else if (source && object == source) {
        if (code == 1) {
            const char *what = gives_file ? ADDRESS : TEXT;
            ASK(file_count > 0 && write(files[0], what, strlen(what)) == (ssize_t)strlen(what));
            close(files[0]);
            memmove(files, files + 1, --file_count * sizeof *files);
        } else if (code == 2 || code == 4) {
            fprintf(said, code == 4 ? "gave\n" : "kept\n");
            ASKS(source, 1);
            source = 0;
        }
    } else if (object == DEVICE && code == 0) {
        coming = w[0];
        coming_files = 0;
    } else if (coming && object == coming && code == 0) {
        coming_files |= !strcmp((char *)(w + 1), FILES);
    } else if (object == DEVICE && (code == 1 || code == 3)) {
        if (code == 1) {
            offer = w[4];
            came = w[0];
            offers_files = coming_files;
            ASK(offer == coming);
        }
        drag_x = (int32_t)w[code == 1 ? 2 : 1] / 256;
        int takes = drag_x >= WIDTH / 2;
        if (takes) say(offer, 0, &came, 1, offers_files ? FILES : PLAIN, NULL, 0, -1);
        else SAY(offer, 0, came, 0);
        SAY(offer, 4, takes, takes);
    } else if (object == DEVICE && code == 2 && offer) {
        ASKS(offer, 2);
        offer = 0;
    } else if (object == DEVICE && code == 4 && offer) {
        /* Not here: it hears more. */
        dropped = 1;
    }
}

int main(void)
{
    setvbuf(stdout, NULL, _IOLBF, 0);
    said = fopen("/home/got", "w");
    if (!said || !reach()) return 2;
    SAY(DISPLAY, 1, REGISTRY);
    SAY(DISPLAY, 0, SYNC);
    while (!synced && hear());
    int file = memfd_create("drags", MFD_CLOEXEC);
    ASK(ftruncate(file, WIDTH * HEIGHT * 4) == 0);
    pixels = mmap(NULL, WIDTH * HEIGHT * 4, PROT_READ | PROT_WRITE, MAP_SHARED, file, 0);
    ASK(pixels != MAP_FAILED);
    say(SHM, 0, (uint32_t[]){POOL}, 1, NULL, (uint32_t[]){WIDTH * HEIGHT * 4}, 1, file);
    SAY(SEAT, 0, POINTER);
    SAY(MANAGER, 1, DEVICE, SEAT);
    SAY(COMPOSITOR, 0, SURFACE);
    SAY(BASE, 2, XDG, SURFACE);
    SAY(XDG, 1, TOPLEVEL);
    say(TOPLEVEL, 2, NULL, 0, "Linux drags", NULL, 0, -1);
    ASKS(SURFACE, 6);
    while (!closed && hear()) {
        if (!dropped) continue;
        dropped = 0;
        take();
    }
    fclose(said);
    return wrong ? 1 : 46;
}
