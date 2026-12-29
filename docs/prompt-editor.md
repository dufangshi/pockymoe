# The prompt editor and keyboards

On iPhone and iPad the prompt is an uncontrolled native `textarea`. The
keyboard edits one string with native selection offsets. Quote, photo and file
markers keep their positions in it; their interactive previews sit above the
field. On other platforms a `contenteditable="plaintext-only"` element retains
inline tiles. Both use the same draft, selection, history and submission flow
(`composer/ComposerPromptEditor.tsx` in the shared UI).

## Rules

A phone keyboard, and a voice keyboard most of all, edits in sequences: it
writes a rough transcript, then deletes it backwards and inserts the tidied
text. A third-party keyboard on iOS can do nothing else: it sees the text before
the caret, deletes backwards and inserts at the caret. If the content or the
caret changes under it between two steps, its next step lands in the wrong
place: the rough text stays and the tidied text is added again.

- **The editor's content is read, not written, while it is the source.** An
  input event serializes the editor into the draft (`handlePromptInput`), and
  the editor remembers that text as its own (`editorTextRef`). The DOM is rebuilt
  from state only for a change that did not come from the editor: a sent prompt
  clearing the draft, an attachment or quote inserted, a queued prompt taken back.
- **State that is behind the editor never overwrites it.** When the state still
  holds the text the editor reported and the focused editor already differs, a
  keyboard is mid-sequence. The sync is skipped and the editor's text is taken
  into the state on the next frame (`useComposerPromptDomSync`).
- **A composition is left alone.** Between `compositionstart` and
  `compositionend` the editor is neither read nor written.
- **A rebuild never leaves the caret at the start.** With a known position it is
  restored; without one the caret goes to the end.
- **Keep the last line visible while editing.** When an edit or paste leaves the
  caret on the final line, follow the current scroll extent, including after a
  wrap or a delayed keyboard scroll. Do not move the selection. A touch, wheel,
  pointer press, navigation key or loss of focus ends this following behavior.
- **Nothing is laid out next to the prompt while it is being typed in.** The
  folded composer measures a hidden copy of the prompt to decide its overflow
  mark; that runs only while the composer is folded
  (`useCompactComposer`).
- A host that controls the draft gets it 180 ms after the last change; its echo
  is an acknowledgement and never rolls newer text back (`useComposerDraft`).

## Overlapping dictation edits

On iOS a text keydown may arrive before a batch of backspaces, but the
corresponding insertion can arrive *after* them. Applying the deletes immediately
would remove earlier text instead of the not-yet-inserted characters. A plain
textarea alone cannot reorder those operations.

`guardNativePrompt` accounts for each cancelable backward delete against the
outstanding keys at that caret, last character first (one grapheme per delete).
Only remaining deletes reach existing text, down to the insertion or attachment
boundary. A fully backspaced key's matching insertion is canceled. For a partly
backspaced key, only the requested range of that input is removed before React
reads it, after checking the event and native selection. No subsequent sentence
is compared with the draft. An unexpected input, selection, navigation, paste,
composition, external draft write or focus change invalidates the pending edit.
Ambiguous or missing keyboard events are not evidence that words should be lost.

`guardPromptRewrites` protects the inline editor's insertion and attachment
boundaries during a deletion batch. Neither editor guesses which version of a
sentence the writer intended from punctuation, spacing or word similarity.

## Lists and history while typing

- **`@` lists files.** An `@` that starts a word, with the caret behind it,
  opens a list from the composer's top edge (`fileMentions.ts`,
  `useComposerMentions.ts`). The editor keeps the focus and every character; the
  list only reads the draft and takes ↑, ↓, Enter, Tab and Esc while it has rows.
  Picking replaces the `@word` by the path relative to the thread's working
  directory and a space, as plain text: agents read it and the transcript links
  it. Keys that belong to a composition never reach the list.
- The names come from `GET /api/threads/{id}/files/search?q=&limit=` on the
  device (`crates/runtime/src/file_search.rs`), 100 ms after the last letter;
  an answer to an older query is dropped, and the rows on screen are narrowed
  locally until the next one comes. The walk follows ignore files, skips
  `.git` and `node_modules`, does not follow symbolic links, and stops after 1.5 seconds,
  100,000 files or 300,000 entries (`truncated: true`). A listing is reused for 3
  to 30 seconds. A recipient of a share needs file access to the thread's
  workspace and only gets names inside it. A device without the route answers 404
  and the list never opens there.
- **↑ in an empty prompt brings back a sent one** (`promptHistory.ts`,
  `usePromptHistory.ts`): the reader's own prompts of the loaded turns, without
  their quotes and files. Until its first edit the text is held, not a draft: it is
  not stored and marks no tab.

## Recording what a keyboard does

Input problems often happen on one phone with one keyboard and cannot be
reproduced elsewhere. Opening a thread with `?inputtrace=1` (kept for the
browser session; `?inputtrace=0` turns it off) shows a strip above the prompt
with a count, **Copy** and **Clear**. It records the editor's `beforeinput`,
`input`, paste, scroll (offset and maximum), composition, focus, selection and
editing-key events, overlapping rewrite decisions and every rebuild or skipped rebuild of the prompt, each
with the time, the text length, the caret
position and the number of child nodes. It never records text: only lengths and
positions (`composer/inputTrace.ts`). The copied report is one event per line.

## Tests

The maintained tests are the unit tests beside the hooks (`useComposerPromptDomSync.test.tsx`,
`nativePrompt.test.ts`, `inputTrace.test.ts`, `useComposerDraft` and `useCompactComposer` tests). A
keyboard's sequence can be replayed in Chromium through the DevTools protocol
(`Input.imeSetComposition` with a replacement range, `Input.insertText`), and in
WebKit with the editing commands a keyboard ends up calling
(`document.execCommand('insertText' | 'delete')`). Neither reproduces an iOS
third-party keyboard exactly; the recording above is how to see one.
