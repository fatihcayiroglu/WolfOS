/* WolfOS desktop application "board" (ADR-0357), in C: a service that
 * shares a page of memory.
 *
 * `run board &` writes a note into a shared region it owns and listens on
 * the port "board". A program that sends it the id of a port of its own
 * is granted read-only use of the region (the kernel stamps who sent the
 * message, so the grant goes to that process and no other) and gets the
 * region's id back. When it says "done", board takes the grant back,
 * keeps the page until that program has gone, and exits 0. It gives up after ten seconds with no client: exit 1.
 */
#include "wolfos.h"

static int fail(const char *step, i64 error) {
    printf("board: %s failed (error %ld)\n", step, -error);
    return 2;
}

/* The next message on `port`, with its sender: 1, or 0 after `ticks`. */
static int next(i64 port, u64 ticks, u64 *from, u8 *message, u64 *len) {
    u8 record[80];
    i64 got = wolf_port_receive(port, record, ticks);
    if (got <= 0) return 0;
    memcpy(from, record, 8);
    memcpy(len, record + 8, 8);
    if (*len > 64) *len = 64;
    memcpy(message, record + 16, *len);
    return 1;
}

int main(void) {
    i64 region = wolf_shm_create(1);
    if (region < 0) return fail("SHM_CREATE", region);
    i64 at = wolf_shm_attach(region, PROT_READ | PROT_WRITE);
    if (at < 0) return fail("SHM_ATTACH", at);
    char *page = (char *)at;
    snprintf(page, 4096, "a note from board, pid %lu", (unsigned long)wolf_getpid());

    i64 port = wolf_port_create("board", 5);
    if (port < 0) return fail("PORT_CREATE", port);
    printf("board: sharing region %lx on port board\n", (unsigned long)region);

    u64 from = 0, len = 0, reply = 0;
    u8 message[64];
    /* A client's first message is its reply port's id. */
    for (int tries = 0;; tries++) {
        if (tries == 10) return 1;
        if (next(port, 100, &from, message, &len) && len == 8) break;
    }
    memcpy(&reply, message, 8);
    i64 r = wolf_shm_grant(region, from, PROT_READ);
    if (r < 0) return fail("SHM_GRANT", r);
    r = wolf_port_send((i64)reply, &region, 8);
    if (r < 0) return fail("PORT_SEND", r);

    /* Its "done", from the same process. */
    u64 client = from;
    for (int tries = 0;; tries++) {
        if (tries == 10) return 1;
        if (next(port, 100, &from, message, &len) && from == client && len == 4 && memcmp(message, "done", 4) == 0) break;
    }
    r = wolf_shm_grant(region, client, 0);
    if (r < 0) return fail("SHM_GRANT revoke", r);
    printf("board: shared with pid %lu, revoked\n", (unsigned long)client);
    /* Keep the page until the client is gone: its port closes with it. */
    for (int tries = 0; tries < 50; tries++) {
        r = wolf_port_send((i64)reply, "", 0);
        if (r < 0 && r != -EAGAIN) break;
        wolf_sleep(2);
    }
    wolf_sleep(10);
    wolf_shm_detach(page);
    wolf_port_close(port);
    return 0;
}
