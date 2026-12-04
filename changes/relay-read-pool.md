Summary: A busy relay answers faster
Changed: **The relay no longer queues every check behind one database
  connection.** Access checks for browser connections and device requests are
  remembered until a share, grant, session, account, device or organization
  change makes them stale, and other reads use their own read-only connections,
  so one slow request no longer holds up every device and browser. Revoking
  access still takes effect on the next message or request. Self-hosted relays
  can set `POCKYMOE_RELAY_READ_CONNECTIONS` (4 by default).
