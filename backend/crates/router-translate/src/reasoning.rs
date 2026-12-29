//! Reasoning-intent parsing and effort clamping (upstream `reasoning.go`).
//!
//! `nearest_reasoning_level` canonicalizes the wanted effort (`minimal` → `low`)
//! before rank lookup so a target that does not offer `minimal` clamps **down**
//! to its lowest offered level. Unknown words still clamp up to the top level.

use router_core::{canonicalize_effort, effort_rank, ModelSpec};
use serde_json::Value;

/// Why a reasoning intent cannot be represented on the target model.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ReasoningIncompatible(pub String);

/// Kind of client/router reasoning intent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReasoningIntentKind {
    /// No reasoning fields were present.
    #[default]
    Unspecified,
    /// Explicitly disabled (`none` / `disabled` / budget 0).
    Disabled,
    /// Adaptive / auto.
    Auto,
    /// Named effort level.
    Level,
    /// Explicit thinking-token budget.
    Budget,
}

/// Parsed reasoning intent from a request body.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReasoningIntent {
    /// Intent kind.
    pub kind: ReasoningIntentKind,
    /// Effort level when [`ReasoningIntentKind::Level`].
    pub level: String,
    /// Token budget when [`ReasoningIntentKind::Budget`].
    pub budget_tokens: i64,
    /// Source field path (e.g. `openai.reasoning_effort`).
    pub source: String,
    /// True when the client (or router override) set the intent.
    pub explicit: bool,
    /// Notes recorded while clamping / rewriting.
    pub normalization_notes: Vec<String>,
}

/// Parse OpenAI-style `reasoning_effort` / `reasoning.effort` from a JSON body.
pub fn parse_reasoning_intent(body: &[u8]) -> ReasoningIntent {
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return ReasoningIntent::default();
    };
    if let Some(effort) = value.get("reasoning_effort").and_then(Value::as_str) {
        let intent = parse_reasoning_effort(effort, "openai.reasoning_effort");
        if intent.kind != ReasoningIntentKind::Unspecified {
            return intent;
        }
    }
    if let Some(effort) = value
        .get("reasoning")
        .and_then(|r| r.get("effort"))
        .and_then(Value::as_str)
    {
        let intent = parse_reasoning_effort(effort, "openai.responses.reasoning.effort");
        if intent.kind != ReasoningIntentKind::Unspecified {
            return intent;
        }
    }
    ReasoningIntent::default()
}

/// Map a raw effort string onto a [`ReasoningIntent`].
pub fn parse_reasoning_effort(effort: &str, source: &str) -> ReasoningIntent {
    let effort = effort.to_ascii_lowercase();
    match effort.as_str() {
        "" | "none" | "disabled" => ReasoningIntent {
            kind: ReasoningIntentKind::Disabled,
            source: source.to_string(),
            explicit: true,
            ..ReasoningIntent::default()
        },
        "auto" | "adaptive" => ReasoningIntent {
            kind: ReasoningIntentKind::Auto,
            source: source.to_string(),
            explicit: true,
            ..ReasoningIntent::default()
        },
        _ => ReasoningIntent {
            kind: ReasoningIntentKind::Level,
            level: effort,
            source: source.to_string(),
            explicit: true,
            ..ReasoningIntent::default()
        },
    }
}

