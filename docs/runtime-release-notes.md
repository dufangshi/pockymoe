Automatic approval; tidier delivered-file cards; status icons move again, cheaply; Studio and Terminal are the two themes.

**New**

- **Auto-approve.** A permission between Full access and Ask first: the agent's own reviewer approves what looks safe and stops what looks risky. It is listed for agents and models that support it: Codex, and Claude except on older models. New threads still start with full access.
- A command the reviewer stopped shows why, with Allow anyway to run it once. When the reviewer reaches no verdict, you are asked as usual.

**Changed**

- **Delivered files take one line each.** A file delivered several times in one turn keeps a single row that says how many times it was updated and opens its earlier versions. On a phone the actions moved into the ⋯ menu, and a long list of files folds.
- The new-thread window starts with the title. The prompt box is gone; you write the first message in the thread itself.
- A question asked from a PR review into a new thread waits in that thread's message box for you to send.
- **Port mappings** opens beside the thread from the computer toolbar or from More actions on a phone. The badge counts enabled mappings. On older devices the panel explains how to enable health checks and guest links and takes you to the device update settings.
- **Running and loading icons move again.** The running ring turns a step at a time, marks for agents at work breathe, the waiting hourglass turns over now and then, and Terminal's block cursor blinks. They all move together for a moment and then rest, so thirty running threads cost a page a few percent of one processor core. They stop when the page is hidden and when the system asks for reduced motion.
- **Two themes instead of four.** Settings offers Studio, now the default, and Terminal. A browser that used Classic or Plum Pocket shows Studio. Both are kept as theme files in the repository's `themes/archive/` folder: use Import… in Settings → Preferences → Appearance to bring one back. They no longer get updates.

**Fixed**

- A Codex command that was refused is marked as not completed.
- Voice input could leave a partial duplicate when the keyboard polished only the last part of a prompt, especially with mixed Chinese and English text.
- Some loading icons, such as opening or deleting a side chat, never turned.

**Known limits**

- Claude through ACP does not report what its reviewer approved, and offers Auto-approve only once the thread is open.

Update a device from Settings → Check/Update.
