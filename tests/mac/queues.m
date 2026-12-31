/* `dispatch` by its rules: what is alone, who waits for whom, times, files and signals
 * (ADR-0584). Ends with 61. */
#include "foundation.h"

#define MUST(what) do { if (!(what)) { printf("queues: line %d: %s (errno %d)\n", __LINE__, #what, errno); exit(__LINE__ & 0x7f ? __LINE__ & 0x7f : 1); } } while (0)

typedef unsigned long uintptr_t;
typedef _Bool bool;
typedef struct source *dispatch_source_t;
typedef struct data *dispatch_data_t;
typedef struct io *dispatch_io_t;
typedef struct kind { int one; } kind;
typedef void (^work)(void);
typedef void (*call)(void *);
#define NEVER (~0ULL)
#define SECOND 1000000000LL
extern kind _dispatch_source_type_timer, _dispatch_source_type_read, _dispatch_source_type_write, _dispatch_source_type_signal, _dispatch_source_type_data_add, _dispatch_source_type_data_or, _dispatch_source_type_vnode;
extern struct queue_attr _dispatch_queue_attr_concurrent;
extern const work _dispatch_data_destructor_free;
extern struct data _dispatch_data_empty;
uint64_t dispatch_time(uint64_t, int64_t), dispatch_walltime(const void *, int64_t);
void dispatch_after(uint64_t, dispatch_queue_t, work), dispatch_retain(void *);
void dispatch_barrier_async(dispatch_queue_t, work), dispatch_barrier_sync(dispatch_queue_t, work), dispatch_apply(size_t, dispatch_queue_t, void (^)(size_t));
void dispatch_suspend(void *), dispatch_resume(void *), dispatch_activate(void *), dispatch_set_target_queue(void *, dispatch_queue_t);
void dispatch_queue_set_specific(dispatch_queue_t, const void *, void *, call), dispatch_set_context(void *, void *), dispatch_set_finalizer_f(void *, call);
void *dispatch_get_specific(const void *), *dispatch_queue_get_specific(dispatch_queue_t, const void *), *dispatch_get_context(void *);
const char *dispatch_queue_get_label(dispatch_queue_t);
void dispatch_assert_queue(dispatch_queue_t), dispatch_assert_queue_not(dispatch_queue_t);
void *dispatch_queue_attr_make_initially_inactive(void *), *dispatch_queue_attr_make_with_qos_class(void *, unsigned, int);
dispatch_queue_t dispatch_queue_create_with_target(const char *, void *, dispatch_queue_t) __asm("_dispatch_queue_create_with_target$V2");
unsigned dispatch_queue_get_qos_class(dispatch_queue_t, int *);
dispatch_source_t dispatch_source_create(kind *, uintptr_t, uintptr_t, dispatch_queue_t);
void dispatch_source_set_event_handler(dispatch_source_t, work), dispatch_source_set_cancel_handler(dispatch_source_t, work), dispatch_source_set_event_handler_f(dispatch_source_t, call);
void dispatch_source_set_registration_handler(dispatch_source_t, work), dispatch_source_set_timer(dispatch_source_t, uint64_t, uint64_t, uint64_t), dispatch_source_cancel(dispatch_source_t);
void dispatch_source_merge_data(dispatch_source_t, uintptr_t);
uintptr_t dispatch_source_get_data(dispatch_source_t), dispatch_source_get_handle(dispatch_source_t);
long dispatch_source_testcancel(dispatch_source_t);
work dispatch_block_create(unsigned long, work);
void dispatch_block_cancel(work), dispatch_block_notify(work, dispatch_queue_t, work);
long dispatch_block_wait(work, uint64_t), dispatch_block_testcancel(work);
dispatch_data_t dispatch_data_create(const void *, size_t, dispatch_queue_t, work), dispatch_data_create_concat(dispatch_data_t, dispatch_data_t), dispatch_data_create_subrange(dispatch_data_t, size_t, size_t);
dispatch_data_t dispatch_data_create_map(dispatch_data_t, const void **, size_t *);
size_t dispatch_data_get_size(dispatch_data_t);
bool dispatch_data_apply(dispatch_data_t, bool (^)(dispatch_data_t, size_t, const void *, size_t));
dispatch_io_t dispatch_io_create(unsigned long, int, dispatch_queue_t, void (^)(int)), dispatch_io_create_with_path(unsigned long, const char *, int, unsigned, dispatch_queue_t, void (^)(int));
void dispatch_io_read(dispatch_io_t, long long, size_t, dispatch_queue_t, void (^)(bool, dispatch_data_t, int)), dispatch_io_write(dispatch_io_t, long long, dispatch_data_t, dispatch_queue_t, void (^)(bool, dispatch_data_t, int));
void dispatch_io_close(dispatch_io_t, unsigned long), dispatch_read(int, size_t, dispatch_queue_t, void (^)(dispatch_data_t, int)), dispatch_write(int, dispatch_data_t, dispatch_queue_t, void (^)(dispatch_data_t, int));

