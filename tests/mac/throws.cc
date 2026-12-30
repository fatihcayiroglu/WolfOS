/* C++ for scripts/qemu_desktop_mac_smoke.py: what is thrown, through what, and who
 * takes it; what a thing is; and texts. Built without any C++ library's headers:
 * what is used of it stands here, as the C++ ABI has it. Ends with 48. */
extern "C" {
#include "mac.h"
void *__cxa_current_primary_exception(void);
void __cxa_rethrow_primary_exception(void *);
void __cxa_decrement_exception_refcount(void *);
}
namespace std {
class type_info {
public:
    virtual ~type_info();
    const char *name;
};
class exception {
public:
    virtual ~exception() noexcept;
    virtual const char *what() const noexcept;
};
class runtime_error : public exception {
    const char *text;
public:
    explicit runtime_error(const char *);
    runtime_error(const runtime_error &) noexcept;
    ~runtime_error() noexcept override;
    const char *what() const noexcept override;
};
class bad_alloc : public exception {
public:
    ~bad_alloc() noexcept override;
    const char *what() const noexcept override;
};
class bad_cast : public exception {
public:
    ~bad_cast() noexcept override;
    const char *what() const noexcept override;
};
class logic_error : public exception {
    const char *text;
public:
    ~logic_error() noexcept override;
    const char *what() const noexcept override;
};
class out_of_range : public logic_error {
public:
    ~out_of_range() noexcept override;
};
int uncaught_exceptions() noexcept;
/* As a program made with libc++ has it: the class it is an instance of is named
 * by its parts, and its functions are the library's. */
inline namespace __1 {
template <class> struct char_traits;
template <class> class allocator;
template <class C, class T, class A> class basic_string {
    unsigned long words[3];
    void __init(const C *, unsigned long);
public:
    basic_string(const C *from) { __init(from, strlen(from)); }
    basic_string(const basic_string &);
    ~basic_string();
    basic_string &operator=(const basic_string &);
    basic_string &append(const C *);
    basic_string &append(const C *, unsigned long);
    basic_string &insert(unsigned long, const C *);
    basic_string &replace(unsigned long, unsigned long, const C *, unsigned long);
    basic_string &erase(unsigned long, unsigned long);
    void push_back(C);
    void resize(unsigned long, C);
    void reserve(unsigned long);
    unsigned long find(const C *, unsigned long, unsigned long) const;
    unsigned long rfind(C, unsigned long) const;
    int compare(const C *) const;
    C &at(unsigned long);
    bool isLong() const { return words[0] & 1; }
    unsigned long size() const { return isLong() ? words[1] : (words[0] & 0xff) >> 1; }
    const C *data() const { return isLong() ? (const C *)words[2] : (const C *)this + 1; }
};
typedef basic_string<char, char_traits<char>, allocator<char>> string;
string to_string(int);
/* Only its functions that are the library's own. */
template <class C, class T> class basic_ostream {
public:
    basic_ostream &operator<<(int);
    basic_ostream &operator<<(unsigned long);
    basic_ostream &operator<<(bool);
    basic_ostream &write(const C *, long);
    basic_ostream &flush();
};
extern basic_ostream<char, char_traits<char>> cout;
int stoi(const string &, unsigned long *, int);
class mutex {
    pthread_mutex_t own = PTHREAD_MUTEX_INITIALIZER;
public:
    ~mutex();
    void lock();
    bool try_lock() noexcept;
    void unlock() noexcept;
};
class recursive_mutex {
    pthread_mutex_t own;
public:
    recursive_mutex();
    ~recursive_mutex();
    void lock();
    void unlock() noexcept;
};
template <class M> class unique_lock {
    M *of;
    bool is;
public:
    explicit unique_lock(M &m) : of(&m), is(true) { m.lock(); }
    ~unique_lock() { if (is) of->unlock(); }
};
template <long N, long D> class ratio;
namespace chrono {
template <class R, class P> struct duration { R count; };
struct system_clock { static long now() noexcept; };
template <class C, class D> struct time_point { D since; };
}
typedef chrono::duration<long long, ratio<1, 1000000000>> nanoseconds;
class condition_variable {
    pthread_cond_t own = PTHREAD_COND_INITIALIZER;
public:
    ~condition_variable();
    void notify_all() noexcept;
    void wait(unique_lock<mutex> &) noexcept;
    void __do_timed_wait(unique_lock<mutex> &, chrono::time_point<chrono::system_clock, nanoseconds>) noexcept;
};
class __thread_struct {
    void *own;
public:
    __thread_struct();
    ~__thread_struct();
};
unsigned long &__thread_local_data();
class thread {
public:
    pthread_t own;
    ~thread();
    void join();
    static unsigned hardware_concurrency() noexcept;
};
class error_category {
public:
    virtual ~error_category() noexcept;
    virtual const char *name() const noexcept = 0;
};
/* What `shared_ptr` and `weak_ptr` count with. */
class __shared_count {
protected:
    long more;
    virtual ~__shared_count();
private:
    virtual void __on_zero_shared() noexcept = 0;
public:
    explicit __shared_count(long more_) noexcept : more(more_) {}
};
class __shared_weak_count : private __shared_count {
    long more_know;
public:
    explicit __shared_weak_count(long more_) noexcept : __shared_count(more_), more_know(more_) {}
protected:
    ~__shared_weak_count() override;
public:
    void __add_shared() noexcept;
    void __add_weak() noexcept;
    void __release_shared() noexcept;
    void __release_weak() noexcept;
    __shared_weak_count *lock() noexcept;
    virtual const void *__get_deleter(const std::type_info &) const noexcept;
private:
    virtual void __on_zero_shared_weak() noexcept = 0;
};
class system_error : public runtime_error {
public:
    int value;
    const error_category *of;
    ~system_error() noexcept override;
};
[[noreturn]] void __throw_system_error(int, const char *);
}
}

