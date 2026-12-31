/* What the test programs in Objective-C use of Foundation, with the names and
 * numbers it is published with. Written for WolfOS: nothing of Apple's is here. */
#ifndef WOLFOS_TEST_FOUNDATION_H
#define WOLFOS_TEST_FOUNDATION_H
#include "mac.h"

/* On Intel it was never a true `bool`. */
typedef signed char BOOL;
#define YES __objc_yes
#define NO __objc_no
#define nil ((id)0)
typedef long NSInteger;
typedef unsigned long NSUInteger;
typedef double CGFloat, NSTimeInterval;
typedef unsigned short unichar;
typedef struct { NSUInteger location, length; } NSRange;
typedef struct CGPoint { CGFloat x, y; } CGPoint;
typedef struct CGSize { CGFloat width, height; } CGSize;
typedef struct CGRect { CGPoint origin; CGSize size; } CGRect;
typedef CGPoint NSPoint;
typedef CGSize NSSize;
typedef CGRect NSRect;
enum { NSNotFound = 0x7fffffffffffffff };
static inline NSRange NSMakeRange(NSUInteger at, NSUInteger count) { NSRange r = {at, count}; return r; }
static inline NSRect NSMakeRect(CGFloat x, CGFloat y, CGFloat w, CGFloat h) { NSRect r = {{x, y}, {w, h}}; return r; }

@class NSString, NSDictionary, NSArray, NSError, NSDate, NSMethodSignature, NSInvocation;
typedef struct _NSZone NSZone;
typedef struct { unsigned long state; id __unsafe_unretained *itemsPtr; unsigned long *mutationsPtr, extra[5]; } NSFastEnumerationState;

