Refresh imported conversations across Codex rollbacks and forks

**New**

- In the browser that created a live link, use **Sync images** to review and share current copies of workspace images from shared replies without changing the URL. Sync again for new images.

**Changed**

- Windows Device Manager 0.3.0 opens on **Connection** for first setup and **Overview** for registered computers. **Updates** separates Supervisor maintenance from Manager downloads.
- Trusting a browser keeps you signed in for 30 days. Using it in the last week renews the session for up to 90 days from verification. Security settings show the last renewal and expiry times.
- Windows Device Manager 0.4.0 includes a verified Windows Supervisor and matching Web files. Double-click to open the Classic dashboard, including when the Manager is in the tray.
- Windows Device Manager 0.4.1 compresses the self-contained EXE and shows update stages, Windows availability and copyable diagnostics.

**Fixed**

- Long drafts stay steady when a keyboard replaces text on the last line of the message box.
- Voice keyboards revising an earlier phrase could bring back deleted words and move the cursor to the wrong place in a prompt.
- Ctrl+F (⌘F on Mac) focuses Filter threads in the open thread map and selects the current filter without opening conversation search.
- Codex deep links now follow paginated history across rollbacks and forks. Open the link again or use Resume to refresh an existing import.
- Claude Code imports follow the active branch. Claude Code and Grok keep multiple replies in a turn. ACP imports capture text when the agent replays it.
- Embedded images with local file URLs now display in shared reports and downloaded HTML when a copy is included.
- The Windows Manager can set up devices when the newest runtime has no Windows build.
- Open **Manage devices** from the bottom of the phone thread drawer in either dock layout. Local connections show **All workspaces** there.
- HTML transcripts and fixed read-only links include copies of workspace images shown or linked in replies. Select an image link to enlarge it without leaving the report.
- A temporary connection failure while checking your session now triggers a retry instead of sending you back to sign-in.
- Older Windows Supervisors can update when GitHub latest has no Windows build. Finish active tasks before selecting **Update to**.
- The Manager checks for a new Supervisor process after a workspace change and shows the reason for a failed restart.
- The Manager follows the current maintenance job across restarts and checks the running Supervisor version even when the worker reports a failure.

Update a device from Settings → Check/Update.
