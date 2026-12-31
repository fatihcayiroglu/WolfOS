/* What `paper` uses besides (ADR-0582), with the names and numbers it is published
 * with. Written for WolfOS: nothing of Apple's is here. */
#include "../appkit.h"

@interface NSObject (Messages)
+ (NSMethodSignature *)instanceMethodSignatureForSelector:(SEL)s;
- (NSMethodSignature *)methodSignatureForSelector:(SEL)s;
- (void)forwardInvocation:(NSInvocation *)call;
- (void)doesNotRecognizeSelector:(SEL)s;
@end
@interface NSMethodSignature : NSObject
+ (NSMethodSignature *)signatureWithObjCTypes:(const char *)types;
- (NSUInteger)numberOfArguments;
- (const char *)getArgumentTypeAtIndex:(NSUInteger)at;
- (const char *)methodReturnType;
- (NSUInteger)methodReturnLength;
@end
@interface NSInvocation : NSObject
+ (NSInvocation *)invocationWithMethodSignature:(NSMethodSignature *)how;
- (NSMethodSignature *)methodSignature;
- (void)retainArguments;
- (id)target;
- (void)setTarget:(id)who;
- (SEL)selector;
- (void)setSelector:(SEL)s;
- (void)getReturnValue:(void *)to;
- (void)setReturnValue:(void *)from;
- (void)getArgument:(void *)to atIndex:(NSInteger)at;
- (void)setArgument:(void *)from atIndex:(NSInteger)at;
- (void)invoke;
- (void)invokeWithTarget:(id)who;
@end
__attribute__((objc_root_class)) @interface NSProxy <NSObject> { Class isa; }
+ (id)alloc;
- (void)forwardInvocation:(NSInvocation *)call;
- (NSMethodSignature *)methodSignatureForSelector:(SEL)s;
- (void)dealloc;
@end

@interface NSUndoManager : NSObject
- (void)beginUndoGrouping;
- (void)endUndoGrouping;
- (NSInteger)groupingLevel;
- (void)setGroupsByEvent:(BOOL)is;
- (void)setLevelsOfUndo:(NSUInteger)most;
- (void)undo;
- (void)redo;
- (BOOL)canUndo;
- (BOOL)canRedo;
- (BOOL)isUndoing;
- (void)removeAllActions;
- (void)registerUndoWithTarget:(id)who selector:(SEL)s object:(id)o;
- (void)registerUndoWithTarget:(id)who handler:(void (^)(id who))what;
- (id)prepareWithInvocationTarget:(id)who;
- (void)setActionName:(NSString *)name;
- (NSString *)undoMenuItemTitle;
- (NSString *)redoMenuItemTitle;
@end
@interface NSOperation : NSObject
- (void)main;
- (void)start;
- (void)cancel;
- (BOOL)isCancelled;
- (BOOL)isFinished;
- (void)addDependency:(NSOperation *)other;
- (void)setCompletionBlock:(void (^)(void))what;
- (void)waitUntilFinished;
@end
@interface NSBlockOperation : NSOperation
+ (instancetype)blockOperationWithBlock:(void (^)(void))what;
@end
@interface NSInvocationOperation : NSOperation
- (instancetype)initWithTarget:(id)who selector:(SEL)s object:(id)o;
- (id)result;
@end
@interface NSOperationQueue : NSObject
+ (NSOperationQueue *)mainQueue;
- (void)addOperation:(NSOperation *)one;
- (void)addOperationWithBlock:(void (^)(void))what;
- (void)setMaxConcurrentOperationCount:(NSInteger)most;
- (void)waitUntilAllOperationsAreFinished;
- (NSUInteger)operationCount;
@end
@interface NSCharacterSet : NSObject
+ (instancetype)alphanumericCharacterSet;
+ (instancetype)characterSetWithRange:(NSRange)range;
+ (instancetype)characterSetWithCharactersInString:(NSString *)text;
- (BOOL)characterIsMember:(unichar)one;
- (BOOL)longCharacterIsMember:(uint32_t)one;
- (BOOL)isSupersetOfSet:(NSCharacterSet *)other;
- (NSCharacterSet *)invertedSet;
@end
@interface NSMutableCharacterSet : NSCharacterSet
- (void)addCharactersInRange:(NSRange)range;
- (void)addCharactersInString:(NSString *)text;
- (void)removeCharactersInString:(NSString *)text;
- (void)formUnionWithCharacterSet:(NSCharacterSet *)other;
- (void)formIntersectionWithCharacterSet:(NSCharacterSet *)other;
- (void)invert;
@end
@interface NSString (More)
- (NSRange)rangeOfCharacterFromSet:(NSCharacterSet *)set;
- (NSString *)precomposedStringWithCanonicalMapping;
- (NSString *)decomposedStringWithCanonicalMapping;
- (NSString *)precomposedStringWithCompatibilityMapping;
- (NSData *)dataUsingEncoding:(NSUInteger)how;
- (instancetype)initWithData:(NSData *)data encoding:(NSUInteger)how;
@end
@interface NSInputStream : NSObject
+ (instancetype)inputStreamWithData:(NSData *)data;
+ (instancetype)inputStreamWithFileAtPath:(NSString *)path;
- (void)open;
- (void)close;
- (NSUInteger)streamStatus;
- (NSInteger)read:(uint8_t *)to maxLength:(NSUInteger)most;
@end
@interface NSOutputStream : NSObject
+ (instancetype)outputStreamToFileAtPath:(NSString *)path append:(BOOL)adds;
- (void)open;
- (void)close;
- (NSInteger)write:(const uint8_t *)from maxLength:(NSUInteger)count;
@end
@interface NSUUID : NSObject
+ (instancetype)UUID;
- (instancetype)initWithUUIDString:(NSString *)text;
- (NSString *)UUIDString;
@end
@interface NSAssertionHandler : NSObject
+ (NSAssertionHandler *)currentHandler;
- (void)handleFailureInMethod:(SEL)s object:(id)o file:(NSString *)file lineNumber:(NSInteger)line description:(NSString *)form, ...;
@end
@interface NSError : NSObject
+ (instancetype)errorWithDomain:(NSString *)domain code:(NSInteger)code userInfo:(NSDictionary *)more;
- (NSString *)localizedDescription;
- (NSString *)localizedRecoverySuggestion;
- (NSInteger)code;
@end
extern NSString *const NSLocalizedDescriptionKey, *const NSLocalizedRecoverySuggestionErrorKey;

