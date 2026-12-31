/* An application whose windows are of files (ADR-0582): it opens, changes, saves
 * and closes them, and before that sends messages as objects, takes things back
 * and works in the background. Ends with 56. */
#include "paper.h"

#define MUST(...) do { if (!(__VA_ARGS__)) { fprintf(stderr, "paper: line %d: %s\n", __LINE__, #__VA_ARGS__); _exit(1); } } while (0)
#define SAME(a, b) [(a) isEqualToString:(b)]
#define END 56
/* Looked at where there is no desktop. */
#define ALONE getenv("PAPER_ALONE")

/* Messages as objects. */
typedef struct { double a; long b; } Mixed;
typedef struct { long a[5]; } Large;
@protocol Tales
- (void)tell:(NSString *)what;
@optional
- (int)count;
@end
@interface Teller : NSObject {
    @public
    NSString *said;
    int times;
}
@property (nonatomic, copy, getter=itsName) NSString *name;
@end
@implementation Teller
@synthesize name;
- (NSRect)grow:(NSRect)r by:(CGFloat)more { return NSMakeRect(r.origin.x - more, r.origin.y - more, r.size.width + 2 * more, r.size.height + 2 * more); }
- (Mixed)mix:(char)c with:(float)f and:(Mixed)m { Mixed n = {m.a + f, m.b + c}; return n; }
- (Large)large:(Large)l first:(int)a second:(int)b third:(int)c fourth:(int)d fifth:(unsigned char)e { l.a[0] += a + b + c + d; l.a[4] += e; return l; }
- (NSString *)join:(NSString *)a to:(NSString *)b { times++; return [a stringByAppendingString:b]; }
- (void)say:(NSString *)what { said = what; times++; }
- (double)half:(double)n { return n / 2; }
@end
/* Who passes on all it does not know, and once changes it. */
@interface Messenger : NSObject { @public Teller *to; int passed; }
@end
@implementation Messenger
- (NSMethodSignature *)methodSignatureForSelector:(SEL)s
{
    NSMethodSignature *own = [super methodSignatureForSelector:s];
    return own ? own : [to methodSignatureForSelector:s];
}
- (void)forwardInvocation:(NSInvocation *)call
{
    if (![to respondsToSelector:[call selector]])
        return [super forwardInvocation:call];
    passed++;
    if ([call selector] == @selector(half:)) {
        double n;
        [call getArgument:&n atIndex:2];
        n *= 10;
        [call setArgument:&n atIndex:2];
    }
    [call invokeWithTarget:to];
}
@end
@interface Mask : NSProxy { @public id face; }
@end
@implementation Mask
- (NSMethodSignature *)methodSignatureForSelector:(SEL)s { return [face methodSignatureForSelector:s]; }
- (void)forwardInvocation:(NSInvocation *)call { [call invokeWithTarget:face]; }
@end

