/* What Linux programs rely on of sockets, `epoll` and timers, all within this
 * machine: streams and letters by 127.0.0.1, Unix sockets, pairs, and what is
 * told of them; of changed files, and of what `/proc` says. It is run on Linux too, so what it expects is what Linux does.
 * It ends with 44. */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/eventfd.h>
#include <sys/inotify.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/statfs.h>
#include <sys/timerfd.h>
#include <sys/uio.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static _Atomic int asked, wrong;
#define ASK(what) ask((what) != 0, #what, __LINE__)
static void ask(int is, const char *what, int line)
{
    asked++;
    if (is) return;
    wrong++;
    printf("net: line %d: %s (errno %d)\n", line, what, errno);
    fflush(stdout);
}
#define FAILS(what, why) (errno = 0, (what) == -1 && errno == (why))

static struct sockaddr_in here(int port)
{
    struct sockaddr_in at = {.sin_family = AF_INET, .sin_port = htons(port), .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    return at;
}
static int port_of(int number)
{
    struct sockaddr_in at;
    socklen_t size = sizeof at;
    return getsockname(number, (struct sockaddr *)&at, &size) == 0 && size == sizeof at && at.sin_family == AF_INET ? ntohs(at.sin_port) : -1;
}
static long now(void)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

/* A server that sends everything back, until the other has said all. */
static void *echo(void *listener)
{
    for (int n = 0; n < 2; n++) {
        struct sockaddr_in who;
        socklen_t size = sizeof who;
        int one = accept(*(int *)listener, (struct sockaddr *)&who, &size);
        ASK(one >= 0 && size == sizeof who && who.sin_addr.s_addr == htonl(INADDR_LOOPBACK) && who.sin_port != 0);
        char part[3000];
        long count;
        while ((count = recv(one, part, sizeof part, 0)) > 0)
            for (long done = 0, more; done < count; done += more)
                if ((more = send(one, part + done, count - done, 0)) <= 0) break;
        ASK(count == 0);
        close(one);
    }
    return NULL;
}

static void streams(void)
{
    int listener = socket(AF_INET, SOCK_STREAM, 0), yes = 1;
    struct sockaddr_in at = here(0);
    ASK(listener >= 0 && setsockopt(listener, SOL_SOCKET, SO_REUSEADDR, &yes, sizeof yes) == 0);
    ASK(bind(listener, (struct sockaddr *)&at, sizeof at) == 0 && listen(listener, 5) == 0);
    int port = port_of(listener);
    ASK(port > 0);
    int is = 0;
    socklen_t size = sizeof is;
    ASK(getsockopt(listener, SOL_SOCKET, SO_ACCEPTCONN, &is, &size) == 0 && is == 1 && size == sizeof is);
    int other = socket(AF_INET, SOCK_STREAM, 0);
    at = here(port);
    ASK(FAILS(bind(other, (struct sockaddr *)&at, sizeof at), EADDRINUSE));
    close(other);
    pthread_t thread;
    ASK(pthread_create(&thread, NULL, echo, &listener) == 0);
    for (int round = 0; round < 2; round++) {
        int one = socket(AF_INET, SOCK_STREAM | SOCK_CLOEXEC, IPPROTO_TCP);
        ASK(fcntl(one, F_GETFD) == FD_CLOEXEC);
        ASK(FAILS(send(one, "x", 1, MSG_NOSIGNAL), EPIPE) && FAILS(recv(one, &yes, 1, 0), ENOTCONN));
        ASK(connect(one, (struct sockaddr *)&at, sizeof at) == 0);
        ASK(FAILS(connect(one, (struct sockaddr *)&at, sizeof at), EISCONN));
        ASK(setsockopt(one, IPPROTO_TCP, TCP_NODELAY, &yes, sizeof yes) == 0);
        struct sockaddr_in who;
        size = sizeof who;
        ASK(getpeername(one, (struct sockaddr *)&who, &size) == 0 && ntohs(who.sin_port) == port);
        /* More than is under way at once, in both directions. */
        enum { MUCH = 300000 };
        static char out[MUCH], in[MUCH];
        for (int n = 0; n < MUCH; n++) out[n] = (char)(n * 11 / 3 + round);
        long given = 0, got = 0;
        fcntl(one, F_SETFL, O_NONBLOCK);
        while (got < MUCH) {
            struct pollfd p = {one, POLLIN | (given < MUCH ? POLLOUT : 0), 0};
            if (poll(&p, 1, 5000) <= 0) break;
            long count;
            if (p.revents & POLLOUT && (count = write(one, out + given, MUCH - given)) > 0) given += count;
            if (p.revents & POLLIN && (count = read(one, in + got, MUCH - got)) > 0) got += count;
        }
        ASK(got == MUCH && memcmp(in, out, MUCH) == 0);
        ASK(FAILS(recv(one, in, 1, 0), EAGAIN));
        fcntl(one, F_SETFL, 0);
        /* A look at what comes, all that is wanted, and in pieces. */
        ASK(send(one, "Wolf", 4, 0) == 4 && recv(one, in, 2, MSG_PEEK) == 2 && memcmp(in, "Wo", 2) == 0);
        ASK(send(one, "OS here", 7, 0) == 7 && recv(one, in, 11, MSG_WAITALL) == 11 && memcmp(in, "WolfOS here", 11) == 0);
        struct iovec parts[2] = {{"two ", 4}, {"parts", 5}};
        struct msghdr letter = {.msg_iov = parts, .msg_iovlen = 2};
        ASK(sendmsg(one, &letter, 0) == 9);
        struct iovec back[2] = {{in, 3}, {in + 100, 50}};
        letter.msg_iov = back;
        ASK(recvmsg(one, &letter, 0) == 9 && memcmp(in, "two", 3) == 0 && memcmp(in + 100, " parts", 6) == 0 && letter.msg_flags == 0);
        /* No longer than one is patient. */
        struct timeval patience = {0, 50000};
        ASK(setsockopt(one, SOL_SOCKET, SO_RCVTIMEO, &patience, sizeof patience) == 0);
        long begin = now();
        ASK(FAILS(recv(one, in, 1, 0), EAGAIN) && now() - begin >= 40 && now() - begin < 2000);
        ASK(shutdown(one, SHUT_WR) == 0 && recv(one, in, 1, 0) == 0);
        ASK(FAILS(send(one, "x", 1, MSG_NOSIGNAL), EPIPE));
        close(one);
    }
    pthread_join(thread, NULL);
    close(listener);
    int one = socket(AF_INET, SOCK_STREAM, 0);
    ASK(FAILS(connect(one, (struct sockaddr *)&at, sizeof at), ECONNREFUSED));
    ASK(FAILS(getpeername(one, (struct sockaddr *)&at, &size), ENOTCONN));
    close(one);
    struct stat about;
    one = socket(AF_INET, SOCK_STREAM, 0);
    ASK(one >= 0 && fstat(one, &about) == 0 && S_ISSOCK(about.st_mode));
    close(one);
    ASK(FAILS(socket(AF_INET, SOCK_STREAM, IPPROTO_UDP), EPROTONOSUPPORT));
    int ends[2];
    ASK(pipe(ends) == 0 && FAILS(listen(ends[0], 1), ENOTSOCK) && close(ends[0]) == 0 && close(ends[1]) == 0);
    ASK(FAILS(connect(99, (struct sockaddr *)&at, sizeof at), EBADF));
}

static void letters(void)
{
    int one = socket(AF_INET, SOCK_DGRAM, 0), two = socket(AF_INET, SOCK_DGRAM, 0);
    struct sockaddr_in at = here(0), who;
    socklen_t size = sizeof who;
    ASK(bind(one, (struct sockaddr *)&at, sizeof at) == 0);
    at = here(port_of(one));
    char text[100];
    /* Each is whole, however little one reads. */
    ASK(sendto(two, "first", 5, 0, (struct sockaddr *)&at, sizeof at) == 5 && sendto(two, "", 0, 0, (struct sockaddr *)&at, sizeof at) == 0);
    ASK(sendto(two, "third one", 9, 0, (struct sockaddr *)&at, sizeof at) == 9);
    ASK(recvfrom(one, text, 3, 0, (struct sockaddr *)&who, &size) == 3 && memcmp(text, "fir", 3) == 0 && size == sizeof who);
    ASK(ntohs(who.sin_port) == port_of(two) && who.sin_addr.s_addr == htonl(INADDR_LOOPBACK));
    ASK(recv(one, text, sizeof text, 0) == 0);
    ASK(recv(one, text, 5, MSG_TRUNC | MSG_PEEK) == 9 && recv(one, text, sizeof text, MSG_DONTWAIT) == 9);
    ASK(FAILS(recv(one, text, sizeof text, MSG_DONTWAIT), EAGAIN));
    /* Several at once, and an answer to who asked. */
    ASK(connect(two, (struct sockaddr *)&at, sizeof at) == 0);
    struct iovec parts[2] = {{"one", 3}, {"other", 5}};
    struct mmsghdr all[2] = {{.msg_hdr = {.msg_iov = parts, .msg_iovlen = 1}}, {.msg_hdr = {.msg_iov = parts + 1, .msg_iovlen = 1}}};
    ASK(sendmmsg(two, all, 2, 0) == 2 && all[0].msg_len == 3 && all[1].msg_len == 5);
    ASK(recvfrom(one, text, sizeof text, 0, (struct sockaddr *)&who, &size) == 3 && recv(one, text, sizeof text, 0) == 5);
    ASK(sendto(one, "yes", 3, 0, (struct sockaddr *)&who, size) == 3 && read(two, text, sizeof text) == 3);
    /* Nobody else is heard by one that has a partner. */
    int three = socket(AF_INET, SOCK_DGRAM, 0);
    struct sockaddr_in second = here(port_of(two));
    ASK(sendto(three, "me", 2, 0, (struct sockaddr *)&second, sizeof second) == 2);
    ASK(FAILS(recv(two, text, sizeof text, MSG_DONTWAIT), EAGAIN));
    ASK(FAILS(send(three, "x", 1, 0), EDESTADDRREQ));
    /* Nobody there. */
    close(one);
    ASK(send(two, "gone", 4, 0) == 4 && FAILS(recv(two, text, sizeof text, 0), ECONNREFUSED));
    close(two);
    close(three);
}

/* Say `text`, with open files. */
static ssize_t say_with(int to, const char *text, const int *files, int count)
{
    char control[CMSG_SPACE(4 * sizeof(int))] = {0};
    struct iovec piece = {(void *)text, strlen(text)};
    struct msghdr message = {.msg_iov = &piece, .msg_iovlen = 1, .msg_control = control, .msg_controllen = CMSG_SPACE(count * sizeof(int))};
    struct cmsghdr *head = CMSG_FIRSTHDR(&message);
    *head = (struct cmsghdr){.cmsg_level = SOL_SOCKET, .cmsg_type = SCM_RIGHTS, .cmsg_len = CMSG_LEN(count * sizeof(int))};
    memcpy(CMSG_DATA(head), files, count * sizeof(int));
    return sendmsg(to, &message, 0);
}
/* Hear so much; the files that came, and how many. */
static ssize_t hear_with(int from, char *text, size_t size, int *files, int *count, int room, int *flags)
{
    char control[CMSG_SPACE(4 * sizeof(int))];
    struct iovec piece = {text, size};
    struct msghdr message = {.msg_iov = &piece, .msg_iovlen = 1, .msg_control = control, .msg_controllen = room ? CMSG_SPACE(room * sizeof(int)) : 0};
    ssize_t length = recvmsg(from, &message, MSG_CMSG_CLOEXEC);
    struct cmsghdr *head = CMSG_FIRSTHDR(&message);
    *count = 0;
    if (head && head->cmsg_level == SOL_SOCKET && head->cmsg_type == SCM_RIGHTS) {
        *count = (head->cmsg_len - CMSG_LEN(0)) / sizeof(int);
        memcpy(files, CMSG_DATA(head), *count * sizeof(int));
    }
    *flags = message.msg_flags;
    return length;
}
/* Open files go with what is said to the other end. */
static void files_sent(void)
{
    int ends[2], hole[2], came[4], count, flags;
    char text[32] = "";
    ASK(socketpair(AF_UNIX, SOCK_STREAM, 0, ends) == 0 && pipe(hole) == 0);
    ASK(write(ends[0], "one", 3) == 3 && say_with(ends[0], "two", hole, 2) == 3 && say_with(ends[0], "three", hole, 1) == 5);
    close(hole[1]);
    /* What was said before is heard with it, but nothing of the next one. */
    ASK(hear_with(ends[1], text, 32, came, &count, 4, &flags) >= 3 && !memcmp(text, "one", 3));
    if (!count) ASK(hear_with(ends[1], text, 32, came, &count, 4, &flags) == 3 && !memcmp(text, "two", 3));
    ASK(count == 2 && !(flags & MSG_CTRUNC) && fcntl(came[1], F_GETFD) == FD_CLOEXEC);
    /* It is the same pipe, open as long as that one is. */
    ASK(write(came[1], "deep", 4) == 4 && read(hole[0], text, 32) == 4 && !memcmp(text, "deep", 4));
    ASK(close(came[1]) == 0 && read(came[0], text, 32) == 0 && close(came[0]) == 0);
    /* Without room for them they are let go, which is told. */
    ASK(hear_with(ends[1], text, 32, came, &count, 0, &flags) == 5 && count == 0 && (flags & MSG_CTRUNC));
    close(hole[0]);
    int file = memfd_create("sent", 0);
    ASK(write(file, "shared", 6) == 6 && say_with(ends[1], "x", &file, 1) == 1 && close(file) == 0);
    ASK(hear_with(ends[0], text, 1, came, &count, 4, &flags) == 1 && count == 1 && pread(came[0], text, 6, 0) == 6 && !memcmp(text, "shared", 6));
    close(came[0]);
    int none = 999;
    ASK(FAILS(say_with(ends[0], "x", &none, 1), EBADF));
    close(ends[0]);
    close(ends[1]);
}

static void unix_ones(void)
{
    int both[2];
    ASK(socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, both) == 0);
    /* With another process at the other end. */
    pid_t child = fork();
    if (child == 0) {
        close(both[0]);
        char text[8];
        long count = read(both[1], text, sizeof text);
        for (long n = 0; n < count; n++) text[n] -= 32;
        _exit(write(both[1], text, count) == 4 ? 7 : 1);
    }
    close(both[1]);
    char text[100];
    int status = 0;
    ASK(write(both[0], "wolf", 4) == 4 && read(both[0], text, 4) == 4 && memcmp(text, "WOLF", 4) == 0);
    ASK(read(both[0], text, 4) == 0 && waitpid(child, &status, 0) == child && WIFEXITED(status) && WEXITSTATUS(status) == 7);
    ASK(FAILS(send(both[0], "x", 1, MSG_NOSIGNAL), EPIPE));
    close(both[0]);
    /* By a name without a file. */
    int listener = socket(AF_UNIX, SOCK_STREAM, 0), one = socket(AF_UNIX, SOCK_STREAM | SOCK_NONBLOCK, 0);
    struct sockaddr_un at = {.sun_family = AF_UNIX, .sun_path = "\0wolfos-net-test"};
    socklen_t size = offsetof(struct sockaddr_un, sun_path) + 16;
    ASK(FAILS(connect(one, (struct sockaddr *)&at, size), ECONNREFUSED));
    ASK(bind(listener, (struct sockaddr *)&at, size) == 0 && listen(listener, 1) == 0);
    close(one);
    one = socket(AF_UNIX, SOCK_STREAM, 0);
    ASK(connect(one, (struct sockaddr *)&at, size) == 0);
    int two = accept4(listener, NULL, NULL, SOCK_NONBLOCK);
    ASK(two >= 0 && fcntl(two, F_GETFL) & O_NONBLOCK && FAILS(read(two, text, 1), EAGAIN));
    struct sockaddr_un who;
    socklen_t length = sizeof who;
    ASK(getpeername(one, (struct sockaddr *)&who, &length) == 0 && length == size && memcmp(&who, &at, size) == 0);
    int count = 0;
    ASK(write(one, "12345", 5) == 5 && ioctl(two, FIONREAD, &count) == 0 && count == 5);
    close(one);
    ASK(read(two, text, sizeof text) == 5 && read(two, text, sizeof text) == 0);
    close(two);
    close(listener);
    struct sockaddr_un file = {.sun_family = AF_UNIX, .sun_path = "nobody-here"};
    one = socket(AF_UNIX, SOCK_STREAM, 0);
    ASK(FAILS(connect(one, (struct sockaddr *)&file, sizeof file), ENOENT));
    close(one);
}

