Isolated environments have an ordinary network: package installs, git over SSH and web access work; file isolation is unchanged.

**Changed**

- **Open outbound network in isolated environments.** Each isolated environment now runs on its own Docker bridge network with ordinary outbound network access (HTTP, HTTPS, DNS, `pip`, `npm`, `git` over SSH, any port) and no `HTTPS_PROXY` allowlist. File isolation (mounts, non-root user, `cap_drop: ALL`, `no-new-privileges`, read-only root filesystem, private state, no Docker socket) and separation from other environments and Dokploy's internal network remain unchanged. Existing environments switch on their next start. Removed the outbound domain list from Settings, connection editing, request reviews, and `pockymoe env create` help (passing `--egress` is now ignored with a notice).

**Known limits**

- Because isolated environments focus on file isolation rather than network isolation, processes inside a container can reach the internet, the LAN, and host services bound to `0.0.0.0` via the Docker bridge gateway.

Update a device from Settings → Check/Update.
