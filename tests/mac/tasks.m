/* Other programs, pipes and files that are open, and what programs ask of the
 * system around them (ADR-0583). Ends with 58. It starts itself and `sh` again. */
#include "foundation.h"

#define MUST(what) do { if (!(what)) { printf("tasks: line %d: %s (errno %d)\n", __LINE__, #what, errno); exit(__LINE__ & 0x7f ? __LINE__ & 0x7f : 1); } } while (0)

@interface NSString (Here)
- (id)initWithData:(NSData *)data encoding:(NSUInteger)encoding;
- (NSData *)dataUsingEncoding:(NSUInteger)encoding;
- (BOOL)hasSuffix:(NSString *)end;
+ (id)string;
@end
@interface NSArray (Here)
+ (id)array;
+ (id)arrayWithObject:(id)one;
@end
@interface NSDictionary (Here)
+ (id)dictionaryWithObject:(id)one forKey:(id)key;
- (id)objectForKey:(id)key;
@end
@interface NSNotification (Here)
- (NSDictionary *)userInfo;
@end
@interface NSError : NSObject
- (NSInteger)code;
@end
@class NSError;
@interface NSURL : NSObject
+ (instancetype)fileURLWithPath:(NSString *)path;
- (BOOL)getResourceValue:(id *)to forKey:(NSString *)key error:(NSError **)why;
+ (id)URLWithString:(NSString *)text;
@end
@interface NSAutoreleasePool : NSObject
- (void)drain;
@end
Class NSClassFromString(NSString *);

extern NSString *const NSFileHandleReadToEndOfFileCompletionNotification, *const NSFileHandleNotificationDataItem, *const NSTaskDidTerminateNotification;
NSString *NSTemporaryDirectory(void);
NSArray *NSSearchPathForDirectoriesInDomains(NSUInteger, NSUInteger, BOOL);

@interface NSFileHandle : NSObject
+ (id)fileHandleForReadingAtPath:(NSString *)path;
+ (id)fileHandleForWritingAtPath:(NSString *)path;
+ (id)fileHandleForUpdatingAtPath:(NSString *)path;
+ (id)fileHandleWithNullDevice;
- (int)fileDescriptor;
- (NSData *)availableData;
- (NSData *)readDataToEndOfFile;
- (NSData *)readDataOfLength:(NSUInteger)count;
- (void)writeData:(NSData *)data;
- (unsigned long long)offsetInFile;
- (unsigned long long)seekToEndOfFile;
- (void)seekToFileOffset:(unsigned long long)to;
- (void)truncateFileAtOffset:(unsigned long long)to;
- (void)closeFile;
- (void)readToEndOfFileInBackgroundAndNotify;
- (void)setReadabilityHandler:(void (^)(NSFileHandle *))hears;
@end
@interface NSPipe : NSObject
+ (id)pipe;
- (NSFileHandle *)fileHandleForReading;
- (NSFileHandle *)fileHandleForWriting;
@end
@interface NSTask : NSObject
@property (copy) NSString *launchPath, *currentDirectoryPath;
@property (copy) NSArray *arguments;
@property (copy) NSDictionary *environment;
@property (strong) id standardInput, standardOutput, standardError;
@property (copy) void (^terminationHandler)(NSTask *);
- (void)launch;
- (BOOL)launchAndReturnError:(NSError **)wrong;
- (void)waitUntilExit;
- (void)terminate;
- (BOOL)isRunning;
- (int)processIdentifier;
- (int)terminationStatus;
- (NSInteger)terminationReason;
@end
@interface NSMutableURLRequest : NSObject
+ (id)requestWithURL:(id)url;
- (NSString *)HTTPMethod;
- (void)setHTTPMethod:(NSString *)method;
- (void)setValue:(NSString *)value forHTTPHeaderField:(NSString *)key;
- (NSString *)valueForHTTPHeaderField:(NSString *)key;
- (id)copy;
@end
@interface NSFileManager (Here)
- (BOOL)createDirectoryAtPath:(NSString *)path withIntermediateDirectories:(BOOL)all attributes:(NSDictionary *)facts error:(NSError **)wrong;
- (BOOL)removeItemAtPath:(NSString *)path error:(NSError **)wrong;
- (BOOL)createFileAtPath:(NSString *)path contents:(NSData *)data attributes:(NSDictionary *)facts;
- (NSArray *)subpathsAtPath:(NSString *)path;
- (BOOL)contentsEqualAtPath:(NSString *)a andPath:(NSString *)b;
@end

