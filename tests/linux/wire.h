/* Wayland's messages, said and heard: what the programs with windows here have in
 * common. Whoever takes this in says in `told` what a message means. */
#pragma once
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

static int line, wrong;
static int files[8], file_count;
static uint32_t out[256];
static void ask(int right, const char *what, int at)
{
    if (right) return;
    wrong++;
    printf("line %d: %s (errno %d)\n", at, what, errno);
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
static void told(uint32_t object, uint32_t code, uint32_t *w);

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
/* Reach who shows the windows. */
static int reach(void)
{
    struct sockaddr_un there = {.sun_family = AF_UNIX};
    const char *folder = getenv("XDG_RUNTIME_DIR"), *name = getenv("WAYLAND_DISPLAY");
    snprintf(there.sun_path, sizeof there.sun_path, "%s/%s", folder ? folder : "", name ? name : "");
    line = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (connect(line, (struct sockaddr *)&there, sizeof there)) {
        perror(there.sun_path);
        return 0;
    }
    return 1;
}
