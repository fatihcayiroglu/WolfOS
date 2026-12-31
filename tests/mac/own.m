/* A program whose own classes are arrays, tables, sets, texts and data
 * (ADR-0584): they say little, and the system does everything else with it.
 * Ends with 63. */
#include "foundation.h"

#define MUST(...) do { if (!(__VA_ARGS__)) { printf("own: line %d: %s\n", __LINE__, #__VA_ARGS__); wrong++; } } while (0)
#define OWN(x) [(x) autorelease]
#define SAME(a, b) [(a) isEqual:(b)]
static int wrong;

@interface NSArray (Here)
+ (id)arrayWithArray:(NSArray *)other;
- (id)firstObject;
- (id)lastObject;
- (BOOL)containsObject:(id)one;
- (NSUInteger)indexOfObject:(id)one;
- (NSArray *)arrayByAddingObject:(id)one;
- (NSArray *)subarrayWithRange:(NSRange)range;
- (NSArray *)sortedArrayUsingSelector:(SEL)by;
- (NSString *)componentsJoinedByString:(NSString *)by;
- (void)enumerateObjectsUsingBlock:(void (^)(id, NSUInteger, BOOL *))block;
- (id)objectEnumerator;
- (void)getObjects:(id *)to range:(NSRange)range;
- (BOOL)isEqualToArray:(NSArray *)other;
@end
@interface NSMutableArray (Here)
- (void)addObjectsFromArray:(NSArray *)other;
- (void)removeObject:(id)one;
- (void)exchangeObjectAtIndex:(NSUInteger)a withObjectAtIndex:(NSUInteger)b;
- (void)sortUsingSelector:(SEL)by;
- (void)insertObject:(id)one atIndex:(NSUInteger)at;
- (void)removeObjectAtIndex:(NSUInteger)at;
- (void)replaceObjectAtIndex:(NSUInteger)at withObject:(id)one;
- (void)removeAllObjects;
- (void)setObject:(id)one atIndexedSubscript:(NSUInteger)at;
@end
@interface NSDictionary (Here)
+ (id)dictionaryWithDictionary:(NSDictionary *)other;
- (NSArray *)allKeys;
- (NSArray *)allValues;
- (id)valueForKey:(NSString *)key;
- (id)keyEnumerator;
- (void)enumerateKeysAndObjectsUsingBlock:(void (^)(id, id, BOOL *))block;
@end
@interface NSMutableDictionary (Here)
- (void)addEntriesFromDictionary:(NSDictionary *)other;
- (void)removeObjectForKey:(id)key;
@end
@interface NSEnumerator : NSObject
- (id)nextObject;
- (NSArray *)allObjects;
@end
@interface NSSet : NSObject
- (NSUInteger)countByEnumeratingWithState:(NSFastEnumerationState *)state objects:(id *)room count:(NSUInteger)most;
+ (id)setWithArray:(NSArray *)all;
- (NSUInteger)count;
- (id)member:(id)one;
- (BOOL)containsObject:(id)one;
- (BOOL)isSubsetOfSet:(NSSet *)other;
- (NSArray *)allObjects;
- (NSEnumerator *)objectEnumerator;
@end
@interface NSData (Here)
+ (id)dataWithBytes:(const void *)at length:(NSUInteger)count;
- (NSData *)subdataWithRange:(NSRange)range;
- (void)getBytes:(void *)to length:(NSUInteger)count;
@end
@interface NSString (Here)
- (NSString *)uppercaseString;
- (NSString *)substringFromIndex:(NSUInteger)at;
- (NSRange)rangeOfString:(NSString *)what;
@end