/* It is nowhere: a program that names it still runs until it wants one. */
@interface WolfNowhere : NSObject
@end

typedef struct ftsent {
    struct ftsent *cycle, *parent, *next;
    long number;
    void *pointer;
    char *accpath, *path;
    int errnum, symfd;
    unsigned short pathlen, namelen;
    unsigned long long ino;
    int dev;
    unsigned short nlink;
    short level;
    unsigned short info, flags, instr;
    void *statp;
    char name[1];
} FTSENT;
void *fts_open(char *const *, int, int (*)(const FTSENT **, const FTSENT **)) __asm__("_fts_open$INODE64");
FTSENT *fts_read(void *) __asm__("_fts_read$INODE64");
FTSENT *fts_children(void *, int) __asm__("_fts_children$INODE64");
int fts_set(void *, FTSENT *, int) __asm__("_fts_set$INODE64"), fts_close(void *) __asm__("_fts_close$INODE64");
void warnx(const char *, ...);
typedef const void *CFTypeRef;
CFTypeRef CFPreferencesCopyAppValue(NSString *, NSString *);
void CFPreferencesSetAppValue(NSString *, CFTypeRef, NSString *);
unsigned char CFPreferencesAppSynchronize(NSString *);

static NSString *text(NSData *data) { return [[[NSString alloc] initWithData:data encoding:4] autorelease]; }
static NSData *bytes(NSString *text) { return [text dataUsingEncoding:4]; }

@interface Ears : NSObject {
    @public
    NSString *heard;
    int ended;
}
@end
@implementation Ears
- (void)all:(NSNotification *)note { heard = [text([[note userInfo] objectForKey:NSFileHandleNotificationDataItem]) retain]; }
- (void)end:(NSNotification *)note { ended += [[note object] terminationStatus] + 1; }
@end

static int by_name(const FTSENT **a, const FTSENT **b) { return strcmp((*a)->name, (*b)->name); }

static void files(NSString *folder)
{
    NSFileManager *manager = [NSFileManager defaultManager];
    NSString *path = [folder stringByAppendingPathComponent:@"notes"];
    MUST([manager createDirectoryAtPath:[folder stringByAppendingPathComponent:@"a/b"] withIntermediateDirectories:YES attributes:nil error:NULL]);
    MUST([manager createFileAtPath:path contents:bytes(@"grey wolf") attributes:nil]);
    MUST([manager createFileAtPath:[folder stringByAppendingPathComponent:@"a/deep"] contents:bytes(@"grey wolf") attributes:nil]);
    NSFileHandle *file = [NSFileHandle fileHandleForUpdatingAtPath:path];
    MUST([text([file readDataOfLength:4]) isEqualToString:@"grey"] && [file offsetInFile] == 4 && [file seekToEndOfFile] == 9);
    [file writeData:bytes(@"s howl")];
    [file seekToFileOffset:5];
    MUST([text([file readDataToEndOfFile]) isEqualToString:@"wolfs howl"] && [[file readDataToEndOfFile] length] == 0);
    MUST(![manager contentsEqualAtPath:path andPath:[folder stringByAppendingPathComponent:@"a/deep"]]);
    [file truncateFileAtOffset:9];
    [file closeFile];
    MUST([manager contentsEqualAtPath:path andPath:[folder stringByAppendingPathComponent:@"a/deep"]]);
    int threw = 0;
    @try { [file readDataToEndOfFile]; } @catch (NSException *e) { threw = [[e name] isEqualToString:@"NSFileHandleOperationException"]; }
    MUST(threw && ![NSFileHandle fileHandleForReadingAtPath:@"/no/such"] && [[[NSFileHandle fileHandleWithNullDevice] readDataToEndOfFile] length] == 0);
    MUST([[[manager subpathsAtPath:folder] componentsJoinedByString:@" "] isEqualToString:@"a a/b a/deep notes"]);

    /* The same with C's own walk: each folder before and after what is in it. */
    char walked[200] = "", *paths[] = {(char *)[folder UTF8String], NULL};
    void *walk = fts_open(paths, 0x10, by_name);
    FTSENT *one;
    MUST(walk != NULL);
    while ((one = fts_read(walk)))
        snprintf(walked + strlen(walked), sizeof walked - strlen(walked), "%d%s%d ", one->level, one->level ? one->name : "", one->info);
    MUST(fts_close(walk) == 0 && !strcmp(walked, "01 1a1 2b1 2b6 2deep8 1a6 1notes8 06 "));
    walk = fts_open(paths, 0x10, by_name);
    MUST(fts_read(walk)->info == 1 && !strcmp(fts_children(walk, 0)->next->name, "notes") && !strcmp((one = fts_read(walk))->name, "a"));
    MUST(fts_set(walk, one, 4) == 0 && (one = fts_read(walk))->info == 6 && !strcmp((one = fts_read(walk))->name, "notes") && one->parent->level == 0);
    MUST(fts_close(walk) == 0);
}

