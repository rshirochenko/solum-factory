//! Typed configuration loaded from the environment.

pub mod error;

pub use error::ConfigError;

use std::env;

/// Deployment mode for the router process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeploymentMode {
    /// Mount `/ui` and `/admin/v1/*`.
    SelfHosted,
    /// SaaS worker shape; admin UI omitted.
    Managed,
}

impl DeploymentMode {
    fn parse(raw: &str) -> Result<Self, ConfigError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "selfhosted" | "self-hosted" => Ok(Self::SelfHosted),
            "managed" => Ok(Self::Managed),
            other => Err(ConfigError::InvalidDeploymentMode(other.to_string())),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::SelfHosted => "selfhosted",
            Self::Managed => "managed",
        }
    }
}

/// Optional provider API keys and base URL overrides.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProviderKeys {
    pub openai_api_key: Option<String>,
    pub openai_base_url: Option<String>,
    pub anthropic_api_key: Option<String>,
    pub anthropic_base_url: Option<String>,
    pub openrouter_api_key: Option<String>,
    pub openrouter_base_url: Option<String>,
    pub google_api_key: Option<String>,
    pub xai_api_key: Option<String>,
}

/// Feature flags for optional product surfaces and safe-rollout knobs.
///
/// Env vars use the `ROUTER_FEATURE_*` prefix. Defaults keep optional APIs off
/// and runtime invariant checks on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureFlags {
    pub responses_api: bool,
    pub gemini_api: bool,
    pub task_domain: bool,
    /// Honour `x-weave-policy-pin` fail-closed when enabled (rollout knob;
    /// wire into request parsing when that header surface lands).
    pub policy_pin: bool,
    /// Emit structured invariant violation logs on prod paths (never panic).
    /// Mirrored by `ROUTER_FEATURE_RUNTIME_INVARIANTS` in `router-serving`
    /// (serving reads the env directly so wasm Workers need no Config graph).
    pub runtime_invariants: bool,
}

impl Default for FeatureFlags {
    fn default() -> Self {
        Self {
            responses_api: false,
            gemini_api: false,
            task_domain: false,
            policy_pin: false,
            runtime_invariants: true,
        }
    }
}

/// Runtime configuration for the router binary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub port: u16,
    pub service_name: String,
    pub database_url: Option<String>,
    pub deployment_mode: DeploymentMode,
    pub default_strategy: String,
    /// Catalog model id used by the in-process stub strategy.
    pub baseline_model: String,
    pub session_pin_enabled: bool,
    pub admin_password: Option<String>,
    /// 32-byte AES-256-GCM key material (64 hex chars or 32-byte base64).
    pub encryption_key: Option<String>,
    pub cookie_insecure: bool,
    pub sse_idle_timeout_seconds: u64,
    pub provider_keys: ProviderKeys,
    pub features: FeatureFlags,
    /// Cloudflare Web Analytics token for `/ui` beacon (omit to disable).
    pub cf_web_analytics_token: Option<String>,
    /// PostHog product analytics (off unless `POSTHOG_API_KEY` is set).
    pub posthog: PostHogSettings,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            port: 8080,
            service_name: "router".to_string(),
            database_url: None,
            deployment_mode: DeploymentMode::SelfHosted,
            default_strategy: "stub".to_string(),
            baseline_model: "claude-haiku-4-5".to_string(),
            session_pin_enabled: true,
            admin_password: None,
            encryption_key: None,
            cookie_insecure: false,
            sse_idle_timeout_seconds: 45,
            provider_keys: ProviderKeys::default(),
            features: FeatureFlags::default(),
            cf_web_analytics_token: None,
            posthog: PostHogSettings::default(),
        }
    }
}

/// PostHog settings loaded from env (never commit the project key).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostHogSettings {
    pub api_key: Option<String>,
    pub host: String,
    pub disabled: bool,
}

impl Default for PostHogSettings {
    fn default() -> Self {
        Self {
            api_key: None,
            host: "https://us.i.posthog.com".to_string(),
            disabled: false,
        }
    }
}

impl PostHogSettings {
    /// True when server + /ui capture should run.
    #[must_use]
    pub fn enabled(&self) -> bool {
        !self.disabled && self.api_key.as_ref().is_some_and(|k| !k.is_empty())
    }
}

