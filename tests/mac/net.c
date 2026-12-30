/* Sockets, `kqueue` and names, as a program for macOS has them, for
 * scripts/qemu_desktop_mac_smoke.py and scripts/mac_net_smoke.py:
 *   net                              all within this machine; ends with 50
 *   net HOST STREAMS LETTERS CLOSED  calls others and is called; ends with 51
 *   net NAME NOBODY                  looks a name up, and calls it; ends with 52
 * If something is wrong it says where, and ends with 1. */
#include "mac.h"

typedef unsigned int socklen_t;
struct sockaddr { uint8_t sa_len, sa_family; char sa_data[14]; };
struct sockaddr_in { uint8_t sin_len, sin_family; uint16_t sin_port; uint32_t sin_addr; char sin_zero[8]; };
struct sockaddr_in6 { uint8_t sin6_len, sin6_family; uint16_t sin6_port; uint32_t flow; uint8_t sin6_addr[16]; uint32_t scope; };
struct sockaddr_un { uint8_t sun_len, sun_family; char sun_path[104]; };
struct iovec { void *base; size_t length; };
struct msghdr { void *name; socklen_t name_length; struct iovec *pieces; int count; void *more; socklen_t more_length; int flags; };
struct addrinfo { int ai_flags, ai_family, ai_socktype, ai_protocol; socklen_t ai_addrlen; char *ai_canonname; struct sockaddr *ai_addr; struct addrinfo *ai_next; };
struct kevent { uint64_t ident; short filter; unsigned short flags; uint32_t fflags; long data; void *udata; };
int socket(int, int, int), bind(int, const void *, socklen_t), listen(int, int), accept(int, void *, socklen_t *), connect(int, const void *, socklen_t);
int getsockname(int, void *, socklen_t *), getpeername(int, void *, socklen_t *), shutdown(int, int), socketpair(int, int, int, int *);
int setsockopt(int, int, int, const void *, socklen_t), getsockopt(int, int, int, void *, socklen_t *);
ssize_t send(int, const void *, size_t, int), recv(int, void *, size_t, int), sendto(int, const void *, size_t, int, const void *, socklen_t);
ssize_t recvfrom(int, void *, size_t, int, void *, socklen_t *), sendmsg(int, const struct msghdr *, int), recvmsg(int, struct msghdr *, int);
int kqueue(void), kevent(int, const struct kevent *, int, struct kevent *, int, const struct timespec *);
int getaddrinfo(const char *, const char *, const struct addrinfo *, struct addrinfo **), getnameinfo(const void *, socklen_t, char *, socklen_t, char *, socklen_t, int);
void freeaddrinfo(struct addrinfo *);
const char *gai_strerror(int), *inet_ntop(int, const void *, char *, socklen_t);
int inet_pton(int, const char *, void *);
uint32_t inet_addr(const char *);
enum { AF_UNIX = 1, AF_INET = 2, AF_INET6 = 30, SOCK_STREAM = 1, SOCK_DGRAM = 2, SOL_SOCKET = 0xffff, SO_ERROR = 0x1007, SO_RCVTIMEO = 0x1006, SO_NOSIGPIPE = 0x1022 };
enum { ECONNREFUSED = 61, EINPROGRESS = 36, ENOTCONN = 57, EPIPE = 32, EAFNOSUPPORT = 47, EDESTADDRREQ = 39 };
enum { READS = -1, WRITES = -2, TIMER = -7, USER = -10, ADD = 1, DELETE = 2, ONCE = 0x10, CLEAR = 0x20, RECEIPT = 0x40, FAILED = 0x4000, ENDED = 0x8000, TRIGGER = 0x1000000 };

