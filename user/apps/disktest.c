/* Tests the storage through its own folder:
 *   disktest KIB FILES     write a file of KIB KiB (up to 1 GiB) and FILES
 *                          small ones into data/disktest, then check them
 *   disktest check KIB FILES     only check what is there
 *   disktest names         make, rename and remove files and folders
 * It ends with 0 only if every byte read back is the one written. */
#include "wolfos.h"

/* Not a whole number of pages, and more than the 120 KiB a program could
 * be before ADR-0441. */
static u8 buffer[150001];

/* What file `file` holds at `at`: no two files or blocks are alike. */
static u8 byte_at(u32 file, u32 at) {
    return (u8)((at * 31 + file * 7) ^ (at >> 8) ^ (at >> 16));
}

static void name_of(char *out, size_t size, const char *folder, u32 file) {
    if (file) snprintf(out, size, "%ssmall-%u", folder, file);
    else snprintf(out, size, "%slarge", folder);
}

static i64 write_file(u32 file, u32 bytes) {
    char name[40];
    name_of(name, sizeof name, "", file);
    i64 fd = wolf_create(name, strlen(name));
    if (fd < 0) return fd;
    for (u32 at = 0; at < bytes;) {
        u32 n = bytes - at < sizeof buffer ? bytes - at : sizeof buffer;
        for (u32 i = 0; i < n; i++) buffer[i] = byte_at(file, at + i);
        for (u32 sent = 0; sent < n;) {
            i64 took = wolf_write(fd, buffer + sent, n - sent);
            if (took <= 0) return wolf_close(fd), took ? took : -EIO;
            sent += (u32)took;
        }
        at += n;
    }
    return wolf_close(fd);
}

/* 0, 1 if its contents are not what was written, or a negative errno. */
static i64 check_file(u32 file, u32 bytes) {
    char path[60];
    name_of(path, sizeof path, "data/disktest/", file);
    i64 fd = wolf_open(path, strlen(path)), n;
    if (fd < 0) return fd;
    u32 at = 0;
    i64 bad = wolf_seek(fd, 0, SEEK_END) != bytes || wolf_seek(fd, 0, SEEK_SET) != 0;
    while ((n = wolf_read(fd, buffer, sizeof buffer)) > 0) {
        for (i64 i = 0; i < n; i++, at++) bad |= buffer[i] != byte_at(file, at);
    }
    wolf_close(fd);
    return n < 0 ? n : bad || at != bytes;
}

static void count(const char *name, int folder, void *ctx) {
    (void)name;
    *(u32 *)ctx += !folder;
}

static i64 save(const char *name, u32 file, u32 bytes) {
    i64 fd = wolf_create(name, strlen(name));
    if (fd < 0) return fd;
    for (u32 i = 0; i < bytes; i++) buffer[i] = byte_at(file, i);
    i64 took = wolf_write(fd, buffer, bytes), closed = wolf_close(fd);
    return took != bytes ? -EIO : closed;
}

/* Which step of the calls that change names went wrong, or 0. */
static int names(void) {
    struct wolf_info info;
    const char *old = "data/disktest/box/old", *kept = "data/disktest/kept";
    if (wolf_make_folder("box") || wolf_make_folder("box") != -EEXIST) return 1;
    if (save("box/old", 1, 700) || save("kept", 2, 300)) return 2;
    if (wolf_file_info(old, &info) || info.size != 700 || info.bits != INFO_OWN) return 3;
    if (wolf_file_info("data/disktest/box", &info) || info.bits != (INFO_FOLDER | INFO_OWN)) return 4;
    if (wolf_remove("box") != -ENOTEMPTY) return 5;
    /* A file being written stays where it is. */
    i64 fd = wolf_create("box/new", 7);
    if (fd < 0 || wolf_remove("box/new") != -EBUSY || wolf_rename("box", "bag") != -EBUSY) return 6;
    if (wolf_close(fd) || wolf_remove("box/new")) return 7;
    /* The old version is replaced whole. */
    if (wolf_rename("box/old", "kept") || wolf_file_info(kept, &info) || info.size != 700) return 8;
    if (wolf_file_info(old, &info) != -ENOENT || wolf_rename("box", "bag") || wolf_remove("bag")) return 9;
    /* Nothing outside the program's own folder. */
    if (wolf_remove("/settings.conf") != -EACCES || wolf_remove("../note/note.txt") != -EINVAL) return 10;
    if (wolf_rename("kept", "/system/kept") != -EACCES || wolf_make_folder("/x") != -EACCES) return 11;
    if (wolf_file_info("system/apps/ls.elf", &info) || info.bits || !info.size) return 12;
    if (wolf_remove("kept")) return 13;
    /* All of it is on the disk, and nonsense is refused (ADR-0482). */
    return wolf_sync(1000) || wolf_sync(1001) != -EINVAL ? 14 : 0;
}

int main(int argc, char **argv) {
    if (argc == 2 && !strcmp(argv[1], "names")) {
        int step = names();
        if (step) printf("disktest: step %d of the names went wrong\n", step);
        else printf("disktest: names right\n");
        return step ? 20 + step : 0;
    }
    int only_check = argc > 1 && !strcmp(argv[1], "check");
    argv += only_check;
    argc -= only_check;
    int kib = argc == 3 ? atoi(argv[1]) : -1, files = argc == 3 ? atoi(argv[2]) : -1;
    if (kib < 0 || kib > 1048576 || files < 0 || files > 900) {
        printf("disktest names, or disktest [check] KIB FILES: up to 1048576 KiB and 900 files\n");
        return 2;
    }
    u64 start = wolf_millis();
    for (u32 file = 0; !only_check && file <= (u32)files; file++) {
        i64 why = write_file(file, file ? 100 + file : (u32)kib * 1024);
        if (why) {
            printf("disktest: file %u not written: %d\n", file, (int)why);
            return 3;
        }
    }
    u64 written = wolf_millis();
    for (u32 file = 0; file <= (u32)files; file++) {
        i64 why = check_file(file, file ? 100 + file : (u32)kib * 1024);
        if (why) {
            printf("disktest: file %u %s: %d\n", file, why > 0 ? "is damaged" : "not read", (int)why);
            return 4;
        }
    }
    u32 there = 0;
    i64 listed = wolf_each_entry("data/disktest", count, &there);
    if (listed < 0 || there != (u32)files + 1) {
        printf("disktest: %u files listed\n", there);
        return 5;
    }
    printf("disktest: %d KiB and %d files right, %u ms to write, %u ms to read\n", kib, files,
           (u32)(written - start), (u32)(wolf_millis() - written));
    return 0;
}