static void *later(void *number)
{
    usleep(30000);
    ASK(eventfd_write(*(int *)number, 1) == 0);
    return NULL;
}

static void events(void)
{
    int watch = epoll_create1(EPOLL_CLOEXEC), both[2], count = eventfd(0, EFD_NONBLOCK);
    struct epoll_event event = {.events = EPOLLIN, .data.u64 = 0x1122334455667788}, found[4];
    ASK(watch >= 0 && socketpair(AF_UNIX, SOCK_STREAM, 0, both) == 0);
    ASK(epoll_wait(watch, found, 4, 0) == 0);
    ASK(epoll_ctl(watch, EPOLL_CTL_ADD, both[0], &event) == 0 && FAILS(epoll_ctl(watch, EPOLL_CTL_ADD, both[0], &event), EEXIST));
    ASK(FAILS(epoll_ctl(watch, EPOLL_CTL_DEL, count, NULL), ENOENT) && FAILS(epoll_ctl(watch, EPOLL_CTL_ADD, watch, &event), EINVAL));
    ASK(epoll_wait(watch, found, 4, 20) == 0);
    /* As long as there is something. */
    char text[10];
    ASK(write(both[1], "ab", 2) == 2);
    for (int n = 0; n < 2; n++) {
        ASK(epoll_wait(watch, found, 4, 1000) == 1 && found[0].events == EPOLLIN && found[0].data.u64 == 0x1122334455667788);
        ASK(read(both[0], text, 1) == 1);
    }
    ASK(epoll_wait(watch, found, 4, 0) == 0);
    /* Only when something comes. */
    event.events = EPOLLIN | EPOLLOUT | EPOLLET | EPOLLRDHUP;
    event.data.u32 = 5;
    ASK(epoll_ctl(watch, EPOLL_CTL_MOD, both[0], &event) == 0);
    ASK(epoll_wait(watch, found, 4, 1000) == 1 && found[0].events == EPOLLOUT && epoll_wait(watch, found, 4, 0) == 0);
    ASK(write(both[1], "cd", 2) == 2 && epoll_wait(watch, found, 4, 1000) == 1 && found[0].events & EPOLLIN);
    ASK(epoll_wait(watch, found, 4, 20) == 0);
    ASK(write(both[1], "e", 1) == 1 && epoll_wait(watch, found, 4, 1000) == 1 && read(both[0], text, 10) == 3);
    close(both[1]);
    ASK(epoll_wait(watch, found, 4, 1000) == 1 && (found[0].events & (EPOLLIN | EPOLLRDHUP | EPOLLHUP)) == (EPOLLIN | EPOLLRDHUP | EPOLLHUP));
    close(both[0]);
    ASK(epoll_wait(watch, found, 4, 0) == 0);
    /* Once, until it is asked for again; woken by another thread. */
    event.events = EPOLLIN | EPOLLONESHOT;
    ASK(epoll_ctl(watch, EPOLL_CTL_ADD, count, &event) == 0);
    pthread_t thread;
    ASK(pthread_create(&thread, NULL, later, &count) == 0);
    ASK(epoll_wait(watch, found, 4, 5000) == 1 && found[0].data.u32 == 5 && epoll_wait(watch, found, 4, 0) == 0);
    ASK(pthread_join(thread, NULL) == 0 && epoll_ctl(watch, EPOLL_CTL_MOD, count, &event) == 0 && epoll_wait(watch, found, 4, 0) == 1);
    /* A counter nobody reads tells of every number: event loops wake each
     * other so. */
    event.events = EPOLLIN | EPOLLET;
    ASK(epoll_ctl(watch, EPOLL_CTL_MOD, count, &event) == 0 && epoll_wait(watch, found, 4, 0) == 1 && epoll_wait(watch, found, 4, 0) == 0);
    ASK(eventfd_write(count, 1) == 0 && epoll_wait(watch, found, 4, 0) == 1);
    ASK(epoll_ctl(watch, EPOLL_CTL_DEL, count, NULL) == 0 && epoll_wait(watch, found, 4, 0) == 0);
    /* Timers. */
    int timer = timerfd_create(CLOCK_MONOTONIC, TFD_NONBLOCK);
    struct itimerspec when = {{0, 20000000}, {0, 30000000}}, left;
    unsigned long times = 0;
    ASK(timer >= 0 && FAILS(read(timer, &times, 8), EAGAIN) && timerfd_settime(timer, 0, &when, NULL) == 0);
    ASK(timerfd_gettime(timer, &left) == 0 && left.it_interval.tv_nsec == 20000000 && left.it_value.tv_nsec > 0 && left.it_value.tv_nsec <= 30000000);
    event.events = EPOLLIN;
    long begin = now();
    ASK(epoll_ctl(watch, EPOLL_CTL_ADD, timer, &event) == 0 && epoll_wait(watch, found, 4, 5000) == 1 && now() - begin >= 20);
    usleep(50000);
    ASK(read(timer, &times, 8) == 8 && times >= 2 && times < 100);
    memset(&when, 0, sizeof when);
    ASK(timerfd_settime(timer, 0, &when, &left) == 0 && left.it_interval.tv_nsec == 20000000);
    usleep(30000);
    ASK(FAILS(read(timer, &times, 8), EAGAIN));
    close(timer);
    /* One within another, and files that nobody has to wait for. */
    int outer = epoll_create1(0), file = open("net.tmp", O_CREAT | O_RDWR, 0600);
    ASK(FAILS(epoll_ctl(watch, EPOLL_CTL_ADD, file, &event), EPERM));
    ASK(epoll_ctl(watch, EPOLL_CTL_ADD, count, &event) == 0 && epoll_ctl(outer, EPOLL_CTL_ADD, watch, &event) == 0 && epoll_wait(outer, found, 4, 0) == 1);
    ASK(FAILS(epoll_ctl(watch, EPOLL_CTL_ADD, outer, &event), ELOOP));
    ASK(unlink("net.tmp") == 0);
    close(file);
    close(outer);
    close(count);
    close(watch);
}

