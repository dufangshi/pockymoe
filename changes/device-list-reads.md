Changed: Opening Pockymoe asks a device running 0.14.55 or later only about threads that wait for
  you or just ended, instead of about every open thread. Older devices are read as before.
Fixed: A thread started while the page was still loading could be missing from the thread list for
  up to a minute, and answering one of two requests could hide the other.
