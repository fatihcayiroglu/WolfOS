/* Objective-C as clang makes it for macOS: classes, categories, protocols,
 * properties, blocks, exceptions and what Foundation has. It is built twice, with
 * the compiler keeping count of who holds what and with the program doing it. */
#include "foundation.h"

#define MUST(...) do { if (!(__VA_ARGS__)) { fprintf(stderr, "objects: line %d: %s\n", __LINE__, #__VA_ARGS__); _exit(1); } } while (0)
#if __has_feature(objc_arc)
#define RELEASE(x) ((x) = nil)
#define DONE
#define COPIED(x) (x)
#else
#define RELEASE(x) [(x) release]
#define DONE [super dealloc]
#define COPIED(x) [[(x) copy] autorelease]
#endif
#define SAME(a, b) [(a) isEqualToString:(b)]

static int alive, loaded, begun;

@protocol Speaks <NSObject>
- (NSString *)says;
@optional
- (NSString *)whispers;
@end

@interface Animal : NSObject <Speaks, NSCopying> {
    @public
    int legs;
}
@property (nonatomic, copy) NSString *name;
@property (nonatomic) double weight;
@property (nonatomic) NSRect place;
@property (atomic) int age;
@end
@implementation Animal
+ (void)load { loaded++; }
+ (void)initialize { begun++; }
- (instancetype)init
{
    if ((self = [super init])) {
        legs = 4;
        alive++;
    }
    return self;
}
- (void)dealloc
{
    alive--;
#if !__has_feature(objc_arc)
    [_name release];
#endif
    DONE;
}
- (NSString *)says { return @"nothing"; }
- (id)copyWithZone:(NSZone *)zone
{
    (void)zone;
    Animal *new = [[[self class] alloc] init];
    new.name = self.name;
    return new;
}
@end

@interface Wolf : Animal {
    long howls;
}
@property (nonatomic, strong) Wolf *friend;
@property (nonatomic, weak) Animal *prey;
@end
@implementation Wolf
- (NSString *)says
{
    howls++;
    return [NSString stringWithFormat:@"%@ howls %ld, not %@", self.name, howls, [super says]];
}
- (void)add:(NSNumber *)n { howls += [n intValue]; }
- (long)howls { return howls; }
#if !__has_feature(objc_arc)
- (void)dealloc
{
    [_friend release];
    DONE;
}
#endif
@end
@interface Wolf (More)
- (int)twice:(int)n;
@end
@implementation Wolf (More)
- (int)twice:(int)n { return 2 * n + legs; }
@end
@interface NSString (Ours)
- (NSString *)twice;
@end
@implementation NSString (Ours)
- (NSString *)twice { return [self stringByAppendingString:self]; }
@end

/* It gives on what it does not know. */
@interface Proxy : NSObject {
    @public
    Wolf *to;
}
@end
@implementation Proxy
- (id)forwardingTargetForSelector:(SEL)s { return s == @selector(says) ? to : nil; }
@end

@interface Listener : NSObject {
    @public
    int told, changed, ticks;
    double seen;
}
@end
@implementation Listener
- (void)hear:(NSNotification *)note { told += [[note object] intValue]; }
- (void)tick:(NSTimer *)timer
{
    if (++ticks == 3)
        [timer invalidate];
}
- (void)late:(NSNumber *)n { told += [n intValue]; }
- (void)observeValueForKeyPath:(NSString *)path ofObject:(id)object change:(NSDictionary *)change context:(void *)context
{
    MUST(SAME(path, @"weight") && context == &alive && [object isKindOfClass:[Wolf class]]);
    changed++;
    seen = [change[@"new"] doubleValue] - [change[@"old"] doubleValue];
}
@end