/* One thread serves several at once, as event loops do. */
static void *caller(void *port)
{
    struct sockaddr_in at = here(*(int *)port);
    int one = socket(AF_INET, SOCK_STREAM, 0);
    char text[20];
    ASK(connect(one, (struct sockaddr *)&at, sizeof at) == 0);
    for (int n = 0; n < 20; n++) {
        int length = sprintf(text, "%d", n * n);
        ASK(send(one, text, length + 1, 0) == length + 1 && recv(one, text, sizeof text, 0) > 0 && atoi(text) == n * n + 1);
    }
    close(one);
    return NULL;
}
static void loop(void)
{
    int listener = socket(AF_INET, SOCK_STREAM | SOCK_NONBLOCK, 0), watch = epoll_create1(0), ends = 0, served = 0;
    struct sockaddr_in at = here(0);
    ASK(bind(listener, (struct sockaddr *)&at, sizeof at) == 0 && listen(listener, 8) == 0);
    int port = port_of(listener);
    struct epoll_event event = {.events = EPOLLIN | EPOLLET, .data.fd = listener}, found[8];
    ASK(epoll_ctl(watch, EPOLL_CTL_ADD, listener, &event) == 0);
    pthread_t all[4];
    for (int n = 0; n < 4; n++) ASK(pthread_create(&all[n], NULL, caller, &port) == 0);
    while (ends < 4) {
        int count = epoll_wait(watch, found, 8, 5000);
        if (count <= 0) break;
        for (int n = 0; n < count; n++) {
            int one = found[n].data.fd;
            if (one == listener) {
                while ((one = accept4(listener, NULL, NULL, SOCK_NONBLOCK)) >= 0) {
                    event.data.fd = one;
                    ASK(epoll_ctl(watch, EPOLL_CTL_ADD, one, &event) == 0);
                }
                continue;
            }
            char text[20];
            long length;
            while ((length = read(one, text, sizeof text)) > 0) {
                served++;
                length = sprintf(text, "%d", atoi(text) + 1) + 1;
                if (write(one, text, length) != length) break;
            }
            if (length == 0) {
                close(one);
                ends++;
            }
        }
    }
    ASK(ends == 4 && served == 80);
    for (int n = 0; n < 4; n++) pthread_join(all[n], NULL);
    close(listener);
    close(watch);
}

