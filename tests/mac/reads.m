/* What programs read: patterns, JSON, addresses, letters and numbers (ADR-0584). Ends with 62. */
#include "foundation.h"

#define MUST(what) do { if (!(what)) { printf("reads: line %d: %s (errno %d)\n", __LINE__, #what, errno); exit(__LINE__ & 0x7f ? __LINE__ & 0x7f : 1); } } while (0)
#define SAME(a, b) [(a) isEqual:(b)]
#define ALL(text) NSMakeRange(0, [(text) length])
#define IS(range, a, b) ({ NSRange here = (range); here.location == (NSUInteger)(a) && here.length == (NSUInteger)(b); })
#define NOWHERE 0x7fffffffffffffffUL
#define OWN(object) [(object) autorelease]
@interface NSArray (Here)
- (id)lastObject;
@end
@interface NSMutableArray (Here)
+ (id)array;
@end
@interface NSNumber (Here)
- (unsigned long long)unsignedLongLongValue;
@end

@interface NSCharacterSet : NSObject
+ (NSCharacterSet *)characterSetWithCharactersInString:(NSString *)all;
+ (NSCharacterSet *)letterCharacterSet;
+ (NSCharacterSet *)URLQueryAllowedCharacterSet;
+ (NSCharacterSet *)characterSetWithBitmapRepresentation:(NSData *)bits;
- (NSData *)bitmapRepresentation;
- (BOOL)longCharacterIsMember:(unsigned)letter;
@end
@interface NSData (Here)
- (id)initWithBase64EncodedString:(NSString *)text options:(NSUInteger)how;
- (NSString *)base64EncodedStringWithOptions:(NSUInteger)how;
- (NSRange)rangeOfData:(NSData *)what options:(NSUInteger)how range:(NSRange)range;
@end
@interface NSString (Here)
- (NSData *)dataUsingEncoding:(NSUInteger)encoding;
- (id)initWithData:(NSData *)data encoding:(NSUInteger)encoding;
- (NSRange)rangeOfString:(NSString *)what options:(NSUInteger)how;
- (NSString *)stringByReplacingOccurrencesOfString:(NSString *)what withString:(NSString *)by options:(NSUInteger)how range:(NSRange)range;
- (NSString *)stringByFoldingWithOptions:(NSUInteger)how locale:(id)locale;
- (BOOL)localizedStandardContainsString:(NSString *)what;
- (NSRange)lineRangeForRange:(NSRange)range;
- (void)getLineStart:(NSUInteger *)from end:(NSUInteger *)end contentsEnd:(NSUInteger *)says forRange:(NSRange)range;
- (void)enumerateLinesUsingBlock:(void (^)(NSString *, BOOL *))what;
- (void)enumerateSubstringsInRange:(NSRange)range options:(NSUInteger)how usingBlock:(void (^)(NSString *, NSRange, NSRange, BOOL *))what;
- (NSString *)commonPrefixWithString:(NSString *)other options:(NSUInteger)how;
- (NSString *)stringByAddingPercentEncodingWithAllowedCharacters:(NSCharacterSet *)set;
- (NSString *)stringByRemovingPercentEncoding;
- (NSRange)rangeOfComposedCharacterSequenceAtIndex:(NSUInteger)at;
@end
@interface NSError : NSObject
- (NSInteger)code;
- (NSString *)domain;
@end
@class NSURL;
@interface NSURL : NSObject
+ (id)URLWithString:(NSString *)text;
+ (id)URLWithString:(NSString *)text relativeToURL:(NSURL *)base;
+ (id)fileURLWithPath:(NSString *)path;
+ (id)fileURLWithPath:(NSString *)path isDirectory:(BOOL)is;
- (NSString *)absoluteString; - (NSString *)relativeString; - (NSString *)path; - (NSString *)host; - (NSString *)user; - (NSString *)password; - (NSString *)query; - (NSString *)fragment; - (NSString *)scheme;
- (NSNumber *)port;
- (NSURL *)baseURL; - (NSURL *)absoluteURL; - (NSURL *)URLByDeletingLastPathComponent; - (NSURL *)URLByDeletingPathExtension; - (NSURL *)standardizedURL;
- (NSURL *)URLByAppendingPathComponent:(NSString *)part; - (NSURL *)URLByAppendingPathExtension:(NSString *)part;
- (NSString *)lastPathComponent; - (NSString *)pathExtension; - (NSArray *)pathComponents; - (BOOL)hasDirectoryPath; - (BOOL)isFileURL;
@end
@interface NSURLQueryItem : NSObject
+ (id)queryItemWithName:(NSString *)name value:(NSString *)value;
- (NSString *)name; - (NSString *)value;
@end
@interface NSURLComponents : NSObject
+ (id)componentsWithString:(NSString *)text;
@property(copy) NSString *scheme, *host, *path, *query, *percentEncodedQuery;
@property(copy) NSArray *queryItems;
@property(copy) NSNumber *port;
- (NSURL *)URL; - (NSString *)string; - (NSRange)rangeOfHost;
@end
@interface NSTextCheckingResult : NSObject
- (NSRange)range; - (NSRange)rangeAtIndex:(NSUInteger)n; - (NSUInteger)numberOfRanges; - (NSRange)rangeWithName:(NSString *)name;
@end
@interface NSRegularExpression : NSObject
+ (id)regularExpressionWithPattern:(NSString *)pattern options:(NSUInteger)how error:(NSError **)why;
+ (NSString *)escapedPatternForString:(NSString *)text;
- (NSArray *)matchesInString:(NSString *)text options:(NSUInteger)how range:(NSRange)range;
- (NSTextCheckingResult *)firstMatchInString:(NSString *)text options:(NSUInteger)how range:(NSRange)range;
- (NSUInteger)numberOfMatchesInString:(NSString *)text options:(NSUInteger)how range:(NSRange)range;
- (NSString *)stringByReplacingMatchesInString:(NSString *)text options:(NSUInteger)how range:(NSRange)range withTemplate:(NSString *)by;
- (void)enumerateMatchesInString:(NSString *)text options:(NSUInteger)how range:(NSRange)range usingBlock:(void (^)(NSTextCheckingResult *, NSUInteger, BOOL *))what;
- (NSUInteger)numberOfCaptureGroups;
@end
@interface NSJSONSerialization : NSObject
+ (id)JSONObjectWithData:(NSData *)data options:(NSUInteger)how error:(NSError **)why;
+ (NSData *)dataWithJSONObject:(id)object options:(NSUInteger)how error:(NSError **)why;
+ (BOOL)isValidJSONObject:(id)object;
@end
@interface NSNull : NSObject
+ (NSNull *)null;
@end
typedef struct { unsigned about; unsigned short parts[8]; } NSDecimal;
NSUInteger NSDecimalAdd(NSDecimal *, const NSDecimal *, const NSDecimal *, NSUInteger), NSDecimalDivide(NSDecimal *, const NSDecimal *, const NSDecimal *, NSUInteger), NSDecimalNormalize(NSDecimal *, NSDecimal *, NSUInteger);
void NSDecimalRound(NSDecimal *, const NSDecimal *, NSInteger, NSUInteger);
NSInteger NSDecimalCompare(const NSDecimal *, const NSDecimal *);
NSString *NSDecimalString(const NSDecimal *, id);
extern NSString *const NSDecimalNumberDivideByZeroException;
@interface NSNumber (Decimal)
- (NSDecimal)decimalValue;
- (NSString *)stringValue;
@end
@interface NSValue (Here)
+ (id)valueWithBytes:(const void *)bytes objCType:(const char *)kind;
- (void)getValue:(void *)to;
@end
@interface NSDecimalNumber : NSNumber
+ (NSDecimalNumber *)decimalNumberWithString:(NSString *)text;
+ (NSDecimalNumber *)decimalNumberWithDecimal:(NSDecimal)value;
+ (NSDecimalNumber *)decimalNumberWithMantissa:(unsigned long long)digits exponent:(short)power isNegative:(BOOL)minus;
+ (NSDecimalNumber *)notANumber;
- (NSDecimalNumber *)decimalNumberByAdding:(NSDecimalNumber *)other;
- (NSDecimalNumber *)decimalNumberByDividingBy:(NSDecimalNumber *)other;
- (NSDecimalNumber *)decimalNumberByDividingBy:(NSDecimalNumber *)other withBehavior:(id)how;
- (NSDecimalNumber *)decimalNumberByRaisingToPower:(NSUInteger)to;
- (NSInteger)compare:(NSNumber *)other;
@end
@interface NSDecimalNumberHandler : NSObject
+ (id)decimalNumberHandlerWithRoundingMode:(NSUInteger)how scale:(short)places raiseOnExactness:(BOOL)exact raiseOnOverflow:(BOOL)big raiseOnUnderflow:(BOOL)small raiseOnDivideByZero:(BOOL)zero;
@end
@interface NSDate (Here)
+ (NSDate *)dateWithTimeIntervalSinceReferenceDate:(double)seconds;
- (double)timeIntervalSince1970;
- (NSDate *)dateByAddingTimeInterval:(double)by;
@end
@interface NSTimeZone : NSObject
+ (NSTimeZone *)timeZoneForSecondsFromGMT:(NSInteger)ahead;
+ (NSTimeZone *)timeZoneWithName:(NSString *)name;
- (NSInteger)secondsFromGMT;
@end
@interface NSDateComponents : NSObject
@property NSInteger year, month, day, hour, minute, weekday, weekOfYear, yearForWeekOfYear, weekdayOrdinal;
@end
extern NSString *const NSCalendarIdentifierISO8601, *const NSCalendarIdentifierHebrew;
@interface NSCalendar : NSObject
+ (NSCalendar *)currentCalendar;
+ (NSCalendar *)calendarWithIdentifier:(NSString *)name;
@property NSUInteger firstWeekday;
@property(retain) NSTimeZone *timeZone;
- (NSDateComponents *)components:(NSUInteger)units fromDate:(NSDate *)date;
- (NSDateComponents *)components:(NSUInteger)units fromDate:(NSDate *)from toDate:(NSDate *)to options:(NSUInteger)how;
- (NSDate *)dateFromComponents:(NSDateComponents *)parts;
- (NSDate *)dateByAddingComponents:(NSDateComponents *)parts toDate:(NSDate *)date options:(NSUInteger)how;
- (NSDate *)dateByAddingUnit:(NSUInteger)unit value:(NSInteger)count toDate:(NSDate *)date options:(NSUInteger)how;
- (NSRange)rangeOfUnit:(NSUInteger)unit inUnit:(NSUInteger)of forDate:(NSDate *)date;
- (BOOL)rangeOfUnit:(NSUInteger)unit startDate:(NSDate **)from interval:(double *)lasts forDate:(NSDate *)date;
- (NSUInteger)ordinalityOfUnit:(NSUInteger)unit inUnit:(NSUInteger)of forDate:(NSDate *)date;
- (BOOL)isDateInToday:(NSDate *)date;
- (NSArray *)weekdaySymbols;
@end
@interface NSDateFormatter (Here)
- (NSString *)dateFormat;
- (void)setTimeZone:(NSTimeZone *)zone;
- (NSDate *)dateFromString:(NSString *)text;
- (void)setLocalizedDateFormatFromTemplate:(NSString *)asked;
@end
@interface NSISO8601DateFormatter : NSObject
@property NSUInteger formatOptions;
@property(retain) NSTimeZone *timeZone;
- (NSString *)stringFromDate:(NSDate *)date;
- (NSDate *)dateFromString:(NSString *)text;
@end
@interface NSDateInterval : NSObject
- (id)initWithStartDate:(NSDate *)from endDate:(NSDate *)to;
- (double)duration;
- (NSDateInterval *)intersectionWithDateInterval:(NSDateInterval *)other;
@end
@interface NSLocale : NSObject
+ (NSLocale *)localeWithLocaleIdentifier:(NSString *)name;
- (id)objectForKey:(NSString *)key;
@end
extern NSString *const NSLocaleCountryCode, *const NSLocaleLanguageCode;
@interface NSSet : NSObject
+ (id)setWithArray:(NSArray *)all;
- (NSUInteger)count;
- (id)member:(id)one;
- (BOOL)containsObject:(id)one;
@end
@interface NSMutableSet : NSSet
- (void)addObject:(id)one;
- (void)removeObject:(id)one;
@end
@interface NSXMLParser : NSObject
- (id)initWithData:(NSData *)data;
- (void)setDelegate:(id)to;
- (void)setShouldProcessNamespaces:(BOOL)does;
- (void)setShouldReportNamespacePrefixes:(BOOL)does;
- (BOOL)parse;
- (void)abortParsing;
- (NSError *)parserError;
- (NSInteger)lineNumber;
- (NSInteger)columnNumber;
@end
@interface NSPersonNameComponents : NSObject
- (void)setGivenName:(NSString *)name;
- (void)setFamilyName:(NSString *)name;
- (void)setNickname:(NSString *)name;
@end
@interface NSPersonNameComponentsFormatter : NSObject
+ (NSString *)localizedStringFromPersonNameComponents:(id)person style:(NSInteger)style options:(NSUInteger)how;
@end
@interface NSData (Lent)
+ (id)dataWithBytes:(const void *)at length:(NSUInteger)count;
- (id)initWithBytesNoCopy:(void *)at length:(NSUInteger)count deallocator:(void (^)(void *, NSUInteger))end;
@end
@interface NSOrderedSet : NSObject
- (NSUInteger)countByEnumeratingWithState:(void *)state objects:(id *)room count:(NSUInteger)most;
+ (id)orderedSetWithArray:(NSArray *)all;
- (NSUInteger)count;
- (NSArray *)array;
- (NSUInteger)indexOfObject:(id)one;
- (id)objectAtIndexedSubscript:(NSUInteger)at;
@end
@interface NSMutableOrderedSet : NSOrderedSet
- (void)addObject:(id)one;
- (void)insertObject:(id)one atIndex:(NSUInteger)at;
- (void)moveObjectsAtIndexes:(id)places toIndex:(NSUInteger)to;
- (void)minusSet:(NSSet *)other;
@end
@interface NSHashTable : NSObject
+ (NSHashTable *)weakObjectsHashTable;
+ (NSHashTable *)hashTableWithOptions:(NSUInteger)how;
- (void)addObject:(id)one;
- (BOOL)containsObject:(id)one;
- (NSArray *)allObjects;
@end
@interface NSMapTable : NSObject
+ (NSMapTable *)strongToWeakObjectsMapTable;
+ (NSMapTable *)weakToStrongObjectsMapTable;
+ (NSMapTable *)mapTableWithKeyOptions:(NSUInteger)keys valueOptions:(NSUInteger)values;
- (void)setObject:(id)value forKey:(id)key;
- (id)objectForKey:(id)key;
- (NSUInteger)count;
- (id)keyEnumerator;
@end
@interface NSEnumerator : NSObject
- (NSArray *)allObjects;
@end
@interface NSIndexSet (Here)
+ (id)indexSetWithIndex:(NSUInteger)at;
@end
@interface NSIndexPath : NSObject
+ (NSIndexPath *)indexPathForItem:(NSInteger)item inSection:(NSInteger)section;
- (NSIndexPath *)indexPathByAddingIndex:(NSUInteger)at;
- (NSInteger)item;
- (NSUInteger)indexAtPosition:(NSUInteger)at;
- (NSInteger)compare:(NSIndexPath *)other;
@end
@interface NSUnitConverterLinear : NSObject
- (id)initWithCoefficient:(double)times;
@end
@interface NSUnit : NSObject
- (id)initWithSymbol:(NSString *)sign converter:(id)by;
- (NSString *)symbol;
@end
@interface NSDimension : NSUnit
@end
@interface NSUnitLength : NSDimension
+ (id)miles;
+ (id)kilometers;
@end
@interface NSUnitTemperature : NSDimension
+ (id)celsius;
+ (id)fahrenheit;
@end
@interface NSMeasurement : NSObject
- (id)initWithDoubleValue:(double)value unit:(NSUnit *)unit;
- (NSMeasurement *)measurementByConvertingToUnit:(NSUnit *)unit;
- (BOOL)canBeConvertedToUnit:(NSUnit *)unit;
- (double)doubleValue;
@end
@interface NSScanner : NSObject
+ (id)scannerWithString:(NSString *)text;
- (void)setCharactersToBeSkipped:(NSCharacterSet *)set;
- (BOOL)scanString:(NSString *)what intoString:(NSString **)to; - (BOOL)scanUpToString:(NSString *)what intoString:(NSString **)to; - (BOOL)scanCharactersFromSet:(NSCharacterSet *)set intoString:(NSString **)to;
- (BOOL)scanInt:(int *)to; - (BOOL)scanDouble:(double *)to; - (BOOL)scanHexInt:(unsigned *)to; - (BOOL)scanLongLong:(long long *)to;
- (BOOL)isAtEnd; - (NSUInteger)scanLocation;
@end
@interface NSAutoreleasePool : NSObject
- (void)drain;
@end

