Summary: Share links work for forked conversations
Fixed: **Share links of forks.** "Share read-only link" failed with "image is not
  an attachment of this thread" for a fork or side chat whose prompts carried
  pictures from the conversation it came from, and those pictures did not show in
  the fork itself. Forks now get their own copies of the files, and older forks
  show their source's pictures again.
Changed: A picture that cannot be read no longer stops a share link: the link
  shows its file name, and the share window says how many pictures were left out.
