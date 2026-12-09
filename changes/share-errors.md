Summary: Sharing names the device a share action needs
Fixed: **Shared by me** no longer opens with two anonymous **Unavailable** marks
  when some protected device of your account is offline. Viewing your shares
  needs no device; the leftover-grant check skips offline devices quietly.
Changed: A share's **Edit permissions** and **Revoke** are disabled with the
  reason when a device they need is offline, naming it ("Not reachable now: Old
  Mac"). A failed check says **Can't check on {device}**.
Changed: When this browser hasn't unlocked your account, one line above your
  shares says so with **Unlock**, instead of a mark on every share.
