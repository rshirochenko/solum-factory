-- Squashed Solum baseline (sqlx migrate version 1).
-- Derived from weave-os/router head schema; self-hosted P0–P3 tables only.
-- Provenance + allowlist: docs/db/solum-squash.md
--
-- Do not re-import the upstream 178-file golang-migrate chain.

CREATE SCHEMA IF NOT EXISTS router;

-- ---------------------------------------------------------------------------
-- Installations: customer router tenants.
-- ---------------------------------------------------------------------------
CREATE TABLE router.model_router_installations (
  id                              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  external_id                     VARCHAR(36) NOT NULL,
  name                            VARCHAR(255) NOT NULL,
  created_at                      TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
  updated_at                      TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
  deleted_at                      TIMESTAMP,
  created_by                      VARCHAR(36),
  excluded_models                 TEXT[] NOT NULL DEFAULT '{}',
  excluded_providers              TEXT[] NOT NULL DEFAULT '{}',
  routing_quality_weight          DOUBLE PRECISION,
  usage_bypass_enabled            BOOLEAN NOT NULL DEFAULT FALSE,
  usage_bypass_threshold          DOUBLE PRECISION,
  preferred_models                TEXT[] NOT NULL DEFAULT '{}',
  routing_strategy                VARCHAR(64),
  routing_rollout_id              VARCHAR(128),
  policy_shadow_strategy          VARCHAR(64),
  policy_debug_enabled            BOOLEAN NOT NULL DEFAULT FALSE,
  policy_header_overrides_enabled BOOLEAN NOT NULL DEFAULT FALSE,
  policy_routing_intent           VARCHAR(32),
  content_capture_mode            TEXT,
  hide_terminal_surfaces          BOOLEAN NOT NULL DEFAULT TRUE,
  allowed_models                  TEXT[] NOT NULL DEFAULT '{}',
  first_request_served_at         TIMESTAMPTZ,
  flag_overrides                  JSONB NOT NULL DEFAULT '{}'::JSONB,
  fast_mode_models                TEXT[] NOT NULL DEFAULT '{}',
  show_model_selection_reasoning  BOOLEAN NOT NULL DEFAULT FALSE,
  route_decision_model_aliases    JSONB,
  route_requests_per_minute       INTEGER,
  preferred_provider              TEXT NOT NULL DEFAULT '',
  CONSTRAINT model_router_installations_content_capture_mode_check
    CHECK (content_capture_mode IS NULL OR content_capture_mode = ANY (ARRAY['off','hashed','full'])),
  CONSTRAINT model_router_installations_route_requests_per_minute_check
    CHECK (route_requests_per_minute IS NULL OR route_requests_per_minute > 0),
  CONSTRAINT model_router_installations_usage_bypass_threshold_check
    CHECK (usage_bypass_threshold IS NULL OR (usage_bypass_threshold >= 0 AND usage_bypass_threshold <= 1))
);

CREATE INDEX model_router_installations_external_id_idx
  ON router.model_router_installations(external_id);

CREATE UNIQUE INDEX model_router_installations_name_external_id_unique
  ON router.model_router_installations(external_id, name)
  WHERE deleted_at IS NULL;

COMMENT ON TABLE router.model_router_installations IS
  'Customer router installations; owns API keys and routing prefs';

-- ---------------------------------------------------------------------------
-- API keys: rotatable bearer tokens (rk_ / ra_ / session_issuer).
-- ---------------------------------------------------------------------------
CREATE TABLE router.model_router_api_keys (
  id                   UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  installation_id      UUID NOT NULL REFERENCES router.model_router_installations(id) ON DELETE CASCADE,
  external_id          VARCHAR(36) NOT NULL,
  name                 VARCHAR(255),
  key_prefix           VARCHAR(16) NOT NULL,
  key_hash             VARCHAR(255) NOT NULL,
  key_suffix           VARCHAR(4) NOT NULL,
  last_used_at         TIMESTAMP,
  created_at           TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
  deleted_at           TIMESTAMP,
  created_by           VARCHAR(36),
  spend_cap_usd_micros BIGINT,
  spent_usd_micros     BIGINT NOT NULL DEFAULT 0,
  scope                VARCHAR NOT NULL DEFAULT 'routing'
    CHECK (scope IN ('routing', 'analytics_read', 'session_issuer')),
  harness              TEXT,
  public_jwk           JSONB,
  first_routed_prompt_at TIMESTAMPTZ,
  CONSTRAINT model_router_api_keys_session_issuer_jwk
    CHECK ((scope = 'session_issuer') = (public_jwk IS NOT NULL))
);

