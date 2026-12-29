Summary: Thread statuses stay true without opening the thread
Fixed: A task that stopped when its device restarted, or when its agent process
  went away, stayed "running" in lists until somebody opened the thread. The device
  now finds out by itself within seconds and shows it as interrupted.
Fixed: A device card could count threads as running that were closed or whose
  outcome was unknown. Such a thread shows a dashed ring and is not counted.
Fixed: A list could keep showing a thread as running although the device already
  reported it stopped.
Changed: On the Devices page every number says what it counts, and the counts
  follow the devices as things happen instead of once a minute.
Fixed: The running ring on a phone's Devices page was nearly invisible in dark mode.
Changed: **Running icons move smoothly.** Rings turn steadily instead of taking a
  step every three seconds. Nothing moves while the page is hidden.
