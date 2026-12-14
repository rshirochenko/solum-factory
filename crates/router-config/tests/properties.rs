//! Property tests for environment config parsing.
//!
//! Raise case count with `PROPTEST_CASES` (default 256).

use std::collections::HashMap;

use proptest::prelude::*;
use router_config::{Config, ConfigError, DeploymentMode};

fn load(pairs: &[(&str, &str)]) -> Result<Config, ConfigError> {
    let env: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect();
    Config::from_env_map(|k| env.get(k).cloned())
}

proptest! {
    /// Invalid PORT values always return Err (never panic / default silently).
    #[test]
    fn invalid_port_errors(port in prop_oneof![
        Just("".to_string()),
        Just("-1".to_string()),
        Just("65536".to_string()),
        Just("nope".to_string()),
        Just("1.5".to_string()),
        "[a-zA-Z]{1,8}",
    ]) {
        let result = load(&[("PORT", &port)]);
        prop_assert!(matches!(result, Err(ConfigError::InvalidPort(_))));
    }

    /// Valid ports parse exactly.
    #[test]
    fn valid_port_parses(port in any::<u16>()) {
        let result = load(&[("PORT", &port.to_string())]).expect("port");
        prop_assert_eq!(result.port, port);
    }

    /// Boolean flags reject unknown tokens.
    #[test]
    fn invalid_bool_errors(value in prop_oneof![
        Just("maybe".to_string()),
        Just("2".to_string()),
        Just("TRUEISH".to_string()),
        "[a-z]{3,12}".prop_filter("not a bool token", |s| {
            !matches!(
                s.as_str(),
                "1" | "0" | "true" | "false" | "yes" | "no" | "on" | "off"
            )
        }),
    ]) {
        let result = load(&[("ROUTER_SESSION_PIN_ENABLED", &value)]);
        prop_assert!(
            matches!(result, Err(ConfigError::InvalidBool { .. })),
            "expected InvalidBool, got {:?}",
            result
        );
    }

    /// Deployment mode parse is case-insensitive for known aliases.
    #[test]
    fn deployment_mode_aliases(
        raw in prop_oneof![
            Just("selfhosted"),
            Just("self-hosted"),
            Just("SelfHosted"),
            Just("SELF-HOSTED"),
            Just("managed"),
            Just("Managed"),
            Just("MANAGED"),
        ]
    ) {
        let cfg = load(&[("ROUTER_DEPLOYMENT_MODE", raw)]).expect("mode");
        if raw.eq_ignore_ascii_case("managed") {
            prop_assert_eq!(cfg.deployment_mode, DeploymentMode::Managed);
        } else {
            prop_assert_eq!(cfg.deployment_mode, DeploymentMode::SelfHosted);
        }
    }

    /// DATABASE_URL wins over partial Postgres piece assembly.
    #[test]
    fn database_url_wins(url in "postgres(ql)?://[a-z0-9/_.:-]{8,64}") {
        let cfg = load(&[
            ("DATABASE_URL", &url),
            ("POSTGRES_USER", "u"),
            ("POSTGRES_PASSWORD", "p"),
            // Intentionally incomplete pieces — must not error when DATABASE_URL set.
        ])
        .expect("url");
        prop_assert_eq!(cfg.database_url.as_deref(), Some(url.as_str()));
    }

    /// Incomplete Postgres pieces without DATABASE_URL error.
    #[test]
    fn incomplete_database_errors(_unit in Just(())) {
        let result = load(&[("POSTGRES_USER", "u"), ("POSTGRES_PASSWORD", "p")]);
        prop_assert!(matches!(result, Err(ConfigError::IncompleteDatabase)));
    }
}
