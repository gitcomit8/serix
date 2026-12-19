# Task and scheduler crate

> Current implementation: Serix v0.1.0 · 2026-12-19 · `dev`

The task crate contains per-CPU preemptive scheduling, task state, async execution and the assembly context switch. Its live scheduling path is `task::schedule()` and `task::scheduler` rather than the legacy compatibility `Scheduler` object.

| Module | Role |
|---|---|
| `lib.rs` | `TaskCB`, `TaskId`, `TaskState`, `SchedClass`, `CPUContext`, `FxSaveArea`, `CURRENT_TASKS`, `schedule`, `task_yield`, `block_current_and_switch`, switch/user-fault hooks |
| `scheduler.rs` | Run queues with current task and zombies, logical CPU reader, enqueue/pick, wake, reap, child lookup, priority-inheritance helpers |
| `wfq.rs` | Weighted fair queue selection and virtual-runtime accounting |
| `context_switch.rs` | Save callee-saved GPRs, stack, RIP and CR3, eager x87/SSE FXSAVE/FXRSTOR, restore next task |
| `async_task.rs`, `executor.rs`, `waker.rs`, `yield_now.rs` | Future/waker infrastructure |

`TaskCB` owns task and parent IDs, saved context, kernel and optional user stack, optional user PML4, child list, exit status, C-space, VMA manager, scheduling priority and IPC state. `CURRENT_TASKS` has one slot for each configured logical CPU (16 maximum). The timer calls `schedule` at ten-tick intervals; blocked tasks are placed on their subsystem wait queue and woken by the producer. The kernel switch hook updates TSS.RSP0 and the syscall stack. Current `context_switch` does not restore RFLAGS generally. Ring 0 entry paths must manage interrupt state. Kernel contexts use the permanent kernel page table.

The active scheduler uses local queues. General cross-CPU migration, global wait semantics, work stealing, and AVX/XSAVE support remain future work. AP startup is exercised by QEMU and the real v0.0.9 boot report. Exit closes descriptors and writes a zombie, then context switches away. The kernel reaps zombies through `SYS_WAIT` or orphan cleanup, returning lower-half page tables and user frames and recycling kernel stacks. The dead stack must never be reclaimed before switching off it.

See [interrupts](../docs/INTERRUPT_HANDLING.md), [memory layout](../docs/MEMORY_LAYOUT.md), and [userland lifecycle acceptance](../docs/USERLAND.md#b12--lifecycle-and-reclamation). The v0.1.0 smoke runs 50 consecutive launches on each of one and four CPUs, along with repeated shell faults and daemon recovery.
