Summary: Ask aside keeps its conversations and streams answers
New: **Several asides per thread.** Ask aside keeps its conversations in tabs, like
  terminals: start a new one, switch, rename, close or clear all. They stay with the
  thread across thread switches, reloads and your other devices, and are deleted with
  the thread. They never become part of the thread or its search.
New: **Answers stream, with Stop.** An aside shows what it is doing and the answer as it
  is written; Stop keeps what was written and offers Retry.
New: **Who answered.** Each answer says which harness, model, effort and saved upstream
  answered it, how long it took and how much of its prompt was cached.
New: **Reopen Ask aside.** A small chip beside the turn navigation above the composer
  reopens the asides and shows when one is answering or has a new answer; on a phone
  the entry is in the thread tools.
Fixed: Ask aside failed on long answers through the Relay (the request gave up after
  30 seconds) and showed nothing while it waited.
Fixed: A failed aside now says why, in the harness's own words, with Retry.
Fixed: DeepSeek Harness asides showed their whole answer only at the end.
Known limits: Codex answers an aside in one piece, so a Codex aside shows Thinking… until
  the answer is complete.
Known limits: Ask aside needs this Supervisor version; an older Supervisor offers no
  Ask aside in the updated Web.
