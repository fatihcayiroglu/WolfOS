/* WolfOS desktop application "ls" (ADR-0353), in C: list a folder.
 *
 * `run ls [PATH]` prints the entries of PATH (the volume's root without
 * one), folders first with a '/' after them, then how many there were.
 * Exit status 0, or 1 if the folder can't be listed.
 */
#include "wolfos.h"

struct tally {
    int folders, files;
};

static void show(const char *name, int folder, void *ctx) {
    struct tally *t = ctx;
    if (folder) t->folders++;
    else t->files++;
    printf("  %s%s\n", name, folder ? "/" : "");
}

int main(int argc, char **argv) {
    const char *path = argc > 1 ? argv[1] : "/";
    struct tally t = { 0, 0 };
    printf("%s:\n", path);
    i64 n = wolf_each_entry(path, show, &t);
    if (n < 0) {
        printf("ls: cannot list %s (error %ld)\n", path, -n);
        return 1;
    }
    printf("%d folders, %d files\n", t.folders, t.files);
    return 0;
}