static void patterns(void)
{
    NSError *why = nil;
    NSString *text = @"Akela led 12 wolves; Grey led 7. 🐺 Raksha led 3";
    NSRegularExpression *led = [NSRegularExpression regularExpressionWithPattern:@"(?<who>\\p{Lu}\\w+) led (\\d+)(x)?" options:0 error:&why];
    MUST(led && !why && [led numberOfCaptureGroups] == 3 && [led numberOfMatchesInString:text options:0 range:ALL(text)] == 3);
    NSTextCheckingResult *last = [[led matchesInString:text options:0 range:ALL(text)] lastObject];
    MUST(SAME([text substringWithRange:[last range]], @"Raksha led 3") && SAME([text substringWithRange:[last rangeWithName:@"who"]], @"Raksha"));
    MUST([last numberOfRanges] == 4 && [last rangeAtIndex:3].location == NOWHERE);
    MUST(SAME([led stringByReplacingMatchesInString:text options:0 range:NSMakeRange(0, 20) withTemplate:@"$2 of ${who}"], @"12 of Akela wolves; Grey led 7. 🐺 Raksha led 3"));
    __block int count = 0;
    [led enumerateMatchesInString:text options:0 range:ALL(text) usingBlock:^(NSTextCheckingResult *one, NSUInteger how, BOOL *stop) { count += [one range].length && !how; *stop = count == 2; }];
    MUST(count == 2 && ![led firstMatchInString:@"nobody" options:0 range:NSMakeRange(0, 6)]);
    MUST(![NSRegularExpression regularExpressionWithPattern:@"(den" options:0 error:&why] && [why code] == 2048);
    NSRegularExpression *plain = [NSRegularExpression regularExpressionWithPattern:[NSRegularExpression escapedPatternForString:@"a.b(c)"] options:1 error:NULL];
    MUST([plain numberOfMatchesInString:@"A.B(C) axb(c)" options:0 range:NSMakeRange(0, 13)] == 1);
    MUST(IS([text rangeOfString:@"[0-9]+" options:1024], 10, 2) && IS([text rangeOfString:@"GREY" options:1], 21, 4));
    MUST(SAME([@"a1b22" stringByReplacingOccurrencesOfString:@"([0-9])" withString:@"<$1>" options:1024 range:NSMakeRange(0, 5)], @"a<1>b<2><2>"));
}
static NSString *json(id object, NSUInteger how)
{
    return OWN([[NSString alloc] initWithData:[NSJSONSerialization dataWithJSONObject:object options:how error:NULL] encoding:4]);
}
static void trees(void)
{
    NSError *why = nil;
    NSString *text = @"{\"name\":\"Çiğ\\u0021\",\"big\":18446744073709551615,\"real\":-1.5e2,\"is\":true,\"none\":null,\"all\":[1,{\"a\":[]}]}";
    id tree = [NSJSONSerialization JSONObjectWithData:[text dataUsingEncoding:4] options:1 error:&why];
    MUST(tree && SAME(tree[@"name"], @"Çiğ!") && [tree[@"big"] unsignedLongLongValue] == ~0ULL && [tree[@"real"] doubleValue] == -150 && tree[@"none"] == [NSNull null]);
    [tree[@"all"] addObject:@2];
    MUST(SAME(json(tree, 2), @"{\"all\":[1,{\"a\":[]},2],\"big\":18446744073709551615,\"is\":true,\"name\":\"Çiğ!\",\"none\":null,\"real\":-150}"));
    MUST(SAME(json(@[@{@"a/b": @YES}], 1 | 8), @"[\n  {\n    \"a/b\" : true\n  }\n]"));
    MUST(![NSJSONSerialization JSONObjectWithData:[@"{\"a\":}" dataUsingEncoding:4] options:0 error:&why] && [why code] == 3840);
    MUST(![NSJSONSerialization isValidJSONObject:@{@1: @2}] && ![NSJSONSerialization isValidJSONObject:@[[NSObject class]]] && [NSJSONSerialization isValidJSONObject:@[]]);
    MUST(SAME([NSJSONSerialization JSONObjectWithData:[@" 7" dataUsingEncoding:10] options:4 error:NULL], @7));
}
static void addresses(void)
{
    NSURL *all = [NSURL URLWithString:@"https://grey:ho%20wl@den.org:8080/a/b%20c.txt?x=1&y#top"];
    MUST(SAME([all host], @"den.org") && SAME([all user], @"grey") && SAME([all password], @"ho wl") && [[all port] intValue] == 8080 && SAME([all path], @"/a/b c.txt"));
    MUST(SAME([all query], @"x=1&y") && SAME([all fragment], @"top") && SAME([all lastPathComponent], @"b c.txt") && SAME([all pathExtension], @"txt") && ![all isFileURL]);
    MUST(SAME([[all URLByDeletingLastPathComponent] absoluteString], @"https://grey:ho%20wl@den.org:8080/a/?x=1&y#top"));
    MUST(![NSURL URLWithString:@"no good"] && ![[NSURL URLWithString:@"a"] scheme]);
    NSURL *part = [NSURL URLWithString:@"../c?z" relativeToURL:[NSURL URLWithString:@"http://den.org/a/b/d"]];
    MUST(SAME([part absoluteString], @"http://den.org/a/c?z") && SAME([part relativeString], @"../c?z") && [part baseURL] && ![[part absoluteURL] baseURL]);
    NSURL *file = [NSURL fileURLWithPath:@"/pack/çığ 1.txt"];
    MUST(SAME([file absoluteString], @"file:///pack/%C3%A7%C4%B1%C4%9F%201.txt") && SAME([file path], @"/pack/çığ 1.txt") && [[file pathComponents] count] == 3);
    MUST(SAME([[file URLByDeletingPathExtension] path], @"/pack/çığ 1") && SAME([[[file URLByDeletingPathExtension] URLByAppendingPathExtension:@"md"] lastPathComponent], @"çığ 1.md"));
    NSURL *folder = [NSURL fileURLWithPath:@"/pack" isDirectory:YES];
    MUST([folder hasDirectoryPath] && SAME([folder absoluteString], @"file:///pack/") && SAME([folder path], @"/pack") && SAME([[folder URLByAppendingPathComponent:@"a b"] absoluteString], @"file:///pack/a%20b"));
    MUST(SAME([[[NSURL URLWithString:@"file:///a/./b/../c"] standardizedURL] path], @"/a/c"));

    NSURLComponents *parts = [NSURLComponents componentsWithString:@"https://den.org/a?q=1%262&r"];
    MUST([parts.queryItems count] == 2 && SAME([parts.queryItems[0] value], @"1&2") && ![parts.queryItems[1] value] && IS([parts rangeOfHost], 8, 7));
    parts.path = @"/ç d";
    parts.queryItems = @[[NSURLQueryItem queryItemWithName:@"a b" value:@"c&d=é"]];
    parts.port = @81;
    MUST(SAME([parts string], @"https://den.org:81/%C3%A7%20d?a%20b=c%26d%3D%C3%A9"));
    parts.path = @"none";
    MUST(![parts URL] && ![parts string]);
    MUST(SAME([@"a b&é" stringByAddingPercentEncodingWithAllowedCharacters:[NSCharacterSet URLQueryAllowedCharacterSet]], @"a%20b&%C3%A9") && SAME([@"a%20b" stringByRemovingPercentEncoding], @"a b") && ![@"%" stringByRemovingPercentEncoding]);
}
static void letters(void)
{
    NSString *text = @"one\r\ntwo three\n";
    NSUInteger from, end, says;
    [text getLineStart:&from end:&end contentsEnd:&says forRange:NSMakeRange(6, 0)];
    MUST(from == 5 && end == 15 && says == 14 && IS([text lineRangeForRange:NSMakeRange(0, 6)], 0, 15));
    __block int count = 0;
    [text enumerateLinesUsingBlock:^(NSString *line, BOOL *stop) { MUST(SAME(line, count++ ? @"two three" : @"one") && !*stop); }];
    MUST(count == 2);
    NSMutableArray *words = [NSMutableArray array];
    [@"Don't howl, 狼!" enumerateSubstringsInRange:NSMakeRange(0, 13) options:3 usingBlock:^(NSString *word, NSRange at, NSRange around, BOOL *stop) {
        MUST(at.length == [word length] && around.location <= at.location && !*stop);
        [words addObject:word];
    }];
    MUST(SAME(words, (@[@"Don't", @"howl", @"狼"])));
    __block int faces = 0;
    [@"👩‍👩‍👧é🇹🇷" enumerateSubstringsInRange:ALL(@"👩‍👩‍👧é🇹🇷") options:2 | 256 | 512 usingBlock:^(NSString *none, NSRange at, NSRange around, BOOL *stop) { MUST(!none && at.length == around.length && !*stop); faces++; }];
    MUST(faces == 3 && IS([@"👩‍👩‍👧é" rangeOfComposedCharacterSequenceAtIndex:3], 0, 8));
    MUST(SAME([@"ÇİĞ Ａ" stringByFoldingWithOptions:1 | 128 | 256 locale:nil], @"cig a") && [@"Die Größe" localizedStandardContainsString:@"grosse"] == NO && [@"Le Café" localizedStandardContainsString:@"cafe"]);
    MUST(SAME([@"wolfram" commonPrefixWithString:@"Wolves" options:1], @"wol"));

    NSData *data = OWN([[NSData alloc] initWithBase64EncodedString:@"d29s\nZg==" options:1]);
    MUST(SAME(data, [@"wolf" dataUsingEncoding:4]) && SAME([data base64EncodedStringWithOptions:0], @"d29sZg==") && ![[NSData alloc] initWithBase64EncodedString:@"d29s\nZg==" options:0]);
    MUST(IS([data rangeOfData:[@"l" dataUsingEncoding:4] options:0 range:ALL(data)], 2, 1));
    NSCharacterSet *some = [NSCharacterSet characterSetWithBitmapRepresentation:[[NSCharacterSet characterSetWithCharactersInString:@"wé狼"] bitmapRepresentation]];
    MUST([some longCharacterIsMember:'w'] && [some longCharacterIsMember:0x72fc] && ![some longCharacterIsMember:'o']);

    NSScanner *scan = [NSScanner scannerWithString:@"  width: 12.5px 0xFF -9999999999 end"];
    NSString *found = nil;
    double real;
    unsigned hex;
    int small;
    MUST([scan scanString:@"WIDTH" intoString:&found] && SAME(found, @"width") && [scan scanString:@":" intoString:NULL] && [scan scanDouble:&real] && real == 12.5);
    MUST(![scan scanInt:&small] && [scan scanCharactersFromSet:[NSCharacterSet letterCharacterSet] intoString:&found] && SAME(found, @"px") && [scan scanHexInt:&hex] && hex == 255);
    MUST([scan scanInt:&small] && small == -2147483648 && [scan scanUpToString:@"!" intoString:&found] && SAME(found, @"end") && [scan isAtEnd]);
}