#define MUST(what) do { if (!(what)) failed(__LINE__, #what); } while (0)
static void failed(int line, const char *what)
{
    int why = errno;
    fprintf(stderr, "net: line %d: %s: %s\n", line, what, strerror(why));
    _exit(1);
}
static int same(const char *a, const char *b) { return strcmp(a, b) == 0; }
int usleep(uint32_t);
#define FAILS(what, why) (errno = 0, (what) == -1 && errno == (why))
static uint16_t swapped(int port) { return (uint16_t)(port << 8 | port >> 8); }
static struct sockaddr_in at(const char *host, int port)
{
    struct sockaddr_in there = {sizeof there, AF_INET, swapped(port), 0, {0}};
    if (host) MUST(inet_pton(AF_INET, host, &there.sin_addr) == 1);
    return there;
}
static long all(int from, char *to, long room)
{
    long got = 0, count;
    while (got < room && (count = recv(from, to + got, room - got, 0)) > 0) got += count;
    return got;
}

static void *echo(void *listener)
{
    struct sockaddr_in who;
    for (int n = 0; n < 2; n++) {
        socklen_t size = sizeof who;
        int one = accept(*(int *)listener, &who, &size);
        MUST(one >= 0 && size == 16 && who.sin_len == 16 && who.sin_family == AF_INET && who.sin_addr == inet_addr("127.0.0.1"));
        char part[3000];
        for (long count; (count = read(one, part, sizeof part)) > 0;) MUST(write(one, part, count) == count);
        close(one);
    }
    return NULL;
}
static int listener_at(struct sockaddr_in *own)
{
    int listener = socket(AF_INET, SOCK_STREAM, 0), yes = 1;
    socklen_t size = sizeof *own;
    *own = at("127.0.0.1", 0);
    MUST(listener >= 0 && setsockopt(listener, SOL_SOCKET, 4, &yes, sizeof yes) == 0);
    MUST(bind(listener, own, sizeof *own) == 0 && listen(listener, 8) == 0 && getsockname(listener, own, &size) == 0 && own->sin_port != 0);
    return listener;
}

static void streams(void)
{
    struct sockaddr_in there, who;
    socklen_t size = sizeof who;
    int listener = listener_at(&there), one = socket(AF_INET, SOCK_STREAM, 0), what = -1;
    pthread_t thread;
    MUST(pthread_create(&thread, NULL, echo, &listener) == 0);
    MUST(connect(one, &there, sizeof there) == 0 && getpeername(one, &who, &size) == 0 && who.sin_port == there.sin_port);
    static char out[50000], in[50000];
    for (int n = 0; n < 50000; n++) out[n] = (char)(n % 251);
    for (long done = 0; done < 50000; done += 5000) {
        MUST(send(one, out + done, 5000, 0) == 5000);
        MUST(all(one, in + done, 5000) == 5000);
    }
    MUST(memcmp(in, out, 50000) == 0 && shutdown(one, 1) == 0 && recv(one, in, 1, 0) == 0);
    size = sizeof what;
    MUST(getsockopt(one, SOL_SOCKET, 0x1008, &what, &size) == 0 && what == SOCK_STREAM && FAILS(getsockopt(one, SOL_SOCKET, 1, &what, &size), 42));
    close(one);

    /* Without waiting, and all by `kqueue`. */
    int queue = kqueue();
    one = socket(AF_INET, SOCK_STREAM, 0);
    MUST(queue >= 0 && fcntl(one, F_SETFL, O_NONBLOCK) == 0);
    MUST(connect(one, &there, sizeof there) == 0 || errno == EINPROGRESS);
    struct kevent wants[2] = {{one, READS, ADD | CLEAR | RECEIPT, 0, 0, "reads"}, {one, WRITES, ADD | ONCE, 0, 0, "writes"}}, found[4];
    MUST(kevent(queue, wants, 1, found, 4, NULL) == 1 && found[0].flags & FAILED && found[0].data == 0);
    MUST(kevent(queue, wants + 1, 1, found, 1, NULL) == 1 && found[0].filter == WRITES && same(found[0].udata, "writes"));
    size = sizeof what;
    MUST(getsockopt(one, SOL_SOCKET, SO_ERROR, &what, &size) == 0 && what == 0 && FAILS(recv(one, in, 1, 0), EAGAIN));
    MUST(send(one, "events", 6, 0) == 6 && kevent(queue, NULL, 0, found, 4, NULL) == 1);
    MUST(found[0].ident == (uint64_t)one && found[0].filter == READS && found[0].data == 6 && same(found[0].udata, "reads") && !(found[0].flags & ENDED));
    struct timespec soon = {0, 30000000}, none = {0, 0};
    MUST(kevent(queue, NULL, 0, found, 4, &soon) == 0 && recv(one, in, 10, 0) == 6);
    MUST(shutdown(one, 1) == 0 && kevent(queue, NULL, 0, found, 4, NULL) == 1 && found[0].flags & ENDED);
    wants[0].flags = DELETE;
    MUST(kevent(queue, wants, 1, NULL, 0, NULL) == 0 && FAILS(kevent(queue, wants, 1, NULL, 0, NULL), ENOENT));
    close(one);
    MUST(pthread_join(thread, NULL) == 0 && close(listener) == 0);
    one = socket(AF_INET, SOCK_STREAM, 0);
    MUST(FAILS(connect(one, &there, sizeof there), ECONNREFUSED) && close(one) == 0);

    /* What the program reports itself, from another thread's view too. */
    struct kevent own = {7, USER, ADD | CLEAR, 0, 0, "own"}, now = {7, USER, ADD, TRIGGER | 5, 0, "own"};
    MUST(kevent(queue, &own, 1, NULL, 0, NULL) == 0 && kevent(queue, NULL, 0, found, 4, &none) == 0);
    MUST(kevent(queue, &now, 1, NULL, 0, NULL) == 0 && kevent(queue, NULL, 0, found, 4, NULL) == 1 && found[0].ident == 7 && found[0].fflags == 5);
    MUST(kevent(queue, NULL, 0, found, 4, &none) == 0);
    struct kevent timer = {1, TIMER, ADD, 0, 20, NULL};
    MUST(kevent(queue, &timer, 1, found, 4, NULL) == 1 && found[0].filter == TIMER && found[0].data >= 1);
    MUST(usleep(70000) == 0 && kevent(queue, NULL, 0, found, 4, NULL) == 1 && found[0].data >= 2);
    timer.filter = -5;
    MUST(FAILS(kevent(queue, &timer, 1, NULL, 0, NULL), 45) && close(queue) == 0 && FAILS(kevent(queue, NULL, 0, found, 1, &none), EBADF));
}

