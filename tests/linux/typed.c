/* What programs rely on of the terminal: lines that can be changed, single
 * keys, the end of the input, Ctrl-C, and which group the keys are for
 * (ADR-0551). `scripts/terminal_keys.py` types, on Linux too, so what this expects is
 * what Linux does. Each part begins with "part N" and a child that ends, which
 * whoever types waits for. It ends with 45. */
#ifdef __APPLE__
/* tests/mac has it built for macOS, whose numbers these are. */
#include "../mac/mac.h"
enum { EINTR = 4, EIO = 5, EPERM = 1, ESRCH = 3, ENOTTY = 25, ESPIPE = 29, SEEK_CUR = 1, O_ACCMODE = 3, O_NOCTTY = 0x20000 };
enum { SIGINT = 2, SIGALRM = 14, SIGTTIN = 21, SIGTTOU = 22, ITIMER_REAL = 0, POLLIN = 1 };
enum { ICRNL = 0x100, OPOST = 1, ECHO = 8, ISIG = 0x80, ICANON = 0x100 };
enum { VEOF = 0, VERASE = 3, VINTR = 8, VMIN = 16, VTIME = 17, TCSADRAIN = 1, TCSAFLUSH = 2, TCIFLUSH = 1 };
#define TIOCGWINSZ 0x40087468ul
#define FIONREAD 0x4004667ful
#define SIG_DFL ((void (*)(int))0)
#define SIG_IGN ((void (*)(int))1)
#define sa_sigaction handler
typedef int sig_atomic_t;
struct pollfd { int fd; short events, revents; };
int poll(struct pollfd *, unsigned, int);
void (*signal(int, void (*)(int)))(int);
#define WIFEXITED(status) (((status) & 127) == 0)
#define WEXITSTATUS(status) ((status) >> 8 & 255)
#define WIFSIGNALED(status) (((status) & 127) != 0 && ((status) & 127) != 127)
#define WTERMSIG(status) ((status) & 127)
#else
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/time.h>
#include <sys/wait.h>
#include <termios.h>
#include <unistd.h>
#endif

static int asked, wrong;
#define ASK(what) ask((what) != 0, #what, __LINE__)
static void ask(int is, const char *what, int line)
{
    int why = errno;
    asked++;
    if (is) return;
    wrong++;
    printf("typed: line %d: %s (errno %d)\n", line, what, why);
    fflush(stdout);
}
#define FAILS(what, why) (errno = 0, (what) == -1 && errno == (why))

static volatile sig_atomic_t stops;
static void stop(int signal, siginfo_t *about, void *context)
{
    (void)about, (void)context;
    if (signal == SIGINT) stops++;
}

static void part(int n)
{
    pid_t child = fork();
    if (!child) _exit(0);
    ASK(child > 0 && waitpid(child, NULL, 0) == child);
    printf("part %d\n", n);
    fflush(stdout);
}

/* A read of up to `most` that keys come to: whether it gave just this. */
static int gives_of(const char *want, size_t most)
{
    char got[64] = "";
    ssize_t count = read(0, got, most);
    int is = count == (ssize_t)strlen(want) && !memcmp(got, want, count);
    if (!is) {
        printf("typed: read %zd:", count);
        for (ssize_t n = 0; n < count; n++) printf(" %02x", got[n] & 255);
        printf("\n");
    }
    return is;
}
static int gives(const char *want)
{
    return gives_of(want, 63);
}
/* Keys may come one by one. */
static int gives_all(const char *want)
{
    for (; *want; want++) {
        char one[2] = {*want, 0};
        if (!gives_of(one, 1)) return 0;
    }
    return 1;
}