static void money(void)
{
#define N(text) [NSDecimalNumber decimalNumberWithString:text]
    NSDecimalNumber *a = N(@"0.1"), *b = N(@"0.2"), *zero = N(@"0");
    MUST(SAME([[a decimalNumberByAdding:b] stringValue], @"0.3") && SAME([a decimalNumberByAdding:b], N(@"0.30")) && [a compare:b] == -1 && [a compare:@0] == 1);
    MUST(SAME([[N(@"1.05") decimalNumberByRaisingToPower:10] stringValue], @"1.62889462677744140625") && [N(@"12.75") intValue] == 12 && [N(@"12.75") doubleValue] == 12.75 && [N(@"9007199254740993") unsignedLongLongValue] == 9007199254740993);
    MUST(SAME([[NSDecimalNumber decimalNumberWithMantissa:1999 exponent:-2 isNegative:YES] stringValue], @"-19.99") && SAME([N(@"wolf") stringValue], @"NaN") && SAME([[NSDecimalNumber notANumber] decimalNumberByAdding:a], N(@"x")));
    id cents = [NSDecimalNumberHandler decimalNumberHandlerWithRoundingMode:0 scale:2 raiseOnExactness:NO raiseOnOverflow:NO raiseOnUnderflow:NO raiseOnDivideByZero:NO];
    MUST(SAME([[N(@"20") decimalNumberByDividingBy:N(@"3") withBehavior:cents] stringValue], @"6.67") && SAME([[a decimalNumberByDividingBy:zero withBehavior:cents] stringValue], @"NaN"));
    BOOL is = NO;
    @try {
        [a decimalNumberByDividingBy:zero];
    } @catch (NSException *why) {
        is = SAME([why name], NSDecimalNumberDivideByZeroException);
    }
    MUST(is);
    NSDecimal one = [@7 decimalValue], two = [@-0.5 decimalValue], out;
    MUST(NSDecimalAdd(&out, &one, &two, 0) == 0 && SAME(NSDecimalString(&out, nil), @"6.5") && NSDecimalCompare(&out, &one) == -1);
    struct { NSDecimal value; char after; } kept = { .after = 'w' };
    typedef struct { unsigned power : 8, count : 4, minus : 1, compact : 1, rest : 18; unsigned short parts[8]; } fields;
    MUST(sizeof(fields) == 20 && strcmp(@encode(fields), "{?=b8b4b1b1b18[8S]}") == 0);
    [[NSValue valueWithBytes:&out objCType:@encode(fields)] getValue:&kept];
    MUST(NSDecimalCompare(&kept.value, &out) == 0 && kept.after == 'w');
    NSDecimalRound(&out, &out, 0, 3);
    MUST(SAME(NSDecimalString(&out, nil), @"6") && NSDecimalNormalize(&out, &two, 0) == 0 && out.parts[0] == 60 && SAME([[NSDecimalNumber decimalNumberWithDecimal:two] stringValue], @"-0.5"));
    MUST(NSDecimalDivide(&out, &one, &two, 0) == 0 && SAME(NSDecimalString(&out, nil), @"-14") && SAME(json(@[a, @1], 0), @"[0.1,1]"));
}

