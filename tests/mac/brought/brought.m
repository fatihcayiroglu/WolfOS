/* An application with libraries, a framework and a bundle of its own (ADR-0580). Ends
 * with 54. */
#include "brought.h"

#define MUST(...) do { if (!(__VA_ARGS__)) { const char *why = dlerror(); fprintf(stderr, "brought: line %d: %s (%s)\n", __LINE__, #__VA_ARGS__, why ? why : "-"); _exit(1); } } while (0)
#define SAME(a, b) [(a) isEqualToString:(b)]

__attribute__((weak)) int shared = 7;
int cunning(void) { return 9; }
static __thread int own = 5;
static int heard;
static void hear(const void *image, long moved) { (void)moved; heard += *(const unsigned *)image == 0xfeedfacf; }

__attribute__((constructor)) static void begin(void) { howl('m'); }

static void *other(void *none)
{
    (void)none;
    own += 1;
    join(1);
    return (void *)(long)(wolves() * 100 + own);
}

static void libraries(void)
{
    /* What a library asks for begins before it; the program last. */
    MUST(strcmp(howled(), "hplfm") == 0);
    /* Variables of threads, of two parts, in two threads. */
    join(10);
    own = 50;
    pthread_t thread;
    void *said;
    MUST(pthread_create(&thread, NULL, other, NULL) == 0 && pthread_join(thread, &said) == 0);
    MUST((long)said == 506 && wolves() == 14 && own == 50);
    /* What all have is one, and the program's comes first. */
    MUST(place_of_shared() == &shared && *place_of_shared() == 7 && ask_cunning() == 9);
    MUST(&nobody == NULL);
}

static void asked(void)
{
    MUST(dlerror() == NULL);
    MUST(dlopen("libnone.dylib", 2) == NULL && strstr(dlerror(), "libnone.dylib") && dlerror() == NULL);
    MUST(dlopen("/System/Library/Frameworks/None.framework/None", 2) == NULL && dlerror() != NULL);
    void *pack = dlopen("@rpath/libpack.dylib", 2);
    MUST(pack && pack == dlopen("@executable_path/../Frameworks/libpack.dylib", 0x10 | 2));
    MUST(dlsym(pack, "wolves") == (void *)wolves && dlsym(pack, "howled") == (void *)howled);
    MUST(dlsym(pack, "main") == NULL && dlerror() != NULL && dlsym((void *)-2, "cunning") == (void *)cunning);
    void *systems = dlopen("/usr/lib/libSystem.B.dylib", 1);
    MUST(systems && dlsym(systems, "strlen") && !dlsym(systems, "wolves"));
    MUST(dlclose(pack) == 0 && wolves() == 14);
    const void *about[4];
    MUST(dladdr((void *)wolves, about) && strstr(about[0], "libpack.dylib") && dladdr((void *)asked, about) && strstr(about[0], "MacOS/brought"));
    MUST(_dyld_image_count() == 4 && strstr(_dyld_get_image_name(0), "MacOS/brought"));
    _dyld_register_func_for_add_image(hear);
    MUST(heard == 4);
}

static void framework(void)
{
    MUST([Fang loaded] == 4 && [[Fang new] length] == 14 && SAME([@"wolf" bitten], @"wolf!"));
    NSString *bitten = nil;
    @try {
        [[Fang new] bite:@"a hare"];
    } @catch (NSException *thrown) {
        bitten = [thrown reason];
    }
    MUST(SAME(bitten, @"a hare"));
    NSBundle *own = [NSBundle mainBundle], *fang = [NSBundle bundleForClass:[Fang class]];
    MUST(fang != own && SAME([[fang bundlePath] lastPathComponent], @"Fang.framework") && SAME([fang bundleIdentifier], @"org.wolfos.fang"));
    MUST([NSBundle bundleWithIdentifier:@"org.wolfos.fang"] == fang && [NSBundle bundleWithPath:[fang bundlePath]] == fang && [fang isLoaded]);
    NSString *poem = [NSString stringWithContentsOfFile:[fang pathForResource:@"fang" ofType:@"txt"] encoding:4 error:NULL];
    MUST(SAME(poem, @"sharp\n") && [own pathForResource:@"fang" ofType:@"txt"] == nil);
    MUST([[NSBundle allFrameworks] containsObject:fang] && [[NSBundle allBundles] containsObject:own]);
}

static void bundle(void)
{
    NSString *path = [[[NSBundle mainBundle] builtInPlugInsPath] stringByAppendingPathComponent:@"Plug.bundle"];
    NSBundle *plug = [NSBundle bundleWithPath:path];
    MUST(plug && ![plug isLoaded] && NSClassFromString(@"Den") == nil);
    MUST([plug load] && [plug isLoaded] && heard == 5 && strcmp(howled(), "hplfmb") == 0);
    MUST([plug load] && strcmp(howled(), "hplfmb") == 0);
    Class den = [plug principalClass];
    MUST(den && den == NSClassFromString(@"Den") && den == [plug classNamed:@"Den"] && [NSBundle bundleForClass:den] == plug);
    MUST([(Fang *)[den new] length] == 140 && [den isSubclassOfClass:[Fang class]]);
    int (*plugged)(void) = (int (*)(void))dlsym((void *)-2, "plugged");
    MUST(plugged && plugged() == 9);
}

int main(void)
{
    @autoreleasepool {
        libraries();
        asked();
        framework();
        bundle();
        puts("brought: as it should be");
        return 54;
    }
}
