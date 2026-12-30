/* A program that breaks its own memory, and nothing handles it. */
#include <stdio.h>
int main(void)
{
    puts("crash: now");
    fflush(stdout);
    *(volatile int *)16 = 1;
    return 0;
}