@interface NSURL (Files)
+ (NSURL *)fileURLWithPath:(NSString *)path;
@end
@interface NSResponder (Undo)
- (NSUndoManager *)undoManager;
@end
@interface NSTextView (Undo)
- (void)setAllowsUndo:(BOOL)is;
- (void)breakUndoCoalescing;
- (void)insertText:(id)text;
- (void)setDelegate:(id)who;
@end
@interface NSWindow (Documents)
- (BOOL)isDocumentEdited;
- (void)performClose:(id)from;
@end
@class NSDocument;
@interface NSWindowController (Documents)
- (NSDocument *)document;
- (instancetype)initWithWindowNibName:(NSString *)name owner:(id)owner;
@end
enum { NSChangeDone, NSChangeUndone, NSChangeCleared };
enum { NSSaveOperation, NSSaveAsOperation, NSSaveToOperation };
@interface NSDocument : NSObject
- (NSURL *)fileURL;
- (NSString *)fileType;
- (NSString *)displayName;
- (BOOL)readFromData:(NSData *)data ofType:(NSString *)kind error:(NSError **)error;
- (NSData *)dataOfType:(NSString *)kind error:(NSError **)error;
- (NSString *)windowNibName;
- (void)setWindow:(NSWindow *)window;
- (void)windowControllerDidLoadNib:(NSWindowController *)controller;
- (NSArray *)windowControllers;
- (BOOL)isDocumentEdited;
- (void)updateChangeCount:(NSUInteger)what;
- (NSUndoManager *)undoManager;
- (BOOL)saveToURL:(NSURL *)url ofType:(NSString *)kind forSaveOperation:(NSUInteger)how error:(NSError **)error;
- (void)saveToURL:(NSURL *)url ofType:(NSString *)kind forSaveOperation:(NSUInteger)how completionHandler:(void (^)(NSError *error))then;
- (void)saveDocumentWithDelegate:(id)who didSaveSelector:(SEL)s contextInfo:(void *)with;
- (void)canCloseDocumentWithDelegate:(id)who shouldCloseSelector:(SEL)s contextInfo:(void *)with;
- (BOOL)revertToContentsOfURL:(NSURL *)url ofType:(NSString *)kind error:(NSError **)error;
- (void)close;
@end
@interface NSDocumentController : NSObject
+ (instancetype)sharedDocumentController;
- (NSArray *)documents;
- (NSString *)defaultType;
- (NSString *)typeForContentsOfURL:(NSURL *)url error:(NSError **)error;
- (NSDocument *)documentForURL:(NSURL *)url;
- (id)openUntitledDocumentAndDisplay:(BOOL)shows error:(NSError **)error;
- (id)openDocumentWithContentsOfURL:(NSURL *)url display:(BOOL)shows error:(NSError **)error;
- (void)openDocumentWithContentsOfURL:(NSURL *)url display:(BOOL)shows completionHandler:(void (^)(NSDocument *document, BOOL was, NSError *error))then;
- (NSArray *)recentDocumentURLs;
- (void)clearRecentDocuments:(id)from;
- (BOOL)hasEditedDocuments;
@end

