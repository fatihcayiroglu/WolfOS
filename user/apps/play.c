/* Plays a tone or a WAV file through WolfAudio:
 *   play tone [HZ [MS]]     play FILE.wav
 * WAV: 16-bit PCM at 48 kHz, one or two channels, files up to 4 MiB. */
#include "wolfos.h"

#define FRAMES 256
static i16 pcm[FRAMES * 2];
/* A piece of the file: its start first, then the samples being played. */
static u8 file[4096];

static u32 le(const u8 *p, int n) {
    u32 v = 0;
    while (n--) v = v << 8 | p[n];
    return v;
}

static int refuse(const char *why, int status) {
    printf("play: %s\n", why);
    return status;
}

/* A sine from two parabolas, in whole numbers; `at` is 0..47999. */
static i16 wave(u32 at) {
    i64 x = at % 24000;
    i64 y = 16000 * x * (24000 - x) / (12000 * 12000);
    return (i16)(at < 24000 ? y : -y);
}

static i64 tone(i64 out, u32 hz, u32 ms) {
    u32 at = 0;
    for (u32 left = ms * 48; left;) {
        u32 n = left < FRAMES ? left : FRAMES;
        for (u32 i = 0; i < n; i++) {
            pcm[2 * i] = pcm[2 * i + 1] = wave(at);
            at = (at + hz) % 48000;
        }
        i64 result = wolf_audio_play(out, pcm, n * 4);
        if (result) return result;
        left -= n;
    }
    return 0;
}

/* Finds the format and the samples of a file of `size` bytes, whose first
 * `have` are in `file`; 0 for one it cannot play. */
static u32 find_pcm(u32 size, u32 have, u32 *start, u32 *channels) {
    if (have < 12 || memcmp(file, "RIFF", 4) || memcmp(file + 8, "WAVE", 4)) return 0;
    *channels = 0;
    for (u32 at = 12; at + 8 <= have;) {
        u32 n = le(file + at + 4, 4), body = at + 8;
        if (n > size - body) return 0;
        if (!memcmp(file + at, "fmt ", 4)) {
            if (n < 16 || have - body < 16 || le(file + body, 2) != 1 || le(file + body + 4, 4) != 48000 || le(file + body + 14, 2) != 16) return 0;
            *channels = le(file + body + 2, 2);
            if (*channels != 1 && *channels != 2) return 0;
        } else if (!memcmp(file + at, "data", 4)) {
            *start = body;
            return *channels ? n - n % (2 * *channels) : 0;
        }
        if (n >= have - body) return 0; /* the samples start too far in */
        at = body + n + (n & 1);
    }
    return 0;
}

/* Fill `file` as far as it goes: the bytes there, or a negative errno. */
static i64 more(i64 fd, u32 want) {
    u32 have = 0;
    while (have < want) {
        i64 n = wolf_read(fd, file + have, want - have);
        if (n < 0) return n;
        if (!n) break;
        have += (u32)n;
    }
    return have;
}

static i64 samples(i64 out, i64 fd, u32 bytes, u32 channels) {
    while (bytes) {
        u32 want = bytes < sizeof file ? bytes : sizeof file;
        i64 n = more(fd, want), result = 0;
        if (n != want) return n < 0 ? n : -EIO;
        bytes -= want;
        if (channels == 2) result = wolf_audio_play(out, file, want);
        for (u32 at = 0; channels == 1 && at < want && !result;) {
            u32 frames = (want - at) / 2 < FRAMES ? (want - at) / 2 : FRAMES;
            for (u32 i = 0; i < frames; i++) pcm[2 * i] = pcm[2 * i + 1] = (i16)le(file + at + 2 * i, 2);
            result = wolf_audio_play(out, pcm, frames * 4);
            at += 2 * frames;
        }
        if (result) return result;
    }
    return 0;
}

int main(int argc, char **argv) {
    if (argc < 2) return refuse("play tone [HZ [MS]] | play FILE.wav", 2);
    int hz = 0, ms = 0;
    u32 start = 0, bytes = 0, channels = 0;
    i64 fd = -1;
    if (!strcmp(argv[1], "tone")) {
        hz = argc > 2 ? atoi(argv[2]) : 440;
        ms = argc > 3 ? atoi(argv[3]) : 1000;
        if (hz < 20 || hz > 20000 || ms < 1 || ms > 600000) return refuse("a tone is 20-20000 Hz for 1-600000 ms", 2);
    } else {
        fd = wolf_open(argv[1], strlen(argv[1]));
        if (fd < 0) return refuse(fd == -EFBIG ? "the file is larger than 4 MiB" : "cannot open the file", 3);
        i64 size = wolf_seek(fd, 0, SEEK_END), have = -1;
        if (size >= 0 && wolf_seek(fd, 0, SEEK_SET) == 0) have = more(fd, sizeof file);
        if (have > 0) bytes = find_pcm((u32)size, (u32)have, &start, &channels);
        if (!bytes || wolf_seek(fd, start, SEEK_SET) != start) return refuse("not a 48 kHz 16-bit PCM WAV file", 3);
    }
    i64 out = wolf_audio_open(0);
    if (out == -ENODEV) return refuse("no audio device", 4);
    if (out < 0) return refuse("too many programs play now", 5);
    i64 result = hz ? tone(out, (u32)hz, (u32)ms) : samples(out, fd, bytes, channels);
    /* Before the drain: the end of the sound empties the queue anyway. */
    i64 dry = wolf_audio_xruns(out);
    if (!result) result = wolf_audio_drain(out);
    wolf_audio_close(out);
    if (result) return refuse("the audio device stopped", 6);
    printf("play: done, ran dry %d times\n", (int)dry);
    return dry ? 7 : 0;
}
