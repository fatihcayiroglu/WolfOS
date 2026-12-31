/* A program with windows as clang makes it for macOS (ADR-0560). What can be looked
 * at from inside it looks at itself; then somebody types, clicks and closes it, and it
 * ends with 52 if it was told all of that. */
#include "appkit.h"

#define MUST(...) do { if (!(__VA_ARGS__)) { fprintf(stderr, "windows: line %d: %s\n", __LINE__, #__VA_ARGS__); _exit(1); } } while (0)
#define SAME(a, b) [(a) isEqualToString:(b)]
#define ROWS 1000

static int acted, menus, closed, changes, made, again, pressed, helped;
static NSString *entered;

/* Four colours, of which one comes from a picture. */
@interface Colours : NSView {
    NSImage *image;
}
@end
@implementation Colours
- (instancetype)initWithFrame:(NSRect)frame
{
    if ((self = [super initWithFrame:frame])) {
        NSBitmapImageRep *rep = [[NSBitmapImageRep alloc] initWithBitmapDataPlanes:0 pixelsWide:4 pixelsHigh:4 bitsPerSample:8 samplesPerPixel:4 hasAlpha:YES isPlanar:NO
            colorSpaceName:NSCalibratedRGBColorSpace bytesPerRow:0 bitsPerPixel:0];
        MUST(rep != nil && [rep bytesPerRow] == 16);
        for (int n = 0; n < 16; n++)
            memcpy([rep bitmapData] + n * 4, "\xe0\xc0\x20\xff", 4);
        memcpy([rep bitmapData], "\x40\x00\x00\x80", 4);
        NSColor *half = [rep colorAtX:0 y:0], *whole = [rep colorAtX:3 y:3];
        MUST([half redComponent] > 0.49 && [half redComponent] < 0.51 && [half alphaComponent] < 0.51);
        MUST([whole blueComponent] > 0.12 && [whole blueComponent] < 0.13 && [whole alphaComponent] == 1);
        MUST([rep colorAtX:4 y:0] == nil);
        memcpy([rep bitmapData], "\xe0\xc0\x20\xff", 4);
        NSSize size = {4, 4};
        image = [[NSImage alloc] initWithSize:size];
        [image addRepresentation:rep];
        [rep release];
        MUST([image size].width == 4);
    }
    return self;
}
- (void)dealloc
{
    [image release];
    [super dealloc];
}
- (void)drawRect:(NSRect)part
{
    (void)part;
    NSRect all = [self bounds];
    CGFloat w = all.size.width / 2, h = all.size.height / 2;
    [[NSColor colorWithCalibratedRed:0.8 green:0.125 blue:0.125 alpha:1] set];
    NSRectFill(NSMakeRect(0, 0, w, h));
    [[NSColor colorWithCalibratedRed:0.125 green:0.25 blue:0.8 alpha:1] set];
    NSRectFill(NSMakeRect(w, h, w, h));
    [image drawInRect:NSMakeRect(0, h, w, h)];
}
- (void)mouseDown:(NSEvent *)event
{
    NSPoint at = [self convertPoint:[event locationInWindow] fromView:nil];
    pressed |= at.x < 40 ? (at.y < 40 ? 1 : 2) : (at.y < 40 ? 4 : 8);
}
@end

@interface Rows : NSObject {
    @public
    NSMutableArray *all;
}
@end
@implementation Rows
- (NSInteger)numberOfRowsInTableView:(NSTableView *)table { (void)table; return [all count]; }
- (id)tableView:(NSTableView *)table objectValueForTableColumn:(NSTableColumn *)column row:(NSInteger)row
{
    (void)table;
    (void)column;
    return [all objectAtIndex:row];
}
- (NSView *)tableView:(NSTableView *)table viewForTableColumn:(NSTableColumn *)column row:(NSInteger)row
{
    NSTableCellView *cell = [table makeViewWithIdentifier:[column identifier] owner:self];
    if (cell)
        again++;
    else {
        made++;
        cell = [[[NSTableCellView alloc] initWithFrame:NSMakeRect(0, 0, 10, 10)] autorelease];
        NSTextField *text = [[[NSTextField alloc] initWithFrame:NSMakeRect(0, 0, 50, 17)] autorelease];
        [cell setIdentifier:[column identifier]];
        [cell addSubview:text];
        [cell setTextField:text];
    }
    [[cell textField] setStringValue:[[all objectAtIndex:row] description]];
    return cell;
}
- (void)tableViewSelectionDidChange:(NSNotification *)note { MUST([note object] != nil); changes++; }
@end

@interface Boss : NSObject
@end
@implementation Boss
- (void)act:(id)from { MUST(from != nil); acted++; }
- (void)menu:(id)from { MUST(from != nil); menus++; }
- (void)enter:(NSTextField *)from { [entered release]; entered = [[from stringValue] copy]; }
- (void)help:(NSTextField *)from { helped++; [from setStringValue:@"helped"]; }
- (void)windowWillClose:(NSNotification *)note
{
    MUST([note object] != nil);
    closed++;
    [NSApp stop:nil];
}
@end

