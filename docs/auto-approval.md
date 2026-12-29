# Automatic approval

A thread's permission is one of four modes. Between "never ask" and "ask the
owner" sits automatic approval: the agent's own reviewer, a small model the
harness calls, answers approvals in the owner's place.

| Mode | `approvalMode` | `sandboxMode` | Who answers |
| --- | --- | --- | --- |
| Full access (default) | `yolo` | `danger-full-access` | nobody is asked |
| Auto-approve | `auto` | `workspace-write` | the harness's reviewer, then the owner |
| Ask first | `guarded` | `workspace-write` | the owner |
| Read-only (API only) | `guarded` | `read-only` | refused |

Pockymoe runs no reviewer of its own and does not imitate one. The mode is
offered only where the harness really has it. The reviews are model requests of
the harness, on the thread's account.

## API

- `POST /api/threads/start` takes `"approvalMode": "auto"`. Where the agent or
  model cannot review, the thread is created as `guarded`; compare the returned
  `approvalMode`.
- `PATCH /api/threads/{id}/settings` takes `"approvalMode": "auto"`. Where it is
  not supported it answers `400` with code `unsupported_auto_approval` and
  changes nothing. `sandboxMode` alone still chooses between the other modes, so
  an older Web keeps working; it shows an `auto` thread by its sandbox, as Ask
  first.
- Support is reported by the device: `autoApproval` on a model in the model list,
  and `controls.autoApproval` in the capabilities of a runtime or thread. The
  model's value wins; a missing value means no. The Web names no agent. An older
  Supervisor reports nothing, so the option is not listed.

A thread never moves to a wider permission by itself. When its model or agent
changes, or the harness turns the mode down, the thread becomes `guarded`, and
`thread.updated` carries `autoApprovalUnavailable: true` so that open pages say
so. Changing back does not turn it on again.

## Results

A row that was reviewed carries `autoReview`:

```json
{ "status": "denied", "reason": "Writes outside the workspace.", "risk": "high",
  "requestId": "review:<turnId>:<itemId>", "allow": { "action": "…" } }
```

- `approved`: a small mark on the row.
- `denied`: the reviewer judged the action too risky. It did not run, the agent
  was told and may try another way, and the turn goes on. The row shows the
  reason. With `allow`, the owner can press **Allow anyway**.
- `unchecked`: the reviewer failed, timed out or gave no verdict. The action did
  not run and the owner is asked in the request dock. The turn stays open until
  they answer, and the rest of it asks the owner; the next turn is reviewed
  again. An outcome this version does not know counts as `unchecked`.

Both answers go to `POST /api/threads/{id}/requests/{requestId}/respond` with
`permission: Yes` and, in `review`, the message to the agent. Allowing asks the
agent to run the action once more: the harness has already refused the call and
cannot resume it. It covers one action, once. On Codex that is the refused
review, which Codex takes back itself
(`thread/approveGuardianDeniedAction`); elsewhere it is a one-time answer for the
same command in the same folder, or the same tool input, and it lapses when the
turn that follows ends. Any other action is reviewed as before.

## Support

Checked on 2026-12-28.

| Agent | Offered | How it is known |
| --- | --- | --- |
| Codex, native | when Codex lists the `guardian_approval` feature as enabled and its requirements allow the `auto_review` reviewer | real account, CLI 0.178.0 |
| Claude, native | for models Claude marks `supportsAutoMode`; not after it says the session cannot check actions | real account, CLI 2.1.356 |
| Codex, ACP | when codex-acp advertises its `agent` mode as "Auto review" | real codex-acp 2.16.1, scripted model |
| Claude, ACP | on an opened thread whose adapter advertises `auto` and keeps it when set; the adapter reports nothing per model, so the new-thread window does not offer it | real claude-agent-acp 0.117.1, scripted model |
| Grok | no: it has the mode in its own interface, but advertises none over ACP and accepts any mode id | 1.0.41 |
| DeepSeek (DSH) | no: an experimental flag, off by default, that runs without a sandbox | 0.3.0-rc.4 |
| Antigravity | no: it has a mode, whose effect could not be checked without a sign-in | 1.6.4 |
| Cursor | no: documented, but reported as not applied over ACP | documentation only |
| OpenCode | no: `--auto` approves without a reviewer | documentation only |
| Gemini CLI, Copilot | no equivalent found | documentation only |

Differences between the agents:

- Codex reviews what leaves its sandbox and gives a reason and a risk level.
  Claude reviews actions its own rules do not settle and names a category; an
  approval has no reason.
- Claude through ACP does not report approvals, so rows there carry no approved
  mark.
- Codex marks these notifications unstable (`item/autoApprovalReview/*`,
  `guardianWarning`). Every field may be missing.
- A Claude turn in which something was `unchecked` ends with an error result
  marked `[auto_mode_unchecked]`. It is not treated as a failed turn.

The code is `crates/runtime/src/auto_review.rs` (records, cards, one-time
answers), `service/auto_approval.rs` (choosing and settling), `native/*` and
`acp/reviews.rs` (what each harness reports).