static void messages(void)
{
    Teller *teller = [[Teller new] autorelease];
    Messenger *messenger = [[Messenger new] autorelease];
    messenger->to = teller;
    id by = messenger;
    NSRect r = [by grow:NSMakeRect(10, 20, 30, 40) by:2.5];
    MUST(r.origin.x == 7.5 && r.origin.y == 17.5 && r.size.width == 35 && r.size.height == 45);
    Mixed m = {1.5, 7};
    m = [by mix:'\3' with:0.25f and:m];
    MUST(m.a == 1.75 && m.b == 10);
    Large l = {{1, 2, 3, 4, 5}};
    l = [by large:l first:10 second:20 third:30 fourth:40 fifth:200];
    MUST(l.a[0] == 101 && l.a[1] == 2 && l.a[4] == 205);
    MUST(SAME([by join:@"wo" to:@"lf"], @"wolf") && [by half:3] == 15 && messenger->passed == 5);
    int caught = 0;
    @try {
        [by performSelector:@selector(fly:) withObject:nil];
    } @catch (NSException *e) {
        caught = SAME([e name], @"NSInvalidArgumentException");
    }
    MUST(caught);

    NSMethodSignature *how = [teller methodSignatureForSelector:@selector(join:to:)];
    MUST([how numberOfArguments] == 4 && [how methodReturnLength] == 8 && [how getArgumentTypeAtIndex:1][0] == ':' && [how methodReturnType][0] == '@');
    NSInvocation *call = [NSInvocation invocationWithMethodSignature:how];
    NSString *a = @"gray ", *b = @"wolf", *back = nil;
    [call setSelector:@selector(join:to:)];
    [call setTarget:teller];
    [call setArgument:&a atIndex:2];
    [call setArgument:&b atIndex:3];
    [call retainArguments];
    [call invoke];
    [call getReturnValue:&back];
    MUST(SAME(back, @"gray wolf") && [call target] == teller);
    /* Of the class library's own too. */
    how = [@"wolf" methodSignatureForSelector:@selector(substringWithRange:)];
    call = [NSInvocation invocationWithMethodSignature:how];
    NSRange range = NSMakeRange(1, 2);
    [call setSelector:@selector(substringWithRange:)];
    [call setArgument:&range atIndex:2];
    [call invokeWithTarget:@"wolf"];
    [call getReturnValue:&back];
    MUST(SAME(back, @"ol"));

    Mask *mask = [Mask alloc];
    mask->face = @"owl";
    NSString *seen = (NSString *)mask;
    MUST([seen length] == 3 && SAME([seen uppercaseString], @"OWL") && [seen isKindOfClass:[NSString class]]);
    [mask release];

    /* What the runtime knows and is told. */
    unsigned count = 0;
    objc_property_attribute_t *all = property_copyAttributeList(class_getProperty([Teller class], "name"), &count);
    MUST(count == 5 && all[0].name[0] == 'T' && !strcmp(all[0].value, "@\"NSString\"") && !strcmp(all[3].name, "G") && !strcmp(all[3].value, "itsName") && all[count].name == NULL);
    free(all);
    objc_property_attribute_t own[] = {{"T", "i"}, {"V", "times"}};
    MUST(class_addProperty([Teller class], "times", own, 2) && !class_addProperty([Teller class], "times", own, 2));
    MUST(!strcmp(property_getAttributes(class_getProperty([Teller class], "times")), "Ti,Vtimes"));
    MUST(!class_conformsToProtocol([Teller class], @protocol(Tales)) && class_addProtocol([Teller class], @protocol(Tales)) && [teller conformsToProtocol:@protocol(Tales)]);
    MUST(protocol_getMethodDescription(@protocol(Tales), @selector(tell:), YES, YES).name == @selector(tell:) && protocol_getMethodDescription(@protocol(Tales), @selector(count), YES, YES).name == NULL
         && protocol_getMethodDescription(@protocol(Tales), @selector(count), NO, YES).types[0] == 'i');
}

/* Taking back. */
@interface Den : NSObject { @public int wolves; NSString *name; NSUndoManager *undo; }
@end
@implementation Den
- (void)setWolves:(int)n
{
    [[undo prepareWithInvocationTarget:self] setWolves:wolves];
    [undo setActionName:@"Wolves"];
    wolves = n;
}
- (void)rename:(NSString *)new
{
    [undo registerUndoWithTarget:self selector:@selector(rename:) object:name];
    [name autorelease];
    name = [new copy];
}
@end
static void taking_back(void)
{
    Den *den = [[Den new] autorelease];
    NSUndoManager *undo = den->undo = [[NSUndoManager new] autorelease];
    den->name = [@"hill" copy];
    [undo setGroupsByEvent:NO];
    [undo beginUndoGrouping];
    [den setWolves:3];
    [den rename:@"brook"];
    [undo endUndoGrouping];
    [undo beginUndoGrouping];
    [undo beginUndoGrouping];
    [den setWolves:8];
    [undo endUndoGrouping];
    MUST([undo groupingLevel] == 1);
    [undo endUndoGrouping];
    MUST([undo canUndo] && ![undo canRedo] && SAME([undo undoMenuItemTitle], @"Undo Wolves"));
    [undo undo];
    MUST(den->wolves == 3 && [undo canRedo] && SAME([undo redoMenuItemTitle], @"Redo Wolves"));
    [undo undo];
    MUST(den->wolves == 0 && SAME(den->name, @"hill") && ![undo canUndo]);
    [undo redo];
    [undo redo];
    MUST(den->wolves == 8 && SAME(den->name, @"brook") && ![undo canRedo]);
    [undo undo];
    __block int told = 0;
    [undo beginUndoGrouping];
    [undo registerUndoWithTarget:den handler:^(id who) { told += who == den; }];
    [undo endUndoGrouping];
    /* Something else was done: there is no way on. */
    MUST(![undo canRedo]);
    [undo undo];
    MUST(told == 1);
    [undo removeAllActions];
    MUST(![undo canUndo]);
}

