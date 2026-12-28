# pockymoe guide preview

Web previews: show a local web app to the user.

## Show a local website to the user

For a static deliverable use `pockymoe files publish report.html --show preview`
instead of starting a server. For JavaScript, navigation or HMR, use the private
gateway. If the app is meant to run inside the thread, reserve with `--embed`,
start the loopback service serving just the app, then request display:

```bash
pockymoe preview create --port 4013 --label "Dashboard" --embed
# Start the app on that port, then:
pockymoe preview show 4013 --path /dashboard
```

`show` checks for HTTP 2xx at that path and a matching embeddable mapping still
held by the calling thread. It does not create a mapping or change its framing
rules. Use a non-secret local path without query or fragment. A successful
delivery is not proof the browser rendered it. Give the user `openUrl` as well.
If the app already updates itself with HMR, do not repeatedly reload the dock.

When the user asks to view an app, or your task calls for delivering a runnable
web preview, reserve its address **before starting the HTTP service**:

```bash
pockymoe preview create --port 4013 --label "App preview"
# Read JSON: hostname (exact host), origin, url and openUrl.
# Configure the framework if needed, then start HTTP on 127.0.0.1:4013.
pockymoe preview check 4013
pockymoe preview list
# Optional: probe a known WebSocket endpoint (not a complete browser HMR test).
pockymoe preview check 4013 --websocket-path /ws
# Revoke when no longer needed; this does not stop the HTTP process.
pockymoe preview stop 4013
```

- Creation reserves a mapping, **not a running server**. Start it within five
  minutes. The device checks about every ten seconds and closes the mapping
  after three failures once started, or on a detected change of listener.
  Repeating creation for an
  enabled port keeps the same address. Stop then recreate gets a new address;
  update exact-host configuration accordingly. A port has one mapping on the
  device, held by the thread that created it last: `list`, `check` and `stop`
  act on the mappings your thread holds, and name the holder when a port is
  another thread's. Creating an enabled port from this thread moves the mapping
  here (same address) and makes this thread decide who else can open it. Do not
  take over or stop another task's mapping without a reason.
- **Start the service from the thread that hands the link to the user and stays
  open.** A service runs in the process tree of the thread whose agent started
  it and ends when that thread is closed, deleted or released. A delegate that started the service must not be closed
  before the service is restarted elsewhere: `thread close` refuses and names
  the port, and `--stop-preview-servers` ends the service on purpose. Before you
  give the user a link, and after closing any delegate, run `preview check PORT`.
- Bind to loopback in the Supervisor's own network namespace. For Vite use a
  fixed port (`--strictPort`) so automatic port fallback cannot break the mapping.
- If the installed framework requires a host/origin allowlist, add only the
  returned `hostname` or `origin`, matching that setting's expected format;
  preserve existing entries. Examples: Vite `server.allowedHosts`, webpack
  `devServer.allowedHosts`, Django `ALLOWED_HOSTS`; Next.js dev-origin restrictions
  use `allowedDevOrigins`. Inspect the installed version. Do not use `*`,
  `allowedHosts: true`, disable host checks or permit a whole shared domain.
  The gateway forwards a loopback Host and original `X-Forwarded-Host`, so many
  apps need no host change. Do not edit allowlists without a framework need.
- By default the app also receives `Origin: http://127.0.0.1:<port>` (and a
  same-origin Referer rewritten to match), not the preview origin. An app that
  checks its own public origin (CSRF middleware, an Origin allowlist, OAuth
  redirect checks) then rejects POSTs or WebSockets that work on localhost:
  create the mapping with `--origin preserve` and allow the returned `origin`.
  A 403 the gateway itself returns carries `x-pockymoe-gateway`.
- Previews open in a tab; the app's own X-Frame-Options and CSP still apply, and
  only the Pockymoe Web may frame any preview. `--embed` is for an app the
  Pockymoe Web shows in a frame: the gateway then replaces the app's own
  framing rules, so only the Web can frame it. Do not add it to make an app
  framable elsewhere; `--no-embed` turns it off.
- When the service is down, the user's browser shows the gateway's own page
  ("Nothing is running on this port", header `x-pockymoe-gateway`), not the
  application. Check `preview list` and reserve again if needed before restarting.
- Diagnose before changing configuration: `serviceNotRunning` means check the
  process/port/bind address; `hostRejected` means inspect the precise rejection;
  `httpError` alone does not prove an allowlist problem. A successful HTTP check
  does not certify public DNS, TLS, account access or hot reload.
- If the page works but hot reload fails, inspect the actual browser WebSocket
  endpoint, protocol, port, auth token and subprotocol. Prefer same-origin WS.
  For confirmed public-endpoint issues, Vite uses `server.ws` (older versions:
  `server.hmr`); use the assigned host, public scheme/port, never the user's
  localhost. WebSocket probes require the actual endpoint and may fail when
  framework-specific auth/subprotocols are required.
- Give the user **`openUrl`** as the clickable entry. It authenticates in their
  browser and opens `url`; the mapped hostname can also initiate browser login.
  The device owner and the people this conversation is shared with can open it
  (`access: "thread"`); a mapping made outside a thread is owner-only. The link
  carries an 8-hour lease (`expiresAt`); create the port again for a fresh one.
  Never copy account tokens or one-use launch tickets into reports or CLI
  commands. CLI output contains neither.
- A disconnected Supervisor, disabled preview gateway or old runtime/Relay must
  be fixed explicitly. Do not invent a domain or bypass authentication. See
  `pockymoe preview --help`; an older installation may need updating.

## Guest access (explicit request only)

Keep ordinary previews private. Only if the user explicitly asks for access
without a Pockymoe account, check that this thread holds the mapping and run
`pockymoe preview check PORT`. Guest access covers the whole service including
writes, APIs and WebSockets. Never expose a workspace root, credentials, shell,
admin panel or an unrelated service. A hard-to-guess URL alone is not security.

- Prefer `pockymoe preview share PORT --mode password --password-stdin` with a
  passphrase supplied through a secure input stream (8+ characters, up to 256
  bytes). Never put it in prompts, argv, logs or output. If no secure input is
  available, have the owner set it in Device settings → Port mappings instead.
- For an explicitly public service use `pockymoe preview share PORT --mode public`.
- Give the intended recipient `sharing.url`, not `openUrl` or a lease. Access
  lasts up to eight hours. Replacing the link or restarting Supervisor ends it.
  Use `pockymoe preview share PORT --mode private` to revoke just the guest link.
  Do not silently fall back to public when another mode fails.