void (*signal(int, void (*)(int)))(int);
#define SIG_IGN ((void (*)(int))1)
@interface NSString (Here)
- (NSData *)dataUsingEncoding:(NSUInteger)encoding;
@end

#define SOON dispatch_time(0, 10 * SECOND)
#define WAIT(for) MUST(dispatch_semaphore_wait(for, SOON) == 0)

static void rules(void)
{
    /* Those who read go at once, and who writes is alone: the two halves never differ. */
    dispatch_queue_t all = dispatch_queue_create("wolf.pack", &_dispatch_queue_attr_concurrent);
    MUST(strcmp(dispatch_queue_get_label(all), "wolf.pack") == 0);
    __block long a = 0, b = 0;
    __block _Atomic int wrong = 0, most = 0, now = 0;
    dispatch_group_t group = dispatch_group_create();
    for (int n = 0; n < 300; n++) {
        if (n % 10 == 0)
            dispatch_barrier_async(all, ^{ wrong += now != 0; a++; usleep(50); b++; });
        else
            dispatch_group_async(group, all, ^{ int here = ++now;
                if (here > most) most = here;
                if (a != b) wrong++;
                usleep(200);
                now--;
            });
    }
    dispatch_barrier_sync(all, ^{ MUST(a == 30 && b == 30 && now == 0); });
    MUST(wrong == 0 && most > 1);
    MUST(dispatch_group_wait(group, 0) == 0);

    /* In their order, whoever asks and however. */
    dispatch_queue_t one = dispatch_queue_create("wolf.one", NULL);
    __block int order = 0;
    for (int n = 0; n < 100; n++) {
        if (n % 7 == 6)
            dispatch_sync(one, ^{ order = order == n ? n + 1 : -1000; });
        else
            dispatch_async(one, ^{ order = order == n ? n + 1 : -1000; });
    }
    dispatch_sync(one, ^{ MUST(order == 100); });

    /* Two that a third does the work of are never at once. */
    dispatch_queue_t left = dispatch_queue_create_with_target("left", NULL, one), right = dispatch_queue_create_with_target("right", &_dispatch_queue_attr_concurrent, one);
    static char key, other;
    static int freed;
    dispatch_queue_set_specific(one, &key, "den", NULL);
    __block _Atomic int inside = 0;
    for (int n = 0; n < 60; n++)
        dispatch_group_async(group, n % 2 ? left : right, ^{ wrong += inside++ != 0; usleep(20); inside--; wrong += !dispatch_get_specific(&key) || dispatch_get_specific(&other); });
    dispatch_sync(left, ^{
        MUST(strcmp(dispatch_get_specific(&key), "den") == 0 && strcmp(dispatch_queue_get_label(NULL), "left") == 0);
        dispatch_assert_queue(one);
        dispatch_assert_queue(left);
        dispatch_assert_queue_not(right);
        wrong += inside++ != 0;
        inside--;
    });
    MUST(dispatch_group_wait(group, SOON) == 0 && wrong == 0);
    MUST(!dispatch_get_specific(&key) && !dispatch_queue_get_specific(left, &key));

    /* Nothing begins while it is stopped, or before it is told to. */
    dispatch_semaphore_t rings = dispatch_semaphore_create(0);
    dispatch_suspend(one);
    dispatch_async(one, ^{ dispatch_semaphore_signal(rings); });
    MUST(dispatch_semaphore_wait(rings, dispatch_time(0, SECOND / 20)) != 0);
    dispatch_resume(one);
    WAIT(rings);
    dispatch_queue_t late = dispatch_queue_create("late", dispatch_queue_attr_make_with_qos_class(dispatch_queue_attr_make_initially_inactive(&_dispatch_queue_attr_concurrent), 0x19, 0));
    MUST(dispatch_queue_get_qos_class(late, NULL) == 0x19 && dispatch_queue_get_qos_class(one, NULL) == 0x15);
    dispatch_async(late, ^{ dispatch_semaphore_signal(rings); });
    MUST(dispatch_semaphore_wait(rings, dispatch_time(0, SECOND / 20)) != 0);
    dispatch_activate(late);
    WAIT(rings);

    /* More that wait for each other than there are hands. */
    dispatch_semaphore_t gate = dispatch_semaphore_create(0);
    for (int n = 0; n < 24; n++)
        dispatch_group_async(group, dispatch_get_global_queue(0, 0), ^{ if (dispatch_semaphore_wait(gate, SOON)) wrong++; });
    dispatch_group_async(group, dispatch_get_global_queue(0, 0), ^{ for (int n = 0; n < 24; n++) dispatch_semaphore_signal(gate); });
    MUST(dispatch_group_wait(group, SOON) == 0 && wrong == 0);

    __block _Atomic long sum = 0;
    dispatch_apply(1000, all, ^(size_t n) { sum += n; });
    dispatch_apply(10, NULL, ^(size_t n) { sum += n; });
    dispatch_apply(10, one, ^(size_t n) { sum = sum * 1 + n; });
    MUST(sum == 499500 + 90);

    /* What is kept with one is given back when it goes. */
    dispatch_queue_t gone = dispatch_queue_create("gone", NULL);
    dispatch_set_context(gone, &freed);
    MUST(dispatch_get_context(gone) == &freed);
    extern void give_back(void *);
    dispatch_set_finalizer_f(gone, give_back);
    dispatch_async(gone, ^{});
    dispatch_release(gone);
    for (int n = 0; n < 1000 && !freed; n++)
        usleep(1000);
    MUST(freed == 1);
    for (int n = 0; n < 5; n++)
        dispatch_release(((dispatch_queue_t[]){all, one, left, right, late})[n]);
    dispatch_release(group);
}
void give_back(void *what)
{
    ++*(int *)what;
}