/* What `inotify` told of `name` until `last` came, or 0 after five seconds. */
static unsigned heard(int notes, int watch, const char *name, unsigned last)
{
    unsigned all = 0;
    struct pollfd one = {.fd = notes, .events = POLLIN};
    while (!(all & last)) {
        if (poll(&one, 1, 5000) != 1 || one.revents != POLLIN) return 0;
        _Alignas(struct inotify_event) char room[4096];
        long count = read(notes, room, sizeof room);
        if (count <= 0) return 0;
        for (long at = 0; at < count;) {
            struct inotify_event *event = (void *)(room + at);
            if (event->wd == watch && strcmp(event->len ? event->name : "", name) == 0) all |= event->mask;
            at += sizeof *event + event->len;
        }
    }
    return all;
}
static void put(const char *path, const char *text)
{
    int file = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0644);
    ASK(file >= 0 && write(file, text, strlen(text)) == (long)strlen(text) && close(file) == 0);
}

static void changes(void)
{
    const unsigned wants = IN_CREATE | IN_DELETE | IN_MODIFY | IN_CLOSE_WRITE | IN_DELETE_SELF;
    ASK(FAILS(inotify_init1(1), EINVAL));
    int notes = inotify_init1(IN_CLOEXEC);
    ASK(notes >= 0 && mkdir("watched", 0755) == 0);
    put("watched/old", "one");
    ASK(FAILS(inotify_add_watch(notes, "nothing", wants), ENOENT));
    ASK(FAILS(inotify_add_watch(notes, "watched", 0), EINVAL));
    ASK(FAILS(inotify_add_watch(notes, "watched/old", wants | IN_ONLYDIR), ENOTDIR));
    int folder = inotify_add_watch(notes, "watched", wants);
    ASK(folder > 0 && inotify_add_watch(notes, "watched", wants) == folder);
    int file = inotify_add_watch(notes, "watched/old", IN_DELETE_SELF);
    ASK(file > folder);
    struct pollfd one = {.fd = notes, .events = POLLIN};
    ASK(poll(&one, 1, 0) == 0);
    put("watched/new", "text");
    ASK(heard(notes, folder, "new", IN_CLOSE_WRITE) & IN_CREATE);
    put("watched/old", "another");
    ASK(heard(notes, folder, "old", IN_CLOSE_WRITE) & IN_MODIFY);
    ASK(mkdir("watched/in", 0755) == 0 && heard(notes, folder, "in", IN_CREATE) == (IN_CREATE | IN_ISDIR));
    ASK(rmdir("watched/in") == 0 && heard(notes, folder, "in", IN_DELETE) == (IN_DELETE | IN_ISDIR));
    /* What another process does is told too. */
    pid_t child = fork();
    if (child == 0) _exit(unlink("watched/new") ? 1 : 0);
    int how;
    ASK(waitpid(child, &how, 0) == child && how == 0 && heard(notes, folder, "new", IN_DELETE) == IN_DELETE);
    ASK(unlink("watched/old") == 0 && heard(notes, file, "", IN_IGNORED) == (IN_DELETE_SELF | IN_IGNORED));
    ASK(FAILS(inotify_rm_watch(notes, file), EINVAL));
    ASK(inotify_rm_watch(notes, folder) == 0 && heard(notes, folder, "", IN_IGNORED) & IN_IGNORED);
    ASK(FAILS(inotify_rm_watch(0, folder), EINVAL));
    ASK(close(notes) == 0 && rmdir("watched") == 0);
}

