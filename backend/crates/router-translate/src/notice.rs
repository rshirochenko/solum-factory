//! Weave Router notice / marker constants shared by translate strip helpers.
//!
//! Mirrors `internal/translate/notice_content.go` + `first_routed_prompt.go`
//! (upstream `c2df470627c6`).

use std::sync::LazyLock;

use regex::Regex;

/// Invisible sentinel prefix for router-owned notices (`U+2063 U+2060 U+2063 U+2060`).
pub const ROUTER_NOTICE_SENTINEL: &str = "\u{2063}\u{2060}\u{2063}\u{2060}";

/// Legacy visible routing marker prefix (without trailing model line).
pub const LEGACY_ROUTING_MARKER_PREFIX: &str = "✦ **Weave Router** → ";

/// Prefix for slow-start notices (`↳ `).
pub const SLOW_START_PREFIX: &str = "↳ ";

/// Prefix for rescue / switched detail lines.
pub const RESCUE_DETAIL_PREFIX: &str = "↳ switched: ";

/// First-routed confirmation line (install onboarding).
pub const FIRST_ROUTED_PROMPT_CONFIRMATION: &str = "✦ You are now being routed by Weave Router.";

/// First-routed end confirmation line.
pub const FIRST_ROUTED_PROMPT_END_CONFIRMATION: &str = "✦ Thank you for installing Weave Router!";

const LEGACY_ROUTING_MARKER_EXPRESSION: &str = r"✦ \*\*Weave Router\*\* → .*?\n\n";

/// Regex matching replayed routing notices (routingMarkerPattern upstream).
pub static ROUTING_MARKER_PATTERN: LazyLock<Regex> = LazyLock::new(routing_marker_pattern);

/// Regex matching feedback footers (feedbackFooterPattern upstream).
pub static FEEDBACK_FOOTER_PATTERN: LazyLock<Regex> = LazyLock::new(feedback_footer_pattern);

fn routing_marker_pattern() -> Regex {
    let sentinel = regex::escape(ROUTER_NOTICE_SENTINEL);
    let trimmed = format!(r"\A(?:{sentinel})?✦ \*\*Weave Router\*\* → [^\n]*\z");
    let first_routed = format!(
        r"\n*{sentinel}(?:{}|{})\n*",
        regex::escape(FIRST_ROUTED_PROMPT_CONFIRMATION),
        regex::escape(FIRST_ROUTED_PROMPT_END_CONFIRMATION),
    );
    let rescue = format!(r"(?:{}[^\n]*\n\n)?", regex::escape(RESCUE_DETAIL_PREFIX));
    // `(?s)` = DOTALL so `.*?` can span newlines (Go `(?s)`).
    // Compile failure is a programmer error in the static pattern above.
    #[allow(clippy::unwrap_used)]
    {
        Regex::new(&format!(
            r"(?s)(?:{sentinel}.*?\n\n|{LEGACY_ROUTING_MARKER_EXPRESSION}|{trimmed}|{first_routed}){rescue}"
        ))
        .unwrap()
    }
}

fn feedback_footer_pattern() -> Regex {
    #[allow(clippy::unwrap_used)]
    {
        Regex::new(r"\n*_Weave Router feedback:_ [^\n]*").unwrap()
    }
}
