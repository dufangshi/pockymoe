Fixed: Every finished turn rewrote a temporary copy of the whole turn history on
  the device's disk, tens of megabytes on a device with a long history, and briefly held
  up other threads while it did. It now reads only the turns that changed.
