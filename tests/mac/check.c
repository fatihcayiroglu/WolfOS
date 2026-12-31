/* A program for macOS that looks whether its library does what macOS' own is
 * documented to do, for scripts/qemu_desktop_mac_smoke.py. It ends with 47, or
 * with the line of what went wrong. */
#include "mac.h"

#define MUST(what) must((what) != 0, #what, __LINE__)
static void must(int is, const char *what, int line)
{
    if (is) return;
    printf("check: line %d: %s (errno %d)\n", line, what, errno);
    exit(line % 200 + 50);
}
static int same(const char *a, const char *b) { return strcmp(a, b) == 0; }

static int begun;
__attribute__((constructor)) static void first(int count, char **words) { begun = count > 0 && words[0] != NULL; }

static int by_value(const void *a, const void *b) { return *(const int *)a - *(const int *)b; }

static void texts(void)
{
    char a[64], *next, *word;
    MUST(strlcpy(a, "hello world", 6) == 11 && same(a, "hello") && strlcat(a, " wolf", sizeof a) == 10 && same(a, "hello wolf"));
    MUST(strchr(a, 'z') == NULL && strrchr(a, 'l') == a + 8 && strstr(a, "wo") == a + 6 && strspn(a, "ehl") == 4 && *strchr(a, 0) == 0);
    MUST(strcasecmp("WOLF", "wolf") == 0 && strcmp("a", "b") < 0 && strcmp("\xff", "a") > 0 && strncmp("abc", "abd", 2) == 0);
    MUST((word = strtok_r(a, " ", &next)) == a && same(strtok_r(NULL, " ", &next), "wolf") && strtok_r(NULL, " ", &next) == NULL);
    char b[] = "x,,y", *left = b;
    MUST(same(strsep(&left, ","), "x") && same(strsep(&left, ","), "") && same(strsep(&left, ","), "y") && strsep(&left, ",") == NULL);
    MUST(memmem("abcabd", 6, "abd", 3) != NULL && memmem("abc", 3, "x", 1) == NULL);
    memset_pattern16(a, "0123456789abcdef", 20);
    MUST(memcmp(a, "0123456789abcdef0123", 20) == 0);
    memmove(a + 1, a, 10);
    MUST(memcmp(a, "00123456789", 11) == 0);
    MUST(same(strerror(EAGAIN), "Resource temporarily unavailable") && same(strerror(ENOENT), "No such file or directory"));

    MUST(strtol(" -0x1fz", &next, 0) == -31 && *next == 'z' && strtol("777", NULL, 8) == 511);
    errno = 0;
    MUST(strtol("99999999999999999999", NULL, 10) == 0x7fffffffffffffff && errno == ERANGE && strtoul("-1", NULL, 10) == ~0ul);
    MUST(strtod("-2.5e3x", &next) == -2500 && *next == 'x' && strtod("inf", NULL) > 1e308 && atoi("12abc") == 12);
    MUST(toupper('q') == 'Q' && _DefaultRuneLocale.type['a'] & 0x100 && _DefaultRuneLocale.lower['Q'] == 'q' && !(_DefaultRuneLocale.type[200]));

    int list[100], key = 50;
    for (int n = 0; n < 100; n++) list[n] = n * 37 % 100;
    qsort(list, 100, sizeof *list, by_value);
    for (int n = 0; n < 100; n++) MUST(list[n] == n);
    MUST(bsearch(&key, list, 100, sizeof *list, by_value) == list + 50);
    srand(1);
    MUST(rand() == 16807 && rand() == 282475249);
}

static int format(char *to, size_t size, const char *form, ...)
{
    va_list rest;
    va_start(rest, form);
    int count = vsnprintf(to, size, form, rest);
    va_end(rest);
    return count;
}

