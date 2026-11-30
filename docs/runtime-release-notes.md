Org sandboxes: an org admin creates a sandbox device on Dokploy and assigns it to a member.

**New**

- **Org sandboxes.** An org's Sandboxes tab lists its sandboxes. An admin designates one of their own always-on devices with a Dokploy connection as the org's provisioner, then creates a sandbox for a member and chooses its projects and size. The member finishes setup in the browser, with no shell access, and the sandbox becomes their device, bound to their account key. Admins and the assignee can start, stop and rebuild it; the assignee can hand it off or close it (data kept); deleting data needs an admin. Reassigning starts fresh unless every hand-off since chose to keep the repositories. See docs/sandboxes.md.
- **Sandbox panel.** Sign-in state for each harness with the web sign-in terminal, GitHub CLI sign-in, git identity, an SSH key generated in the sandbox (only the public key is shown), and repositories. Admins see only a coarse status. Project members need the assignee's approval for anything above read.
- **Git state on every device.** Owner-only endpoints for git identity, SSH key generation, GitHub token sign-in (over the encrypted channel only) and a repository summary.
- **Sandbox image.** `ghcr.io/dufangshi/pockymoe-sandbox:<version>` is published with the release (linux/amd64). Its `container-run` keeper binds the device on first boot and keeps the Supervisor running across management updates.
- Dokploy connections can be marked for environments, sandboxes or both, and can list extra sandbox image repositories.

Update a device from Settings → Check/Update.
