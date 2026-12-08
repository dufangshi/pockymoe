Summary: The unlock window is always on top
Fixed: **Removing a device no longer gets stuck.** The password window an action
  waits for (unlock, identity check, share review, confirmations asked during an
  action) now always opens above the window that started it, takes the keyboard,
  and Esc or Later cancels the action and gives that window back with the reason.