static NSTask *begin(NSString *path, NSArray *words, id in, id out)
{
    NSTask *task = [[[NSTask alloc] init] autorelease];
    task.launchPath = path;
    task.arguments = words;
    if (in)
        task.standardInput = in;
    if (out)
        task.standardOutput = out;
    [task launch];
    return task;
}

static void tasks(NSString *folder, NSString *own)
{
    NSRunLoop *loop = [NSRunLoop currentRunLoop];
    NSPipe *in = [NSPipe pipe], *out = [NSPipe pipe];
    /* More than a pipe holds goes through both. */
    NSMutableString *much = [NSMutableString string];
    for (int i = 0; i < 20000; i++)
        [much appendString:@"howl at the moon\n"];
    NSTask *task = begin(own, [NSArray arrayWithObject:@"loud"], in, out);
    MUST([task isRunning] && [task processIdentifier] > 0);
    Ears *ears = [Ears new];
    [[NSNotificationCenter defaultCenter] addObserver:ears selector:@selector(all:) name:NSFileHandleReadToEndOfFileCompletionNotification object:[out fileHandleForReading]];
    [[NSNotificationCenter defaultCenter] addObserver:ears selector:@selector(end:) name:NSTaskDidTerminateNotification object:task];
    [[out fileHandleForReading] readToEndOfFileInBackgroundAndNotify];
    [[in fileHandleForWriting] writeData:bytes(much)];
    [[in fileHandleForWriting] closeFile];
    while (!ears->heard || !ears->ended)
        [loop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.05]];
    MUST([ears->heard isEqualToString:[much uppercaseString]] && ears->ended == 8);
    MUST(![task isRunning] && [task terminationStatus] == 7 && [task terminationReason] == 1);

    /* Where it runs, what is around it, and what went wrong by a way of its own. */
    task = [[[NSTask alloc] init] autorelease];
    NSPipe *wrong = [NSPipe pipe];
    out = [NSPipe pipe];
    task.launchPath = own;
    task.arguments = [NSArray arrayWithObject:@"where"];
    task.currentDirectoryPath = folder;
    task.environment = [NSDictionary dictionaryWithObject:@"grey" forKey:@"WOLF"];
    task.standardOutput = out;
    task.standardError = wrong;
    __block int over = 0;
    task.terminationHandler = ^(NSTask *t) { over = [t terminationStatus]; };
    MUST([task launchAndReturnError:NULL]);
    MUST([text([[out fileHandleForReading] readDataToEndOfFile]) isEqualToString:@"notes grey"]);
    NSString *said = text([[wrong fileHandleForReading] readDataToEndOfFile]);
    [task waitUntilExit];
    MUST([said hasSuffix:@": lost 3\n"] && over == 3 && [task terminationStatus] == 3);

    /* It is heard while it speaks, and ends when it is told to. */
    out = [NSPipe pipe];
    __block int howls = 0;
    [[out fileHandleForReading] setReadabilityHandler:^(NSFileHandle *file) { howls += [[file availableData] length] ? 1 : 0; }];
    task = begin(own, [NSArray arrayWithObject:@"stay"], nil, out);
    while (howls < 2)
        [loop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.01]];
    [[out fileHandleForReading] setReadabilityHandler:nil];
    [task terminate];
    [task waitUntilExit];
    MUST([task terminationReason] == 2 && [task terminationStatus] == 15);

    int threw = 0;
    @try { begin(@"/no/such", [NSArray array], nil, nil); } @catch (NSException *e) { threw = [[e reason] isEqualToString:@"launch path not accessible"]; }
    MUST(threw);
    task = [[[NSTask alloc] init] autorelease];
    task.launchPath = @"/no/such";
    NSError *why = nil;
    MUST(![task launchAndReturnError:&why] && [why code] == 2);
}