/* Work behind. */
@interface Hunt : NSOperation { @public int *steps, at; }
@end
@implementation Hunt
- (void)main { if (![self isCancelled]) at = OSAtomicAdd32Barrier(1, steps); }
@end
static void working(void)
{
    int steps = 0;
    NSOperationQueue *queue = [[NSOperationQueue new] autorelease];
    Hunt *first = [[Hunt new] autorelease], *then = [[Hunt new] autorelease], *never = [[Hunt new] autorelease];
    first->steps = then->steps = never->steps = &steps;
    [then addDependency:first];
    [never cancel];
    [queue addOperation:then];
    [queue addOperation:never];
    MUST(![then isFinished]);
    [queue addOperation:first];
    [queue waitUntilAllOperationsAreFinished];
    MUST(first->at == 1 && then->at == 2 && never->at == 0 && [then isFinished] && [never isFinished] && [queue operationCount] == 0);
    __block int32_t sum = 0;
    [queue setMaxConcurrentOperationCount:3];
    for (int n = 1; n <= 100; n++)
        [queue addOperationWithBlock:^{ OSAtomicAdd32Barrier(n, &sum); }];
    [queue waitUntilAllOperationsAreFinished];
    MUST(sum == 5050);
    NSInvocationOperation *asks = [[[NSInvocationOperation alloc] initWithTarget:@"low" selector:@selector(uppercaseString) object:nil] autorelease];
    [asks start];
    MUST(SAME([asks result], @"LOW"));
    __block int ended = 0;
    NSBlockOperation *one = [NSBlockOperation blockOperationWithBlock:^{ ended++; }];
    [[NSOperationQueue mainQueue] addOperation:one];
    MUST(ended == 0);
    [[NSRunLoop currentRunLoop] runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.05]];
    MUST(ended == 1);
}

/* Smaller things. */
static void smaller(NSString *folder)
{
    NSMutableCharacterSet *set = [[[NSCharacterSet characterSetWithRange:NSMakeRange('a', 26)] mutableCopy] autorelease];
    [set addCharactersInString:@"ğş"];
    [set removeCharactersInString:@"xyz"];
    MUST([set characterIsMember:'w'] && [set characterIsMember:0x11f] && ![set characterIsMember:'x'] && ![set characterIsMember:'W']);
    MUST([[NSCharacterSet alphanumericCharacterSet] isSupersetOfSet:set] && ![set isSupersetOfSet:[NSCharacterSet alphanumericCharacterSet]]);
    NSCharacterSet *was = [[set copy] autorelease];
    [set invert];
    MUST([was characterIsMember:'w'] && ![set characterIsMember:'w'] && [set longCharacterIsMember:0x1f43a]);
    MUST([@"12 wolves" rangeOfCharacterFromSet:was].location == 3 && [@"12" rangeOfCharacterFromSet:was].location == NSNotFound);
    MUST([[@"é" decomposedStringWithCanonicalMapping] length] == 2 && SAME([@"e\u0301" precomposedStringWithCanonicalMapping], @"é") && SAME([@"ﬁr Ｗ" precomposedStringWithCompatibilityMapping], @"fir W"));

    NSString *path = [folder stringByAppendingPathComponent:@"stream"];
    NSOutputStream *out = [NSOutputStream outputStreamToFileAtPath:path append:NO];
    MUST([out write:(const uint8_t *)"no" maxLength:2] == -1);
    [out open];
    MUST([out write:(const uint8_t *)"howl" maxLength:4] == 4);
    [out close];
    out = [NSOutputStream outputStreamToFileAtPath:path append:YES];
    [out open];
    MUST([out write:(const uint8_t *)"ing" maxLength:3] == 3);
    [out close];
    uint8_t room[16];
    NSInputStream *in = [NSInputStream inputStreamWithFileAtPath:path];
    [in open];
    MUST([in read:room maxLength:16] == 7 && !memcmp(room, "howling", 7) && [in read:room maxLength:16] == 0 && [in streamStatus] == 5);
    in = [NSInputStream inputStreamWithData:[@"pack" dataUsingEncoding:4]];
    [in open];
    MUST([in read:room maxLength:3] == 3 && [in read:room maxLength:16] == 1 && room[0] == 'k');

    NSUUID *id_ = [NSUUID UUID];
    NSString *text = [id_ UUIDString];
    MUST([text length] == 36 && [text characterAtIndex:14] == '4' && [[[[NSUUID alloc] initWithUUIDString:text] autorelease] isEqual:id_] && [[NSUUID alloc] initWithUUIDString:@"wolf"] == nil);
    int caught = 0;
    @try {
        [[NSAssertionHandler currentHandler] handleFailureInMethod:@selector(length) object:text file:@"paper.m" lineNumber:7 description:@"%d %@ and %.1f", 3, @"wolves", 0.5];
    } @catch (NSException *e) {
        caught = SAME([e reason], @"3 wolves and 0.5");
    }
    MUST(caught);
    CFTypeRef url = CFURLCreateFromFileSystemRepresentation(NULL, (const uint8_t *)"/den/a wolf", 11, NO), above = CFURLCreateCopyDeletingLastPathComponent(NULL, url), place = CFURLCopyFileSystemPath(above, 0);
    MUST(SAME((NSString *)place, @"/den"));
    CFRelease(place), CFRelease(above), CFRelease(url);
    CFTypeRef numbers = CFArrayCreateMutable(NULL, 0, NULL);
    CFArrayAppendValue(numbers, (void *)5), CFArrayAppendValue(numbers, (void *)6);
    MUST(CFArrayGetCount(numbers) == 2 && CFArrayGetValueAtIndex(numbers, 1) == (void *)6);
    CFRelease(numbers);
    MUST(CFStringConvertNSStringEncodingToEncoding(4) == 0x08000100 && CFStringConvertEncodingToNSStringEncoding(0x0201) == 5);

    /* The C library */
    struct { void *next; int n; } a = {NULL, 1}, b = {NULL, 2};
    OSQueueHead list = {NULL, 0};
    OSAtomicEnqueue(&list, &a, 0), OSAtomicEnqueue(&list, &b, 0);
    MUST(OSAtomicDequeue(&list, 0) == &b && OSAtomicDequeue(&list, 0) == &a && OSAtomicDequeue(&list, 0) == NULL);
    void *volatile at = &a;
    MUST(OSAtomicCompareAndSwapPtrBarrier(&a, &b, &at) && !OSAtomicCompareAndSwapPtrBarrier(&a, &b, &at) && at == &b);
    uint32_t bits = 0;
    MUST(!OSAtomicTestAndSet(1, &bits) && bits == 0x40 && OSAtomicTestAndSet(1, &bits));
    unsigned char sum[32];
    MUST(CC_SHA1("abc", 3, sum) == sum && sum[0] == 0xa9 && sum[19] == 0x9d);
    long state[14];
    CC_SHA256_Init(state), CC_SHA256_Update(state, "a", 1), CC_SHA256_Update(state, "bc", 2), CC_SHA256_Final(sum, state);
    MUST(sum[0] == 0xba && sum[31] == 0xad);
    volatile long double n = 2.5L;
    MUST(floorl(-n) == -3 && ceill(n) == 3 && fmaxl(n, __builtin_nanl("")) == n && fminl(n, 1) == 1 && fmaxl(1, n) == n && ldexpl(n, 3) == 20 && strtold("0.75x", NULL) == 0.75L);
    volatile unsigned __int128 wide = ((unsigned __int128)3 << 64) + 5;
    MUST((long double)wide == 3 * 18446744073709551616.0L + 5);
}