/* C */
typedef const void *CFTypeRef;
CFTypeRef CFUUIDCreate(CFTypeRef), CFUUIDCreateString(CFTypeRef, CFTypeRef), CFURLCreateFromFileSystemRepresentation(CFTypeRef, const uint8_t *, NSInteger, BOOL), CFURLCreateCopyDeletingLastPathComponent(CFTypeRef, CFTypeRef),
    CFURLCopyFileSystemPath(CFTypeRef, NSInteger), CFArrayCreateMutable(CFTypeRef, NSInteger, const void *), CFArrayGetValueAtIndex(CFTypeRef, NSInteger);
unsigned CFStringConvertNSStringEncodingToEncoding(NSUInteger);
NSUInteger CFStringConvertEncodingToNSStringEncoding(unsigned);
void CFRelease(CFTypeRef), CFArrayAppendValue(CFTypeRef, const void *);
NSInteger CFArrayGetCount(CFTypeRef);
int32_t OSAtomicAdd32Barrier(int32_t, volatile int32_t *);
_Bool OSAtomicCompareAndSwapPtrBarrier(void *, void *, void *volatile *), OSAtomicTestAndSet(uint32_t, volatile void *);
typedef struct { void *first; long more; } OSQueueHead __attribute__((aligned(16)));
void OSAtomicEnqueue(OSQueueHead *, void *, size_t), *OSAtomicDequeue(OSQueueHead *, size_t);
unsigned char *CC_SHA1(const void *, uint32_t, unsigned char *);
int CC_SHA256_Init(void *), CC_SHA256_Update(void *, const void *, uint32_t), CC_SHA256_Final(unsigned char *, void *);
long double floorl(long double), ceill(long double), fmaxl(long double, long double), fminl(long double, long double), ldexpl(long double, int), strtold(const char *, char **);
/* The runtime */
typedef struct objc_property *objc_property_t;
typedef struct { const char *name, *value; } objc_property_attribute_t;
struct objc_method_description { SEL name; char *types; };
objc_property_t class_getProperty(Class, const char *);
const char *property_getAttributes(objc_property_t);
objc_property_attribute_t *property_copyAttributeList(objc_property_t, unsigned *);
BOOL class_addProperty(Class, const char *, const objc_property_attribute_t *, unsigned), class_addProtocol(Class, Protocol *), class_conformsToProtocol(Class, Protocol *);
struct objc_method_description protocol_getMethodDescription(Protocol *, SEL, BOOL, BOOL);

/* Drawing, and what is on the clipboard */
typedef struct CGContext *CGContextRef;
CGContextRef CGBitmapContextCreate(void *, size_t, size_t, size_t, size_t, CFTypeRef, uint32_t);
void CGContextSetShadowWithColor(CGContextRef, NSSize, CGFloat, CFTypeRef), CGContextBeginTransparencyLayer(CGContextRef, CFTypeRef), CGContextEndTransparencyLayer(CGContextRef), CGContextSetAlpha(CGContextRef, CGFloat),
    CGContextSetRGBFillColor(CGContextRef, CGFloat, CGFloat, CGFloat, CGFloat), CGContextFillRect(CGContextRef, NSRect), CGContextFlush(CGContextRef), CGContextSaveGState(CGContextRef), CGContextRestoreGState(CGContextRef);
