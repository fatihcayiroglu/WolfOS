/* WolfOS desktop application "today" (ADR-0433): the day and time where
 * the user is. `today NAME` also saves that line as data/today/NAME. Exits
 * 0, 1 if the machine has no clock, or 2 if the file was not saved. */
#include "wolfos.h"

int main(int argc, char **argv) {
    static const char *const days[] = { "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday" };
    struct wolf_date now;
    if (wolf_date_at(wolf_local_time(), &now)) {
        printf("today: this machine has no clock\n");
        return 1;
    }
    char line[40];
    int n = snprintf(line, sizeof line, "%s %04d-%02d-%02d %02d:%02d:%02d\n", days[now.weekday], now.year, now.month,
                     now.day, now.hour, now.minute, now.second);
    wolf_puts(line);
    if (argc < 2) return 0;
    i64 fd = wolf_create(argv[1], strlen(argv[1]));
    if (fd < 0 || wolf_write(fd, line, (size_t)n) != n || wolf_close(fd)) {
        printf("today: not saved\n");
        return 2;
    }
    return 0;
}