/// Clamp / rewrite `intent` so it is representable on `spec`.
///
/// `forced_level` replaces the client intent when non-empty (router override).
pub fn apply_reasoning_intent(
    mut intent: ReasoningIntent,
    spec: &ModelSpec,
    forced_level: &str,
) -> Result<ReasoningIntent, ReasoningIncompatible> {
    if !forced_level.is_empty() {
        intent = ReasoningIntent {
            kind: ReasoningIntentKind::Level,
            level: forced_level.to_ascii_lowercase(),
            source: "router.force_reasoning_effort".into(),
            explicit: true,
            normalization_notes: {
                let mut notes = intent.normalization_notes;
                notes.push("router override replaced client/default reasoning intent".into());
                notes
            },
            ..ReasoningIntent::default()
        };
    }
    if intent.kind == ReasoningIntentKind::Unspecified {
        return Ok(intent);
    }
    let caps = spec.reasoning();
    if caps.levels.is_empty() {
        return Err(ReasoningIncompatible(
            "reasoning intent is not representable: target model has no reasoning support".into(),
        ));
    }
    match intent.kind {
        ReasoningIntentKind::Disabled => {
            if caps.always_on {
                intent.kind = ReasoningIntentKind::Level;
                intent.level = caps.levels[0].to_string();
                intent
                    .normalization_notes
                    .push("disabled maps to the model's lowest always-on level".into());
            }
            Ok(intent)
        }
        ReasoningIntentKind::Auto => Ok(intent),
        ReasoningIntentKind::Budget => {
            if !caps.supports_budget {
                return Err(ReasoningIncompatible(
                    "reasoning intent is not representable: target model does not support reasoning budgets"
                        .into(),
                ));
            }
            Ok(intent)
        }
        ReasoningIntentKind::Level => {
            if intent.level.is_empty() {
                return Err(ReasoningIncompatible(
                    "reasoning intent is not representable: missing reasoning level".into(),
                ));
            }
            if caps
                .levels
                .iter()
                .any(|candidate| *candidate == intent.level)
            {
                return Ok(intent);
            }
            let clamped = nearest_reasoning_level(&caps.levels, &intent.level);
            intent
                .normalization_notes
                .push(format!("unsupported reasoning level clamped to {clamped}"));
            intent.level = clamped;
            Ok(intent)
        }
        ReasoningIntentKind::Unspecified => Ok(intent),
    }
}

/// Pick the offered level closest to `wanted` after canonicalizing aliases.
///
/// Unknown efforts return the last (highest) offered level.
pub fn nearest_reasoning_level(levels: &[&str], wanted: &str) -> String {
    let Some(wanted_rank) = effort_rank(canonicalize_effort(wanted)) else {
        return levels.last().copied().unwrap_or("").to_string();
    };
    let mut best = levels.first().copied().unwrap_or("");
    let mut best_distance = i32::MAX;
    for candidate in levels {
        let Some(rank) = level_rank(candidate) else {
            continue;
        };
        let distance = (i32::from(rank) - i32::from(wanted_rank)).abs();
        if distance < best_distance {
            best = candidate;
            best_distance = distance;
        }
    }
    best.to_string()
}

fn level_rank(level: &str) -> Option<u8> {
    match level {
        "low" => Some(0),
        "medium" => Some(1),
        "high" => Some(2),
        "max" => Some(3),
        "xhigh" => Some(4),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use router_core::lookup_model_spec;

    /// Solum-native equivalent of upstream
    /// `TestPrepare_MinimalReasoningEffortClampsToLowestOfferedLevel`.
    #[test]
    fn minimal_reasoning_effort_clamps_to_lowest_offered_level() {
        let cases = [
            ("gpt-6-sol clamps to low", "gpt-6-sol", "minimal", "low"),
            ("gpt-5.5 clamps to low", "gpt-5.5", "minimal", "low"),
            (
                "gpt-5.4-pro clamps to medium",
                "gpt-5.4-pro",
                "minimal",
                "medium",
            ),
            (
                "gemini clamps to low",
                "gemini-3.1-pro-preview",
                "minimal",
                "low",
            ),
            ("unknown effort keeps highest", "gpt-5.5", "banana", "high"),
        ];
        for (name, target, effort, want) in cases {
            let body = format!(
                r#"{{"reasoning_effort":"{effort}","messages":[{{"role":"user","content":"hi"}}],"tools":[{{"type":"function","function":{{"name":"read","parameters":{{"type":"object"}}}}}}]}}"#
            );
            let intent = parse_reasoning_intent(body.as_bytes());
            let spec = lookup_model_spec(target);
            let applied = apply_reasoning_intent(intent, &spec, "").expect(name);
            assert_eq!(applied.kind, ReasoningIntentKind::Level, "{name}");
            assert_eq!(applied.level, want, "{name}");
        }
    }

    #[test]
    fn nearest_canonicalizes_minimal_before_rank_lookup() {
        assert_eq!(
            nearest_reasoning_level(&["low", "medium", "high"], "minimal"),
            "low"
        );
        assert_eq!(
            nearest_reasoning_level(&["medium", "high", "xhigh"], "minimal"),
            "medium"
        );
        assert_eq!(
            nearest_reasoning_level(&["low", "medium", "high"], "banana"),
            "high"
        );
    }
}
