/* A window that things are dragged out of and into (ADR-0585). Its upper left part gives a
 * text as programs do now, and below that a file as older ones do; its right half takes
 * both. Under them are a text and a table, which know how to drag by themselves. What it
 * got, and what became of what it gave, is written to a file; it ends with 46. */
#include "appkit.h"

typedef NSUInteger NSDragOperation;
extern NSString *const NSPasteboardTypeString, *const NSPasteboardTypeFileURL, *const NSFilenamesPboardType, *const NSPasteboardNameDrag;
@interface NSPasteboard : NSObject
+ (NSPasteboard *)pasteboardWithName:(NSString *)name;
- (NSArray *)types;
- (NSArray *)pasteboardItems;
- (NSArray *)readObjectsForClasses:(NSArray *)classes options:(NSDictionary *)options;
- (NSInteger)declareTypes:(NSArray *)types owner:(id)owner;
- (NSString *)availableTypeFromArray:(NSArray *)types;
- (NSString *)stringForType:(NSString *)type;
- (id)propertyListForType:(NSString *)type;
- (BOOL)setString:(NSString *)text forType:(NSString *)type;
- (BOOL)setPropertyList:(id)list forType:(NSString *)type;
@end
@interface NSPasteboardItem : NSObject
- (BOOL)setString:(NSString *)text forType:(NSString *)type;
- (NSString *)stringForType:(NSString *)type;
@end
@protocol NSDraggingInfo
- (NSPasteboard *)draggingPasteboard;
- (NSPoint)draggingLocation;
- (NSDragOperation)draggingSourceOperationMask;
- (id)draggingSource;
- (NSWindow *)draggingDestinationWindow;
@end
@interface NSDraggingItem : NSObject
- (id)initWithPasteboardWriter:(id)what;
- (void)setDraggingFrame:(NSRect)frame contents:(id)contents;
@end
@class NSDraggingSession;
@interface NSArray (Drags)
- (BOOL)containsObject:(id)one;
@end
@interface NSView (Drags)
- (void)registerForDraggedTypes:(NSArray *)types;
- (NSDraggingSession *)beginDraggingSessionWithItems:(NSArray *)items event:(NSEvent *)event source:(id)source;
- (void)dragImage:(id)image at:(NSPoint)at offset:(NSSize)off event:(NSEvent *)event pasteboard:(NSPasteboard *)board source:(id)source slideBack:(BOOL)back;
@end
@interface NSTableView (Drags)
- (void)setDraggingSourceOperationMask:(NSDragOperation)mask forLocal:(BOOL)local;
@end

#define MUST(...) do { if (!(__VA_ARGS__)) { fprintf(stderr, "drags: line %d: %s\n", __LINE__, #__VA_ARGS__); wrong++; } } while (0)
#define SAME(a, b) [(a) isEqualToString:(b)]
#define END 46
static int wrong;
static FILE *said;
static void say(const char *kind, NSString *what)
{
    fprintf(said, "%s %s\n", kind, [what UTF8String]);
    fflush(said);
}
/* What is in the first of the files that are on a board, each way there is to ask. */
static NSString *first_file(NSPasteboard *board)
{
    NSArray *paths = [board propertyListForType:NSFilenamesPboardType];
    NSArray *all = [board readObjectsForClasses:@[(id)[NSURL class]] options:nil];
    MUST([paths count] == 1 && [all count] == 1 && [[board pasteboardItems] count] == 1);
    NSString *path = [paths objectAtIndex:0];
    MUST(SAME([[all objectAtIndex:0] path], path));
    MUST([[[[board pasteboardItems] objectAtIndex:0] stringForType:NSPasteboardTypeFileURL] hasPrefix:@"file:///"]);
    char line[256] = "";
    FILE *file = fopen([path UTF8String], "r");
    MUST(file && fgets(line, sizeof line, file));
    if (file) fclose(file);
    return [NSString stringWithUTF8String:line];
}

