# Personal profiles on a shared device

A device belongs to one owner. Besides sharing it, the owner can give a
recipient **their own profile**: their own harness sign-ins, git identity, SSH
key and host token, used by the conversations that person starts on the device.
The grant field that gives it is `ownProfile` ([grant values](account-key-trust.md#grant-values)).

This is not available in the Web yet. The device stores profiles and pins
threads to them as described here; harnesses do not run in a person's profile
yet, so such a thread does not start (see [Launching](#launching)).

## Not a security boundary

A profile keeps each person's sign-ins, git identity and keys apart, so commits,
pushes and harness usage are theirs and are billed to them. It does not protect
them: every profile's agents run as the same operating-system user as the
owner's. Any agent on the device, the owner's or a recipient's, can read every
profile's credential files, and the reverse. Give a profile only to someone you
would trust with your own sign-ins. A real boundary (an operating-system user or
a container per profile) is not a goal of this feature.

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

A runtime that cannot yet build a profile's launch environment refuses to start a
harness for a profile-pinned thread with 409 `profile_launch_unavailable`,
before any session, worktree or environment exists. It never falls back to the
owner's sign-ins. Owner-profile threads are unaffected.

## Owner endpoints

Both are owner-only, over the encrypted device channel
([device endpoints](account-key-trust.md#device-endpoints)).

| Endpoint | Response |
| --- | --- |
| `GET /api/transport/profiles` | `{profiles: [{userId, label, state: "active" \| "disabled", keyMismatch, createdAt, lastUsedAt, sizeBytes, harnessHomes, pinnedThreads}]}`; times in Unix milliseconds; `harnessHomes` lists the harness and tool homes that exist in the profile (`codex`, `claude`, `gemini`, `grok`, `dsh`, `opencode`, `antigravity`, `github-cli`, `ssh`), which is not proof of a sign-in; symbolic links are not followed. Deleted profiles are left out. No names, emails, accounts or keys from the files |
| `DELETE /api/transport/profiles/{userId}[?force=true]` | Marks the profile deleted (no turn starts and no re-creation from then on), ends its harness processes, then deletes its directory → `{}`; a failure after the mark leaves it deleted. Its threads stay as read-only history. 409 `profile_enabled` while a live grant still gives the profile, unless `force=true`; 409 `profile_busy` while one of its threads runs; 404 `profile_not_found` |
