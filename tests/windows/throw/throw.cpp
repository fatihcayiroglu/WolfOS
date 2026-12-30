// `throw.exe`: C++'s exceptions as Windows programs have them (ADR-0520). Every
// object says when it begins and ends, and the whole order has to be right. It
// ends with how many checks failed. Built by Clang, which gives a function the
// same tables as Microsoft's compiler with /d2FH4-.
using size_t = decltype(sizeof 0);
extern "C" {
__declspec(noreturn) __declspec(dllimport) void __stdcall ExitProcess(unsigned);
__declspec(dllimport) void *__stdcall GetStdHandle(unsigned);
__declspec(dllimport) int __stdcall WriteFile(void *, const void *, unsigned, unsigned *, void *);
__declspec(dllimport) void *__stdcall CreateThread(void *, size_t, unsigned(__stdcall *)(void *), void *, unsigned, unsigned *);
__declspec(dllimport) unsigned __stdcall WaitForSingleObject(void *, unsigned);
__declspec(dllimport) void __stdcall RaiseException(unsigned, unsigned, unsigned, const size_t *);
__declspec(dllimport) int __uncaught_exceptions();
int _fltused = 0;
}
// What descriptions of types point to: here nobody asks them for more.
extern "C" const void *const type_info_table[2] __asm__("??_7type_info@@6B@") = {};
void operator delete(void *) noexcept {}
void operator delete(void *, size_t) noexcept {}

static char said[256];
static unsigned length, failed;
static void say(char what) {
    if (length < sizeof said - 1) said[length++] = what;
    said[length] = 0;
}
static void write(const char *text) {
    unsigned count = 0, written;
    while (text[count]) count++;
    WriteFile(GetStdHandle(-11u), text, count, &written, nullptr);
}
static void check(const char *what, const char *wanted) {
    unsigned n = 0;
    while (wanted[n] && wanted[n] == said[n]) n++;
    if (wanted[n] || said[n]) {
        failed++;
        write("throw: WRONG: "), write(what), write(": "), write(said), write(", not "), write(wanted), write("\n");
    }
    length = said[0] = 0;
}

// Says its small letter when it begins, the capital one when it ends.
struct Says {
    char name;
    __declspec(noinline) Says(char name) : name(name) { say(name); }
    __declspec(noinline) ~Says() { say(name - 32); }
};
// An exception that counts how many of it there are.
static int alive;
struct Base {
    int number;
    Base(int number) : number(number) { alive++; }
    Base(const Base &other) : number(other.number + 1) { alive++; }
    virtual ~Base() { alive--; }
    virtual char kind() const { return 'b'; }
};
struct Other {
    long long gap = 7;
    virtual ~Other() {}
    virtual char other() const { return 'o'; }
};
struct Both : Other, Base {
    Both(int number) : Base(number) {}
    char kind() const override { return 'd'; }
};
struct Left : virtual Base { Left() : Base(1) {} char kind() const override { return 'l'; } };
struct Right : virtual Base { Right() : Base(1) {} };
struct Diamond : Left, Right { Diamond() : Base(5) {} char kind() const override { return 'v'; } };

template <class T> __declspec(noinline) static void raise(T what) {
    Says r('r');
    // As far as the compiler knows it may come back: right after a call that
    // does not, a block's end and what follows it are one address.
    if (length < sizeof said) throw what;
}
__declspec(noinline) static void nothing() { say('.'); }

static void order() {
    try {
        Says a('a');
        {
            Says b('b');
        }
        Says c('c');
        raise(42);
        say('!');
    } catch (char) {
        say('!');
    } catch (int n) {
        say(n == 42 ? '=' : '!');
        Says d('d');
    }
    say('.');
    check("objects end from the last to the first", "abBcrRCA=dD.");
}

static void kinds() {
    try { raise(Both(3)); } catch (const Base &b) { say(b.kind()), say(b.number > 2 ? '=' : '!'); }
    say('0' + alive);
    try { raise(Both(3)); } catch (Other o) { say(o.other()), say(o.gap == 7 ? '=' : '!'); }
    say('0' + alive);
    try { raise(Both(3)); } catch (Base b) { say(b.kind()), say('0' + alive); }
    say('0' + alive);
    check("a class is caught as what it is made from", "rRd=0rRo=0rRb20");
    try { raise(Diamond()); } catch (Base &b) { say(b.kind()); }
    Both both(1);
    try { raise(&both); } catch (Base *b) { say(b == &both ? '=' : '!'), say(b->kind()); }
    try { raise(static_cast<const Both *>(&both)); } catch (Base *) { say('!'); } catch (const void *p) { say(p == &both ? 'p' : '!'); }
    try { raise(2.5); } catch (float) { say('!'); } catch (double d) { say(d == 2.5 ? 'f' : '!'); }
    try { raise('x'); } catch (...) { say('*'); }
    check("virtual bases, pointers, numbers, anything", "rRvrR=drRprRfrR*");
}

