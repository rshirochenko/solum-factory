//! Per-provider request preparation cache for cross-family failover (#3140).
//!
//! Builds an upstream attempt once per exact provider id, restores the
//! `cross_format` flag when switching providers, and rejects targets outside
//! the translation allowlist without building.

use std::collections::{HashMap, HashSet};
use std::fmt;

/// Error when a failover target is not translation-eligible for the request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslationEligibilityError {
    provider: String,
}

impl TranslationEligibilityError {
    #[must_use]
    pub fn new(provider: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
        }
    }

    #[must_use]
    pub fn provider(&self) -> &str {
        &self.provider
    }
}

impl fmt::Display for TranslationEligibilityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "provider {} is not translation-eligible for this request",
            self.provider
        )
    }
}

impl std::error::Error for TranslationEligibilityError {}

#[derive(Clone, Debug)]
struct ProviderAttemptEntry<A> {
    attempt: A,
    cross_format: bool,
}

/// Cache of prepared attempts keyed by exact provider id.
#[derive(Debug)]
pub struct ProviderAttemptCache<A> {
    entries: HashMap<String, ProviderAttemptEntry<A>>,
    active_provider: Option<String>,
    allowed: Option<HashSet<String>>,
}

impl<A> Default for ProviderAttemptCache<A> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            active_provider: None,
            allowed: None,
        }
    }
}

impl<A> ProviderAttemptCache<A> {
    /// Create a cache. `None` allowlist accepts every provider; `Some(empty)` rejects all.
    #[must_use]
    pub fn new(allowed: Option<HashSet<String>>) -> Self {
        Self {
            entries: HashMap::new(),
            active_provider: None,
            allowed,
        }
    }

    #[must_use]
    pub fn accepts(&self, provider: &str) -> bool {
        match &self.allowed {
            None => true,
            Some(set) => set.contains(provider),
        }
    }

    /// Resolve (build or reuse) the attempt for `provider`, updating `cross_format`.
    ///
    /// On first build for a provider, sets `cross_format = false` before calling
    /// `build`, then stores whatever value `build` left in `cross_format`. A
    /// failed build restores the previous `cross_format`. Switching to a cached
    /// provider restores that entry's stored flag without rebuilding.
    pub fn resolve<E>(
        &mut self,
        provider: &str,
        cross_format: &mut bool,
        mut build: impl FnMut(&str, &mut bool) -> Result<A, E>,
    ) -> Result<&A, E>
    where
        E: From<TranslationEligibilityError>,
    {
        if let Some(entry) = self.entries.get(provider) {
            if self.active_provider.as_deref() != Some(provider) {
                *cross_format = entry.cross_format;
                self.active_provider = Some(provider.to_string());
            }
            // Re-borrow after updating active_provider (entry borrow ended).
            return Ok(&self.entries[provider].attempt);
        }

        if !self.accepts(provider) {
            return Err(TranslationEligibilityError::new(provider).into());
        }

        let prev_cf = *cross_format;
        *cross_format = false;
        let attempt = match build(provider, cross_format) {
            Ok(a) => a,
            Err(err) => {
                *cross_format = prev_cf;
                return Err(err);
            }
        };
        let stored_cf = *cross_format;
        self.entries.insert(
            provider.to_string(),
            ProviderAttemptEntry {
                attempt,
                cross_format: stored_cf,
            },
        );
        self.active_provider = Some(provider.to_string());
        Ok(&self.entries[provider].attempt)
    }
}