/* What throws a shade, and what is painted as one. */
static uint32_t pixels[32][32];
static unsigned alpha(int x, int y) { return pixels[31 - y][x] >> 24; }
static void painting(void)
{
    CGContextRef to = CGBitmapContextCreate(pixels, 32, 32, 8, 128, NULL, 0x2002);
    NSGraphicsContext *context = [NSGraphicsContext graphicsContextWithGraphicsPort:to flipped:NO];
    [NSGraphicsContext setCurrentContext:context];
    CGContextSaveGState(to);
    NSShadow *shade = [[NSShadow new] autorelease];
    [shade setShadowOffset:NSMakeSize(4, -4)];
    [shade setShadowColor:[NSColor colorWithCalibratedRed:0 green:0 blue:1 alpha:1]];
    [shade set];
    CGContextSetRGBFillColor(to, 1, 0, 0, 1);
    CGContextFillRect(to, NSMakeRect(4, 20, 8, 8));
    CGContextSetShadowWithColor(to, NSMakeSize(0, 0), 6, NULL);
    CGContextFillRect(to, NSMakeRect(24, 24, 4, 4));
    CGContextRestoreGState(to);
    /* Two over each other in a layer are seen through as one. */
    CGContextSetAlpha(to, 0.5);
    CGContextBeginTransparencyLayer(to, NULL);
    CGContextFillRect(to, NSMakeRect(4, 2, 8, 8));
    CGContextFillRect(to, NSMakeRect(8, 2, 8, 8));
    CGContextEndTransparencyLayer(to);
    CGContextSetAlpha(to, 1);
    CGContextFlush(to);
    MUST(pixels[31 - 24][8] == 0xffff0000 && pixels[31 - 18][14] == 0xff0000ff && alpha(5, 18) == 0 && alpha(14, 26) == 0 && alpha(23, 23) == 0);
    MUST(alpha(5, 5) == 128 && alpha(10, 5) == 128 && alpha(15, 5) == 128);
    NSRect two[] = {NSMakeRect(20, 2, 2, 8), NSMakeRect(24, 2, 2, 8)};
    NSColor *colours[] = {[NSColor redColor], [NSColor blueColor]};
    NSRectFillListWithColors(two, colours, 2);
    CGContextFlush(to);
    MUST(pixels[26][21] == 0xffff0000 && pixels[26][25] == 0xff0000ff && alpha(23, 5) == 0);
    NSGradient *run = [[[NSGradient alloc] initWithColorsAndLocations:[NSColor blackColor], 0.0, [NSColor blackColor], 0.5, [NSColor whiteColor], 0.5, [NSColor whiteColor], 1.0, nil] autorelease];
    [run drawInRect:NSMakeRect(0, 0, 32, 2) angle:0];
    CGContextFlush(to);
    MUST(pixels[31][3] == 0xff000000 && pixels[31][14] == 0xff000000 && pixels[31][17] == 0xffffffff);
    [NSGraphicsContext setCurrentContext:nil];
    CFRelease(to);
}
/* What a published program was found to rely on. */
@interface Cave : NSObject
- (int)holes;
@end
@interface Burrow : Cave
@end
@implementation Cave
/* One that is only spoken of: its objects are another class'. */
+ (id)allocWithZone:(void *)zone { return self == [Cave class] ? [Burrow allocWithZone:zone] : [super allocWithZone:zone]; }
- (int)holes { return 0; }
@end
@implementation Burrow
- (int)holes { return 2; }
@end
@interface Pack : NSObject
@end
@implementation Pack
- (NSInteger)numberOfRowsInTableView:(NSTableView *)view { (void)view; return 4; }
- (id)tableView:(NSTableView *)view objectValueForTableColumn:(NSTableColumn *)column row:(NSInteger)row
{
    (void)view, (void)column;
    return @[@"Akela", @"Bagheera", @"Baloo", @"Kaa"][(NSUInteger)row];
}
@end
static void press(NSView *view, NSString *key)
{
    [view keyDown:[NSEvent keyEventWithType:10 location:(NSPoint){0, 0} modifierFlags:0 timestamp:0 windowNumber:0 context:nil characters:key charactersIgnoringModifiers:key isARepeat:NO keyCode:0]];
}
static void habits(void)
{
    MUST([[[Cave alloc] init] holes] == 2 && [[Cave new] holes] == 2 && [[[Cave allocWithZone:NULL] init] holes] == 2);
    /* These have no order, but are alike or not. */
    id a = [NSObject new], b = [NSObject new];
    MUST([a isEqualTo:a] && ![a isEqualTo:b] && [a isNotEqualTo:b]);
    /* There is nothing that collects: it stays the program's. */
    NSObject *pool = [objc_getClass("NSAutoreleasePool") new];
    CFTypeRef table = CFMakeCollectable(CFDictionaryCreateMutable(NULL, 0, NULL, NULL));
    [pool release];
    MUST(CFGetRetainCount(table) == 1);
    CFRelease(table);
    NSMutableCharacterSet *set = [NSMutableCharacterSet characterSetWithRange:NSMakeRange('a', 3)];
    [set addCharactersInRange:NSMakeRange('x', 2)];
    MUST([set characterIsMember:'b'] && [set characterIsMember:'y'] && ![set characterIsMember:'z']);
    set = [NSMutableCharacterSet alphanumericCharacterSet];
    [set addCharactersInString:@"_"];
    MUST([set characterIsMember:'_'] && ![[NSCharacterSet alphanumericCharacterSet] characterIsMember:'_']);

    NSFont *font = [NSFont systemFontOfSize:12];
    MUST([font coveredCharacterSet] == [font coveredCharacterSet]);
    if (!ALONE)
        MUST([[font coveredCharacterSet] characterIsMember:'W'] && ![[font coveredCharacterSet] characterIsMember:0xe123]);
    MUST([font advancementForGlyph:40].width > 0);
    CGContextRef to = CGBitmapContextCreate(pixels, 32, 32, 8, 128, NULL, 0x2002);
    for (int flipped = 0; flipped < 2; flipped++) {
        [NSGraphicsContext setCurrentContext:[NSGraphicsContext graphicsContextWithGraphicsPort:to flipped:flipped]];
        [font set];
        MUST(CGContextGetTextMatrix(to).d == (flipped ? -1 : 1));
    }
    [NSGraphicsContext setCurrentContext:nil];
    CFRelease(to);

    /* One of the two is made longer: it stays so, and the other has the rest. */
    NSSplitView *split = [[NSSplitView alloc] initWithFrame:NSMakeRect(0, 0, 100, 206)];
    NSView *flat = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, 100, 0)], *rest = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, 100, 206)];
    [split addSubview:rest];
    [split addSubview:flat];
    MUST([rest frame].size.height > 190);
    [flat setFrame:NSMakeRect(0, 0, 100, 73)];
    [split viewWillDraw];
    MUST([flat frame].size.height == 73 && [rest frame].size.height == 127 && [flat frame].origin.y == 133);

    NSButtonCell *cell = [[NSButtonCell alloc] initTextCell:@"Howl"];
    [cell setBackgroundStyle:1];
    MUST([cell backgroundStyle] == 1 && [cell titleRectForBounds:NSMakeRect(1, 2, 3, 4)].size.width == 3);

    NSTableView *list = [[NSTableView alloc] initWithFrame:NSMakeRect(0, 0, 100, 100)];
    [list addTableColumn:[[NSTableColumn alloc] initWithIdentifier:@"name"]];
    [list setDataSource:[Pack new]];
    [list reloadData];
    press(list, @"k");
    MUST([list selectedRow] == 3);
    usleep(1100000);
    press(list, @"b");
    MUST([list selectedRow] == 1);
    press(list, @"a");
    press(list, @"l");
    MUST([list selectedRow] == 2);
}
/* Who puts something on a clipboard only when it is wanted. */
@interface Giver : NSObject { @public int asked; }
@end
@implementation Giver
- (void)pasteboard:(NSPasteboard *)board provideDataForType:(NSString *)kind
{
    asked++;
    [board setData:[@"promised" dataUsingEncoding:4] forType:kind];
}
@end
static void clipboards(void)
{
    NSPasteboard *own = [NSPasteboard pasteboardWithName:@"org.wolfos.paper"];
    MUST(own == [NSPasteboard pasteboardWithName:@"org.wolfos.paper"] && own != [NSPasteboard generalPasteboard] && own != [NSPasteboard pasteboardWithName:NSFindPboard]);
    id kinds[] = {@"org.wolfos.bytes", NSStringPboardType};
    Giver *giver = [[Giver new] autorelease];
    [own declareTypes:[NSArray arrayWithObjects:kinds count:2] owner:giver];
    MUST([[own types] count] == 2 && giver->asked == 0 && [own stringForType:@"org.wolfos.other"] == nil);
    MUST([[own dataForType:kinds[0]] length] == 8 && giver->asked == 1 && [[own dataForType:kinds[0]] length] == 8 && giver->asked == 1);
    [own setString:@"howl" forType:NSStringPboardType];
    MUST(SAME([own stringForType:NSStringPboardType], @"howl") && [[own dataForType:NSStringPboardType] length] == 4);
    id files[] = {@"/den/one", @"/den/two"};
    [own setPropertyList:[NSArray arrayWithObjects:files count:2] forType:NSFilenamesPboardType];
    MUST(SAME([[own propertyListForType:NSFilenamesPboardType] objectAtIndex:1], @"/den/two"));
    id wanted[] = {@"none", NSFilenamesPboardType};
    MUST(SAME([own availableTypeFromArray:[NSArray arrayWithObjects:wanted count:2]], NSFilenamesPboardType));
    [own clearContents];
    MUST([[own types] count] == 0 && [own stringForType:NSStringPboardType] == nil);
    MUST([@"b" isGreaterThan:@"a"] && ![@"b" isLessThanOrEqualTo:@"a"] && [@"a" isLessThanOrEqualTo:@"a"]);
}

