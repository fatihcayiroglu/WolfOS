/* What the test programs use of macOS' C library, with the numbers, layouts
 * and names it is published with. Written for WolfOS: no header of Apple's is
 * needed, and none is here. */
#ifndef WOLFOS_TEST_MAC_H
#define WOLFOS_TEST_MAC_H

#define NULL ((void *)0)
typedef unsigned long size_t, uint64_t, pthread_key_t;
typedef long ssize_t, off_t, time_t, int64_t;
typedef unsigned int uint32_t, uid_t, sigset_t;
typedef unsigned short uint16_t, mode_t;
typedef unsigned char uint8_t;
typedef int pid_t, int32_t;
typedef __builtin_va_list va_list;
#define va_start __builtin_va_start
#define va_end __builtin_va_end

extern int *__error(void);
#define errno (*__error())
enum { ENOENT = 2, EBADF = 9, ENOMEM = 12, EBUSY = 16, EEXIST = 17, EINVAL = 22, ERANGE = 34, EAGAIN = 35, ENAMETOOLONG = 63, ENOTEMPTY = 66 };

/* Text and memory */
size_t strlen(const char *), strlcpy(char *, const char *, size_t), strlcat(char *, const char *, size_t), strspn(const char *, const char *);
int strcmp(const char *, const char *), strncmp(const char *, const char *, size_t), strcasecmp(const char *, const char *), memcmp(const void *, const void *, size_t);
char *strcpy(char *, const char *), *strcat(char *, const char *), *strchr(const char *, int), *strrchr(const char *, int), *strstr(const char *, const char *);
char *strdup(const char *), *strtok_r(char *, const char *, char **), *strsep(char **, const char *), *strerror(int);
void *memcpy(void *, const void *, size_t), *memmove(void *, const void *, size_t), *memset(void *, int, size_t), *memmem(const void *, size_t, const void *, size_t);
void memset_pattern16(void *, const void *, size_t);
void *malloc(size_t), *calloc(size_t, size_t), *realloc(void *, size_t);
void free(void *);
int posix_memalign(void **, size_t, size_t);
long strtol(const char *, char **, int);
unsigned long strtoul(const char *, char **, int);
double strtod(const char *, char **);
int atoi(const char *), toupper(int), rand(void);
void qsort(void *, size_t, size_t, int (*)(const void *, const void *)), srand(unsigned);
void *bsearch(const void *, const void *, size_t, size_t, int (*)(const void *, const void *));
typedef struct {
    char magic[8], encoding[32];
    void *in, *out;
    int32_t invalid;
    uint32_t type[256], lower[256], upper[256];
} _RuneLocale;
extern _RuneLocale _DefaultRuneLocale;

/* Streams */
typedef struct __sFILE FILE;
extern FILE *__stdinp, *__stdoutp, *__stderrp;
#define stdout __stdoutp
#define stderr __stderrp
#define EOF (-1)
FILE *fopen(const char *, const char *) __asm("_fopen$DARWIN_EXTSN"), *fdopen(int, const char *) __asm("_fdopen$DARWIN_EXTSN"), *tmpfile(void);
int fclose(FILE *), fflush(FILE *), fgetc(FILE *), ungetc(int, FILE *), fputc(int, FILE *), fputs(const char *, FILE *), puts(const char *), putchar(int);
int feof(FILE *), ferror(FILE *), fileno(FILE *), fseek(FILE *, long, int), setvbuf(FILE *, char *, int, size_t), remove(const char *), rename(const char *, const char *);
long ftell(FILE *), getline(char **, size_t *, FILE *);
size_t fread(void *, size_t, size_t, FILE *), fwrite(const void *, size_t, size_t, FILE *);
char *fgets(char *, int, FILE *);
int printf(const char *, ...), fprintf(FILE *, const char *, ...), snprintf(char *, size_t, const char *, ...), asprintf(char **, const char *, ...);
int vsnprintf(char *, size_t, const char *, va_list), sscanf(const char *, const char *, ...), fscanf(FILE *, const char *, ...);

