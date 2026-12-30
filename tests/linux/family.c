/* What Linux programs rely on when they start others: `fork`, `vfork`,
 * `posix_spawn`, `execve`, pipes and files between processes, how they end, and
 * signals to them. It is run on Linux too, so what it expects is what Linux
 * does. It ends with 43. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

extern char **environ;
static int asked, wrong;
#define ASK(what) ask((what) != 0, #what, __LINE__)
static void ask(int is, const char *what, int line)
{
    asked++;
    if (is) return;
    wrong++;
    printf("family: line %d: %s (errno %d)\n", line, what, errno);
    fflush(stdout);
}

/* How a child ended, which has to be asked for once. */
static int ended(pid_t child)
{
    int status = -1;
    pid_t which;
    do which = waitpid(child, &status, 0); while (which < 0 && errno == EINTR);
    ASK(which == child);
    return status;
}
static int left(int status) { return WIFEXITED(status) ? WEXITSTATUS(status) : -1; }

static volatile int shared_not = 1;

static void copies(void)
{
    char *much = malloc(300000);
    memset(much, 'a', 300000);
    pid_t me = getpid(), child = fork();
    if (child == 0) {
        int good = shared_not == 1 && getppid() == me && getpid() != me && much[299999] == 'a';
        shared_not = 2;
        memset(much, 'b', 300000);
        _exit(good ? 7 : 1);
    }
    ASK(child > 0 && child != me);
    ASK(left(ended(child)) == 7);
    ASK(shared_not == 1 && much[0] == 'a' && much[299999] == 'a');
    free(much);
    errno = 0;
    ASK(waitpid(-1, NULL, 0) == -1 && errno == ECHILD);
    /* Not ended yet. */
    int ends[2], status;
    ASK(pipe(ends) == 0);
    child = fork();
    if (child == 0) {
        char byte;
        close(ends[1]);
        _exit(read(ends[0], &byte, 1) == 1 ? byte : 1);
    }
    ASK(waitpid(child, &status, WNOHANG) == 0);
    ASK(write(ends[1], "\x21", 1) == 1);
    ASK(left(ended(child)) == 0x21);
    close(ends[0]);
    close(ends[1]);
    /* One after the other: nothing is used up. */
    int sum = 0;
    for (int n = 0; n < 24; n++) {
        child = fork();
        if (child == 0) _exit(n);
        sum += left(ended(child));
    }
    ASK(sum == 23 * 12);
}

static void pipes(void)
{
    /* What was in a pipe before is for the child. */
    int down[2], up[2];
    ASK(pipe(down) == 0 && pipe(up) == 0 && write(down[1], "first ", 6) == 6);
    pid_t child = fork();
    if (child == 0) {
        close(down[1]);
        close(up[0]);
        char part[5000];
        long count, all = 0;
        while ((count = read(down[0], part, sizeof part)) > 0) {
            for (long n = 0; n < count; n++) all += (unsigned char)part[n];
            if (write(up[1], part, count) != count) _exit(1);
        }
        dprintf(up[1], " %ld", all);
        _exit(count == 0 ? 0 : 2);
    }
    close(down[0]);
    close(up[1]);
    /* More than any pipe holds goes round. */
    enum { MUCH = 200000 };
    static char out[MUCH], in[MUCH + 100];
    long sum = 0, given = 0, got = 0;
    for (int n = 0; n < 6; n++) sum += "first "[n];
    for (int n = 0; n < MUCH; n++) sum += (unsigned char)(out[n] = (char)(n * 7 / 5));
    fcntl(down[1], F_SETFL, O_NONBLOCK);
    for (;;) {
        struct pollfd both[2] = {{up[0], POLLIN, 0}, {down[1], given < MUCH ? POLLOUT : 0, 0}};
        if (poll(both, given < MUCH ? 2 : 1, 5000) <= 0) break;
        if (given < MUCH && both[1].revents & POLLOUT) {
            long count = write(down[1], out + given, MUCH - given);
            if (count > 0) given += count;
            if (given == MUCH) close(down[1]);
        }
        if (both[0].revents) {
            long count = read(up[0], in + got, sizeof in - got);
            if (count <= 0) break;
            got += count;
        }
    }
    char tail[40];
    int length = sprintf(tail, " %ld", sum);
    ASK(got == 6 + MUCH + length && memcmp(in, "first ", 6) == 0 && memcmp(in + 6, out, MUCH) == 0 && memcmp(in + 6 + MUCH, tail, length) == 0);
    close(up[0]);
    ASK(left(ended(child)) == 0);
    /* Nobody reads: SIGPIPE. */
    ASK(pipe(down) == 0);
    child = fork();
    if (child == 0) {
        close(down[0]);
        char byte = 0;
        while (write(down[1], &byte, 1) == 1) usleep(1000);
        _exit(1);
    }
    close(down[0]);
    int status = ended(child);
    ASK(WIFSIGNALED(status) && WTERMSIG(status) == SIGPIPE);
    close(down[1]);
}

