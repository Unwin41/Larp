# Tasks and scheduling

`kernel/src/task/` contains threads, the scheduler and context switching. Every
runnable task is a kernel thread; a user process has one or more threads, each
with a kernel stack and a saved user context.

## Context switch

`switch.rs` saves and restores the callee-saved registers and the kernel stack
pointer. User registers are in the trap frame on the kernel stack, and each
user thread has its own FPU/SSE/AVX save area (XSAVE or FXSAVE).

## Timer and preemption

The local APIC timer fires at 250 Hz (`HZ = 250`). The tick handler charges the
running thread and sets `need_resched` when its time slice runs out. The kernel
is preemptible: a task can be switched out inside a system call unless it holds
an interrupt-safe lock, tracked per CPU with `preempt_count`.

## Run queues and priority

Each CPU has its own run queue with five priority bands derived from the nice
value (-20..19). All queues are protected by one global scheduler lock.

| Band | nice | Time slice |
|---|---|---|
| 0 | -20..-11 | 40 ms |
| 1 | -10..-1 | 28 ms |
| 2 | 0 | 20 ms |
| 3 | 1..10 | 12 ms |
| 4 | 11..19 | 8 ms |

To prevent starvation, after the highest waiting band has been picked six times
in a row, one of the lower bands gets a turn.

- A woken task goes back to its last CPU if that CPU is idle, and moves only if
  another CPU is clearly less loaded.
- An idle CPU steals the most urgent task from another queue.
- A periodic balancer (every 100 ms) checks both priority and queue length.

`SET_PRIORITY` and `GET_PRIORITY` are the system calls behind `nice` and
`renice`. `/proc/zamanlayici` and `/proc/tasks` show scheduling state.

## Sleeping and waiting

Wait queues block a task until a condition is met or a timeout expires. The
sleeping mutex and the interrupt-safe spinlock are in `kernel/src/sync.rs`.
Futexes (`kernel/src/futex.rs`) support userspace mutexes and condition
variables.

## Idle

A CPU with no work uses `sti; mwait` if MONITOR/MWAIT is available, otherwise
`hlt`. After 100 ms of idling it asks for a deeper C-state, but only if the APIC
timer keeps running in that state (ARAT).

## Threads, processes and signals

Threads are created with `THREAD_SPAWN` and end with `THREAD_EXIT`, which clears
a word in user memory and wakes its futex; `join` waits on that futex.

Signals are delivered on return to user mode. A system call interrupted by a
signal is restarted if the handler was installed with `SA_RESTART`. Process and
job-control state is in `kernel/src/proc.rs` and `kernel/src/signal.rs`.
