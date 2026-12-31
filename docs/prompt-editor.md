# The prompt editor and keyboards

The prompt uses one uncontrolled `contenteditable="plaintext-only"` surface
on phones, tablets and desktop. The browser edits native text nodes; photos,
files and quotes are non-editable inline cards. The same surface stays mounted
as the toolbar opens, the draft folds or a photo preview loads.

## Who can change the draft

- `composer/prompt/PromptEditor.tsx` mounts one `EditorController`. React owns
  the surrounding controls, not the children of the editable element. Input
  events update the controller's document and selection. During composition
  the browser owns the candidate and caret; publishing to the host waits for
  the composition to finish. An IME confirmation does not send the message.
- `useComposerDraft` distinguishes input from explicit commands such as
  inserting a file, recalling a queued prompt or clearing an accepted send.
  Only commands ask the editor to replace a draft. A host receives a draft
  after 180 ms of quiet; an echo is not a command to write it back.
- `engine/domModel.ts` maps between DOM positions and UTF-16 offsets in the
  serialized prompt. A registered card occupies its whole marker in that
  string. A typed string that looks like a marker does not create a file.
  The card's visible name is not part of the editable text. Undo and redo
  restore the corresponding attachments as well as the text and selection,
  even when two uploads had the same name.

## Overlapping dictation edits

A keyboard can issue a text key, retract it with backspaces, then deliver the
original insertion later, sometimes in pieces. Deleting existing text first
would damage the preceding sentence and leave the retracted text in the draft.

`keyOrder.ts` tracks the order of outstanding keys, not sentences. A cancelable
backward delete first retracts a pending grapheme issued before that backspace.
A text-bearing IME key (229) participates in this ordering without triggering
shortcuts. Only matching input events consume pending characters. Space and
nonbreaking space occupy the same position as in the serialized draft.
A keydown alone never inserts text. A mismatch discards the pending sequence and keeps the reported
input. A selection change, composition, navigation, blur or external edit can
invalidate it. There is no comparison of successive sentences to decide which
words to keep. An intentional repetition remains a repetition.

The controller bounds each batch of backward deletes at the current paragraph,
continuous edit or attachment boundary, whichever is closest. A new Backspace
at the start of a paragraph can join lines. Holding the key or selecting a
range also allows deliberate edits across lines. For keyboards without a
Backspace key event, the same short gap used for card deletion separates
bursts.

Partial retractions, spelling corrections and composition at the same caret
retain the start of the current edit. This lets a keyboard correct an English
word in a Chinese sentence, then retract the entire provisional sentence.
Starting a composition clears pending keys. If a text key is still awaiting
delivery when backspace starts, surplus deletes after retracting the pending
key can reach only the last delivered chunk.

Before a native edit, the controller reads the live selection and checks the
browser's target range. A stale typing target in an earlier paragraph cannot
redirect a collapsed caret there. After an edit, if the caret falls into an
earlier paragraph but the draft before the current line and after the old
caret are intact, the controller restores the caret from the length change.
An explicit selection or an active IME candidate stays under browser control.

At a card, the first delete arms the card and a continuing burst does not
remove it. A separate deliberate delete, explicit
selection or the card's remove action can remove it. A browser edit that
loses an unselected card is reconciled against the previous document.

## Layout and scrolling

`useComposerLayout` keeps the writing area and toolbar in the same form and
measures hidden lines only when folded. `engine/caretViewport.ts` reserves
scroll space while the IME replaces a last-line candidate. It follows a
late scroll at the end of the draft without moving the selection or the
transcript. Touch, wheel, pointer, navigation and blur end that following.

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

Opening a thread with `?inputtrace=1` enables a session-local event strip
with **Copy** and **Clear**; `?inputtrace=0` disables it. It records event
kinds, timing, text lengths, editing keys, selection ranges and scroll
positions, not the typed text (`composer/inputTrace.ts`).

The separate input-debug preview uses the tour thread and the same editor.
Unlike the event strip, it records **full draft text** and detailed edits to
local files in `.scratch/input-debug-preview/`. Use only non-sensitive test
input. Its recorder and file endpoint are not part of the production site.

## Tests

The shared UI tests under `composer/prompt/` cover event ordering, selection,
card protection, history and folding. `e2e/composer-input.spec.ts` exercises
inline cards, delayed inserts, composition, scrolling and submission in real
browser engines. The WebKit project simulates keyboard sequences; it does not
run a physical iPhone's third-party voice keyboard.
