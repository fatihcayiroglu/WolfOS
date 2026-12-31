/* An application in its folder (ADR-0569): what its `Info.plist`, its own files and
 * the person's language give it, and what it keeps between two runs. The first run
 * ends with 52, the next ones with 53. */
#include "foundation.h"

#define MUST(...) do { if (!(__VA_ARGS__)) { fprintf(stderr, "bundle: line %d: %s\n", __LINE__, #__VA_ARGS__); _exit(1); } } while (0)
#define SAME(a, b) [(a) isEqualToString:(b)]

static void folder(void)
{
    NSBundle *own = [NSBundle mainBundle];
    MUST(SAME([[own bundlePath] lastPathComponent], @"Wolf Den.app"));
    MUST(SAME([own resourcePath], [[own bundlePath] stringByAppendingPathComponent:@"Contents/Resources"]));
    MUST(SAME([own executablePath], [[own bundlePath] stringByAppendingPathComponent:@"Contents/MacOS/den"]));
    MUST(SAME([own bundleIdentifier], @"org.wolfos.den") && [NSBundle bundleWithIdentifier:@"org.wolfos.den"] == own);
    MUST([NSBundle bundleWithIdentifier:@"org.wolfos.none"] == nil && [NSBundle bundleWithPath:@"/none"] == nil);
    MUST(SAME([own objectForInfoDictionaryKey:@"CFBundleName"], @"Den") && [own objectForInfoDictionaryKey:@"None"] == nil);
    MUST([[own infoDictionary][@"Wolves"] intValue] == 3 && [[own infoDictionary][@"Howls"] boolValue]);
    /* One by its path is as the own one. */
    NSBundle *other = [NSBundle bundleWithPath:[own bundlePath]];
    MUST(other != nil && SAME([other bundleIdentifier], @"org.wolfos.den") && SAME([other executablePath], [own executablePath]));
    /* Files: any, of a language, in a folder, and none. */
    MUST(SAME([own pathForResource:@"poem" ofType:@"txt"], [[own resourcePath] stringByAppendingPathComponent:@"poem.txt"]));
    MUST(SAME([own pathForResource:@"poem.txt" ofType:nil], [[own resourcePath] stringByAppendingPathComponent:@"poem.txt"]));
    MUST([[own pathForResource:@"Localizable" ofType:@"strings"] hasPrefix:[[own resourcePath] stringByAppendingPathComponent:@"en.lproj"]]);
    MUST([own pathForResource:@"deep" ofType:@"txt" inDirectory:@"more"] != nil && [own pathForResource:@"deep" ofType:@"txt"] == nil);
    /* Words in the person's language, and what is said for one that is not there. */
    MUST(SAME([own localizedStringForKey:@"HOWL" value:nil table:nil], @"Howl \"loud\"\n\u015f"));
    MUST(SAME([own localizedStringForKey:@"NONE" value:nil table:nil], @"NONE"));
    MUST(SAME([own localizedStringForKey:@"NONE" value:@"other" table:@"Nowhere"], @"other"));
}

static void lists(void)
{
    NSDictionary *all = @{@"name" : @"A & B <c>", @"list" : @[ @1, @2.5, @YES, @"\u011f" ], @"in" : @{@"none" : @""}};
    NSUInteger format = 0;
    NSData *data = [NSPropertyListSerialization dataWithPropertyList:all format:100 options:0 error:NULL];
    NSDictionary *again = [NSPropertyListSerialization propertyListWithData:data options:0 format:&format error:NULL];
    MUST(format == 100 && [again isEqualToDictionary:all] && SAME(again[@"name"], @"A & B <c>"));
    NSError *error = nil;
    MUST([NSPropertyListSerialization dataWithPropertyList:@{@"o" : [NSObject class]} format:100 options:0 error:&error] == nil && error != nil);
    MUST(![NSPropertyListSerialization propertyList:@[ [NSObject class] ] isValidForFormat:100]);
    NSString *file = @"/tmp/den.plist";
    MUST([all writeToFile:file atomically:YES] && [[NSDictionary dictionaryWithContentsOfFile:file] isEqualToDictionary:all]);
    MUST([NSDictionary dictionaryWithContentsOfFile:[[NSBundle mainBundle] pathForResource:@"poem" ofType:@"txt"]] == nil);
}

static NSInteger kept(void)
{
    NSUserDefaults *chosen = [NSUserDefaults standardUserDefaults];
    [chosen registerDefaults:@{@"runs" : @40, @"colour" : @"grey"}];
    NSInteger runs = [chosen integerForKey:@"runs"];
    /* Said by the program and not chosen: so it is not kept. */
    MUST(SAME([chosen stringForKey:@"colour"], @"grey") && [chosen objectForKey:@"none"] == nil);
    if (runs != 40)
        MUST(SAME([chosen stringForKey:@"last"], @"wolf"));
    [chosen setInteger:runs + 1 forKey:@"runs"];
    [chosen setObject:@"wolf" forKey:@"last"];
    return runs;
}

int main(void)
{
    @autoreleasepool {
        folder();
        lists();
        NSInteger runs = kept();
        puts("bundle: as it should be");
        /* What was chosen last is kept without `synchronize`. */
        return runs == 40 ? 52 : 53;
    }
}