CREATE INDEX model_router_api_keys_external_id_idx
  ON router.model_router_api_keys(external_id);

CREATE INDEX model_router_api_keys_installation_id_idx
  ON router.model_router_api_keys(installation_id);

CREATE UNIQUE INDEX model_router_api_keys_key_hash_unique
  ON router.model_router_api_keys(key_hash)
  WHERE deleted_at IS NULL;

COMMENT ON TABLE router.model_router_api_keys IS
  'Rotatable bearer keys (rk_/ra_). An installation may hold multiple active keys.';
COMMENT ON COLUMN router.model_router_api_keys.key_hash IS 'SHA-256 of the full token';
COMMENT ON COLUMN router.model_router_api_keys.scope IS
  'routing = rk_ data-plane; analytics_read = ra_ export; session_issuer = public JWK signer';

-- ---------------------------------------------------------------------------
-- External (BYOK) provider API keys — ciphertext at rest.
-- ---------------------------------------------------------------------------
CREATE TABLE router.model_router_external_api_keys (
  id                       UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  installation_id          UUID NOT NULL REFERENCES router.model_router_installations(id) ON DELETE CASCADE,
  external_id              VARCHAR(36) NOT NULL,
  provider                 VARCHAR(32) NOT NULL,
  key_ciphertext           BYTEA NOT NULL,
  key_prefix               VARCHAR(16) NOT NULL,
  key_suffix               VARCHAR(4) NOT NULL,
  key_fingerprint          VARCHAR(64) NOT NULL,
  name                     VARCHAR(255),
  last_used_at             TIMESTAMP,
  created_at               TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
  updated_at               TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
  deleted_at               TIMESTAMP,
  created_by               VARCHAR(36),
  base_url                 TEXT,
  model_aliases            JSONB,
  identity_header_name     TEXT,
  identity_header_format   TEXT,
  auth_type                TEXT NOT NULL DEFAULT 'bearer',
  auth_account             TEXT,
  auth_user                TEXT,
  deleted_by               VARCHAR(36),
  forwarded_client_headers TEXT[],
  baggage_header           TEXT,
  federation_config        JSONB,
  funding_priority         TEXT NOT NULL DEFAULT 'key_first',
  CONSTRAINT model_router_external_api_keys_provider_check
    CHECK (provider IN (
      'anthropic','openai','google','openrouter','fireworks',
      'bedrock','makora','together','xai','anthropic_gateway','openai_gateway',
      'concentrate'
    )),
  CONSTRAINT model_router_external_api_keys_auth_type_check
    CHECK (auth_type IN ('bearer','keypair_jwt','wif','azure_entra','anthropic_wif')),
  CONSTRAINT model_router_external_api_keys_funding_priority_check
    CHECK (funding_priority IN ('key_first','plan_first')),
  CONSTRAINT model_router_external_api_keys_identity_header_check
    CHECK ((identity_header_name IS NULL) = (identity_header_format IS NULL)),
  CONSTRAINT model_router_external_api_keys_identity_header_format_check
    CHECK (identity_header_format IS NULL OR identity_header_format IN ('email','json')),
  CONSTRAINT model_router_external_api_keys_keypair_auth_check
    CHECK (auth_type <> 'keypair_jwt' OR (auth_account IS NOT NULL AND auth_user IS NOT NULL)),
  CONSTRAINT model_router_external_api_keys_azure_entra_auth_check
    CHECK (auth_type <> 'azure_entra' OR (auth_account IS NOT NULL AND auth_user IS NOT NULL)),
  CONSTRAINT model_router_external_api_keys_wif_auth_check
    CHECK (auth_type <> 'wif' OR (auth_account IS NULL AND auth_user IS NULL))
);

CREATE INDEX model_router_external_api_keys_installation_active_idx
  ON router.model_router_external_api_keys (installation_id, created_at DESC)
  WHERE deleted_at IS NULL;

CREATE UNIQUE INDEX model_router_external_api_keys_installation_provider_active_idx
  ON router.model_router_external_api_keys (installation_id, provider)
  WHERE deleted_at IS NULL;

