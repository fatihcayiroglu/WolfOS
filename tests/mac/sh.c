/* As much of a shell as Ninja needs, which gives each command to `sh -c`:
 * programs with words, one after the other with `&&`, and `> file`. Two words do
 * something themselves: `join OUT IN...` puts files together, and says which it
 * read in OUT.d as compilers do; `false` fails.
 * For scripts/qemu_desktop_mac_smoke.py. */
#include "mac.h"

static int join(int count, char **words)
{
    char name[256], bytes[512];
    snprintf(name, sizeof name, "%s.d", words[1]);
    FILE *out = fopen(words[1], "w"), *list = fopen(name, "w");
    if (count < 3 || !out || !list) return 1;
    fprintf(list, "%s:", words[1]);
    for (int n = 2; n < count; n++) {
        FILE *in = fopen(words[n], "r");
        if (!in) {
            fprintf(stderr, "join: %s: %s\n", words[n], strerror(errno));
            return 1;
        }
        for (size_t got; (got = fread(bytes, 1, sizeof bytes, in)) > 0;) fwrite(bytes, 1, got, out);
        fclose(in);
        fprintf(list, " %s", words[n]);
    }
    fputc('\n', list);
    return fclose(out) | fclose(list);
}

static int run(int count, char **words, const char *to)
{
    if (count == 0) return 0;
    if (strcmp(words[0], "false") == 0) return 1;
    int status;
    pid_t child = fork();
    if (child == 0) {
        if (to) {
            int file = open(to, O_WRONLY | O_CREAT | O_TRUNC, 0644);
            if (file < 0 || dup2(file, 1) < 0) _exit(1);
        }
        if (strcmp(words[0], "join") == 0) exit(join(count, words));
        execvp(words[0], words);
        fprintf(stderr, "sh: %s: %s\n", words[0], strerror(errno));
        _exit(127);
    }
    if (child < 0 || waitpid(child, &status, 0) != child) return 1;
    return status & 0x7f ? 128 + (status & 0x7f) : status >> 8;
}

int main(int count, char **words)
{
    if (count != 3 || strcmp(words[1], "-c") != 0) return 2;
    char *list[32], *rest = NULL, *to = NULL;
    int many = 0, status = 0, into = 0;
    for (char *word = strtok_r(words[2], " ", &rest); word; word = strtok_r(NULL, " ", &rest)) {
        if (strcmp(word, "&&") == 0) {
            list[many] = NULL;
            if ((status = run(many, list, to)) != 0) return status;
            many = 0;
            to = NULL;
        } else if (strcmp(word, ">") == 0) {
            into = 1;
        } else if (into) {
            to = word;
            into = 0;
        } else if (many < 31) {
            list[many++] = word;
        }
    }
    list[many] = NULL;
    return run(many, list, to);
}