static void files(void)
{
    /* One place in the file for both. */
    int file = open("both", O_CREAT | O_TRUNC | O_RDWR, 0644);
    ASK(file >= 0 && write(file, "one ", 4) == 4);
    pid_t child = fork();
    if (child == 0) _exit(write(file, "two ", 4) == 4 && lseek(file, 0, SEEK_CUR) == 8 ? 0 : 1);
    ASK(left(ended(child)) == 0);
    ASK(lseek(file, 0, SEEK_CUR) == 8 && write(file, "three", 5) == 5);
    char text[100];
    ASK(pread(file, text, sizeof text, 0) == 13 && memcmp(text, "one two three", 13) == 0);
    struct stat about;
    ASK(fstat(file, &about) == 0 && about.st_size == 13);
    /* Another one sees it while it is still open here. */
    child = fork();
    if (child == 0) {
        int own = open("both", O_RDONLY);
        _exit(read(own, text, sizeof text) == 13 && memcmp(text, "one two three", 13) == 0 ? 0 : 1);
    }
    ASK(left(ended(child)) == 0);
    close(file);
    /* One that ended before the next begins, though this one never looks. */
    file = open("turns", O_CREAT | O_TRUNC | O_WRONLY | O_APPEND, 0644);
    for (int n = 0; n < 3; n++) {
        child = fork();
        if (child == 0) _exit(dprintf(file, "turn %d\n", n) == 7 ? 0 : 1);
        ASK(left(ended(child)) == 0);
    }
    close(file);
    file = open("turns", O_RDONLY);
    ASK(read(file, text, sizeof text) == 21 && memcmp(text, "turn 0\nturn 1\nturn 2\n", 21) == 0);
    close(file);
    ASK(unlink("turns") == 0);
    /* Lines of several at once are all there, and whole. */
    pid_t all[3];
    file = open("lines", O_CREAT | O_TRUNC | O_WRONLY | O_APPEND, 0644);
    for (int n = 0; n < 3; n++) {
        all[n] = fork();
        if (all[n] == 0) {
            for (int line = 0; line < 20; line++) dprintf(file, "%d says %d\n", n, line);
            _exit(0);
        }
    }
    for (int n = 0; n < 3; n++) ASK(left(ended(all[n])) == 0);
    close(file);
    FILE *lines = fopen("lines", "r");
    int next[3] = {0, 0, 0}, who, what, good = 1, count = 0;
    while (fscanf(lines, "%d says %d\n", &who, &what) == 2) {
        good &= who >= 0 && who < 3 && next[who]++ == what;
        count++;
    }
    ASK(good && count == 60);
    fclose(lines);
    /* A file that is gone is still there for those who have it. */
    file = open("gone", O_CREAT | O_RDWR, 0644);
    ASK(write(file, "still", 5) == 5 && unlink("gone") == 0);
    child = fork();
    if (child == 0) _exit(pread(file, text, 100, 0) == 5 && memcmp(text, "still", 5) == 0 ? 0 : 1);
    ASK(left(ended(child)) == 0);
    close(file);
    ASK(unlink("both") == 0 && unlink("lines") == 0);
}

