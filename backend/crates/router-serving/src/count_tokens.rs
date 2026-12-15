//! Anthropic `count_tokens` policy helpers (upstream `b276f80` / `count_tokens.go`).

use std::collections::HashSet;
use std::time::Duration;

use router_core::is_automatic_routing_model;
use router_providers::{is_gateway_provider, ProviderError, PROVIDER_ANTHROPIC};

/// Upstream Anthropic `count_tokens` budget (upstream `countTokensUpstreamBudget`).
pub const COUNT_TOKENS_UPSTREAM_BUDGET: Duration = Duration::from_secs(5);

/// Content bytes per token for the local overflow estimate (upstream ÷4).
pub const COUNT_TOKENS_BYTES_PER_TOKEN: usize = 4;

/// Whether a BYOK gateway key or an Anthropic exclusion rules out an upstream
/// `count_tokens` call (local byte-length estimate instead).
pub fn count_tokens_upstream_ruled_out<'a, G, E>(gateways: G, excluded: E) -> bool
where
    G: IntoIterator<Item = &'a str>,
    E: IntoIterator<Item = &'a str>,
{
    let gateway_set: HashSet<&str> = gateways
        .into_iter()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if !gateway_set.is_empty() {
        return true;
    }
    excluded
        .into_iter()
        .any(|p| p.trim().eq_ignore_ascii_case(PROVIDER_ANTHROPIC))
}

/// Collect gateway provider ids from a BYOK / installation provider list.
pub fn gateway_providers_from<'a, I>(providers: I) -> HashSet<String>
where
    I: IntoIterator<Item = &'a str>,
{
    providers
        .into_iter()
        .filter(|p| is_gateway_provider(p))
        .map(|p| p.trim().to_ascii_lowercase())
        .collect()
}

/// True when the request model is a virtual routing id (never call Anthropic).
pub fn count_tokens_is_routing_model(model: &str) -> bool {
    let trimmed = model.trim();
    if is_automatic_routing_model(trimmed) {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    const EXACT: &[&str] = &[
        "weave-auto-efficient",
        "weave-auto-beta",
        "weave-hmm-beta",
        "weave-hmm-20261019-0001v1",
        "weave-qwen-20261008-0001v2",
        "weave-decision-model-20261019-0001v1",
    ];
    if EXACT.contains(&lower.as_str()) {
        return true;
    }
    const PREFIXES: &[&str] = &["weave-hmm-", "weave-qwen-", "weave-decision-"];
    PREFIXES.iter().any(|prefix| lower.starts_with(prefix))
}

/// Local Anthropic-shaped estimate: `(body_len / 4)` tokens (minimum 1 when body non-empty).
pub fn local_count_tokens_estimate(body: &[u8]) -> u64 {
    if body.is_empty() {
        return 0;
    }
    let tokens = body.len() / COUNT_TOKENS_BYTES_PER_TOKEN;
    u64::try_from(tokens.max(1)).unwrap_or(u64::MAX)
}

/// Whether a failed / buffered upstream `count_tokens` should fall back locally.
///
/// Mirrors `countTokensShouldFallBack`: transport / timeout / 408 / 429 / 5xx
/// fall back; client-fault statuses (400/401/404) are replayed.
pub fn count_tokens_should_fallback(err: Option<&ProviderError>, upstream_status: u16) -> bool {
    if upstream_status == 0 {
        return match err {
            None => false,
            Some(ProviderError::NotConfigured(_)) | Some(ProviderError::Unsupported(_)) => false,
            Some(ProviderError::Timeout) | Some(ProviderError::Network(_)) => true,
            Some(ProviderError::RateLimited { .. }) | Some(ProviderError::Upstream { .. }) => true,
            Some(ProviderError::Auth { .. })
            | Some(ProviderError::RequestFailed { .. })
            | Some(ProviderError::InvalidResponse(_)) => false,
        };
    }
    if upstream_status < 400 {
        return err.is_some();
    }
    is_retryable_count_tokens_status(upstream_status)
}

fn is_retryable_count_tokens_status(status: u16) -> bool {
    matches!(status, 408 | 429 | 500..=599)
}

/// Decide whether to call upstream or answer locally before any HTTP I/O.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountTokensPlan {
    /// Answer with the local byte-length estimate.
    LocalEstimate,
    /// Attempt Anthropic `POST /v1/messages/count_tokens` (≤5s).
    Upstream,
}

