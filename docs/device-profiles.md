# Personal profiles on a shared device

A device belongs to one owner. Besides sharing it, the owner can give a
recipient **their own profile**: their own harness sign-ins, git identity, SSH
key and host token, used by the conversations that person starts on the device.
The grant field that gives it is `ownProfile` ([grant values](account-key-trust.md#grant-values)).

This is not available in the Web yet. The device stores profiles, pins threads
to them and runs their harnesses in them as described here.

## Not a security boundary

A profile keeps each person's sign-ins, git identity and keys apart, so commits,
pushes and harness usage are theirs and are billed to them. It does not protect
them: every profile's agents run as the same operating-system user as the
owner's. Any agent on the device, the owner's or a recipient's, can read every
profile's credential files, and the reverse. Give a profile only to someone you
would trust with your own sign-ins. A real boundary (an operating-system user or
a container per profile) is not a goal of this feature.

A profile launch sets HOME to the profile's own home, so files tools find
through `~` (`~/.netrc`, `~/.aws`, `~/.npmrc`, `~/.docker`, `~/.kube`, shell rc
files, gcloud and glab configuration) are the profile's. What is still shared:

- anything named by an absolute path or found outside HOME: system
  configuration under `/etc`, and any program or file an agent reaches by the
  owner's full path;
- the toolchain directories a launch keeps at the owner's locations (see
  [Launch environment](#launch-environment)), including what they hold, such
  as cargo's `credentials.toml` in the owner's `CARGO_HOME`;
- the owner's `~/.ssh/known_hosts`, trusted read-only.

## Who has one

- The **owner** keeps the real HOME as the implicit owner profile. Nothing about
  it changes.
- A **recipient** has a profile while a live signed grant on the device names
  their user ID and account key and carries `ownProfile`. Only a `workspace` or
  `device` grant with `threadAccess: control` and `canCreateThreads` can carry
  it, and only a protected (bound) device verifies who acts, so only such a
  device has profiles.

## Storage

```text
<database>.profiles/            0700
  <pid>/                        0700; pid = first 22 characters of base64url(SHA-256(userId))
    profile.json                {version, userId, label, createdAt}; no secrets
    home/                       0700; the profile's pseudo-HOME
```

The directory is created the first time the recipient starts a conversation
with a live `ownProfile` grant. It sits under the database path, which the
sandbox credential-mount source policy refuses, so no agent's credential
proposal can mount it.

A profile belongs to the account key it was created for. A live grant that names
the same user with another key does not enable it: their next conversation is
refused with 409 `profile_key_mismatch`, and the owner's list marks the profile
`keyMismatch` until the owner deletes it. `pockymoe bind --reset` removes grants
and clears every profile's key: the profiles become disabled, their files stay,
and no grant from a later binding enables them until they are deleted.

The device records each profile in `identity_profiles` (user ID, account key ID,
label, directory name, created, last used, deleted, generation).
`threads.profile_user_id` names the profile a thread is pinned to (NULL for the
owner's) and `threads.profile_generation` which creation of it;
`thread_turns.profile_user_id` names the profile each turn ran with.

## Which profile a thread uses

A thread is pinned when it is created and keeps its profile.

| Created by | Profile |
| --- | --- |
| The owner (Web, CLI, import, plugin delivery) | The owner's |
| A recipient with a live `ownProfile` grant (`POST /api/threads/start`, `POST /api/workspaces/{id}/threads`) | Theirs |
| A recipient without one | The owner's, as for any share |
| An agent: subthread, delegate or detached thread | Its creating thread's |
| A fork, including a fork to another harness | The source thread's |
| A harness switch | Unchanged |

The request body cannot choose a profile; the device resolves it from the signed
browser identity. Only the owner may name a `parentThreadId` when starting a
thread over HTTP (403 `forbidden` for anyone else), since a subthread takes its
parent's profile. Automations and goals run on their thread's profile. The thread
DTO reports `profileUserId` for a person's profile, and the prompt item of each
turn carries `profileUserId` too, so a reader can tell when the owner drove a
person's thread.

## Who may drive a thread

- **The owner** may drive any thread. On a thread pinned to a person, the turn
  runs with that person's profile.
- **The profile's holder** may drive their own threads, and owner-profile threads
  their grant reaches, as before.
- **Anyone else** may read a person's thread under their own grant, but every
  control action on it (prompt, goal, steer, respond, fork, interrupt, settings,
  automations, uploads) answers 403 `profile_mismatch`. A control action on a
  thread the device does not know answers 404 `not_found`; thread IDs in paths
  are percent-decoded before the check, as the handlers decode them.
- **Agents** follow the same rule. A message, question, stop, close or delete
  for a thread pinned to a person (`pockymoe thread send`, `ask`, `stop`, the
  MCP tools that use them) comes only from a thread pinned to the same profile;
  the machine's own credential acts for the owner and may. Another device never
  drives such a thread. Anything else answers `profile_mismatch`.

## Disabled profiles

A profile is disabled when no live grant gives it any more: the grant was
removed, expired, narrowed or edited to drop `ownProfile`, or the profile was
deleted. Its threads become read-only for everyone, the owner included: prompts,
goals, automation runs, settings, compaction, harness switches, new subthreads,
forks and harness loads answer 409 `profile_disabled`. The device ends the
harness processes of disabled profiles when a grant changes or is removed, and
once a minute for grants that expired or were removed by `bind --reset`. The
files stay until someone deletes them; a later live grant enables the same
profile again. After a deletion, the holder's next conversation starts an empty
profile under the same name as a new generation; threads of the deleted one stay
read-only.

## Launching

A thread's harness runs in the profile it is pinned to. Every thread operation
that loads or forks a harness (start, prompt, resume, fork, rewind, and the
background model probe it starts) runs in the thread's profile. A `pockymoe`
command an agent runs from the thread inherits the harness's environment, and
the device resolves the thread from its credential: the models `pockymoe
models` lists and `pockymoe thread new` checks are the calling thread's
profile's. If the device cannot read a thread's profile, nothing launches for
it (`profile_unavailable`) and the owner-only checks below refuse.

Profile launches run on **Linux only**, and only through ACP adapters:

- On another platform a harness may keep its sign-in in the OS keychain, which
  every profile shares (for example Claude Code on macOS). A profile-pinned
  thread there refuses to start with 409 `profile_launch_unavailable`.
- Codex and Claude run through their ACP adapter (`acp:codex`, `acp:claude`)
  in a person's profile, never the native runtime: a thread a person starts is
  pinned to the adapter even when the request asks for the native one. A thread
  that names a native runtime answers 409 `profile_harness_unsupported`.
- Cursor and Copilot keep their sign-ins in the shared OS keyring and answer 409
  `profile_harness_unsupported`. Gemini runs with the profile's
  `GEMINI_CLI_HOME`; only its interactive sign-in is not offered to a profile.

Every refusal comes before any session or worktree exists. Nothing ever falls
back to the owner's sign-ins. Owner-profile threads are unaffected.

### Launch environment

`h` is the profile's `home/` and `p` its directory (`h` is `p/home`). A profile
launch does not inherit the Supervisor's environment. It keeps only these plain
settings: `PATH`, `HOME`, `USER`, `LOGNAME`, `SHELL`, `LANG`, `LANGUAGE`,
`LC_*`, `TERM`, `COLORTERM`, `TZ`, `TMPDIR`, `TMP`, `TEMP`, `LD_LIBRARY_PATH`,
the proxy variables (`HTTP_PROXY`, `HTTPS_PROXY`, `NO_PROXY`, `ALL_PROXY`, also
lower-case), the CA bundle variables (`SSL_CERT_FILE`, `SSL_CERT_DIR`,
`NODE_EXTRA_CA_CERTS`, `REQUESTS_CA_BUNDLE`, `CURL_CA_BUNDLE`, `GIT_SSL_CAINFO`)
and the toolchain homes (`CARGO_HOME`, `RUSTUP_HOME`, `RUSTUP_TOOLCHAIN`,
`npm_config_prefix`, `NPM_CONFIG_PREFIX`, `GOPATH`, `GOMODCACHE`, `GOROOT`,
`PNPM_HOME`, `NVM_DIR`, `VOLTA_HOME`, `BUN_INSTALL`, `JAVA_HOME`, `PYENV_ROOT`,
`RBENV_ROOT`). The hub's own Treer identity and a proxy equal to its workload
proxy are left out. Everything else is dropped. Pockymoe then adds what it
passes on purpose (the thread's `POCKYMOE_*` variables, a bound integration
identity, the managed PATH, adapter settings) and the profile's own variables.
Nothing is copied or linked from the owner's home into the profile.

| Variable | Value |
| --- | --- |
| `HOME`, `ZDOTDIR` | `h`: shells (`$SHELL -lc`, Claude's shell snapshot) read the profile's rc files, never the owner's |
| `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME`, `XDG_CACHE_HOME` | `h/.config`, `h/.local/share`, `h/.local/state`, `h/.cache` |
| `GNUPGHOME` | `h/.gnupg` (created `0700`), with its own agent socket |
| `CODEX_HOME` | `h/.codex` |
| `CLAUDE_CONFIG_DIR` | `h/.claude` |
| `GEMINI_CLI_HOME` | `h` (the CLI appends `.gemini`) |
| `GROK_HOME` | `h/.grok` |
| `DSH_HOME` | `h/.dsh` |
| `OPENCODE_HOME` | `h/.local/share/opencode` |
| `GH_CONFIG_DIR` | `h/.config/gh` |
| `GIT_CONFIG_GLOBAL` | `h/.gitconfig`; git reads neither `~/.gitconfig` nor the XDG file, so the owner's identity and credential helper are not used |
| `GIT_CONFIG_NOSYSTEM` | `1`: nor the system file, which may hold a credential helper |
| `GIT_SSH_COMMAND` | see below |
| `GIT_TERMINAL_PROMPT`, `GH_PROMPT_DISABLED` | `0`, `1` |
| `DBUS_SESSION_BUS_ADDRESS` | `disabled:`, so no tool reaches the OS keyring, which is the owner's |
| `XDG_RUNTIME_DIR` | `p/run` (created `0700`), so nothing finds the owner's session bus at `$XDG_RUNTIME_DIR/bus` |
| `PATH` | `p/bin` first, holding the profile's `ssh`, `scp` and `sftp` (below) |

Before a Codex launch the profile's `h/.codex/config.toml` gets
`cli_auth_credentials_store = "file"` and `mcp_oauth_credentials_store =
"file"`, so its sign-in and MCP tokens are files of the profile, never keyring
entries; the rest of the file is kept. A file that is not valid TOML, or a
`h/.codex` or `config.toml` that is a symbolic link, refuses the launch
(`profile_codex_config_invalid`, `profile_codex_config_link`).

Because HOME moves, toolchains stay at the owner's real locations: `CARGO_HOME`,
`RUSTUP_HOME`, `GOPATH`, `GOMODCACHE`, `NVM_DIR`, `PYENV_ROOT`, `RBENV_ROOT`,
`BUN_INSTALL`, `VOLTA_HOME` and `PNPM_HOME` keep the owner's value, or point to
their default place under the owner's HOME when that directory exists;
`NPM_CONFIG_PREFIX` and `npm_config_prefix` only when the owner set them. Only
toolchains are kept this way, never configuration or credential directories.
Antigravity also gets `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=true`, so its token is
a file under the profile (`h/.gemini/antigravity-cli`), not in the shared
keyring.

Without a session bus or the owner's runtime directory, `systemctl --user`,
rootless `podman` and other tools that need the user's systemd or D-Bus session
do not work in a profile launch.

git's SSH command uses only the profile's keys:

```text
ssh -F none -o IdentitiesOnly=yes -o IdentityAgent=none -o BatchMode=yes \
    -i h/.ssh/id_ed25519 [-i h/.ssh/id_ecdsa] [-i h/.ssh/id_rsa] \
    -o 'UserKnownHostsFile=h/.ssh/known_hosts <owner HOME>/.ssh/known_hosts' \
    -o StrictHostKeyChecking=accept-new
```

`-F none` skips the owner's `~/.ssh/config`, which may name the owner's key for
a host; OpenSSH finds `~/.ssh` through the user database, not `$HOME`, so the
options must be explicit. `id_ed25519` is always named; the others when they
exist. A key that resolves into the owner's `~/.ssh` (for example through a
link placed in the profile) is left out. With no key, ssh fails to
authenticate; it never uses the owner's agent. The owner's known_hosts is
trusted read-only, and new hosts are recorded in the profile's.

Plain `ssh`, and `scp`, `sftp` and `rsync` that run it, use the same rules:
`p/bin/ssh` runs the device's ssh with `-F none` (a profile's own
`~/.ssh/config` is not supported), `IdentitiesOnly`, `IdentityAgent=none`, the
profile's keys and the same known_hosts; `p/bin/scp` and `p/bin/sftp` run the real ones
with `-S p/bin/ssh`. The shims are written again at each launch. A program that
names the real ssh by its full path bypasses them.

As a second guard after the allowlist, the launch removes the owner's ambient
credentials by name, even when a caller added one: `SSH_AUTH_SOCK`,
`SSH_AGENT_PID`, `SSH_ASKPASS`, `GIT_ASKPASS`, `GH_TOKEN`, `GITHUB_TOKEN`,
`GH_ENTERPRISE_TOKEN`, `GITHUB_ENTERPRISE_TOKEN`, `GH_HOST`, `GITLAB_TOKEN`,
`GIT_AUTHOR_NAME`, `GIT_AUTHOR_EMAIL`, `GIT_COMMITTER_NAME`,
`GIT_COMMITTER_EMAIL`, `GIT_CONFIG_PARAMETERS`, `GIT_CONFIG_COUNT`,
`OPENAI_API_KEY`, `OPENAI_BASE_URL`, `CODEX_API_KEY`, `ANTHROPIC_API_KEY`,
`ANTHROPIC_AUTH_TOKEN`, `ANTHROPIC_BASE_URL`, `CLAUDE_CODE_OAUTH_TOKEN`,
`GEMINI_API_KEY`, `GOOGLE_API_KEY`, `GOOGLE_GEMINI_BASE_URL`,
`GOOGLE_APPLICATION_CREDENTIALS`, `AGY_ADC_AUTH`, `XAI_API_KEY`,
`DEEPSEEK_API_KEY` and `OPENROUTER_API_KEY`. The ACP terminals the harness
opens get the same allowlist, homes, shims and removals. This is best effort:
it keeps the owner's billing out of a profile's runs by accident, and does not
stop an agent from reading files ([not a security boundary](#not-a-security-boundary)).

The owner's own machinery is never applied to a profile launch: the API
connections and upstream settings (they configure the owner's harness homes,
and a change to them never restarts a profile's harness), the Codex upstream
directory, the native-OAuth switch, the owner's Antigravity sign-in settings,
and the device's MCP servers (`pockymoe mcp`), which carry the owner's
headers and environment: a profile session gets no device MCP servers. A
profile's harness reads its own settings files, including MCP servers
configured in its own home.

Harness health, sign-in errors, model lists and learned capabilities are kept
per profile, and a live harness process serves only threads of its own profile.

### What is shared and what is per profile

| Shared | Per profile | The owner's only |
| --- | --- | --- |
| Workspaces, repositories and worktrees | Harness homes, with their sessions, history and own MCP servers | API connections, upstream settings and the model proxy |
| Toolchains kept at the owner's locations | HOME and everything under it: shell rc files, XDG directories, caches, gh configuration, `.gitconfig`, GnuPG, SSH keys and known_hosts, `.netrc`, `.aws`, `.npmrc`, `.docker`, `.kube` | Source-control host settings and tokens |
| Harness programs and managed installs | Harness health, sign-in errors and model lists | Native-OAuth switch, Antigravity sign-in settings |
| System configuration (`/etc`) and anything reached by an absolute path; the owner's known_hosts, read-only | | The device's MCP servers |

### Owner host actions

Source-control host actions use the device's host settings, which hold the
owner's tokens. For a profile-pinned thread (and its subthreads) they answer
409 `profile_host_unsupported`, from the Web routes
(`/api/threads/{id}/pull-requests`, `/api/threads/{id}/source-control/{action}`)
and from `pockymoe source-control`; only the local bookkeeping actions (`links`,
`link`, `unlink`, `unwatch`, `watchStatus`, `cleanup`, `removeWorktree`) stay.
The agent can still run `gh` and `git` itself with the profile's sign-in. The
model proxy (`pockymoe model …`, `/api/agent-models/…`) spends the owner's
connections and answers 409 `profile_connection_refused` to such a thread.

## Owner endpoints

Both are owner-only, over the encrypted device channel
([device endpoints](account-key-trust.md#device-endpoints)).

| Endpoint | Response |
| --- | --- |
| `GET /api/transport/profiles` | `{profiles: [{userId, label, state: "active" \| "disabled", keyMismatch, createdAt, lastUsedAt, sizeBytes, harnessHomes, pinnedThreads}]}`; times in Unix milliseconds; `harnessHomes` lists the harness and tool homes that exist in the profile (`codex`, `claude`, `gemini`, `grok`, `dsh`, `opencode`, `antigravity`, `github-cli`, `ssh`), which is not proof of a sign-in; symbolic links are not followed. Deleted profiles are left out. No names, emails, accounts or keys from the files |
| `DELETE /api/transport/profiles/{userId}[?force=true]` | Marks the profile deleted (no turn starts and no re-creation from then on), ends its harness processes, then deletes its directory → `{}`; a failure after the mark leaves it deleted. Its threads stay as read-only history. 409 `profile_enabled` while a live grant still gives the profile, unless `force=true`; 409 `profile_busy` while one of its threads runs; 404 `profile_not_found` |