@interface NSShadow : NSObject
- (void)setShadowOffset:(NSSize)by;
- (void)setShadowBlurRadius:(CGFloat)far;
- (void)setShadowColor:(NSColor *)colour;
- (void)set;
@end
@interface NSGraphicsContext (Paper)
+ (NSGraphicsContext *)graphicsContextWithGraphicsPort:(void *)port flipped:(BOOL)is;
+ (void)setCurrentContext:(NSGraphicsContext *)context;
@end
@interface NSColor (Paper)
+ (NSColor *)blueColor;
+ (NSColor *)blackColor;
+ (NSColor *)whiteColor;
+ (NSColor *)colorWithCalibratedRed:(CGFloat)red green:(CGFloat)green blue:(CGFloat)blue alpha:(CGFloat)alpha;
@end
static inline NSSize NSMakeSize(CGFloat width, CGFloat height) { return (NSSize){width, height}; }
@interface NSGradient : NSObject
- (void)drawInRect:(NSRect)r angle:(CGFloat)angle;
- (instancetype)initWithColorsAndLocations:(NSColor *)first, ...;
@end
void NSRectFillListWithColors(const NSRect *, NSColor *const *, NSInteger);
@interface NSPasteboard : NSObject
+ (NSPasteboard *)generalPasteboard;
- (NSInteger)clearContents;
- (BOOL)setString:(NSString *)text forType:(NSString *)kind;
+ (NSPasteboard *)pasteboardWithName:(NSString *)name;
- (NSInteger)declareTypes:(NSArray *)kinds owner:(id)owner;
- (BOOL)setData:(NSData *)data forType:(NSString *)kind;
- (NSData *)dataForType:(NSString *)kind;
- (BOOL)setPropertyList:(id)value forType:(NSString *)kind;
- (id)propertyListForType:(NSString *)kind;
- (NSString *)stringForType:(NSString *)kind;
- (NSString *)availableTypeFromArray:(NSArray *)kinds;
- (NSArray *)types;
@end
extern NSString *const NSFindPboard, *const NSStringPboardType, *const NSFilenamesPboardType;
@interface NSObject (Order)
- (BOOL)isGreaterThan:(id)other;
- (BOOL)isLessThanOrEqualTo:(id)other;
@end
@interface NSMenuItem (Tag)
- (void)setTag:(NSInteger)tag;
@end
@interface NSTextView (Find)
- (void)performFindPanelAction:(id)from;
- (NSRange)selectedRange;
- (void)setSelectedRange:(NSRange)range;
@end
/* What a published program was found to rely on (ADR-0583). */
@interface NSObject (Habits)
+ (id)allocWithZone:(void *)zone;
- (BOOL)isEqualTo:(id)other;
- (BOOL)isNotEqualTo:(id)other;
@end
@interface NSFont (Habits)
- (NSCharacterSet *)coveredCharacterSet;
- (NSSize)advancementForGlyph:(unsigned)glyph;
- (void)set;
@end
typedef struct { CGFloat a, b, c, d, tx, ty; } CGAffineTransform;
CGAffineTransform CGContextGetTextMatrix(CGContextRef);
CFTypeRef CFMakeCollectable(CFTypeRef), CFDictionaryCreateMutable(CFTypeRef, NSInteger, const void *, const void *);
NSInteger CFGetRetainCount(CFTypeRef);
@interface NSSplitView : NSView
@end
@interface NSView (Habits)
- (void)viewWillDraw;
- (void)keyDown:(NSEvent *)event;
@end
@interface NSEvent (Habits)
+ (NSEvent *)keyEventWithType:(NSUInteger)kind location:(NSPoint)at modifierFlags:(NSUInteger)flags timestamp:(double)time windowNumber:(NSInteger)window context:(id)context
    characters:(NSString *)text charactersIgnoringModifiers:(NSString *)plain isARepeat:(BOOL)again keyCode:(unsigned short)code;
@end
@interface NSCell : NSObject
- (instancetype)initTextCell:(NSString *)text;
- (void)setBackgroundStyle:(NSInteger)style;
- (NSInteger)backgroundStyle;
- (NSRect)titleRectForBounds:(NSRect)r;
@end
@interface NSButtonCell : NSCell
@end