@interface NSString (More)
- (unichar)characterAtIndex:(NSUInteger)at;
@end
@interface NSMutableString (More)
- (void)insertString:(NSString *)one atIndex:(NSUInteger)at;
- (void)deleteCharactersInRange:(NSRange)range;
- (void)setString:(NSString *)all;
- (void)replaceCharactersInRange:(NSRange)range withString:(NSString *)by;
- (NSUInteger)replaceOccurrencesOfString:(NSString *)what withString:(NSString *)by options:(NSUInteger)how range:(NSRange)range;
@end
@interface NSMutableData : NSData
- (void *)mutableBytes;
- (void)appendBytes:(const void *)at length:(NSUInteger)count;
- (void)appendData:(NSData *)more;
- (void)replaceBytesInRange:(NSRange)range withBytes:(const void *)by;
- (void)increaseLengthBy:(NSUInteger)by;
@end
@interface NSAttributedString (More)
- (NSString *)string;
- (NSUInteger)length;
- (id)initWithString:(NSString *)all;
- (NSDictionary *)attributesAtIndex:(NSUInteger)at effectiveRange:(NSRange *)range;
- (id)attribute:(NSString *)key atIndex:(NSUInteger)at effectiveRange:(NSRange *)range;
- (id)attribute:(NSString *)key atIndex:(NSUInteger)at longestEffectiveRange:(NSRange *)range inRange:(NSRange)within;
- (NSAttributedString *)attributedSubstringFromRange:(NSRange)range;
@end
@interface NSMutableAttributedString (More)
- (void)replaceCharactersInRange:(NSRange)range withString:(NSString *)by;
- (void)setAttributes:(NSDictionary *)looks range:(NSRange)range;
- (void)addAttribute:(NSString *)key value:(id)value range:(NSRange)range;
- (void)removeAttribute:(NSString *)key range:(NSRange)range;
- (void)appendAttributedString:(NSAttributedString *)more;
- (void)deleteCharactersInRange:(NSRange)range;
- (void)setAttributedString:(NSAttributedString *)all;
- (void)beginEditing;
- (void)endEditing;
@end
@interface NSTextStorage : NSMutableAttributedString
- (void)setDelegate:(id)to;
- (void)edited:(NSUInteger)what range:(NSRange)range changeInLength:(NSInteger)by;
- (void)processEditing;
- (NSRange)editedRange;
- (NSUInteger)editedMask;
- (NSInteger)changeInLength;
@end

/* Numbers from 0 on. */
@interface Numbers : NSArray { NSUInteger most; }
@end
@implementation Numbers
- (id)initTo:(NSUInteger)count { if ((self = [super init])) most = count; return self; }
- (NSUInteger)count { return most; }
- (id)objectAtIndex:(NSUInteger)at { return @((int)at); }
@end
/* One that changes, over another. */
@interface Told : NSMutableArray { NSMutableArray *in; int told; }
- (int)told;
@end
@implementation Told
- (id)init { if ((self = [super init])) in = [NSMutableArray new]; return self; }
- (void)dealloc { [in release]; [super dealloc]; }
- (int)told { return told; }
- (NSUInteger)count { return [in count]; }
- (id)objectAtIndex:(NSUInteger)at { return in[at]; }
- (void)insertObject:(id)one atIndex:(NSUInteger)at { told++; [in insertObject:one atIndex:at]; }
- (void)removeObjectAtIndex:(NSUInteger)at { told++; [in removeObjectAtIndex:at]; }
- (void)addObject:(id)one { told++; [in addObject:one]; }
- (void)removeLastObject { told++; [in removeObjectAtIndex:[in count] - 1]; }
- (void)replaceObjectAtIndex:(NSUInteger)at withObject:(id)one { told++; [in replaceObjectAtIndex:at withObject:one]; }
@end
/* Each digit's square. */
@interface Squares : NSDictionary
@end
@implementation Squares
- (NSUInteger)count { return 4; }
- (id)objectForKey:(id)key { int n = [key intValue]; return n < 4 ? @(n * n) : nil; }
- (NSEnumerator *)keyEnumerator { return [OWN([[Numbers alloc] initTo:4]) objectEnumerator]; }
@end
@interface Kept : NSMutableDictionary { NSMutableDictionary *in; int told; }
- (int)told;
@end
@implementation Kept
- (id)init { if ((self = [super init])) in = [NSMutableDictionary new]; return self; }
- (void)dealloc { [in release]; [super dealloc]; }
- (int)told { return told; }
- (NSUInteger)count { return [in count]; }
- (id)objectForKey:(id)key { return in[key]; }
- (NSEnumerator *)keyEnumerator { return [in keyEnumerator]; }
- (void)setObject:(id)one forKey:(id)key { told++; in[key] = one; }
- (void)removeObjectForKey:(id)key { told++; [in removeObjectForKey:key]; }
@end
@interface Even : NSSet
@end
@implementation Even
- (NSUInteger)count { return 3; }
- (id)member:(id)one { int n = [one intValue]; return n % 2 || n > 5 ? nil : one; }
- (NSEnumerator *)objectEnumerator { return [@[@0, @2, @4] objectEnumerator]; }
@end
@interface Howl : NSString
@end
@implementation Howl
- (NSUInteger)length { return 5; }
- (unichar)characterAtIndex:(NSUInteger)at { return "aoooh"[at]; }
@end
@interface Four : NSData
@end
@implementation Four
- (NSUInteger)length { return 4; }
- (const void *)bytes { return "wolf"; }
@end

