Summary: Open pages no longer keep every device busy
Changed: **Less idle load on devices.** Whether a device is online now comes from
  the relay's own view of its connection, so open pages no longer ask every
  device every few seconds. A device is checked directly when you go to it, open
  its page, retry it on the map or refresh the Devices page. A sleeping device
  shows as offline within 15 seconds.
Changed: Device cards on the Devices overview update their CPU and memory reading
  once a minute and only while they are on screen; a device's own page and the
  open monitor stay live. The sidebar reading pauses while the sidebar is
  collapsed.
Changed: In a browser, live updates of conversation states follow the devices you
  are working on (the open conversation, open tabs, the map, a device's page);
  other devices' lists refresh every minute.
