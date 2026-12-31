/* What Linux programs rely on, asked one by one (WolfLinux, ADR-0541).
 *
 * It is an ordinary program for Linux: scripts/linux_programs.py runs it on the
 * Linux it is built on too, so that what it expects is what Linux does. It ends
 * with 42, after it took its own place once with execve. */
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <math.h>
#include <poll.h>
#include <pthread.h>
#include <sched.h>
#include <semaphore.h>
#include <setjmp.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/auxv.h>
#include <sys/eventfd.h>
#include <sys/mman.h>
#include <sys/select.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <sys/uio.h>
#include <sys/utsname.h>
#include <time.h>
#include <unistd.h>

static int asked, wrong;
#define ASK(what) ask((what) ? 1 : 0, #what, __LINE__)
static void ask(int right, const char *what, int line)
{
    asked++;
    if (!right) {
        wrong++;
        printf("check: line %d: %s (errno %d)\n", line, what, errno);
        fflush(stdout);
    }
}
#define FAILS(call, with) (errno = 0, (call) == -1 && errno == (with))

static int zeros[5000];
static int numbers[3] = {1, 2, 3};
static int *where = &numbers[1];

static void memory(void)
{
    size_t page = sysconf(_SC_PAGESIZE);
    ASK(page == 4096 && getauxval(AT_PAGESZ) == 4096);
    ASK(zeros[0] == 0 && zeros[4999] == 0 && *where == 2);
    char *many[200];
    int fine = 1;
    for (int n = 0; n < 200; n++) {
        many[n] = malloc(17 * n + 1);
        memset(many[n], n, 17 * n + 1);
    }
    for (int n = 0; n < 200; n++) {
        for (int i = 0; i <= 17 * n; i++) fine &= many[n][i] == (char)n;
        free(many[n]);
    }
    ASK(fine);
    /* Large ones are mapped, and grow by mremap. */
    size_t size = 300000;
    unsigned char *big = malloc(size);
    for (size_t i = 0; i < size; i++) big[i] = i * 7;
    big = realloc(big, 6000000);
    for (size_t i = 0; i < size; i++) fine &= big[i] == (unsigned char)(i * 7);
    ASK(fine && big[5999999] == 0);
    free(big);
    /* Much more than is used */
    char *room = mmap(NULL, 24 << 20, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
    ASK(room != MAP_FAILED);
    room[0] = room[12 << 20] = room[(24 << 20) - 1] = 1;
    ASK(room[4096] == 0 && munmap(room, 24 << 20) == 0);
    char *three = mmap(NULL, 3 * page, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    memset(three, 5, 3 * page);
    ASK(mmap(three + page, page, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0) == three + page);
    ASK(three[page - 1] == 5 && three[page] == 0 && three[2 * page] == 5);
    ASK(FAILS(mprotect(three + 1, page, PROT_READ), EINVAL));
    ASK(munmap(three + page, page) == 0 && FAILS(mprotect(three, 3 * page, PROT_READ), ENOMEM));
    ASK(FAILS(write(1, three + page, 1), EFAULT));
    ASK(munmap(three, 3 * page) == 0);
    char *end = sbrk(0);
    ASK(sbrk(100000) == end && (end[99999] = 1) && sbrk(-100000) == end + 100000 && sbrk(0) == end);
    /* Code made while it runs: written first, then executed. */
    unsigned char *code = mmap(NULL, page, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    memcpy(code, "\x8d\x04\x7f\xc3", 4); /* lea eax, [rdi + rdi * 2]; ret */
    ASK(mprotect(code, page, PROT_READ | PROT_EXEC) == 0 && ((int (*)(int))code)(14) == 42);
    munmap(code, page);
    /* Addresses by the gigabyte cost nothing until they are used. A thread's heap wants
       a whole 64 MiB of them that begin at such a place. */
    const size_t much = 40UL << 30, heap = 64 << 20;
    const int own = MAP_PRIVATE | MAP_ANONYMOUS;
    char *wide = mmap(NULL, much, PROT_NONE, own | MAP_NORESERVE, -1, 0);
    ASK(wide != MAP_FAILED);
    if (wide == MAP_FAILED) return;
    char *in = (char *)(((uintptr_t)wide + heap - 1) & ~(heap - 1)), *last = wide + much - page;
    ASK(mprotect(in, 2 * page, PROT_READ | PROT_WRITE) == 0 && mprotect(last, page, PROT_READ | PROT_WRITE) == 0);
    in[page] = last[1] = 9;
    ASK(in[0] == 0 && last[0] == 0 && FAILS(write(1, in + 2 * page, 1), EFAULT));
    ASK(munmap(wide, much) == 0 && FAILS(write(1, in, 1), EFAULT));
    /* More than there can ever be is refused at once. */
    ASK(mmap(NULL, much, PROT_READ | PROT_WRITE, own, -1, 0) == MAP_FAILED && errno == ENOMEM);
    /* Below 2 GiB if one says so, and where one would like it if nothing is there. */
    char *low = mmap(NULL, page, PROT_READ | PROT_WRITE, own | MAP_32BIT, -1, 0);
    ASK(low != MAP_FAILED && (uintptr_t)low < 1UL << 31);
    ASK(munmap(low, page) == 0 && mmap(low, page, PROT_READ, own, -1, 0) == low);
    char *other = mmap(low, page, PROT_READ, own, -1, 0);
    ASK(other != MAP_FAILED && other != low && munmap(other, page) == 0 && munmap(low, page) == 0);
}

static sigjmp_buf back;
static volatile sig_atomic_t came, on_own;
static void *volatile fault_at;
static char own_stack[64 * 1024];
static void fault(int number, siginfo_t *info, void *context)
{
    char here;
    (void)context;
    came = number;
    fault_at = info->si_addr;
    on_own = &here >= own_stack && &here < own_stack + sizeof own_stack;
    siglongjmp(back, 1);
}
static void count(int number) { came += number; }
static void skip(int number, siginfo_t *info, void *context)
{
    (void)info;
    came = number;
    ((ucontext_t *)context)->uc_mcontext.gregs[REG_RIP] += 2; /* over ud2 */
    ((ucontext_t *)context)->uc_mcontext.gregs[REG_RAX] = 7;
}
/* It would end after more than any stack has room for. */
static int deep(int n)
{
    volatile char much[4096];
    much[0] = n;
    return n == 1 << 30 ? 0 : deep(n + 1) + much[0];
}

static void signals(void)
{
    struct sigaction act = {.sa_sigaction = fault, .sa_flags = SA_SIGINFO | SA_ONSTACK}, old;
    stack_t stack = {.ss_sp = own_stack, .ss_size = sizeof own_stack};
    ASK(sigaltstack(&stack, NULL) == 0);
    ASK(sigaction(SIGSEGV, &act, &old) == 0 && old.sa_handler == SIG_DFL && sigaction(SIGFPE, &act, NULL) == 0);
    if (!sigsetjmp(back, 1)) *(volatile int *)0x123 = 1;
    ASK(came == SIGSEGV && fault_at == (void *)0x123 && on_own);
    char *shut = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    shut[9] = 9;
    mprotect(shut, 4096, PROT_NONE);
    came = 0;
    if (!sigsetjmp(back, 1)) (void)*(volatile char *)(shut + 9);
    ASK(came == SIGSEGV && fault_at == shut + 9);
    ASK(mprotect(shut, 4096, PROT_READ) == 0 && shut[9] == 9);
    came = 0;
    if (!sigsetjmp(back, 1)) shut[9] = 1;
    ASK(came == SIGSEGV);
    came = 0;
    if (!sigsetjmp(back, 1)) __asm__ volatile("xor %%edx, %%edx; mov $1, %%eax; xor %%ecx, %%ecx; idiv %%ecx" ::: "eax", "ecx", "edx");
    ASK(came == SIGFPE);
    /* No stack left: only another one helps. */
    came = 0;
    if (!sigsetjmp(back, 1)) deep(0);
    ASK(came == SIGSEGV && on_own);
    act.sa_sigaction = skip;
    act.sa_flags = SA_SIGINFO;
    sigaction(SIGILL, &act, NULL);
    long answer = 0;
    double kept = 1.5;
    __asm__ volatile("ud2" : "=a"(answer), "+x"(kept));
    ASK(came == SIGILL && answer == 7 && kept == 1.5);
    /* A breakpoint is told once, and the program goes on behind it. */
    signal(SIGTRAP, count);
    came = 0;
    __asm__ volatile("int3");
    ASK(came == SIGTRAP);
    /* Blocked, it waits; the same twice comes once. */
    sigset_t set, was;
    signal(SIGUSR1, count);
    sigemptyset(&set);
    sigaddset(&set, SIGUSR1);
    came = 0;
    ASK(sigprocmask(SIG_BLOCK, &set, &was) == 0);
    raise(SIGUSR1);
    kill(getpid(), SIGUSR1);
    kill(getpid(), SIGUSR1);
    ASK(sigpending(&set) == 0 && sigismember(&set, SIGUSR1) && came == 0);
    sigprocmask(SIG_SETMASK, &was, NULL);
    ASK(came == SIGUSR1 || came == 2 * SIGUSR1);
    signal(SIGUSR1, SIG_IGN);
    came = 0;
    ASK(raise(SIGUSR1) == 0 && came == 0);
    /* A sleep that is cut short, and a wait for a signal. */
    act.sa_handler = count;
    act.sa_flags = 0;
    sigaction(SIGALRM, &act, NULL);
    struct itimerval timer = {.it_value.tv_usec = 50000};
    struct timespec much = {5, 0}, left = {0, 0};
    setitimer(ITIMER_REAL, &timer, NULL);
    ASK(FAILS(nanosleep(&much, &left), EINTR) && came == SIGALRM && left.tv_sec == 4);
    setitimer(ITIMER_REAL, &timer, NULL);
    ASK(FAILS(pause(), EINTR) && came == 2 * SIGALRM);
    /* It comes while the program counts. */
    setitimer(ITIMER_REAL, &timer, NULL);
    while (came == 2 * SIGALRM) {}
    ASK(came == 3 * SIGALRM);
}

static __thread int mine = 11;
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t changed = PTHREAD_COND_INITIALIZER;
static int shared, turn;
static atomic_int spun, stop;
static void *work(void *arg)
{
    long n = (long)arg;
    mine += n;
    /* Vector registers are a thread's own, also when the clock ends its turn. */
    double sum = 0;
    for (int i = 1; i <= 400000; i++) sum += (double)n / i;
    for (int i = 0; i < 2000; i++) {
        pthread_mutex_lock(&lock);
        shared++;
        pthread_mutex_unlock(&lock);
    }
    pthread_mutex_lock(&lock);
    while (turn != n) pthread_cond_wait(&changed, &lock);
    turn++;
    pthread_cond_broadcast(&changed);
    pthread_mutex_unlock(&lock);
    double again = 0;
    for (int i = 1; i <= 400000; i++) again += (double)n / i;
    return (void *)(long)(mine == 11 + n && sum == again);
}
static void *spin(void *arg)
{
    (void)arg;
    spun = 1;
    while (!stop) {}
    return NULL;
}
/* Signals that come all the time neither lose who was woken nor make a wait longer. */
static pthread_mutex_t told_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t told = PTHREAD_COND_INITIALIZER;
static sem_t to, fro;
static atomic_int calm, rings;
static void ring(int number) { (void)number; rings++; }
static void *answers(void *arg)
{
    for (int i = 0; i < 300; i++) {
        while (sem_wait(&to) != 0) {}
        sem_post(&fro);
    }
    return arg;
}
static void *shakes(void *who)
{
    while (!calm) {
        pthread_kill(*(pthread_t *)who, SIGUSR2);
        sched_yield();
    }
    return NULL;
}
static void shaken(void)
{
    struct sigaction act = {.sa_handler = ring, .sa_flags = SA_RESTART};
    pthread_t other, shaker, me = pthread_self();
    struct timespec from, now, until;
    sigaction(SIGUSR2, &act, NULL);
    sem_init(&to, 0, 0);
    sem_init(&fro, 0, 0);
    pthread_create(&other, NULL, answers, NULL);
    pthread_create(&shaker, NULL, shakes, &other);
    int rounds = 0;
    while (rings == 0) sched_yield();
    for (; rounds < 300; rounds++) {
        sem_post(&to);
        while (sem_wait(&fro) != 0) {}
    }
    calm = 1;
    pthread_join(shaker, NULL);
    pthread_join(other, NULL);
    ASK(rounds == 300);
    calm = 0;
    pthread_create(&shaker, NULL, shakes, &me);
    clock_gettime(CLOCK_REALTIME, &from);
    until = from;
    until.tv_nsec += 200000000;
    if (until.tv_nsec >= 1000000000) until.tv_sec++, until.tv_nsec -= 1000000000;
    pthread_mutex_lock(&told_lock);
    ASK(pthread_cond_timedwait(&told, &told_lock, &until) == ETIMEDOUT);
    pthread_mutex_unlock(&told_lock);
    clock_gettime(CLOCK_REALTIME, &now);
    calm = 1;
    pthread_join(shaker, NULL);
    long took = (now.tv_sec - from.tv_sec) * 1000 + (now.tv_nsec - from.tv_nsec) / 1000000;
    ASK(took >= 190 && took < 2000);
}

/* Locks that outlive who has them, and such that the kernel gives on. */
static pthread_mutex_t left, given;
static void *leaves(void *arg)
{
    pthread_mutex_lock(&left);
    pthread_mutex_lock(&given);
    usleep(100000);
    return arg;
}
static int turns[4], next_turn;
static void *in_turn(void *arg)
{
    pthread_mutex_lock(&given);
    turns[next_turn++] = (int)(size_t)arg;
    pthread_mutex_unlock(&given);
    return NULL;
}
static void locks(void)
{
    pthread_mutexattr_t kind;
    pthread_t one, all[4];
    struct timespec soon;
    pthread_mutexattr_init(&kind);
    ASK(pthread_mutexattr_setrobust(&kind, PTHREAD_MUTEX_ROBUST) == 0 && pthread_mutex_init(&left, &kind) == 0);
    ASK(pthread_mutexattr_setprotocol(&kind, PTHREAD_PRIO_INHERIT) == 0 && pthread_mutex_init(&given, &kind) == 0);
    pthread_create(&one, NULL, leaves, NULL);
    usleep(30000);
    ASK(pthread_mutex_trylock(&given) == EBUSY && pthread_mutex_trylock(&left) == EBUSY);
    clock_gettime(CLOCK_REALTIME, &soon);
    soon.tv_nsec += 10000000;
    if (soon.tv_nsec >= 1000000000) soon.tv_sec++, soon.tv_nsec -= 1000000000;
    ASK(pthread_mutex_timedlock(&given, &soon) == ETIMEDOUT);
    /* Its owner ends while this one waits, and before. */
    ASK(pthread_mutex_lock(&left) == EOWNERDEAD && pthread_mutex_consistent(&left) == 0);
    pthread_join(one, NULL);
    ASK(pthread_mutex_lock(&given) == EOWNERDEAD && pthread_mutex_consistent(&given) == 0);
    ASK(pthread_mutex_unlock(&left) == 0 && pthread_mutex_lock(&left) == 0 && pthread_mutex_unlock(&left) == 0);
    /* Who waits longest is next. */
    for (int i = 0; i < 4; i++) {
        pthread_create(&all[i], NULL, in_turn, (void *)(size_t)(i + 1));
        usleep(30000);
    }
    ASK(next_turn == 0 && pthread_mutex_unlock(&given) == 0);
    for (int i = 0; i < 4; i++) pthread_join(all[i], NULL);
    ASK(turns[0] == 1 && turns[1] == 2 && turns[2] == 3 && turns[3] == 4);
    ASK(pthread_mutex_lock(&given) == 0 && pthread_mutex_unlock(&given) == 0 && pthread_mutex_unlock(&given) == EPERM);
    pthread_mutexattr_settype(&kind, PTHREAD_MUTEX_ERRORCHECK);
    pthread_mutex_init(&given, &kind);
    ASK(pthread_mutex_lock(&given) == 0 && pthread_mutex_lock(&given) == EDEADLK && pthread_mutex_unlock(&given) == 0);
}

static void *sleeper(void *arg)
{
    usleep(20000);
    return arg;
}

static void threads(void)
{
    pthread_t all[4];
    int fine = 1;
    for (long n = 0; n < 4; n++) fine &= pthread_create(&all[n], NULL, work, (void *)n) == 0;
    ASK(fine);
    for (int n = 0; n < 4; n++) {
        void *answer = NULL;
        fine &= pthread_join(all[n], &answer) == 0 && answer == (void *)1;
    }
    ASK(fine && shared == 8000 && turn == 4 && mine == 11);
    ASK(sched_get_priority_min(SCHED_OTHER) == 0 && sched_get_priority_max(SCHED_OTHER) == 0);
    ASK(sched_get_priority_min(SCHED_FIFO) == 1 && sched_get_priority_max(SCHED_RR) == 99);
    errno = 0;
    ASK(sched_get_priority_min(77) == -1 && errno == EINVAL);
    struct sched_param common = { 0 }, first = { 10 };
    ASK(sched_getscheduler(0) == SCHED_OTHER && sched_getparam(0, &first) == 0 && first.sched_priority == 0);
    ASK(sched_setscheduler(0, SCHED_OTHER, &common) == 0 && sched_setparam(0, &common) == 0);
    pthread_attr_t kind;
    pthread_attr_init(&kind);
    pthread_attr_setschedpolicy(&kind, SCHED_OTHER);
    pthread_attr_setschedparam(&kind, &common);
    pthread_attr_setinheritsched(&kind, PTHREAD_EXPLICIT_SCHED);
    ASK(pthread_create(&all[0], &kind, sleeper, &fine) == 0 && pthread_join(all[0], NULL) == 0);
    /* One that never waits does not keep the others from running. */
    pthread_t one;
    pthread_create(&one, NULL, spin, NULL);
    while (!spun) sched_yield();
    usleep(30000);
    stop = 1;
    ASK(pthread_join(one, NULL) == 0);
    struct timespec until;
    clock_gettime(CLOCK_REALTIME, &until);
    until.tv_nsec += 50000000;
    if (until.tv_nsec >= 1000000000) until.tv_sec++, until.tv_nsec -= 1000000000;
    pthread_mutex_lock(&lock);
    ASK(pthread_cond_timedwait(&changed, &lock, &until) == ETIMEDOUT);
    pthread_mutex_unlock(&lock);
    for (int n = 0; n < 40; n++) {
        void *answer = NULL;
        fine &= pthread_create(&one, NULL, sleeper, &fine) == 0;
        if (n % 2) fine &= pthread_join(one, &answer) == 0 && answer == &fine;
        else pthread_detach(one);
    }
    ASK(fine);
    ASK(syscall(SYS_gettid) == getpid());
}

static void *writer(void *arg)
{
    int to = *(int *)arg;
    static char much[200000];
    for (size_t i = 0; i < sizeof much; i++) much[i] = i * 3;
    ssize_t done = 0;
    while (done < (ssize_t)sizeof much) {
        ssize_t n = write(to, much + done, sizeof much - done);
        if (n <= 0) return NULL;
        done += n;
    }
    close(to);
    return much;
}

static void pipes(void)
{
    int ends[2], number;
    char text[64];
    ASK(pipe(ends) == 0);
    struct pollfd wait[2] = {{ends[0], POLLIN, 0}, {ends[1], POLLOUT, 0}};
    ASK(poll(wait, 2, 0) == 1 && wait[0].revents == 0 && wait[1].revents == POLLOUT);
    ASK(poll(wait, 1, 30) == 0);
    ASK(write(ends[1], "wolf", 4) == 4 && poll(wait, 1, -1) == 1 && wait[0].revents == POLLIN);
    fd_set set;
    struct timeval span = {0, 0};
    FD_ZERO(&set);
    FD_SET(ends[0], &set);
    ASK(select(ends[0] + 1, &set, NULL, NULL, &span) == 1 && FD_ISSET(ends[0], &set));
    ASK(read(ends[0], text, sizeof text) == 4 && !memcmp(text, "wolf", 4));
    ASK(fcntl(ends[0], F_SETFL, O_NONBLOCK) == 0 && FAILS(read(ends[0], text, 1), EAGAIN));
    ASK(fcntl(ends[0], F_SETFL, 0) == 0);
    /* More than fits, between two threads. */
    pthread_t one;
    void *sent;
    pthread_create(&one, NULL, writer, &ends[1]);
    size_t got = 0;
    int fine = 1;
    ssize_t n;
    static char part[5000];
    while ((n = read(ends[0], part, sizeof part)) > 0)
        for (ssize_t i = 0; i < n; i++, got++) fine &= part[i] == (char)(got * 3);
    ASK(n == 0 && got == 200000 && fine);
    pthread_join(one, &sent);
    ASK(sent != NULL && poll(wait, 1, -1) == 1 && wait[0].revents == POLLHUP);
    close(ends[0]);
    ASK(pipe2(ends, O_CLOEXEC) == 0 && (fcntl(ends[0], F_GETFD) & FD_CLOEXEC));
    close(ends[0]);
    signal(SIGPIPE, count);
    came = 0;
    ASK(FAILS(write(ends[1], "x", 1), EPIPE) && came == SIGPIPE);
    close(ends[1]);
    uint64_t sum = 5;
    number = eventfd(2, 0);
    ASK(write(number, &sum, 8) == 8 && read(number, &sum, 8) == 8 && sum == 7);
    close(number);
}

static void files(void)
{
    struct stat about, other;
    char text[200], path[4096];
    ASK(mkdir("work", 0755) == 0 && FAILS(mkdir("work", 0755), EEXIST));
    ASK(chdir("work") == 0 && getcwd(path, sizeof path) && !strcmp(path + strlen(path) - 5, "/work"));
    ASK(FAILS(open("none", O_RDONLY), ENOENT) && FAILS(open("none/x", O_CREAT | O_RDWR, 0644), ENOENT));
    int one = open("one", O_CREAT | O_EXCL | O_RDWR, 0644);
    ASK(one >= 3 && FAILS(open("one", O_CREAT | O_EXCL | O_RDWR, 0644), EEXIST));
    ASK(write(one, "0123456789", 10) == 10 && lseek(one, 0, SEEK_CUR) == 10);
    ASK(pwrite(one, "ab", 2, 4) == 2 && lseek(one, -7, SEEK_END) == 3);
    ASK(read(one, text, 5) == 5 && !memcmp(text, "3ab67", 5) && pread(one, text, 99, 8) == 2);
    /* A hole reads as zeros. */
    ASK(lseek(one, 5000, SEEK_SET) == 5000 && write(one, "end", 3) == 3);
    ASK(pread(one, text, 4, 4000) == 4 && !memcmp(text, "\0\0\0\0", 4));
    ASK(fstat(one, &about) == 0 && about.st_size == 5003 && S_ISREG(about.st_mode) && about.st_mode & S_IWUSR);
    /* Another who opens it sees what was written, before it is closed. */
    int two = open("one", O_RDONLY);
    ASK(read(two, text, 4) == 4 && !memcmp(text, "0123", 4) && FAILS(write(two, "x", 1), EBADF));
    ASK(fstat(two, &other) == 0 && other.st_ino == about.st_ino && other.st_dev == about.st_dev);
    ASK(ftruncate(one, 8) == 0 && lseek(two, 0, SEEK_END) == 8);
    char *mapped = mmap(NULL, 8, PROT_READ | PROT_WRITE, MAP_PRIVATE, two, 0);
    ASK(mapped != MAP_FAILED && !memcmp(mapped, "0123ab67\0", 9));
    mapped[0] = 'x';
    ASK(pread(two, text, 1, 0) == 1 && text[0] == '0' && munmap(mapped, 8) == 0);
    int three = dup(two);
    lseek(three, 2, SEEK_SET);
    ASK(lseek(two, 0, SEEK_CUR) == 2 && close(three) == 0 && dup2(two, 77) == 77 && read(77, text, 1) == 1 && text[0] == '2');
    close(77);
    struct iovec parts[2] = {{"AB", 2}, {"CDE", 3}};
    int add = open("one", O_WRONLY | O_APPEND);
    ASK(writev(add, parts, 2) == 5 && pread(two, text, 20, 8) == 5 && !memcmp(text, "ABCDE", 5));
    ASK(fsync(add) == 0 && close(add) == 0);
    /* Who has it open keeps it when its name goes. */
    ASK(unlink("one") == 0 && FAILS(stat("one", &other), ENOENT) && pread(two, text, 4, 0) == 4);
    ASK(close(one) == 0 && close(two) == 0 && FAILS(close(two), EBADF) && FAILS(open("one", O_RDONLY), ENOENT));
    FILE *file = fopen("list", "w");
    for (int n = 0; n < 3000; n++) fprintf(file, "%d %.3f\n", n, n / 7.0);
    long size = ftell(file);
    ASK(size > 30000 && fclose(file) == 0 && stat("list", &about) == 0 && about.st_size == size);
    ASK(labs((long)(about.st_mtime - time(NULL))) < 5);
    file = fopen("list", "r");
    int n, fine = 1, lines = 0;
    double value;
    while (fscanf(file, "%d %lf", &n, &value) == 2) fine &= n == lines++ && fabs(value - n / 7.0) < 0.001;
    ASK(fine && lines == 3000 && fclose(file) == 0);
    ASK(mkdir("in", 0700) == 0 && rename("list", "in/other") == 0 && access("in/other", R_OK) == 0 && FAILS(access("list", F_OK), ENOENT));
    ASK(FAILS(rmdir("in"), ENOTEMPTY) && FAILS(unlink("in"), EISDIR) && FAILS(rmdir("in/other"), ENOTDIR));
    ASK(FAILS(open("in/other/x", O_RDONLY), ENOTDIR) || errno == ENOENT);
    ASK(FAILS(open("in", O_WRONLY), EISDIR) && FAILS(open("in/other", O_RDONLY | O_DIRECTORY), ENOTDIR));
    for (n = 0; n < 60; n++) {
        snprintf(path, sizeof path, "in/file-%02d", n);
        close(open(path, O_CREAT | O_WRONLY, 0644));
    }
    DIR *folder = opendir("in");
    struct dirent *entry;
    unsigned long long seen = 0;
    int dots = 0, others = 0;
    while ((entry = readdir(folder)))
        if (!strncmp(entry->d_name, "file-", 5) && entry->d_type == DT_REG) seen |= 1ull << atoi(entry->d_name + 5);
        else if (entry->d_name[0] == '.' && entry->d_type == DT_DIR) dots++;
        else others++;
    ASK(seen == (1ull << 60) - 1 && dots == 2 && others == 1 && closedir(folder) == 0);
    int at = open("in", O_RDONLY | O_DIRECTORY);
    ASK(fstatat(at, "file-07", &about, 0) == 0 && about.st_size == 0 && FAILS(read(at, text, 1), EISDIR));
    ASK(renameat(at, "other", at, "file-07") == 0 && fstatat(at, "file-07", &about, 0) == 0 && about.st_size == size);
    for (n = 0; n < 60; n++) {
        snprintf(path, sizeof path, "file-%02d", n);
        fine &= unlinkat(at, path, 0) == 0;
    }
    ASK(fine && close(at) == 0 && rmdir("in") == 0);
    /* The longest name, one that is no name any more, and folders in folders. */
    char name[257] = "";
    memset(name, 'n', 255);
    ASK(close(open(name, O_CREAT | O_WRONLY, 0644)) == 0 && stat(name, &about) == 0 && pathconf(".", _PC_NAME_MAX) == 255);
    folder = opendir(".");
    seen = 0;
    while ((entry = readdir(folder))) seen += !strcmp(entry->d_name, name);
    ASK(seen == 1 && closedir(folder) == 0);
    name[255] = 'n';
    ASK(FAILS(open(name, O_CREAT | O_WRONLY, 0644), ENAMETOOLONG));
    name[255] = 0;
    ASK(rename(name, "short") == 0 && unlink("short") == 0 && FAILS(stat(name, &about), ENOENT));
    for (n = 0; n < 20; n++) fine &= mkdir("down", 0755) == 0 && chdir("down") == 0;
    ASK(fine && close(open("end", O_CREAT | O_WRONLY, 0644)) == 0 && getcwd(path, sizeof path) && strlen(path) > 100 && unlink("end") == 0);
    for (n = 0; n < 20; n++) fine &= chdir("..") == 0 && rmdir("down") == 0;
    ASK(fine);
    ASK(realpath("../work/./", path) && !strcmp(path + strlen(path) - 5, "/work"));
    ASK(readlink("/proc/self/exe", path, sizeof path) > 5);
    at = open("/dev/null", O_RDWR);
    ASK(write(at, "x", 1) == 1 && read(at, text, 1) == 0 && close(at) == 0);
    at = open("/dev/zero", O_RDONLY);
    memset(text, 1, 9);
    ASK(read(at, text, 9) == 9 && text[8] == 0 && close(at) == 0);
    ASK(chdir("..") == 0 && rmdir("work") == 0);
}

static void links(void)
{
    struct stat about, other;
    char path[4096], text[200];
    struct dirent *entry;
    ASK(mkdir("work", 0755) == 0 && chdir("work") == 0 && mkdir("in", 0755) == 0 && mkdir("in/deep", 0755) == 0);
    int file = open("in/file", O_CREAT | O_WRONLY, 0644);
    ASK(write(file, "wolf", 4) == 4 && close(file) == 0);
    /* To a file, a folder, up, nowhere, and round and round. */
    ASK(symlink("in/file", "to") == 0 && symlink("in/deep", "far") == 0 && symlink("../file", "in/deep/up") == 0);
    ASK(symlink("none", "lost") == 0 && symlink("round", "round") == 0 && FAILS(symlink("x", "to"), EEXIST) && FAILS(symlink("x", "in"), EEXIST));
    ASK(FAILS(symlink("", "empty"), ENOENT) && FAILS(symlink("x", "none/x"), ENOENT));
    ASK(readlink("to", path, sizeof path) == 7 && !memcmp(path, "in/file", 7) && readlink("to", path, 3) == 3 && FAILS(readlink("in/file", path, 9), EINVAL));
    ASK(stat("to", &about) == 0 && stat("in/file", &other) == 0 && about.st_ino == other.st_ino && S_ISREG(about.st_mode) && about.st_size == 4);
    ASK(lstat("to", &about) == 0 && S_ISLNK(about.st_mode) && about.st_size == 7 && about.st_ino != other.st_ino);
    ASK(FAILS(stat("lost", &about), ENOENT) && lstat("lost", &about) == 0 && FAILS(stat("round", &about), ELOOP) && FAILS(open("round", O_RDONLY), ELOOP));
    ASK(stat("far/up", &about) == 0 && about.st_ino == other.st_ino && stat("far/", &about) == 0 && S_ISDIR(about.st_mode) && lstat("far/", &about) == 0 && S_ISDIR(about.st_mode));
    /* `..` is out of where the link goes. */
    ASK(stat("far/../file", &about) == 0 && about.st_ino == other.st_ino && FAILS(stat("far/../to", &about), ENOENT));
    file = open("to", O_RDWR | O_APPEND);
    ASK(write(file, "es", 2) == 2 && close(file) == 0 && stat("in/file", &about) == 0 && about.st_size == 6);
    ASK(FAILS(open("to", O_RDONLY | O_NOFOLLOW), ELOOP) && FAILS(open("to", O_CREAT | O_EXCL | O_RDWR, 0644), EEXIST) && FAILS(open("lost", O_CREAT | O_EXCL | O_RDWR, 0644), EEXIST));
    /* What is made through a link is where the link goes. */
    ASK(close(open("lost", O_CREAT | O_WRONLY, 0644)) == 0 && stat("none", &about) == 0 && about.st_size == 0 && unlink("none") == 0);
    ASK(close(open("far/new", O_CREAT | O_WRONLY, 0644)) == 0 && access("in/deep/new", F_OK) == 0 && mkdir("far/more", 0755) == 0 && rmdir("in/deep/more") == 0);
    ASK(FAILS(mkdir("lost", 0755), EEXIST) && FAILS(rmdir("far"), ENOTDIR) && access("to", R_OK) == 0 && FAILS(access("lost", F_OK), ENOENT));
    ASK(chdir("far") == 0 && getcwd(path, sizeof path) && !strcmp(path + strlen(path) - 13, "/work/in/deep") && chdir("../..") == 0);
    ASK(realpath("far/up", path) && !strcmp(path + strlen(path) - 13, "/work/in/file"));
    /* A folder says which are links, by their names. */
    DIR *folder = opendir(".");
    int count = 0, others = 0;
    while ((entry = readdir(folder)))
        if (entry->d_type == DT_LNK) count += !strcmp(entry->d_name, "to") || !strcmp(entry->d_name, "far") || !strcmp(entry->d_name, "lost") || !strcmp(entry->d_name, "round");
        else others++;
    ASK(count == 4 && others == 3 && closedir(folder) == 0);
    /* Moved and removed is the link, not what it goes to. */
    ASK(rename("to", "in/to") == 0 && FAILS(lstat("to", &about), ENOENT) && FAILS(stat("in/to", &about), ENOENT) && rename("in/to", "to") == 0 && stat("to", &about) == 0);
    file = open("plain", O_CREAT | O_WRONLY, 0644);
    ASK(write(file, "p", 1) == 1 && close(file) == 0 && rename("plain", "to") == 0 && lstat("to", &about) == 0 && S_ISREG(about.st_mode) && about.st_size == 1);
    ASK(FAILS(rename("in", "lost"), ENOTDIR) && FAILS(rename("lost", "in"), EISDIR));
    ASK(rename("lost", "to") == 0 && lstat("to", &about) == 0 && S_ISLNK(about.st_mode) && readlink("to", text, 9) == 4 && FAILS(lstat("lost", &about), ENOENT));
    ASK(unlink("to") == 0 && unlink("far") == 0 && unlink("round") == 0 && access("in/deep/up", F_OK) == 0 && unlink("in/deep/up") == 0 && stat("in/file", &about) == 0);
    ASK(unlink("in/deep/new") == 0 && unlink("in/file") == 0 && rmdir("in/deep") == 0 && rmdir("in") == 0 && chdir("..") == 0 && rmdir("work") == 0);
}

static void rest(void)
{
    struct timespec a, b, nap = {0, 30000000};
    clock_gettime(CLOCK_MONOTONIC, &a);
    ASK(nanosleep(&nap, NULL) == 0);
    clock_gettime(CLOCK_MONOTONIC, &b);
    double passed = b.tv_sec - a.tv_sec + (b.tv_nsec - a.tv_nsec) / 1e9;
    ASK(passed >= 0.0299 && passed < 3);
    ASK(time(NULL) > 1700000000);
    struct utsname names;
    ASK(uname(&names) == 0 && !strcmp(names.sysname, "Linux") && !strcmp(names.machine, "x86_64"));
    unsigned char random[32] = {0}, other[32] = {0};
    ASK(syscall(SYS_getrandom, random, 32, 0) == 32 && syscall(SYS_getrandom, other, 32, 0) == 32 && memcmp(random, other, 32));
    ASK(FAILS(syscall(9999), ENOSYS));
    char text[64];
    snprintf(text, sizeof text, "%.10g %a %s", M_PI, 1.5, "ok");
    ASK(!strcmp(text, "3.141592654 0x1.8p+0 ok"));
    ASK(getenv("PATH") && getppid() > 0 && sysconf(_SC_NPROCESSORS_ONLN) >= 1);
}

/* Memory with a number: who maps it shared and who reads the file see the same. */
static void shared_memory(void)
{
    size_t page = 4096, size = 5 * page;
    int file = memfd_create("wolf", MFD_CLOEXEC | MFD_ALLOW_SEALING);
    struct stat about;
    char text[8] = "";
    ASK(file >= 0 && fcntl(file, F_GETFD) == FD_CLOEXEC && ftruncate(file, size) == 0);
    ASK(fstat(file, &about) == 0 && about.st_size == (off_t)size && S_ISREG(about.st_mode));
    ASK(pwrite(file, "early", 5, page + 1) == 5);
    char *at = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, file, 0);
    ASK(at != MAP_FAILED && !memcmp(at + page + 1, "early", 5) && at[4 * page] == 0);
    if (at == MAP_FAILED) return;
    memcpy(at + 3 * page - 2, "over", 4);
    ASK(pread(file, text, 4, 3 * page - 2) == 4 && !memcmp(text, "over", 4));
    ASK(pwrite(file, "OV", 2, 3 * page - 2) == 2 && !memcmp(at + 3 * page - 2, "OVer", 4));
    /* Again, and a part of it: both stay when one goes. */
    char *again = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, file, 0);
    char *part = mmap(NULL, 2 * page, PROT_READ, MAP_SHARED, file, 2 * page);
    char *own = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_PRIVATE, file, 0);
    ASK(again != MAP_FAILED && part != MAP_FAILED && own != MAP_FAILED);
    at[7] = 'x';
    at[2 * page] = 'y';
    ASK(again[7] == 'x' && part[0] == 'y');
    own[7] = 'z';
    ASK(at[7] == 'x' && munmap(own, size) == 0);
    ASK(munmap(again, size) == 0 && munmap(part, 2 * page) == 0 && at[7] == 'x' && at[2 * page] == 'y');
    /* It grows, and its place with it. */
    ASK(ftruncate(file, 2 * size) == 0 && (at = mremap(at, size, 2 * size, MREMAP_MAYMOVE)) != MAP_FAILED);
    at[2 * size - 1] = 'e';
    ASK(at[7] == 'x' && pread(file, text, 1, 2 * size - 1) == 1 && text[0] == 'e');
    ASK(mprotect(at, page, PROT_NONE) == 0 && pread(file, text, 1, 7) == 1 && text[0] == 'x');
    ASK(madvise(at + 2 * page, page, MADV_DONTNEED) == 0 && at[2 * page] == 'y');
    ASK(munmap(at, 2 * size) == 0 && pread(file, text, 1, 2 * page) == 1 && text[0] == 'y');
    /* Smaller, and larger again: what was behind the end is gone. */
    ASK(ftruncate(file, 7) == 0 && ftruncate(file, size) == 0 && pread(file, text, 1, 7) == 1 && text[0] == 0);
    ASK(fcntl(file, F_GET_SEALS) == 0 && fcntl(file, F_ADD_SEALS, F_SEAL_SHRINK) == 0 && FAILS(ftruncate(file, 1), EPERM));
    ASK(fcntl(file, F_ADD_SEALS, F_SEAL_WRITE | F_SEAL_SEAL) == 0 && FAILS(write(file, "x", 1), EPERM) && FAILS(fcntl(file, F_ADD_SEALS, F_SEAL_GROW), EPERM));
    ASK(mmap(NULL, page, PROT_READ | PROT_WRITE, MAP_SHARED, file, 0) == MAP_FAILED && errno == EPERM);
    close(file);
    file = memfd_create("other", 0);
    ASK(fcntl(file, F_GET_SEALS) == F_SEAL_SEAL && FAILS(memfd_create("other", 1u << 20), EINVAL));
    close(file);
}