/* Texts, data and looks that change. */
@interface Line : NSMutableString { NSMutableString *in; int told; }
- (int)told;
@end
@implementation Line
- (id)init { if ((self = [super init])) in = [NSMutableString new]; return self; }
- (void)dealloc { [in release]; [super dealloc]; }
- (int)told { return told; }
- (NSUInteger)length { return [in length]; }
- (unichar)characterAtIndex:(NSUInteger)at { return [in characterAtIndex:at]; }
- (void)replaceCharactersInRange:(NSRange)range withString:(NSString *)by { told++; [in replaceCharactersInRange:range withString:by]; }
@end
@interface Room : NSMutableData { char room[64]; NSUInteger count; }
@end
@implementation Room
- (NSUInteger)length { return count; }
- (const void *)bytes { return room; }
- (void *)mutableBytes { return room; }
- (void)setLength:(NSUInteger)n { if (n > count) memset(room + count, 0, n - count); count = n; }
@end
@interface Code : NSTextStorage { NSMutableAttributedString *in; @public int told; NSRange seen; NSInteger longer; }
@end
@implementation Code
- (id)init { if ((self = [super init])) in = [NSMutableAttributedString new]; return self; }
- (void)dealloc { [in release]; [super dealloc]; }
- (NSString *)string { return [in string]; }
- (NSDictionary *)attributesAtIndex:(NSUInteger)at effectiveRange:(NSRange *)range { return [in attributesAtIndex:at effectiveRange:range]; }
- (void)replaceCharactersInRange:(NSRange)range withString:(NSString *)by
{
    [in replaceCharactersInRange:range withString:by];
    [self edited:2 range:range changeInLength:(NSInteger)[by length] - (NSInteger)range.length];
}
- (void)setAttributes:(NSDictionary *)looks range:(NSRange)range { [in setAttributes:looks range:range]; [self edited:1 range:range changeInLength:0]; }
/* Every number is red. */
- (void)processEditing
{
    told++, seen = [self editedRange], longer = [self changeInLength];
    NSString *all = [self string];
    for (NSUInteger n = 0; n < [all length]; n++)
        if ([all characterAtIndex:n] - '0' < 10u)
            [self addAttribute:@"ink" value:@"red" range:NSMakeRange(n, 1)];
        else
            [self removeAttribute:@"ink" range:NSMakeRange(n, 1)];
    [super processEditing];
}
@end
@interface Listener : NSObject { @public int will, did; NSUInteger mask; }
@end
@implementation Listener
- (void)textStorage:(NSTextStorage *)of willProcessEditing:(NSUInteger)what range:(NSRange)range changeInLength:(NSInteger)by { (void)of, (void)what, (void)range, (void)by; will++; }
- (void)textStorageDidProcessEditing:(NSNotification *)note { did++; mask = [[note object] editedMask]; }
@end

