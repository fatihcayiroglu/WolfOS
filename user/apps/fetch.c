/* Gets a page by HTTP/1.0: fetch HOST[:PORT][/PATH]
 * Waits up to 30 s for `net allow PID`, and saves what came after the
 * headers as data/fetch/last. The connection is not encrypted. */
#include "wolfos.h"

static char host[254], request[1024], buf[1024];

/* What the headers end with, and how much of it has been seen. */
static const char END[] = "\r\n\r\n";

static int refuse(i64 error, int status) {
    printf("fetch: %s\n", wolf_net_error(error));
    return status;
}

int main(int argc, char **argv) {
    const char *at = argc == 2 ? argv[1] : "";
    size_t n = 0;
    u32 port = 80;
    while (*at && *at != ':' && *at != '/' && n < sizeof host - 1) host[n++] = *at++;
    if (*at == ':') {
        port = 0;
        for (at++; *at >= '0' && *at <= '9' && port < 100000; at++) port = port * 10 + (u32)(*at - '0');
    }
    if (!n || !port || port > 65535 || (*at && *at != '/')) {
        printf("fetch: fetch HOST[:PORT][/PATH]\n");
        return 2;
    }
    const char *path = *at ? at : "/";
    size_t length = strlen(path);
    if (length + n + 32 > sizeof request) return 2;
    if (wolf_net_ask("fetch", 3000)) return refuse(-EACCES, 3);
    i64 net = wolf_net_open(host, port);
    if (net < 0) return refuse(net, 4);
    char *to = request;
    memcpy(to, "GET ", 4), to += 4;
    memcpy(to, path, length), to += length;
    memcpy(to, " HTTP/1.0\r\nHost: ", 17), to += 17;
    memcpy(to, host, n), to += n;
    memcpy(to, END, 4), to += 4;
    i64 result = wolf_net_write(net, request, (size_t)(to - request));
    i64 file = wolf_create("last", 4);
    if (file < 0) {
        printf("fetch: cannot save\n");
        return 5;
    }
    u32 seen = 0, saved = 0, total = 0;
    char status[4] = "";
    while (!result) {
        i64 got = wolf_net_read(net, buf, sizeof buf);
        if (got <= 0) {
            result = got;
            break;
        }
        i64 i = 0;
        for (; i < got && seen < 4; i++, total++) {
            if (total >= 9 && total < 12) status[total - 9] = buf[i];
            seen = buf[i] == END[seen] ? seen + 1 : buf[i] == END[0];
        }
        while (i < got) {
            i64 wrote = wolf_write(file, buf + i, (size_t)(got - i));
            if (wrote <= 0) {
                printf("fetch: cannot save more than %u bytes\n", saved);
                return 5;
            }
            i += wrote;
            saved += (u32)wrote;
        }
    }
    wolf_net_close(net);
    if (result) return refuse(result, 6);
    if (seen < 4 || wolf_close(file)) {
        printf("fetch: not a page\n");
        return 7;
    }
    printf("fetch: status %s, %u bytes in data/fetch/last\n", status, saved);
    return strcmp(status, "200") ? 8 : 0;
}