static void around(void)
{
    MUST([NSTemporaryDirectory() hasSuffix:@"/"] && [[NSSearchPathForDirectoriesInDomains(9, 1, YES) objectAtIndex:0] hasSuffix:@"/Documents"]);
    MUST([[NSSearchPathForDirectoriesInDomains(14, 1, NO) objectAtIndex:0] isEqualToString:@"~/Library/Application Support"]);
    MUST([NSSearchPathForDirectoriesInDomains(9, 8, YES) count] == 0);
    NSMutableURLRequest *ask = [NSMutableURLRequest requestWithURL:[NSURL URLWithString:@"https://wolf.example/den"]];
    [ask setValue:@"grey" forHTTPHeaderField:@"X-Wolf"];
    [ask setHTTPMethod:@"POST"];
    NSMutableURLRequest *copy = [[ask copy] autorelease];
    [ask setValue:nil forHTTPHeaderField:@"x-WOLF"];
    MUST([[copy valueForHTTPHeaderField:@"x-wolf"] isEqualToString:@"grey"] && ![ask valueForHTTPHeaderField:@"X-Wolf"] && [[copy HTTPMethod] isEqualToString:@"POST"]);
    CFPreferencesSetAppValue(@"howls", [NSNumber numberWithInt:9], @"wolf.example.other");
    MUST(CFPreferencesAppSynchronize(@"wolf.example.other") && [(id)CFPreferencesCopyAppValue(@"howls", @"wolf.example.other") intValue] == 9);
    MUST(!CFPreferencesCopyAppValue(@"nothing", @"wolf.example.other"));
    /* That is kept in a folder which a person is not shown. */
    NSString *kept = [NSSearchPathForDirectoriesInDomains(5, 1, YES) objectAtIndex:0];
    NSNumber *hidden = nil, *seen = nil;
    MUST([[NSURL fileURLWithPath:kept] getResourceValue:&hidden forKey:@"NSURLIsHiddenKey" error:NULL] && [hidden boolValue]);
    MUST([[NSURL fileURLWithPath:NSTemporaryDirectory()] getResourceValue:&seen forKey:@"NSURLIsHiddenKey" error:NULL] && ![seen boolValue]);
    int threw = 0;
    @try { [[WolfNowhere alloc] init]; } @catch (NSException *e) { threw = [[e reason] isEqualToString:@"the class WolfNowhere is not there"]; }
    MUST(threw && !NSClassFromString(@"WolfNowhere"));
}

/* What the ones it starts do. */
static int child(const char *what)
{
    char a[4096];
    long n;
    if (!strcmp(what, "loud")) {
        while ((n = read(0, a, sizeof a)) > 0) {
            for (long i = 0; i < n; i++)
                a[i] = a[i] >= 'a' && a[i] <= 'z' ? a[i] - 32 : a[i];
            if (write(1, a, n) != n)
                return 99;
        }
        return 7;
    }
    if (!strcmp(what, "where")) {
        if (access("notes", 0) || getenv("HOME"))
            return 99;
        write(1, "notes ", 6);
        write(1, getenv("WOLF"), 4);
        warnx("lost %d", 3);
        return 3;
    }
    for (;;) {
        write(1, "howl", 4);
        usleep(20000);
    }
}

int main(int count, char **words)
{
    if (count == 2)
        return child(words[1]);
    NSAutoreleasePool *pool = [NSAutoreleasePool new];
    NSString *folder = [NSTemporaryDirectory() stringByAppendingPathComponent:[NSString stringWithFormat:@"tasks-%d", getpid()]];
    char own[1024];
    uint32_t size = sizeof own;
    MUST(_NSGetExecutablePath(own, &size) == 0);
    files(folder);
    around();
    if (!getenv("TASKS_ALONE"))
        tasks(folder, [NSString stringWithUTF8String:own]);
    MUST([[NSFileManager defaultManager] removeItemAtPath:folder error:NULL]);
    [pool drain];
    printf("tasks: all is as it should be\n");
    return 58;
}