static void sets(void)
{
    /* No memory has room for each of these. */
    NSIndexSet *all = [NSIndexSet indexSetWithIndexesInRange:NSMakeRange(0, NSNotFound)];
    MUST([all count] == NSNotFound && [all containsIndex:123456789]);
    NSMutableIndexSet *some = [[all mutableCopy] autorelease];
    [some removeIndex:0];
    MUST([some firstIndex] == 1 && [all firstIndex] == 0);
    some = [[[NSMutableIndexSet alloc] init] autorelease];
    MUST([some firstIndex] == NSNotFound);
    [some addIndex:7];
    [some addIndex:5];
    MUST([some count] == 2 && [some lastIndex] == 7 && ![some containsIndex:6]);
}

static void layout(NSWindow *window)
{
    NSView *in = [window contentView], *one = [[[NSView alloc] initWithFrame:NSMakeRect(0, 0, 0, 0)] autorelease], *two = [[[NSView alloc] initWithFrame:NSMakeRect(0, 0, 0, 0)] autorelease];
    [one setTranslatesAutoresizingMaskIntoConstraints:NO];
    [two setTranslatesAutoresizingMaskIntoConstraints:NO];
    [in addSubview:one];
    [in addSubview:two];
#define TIE(a, x, is, b, y, by, plus) [in addConstraint:[NSLayoutConstraint constraintWithItem:a attribute:x relatedBy:is toItem:b attribute:y multiplier:by constant:plus]]
    TIE(one, NSLayoutAttributeLeft, 0, in, NSLayoutAttributeLeft, 1, 10);
    TIE(one, NSLayoutAttributeTop, 0, in, NSLayoutAttributeTop, 1, 20);
    TIE(one, NSLayoutAttributeHeight, 0, nil, 0, 1, 30);
    TIE(two, NSLayoutAttributeLeft, 0, one, NSLayoutAttributeRight, 1, 5);
    TIE(two, NSLayoutAttributeRight, 0, in, NSLayoutAttributeRight, 1, -10);
    TIE(two, NSLayoutAttributeWidth, 0, one, NSLayoutAttributeWidth, 2, 0);
    TIE(two, NSLayoutAttributeTop, 0, one, NSLayoutAttributeTop, 1, 0);
    TIE(two, NSLayoutAttributeBottom, 0, one, NSLayoutAttributeBottom, 1, 0);
#undef TIE
    [window layoutIfNeeded];
    NSRect a = [one frame], b = [two frame];
    MUST(a.origin.x == 10 && a.origin.y == 350 && a.size.height == 30 && a.size.width == 125);
    MUST(b.origin.x == 140 && b.origin.y == 350 && b.size.height == 30 && b.size.width == 250);
    [one removeFromSuperview];
    [two removeFromSuperview];
}

static void table(NSWindow *window)
{
    Rows *rows = [[Rows alloc] init];
    rows->all = [[NSMutableArray alloc] init];
    for (int n = 0; n < ROWS; n++)
        [rows->all addObject:[NSString stringWithFormat:@"row %d", n]];
    NSScrollView *scroll = [[[NSScrollView alloc] initWithFrame:NSMakeRect(0, 0, 200, 150)] autorelease];
    [scroll setHasVerticalScroller:YES];
    NSTableView *table = [[[NSTableView alloc] initWithFrame:NSMakeRect(0, 0, 200, 150)] autorelease];
    NSTableColumn *column = [[[NSTableColumn alloc] initWithIdentifier:@"first"] autorelease];
    [column setTitle:@"First"];
    [column setWidth:60];
    [table addTableColumn:column];
    [table setDataSource:rows];
    [table setDelegate:rows];
    [table setAllowsMultipleSelection:YES];
    [scroll setDocumentView:table];
    [[window contentView] addSubview:scroll];
    [window displayIfNeeded];
    MUST([table numberOfRows] == ROWS && [column width] > 150);
    /* Views only for what one sees. */
    MUST(made > 4 && made < 20 && again == 0);
    NSTableCellView *cell = [table viewAtColumn:0 row:2 makeIfNecessary:NO];
    MUST(cell && SAME([[cell textField] stringValue], @"row 2") && [table rowForView:[cell textField]] == 2 && [table columnForView:cell] == 0);
    MUST([table viewAtColumn:0 row:900 makeIfNecessary:NO] == nil);
    [table selectRowIndexes:[NSIndexSet indexSetWithIndexesInRange:NSMakeRange(2, 3)] byExtendingSelection:NO];
    [table selectRowIndexes:[NSIndexSet indexSetWithIndex:10] byExtendingSelection:YES];
    MUST(changes == 2 && [[table selectedRowIndexes] count] == 4 && [table selectedRow] == 10);
    /* What was chosen goes with its rows. */
    [rows->all insertObject:@"new" atIndex:3];
    [table insertRowsAtIndexes:[NSIndexSet indexSetWithIndex:3] withAnimation:0];
    MUST([table numberOfRows] == ROWS + 1 && ![[table selectedRowIndexes] containsIndex:3] && [table selectedRow] == 11);
    [window displayIfNeeded];
    MUST([table rowForView:cell] == 2 && SAME([[[table viewAtColumn:0 row:3 makeIfNecessary:NO] textField] stringValue], @"new"));
    [rows->all removeObjectAtIndex:2];
    [table removeRowsAtIndexes:[NSIndexSet indexSetWithIndex:2] withAnimation:0];
    MUST([[table selectedRowIndexes] count] == 3 && [[table selectedRowIndexes] firstIndex] == 3 && changes == 3);
    [table scrollRowToVisible:900];
    [window displayIfNeeded];
    MUST(again > 0 && made < 40 && [table viewAtColumn:0 row:900 makeIfNecessary:NO] != nil && [table viewAtColumn:0 row:0 makeIfNecessary:NO] == nil);
    NSRect row = [table rectOfRow:900];
    MUST(row.origin.y == 900 * row.size.height);
    [table setDelegate:nil];
    [table setDataSource:nil];
    MUST([table numberOfRows] == 0 && [table selectedRow] == -1);
    [scroll removeFromSuperview];
    [rows->all release];
    [rows release];
}

