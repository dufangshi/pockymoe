Summary: Deleting a large thread no longer takes the device offline
Fixed: **Deleting a large thread is immediate.** The thread disappears at once and its
  history and checkpoints are cleaned up in the background. Before, deleting a long thread
  with many checkpoints could keep the device busy for minutes, show the delete as failed
  and take the device offline until it reconnected.
Fixed: A device that was busy but awake no longer drops its relay connection as if it had
  been asleep.