static void sources(void)
{
    dispatch_queue_t queue = dispatch_queue_create("sources", NULL);
    dispatch_semaphore_t rings = dispatch_semaphore_create(0);
    __block int ticks = 0, first = 0;
    dispatch_source_t timer = dispatch_source_create(&_dispatch_source_type_timer, 0, 0, queue);
    dispatch_source_set_timer(timer, dispatch_time(0, SECOND / 100), SECOND / 100, 0);
    dispatch_source_set_registration_handler(timer, ^{ first = ticks == 0; });
    dispatch_source_set_event_handler(timer, ^{
        ticks += dispatch_source_get_data(timer);
        if (ticks >= 5)
            dispatch_source_cancel(timer);
    });
    dispatch_source_set_cancel_handler(timer, ^{ dispatch_semaphore_signal(rings); });
    dispatch_resume(timer);
    WAIT(rings);
    int then = ticks;
    usleep(40000);
    MUST(first && ticks == then && dispatch_source_testcancel(timer));
    dispatch_release(timer);
    timer = dispatch_source_create(&_dispatch_source_type_timer, 0, 0, queue);
    dispatch_source_set_timer(timer, dispatch_walltime(NULL, SECOND / 50), NEVER, 0);
    dispatch_source_set_event_handler(timer, ^{ dispatch_semaphore_signal(rings); });
    dispatch_activate(timer);
    WAIT(rings);
    MUST(dispatch_semaphore_wait(rings, dispatch_time(0, SECOND / 20)) != 0);
    dispatch_release(timer);

    /* As often as there is something, and at the end too. */
    static int two[2];
    MUST(pipe(two) == 0);
    static char got[16];
    dispatch_source_t ear = dispatch_source_create(&_dispatch_source_type_read, two[0], 0, queue);
    MUST(ear && dispatch_source_get_handle(ear) == (uintptr_t)two[0]);
    dispatch_source_set_event_handler(ear, ^{
        size_t count = dispatch_source_get_data(ear);
        if (count == 0)
            dispatch_source_cancel(ear);
        else
            read(two[0], got + strlen(got), count);
        dispatch_semaphore_signal(rings);
    });
    dispatch_source_set_cancel_handler(ear, ^{ close(two[0]); dispatch_semaphore_signal(rings); });
    dispatch_resume(ear);
    for (int n = 0; n < 3; n++) {
        write(two[1], &"howl"[n], 1);
        WAIT(rings);
    }
    MUST(strcmp(got, "how") == 0);
    close(two[1]);
    WAIT(rings);
    WAIT(rings);
    dispatch_release(ear);
    MUST(!dispatch_source_create(&_dispatch_source_type_read, 999, 0, queue));
    MUST(!dispatch_source_create(&_dispatch_source_type_vnode, 0, 0, queue));

    signal(SIGUSR1, SIG_IGN);
    __block int came = 0;
    dispatch_source_t bell = dispatch_source_create(&_dispatch_source_type_signal, SIGUSR1, 0, queue);
    dispatch_source_set_event_handler(bell, ^{ came += dispatch_source_get_data(bell); dispatch_semaphore_signal(rings); });
    dispatch_resume(bell);
    kill(getpid(), SIGUSR1);
    WAIT(rings);
    MUST(came == 1);
    dispatch_source_cancel(bell);
    dispatch_release(bell);

    /* What is told while it cannot be heard is told at once later. */
    __block unsigned long sum = 0;
    __block int times = 0;
    dispatch_source_t add = dispatch_source_create(&_dispatch_source_type_data_add, 0, 0, queue);
    dispatch_source_set_event_handler(add, ^{ sum += dispatch_source_get_data(add); times++; });
    dispatch_resume(add);
    dispatch_suspend(add);
    for (int n = 1; n <= 100; n++)
        dispatch_source_merge_data(add, n);
    MUST(sum == 0);
    dispatch_resume(add);
    for (int n = 0; n < 1000 && !sum; n++)
        usleep(1000);
    dispatch_sync(queue, ^{ MUST(sum == 5050 && times == 1); });
    dispatch_release(add);

    uint64_t begin = dispatch_time(0, 0);
    __block int order = 0;
    dispatch_after(dispatch_time(0, SECOND / 20), queue, ^{ order = order * 10 + 2; dispatch_semaphore_signal(rings); });
    dispatch_after(dispatch_time(0, SECOND / 50), queue, ^{ order = order * 10 + 1; dispatch_semaphore_signal(rings); });
    WAIT(rings);
    WAIT(rings);
    MUST(order == 12 && dispatch_time(0, 0) - begin >= SECOND / 20);

    work block = dispatch_block_create(0, ^{ order = 7; });
    dispatch_block_notify(block, queue, ^{ order *= 2; dispatch_semaphore_signal(rings); });
    MUST(dispatch_block_wait(block, 0) != 0);
    dispatch_async(queue, block);
    WAIT(rings);
    MUST(order == 14 && dispatch_block_wait(block, NEVER) == 0);
    work never = dispatch_block_create(0, ^{ order = 0; });
    dispatch_block_cancel(never);
    dispatch_sync(queue, never);
    MUST(order == 14 && dispatch_block_testcancel(never) && !dispatch_block_testcancel(block));
    dispatch_release(queue);
}