static void letters(void)
{
    int one = socket(AF_INET, SOCK_DGRAM, 0), other = socket(AF_INET, SOCK_DGRAM, 0);
    struct sockaddr_in own = at("127.0.0.1", 0), who;
    socklen_t size = sizeof own;
    char a[100];
    struct timeval soon = {0, 50000};
    MUST(bind(one, &own, sizeof own) == 0 && getsockname(one, &own, &size) == 0);
    MUST(sendto(other, "letter", 6, 0, &own, sizeof own) == 6);
    size = sizeof who;
    MUST(recvfrom(one, a, 3, 2, &who, &size) == 3 && size == 16 && who.sin_port != 0);
    struct iovec parts[2] = {{a, 2}, {a + 50, 2}};
    struct msghdr message = {&who, sizeof who, parts, 2, NULL, 0, 0};
    MUST(recvmsg(one, &message, 0) == 4 && a[1] == 'e' && a[51] == 't' && message.flags == 0x10 && message.name_length == 16);
    parts[0] = (struct iovec){"ba", 2};
    parts[1] = (struct iovec){"ck", 2};
    MUST(sendmsg(one, &message, 0) == 4 && recv(other, a, 100, 0) == 4 && memcmp(a, "back", 4) == 0);
    MUST(setsockopt(one, SOL_SOCKET, SO_RCVTIMEO, &soon, sizeof soon) == 0 && FAILS(recv(one, a, 100, 0), EAGAIN));
    MUST(FAILS(send(socket(AF_INET, SOCK_DGRAM, 0), "x", 1, 0), EDESTADDRREQ) && FAILS(socket(99, SOCK_DGRAM, 0), EAFNOSUPPORT));
    MUST(close(one) == 0 && close(other) == 0);
}