/* Files */
enum { O_RDONLY = 0, O_WRONLY = 1, O_RDWR = 2, O_NONBLOCK = 4, O_APPEND = 8, O_CREAT = 0x200, O_TRUNC = 0x400, O_EXCL = 0x800 };
enum { F_GETFD = 1, F_SETFD = 2, F_GETFL = 3, F_SETFL = 4 };
struct timespec { time_t tv_sec; long tv_nsec; };
struct timeval { time_t tv_sec; int tv_usec; };
struct stat {
    int st_dev; mode_t st_mode; uint16_t st_nlink; uint64_t st_ino; uid_t st_uid, st_gid; int st_rdev;
    struct timespec st_atimespec, st_mtimespec, st_ctimespec, st_birthtimespec;
    off_t st_size, st_blocks; int st_blksize; uint32_t st_flags, st_gen; int st_lspare; int64_t st_qspare[2];
};
struct statfs {
    uint32_t f_bsize; int32_t f_iosize; uint64_t f_blocks, f_bfree, f_bavail, f_files, f_ffree; int32_t f_fsid[2]; uid_t f_owner; uint32_t f_type, f_flags, f_fssubtype;
    char f_fstypename[16], f_mntonname[1024], f_mntfromname[1024]; uint32_t f_flags_ext, f_reserved[7];
};
struct statvfs { unsigned long f_bsize, f_frsize; uint32_t f_blocks, f_bfree, f_bavail, f_files, f_ffree, f_favail; unsigned long f_fsid, f_flag, f_namemax; };
struct dirent { uint64_t d_ino, d_seekoff; uint16_t d_reclen, d_namlen; uint8_t d_type; char d_name[1024]; };
typedef struct DIR DIR;
int open(const char *, int, ...), close(int), pipe(int *), dup2(int, int), unlink(const char *), mkdir(const char *, mode_t), rmdir(const char *);
int fcntl(int, int, ...), ftruncate(int, off_t), access(const char *, int), chdir(const char *), isatty(int), utimes(const char *, const struct timeval *);
long pathconf(const char *, int);
ssize_t read(int, void *, size_t), write(int, const void *, size_t), pread(int, void *, size_t, off_t);
off_t lseek(int, off_t, int);
char *getcwd(char *, size_t), *realpath(const char *, char *) __asm("_realpath$DARWIN_EXTSN"), *dirname(char *), *basename(char *);
int lstat(const char *, struct stat *) __asm("_lstat$INODE64"), symlink(const char *, const char *);
ssize_t readlink(const char *, char *, size_t);
#define S_ISLNK(mode) (((mode) & 0xf000) == 0xa000)
#define S_ISREG(mode) (((mode) & 0xf000) == 0x8000)
int stat(const char *, struct stat *) __asm("_stat$INODE64"), fstat(int, struct stat *) __asm("_fstat$INODE64");
int statfs(const char *, struct statfs *) __asm("_statfs$INODE64"), fstatfs(int, struct statfs *) __asm("_fstatfs$INODE64"), statvfs(const char *, struct statvfs *);
DIR *opendir(const char *) __asm("_opendir$INODE64");
struct dirent *readdir(DIR *) __asm("_readdir$INODE64");
int readdir_r(DIR *, struct dirent *, struct dirent **) __asm("_readdir_r$INODE64"), closedir(DIR *), mkstemp(char *);
enum { PROT_READ = 1, PROT_WRITE = 2, MAP_SHARED = 1, MAP_PRIVATE = 2, MAP_ANON = 0x1000 };
#define MAP_FAILED ((void *)-1)
void *mmap(void *, size_t, int, int, int, off_t);
int munmap(void *, size_t), mprotect(void *, size_t, int);

/* The process and others */
extern char **environ;
void exit(int) __attribute__((noreturn)), _exit(int) __attribute__((noreturn)), abort(void) __attribute__((noreturn));
int dup(int);
int atexit(void (*)(void)), setenv(const char *, const char *, int), unsetenv(const char *);
char *getenv(const char *);
pid_t fork(void), getpid(void), getppid(void), waitpid(pid_t, int *, int);
struct option { const char *name; int has_arg, *flag, val; };
extern char *optarg;
extern int optind, opterr, optopt;
int getopt_long(int, char *const *, const char *, const struct option *, int *);
int execv(const char *, char *const *), execvp(const char *, char *const *);
typedef void *posix_spawnattr_t, *posix_spawn_file_actions_t;
int posix_spawnp(pid_t *, const char *, const posix_spawn_file_actions_t *, const posix_spawnattr_t *, char *const *, char *const *);
int posix_spawn_file_actions_init(posix_spawn_file_actions_t *), posix_spawn_file_actions_destroy(posix_spawn_file_actions_t *);
int posix_spawn_file_actions_adddup2(posix_spawn_file_actions_t *, int, int);
int posix_spawnattr_init(posix_spawnattr_t *), posix_spawnattr_destroy(posix_spawnattr_t *), posix_spawnattr_setflags(posix_spawnattr_t *, short);
int posix_spawnattr_setsigdefault(posix_spawnattr_t *, const sigset_t *);
struct passwd { char *pw_name, *pw_passwd; uid_t pw_uid, pw_gid; time_t pw_change; char *pw_class, *pw_gecos, *pw_dir, *pw_shell; time_t pw_expire; };
int getpwuid_r(uid_t, struct passwd *, char *, size_t, struct passwd **);
uid_t getuid(void);
long sysconf(int);
int sysctlbyname(const char *, void *, size_t *, void *, size_t), _NSGetExecutablePath(char *, uint32_t *), getentropy(void *, size_t);
struct utsname { char sysname[256], nodename[256], release[256], version[256], machine[256]; };
int uname(struct utsname *);
void *dlsym(void *, const char *);

