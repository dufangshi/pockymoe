# Upstream connections

An API connection is saved independently of its consumers. Native Codex and
Claude Code can use different connections in different threads. Applying a
device default and selecting a connection for a plugin are separate actions.
Settings, harness pages, and plugin settings share one connection
form. Saving, model discovery, connection testing, and synchronization never write
harness configuration or restart a harness.

In Settings > Upstreams, manage saved connections first. Adding a connection
does not require selecting or installing a harness. To change the device default,
choose a harness and a compatible saved connection, then explicitly apply it.
Plugins select from the same saved connections in their own settings.

### Testing a connection

A test checks the saved settings first and sends nothing when they are invalid.
Then it sends **one real request** with a fixed short prompt to one model, never
anything from a conversation. The upstream may bill it, so nothing tests a
connection by itself: **Test connection** in Settings and `pockymoe model test
CONNECTION [--model MODEL]` say so and are the only triggers. It asks for a brief
answer but allows 1,024 output tokens, for models that spend part of that budget on
reasoning; an incomplete answer still fails.

A failure names the stage it stopped at (`configuration`, `network`, `tls`,
`authentication`, `protocol`, `model`, `limits`, `response`), a stable `code`, the
HTTP status, the time taken and what to do next. It never repeats what the upstream
said. A pass covers the tested model only. The last result for the current revision
is remembered and shown as `health` in `pockymoe model list`.

`POST /api/management/connections/{id}/complete` runs one text completion with a
saved connection and returns only `{"text","model"}`. It takes `system`, `user` and
an optional `model`, in any of the connection's protocols, with the same owner-only
access as the connection test. The desktop pet uses it for spoken summaries.

## Thread upstreams

In **Settings → Upstreams → Use in harnesses**, find Codex or Claude Code.
Under **Thread upstreams**, choose **Add upstream** and pick a compatible
local connection. Use **×** on a tile to remove it from the list without
deleting the connection. The locked sign-in follows the device default.
Choose **Save upstreams**, not **Apply**, to commit the list. Each harness accepts up to
17 connections: Responses for Codex, Messages for Claude Code. Each uses its
own model selection (up to 200 models), or its saved default and discovered
IDs. If discovery returns too many models, save a smaller selection first.

An active native OAuth login appears as **Native sign-in**. If a previously
applied API connection replaced the native login, first enable that connection
as a thread choice. Then restore the preserved native sign-in as the device
default to use both. Restoring the default changes local harness configuration;
saving the thread list or picking a thread model does not.

Open the thread's model picker. Choose an upstream on the left, then a model
on the right. Long names keep their beginning and end on the rail. Choose
one to see its full name above the models without switching the thread.
Only the model pick commits the change. Two threads can use the
same model ID on different connections. **The next request sends conversation
history and tool context to the selected upstream.** There is no automatic
fallback or protocol conversion. Changing connections reloads only that
thread's session. Codex forks its native session with history when crossing
between the device provider and a thread connection; the Pockymoe thread stays
the same. Switching between two thread connections keeps the Codex session ID.

The device owner manages this list independently of personal profiles, ACP
adapters, and agent access. `PUT /api/management/connections/thread-sources/{harness}`
accepts `previous` and `sources`, each a map of connection IDs to revisions.
The picker stores a source-qualified model ID. A process receives a short-lived
local credential, not the saved API key. The Supervisor checks the harness,
enabled revision and model before forwarding the original model ID. Editing a
connection does not change a pinned revision: choose **Use latest revision**
and save to adopt it. Removing or replacing a revision revokes its process
credentials. Reload affected sessions or select another upstream to continue.

## Selecting models

In Settings > Upstreams, filter by harness and open **Models** on a connection.
**Fetch models** uses the saved credential or the current draft. Search by ID or
name, select individual models or all matching results, and star the default.
Use **+** next to search to add a private model by ID. The **Missing**
filter includes manual IDs and models absent from the last discovery. Fetching
again preserves the selection and any overrides.

Each harness has its own selection. A batch window change applies to the
checked rows matching the current filter. Expand a row to edit its display
name, image input, reasoning levels and, for Codex, Grok and DSH, context
window. **Reset overrides** returns the row to automatic values. **Automatic
discovery** clears the entire selection for that harness when saved. Only
choose capabilities and limits the upstream supports. A higher window can
delay compaction and increase costs or cause the upstream to reject a turn.

