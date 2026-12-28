Summary: status icons move again, cheaply
Changed: **Running and loading icons move again.** The running ring turns, marks for
  agents at work breathe, the waiting hourglass turns over now and then, and Terminal's
  block cursor blinks. All of them share the same few frames a second, so thirty running
  threads cost about as much as one. They rest when the page is hidden and when the
  system asks for reduced motion.
Fixed: Some loading icons, such as opening or deleting a side chat, never turned.
