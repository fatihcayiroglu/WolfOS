//! What a program can ask for, by the names Apple's libraries have it under.

use core::ffi::c_void;

use crate::{block, cxx, cxxcount, cxxlib, cxxthread, dispatch, file, folder, found, lookup, math, memory, objc, old, options, parts, person, process, queue, signal, socket, spawn, stdio, stream, string, swift, system, terminal, thread, time, tree, unwind};

/// Something at an address of this program.
struct Place(*const ());
// SAFETY: it is only an address.
unsafe impl Sync for Place {}

unsafe extern "C" {
    fn memcpy(to: *mut c_void, from: *const c_void, count: usize) -> *mut c_void;
    fn memmove(to: *mut c_void, from: *const c_void, count: usize) -> *mut c_void;
    fn memset(to: *mut c_void, value: i32, count: usize) -> *mut c_void;
    fn memcmp(a: *const c_void, b: *const c_void, count: usize) -> i32;
}

/// `"name" is what it is`, where the name is not the same here, and all those
/// of a module where it is.
macro_rules! names {
    ($([$module:ident $($same:ident)*])* ; $($name:literal $what:expr;)*) => {
        static NAMES: &[(&str, Place)] = &[
            $($((concat!("_", stringify!($same)), Place($module::$same as *const ())),)*)*
            $(($name, Place($what as *const ())),)*
        ];
    };
}
names! {
    [file
        chroot copyfile_state_alloc copyfile_state_free copyfile_state_get fcopyfile access basename chdir chmod chown close confstr creat dirname dup dup2 faccessat fchdir fchmod fchmodat fchown fcntl flock fpathconf
        fsync ftruncate futimens futimes getcwd ioctl isatty lchown link lseek madvise mkdir mkdirat mkdtemp mkstemp mmap mprotect msync munmap
        open openat pathconf pipe poll posix_madvise pread pselect pwrite read readlink readlinkat readv realpath renameat rmdir select symlink truncate
        umask unlink unlinkat utimensat utimes write writev]
    [math
        acos acosf acosh acoshf asin asinf asinh asinhf atan atan2 atan2f atanf atanh atanhf cbrt cbrtf ceil ceilf copysign copysignf cos cosf
        cosh coshf erf erfc erfcf erff exp exp2 exp2f expf expm1 expm1f fabs fabsf fdim fdimf floor floorf fma fmaf fmax fmaxf fmin fminf fmod
        fmodf frexp hypot hypotf ilogb j0 j1 jn ldexp ldexpf lgamma lgamma_r lgammaf log log10 log10f log1p log1pf log2 log2f logb logf lrint
        lround modf modff nearbyint nextafter nextafterf nexttoward pow powf remainder remainderf rint rintf round roundf scalb scalbln sin
        sinf sinh sinhf sqrt sqrtf tan tanf tanh tanhf tgamma tgammaf trunc truncf y0 y1 yn]
    [old asl_close asl_free asl_log asl_new asl_open asl_send asl_set getxattr fgetxattr lchmod listxattr flistxattr removexattr fremovexattr setxattr fsetxattr]
    [memory aligned_alloc calloc free malloc malloc_size posix_memalign realloc reallocf valloc]
    [lookup
        freeaddrinfo gai_strerror getaddrinfo gethostbyname getnameinfo inet_addr inet_aton inet_ntoa inet_ntop inet_pton]
    [queue kevent kqueue]
    [socket
        accept bind connect getpeername getsockname getsockopt if_indextoname if_nametoindex listen recv recvfrom recvmsg send sendmsg
        sendto setsockopt shutdown socket socketpair]
    [options getopt getopt_long]
    [parts dladdr dlclose dlerror dlopen dlsym]
    [person
        getegid geteuid getgid getgrgid getgrgid_r getgrnam getgrnam_r getgroups getpwnam getpwnam_r getpwuid getpwuid_r getuid setgid
        setgroups setuid]
    [process
        abort atexit execv execve execvp exit fork getenv getpgid getpgrp getpid getppid getpriority getprogname getrlimit getrusage putenv
        setenv setpgid setprogname setrlimit setsid unsetenv wait waitpid]
    [signal
        kill killpg pthread_sigmask raise sigaction sigaddset sigaltstack sigdelset sigemptyset sigfillset sigismember signal sigpending
        sigprocmask sigsuspend pause]
    [spawn posix_spawn posix_spawnp system]
    [stdio
        asprintf clearerr dprintf err errx fclose fdopen feof ferror fflush fgetc fgets fileno flockfile fopen fprintf fputc fputs fread freopen fscanf
        fseek ftell funlockfile fwrite getchar getdelim getline perror printf putchar puts remove rename rewind scanf setbuf setvbuf snprintf
        sprintf sscanf tmpfile ungetc vasprintf vdprintf verr verrx vfprintf vfscanf vprintf vscanf vsnprintf vsprintf vsscanf vwarn vwarnx warn warnx]
    [string
        abs arc4random arc4random_buf arc4random_uniform atof atoi atol bcopy bsearch bzero div getentropy isalnum isalpha isascii isblank
        iscntrl isdigit isgraph islower isprint ispunct isspace isupper isxdigit labs ldiv memccpy memchr memmem memset_pattern16
        memset_pattern4 memset_pattern8 mergesort qsort qsort_r rand random setlocale srand stpcpy stpncpy strcasecmp strcasestr strcat strchr
        strcmp strcpy strcspn strdup strerror strerror_r strlcat strlcpy strlen strncasecmp strncat strncmp strncpy strndup strnlen strnstr
        strpbrk strrchr strsep strsignal strspn strstr strtod strtof strtok strtok_r strtol strtoul strxfrm tolower toupper]
    [system gethostname getloadavg getpagesize sync sysconf sysctl sysctlbyname uname]
    [terminal
        cfgetispeed cfgetospeed cfmakeraw cfsetispeed cfsetospeed cfsetspeed tcdrain tcflush tcgetattr tcgetpgrp tcgetsid tcsetattr tcsetpgrp
        ttyname ttyname_r]
    [thread
        _tlv_atexit _tlv_bootstrap dispatch_once_f dispatch_time os_unfair_lock_lock os_unfair_lock_trylock os_unfair_lock_unlock pthread_attr_destroy
        pthread_attr_getdetachstate pthread_attr_getstacksize pthread_attr_init pthread_attr_setdetachstate pthread_attr_setstacksize
        pthread_cond_broadcast pthread_cond_destroy pthread_cond_init pthread_cond_signal pthread_cond_timedwait
        pthread_cond_timedwait_relative_np pthread_cond_wait pthread_condattr_destroy pthread_condattr_init pthread_create pthread_detach
        pthread_equal pthread_exit pthread_get_stackaddr_np pthread_get_stacksize_np pthread_getname_np pthread_getspecific pthread_join
        pthread_key_create pthread_key_delete pthread_kill pthread_mach_thread_np pthread_main_np pthread_mutex_destroy pthread_mutex_init
        pthread_mutex_lock pthread_mutex_trylock pthread_mutex_unlock pthread_mutexattr_destroy pthread_mutexattr_gettype
        pthread_mutexattr_init pthread_mutexattr_settype pthread_once pthread_rwlock_destroy pthread_rwlock_init pthread_rwlock_rdlock
        pthread_rwlock_tryrdlock pthread_rwlock_trywrlock pthread_rwlock_unlock pthread_rwlock_wrlock pthread_self pthread_setname_np
        pthread_setspecific pthread_threadid_np sched_yield]
    [time
        alarm asctime asctime_r clock_getres clock_gettime clock_gettime_nsec_np ctime ctime_r difftime gettimeofday gmtime gmtime_r
        mach_absolute_time mach_timebase_info nanosleep setitimer sleep strftime strptime time timegm tzset usleep] ;
    "_memcpy" memcpy;
    "_memmove" memmove;
    "_memset" memset;
    "_memcmp" memcmp;
    "_bcmp" memcmp;
    "___bzero" string::bzero;
    "___memcpy_chk" string::memcpy_checked;
    "___memmove_chk" string::memcpy_checked;
    "___memset_chk" string::memset_checked;
    "___strcpy_chk" string::strcpy_checked;
    "___strcat_chk" string::strcat_checked;
    "___strncpy_chk" string::strncpy_checked;
    "___sprintf_chk" stdio::sprintf_checked;
    "___snprintf_chk" stdio::snprintf_checked;
    "___vsprintf_chk" stdio::vsprintf_checked;
    "___vsnprintf_chk" stdio::vsnprintf_checked;
    "_index" string::strchr;
    "_rindex" string::strrchr;
    "_strcoll" string::strcmp;
    "_atoll" string::atol;
    "_llabs" string::labs;
    "_lldiv" string::ldiv;
    "_strtoll" string::strtol;
    "_strtoimax" string::strtol;
    "_strtoull" string::strtoul;
    "_strtoumax" string::strtoul;
    "_strtoq" string::strtol;
    "_strtouq" string::strtoul;
    "_srandom" string::srand;
    "_CCRandomGenerateBytes" string::random_bytes;
    "_heapsort" string::mergesort;
    "___maskrune" string::maskrune;
    "___tolower" string::tolower;
    "___toupper" string::toupper;
    "___exp10" math::exp10;
    "___exp10f" math::exp10f;
    "___sincos_stret" math::sincos;
    "___sincosf_stret" math::sincosf;
    "_llround" math::lround;
    "_llrint" math::lrint;
    "_scalbn" math::ldexp;
    "_scalbnf" math::ldexpf;
    "_drem" math::remainder;
    "_clonefile" file::no_clone;
    "_clonefileat" file::no_clone;
    "_fclonefileat" file::no_clone;
    "___darwin_check_fd_set_overflow" file::set_overflow;
    "_getc" stdio::fgetc;
    "_getc_unlocked" stdio::fgetc;
    "_getchar_unlocked" stdio::getchar;
    "_putc" stdio::fputc;
    "_putc_unlocked" stdio::fputc;
    "_putchar_unlocked" stdio::putchar;
    "_fseeko" stdio::fseek;
    "_ftello" stdio::ftell;
    "___error" system::errno_at;
    "___getpagesize" system::getpagesize;
    "_clock" time::clock_used;
    // Without zones the time here is the time everywhere.
    "_localtime" time::gmtime;
    "_localtime_r" time::gmtime_r;
    "_mktime" time::timegm;
    "_timelocal" time::timegm;
    "_dispatch_walltime" thread::dispatch_walltime;
    "__exit" process::exit_now;
    "__Exit" process::exit_now;
    "_quick_exit" process::exit_now;
    "___cxa_atexit" process::cxa_atexit;
    "_atexit_b" process::atexit_block;
    "___cxa_finalize" process::cxa_finalize;
    "___assert_rtn" process::assert_failed;
    "___stack_chk_fail" process::stack_smashed;
    "__NSGetArgc" process::words_count;
    "__NSGetArgv" process::words;
    "__NSGetEnviron" process::around_at;
    "__NSGetExecutablePath" parts::executable_path;
    "__dyld_image_count" parts::image_count;
    "__dyld_get_image_header" parts::image_header;
    "__dyld_get_image_name" parts::image_name;
    "__dyld_get_image_vmaddr_slide" parts::image_moved;
    "__dyld_register_func_for_add_image" parts::hear_of_images;
    "__dyld_register_func_for_remove_image" parts::hear_of_images_that_go;
    "_stat$INODE64" file::stat;
    "_lstat$INODE64" file::lstat;
    "_fstat$INODE64" file::fstat;
    "_fstatat$INODE64" file::fstatat;
    "_statfs$INODE64" file::statfs;
    "_fstatfs$INODE64" file::fstatfs;
    "_statvfs" file::statvfs;
    "_fstatvfs" file::fstatvfs;
    "_opendir$INODE64" folder::opendir;
    "_fdopendir$INODE64" folder::fdopendir;
    "_readdir$INODE64" folder::readdir;
    "_readdir_r$INODE64" folder::readdir_r;
    "_rewinddir$INODE64" folder::rewinddir;
    "_closedir" folder::closedir;
    "_dirfd" folder::dirfd;
    "_posix_spawnattr_init" spawn::attributes_init;
    "_posix_spawnattr_destroy" spawn::attributes_destroy;
    "_posix_spawnattr_setflags" spawn::attributes_setflags;
    "_posix_spawnattr_getflags" spawn::attributes_getflags;
    "_posix_spawnattr_setpgroup" spawn::attributes_setgroup;
    "_posix_spawnattr_setsigmask" spawn::attributes_setmask;
    "_posix_spawnattr_setsigdefault" spawn::attributes_setdefaults;
    "_posix_spawn_file_actions_init" spawn::actions_init;
    "_posix_spawn_file_actions_destroy" spawn::actions_destroy;
    "_posix_spawn_file_actions_addclose" spawn::add_close;
    "_posix_spawn_file_actions_adddup2" spawn::add_dup2;
    "_posix_spawn_file_actions_addopen" spawn::add_open;
    "_posix_spawn_file_actions_addchdir_np" spawn::add_chdir;
    "_fts_open$INODE64" tree::fts_open;
    "_fts_read$INODE64" tree::fts_read;
    "_fts_children$INODE64" tree::fts_children;
    "_fts_set$INODE64" tree::fts_set;
    "_fts_close$INODE64" tree::fts_close;
    "__Unwind_RaiseException" unwind::raise;
    "__Unwind_Resume_or_Rethrow" unwind::raise;
    "__Unwind_DeleteException" unwind::delete;
    "__Unwind_Backtrace" unwind::backtrace;
    "_backtrace" unwind::calls;
    "_backtrace_symbols" unwind::calls_shown;
    "__Unwind_Resume" unwind::resume;
    "__Unwind_FindEnclosingFunction" unwind::enclosing;
    "__Unwind_GetCFA" unwind::get_stack;
    "__Unwind_GetDataRelBase" unwind::no_base;
    "__Unwind_GetGR" unwind::get;
    "__Unwind_GetIP" unwind::get_ip;
    "__Unwind_GetIPInfo" unwind::get_ip_info;
    "__Unwind_GetLanguageSpecificData" unwind::get_language;
    "__Unwind_GetRegionStart" unwind::get_start;
    "__Unwind_GetTextRelBase" unwind::no_base;
    "__Unwind_SetGR" unwind::set;
    "__Unwind_SetIP" unwind::set_ip;
    "____chkstk_darwin" chkstk;
}

