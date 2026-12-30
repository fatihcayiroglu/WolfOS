# ADR-0568: Locks and wake-ups in WolfLinux that end well

## Context

All waiting in WolfLinux, WolfDarwin and WolfBridge was read through for threads that wait
for ever or in vain. WolfBridge's threads each ask again after every change, so none misses
one; WolfDarwin's locks count what they are told of; `epoll`, `poll` and `timerfd` held. In
`futex` four things were wrong:

1. A thread that was chosen to wake, and got a signal before it ran, forgot that it was
   chosen, and nobody else was told in its place: a wake-up was lost.
2. A wait with a time limit began that time again after each signal. With a timer that rings
   more often than the limit, it was never over.
3. Of several waiters the one that began first in the program was woken first, not the one
   that waited longest. With enough to do, some never had their turn.
4. A thread that ended with a robust lock left it shut for ever, and locks of the kind
   `PTHREAD_PRIO_INHERIT` could not be made.

## Decision

- Who was woken stays woken: its call ends with 0, and the signal comes after that.
- A futex with a time limit answers EINTR after a handler, as Linux's does.
- The one that waits longest is first, also when waiters are moved to another word.
- The robust list is walked when a thread ends, at most 2 048 locks. Each says that its owner
  died, and one waiter is told.
- `FUTEX_LOCK_PI`, `LOCK_PI2`, `TRYLOCK_PI` and `UNLOCK_PI`: the kernel gives the lock on to who
  waits longest. All threads of a program have the same place in the order here, so there is
  no priority to lend.

## Evidence

`tests/linux/check.c` runs on Linux and in WolfOS with the same answers, on one processor and
on two: semaphores passed to and fro 300 times under signals that never stop, a condition with
a time limit under the same, robust locks whose owner ends before and while others wait, and
four threads that get a lock in the order they asked for it.

## Limits

- Futexes are a process's own; no memory is shared between processes yet.
- `FUTEX_WAIT_REQUEUE_PI` and `FUTEX_WAITV` are not there. glibc uses neither.
- QEMU evidence only.
