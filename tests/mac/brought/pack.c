#include "../mac.h"
void howl(char who);
/* Each thread has its own count, and the program has one of its own beside it. */
static __thread int count = 3;
static __thread char zeros[100];
/* Every part has this, and all use the first one's. */
__attribute__((weak)) int shared = 1;
__attribute__((weak)) int cunning(void) { return 1; }
int ask_cunning(void) { return cunning(); }
int *place_of_shared(void) { return &shared; }
int wolves(void) { return count + zeros[99]; }
void join(int more) { count += more; zeros[99]++; }
/* The program leaves this out, and goes on. */
__attribute__((constructor)) static void begin(int words, char **all) { howl(words > 0 && all[0] ? 'p' : '?'); }