int main(int count, char **words)
{
    if (count == 4 && !strcmp(words[1], "again")) {
        /* What execve kept and what it closed; and the one word around it. */
        int kept = atoi(words[2]), closed = atoi(words[3]);
        char text[5] = "";
        extern char **environ;
        ASK(read(kept, text, 4) == 4 && !strcmp(text, "kept") && FAILS(fcntl(closed, F_GETFD), EBADF));
        ASK(environ[0] && !strcmp(environ[0], "WOLF=1") && !environ[1]);
        unlink("kept");
        printf("check: %d more, %d wrong\n", asked, wrong);
        return wrong ? 1 : 42;
    }
    setvbuf(stdout, NULL, _IOLBF, 0);
    memory();
    shared_memory();
    signals();
    threads();
    locks();
    shaken();
    pipes();
    files();
    links();
    rest();
    printf("check: %d questions, %d wrong\n", asked, wrong);
    if (wrong) return 1;
    int kept = open("kept", O_CREAT | O_RDWR | O_TRUNC, 0644), closed = open("/dev/null", O_RDONLY | O_CLOEXEC);
    if (write(kept, "kept", 4) != 4 || lseek(kept, 0, SEEK_SET) != 0) return 1;
    char first[12], second[12];
    snprintf(first, sizeof first, "%d", kept);
    snprintf(second, sizeof second, "%d", closed);
    char *next[] = {words[0], "again", first, second, NULL}, *around[] = {"WOLF=1", NULL};
    fflush(stdout);
    execve("/proc/self/exe", next, around);
    perror("execve");
    return 1;
}
