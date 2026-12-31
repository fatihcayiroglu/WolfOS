#include "brought.h"
static int length;
@implementation Fang
+ (void)load { howl('l'); length = 4; }
+ (int)loaded { return length; }
- (int)length { return wolves(); }
- (void)bite:(NSString *)whom { @throw [NSException exceptionWithName:@"Bitten" reason:whom userInfo:nil]; }
@end
@implementation NSString (Fang)
- (NSString *)bitten { return [self stringByAppendingString:@"!"]; }
@end
__attribute__((constructor)) static void begin(void) { howl('f'); }
