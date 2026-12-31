/* What the test programs use of AppKit and CoreGraphics, with the names and
 * numbers they are published with. Written for WolfOS: nothing of Apple's is
 * here. */
#ifndef WOLFOS_TEST_APPKIT_H
#define WOLFOS_TEST_APPKIT_H
#include "foundation.h"

@class NSWindow, NSMenu, NSEvent, NSView, NSText, NSTableView, NSTableColumn, NSFont;

typedef struct CGContext *CGContextRef;
typedef struct CGPath *CGPathRef;
typedef struct CGColorSpace *CGColorSpaceRef;
typedef struct CGGradient *CGGradientRef;
void CGContextSetRGBFillColor(CGContextRef, CGFloat, CGFloat, CGFloat, CGFloat), CGContextFillRect(CGContextRef, CGRect);
void CGContextSaveGState(CGContextRef), CGContextRestoreGState(CGContextRef), CGContextTranslateCTM(CGContextRef, CGFloat, CGFloat), CGContextRotateCTM(CGContextRef, CGFloat);
void CGContextBeginPath(CGContextRef), CGContextMoveToPoint(CGContextRef, CGFloat, CGFloat), CGContextAddLineToPoint(CGContextRef, CGFloat, CGFloat), CGContextClosePath(CGContextRef);
void CGContextAddEllipseInRect(CGContextRef, CGRect), CGContextFillPath(CGContextRef), CGContextClip(CGContextRef), CGContextStrokePath(CGContextRef);
CGColorSpaceRef CGColorSpaceCreateDeviceRGB(void);
void CGColorSpaceRelease(CGColorSpaceRef), CGGradientRelease(CGGradientRef);
CGGradientRef CGGradientCreateWithColorComponents(CGColorSpaceRef, const CGFloat *, const CGFloat *, size_t);
void CGContextDrawLinearGradient(CGContextRef, CGGradientRef, CGPoint, CGPoint, uint32_t);

@interface NSGraphicsContext : NSObject
+ (NSGraphicsContext *)currentContext;
- (CGContextRef)CGContext;
@end
@interface NSColor : NSObject
+ (NSColor *)colorWithSRGBRed:(CGFloat)r green:(CGFloat)g blue:(CGFloat)b alpha:(CGFloat)a;
+ (NSColor *)redColor;
- (void)set;
@end
@interface NSFont : NSObject
+ (NSFont *)systemFontOfSize:(CGFloat)size;
+ (NSFont *)boldSystemFontOfSize:(CGFloat)size;
- (CGFloat)pointSize;
- (NSString *)familyName;
@end
@interface NSEvent : NSObject
- (NSPoint)locationInWindow;
- (NSUInteger)modifierFlags;
- (NSString *)characters;
- (NSInteger)clickCount;
- (CGFloat)scrollingDeltaY;
@end

@interface NSMenuItem : NSObject
- (instancetype)initWithTitle:(NSString *)title action:(SEL)what keyEquivalent:(NSString *)key;
+ (NSMenuItem *)separatorItem;
- (void)setSubmenu:(NSMenu *)menu;
- (void)setTarget:(id)who;
- (void)setState:(NSInteger)state;
- (NSInteger)state;
- (SEL)action;
@end
@interface NSMenu : NSObject
- (instancetype)initWithTitle:(NSString *)title;
- (void)addItem:(NSMenuItem *)item;
- (NSMenuItem *)addItemWithTitle:(NSString *)title action:(SEL)what keyEquivalent:(NSString *)key;
@end

