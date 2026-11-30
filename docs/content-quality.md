# Content Quality

`pockymoe.content-quality` is a built-in, optional second-pass writing plugin.
It is disabled by default. It selects a saved local [upstream connection](upstream-connections.md) and
does not change the coding harness or its model. OpenAI Chat Completions,
OpenAI Responses, Anthropic Messages, and Gemini native text APIs are supported.
A successful plugin run means editing completed; it does not mean the underlying
task achieved its goal.

## Settings and model connection

Open Settings > Plugins and use the settings button on the Content Quality row.
Its settings open in a separate dialog and remain available while the plugin is
disabled, so the connection and writing preferences can be configured first.
Saving these preferences does not enable the plugin. Enable Content Quality in
the Plugins list as well as its automatic reply polishing option.

The thread header's Plugins button controls this conversation. By default it
inherits the device settings; choose on/off or open its settings to save a full
thread-specific writing profile. Restore global settings to resume inheritance.
The device switch remains the master switch. Disabling processing does not hide
previously saved polished replies. See the shared [thread plugin convention](builtin-plugins.md).

Settings use camelCase, reject unknown fields, and have these defaults:

```json
{
  "connectionId": "",
  "connectionFile": "",
  "model": "",
  "language": "zh-CN",
  "preset": "clear",
  "detail": "balanced",
  "readerBackground": "",
  "minReplyChars": 800,
  "replyContextTurns": 5,
  "replyContextMaxChars": 10000,
  "autoReplies": true,
  "autoDocuments": false,
  "documentMode": "review"
}
```

Presets are `concise`, `clear`, `technical`, `beginner`, and `copyedit`.
`detail` accepts `short`, `balanced`, or `detailed`; `documentMode` accepts
`review` or `rewrite`. Language is a nonempty string up to 64 bytes; reader
background is limited to 2,000 bytes. `minReplyChars` is an integer from 0 to
65,536. The model can be selected in settings or inherited from the saved connection.
`replyContextTurns` accepts integers from 1 to 1,000 and
`replyContextMaxChars` from 1 to 10,000,000. Both limits apply together and can
be overridden in the thread's plugin settings. Profiles saved before these
fields existed inherit the defaults of 5 turns and 10,000 characters.

Select a saved connection and a model in the plugin settings. The shared Add
connection form is available from the selector. Remote entries must first be
synchronized to this device; synchronization never applies them to a harness.
Only the connection ID and writing preferences are stored in plugin settings;
the Supervisor resolves credentials locally. A nonempty `connectionId` takes
precedence over the legacy file setting. A selected missing connection fails
explicitly rather than falling back to a different credential. A Plane
connection (`plane_api`, `plane_feed`) is refused when saving and when used.

The settings dialog exposes saved connections only; there is no connection-file
path field. Existing `connectionFile` values remain a backend compatibility
option and are preserved when editing other preferences. For compatibility, the
private local connection file contains `baseUrl`, `apiKey`, and an optional
`model`. Keep it outside tracked source and restrict its filesystem permissions
to the Supervisor account. Never put its contents in plugin settings, action
input, thread messages, or documents. An empty `connectionFile` resolves to
`Supervisor.config.database_url.with_extension("polish-upstream.json")`.
Explicit relative connection paths resolve from the Supervisor process working
directory. A model is required in settings or the file. The endpoint can be a
base path such as `/v1`, or a complete `/chat/completions` URL. Embedded URL
credentials, queries, fragments and redirects are rejected. Prefer HTTPS;
HTTP is supported for local or private upstreams.

For the legacy file path, only the path and nonsecret writing preferences are saved in plugin settings.
The API key is read locally and used only in the upstream Authorization header.
Errors report bounded generic messages or HTTP status codes, without returning
raw upstream bodies or transport errors. Requests have a 10-second connection
timeout, a 90-second total HTTP timeout and a 512 KiB response-body limit.

## Replies

With `autoReplies` enabled, the plugin supplies a standard managed automation
for completed thread turns meeting the configured reply-length threshold.
The hook uses the normal automation ledger, settings snapshots and receipts.
It runs after turn completion. Editing takes a separate upstream request and
can fail independently of the original turn.
The trigger length applies to the final reply's prose, not progress messages or
the total conversation. A reply with **at least** `minReplyChars` Unicode
characters qualifies, including one exactly at the threshold. Fenced and inline
code do not count. For example, a threshold of 800 triggers at 800 prose
characters or more; it does not ask the editor to produce an 800-character answer.
The original reply appears first and remains available when the polished version
arrives. A disabled plugin, disabled automatic replies, or a failed/interrupted
turn does not trigger automatic reply polishing.