static void days(void)
{
    enum { YEAR = 1 << 2, MONTH = 1 << 3, DAY = 1 << 4, HOUR = 1 << 5, WEEK = 1 << 13 };
    NSDateFormatter *form = OWN([NSDateFormatter new]);
    form.dateFormat = @"yyyy-MM-dd HH:mm";
    NSDate *(^at)(NSString *) = ^(NSString *text) { return [form dateFromString:text]; };
    NSCalendar *calendar = [NSCalendar currentCalendar];
    NSDate *date = at(@"2024-01-31 10:20");
    MUST([date timeIntervalSince1970] == 1706696400 && SAME([form stringFromDate:date], @"2024-01-31 10:20") && !at(@"2024-02-30 00:00") && !at(@"2024-02-03 00:00x") && !at(@"wolf"));
    MUST(SAME([calendar dateByAddingUnit:MONTH value:1 toDate:date options:0], at(@"2024-02-29 10:20")));
    NSDate *odd = [NSDate dateWithTimeIntervalSinceReferenceDate:0.1];
    MUST(SAME([calendar dateByAddingUnit:DAY value:1 toDate:odd options:0], [odd dateByAddingTimeInterval:86400]));
    NSDateComponents *parts = [calendar components:YEAR | MONTH | DAY fromDate:date toDate:at(@"2025-03-02 10:19") options:0];
    MUST(parts.year == 1 && parts.month == 1 && parts.day == 1 && parts.hour == 0x7fffffffffffffffL);
    parts = OWN([NSDateComponents new]);
    parts.year = 2024;
    parts.month = 11;
    parts.weekday = 5;
    parts.weekdayOrdinal = 4;
    MUST(SAME([calendar dateFromComponents:parts], at(@"2024-11-28 00:00")));
    parts = OWN([NSDateComponents new]);
    parts.month = -1;
    parts.day = 1;
    MUST(SAME([calendar dateByAddingComponents:parts toDate:at(@"2024-03-31 00:00") options:0], at(@"2024-03-01 00:00")));
    NSDate *from = nil;
    double lasts = 0;
    MUST([calendar rangeOfUnit:MONTH startDate:&from interval:&lasts forDate:date] && SAME(from, at(@"2024-01-01 00:00")) && lasts == 31 * 86400);
    MUST(IS([calendar rangeOfUnit:DAY inUnit:MONTH forDate:at(@"2023-02-01 00:00")], 1, 28) && [calendar ordinalityOfUnit:DAY inUnit:YEAR forDate:at(@"2024-03-01 00:00")] == 61);
    MUST([calendar isDateInToday:[NSDate date]] && ![calendar isDateInToday:date] && SAME([calendar weekdaySymbols][6], @"Saturday"));
    NSCalendar *weeks = [NSCalendar calendarWithIdentifier:NSCalendarIdentifierISO8601];
    MUST([weeks components:WEEK fromDate:at(@"2027-01-01 00:00")].weekOfYear == 53 && weeks.firstWeekday == 2 && ![NSCalendar calendarWithIdentifier:NSCalendarIdentifierHebrew]);

    NSTimeZone *east = [NSTimeZone timeZoneForSecondsFromGMT:3 * 3600];
    weeks.timeZone = east;
    MUST([weeks components:HOUR fromDate:date].hour == 13 && [[NSTimeZone timeZoneWithName:@"GMT-0330"] secondsFromGMT] == -12600 && ![NSTimeZone timeZoneWithName:@"Den/Nowhere"]);
    [form setTimeZone:east];
    form.dateFormat = @"EEEE, d MMM yy 'at' h:mm a ZZZZZ";
    MUST(SAME([form stringFromDate:date], @"Wednesday, 31 Jan 24 at 1:20 PM +03:00") && SAME([form dateFromString:@"Wednesday, 31 Jan 24 at 5:20 AM -05:00"], date));
    [form setLocalizedDateFormatFromTemplate:@"yMMMMd"];
    MUST(SAME(form.dateFormat, @"MMMM d, y"));
    NSISO8601DateFormatter *plain = OWN([NSISO8601DateFormatter new]);
    MUST(SAME([plain stringFromDate:date], @"2024-01-31T10:20:00Z") && SAME([plain dateFromString:@"2024-01-31T13:20:00+03:00"], date) && ![plain dateFromString:@"2024-01-31"]);
    plain.formatOptions = 1 | 4 | 16 | 256;
    MUST(SAME([plain stringFromDate:date], @"2024-W05-03"));
    NSDateInterval *a = OWN([[NSDateInterval alloc] initWithStartDate:date endDate:[date dateByAddingTimeInterval:60]]), *b = OWN([[NSDateInterval alloc] initWithStartDate:[date dateByAddingTimeInterval:40] endDate:[date dateByAddingTimeInterval:90]]);
    MUST([a duration] == 60 && [[a intersectionWithDateInterval:b] duration] == 20);
    NSLocale *here = [NSLocale localeWithLocaleIdentifier:@"tr_TR"];
    MUST(SAME([here objectForKey:NSLocaleCountryCode], @"TR") && SAME([here objectForKey:NSLocaleLanguageCode], @"tr"));
}

