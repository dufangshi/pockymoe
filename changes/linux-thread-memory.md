New: On Linux, the agent receives a warning when its thread's host processes use more than half of physical RAM. The warning does not stop the task.
Fixed: The managed systemd service stays running when Linux kills a child process for lack of memory.
