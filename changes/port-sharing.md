Summary: Share live device previews with optional passphrases
New: **Port mappings** in device settings lets you check a service and create or revoke an eight-hour guest link. Agents can also use `pockymoe preview share`. New mappings stay private by default.
Changed: A mapping closes automatically after repeated failed health checks or when a different listener takes its port. New reservations allow five minutes for startup.
Known limits: Guest links require an updated HTTPS preview Relay and a verifiable local HTTP service. They expire when Supervisor restarts.