static void files(void)
{
    dispatch_queue_t queue = dispatch_queue_create("files", NULL);
    dispatch_semaphore_t rings = dispatch_semaphore_create(0);
    char *room = malloc(5);
    memcpy(room, "howls", 5);
    dispatch_data_t a = dispatch_data_create(room, 5, NULL, _dispatch_data_destructor_free), b = dispatch_data_create(" at night", 9, NULL, NULL);
    dispatch_data_t both = dispatch_data_create_concat(a, b), part = dispatch_data_create_subrange(both, 6, 100);
    MUST(dispatch_data_get_size(both) == 14 && dispatch_data_get_size(part) == 8 && dispatch_data_get_size(&_dispatch_data_empty) == 0);
    __block size_t seen = 0;
    MUST(dispatch_data_apply(both, ^bool(dispatch_data_t region, size_t at, const void *bytes, size_t count) { seen += count; return region && at == 0 && *(const char *)bytes == 'h'; }) && seen == 14);
    MUST([(__bridge NSData *)(void *)part isEqual:[@"at night" dataUsingEncoding:4]]);

    char path[64];
    snprintf(path, sizeof path, "%s/queues-%d", getenv("TMPDIR") ? getenv("TMPDIR") : "/tmp", getpid());
    __block int is_shut = -1;
    dispatch_io_t channel = dispatch_io_create_with_path(1, path, 0x0a02, 0600, queue, ^(int why) { is_shut = why; dispatch_semaphore_signal(rings); });
    MUST(channel);
    dispatch_io_write(channel, 0, both, queue, ^(bool is_over, dispatch_data_t left, int why) { if (is_over) { MUST(!left && !why); dispatch_semaphore_signal(rings); } });
    WAIT(rings);
    __block int all = 0;
    dispatch_io_read(channel, 6, 100, queue, ^(bool is_over, dispatch_data_t bytes, int why) {
        MUST(why == 0);
        const void *at = 0;
        size_t count = 0;
        if (bytes) {
            dispatch_data_t map = dispatch_data_create_map(bytes, &at, &count);
            MUST(memcmp(at, &"at night"[all], count) == 0);
            dispatch_release(map);
        }
        all += count;
        if (is_over)
            dispatch_semaphore_signal(rings);
    });
    WAIT(rings);
    MUST(all == 8 && is_shut == -1);
    dispatch_io_close(channel, 0);
    WAIT(rings);
    MUST(is_shut == 0);
    dispatch_release(channel);

    int file = open(path, 0);
    dispatch_read(file, 5, queue, ^(dispatch_data_t bytes, int why) { MUST(!why && dispatch_data_get_size(bytes) == 5); dispatch_semaphore_signal(rings); });
    WAIT(rings);
    dispatch_write(file, a, queue, ^(dispatch_data_t left, int why) { MUST(why == EBADF && dispatch_data_get_size(left) == 5); dispatch_semaphore_signal(rings); });
    WAIT(rings);
    close(file);
    unlink(path);
    for (int n = 0; n < 4; n++)
        dispatch_release(((dispatch_data_t[]){a, b, both, part})[n]);
    dispatch_release(queue);
}

int main(void)
{
    rules();
    sources();
    files();
    printf("queues: all is as it should be\n");
    return 61;
}
