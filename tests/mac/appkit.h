/* What the test program with windows uses of AppKit, with the names and numbers it
 * is published with. Written for WolfOS: nothing of Apple's is here. */
#ifndef WOLFOS_TEST_APPKIT_H
#define WOLFOS_TEST_APPKIT_H
#include "foundation.h"

@class NSWindow, NSView, NSMenu, NSTableView, NSTableColumn, NSTextField;
extern id NSApp;
extern NSString *const NSCalibratedRGBColorSpace, *const NSTableViewSelectionDidChangeNotification;
void NSRectFill(NSRect r);

@interface NSIndexSet : NSObject
+ (instancetype)indexSetWithIndex:(NSUInteger)at;
+ (instancetype)indexSetWithIndexesInRange:(NSRange)range;
- (NSUInteger)count;
- (NSUInteger)firstIndex;
- (NSUInteger)lastIndex;
- (BOOL)containsIndex:(NSUInteger)at;
@end
@interface NSMutableIndexSet : NSIndexSet
- (void)addIndex:(NSUInteger)at;
- (void)removeIndex:(NSUInteger)at;
@end
@interface NSColor : NSObject
+ (NSColor *)colorWithCalibratedRed:(CGFloat)r green:(CGFloat)g blue:(CGFloat)b alpha:(CGFloat)a;
- (CGFloat)redComponent;
- (CGFloat)blueComponent;
- (CGFloat)alphaComponent;
- (void)set;
@end
@interface NSBitmapImageRep : NSObject
- (instancetype)initWithBitmapDataPlanes:(unsigned char **)planes pixelsWide:(NSInteger)w pixelsHigh:(NSInteger)h bitsPerSample:(NSInteger)b samplesPerPixel:(NSInteger)s
    hasAlpha:(BOOL)alpha isPlanar:(BOOL)planar colorSpaceName:(NSString *)name bytesPerRow:(NSInteger)row bitsPerPixel:(NSInteger)pixel;
- (unsigned char *)bitmapData;
- (NSInteger)bytesPerRow;
- (NSColor *)colorAtX:(NSInteger)x y:(NSInteger)y;
@end
@interface NSImage : NSObject
- (instancetype)initWithSize:(NSSize)size;
- (NSSize)size;
- (void)addRepresentation:(NSBitmapImageRep *)rep;
- (void)drawInRect:(NSRect)r;
@end

@interface NSEvent : NSObject
- (NSPoint)locationInWindow;
- (NSString *)characters;
+ (NSEvent *)otherEventWithType:(NSUInteger)type location:(NSPoint)at modifierFlags:(NSUInteger)flags timestamp:(NSTimeInterval)time windowNumber:(NSInteger)window
    context:(id)context subtype:(short)subtype data1:(NSInteger)a data2:(NSInteger)b;
@end
@interface NSResponder : NSObject
- (void)mouseDown:(NSEvent *)event;
@end
@interface NSView : NSResponder
- (instancetype)initWithFrame:(NSRect)frame;
- (NSRect)frame;
- (NSRect)bounds;
- (void)setFrame:(NSRect)frame;
- (NSView *)superview;
- (NSWindow *)window;
- (void)addSubview:(NSView *)view;
- (void)removeFromSuperview;
- (void)drawRect:(NSRect)part;
- (void)setNeedsDisplay:(BOOL)on;
- (NSPoint)convertPoint:(NSPoint)p fromView:(NSView *)view;
- (void)setIdentifier:(NSString *)name;
- (void)setTranslatesAutoresizingMaskIntoConstraints:(BOOL)on;
- (void)addConstraint:(id)one;
@end
@interface NSLayoutConstraint : NSObject
+ (instancetype)constraintWithItem:(id)a attribute:(NSInteger)x relatedBy:(NSInteger)is toItem:(id)b attribute:(NSInteger)y multiplier:(CGFloat)by constant:(CGFloat)plus;
@end
enum { NSLayoutAttributeLeft = 1, NSLayoutAttributeRight, NSLayoutAttributeTop, NSLayoutAttributeBottom, NSLayoutAttributeWidth = 7, NSLayoutAttributeHeight };