@interface NSResponder : NSObject
- (void)mouseDown:(NSEvent *)event;
- (void)keyDown:(NSEvent *)event;
@end
@interface NSLayoutAnchor : NSObject
- (NSString *)name;
- (id)constraintEqualToAnchor:(NSLayoutAnchor *)other;
- (id)constraintEqualToAnchor:(NSLayoutAnchor *)other constant:(CGFloat)more;
- (id)constraintLessThanOrEqualToAnchor:(NSLayoutAnchor *)other constant:(CGFloat)more;
@end
@interface NSLayoutDimension : NSLayoutAnchor
- (id)constraintEqualToConstant:(CGFloat)length;
- (id)constraintGreaterThanOrEqualToConstant:(CGFloat)length;
- (id)constraintEqualToAnchor:(NSLayoutAnchor *)other multiplier:(CGFloat)times constant:(CGFloat)more;
@end
@interface NSView : NSResponder
- (NSLayoutAnchor *)leadingAnchor;
- (NSLayoutAnchor *)trailingAnchor;
- (NSLayoutAnchor *)topAnchor;
- (NSLayoutAnchor *)centerYAnchor;
- (NSLayoutDimension *)widthAnchor;
- (NSLayoutDimension *)heightAnchor;
- (instancetype)initWithFrame:(NSRect)frame;
- (NSRect)frame;
- (NSRect)bounds;
- (void)setFrame:(NSRect)frame;
- (void)addSubview:(NSView *)view;
- (NSWindow *)window;
- (void)setNeedsDisplay:(BOOL)is;
- (void)drawRect:(NSRect)part;
- (NSPoint)convertPoint:(NSPoint)at fromView:(NSView *)view;
- (void)setAutoresizingMask:(NSUInteger)mask;
- (void)setTranslatesAutoresizingMaskIntoConstraints:(BOOL)is;
- (void)addConstraint:(id)rule;
- (void)layoutSubtreeIfNeeded;
- (NSUInteger)autoresizingMask;
- (NSView *)hitTest:(NSPoint)at;
@end
@interface NSLayoutConstraint : NSObject
+ (NSArray *)constraintsWithVisualFormat:(NSString *)form options:(NSUInteger)how metrics:(NSDictionary *)numbers views:(NSDictionary *)views;
+ (void)activateConstraints:(NSArray *)all;
@end
@interface NSWindow : NSResponder
- (instancetype)initWithContentRect:(NSRect)place styleMask:(NSUInteger)style backing:(NSUInteger)kind defer:(BOOL)later;
- (void)setTitle:(NSString *)title;
- (NSString *)title;
- (NSView *)contentView;
- (void)setDelegate:(id)who;
- (void)makeKeyAndOrderFront:(id)from;
- (BOOL)makeFirstResponder:(id)who;
- (id)firstResponder;
- (void)close;
- (NSRect)frame;
- (BOOL)isVisible;
- (void)setContentSize:(NSSize)size;
- (void)setReleasedWhenClosed:(BOOL)is;
@end
@protocol NSWindowDelegate <NSObject>
@end
@protocol NSApplicationDelegate <NSObject>
@end
@interface NSApplication : NSResponder
+ (NSApplication *)sharedApplication;
- (void)setDelegate:(id)who;
- (void)setMainMenu:(NSMenu *)menu;
- (BOOL)setActivationPolicy:(NSInteger)policy;
- (void)activateIgnoringOtherApps:(BOOL)is;
- (void)run;
- (void)terminate:(id)from;
@end
extern NSApplication *NSApp;