@interface Drags : NSView {
    int taken, entered, begun;
}
@end
@implementation Drags
- (void)drawRect:(NSRect)part
{
    (void)part;
    CGContextRef to = [[NSGraphicsContext currentContext] CGContext];
    CGContextSetRGBFillColor(to, 0.8, 0.125, 0.125, 1);
    CGContextFillRect(to, NSMakeRect(0, 50, 120, 50));
    CGContextSetRGBFillColor(to, 0.8784314, 0.7529412, 0.1254902, 1);
    CGContextFillRect(to, NSMakeRect(0, 0, 120, 50));
    if (taken % 2) CGContextSetRGBFillColor(to, 0.1254902, 0.627451, 0.2509804, 1);
    else CGContextSetRGBFillColor(to, 0.1254902, 0.2509804, 0.8, 1);
    CGContextFillRect(to, NSMakeRect(120, 0, 120, 100));
}
- (void)mouseDown:(NSEvent *)event
{
    NSPoint at = [self convertPoint:[event locationInWindow] fromView:nil];
    if (at.x >= 120) return;
    if (at.y >= 50) {
        NSPasteboardItem *what = [[[NSPasteboardItem alloc] init] autorelease];
        MUST([what setString:@"mac kurdu ığ" forType:NSPasteboardTypeString]);
        NSDraggingItem *item = [[[NSDraggingItem alloc] initWithPasteboardWriter:what] autorelease];
        [item setDraggingFrame:NSMakeRect(0, 50, 120, 50) contents:nil];
        begun = 0;
        MUST([self beginDraggingSessionWithItems:@[item] event:event source:self] != nil && begun == 1);
        return;
    }
    NSPasteboard *board = [NSPasteboard pasteboardWithName:NSPasteboardNameDrag];
    [board declareTypes:@[NSFilenamesPboardType] owner:nil];
    [board setPropertyList:@[@"/home/kurt şarkı.txt"] forType:NSFilenamesPboardType];
    begun = 0;
    [self dragImage:nil at:at offset:(NSSize){0, 0} event:event pasteboard:board source:self slideBack:YES];
    /* It comes back when the button is up. */
    MUST(begun == 2);
}
- (NSDragOperation)draggingSession:(NSDraggingSession *)session sourceOperationMaskForDraggingContext:(NSInteger)context
{
    (void)session;
    return context == 0 ? 1 : 1 | 16;
}
- (void)draggingSession:(NSDraggingSession *)session willBeginAtPoint:(NSPoint)at { (void)session; (void)at; begun = 1; }
- (void)draggingSession:(NSDraggingSession *)session endedAtPoint:(NSPoint)at operation:(NSDragOperation)done
{
    (void)session; (void)at;
    MUST(done == 0 || done == 1);
    fputs(done ? "gave\n" : "kept\n", said);
}
- (NSDragOperation)draggingSourceOperationMaskForLocal:(BOOL)local { (void)local; return 1; }
- (void)draggedImage:(id)image endedAt:(NSPoint)at operation:(NSDragOperation)done
{
    (void)image; (void)at;
    begun = 2;
    fputs(done ? "gave\n" : "kept\n", said);
}
- (NSDragOperation)draggingEntered:(id<NSDraggingInfo>)info
{
    entered++;
    MUST([info draggingDestinationWindow] == [self window] && [info draggingSourceOperationMask] & 1);
    MUST([[info draggingPasteboard] availableTypeFromArray:@[NSPasteboardTypeString, NSFilenamesPboardType]] != nil);
    return [self draggingUpdated:info];
}
- (NSDragOperation)draggingUpdated:(id<NSDraggingInfo>)info
{
    MUST(entered == 1);
    NSPoint at = [self convertPoint:[info draggingLocation] fromView:nil];
    return at.x >= 120 ? 1 : 0;
}
- (void)draggingExited:(id<NSDraggingInfo>)info { (void)info; entered--; }
- (BOOL)performDragOperation:(id<NSDraggingInfo>)info
{
    entered--;
    NSPasteboard *board = [info draggingPasteboard];
    if ([[board types] containsObject:NSFilenamesPboardType]) say("file", first_file(board));
    else say("text", [board stringForType:NSPasteboardTypeString]);
    taken++;
    [self setNeedsDisplay:YES];
    return YES;
}
@end