static void gathered(void)
{
    /* Many in a set: each is found, and what goes is gone. */
    NSMutableSet *set = OWN([NSMutableSet new]);
    for (int n = 0; n < 20000; n++)
        [set addObject:[NSString stringWithFormat:@"wolf %d", n % 10000]];
    MUST([set count] == 10000 && [set containsObject:@"wolf 9999"] && ![set containsObject:@"wolf 10000"]);
    for (int n = 0; n < 10000; n += 2)
        [set removeObject:[NSString stringWithFormat:@"wolf %d", n]];
    MUST([set count] == 5000 && ![set member:@"wolf 42"] && SAME([set member:@"wolf 43"], @"wolf 43"));

    NSMutableOrderedSet *order = OWN([NSMutableOrderedSet new]);
    for (NSString *one in @[@"b", @"a", @"b", @"c", @"a", @"d"])
        [order addObject:one];
    MUST(SAME([order array], (@[@"b", @"a", @"c", @"d"])) && [order indexOfObject:@"c"] == 2 && SAME(order[3], @"d"));
    [order moveObjectsAtIndexes:[NSIndexSet indexSetWithIndex:3] toIndex:0];
    [order insertObject:@"a" atIndex:0];
    [order minusSet:[NSSet setWithArray:@[@"b", @"x"]]];
    MUST(SAME(order, ([NSOrderedSet orderedSetWithArray:@[@"d", @"a", @"c", @"d"]])));
    int count = 0;
    for (NSString *one in order)
        count += [one length];
    MUST(count == 3);

    /* What is held weakly is gone when it is gone. */
    NSHashTable *weak = [NSHashTable weakObjectsHashTable];
    NSMapTable *values = [NSMapTable strongToWeakObjectsMapTable], *keys = [NSMapTable weakToStrongObjectsMapTable];
    NSObject *stays = OWN([NSObject new]);
    @autoreleasepool {
        NSObject *goes = OWN([NSObject new]);
        [weak addObject:goes];
        [weak addObject:stays];
        [values setObject:goes forKey:@"goes"];
        [values setObject:stays forKey:@"stays"];
        [keys setObject:@1 forKey:goes];
        [keys setObject:@2 forKey:stays];
        MUST([[weak allObjects] count] == 2 && [weak containsObject:goes] && [values objectForKey:@"goes"] == goes && SAME([keys objectForKey:goes], @1));
    }
    MUST(SAME([weak allObjects], @[stays]) && ![values objectForKey:@"goes"] && [values objectForKey:@"stays"] == stays && SAME([[keys keyEnumerator] allObjects], @[stays]));
    /* And its places are used again, however many come and go. */
    for (int n = 0; n < 5000; n++)
        @autoreleasepool {
            [values setObject:OWN([NSObject new]) forKey:@(n)];
        }
    MUST([values count] < 100 && [values objectForKey:@"stays"] == stays);
    /* By their address, and needed all the same. */
    NSMapTable *same = [NSMapTable mapTableWithKeyOptions:0x200 valueOptions:0];
    NSString *one = [NSString stringWithFormat:@"%s", "a wolf that is long"], *two = [NSString stringWithFormat:@"%s", "a wolf that is long"];
    [same setObject:@1 forKey:one];
    MUST(SAME(one, two) && SAME([same objectForKey:one], @1) && ![same objectForKey:two]);
    NSMapTable *texts = [NSMapTable mapTableWithKeyOptions:0x302 valueOptions:0];
    char first[] = "den", second[] = "den";
    [texts setObject:@3 forKey:(__bridge id)(void *)first];
    MUST(SAME([texts objectForKey:(__bridge id)(void *)second], @3));

    NSIndexPath *path = [NSIndexPath indexPathForItem:4 inSection:2];
    MUST([path item] == 4 && [[path indexPathByAddingIndex:9] indexAtPosition:2] == 9 && [path compare:[path indexPathByAddingIndex:0]] == -1 && SAME(path, [NSIndexPath indexPathForItem:4 inSection:2]));

    NSMeasurement *(^of)(double, id) = ^(double value, id unit) { return OWN([[NSMeasurement alloc] initWithDoubleValue:value unit:unit]); };
    double heat = [[of(100, [NSUnitTemperature celsius]) measurementByConvertingToUnit:[NSUnitTemperature fahrenheit]] doubleValue];
    MUST(heat > 211.99 && heat < 212.01 && SAME(of(1609.344, [NSUnitLength kilometers]), of(1000, [NSUnitLength miles])));
    MUST(![of(1, [NSUnitLength miles]) canBeConvertedToUnit:[NSUnitTemperature celsius]] && SAME([[NSUnitLength miles] symbol], @"mi"));
    NSUnit *leap = OWN([[NSUnitLength alloc] initWithSymbol:@"leap" converter:OWN([[NSUnitConverterLinear alloc] initWithCoefficient:5])]);
    MUST([[of(200, leap) measurementByConvertingToUnit:[NSUnitLength kilometers]] doubleValue] == 1);
}

