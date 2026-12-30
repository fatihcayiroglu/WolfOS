/* into FILE PROGRAM WORDS: the program, with what it says in a file. */
#include <fcntl.h>
#include <stdio.h>
#include <unistd.h>

int main(int count, char **words)
{
    if (count < 3) return 2;
    int file = open(words[1], O_CREAT | O_WRONLY | O_TRUNC, 0644);
    if (file < 0 || dup2(file, 1) < 0 || dup2(file, 2) < 0 || close(file) < 0) {
        perror(words[1]);
        return 2;
    }
    execvp(words[2], words + 2);
    perror(words[2]);
    return 127;
}
