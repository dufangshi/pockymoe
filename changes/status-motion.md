Summary: status icons move again, cheaply
Changed: **Running and loading icons move again.** The running ring turns a step at a
  time, marks for agents at work breathe, the waiting hourglass turns over now and then,
  and Terminal's block cursor blinks. They all move together for a moment and then rest,
  so thirty running threads cost a page a few percent of one processor core. They stop
  when the page is hidden and when the system asks for reduced motion.
Fixed: Some loading icons, such as opening or deleting a side chat, never turned.