static void near(void)
{
    struct sockaddr_un own = {sizeof own, AF_UNIX, "socket"}, who;
    socklen_t size = sizeof who;
    int listener = socket(AF_UNIX, SOCK_STREAM, 0), one = socket(AF_UNIX, SOCK_STREAM, 0), both[2], yes = 1, status;
    char a[10];
    MUST(bind(listener, &own, sizeof own) == 0 && listen(listener, 1) == 0 && connect(one, &own, sizeof own) == 0);
    int other = accept(listener, &who, &size);
    MUST(other >= 0 && write(one, "near", 4) == 4 && read(other, a, 10) == 4);
    size = sizeof who;
    MUST(getpeername(one, &who, &size) == 0 && who.sun_family == AF_UNIX && same(who.sun_path, "socket"));
    MUST(close(one) == 0 && close(other) == 0 && close(listener) == 0);
    /* On a Mac there is a file now; here the name was only the socket's. */
    MUST(unlink("socket") == 0 || errno == ENOENT);

    /* Writing where nobody reads: a signal, unless it is told not to. */
    MUST(socketpair(AF_UNIX, SOCK_STREAM, 0, both) == 0 && close(both[1]) == 0);
    MUST(setsockopt(both[0], SOL_SOCKET, SO_NOSIGPIPE, &yes, sizeof yes) == 0 && FAILS(write(both[0], "x", 1), EPIPE));
    yes = 0;
    MUST(setsockopt(both[0], SOL_SOCKET, SO_NOSIGPIPE, &yes, sizeof yes) == 0);
    pid_t child = fork();
    if (child == 0) {
        write(both[0], "x", 1);
        _exit(0);
    }
    MUST(waitpid(child, &status, 0) == child && status == 13 && close(both[0]) == 0);
}

static void names(void)
{
    struct addrinfo hints = {4, 0, SOCK_STREAM, 0, 0, NULL, NULL, NULL}, *found;
    char host[50], port[10];
    MUST(getaddrinfo("::1", "https", &hints, &found) == 0 && found->ai_family == AF_INET6 && found->ai_addrlen == 28 && !found->ai_next);
    struct sockaddr_in6 *six = (struct sockaddr_in6 *)found->ai_addr;
    MUST(six->sin6_len == 28 && six->sin6_family == AF_INET6 && six->sin6_port == swapped(443) && six->sin6_addr[15] == 1);
    MUST(getnameinfo(found->ai_addr, 28, host, sizeof host, port, sizeof port, 10) == 0 && same(host, "::1") && same(port, "443"));
    freeaddrinfo(found);
    MUST(getaddrinfo("wolf", "80", &hints, &found) == 8 && same(gai_strerror(8), "nodename nor servname provided, or not known"));
    hints = (struct addrinfo){2, AF_INET, 0, 0, 0, NULL, NULL, NULL};
    MUST(getaddrinfo("localhost", "80", &hints, &found) == 0 && same(found->ai_canonname, "localhost"));
    MUST(found->ai_socktype == SOCK_STREAM && found->ai_next->ai_socktype == SOCK_DGRAM && ((struct sockaddr_in *)found->ai_addr)->sin_addr == inet_addr("127.1"));
    freeaddrinfo(found);
    MUST(inet_ntop(AF_INET, &(uint32_t){0x0100007f}, host, sizeof host) == host && same(host, "127.0.0.1") && inet_addr("1.2.3.4.5") == ~0u);
}

