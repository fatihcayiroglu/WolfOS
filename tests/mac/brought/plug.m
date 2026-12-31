#include "brought.h"
/* Its parent is in a framework that is there already. */
@interface Den : Fang
@end
@implementation Den
- (int)length { return [super length] * 10; }
@end
int plugged(void) { return ask_cunning(); }
__attribute__((constructor)) static void begin(void) { howl('b'); }
