-- Revert Solum squashed baseline (sqlx migrate version 1).

DROP TABLE IF EXISTS router.request_feedback;
DROP TABLE IF EXISTS router.router_feedback;
DROP TABLE IF EXISTS router.global_automatic_routing_exclusions;
DROP TABLE IF EXISTS router.model_router_users;
DROP TABLE IF EXISTS router.model_router_request_telemetry;
DROP TABLE IF EXISTS router.session_strategy_preferences;
DROP TABLE IF EXISTS router.session_pins;
DROP TABLE IF EXISTS router.model_router_external_api_keys;
DROP TABLE IF EXISTS router.model_router_api_keys;
DROP TABLE IF EXISTS router.model_router_installations;

DROP SCHEMA IF EXISTS router CASCADE;
