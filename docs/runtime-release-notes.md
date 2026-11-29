Native Codex session startup no longer stalls, harness restarts wait for session preparation, and encrypted Relay requests recover after a clock correction.

**Fixes**

- **Native Codex startup and resume.** The Supervisor reads notifications while waiting for Codex control replies, so startup notifications cannot block the response to a resume or fork request. Resume and fork ask Codex for session metadata without serializing the full history.
- **Harness restart during session preparation.** Settings checks for a live turn before reporting a harness as busy. If a queued prompt is still opening its session, restart waits for that preparation to release the maintenance slot.
- **Encrypted Relay requests after a clock correction.** The Web client drops a cached device key and retries the session handshake when a clock jump makes an encrypted request invalid. Application POSTs are not replayed.

Update a device from Settings → Check/Update.
