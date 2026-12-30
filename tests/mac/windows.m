/* A window of a program for macOS with what programs have in one: menus, text,
 * buttons, a table, a drawing of its own and panels (ADR-0560). A person uses it;
 * what they did is looked at when it ends. */
#include "appkit.h"

#define MUST(...) do { if (!(__VA_ARGS__)) { fprintf(stderr, "windows: line %d: %s\n", __LINE__, #__VA_ARGS__); _exit(1); } } while (0)
#define SAME(a, b) [(a) isEqualToString:(b)]
#define END 52

/* A drawing: a triangle that turns blue when it is clicked, a gradient, a disc. */
@interface Drawing : NSView {
    @public
    int clicks, letters;
    BOOL blue;
}
@end
@implementation Drawing
- (BOOL)acceptsFirstResponder { return YES; }
- (void)drawRect:(NSRect)part
{
    (void)part;
    CGContextRef to = [[NSGraphicsContext currentContext] CGContext];
    NSRect all = [self bounds];
    CGContextSetRGBFillColor(to, 0.8, 0.125, 0.125, 1);
    CGContextFillRect(to, all);
    CGContextSaveGState(to);
    CGContextAddEllipseInRect(to, NSMakeRect(90, 10, 40, 40));
    CGContextClip(to);
    CGColorSpaceRef space = CGColorSpaceCreateDeviceRGB();
    const CGFloat colours[] = {1, 1, 1, 1, 0, 0.5, 0, 1};
    CGGradientRef run = CGGradientCreateWithColorComponents(space, colours, NULL, 2);
    CGContextDrawLinearGradient(to, run, (CGPoint){90, 10}, (CGPoint){130, 50}, 0);
    CGGradientRelease(run);
    CGColorSpaceRelease(space);
    CGContextRestoreGState(to);
    CGContextSetRGBFillColor(to, blue ? 0.125 : 0.875, blue ? 0.25 : 0.75, blue ? 0.8 : 0.125, 1);
    CGContextMoveToPoint(to, 10, 10);
    CGContextAddLineToPoint(to, 70, 10);
    CGContextAddLineToPoint(to, 40, 60);
    CGContextClosePath(to);
    CGContextFillPath(to);
}
- (void)mouseDown:(NSEvent *)event
{
    NSPoint at = [self convertPoint:[event locationInWindow] fromView:nil];
    MUST(at.x >= 0 && at.x < 140 && at.y >= 0 && at.y < 80);
    clicks++;
    blue = !blue;
    [[self window] makeFirstResponder:self];
    [self setNeedsDisplay:YES];
}
- (void)keyDown:(NSEvent *)event { letters += (int)[[event characters] length]; }
@end