@interface NSControl : NSView
- (void)setTarget:(id)target;
- (void)setAction:(SEL)action;
- (void)setEnabled:(BOOL)on;
- (NSString *)stringValue;
- (void)setStringValue:(NSString *)text;
- (double)doubleValue;
- (void)setDoubleValue:(double)n;
- (void)performClick:(id)from;
@end
@interface NSButton : NSControl
- (void)setTitle:(NSString *)title;
- (void)setButtonType:(NSUInteger)kind;
- (NSInteger)state;
@end
@interface NSTextField : NSControl
- (void)setEditable:(BOOL)on;
@end
@interface NSSlider : NSControl
- (void)setMaxValue:(double)n;
@end
@interface NSPopUpButton : NSButton
- (instancetype)initWithFrame:(NSRect)frame pullsDown:(BOOL)pulls;
- (void)addItemWithTitle:(NSString *)title;
- (void)selectItemAtIndex:(NSInteger)at;
- (NSString *)titleOfSelectedItem;
@end
@interface NSScrollView : NSView
- (void)setDocumentView:(NSView *)view;
- (void)setHasVerticalScroller:(BOOL)on;
@end
@interface NSTableColumn : NSObject
- (instancetype)initWithIdentifier:(NSString *)name;
- (NSString *)identifier;
- (void)setTitle:(NSString *)title;
- (void)setWidth:(CGFloat)width;
- (CGFloat)width;
@end
@interface NSTableCellView : NSView
- (void)setTextField:(NSTextField *)field;
- (NSTextField *)textField;
@end
@interface NSTableView : NSControl
- (void)addTableColumn:(NSTableColumn *)column;
- (void)setDataSource:(id)source;
- (void)setDelegate:(id)delegate;
- (void)setAllowsMultipleSelection:(BOOL)on;
- (NSInteger)numberOfRows;
- (void)reloadData;
- (void)insertRowsAtIndexes:(NSIndexSet *)which withAnimation:(NSUInteger)how;
- (void)removeRowsAtIndexes:(NSIndexSet *)which withAnimation:(NSUInteger)how;
- (void)selectRowIndexes:(NSIndexSet *)which byExtendingSelection:(BOOL)more;
- (NSIndexSet *)selectedRowIndexes;
- (NSInteger)selectedRow;
- (NSInteger)rowForView:(NSView *)view;
- (NSInteger)columnForView:(NSView *)view;
- (NSRect)rectOfRow:(NSInteger)n;
- (void)scrollRowToVisible:(NSInteger)n;
- (id)viewAtColumn:(NSInteger)column row:(NSInteger)row makeIfNecessary:(BOOL)makes;
- (id)makeViewWithIdentifier:(NSString *)name owner:(id)owner;
@end

@interface NSMenuItem : NSObject
- (instancetype)initWithTitle:(NSString *)title action:(SEL)action keyEquivalent:(NSString *)key;
- (void)setTarget:(id)target;
- (void)setSubmenu:(NSMenu *)menu;
@end
@interface NSMenu : NSObject
- (instancetype)initWithTitle:(NSString *)title;
- (void)addItem:(NSMenuItem *)item;
@end
@interface NSWindow : NSResponder
- (instancetype)initWithContentRect:(NSRect)r styleMask:(NSUInteger)style backing:(NSUInteger)how defer:(BOOL)later;
- (void)setTitle:(NSString *)title;
- (void)setDelegate:(id)delegate;
- (NSView *)contentView;
- (void)setReleasedWhenClosed:(BOOL)on;
- (void)makeKeyAndOrderFront:(id)from;
- (void)layoutIfNeeded;
- (void)displayIfNeeded;
- (BOOL)makeFirstResponder:(NSResponder *)one;
- (void)close;
@end
@interface NSApplication : NSResponder
+ (NSApplication *)sharedApplication;
- (void)setMainMenu:(NSMenu *)menu;
- (void)run;
- (void)stop:(id)from;
- (void)postEvent:(NSEvent *)event atStart:(BOOL)first;
@end
#endif
