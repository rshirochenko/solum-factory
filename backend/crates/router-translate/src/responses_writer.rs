//! Native Responses stream writer state (Solum subset).
//!
//! Upstream `translate.ResponsesWriter.ResetUncommitted` clears staged native
//! prelude / badge state when a Responses attempt is discarded before commit
//! (e.g. failover retry) so the retried stream can emit `response.created`
//! again. Subscription-pool defer-eager paths are not implemented here.

/// Mutable state for an in-flight native Responses SSE translation.
///
/// This is the Solum stand-in for upstream `ResponsesWriter` fields that must
/// reset on discard; full HTTP buffering lands with streaming Responses.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ResponsesWriterState {
    pub finalized: bool,
    pub http_headers_sent: bool,
    pub status_code: u16,
    pub streaming: bool,
    pub headers_emitted: bool,
    pub badge_prepended: bool,
    pub seq: u64,
    pub output_index_offset: i32,
    pub native_prelude_created: bool,
    pub native_sequence_shift: i64,
    pub native_output_index_shift: i32,
    pub native_synthetic_badge_emitted: bool,
    pub native_badge_target_selected: bool,
    pub native_badge_delta_prepended: bool,
    pub native_badge_item_id: String,
    pub native_badge_output_index: i32,
    pub native_badge_has_output_index: bool,
    pub native_badge_content_index: i32,
    pub native_badge_has_content_index: bool,
    pub native_notice_items: usize,
    /// True after an attempt-scoped notice / badge was staged for this try.
    pub attempt_staged: bool,
}

impl ResponsesWriterState {
    /// Reset uncommitted Responses prelude / badge state (upstream `ResetUncommitted`).
    ///
    /// No-op once the writer has finalized a completed stream.
    pub fn reset_uncommitted(&mut self) {
        if self.finalized {
            return;
        }
        self.http_headers_sent = false;
        self.status_code = 0;
        self.streaming = false;
        self.headers_emitted = false;
        self.badge_prepended = false;
        self.seq = 0;
        self.output_index_offset = 0;
        self.native_prelude_created = false;
        self.native_sequence_shift = 0;
        self.native_output_index_shift = 0;
        self.native_synthetic_badge_emitted = false;
        self.native_badge_target_selected = false;
        self.native_badge_delta_prepended = false;
        self.native_badge_item_id.clear();
        self.native_badge_output_index = 0;
        self.native_badge_has_output_index = false;
        self.native_badge_content_index = 0;
        self.native_badge_has_content_index = false;
        self.native_notice_items = 0;
        self.reset_attempt();
    }

    /// Clear attempt-scoped staging without touching finalized lifecycle.
    pub fn reset_attempt(&mut self) {
        self.attempt_staged = false;
    }
}

/// Staged Responses router-notice delivery state (upstream `requestNoticeStream`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ResponsesNoticeState {
    pub last_notice_text: String,
    pub model_shown: bool,
    pub delivery_ready: bool,
}

impl ResponsesNoticeState {
    /// Discard uncommitted notices when the prelude has not been sent
    /// (upstream `discardUncommitted`).
    pub fn discard_uncommitted(&mut self, prelude_sent: bool) {
        if !self.delivery_ready || prelude_sent {
            return;
        }
        self.last_notice_text.clear();
        self.model_shown = false;
    }

    /// Prepare / reset for a new attempt. Empty notice clears staged selection
    /// (upstream `prepare` with empty `RouterNotice` when target marker is blank).
    pub fn prepare_reset(&mut self, retain_notices: bool, notice_text: &str) {
        if !self.delivery_ready {
            self.delivery_ready = true;
        }
        if !retain_notices {
            self.last_notice_text.clear();
            self.model_shown = false;
        }
        if notice_text.is_empty() {
            return;
        }
        self.last_notice_text = notice_text.to_string();
        self.model_shown = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_uncommitted_clears_native_badge_fields() {
        let mut state = ResponsesWriterState {
            native_prelude_created: true,
            native_synthetic_badge_emitted: true,
            native_badge_target_selected: true,
            native_badge_delta_prepended: true,
            native_badge_item_id: "msg_badge".into(),
            native_badge_output_index: 3,
            native_badge_has_output_index: true,
            native_badge_content_index: 1,
            native_badge_has_content_index: true,
            native_notice_items: 2,
            attempt_staged: true,
            seq: 9,
            ..ResponsesWriterState::default()
        };
        state.reset_uncommitted();
        assert!(!state.native_prelude_created);
        assert!(!state.native_synthetic_badge_emitted);
        assert!(!state.native_badge_target_selected);
        assert!(!state.native_badge_delta_prepended);
        assert!(state.native_badge_item_id.is_empty());
        assert_eq!(state.native_badge_output_index, 0);
        assert!(!state.native_badge_has_output_index);
        assert_eq!(state.native_badge_content_index, 0);
        assert!(!state.native_badge_has_content_index);
        assert_eq!(state.native_notice_items, 0);
        assert!(!state.attempt_staged);
        assert_eq!(state.seq, 0);
    }

    #[test]
    fn reset_uncommitted_noop_when_finalized() {
        let mut state = ResponsesWriterState {
            finalized: true,
            native_prelude_created: true,
            seq: 4,
            ..ResponsesWriterState::default()
        };
        state.reset_uncommitted();
        assert!(state.native_prelude_created);
        assert_eq!(state.seq, 4);
    }

    #[test]
    fn discard_uncommitted_clears_staged_notice_before_prelude() {
        let mut notices = ResponsesNoticeState {
            delivery_ready: true,
            last_notice_text: "✦ **Weave Router** → opus".into(),
            model_shown: true,
        };
        notices.discard_uncommitted(false);
        assert!(notices.last_notice_text.is_empty());
        assert!(!notices.model_shown);

        notices.last_notice_text = "kept".into();
        notices.model_shown = true;
        notices.discard_uncommitted(true);
        assert_eq!(notices.last_notice_text, "kept");
    }

    #[test]
    fn prepare_empty_notice_resets_when_prelude_unsent() {
        let mut notices = ResponsesNoticeState::default();
        notices.prepare_reset(false, "first");
        assert!(notices.model_shown);
        notices.prepare_reset(false, "");
        assert!(notices.last_notice_text.is_empty());
        assert!(!notices.model_shown);
    }
}