static long howls_of_a_fox(id self, SEL name)
{
    (void)self, (void)name;
    return 77;
}
static void classes(void)
{
    MUST(loaded == 1 && begun == 0);
    Wolf *wolf = [[Wolf alloc] init];
    /* For itself and for the one below, which has none of its own. */
    MUST(begun == 2 && alive == 1);
    wolf.name = @"Ash";
    wolf.weight = 40.5;
    wolf.age = 3;
    wolf.place = NSMakeRect(1, 2, 3, 4);
    MUST(wolf->legs == 4 && wolf.weight == 40.5 && wolf.age == 3 && wolf.place.size.height == 4 && wolf.place.origin.x == 1);
    MUST(SAME([wolf says], @"Ash howls 1, not nothing") && [wolf twice:5] == 14);
    MUST([wolf isKindOfClass:[Animal class]] && ![wolf isKindOfClass:[NSString class]] && [wolf conformsToProtocol:@protocol(Speaks)]);
    MUST([wolf respondsToSelector:@selector(says)] && ![wolf respondsToSelector:@selector(whispers)]);
    MUST(class_getSuperclass(object_getClass(wolf)) == [Animal class] && strcmp(class_getName([Wolf class]), "Wolf") == 0);
    [wolf performSelector:@selector(add:) withObject:@10];
    MUST([wolf howls] == 11);
    Proxy *proxy = [[Proxy alloc] init];
    proxy->to = wolf;
    MUST([[(id)proxy says] hasPrefix:@"Ash howls 12"]);
    proxy->to = nil;
    /* Nothing answers with nothing. */
    Wolf *nobody = nil;
    MUST([nobody howls] == 0 && nobody.weight == 0 && nobody.place.size.width == 0 && [nobody says] == nil);
    /* One made while it runs. */
    Class own = objc_allocateClassPair([Wolf class], "Fox", 0);
    MUST(class_addMethod(own, @selector(howls), (IMP)howls_of_a_fox, "q16@0:8"));
    objc_registerClassPair(own);
    Wolf *fox = [[own alloc] init];
    MUST([fox howls] == 77 && [fox twice:1] == 6 && objc_getClass("Fox") == own);
    RELEASE(fox);
    RELEASE(proxy);
    RELEASE(wolf);
}

static void holding(void)
{
    @autoreleasepool {
        Wolf *a = [[Wolf alloc] init], *b = [[Wolf alloc] init];
        a.friend = b;
        a.prey = b;
        RELEASE(b);
        MUST(alive == 2 && a.prey != nil);
        a.friend = nil;
        RELEASE(a);
    }
    /* What was weak was held until the pool's end. */
    MUST(alive == 0);
    @autoreleasepool {
        Wolf *a = [[Wolf alloc] init];
        @autoreleasepool {
            Animal *hare = [[Animal alloc] init];
            a.prey = hare;
            MUST(a.prey == hare);
            RELEASE(hare);
        }
        MUST(a.prey == nil);
        a.name = @"Birch";
        Wolf *twin = [a copy];
        MUST(SAME(twin.name, @"Birch") && twin != a);
        RELEASE(twin);
        RELEASE(a);
    }
}

static int (^adder(int by))(int)
{
    __block int sum = by;
    return COPIED(^(int n) { return sum += n; });
}
static void blocks(void)
{
    @autoreleasepool {
        int (^add)(int) = adder(5);
        MUST(add(1) == 6 && add(10) == 16);
        Animal *held = [[Animal alloc] init];
        held.name = @"held";
        NSString *(^name)(void) = COPIED(^{ return held.name; });
        RELEASE(held);
        MUST(SAME(name(), @"held"));
        __block int sum = 0;
        [@[ @1, @2, @3, @4 ] enumerateObjectsUsingBlock:^(id one, NSUInteger at, BOOL *stop) {
            sum += [one intValue] * (int)at;
            *stop = at == 2;
        }];
        MUST(sum == 8);
    }
}

static void deep(int depth, int what)
{
    Animal *here = [[Animal alloc] init];
    @try {
        if (depth > 0)
            deep(depth - 1, what);
        else if (what == 0)
            [NSException raise:@"Ours" format:@"number %d", 42];
        else if (what == 1)
            @throw @"a text";
        else if (what == 2)
            [@[ @1 ] objectAtIndex:5];
        else
            [(id)here performSelector:sel_registerName("neverHeardOf:") withObject:nil];
    } @finally {
        RELEASE(here);
    }
}
static void exceptions(void)
{
    static const char *const names[] = { "Ours", "", "NSRangeException", "NSInvalidArgumentException" };
    for (int what = 0; what < 4; what++) {
        int caught = 0;
        @autoreleasepool {
            @try {
                @try {
                    deep(20, what);
                    MUST(0);
                } @catch (NSNumber *n) {
                    MUST(n == nil);
                }
            } @catch (NSException *e) {
                caught = 1;
                MUST(strcmp([[e name] UTF8String], names[what]) == 0);
                MUST(what != 0 || SAME([e reason], @"number 42"));
            } @catch (id e) {
                caught = 2;
                MUST(SAME(e, @"a text"));
            }
        }
        MUST(caught == (what == 1 ? 2 : 1) && alive == 0);
    }
    /* Once more, and out of a function of the library's. */
    @autoreleasepool {
        int caught = 0;
        @try {
            @try {
                [@[ @3, @1, @2 ] sortedArrayUsingComparator:^NSInteger(id a, id b) {
                    (void)a, (void)b;
                    @throw @"in between";
                }];
            } @catch (NSString *e) {
                caught++;
                @throw;
            }
        } @catch (id e) {
            caught += SAME(e, @"in between");
        }
        MUST(caught == 2);
    }
}

