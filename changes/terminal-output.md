Summary: Terminals no longer lose output silently
Fixed: Heavy output in one terminal could make another terminal skip output without
  a trace. Each terminal now has its own stream, and a terminal that falls behind
  reconnects and replays instead of showing a gap.
Fixed: A terminal reopened after a full-screen program had reset it could come back
  in the wrong screen mode.
New: **Terminal details.** The terminal's ⋯ menu has Details: bytes the device read
  from the terminal against bytes delivered to this browser, output dropped while
  behind, and a Reconnect button. If a command prints nothing, the two numbers tell
  whether the shell wrote anything.
