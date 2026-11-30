-- Org sandboxes on a device (docs/sandboxes.md). Every record is a signed
-- record the Supervisor verifies again with the protocol functions whenever it
-- uses it; tombstones live in org_revocations like the other org revocations.

-- The provisioner delegation this device accepted from its owner, an admin:
-- one org per provisioner. `connection_id` is the Dokploy connection (with the
-- `sandboxes` purpose) it deploys through.
CREATE TABLE IF NOT EXISTS sandbox_provisioner (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  org_id TEXT NOT NULL,
  delegation_json TEXT NOT NULL,
  connection_id TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  -- The relay's org state says another device (or none) is the org's
  -- provisioner: this one stands down until it names this delegation again.
  superseded INTEGER NOT NULL DEFAULT 0 CHECK (superseded IN (0, 1))
);
-- The provisioner's sandboxes: the held history (oldest first, from the
-- newest admin-signed revision), the hand-off freeze flag, and what a
-- tombstone asks of the container (`close`: stop and keep the volumes;
-- `delete`: delete them). `resource_id` names the Dokploy resources;
-- `relay_url` and `web_origin` are what a reassignment deploys again. Device
-- tokens are never stored here: the relay delivers them over the tunnel.
CREATE TABLE IF NOT EXISTS provisioned_sandboxes (
  sandbox_id TEXT PRIMARY KEY,
  org_id TEXT NOT NULL,
  resource_id TEXT NOT NULL UNIQUE,
  history_json TEXT NOT NULL,
  hand_offs_frozen INTEGER NOT NULL DEFAULT 0 CHECK (hand_offs_frozen IN (0, 1)),
  closed_at INTEGER,
  pending_action TEXT CHECK (pending_action IS NULL OR pending_action IN ('close', 'delete')),
  volumes_deleted INTEGER NOT NULL DEFAULT 0 CHECK (volumes_deleted IN (0, 1)),
  relay_url TEXT NOT NULL,
  web_origin TEXT,
  name TEXT,
  -- Waiting for the relay's device token (`relay.sandbox-token`): `create`
  -- deploys the sandbox, `reassign` gives it to the head's assignee (keeping
  -- the work volume as the head record's `keepWorkspace` says).
  -- `{userId, accountKeyId}` of the assignee whose repositories the work
  -- volume kept at the last reassignment; NULL after a fresh one.
  workspace_inherited_from TEXT,
  awaiting_token TEXT CHECK (awaiting_token IS NULL OR awaiting_token IN ('create', 'reassign')),
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
-- The org's live members with the key an admin confirmed, as the relay last
-- delivered them (org state `members`): hand-off targets are checked against
-- this list once one arrived.
CREATE TABLE IF NOT EXISTS sandbox_org_members (
  org_id TEXT PRIMARY KEY,
  members_json TEXT NOT NULL,
  received_at INTEGER NOT NULL
);
-- Sandbox mode: the device is an org sandbox. Installed from the record the
-- container keeper saved at first boot (local authority), then advanced by
-- verified revisions. `head_json` repeats the history's last revision.
CREATE TABLE IF NOT EXISTS sandbox_identity (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  sandbox_id TEXT NOT NULL,
  org_id TEXT NOT NULL,
  device_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  history_json TEXT NOT NULL,
  head_json TEXT NOT NULL,
  hand_offs_frozen INTEGER NOT NULL DEFAULT 0 CHECK (hand_offs_frozen IN (0, 1)),
  installed_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
-- Cached project access is recomputed when these change (org_trust_generation).
CREATE TRIGGER IF NOT EXISTS sandbox_provisioner_ins AFTER INSERT ON sandbox_provisioner BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS sandbox_provisioner_upd AFTER UPDATE ON sandbox_provisioner BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS sandbox_provisioner_del AFTER DELETE ON sandbox_provisioner BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS sandbox_identity_ins AFTER INSERT ON sandbox_identity BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS sandbox_identity_upd AFTER UPDATE ON sandbox_identity BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS sandbox_identity_del AFTER DELETE ON sandbox_identity BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