`rewriteReply` accepts `{"turnId":"..."}`. Automatic hooks pass `{}` and
resolve the turn from their event, requiring its `sourceThreadId` to match
the target thread. Only stored terminal turns are eligible; manual actions
can also polish failed or interrupted turns while retaining their limitations.
The public final-phase nonempty `agentMessage` is preferred, with the last public
nonempty agent message as fallback for unrecognized phases. Private channels,
roles and origins cannot become targets. The reply must meet the
configured minimum and be no larger than 64 KiB.

Replies are reader-oriented rewrites, rather than constrained copyedits. The
model chooses length, structure, Markdown and wording. It can omit process logs,
repetition, technical detail, code or links; combine sections; translate jargon;
and add basic background, everyday analogies or clearly illustrative examples.
The reader's explicit needs and reading preferences take priority over the
preset and detail defaults. `copyedit` still favors light changes unless the
reader asks otherwise. The instruction retains truthfulness about project
outcomes, tests and limitations; illustrative explanations are not new claims
about what the agent actually did.

Each request has a system writing instruction followed by one user message
containing a JSON object:

```json
{
  "preferences": {"language":"zh-CN","preset":"clear","detail":"balanced","readerBackground":"Explain unfamiliar terms."},
  "messages": [
    {"time":"2026-10-15T10:00:00Z","role":"user","text":"Did the update work?"},
    {"time":"2026-10-15T10:01:00Z","role":"assistant","text":"The update completed; verification remains incomplete."}
  ],
  "target": 1,
  "turnStatus": "completed"
}
```

`target` is the zero-based index of the exact assistant message to rewrite, not
a text match and not necessarily the final array entry. The source appears only
once. The host uses the same persisted-public-text extraction as
[Text Context (`/summary`)](thread-summary.md): user inputs, delivered steers,
assistant commentary and original final answers, ordered by recorded chronology.
The execution-turn boundary and target history row exclude later turns and later
rows in the target turn. Earlier-turn history backfilled later remains eligible.
By default, only the latest **5 execution turns, including the target turn**,
are eligible, with at most **10,000 Unicode characters** across message text.
These are the plugin's configurable limits; the public `/summary` endpoint
retains its all-history default. The character budget includes the complete
target reply but excludes JSON keys, timestamps and writing instructions; it
is not a token limit. The target is reserved first, then the newest remaining
text is retained within the budget, trimming the beginning of the oldest
retained context message when necessary. Chronological order and the exact
target index are preserved, including earlier-turn backfilled history.
If the target reply alone exceeds the character budget, polishing skips with
`replyExceedsContextBudget`; increase the limit to polish it in full. The
plugin never rewrites a partially truncated target. Prior `polishedReply` presentations are
not substituted for original messages. Tools, operation summaries, command
output, reasoning and private/control messages are excluded. The Supervisor
prepares this context before the request; the model needs no device API access
or extra tool round trip.

Known local connection credentials and recognizable old API-key strings in
public text are replaced with `[credential omitted]` before submission. This is
a narrow credential filter, not general anonymization. The connection credential
is used only for transport authentication; it is never a prompt field.

The model returns the internal JSON envelope `{text, findings}`; the user sees
only `text`, whose layout is unrestricted. Reply handling no longer requires
lossless protection markers, unchanged bracket counts, or identical number and
technical-token multisets. Nonempty/bounded output, credential rejection,
source-concurrency checks and immutable original storage remain. Document file
editing has its own stricter checks below.

The original message `text` remains unchanged. A successful edit adds flattened
message metadata:

```text
polishedReply: {text, preset, language, model, sourceHash, createdAt, requestHash}
```

`sourceHash` is SHA-256 of the original UTF-8 reply. `requestHash` fingerprints
the editorial policy version, source, sanitized context, public settings and
effective model for duplicate suppression;
it excludes the connection path and credential. Identical requests skip the
upstream call. Before saving, the plugin rechecks terminal status and the
original text in a database transaction. It emits `thread.item.completed`
after the durable update so subscribers can refresh the edited presentation.
Action receipts contain identifiers and status, rather than the full reply.

The writing instruction preserves truthful outcomes while permitting information
selection and explanatory additions. It is not a semantic proof: compare the
original when needed. A new editorial policy version invalidates old copyedit
fingerprints, so an explicit repeat action can apply the reader rewrite policy.

## Documents

`reviewDocument` accepts `{"path":"guide.md","mode":"review"}`. `mode` is
optional and defaults to `documentMode`. Review returns findings, a proposed
full rewrite, the source hash, and a bounded unified diff without changing the
file. An explicit `mode:"rewrite"` or saved `documentMode:"rewrite"` permits
writing the proposal. The action operates on one explicit path in the thread's
workspace or worktree. This explicit action does not discover documents, execute
commands or create commits.