/// Build a primary attempt (and wrap resolve-on-demand for later providers).
///
/// When the primary is not user-forced-excluded, prepares it immediately so
/// build errors surface before dispatch. Matches upstream `dispatchByProvider`.
pub fn prepare_primary_attempt<A, E>(
    primary_provider: &str,
    cross_format: &mut bool,
    allowed: Option<HashSet<String>>,
    user_forced_model: bool,
    mut build: impl FnMut(&str, &mut bool) -> Result<A, E>,
) -> Result<ProviderAttemptCache<A>, E>
where
    E: From<TranslationEligibilityError>,
{
    let mut cache = ProviderAttemptCache::new(allowed);
    // Upstream: prepare immediately unless a user-forced model names an
    // allowlist-excluded provider (deferred reject on first resolve).
    if !user_forced_model || cache.accepts(primary_provider) {
        cache.resolve(primary_provider, cross_format, &mut build)?;
    }
    Ok(cache)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum BuildErr {
        Eligibility(TranslationEligibilityError),
        Other(&'static str),
    }

    impl From<TranslationEligibilityError> for BuildErr {
        fn from(value: TranslationEligibilityError) -> Self {
            Self::Eligibility(value)
        }
    }

    impl fmt::Display for BuildErr {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::Eligibility(err) => write!(f, "{err}"),
                Self::Other(msg) => write!(f, "{msg}"),
            }
        }
    }

    #[test]
    fn eligibility_error_exposes_provider_id() {
        let err = TranslationEligibilityError::new("concentrate");
        assert_eq!(err.provider(), "concentrate");
        assert!(err.to_string().contains("concentrate"));
        assert!(!err.provider().is_empty());
        assert_ne!(err.provider(), "xyzzy");
    }

    #[test]
    fn primary_build_error_propagates() {
        let mut cf = false;
        let err = prepare_primary_attempt::<(), _>("anthropic", &mut cf, None, false, |_p, _cf| {
            Err(BuildErr::Other("primary build failed"))
        })
        .expect_err("build");
        assert!(matches!(err, BuildErr::Other("primary build failed")));
    }

    #[test]
    fn lazy_fallback_build_error_restores_cross_format() {
        let mut cf = false;
        let mut cache = prepare_primary_attempt("anthropic", &mut cf, None, false, |p, cf| {
            if p == "concentrate" {
                return Err(BuildErr::Other("fallback build failed"));
            }
            *cf = true;
            Ok(p.to_string())
        })
        .expect("primary");
        assert!(cf);

        let err = cache
            .resolve("concentrate", &mut cf, |p, cf| {
                if p == "concentrate" {
                    return Err(BuildErr::Other("fallback build failed"));
                }
                *cf = true;
                Ok(p.to_string())
            })
            .expect_err("fallback");
        assert!(matches!(err, BuildErr::Other("fallback build failed")));
        assert!(
            cf,
            "failed fallback build must restore previous crossFormat"
        );
    }

    #[test]
    fn rejects_fallback_provider_excluded_by_allowlist() {
        let mut cf = false;
        let allowed = HashSet::from(["anthropic".to_string()]);
        let mut built = Vec::new();
        let mut cache = prepare_primary_attempt(
            "anthropic",
            &mut cf,
            Some(allowed),
            false,
            |p, _cf| -> Result<String, BuildErr> {
                built.push(p.to_string());
                Ok(p.to_string())
            },
        )
        .expect("primary");
        let err = cache
            .resolve(
                "concentrate",
                &mut cf,
                |p, _cf| -> Result<String, BuildErr> {
                    built.push(p.to_string());
                    Ok(p.to_string())
                },
            )
            .expect_err("ineligible");
        assert!(matches!(err, BuildErr::Eligibility(_)));
        assert!(err.to_string().contains("not translation-eligible"));
        assert_eq!(built, vec!["anthropic".to_string()]);
    }

    #[test]
    fn keys_by_exact_provider_and_restores_cross_format_across_switches() {
        let mut cf = false;
        let allowed = HashSet::from([
            "concentrate_anthropic".to_string(),
            "anthropic".to_string(),
            "concentrate".to_string(),
        ]);
        let mut built = Vec::new();
        let mut cache = prepare_primary_attempt(
            "concentrate_anthropic",
            &mut cf,
            Some(allowed),
            false,
            |p, cf| -> Result<String, BuildErr> {
                built.push(p.to_string());
                if p.contains("anthropic") {
                    *cf = true;
                }
                Ok(p.to_string())
            },
        )
        .expect("primary");
        assert!(cf);

        // Switching to OpenAI-compat resets crossFormat=false during build.
        cache
            .resolve(
                "concentrate",
                &mut cf,
                |p, cf| -> Result<String, BuildErr> {
                    built.push(p.to_string());
                    if p.contains("anthropic") {
                        *cf = true;
                    }
                    Ok(p.to_string())
                },
            )
            .expect("concentrate");
        assert!(!cf);
        assert_eq!(
            built,
            vec![
                "concentrate_anthropic".to_string(),
                "concentrate".to_string()
            ]
        );

        cache
            .resolve("anthropic", &mut cf, |p, cf| -> Result<String, BuildErr> {
                built.push(p.to_string());
                if p.contains("anthropic") {
                    *cf = true;
                }
                Ok(p.to_string())
            })
            .expect("anthropic");
        assert!(cf);
        assert_eq!(built.len(), 3);

        // Cached OpenAI-compat restores without rebuilding.
        cache
            .resolve("concentrate", &mut cf, |_, _| -> Result<String, BuildErr> {
                panic!("must not rebuild");
            })
            .expect("cached concentrate");
        assert!(!cf);
        assert_eq!(built.len(), 3);

        cache
            .resolve(
                "concentrate_anthropic",
                &mut cf,
                |_, _| -> Result<String, BuildErr> { panic!("must not rebuild") },
            )
            .expect("cached concentrate_anthropic");
        assert!(cf);
        assert_eq!(built.len(), 3);
    }

    #[test]
    fn rejects_ineligible_primary_before_building() {
        for allowed in [
            Some(HashSet::from(["anthropic".to_string()])),
            Some(HashSet::new()),
        ] {
            let mut cf = true;
            let mut built = false;
            let err = prepare_primary_attempt::<String, _>(
                "concentrate",
                &mut cf,
                allowed,
                false,
                |_p, _cf| {
                    built = true;
                    Ok("x".into())
                },
            )
            .expect_err("ineligible primary");
            assert!(matches!(err, BuildErr::Eligibility(_)));
            assert!(!built);
            assert!(cf);
        }
    }

    #[test]
    fn rescue_starts_with_fresh_format() {
        for fail in [false, true] {
            let mut cf = true; // previous attempt translated an Anthropic response
            let result = prepare_primary_attempt("concentrate", &mut cf, None, false, |_p, cf| {
                assert!(!*cf, "rescue prepare must start with fresh cross_format");
                if fail {
                    return Err(BuildErr::Other("rescue preparation failed"));
                }
                Ok("ok".to_string())
            });
            if fail {
                assert!(matches!(
                    result.expect_err("fail"),
                    BuildErr::Other("rescue preparation failed")
                ));
                assert!(cf);
            } else {
                assert!(result.is_ok());
                assert!(!cf);
            }
        }
    }
}
