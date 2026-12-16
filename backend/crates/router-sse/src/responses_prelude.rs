//! Responses SSE prelude buffer + stale marker clearing (Solum subset).
//!
//! Mirrors the non-subscription pieces of upstream
//! `prepareResponsesTargetNotice` / `preludeBuffer.OnDiscard`
//! (`weave-os/router@77477db329ac`):
//! - discard uncommitted notices before building a replacement attempt
//! - reset staged Responses notices when a same-model continuation suppresses
//!   the target marker (`target_marker == ""`)
//!
//! Upstream `da61f08503d9`: when the Responses body carries a conversation ref,
//! enable `PreserveNativeConversationCompletion` on the notice stream + writer
//! so completed empty turns are not rejected / retried.
//!
//! Managed subscription-pool defer-eager / account-retry paths are out of scope.

use router_translate::{
    responses_body_has_conversation_ref, responses_bytes_have_conversation_ref, NoticeCapabilities,
    ResponsesNoticeState, ResponsesWriterState,
};
use serde_json::Value;

/// Buffer that holds Responses prelude bytes until the attempt commits.
#[derive(Debug, Default)]
pub struct ResponsesPreludeBuffer {
    prelude_sent: bool,
    committed: bool,
    discarded: bool,
}

impl ResponsesPreludeBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn prelude_sent(&self) -> bool {
        self.prelude_sent
    }

    #[must_use]
    pub fn committed(&self) -> bool {
        self.committed
    }

    #[must_use]
    pub fn discarded(&self) -> bool {
        self.discarded
    }

    /// Mark prelude bytes as flushed to the client.
    pub fn mark_prelude_sent(&mut self) {
        self.prelude_sent = true;
    }

    /// Commit the attempt (prelude is durable for this stream).
    pub fn commit(&mut self) {
        self.committed = true;
        self.prelude_sent = true;
    }

    /// Discard an uncommitted prelude (upstream `Prelude.Discard`).
    ///
    /// Invokes notice + writer resets when the prelude was never sent.
    pub fn discard(
        &mut self,
        notices: &mut ResponsesNoticeState,
        writer: &mut ResponsesWriterState,
    ) {
        self.discarded = true;
        notices.discard_uncommitted(self.prelude_sent);
        if !self.prelude_sent {
            writer.reset_uncommitted();
        }
    }
}

/// Outcome of preparing a Responses target notice for an attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponsesTargetNoticeAction {
    /// Surface / passthrough does not emit Responses notices.
    Skipped,
    /// Empty target marker cleared staged notices (stale marker reset).
    ClearedStaleMarker,
    /// Notice text was staged / delivered into the prelude.
    Prepared,
}

/// Prepare Responses router notices for a target attempt.
///
/// When `target_marker` is empty and this is not a first-routed turn, staged
/// notices are reset if the prelude has not been sent yet — clearing stale
/// Responses markers on same-model continuation (upstream
/// `prepareResponsesTargetNotice`).
pub fn prepare_responses_target_notice(
    is_responses: bool,
    first_routed: bool,
    target_marker: &str,
    notice_text: &str,
    prelude: Option<&mut ResponsesPreludeBuffer>,
    notices: &mut ResponsesNoticeState,
) -> ResponsesTargetNoticeAction {
    if !is_responses {
        return ResponsesTargetNoticeAction::Skipped;
    }

    if target_marker.is_empty() && !first_routed {
        let Some(prelude) = prelude else {
            return ResponsesTargetNoticeAction::Skipped;
        };
        if prelude.prelude_sent() {
            return ResponsesTargetNoticeAction::Skipped;
        }
        // Reset staged Responses router notice (empty RouterNotice prepare).
        let retain = prelude.prelude_sent();
        notices.prepare_reset(retain, "");
        return ResponsesTargetNoticeAction::ClearedStaleMarker;
    }

    let retain = prelude.as_ref().map(|p| p.prelude_sent()).unwrap_or(true);
    notices.prepare_reset(retain, notice_text);
    ResponsesTargetNoticeAction::Prepared
}

/// Apply conversation-ref preserve flags (upstream `wrapResponsesNotice`).
///
/// When the Responses body carries a conversation string or `{id}`, set
/// preserve on both the notice stream and the Responses writer, and return
/// notice capabilities that protocol sinks should honor.
pub fn enable_native_conversation_completion_preserve(
    responses_body: &Value,
    notices: &mut ResponsesNoticeState,
    writer: &mut ResponsesWriterState,
    streaming: bool,
) -> NoticeCapabilities {
    let preserve = responses_body_has_conversation_ref(responses_body);
    if preserve {
        notices.preserve_native_conversation_completion();
        writer.preserve_native_conversation_completion();
    }
    NoticeCapabilities::for_responses_notice(streaming, preserve)
}

