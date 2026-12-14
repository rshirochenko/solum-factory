-- Solum free-tier D1 (SQLite) baseline for Cloudflare Workers Free.
-- Optional persistence: installations, session pins, request telemetry.
-- Apply with: wrangler d1 execute solum-router --file=backend/db/d1/0001_init.sql
-- (or bind migrations_dir after `wrangler d1 create`).

PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS installations (
  id            TEXT PRIMARY KEY NOT NULL,
  external_id   TEXT NOT NULL,
  name          TEXT NOT NULL,
  created_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  updated_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  deleted_at    TEXT,
  routing_strategy TEXT,
  preferred_provider TEXT NOT NULL DEFAULT ''
);

CREATE UNIQUE INDEX IF NOT EXISTS installations_external_id_name_alive
  ON installations(external_id, name)
  WHERE deleted_at IS NULL;

CREATE TABLE IF NOT EXISTS session_pins (
  id              TEXT PRIMARY KEY NOT NULL,
  installation_id TEXT NOT NULL REFERENCES installations(id) ON DELETE CASCADE,
  session_id      TEXT NOT NULL,
  provider        TEXT NOT NULL,
  model           TEXT NOT NULL,
  created_at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  updated_at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  expires_at      TEXT
);

CREATE UNIQUE INDEX IF NOT EXISTS session_pins_install_session
  ON session_pins(installation_id, session_id);

CREATE TABLE IF NOT EXISTS request_telemetry (
  id              INTEGER PRIMARY KEY AUTOINCREMENT,
  installation_id TEXT,
  path            TEXT NOT NULL,
  strategy        TEXT,
  provider        TEXT,
  model           TEXT,
  latency_ms      INTEGER,
  status_code     INTEGER,
  created_at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS request_telemetry_created_at_idx
  ON request_telemetry(created_at);