int main(void)
{
    struct termios first, now, back;
    struct winsize size = {0};
    ASK(isatty(0) && isatty(1) && isatty(2));
    ASK(tcgetattr(0, &first) == 0);
    ASK(first.c_lflag & ICANON && first.c_lflag & ECHO && first.c_lflag & ISIG && first.c_oflag & OPOST && first.c_iflag & ICRNL);
    ASK(first.c_cc[VINTR] == 3 && first.c_cc[VEOF] == 4 && first.c_cc[VERASE] == 127 && first.c_cc[VMIN] == 1);
    ASK(ioctl(1, TIOCGWINSZ, &size) == 0 && size.ws_row > 4 && size.ws_col > 20);
    ASK(tcgetpgrp(0) == getpgrp());
    ASK((fcntl(0, F_GETFL) & O_ACCMODE) == O_RDWR);
    ASK(FAILS(lseek(0, 0, SEEK_CUR), ESPIPE));
    const char *name = ttyname(0);
    int own = name ? open(name, O_RDWR | O_NOCTTY) : -1;
    ASK(own > 2 && isatty(own));
    close(own);
    own = open("/dev/tty", O_RDWR);
    ASK(own > 2 && tcgetpgrp(own) == getpgrp());
    close(own);
    ASK(FAILS(tcsetpgrp(0, 1 << 22), ESRCH) || errno == EPERM);
    int ends[2];
    ASK(pipe(ends) == 0 && !isatty(ends[0]) && errno == ENOTTY);

    /* A line, which was changed before it was given. */
    part(1);
    ASK(gives("help wolf\n"));
    /* Without its end, and then the end of all. */
    part(2);
    ASK(gives("ab"));
    part(3);
    ASK(gives(""));
    /* A part of a line leaves the rest there. */
    part(4);
    char some[4] = "";
    ASK(read(0, some, 3) == 3 && !strcmp(some, "one"));
    int left = 0;
    ASK(ioctl(0, FIONREAD, &left) == 0 && left == 5);
    ASK(gives(" two\n"));

    /* Each key by itself, unseen. */
    now = first;
    now.c_lflag &= ~(ICANON | ECHO);
    ASK(tcsetattr(0, TCSADRAIN, &now) == 0 && tcgetattr(1, &back) == 0 && back.c_lflag == now.c_lflag);
    struct pollfd ready = {.fd = 0, .events = POLLIN};
    ASK(poll(&ready, 1, 0) == 0);
    int flags = fcntl(0, F_GETFL);
    fcntl(0, F_SETFL, flags | O_NONBLOCK);
    ASK(FAILS(read(0, some, 1), EAGAIN));
    fcntl(0, F_SETFL, flags);
    part(5);
    ASK(poll(&ready, 1, 20000) == 1 && ready.revents == POLLIN);
    ASK(gives_all("x\033[A\n"));
    /* What was typed may be thrown away. */
    part(6);
    for (left = 0; left != 3 && !ioctl(0, FIONREAD, &left);) usleep(20000);
    ASK(tcflush(0, TCIFLUSH) == 0 && !ioctl(0, FIONREAD, &left) && left == 0);
    /* Two tenths of a second are waited for one. */
    now.c_cc[VMIN] = 0;
    now.c_cc[VTIME] = 2;
    ASK(tcsetattr(0, TCSAFLUSH, &now) == 0);
    struct timeval from, to;
    gettimeofday(&from, NULL);
    ASK(gives(""));
    gettimeofday(&to, NULL);
    long took = (to.tv_sec - from.tv_sec) * 1000 + (to.tv_usec - from.tv_usec) / 1000;
    ASK(took >= 150 && took < 5000);
    /* All of them, also Ctrl-C, and Enter as it is. */
    now = first;
    cfmakeraw(&now);
    ASK(tcsetattr(0, TCSAFLUSH, &now) == 0);
    part(7);
    ASK(gives_all("\003\r\004"));
    ASK(tcsetattr(0, TCSAFLUSH, &first) == 0);

    /* Ctrl-C ends a read. The clock does too, should it come before that. */
    struct sigaction action = {.sa_sigaction = stop, .sa_flags = SA_SIGINFO};
    sigaction(SIGINT, &action, NULL);
    sigaction(SIGALRM, &action, NULL);
    struct itimerval clock = {{1, 0}, {1, 0}}, none = {{0, 0}, {0, 0}};
    setitimer(ITIMER_REAL, &clock, NULL);
    part(8);
    while (!stops) ASK(FAILS(read(0, some, 1), EINTR));
    setitimer(ITIMER_REAL, &none, NULL);
    ASK(stops == 1);
    /* What was typed before it is gone. */
    ASK(ioctl(0, FIONREAD, &left) == 0 && left == 0);

    /* Another group has the keys: Ctrl-C is for it alone. */
    signal(SIGTTOU, SIG_IGN);
    signal(SIGTTIN, SIG_IGN);
    pid_t child = fork();
    if (!child) {
        setpgid(0, 0);
        tcsetpgrp(0, getpid());
        signal(SIGINT, SIG_DFL);
        part(9);
        for (;;) pause();
    }
    int status = 0;
    ASK(waitpid(child, &status, 0) == child && WIFSIGNALED(status) && WTERMSIG(status) == SIGINT);
    ASK(stops == 1);
    ASK(tcsetpgrp(0, getpgrp()) == 0 && tcgetpgrp(0) == getpgrp());
    /* Who is not of that group reads nothing. */
    child = fork();
    if (!child) {
        setpgid(0, 0);
        _exit(FAILS(read(0, some, 1), EIO) ? 7 : 1);
    }
    ASK(waitpid(child, &status, 0) == child && WIFEXITED(status) && WEXITSTATUS(status) == 7);
    ASK(tcsetattr(0, TCSAFLUSH, &first) == 0);
    printf("typed: %d of %d as on Linux\n", asked - wrong, asked);
    return wrong ? 1 : 45;
}
