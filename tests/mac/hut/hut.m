/* An application whose menus and windows are in nib files (ADR-0581): what is in
 * them is there, told and shown. Objects go into archives and come back. Ends
 * with 55. */
#include "../appkit.h"

#define MUST(...) do { if (!(__VA_ARGS__)) { fprintf(stderr, "hut: line %d: %s\n", __LINE__, #__VA_ARGS__); _exit(1); } } while (0)
#define SAME(a, b) [(a) isEqualToString:(b)]
#define END 55
/* Looked at where there is no desktop. */
#define ALONE getenv("HUT_ALONE")

/* Archives. A wolf has a mate, who has it. */
@interface Wolf : NSObject <NSCoding> {
    @public
    NSString *name;
    Wolf *mate;
    int age;
    double weight;
    BOOL grey;
    NSRect den;
}
@end
@implementation Wolf
- (instancetype)initWithCoder:(NSCoder *)coder
{
    if ((self = [super init])) {
        name = [[coder decodeObjectForKey:@"name"] retain];
        mate = [coder decodeObjectForKey:@"mate"];
        age = [coder decodeIntForKey:@"age"];
        weight = [coder decodeDoubleForKey:@"weight"];
        grey = [coder decodeBoolForKey:@"grey"];
        den = [coder decodeRectForKey:@"den"];
        NSUInteger count = 0;
        const uint8_t *track = [coder decodeBytesForKey:@"track" returnedLength:&count];
        MUST(count == 3 && track[0] == 1 && track[2] == 3);
        MUST([coder containsValueForKey:@"age"] && ![coder containsValueForKey:@"tail"] && [coder decodeObjectForKey:@"tail"] == nil);
    }
    return self;
}
- (void)encodeWithCoder:(NSCoder *)coder
{
    [coder encodeObject:name forKey:@"name"];
    [coder encodeObject:mate forKey:@"mate"];
    [coder encodeInt:age forKey:@"age"];
    [coder encodeDouble:weight forKey:@"weight"];
    [coder encodeBool:grey forKey:@"grey"];
    [coder encodeRect:den forKey:@"den"];
    [coder encodeBytes:(const uint8_t *)"\1\2\3" length:3 forKey:@"track"];
}
- (void)dealloc
{
    [name release];
    [super dealloc];
}
@end

static void archives(void)
{
    Wolf *a = [Wolf new], *b = [Wolf new];
    a->name = [@"Akela" retain];
    b->name = [@"Rakşa \u72fc" retain];
    a->mate = b;
    b->mate = a;
    a->age = -7;
    a->weight = 41.5;
    a->grey = YES;
    a->den = NSMakeRect(1.5, -2, 30, 40);
    NSMutableAttributedString *howl = [[NSMutableAttributedString alloc] initWithString:@"low HIGH low"];
    [howl addAttribute:@"NSFont" value:[NSFont boldSystemFontOfSize:20] range:NSMakeRange(4, 4)];
    NSMutableIndexSet *nights = [[NSMutableIndexSet new] autorelease];
    [nights addIndexes:[NSIndexSet indexSetWithIndexesInRange:NSMakeRange(3, 200)]];
    [nights addIndex:70000];
    NSDate *when = [NSDate dateWithTimeIntervalSince1970:86400.5];
    NSDictionary *pack = @{@"wolves": @[a, b, a], @"count": @2, @"share": @0.25, @"wild": @YES, @"when": when, @"howl": howl, @"nights": nights, @"none": @[], @"colour": [NSColor redColor]};
    NSData *data = [NSKeyedArchiver archivedDataWithRootObject:pack];
    MUST([data length] > 100 && memcmp([data bytes], "bplist00", 8) == 0);
    NSDictionary *back = [NSKeyedUnarchiver unarchiveObjectWithData:data];
    MUST([back count] == [pack count]);
    NSArray *wolves = back[@"wolves"];
    Wolf *c = wolves[0], *d = wolves[1];
    MUST(c != a && [c class] == [Wolf class] && wolves[2] == c && c->mate == d && d->mate == c);
    MUST(SAME(c->name, a->name) && SAME(d->name, b->name) && c->age == -7 && c->weight == 41.5 && c->grey && !d->grey);
    MUST(c->den.origin.x == 1.5 && c->den.origin.y == -2 && c->den.size.height == 40);
    MUST([back[@"count"] intValue] == 2 && [back[@"share"] doubleValue] == 0.25 && [back[@"wild"] boolValue] && [back[@"none"] count] == 0);
    MUST([back[@"when"] timeIntervalSinceDate:when] == 0);
    MUST([back[@"nights"] count] == 201 && [back[@"nights"] lastIndex] == 70000 && [back[@"nights"] firstIndex] == 3);
    NSAttributedString *heard = back[@"howl"];
    NSRange range = {0, 0};
    MUST(SAME([heard string], @"low HIGH low") && [heard attribute:@"NSFont" atIndex:0 effectiveRange:&range] == nil && range.length == 4);
    MUST([[heard attribute:@"NSFont" atIndex:5 effectiveRange:&range] pointSize] == 20 && range.location == 4 && range.length == 4);
    /* On the disk too, and only what was asked for. */
    MUST([NSKeyedArchiver archiveRootObject:@[@"one", @1] toFile:@"tmp/hut"] && SAME([NSKeyedUnarchiver unarchiveObjectWithFile:@"tmp/hut"][0], @"one"));
    NSError *error = nil;
    MUST([NSKeyedUnarchiver unarchivedObjectOfClass:[NSString class] fromData:data error:&error] == nil && error != nil);
    error = nil;
    data = [NSKeyedArchiver archivedDataWithRootObject:@"alone" requiringSecureCoding:YES error:&error];
    MUST(SAME([NSKeyedUnarchiver unarchivedObjectOfClass:[NSString class] fromData:data error:&error], @"alone") && error == nil);
    MUST([NSKeyedUnarchiver unarchivedObjectOfClass:[NSString class] fromData:[@"no archive" performSelector:@selector(dataUsingEncoding:) withObject:(id)4] error:&error] == nil && error != nil);
}

