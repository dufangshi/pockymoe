Summary: Notifications arrive from devices whose clock is off
Fixed: **Notifications from a device whose clock is off.** The relay refused the notifications of a device whose clock ran more than a minute ahead, and the device kept sending them again for a day; a device whose clock ran behind could skip browsers that had just turned notifications on. The relay now works out how far each device's clock is off and corrects the times it reports.
New: A device's page shows **Clock off by 5 minutes** when its clock differs from the relay's by more than a minute. Tap it to see whether the clock is ahead or behind and how to fix it. Relay admins see the same in a device's details.
Changed: In a device's details in the relay admin console, **Last heartbeat** is now **Last seen**: the last time the relay heard from the device in any way.
Changed: The iOS Live Activity has been removed. The relay no longer sends Live Activity updates; native and browser notifications are unchanged.