typedef struct { double x, y; } point;
typedef struct { double x, y, width, height; } rect;
typedef struct context *context;
context CGBitmapContextCreate(void *, size_t, size_t, size_t, size_t, void *, unsigned), CGLayerGetContext(void *);
void *CGColorSpaceCreateDeviceRGB(void), *CGBitmapContextCreateImage(context), *CGLayerCreateWithContext(context, point, void *), *CGImageCreateWithMaskingColors(void *, const double *);
int CGColorSpaceGetModel(void *);
void CGContextSetRGBFillColor(context, double, double, double, double), CGContextFillRects(context, const rect *, size_t), CGContextClipToRects(context, const rect *, size_t), CGContextFillPath(context), CGContextFlush(context);
void CGContextMoveToPoint(context, double, double), CGContextAddLineToPoint(context, double, double), CGContextAddArcToPoint(context, double, double, double, double, double), CGContextClearRect(context, rect);
void CGContextDrawTiledImage(context, rect, void *), CGContextDrawLayerAtPoint(context, point, void *), CGContextDrawImage(context, rect, void *), CGContextSaveGState(context), CGContextRestoreGState(context), CGContextRelease(context), CGImageRelease(void *), CGLayerRelease(void *);
NSDictionary *CGRectCreateDictionaryRepresentation(rect);
BOOL CGRectMakeWithDictionaryRepresentation(NSDictionary *, rect *);
int backtrace(void **, int);
char **backtrace_symbols(void *const *, int);

