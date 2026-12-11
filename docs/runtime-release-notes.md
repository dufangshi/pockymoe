Slack triage handles bug and feature reports and follow-ups as they arrive

**New**

- **Slack follow-ups.** With the Plane-Slack bridge's feed revision 5, Plane rules can take bug reports, feature requests and follow-ups (a mention of the bot in a report's Slack thread) separately. A follow-up names its report and work item, and the triage thread answers it with `pockymoe plane comment`, which the bridge posts back to Slack.

**Changed**

- The Slack triage guide (`pockymoe guide slack-triage`) and its ready-to-paste prompt now deliver each report and follow-up to the triage thread as a task; the 30-minute automation is no longer needed. Rules saved with the older `[bug]` and mention triggers keep working and stay visible in the rule form.
- `pockymoe plane create --slack-ref` refuses the ref of a follow-up; comment on its report's work item instead.

Update a device from Settings → Check/Update.
