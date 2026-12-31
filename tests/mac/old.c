/* A program that begins as those before macOS 10.8 did: with a piece of its own that
 * finds the words on the stack and calls `main` (ADR-0582). Ends with 57. */
#include "mac.h"

__asm__(".globl start\nstart:\n pushq $0\n movq %rsp, %rbp\n andq $-16, %rsp\n leaq 8(%rbp), %rdi\n callq _begin\n hlt\n");

int main(int count, char **words, char **around, char **apple)
{
    if (count != 3 || strcmp(words[1], "gray") || strcmp(words[2], "wolf") || words[3])
        return 1;
    while (*around && strncmp(*around, "HOME=", 5))
        around++;
    if (!*around || !*apple || strncmp(*apple, "executable_path=", 16))
        return 2;
    printf("old: as it should be\n");
    return 57;
}

__attribute__((used)) void begin(long *words)
{
    char **list = (char **)words + 1, **around = list + *words + 1, **apple = around;
    while (*apple++)
        ;
    exit(main((int)*words, list, around, apple));
}
