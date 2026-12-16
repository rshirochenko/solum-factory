//! Preserve parallel Anthropic tool_result order through call-position pairing.
//!
//! Mirrors upstream `internal/translate/tool_result_order.go`
//! (`weave-os/router@3a23b18d05e8` / #3310): Claude Code often returns parallel
//! tool results in completion order; OpenAI / Gemini pair by call position, so
//! results must be emitted in tool_use order (including repeated ids).

use crate::anthropic::{AnthropicContentBlock, AnthropicMessage, AnthropicMessageContent};

/// One recorded Anthropic `tool_use` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnthropicCall {
    /// 1-based position across the conversation (resets per assistant run window).
    pub position: usize,
    /// Tool name from the `tool_use` block.
    pub name: String,
}

/// Tracks `tool_use` ids so `tool_result` blocks can be paired by call order.
#[derive(Debug, Default, Clone)]
pub struct AnthropicCalls {
    by_id: std::collections::HashMap<String, Vec<AnthropicCall>>,
    count: usize,
    turn_start: usize,
    in_assistant_run: bool,
}

impl AnthropicCalls {
    /// Begin a message; system is ignored; a new assistant run resets the window.
    pub fn begin_message(&mut self, role: &str) {
        if role == "system" {
            return;
        }
        if role == "assistant" && !self.in_assistant_run {
            self.turn_start = self.count + 1;
        }
        self.in_assistant_run = role == "assistant";
    }

    /// Record a `tool_use` block (no-op when id is empty).
    pub fn add(&mut self, id: &str, name: &str) {
        if id.is_empty() {
            return;
        }
        let queue = self.by_id.entry(id.to_string()).or_default();
        if queue
            .first()
            .is_some_and(|first| first.position < self.turn_start)
        {
            queue.clear();
        }
        self.count += 1;
        queue.push(AnthropicCall {
            position: self.count,
            name: name.to_string(),
        });
    }

    /// Record every `tool_use` in an assistant message.
    pub fn add_from_assistant(&mut self, msg: &AnthropicMessage) {
        let AnthropicMessageContent::Blocks(blocks) = &msg.content else {
            return;
        };
        for block in blocks {
            if let AnthropicContentBlock::ToolUse { id, name, .. } = block {
                self.add(id, name);
            }
        }
    }

    /// Consume the next queued call for `id` (FIFO within the current turn window).
    pub fn consume(&mut self, id: &str) -> AnthropicCall {
        let Some(queue) = self.by_id.get_mut(id) else {
            return AnthropicCall {
                position: 0,
                name: String::new(),
            };
        };
        if queue.is_empty() {
            return AnthropicCall {
                position: 0,
                name: String::new(),
            };
        }
        queue.remove(0)
    }

    /// Current call count (used when a result has no matching call).
    #[must_use]
    pub fn count(&self) -> usize {
        self.count
    }

    /// Start of the current assistant-run call window.
    #[must_use]
    pub fn turn_start(&self) -> usize {
        self.turn_start
    }
}

/// Assign call positions to `tool_result` blocks (encounter order, unsorteed).
#[must_use]
pub fn positioned_tool_results<'a>(
    blocks: &'a [AnthropicContentBlock],
    calls: &mut AnthropicCalls,
) -> Vec<(usize, &'a AnthropicContentBlock)> {
    let mut results = Vec::new();
    for block in blocks {
        let AnthropicContentBlock::ToolResult { tool_use_id, .. } = block else {
            continue;
        };
        let mut position = calls.consume(tool_use_id).position;
        if position == 0 || position < calls.turn_start() {
            position = calls.count() + 1;
        }
        results.push((position, block));
    }
    results
}

/// Stable-sort tool_result blocks inside a user content array by call position.
///
/// Returns `None` when there are fewer than two tool_result blocks or they are
/// already in call order. Non-tool blocks keep their relative positions after
/// the ordered tool_result prefix (matching upstream chat-turn emit).
#[must_use]
pub fn reorder_tool_result_blocks(
    blocks: &[AnthropicContentBlock],
    calls: &mut AnthropicCalls,
) -> Option<Vec<AnthropicContentBlock>> {
    let positioned = positioned_tool_results(blocks, calls);
    if positioned.len() < 2 {
        return None;
    }
    let already_sorted = positioned.windows(2).all(|w| w[0].0 <= w[1].0);
    if already_sorted {
        return None;
    }

    let mut ordered = positioned;
    ordered.sort_by_key(|(position, _)| *position);
    let mut out: Vec<AnthropicContentBlock> = ordered
        .into_iter()
        .map(|(_, block)| block.clone())
        .collect();
    for block in blocks {
        if !matches!(block, AnthropicContentBlock::ToolResult { .. }) {
            out.push(block.clone());
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anthropic::ToolResultContent;
    use serde_json::json;

    fn tool_use(id: &str, name: &str) -> AnthropicContentBlock {
        AnthropicContentBlock::ToolUse {
            id: id.into(),
            name: name.into(),
            input: json!({}),
        }
    }

    fn tool_result(id: &str, content: &str) -> AnthropicContentBlock {
        AnthropicContentBlock::ToolResult {
            tool_use_id: id.into(),
            content: Some(ToolResultContent::Text(content.into())),
            is_error: None,
        }
    }

    #[test]
    fn parallel_results_reorder_to_call_order() {
        let mut calls = AnthropicCalls::default();
        calls.begin_message("assistant");
        calls.add("toolu_a", "lookup");
        calls.add("toolu_b", "lookup");
        calls.add("toolu_c", "lookup");
        calls.begin_message("user");
        let blocks = vec![
            tool_result("toolu_c", "3"),
            tool_result("toolu_a", "1"),
            tool_result("toolu_b", "2"),
            AnthropicContentBlock::Text {
                text: "now answer".into(),
            },
        ];
        let reordered = reorder_tool_result_blocks(&blocks, &mut calls).expect("reorder");
        let ids: Vec<&str> = reordered
            .iter()
            .filter_map(|b| match b {
                AnthropicContentBlock::ToolResult { tool_use_id, .. } => Some(tool_use_id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(ids, ["toolu_a", "toolu_b", "toolu_c"]);
        assert!(matches!(
            reordered.last(),
            Some(AnthropicContentBlock::Text { text }) if text == "now answer"
        ));
    }

    #[test]
    fn repeated_ids_consume_in_call_order() {
        let mut calls = AnthropicCalls::default();
        calls.begin_message("assistant");
        for block in [
            tool_use("toolu_a", "lookup"),
            tool_use("toolu_b", "lookup"),
            tool_use("toolu_a", "lookup"),
        ] {
            if let AnthropicContentBlock::ToolUse { id, name, .. } = &block {
                calls.add(id, name);
            }
        }
        calls.begin_message("user");
        let blocks = vec![
            tool_result("toolu_a", "1"),
            tool_result("toolu_b", "2"),
            tool_result("toolu_a", "3"),
        ];
        let mut positioned = positioned_tool_results(&blocks, &mut calls);
        positioned.sort_by_key(|(p, _)| *p);
        let texts: Vec<&str> = positioned
            .iter()
            .filter_map(|(_, b)| match b {
                AnthropicContentBlock::ToolResult {
                    content: Some(ToolResultContent::Text(t)),
                    ..
                } => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["1", "2", "3"]);
        assert_eq!(
            positioned.iter().map(|(p, _)| *p).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
    }
}
