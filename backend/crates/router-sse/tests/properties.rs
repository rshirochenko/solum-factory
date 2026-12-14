//! Property tests for SSE encode/parse invariants.
//!
//! Raise case count with `PROPTEST_CASES` (default 256).

use proptest::prelude::*;
use router_sse::{encode_comment, encode_done, encode_frame, SseParser};

fn ascii_line() -> impl Strategy<Value = String> {
    prop::collection::vec(prop::char::range(' ', '~'), 0..48)
        .prop_map(|chars| chars.into_iter().collect())
}

proptest! {
    /// encode_frame → push recovers event and data for single-line ASCII payloads.
    #[test]
    fn encode_parse_roundtrip(
        event in prop::option::of(ascii_line().prop_filter("no colon/newline", |s| {
            !s.is_empty() && !s.contains(':') && !s.contains('\n') && !s.contains('\r')
        })),
        data in ascii_line().prop_filter("no CR", |s| !s.contains('\r')),
    ) {
        let bytes = encode_frame(event.as_deref(), &data);
        let mut parser = SseParser::new();
        let frames = parser.push(&bytes).expect("valid UTF-8 frame");
        prop_assert_eq!(frames.len(), 1);
        prop_assert_eq!(frames[0].event.as_deref(), event.as_deref());
        prop_assert_eq!(&frames[0].data, &data);
        prop_assert_eq!(parser.pending_len(), 0);
    }

    /// Splitting a well-formed stream across arbitrary chunk boundaries yields the same frames.
    #[test]
    fn chunk_split_equivalence(
        data in ascii_line().prop_filter("no CR", |s| !s.contains('\r')),
        cut in 0usize..64,
    ) {
        let bytes = encode_frame(None, &data);
        let cut = cut.min(bytes.len());
        let mut once = SseParser::new();
        let full = once.push(&bytes).expect("full push");

        let mut split = SseParser::new();
        let mut first = split.push(&bytes[..cut]).expect("first chunk");
        let mut second = split.push(&bytes[cut..]).expect("second chunk");
        first.append(&mut second);
        if let Some(tail) = split.finish().expect("finish") {
            first.push(tail);
        }

        prop_assert_eq!(full, first);
    }

    /// Arbitrary byte chunks never panic; invalid UTF-8 surfaces as Err.
    #[test]
    fn push_never_panics(chunks in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..64), 0..8)) {
        let mut parser = SseParser::new();
        for chunk in &chunks {
            match parser.push(chunk) {
                Ok(_) | Err(_) => {}
            }
        }
        let _ = parser.finish();
        let _ = parser.pending_len();
    }

    /// Comment encode → parse is comment-only with the same body.
    #[test]
    fn comment_roundtrip(comment in ascii_line().prop_filter("no newline", |s| {
        !s.contains('\n') && !s.contains('\r')
    })) {
        let bytes = encode_comment(&comment);
        let mut parser = SseParser::new();
        let frames = parser.push(&bytes).expect("comment frame");
        prop_assert_eq!(frames.len(), 1);
        prop_assert!(frames[0].is_comment_only());
        prop_assert_eq!(&frames[0].comments, &vec![comment]);
    }

    /// Done sentinel always parses as is_done.
    #[test]
    fn done_sentinel_is_done(_unit in Just(())) {
        let mut parser = SseParser::new();
        let frames = parser.push(&encode_done()).expect("done");
        prop_assert_eq!(frames.len(), 1);
        prop_assert!(frames[0].is_done());
    }
}