CREATE INDEX model_router_external_api_keys_external_id_idx
  ON router.model_router_external_api_keys (external_id);

COMMENT ON TABLE router.model_router_external_api_keys IS
  'Customer-owned provider API keys for BYOK routing';
COMMENT ON COLUMN router.model_router_external_api_keys.key_ciphertext IS
  'AES-256-GCM encrypted API key with 12-byte nonce prepended';

-- ---------------------------------------------------------------------------
-- Session pins: sticky routing with sliding TTL.
-- ---------------------------------------------------------------------------
CREATE TABLE router.session_pins (
  session_key                  BYTEA NOT NULL,
  role                         VARCHAR(32) NOT NULL DEFAULT 'default',
  installation_id              UUID NOT NULL REFERENCES router.model_router_installations(id) ON DELETE CASCADE,
  pinned_provider              VARCHAR(32) NOT NULL,
  pinned_model                 VARCHAR(128) NOT NULL,
  decision_reason              TEXT NOT NULL,
  turn_count                   INT NOT NULL DEFAULT 1,
  pinned_until                 TIMESTAMP NOT NULL,
  first_pinned_at              TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
  last_seen_at                 TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
  last_input_tokens            INTEGER NOT NULL DEFAULT 0,
  last_cached_read_tokens      INTEGER NOT NULL DEFAULT 0,
  last_cached_write_tokens     INTEGER NOT NULL DEFAULT 0,
  last_output_tokens           INTEGER NOT NULL DEFAULT 0,
  last_turn_ended_at           TIMESTAMPTZ,
  consecutive_upstream_errors  INTEGER NOT NULL DEFAULT 0,
  last_served_model            VARCHAR NOT NULL DEFAULT '',
  has_ever_switched            BOOLEAN NOT NULL DEFAULT FALSE,
  paired_provider              VARCHAR(32) NOT NULL DEFAULT '',
  paired_model                 VARCHAR(128) NOT NULL DEFAULT '',
  consecutive_overload_errors  INTEGER NOT NULL DEFAULT 0,
  disabled_providers           TEXT[] NOT NULL DEFAULT '{}',
  policy_group                 VARCHAR(64) NOT NULL DEFAULT '',
  routing_strategy             VARCHAR(32) NOT NULL DEFAULT '',
  pinned_effort                VARCHAR NOT NULL DEFAULT '',
  demoted_models               TEXT[] NOT NULL DEFAULT '{}',
  consecutive_downgrade_votes  INTEGER NOT NULL DEFAULT 0,
  last_output_limit_at         TIMESTAMPTZ,
  consecutive_upgrade_votes    INTEGER NOT NULL DEFAULT 0,
  demotion_cooldowns           JSONB NOT NULL DEFAULT '{}'::JSONB,
  turn_strikes                 TEXT[] NOT NULL DEFAULT '{}',
  forced_thread_key            VARCHAR(32) NOT NULL DEFAULT '',
  tokenizer_calibration        JSONB NOT NULL DEFAULT '{}'::JSONB,
  model_caches                 JSONB NOT NULL DEFAULT '{}'::JSONB,
  PRIMARY KEY (session_key, role)
);

CREATE INDEX session_pins_pinned_until_idx
  ON router.session_pins(pinned_until);

COMMENT ON TABLE router.session_pins IS
  'Session-sticky routing pins; sliding TTL matching Anthropic prompt cache';

-- ---------------------------------------------------------------------------
-- Per-session strategy preferences.
-- ---------------------------------------------------------------------------
CREATE TABLE router.session_strategy_preferences (
  installation_id UUID NOT NULL REFERENCES router.model_router_installations(id) ON DELETE CASCADE,
  session_key     BYTEA NOT NULL CHECK (octet_length(session_key) = 16),
  strategy        VARCHAR(32) NOT NULL
    CHECK (strategy IN ('hmm_beta', 'hmm_qwen')),
  enabled         BOOLEAN NOT NULL DEFAULT TRUE,
  PRIMARY KEY (installation_id, session_key)
);

COMMENT ON TABLE router.session_strategy_preferences IS
  'Explicit per-session router strategy preferences';

