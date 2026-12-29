/* WolfOS desktop application "plot" (ADR-0353), in C: a window that
 * draws a bar chart of the clock and redraws as it runs.
 *
 * It opens a 320x200 window, then every half second draws 16 bars whose
 * heights follow the clock, with a caption, until Q or the close button.
 * Space pauses it, N tells the person the tick as a notice. Its colours are
 * the desktop's (ADR-0505). A resize redraws at the new size. It prints how many
 * frames it drew and exits 0, or the step that went wrong.
 */
#include "wolfos.h"

static struct gfx_list list;

static u32 bar_height(u64 t, int i, u32 room) {
    /* A triangle wave per bar, out of phase with its neighbours. */
    u64 phase = (t + (u64)i * 7) % 32;
    u64 level = phase < 16 ? phase : 32 - phase;
    return (u32)(4 + level * (room - 8) / 16);
}

static i64 draw(i64 win, u32 w, u32 h, u64 t, int paused, struct wolf_look look) {
    gfx_reset(&list);
    gfx_clear(&list, look.field);
    gfx_rect(&list, 0, 0, (int)w, 20, look.ground);
    char caption[48];
    snprintf(caption, sizeof caption, "plot: tick %lu%s", t, paused ? " (paused)" : "");
    gfx_text(&list, 6, 6, look.ink, 1, caption);
    u32 room = h > 40 ? h - 30 : 10;
    int bars = 16;
    int gap = 4;
    int bw = ((int)w - gap * (bars + 1)) / bars;
    if (bw < 2) bw = 2;
    for (int i = 0; i < bars; i++) {
        u32 bh = bar_height(t, i, room);
        u32 colour = 0xff000000 | ((u32)(80 + i * 10) << 16) | ((u32)(160 - i * 6) << 8) | 0xd0;
        gfx_rect(&list, gap + i * (bw + gap), (int)(h - 4 - bh), bw, (int)bh, colour);
    }
    gfx_line(&list, 0, (int)h - 3, (int)w - 1, (int)h - 3, look.dim);
    return gfx_draw(win, &list);
}

int main(void) {
    u32 w = 320, h = 200;
    i64 win = wolf_win_create(w, h, "Plot", 4);
    if (win < 0) return 1;
    u64 frames = 0, tick = 0;
    int paused = 0;
    struct wolf_look look = wolf_look(0);
    if (draw(win, w, h, tick, paused, look) <= 0) return 2;
    frames++;
    for (;;) {
        struct wolf_event e;
        i64 got = wolf_win_event(win, &e, 50);
        if (got < 0) return 3;
        if (got == 0) {
            if (!paused) tick++;
        } else if (e.kind == EV_CLOSE) {
            break;
        } else if (e.kind == EV_KEY && e.down && e.text_len == 1) {
            char c = (char)(e.text[0] | 0x20);
            if (c == 'q') break;
            if (c == ' ') paused = !paused;
            if (c == 'n') {
                char text[48];
                int len = snprintf(text, sizeof text, "tick %lu", tick);
                i64 told = wolf_win_notice(win, text, (size_t)len);
                if (told != 0 && told != -EAGAIN) return 6;
            }
        } else if (e.kind == EV_RESIZE) {
            w = (u32)e.x;
            h = (u32)e.y;
        } else if (e.kind == EV_LOOK) {
            look = wolf_look(&e);
        } else if (e.kind != EV_SCALE) {
            continue;
        }
        if (draw(win, w, h, tick, paused, look) <= 0) return 4;
        frames++;
    }
    if (wolf_win_destroy(win) != 0) return 5;
    printf("plot drew %lu frames\n", frames);
    return 0;
}