/* The same as tests/linux/call.c does. */
static void calls(char **words)
{
    enum { MUCH = 70000 };
    static char out[MUCH], in[MUCH + 1];
    for (int n = 0; n < MUCH; n++) out[n] = (char)(n % 251);
    struct sockaddr_in there = at(words[1], atoi(words[2])), who;
    socklen_t size;
    int one = socket(AF_INET, SOCK_STREAM, 0), queue = kqueue();
    MUST(connect(one, &there, sizeof there) == 0);
    for (long done = 0, count; done < MUCH; done += count) MUST((count = send(one, out + done, MUCH - done, 0)) > 0);
    MUST(shutdown(one, 1) == 0 && all(one, in, sizeof in) == MUCH);
    for (int n = 0; n < MUCH; n++) MUST(in[n] == out[MUCH - 1 - n]);
    close(one);

    one = socket(AF_INET, SOCK_STREAM, 0);
    MUST(fcntl(one, F_SETFL, O_NONBLOCK) == 0 && FAILS(connect(one, &there, sizeof there), EINPROGRESS));
    struct kevent wants[2] = {{one, READS, ADD | CLEAR, 0, 0, NULL}, {one, WRITES, ADD | ONCE, 0, 0, NULL}}, found[2];
    MUST(kevent(queue, wants, 2, found, 2, NULL) == 1 && found[0].filter == WRITES && !(found[0].flags & ENDED));
    MUST(send(one, "events", 6, 0) == 6 && shutdown(one, 1) == 0);
    for (long got = 0; got < 6;) {
        MUST(kevent(queue, NULL, 0, found, 2, NULL) == 1 && found[0].filter == READS);
        for (long count; (count = recv(one, in + got, 10, 0)) > 0;) got += count;
    }
    MUST(memcmp(in, "stneve", 6) == 0 && close(one) == 0);

    there = at(words[1], atoi(words[4]));
    one = socket(AF_INET, SOCK_STREAM, 0);
    MUST(FAILS(connect(one, &there, sizeof there), ECONNREFUSED) && close(one) == 0);

    there = at(words[1], atoi(words[3]));
    one = socket(AF_INET, SOCK_DGRAM, 0);
    size = sizeof who;
    MUST(sendto(one, "a letter", 8, 0, &there, sizeof there) == 8 && recvfrom(one, in, 100, 0, &who, &size) == 8);
    MUST(memcmp(in, "rettel a", 8) == 0 && who.sin_addr == there.sin_addr && who.sin_port == there.sin_port);
    MUST(connect(one, &there, sizeof there) == 0 && send(one, "longer", 6, 0) == 6 && recv(one, in, 3, 0) == 3 && memcmp(in, "reg", 3) == 0);
    close(one);

    int listener = socket(AF_INET, SOCK_STREAM, 0), mail = socket(AF_INET, SOCK_DGRAM, 0);
    there = at(NULL, 8080);
    MUST(bind(listener, &there, sizeof there) == 0 && listen(listener, 4) == 0);
    for (int n = 0; n < 2; n++) {
        size = sizeof who;
        MUST((one = accept(listener, &who, &size)) >= 0 && who.sin_port != 0);
        long count = all(one, in, 1000);
        MUST(count > 0 && send(one, in, count, 0) == count && close(one) == 0);
    }
    there = at(NULL, 9);
    size = sizeof who;
    MUST(bind(mail, &there, sizeof there) == 0);
    long count = recvfrom(mail, in, 1000, 0, &who, &size);
    MUST(count > 0 && sendto(mail, in, count, 0, &who, size) == count);
}

static void looks_up(char **words)
{
    struct addrinfo hints = {2, 0, SOCK_STREAM, 0, 0, NULL, NULL, NULL}, *found = NULL;
    int why = getaddrinfo(words[1], "http", &hints, &found);
    if (why != 0) fprintf(stderr, "net: %s: %s\n", words[1], gai_strerror(why));
    MUST(why == 0 && found && same(found->ai_canonname, words[1]));
    int one = socket(found->ai_family, SOCK_STREAM, 0);
    MUST(connect(one, found->ai_addr, found->ai_addrlen) == 0);
    freeaddrinfo(found);
    char text[4096];
    int length = snprintf(text, sizeof text, "GET / HTTP/1.0\r\nHost: %s\r\n\r\n", words[1]);
    MUST(send(one, text, length, 0) == length);
    long count = all(one, text, sizeof text);
    MUST(count == sizeof text && memcmp(text, "HTTP/1.", 7) == 0 && memmem(text, count, " 200 ", 5) != NULL);
    while ((count = recv(one, text, sizeof text, 0)) > 0) {}
    MUST(count == 0 && close(one) == 0 && getaddrinfo(words[2], "80", &hints, &found) == 8);
}

int main(int count, char **words)
{
    if (count == 5) {
        calls(words);
        return 51;
    }
    if (count == 3) {
        looks_up(words);
        return 52;
    }
    streams();
    letters();
    near();
    names();
    printf("net: all of it is as it should be\n");
    return 50;
}