/// Byte-slice form of [`enable_native_conversation_completion_preserve`].
pub fn enable_native_conversation_completion_preserve_bytes(
    responses_body: &[u8],
    notices: &mut ResponsesNoticeState,
    writer: &mut ResponsesWriterState,
    streaming: bool,
) -> NoticeCapabilities {
    let preserve = responses_bytes_have_conversation_ref(responses_body);
    if preserve {
        notices.preserve_native_conversation_completion();
        writer.preserve_native_conversation_completion();
    }
    NoticeCapabilities::for_responses_notice(streaming, preserve)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discard_resets_writer_when_prelude_unsent() {
        let mut prelude = ResponsesPreludeBuffer::new();
        let mut notices = ResponsesNoticeState {
            delivery_ready: true,
            last_notice_text: "marker".into(),
            model_shown: true,
            ..ResponsesNoticeState::default()
        };
        let mut writer = ResponsesWriterState {
            native_prelude_created: true,
            attempt_staged: true,
            ..ResponsesWriterState::default()
        };
        prelude.discard(&mut notices, &mut writer);
        assert!(prelude.discarded());
        assert!(notices.last_notice_text.is_empty());
        assert!(!writer.native_prelude_created);
        assert!(!writer.attempt_staged);
    }

    #[test]
    fn discard_keeps_writer_after_prelude_sent() {
        let mut prelude = ResponsesPreludeBuffer::new();
        prelude.mark_prelude_sent();
        let mut notices = ResponsesNoticeState {
            delivery_ready: true,
            last_notice_text: "marker".into(),
            model_shown: true,
            ..ResponsesNoticeState::default()
        };
        let mut writer = ResponsesWriterState {
            native_prelude_created: true,
            ..ResponsesWriterState::default()
        };
        prelude.discard(&mut notices, &mut writer);
        assert_eq!(notices.last_notice_text, "marker");
        assert!(writer.native_prelude_created);
    }

    #[test]
    fn empty_target_marker_clears_stale_unsent_prelude_notices() {
        let mut prelude = ResponsesPreludeBuffer::new();
        let mut notices = ResponsesNoticeState::default();
        notices.prepare_reset(false, "✦ **Weave Router** → opus");
        let action = prepare_responses_target_notice(
            true,
            false,
            "",
            "ignored",
            Some(&mut prelude),
            &mut notices,
        );
        assert_eq!(action, ResponsesTargetNoticeAction::ClearedStaleMarker);
        assert!(notices.last_notice_text.is_empty());
        assert!(!notices.model_shown);
    }

    #[test]
    fn empty_marker_noop_after_prelude_sent() {
        let mut prelude = ResponsesPreludeBuffer::new();
        prelude.mark_prelude_sent();
        let mut notices = ResponsesNoticeState {
            delivery_ready: true,
            last_notice_text: "kept".into(),
            model_shown: true,
            ..ResponsesNoticeState::default()
        };
        let action =
            prepare_responses_target_notice(true, false, "", "", Some(&mut prelude), &mut notices);
        assert_eq!(action, ResponsesTargetNoticeAction::Skipped);
        assert_eq!(notices.last_notice_text, "kept");
    }

    #[test]
    fn non_empty_marker_prepares_notice() {
        let mut prelude = ResponsesPreludeBuffer::new();
        let mut notices = ResponsesNoticeState::default();
        let action = prepare_responses_target_notice(
            true,
            false,
            "claude-opus-4-5",
            "✦ **Weave Router** → claude-opus-4-5",
            Some(&mut prelude),
            &mut notices,
        );
        assert_eq!(action, ResponsesTargetNoticeAction::Prepared);
        assert!(notices.model_shown);
        assert!(notices.last_notice_text.contains("claude-opus-4-5"));
    }

    #[test]
    fn commit_marks_committed_and_prelude_sent() {
        let mut prelude = ResponsesPreludeBuffer::new();
        assert!(!prelude.committed());
        assert!(!prelude.discarded());
        assert!(!prelude.prelude_sent());
        prelude.commit();
        assert!(prelude.committed());
        assert!(prelude.prelude_sent());
        assert!(!prelude.discarded());
    }

    #[test]
    fn discard_flips_discarded_flag_only() {
        let mut prelude = ResponsesPreludeBuffer::new();
        assert!(!prelude.discarded());
        let mut notices = ResponsesNoticeState::default();
        let mut writer = ResponsesWriterState::default();
        prelude.discard(&mut notices, &mut writer);
        assert!(prelude.discarded());
        assert!(!prelude.committed());
    }

    #[test]
    fn conversation_ref_enables_preserve_on_notice_and_writer() {
        use serde_json::json;
        let mut notices = ResponsesNoticeState::default();
        let mut writer = ResponsesWriterState::default();
        let caps = enable_native_conversation_completion_preserve(
            &json!({"model":"gpt-test","conversation":"conv_fixture"}),
            &mut notices,
            &mut writer,
            true,
        );
        assert!(caps.preserve_native_conversation_completion);
        assert!(notices.preserve_native_conversation_completion);
        assert!(writer.preserve_conversation_completion);
    }

    #[test]
    fn null_conversation_does_not_enable_preserve() {
        use serde_json::json;
        let mut notices = ResponsesNoticeState::default();
        let mut writer = ResponsesWriterState::default();
        let caps = enable_native_conversation_completion_preserve(
            &json!({"model":"gpt-test","conversation":null}),
            &mut notices,
            &mut writer,
            false,
        );
        assert!(!caps.preserve_native_conversation_completion);
        assert!(!writer.preserve_conversation_completion);
    }

    #[test]
    fn conversation_object_id_enables_preserve_from_bytes() {
        let mut notices = ResponsesNoticeState::default();
        let mut writer = ResponsesWriterState::default();
        let body = br#"{"input":"hello","conversation":{"id":"conv_fixture"}}"#;
        let caps = enable_native_conversation_completion_preserve_bytes(
            body,
            &mut notices,
            &mut writer,
            false,
        );
        assert!(caps.preserve_native_conversation_completion);
        assert!(writer.preserve_conversation_completion);
    }
}