static void things(void)
{
    @autoreleasepool {
        NSString *text = @"Gr\u00fc\u00dfe, \U0001F43A!";
        NSDictionary *volume = [[NSFileManager defaultManager] attributesOfFileSystemForPath:@"/" error:NULL];
        double whole = [volume[NSFileSystemSize] doubleValue], left = [volume[NSFileSystemFreeSize] doubleValue];
        MUST(0 < left && left < whole && [[NSFileManager defaultManager] attributesOfFileSystemForPath:@"/none" error:NULL] == nil);
        MUST(SAME([[NSFileManager defaultManager] attributesOfItemAtPath:@"/" error:NULL][NSFileType], NSFileTypeDirectory));
        MUST([text length] == 10 && [text characterAtIndex:7] == 0xD83D && [text hasPrefix:@"Gr"]);
        MUST(SAME([NSString stringWithUTF8String:[text UTF8String]], text) && [text isEqual:[NSString stringWithFormat:@"%@", text]]);
        MUST([text rangeOfString:@"e,"].location == 4 && [text rangeOfString:@"x"].location == NSNotFound);
        MUST(SAME([@"wolf" uppercaseString], @"WOLF") && SAME([@"ab" twice], @"abab"));
        MUST(SAME([[@"/a/b" stringByAppendingPathComponent:@"c.txt"] lastPathComponent], @"c.txt"));
        MUST(SAME([@"a-b-c" stringByReplacingOccurrencesOfString:@"-" withString:@"+"], @"a+b+c"));
        MUST(SAME([[@"x,y,z" componentsSeparatedByString:@","] componentsJoinedByString:@" "], @"x y z"));
        MUST([@" 42 wolves" integerValue] == 42 && [@"2.5" doubleValue] == 2.5);
        NSString *made = [NSString stringWithFormat:@"%d %5.2f %s %@ %C %lu%% %@", -7, 3.14159, "c", @[ @1, @YES ], (unichar)0x41, 9UL, nil];
        MUST([made hasPrefix:@"-7  3.14 c ("] && [made rangeOfString:@") A 9% (null)"].location != NSNotFound);
        NSMutableString *more = [NSMutableString new];
        for (int n = 0; n < 5; n++)
            [more appendFormat:@"%d,", n];
        MUST(SAME(more, @"0,1,2,3,4,"));
        RELEASE(more);

        NSMutableArray *all = [NSMutableArray new];
        for (int n = 0; n < 100; n++)
            [all addObject:@(99 - n)];
        long sum = 0;
        for (NSNumber *n in all)
            sum += [n intValue];
        MUST(sum == 4950 && [all count] == 100);
        NSArray *sorted = [all sortedArrayUsingComparator:^NSInteger(id a, id b) { return (NSInteger)[a intValue] - [b intValue]; }];
        MUST([sorted[0] intValue] == 0 && [sorted[99] intValue] == 99);
        [all removeObjectAtIndex:0];
        [all insertObject:@"first" atIndex:0];
        MUST(SAME(all[0], @"first") && [all[1] intValue] == 98);
        int stopped = 0;
        @try {
            for (id one in all)
                [all addObject:one];
        } @catch (NSException *e) {
            stopped = 1;
        }
        MUST(stopped);
        RELEASE(all);

        NSMutableDictionary *table = [NSMutableDictionary new];
        for (int n = 0; n < 200; n++)
            table[[NSString stringWithFormat:@"key %d", n]] = @(n * n);
        table[@"key 3"] = @"three";
        MUST([table count] == 200 && [table[@"key 14"] intValue] == 196 && SAME(table[@"key 3"], @"three") && table[@"key 200"] == nil);
        int keys = 0;
        for (NSString *key in table)
            keys += [key hasPrefix:@"key "];
        MUST(keys == 200 && [@{ @"a" : @1.5, @"b" : @YES }[@"a"] doubleValue] == 1.5);
        RELEASE(table);
        MUST([[NSValue valueWithRect:NSMakeRect(5, 6, 7, 8)] rectValue].size.width == 7);

        NSDateFormatter *form = [[NSDateFormatter alloc] init];
        [form setDateFormat:@"yyyy-MM-dd 'at' HH:mm:ss"];
        MUST(SAME([form stringFromDate:[NSDate dateWithTimeIntervalSince1970:1000000000]], @"2001-09-09 at 01:46:40"));
        RELEASE(form);

        NSMutableAttributedString *styled = [[NSMutableAttributedString alloc] initWithString:@"red and blue"];
        [styled addAttribute:@"colour" value:@"red" range:NSMakeRange(0, 3)];
        [styled addAttribute:@"colour" value:@"blue" range:NSMakeRange(8, 4)];
        [styled replaceCharactersInRange:NSMakeRange(3, 5) withString:@" or "];
        NSRange range;
        MUST(SAME([styled attribute:@"colour" atIndex:8 effectiveRange:&range], @"blue") && range.location == 7 && range.length == 4);
        MUST(SAME([styled string], @"red or blue"));
        RELEASE(styled);
    }
}

