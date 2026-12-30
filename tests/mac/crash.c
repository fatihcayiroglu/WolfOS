/* It writes where nothing is: only it may end by that. */
#include "mac.h"

int main(void)
{
    printf("crash: about to\n");
    fflush(stdout);
    *(volatile int *)8 = 1;
    return 0;
}
