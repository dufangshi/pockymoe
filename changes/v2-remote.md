Summary: Delegates on your other devices work like local ones
New: **Delegates on your other devices.** A thread that creates another with `pockymoe thread create --device` is now its parent. It uses the delegate's name and the same commands as for a local one: status, send, ask, wait, stop, queue, close and delete. The depth and 20-thread limits count threads on every device.
New: A delegate on another device can ask `parent` and wait for the answer. No answer in time, a refusal and a question that may not have arrived are reported as different results.
Changed: When a device goes offline, its delegates show as unverified with the time they were last confirmed, and never as done. Waiting continues when the device is back. Stops, closes and deletions are never repeated by themselves.
Changed: Creating a delegate on a device that runs an older version fails and asks you to update that device.
Known limits: The Web thread list does not show delegates that run on another device.
