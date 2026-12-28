Manage and share live device previews, and fix repeated text in multiline dictation

**New**

- **Port mappings** in device settings lets you check a service and create or revoke an eight-hour guest link. Agents can also use `pockymoe preview share`. New mappings stay private by default.

**Changed**

- A mapping closes automatically after repeated failed health checks or when a different listener takes its port. New reservations allow five minutes for startup.

**Fixed**

- The prompt no longer keeps a duplicate fragment when dictation rewrites a sentence and delivers the final text in multiple paragraphs.

**Known limits**

- Guest links require an updated HTTPS preview Relay and a verifiable local HTTP service. They expire when Supervisor restarts.

Update a device from Settings → Check/Update.
