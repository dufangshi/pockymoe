Recover DSH sessions after model failures and fill missing MiniMax and DeepSeek reference prices

**New**

- Open `.html` and `.htm` files in the file browser to see a static preview with local images and stylesheets. Use **File actions** to switch to the original source. Scripts and external resources stay blocked.

**Changed**

- Phone tabs now show open threads across workspaces, just like desktop. Tap the tab count for a vertical list, or tap the thread name in one-handed mode. The sidebar opens on your workspace.
- Message shortcuts show save and retry states. Settings distinguish unavailable notifications and device lists from empty ones.
- Offline devices show when they were last seen and reload their workspaces when they reconnect. Unknown counts no longer appear as zero.

**Fixed**

- A DSH model error could leave a thread running indefinitely. Selecting a working model now lets waiting messages continue once the session is verified, without resending the failed turn. If the native fork point is unreliable, Fork uses the saved conversation instead.
- MiniMax M4, M4 Highspeed and DeepSeek V4.1 Flash 1214 now have reference prices when LiteLLM lacks a direct listing.
- The running turn shows the model name instead of an internal connection ID. Long names keep their suffix, and elapsed time fits on narrow screens in the Terminal theme.
- Switching tabs keeps the active tab and thread visible. Closing a tab with the keyboard keeps focus in the strip. File names covered by the actions menu can be read in full.
- Wide tables stay in place when you scroll to the last column. Tall thumbnails fit their rows, and shared conversations identify missing images.
- The conversation no longer jumps after typing stops. Long drafts keep the last line in view during paste and keyboard scrolling.
- Connection details no longer overlap Manage models on phones. Esc closes the connection menu without leaving Settings.
- Sign-in, Help and the guided tour avoid phone cutouts in landscape. Disabled buttons are easier to read in light themes.

Update a device from Settings → Check/Update.