/* A function of its own, so that there are two on the way. */
static __attribute__((noinline)) int calls_here(void **calls, int most)
{
    int count = backtrace(calls, most);
    calls[count] = 0;
    return count;
}

static void drawn(void)
{
    /* Eight by eight, the upper row first; places go up. */
    static unsigned char bits[8][8][4];
    context to = CGBitmapContextCreate(bits, 8, 8, 8, 32, CGColorSpaceCreateDeviceRGB(), 1);
    rect all = { 0, 0, 8, 8 };
#define RED(x, y) (bits[7 - (y)][x][0] > 250)
#define NONE(x, y) (bits[7 - (y)][x][3] == 0)
    MUST(to && CGColorSpaceGetModel(CGColorSpaceCreateDeviceRGB()) == 1);
    CGContextSetRGBFillColor(to, 1, 0, 0, 1);
    CGContextFillRects(to, (rect[]){{ 0, 0, 2, 2 }, { 6, 6, 2, 2 }}, 2);
    CGContextFlush(to);
    MUST(RED(1, 1) && RED(7, 7) && NONE(3, 3) && NONE(1, 7));
    CGContextClearRect(to, all);

    CGContextMoveToPoint(to, 0, 0);
    CGContextAddArcToPoint(to, 8, 0, 8, 8, 6);
    CGContextAddLineToPoint(to, 8, 8);
    CGContextAddLineToPoint(to, 0, 8);
    CGContextFillPath(to);
    CGContextFlush(to);
    MUST(RED(0, 0) && RED(7, 7) && RED(0, 7) && NONE(7, 0) && RED(3, 3));
    CGContextClearRect(to, all);

    void *layer = CGLayerCreateWithContext(to, (point){ 2, 2 }, 0);
    CGContextSetRGBFillColor(CGLayerGetContext(layer), 1, 0, 0, 1);
    CGContextFillRects(CGLayerGetContext(layer), &(rect){ 0, 0, 1, 1 }, 1);
    CGContextDrawLayerAtPoint(to, (point){ 4, 4 }, layer);
    CGContextFlush(to);
    MUST(RED(4, 4) && NONE(5, 5) && NONE(4, 5) && NONE(3, 3));
    CGContextClearRect(to, all);

    void *image = CGBitmapContextCreateImage(CGLayerGetContext(layer));
    CGContextSaveGState(to);
    CGContextClipToRects(to, (rect[]){{ 0, 0, 4, 8 }}, 1);
    CGContextDrawTiledImage(to, (rect){ 1, 1, 2, 2 }, image);
    CGContextRestoreGState(to);
    CGContextFlush(to);
    MUST(RED(1, 1) && RED(3, 3) && RED(3, 7) && NONE(0, 0) && NONE(2, 2) && NONE(5, 5) && NONE(2, 1));
    CGContextClearRect(to, all);
    void *less = CGImageCreateWithMaskingColors(image, (double[]){ 200, 255, 0, 0, 0, 0 });
    CGContextDrawImage(to, all, less);
    CGContextFlush(to);
    MUST(NONE(0, 0) && NONE(7, 7));
    CGImageRelease(image);
    CGImageRelease(less);
    CGLayerRelease(layer);
    CGContextRelease(to);

    rect back;
    MUST(CGRectMakeWithDictionaryRepresentation(CGRectCreateDictionaryRepresentation((rect){ 1, 2.5, 3, 4 }), &back) && back.y == 2.5 && back.height == 4 && !CGRectMakeWithDictionaryRepresentation(@{}, &back));
    void *calls[64];
    int count = calls_here(calls, 63);
    char **said = backtrace_symbols(calls, count);
    MUST(count >= 2 && backtrace(calls, 1) == 1 && strstr(said[0], "reads") && strstr(said[1], "reads"));
    free(said);
}

