/* Records from the microphone: record [MS]
 * Waits up to 30 s for `mic allow PID`, prints the loudest sample, and
 * keeps the last 1000 frames as data/record/last.wav. */
#include "wolfos.h"

#define FRAMES 1000
static i16 pcm[FRAMES * 2];
static u8 wav[44 + sizeof pcm];

static void put(u8 *at, u32 v, int n) {
    while (n--) { *at++ = (u8)v; v >>= 8; }
}

static int save(void) {
    memcpy(wav, "RIFF....WAVEfmt ", 16);
    put(wav + 4, sizeof wav - 8, 4);
    put(wav + 16, 16, 4);
    put(wav + 20, 1, 2);
    put(wav + 22, 2, 2);
    put(wav + 24, 48000, 4);
    put(wav + 28, 192000, 4);
    put(wav + 32, 4, 2);
    put(wav + 34, 16, 2);
    memcpy(wav + 36, "data", 4);
    put(wav + 40, sizeof pcm, 4);
    memcpy(wav + 44, pcm, sizeof pcm);
    i64 fd = wolf_create("last.wav", 8);
    if (fd < 0) return 1;
    size_t at = 0;
    while (at < sizeof wav) {
        i64 n = wolf_write(fd, wav + at, sizeof wav - at);
        if (n <= 0) break;
        at += (size_t)n;
    }
    return wolf_close(fd) != 0 || at != sizeof wav;
}

int main(int argc, char **argv) {
    int ms = argc > 1 ? atoi(argv[1]) : 1000;
    if (ms < 21 || ms > 600000) {
        printf("record: record [MS], 21-600000\n");
        return 2;
    }
    if (!(wolf_audio_status() & AUDIO_MIC_ALLOWED))
        printf("record: type mic allow %d\n", (int)wolf_getpid());
    for (int i = 0; !(wolf_audio_status() & AUDIO_MIC_ALLOWED); i++) {
        if (i == 300) {
            printf("record: not allowed\n");
            return 3;
        }
        wolf_sleep(10);
    }
    i64 in = wolf_audio_open(1);
    if (in < 0) {
        printf("record: %s\n", in == -ENODEV ? "no microphone" : "cannot record now");
        return 4;
    }
    int peak = 0;
    i64 result = 0;
    for (int left = (ms * 48 + FRAMES - 1) / FRAMES; left && !result; left--) {
        result = wolf_audio_record(in, pcm, sizeof pcm);
        for (int i = 0; !result && i < FRAMES * 2; i++) {
            int v = pcm[i] < 0 ? -pcm[i] : pcm[i];
            if (v > peak) peak = v;
        }
    }
    i64 lost = wolf_audio_xruns(in);
    wolf_audio_close(in);
    if (result) {
        printf("record: %s\n", result == -EACCES ? "consent withdrawn" : "the audio device stopped");
        return result == -EACCES ? 5 : 6;
    }
    printf("record: peak %d, lost input %d times\n", peak, (int)lost);
    return save() ? 8 : lost ? 7 : 0;
}