/* What the files have of the program's own. */
@interface Fire : NSView {
    @public
    int drawn;
    BOOL lit;
}
@end
@implementation Fire
- (void)drawRect:(NSRect)part
{
    (void)part;
    CGContextRef to = [[NSGraphicsContext currentContext] CGContext];
    CGContextSetRGBFillColor(to, lit ? 1 : 0.25, lit ? 0.5 : 0.25, lit ? 0 : 0.25, 1);
    CGContextFillRect(to, [self bounds]);
    drawn++;
}
@end
@interface Ember : NSButton {
    @public
    int woken;
}
@end
@implementation Ember
- (void)awakeFromNib { woken++; }
@end

@interface Room : NSWindowController {
    @public
    NSTextField *text;
    NSButton *shut;
    int loaded, closed;
}
@end
@implementation Room
/* That goes back to no `init`. */
- (id)init { return [super initWithWindowNibName:@"Room"]; }
- (void)windowDidLoad { loaded++; MUST(text && shut); }
- (void)windowWillClose:(id)about { (void)about; closed++; }
@end
@interface Shelf : NSViewController {
    @public
    int loaded;
}
@property(assign) NSTextField *jars;
@end
@implementation Shelf
- (id)init { return [super initWithNibName:nil bundle:nil]; }
@synthesize jars;
- (void)viewDidLoad { loaded++; }
@end

