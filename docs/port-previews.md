# Device web previews through the relay

## Usage

For an app intended for the dock, the thread can reserve a mapping with
`pockymoe preview create --port 4013 --embed`, start the app on loopback, then
run `pockymoe preview show 4013 --path /dashboard`. This checks local HTTP 2xx
and mapping ownership. Only the mapping ID, port and local path (no query or
fragment) identify the app in the owner’s delivery history, never a launch URL or
lease. The browser checks the current mapping and obtains its own launch. An
ordinary mapping, a check and a list operation never request automatic display.

On a computer, select **Port mappings** in the thread's tool rail. The number
shows how many mappings of the device [can be used now](#what-the-count-means).
On a phone, choose **More actions → Port mappings** in the bottom dock, or
use Thread tools if the bottom dock is off. The panel opens beside the
conversation on a computer and fills the workspace on a phone. Closing the
panel does not stop the mappings.

The same controls are available under **Devices → device → Settings → Port
mappings** and from **Web preview**. For a Supervisor older than 0.14.54, use
**Update device** in the panel to open the device's update settings. Refreshing
the Web alone cannot enable health checks and guest links on an old device.

Enter an HTTP port and optional label, then enable and open it in a new tab. Clicking a chat
link to `http://localhost:4013/...` or `http://127.0.0.1:4013/...` offers a
confirmation before enabling and opening that port. Cancelling makes no change.
Private mappings belong to the device and persist across Supervisor restarts
while the same service remains available. A
[long-term mapping](#long-term-mappings) also stays when its service stops. Only the
device's account owner can manage them from the Web. A mapping that a thread's
agent creates with `pockymoe preview create` also opens for the people that
thread is shared with ([who can open a mapping](#who-can-open-a-mapping)).
Control access to a shared thread reaches mappings indirectly: the recipient can
have the thread's agent run `pockymoe preview create` or `preview stop`, and the
agent CLI uses the device's local API, which creates local mappings and preview
leases ([bound devices](#bound-devices)).

**Open** signs the current browser in to that preview. **Copy private address** copies
the stable private address, without a login ticket. Browser navigation to that
address enters the Relay login/open flow automatically; API and WebSocket
requests without a preview session still receive 401. **Stop** revokes the mapping and
closes its connections; the local service keeps running. Re-enabling a stopped
port creates a new address. Supervisors predating this feature must be updated.

The owner can also choose **Web preview** in the thread dock and select a
mapping. The list does not open a site: only choosing one asks for a lease
and loads the site at `/`. Use **Port mappings** in that view to manage sites
or open one in a separate tab when [embedding](#framing-and-embedding) is not
available. Switching threads or leaving the view closes the frame, not the
service or the mapping. Local-only sessions have file previews, not this Relay
view. The file canvas does not run scripts from HTML files.

## Who can open a mapping

The device's account owner can open every mapping. When an agent runs
`pockymoe preview create` with its own thread credential, the mapping records
that thread (`threadId`; the CLI reports `access: "thread"` instead of
`"deviceOwner"`). The Relay then also opens it for anyone it currently gives
access to that thread, with read or control access: a share or thread grant on
the thread or one of its three nearest ancestors, a workspace share of the
workspace the device reports the thread in, or a device grant. Relay administrators cannot
open previews. A `fromThreadId` in the request does not set the thread; only the
credential does.

Mappings created with the machine CLI credential, from the Web, for a DSH
console or for a plugin's [web panel](builtin-plugins.md#web-panels) record no
thread and stay owner-only. For a port that is already
enabled, a `preview create` from another thread moves a temporary mapping to that
thread and keeps its address; the machine credential and the Web keep the recorded
thread. A [kept mapping](#long-term-mappings) is not moved: another thread gets a
`conflict`, and only the holder or the device owner manages it. The device reports the thread in its heartbeat, and a change restarts
the mapping's open connections.

The Relay checks this access for every launch, request and WebSocket upgrade,
and every 15 seconds on long-lived connections, against the thread the device
reports now. Revoking or expiring the share or grant ends access at the next
check.

Recipients open the CLI `openUrl` while its lease is live. They cannot ask the
device for a lease: `POST /api/port-mappings/{id}/lease` stays owner-only, as
does the Web's Port mappings button. After `leaseExpiresAt`, running
`preview create` for the port again (by the thread's agent or the owner) renews
the lease and prints a fresh `openUrl`.

## Long-term mappings

A mapping is **temporary** unless someone asks for more: it closes when its
service stops or another one takes the port. A **long-term** mapping keeps its
ID, address, holder and access until someone stops it.

```sh
pockymoe preview create --port 4013 --persistent   # reserve it long-term, private
pockymoe preview promote 4013                      # keep an existing one, in place
pockymoe preview rebind 4013                       # see what listens on a paused one
```

In the Web, press the pin in the mapping's row. `promote` changes only the
lifetime, never the access, and repeating it does nothing. A thread can promote
only its own mapping, so a port number is never a way to take over another
thread's. Closing or deleting the thread leaves the mapping to the device owner.
On a protected device a mapping made from the Web still ends with the browser that
made it ([bound devices](#bound-devices)), long-term or not.
DSH and plugin panels have addresses of their own and cannot be kept.

Pockymoe keeps the address, not the app. Run a long-lived app outside the
thread and the Supervisor, for example in a `tmux` server of its own or as a
system service. `tmux` started inside a thread's process scope can still end
with that thread. For a start after a reboot, use a service manager.

### Pause and rebinding

A mapping that is **kept** (long-term, or temporary with a dated guest link
still running) is bound to one listener: on Linux its socket inodes together
with the boot ID, on macOS and Windows its process IDs with their start times.
When that listener is gone, replaced or cannot be identified, the device stops
forwarding, closes the open connections and shows the mapping as paused with a
reason. The address stays. Every new connection repeats the comparison after it
reached the port and before it carries a byte, so a service that took the port
is never shown, also right after a Supervisor restart.

| `paused.reason` | Meaning |
| --- | --- |
| `serviceStopped` | The bound service no longer listens |
| `serviceChanged` | Another process or a restarted service listens |
| `identityUnknown` | The system does not say who listens |
| `notConfirmed` | No service started within five minutes of the reservation |
| `deviceChanged` | The device is now another device entry on the Relay; its guest access ended |

Forwarding resumes by itself in two cases only: the same listener is seen again,
or systemd vouches for the new one. The latter means that the listening process
is the main process of the same `.service` unit as before, with an unchanged
unit definition, and that it answers HTTP. A matching port, process name, PID or
HTTP status is not enough. The Supervisor's own unit never counts.

Anything else takes a person or agent with access to the mapping. `rebind`
(**Bind again** in the Web) first changes nothing: it names the process or unit
that listens now and the access that would return, with a `confirm` value.
Repeating it with `--confirm VALUE` binds that service. The value fits only that
listener and that access; if either changed meanwhile, look again.

### What the count means

The number on the Ports entry, the panel and the CLI's `activeCount` are the same
sum: distinct mappings whose confirmed service answered within the last minute,
private and shared alike. Starting, unreachable, paused and unchecked ones are
not counted. Zero shows no number. When the device is offline or cannot be read,
the entry shows the unknown mark (`activeCount` is `null`), not the last number.
The Web reads again when the device announces a change (`device.ports.changed`),
after each action, and periodically in case an announcement was lost.
For a Supervisor without long-term mappings it counts `health: online`.

## Guest links

The access rules above are for the private address. A new mapping is private.
To grant additional access without Pockymoe accounts, expand **Private** on a
running service and explicitly create a **Passphrase** or **Public** link. Use
**Copy guest link**, not the private copy button. Choose **Private → Revoke guest
link** to end guest access without closing the private mapping; connected guests
are disconnected.

Everyone with a public link, or the protected link and its passphrase, can use
the **entire** service, including writes, files, APIs and WebSockets. A random
hostname can leak through logs or forwarding; it is not a substitute for a
password. Never expose a shell, admin console, secrets or a workspace root.
Use a dedicated preview domain, HTTPS at the ingress and a service built for
untrusted clients. The Relay terminates TLS and enforces the passphrase.

```sh
pockymoe preview share 4013 --mode password --password-stdin < "$SECRET_FILE"
pockymoe preview share 4013 --mode public --expires-in 24h
pockymoe preview share 4013 --mode private
```

These are alternatives. Only `sharing.url` is the guest URL. `openUrl` stays
private.

A link has **no end** unless one is given (`--expires-in`, **Lasts** in the Web,
from one minute to ten years). `sharing.expiresAt` is then `null`, the mapping
becomes long-term, and the answer says so with `promoted: true`. A dated link
keeps a temporary mapping until that time; afterwards the mapping is temporary
again. On a long-term mapping only the guest access ends. Links survive
Supervisor and Relay restarts; ended and revoked ones do not come back.

Sharing again with the same mode keeps the address, disconnects open guest
connections and applies the new end. A new passphrase also ends every session the
old one opened; leave it out (Web: blank) to change only the date. Another mode,
or sharing after a revocation, makes a new address, so an old link never
opens more than it did.

Sharing requires an updated HTTPS preview Relay, a verifiable listener and a
responding HTTP service. Web changes require a registered owner browser on a
protected device. DSH and plugin panels are excluded. Thread credentials can
share only their own mappings; changing the holding thread revokes the guest
link. A peer request cannot enable guest access, keep a mapping or bind it again.
Access granted from a browser ends when that browser is removed, and
`pockymoe bind --reset` ends all guest access on the device.

### Protocol and older versions

`POST /api/port-mappings/{id}/grant` takes `mode`, in password mode a `password`
of at least eight characters and at most 256 UTF-8 bytes, and
`expiresInSeconds`: a number, or `null` for no end. It must be there. `promote`
takes no body, `rebind` takes `{confirm?}`. The older
`POST /api/port-mappings/{id}/share` has no such field and keeps its meaning: a
new address each time, for eight hours, ending with that run of the Supervisor.

| Older part | What happens |
| --- | --- |
| Supervisor | It does not know the new operations. The CLI reports that and makes no eight-hour link instead; the Web offers only eight hours and **Update device** |
| Relay (no `previewGrants` in its greeting) | The device refuses any link with a declared end or none; `sharing.durable` is `false` and the Web offers eight hours |
| CLI or Web | Their links stay eight-hour links |

Update the Relay before or together with the devices.

The device stores the grant with the mapping: the terms, the browser that granted
it and a salted scrypt verifier, never the passphrase. Its catalog sends the
Relay the link's ID, end, verifier, a seed and a revision. The ID is derived from
the Relay device ID and the seed, which the Relay checks: another device
cannot claim the address of a link whose device is offline. Each
`preview.open` for a guest carries `guest:<id>:<revision>`, and the device refuses
every revision but the present one, so a Relay that has not heard of a revocation
cannot use the old terms. The guest host never accepts a private login
ticket. Password unlock is a same-origin form POST, limited to eight attempts per
minute per link; a successful unlock issues a host-only Secure HttpOnly cookie
for eight hours, renewed while the browser keeps visiting. The gateway strips
that cookie before proxying application requests.

## Deployment: DNS, proxy and TLS

Example configuration for the existing site:

```ini
POCKYMOE_PORT_PREVIEW_BASE_URL=https://example.com
```

This produces `https://p-<32-hex-mapping-id>.example.com`. Each mapping has its
own origin, so root-relative assets, client routing, application cookies and
WebSocket paths do not need a device/path prefix. The private ID is a route,
not an access credential; the Relay authenticates the account separately.

Before setting that environment variable on the Relay:

1. Add a wildcard DNS record, `*.example.com`, pointing to the same ingress as
   the Relay. An existing exact record such as `relay.example.com` takes
   precedence. Cloudflare can proxy the wildcard. Do not add records per port.
2. Configure the ingress/reverse proxy to route `p-*.example.com` to the
   **same Rust Relay HTTP listener** as `relay.example.com`. Preserve the
   original Host, allow WebSocket upgrades, disable response buffering for
   streaming, and choose long-lived connection timeouts. DNS alone does not
   install this proxy route. The preview Host must not be rewritten to `remote`.
3. Provide TLS for these first-level subdomains on the public edge and, when
   using Full (strict), on the origin. Cloudflare Universal SSL ordinarily covers
   the root and first-level wildcard; `p-id.preview.example.com` is deeper and
   needs a different certificate arrangement. A dedicated preview domain is also
   supported by choosing it as the base URL.
4. Add the variable to the Relay service environment (on the current server,
   `/opt/remote-codex-rust-relay/relay.env`) and restart that Relay service. This
   configures the Relay, not device Supervisors. Check `/relay/port-mappings/config`
   while signed in, then open a real mapping and test a WebSocket application.

Unset configuration disables opening/enabling from the Web UI and explains the
missing setup. Existing mappings can still be stopped. Mapping/session routing
lives in Relay memory and is restored from Supervisor heartbeats after a Relay
restart; preview tabs may need **Open** again to obtain a fresh gateway session.

For isolated local tests, use `http://preview.localhost:<relay-port>`; Chromium
resolves its subdomains to loopback. Plain HTTP is for local development only.

### Current production ingress

For the `example.com` preview ingress, Cloudflare proxies
`*.example.com` to the existing `relay.example.com` ingress; its active
Universal SSL certificate covers these first-level preview hosts. The origin
keeps the existing main-site HTTP ingress path. This setup does not install a
wildcard origin certificate or change the zone's SSL mode.

On the Relay host, Nginx Proxy Manager runs with host networking. Its mounted
`/opt/nginx-proxy-manager/data/nginx/custom/http.conf` includes
`/data/nginx/custom/remote-codex-preview.conf`. That separate file only matches
`p-<32 lowercase hex digits>.example.com`, preserving unrelated wildcard
domains and existing NPM-managed services:

```nginx
map $http_upgrade $rc_preview_upgrade {
    default upgrade;
    '' close;
}
server {
    listen 80;
    listen [::]:80;
    server_name "~^p-[a-f0-9]{32}\.example\.com$";
    access_log off;
    error_log /data/logs/pockymoe-preview-error.log warn;
    client_max_body_size 64m;
    location / {
        proxy_pass http://127.0.0.1:18791;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-Proto $x_forwarded_proto;
        proxy_set_header X-Forwarded-Scheme $x_forwarded_proto;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $rc_preview_upgrade;
        proxy_connect_timeout 15s;
        proxy_read_timeout 3600s;
        proxy_send_timeout 3600s;
        proxy_buffering off;
        proxy_request_buffering off;
        proxy_cache off;
        proxy_hide_header Cache-Control;
        proxy_hide_header Expires;
        add_header Cache-Control "private, no-store" always;
        add_header Referrer-Policy "no-referrer" always;
    }
}
```

Access logging is disabled for this route so one-use launch tickets do not enter
the origin's URL logs. `private, no-store` keeps authenticated preview responses
out of shared caches. Any Cloudflare cache rules must also respect this policy.

Validate and gracefully reload with
`docker exec nginx-proxy-manager-app-1 nginx -t` followed by
`docker exec nginx-proxy-manager-app-1 nginx -s reload`. The Relay environment
file contains `POCKYMOE_PORT_PREVIEW_BASE_URL=https://example.com`; Relay
deployments preserve that file. Only `remote-codex-rust-relay.service` needs a
restart when changing this variable. Existing device Supervisors reconnect.

The pre-configuration environment and custom HTTP configuration are backed up
under `/opt/remote-codex-rust-relay/preview-setup-backup-20261008`, with restricted
permissions. To undo this setup, restore those two files, validate/reload NPM,
remove the now-unused custom preview file, and restart the Relay. Do not copy
credentials from the environment backup into documentation or command output.

Production validation used an isolated temporary account, device Supervisor and
loopback service. Public HTTPS returned the HTML with `private, no-store`, SSE
delivered its first event, and WSS upgraded with an echoed message. Anonymous
access returned 401; stopping the mapping produced 404 after the next device
heartbeat. All test resources were removed. The 27 existing containers retained
their IDs, and existing ingress routes retained their pre-change HTTP statuses.

## Data path and authentication

```text
Browser -- HTTPS --> p-ID.example.com (Relay)
                       |
                       | dedicated binary WebSocket, initiated by Supervisor
                       v
                 Supervisor -- HTTP --> 127.0.0.1:4013
```

The implementation is an ordinary HTTPS reverse proxy; preview content is not
end-to-end encrypted and the Relay can read it. The device's bridge copies bytes
between the data channel and the loopback port, except for a web panel whose
service needs a secret: then it forwards HTTP/1.1 itself and adds the secret as
a cookie, so it never travels in an address ([VS Code](vscode.md#connection-token)). The existing encrypted chat/API
transport stays in use for mapping management. The device requires no inbound
port, and only its explicitly enabled loopback ports can be connected.

The main account session stays at the Relay. **Open** exchanges a one-use,
60-second launch ticket for a mapping-scoped, HttpOnly, Secure, host-only cookie
on the preview origin. The ticket is removed with a redirect before requesting
the application. The preview gateway checks the original account session and
its access to the mapping ([who can open a mapping](#who-can-open-a-mapping)) on
every HTTP request and WebSocket upgrade. Main account and gateway cookies are
filtered out of requests to the local application; the application cannot set
gateway cookies through its HTTP responses. Cross-origin
Origin headers are rejected; that 403 carries `x-pockymoe-gateway: origin-rejected`
so it can be told apart from the application's own. Stop, device disconnect and connection replacement
cancel active tunnels. A copied address does not grant another user access.
Long-lived connections recheck session validity every 15 seconds and close after
logout, account disablement, session expiry, ownership revocation or the end of
thread access.

Ordinary HTTP requests reuse a bounded pool of device data connections after the
previous response has been completely consumed. A connection belongs to one
mapping, device connection, account session and lease; it is never shared across
those authorization boundaries. Each request still checks the account session
and its access to the mapping. Idle connections expire after 10 seconds, with at
most six per capability, eight per device and 64 per Relay. Capacity pressure reclaims
idle connections before queueing new traffic; it never preempts active traffic.
Stop/disconnect cancels both active and idle connections. This uses the existing
raw TCP bridge and does not require a new device wire protocol.

HTTP bodies stream with backpressure over binary WebSockets rather than through
the chat control channel. Unfinished responses are not returned to the idle
pool. WebSocket upgrades use dedicated connections; SSE remains streamed.
When a device stream ends naturally, the Relay finishes reading buffered HTTP
response bytes before closing its HTTP connection. Revocation and explicit
stop still cancel active streams immediately.
There are at most 32 enabled mappings per device. Simultaneous preview
connections are limited to 128 per device and 1024 per Relay, and per mapping to
the `previewStreamLimit` the Supervisor reports in its heartbeat (128; 32 for
Supervisors that do not report one). Each browser request in flight holds one
connection, and browsers send a page's requests at once over HTTP/2, so a
request over a limit waits up to 15 seconds for a connection to finish instead
of failing with 502.
Connecting a data channel has a 10-second deadline; response headers have a
30-second deadline. A successful streaming body/WebSocket can continue beyond
the ordinary JSON API response deadline.

### Opening and latency

CLI `openUrl` links point at the Relay's
`GET /devices/{deviceId}/ports/{mappingId}` document route. With a live account
cookie that may open the mapping and an existing device lease with a future
`leaseExpiresAt`, the Relay redirects directly to a one-use preview launch URL;
redemption sets the preview-origin cookie and redirects to the application. No Web page, JavaScript bundle or cross-origin
API fetch is required for this handoff. Only top-level browser document
navigations can use it: iframe, fetch, prefetch, bearer and URL-token credentials
cannot create a launch this way. Missing/expired lease timestamps or account
authorization fall back to the configured Web sign-in/authorization flow. The existing
CSRF-protected `POST .../port-mappings/{mappingId}/open` remains available to the
Web UI and older clients. Copied preview links carry their lease to the document
route separately from the application path. Reserved authorization parameters
never reach the application.

Issuing an authorized launch starts up to **two** speculative HTTP connections
for exactly its account session, device lease, mapping and device connection.
The first HTTP request can join an in-flight handshake. Reopening the same
authority reuses its existing preparation/idle connections and their original
grant deadline, without extending an existing connection's authorization.
Prewarming sends no HTTP requests to the application, never evicts an existing connection and is bounded
by **four pending handshakes per device / sixteen globally**, in addition to the
ordinary idle/active pool limits. Failed handshakes fall back before sending any
application bytes; an abandoned launch leaves at most the normal ten-second idle
connections. Launch tickets expire after one minute, independently of the
preview grant's eight-hour maximum. Revocation and device disconnect checks also
apply to speculative connections. SSE and application WebSockets retain their
existing streaming/dedicated-connection behavior.

Measure first-time authorization separately from application requests. Cold
access can include sign-in and device approval; an already authorized CLI link
needs only server redirects. Prewarming overlaps the device/Relay handshake with
those redirects, so its benefit depends on their timing. Warm HTTP keepalive
avoids that handshake for subsequent requests; upstreams which explicitly close
their connection still require a new one.
The Relay listener, device data socket and local application socket disable
Nagle to avoid delaying small interactive writes. Upstream response generation, device upload
speed and the network route remain part of the latency. Application compression
headers are preserved. Do not enable shared caching or bypass per-request
authorization to improve speed.

For a reproducible local check, build `pockymoe` and the static Web, then run
`scripts/port-preview-benchmark.spec.ts` with
`--config=scripts/port-preview-benchmark.config.ts --project=desktop-chromium`.
Set `E2E_SECURITY_BINARY` and `E2E_PREVIEW_WEB_DIST` to those artifacts. The test
starts disposable accounts, a Relay, a Supervisor and an application; it measures
authorization, HTTP resources, SSE and WebSocket interactions at configurable
device/Relay delays. It does not inspect production traffic. Its delay proxy
models application bytes only, with loopback TCP and no TLS, so its timings are
not a prediction of a particular user's network. `E2E_PREVIEW_HANDOFF_RTT` sets
the device/Relay delay during the owner handoff, and
`E2E_PREVIEW_REDIRECT_DELAY` adds a controlled browser launch-redirect delay to
measure the overlap. `E2E_PREVIEW_EXPECT_SERVER_HANDOFF=0` is only for comparing a
historical Relay binary without the server handoff; normal runs assert zero Web
scripts and zero POSTs for an already authorized CLI link.

## Bound devices

On a device bound to an account key ([account key trust](account-key-trust.md)),
strict mode decides which mappings the device reports to the Relay and serves:

- **Local mappings**, made through the authenticated local API, such as
  `pockymoe preview create` (also when an agent runs it, including in a thread a
  share recipient controls) or the Supervisor's own Web UI. They survive browser
  removal and `pockymoe bind --reset`. An owner browser that enables the same port
  keeps the mapping local.
- **Owner mappings**, made from the Web through the Relay. Creating one needs a
  signed request from a registered owner browser; share recipients get 403
  `owner_required`. The mapping stays served while that browser's registration
  exists. Removing the browser deletes the mapping and closes its connections, and
  `pockymoe bind --reset` deletes it.
- Mappings created through the Relay before binding are not served while the
  device is bound, until an owner browser enables that port again.

A strict device also opens a data channel only under a live **lease** for that
mapping:

- **Open** first asks the device for a lease with a signed owner request,
  `POST /api/port-mappings/{id}/lease` → `{leaseId, expiresAt}`, then calls
  `POST /relay/devices/{deviceId}/port-mappings/{mappingId}/open?lease=<leaseId>`.
  The Relay keeps the lease with the preview session and adds `leaseId` to every
  `preview.open` frame it sends for that session.
- A lease lasts 8 hours. Asking again from the same browser renews the same lease.
  Stopping the mapping or removing the browser ends it early, and the device closes
  connections whose lease has expired or ended. Leases are about signed-in access;
  how long a [guest link](#guest-links) lasts is separate.
- `pockymoe preview create` creates a local lease with the mapping (creating the
  same port again renews it). `preview create`, `preview list` and `preview check`
  report `leaseId` and `expiresAt` and add `lease=` and `leaseExpiresAt=` to
  `openUrl` while it is live. The Web reuses that lease until `leaseExpiresAt` and
  then asks the device for a new one, which only the owner can do.
  Local leases survive browser removal and `pockymoe bind --reset`.
- The signed DSH console request returns a lease for the console mapping.

Without a lease, the Relay refuses an open with 403 `preview_lease_required` unless
the device reports that it is not strict, and the device ignores a `preview.open`
without a live lease. Unbound devices do not use leases; the Web opens without one
only when an unbound device's Supervisor has no lease route.

The Relay still terminates preview HTTPS and sees all preview traffic. It also sees
each lease ID it forwards and can open further connections to that mapping until
the lease ends. Enable only ports whose service you are willing to expose to the
Relay operator.

A Relay whose Web UI is on a separate origin
([self-hosting](self-host-relay.md#separate-web-origin)) still accepts the device
data channel at `/supervisor/port-stream/{ticket}`, so previews work there too.

## The service behind a mapping

A mapping watches a loopback port without starting or owning the web service.
The device probes `HEAD /` about every ten seconds, without a proxy or following
redirects; a paused mapping's port is not probed. Any HTTP status counts as
reachable. Click the status to check now (`POST /api/port-mappings/{id}/check`).
The list includes `forwarding` (`online`, `starting`, `checking`, `unreachable`,
`paused`), `active`, `paused`, `persistent`, `source`, `keptUntil`, `checkedAt`
and `sharing`; `health` keeps the values older clients know and reports a paused
mapping as `unreachable`. An unused temporary reservation has five minutes to
start; after startup three consecutive failed probes close it, and a changed
listener closes it at once. Kept mappings [pause](#pause-and-rebinding) instead.
The device checks identity again on new TCP connections before forwarding
application data. These checks tell listeners apart; they are not proof of what an
application serves: a proxy can change its backend in place. If identity is
unavailable, a mapping can be neither shared nor kept. A restarted service behind a
temporary mapping can require a new mapping and exact-host configuration.

A service an agent started is a process in that thread's harness tree
and ends when the thread is closed, deleted or released
([harness lifecycle](harness-lifecycle.md)). Re-creating the port from another
thread moves a temporary mapping, not the process.

Two things keep a live link from pointing at a service that was just ended:

- `pockymoe thread close` and `thread delete` look for processes of the target
  thread that listen on a port with an enabled host mapping (Linux: `/proc`;
  macOS: `lsof`; Windows: `netstat`). They refuse with 409, naming port and
  process, unless `--stop-preview-servers` is given; the receipt then lists
  `stoppedPreviewServers`. The check is best effort: when the process table
  cannot be read the thread closes as before. Mappings of an isolated
  environment are not checked. A process shared with another thread stays, so
  it does not count.
- The device says why it will not serve a connection. For a `preview.open` it
  cannot serve, it sends `{"type":"preview.refused","ticket","mappingId","reason"}`
  on its control channel and logs one `info` line per mapping and reason a
  minute. It tries the local port before opening the data channel, so a stopped
  service is reported at once. The Relay answers the waiting request with:

| `reason` | Meaning | Status | `x-pockymoe-gateway` |
| --- | --- | --- | --- |
| `serviceNotRunning` | Nothing accepts connections on the loopback port | 503 | `service-not-running` |
| `leaseRequired` | Bound device, no live lease for this mapping | 403 | `lease-required` |
| `mappingStopped` | The mapping no longer exists on the device | 404 | `mapping-stopped` |
| `environmentUnavailable` | The thread's environment was stopped or replaced | 503 | `environment-unavailable` |
| `busy` | The mapping serves its stream limit (`Retry-After: 1`) | 503 | `busy` |
| `previewsDisabled` | The device's host mode has previews off | 404 | `previews-disabled` |
| `paused` | A kept mapping whose present listener nobody confirmed (a Relay that does not know it answers `device-unavailable`) | 503 | `paused` |
| none within 10 s, an unknown reason, or a stream that failed | Device offline, or a Supervisor that predates `preview.refused` | 503 | `device-unavailable` |
| (Relay) no mapping with this address | Stopped with `preview stop` or Web **Stop**, or its device offline | 404 | `not-mapped` |

A browser navigation gets a small self-contained page with the explanation, the
port and a "Try again" link; scripts, assets and WebSocket upgrades get the same
status with one line of text. The gateway never answers 502 or 504 itself: a CDN
in front of the Relay replaces those with its own error page (Cloudflare does by
default, and passing the origin's page through is an Enterprise setting), which
hid the explanation and read as a broken Relay. A Relay that does not know
`preview.refused` ignores the frame and keeps its 10-second deadline.

## Framing and embedding

Every response from a preview origin, the application's and the gateway's own
pages alike, carries an added
`Content-Security-Policy: frame-ancestors 'self' <Web origin>`. The Web origin is
`POCKYMOE_WEB_ORIGIN`, or else the origin of `POCKYMOE_PUBLIC_BASE_URL`. Only the
Pockymoe Web and the preview itself can frame a preview. Without it, any page on
the same site, another preview included, could frame a signed-in preview, because
the preview cookie is `SameSite=Lax` (clickjacking).

Browsers enforce every policy they receive, so this policy is added to the
application's own instead of replacing it. An ordinary mapping keeps the
application's CSP, its `frame-ancestors` included, and its `X-Frame-Options`.
Browsers ignore `X-Frame-Options` once a policy has `frame-ancestors`, so an
application's `DENY` or `SAMEORIGIN` without a `frame-ancestors` of its own is also
restated as `frame-ancestors 'none'` or `'self'`.

An **embeddable** mapping (`embed`) is one the Web shows in a frame. It is set with
`pockymoe preview create --embed` (`--no-embed` clears it; omitted, an existing
mapping keeps it) or by the device for a panel it embeds. The device stores the flag
with the mapping, reports it in its heartbeat and in the CLI's `embed` field. For such a mapping
the gateway removes the application's `X-Frame-Options` and the `frame-ancestors`
directives of its CSP, keeps the CSP's other directives, and adds its own policy: the
Web may frame it, nobody else.

The Web's own CSP allows the frames. A Relay that serves the Web adds
`<scheme>://*.<preview base host>[:port]` from `POCKYMOE_PORT_PREVIEW_BASE_URL` to
`frame-src`; the static Web build reads the same variable when it is built (the
Pages workflow takes it from the optional repository secret of that name). CSP
host sources cannot express `p-*`, so this covers every subdomain of the preview
base. That is acceptable because `frame-src` only says what the Web may load into
its frames, and the Web frames only launch addresses from the Relay; what protects a
preview from being framed is its `frame-ancestors`. A dedicated preview domain
narrows the wildcard.

A frame cannot use the top-level sign-in handoff
([opening](#opening-and-latency)). The Web opens a frame like **Open**: it posts
`POST .../port-mappings/{mappingId}/open` and sets the frame's address to the
one-time launch address, which sets the preview cookie inside the frame. This works
only when the Web and the preview base are on the same site, such as
`app.example.com` and `p-….example.com`: browsers neither set nor send
`SameSite=Lax` cookies in a cross-site frame, so a Web on another site opens
previews in a tab. A frame that loads a preview without a preview session gets a 401
page, `x-pockymoe-gateway: sign-in-required`, instead of the sign-in redirect.

In a frame, every gateway page sends its code to the parent page with
`postMessage({type: 'pockymoe-preview-gateway', code})`. The message carries only
the code, and `frame-ancestors` limits the parent to the preview or the Web.
The Web's `EmbeddedPreview` component (`apps/supervisor-web/src/components/`)
does all of this: it opens the frame through the open request, shows the gateway's
pages in it, and opens the preview again, at most every 30 seconds, when its frame
reports `sign-in-required` or `lease-required` (asking the device for a new lease
in the second case). Other answers, such as `service-not-running`, stay on screen
with their **Try again** link.

## Compatibility and limits

The same Rust loopback transport works on macOS, Windows and Linux. On WSL or
containers, loopback means the Supervisor’s own network namespace. Start the
web service there; forwarding arbitrary LAN/Windows-host addresses is outside
this version. IPv6-only loopback services are tried when IPv4 connection fails.

The local upstream must use **HTTP**, not a self-signed HTTPS server or arbitrary
TCP service. Browser-to-Relay and Supervisor-to-Relay use TLS in a public setup.
Absolute localhost HTTP redirects are rewritten to the preview origin, and
application cookie Domain attributes are removed so cookies belong to that
mapping. The application's CSP is kept; the gateway adds a policy of its own that
limits who may frame a preview ([framing](#framing-and-embedding)).

A web application that hardcodes localhost in JavaScript, checks its public
origin, or uses a second port for hot reload may need application configuration.
Use same-origin WebSocket URLs or explicitly configure the app’s public HMR URL.
Do not disable its host/origin checks globally. Previews open in new tabs, except
embeddable ones that the Web shows in a frame.

The gateway authenticates the preview account and validates the browser Origin
before forwarding. It then sends `Host: 127.0.0.1:<port>` and, if an Origin was
present, rewrites it to `http://127.0.0.1:<port>`; a Referer on the preview origin
is rewritten to the same loopback origin so the two agree. Client-supplied
`Forwarded` and `X-Forwarded-Port` headers are removed. Applications that check
their own public origin (CSRF or Origin allowlists, OAuth redirects) reject that
loopback Origin even though the same request works on localhost. For them,
create the mapping with `pockymoe preview create --origin preserve`: the browser's
Origin and Referer (already checked to be the preview origin) are forwarded
unchanged, and the app should allow the returned `origin`. The mode is stored with
the mapping and reported to the Relay; renewing without `--origin` keeps it, and
`--origin loopback` restores the default. `--embed` works the same way for
[framing](#framing-and-embedding). Ordinary Vite dev servers allow
IP addresses by default, so a preview hostname does not normally need adding to
`server.allowedHosts`. This is separate from listening on an accessible address:
the service must still accept connections from the Supervisor's loopback.

The public authority is retained in `X-Forwarded-Host`, with HTTPS indicated by
`X-Forwarded-Proto`. Frameworks that trust these headers or validate public URLs
can still require an explicit allowed origin/public URL configuration. Diagnose
the framework's actual rejection before changing its configuration. If a public
host needs allowing, prefer the exact mapping hostname; do not set
`allowedHosts: true` or allow every origin. A framework-specific setup
helper could supply this configuration when starting the service; such a helper
is not part of the current implementation.

See [Vite server host and origin options](https://vite.dev/config/server-options)
and [Next.js allowedDevOrigins](https://nextjs.org/docs/app/api-reference/config/next-config-js/allowedDevOrigins)
for framework-specific controls.

## Validation

`e2e/port-preview.spec.ts` starts isolated, real Rust Relay and Supervisor
processes plus a local HTTP/WebSocket service. It covers encrypted management,
owner isolation, binary POST/GET, redirects, cookie filtering, streamed responses,
WebSocket echo and stopping a live socket, plus confirmation/cancellation of
chat-localhost links. It still registers accounts with a password and has not
run since registration moved to account keys; until it is ported to
`e2e/helpers/account-key.ts`, the preview-lease case below is the maintained
browser coverage. `preview::tests` covers origin/config validation, header
rewrites, framing policies, reconnect cancellation, failed-upgrade resource cleanup and which
recipients open a thread's mapping until their access ends. Web unit tests
cover local link parsing, confirmation and unavailable configuration.
`e2e/account-key-trust.spec.ts` (preview leases) opens Web and CLI links on a
bound device, the no-lease path on an unbound one, and, on both, a thread
recipient's CLI link for a mapping that thread's agent made, before and after
the share. It also opens a link whose service was stopped and expects the
gateway's page at once. `e2e/port-preview.spec.ts` (guest and long-term cases, on a protected device) shares
from the Web and the CLI, restarts the Supervisor, replaces the service on the port
and binds it again. `ports::kept_tests` covers pausing, rebinding, terms,
revocation and older clients; `systemd_vouches` there is `--ignored`, because it
starts transient user units.
`ports::tests` and `preview::tests` cover each refusal
reason and its status; `port_listeners` and `harness_release` tests cover
finding a thread's listening processes.
`e2e/preview-embed.spec.ts` (with `-c playwright.account-key.config.ts`) frames
previews in the Relay-served Web on a same-site topology (`remote.pm.localhost` and
`p-*.pm.localhost`): an embeddable mapping opens in a frame through the open
request and its cookie is set there, an ordinary mapping keeps the app's refusal, a
frame without a session gets `sign-in-required` and its message, a foreign
same-site page is refused although the browser sends it the cookie, and a
cross-site page does not get the cookie. With `E2E_OPENVSCODE_SERVER` set to an
openvscode-server directory it also edits and saves a file and runs a terminal
command in the embedded editor. openvscode-server needs no launch step of its
own: the ordinary 303 from the launch address works in a frame.

## References

- [Cloudflare Universal SSL limitations](https://developers.cloudflare.com/ssl/edge-certificates/universal-ssl/limitations/)
- [Set-Cookie semantics](https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Headers/Set-Cookie)
- [Vite host and WebSocket configuration](https://vite.dev/config/server-options.html)

## Agent CLI workflow

`pockymoe preview create --port 4013 --label "App preview"` reserves a
private address without requiring a listening service yet. Its JSON includes
`id`, `port`, exact `hostname`, `origin`, stable `url`, `openUrl`, and the local
preview lease (`leaseId`, `expiresAt`, see [bound devices](#bound-devices)), and
`access` with `threadId` ([who can open a mapping](#who-can-open-a-mapping)).
The `openUrl` enters the browser login/open flow; it contains no account
session or launch ticket. Creation for an existing port is idempotent;
`--persistent` makes the mapping [long-term](#long-term-mappings). The CLI uses its
normal local Supervisor credential and obtains the configured base domain from
the authenticated Relay connection, rather than guessing a hostname.

Configure only required exact-host/origin entries, start HTTP on the mapped
loopback port, then run `pockymoe preview check 4013`. Use
`--path /app` for a particular HTTP route, or `--websocket-path /ws` to test a
known WebSocket handshake. Results distinguish connection failure/timeouts,
explicit host-check rejection, ordinary HTTP errors and WebSocket failures.
Body inspection is bounded; redirects are not followed and the probe cannot
leave loopback. This checks the local upstream, not public DNS/TLS/login or
actual browser hot reload. A rejected handshake can also mean the framework
requires a token/subprotocol, so do not diagnose it as a broken Relay by itself.

Use `preview list` to recover addresses (with `scope`, `thread` or `device`, and
the matching `activeCount`) and `preview stop PORT_OR_ID` to revoke one. Stop does not terminate the application process. Through the Relay, a
mapping opens for the device owner and, when a thread's agent created it, for
that thread's recipients. A thread's credential lists, checks and stops the
mappings that thread holds; for a port another thread holds, `check` and `stop`
answer 409 naming the holder instead of "not found". Any thread can take a
temporary mapping over by creating its port again, which keeps the address: an
agent in a thread that a share recipient controls can therefore still reach every
temporary mapping and its local lease, like any local user. Kept mappings are
refused instead. The machine credential sees them all.
The embedded `pockymoe skill` documents the required agent workflow.
