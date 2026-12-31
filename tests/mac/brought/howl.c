#include "../mac.h"
static char all[32];
static int count;
void howl(char who) { if (count < 31) all[count++] = who; }
const char *howled(void) { return all; }
__attribute__((constructor)) static void begin(void) { howl('h'); }