static void controls(NSWindow *window, Boss *boss)
{
    NSButton *check = [[[NSButton alloc] initWithFrame:NSMakeRect(0, 0, 100, 20)] autorelease];
    [check setButtonType:3];
    [check setTitle:@"Check"];
    [check setTarget:boss];
    [check setAction:@selector(act:)];
    [[window contentView] addSubview:check];
    [check performClick:nil];
    MUST(acted == 1 && [check state] == 1);
    [check setEnabled:NO];
    [check performClick:nil];
    MUST(acted == 1 && [check state] == 1);
    [check removeFromSuperview];
    NSSlider *slider = [[[NSSlider alloc] initWithFrame:NSMakeRect(0, 0, 100, 20)] autorelease];
    [slider setMaxValue:10];
    [slider setDoubleValue:50];
    MUST([slider doubleValue] == 10);
    NSPopUpButton *list = [[[NSPopUpButton alloc] initWithFrame:NSMakeRect(0, 0, 100, 25) pullsDown:NO] autorelease];
    [list addItemWithTitle:@"one"];
    [list addItemWithTitle:@"two"];
    MUST(SAME([list titleOfSelectedItem], @"one"));
    [list selectItemAtIndex:1];
    MUST(SAME([list titleOfSelectedItem], @"two"));
}

int main(void)
{
    @autoreleasepool {
        Boss *boss = [[Boss alloc] init];
        [NSApplication sharedApplication];
        sets();

        NSMenu *bar = [[[NSMenu alloc] initWithTitle:@""] autorelease], *menu = [[[NSMenu alloc] initWithTitle:@"Do"] autorelease];
        NSMenuItem *top = [[[NSMenuItem alloc] initWithTitle:@"Do" action:0 keyEquivalent:@""] autorelease];
        NSMenuItem *one = [[[NSMenuItem alloc] initWithTitle:@"Something" action:@selector(menu:) keyEquivalent:@"k"] autorelease];
        [one setTarget:boss];
        [menu addItem:one];
        [top setSubmenu:menu];
        [bar addItem:top];
        [NSApp setMainMenu:bar];

        NSWindow *window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 400, 400) styleMask:7 backing:2 defer:NO];
        [window setReleasedWhenClosed:NO];
        [window setTitle:@"Mac window"];
        [window setDelegate:boss];
        layout(window);
        controls(window, boss);
        [window makeKeyAndOrderFront:nil];
        table(window);

        NSView *colours = [[[Colours alloc] initWithFrame:NSMakeRect(20, 20, 80, 80)] autorelease];
        [[window contentView] addSubview:colours];
        NSTextField *field = [[[NSTextField alloc] initWithFrame:NSMakeRect(20, 300, 200, 24)] autorelease];
        [field setTarget:boss];
        [field setAction:@selector(enter:)];
        [[window contentView] addSubview:field];
        [window makeFirstResponder:field];

        /* Another thread has something done here. */
        NSTextField *other = [[[NSTextField alloc] initWithFrame:NSMakeRect(20, 250, 200, 24)] autorelease];
        [other setEditable:NO];
        [[window contentView] addSubview:other];
        dispatch_async(dispatch_get_global_queue(0, 0), ^{ [boss performSelectorOnMainThread:@selector(help:) withObject:other waitUntilDone:YES]; });

        [NSApp run];

        MUST(closed == 1 && helped == 1 && SAME([other stringValue], @"helped"));
        MUST(entered && SAME(entered, @"wolf"));
        if (menus != 1 || pressed != 15) {
            fprintf(stderr, "windows: menu %d, pressed %d\n", menus, pressed);
            return 1;
        }
        [entered release];
        [window release];
        [boss release];
    }
    return 52;
}