impl Config {
    /// Load config from process environment.
    ///
    /// # Errors
    /// Returns [`ConfigError`] when a required value is malformed or database
    /// pieces are partially specified without a usable `DATABASE_URL`.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_env_map(|key| env::var(key).ok())
    }

    /// Load config from an arbitrary key→value lookup (tests + `from_env`).
    pub fn from_env_map<F>(mut lookup: F) -> Result<Self, ConfigError>
    where
        F: FnMut(&str) -> Option<String>,
    {
        let mut config = Self::default();

        if let Some(port) = lookup("PORT") {
            config.port = port.parse().map_err(|_| ConfigError::InvalidPort(port))?;
        }

        if let Some(name) = lookup("ROUTER_SERVICE_NAME") {
            if !name.is_empty() {
                config.service_name = name;
            }
        }

        config.database_url = resolve_database_url(&mut lookup)?;

        if let Some(mode) = lookup("ROUTER_DEPLOYMENT_MODE") {
            if !mode.is_empty() {
                config.deployment_mode = DeploymentMode::parse(&mode)?;
            }
        }

        if let Some(strategy) = lookup("ROUTER_DEFAULT_STRATEGY") {
            if !strategy.is_empty() {
                config.default_strategy = strategy;
            }
        }

        if let Some(baseline) = lookup("ROUTER_BASELINE_MODEL") {
            if !baseline.is_empty() {
                config.baseline_model = baseline;
            }
        }

        if let Some(raw) = lookup("ROUTER_SESSION_PIN_ENABLED") {
            config.session_pin_enabled = parse_bool("ROUTER_SESSION_PIN_ENABLED", &raw)?;
        }

        if let Some(password) = lookup("ROUTER_ADMIN_PASSWORD") {
            if !password.is_empty() {
                config.admin_password = Some(password);
            }
        }

        if let Some(key) = lookup("ROUTER_ENCRYPTION_KEY") {
            if !key.is_empty() {
                config.encryption_key = Some(key);
            }
        }

        if let Some(raw) = lookup("ROUTER_COOKIE_INSECURE") {
            config.cookie_insecure = parse_bool("ROUTER_COOKIE_INSECURE", &raw)?;
        }

        if let Some(raw) = lookup("ROUTER_SSE_IDLE_TIMEOUT_SECONDS") {
            config.sse_idle_timeout_seconds = parse_u64("ROUTER_SSE_IDLE_TIMEOUT_SECONDS", &raw)?;
        }

        config.provider_keys = ProviderKeys {
            openai_api_key: nonempty(lookup("OPENAI_API_KEY")),
            openai_base_url: nonempty(lookup("OPENAI_BASE_URL")),
            anthropic_api_key: nonempty(lookup("ANTHROPIC_API_KEY")),
            anthropic_base_url: nonempty(lookup("ANTHROPIC_BASE_URL")),
            openrouter_api_key: nonempty(lookup("OPENROUTER_API_KEY")),
            openrouter_base_url: nonempty(lookup("OPENROUTER_BASE_URL")),
            google_api_key: nonempty(lookup("GOOGLE_API_KEY")),
            xai_api_key: nonempty(lookup("XAI_API_KEY")),
        };

        config.features = FeatureFlags {
            responses_api: env_flag(&mut lookup, "ROUTER_FEATURE_RESPONSES_API", false)?,
            gemini_api: env_flag(&mut lookup, "ROUTER_FEATURE_GEMINI_API", false)?,
            task_domain: env_flag(&mut lookup, "ROUTER_FEATURE_TASK_DOMAIN", false)?,
            policy_pin: env_flag(&mut lookup, "ROUTER_FEATURE_POLICY_PIN", false)?,
            runtime_invariants: env_flag(&mut lookup, "ROUTER_FEATURE_RUNTIME_INVARIANTS", true)?,
        };

        // Prefer CF_WEB_ANALYTICS_TOKEN; ROUTER_CF_WEB_ANALYTICS_TOKEN is an alias.
        config.cf_web_analytics_token = nonempty(lookup("CF_WEB_ANALYTICS_TOKEN"))
            .or_else(|| nonempty(lookup("ROUTER_CF_WEB_ANALYTICS_TOKEN")));

        let posthog_disabled = match lookup("POSTHOG_DISABLED") {
            Some(raw) if !raw.is_empty() => parse_bool("POSTHOG_DISABLED", &raw)?,
            _ => false,
        };
        let posthog_host = nonempty(lookup("POSTHOG_HOST"))
            .map(|h| h.trim_end_matches('/').to_string())
            .unwrap_or_else(|| "https://us.i.posthog.com".to_string());
        config.posthog = PostHogSettings {
            api_key: nonempty(lookup("POSTHOG_API_KEY")),
            host: posthog_host,
            disabled: posthog_disabled,
        };

        Ok(config)
    }
}

