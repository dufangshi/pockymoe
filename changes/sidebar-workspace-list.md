Summary: The sidebar lists a workspace's conversations sooner and counts them correctly
New: **Other agent threads.** Agent threads whose conversation is no longer on
  the device, and closed threads left on their own, are folded at the end of
  This workspace instead of being mixed in with its conversations. You can still
  open, rename or delete each one there, on a phone too.
Changed: The number beside This workspace counts conversations only.
Changed: After a reload, This workspace shows the last known list at once where
  the browser has one, and no longer waits for the thread's models and
  capabilities before it updates.
Fixed: This workspace showed "1" while its list was still loading. It now shows
  a loading ring, and a reason with Retry if the list cannot be read.
Fixed: Opening a thread on another device or in another workspace could briefly
  list the previous workspace's threads under This workspace.
