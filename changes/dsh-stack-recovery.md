Summary: Recover DSH prompts rejected before queueing
Fixed: DSH sessions now rebuild and retry once when a prompt is rejected before admission by a JavaScript stack overflow. Other harnesses and uncertain or already-delivered failures are not replayed.
Fixed: Repeated DSH compaction routing no longer builds recursive wrappers that can exhaust the JavaScript call stack.