fn nonempty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.is_empty())
}

fn resolve_database_url<F>(lookup: &mut F) -> Result<Option<String>, ConfigError>
where
    F: FnMut(&str) -> Option<String>,
{
    if let Some(url) = nonempty(lookup("DATABASE_URL")) {
        return Ok(Some(url));
    }

    let user = nonempty(lookup("POSTGRES_USER"));
    let password = nonempty(lookup("POSTGRES_PASSWORD"));
    let db = nonempty(lookup("POSTGRES_DB"));
    let host = nonempty(lookup("POSTGRES_HOST"));
    let port = nonempty(lookup("POSTGRES_PORT")).unwrap_or_else(|| "5432".to_string());
    let sslmode = nonempty(lookup("POSTGRES_SSLMODE")).unwrap_or_else(|| "disable".to_string());

    let pieces = [&user, &password, &db, &host];
    let present = pieces.iter().filter(|p| p.is_some()).count();
    if present == 0 {
        return Ok(None);
    }
    if present != 4 {
        return Err(ConfigError::IncompleteDatabase);
    }

    let (Some(user), Some(password), Some(host), Some(db)) = (user, password, host, db) else {
        return Err(ConfigError::IncompleteDatabase);
    };

    Ok(Some(format!(
        "postgresql://{user}:{password}@{host}:{port}/{db}?sslmode={sslmode}"
    )))
}

fn parse_bool(key: &'static str, raw: &str) -> Result<bool, ConfigError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => Err(ConfigError::InvalidBool {
            key,
            value: raw.to_string(),
        }),
    }
}

fn parse_u64(key: &'static str, raw: &str) -> Result<u64, ConfigError> {
    raw.trim().parse().map_err(|_| ConfigError::InvalidU64 {
        key,
        value: raw.to_string(),
    })
}

