Signing in to a harness shows the link, the code and a paste box instead of a raw terminal, Antigravity can keep its sign-in in a file for isolated environments, and the Git panel lists the repositories in a workspace folder.

**New**

- **Antigravity file sign-in mode.** Device owners can enable "Keep sign-in in a file" under Settings → Harnesses → Google Antigravity so Pockymoe launches `agy` with `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=true`, displays where the sign-in lives (OS keyring, file, both, or not signed in), warns if `agy` ignores the setting, and lets isolated environments mount `~/.gemini/antigravity-cli/antigravity-oauth-token` read-only.
- **Gemini CLI sign-in.** Settings → Harnesses now offers Sign in for Gemini CLI (running headless with `NO_BROWSER=true`).
- **Repositories in this workspace.** When a workspace folder contains Git repositories (depth 1–2, skipping hidden folders, `node_modules`, and external symlinks), the Repository menu lists them under **Repositories in this workspace** (**此工作区中的仓库**), even if the thread has not touched them yet, and selecting one opens its Git view directly.

**Changed**

- **Guided sign-in window.** Signing in to a harness, GitHub CLI or the VS Code tunnel now shows a step-by-step card instead of a raw terminal: open the verified sign-in link in one tap, copy the one-time code with a live expiry countdown, paste an authorization code back into the CLI, and see completion or last output with a Retry button. The full terminal remains folded under Details (and opens automatically if output is unrecognized or a link cannot be verified). On phones, the window opens as a full-screen sheet with large tap targets.

**Fixed**

- When a workspace is a plain folder rather than a Git repository, the Repository menu now states `Workspace <name> · not a Git repository` (`工作区 <name> · 不是 Git 仓库`) at the top instead of mislabelling an observed or deleted sub-repository as **Workspace** (**工作区**).
- The primary working copy now follows the thread's live working directory and never points at a deleted checkout; missing directories still appear as **Directory missing** (**目录已不存在**) so they can be removed, and are never selected by default when another existing repository is available.

Update a device from Settings → Check/Update.