/// Touch each page of a large part of the stack, whose size is in `rax`, in
/// turn: so one that is too large meets the page that nothing may touch.
#[unsafe(naked)]
extern "C" fn chkstk() {
    core::arch::naked_asm!(
        "push rcx", "push rax", "lea rcx, [rsp + 24]", "2:", "cmp rax, 4096", "jb 3f", "sub rcx, 4096", "test [rcx], rcx", "sub rax, 4096", "jmp 2b",
        "3:", "sub rcx, rax", "test [rcx], rcx", "pop rax", "pop rcx", "ret"
    )
}

/// Things, not functions.
fn thing(name: &str) -> Option<*const ()> {
    Some(match name {
        "___stdinp" => stdio::named(0),
        "___stdoutp" => stdio::named(1),
        "___stderrp" => stdio::named(2),
        "_h_errno" => lookup::H_ERRNO.at(),
        "_optarg" => options::WORD.at().cast(),
        "_optind" => options::NEXT.at().cast(),
        "_opterr" => options::SAY.at().cast(),
        "_optopt" => options::WHICH.at().cast(),
        "_optreset" => options::AGAIN.at().cast(),
        "_environ" => process::environ(),
        "___stack_chk_guard" => (&raw const process::GUARD).cast(),
        "__DefaultRuneLocale" => string::runes(),
        _ => return None,
    })
}

/// What Objective-C needs, and what is written in it.
fn modern(name: &str) -> Option<*const ()> {
    objc::find_name(name).or_else(|| block::find_name(name)).or_else(|| dispatch::find_name(name)).or_else(|| found::find_name(name))
}

/// Where it is; None for what is not there.
pub fn find(name: &str) -> Option<*const ()> {
    let known = |name: &str| NAMES.iter().find(|n| n.0 == name).map(|n| n.1.0).or_else(|| thing(name)).or_else(|| cxx::find(name)).or_else(|| cxxlib::find(name)).or_else(|| cxxthread::find(name)).or_else(|| cxxcount::find(name)).or_else(|| stream::find(name)).or_else(|| old::find(name)).or_else(|| swift::find(name)).or_else(|| modern(name));
    // What is behind `$` says which of its kinds is meant. Here is only the
    // newest, but for those whose older records are others: these have it in
    // their name above.
    known(name).or_else(|| known(name.split_once('$')?.0))
}