/* Signals */
enum { SIGABRT = 6, SIGBUS = 10, SIGSEGV = 11, SIGCHLD = 20, SIGUSR1 = 30, SIGUSR2 = 31 };
enum { SA_ONSTACK = 1, SA_RESTART = 2, SA_SIGINFO = 0x40, SIG_BLOCK = 1, SIG_UNBLOCK = 2 };
typedef struct { int si_signo, si_errno, si_code, si_pid; uid_t si_uid; int si_status; void *si_addr; long rest[9]; } siginfo_t;
struct sigaction { void (*handler)(int, siginfo_t *, void *); sigset_t sa_mask; int sa_flags; };
typedef struct { void *ss_sp; size_t ss_size; int ss_flags; } stack_t;
int sigaction(int, const struct sigaction *, struct sigaction *), sigprocmask(int, const sigset_t *, sigset_t *), sigpending(sigset_t *), raise(int), kill(pid_t, int);
int sigaltstack(const stack_t *, stack_t *);

/* Time */
struct tm { int tm_sec, tm_min, tm_hour, tm_mday, tm_mon, tm_year, tm_wday, tm_yday, tm_isdst; long tm_gmtoff; char *tm_zone; };
time_t time(time_t *), timegm(struct tm *);
struct tm *gmtime_r(const time_t *, struct tm *);
size_t strftime(char *, size_t, const char *, const struct tm *);
char *strptime(const char *, const char *, struct tm *);
int clock_gettime(int, struct timespec *), nanosleep(const struct timespec *, struct timespec *), gettimeofday(struct timeval *, void *);
uint64_t mach_absolute_time(void);

/* Threads */
typedef struct _opaque_pthread_t *pthread_t;
typedef struct { long sig; char rest[56]; } pthread_mutex_t, pthread_attr_t;
typedef struct { long sig; char rest[40]; } pthread_cond_t;
typedef struct { long sig; char rest[8]; } pthread_mutexattr_t, pthread_once_t;
typedef struct { long sig; char rest[192]; } pthread_rwlock_t;
#define PTHREAD_MUTEX_INITIALIZER {0x32AAABA7, {0}}
#define PTHREAD_COND_INITIALIZER {0x3CB0B1BB, {0}}
#define PTHREAD_ONCE_INIT {0x30B1BCBA, {0}}
#define PTHREAD_RWLOCK_INITIALIZER {0x2DA8B3B4, {0}}
int pthread_create(pthread_t *, const pthread_attr_t *, void *(*)(void *), void *), pthread_join(pthread_t, void **), pthread_detach(pthread_t);
int pthread_mutex_lock(pthread_mutex_t *), pthread_mutex_trylock(pthread_mutex_t *), pthread_mutex_unlock(pthread_mutex_t *), pthread_mutex_init(pthread_mutex_t *, const pthread_mutexattr_t *);
int pthread_mutexattr_init(pthread_mutexattr_t *), pthread_mutexattr_settype(pthread_mutexattr_t *, int), pthread_mutex_destroy(pthread_mutex_t *);
int pthread_cond_wait(pthread_cond_t *, pthread_mutex_t *), pthread_cond_signal(pthread_cond_t *), pthread_cond_broadcast(pthread_cond_t *);
int pthread_cond_timedwait(pthread_cond_t *, pthread_mutex_t *, const struct timespec *);
int pthread_rwlock_rdlock(pthread_rwlock_t *), pthread_rwlock_wrlock(pthread_rwlock_t *), pthread_rwlock_unlock(pthread_rwlock_t *), pthread_rwlock_trywrlock(pthread_rwlock_t *);
int pthread_once(pthread_once_t *, void (*)(void)), pthread_key_create(pthread_key_t *, void (*)(void *)), pthread_setspecific(pthread_key_t, const void *);
void *pthread_getspecific(pthread_key_t);
pthread_t pthread_self(void);
void *pthread_get_stackaddr_np(pthread_t);
size_t pthread_get_stacksize_np(pthread_t);
int pthread_attr_init(pthread_attr_t *), pthread_attr_setstacksize(pthread_attr_t *, size_t);
struct termios { unsigned long c_iflag, c_oflag, c_cflag, c_lflag; unsigned char c_cc[20]; unsigned long c_ispeed, c_ospeed; };
struct winsize { unsigned short ws_row, ws_col, ws_xpixel, ws_ypixel; };
struct itimerval { struct timeval it_interval, it_value; };
int tcgetattr(int, struct termios *), tcsetattr(int, int, const struct termios *), tcflush(int, int), ioctl(int, unsigned long, ...), tcsetpgrp(int, pid_t), setpgid(pid_t, pid_t);
pid_t tcgetpgrp(int), getpgrp(void);
void cfmakeraw(struct termios *);
char *ttyname(int);
int setitimer(int, const struct itimerval *, struct itimerval *), pause(void), usleep(unsigned);

typedef struct dispatch_semaphore_s *dispatch_semaphore_t;
dispatch_semaphore_t dispatch_semaphore_create(long);
long dispatch_semaphore_wait(dispatch_semaphore_t, uint64_t), dispatch_semaphore_signal(dispatch_semaphore_t);
uint64_t dispatch_time(uint64_t, int64_t);
void dispatch_release(void *);

double sin(double), pow(double, double), fma(double, double, double), lgamma_r(double, int *), nexttoward(double, long double), frexp(double, int *), floor(double);

#endif