static int line;
#define MUST(what) do { line = __LINE__; if (!(what)) failed(#what); } while (0)
static void failed(const char *what)
{
    fprintf(stderr, "throws: line %d: %s\n", line, what);
    _exit(1);
}
static bool same(const char *a, const char *b) { return strcmp(a, b) == 0; }

/* What was made and is not yet gone. */
static int alive;
struct Counted {
    int value;
    explicit Counted(int value) : value(value) { alive++; }
    Counted(const Counted &other) : value(other.value) { alive++; }
    ~Counted() { alive--; }
};
struct Left { virtual ~Left() {} int left = 1; };
struct Right { virtual ~Right() {} int right = 2; };
struct Both : Left, Right { int both = 3; };
struct Hidden : private Left {};
struct Root { virtual ~Root() {} int root = 4; };
struct A : virtual Root { int a = 5; };
struct B : virtual Root { int b = 6; };
struct Diamond : A, B { int d = 7; };
struct TwoLefts1 : Left {};
struct TwoLefts2 : Left {};
struct Twice : TwoLefts1, TwoLefts2 {};
struct Own : std::runtime_error {
    int code;
    explicit Own(int code) : std::runtime_error("our own"), code(code) {}
};

__attribute__((noinline)) static void deep(int depth, int what)
{
    Counted here(depth);
    /* Frames of many sizes, and registers that are used across the calls. */
    volatile char *room = (volatile char *)__builtin_alloca(64 * (depth % 5 + 1));
    room[0] = (char)depth;
    if (depth > 0) {
        deep(depth - 1, what);
        MUST(false);
    }
    switch (what) {
    case 0: throw 42;
    case 1: throw Counted(7);
    case 2: throw Both();
    case 3: throw "a text";
    case 4: throw Own(9);
    case 5: throw Hidden();
    case 6: throw Diamond();
    case 7: throw Twice();
    case 8: throw (Both *)nullptr;
    }
}

template <class T> static int takes(int what)
{
    try {
        deep(3, what);
    } catch (T) {
        return 1;
    } catch (...) {
        return 0;
    }
    return 2;
}

/* A frame as large as only its code can say. */
__attribute__((noinline)) static int large(int what)
{
    volatile char room[100000];
    room[what] = 1;
    try {
        deep(2, what);
    } catch (int value) {
        return value + room[what];
    }
    return 0;
}

static void throwing(void)
{
    try {
        deep(20, 0);
    } catch (long) {
        MUST(false);
    } catch (int value) {
        MUST(value == 42 && alive == 0);
    }
    try {
        deep(9, 1);
    } catch (const Counted &one) {
        MUST(one.value == 7 && alive == 1 && std::uncaught_exceptions() == 0);
    }
    MUST(alive == 0);
    try {
        deep(5, 2);
    } catch (Right &right) {
        MUST(right.right == 2 && static_cast<Both &>(right).both == 3);
    }
    try {
        deep(5, 6);
    } catch (Root &root) {
        MUST(root.root == 4);
    }
    MUST(takes<const char *>(3) == 1 && takes<char *>(3) == 0 && takes<const void *>(3) == 1 && takes<int>(3) == 0);
    MUST(takes<Left>(2) == 1 && takes<Left>(5) == 0 && takes<Left>(7) == 0 && takes<Left *>(8) == 1 && takes<Right *>(8) == 1 && takes<A *>(8) == 0);
    MUST(large(0) == 43);

    /* Again, from within, and while another is held. */
    int seen = 0;
    try {
        try {
            deep(2, 1);
        } catch (Counted &one) {
            one.value = 8;
            try {
                throw 1;
            } catch (int) {
                seen++;
            }
            throw;
        }
    } catch (Counted &one) {
        seen += one.value;
    }
    MUST(seen == 9 && alive == 0);
}