int main(void)
{
    @autoreleasepool {
        NSArray *n = OWN([[Numbers alloc] initTo:40]);
        MUST(SAME([n firstObject], @0) && SAME([n lastObject], @39) && [n containsObject:@7] && ![n containsObject:@40] && [n indexOfObject:@9] == 9);
        int sum = 0;
        for (NSNumber *one in n)
            sum += [one intValue];
        MUST(sum == 780);
        __block int blocks = 0;
        [n enumerateObjectsUsingBlock:^(id one, NSUInteger at, BOOL *stop) { blocks += [one intValue]; *stop = at == 9; }];
        MUST(blocks == 45);
        MUST([[n arrayByAddingObject:@"x"] count] == 41 && SAME([n subarrayWithRange:NSMakeRange(3, 2)], (@[@3, @4])) && SAME([[n objectEnumerator] nextObject], @0));
        NSArray *few = OWN([[Numbers alloc] initTo:3]);
        MUST(SAME(few, (@[@0, @1, @2])) && SAME((@[@0, @1, @2]), few) && [few hash] == [@[@0, @1, @2] hash] && SAME([few componentsJoinedByString:@"-"], @"0-1-2") && SAME(few[1], @1));
        MUST(SAME([NSArray arrayWithArray:few], few) && SAME(OWN([few copy]), few) && SAME(OWN([few mutableCopy]), few) && SAME([few description], ([@[@0, @1, @2] description])));
        id got[2];
        [few getObjects:got range:NSMakeRange(1, 2)];
        MUST(SAME(got[1], @2));

        Told *told = OWN([Told new]);
        [told addObjectsFromArray:@[@"c", @"a", @"b"]];
        MUST([told told] == 3 && [told count] == 3 && SAME(told, (@[@"c", @"a", @"b"])));
        [told sortUsingSelector:@selector(compare:)];
        MUST([told told] > 3 && SAME(told, (@[@"a", @"b", @"c"])));
        int before = [told told];
        [told removeObject:@"b"];
        [told exchangeObjectAtIndex:0 withObjectAtIndex:1];
        told[0] = @"d";
        MUST([told told] >= before + 3 && SAME(told, (@[@"d", @"a"])));
        [told removeAllObjects];
        MUST(![told count] && ![told lastObject]);

        NSDictionary *squares = OWN([Squares new]);
        MUST(SAME(squares[@3], @9) && !squares[@4] && [[squares allKeys] count] == 4 && SAME([[squares allValues] lastObject], @9));
        MUST(SAME(squares, (@{@0: @0, @1: @1, @2: @4, @3: @9})) && SAME((@{@0: @0, @1: @1, @2: @4, @3: @9}), squares));
        sum = 0;
        for (NSNumber *key in squares)
            sum += [key intValue];
        __block int all = 0;
        [squares enumerateKeysAndObjectsUsingBlock:^(id key, id one, BOOL *stop) { (void)key, (void)stop; all += [one intValue]; }];
        MUST(sum == 6 && all == 14 && [OWN([squares mutableCopy]) count] == 4 && [[NSDictionary dictionaryWithDictionary:squares] count] == 4);

        Kept *keeps = OWN([Kept new]);
        keeps[@"a"] = @1;
        [keeps addEntriesFromDictionary:@{@"b": @2, @"c": @3}];
        [keeps removeObjectForKey:@"a"];
        MUST([keeps told] == 4 && SAME(keeps, (@{@"b": @2, @"c": @3})) && SAME([keeps valueForKey:@"c"], @3));

        NSSet *even = OWN([Even new]);
        MUST([even containsObject:@2] && ![even containsObject:@3] && [[even allObjects] count] == 3 && SAME(even, ([NSSet setWithArray:@[@4, @2, @0]])) && [even isSubsetOfSet:[NSSet setWithArray:n]]);
        sum = 0;
        for (NSNumber *one in even)
            sum += [one intValue];
        MUST(sum == 6);

        NSString *howl = OWN([Howl new]);
        MUST(SAME(howl, @"aoooh") && SAME(@"aoooh", howl) && [howl hash] == [@"aoooh" hash] && SAME([howl uppercaseString], @"AOOOH") && [howl rangeOfString:@"oh"].location == 3);
        MUST(!strcmp([howl UTF8String], "aoooh") && SAME([howl substringFromIndex:3], @"oh") && SAME(([NSString stringWithFormat:@"%@!", howl]), @"aoooh!") && SAME((@{@"aoooh": @1})[howl], @1));

        NSData *four = OWN([Four new]);
        char bytes[3] = "";
        [four getBytes:bytes length:2];
        MUST(SAME(four, [NSData dataWithBytes:"wolf" length:4]) && SAME([NSData dataWithBytes:"wolf" length:4], four) && !strcmp(bytes, "wo") && [[four subdataWithRange:NSMakeRange(1, 3)] length] == 3);
    }
    @autoreleasepool {
        Line *line = OWN([Line new]);
        [line appendString:@"one two"];
        [line appendFormat:@" %d", 3];
        [line insertString:@">" atIndex:0];
        MUST([line told] == 3 && SAME(line, @">one two 3"));
        [line deleteCharactersInRange:NSMakeRange(0, 1)];
        MUST([line replaceOccurrencesOfString:@"o" withString:@"00" options:0 range:NSMakeRange(0, [line length])] == 2 && SAME(line, @"00ne tw00 3"));
        [line setString:@"end"];
        MUST(SAME(line, @"end") && [line length] == 3 && [line told] == 6);

        Room *room = OWN([Room new]);
        [room appendBytes:"wolf" length:4];
        [room appendData:[NSData dataWithBytes:"den" length:3]];
        [room replaceBytesInRange:NSMakeRange(4, 1) withBytes:"D"];
        [room increaseLengthBy:1];
        MUST([room length] == 8 && !memcmp([room bytes], "wolfDen", 8));

        Code *code = OWN([Code new]);
        Listener *to = OWN([Listener new]);
        [code setDelegate:to];
        [code replaceCharactersInRange:NSMakeRange(0, 0) withString:@"a = 12"];
        MUST(code->told == 1 && to->will == 1 && to->did == 1 && to->mask == 3 && SAME([code string], @"a = 12") && [code length] == 6);
        NSRange here;
        MUST(SAME([code attribute:@"ink" atIndex:5 longestEffectiveRange:&here inRange:NSMakeRange(0, 6)], @"red") && here.location == 4 && here.length == 2 && ![code attribute:@"ink" atIndex:0 effectiveRange:0]);
        [code beginEditing];
        [code appendAttributedString:OWN([[NSAttributedString alloc] initWithString:@"+3"])];
        [code deleteCharactersInRange:NSMakeRange(0, 2)];
        [code endEditing];
        MUST(code->told == 2 && SAME([code string], @"= 12+3") && code->longer == 0 && code->seen.location == 0 && code->seen.length == 6);
        MUST(SAME([code attribute:@"ink" atIndex:5 effectiveRange:0], @"red") && ![code attribute:@"ink" atIndex:4 effectiveRange:0]);
        [code setAttributedString:OWN([[NSAttributedString alloc] initWithString:@"7"])];
        MUST(SAME([code string], @"7") && SAME([[code attributedSubstringFromRange:NSMakeRange(0, 1)] attribute:@"ink" atIndex:0 effectiveRange:0], @"red"));
    }
    printf("own: %s\n", wrong ? "not all is as it should be" : "all is as it should be");
    return wrong ? 1 : 63;
}
