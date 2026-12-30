/* into FILE PROGRAM [WORDS]: what the program says goes into the file, as a
 * shell's `>` has it. For scripts/qemu_desktop_mac_smoke.py. */
#include "mac.h"

int main(int count, char **words)
{
    if (count < 3) return 2;
    int file = open(words[1], O_WRONLY | O_CREAT | O_TRUNC, 0644);
    if (file < 0 || dup2(file, 1) < 0 || close(file) < 0) return 3;
    execvp(words[2], words + 2);
    return 127;
}