Check individual reasoning levels in a model's details and choose a **Default
effort** from those levels. Without an explicit default the first selected
level in the list is the default. Removing the default clears that choice.
Clearing the last check returns to **Auto**, which uses discovered or native
capabilities. **Unsupported** explicitly disables the list. A checked `none`
offers an off setting alongside other levels. The harness controls how it
sends each level. For example, Codex can send `max` for an `ultra` turn.
Codex's `persistent` is a long-running effort, not a request to start a goal.
It can spend considerably more time and tokens. Select it only with a compatible
Codex installation and model. Automatic discovery does not add this level to
models that don't advertise it.
Check the levels and default in the apply preview before switching.

Expanded rows show reference input and output prices per million tokens for
matched models. **Catalog levels** fill gaps in discovery. **Reported levels**
come directly from the endpoint, including an explicit lack of reasoning.

DSH reuses explicit image and reasoning settings for the same model ID on the
same connection, even under automatic discovery. Each field is independent.
DSH's own selections take priority, followed by a saved connection-wide image
setting and then matching overrides from other harnesses. Conflicting overrides
leave the field on automatic discovery. Lists, context windows and defaults stay
separate. OpenAI-compatible DSH routes omit `ultra` and `persistent` and use the provider's
default until a thread selects a level. The Messages route uses native levels.
On older Supervisors set these fields under **Models → DSH** directly.

An upgrade does not rewrite an existing DSH profile. When the Web profile
starts, Pockymoe applies manual levels to older OpenAI-compatible routes in
the private launch patch. Manual levels override missing or automatically
discovered levels, even if discovery reported no support. This requires the same
applied connection revision, provider, endpoint, credential reference and
model ID. Native settings that differ from the saved projection are preserved.
If the connection has changed or you use custom patch layers, review the
levels under **Models → DSH**, save, then **Reapply** to DSH.

**Save** records the choices on this device. In **Use in harnesses**, choose
the connection and open **Apply** or **Reapply** to review the default, sources
and models. Applying updates the harness configuration and restarts its idle
sessions. A running task blocks application. The latest harness backup restores
the previous files and applied selection. The saved connection remains editable.

### Multiple sources in a device default

For Codex (Responses) and Claude (Messages), select models on two compatible
local connections. In the primary connection's apply dialog, include the other
connection. The primary supplies the default and optional subagent model, plus
the Codex review model. The thread picker shows the source with each model.
**Selecting a different source sends the conversation and its tool context to
that source.** There is no automatic fallback or protocol conversion. A group
can have up to 16 additional sources and 200 models in total.

Keep the device's Supervisor running at the applied address while using a group.
The harness sends a device-local group key and a source-qualified model ID to
`/api/harness-models/{harness}`. The handler rejects Relay requests, checks the
active key and selected ID, then forwards to the saved source with its original
model ID, credentials and headers. Applying a group rotates its key. Saving or
syncing a source leaves the applied credentials in use until reapplication.
Active groups and their backups retain private source snapshots. Group keys,
snapshots and usage totals stay on the device. Removing a source from a group
can make its previous thread choice unavailable. Select a remaining model to
continue. Separate plugin and agent permissions still apply.

Expand usage on a connection to see aggregate request counts, input and output
tokens and estimated cost by original model ID. Totals cover successful,
completed proxied responses. Dropped streams can be missed. Count-token requests
are excluded. Missing usage or pricing is marked unpriced. Consult the provider
for billing.

### Connection data

`modelPolicies` maps harness IDs to `modelIds`, `defaultModel`, `overrides` and
optional `subagentModel` and `reviewModel`. Overrides are keyed by original ID.
An override can specify `efforts` and a `defaultEffort` from that array.
An empty `efforts` array disables reasoning choices. Omit both for discovery.
Discovery facts stay in `catalog`. On an unchanged endpoint an omitted policy
map preserves the previous value and `{}` clears it. The management response
advertises `modelPoliciesSupported` and includes `routeUsage`. Explicit sync
transfers the policies. The destination discovers its own metadata and applies
its own selection. Update both Supervisors before syncing a connection with
policies. Older versions with strict readers can reject the new fields. Back up
the device's upstream directory before downgrading.

## Plane connections

