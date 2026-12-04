Summary: An idle device no longer burns CPU on queues that cannot start
Fixed: **Idle CPU.** A queued message whose session or harness was gone was
  retried every 5 seconds indefinitely, starting a harness each time and leaving
  a file behind on every attempt; after weeks this kept a CPU core busy on an
  idle device. Failed starts now back off (5 seconds, doubling up to 15 minutes)
  and stop after 12 attempts, and the thread shows as stalled. Sending another
  message tries again.
Fixed: Process records and Context Inspection trace folders are removed when
  their process ends, instead of accumulating (hundreds of thousands of files
  on a long-running device).
Changed: The relay connection backs off when it keeps dropping right after
  connecting, and retries a rejected device token at most once a minute.