-- ---------------------------------------------------------------------------
-- Request telemetry (self-hosted observability subset).
-- ---------------------------------------------------------------------------
CREATE TABLE router.model_router_request_telemetry (
  id                                   UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  installation_id                      UUID NOT NULL REFERENCES router.model_router_installations(id) ON DELETE CASCADE,
  request_id                           VARCHAR NOT NULL,
  span_type                            VARCHAR NOT NULL,
  trace_id                             VARCHAR NOT NULL,
  timestamp                            TIMESTAMPTZ NOT NULL,
  requested_model                      VARCHAR,
  decision_model                       VARCHAR,
  decision_provider                    VARCHAR,
  decision_reason                      VARCHAR,
  estimated_input_tokens               INT DEFAULT 0,
  sticky_hit                           BOOLEAN DEFAULT FALSE,
  embed_input                          VARCHAR,
  input_tokens                         INT DEFAULT 0,
  output_tokens                        INT DEFAULT 0,
  requested_input_cost_usd             BIGINT DEFAULT 0,
  requested_output_cost_usd            BIGINT DEFAULT 0,
  actual_input_cost_usd                BIGINT DEFAULT 0,
  actual_output_cost_usd               BIGINT DEFAULT 0,
  route_latency_ms                     BIGINT,
  upstream_latency_ms                  BIGINT,
  total_latency_ms                     BIGINT,
  cross_format                         BOOLEAN DEFAULT FALSE,
  upstream_status_code                 INT,
  created_at                           TIMESTAMPTZ NOT NULL DEFAULT NOW(),
  cluster_ids                          INT[],
  candidate_models                     TEXT[],
  chosen_score                         DOUBLE PRECISION,
  alpha_breakdown                      JSONB,
  cluster_router_version               VARCHAR,
  ttft_ms                              BIGINT,
  cache_creation_tokens                INT,
  cache_read_tokens                    INT,
  device_id                            VARCHAR,
  session_id                           VARCHAR,
  candidate_scores                     JSONB,
  propensity                           DOUBLE PRECISION,
  router_user_id                       UUID,
  client_app                           TEXT,
  turn_type                            VARCHAR,
  rollout_id                           VARCHAR,
  upstream_finish_reason               TEXT,
  stop_reason                          TEXT,
  tool_use_blocks                      INT,
  invalid_tool_args_blocks             INT,
  failover_used                        BOOLEAN,
  session_key                          BYTEA,
  role                                 VARCHAR,
  fresh_decision_model                 VARCHAR,
  fresh_candidate_scores               JSONB,
  pin_age_sec                          BIGINT,
  tool_result_bytes                    INT,
  credential_key_prefix                VARCHAR,
  credential_key_suffix                VARCHAR,
  credential_source                    VARCHAR,
  api_key_id                           UUID,
  strategy                             VARCHAR,
  route_id                             VARCHAR,
  policy_route_key                     VARCHAR,
  policy_artifact_id                   VARCHAR,
  policy_artifact_sha256               VARCHAR,
  roster_version                       VARCHAR,
  capture_mode                         VARCHAR,
  debug_ref                            VARCHAR,
  planner_outcome                      VARCHAR,
  planner_reason                       VARCHAR,
  planner_pin_model                    VARCHAR,
  planner_pin_provider                 VARCHAR,
  planner_expected_savings_usd_micros  BIGINT,
  planner_eviction_cost_usd_micros     BIGINT,
  planner_pin_cache_cold               BOOLEAN,
  pin_tier                             VARCHAR,
  requested_allowed_models             TEXT[],
  inference_purpose                    VARCHAR,
  plan_model                           VARCHAR,
  plan_provider                        VARCHAR,
  fallback_reason                      VARCHAR,
  accounting_outcome                   VARCHAR,
  usage_known                          BOOLEAN,
  classifier_predicted_label           VARCHAR,
  classifier_class_order               TEXT[],
  classifier_probabilities             JSONB,
  selection_trace                      JSONB,
  error_class                          VARCHAR,
  user_prompt                          BOOLEAN,
  user_prompt_gap_ms                   BIGINT,
  reasoning_tokens                     INT,
  failover_attempted                   BOOLEAN,
  context_snapshot                     JSONB,
  effective_strategy                   VARCHAR,
  -- Upstream 0181: ordinal tail probability shadow (switch_shadow offline eval).
  ordinal_tail_shadow                  JSONB
);