@protocol NSObject
- (Class)class;
- (BOOL)isEqual:(id)other;
- (NSUInteger)hash;
- (BOOL)isKindOfClass:(Class)c;
- (BOOL)respondsToSelector:(SEL)s;
- (BOOL)conformsToProtocol:(Protocol *)p;
- (NSString *)description;
#if !__has_feature(objc_arc)
- (id)retain;
- (oneway void)release;
- (id)autorelease;
- (NSUInteger)retainCount;
#endif
@end
@protocol NSCopying
- (id)copyWithZone:(NSZone *)zone;
@end
__attribute__((objc_root_class)) @interface NSObject <NSObject> { Class isa; }
+ (instancetype)alloc;
+ (instancetype)new;
+ (Class)class;
+ (void)load;
+ (void)initialize;
- (instancetype)init;
- (void)dealloc;
- (id)copy;
- (id)mutableCopy;
- (id)forwardingTargetForSelector:(SEL)s;
- (id)performSelector:(SEL)s withObject:(id)o;
- (void)performSelector:(SEL)s withObject:(id)o afterDelay:(NSTimeInterval)t;
- (void)performSelectorOnMainThread:(SEL)s withObject:(id)o waitUntilDone:(BOOL)w;
- (id)valueForKey:(NSString *)key;
- (id)valueForKeyPath:(NSString *)key;
- (void)setValue:(id)value forKey:(NSString *)key;
- (void)addObserver:(id)o forKeyPath:(NSString *)p options:(NSUInteger)n context:(void *)c;
- (void)removeObserver:(id)o forKeyPath:(NSString *)p;
- (void)observeValueForKeyPath:(NSString *)p ofObject:(id)o change:(NSDictionary *)d context:(void *)c;
@end
@interface NSString : NSObject <NSCopying>
+ (instancetype)stringWithFormat:(NSString *)form, ... __attribute__((format(__NSString__, 1, 2)));
+ (instancetype)stringWithUTF8String:(const char *)text;
- (const char *)UTF8String;
- (NSUInteger)length;
- (unichar)characterAtIndex:(NSUInteger)at;
- (BOOL)isEqualToString:(NSString *)other;
- (BOOL)hasPrefix:(NSString *)other;
- (NSRange)rangeOfString:(NSString *)other;
- (NSString *)substringWithRange:(NSRange)range;
- (NSString *)uppercaseString;
- (NSString *)stringByAppendingString:(NSString *)other;
- (NSString *)stringByAppendingPathComponent:(NSString *)other;
- (NSString *)lastPathComponent;
+ (instancetype)stringWithContentsOfFile:(NSString *)path encoding:(NSUInteger)how error:(NSError **)error;
- (NSString *)stringByReplacingOccurrencesOfString:(NSString *)a withString:(NSString *)b;
- (NSArray *)componentsSeparatedByString:(NSString *)other;
- (NSInteger)integerValue;
- (double)doubleValue;
@end
@interface NSConstantString : NSString
@end
@interface NSMutableString : NSString
- (void)appendString:(NSString *)other;
- (void)appendFormat:(NSString *)form, ...;
@end
@interface NSData : NSObject
- (NSUInteger)length;
- (const void *)bytes;
@end
@interface NSNumber : NSObject <NSCopying>
+ (NSNumber *)numberWithInt:(int)n;
+ (NSNumber *)numberWithLong:(long)n;
+ (NSNumber *)numberWithDouble:(double)n;
+ (NSNumber *)numberWithBool:(BOOL)n;
- (int)intValue;
- (double)doubleValue;
- (BOOL)boolValue;
@end
@interface NSValue : NSObject
+ (NSValue *)valueWithRect:(NSRect)r;
- (NSRect)rectValue;
@end
@interface NSIndexSet : NSObject
+ (instancetype)indexSetWithIndexesInRange:(NSRange)range;
- (instancetype)initWithIndexSet:(NSIndexSet *)other;
- (NSUInteger)count;
- (NSUInteger)firstIndex;
- (NSUInteger)lastIndex;
- (NSUInteger)indexGreaterThanOrEqualToIndex:(NSUInteger)at;
- (NSUInteger)indexLessThanIndex:(NSUInteger)at;
@end
@interface NSMutableIndexSet : NSIndexSet
- (void)addIndex:(NSUInteger)at;
- (void)addIndexes:(NSIndexSet *)other;
- (void)removeIndexesInRange:(NSRange)range;
@end
@interface NSArray : NSObject
+ (instancetype)arrayWithObjects:(const id __unsafe_unretained [])all count:(NSUInteger)count;
- (NSUInteger)count;
- (id)objectAtIndexedSubscript:(NSUInteger)at;
- (id)objectAtIndex:(NSUInteger)at;
- (NSString *)componentsJoinedByString:(NSString *)between;
- (NSUInteger)countByEnumeratingWithState:(NSFastEnumerationState *)s objects:(id __unsafe_unretained [])o count:(NSUInteger)n;
- (NSArray *)sortedArrayUsingComparator:(NSInteger (^)(id a, id b))how;
- (void)enumerateObjectsUsingBlock:(void (^)(id one, NSUInteger at, BOOL *stop))what;
@end
@interface NSMutableArray : NSArray
- (void)addObject:(id)o;
- (void)removeObjectAtIndex:(NSUInteger)at;
- (void)insertObject:(id)o atIndex:(NSUInteger)at;
@end
@interface NSDictionary : NSObject
+ (instancetype)dictionaryWithObjects:(const id __unsafe_unretained [])v forKeys:(const id __unsafe_unretained [])k count:(NSUInteger)count;
- (NSUInteger)count;
- (id)objectForKeyedSubscript:(id)key;
- (NSUInteger)countByEnumeratingWithState:(NSFastEnumerationState *)s objects:(id __unsafe_unretained [])o count:(NSUInteger)n;
@end
@interface NSMutableDictionary : NSDictionary
- (void)setObject:(id)o forKeyedSubscript:(id)key;
@end
@interface NSDictionary (Files)
+ (instancetype)dictionaryWithContentsOfFile:(NSString *)path;
- (BOOL)writeToFile:(NSString *)path atomically:(BOOL)whole;
- (BOOL)isEqualToDictionary:(NSDictionary *)other;
@end
@interface NSBundle : NSObject
+ (NSBundle *)mainBundle;
+ (NSBundle *)bundleWithPath:(NSString *)path;
+ (NSBundle *)bundleWithIdentifier:(NSString *)name;
+ (NSBundle *)bundleForClass:(Class)one;
+ (NSArray *)allBundles;
+ (NSArray *)allFrameworks;
- (BOOL)load;
- (BOOL)isLoaded;
- (Class)principalClass;
- (Class)classNamed:(NSString *)name;
- (NSString *)builtInPlugInsPath;
- (NSString *)bundlePath;
- (NSString *)resourcePath;
- (NSString *)executablePath;
- (NSString *)bundleIdentifier;
- (NSDictionary *)infoDictionary;
- (id)objectForInfoDictionaryKey:(NSString *)key;
- (NSString *)pathForResource:(NSString *)name ofType:(NSString *)kind;
- (NSString *)pathForResource:(NSString *)name ofType:(NSString *)kind inDirectory:(NSString *)within;
- (NSString *)localizedStringForKey:(NSString *)key value:(NSString *)value table:(NSString *)table;
@end
@interface NSPropertyListSerialization : NSObject
+ (NSData *)dataWithPropertyList:(id)list format:(NSUInteger)format options:(NSUInteger)o error:(NSError **)error;
+ (id)propertyListWithData:(NSData *)data options:(NSUInteger)o format:(NSUInteger *)format error:(NSError **)error;
+ (BOOL)propertyList:(id)list isValidForFormat:(NSUInteger)format;
@end
@interface NSUserDefaults : NSObject
+ (NSUserDefaults *)standardUserDefaults;
- (void)registerDefaults:(NSDictionary *)all;
- (id)objectForKey:(NSString *)key;
- (NSString *)stringForKey:(NSString *)key;
- (NSInteger)integerForKey:(NSString *)key;
- (void)setInteger:(NSInteger)n forKey:(NSString *)key;
- (void)setObject:(id)o forKey:(NSString *)key;
- (BOOL)synchronize;
@end
@interface NSFileManager : NSObject
+ (NSFileManager *)defaultManager;
- (NSDictionary *)attributesOfFileSystemForPath:(NSString *)path error:(id *)error;
- (NSDictionary *)attributesOfItemAtPath:(NSString *)path error:(id *)error;
@end
extern NSString *const NSFileSize, *const NSFileType, *const NSFileTypeDirectory, *const NSFileSystemSize, *const NSFileSystemFreeSize;
@interface NSException : NSObject
+ (NSException *)exceptionWithName:(NSString *)name reason:(NSString *)why userInfo:(NSDictionary *)more;
+ (void)raise:(NSString *)name format:(NSString *)form, ...;
- (NSString *)name;
- (NSString *)reason;
@end
@interface NSDate : NSObject
+ (instancetype)date;
+ (instancetype)dateWithTimeIntervalSince1970:(NSTimeInterval)t;
+ (instancetype)dateWithTimeIntervalSinceNow:(NSTimeInterval)t;
- (NSTimeInterval)timeIntervalSinceDate:(NSDate *)other;
@end
@interface NSDateFormatter : NSObject
- (void)setDateFormat:(NSString *)form;
- (NSString *)stringFromDate:(NSDate *)date;
@end
@interface NSNotification : NSObject
- (NSString *)name;
- (id)object;
@end
@interface NSNotificationCenter : NSObject
+ (NSNotificationCenter *)defaultCenter;
- (void)addObserver:(id)o selector:(SEL)s name:(NSString *)n object:(id)about;
- (void)removeObserver:(id)o;
- (void)postNotificationName:(NSString *)n object:(id)about;
@end
@interface NSTimer : NSObject
+ (NSTimer *)scheduledTimerWithTimeInterval:(NSTimeInterval)t target:(id)o selector:(SEL)s userInfo:(id)i repeats:(BOOL)r;
- (void)invalidate;
- (id)userInfo;
@end
@interface NSRunLoop : NSObject
+ (NSRunLoop *)currentRunLoop;
- (void)runUntilDate:(NSDate *)date;
@end
@interface NSAttributedString : NSObject
- (instancetype)initWithString:(NSString *)text;
- (NSString *)string;
- (NSUInteger)length;
- (id)attribute:(NSString *)name atIndex:(NSUInteger)at effectiveRange:(NSRange *)range;
@end
@interface NSMutableAttributedString : NSAttributedString
- (void)addAttribute:(NSString *)name value:(id)value range:(NSRange)range;
- (void)replaceCharactersInRange:(NSRange)range withString:(NSString *)text;
@end