@interface Desk : NSObject <NSApplicationDelegate, NSWindowDelegate> {
    @public
    NSWindow *window;
    NSTextField *name, *said;
    NSButton *check;
    NSSlider *slider;
    NSProgressIndicator *bar;
    NSPopUpButton *kinds;
    NSTextView *words;
    NSTableView *table;
    Drawing *drawing;
    NSMutableArray *wolves;
    int more, typed, chosen, answer, opened;
}
@end
@implementation Desk
- (NSInteger)numberOfRowsInTableView:(NSTableView *)view { (void)view; return (NSInteger)[wolves count]; }
- (id)tableView:(NSTableView *)view objectValueForTableColumn:(NSTableColumn *)column row:(NSInteger)row
{
    (void)view;
    return SAME([column identifier], @"name") ? wolves[(NSUInteger)row] : [NSString stringWithFormat:@"%ld", (long)row + 1];
}
- (void)tableViewSelectionDidChange:(NSNotification *)note { MUST([note object] == table); chosen = (int)[table selectedRow]; }
- (void)say:(id)from { (void)from; [said setStringValue:[[name stringValue] uppercaseString]]; }
- (void)slide:(id)from { [bar setDoubleValue:[from doubleValue]]; }
- (void)more:(id)from { more++; [from setState:![(NSMenuItem *)from state]]; }
- (void)controlTextDidChange:(NSNotification *)note { MUST([note object] == name); typed++; }
- (void)ask:(id)from
{
    (void)from;
    NSAlert *alert = [[NSAlert alloc] init];
    [alert setMessageText:@"Let the wolves out?"];
    [alert setInformativeText:@"They will be back by the evening."];
    [alert addButtonWithTitle:@"Let Out"];
    [alert addButtonWithTitle:@"Cancel"];
    [alert beginSheetModalForWindow:window completionHandler:^(NSInteger said_so) {
        answer = (int)said_so;
        [wolves addObject:@"Birch"];
        [table reloadData];
    }];
}
- (void)open:(id)from
{
    (void)from;
    NSOpenPanel *panel = [NSOpenPanel openPanel];
    if ([panel runModal] == 1 && SAME([[[panel URL] path] lastPathComponent], @"wolf.txt"))
        opened++;
}
- (void)applicationDidFinishLaunching:(NSNotification *)note
{
    (void)note;
    NSView *all = [window contentView];
    NSTextField *title = [NSTextField labelWithString:@"Name:"];
    [title setFrame:NSMakeRect(16, 262, 48, 20)];
    [all addSubview:title];
    name = [[NSTextField alloc] initWithFrame:NSMakeRect(68, 260, 150, 24)];
    [name setPlaceholderString:@"A wolf"];
    [name setDelegate:self];
    [all addSubview:name];
    NSButton *say = [NSButton buttonWithTitle:@"Say" target:self action:@selector(say:)];
    [say setFrame:NSMakeRect(226, 259, 70, 26)];
    [say setKeyEquivalent:@"\r"];
    [all addSubview:say];
    said = [NSTextField labelWithString:@""];
    [said setFont:[NSFont boldSystemFontOfSize:15]];
    [said setFrame:NSMakeRect(304, 262, 120, 20)];
    [all addSubview:said];
    check = [NSButton checkboxWithTitle:@"At night" target:nil action:NULL];
    [check setFrame:NSMakeRect(16, 226, 100, 20)];
    [all addSubview:check];
    slider = [[NSSlider alloc] initWithFrame:NSMakeRect(120, 226, 120, 20)];
    [slider setMaxValue:100];
    [slider setTarget:self];
    [slider setAction:@selector(slide:)];
    [all addSubview:slider];
    bar = [[NSProgressIndicator alloc] initWithFrame:NSMakeRect(250, 228, 174, 16)];
    [bar setIndeterminate:NO];
    [all addSubview:bar];
    kinds = [[NSPopUpButton alloc] initWithFrame:NSMakeRect(16, 190, 130, 26) pullsDown:NO];
    [kinds addItemsWithTitles:@[@"Grey", @"Red", @"Arctic"]];
    [all addSubview:kinds];
    NSButton *ask = [NSButton buttonWithTitle:@"Ask…" target:self action:@selector(ask:)];
    [ask setFrame:NSMakeRect(156, 190, 84, 26)];
    [all addSubview:ask];
    drawing = [[Drawing alloc] initWithFrame:NSMakeRect(284, 136, 140, 80)];
    [all addSubview:drawing];
    wolves = [[NSMutableArray alloc] init];
    [wolves addObject:@"Ash"];
    [wolves addObject:@"Rowan"];
    table = [[NSTableView alloc] initWithFrame:NSMakeRect(0, 0, 200, 100)];
    for (NSString *one in @[@"place", @"name"]) {
        NSTableColumn *column = [[NSTableColumn alloc] initWithIdentifier:one];
        [column setTitle:SAME(one, @"name") ? @"Name" : @"No."];
        [column setWidth:SAME(one, @"name") ? 130 : 40];
        [table addTableColumn:column];
    }
    [table setDataSource:self];
    [table setDelegate:self];
    NSScrollView *rolls = [[NSScrollView alloc] initWithFrame:NSMakeRect(16, 16, 200, 164)];
    [rolls setHasVerticalScroller:YES];
    [rolls setDocumentView:table];
    [all addSubview:rolls];
    words = [[NSTextView alloc] initWithFrame:NSMakeRect(0, 0, 200, 100)];
    [words setString:@"Wolves run\nin the snow."];
    NSScrollView *page = [[NSScrollView alloc] initWithFrame:NSMakeRect(224, 16, 200, 112)];
    [page setHasVerticalScroller:YES];
    [page setDocumentView:words];
    [all addSubview:page];
    [window makeKeyAndOrderFront:nil];
    [window makeFirstResponder:name];
    [NSApp activateIgnoringOtherApps:YES];
}
- (BOOL)applicationShouldTerminateAfterLastWindowClosed:(NSApplication *)app { (void)app; return YES; }
- (void)applicationWillTerminate:(NSNotification *)note
{
    (void)note;
    fprintf(stderr, "windows: %d typed, name %s, said %s, check %ld, bar %g, kind %s, chosen %d, answer %d, opened %d, more %d, clicks %d, letters %d, words %s\n",
        typed, [[name stringValue] UTF8String], [[said stringValue] UTF8String], (long)[check state], [bar doubleValue], [[kinds titleOfSelectedItem] UTF8String], chosen, answer, opened, more,
        drawing->clicks, drawing->letters, [[words string] UTF8String]);
    MUST(typed == 4 && SAME([name stringValue], @"wolf") && SAME([said stringValue], @"WOLF"));
    MUST([check state] == 1 && [bar doubleValue] > 60 && [bar doubleValue] < 90 && SAME([kinds titleOfSelectedItem], @"Arctic"));
    MUST(chosen == 1 && answer == 1000 && opened == 1 && more == 2 && drawing->clicks == 1 && drawing->letters == 2);
    MUST(SAME([words string], @"Wolves run\nin the snow. Wolves run"));
    _exit(END);
}
@end

static NSMenu *menu(NSMenu *bar, NSString *title)
{
    NSMenuItem *item = [bar addItemWithTitle:title action:NULL keyEquivalent:@""];
    NSMenu *new = [[NSMenu alloc] initWithTitle:title];
    [item setSubmenu:new];
    return new;
}