static void places(void)
{
    @autoreleasepool {
        /* All there could be is one range, not so many numbers. */
        NSMutableIndexSet *set = [[NSMutableIndexSet alloc] initWithIndexSet:[NSIndexSet indexSetWithIndexesInRange:NSMakeRange(0, NSNotFound)]];
        MUST([set count] == NSNotFound && [set lastIndex] == NSNotFound - 1);
        [set removeIndexesInRange:NSMakeRange(3, NSNotFound - 3)];
        [set addIndex:9];
        [set addIndexes:[NSIndexSet indexSetWithIndexesInRange:NSMakeRange(10, 2)]];
        MUST([set count] == 6 && [set firstIndex] == 0 && [set indexGreaterThanOrEqualToIndex:3] == 9);
        MUST([set indexLessThanIndex:9] == 2 && [set indexGreaterThanOrEqualToIndex:12] == NSNotFound);
    }
}

static void telling(void)
{
    @autoreleasepool {
        Listener *ear = [[Listener alloc] init];
        NSNotificationCenter *center = [NSNotificationCenter defaultCenter];
        [center addObserver:ear selector:@selector(hear:) name:@"heard" object:nil];
        [center postNotificationName:@"heard" object:@5];
        [center postNotificationName:@"other" object:@5];
        [center removeObserver:ear];
        [center postNotificationName:@"heard" object:@5];
        MUST(ear->told == 5);

        Wolf *wolf = [[Wolf alloc] init];
        wolf.weight = 30;
        [wolf addObserver:ear forKeyPath:@"weight" options:3 context:&alive];
        wolf.weight = 42;
        MUST(ear->changed == 1 && ear->seen == 12 && [wolf class] == [Wolf class]);
        [wolf setValue:@50 forKey:@"weight"];
        MUST(ear->changed == 2 && wolf.weight == 50);
        [wolf removeObserver:ear forKeyPath:@"weight"];
        wolf.weight = 1;
        MUST(ear->changed == 2);
        wolf.friend = wolf;
        wolf.name = @"Cedar";
        MUST(SAME([wolf valueForKeyPath:@"friend.name"], @"Cedar") && [[wolf valueForKey:@"weight"] intValue] == 1);
        wolf.friend = nil;
        RELEASE(wolf);

        /* Timers and what others do. */
        NSDate *begin = [NSDate date];
        [NSTimer scheduledTimerWithTimeInterval:0.02 target:ear selector:@selector(tick:) userInfo:nil repeats:YES];
        [ear performSelector:@selector(late:) withObject:@100 afterDelay:0.03];
        __block int order = 0;
        dispatch_group_t group = dispatch_group_create();
        dispatch_queue_t queue = dispatch_queue_create("ours", NULL);
        for (int n = 0; n < 50; n++)
            dispatch_group_async(group, queue, ^{ order = order == n ? n + 1 : -1; });
        dispatch_sync(queue, ^{ MUST(order == 50); });
        MUST(dispatch_group_wait(group, ~0UL) == 0);
        dispatch_async(dispatch_get_global_queue(0, 0), ^{
            [ear performSelectorOnMainThread:@selector(late:) withObject:@1000 waitUntilDone:YES];
            dispatch_async(&_dispatch_main_q, ^{ ear->told += 10000; });
        });
        [[NSRunLoop currentRunLoop] runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.5]];
        NSTimeInterval took = [[NSDate date] timeIntervalSinceDate:begin];
        MUST(ear->ticks == 3 && ear->told == 11105 && took >= 0.5 && took < 5);
#if !__has_feature(objc_arc)
        dispatch_release(group);
        dispatch_release(queue);
#endif
        RELEASE(ear);
    }
}

int main(void)
{
    @autoreleasepool {
        classes();
    }
    MUST(alive == 0);
    /* The one made while it ran began too. */
    MUST(begun == 3);
    holding();
    blocks();
    MUST(alive == 0);
    exceptions();
    things();
    places();
    telling();
    MUST(alive == 0);
    int count = 0;
    /* One lock, taken twice by the same. */
    @synchronized(@"lock") {
        @synchronized(@"lock") {
            count++;
        }
    }
    MUST(count == 1);
    puts("objects: as it should be");
    return 51;
}