@interface Keeper : NSObject <NSApplicationDelegate, NSWindowDelegate> {
    NSWindow *window;
    NSTextField *said, *name;
    NSPopUpButton *wood;
    NSSegmentedControl *times;
    NSSlider *heat;
    NSProgressIndicator *bar;
    NSTableView *guests;
    Fire *fire;
    Ember *ember;
    NSButton *smoke, *door, *press;
    NSView *far;
    Room *room;
    Shelf *shelf;
    int lit, asked, turned, woken, steps;
}
- (void)light:(id)from;
@end
@implementation Keeper
- (void)awakeFromNib { woken++; MUST(window && said && fire); }
- (NSInteger)numberOfRowsInTableView:(id)table { (void)table; return 3; }
- (id)tableView:(id)table objectValueForTableColumn:(NSTableColumn *)column row:(NSInteger)row
{
    (void)table;
    asked++;
    return [NSString stringWithFormat:@"%@ %ld", [column identifier], (long)row];
}
- (void)light:(id)from
{
    (void)from;
    lit++;
    fire->lit = YES;
    [fire setNeedsDisplay:YES];
    [said setStringValue:@"the fire is lit"];
}
- (void)time:(id)from { MUST(from == times); turned++; }
- (void)warm:(id)from { [bar setDoubleValue:[from doubleValue]]; }
- (void)applicationDidFinishLaunching:(id)about
{
    (void)about;
    MUST(woken == 1 && ember->woken == 1);
    MUST(SAME([window title], @"Hut") && ([window isVisible] || ALONE) && [[window contentView] frame].size.width == 452);
    MUST([said window] == window && [said frame].origin.x == 20 && [said frame].size.width == 200);
    /* What the cells said. */
    MUST(SAME([said stringValue], @"a wolf in a hut") && SAME([wood titleOfSelectedItem], @"Birch"));
    MUST([times segmentCount] == 3 && [times selectedSegment] == 1 && SAME([times labelForSegment:2], @"Night") && [times tagForSegment:2] == 4 && [times widthForSegment:2] == 60);
    MUST([heat doubleValue] == 21 && [guests selectedRow] == -1 && [[ember performSelector:@selector(title) withObject:nil] isEqual:@"Ember"]);
    MUST([fire autoresizingMask] == 12 && [far window] == window);
    /* Values that the person's choices have. */
    NSUserDefaults *choices = [NSUserDefaults standardUserDefaults];
    MUST([smoke state] == 0 && [(NSNumber *)[door valueForKey:@"enabled"] boolValue]);
    [choices setObject:@YES forKey:@"smoke"];
    MUST([smoke state] == 1 && ![(NSNumber *)[door valueForKey:@"enabled"] boolValue]);
    [smoke performSelector:@selector(performClick:) withObject:nil];
    MUST([smoke state] == 0 && [[choices objectForKey:@"smoke"] intValue] == 0 && [(NSNumber *)[door valueForKey:@"enabled"] boolValue]);
    [[[NSUserDefaultsController sharedUserDefaultsController] values] setValue:@"Mowgli" forKey:@"guest"];
    MUST(SAME([name stringValue], @"Mowgli") && SAME([choices stringForKey:@"guest"], @"Mowgli"));
    MUST(SAME([name infoForBinding:@"value"][@"NSObservedKeyPath"], @"values.guest"));
    [name unbind:@"value"];
    [choices setObject:@"Bagheera" forKey:@"guest"];
    MUST(SAME([name stringValue], @"Mowgli"));
    MUST([[[NSValueTransformer valueTransformerForName:@"NSIsNil"] transformedValue:nil] boolValue]);
    /* What is told. */
    [press performSelector:@selector(performClick:) withObject:nil];
    MUST(lit == 1 && SAME([said stringValue], @"the fire is lit"));
    /* A window and a view that are made when they are asked for. */
    room = [[Room alloc] init];
    MUST(![room isWindowLoaded] && SAME([[room window] title], @"Room") && room->loaded == 1 && [room isWindowLoaded]);
    [[[room window] contentView] layoutSubtreeIfNeeded];
    NSRect r = [room->shut frame];
    MUST([room->text frame].origin.x == 30 && r.size.width == 100 && r.origin.x == 260 - 14 - 100 && r.origin.y == 10);
    [room showWindow:nil];
    MUST([[room window] isVisible] || ALONE);
    [room->shut performSelector:@selector(performClick:) withObject:nil];
    MUST(![[room window] isVisible] && room->closed == 1);
    shelf = [[Shelf alloc] init];
    MUST([[shelf view] frame].size.width == 180 && shelf->loaded == 1 && SAME([shelf.jars stringValue], @"three jars"));
    NSArray *all = nil;
    NSNib *again = [[[NSNib alloc] initWithNibNamed:@"Shelf" bundle:nil] autorelease];
    MUST([again instantiateWithOwner:shelf topLevelObjects:&all] && [all count] == 1 && all[0] == [shelf view]);
    MUST([[[NSNib alloc] initWithNibNamed:@"Cellar" bundle:nil] autorelease] == nil);
    fflush(stderr);
    printf("hut: open\n");
    fflush(stdout);
    [NSTimer scheduledTimerWithTimeInterval:0.25 target:self selector:@selector(look:) userInfo:nil repeats:YES];
}
/* With a desktop it is drawn; a person, or who stands for one, does the rest. */
- (void)look:(NSTimer *)timer
{
    if (ALONE ? ++steps < 2 : lit < 2 || turned < 1 || steps++ < 2)
        return;
    [timer invalidate];
    if (!ALONE)
        MUST(fire->drawn >= 2 && asked >= 6 && [times selectedSegment] == 2);
    printf("hut: as it should be\n");
    fflush(stdout);
    _exit(END);
}
@end

int main(int count, const char *const *words)
{
    NSObject *pool = [objc_getClass("NSAutoreleasePool") new];
    [[NSUserDefaults standardUserDefaults] setObject:@NO forKey:@"smoke"];
    [[NSUserDefaults standardUserDefaults] setObject:@"" forKey:@"guest"];
    archives();
    [pool release];
    return NSApplicationMain(count, words);
}