COMMENT ON COLUMN router.model_router_request_telemetry.ordinal_tail_shadow IS
  'Shadow-only ordinal tail probabilities (pin vs fresh). NULL when not computed.';

CREATE INDEX model_router_request_telemetry_installation_timestamp_idx
  ON router.model_router_request_telemetry (installation_id, timestamp DESC);

CREATE UNIQUE INDEX model_router_request_telemetry_installation_request_span_uidx
  ON router.model_router_request_telemetry (installation_id, request_id, span_type);

COMMENT ON TABLE router.model_router_request_telemetry IS
  'Per-span request telemetry for cost, latency, and routing observation (Solum P0–P3 subset)';

-- ---------------------------------------------------------------------------
-- Router users: end-user identities scoped to an installation.
-- ---------------------------------------------------------------------------
CREATE TABLE router.model_router_users (
  id                       UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  installation_id          UUID NOT NULL REFERENCES router.model_router_installations(id) ON DELETE CASCADE,
  email                    TEXT,
  claude_account_uuid      UUID,
  first_seen_at            TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
  last_seen_at             TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
  deleted_at               TIMESTAMP,
  display_name             TEXT,
  unidentified_api_key_id  UUID REFERENCES router.model_router_api_keys(id) ON DELETE CASCADE,
  CONSTRAINT model_router_users_identity_present
    CHECK (
      email IS NOT NULL
      OR claude_account_uuid IS NOT NULL
      OR unidentified_api_key_id IS NOT NULL
    )
);

CREATE UNIQUE INDEX model_router_users_id_installation_id_unique
  ON router.model_router_users(id, installation_id);

CREATE INDEX model_router_users_installation_id_idx
  ON router.model_router_users(installation_id);

CREATE UNIQUE INDEX model_router_users_installation_email_unique
  ON router.model_router_users(installation_id, email)
  WHERE deleted_at IS NULL;

CREATE UNIQUE INDEX model_router_users_installation_account_unique
  ON router.model_router_users(installation_id, claude_account_uuid)
  WHERE email IS NULL
    AND claude_account_uuid IS NOT NULL
    AND deleted_at IS NULL;

CREATE UNIQUE INDEX model_router_users_installation_unidentified_key_unique
  ON router.model_router_users(installation_id, unidentified_api_key_id)
  WHERE email IS NULL
    AND claude_account_uuid IS NULL
    AND unidentified_api_key_id IS NOT NULL
    AND deleted_at IS NULL;

COMMENT ON TABLE router.model_router_users IS
  'End-user identities seen on inbound requests, scoped to an installation';

-- ---------------------------------------------------------------------------
-- Global soft exclusions from automatic routing.
-- ---------------------------------------------------------------------------
CREATE TABLE router.global_automatic_routing_exclusions (
  model      TEXT PRIMARY KEY,
  reason     TEXT,
  created_at TIMESTAMP NOT NULL DEFAULT NOW(),
  created_by TEXT
);

COMMENT ON TABLE router.global_automatic_routing_exclusions IS
  'Deployment-wide models removed from automatic routing (soft; /force-model may still serve)';

-- ---------------------------------------------------------------------------
-- Feedback tables used by self-hosted admin / product surfaces.
-- ---------------------------------------------------------------------------
CREATE TABLE router.router_feedback (
  id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
  installation_id UUID NOT NULL REFERENCES router.model_router_installations(id) ON DELETE CASCADE,
  session_key     BYTEA NOT NULL,
  role            VARCHAR NOT NULL,
  router_user_id  UUID,
  client_app      TEXT,
  session_id      VARCHAR,
  requested_model VARCHAR NOT NULL,
  served_model    VARCHAR NOT NULL,
  feedback        TEXT NOT NULL,
  rating          VARCHAR,
  suggested_label VARCHAR,
  source          VARCHAR NOT NULL DEFAULT 'user',
  request_id      VARCHAR,
  route_id        VARCHAR
);

CREATE INDEX router_feedback_installation_id_created_at_idx
  ON router.router_feedback (installation_id, created_at DESC);

CREATE INDEX router_feedback_session_key_idx
  ON router.router_feedback (session_key);