static void library(void)
{
    try {
        deep(4, 4);
    } catch (const std::exception &error) {
        MUST(same(error.what(), "our own") && dynamic_cast<const Own &>(error).code == 9);
    }
    try {
        char *volatile much = new char[1ul << 46];
        MUST(much == nullptr);
    } catch (const std::bad_alloc &error) {
        MUST(same(error.what(), "std::bad_alloc"));
    }
    Both both;
    Left *left = &both;
    Diamond diamond;
    Root *root = &diamond;
    MUST(dynamic_cast<Right *>(left) == &both && dynamic_cast<Both *>(left) == &both && dynamic_cast<A *>(left) == nullptr);
    MUST(dynamic_cast<B *>(root)->b == 6 && dynamic_cast<A *>(static_cast<B *>(&diamond))->a == 5 && dynamic_cast<void *>(root) == &diamond);
    Twice twice;
    MUST(dynamic_cast<TwoLefts2 *>(static_cast<TwoLefts1 *>(&twice)) == static_cast<TwoLefts2 *>(&twice));
    int bad = 0;
    try {
        bad = dynamic_cast<A &>(*left).a;
    } catch (const std::bad_cast &) {
        bad = 1;
    }
    MUST(bad == 1);
}

struct Once {
    Once()
    {
        static int tries;
        if (tries++ == 0) throw 5;
    }
};
static void once(void)
{
    static Once one;
}
static void *in_thread(void *kept)
{
    int sum = 0;
    for (int round = 0; round < 200; round++) {
        try {
            deep(round % 7, 0);
        } catch (int value) {
            sum += value;
        }
    }
    /* What another thread threw. */
    try {
        __cxa_rethrow_primary_exception(kept);
    } catch (const Counted &one) {
        sum += one.value;
    }
    return (void *)(long)sum;
}
static void threads(void)
{
    int failed_first = 0;
    try {
        once();
    } catch (int) {
        failed_first = 1;
    }
    once();
    MUST(failed_first == 1);
    void *kept = nullptr;
    try {
        deep(0, 1);
    } catch (...) {
        kept = __cxa_current_primary_exception();
    }
    MUST(kept != nullptr && alive == 1);
    alive = 0;
    pthread_t all[3];
    for (auto &thread : all) MUST(pthread_create(&thread, nullptr, in_thread, kept) == 0);
    for (auto &thread : all) {
        void *sum;
        MUST(pthread_join(thread, &sum) == 0 && (long)sum == 200 * 42 + 7);
    }
    alive = 1;
    __cxa_decrement_exception_refcount(kept);
    MUST(alive == 0);
}

static bool is(const std::string &text, const char *what)
{
    return text.size() == strlen(what) && memcmp(text.data(), what, text.size() + 1) == 0;
}
static void texts(void)
{
    std::string a("wolf"), b(a);
    a.append("os").push_back('!');
    MUST(is(a, "wolfos!") && is(b, "wolf") && !a.isLong());
    for (int n = 0; n < 5; n++) a.append(a.data(), a.size());
    MUST(a.size() == 7 * 32 && a.isLong() && a.find("s!w", 10, 3) == 12 && a.rfind('w', ~0ul) == 7 * 31);
    b = a;
    b.resize(3, ' ');
    MUST(is(b, "wol") && b.insert(1, "--").compare("w--ol") == 0 && is(b.replace(1, 2, b.data(), 3), "ww--ol") && is(b.erase(2, 3), "wwl"));
    b.reserve(100);
    b.resize(30, '.');
    MUST(is(b, "wwl..........................."));
    int seen = 0;
    try {
        b.at(30) = 1;
    } catch (const std::out_of_range &error) {
        seen = same(error.what(), "basic_string");
    }
    MUST(seen == 1);
    unsigned long end = 0;
    MUST(is(std::to_string(-120), "-120") && std::stoi(std::string(" 77x"), &end, 10) == 77 && end == 3);
    try {
        std::stoi(std::string("wolf"), nullptr, 10);
    } catch (const std::logic_error &error) {
        seen = same(error.what(), "stoi: no conversion") + 1;
    }
    MUST(seen == 2);
}

