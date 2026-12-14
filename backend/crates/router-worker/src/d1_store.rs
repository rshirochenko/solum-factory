//! Optional free-tier D1 helpers (installations / session pins / telemetry).
//!
//! The Worker binds D1 only when operators uncomment the binding in
//! `deploy/cloudflare/wrangler.jsonc`. These helpers no-op when unbound.

/// SQL applied by `db/d1/0001_init.sql` (kept here for in-process docs/tests).
pub const INIT_SCHEMA_HINT: &str = include_str!("../../../db/d1/0001_init.sql");

/// Binding name expected in Wrangler when D1 is enabled.
pub const D1_BINDING: &str = "ROUTER_DB";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_schema_mentions_core_tables() {
        assert!(INIT_SCHEMA_HINT.contains("installations"));
        assert!(INIT_SCHEMA_HINT.contains("session_pins"));
        assert!(INIT_SCHEMA_HINT.contains("request_telemetry"));
        assert_eq!(D1_BINDING, "ROUTER_DB");
    }
}
