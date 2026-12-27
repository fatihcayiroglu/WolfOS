/* Ring 3 WolfAudio check. Never plays or captures from a real device.
 * Optional "consent" waits for an explicit mic allow/deny from the desktop. */
#include "wolfos.h"

static int check_denied(void) {
    char pcm[4] = {1,2,3,4};
    if (wolf_audio_open(1) != -EACCES) return 1;
    if (wolf_audio_read(1, pcm, sizeof pcm) != -EACCES) return 2;
    if (pcm[0] != 1 || pcm[1] != 2 || pcm[2] != 3 || pcm[3] != 4) return 3;
    return 0;
}

/* A diagnostic can report which permission boundary it checked to its
 * own WolfFS folder. These contain labels, never captured audio. */
static int mark(const char *name) {
    i64 fd = wolf_create(name, strlen(name));
    if (fd < 0) return 1;
    i64 count = wolf_write(fd, "ok", 2);
    return wolf_close(fd) != 0 || count != 2;
}

int main(int argc, char **argv) {
    i64 status = wolf_audio_status();
    if (status < 0 || (status & (AUDIO_OUTPUT | AUDIO_INPUT | AUDIO_MIC_ALLOWED))) return 10;
    if (argc >= 3 && status != atoi(argv[2])) return 18;
    wolf_puts("audiocheck: volume ");
    wolf_put_u64((u64)status & AUDIO_VOLUME_MASK);
    wolf_puts((status & AUDIO_MUTED) ? " muted\n" : " unmuted\n");
    if (wolf_audio_open(0) != -ENODEV || check_denied()) return 11;
    if (wolf_call(SYS_AUDIO_OPEN, 0, 99, 0) != -EINVAL) return 12;
    if (wolf_audio_close(0) != -EBADF) return 13;
    wolf_puts("audiocheck: no device, mic denied\n");
    if (argc < 2 || strcmp(argv[1], "consent")) return 0;
    if (mark("ready")) return 19;
    wolf_puts("audiocheck: waiting for mic allow PID\n");
    for (int i = 0; i < 200; ++i) {
        status = wolf_audio_status();
        if (status >= 0 && (status & AUDIO_MIC_ALLOWED)) {
            if (wolf_audio_open(1) != -ENODEV) return 14;
            if (mark("granted")) return 20;
            wolf_puts("audiocheck: consent granted, no input device\n");
            for (int j = 0; j < 200; ++j) {
                if (!(wolf_audio_status() & AUDIO_MIC_ALLOWED)) {
                    if (check_denied()) return 15;
                    wolf_puts("audiocheck: consent revoked\n");
                    return 0;
                }
                wolf_sleep(10);
            }
            return 16;
        }
        wolf_sleep(10);
    }
    return 17;
}