/* A file of `/proc`, whole. */
static const char *all_of(const char *path)
{
    static char room[1 << 16];
    int file = open(path, O_RDONLY);
    long count = 0, more;
    while (file >= 0 && (more = read(file, room + count, sizeof room - 1 - count)) > 0) count += more;
    if (file >= 0) close(file);
    room[count] = 0;
    return room;
}
static void told(void)
{
    struct stat about;
    ASK(stat("/proc/self/status", &about) == 0 && S_ISREG(about.st_mode) && about.st_size == 0);
    ASK(stat("/proc/self", &about) == 0 && S_ISDIR(about.st_mode));
    const char *status = all_of("/proc/self/status"), *pid = strstr(status, "\nPid:\t");
    int number = 0, parent = 0;
    ASK(pid && sscanf(pid, " Pid: %d PPid: %d", &number, &parent) == 2 && number == getpid() && parent == getppid());
    ASK(strstr(all_of("/proc/mounts"), " / ") && strstr(all_of("/proc/self/mountinfo"), " / / "));
    ASK(strncmp(all_of("/proc/meminfo"), "MemTotal:", 9) == 0 && strncmp(all_of("/proc/cpuinfo"), "processor\t: 0\n", 14) == 0);
    ASK(sscanf(all_of("/proc/self/stat"), "%d (", &number) == 1 && number == getpid());
    ASK(strstr(all_of("/proc/self/cmdline"), "net"));
    /* Where this function is may be read and run. */
    unsigned long from, to, place = (unsigned long)told;
    char can[5];
    int found = 0;
    for (const char *at = all_of("/proc/self/maps"); at && sscanf(at, "%lx-%lx %4s", &from, &to, can) == 3; at = strchr(at, '\n'), at = at ? at + 1 : at)
        found |= from <= place && place < to && strcmp(can, "r-xp") == 0;
    ASK(found);
    ASK(FAILS(open("/proc/nothing", O_RDONLY), ENOENT));
    /* Room on the volume. */
    struct statfs volume, same;
    ASK(statfs(".", &volume) == 0 && volume.f_bsize > 0 && 0 < volume.f_bavail && volume.f_bavail < volume.f_blocks);
    int file = open(".", O_RDONLY);
    ASK(fstatfs(file, &same) == 0 && same.f_blocks == volume.f_blocks && same.f_type == volume.f_type && close(file) == 0);
    ASK(statfs("/proc", &volume) == 0 && volume.f_type == 0x9fa0 && FAILS(statfs("nothing", &volume), ENOENT));
    /* New mounts can be waited for. */
    int watch = epoll_create1(0);
    struct epoll_event event = {.events = EPOLLIN | EPOLLET};
    file = open("/proc/self/mountinfo", O_RDONLY);
    ASK(epoll_ctl(watch, EPOLL_CTL_ADD, file, &event) == 0 && close(file) == 0 && close(watch) == 0);
}

int main(void)
{
    setvbuf(stdout, NULL, _IOLBF, 0);
    signal(SIGPIPE, SIG_DFL);
    streams();
    letters();
    unix_ones();
    files_sent();
    events();
    loop();
    changes();
    told();
    printf("net: %d questions, %d wrong\n", asked, wrong);
    return wrong ? 1 : 44;
}