/* The documents. */
@interface Paper : NSDocument {
    @public
    NSString *text;
    NSWindow *window;
    NSTextView *view;
}
@end
@implementation Paper
- (NSString *)windowNibName { return @"Paper"; }
- (void)setWindow:(NSWindow *)it { [super setWindow:window = it]; }
- (void)windowControllerDidLoadNib:(NSWindowController *)controller
{
    MUST([controller document] == self && [controller window] == window);
    NSScrollView *around = [[[NSScrollView alloc] initWithFrame:[[window contentView] bounds]] autorelease];
    [around setHasVerticalScroller:YES];
    view = [[NSTextView alloc] initWithFrame:[around bounds]];
    [view setString:text ? text : @""];
    [view setAllowsUndo:YES];
    [around setDocumentView:view];
    [[window contentView] addSubview:around];
    [window makeFirstResponder:view];
}
- (NSData *)dataOfType:(NSString *)kind error:(NSError **)error
{
    (void)kind, (void)error;
    [view breakUndoCoalescing];
    return [view ? [view string] : text dataUsingEncoding:4];
}
- (BOOL)readFromData:(NSData *)data ofType:(NSString *)kind error:(NSError **)error
{
    (void)kind;
    if ([data length] && *(const char *)[data bytes] == '!') {
        id keys[] = {NSLocalizedDescriptionKey, NSLocalizedRecoverySuggestionErrorKey}, values[] = {@"This paper is torn.", @"Glue it."};
        *error = [NSError errorWithDomain:@"Paper" code:3 userInfo:[NSDictionary dictionaryWithObjects:values forKeys:keys count:2]];
        return NO;
    }
    [text release];
    text = [[NSString alloc] initWithData:data encoding:4];
    [view setString:text];
    return YES;
}
- (void)dealloc
{
    [text release];
    [view release];
    [super dealloc];
}
@end

