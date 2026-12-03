-- Org-level device records, admin visibility/permission policies, and confirmed
-- org members on a bound device (docs/orgs-and-projects.md, "Org devices").
-- Every org device and policy row holds a self-verifying signed record; the
-- Supervisor verifies it again with `pockymoe_protocol::org` whenever it
-- computes access.
CREATE TABLE IF NOT EXISTS org_devices (
  org_device_id TEXT PRIMARY KEY,
  org_id TEXT NOT NULL,
  record_json TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  created_by TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS org_devices_org_idx ON org_devices(org_id);

CREATE TABLE IF NOT EXISTS org_device_policies (
  org_device_id TEXT PRIMARY KEY,
  org_id TEXT NOT NULL,
  policy_json TEXT NOT NULL,
  issued_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS org_device_policies_org_idx ON org_device_policies(org_id);

-- Confirmed org members (with confirmed account keys) as delivered by the relay
-- over the authenticated `relay.org-state` tunnel frame.
CREATE TABLE IF NOT EXISTS org_confirmed_members (
  org_id TEXT NOT NULL,
  account_key_id TEXT NOT NULL,
  user_id TEXT NOT NULL,
  label TEXT NOT NULL,
  account_public_key TEXT NOT NULL,
  received_at INTEGER NOT NULL,
  PRIMARY KEY (org_id, account_key_id)
);
CREATE INDEX IF NOT EXISTS org_confirmed_members_user_idx ON org_confirmed_members(org_id, user_id);

-- Cached access is recomputed whenever these tables change (`org_trust_generation`).
CREATE TRIGGER IF NOT EXISTS org_devices_ins AFTER INSERT ON org_devices BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS org_devices_upd AFTER UPDATE ON org_devices BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS org_devices_del AFTER DELETE ON org_devices BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS org_device_policies_ins AFTER INSERT ON org_device_policies BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS org_device_policies_upd AFTER UPDATE ON org_device_policies BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS org_device_policies_del AFTER DELETE ON org_device_policies BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS org_confirmed_members_ins AFTER INSERT ON org_confirmed_members BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS org_confirmed_members_upd AFTER UPDATE ON org_confirmed_members BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS org_confirmed_members_del AFTER DELETE ON org_confirmed_members BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