Two more kinds hold credentials for the [Plane plugin](plane.md) rather than a
model API: `plane_api` (a Plane URL and API key, sent as `X-API-Key`) and
`plane_feed` (the Plane-Slack bridge's origin and its feed token, sent as a bearer
token). They are saved, listed, edited, synchronized and removed like the others,
but have no model, custom headers or model metadata, are never offered to a
harness, Content Quality or agents (the model proxy and `pockymoe model list`
skip them), and their **Test** checks the credential (`GET /api/v1/users/me/`, or a
feed probe) instead of asking for a completion. The connection the Plane plugin
uses cannot be removed until its settings select another.

## Agent access

An agent on the device can call models through a saved connection without holding
its key: for an experiment, an evaluation script, a second opinion. The owner
opens each connection to agents separately. It is off until then.

- **Turn it on:** Settings > Upstreams, a connection's menu, **Agents can call it**;
  or `pockymoe model allow CONNECTION` with the computer's own CLI credential
  (`deny` turns it off). The row then carries an **Agents** mark. The choice
  belongs to this device: it is stored beside the connections, is not
  synchronized, and stays with the connection when it is edited.
- **What an agent sees:** `pockymoe model list` ([below](#the-model-catalog)) gives
  each source's id, name, formats and models. It never includes a key, a custom
  header or the upstream's address.
- **How it calls:** `pockymoe model call CONNECTION TEXT` prints one answer
  (`model ask` is the same command under its earlier name). For an SDK,
  `eval "$(pockymoe model env CONNECTION)"` sets the OpenAI and Anthropic variables:
  the base URL and a **model key**. Only `model env` prints that key
  (`pockymoe model --help`).
- **The model key** (`pmk_…`) belongs to one thread and opens only the model
  proxy: it cannot send messages, create threads or read files, so a script or a
  config file may hold it. It is signed with a device key in
  `<database>.model-proxy.key`, stays the same across restarts, and stops working
  when its thread is deleted. Deleting that file retires every model key.

The base URL is `http://127.0.0.1:PORT/api/agent-models/{connection}` on the
Supervisor (OpenAI clients add `/v1`). The Supervisor accepts a model key, or the
local CLI credential, as `Authorization: Bearer`, `x-api-key` or
`x-goog-api-key`, drops
every credential the client sent, adds the connection's own, and streams the
upstream's answer back as it arrives.

| Reachable | Route after the base URL |
| --- | --- |
| OpenAI-compatible | `v1/chat/completions`, `v1/responses`, `v1/embeddings` |
| Anthropic | `v1/messages`, `v1/messages/count_tokens` |
| Gemini | `v1beta/models/NAME:generateContent`, `:streamGenerateContent`, `:countTokens`, `:embedContent` |
| Model listing | `GET v1/models` (`v1beta/models` for Gemini) |

Everything else answers 404, so the key cannot reach an upstream's files, batches
or account administration. A request body is at most 32 MiB and a request may run
for 15 minutes. If a response contains the key, the stream is cut. Each request is
logged with the calling thread, the connection, the route and the status, never
its content.

Who can call: a thread of this device, with its model key or its CLI credential, for the
connections opened to agents; the computer's own CLI credential, for every
connection. Requests arriving through the Relay or from another device are
refused. A share recipient who can prompt a
thread can make its agent spend an open connection's quota, as with the harness's
own model: open only connections you accept that for.

## The model catalog

`pockymoe model list` answers "which models exist on this device, who serves them,
and how do I use each one" from one place. The model menus, thread creation and
template checks use the same sources, so a model offered here can be chosen there.

- `--agent AGENT` lists what one agent can select and reads its current models.
  Without it nothing is started: each harness shows its remembered list, with
  `status` (`live`, `remembered`, `outdated`, `configured`, `notProbed` or `failed`)
  and `checkedAt`.
- `--workspace WORKSPACE` applies that workspace's configuration. Inside a thread the
  default is the thread's own.
- `--device DEVICE` asks another of your devices. When it is offline the last answer
  is shown with the time it was taken; such a list is for reading, and creating a
  thread checks again. Only the caller that received an answer can read it back, and not
  once others can control that thread. A device with an older version answers with what
  it has. A thread on a person's profile gets no list from another device, because the
  answer would name the owner's connections.

Each source is a saved connection, a harness's own sign-in (`native`) or a saved
profile. It carries `callable` (agents may call it directly), `defaultFor`,
`groupFor` and `threadSourceFor` (the harnesses it serves), `health`, and `models`.
A model has two separate identities:

- `modelId` is the upstream's name for it, for `model call --model`.
- `selectableBy[].selectionId` is what `thread create --model` takes for that agent.
  The two can differ, and sources that serve the same model stay separate entries.

`reasons` says why a source cannot be used. Listing never sends a paid request. A
thread others can control sees only what it may use. Older CLIs keep the previous
`modelList` operation.

## Managing connections from an agent

Being allowed to call a connection includes testing it, but never changing one.
Creating, editing, synchronizing and removing connections, and deciding which ones
agents may call, is off for an agent's thread until the owner turns on **Let agents and other devices manage upstreams** in Settings >
Upstreams, or runs `pockymoe model allow --manage` with the computer's own CLI
credential (`deny --manage` turns it off). It is one switch per device, it is not
synchronized, and no agent can turn it on. Shared threads, guest turns, threads
others can control, org sandboxes and requests from other devices never manage
connections. The computer's own CLI credential always can.

| Command | What it does |
| --- | --- |
| `model create` | Saves a connection. It serves nothing until applied, and agents cannot call it until allowed |
| `model update CONNECTION` | Changes the given fields only. `--revision` refuses when it changed meanwhile |
| `model test CONNECTION` | [One real request](#testing-a-connection) |
| `model delete CONNECTION [--force]` | [Removes it](#removing-a-connection) |
| `model sync CONNECTION --from-device DEVICE` / `--to-device DEVICE` | Copies it, with its key, between two of your devices |
| `model allow` / `deny CONNECTION` | Whether this device's agents may call it |

- Keys come from a hidden prompt, `--api-key-stdin` or `--api-key-env VARIABLE`, and
  custom headers from a file. There is no option that takes a key as text, and no
  command prints a saved key or header value.
- Changing the address or the API format requires the key again (and the custom
  headers, or `--clear-headers`), so a saved key only ever goes to the endpoint it
  was entered for.
- Editing a connection does not change a harness that uses it. The answer lists the
  harnesses still on the previous version.

## Removing a connection

Settings and `pockymoe model delete` show the same plan before anything changes: the
harnesses whose default or group uses the connection, thread upstreams, a DeepSeek
route an open session still runs on, commit and PR text, the affected sessions, and
the templates that name it. Nothing else counts as use: agent access, closed sessions and
templates do not keep a connection.

- **Not in use:** it is removed.
- **In use:** it stays, unless the owner confirms **Force remove and restore
  defaults** or passes `--force`. Then each harness that had it as its default, alone
  or in a group, returns to its [own sign-in or configuration](#harness-local-sign-in-and-native-configuration).
  The plan says beforehand when that harness needs signing in. Where it was only an
  extra thread upstream, just that entry goes and the default stays. Commit and PR text
  asks for another connection.
- **Used by a plugin:** it stays even with `--force`. Change the plugin's connection or
  turn the plugin off first.
- **While a session is running on it:** nothing changes, and the refusal says so.

Removal is refused when the plan changed since it was shown (`impact_changed`). All
files change together: a failure restores them, and an interrupted removal is undone
at the next start. Sessions, templates and schedules that name the removed source
report it as missing; they are never sent to another upstream instead. Copies on other
devices stay, and removing a copy does not revoke the provider's API key.

## Local storage and migration

Connections are stored privately beside the Supervisor database in
`<database>.upstreams/connections.json`. API keys, custom header values, and
provider-owned native fragments remain on the device. List and save responses
omit API keys and mask custom header values. Empty keys preserve an existing key
only while the endpoint and protocol stay unchanged. Edits require the current
opaque `revision`; successful edits create a new random revision. Omitting
`headers` preserves the saved private header map on an unchanged endpoint and
protocol; an explicit empty object removes custom headers.

Existing saved CC Switch-derived profiles migrate with their IDs intact. Migration
retains provider-owned native options, custom headers, authentication mode, and
context windows, and records existing active bindings. It never changes native
files. Profiles with the same name remain separate connections. Removing a local
copy does not cause its legacy profile to be imported again automatically.

Supported model protocols are `openai_chat`, `openai_responses`, `anthropic`, and
`gemini` (and the two [Plane kinds](#plane-connections)). Protocol describes the wire API, not the model brand. For example,
Gemini models behind an OpenAI-compatible proxy use `openai_chat`. OAuth sessions
are not synchronized.

Harness compatibility follows the native adapters. A connection is offered to a
harness when its saved protocol, or another format its upstream was seen to serve
(see below), is one the harness speaks. The saved protocol is preferred, except
that DSH uses Responses only for an upstream that serves nothing else it speaks:
on a Responses connection whose endpoint also serves Chat Completions it uses
Chat Completions.

| Harness | Connection protocols |
| --- | --- |
| Codex | `openai_responses` |
| Claude | `anthropic` |
| Gemini CLI | `gemini` |
| Grok | `openai_chat`, `openai_responses` |
| DeepSeek Harness | `openai_chat`, `anthropic`, `openai_responses` |

Grok's native adapter does not support custom HTTP headers. Applying a connection
that requires them to Grok returns an error instead of silently dropping them;
the connection remains usable by plugins and supported harnesses.

Applying validates the protocol and selected model, takes the normal harness and
maintenance gates, and writes through the existing native configuration backup
and rollback engine. Busy harnesses return a conflict; the saved connection stays
available. Bindings track the applied connection revision separately from its
latest saved revision. Native backup restoration is reflected in the binding list.
Each backup also retains its previous binding, including when the same connection
was reapplied with a different model or revision. Restoring it does not revert the
saved connection; applying its newer revision remains an explicit choice.

## Upstream metadata

The Supervisor records what the upstream declares about itself in the
connection's `catalog`: the wire formats it serves and each model's facts. It is
gathered when a connection is added, when its URL, protocol, key, authentication
type or custom headers change, when models are loaded for a saved connection, and
before the first apply of a connection that has none. Renaming keeps it. An
unreachable upstream still saves; the metadata stays absent until a later load.
Clients cannot supply it.

- **Formats.** One empty request per wire format (`{}` to Chat Completions,
  Responses, Messages and Gemini `generateContent`, with that format's
  authentication). An existing route rejects the body (400/422) without
  generating anything; 404/405 means the endpoint does not serve the format, and
  401/403 means it does not accept this credential in that format. Gemini needs
  a model ID, so it is checked only when one is known.
- **Model facts.** Model discovery reads, when declared: the display name;
  `aliases`; the context window (`context_window`, `context_length`,
  `max_model_len`, `max_input_tokens`, `inputTokenLimit`,
  `top_provider.context_length`, llama.cpp `meta.n_ctx` then `meta.n_ctx_train`);
  the output limit (`max_output_tokens`, `max_completion_tokens`,
  `outputTokenLimit`, `top_provider.max_completion_tokens`, `max_tokens`); input
  modalities (`architecture.input_modalities`, `input_modalities`, `supports_vision`/`supportsVision`,
  `supports_audio_input`, `supports_pdf_input`, or a `vision`
  capability); and reasoning levels (`reasoningEfforts`/`reasoning_efforts`,
  `capabilities.reasoning_effort`, with `supportsReasoningEffort: false` meaning
  none). A fact the upstream does not declare stays unknown rather than guessed.
- **Owner model image overrides (`modelInputs`).** The shared Relay and bundled
  model catalog imports LiteLLM's `supports_vision` (and audio/PDF input flags)
  as `input` modalities and fills missing `input` on discovered models (such as
  `deepseek-v4-1-flash-1017`). In **Settings → Upstreams**, the owner can
  inspect the catalog default and explicitly check or uncheck **Accepts images**
  per model. Apply and Reapply show the saved choice. Only legacy devices
  without the Models editor still offer the checkbox during application.
  Owner `modelInputs` overrides win over both upstream
  `/models` declarations and the catalog.

Applying a connection uses the declared context window of the selected model; a
window carried over from an imported native configuration applies only to models
without one. DSH declares every model the upstream lists (up to 200, the selected
and earlier ones first) with its declared name, context window, input modalities
(filtered to DSH's `["text", "image"]` schema union for both `llm-pi-ai` `input`
and `llm-deepseek` `inputModalities`) and reasoning levels. Missing names, input
modalities and reasoning levels first use the shared Relay model catalog, then
owner `modelInputs` overrides take precedence. Other missing facts fall back to
Codex's model catalog
(`codex debug models`, cached for ten minutes). Routes retained only to resume
earlier threads keep their previous capabilities. Reapplying a current model
after clearing its overrides drops the old image and reasoning settings.
Each Codex run is limited to twenty seconds in total, covering its exit and the
closing of its output, and to 16 MiB of output; its process group is stopped
when either limit is hit, and the run then contributes no facts. Shared pricing context sizes never replace
endpoint/native limits. The output limit is not written, because DSH would send it
as every request's output cap. Applying writes the metadata as last gathered;
apply again after loading models to pick up changes.

Each OpenAI-compatible DSH connection has its own stable provider ID, endpoint,
credential reference and retained model list. Applying another connection no
longer relabels or reroutes the earlier connection's models. The old shared
`remote-codex` provider is retained for existing ACP session values; it is not
silently reassigned. Applying a connection reconstructs missing isolated routes
for previously applied profiles from their saved endpoint, credential and model
catalogs, within the same backup and conflict checks. Saved-only profiles are not
applied. Existing isolated routes and unrelated native providers are preserved.
Once isolated entries exist, the old mixed list is omitted from the menu; a
thread's current old choice stays visible until it is explicitly switched.
For installations with the old mixed list, apply a connection and select its
isolated provider/model entry in affected threads. If a historical profile has no
saved model catalog, reapply that connection after refreshing its model list;
the old union cannot reliably reveal which endpoint originally owned each model.

Metadata belongs to the device that gathered it. Synchronization does not copy
it; the destination gathers its own after importing.

## Harness-local sign-in and native configuration

Each harness's selector also offers **Account sign-in** or **Native config** when
the device detects a usable native option. Choose it and click **Apply** to switch
back from a saved API connection. Selecting an option alone changes nothing.
An already active native option is selected automatically; applying it again is
unnecessary. The native option remains selectable even without a compatible saved
API connection. Older Supervisors that do not report native availability do not
show this option.

The native baseline belongs to one harness on one device. It is not a saved API
connection: it is excluded from the account directory, synchronization, and plugin
connection pickers. The Supervisor preserves the baseline before applying a
managed connection, so switching between several API connections does not replace
the original baseline with the previous API connection. Restoration updates only
provider-owned configuration and necessary authentication fields, keeping unrelated
settings such as hooks and MCP servers. Grok also restores the native context
window and removes generated model entries that have no remaining user fields.
OAuth credentials that stay in the
harness's own credential store are not copied into a generic connection.

Availability is a local credential/configuration check, not a remote provider
authentication test. Expired, unrefreshable credentials do not count as usable.
The apply operation rechecks availability and the selected native revision under
the usual maintenance and harness gates. Conflicting edits or a busy harness
leave the current selection unchanged and return an error.

Detection reads the harness's supported local configuration and credential files.
Claude's default macOS configuration also supports its Keychain entry, with a
bounded lookup. Codex credentials stored only in an OS keyring are not detected;
its `auth.json` credentials are supported. A configured credential helper is not
executed just to populate this list. Local checks cannot establish whether an
opaque refresh token has been revoked by the provider.

## Account directory and explicit synchronization

Devices publish only `{id, name, protocol, revision}` over their authenticated
relay tunnel. The relay persists these advertisements per device and returns only
the authenticated owner's directory, adding device names and online status. It
does not persist endpoints, models, credentials, custom headers, native fragments,
or encrypted connection payloads. Offline advertisements remain discoverable;
they are the device's last reported inventory, not proof that a copy is available.

The connection list merges replicas by ID, with each source's opaque revision.
Different revisions are shown as a conflict; they are not ordered using device
clocks and are never silently merged. Names are display metadata, not identity
or authority. A missing or older relay leaves local connections available and
reports account-catalog unavailability.

**Sync** copies a connection to the selected device. **Apply** is a separate
harness operation. A successful sync is sufficient for a plugin to select the
connection. After copying, the destination can use its local credentials while
the source is offline. Changes are pulled explicitly, not pushed automatically.

Credential synchronization requires both devices to be bound to the same account
key, to have valid device certificates, and to have device-to-device access
enabled. Browsing the directory does not enable peer access. A peer certificate
alone never authorizes exporting an upstream credential:

1. The owner's browser sends an encrypted, signed request to the source for a
   short-lived transfer authorization, scoped to the target device, connection ID,
   and source revision. The response contains a random token, not the API key.
2. The browser passes the token to the destination's synchronization endpoint.
3. The destination uses the existing certified HPKE peer transport to request the
   exact connection. The source verifies the target identity, token, expiry,
   revision, and the issuing browser's continuing owner authority.
4. The source consumes the token and returns the configuration inside the encrypted
   peer response. The destination validates it and atomically saves its local copy.
   The browser receives only the redacted connection summary.

Authorizations expire after two minutes and are single-use. The source stores
only a token hash and bounded authorization metadata. Retry after an interrupted
transfer requests a new authorization. Updating a differing local revision also
requires its `expectedRevision`; concurrent local edits are not overwritten.
Same-revision imports are idempotent. A source revision change requires refreshing
and authorizing the new version. The relay can withhold or misrepresent directory
metadata, but cannot replace certified device identities or authorize an export.

`pockymoe model sync` uses the same exchange between two of your devices without a
browser. The other device must have **Let agents and other devices manage upstreams**
on: its own owner setting, not the peer certificate, permits handing out or storing a
key. A copy that differs is kept unless `--replace` is given, for the exact revision
that was shown. The copy is not applied to a harness, and the permission for agents to
call it is not copied.

[Removing a local copy](#removing-a-connection) withdraws that device's advertisement
and leaves other copies intact. A plugin conflict names Content Quality (including
an enabled override in an open thread) or Plane (including the bridge's write
connection). Disabling a plugin on the device releases its references. Its
saved selection stays in place, so select a replacement before using it again
if you deleted that connection. Local-only operation works without a relay or account and
only cross-device discovery and synchronization require the relay.

## HTTP interface

These management routes use the existing owner access boundary. Shared users
cannot list connections, apply them, or authorize transfers. Responses use
`Cache-Control: no-store`.

| Method and path | Purpose |
| --- | --- |
| `GET /api/management/connections` | Local connections, bindings, harness-local native availability, and account discovery metadata |
| `POST /api/management/connections` | Save connection; never apply |
| `GET /api/management/connections/{id}/removal` | What [removing it](#removing-a-connection) changes, with an opaque `impact` |
| `DELETE /api/management/connections/{id}?force=&impact=` | Remove this device's copy. Without `force`, only when nothing uses it; a stale `impact` is refused. A 409 carries the current plan in `details.plan` |
| `PUT /api/management/connections/agent-management` | `{enabled}`: whether agents and the owner's other devices manage connections |
| `POST /api/management/connections/models` | Gather an unsaved draft's metadata without saving it |
| `POST /api/management/connections/test` | Test an unsaved draft with a small text request |
| `POST /api/management/connections/{id}/models` | Gather metadata using saved credentials and record it |
| `POST /api/management/connections/{id}/test` | Test saved connection, optionally overriding `model`. A failure is a 400 with the stage, code and advice in `details.diagnosis` |
| `POST /api/management/connections/{id}/apply` | Apply `{harness, model?, revision?, sources?}`. For a group, `sources` maps each additional connection ID to its expected revision. |
| `POST /api/management/upstreams/native/{harness}/activate` | Restore this harness's native option; body `{revision?}` |
| `POST /api/management/connections/{id}/transfer-authorizations` | Source owner authorizes `{targetDeviceId, revision}` |
| `POST /api/management/connections/{id}/sync` | Destination imports `{sourceDeviceId, revision, token, expectedRevision?}` |
| `POST /api/peer/connections/{id}/export` | Certified encrypted peer consumes `{token, revision}` |

The connection list's optional `native` object is keyed by harness ID. Each entry
contains `available`, `active`, `kind` (`oauth` or `config`), and an opaque
`revision` when a native baseline exists. No credentials or native configuration
are returned. Clients omit the native choice when availability is false or the
field is absent, and send its revision when applying the choice.

Both model routes return `{models, truncated, protocols, checkedAt}`; each model
has `id`, `name` and, when declared, `aliases`, `contextWindow`, `maxOutputTokens`,
`input` and `reasoning`. List and save responses include the recorded `catalog`
in the same shape (`{checkedAt, protocols, models, truncated?}`).

The save body contains `name`, `protocol`, `baseUrl`, `apiKey`, optional `model`,
`authType`, and `headers`; edits also supply `id` and `revision`. Native fragments
are retained internally and cannot be injected through a new generic connection.
Model identifiers can be entered manually if discovery is unavailable. Tests use
the selected wire protocol and may incur provider usage. Errors never return raw
provider response bodies or transport errors containing credentials.
