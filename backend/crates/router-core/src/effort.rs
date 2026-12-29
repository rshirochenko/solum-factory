//! Reasoning-effort aliases (upstream `internal/router/effort.go`).
//!
//! Canonical levels are `low` < `medium` < `high` < `max` < `xhigh`. Client
//! spellings such as `minimal` / `fast` / `min` collapse to `low` so clamping
//! can pick the lowest offered level instead of treating the alias as unknown.

const EFFORT_LOW: &str = "low";
const EFFORT_MEDIUM: &str = "medium";
const EFFORT_HIGH: &str = "high";
const EFFORT_MAX: &str = "max";
const EFFORT_XHIGH: &str = "xhigh";

/// Map a client effort spelling onto a canonical level.
///
/// Unknown values are returned unchanged (not lowercased), matching upstream
/// `CanonicalizeEffort`.
pub fn canonicalize_effort(level: &str) -> &str {
    match level.trim().to_ascii_lowercase().as_str() {
        "fast" | "low" | "minimal" | "min" => EFFORT_LOW,
        "medium" | "med" => EFFORT_MEDIUM,
        "high" => EFFORT_HIGH,
        "max" => EFFORT_MAX,
        "ultra" | "xhigh" => EFFORT_XHIGH,
        _ => level,
    }
}

/// Rank of a canonical (or alias) effort. Unknown → `None`.
pub fn effort_rank(level: &str) -> Option<u8> {
    match canonicalize_effort(level) {
        EFFORT_LOW => Some(0),
        EFFORT_MEDIUM => Some(1),
        EFFORT_HIGH => Some(2),
        EFFORT_MAX => Some(3),
        EFFORT_XHIGH => Some(4),
        _ => None,
    }
}

/// Return the higher of two efforts after canonicalization.
///
/// If one side is unknown, the other side is canonicalized and returned.
pub fn higher_effort(a: &str, b: &str) -> String {
    let Some(rank_a) = effort_rank(a) else {
        return canonicalize_effort(b).to_string();
    };
    let Some(rank_b) = effort_rank(b) else {
        return canonicalize_effort(a).to_string();
    };
    if rank_b > rank_a {
        canonicalize_effort(b).to_string()
    } else {
        canonicalize_effort(a).to_string()
    }
}

/// True when `level` canonicalizes to a known effort.
pub fn is_valid_effort(level: &str) -> bool {
    effort_rank(level).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonicalize_effort_aliases() {
        let cases = [
            ("low", "low"),
            ("LOW", "low"),
            ("fast", "low"),
            ("minimal", "low"),
            ("min", "low"),
            ("medium", "medium"),
            ("med", "medium"),
            ("MED", "medium"),
            // Mixed-case forms prove the dedicated match arms (not `_ => level`).
            ("high", "high"),
            ("HIGH", "high"),
            ("High", "high"),
            ("max", "max"),
            ("MAX", "max"),
            ("Max", "max"),
            ("xhigh", "xhigh"),
            ("XHIGH", "xhigh"),
            ("ultra", "xhigh"),
            ("ULTRA", "xhigh"),
            ("garbage", "garbage"),
            ("BANANA", "BANANA"),
        ];
        for (input, want) in cases {
            assert_eq!(canonicalize_effort(input), want, "input={input}");
        }
    }

    #[test]
    fn is_valid_effort_accepts_aliases_and_rejects_unknown() {
        for level in [
            "low", "medium", "high", "max", "xhigh", "fast", "minimal", "ultra", "min", "med",
            "HIGH", "MAX", "XHIGH",
        ] {
            assert!(is_valid_effort(level), "{level}");
        }
        assert!(!is_valid_effort("garbage"));
        assert!(!is_valid_effort("BANANA"));
        assert!(!is_valid_effort(""));
    }

    #[test]
    fn higher_effort_picks_rank_and_canonicalizes() {
        assert_eq!(higher_effort("low", "high"), "high");
        assert_eq!(higher_effort("minimal", "medium"), "medium");
        assert_eq!(higher_effort("garbage", "low"), "low");
        assert_eq!(higher_effort("high", "nope"), "high");
        // Keep the higher side when it is already first (kills guard→true).
        assert_eq!(higher_effort("high", "low"), "high");
        assert_eq!(higher_effort("max", "medium"), "max");
        assert_eq!(higher_effort("xhigh", "high"), "xhigh");
        // Unknown first argument yields the canonicalized second side.
        assert_eq!(higher_effort("nope", "HIGH"), "high");
        assert_eq!(higher_effort("nope", "MAX"), "max");
    }
}
