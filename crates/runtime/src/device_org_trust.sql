-- Org and project records a bound device verified itself (docs/orgs-and-projects.md,
-- "On a device"). Every row holds a self-verifying signed record; the Supervisor
-- verifies it again with the protocol functions whenever it computes access.
CREATE TABLE IF NOT EXISTS org_rosters (
  org_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  roster_hash TEXT NOT NULL,
  roster_json TEXT NOT NULL,
  PRIMARY KEY (org_id, revision)
);
CREATE TABLE IF NOT EXISTS org_trust_state (
  org_id TEXT PRIMARY KEY,
  -- Lowest revision with two validly signed revisions: the org is frozen.
  forked_at INTEGER,
  fork_json TEXT,
  -- Highest roster pin the owner signed (or chose to end a fork).
  owner_pin_revision INTEGER,
  owner_pin_hash TEXT,
  updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS project_attachments (
  attachment_id TEXT PRIMARY KEY,
  org_id TEXT NOT NULL,
  project_id TEXT NOT NULL,
  record_json TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  created_by TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS project_memberships (
  org_id TEXT NOT NULL,
  project_id TEXT NOT NULL,
  account_key_id TEXT NOT NULL,
  certificate_hash TEXT NOT NULL,
  certificate_json TEXT NOT NULL,
  issued_at INTEGER NOT NULL,
  PRIMARY KEY (org_id, project_id, account_key_id, certificate_hash)
);
CREATE INDEX IF NOT EXISTS project_memberships_key_idx ON project_memberships(account_key_id);
CREATE TABLE IF NOT EXISTS project_approvals (
  attachment_id TEXT NOT NULL,
  certificate_hash TEXT NOT NULL,
  approval_json TEXT NOT NULL,
  PRIMARY KEY (attachment_id, certificate_hash)
);
-- Tombstones; kept across `pockymoe bind --reset` like account_revocations.
CREATE TABLE IF NOT EXISTS org_revocations (
  org_id TEXT NOT NULL,
  kind TEXT NOT NULL,
  subject_id TEXT NOT NULL,
  revoked_at INTEGER NOT NULL,
  revocation_json TEXT NOT NULL,
  PRIMARY KEY (org_id, kind, subject_id)
);
CREATE TABLE IF NOT EXISTS project_channels (
  channel_id TEXT PRIMARY KEY,
  org_id TEXT NOT NULL,
  record_json TEXT NOT NULL
);
-- Bumped by every change to the tables above, so cached access is recomputed
-- whoever writes (the Supervisor, `pockymoe bind --reset`).
CREATE TABLE IF NOT EXISTS org_trust_generation (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  generation INTEGER NOT NULL
);
INSERT OR IGNORE INTO org_trust_generation(singleton, generation) VALUES (1, 0);
CREATE TRIGGER IF NOT EXISTS org_rosters_ins AFTER INSERT ON org_rosters BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS org_rosters_upd AFTER UPDATE ON org_rosters BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS org_rosters_del AFTER DELETE ON org_rosters BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS org_trust_state_ins AFTER INSERT ON org_trust_state BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS org_trust_state_upd AFTER UPDATE ON org_trust_state BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS org_trust_state_del AFTER DELETE ON org_trust_state BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS project_attachments_ins AFTER INSERT ON project_attachments BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS project_attachments_upd AFTER UPDATE ON project_attachments BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS project_attachments_del AFTER DELETE ON project_attachments BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS project_memberships_ins AFTER INSERT ON project_memberships BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS project_memberships_upd AFTER UPDATE ON project_memberships BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS project_memberships_del AFTER DELETE ON project_memberships BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS project_approvals_ins AFTER INSERT ON project_approvals BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS project_approvals_upd AFTER UPDATE ON project_approvals BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS project_approvals_del AFTER DELETE ON project_approvals BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS org_revocations_ins AFTER INSERT ON org_revocations BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS org_revocations_upd AFTER UPDATE ON org_revocations BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS org_revocations_del AFTER DELETE ON org_revocations BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS project_channels_ins AFTER INSERT ON project_channels BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS project_channels_upd AFTER UPDATE ON project_channels BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
CREATE TRIGGER IF NOT EXISTS project_channels_del AFTER DELETE ON project_channels BEGIN UPDATE org_trust_generation SET generation = generation + 1; END;