static volatile sig_atomic_t rang, told;
static void ring(int signal) { (void)signal; rang++; }
static void tell(int signal, siginfo_t *why, void *context)
{
    (void)signal;
    (void)context;
    told = why->si_pid;
}

static void signals(void)
{
    struct sigaction action = {0}, before;
    action.sa_handler = ring;
    sigaction(SIGCHLD, &action, &before);
    int ends[2];
    ASK(pipe(ends) == 0);
    pid_t child = fork();
    if (child == 0) {
        struct sigaction own = {0};
        own.sa_sigaction = tell;
        own.sa_flags = SA_SIGINFO;
        sigaction(SIGUSR1, &own, NULL);
        ASK(write(ends[1], "!", 1) == 1);
        while (!told) usleep(1000);
        _exit(told == getppid() ? 5 : 1);
    }
    char byte;
    ASK(read(ends[0], &byte, 1) == 1 && kill(child, 0) == 0 && kill(child, SIGUSR1) == 0);
    ASK(left(ended(child)) == 5);
    while (!rang) usleep(1000);
    ASK(rang == 1);
    errno = 0;
    ASK(kill(child, 0) == -1 && errno == ESRCH);
    sigaction(SIGCHLD, &before, NULL);
    /* No signal comes for one that was asked for already. */
    rang = 0;
    for (int n = 0; n < 12; n++) {
        child = fork();
        if (child == 0) _exit(0);
        ASK(left(ended(child)) == 0);
        sigaction(SIGCHLD, &action, &before);
        usleep(1000);
        sigaction(SIGCHLD, &before, NULL);
    }
    ASK(rang == 0);
    /* Ended by one it does not handle, though it never asks for anything. */
    child = fork();
    if (child == 0) for (volatile int n = 0;; n++) {}
    usleep(20000);
    ASK(kill(child, SIGTERM) == 0);
    int status = ended(child);
    ASK(WIFSIGNALED(status) && WTERMSIG(status) == SIGTERM);
    /* By its own mistake. */
    child = fork();
    if (child == 0) {
        *(volatile int *)8 = 1;
        _exit(0);
    }
    status = ended(child);
    ASK(WIFSIGNALED(status) && WTERMSIG(status) == SIGSEGV);
    /* A group of its own, all of it at once. */
    pid_t two[2];
    for (int n = 0; n < 2; n++) {
        two[n] = fork();
        if (two[n] == 0) for (;;) pause();
        ASK(setpgid(two[n], two[0]) == 0 && getpgid(two[n]) == two[0]);
    }
    ASK(getpgrp() != two[0] && kill(-two[0], SIGKILL) == 0);
    siginfo_t why;
    memset(&why, 0, sizeof why);
    ASK(waitid(P_PID, two[1], &why, WEXITED | WNOWAIT) == 0 && why.si_pid == two[1] && why.si_code == CLD_KILLED && why.si_status == SIGKILL);
    for (int n = 0; n < 2; n++) ASK(waitpid(-two[0], &status, 0) > 0 && WIFSIGNALED(status));
    /* Nobody asks: they are gone by themselves. */
    signal(SIGCHLD, SIG_IGN);
    child = fork();
    if (child == 0) _exit(0);
    errno = 0;
    ASK(waitpid(child, &status, 0) == -1 && errno == ECHILD);
    signal(SIGCHLD, SIG_DFL);
    close(ends[0]);
    close(ends[1]);
}

/* What a program started by this one does. */
static int other(int count, char **words)
{
    if (strcmp(words[1], "upper") == 0) {
        int byte;
        while ((byte = getchar()) != EOF) putchar(byte >= 'a' && byte <= 'z' ? byte - 32 : byte);
        return 0;
    }
    if (strcmp(words[1], "count") == 0) {
        int all = 0;
        while (getchar() != EOF) all++;
        printf("%d\n", all);
        return 3;
    }
    if (strcmp(words[1], "open") == 0 && count == 4) {
        const char *given = getenv("GIVEN");
        return fcntl(atoi(words[2]), F_GETFD) == 0 && fcntl(atoi(words[3]), F_GETFD) == -1 && given != NULL && strcmp(given, "yes") == 0 ? 9 : 1;
    }
    return 1;
}