@interface Desk : NSObject <NSApplicationDelegate, NSWindowDelegate> {
    @public
    NSWindow *window;
    NSTextView *words;
    NSTableView *table;
    NSMutableArray *rows;
    int drops;
}
@end
@implementation Desk
- (NSInteger)numberOfRowsInTableView:(NSTableView *)of { (void)of; return (NSInteger)[rows count]; }
- (id)tableView:(NSTableView *)of objectValueForTableColumn:(NSTableColumn *)column row:(NSInteger)row { (void)of; (void)column; return [rows objectAtIndex:(NSUInteger)row]; }
- (id)tableView:(NSTableView *)of pasteboardWriterForRow:(NSInteger)row { (void)of; return [rows objectAtIndex:(NSUInteger)row]; }
- (NSDragOperation)tableView:(NSTableView *)of validateDrop:(id<NSDraggingInfo>)info proposedRow:(NSInteger)row proposedDropOperation:(NSUInteger)how
{
    (void)info;
    MUST(of == table && row >= 0 && row <= (NSInteger)[rows count] && how <= 1);
    return how == 1 ? 1 : 0;
}
- (BOOL)tableView:(NSTableView *)of acceptDrop:(id<NSDraggingInfo>)info row:(NSInteger)row dropOperation:(NSUInteger)how
{
    (void)how;
    [rows insertObject:[[info draggingPasteboard] stringForType:NSPasteboardTypeString] atIndex:(NSUInteger)row];
    [of reloadData];
    drops++;
    return YES;
}
- (void)applicationDidFinishLaunching:(NSNotification *)note
{
    (void)note;
    NSView *all = [window contentView];
    Drags *upper = [[Drags alloc] initWithFrame:NSMakeRect(0, 60, 240, 100)];
    [upper registerForDraggedTypes:@[NSPasteboardTypeString, NSPasteboardTypeFileURL]];
    [all addSubview:upper];
    words = [[NSTextView alloc] initWithFrame:NSMakeRect(0, 0, 120, 60)];
    [all addSubview:words];
    rows = [[NSMutableArray alloc] init];
    [rows addObject:@"kar"];
    [rows addObject:@"orman"];
    table = [[NSTableView alloc] initWithFrame:NSMakeRect(120, 0, 120, 60)];
    NSTableColumn *column = [[NSTableColumn alloc] initWithIdentifier:@"rows"];
    [table addTableColumn:column];
    [table setDataSource:(id)self];
    [table registerForDraggedTypes:@[NSPasteboardTypeString]];
    [table setDraggingSourceOperationMask:1 forLocal:NO];
    [all addSubview:table];
    [table reloadData];
    [window makeKeyAndOrderFront:nil];
}
- (void)windowWillClose:(NSNotification *)note
{
    (void)note;
    say("words", [words string]);
    say("rows", [rows componentsJoinedByString:@","]);
    fclose(said);
    exit(wrong ? 1 : END);
}
@end

int main(void)
{
    @autoreleasepool {
        said = fopen("/home/got", "w");
        if (!said) return 2;
        NSApplication *app = [NSApplication sharedApplication];
        [app setActivationPolicy:0];
        Desk *desk = [[Desk alloc] init];
        desk->window = [[NSWindow alloc] initWithContentRect:NSMakeRect(100, 100, 240, 160) styleMask:15 backing:2 defer:NO];
        [desk->window setTitle:@"Mac drags"];
        [desk->window setDelegate:desk];
        [app setDelegate:desk];
        [app run];
    }
    return 1;
}
