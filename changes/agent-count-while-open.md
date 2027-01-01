Fixed: Opening an agent thread, such as a closed one, could drop its
  conversation's agent count to 1 until you went back. The tab and the sidebar
  now keep the whole group, also for agents working in another workspace.