fn env_flag<F>(lookup: &mut F, key: &'static str, default: bool) -> Result<bool, ConfigError>
where
    F: FnMut(&str) -> Option<String>,
{
    match lookup(key) {
        Some(raw) if !raw.is_empty() => parse_bool(key, &raw),
        _ => Ok(default),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    fn load(pairs: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let env = map(pairs);
        Config::from_env_map(|k| env.get(k).cloned())
    }

    #[test]
    fn default_port_is_8080() {
        assert_eq!(Config::default().port, 8080);
        assert_eq!(
            Config::default().deployment_mode,
            DeploymentMode::SelfHosted
        );
        assert!(Config::default().session_pin_enabled);
        assert_eq!(Config::default().sse_idle_timeout_seconds, 45);
    }

    #[test]
    fn loads_mvp_env_subset() {
        let cfg = load(&[
            ("PORT", "9090"),
            ("ROUTER_DEPLOYMENT_MODE", "selfhosted"),
            ("ROUTER_DEFAULT_STRATEGY", "hmm"),
            ("ROUTER_BASELINE_MODEL", "gpt-4.1-nano"),
            ("ROUTER_SESSION_PIN_ENABLED", "false"),
            ("ROUTER_ADMIN_PASSWORD", "secret"),
            (
                "ROUTER_ENCRYPTION_KEY",
                "0000000000000000000000000000000000000000000000000000000000000000",
            ),
            ("ROUTER_SSE_IDLE_TIMEOUT_SECONDS", "60"),
            ("OPENAI_API_KEY", "sk-test"),
            ("OPENAI_BASE_URL", "https://openai.test"),
            ("ANTHROPIC_API_KEY", "sk-ant"),
            ("ANTHROPIC_BASE_URL", "https://anthropic.test"),
            ("ROUTER_FEATURE_RESPONSES_API", "true"),
            (
                "DATABASE_URL",
                "postgresql://router:router@localhost:5432/router",
            ),
        ])
        .expect("config");

        assert_eq!(cfg.port, 9090);
        assert_eq!(cfg.deployment_mode, DeploymentMode::SelfHosted);
        assert_eq!(cfg.default_strategy, "hmm");
        assert_eq!(cfg.baseline_model, "gpt-4.1-nano");
        assert!(!cfg.session_pin_enabled);
        assert_eq!(cfg.admin_password.as_deref(), Some("secret"));
        assert_eq!(
            cfg.encryption_key.as_deref(),
            Some("0000000000000000000000000000000000000000000000000000000000000000")
        );
        assert_eq!(cfg.sse_idle_timeout_seconds, 60);
        assert_eq!(cfg.provider_keys.openai_api_key.as_deref(), Some("sk-test"));
        assert_eq!(
            cfg.provider_keys.openai_base_url.as_deref(),
            Some("https://openai.test")
        );
        assert_eq!(
            cfg.provider_keys.anthropic_api_key.as_deref(),
            Some("sk-ant")
        );
        assert_eq!(
            cfg.provider_keys.anthropic_base_url.as_deref(),
            Some("https://anthropic.test")
        );
        assert!(cfg.features.responses_api);
        assert!(cfg.features.runtime_invariants);
        assert!(!cfg.features.policy_pin);
        assert_eq!(
            cfg.database_url.as_deref(),
            Some("postgresql://router:router@localhost:5432/router")
        );
    }

    #[test]
    fn runtime_invariants_flag_defaults_on_and_can_disable() {
        assert!(Config::default().features.runtime_invariants);
        let off = load(&[("ROUTER_FEATURE_RUNTIME_INVARIANTS", "false")]).expect("config");
        assert!(!off.features.runtime_invariants);
        let pin = load(&[("ROUTER_FEATURE_POLICY_PIN", "1")]).expect("config");
        assert!(pin.features.policy_pin);
    }

    #[test]
    fn builds_database_url_from_postgres_pieces() {
        let cfg = load(&[
            ("POSTGRES_USER", "router"),
            ("POSTGRES_PASSWORD", "router"),
            ("POSTGRES_DB", "router"),
            ("POSTGRES_HOST", "db"),
            ("POSTGRES_PORT", "5432"),
            ("POSTGRES_SSLMODE", "disable"),
        ])
        .expect("config");

        assert_eq!(
            cfg.database_url.as_deref(),
            Some("postgresql://router:router@db:5432/router?sslmode=disable")
        );
    }

    #[test]
    fn database_url_takes_precedence_over_postgres_pieces() {
        let cfg = load(&[
            ("DATABASE_URL", "postgresql://direct/db"),
            ("POSTGRES_USER", "router"),
            ("POSTGRES_PASSWORD", "router"),
            ("POSTGRES_DB", "router"),
            ("POSTGRES_HOST", "db"),
        ])
        .expect("config");

        assert_eq!(cfg.database_url.as_deref(), Some("postgresql://direct/db"));
    }

    #[test]
    fn incomplete_postgres_pieces_error() {
        let err =
            load(&[("POSTGRES_USER", "router"), ("POSTGRES_HOST", "db")]).expect_err("incomplete");
        assert_eq!(err, ConfigError::IncompleteDatabase);
    }

    #[test]
    fn rejects_invalid_deployment_mode() {
        let err = load(&[("ROUTER_DEPLOYMENT_MODE", "cloud")]).expect_err("bad mode");
        assert!(matches!(err, ConfigError::InvalidDeploymentMode(_)));
    }

    #[test]
    fn rejects_invalid_port() {
        let err = load(&[("PORT", "nope")]).expect_err("bad port");
        assert!(matches!(err, ConfigError::InvalidPort(_)));
    }

    #[test]
    fn loads_cf_web_analytics_token() {
        assert!(Config::default().cf_web_analytics_token.is_none());
        let cfg = load(&[("CF_WEB_ANALYTICS_TOKEN", "tok_abc")]).expect("config");
        assert_eq!(cfg.cf_web_analytics_token.as_deref(), Some("tok_abc"));
        let alias = load(&[("ROUTER_CF_WEB_ANALYTICS_TOKEN", "tok_alias")]).expect("config");
        assert_eq!(alias.cf_web_analytics_token.as_deref(), Some("tok_alias"));
    }

    #[test]
    fn posthog_defaults_off() {
        let cfg = load(&[]).expect("config");
        assert!(!cfg.posthog.enabled());
        assert_eq!(cfg.posthog.host, "https://us.i.posthog.com");
    }

    #[test]
    fn posthog_enabled_from_env() {
        let cfg = load(&[
            ("POSTHOG_API_KEY", "phc_test"),
            ("POSTHOG_HOST", "https://eu.i.posthog.com/"),
        ])
        .expect("config");
        assert!(cfg.posthog.enabled());
        assert_eq!(cfg.posthog.api_key.as_deref(), Some("phc_test"));
        assert_eq!(cfg.posthog.host, "https://eu.i.posthog.com");
    }
}