static void formats(void)
{
    char a[200], *own;
    MUST(snprintf(a, sizeof a, "%d %5ld|%-4x|%c %s %%", -7, 123456789012, 0xab, 'w', "wolf") == 29 && same(a, "-7 123456789012|ab  |w wolf %"));
    MUST(snprintf(a, 4, "%s", "too long") == 8 && same(a, "too"));
    MUST(format(a, sizeof a, "%d %d %d %d %d %d %.1f %.2f %g %d %Lg", 1, 2, 3, 4, 5, 6, 1.5, 2.25, 1e10, 7, 0.5L) == 32 &&
         same(a, "1 2 3 4 5 6 1.5 2.25 1e+10 7 0.5"));
    MUST(format(a, sizeof a, "%.0f%.0f%.0f%.0f%.0f%.0f%.0f%.0f%.0f%.0f", 1., 2., 3., 4., 5., 6., 7., 8., 9., 10.) == 11 && same(a, "12345678910"));
    MUST(asprintf(&own, "%p %zu %hhd", (void *)16, (size_t)5, 257) == 8 && same(own, "0x10 5 1"));
    free(own);
    int number, count;
    long large;
    double real;
    char word[10];
    MUST(sscanf("12 0x10 wolf 2.5!", "%d %li %9s %lf%n", &number, &large, word, &real, &count) == 4 && number == 12 && large == 16 && same(word, "wolf") && real == 2.5 && count == 16);
}