static NSString *contents(NSString *path) { return [NSString stringWithContentsOfFile:path encoding:4 error:NULL]; }

@interface Keeper : NSObject <NSApplicationDelegate> {
    int launched, untitled, answers, steps;
    NSString *folder;
}
@end
@implementation Keeper
- (void)document:(NSDocument *)document did:(BOOL)did contextInfo:(void *)with
{
    (void)document;
    answers = did ? *(int *)with : -*(int *)with;
}
/* All a person does with files, by messages. */
- (void)files
{
    NSDocumentController *all = [NSDocumentController sharedDocumentController];
    [all clearRecentDocuments:nil];
    MUST(SAME([all defaultType], @"org.wolfos.paper"));
    Paper *new = [[all documents] objectAtIndex:0];
    MUST([[all documents] count] == 1 && SAME([new displayName], @"Untitled") && [new fileURL] == nil && SAME([new fileType], @"org.wolfos.paper"));
    MUST([[new windowControllers] count] == 1 && SAME([new->window title], @"Untitled") && ([new->window isVisible] || ALONE) && [new->window undoManager] == [new undoManager]);

    /* What is typed changes it, and can be taken back. */
    [new->view insertText:@"o"];
    [new->view insertText:@"ne"];
    [[NSRunLoop currentRunLoop] runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.02]];
    MUST([new isDocumentEdited] && [new->window isDocumentEdited] && [all hasEditedDocuments] && [[new undoManager] canUndo]);
    [[new undoManager] undo];
    MUST(![new isDocumentEdited] && [[new->view string] length] == 0);
    [[new undoManager] redo];
    MUST([new isDocumentEdited] && SAME([new->view string], @"one"));

    NSString *path = [folder stringByAppendingPathComponent:@"first.paper"];
    NSError *error = nil;
    MUST([new saveToURL:[NSURL fileURLWithPath:path] ofType:[new fileType] forSaveOperation:NSSaveAsOperation error:&error] && error == nil);
    MUST(![new isDocumentEdited] && SAME(contents(path), @"one") && SAME([new displayName], @"first.paper") && SAME([new->window title], @"first.paper") && SAME([[new fileURL] path], path));
    [new->view insertText:@" two"];
    [[NSRunLoop currentRunLoop] runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.02]];
    MUST([new isDocumentEdited]);
    int with = 4;
    [new saveDocumentWithDelegate:self didSaveSelector:@selector(document:did:contextInfo:) contextInfo:&with];
    MUST(answers == 4 && SAME(contents(path), @"one two") && ![new isDocumentEdited]);
    /* A copy is only that. */
    NSString *copy = [folder stringByAppendingPathComponent:@"copy.txt"];
    __block int done = 0;
    [new saveToURL:[NSURL fileURLWithPath:copy] ofType:@"public.plain-text" forSaveOperation:NSSaveToOperation completionHandler:^(NSError *wrong) { done = wrong == nil; }];
    MUST(done && SAME(contents(copy), @"one two") && SAME([[new fileURL] path], path));
    [[new undoManager] undo];
    MUST([new isDocumentEdited] && SAME([new->view string], @"one"));
    [[new undoManager] redo];
    MUST(![new isDocumentEdited]);
    /* Finding: what is chosen, further on and round the end. */
    NSMenuItem *way = [[NSMenuItem new] autorelease];
    [new->view setString:@"Wolf, wolf and WOLF"];
    [new->view setSelectedRange:NSMakeRange(6, 4)];
    [way setTag:7], [new->view performFindPanelAction:way];
    [way setTag:2], [new->view performFindPanelAction:way];
    MUST([new->view selectedRange].location == 15 && [new->view selectedRange].length == 4);
    [new->view performFindPanelAction:way];
    MUST([new->view selectedRange].location == 0);
    [way setTag:3], [new->view performFindPanelAction:way];
    MUST([new->view selectedRange].location == 15);
    [new->view performFindPanelAction:way];
    MUST([new->view selectedRange].location == 6);
    [new->view setString:@"one two"];
    [new updateChangeCount:NSChangeCleared];
    [[new undoManager] removeAllActions];
    [new->view setSelectedRange:NSMakeRange(7, 0)];
    [new->view insertText:@"."];
    [[NSRunLoop currentRunLoop] runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.02]];
    [new updateChangeCount:NSChangeCleared];
    /* What was taken back can't be reached again. */
    [[new undoManager] undo];
    [new->view insertText:@"!"];
    [[NSRunLoop currentRunLoop] runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.02]];
    [[new undoManager] undo];
    MUST([new isDocumentEdited]);
    MUST([new revertToContentsOfURL:[new fileURL] ofType:[new fileType] error:&error] && ![new isDocumentEdited] && SAME([new->view string], @"one two") && ![[new undoManager] canUndo]);
    MUST(![new saveToURL:[NSURL fileURLWithPath:@"/nowhere/at.paper"] ofType:[new fileType] forSaveOperation:NSSaveAsOperation error:&error] && [error code] == 512 && SAME([[new fileURL] path], path));

    /* Another one; the same twice is one. */
    NSURL *url = [NSURL fileURLWithPath:copy];
    MUST(SAME([all typeForContentsOfURL:url error:NULL], @"public.plain-text"));
    Paper *other = [all openDocumentWithContentsOfURL:url display:YES error:&error];
    MUST(other && [[all documents] count] == 2 && [all documentForURL:url] == other && SAME([other->view string], @"one two") && [other isKindOfClass:[Paper class]]);
    __block int was = 0;
    [all openDocumentWithContentsOfURL:url display:YES completionHandler:^(NSDocument *document, BOOL there, NSError *wrong) { was = document == other && there && !wrong; }];
    MUST(was);
    MUST([[all recentDocumentURLs] count] == 2 && SAME([[[all recentDocumentURLs] objectAtIndex:0] path], copy));
    MUST([all openDocumentWithContentsOfURL:[NSURL fileURLWithPath:[folder stringByAppendingPathComponent:@"none.paper"]] display:YES error:&error] == nil && [error code] == 260);
    FILE *torn = fopen([[folder stringByAppendingPathComponent:@"torn.paper"] UTF8String], "w");
    fputs("!", torn), fclose(torn);
    MUST([all openDocumentWithContentsOfURL:[NSURL fileURLWithPath:[folder stringByAppendingPathComponent:@"torn.paper"]] display:YES error:&error] == nil && [error code] == 3 && SAME([error localizedRecoverySuggestion], @"Glue it."));

    /* Its window's end is its own. */
    with = 9;
    [other canCloseDocumentWithDelegate:self shouldCloseSelector:@selector(document:did:contextInfo:) contextInfo:&with];
    MUST(answers == 9);
    [other->window performClose:nil];
    MUST([[all documents] count] == 1 && [all documentForURL:url] == nil);
    [new close];
    MUST([[all documents] count] == 0);
}
- (BOOL)applicationShouldOpenUntitledFile:(NSApplication *)app
{
    (void)app;
    MUST(!launched);
    untitled++;
    return YES;
}
- (void)applicationDidFinishLaunching:(NSNotification *)note
{
    (void)note;
    MUST(!launched++ && untitled == 1);
    const char *temporary = getenv("TMPDIR");
    folder = [[[NSString stringWithUTF8String:temporary ? temporary : "/tmp"] stringByAppendingPathComponent:@"papers"] retain];
    mkdir([folder UTF8String], 0755);
    smaller(folder);
    [self files];
    printf("paper: open\n");
    fflush(stdout);
    if (ALONE)
        return [self performSelector:@selector(end) withObject:nil afterDelay:0];
    /* With a desktop a person writes one, and saves it when asked at its end. */
    [[NSDocumentController sharedDocumentController] openUntitledDocumentAndDisplay:YES error:NULL];
}
- (BOOL)applicationShouldTerminateAfterLastWindowClosed:(NSApplication *)app
{
    (void)app;
    return launched && steps++ >= 1;
}
- (void)end { [NSApp terminate:nil]; }
- (void)applicationWillTerminate:(NSNotification *)note
{
    (void)note;
    if (!ALONE) {
        NSArray *all = [[NSDocumentController sharedDocumentController] recentDocumentURLs];
        MUST([all count] == 3 && SAME(contents([[all objectAtIndex:0] path]), @"wolf den"));
    }
    printf("paper: as it should be\n");
    fflush(stdout);
    _exit(END);
}
@end

int main(int count, const char *const *words)
{
    NSObject *pool = [objc_getClass("NSAutoreleasePool") new];
    messages();
    taking_back();
    working();
    painting();
    habits();
    clipboards();
    [pool release];
    return NSApplicationMain(count, words);
}