CREATE TABLE router.request_feedback (
  id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
  created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
  updated_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
  installation_id UUID NOT NULL REFERENCES router.model_router_installations(id) ON DELETE CASCADE,
  external_id     VARCHAR NOT NULL,
  request_id      VARCHAR NOT NULL,
  rating          VARCHAR NOT NULL,
  comment         TEXT,
  source          VARCHAR NOT NULL DEFAULT 'link',
  router_user_id  UUID,
  CONSTRAINT request_feedback_installation_id_request_id_key
    UNIQUE (installation_id, request_id)
);

CREATE INDEX request_feedback_installation_id_request_id_idx
  ON router.request_feedback (installation_id, request_id);

-- ---------------------------------------------------------------------------
-- Usage dashboard views over request telemetry (cost columns are USD micros).
-- ---------------------------------------------------------------------------

CREATE VIEW router.usage_by_day AS
SELECT
  (timestamp AT TIME ZONE 'UTC')::date AS day,
  COUNT(*)::BIGINT AS request_count,
  COALESCE(SUM(
    COALESCE(actual_input_cost_usd, 0) + COALESCE(actual_output_cost_usd, 0)
  ), 0)::BIGINT AS cost_micros,
  COALESCE(SUM(COALESCE(input_tokens, 0)), 0)::BIGINT AS input_tokens,
  COALESCE(SUM(COALESCE(output_tokens, 0)), 0)::BIGINT AS output_tokens,
  COUNT(*) FILTER (
    WHERE COALESCE(failover_used, FALSE) OR COALESCE(failover_attempted, FALSE)
  )::BIGINT AS failover_count
FROM router.model_router_request_telemetry
WHERE span_type = 'request'
GROUP BY (timestamp AT TIME ZONE 'UTC')::date;

COMMENT ON VIEW router.usage_by_day IS
  'Daily request counts and cost (USD micros) from request telemetry';

CREATE VIEW router.usage_by_model AS
SELECT
  COALESCE(decision_model, requested_model, '') AS model,
  COUNT(*)::BIGINT AS request_count,
  COALESCE(SUM(
    COALESCE(actual_input_cost_usd, 0) + COALESCE(actual_output_cost_usd, 0)
  ), 0)::BIGINT AS cost_micros,
  COALESCE(SUM(COALESCE(input_tokens, 0)), 0)::BIGINT AS input_tokens,
  COALESCE(SUM(COALESCE(output_tokens, 0)), 0)::BIGINT AS output_tokens
FROM router.model_router_request_telemetry
WHERE span_type = 'request'
GROUP BY COALESCE(decision_model, requested_model, '');

COMMENT ON VIEW router.usage_by_model IS
  'Request counts and cost (USD micros) grouped by decision/requested model';

CREATE VIEW router.usage_by_provider AS
SELECT
  COALESCE(decision_provider, '') AS provider,
  COUNT(*)::BIGINT AS request_count,
  COALESCE(SUM(
    COALESCE(actual_input_cost_usd, 0) + COALESCE(actual_output_cost_usd, 0)
  ), 0)::BIGINT AS cost_micros,
  COALESCE(SUM(COALESCE(input_tokens, 0)), 0)::BIGINT AS input_tokens,
  COALESCE(SUM(COALESCE(output_tokens, 0)), 0)::BIGINT AS output_tokens
FROM router.model_router_request_telemetry
WHERE span_type = 'request'
GROUP BY COALESCE(decision_provider, '');

COMMENT ON VIEW router.usage_by_provider IS
  'Request counts and cost (USD micros) grouped by decision provider';

CREATE VIEW router.usage_failover_rate AS
SELECT
  COUNT(*)::BIGINT AS request_count,
  COUNT(*) FILTER (
    WHERE COALESCE(failover_used, FALSE) OR COALESCE(failover_attempted, FALSE)
  )::BIGINT AS failover_count,
  CASE
    WHEN COUNT(*) = 0 THEN 0::DOUBLE PRECISION
    ELSE (
      COUNT(*) FILTER (
        WHERE COALESCE(failover_used, FALSE) OR COALESCE(failover_attempted, FALSE)
      )::DOUBLE PRECISION
      / COUNT(*)::DOUBLE PRECISION
    )
  END AS failover_rate
FROM router.model_router_request_telemetry
WHERE span_type = 'request';

COMMENT ON VIEW router.usage_failover_rate IS
  'Overall failover rate across request telemetry spans';
