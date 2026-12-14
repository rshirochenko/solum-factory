//! PostHog configuration (env / Worker secrets).

/// Default US cloud host when `POSTHOG_HOST` is unset.
pub const DEFAULT_POSTHOG_HOST: &str = "https://us.i.posthog.com";

/// Runtime PostHog settings. Missing key or `disabled` → no-op emitter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostHogConfig {
    pub api_key: Option<String>,
    pub host: String,
    pub disabled: bool,
}

impl Default for PostHogConfig {
    fn default() -> Self {
        Self {
            api_key: None,
            host: DEFAULT_POSTHOG_HOST.to_string(),
            disabled: false,
        }
    }
}

impl PostHogConfig {
    /// Load from process environment.
    #[must_use]
    pub fn from_env() -> Self {
        Self::from_env_map(|key| std::env::var(key).ok())
    }

    /// Load from an arbitrary key→value lookup (tests + `from_env`).
    pub fn from_env_map<F>(mut lookup: F) -> Self
    where
        F: FnMut(&str) -> Option<String>,
    {
        let disabled = lookup("POSTHOG_DISABLED")
            .map(|v| parse_truthy(&v))
            .unwrap_or(false);
        let api_key = lookup("POSTHOG_API_KEY").and_then(|v| {
            let t = v.trim().to_string();
            if t.is_empty() {
                None
            } else {
                Some(t)
            }
        });
        let host = lookup("POSTHOG_HOST")
            .map(|v| v.trim().trim_end_matches('/').to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| DEFAULT_POSTHOG_HOST.to_string());
        Self {
            api_key,
            host,
            disabled,
        }
    }

    /// True when capture should send events.
    #[must_use]
    pub fn enabled(&self) -> bool {
        !self.disabled && self.api_key.as_ref().is_some_and(|k| !k.is_empty())
    }

    /// Project API key when enabled.
    #[must_use]
    pub fn api_key(&self) -> Option<&str> {
        if self.enabled() {
            self.api_key.as_deref()
        } else {
            None
        }
    }
}

fn parse_truthy(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn load(pairs: &[(&str, &str)]) -> PostHogConfig {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        PostHogConfig::from_env_map(|k| map.get(k).cloned())
    }

    #[test]
    fn unset_key_is_disabled_noop() {
        let cfg = load(&[]);
        assert!(!cfg.enabled());
        assert!(cfg.api_key().is_none());
    }

    #[test]
    fn explicit_disabled_overrides_key() {
        let cfg = load(&[
            ("POSTHOG_API_KEY", "phc_test"),
            ("POSTHOG_DISABLED", "true"),
        ]);
        assert!(!cfg.enabled());
    }

    #[test]
    fn enabled_with_key_and_custom_host() {
        let cfg = load(&[
            ("POSTHOG_API_KEY", "phc_test"),
            ("POSTHOG_HOST", "https://eu.i.posthog.com/"),
        ]);
        assert!(cfg.enabled());
        assert_eq!(cfg.api_key(), Some("phc_test"));
        assert_eq!(cfg.host, "https://eu.i.posthog.com");
    }
}