/// Pre-flight policy for `count_tokens` (routing model / gateway / exclusion / creds).
pub fn plan_count_tokens(
    model: Option<&str>,
    gateway_providers: &HashSet<String>,
    excluded_providers: &HashSet<String>,
    anthropic_credential_reachable: bool,
) -> CountTokensPlan {
    if model.is_some_and(count_tokens_is_routing_model) {
        return CountTokensPlan::LocalEstimate;
    }
    let gateways: Vec<&str> = gateway_providers.iter().map(String::as_str).collect();
    let excluded: Vec<&str> = excluded_providers.iter().map(String::as_str).collect();
    if count_tokens_upstream_ruled_out(gateways, excluded) {
        return CountTokensPlan::LocalEstimate;
    }
    if !anthropic_credential_reachable {
        return CountTokensPlan::LocalEstimate;
    }
    CountTokensPlan::Upstream
}

#[cfg(test)]
mod tests {
    use super::*;
    use router_providers::{PROVIDER_ANTHROPIC_GATEWAY, PROVIDER_OPENAI_GATEWAY};

    #[test]
    fn ruled_out_when_any_gateway_present() {
        assert!(count_tokens_upstream_ruled_out(
            [PROVIDER_ANTHROPIC_GATEWAY],
            [] as [&str; 0]
        ));
        assert!(count_tokens_upstream_ruled_out(
            [PROVIDER_OPENAI_GATEWAY],
            [] as [&str; 0]
        ));
    }

    #[test]
    fn ruled_out_when_anthropic_excluded() {
        assert!(count_tokens_upstream_ruled_out(
            [] as [&str; 0],
            [PROVIDER_ANTHROPIC]
        ));
        assert!(count_tokens_upstream_ruled_out(
            [] as [&str; 0],
            ["Anthropic"]
        ));
    }

    #[test]
    fn other_provider_exclusion_still_allows_upstream() {
        assert!(!count_tokens_upstream_ruled_out(
            [] as [&str; 0],
            ["openai"]
        ));
    }

    #[test]
    fn gateway_collect_filters_non_gateway() {
        let set = gateway_providers_from(["anthropic", PROVIDER_ANTHROPIC_GATEWAY, "openai"]);
        assert_eq!(set.len(), 1);
        assert!(set.contains(PROVIDER_ANTHROPIC_GATEWAY));
    }

    #[test]
    fn local_estimate_divides_by_four() {
        let body = vec![b'x'; 400];
        assert_eq!(local_count_tokens_estimate(&body), 100);
    }

    #[test]
    fn plan_prefers_local_for_routing_model() {
        let empty = HashSet::new();
        assert_eq!(
            plan_count_tokens(Some("weave-auto"), &empty, &empty, true),
            CountTokensPlan::LocalEstimate
        );
    }

    #[test]
    fn routing_model_prefix_variants() {
        assert!(count_tokens_is_routing_model("weave-hmm-custom"));
        assert!(count_tokens_is_routing_model("weave-qwen-custom"));
        assert!(count_tokens_is_routing_model("weave-decision-custom"));
        assert!(count_tokens_is_routing_model("weave-hmm-beta"));
        assert!(!count_tokens_is_routing_model("claude-sonnet-4-6"));
        assert!(!count_tokens_is_routing_model("weave-other"));
    }

    #[test]
    fn plan_prefers_local_for_gateway() {
        let gateways = HashSet::from([PROVIDER_ANTHROPIC_GATEWAY.to_string()]);
        let empty = HashSet::new();
        assert_eq!(
            plan_count_tokens(Some("claude-sonnet-4-6"), &gateways, &empty, true),
            CountTokensPlan::LocalEstimate
        );
    }

    #[test]
    fn plan_upstream_when_reachable() {
        let empty = HashSet::new();
        assert_eq!(
            plan_count_tokens(Some("claude-sonnet-4-6"), &empty, &empty, true),
            CountTokensPlan::Upstream
        );
    }

    #[test]
    fn fallback_on_429_and_5xx_not_on_400() {
        assert!(count_tokens_should_fallback(None, 429));
        assert!(count_tokens_should_fallback(None, 529));
        assert!(!count_tokens_should_fallback(None, 400));
        assert!(!count_tokens_should_fallback(None, 401));
        assert!(!count_tokens_should_fallback(None, 404));
        assert!(count_tokens_should_fallback(
            Some(&ProviderError::Timeout),
            0
        ));
    }

    #[test]
    fn fallback_success_status_with_err_vs_client_fault() {
        // status < 400 with an error → fall back (transport wrote a 2xx then failed).
        assert!(count_tokens_should_fallback(
            Some(&ProviderError::Network("eof".into())),
            200
        ));
        assert!(!count_tokens_should_fallback(None, 200));
        // HTTP 400 must not fall back even when an error is present.
        assert!(!count_tokens_should_fallback(
            Some(&ProviderError::Network("ignored".into())),
            400
        ));
    }
}