Paths must be workspace-relative and contain no traversal. Files must exist,
be regular strict UTF-8 text, and be no larger than 64 KiB. Accepted extensions
are `.md`, `.mdx`, `.rst`, and `.txt`. Every symlink path component is rejected;
canonical paths must stay inside the workspace. Hidden paths, vendor/build/
generated directories, generated-file headers and `AGENTS.md`, `CLAUDE.md`,
`SKILL.md` are excluded.

Markdown fenced and indented code, inline code, tables, frontmatter, complete inline links/images
(including their labels), and URLs are replaced by unique markers for the editor and restored
verbatim. Missing, reordered or duplicated markers and changed bracket counts reject the
proposal. Balanced parentheses in link targets are preserved; nested/escaped
labels and escaped or quoted targets are conservatively rejected.
Unclosed fences, inline code and frontmatter are rejected. MDX files, JSX,
HTML, brace expressions and RST directives/literal blocks are conservatively
skipped as unsupported markup. Numeric facts and recognizable technical tokens
must preserve their counts and exact spelling. This may reject translation
of technical terminology; the plugin never silently accepts a changed count.

Rewrites stage a temporary file in the same directory, preserve permissions,
flush it, recheck the source hash and atomically replace the original. If the
source changed during the upstream call, the action fails and preserves those
edits. Plugin writes are serialized. The filesystem does not offer a portable
compare-and-swap rename against unrelated editors: avoid concurrent external
writes during the final replacement. The diff is capped at 12,000 characters
and includes `diffTruncated`; the proposal remains available in the receipt.

## Automatic document review after a turn

`autoDocuments` is a separate, opt-in boolean, disabled by default. When enabled,
the managed successful-turn hook calls `afterTurn` instead of the reply-only
action. This hook does not use the reply-length condition: short or disabled
replies can still be followed by document review. Reply editing independently
honors `autoReplies` and `minReplyChars`.

`afterTurn` accepts the same optional `turnId` and event ownership rules as
`rewriteReply`, and requires a completed stored turn. It prioritizes up to five supported human documents recorded in the completed
turn's normalized `fileChange` items, then fills remaining slots from bounded,
read-only Git status results for modified, staged or untracked documents. The same containment, symlink,
generated, instruction-file, format and size restrictions apply. Selection is
alphabetical; `documentsTruncated` indicates additional eligible files. Recorded absolute paths are canonicalized and must remain inside the workspace;
relative paths use the workspace root. Failed and deleted change records are
excluded. Recorded paths take priority over dirty-worktree candidates. A nested
workspace excludes sibling repository files. If Git is unavailable, explicit
recorded paths remain reviewable and `documentScanError` reports the scan warning.
Shell-only committed edits without normalized `fileChange` paths cannot be
discovered automatically.

Automatic document processing always uses **review mode**, even when saved
`documentMode` is `rewrite`; automatic review never writes files. Explicit
`reviewDocument` remains the route for applying a rewrite. A file's review
failure is recorded individually and does not stop the remaining reviews.
The aggregate receipt includes reply status and per-document findings, source
hashes and a diff capped at 2,000 characters per file, under a 240 KiB output
limit. The full proposal remains available through explicit `reviewDocument`.
Git subprocesses clear the inherited environment, retain only the executable
path and standard temporary/system paths, and explicitly disable fsmonitor and
the untracked cache. Git scans are limited to 64 KiB and five seconds per command; the reply has a
65-second budget and each document review a 40-second budget, within a
300-second hook action budget.

The scan reflects the workspace's current dirty files, including changes made
before the completed turn; it does not claim turn-level authorship or provide
a pre-commit check. It runs after a successful turn and creates no commits.

## Connectivity and verification

`testConnection` accepts `{}` and sends a small connectivity request. Its
receipt exposes only connectivity status and the selected model. It does not
return the upstream reply, endpoint or credential. Connection probes allow up to
1,024 output tokens so reasoning models have room to complete a brief answer;
truncated responses are still rejected.

Focused backend tests, including mock HTTP and database/event integration:

```sh
cargo test -p pockymoe-runtime --lib plugins::content_quality --locked
```

An ignored live protocol check requires explicit local authorization and an
existing private connection file. Set its absolute path in
`POCKYMOE_CONTENT_QUALITY_LIVE_CONNECTION`. If the private file omits a model,
set `POCKYMOE_CONTENT_QUALITY_LIVE_MODEL` to the chosen upstream model. Then run:

```sh
cargo test -p pockymoe-runtime --lib \
  plugins::content_quality::tests::live_connection_and_editorial_protocol \
  --locked -- --ignored
```

The ignored `live_reply_and_document_actions` test additionally exercises reply
persistence, duplicate suppression, document review and explicit document
rewrite against that upstream, using a temporary workspace only.

The ignored `live_after_turn_reviews_git_document_without_writing` test verifies
the opt-in Git document scan and automatic review against the live upstream
without modifying its temporary document.