static void again() {
    alive = 0;
    try {
        Says a('a');
        try {
            Says b('b');
            raise(Base(1));
        } catch (Base &b) {
            Says c('c');
            b.number = 50;
            throw;
        }
    } catch (Base &b) {
        say(b.number == 50 ? '=' : '!'), say('0' + alive);
    }
    say('0' + alive);
    check("thrown again: the same object", "abrRBcCA=10");
    try {
        try {
            raise(Base(1));
        } catch (Base &) {
            Says c('c');
            raise(7);
        }
    } catch (int n) {
        say('0' + n), say('0' + alive);
    }
    check("another in its place", "rRcrRC70");
    // One that is thrown and caught while another is being looked after.
    try {
        raise(1);
    } catch (int outer) {
        for (int n = 0; n < 2; n++) {
            Says i('i');
            try {
                Says j('j');
                raise('x');
            } catch (char) {
                say('0' + outer);
                try { raise(2.0); } catch (double) { say('2'); }
            }
        }
        try { throw; } catch (int n) { say('0' + n); }
    }
    check("inside a catch", "rRijrRJ1rR2IijrRJ1rR2I1");
}

__declspec(noinline) static int deep(int n) {
    Says d('d');
    volatile char room[300];
    room[n] = 1;
    if (n == 0) throw 9;
    return deep(n - 1) + room[n];
}
static void loops() {
    int sum = 0;
    for (int n = 0; n < 300; n++) {
        try {
            if (n % 3 == 0) continue;
            if (n % 3 == 1) throw n;
            sum += 1;
        } catch (int m) {
            sum += m == n ? 1000 : 1;
            if (m > 290) break;
        }
    }
    say(sum == 98 * 1000 + 97 ? '=' : '!');
    try { deep(3); } catch (int n) { say('0' + n); }
    check("loops, and out of the depth", "=ddddDDDD9");
}

struct Asks {
    __declspec(noinline) ~Asks() {
        say('0' + __uncaught_exceptions());
        // Its own exceptions stay in it.
        try { raise(1); } catch (int) { say('i'); }
        say('0' + __uncaught_exceptions());
    }
};
static void ends() {
    try {
        Asks a;
        raise('x');
    } catch (char) {
        say('0' + __uncaught_exceptions());
    }
    check("an end that throws and catches", "rR1rRi1" "0");
}

static void system() {
    // Windows' own exceptions are none of C++'s: they pass its functions.
    __try {
        [] {
            try { RaiseException(0xe0000001, 0, 0, nullptr); } catch (...) { say('!'); }
        }();
    } __except (1) {
        say('s');
    }
    __try {
        raise(3);
    } __except (_exception_code() == 0xe06d7363) {
        say('c');
    }
    __try {
        __try { raise(3); } __finally { say('f'); }
    } __except (1) {
        say('e');
    }
    check("with Windows' own", "srRcrRfe");
}

static void casts() {
    Both both(1);
    Base *base = &both;
    Other *other = dynamic_cast<Other *>(base);
    say(other == static_cast<Other *>(&both) ? 'o' : '!');
    say(dynamic_cast<Both *>(base) == &both ? 'd' : '!');
    say(dynamic_cast<Diamond *>(base) ? '!' : '0');
    Diamond diamond;
    base = &diamond;
    say(dynamic_cast<Right *>(base) == static_cast<Right *>(&diamond) ? 'r' : '!');
    say(dynamic_cast<Left *>(static_cast<Right *>(&diamond)) == static_cast<Left *>(&diamond) ? 'l' : '!');
    say(dynamic_cast<void *>(base) == &diamond ? 'v' : '!');
    check("dynamic_cast", "od0rlv");
}

static unsigned threads(void *) {
    unsigned wrong = 0;
    for (int n = 0; n < 200; n++) {
        try { try { throw n; } catch (int &m) { m++; throw; } } catch (int m) { wrong += m != n + 1; }
    }
    return wrong;
}
static volatile long together;
static unsigned __stdcall thread(void *) {
    if (threads(nullptr)) failed++;
    __atomic_fetch_add(&together, 1, __ATOMIC_SEQ_CST);
    return 0;
}

extern "C" void mainCRTStartup() {
    order(), kinds(), again(), loops(), ends(), system(), casts();
    void *all[3];
    for (auto &one : all) one = CreateThread(nullptr, 0, thread, nullptr, 0, nullptr);
    for (auto &one : all) WaitForSingleObject(one, ~0u);
    if (together != 3) failed++;
    nothing();
    write(failed ? "throw: WRONG\n" : "throw: fine\n");
    ExitProcess(failed);
}
