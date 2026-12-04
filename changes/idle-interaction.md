Changed: **Less background work on an idle device.** Queued messages, wakes,
  questions and schedules now start when something happens instead of being
  looked for four times a second, so an idle Supervisor reads its database a
  few times a second instead of dozens.
