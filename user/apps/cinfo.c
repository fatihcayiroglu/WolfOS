/* WolfOS desktop application "cinfo" (ADR-0353): the first program in C.
 *
 * It prints its pid and arguments, reads docs/readme.txt through the
 * file calls and prints its size, checks that SEEK to the end agrees,
 * counts the entries of the volume's root with LIST, allocates 12000
 * bytes with malloc,
 * checks that they are zeroed and keep what is written, frees them, and
 * exits 0, or with the step that went wrong.
 */
#include "wolfos.h"

int main(int argc, char **argv) {
    wolf_puts("cinfo: pid ");
    wolf_put_u64(wolf_getpid());
    wolf_puts(", args");
    for (int i = 0; i < argc; i++) {
        wolf_putc(' ');
        wolf_puts(argv[i]);
    }
    wolf_putc('\n');

    static char buf[256];
    const char *path = "docs/readme.txt";
    i64 fd = wolf_open(path, strlen(path));
    if (fd < 0) return 1;
    u64 size = 0;
    for (;;) {
        i64 n = wolf_read(fd, buf, sizeof buf);
        if (n < 0) return 2;
        if (n == 0) break;
        size += (u64)n;
    }
    if (wolf_seek(fd, 0, SEEK_END) != (i64)size) return 6;
    if (wolf_seek(fd, 1, SEEK_SET) != 1) return 6;
    wolf_close(fd);
    wolf_puts("cinfo: readme ");
    wolf_put_u64(size);
    wolf_puts(" bytes\n");

    u64 entries = 0;
    for (;;) {
        i64 n = wolf_list("/", 1, entries, buf);
        if (n < 0) return 7;
        if (n == 0) break;
        for (i64 i = 0; i < n; i++)
            if (buf[i] == '\n') entries++;
    }
    if (entries == 0) return 7;
    wolf_puts("cinfo: root has ");
    wolf_put_u64(entries);
    wolf_puts(" entries\n");

    u8 *p = malloc(12000);
    if (!p) return 3;
    for (int i = 0; i < 12000; i++)
        if (p[i]) return 4;
    for (int i = 0; i < 12000; i++) p[i] = (u8)(i * 7);
    u64 sum = 0;
    for (int i = 0; i < 12000; i++) sum += p[i];
    free(p);
    if (sum == 0) return 5;
    wolf_puts("cinfo: malloc ok\n");
    return 0;
}