static void programs(const char *self)
{
    /* "Wolf\n" through two programs, as a shell does it. */
    int a[2], b[2], c[2];
    ASK(pipe2(a, O_CLOEXEC) == 0 && pipe2(b, O_CLOEXEC) == 0 && pipe2(c, O_CLOEXEC) == 0);
    pid_t one, two;
    posix_spawn_file_actions_t how;
    posix_spawn_file_actions_init(&how);
    posix_spawn_file_actions_adddup2(&how, a[0], 0);
    posix_spawn_file_actions_adddup2(&how, b[1], 1);
    ASK(posix_spawn(&one, self, &how, NULL, (char *[]){(char *)self, "upper", NULL}, environ) == 0);
    posix_spawn_file_actions_destroy(&how);
    posix_spawn_file_actions_init(&how);
    posix_spawn_file_actions_adddup2(&how, b[0], 0);
    posix_spawn_file_actions_adddup2(&how, c[1], 1);
    ASK(posix_spawn(&two, self, &how, NULL, (char *[]){(char *)self, "count", NULL}, environ) == 0);
    posix_spawn_file_actions_destroy(&how);
    close(a[0]);
    close(b[0]);
    close(b[1]);
    close(c[1]);
    ASK(write(a[1], "Wolf\n", 5) == 5);
    close(a[1]);
    char text[20];
    ASK(read(c[0], text, sizeof text) == 2 && memcmp(text, "5\n", 2) == 0);
    ASK(left(ended(one)) == 0 && left(ended(two)) == 3);
    close(c[0]);
    /* What is not there is told at once. */
    ASK(posix_spawn(&one, "nothing/here", NULL, NULL, (char *[]){"nothing", NULL}, environ) == ENOENT);
    /* What stays open and what does not. */
    int stays = open("/dev/null", O_RDONLY), goes = open("/dev/null", O_RDONLY | O_CLOEXEC);
    char numbers[2][12];
    sprintf(numbers[0], "%d", stays);
    sprintf(numbers[1], "%d", goes);
    one = fork();
    if (one == 0) {
        execle(self, self, "open", numbers[0], numbers[1], NULL, (char *[]){"GIVEN=yes", NULL});
        _exit(99);
    }
    ASK(left(ended(one)) == 9);
    close(stays);
    close(goes);
    /* Its memory is lent. */
    volatile int mark = 1;
    one = vfork();
    if (one == 0) {
        mark = 2;
        _exit(4);
    }
    ASK(mark == 2 && left(ended(one)) == 4);
}

static void *from_a_thread(void *result)
{
    pid_t child = fork();
    if (child == 0) _exit(syscall(SYS_gettid) == getpid() ? 6 : 1);
    *(int *)result = left(ended(child));
    return NULL;
}

static void orphan(void)
{
    /* The parent of one that goes on ends before it. */
    int ends[2];
    ASK(pipe(ends) == 0);
    pid_t child = fork();
    if (child == 0) {
        pid_t me = getpid();
        if (fork() == 0) {
            while (getppid() == me) usleep(1000);
            ASK(write(ends[1], "on", 2) == 2);
        }
        _exit(0);
    }
    ASK(left(ended(child)) == 0);
    close(ends[1]);
    char text[4];
    ASK(read(ends[0], text, 4) == 2 && read(ends[0], text, 4) == 0);
    close(ends[0]);
}

int main(int count, char **words)
{
    if (count > 1) return other(count, words);
    setvbuf(stdout, NULL, _IOLBF, 0);
    copies();
    pipes();
    files();
    signals();
    programs("/proc/self/exe");
    pthread_t thread;
    int result = 0;
    ASK(pthread_create(&thread, NULL, from_a_thread, &result) == 0 && pthread_join(thread, NULL) == 0 && result == 6);
    orphan();
    printf("family: %d questions, %d wrong\n", asked, wrong);
    return wrong ? 1 : 43;
}
