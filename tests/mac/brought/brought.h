/* What the parts of an application say to each other (ADR-0580): two libraries, a
 * framework, a bundle that is loaded later, and the program. */
#include "../foundation.h"

void *dlopen(const char *, int);
char *dlerror(void);
int dlclose(void *);
int dladdr(const void *, void *);
void _dyld_register_func_for_add_image(void (*)(const void *, long));
unsigned _dyld_image_count(void);
const char *_dyld_get_image_name(unsigned);

Class NSClassFromString(NSString *);
@interface NSObject (Brought)
+ (BOOL)isSubclassOfClass:(Class)other;
@end
@interface NSArray (Brought)
- (BOOL)containsObject:(id)one;
@end

/* libhowl: who was there when, one letter each. */
void howl(char who);
const char *howled(void);
/* libpack, which passes on what libhowl has. */
int wolves(void);
void join(int more);
int *place_of_shared(void);
/* It has these too, and calls them by the program's if it brings its own. */
int cunning(void);
int ask_cunning(void);
/* Of a library that is not there. */
extern int nobody(void) __attribute__((weak_import));

@interface Fang : NSObject
+ (int)loaded;
- (int)length;
- (void)bite:(NSString *)whom;
@end
@interface NSString (Fang)
- (NSString *)bitten;
@end
