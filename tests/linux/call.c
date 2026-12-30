/* A program for Linux that calls others over the network and is called, for
 * scripts/linux_net_smoke.py:
 *   call HOST STREAMS LETTERS CLOSED   ends with 45
 *   call NAME NOBODY                   ends with 46
 * On the way it ends with the line of what went wrong. */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netdb.h>
#include <netinet/in.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/socket.h>
#include <unistd.h>

#define MUST(what) must((what) != 0, #what, __LINE__)
static void must(int is, const char *what, int line)
{
    if (is) return;
    printf("call: line %d: %s: %s\n", line, what, strerror(errno));
    /* The line, as far as an end has room for it. */
    exit(line % 200 + 50);
}

static struct sockaddr_in at(const char *host, const char *port)
{
    struct sockaddr_in there = {.sin_family = AF_INET, .sin_port = htons(atoi(port))};
    if (host == NULL) there.sin_addr.s_addr = INADDR_ANY;
    else MUST(inet_pton(AF_INET, host, &there.sin_addr) == 1);
    return there;
}

/* All there is until the other side has said it. */
static long all(int from, char *to, long room)
{
    long got = 0, count;
    while (got < room && (count = recv(from, to + got, room - got, 0)) > 0) got += count;
    return got;
}

static void calls(char **words)
{
    enum { MUCH = 70000 };
    static char out[MUCH], in[MUCH + 1];
    for (int n = 0; n < MUCH; n++) out[n] = (char)(n % 251);
    struct sockaddr_in there = at(words[1], words[2]), who;
    socklen_t size = sizeof who;
    int one = socket(AF_INET, SOCK_STREAM, 0);
    MUST(connect(one, (struct sockaddr *)&there, sizeof there) == 0);
    MUST(getsockname(one, (struct sockaddr *)&who, &size) == 0 && who.sin_addr.s_addr != 0 && who.sin_port != 0);
    MUST(getpeername(one, (struct sockaddr *)&who, &size) == 0 && who.sin_addr.s_addr == there.sin_addr.s_addr && who.sin_port == there.sin_port);
    for (long done = 0, count; done < MUCH; done += count) MUST((count = send(one, out + done, MUCH - done, 0)) > 0);
    MUST(shutdown(one, SHUT_WR) == 0 && all(one, in, sizeof in) == MUCH);
    for (int n = 0; n < MUCH; n++) MUST(in[n] == out[MUCH - 1 - n]);
    close(one);

    /* Without waiting, as an event loop does it. */
    one = socket(AF_INET, SOCK_STREAM | SOCK_NONBLOCK, 0);
    MUST(connect(one, (struct sockaddr *)&there, sizeof there) == -1 && errno == EINPROGRESS);
    int watch = epoll_create1(0), why = -1;
    struct epoll_event event = {.events = EPOLLIN | EPOLLOUT | EPOLLET}, found;
    MUST(epoll_ctl(watch, EPOLL_CTL_ADD, one, &event) == 0);
    MUST(epoll_wait(watch, &found, 1, 20000) == 1 && found.events == EPOLLOUT);
    size = sizeof why;
    MUST(getsockopt(one, SOL_SOCKET, SO_ERROR, &why, &size) == 0 && why == 0);
    MUST(recv(one, in, 1, 0) == -1 && errno == EAGAIN);
    MUST(send(one, "events", 6, 0) == 6 && shutdown(one, SHUT_WR) == 0);
    long got = 0;
    while (got < 6) {
        MUST(epoll_wait(watch, &found, 1, 20000) == 1);
        for (long count; (count = recv(one, in + got, 10, 0)) > 0;) got += count;
    }
    MUST(got == 6 && memcmp(in, "stneve", 6) == 0);
    close(one);
    close(watch);

    /* Nobody listens there. */
    there = at(words[1], words[4]);
    one = socket(AF_INET, SOCK_STREAM, 0);
    MUST(connect(one, (struct sockaddr *)&there, sizeof there) == -1 && errno == ECONNREFUSED);
    close(one);

    there = at(words[1], words[3]);
    one = socket(AF_INET, SOCK_DGRAM, 0);
    MUST(sendto(one, "a letter", 8, 0, (struct sockaddr *)&there, sizeof there) == 8);
    size = sizeof who;
    MUST(recvfrom(one, in, 100, 0, (struct sockaddr *)&who, &size) == 8 && memcmp(in, "rettel a", 8) == 0);
    MUST(who.sin_addr.s_addr == there.sin_addr.s_addr && who.sin_port == there.sin_port);
    MUST(connect(one, (struct sockaddr *)&there, sizeof there) == 0 && send(one, "longer", 6, 0) == 6);
    struct pollfd p = {one, POLLIN, 0};
    MUST(poll(&p, 1, 20000) == 1 && recv(one, in, 3, 0) == 3 && memcmp(in, "reg", 3) == 0);
    close(one);

    /* Now it is called. */
    int listener = socket(AF_INET, SOCK_STREAM, 0), letters = socket(AF_INET, SOCK_DGRAM, 0);
    there = at(NULL, "8080");
    MUST(bind(listener, (struct sockaddr *)&there, sizeof there) == 0 && listen(listener, 4) == 0);
    for (int n = 0; n < 2; n++) {
        size = sizeof who;
        MUST((one = accept(listener, (struct sockaddr *)&who, &size)) >= 0 && who.sin_port != 0);
        long count = all(one, in, 1000);
        MUST(count > 0 && send(one, in, count, 0) == count);
        close(one);
    }
    there = at(NULL, "9");
    MUST(bind(letters, (struct sockaddr *)&there, sizeof there) == 0);
    size = sizeof who;
    long count = recvfrom(letters, in, 1000, 0, (struct sockaddr *)&who, &size);
    MUST(count > 0 && sendto(letters, in, count, 0, (struct sockaddr *)&who, size) == count);
}

/* The C library's own search for a name, and the page there. */
static void names(char **words)
{
    struct addrinfo hints = {.ai_family = AF_UNSPEC, .ai_socktype = SOCK_STREAM}, *found = NULL;
    int why = getaddrinfo(words[1], "80", &hints, &found);
    printf("call: %s: %s\n", words[1], why == 0 ? "found" : gai_strerror(why));
    MUST(why == 0 && found != NULL);
    int one = socket(found->ai_family, SOCK_STREAM, 0);
    MUST(connect(one, found->ai_addr, found->ai_addrlen) == 0);
    freeaddrinfo(found);
    char text[4096];
    int length = sprintf(text, "GET / HTTP/1.0\r\nHost: %s\r\n\r\n", words[1]);
    MUST(send(one, text, length, 0) == length);
    long count = all(one, text, sizeof text);
    MUST(count == sizeof text && memcmp(text, "HTTP/1.", 7) == 0 && memmem(text, count, " 200 ", 5) != NULL);
    while ((count = recv(one, text, sizeof text, 0)) > 0) {}
    MUST(count == 0);
    close(one);
    MUST(getaddrinfo(words[2], "80", &hints, &found) == EAI_NONAME);
    MUST(getaddrinfo("localhost", "80", &hints, &found) == 0 && ntohs(((struct sockaddr_in *)found->ai_addr)->sin_port) == 80);
    freeaddrinfo(found);
}

int main(int count, char **words)
{
    setvbuf(stdout, NULL, _IOLBF, 0);
    if (count == 5) {
        calls(words);
        return 45;
    }
    if (count == 3) {
        names(words);
        return 46;
    }
    return 2;
}