@interface NSControl : NSView
- (void)setTarget:(id)who;
- (void)setAction:(SEL)what;
- (void)setStringValue:(NSString *)text;
- (NSString *)stringValue;
- (double)doubleValue;
- (void)setDoubleValue:(double)value;
- (void)setEnabled:(BOOL)is;
- (void)setFont:(NSFont *)font;
- (void)setContinuous:(BOOL)is;
@end
@interface NSTextField : NSControl
+ (NSTextField *)labelWithString:(NSString *)text;
- (void)setDelegate:(id)who;
- (void)setPlaceholderString:(NSString *)text;
@end
@interface NSButton : NSControl
+ (NSButton *)buttonWithTitle:(NSString *)title target:(id)who action:(SEL)what;
+ (NSButton *)checkboxWithTitle:(NSString *)title target:(id)who action:(SEL)what;
+ (NSButton *)radioButtonWithTitle:(NSString *)title target:(id)who action:(SEL)what;
- (NSInteger)state;
- (void)setState:(NSInteger)state;
- (void)setKeyEquivalent:(NSString *)key;
@end
@interface NSSlider : NSControl
- (void)setMinValue:(double)value;
- (void)setMaxValue:(double)value;
@end
@interface NSProgressIndicator : NSView
- (void)setIndeterminate:(BOOL)is;
- (void)setDoubleValue:(double)value;
- (double)doubleValue;
@end
@interface NSPopUpButton : NSButton
- (instancetype)initWithFrame:(NSRect)frame pullsDown:(BOOL)is;
- (void)addItemsWithTitles:(NSArray *)titles;
- (NSString *)titleOfSelectedItem;
@end
@interface NSScrollView : NSView
- (void)setDocumentView:(NSView *)view;
- (void)setHasVerticalScroller:(BOOL)is;
- (NSRect)documentVisibleRect;
@end
@interface NSText : NSView
- (NSString *)string;
- (void)setString:(NSString *)text;
- (NSRange)selectedRange;
@end
@interface NSTextView : NSText
@end
@interface NSTableColumn : NSObject
- (instancetype)initWithIdentifier:(NSString *)name;
- (NSString *)identifier;
- (void)setTitle:(NSString *)title;
- (void)setWidth:(CGFloat)width;
@end
@interface NSTableView : NSControl
- (void)addTableColumn:(NSTableColumn *)column;
- (void)setDataSource:(id)who;
- (void)setDelegate:(id)who;
- (void)reloadData;
- (NSInteger)selectedRow;
@end
@interface NSTabViewItem : NSObject
- (instancetype)initWithIdentifier:(id)name;
- (void)setLabel:(NSString *)label;
- (void)setView:(NSView *)view;
- (NSView *)view;
@end
@interface NSTabView : NSView
- (void)addTabViewItem:(NSTabViewItem *)item;
- (NSTabViewItem *)selectedTabViewItem;
@end
@interface NSBox : NSView
- (void)setTitle:(NSString *)title;
- (NSView *)contentView;
@end
@interface NSAlert : NSObject
- (void)setMessageText:(NSString *)text;
- (void)setInformativeText:(NSString *)text;
- (NSButton *)addButtonWithTitle:(NSString *)title;
- (NSInteger)runModal;
- (void)beginSheetModalForWindow:(NSWindow *)window completionHandler:(void (^)(NSInteger answer))then;
@end
@interface NSURL : NSObject
- (NSString *)path;
@end
@interface NSSavePanel : NSWindow
+ (NSSavePanel *)savePanel;
- (NSInteger)runModal;
- (NSURL *)URL;
- (void)setNameFieldStringValue:(NSString *)name;
@end
@interface NSOpenPanel : NSSavePanel
+ (NSOpenPanel *)openPanel;
- (NSArray *)URLs;
@end
/* What comes from files (ADR-0581) */
@interface NSObject (Files)
- (void)awakeFromNib;
- (void)bind:(NSString *)name toObject:(id)to withKeyPath:(NSString *)path options:(NSDictionary *)how;
- (void)unbind:(NSString *)name;
- (NSDictionary *)infoForBinding:(NSString *)name;
@end
@interface NSNib : NSObject
- (instancetype)initWithNibNamed:(NSString *)name bundle:(NSBundle *)bundle;
- (BOOL)instantiateWithOwner:(id)owner topLevelObjects:(NSArray **)all;
@end
@interface NSWindowController : NSResponder
- (instancetype)initWithWindow:(NSWindow *)window;
- (instancetype)initWithWindowNibName:(NSString *)name;
- (NSWindow *)window;
- (BOOL)isWindowLoaded;
- (void)windowDidLoad;
- (void)showWindow:(id)from;
- (void)close;
@end
@interface NSViewController : NSResponder
- (instancetype)initWithNibName:(NSString *)name bundle:(NSBundle *)bundle;
- (NSView *)view;
- (void)viewDidLoad;
@end
@interface NSSegmentedControl : NSControl
- (NSInteger)segmentCount;
- (NSInteger)selectedSegment;
- (void)setSelectedSegment:(NSInteger)at;
- (NSString *)labelForSegment:(NSInteger)at;
- (NSInteger)tagForSegment:(NSInteger)at;
- (CGFloat)widthForSegment:(NSInteger)at;
@end
@interface NSUserDefaultsController : NSObject
+ (NSUserDefaultsController *)sharedUserDefaultsController;
- (id)values;
@end
@interface NSValueTransformer : NSObject
+ (NSValueTransformer *)valueTransformerForName:(NSString *)name;
+ (void)setValueTransformer:(NSValueTransformer *)one forName:(NSString *)name;
- (id)transformedValue:(id)value;
@end
int NSApplicationMain(int, const char *const *);
#endif
