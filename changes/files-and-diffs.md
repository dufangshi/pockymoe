Summary: Files, diffs and the terminal are easier to read and act on
New: **Changed words stand out in diffs.** In the conversation, on request cards
  and in the Git panel, the words that changed within a line have a deeper
  background.
New: **Comments on diff lines.** Press + on a line in the Git panel or in the
  conversation's diffs (tap its number on a phone) and write under it. Comments
  collect with your quotes as annotations in the prompt.
New: Annotations can be sent to another thread from their ⋯ menu.
New: **The file tree shows what changed.** Files with uncommitted changes carry
  the same letter as in Git, and folders with changes inside a small dot.
New: **Open a file in a tab.** Open in tab in a file's ⋯ menu shows it across the
  conversation's width, in a tab beside its thread; reloading the page brings it
  back.
New: **Uncommitted changes at a glance.** The tab bar (on a phone, More) shows how
  many lines a thread has uncommitted and opens them in Git.
New: A finished turn's changed files are a button, and a file that is still
  uncommitted opens in the Git panel from its row.
New: **Find in the terminal.** Ctrl+F (⌘F on a Mac) or Find in its menu searches the
  terminal's output.
New: **File paths and web addresses in the terminal are links.** A click opens the
  file in the viewer at its line; only files that exist in the workspace are links.
Changed: In a narrow files panel, opening a file folds the tree away; the button
  in the file's header brings it back beside the file.
Changed: The file tree no longer lists `.git`, and the pane beside it is called
  Editor, so Preview names one thing.
Changed: Stage, unstage and discard buttons in Git have full-size touch targets.
Changed: On a computer the commit message box is directly above the changed files,
  however narrow the Git panel is; on a phone it stays at the bottom.
Fixed: When the VS Code tunnel exits on its own, the message always includes the last
  line it printed, which is usually the reason.
