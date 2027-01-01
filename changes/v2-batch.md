Summary: Agents create several threads in one repeatable command
New: **Create a team in one command.** `pockymoe thread create --count N` starts up to 20 idle threads, and `--tasks-file PATH` starts one thread per entry on its own task, on this device or another of yours. Each member reports its own result; one failure does not stop the others.
New: **Repeat a create safely.** With `--request-id`, running the same command again continues an interrupted batch and retries only what failed, without duplicate threads or tasks.
Changed: `pockymoe thread create` takes the task as its argument, `-` reads it from standard input, and its short help shows only the everyday options. The earlier `--text` options still work.