/* Writes down what it is told. */
@interface Hearer : NSObject {
@public
    NSMutableString *said;
    NSString *stop;
}
@end
@implementation Hearer
- (void)parserDidStartDocument:(NSXMLParser *)parser { (void)parser; said = [NSMutableString new]; }
- (void)parserDidEndDocument:(NSXMLParser *)parser { (void)parser; [said appendString:@"."]; }
- (void)parser:(NSXMLParser *)parser didStartElement:(NSString *)name namespaceURI:(NSString *)space qualifiedName:(NSString *)full attributes:(NSDictionary *)all
{
    [said appendFormat:@"<%@ %@ %@ %lu %@>", name, space, full, [all count], all[@"n"]];
    if (SAME(name, stop))
        [parser abortParsing];
}
- (void)parser:(NSXMLParser *)parser didEndElement:(NSString *)name namespaceURI:(NSString *)space qualifiedName:(NSString *)full { (void)parser, (void)space, (void)full; [said appendFormat:@"</%@>", name]; }
- (void)parser:(NSXMLParser *)parser foundCharacters:(NSString *)words { (void)parser; [said appendString:words]; }
- (void)parser:(NSXMLParser *)parser didStartMappingPrefix:(NSString *)prefix toURI:(NSString *)to { (void)parser; [said appendFormat:@"[%@=%@]", prefix, to]; }
- (void)parser:(NSXMLParser *)parser didEndMappingPrefix:(NSString *)prefix { (void)parser; [said appendFormat:@"[/%@]", prefix]; }
- (void)parser:(NSXMLParser *)parser parseErrorOccurred:(NSError *)wrong { [said appendFormat:@"!%ld at %ld,%ld", (long)[wrong code], (long)[parser lineNumber], (long)[parser columnNumber]]; }
@end

static NSString *xml(const char *text, BOOL spaces, NSString *stop, BOOL *good)
{
    Hearer *to = OWN([Hearer new]);
    to->stop = stop;
    NSXMLParser *parser = OWN([[NSXMLParser alloc] initWithData:[NSData dataWithBytes:text length:strlen(text)]]);
    [parser setDelegate:to];
    [parser setShouldProcessNamespaces:spaces];
    [parser setShouldReportNamespacePrefixes:spaces];
    *good = [parser parse];
    MUST(*good == ![parser parserError] && (!stop || [[parser parserError] code] == 512));
    return OWN(to->said);
}

static void marked(void)
{
    BOOL good;
    const char *den = "<den xmlns='urn:den' xmlns:w='urn:wolf' n='1'><w:wolf n='&amp;2'>a &lt; b<![CDATA[ & c]]></w:wolf><in xmlns=''/></den>";
    MUST(SAME(xml(den, YES, nil, &good), @"[=urn:den][w=urn:wolf]<den urn:den den 1 1><wolf urn:wolf w:wolf 1 &2>a < b & c</wolf>[=]<in  in 0 (null)></in>[/]</den>[/w][/].") && good);
    MUST(SAME(xml("<w:a n='x' xmlns:w='u'>é</w:a>", NO, nil, &good), @"<w:a (null) (null) 2 x>é</w:a>.") && good);
    MUST(SAME(xml("<a>\n<b n='1'></a>", NO, nil, &good), @"<a (null) (null) 0 (null)>\n<b (null) (null) 1 1>!76 at 2,13") && !good);
    MUST(SAME(xml("<a><b/><c/></a>", NO, @"b", &good), @"<a (null) (null) 0 (null)><b (null) (null) 0 (null)>") && !good);

    NSPersonNameComponents *wolf = OWN([NSPersonNameComponents new]);
    [wolf setGivenName:@"Ada"];
    [wolf setFamilyName:@"Wolf"];
    [wolf setNickname:@"Addie"];
    MUST(SAME([NSPersonNameComponentsFormatter localizedStringFromPersonNameComponents:wolf style:0 options:0], @"Ada Wolf"));
    MUST(SAME([NSPersonNameComponentsFormatter localizedStringFromPersonNameComponents:wolf style:1 options:0], @"Addie"));
    MUST(SAME([NSPersonNameComponentsFormatter localizedStringFromPersonNameComponents:wolf style:4 options:0], @"AW") && SAME(wolf, OWN([wolf copy])));

    /* Memory that is lent is given back once, when nobody needs it. */
    static char lent[4] = "wolf";
    __block int back = 0;
    @autoreleasepool {
        NSData *data = OWN([[NSData alloc] initWithBytesNoCopy:lent length:4 deallocator:^(void *at, NSUInteger count) { back += at == lent && count == 4; }]);
        MUST([data length] == 4 && !back && !memcmp([data bytes], "wolf", 4));
    }
    MUST(back == 1);
    extern void (^const NSDataDeallocatorFree)(void *, NSUInteger);
    MUST([OWN([[NSData alloc] initWithBytesNoCopy:memset(malloc(9), 7, 9) length:9 deallocator:NSDataDeallocatorFree]) length] == 9);
}

int main(void)
{
    NSAutoreleasePool *pool = [NSAutoreleasePool new];
    patterns();
    trees();
    addresses();
    letters();
    money();
    days();
    gathered();
    drawn();
    marked();
    [pool drain];
    printf("reads: all is as it should be\n");
    return 62;
}