static void memory(void)
{
    unsigned char *blocks[200];
    for (int n = 0; n < 200; n++) {
        blocks[n] = malloc(n * 97 + 1);
        MUST(blocks[n] != NULL && (uint64_t)blocks[n] % 16 == 0);
        memset(blocks[n], n, n * 97 + 1);
    }
    for (int n = 0; n < 200; n += 2) free(blocks[n]);
    for (int n = 1; n < 200; n += 2) {
        blocks[n] = realloc(blocks[n], n * 500);
        MUST(blocks[n] != NULL && blocks[n][0] == n && blocks[n][n * 97] == n);
        free(blocks[n]);
    }
    char *zeros = calloc(1000, 100);
    for (int n = 0; n < 100000; n++) MUST(zeros[n] == 0);
    zeros = realloc(zeros, 1000000);
    MUST(zeros != NULL && zeros[99999] == 0);
    free(zeros);
    void *apart = NULL;
    MUST(posix_memalign(&apart, 4096, 10) == 0 && (uint64_t)apart % 4096 == 0 && posix_memalign(&apart + 1, 3, 1) == EINVAL);
    free(apart);
    MUST(malloc(1ul << 60) == NULL && errno == ENOMEM);
    char *pages = mmap(NULL, 8192, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
    MUST(pages != MAP_FAILED && pages[8191] == 0 && mprotect(pages, 4096, PROT_READ) == 0 && munmap(pages, 8192) == 0);
}

static void files(void)
{
    struct stat about;
    char a[300], *line = NULL;
    size_t room = 0;
    MUST(mkdir("check.dir", 0755) == 0 && mkdir("check.dir", 0755) == -1 && errno == EEXIST && chdir("check.dir") == 0);
    int one = open("one", O_RDWR | O_CREAT | O_EXCL, 0644);
    MUST(one >= 0 && write(one, "0123456789", 10) == 10 && lseek(one, 2, 0) == 2 && read(one, a, 4) == 4 && memcmp(a, "2345", 4) == 0);
    MUST(pread(one, a, 9, 8) == 2 && fstat(one, &about) == 0 && about.st_size == 10 && (about.st_mode & 0170000) == 0100000 && about.st_nlink == 1);
    MUST(fcntl(one, F_SETFD, 1) == 0 && fcntl(one, F_GETFD) == 1 && (fcntl(one, F_GETFL) & 3) == O_RDWR && ftruncate(one, 3) == 0 && close(one) == 0);
    MUST(close(one) == -1 && errno == EBADF && open("none", O_RDONLY) == -1 && errno == ENOENT && !isatty(one));
    one = open("one", O_WRONLY | O_APPEND);
    MUST(one >= 0 && fcntl(one, F_GETFL) == (O_WRONLY | O_APPEND) && write(one, "abc", 3) == 3 && close(one) == 0);
    MUST(stat("one", &about) == 0 && about.st_size == 6 && about.st_mtimespec.tv_sec > 1500000000 && access("one", 0) == 0);
    /* WolfOS dates a file itself: it can only be told that it is new. */
    MUST(utimes("one", NULL) == 0 && stat("one", &about) == 0 && about.st_mtimespec.tv_sec - time(NULL) <= 2);

    FILE *two = fopen("two", "w+");
    MUST(two != NULL && fprintf(two, "%s %d\n", "line", 1) == 7 && fputs("line 2\nlast", two) >= 0 && ftell(two) == 18 && fseek(two, 0, 0) == 0);
    MUST(fgets(a, sizeof a, two) == a && same(a, "line 1\n") && getline(&line, &room, two) == 7 && same(line, "line 2\n"));
    MUST(fgetc(two) == 'l' && ungetc('L', two) == 'L' && fread(a, 1, 10, two) == 4 && memcmp(a, "Last", 4) == 0 && feof(two) && !ferror(two) && fgetc(two) == EOF);
    int number = 0;
    MUST(fseek(two, 5, 0) == 0 && fscanf(two, "%d", &number) == 1 && number == 1 && fclose(two) == 0);
    free(line);
    MUST(fopen("none", "r") == NULL && errno == ENOENT);
    MUST((two = tmpfile()) != NULL && fwrite("wolf", 2, 2, two) == 2 && fclose(two) == 0);

    struct statfs volume, again;
    struct statvfs short_one;
    _Static_assert(sizeof volume == 2168 && sizeof short_one == 64, "as macOS has them");
    MUST(statfs(".", &volume) == 0 && volume.f_bsize != 0 && 0 < volume.f_bavail && volume.f_bavail < volume.f_blocks && same(volume.f_mntonname, "/"));
    MUST(fstatfs(0, &again) == 0 && statfs("none", &again) == -1 && errno == ENOENT);
    MUST(statvfs(".", &short_one) == 0 && short_one.f_blocks * short_one.f_frsize == volume.f_blocks * volume.f_bsize);

    int seen = 0;
    struct dirent *entry, own, *found;
    DIR *here = opendir(".");
    MUST(here != NULL);
    while ((entry = readdir(here)) != NULL)
        if (same(entry->d_name, "one") || same(entry->d_name, "two")) seen += entry->d_type == 8 && entry->d_namlen == 3 && entry->d_ino != 0;
    MUST(seen == 2 && closedir(here) == 0 && (here = opendir(".")) != NULL && readdir_r(here, &own, &found) == 0 && found == &own && closedir(here) == 0);
    MUST(rename("two", "three") == 0 && access("two", 0) == -1 && remove("three") == 0);
    MUST(getcwd(a, sizeof a) == a && same(basename(a), "check.dir") && realpath("../check.dir/./one", NULL) != NULL && realpath("none", a) == NULL);
    /* A link, what it goes to, and that alone it goes. */
    MUST(symlink("one", "goes") == 0 && readlink("goes", a, sizeof a) == 3 && a[0] == 'o' && lstat("goes", &about) == 0 && S_ISLNK(about.st_mode) && stat("goes", &about) == 0 && S_ISREG(about.st_mode));
    MUST(realpath("goes", a) == a && same(basename(a), "one") && unlink("goes") == 0 && stat("one", &about) == 0);
    char path[] = "/a/b/", plain[] = "x";
    MUST(same(dirname(path), "/a") && same(dirname(plain), "."));
    MUST(chdir("..") == 0 && rmdir("check.dir") == -1 && errno == ENOTEMPTY && unlink("check.dir/one") == 0 && rmdir("check.dir") == 0);
    char longest[257] = "";
    memset(longest, 'n', 255);
    MUST(close(open(longest, O_CREAT | O_WRONLY, 0644)) == 0 && stat(longest, &about) == 0 && pathconf(".", 4) == 255 && (here = opendir(".")) != NULL);
    for (seen = 0; (entry = readdir(here)) != NULL;) seen += same(entry->d_name, longest) && entry->d_namlen == 255;
    MUST(seen == 1 && closedir(here) == 0 && unlink(longest) == 0);
    longest[255] = 'n';
    MUST(open(longest, O_CREAT | O_WRONLY, 0644) == -1 && errno == ENAMETOOLONG);
    char name[] = "check.XXXXXX";
    MUST((one = mkstemp(name)) >= 0 && !same(name, "check.XXXXXX") && close(one) == 0 && unlink(name) == 0);
}

static void times(void)
{
    char a[100];
    struct tm tm;
    time_t date = 951827696;
    MUST(gmtime_r(&date, &tm) == &tm && tm.tm_year == 100 && tm.tm_mon == 1 && tm.tm_mday == 29 && tm.tm_wday == 2 && timegm(&tm) == date);
    MUST(strftime(a, sizeof a, "%Y-%m-%dT%H:%M:%SZ %a %j", &tm) == 28 && same(a, "2000-02-29T12:34:56Z Tue 060") && strftime(a, 5, "%Y-%m", &tm) == 0);
    memset(&tm, 0, sizeof tm);
    MUST(strptime("2015-03-05T23:51:47Z", "%Y-%m-%dT%H:%M:%SZ", &tm) != NULL && timegm(&tm) == 1425599507);
    struct timespec before, after, pause = {0, 20000000};
    uint64_t count = mach_absolute_time();
    MUST(clock_gettime(6, &before) == 0 && nanosleep(&pause, NULL) == 0 && clock_gettime(6, &after) == 0);
    MUST((after.tv_sec - before.tv_sec) * 1000000000 + after.tv_nsec - before.tv_nsec >= 20000000 && mach_absolute_time() - count >= 20000000);
    struct timeval now;
    MUST(gettimeofday(&now, NULL) == 0 && now.tv_sec - time(NULL) <= 1 && now.tv_sec > 1500000000 && clock_gettime(77, &before) == -1 && errno == EINVAL);
}

static __thread int own = 5;
static __thread long zero[3];
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t told = PTHREAD_COND_INITIALIZER;
static pthread_once_t once = PTHREAD_ONCE_INIT;
static pthread_rwlock_t many = PTHREAD_RWLOCK_INITIALIZER;
static pthread_key_t key;
static int sum, onces, turn, ended;

static void count_once(void) { onces++; }
static void at_end(void *value) { __sync_fetch_and_add(&ended, *(int *)value); }
static void *adds(void *with)
{
    pthread_once(&once, count_once);
    int start = own, value = 1;
    own += *(int *)with;
    zero[2]++;
    for (int n = 0; n < 5000; n++) {
        pthread_mutex_lock(&lock);
        sum++;
        pthread_mutex_unlock(&lock);
    }
    char *stack = pthread_get_stackaddr_np(pthread_self());
    int inside = (char *)&value < stack && (char *)&value > stack - pthread_get_stacksize_np(pthread_self());
    static int one = 1;
    pthread_setspecific(key, &one);
    return (void *)(long)(start == 5 && own == 5 + *(int *)with && zero[2] == 1 && inside && pthread_getspecific(key) == &one);
}
static void *answers(void *with)
{
    pthread_mutex_lock(&lock);
    while (turn != 1) pthread_cond_wait(&told, &lock);
    turn = 2;
    pthread_cond_signal(&told);
    pthread_mutex_unlock(&lock);
    dispatch_semaphore_signal(with);
    return with;
}

static void threads(void)
{
    pthread_t all[4];
    int with[4];
    void *result;
    pthread_attr_t how;
    MUST(pthread_key_create(&key, at_end) == 0 && pthread_attr_init(&how) == 0 && pthread_attr_setstacksize(&how, 65536) == 0);
    for (int round = 0; round < 3; round++) {
        for (int n = 0; n < 4; n++) {
            with[n] = n;
            MUST(pthread_create(&all[n], n % 2 ? &how : NULL, adds, &with[n]) == 0);
        }
        for (int n = 0; n < 4; n++) MUST(pthread_join(all[n], &result) == 0 && result == (void *)1);
    }
    MUST(sum == 60000 && onces == 1 && ended == 12 && own == 5);

    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    MUST(done != NULL && dispatch_semaphore_wait(done, dispatch_time(0, 10000000)) != 0);
    MUST(pthread_create(&all[0], NULL, answers, done) == 0 && pthread_detach(all[0]) == 0);
    pthread_mutex_lock(&lock);
    turn = 1;
    pthread_cond_broadcast(&told);
    while (turn != 2) MUST(pthread_cond_wait(&told, &lock) == 0);
    struct timespec until;
    clock_gettime(0, &until);
    MUST(pthread_cond_timedwait(&told, &lock, &until) == 60);
    pthread_mutex_unlock(&lock);
    MUST(dispatch_semaphore_wait(done, ~0ul) == 0);
    dispatch_release(done);

    pthread_mutexattr_t kind;
    pthread_mutex_t again;
    MUST(pthread_mutexattr_init(&kind) == 0 && pthread_mutexattr_settype(&kind, 2) == 0 && pthread_mutex_init(&again, &kind) == 0);
    MUST(pthread_mutex_lock(&again) == 0 && pthread_mutex_lock(&again) == 0 && pthread_mutex_trylock(&again) == 0);
    for (int n = 0; n < 3; n++) MUST(pthread_mutex_unlock(&again) == 0);
    MUST(pthread_mutex_unlock(&again) == 1 && pthread_mutex_destroy(&again) == 0);
    MUST(pthread_mutex_lock(&lock) == 0 && pthread_mutex_trylock(&lock) == EBUSY && pthread_mutex_unlock(&lock) == 0);
    MUST(pthread_rwlock_rdlock(&many) == 0 && pthread_rwlock_rdlock(&many) == 0 && pthread_rwlock_trywrlock(&many) == EBUSY);
    MUST(pthread_rwlock_unlock(&many) == 0 && pthread_rwlock_unlock(&many) == 0 && pthread_rwlock_wrlock(&many) == 0 && pthread_rwlock_unlock(&many) == 0);
}

static int heard;
static void *where;
static void hears(int number, siginfo_t *info, void *context)
{
    heard = heard * 100 + number;
    where = info->si_addr;
    if (context == NULL || info->si_signo != number) heard = -1;
}
static void *back[5];
static void faults(int number, siginfo_t *info, void *context)
{
    hears(number, info, context);
    __builtin_longjmp(back, 1);
}

static void signals(void)
{
    static char room[65536];
    stack_t stack = {room, sizeof room, 0}, was;
    struct sigaction action = {hears, 0, SA_SIGINFO | SA_RESTART}, old;
    sigset_t set = 1u << (SIGUSR2 - 1), now;
    MUST(sigaction(SIGUSR1, &action, NULL) == 0 && sigaction(SIGUSR2, &action, NULL) == 0 && sigaction(SIGUSR1, NULL, &old) == 0 && old.handler == hears);
    MUST(raise(SIGUSR1) == 0 && heard == SIGUSR1 && sigprocmask(SIG_BLOCK, &set, NULL) == 0 && kill(getpid(), SIGUSR2) == 0);
    MUST(heard == SIGUSR1 && sigpending(&now) == 0 && now == set && sigprocmask(SIG_UNBLOCK, &set, &now) == 0 && now == set && heard == SIGUSR1 * 100 + SIGUSR2);
    MUST(sigaltstack(&stack, &was) == 0 && was.ss_flags == 4);
    action.handler = faults;
    action.sa_flags |= SA_ONSTACK | 0x10;
    MUST(sigaction(SIGSEGV, &action, NULL) == 0 && sigaction(SIGBUS, &action, NULL) == 0);
    heard = 0;
    if (__builtin_setjmp(back) == 0) {
        *(volatile int *)64 = 1;
        MUST(0);
    }
    MUST((heard == SIGSEGV || heard == SIGBUS) && where == (void *)64);
    action.handler = NULL;
    MUST(sigaction(SIGSEGV, &action, NULL) == 0);
}

static void others(char *self)
{
    int both[2], status;
    char a[100];
    pid_t child = -1;
    MUST(pipe(both) == 0 && (child = fork()) >= 0);
    if (child == 0) {
        sum = 1;
        MUST(write(both[1], "child", 5) == 5);
        _exit(7);
    }
    MUST(waitpid(child, &status, 0) == child && status == 7 << 8 && read(both[0], a, 100) == 5 && sum == 60000);
    MUST((child = fork()) >= 0);
    if (child == 0) {
        kill(getpid(), SIGUSR1);
        abort();
    }
    MUST(waitpid(child, &status, 0) == child && (status & 0x7f) == SIGABRT);

    char *words[] = {self, "words", "a b", "", NULL}, *around[] = {"WOLF=grey", NULL};
    posix_spawn_file_actions_t list;
    posix_spawnattr_t how;
    sigset_t all = ~0u;
    MUST(posix_spawn_file_actions_init(&list) == 0 && posix_spawn_file_actions_adddup2(&list, both[1], 1) == 0);
    MUST(posix_spawnattr_init(&how) == 0 && posix_spawnattr_setflags(&how, 4) == 0 && posix_spawnattr_setsigdefault(&how, &all) == 0);
    MUST(posix_spawnp(&child, self, &list, &how, words, around) == 0 && waitpid(child, &status, 0) == child && status == 9 << 8);
    MUST(posix_spawnp(&child, "no-such-program", &list, NULL, words, NULL) == ENOENT);
    MUST(posix_spawn_file_actions_destroy(&list) == 0 && posix_spawnattr_destroy(&how) == 0);
    long count = read(both[0], a, sizeof a);
    MUST(count == 15 && memcmp(a, "3|a b||grey|11\n", 15) == 0);
}

static void surroundings(void)
{
    char a[1024];
    uint32_t size = sizeof a, count = 0;
    size_t length = sizeof count;
    MUST(getenv("NOWHERE") == NULL && setenv("NOWHERE", "x", 1) == 0 && setenv("NOWHERE", "y", 0) == 0 && same(getenv("NOWHERE"), "x"));
    MUST(environ[0] != NULL && unsetenv("NOWHERE") == 0 && getenv("NOWHERE") == NULL);
    MUST(_NSGetExecutablePath(a, &size) == 0 && access(a, 0) == 0);
    MUST(sysctlbyname("hw.ncpu", &count, &length, NULL, 0) == 0 && length == 4 && count == sysconf(58) && sysconf(29) == 4096);
    MUST(sysctlbyname("no.such", NULL, NULL, NULL, 0) == -1 && errno == ENOENT);
    struct utsname names;
    MUST(uname(&names) == 0 && same(names.sysname, "Darwin") && same(names.machine, "x86_64"));
    struct passwd person, *found;
    MUST(getpwuid_r(getuid(), &person, a, sizeof a, &found) == 0 && found == &person && person.pw_dir[0] == '/' && person.pw_uid == getuid());
    MUST(getentropy(a, 256) == 0 && getentropy(a, 257) == -1);
    MUST(dlsym((void *)-2, "strlen") != NULL && dlsym((void *)-2, "no_such_function") == NULL);

    int power, sign;
    MUST(sin(0) == 0 && pow(2, 10) == 1024 && fma(2, 3, 4) == 10 && frexp(8, &power) == 0.5 && power == 4 && floor(-0.5) == -1);
    MUST(lgamma_r(-0.5, &sign) > 1.26 && sign == -1 && nexttoward(1, 1 + 1e-19L) > 1 && nexttoward(1, 1) == 1 && nexttoward(1, 0) < 1);
}

static void options(void)
{
    char *words[] = {"check", "-ab", "-ofile", "-o", "two", "--long", "--with=x", "--wit", "y", "-z", "--", "rest", NULL};
    int flag = 0, which = -1;
    struct option list[] = {{"long", 0, &flag, 5}, {"with", 1, NULL, 'w'}, {"without", 0, NULL, 'n'}, {NULL, 0, NULL, 0}};
    opterr = 0;
#define NEXT getopt_long(12, words, "abo:", list, &which)
    MUST(NEXT == 'a' && NEXT == 'b' && NEXT == 'o' && same(optarg, "file") && NEXT == 'o' && same(optarg, "two"));
    MUST(NEXT == 0 && flag == 5 && which == 0 && NEXT == 'w' && same(optarg, "x") && which == 1);
    /* Part of a name that two begin with is neither. */
    MUST(NEXT == '?' && optind == 8);
    optind = 9;
    MUST(NEXT == '?' && optopt == 'z' && NEXT == -1 && optind == 11 && same(words[optind], "rest"));
}

static void last(void) { puts("check: the end"); }

int main(int count, char **words, char **around, char **apple)
{
    if (count > 1) {
        /* Started by itself: say what came. */
        MUST(environ == around);
        printf("%d|%s|%s|%s|%d\n", count - 1, words[2], words[3], getenv("WOLF"), own + 6);
        return 9;
    }
    MUST(begun && words[1] == NULL && strncmp(apple[0], "executable_path=", 16) == 0);
    texts();
    options();
    formats();
    memory();
    files();
    times();
    threads();
    signals();
    others(words[0]);
    surroundings();
    atexit(last);
    printf("check: all of it is as it should be\n");
    return 47;
}