static std::mutex door;
static std::condition_variable bell;
static int rung, begun;
static void *ringer(void *own)
{
    /* As `std::thread` begins: it keeps what is the thread's own. */
    MUST(pthread_setspecific(std::__thread_local_data(), own) == 0);
    for (int n = 0; n < 1000; n++) {
        std::unique_lock<std::mutex> in(door);
        rung++;
    }
    std::unique_lock<std::mutex> in(door);
    begun++;
    bell.notify_all();
    return nullptr;
}
static void locks(void)
{
    std::thread all[3];
    for (auto &one : all) MUST(pthread_create(&one.own, nullptr, ringer, new std::__thread_struct) == 0);
    {
        std::unique_lock<std::mutex> in(door);
        while (begun < 3) bell.wait(in);
        MUST(rung == 3000);
        std::chrono::time_point<std::chrono::system_clock, std::nanoseconds> until;
        until.since.count = std::chrono::system_clock::now() * 1000 + 20000000;
        while (std::chrono::system_clock::now() * 1000 < until.since.count) bell.__do_timed_wait(in, until);
    }
    for (auto &one : all) one.join();
    MUST(door.try_lock());
    door.unlock();
    std::recursive_mutex twice;
    twice.lock();
    twice.lock();
    twice.unlock();
    twice.unlock();
    MUST(std::thread::hardware_concurrency() >= 1);
    int seen = 0;
    try {
        /* One that was waited for already. */
        all[0].join();
    } catch (const std::system_error &error) {
        seen = error.value == EINVAL && same(error.of->name(), "system") && same(error.what(), "thread::join failed: Invalid argument");
    }
    MUST(seen == 1);
    try {
        std::__throw_system_error(ENOENT, "wolf");
    } catch (const std::runtime_error &error) {
        seen += same(error.what(), "wolf: No such file or directory");
    }
    MUST(seen == 2);
}

/* Shared by some, known by others: each end comes once, and in its order. */
struct Shared : std::__shared_weak_count {
    int *ends;
    explicit Shared(int *ends_) : __shared_weak_count(0), ends(ends_) {}
    void __on_zero_shared() noexcept override { ends[0] = ends[0] * 10 + 1; }
    void __on_zero_shared_weak() noexcept override
    {
        ends[0] = ends[0] * 10 + 2;
        delete this;
    }
};
static void *sharer(void *own)
{
    for (int n = 0; n < 5000; n++) {
        ((Shared *)own)->__add_shared();
        ((Shared *)own)->__release_shared();
    }
    return nullptr;
}
static void counts(void)
{
    int ends = 0;
    auto one = new Shared(&ends);
    pthread_t all[2];
    for (auto &thread : all) MUST(pthread_create(&thread, nullptr, sharer, one) == 0);
    for (auto &thread : all) MUST(pthread_join(thread, nullptr) == 0);
    one->__add_weak();
    MUST(one->lock() == one && ends == 0 && one->__get_deleter(typeid(int)) == nullptr);
    one->__release_shared();
    MUST(ends == 0);
    one->__release_shared();
    MUST(ends == 1 && one->lock() == nullptr);
    one->__release_weak();
    MUST(ends == 12);
}

static void nothing_may(void) noexcept { deep(1, 4); }

int main(int count, char **)
{
    if (count > 1) nothing_may();
    throwing();
    library();
    threads();
    texts();
    locks();
    counts();
    /* The end of one that nobody takes, in a process of its own. */
    int both[2], status;
    char said[200] = "";
    MUST(pipe(both) == 0);
    pid_t child = fork();
    if (child == 0) {
        dup2(both[1], 2);
        nothing_may();
    }
    MUST(waitpid(child, &status, 0) == child && (status & 0x7f) == 6);
    MUST(read(both[0], said, sizeof said - 1) > 0 && strstr(said, "3Own: our own") != nullptr);
    int kept = dup(1), out = open("throws.out", O_RDWR | O_CREAT | O_TRUNC, 0644);
    MUST(out >= 0 && dup2(out, 1) == 1);
    std::cout.write("numbers ", 8) << -5 << 18446744073709551615ul << true;
    std::cout.flush();
    MUST(dup2(kept, 1) == 1 && lseek(out, 0, 0) == 0 && read(out, said, sizeof said) == 31);
    MUST(memcmp(said, "numbers -5184467440737095516151", 31) == 0 && unlink("throws.out") == 0);
    printf("throws: all of it was taken\n");
    return 48;
}