/* The fonts of a family, told apart by weight and slant as programs do to choose one. */
typedef const void *Ref;
extern Ref CTFontDescriptorCreateWithAttributes(Ref), CTFontDescriptorCreateMatchingFontDescriptors(Ref, Ref), CTFontDescriptorCopyAttribute(Ref, Ref);
extern Ref CTFontCreateWithFontDescriptor(Ref, CGFloat, const void *);
extern unsigned CTFontGetSymbolicTraits(Ref);
extern Ref kCTFontFamilyNameAttribute, kCTFontTraitsAttribute, kCTFontWeightTrait, kCTFontFormatAttribute;
/* Views placed by their anchors, as programs do that write their windows by hand. */
static void anchors(void)
{
    NSView *all = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, 300, 100)], *one = [NSView new], *two = [NSView new];
    for (NSView *view in @[one, two]) {
        [view setTranslatesAutoresizingMaskIntoConstraints:NO];
        [all addSubview:view];
    }
    [NSLayoutConstraint activateConstraints:@[
        [[one leadingAnchor] constraintEqualToAnchor:[all leadingAnchor] constant:10],
        [[one topAnchor] constraintEqualToAnchor:[all topAnchor] constant:20],
        [[one heightAnchor] constraintEqualToConstant:30],
        [[two leadingAnchor] constraintEqualToAnchor:[one trailingAnchor] constant:8],
        [[two trailingAnchor] constraintEqualToAnchor:[all trailingAnchor] constant:-10],
        [[two widthAnchor] constraintEqualToAnchor:[one widthAnchor] multiplier:2 constant:2],
        [[two centerYAnchor] constraintEqualToAnchor:[one centerYAnchor]],
        [[two heightAnchor] constraintGreaterThanOrEqualToConstant:10],
        [[two heightAnchor] constraintLessThanOrEqualToAnchor:[one heightAnchor] constant:-20],
    ]];
    [all layoutSubtreeIfNeeded];
    NSRect a = [one frame], b = [two frame];
    MUST(a.origin.x == 10 && a.origin.y == 50 && a.size.width == 90 && a.size.height == 30);
    MUST(b.origin.x == 108 && b.origin.y == 60 && b.size.width == 182 && b.size.height == 10);
    MUST(SAME([[one topAnchor] name], @"top"));
}

static void fonts(void)
{
    NSString *family = [[NSFont systemFontOfSize:12] familyName];
    Ref wanted = CTFontDescriptorCreateWithAttributes(@{(id)kCTFontFamilyNameAttribute: family});
    NSArray *all = (id)CTFontDescriptorCreateMatchingFontDescriptors(wanted, NULL);
    unsigned seen = 0;
    for (id one in all) {
        NSNumber *format = (id)CTFontDescriptorCopyAttribute(one, kCTFontFormatAttribute);
        NSDictionary *traits = (id)CTFontDescriptorCopyAttribute(one, kCTFontTraitsAttribute);
        MUST(format && [format intValue] == 3 && traits);
        unsigned looks = CTFontGetSymbolicTraits(CTFontCreateWithFontDescriptor(one, 12, NULL)) & 3;
        MUST(([traits[(id)kCTFontWeightTrait] doubleValue] > 0.25) == (looks >> 1));
        seen |= 1u << looks;
    }
    MUST([all count] == 4 && seen == 15);
}

int main(void)
{
    @autoreleasepool {
        fonts();
        anchors();
        NSApplication *app = [NSApplication sharedApplication];
        MUST(app == NSApp);
        [app setActivationPolicy:0];
        Desk *desk = [[Desk alloc] init];
        NSMenu *bar = [[NSMenu alloc] initWithTitle:@""], *own = menu(bar, @"Windows"), *edit, *wolf;
        [own addItemWithTitle:@"Quit" action:@selector(terminate:) keyEquivalent:@"q"];
        edit = menu(bar, @"Edit");
        [edit addItemWithTitle:@"Cut" action:sel_registerName("cut:") keyEquivalent:@"x"];
        [edit addItemWithTitle:@"Copy" action:sel_registerName("copy:") keyEquivalent:@"c"];
        [edit addItemWithTitle:@"Paste" action:sel_registerName("paste:") keyEquivalent:@"v"];
        wolf = menu(bar, @"Wolf");
        [[wolf addItemWithTitle:@"One More" action:@selector(more:) keyEquivalent:@"m"] setTarget:desk];
        [wolf addItem:[NSMenuItem separatorItem]];
        [[wolf addItemWithTitle:@"Open…" action:@selector(open:) keyEquivalent:@"o"] setTarget:desk];
        [app setMainMenu:bar];
        /* With a title, one can close it and make it larger. */
        desk->window = [[NSWindow alloc] initWithContentRect:NSMakeRect(100, 100, 440, 300) styleMask:15 backing:2 defer:NO];
        [desk->window setTitle:@"Mac window"];
        [desk->window setDelegate:desk];
        [app setDelegate:desk];
        [app run];
    }
    return 1;
}