@interface NSCoder : NSObject
- (void)encodeObject:(id)o forKey:(NSString *)key;
- (void)encodeInt:(int)n forKey:(NSString *)key;
- (void)encodeInteger:(NSInteger)n forKey:(NSString *)key;
- (void)encodeDouble:(double)n forKey:(NSString *)key;
- (void)encodeBool:(BOOL)n forKey:(NSString *)key;
- (void)encodeRect:(NSRect)r forKey:(NSString *)key;
- (void)encodeBytes:(const uint8_t *)bytes length:(NSUInteger)count forKey:(NSString *)key;
- (id)decodeObjectForKey:(NSString *)key;
- (id)decodeObjectOfClass:(Class)one forKey:(NSString *)key;
- (int)decodeIntForKey:(NSString *)key;
- (NSInteger)decodeIntegerForKey:(NSString *)key;
- (double)decodeDoubleForKey:(NSString *)key;
- (BOOL)decodeBoolForKey:(NSString *)key;
- (NSRect)decodeRectForKey:(NSString *)key;
- (const uint8_t *)decodeBytesForKey:(NSString *)key returnedLength:(NSUInteger *)count;
- (BOOL)containsValueForKey:(NSString *)key;
@end
@protocol NSCoding
- (instancetype)initWithCoder:(NSCoder *)coder;
- (void)encodeWithCoder:(NSCoder *)coder;
@end
@interface NSKeyedArchiver : NSCoder
+ (NSData *)archivedDataWithRootObject:(id)o;
+ (NSData *)archivedDataWithRootObject:(id)o requiringSecureCoding:(BOOL)is error:(NSError **)error;
+ (BOOL)archiveRootObject:(id)o toFile:(NSString *)path;
@end
@interface NSKeyedUnarchiver : NSCoder
+ (id)unarchiveObjectWithData:(NSData *)data;
+ (id)unarchiveObjectWithFile:(NSString *)path;
+ (id)unarchivedObjectOfClass:(Class)one fromData:(NSData *)data error:(NSError **)error;
@end

/* The runtime and what is done by others */
Class objc_getClass(const char *), object_getClass(id), class_getSuperclass(Class), objc_allocateClassPair(Class, const char *, size_t);
void objc_registerClassPair(Class);
typedef void (*IMP)(void);
BOOL class_addMethod(Class, SEL, IMP, const char *);
SEL sel_registerName(const char *);
const char *sel_getName(SEL), *class_getName(Class);
typedef struct queue *dispatch_queue_t;
typedef struct group *dispatch_group_t;
extern struct queue _dispatch_main_q;
void dispatch_async(dispatch_queue_t, void (^)(void)), dispatch_sync(dispatch_queue_t, void (^)(void));
dispatch_queue_t dispatch_get_global_queue(long, unsigned long), dispatch_queue_create(const char *, void *);
dispatch_group_t dispatch_group_create(void);
void dispatch_group_async(dispatch_group_t, dispatch_queue_t, void (^)(void)), dispatch_release(void *);
long dispatch_group_wait(dispatch_group_t, uint64_t);
#endif
