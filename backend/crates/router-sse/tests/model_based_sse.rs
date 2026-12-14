//! Model-based tests for SSE lifecycle transitions (mirrors `factory/specs/tla/sse_lifecycle`).

use bytes::Bytes;
use proptest::prelude::*;
use proptest::test_runner::Config as ProptestConfig;
use proptest_state_machine::ReferenceStateMachine;
use proptest_state_machine::{prop_state_machine, StateMachineTest};
use router_sse::{encode_frame, PassthroughForwarder};

#[derive(Clone, Debug)]
enum SseTransition {
    ObserveFrame,
    FinishEof,
    Disconnect,
    Idle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SseRef {
    ended: bool,
    framed: bool,
    records: u64,
    end_reason: Option<&'static str>,
}

impl ReferenceStateMachine for SseRef {
    type State = Self;
    type Transition = SseTransition;

    fn init_state() -> BoxedStrategy<Self::State> {
        Just(Self {
            ended: false,
            framed: false,
            records: 0,
            end_reason: None,
        })
        .boxed()
    }

    fn transitions(state: &Self::State) -> BoxedStrategy<Self::Transition> {
        if state.ended {
            return Just(SseTransition::Disconnect).boxed();
        }
        prop_oneof![
            3 => Just(SseTransition::ObserveFrame),
            1 => Just(SseTransition::FinishEof),
            1 => Just(SseTransition::Disconnect),
            1 => Just(SseTransition::Idle),
        ]
        .boxed()
    }

    fn apply(mut state: Self::State, transition: &Self::Transition) -> Self::State {
        if state.ended {
            return state;
        }
        match transition {
            SseTransition::ObserveFrame => {
                state.framed = true;
            }
            SseTransition::FinishEof => {
                state.ended = true;
                state.end_reason = Some("eof");
                // PersistTelemetry=TRUE on clean EOF.
                state.records = 1;
            }
            SseTransition::Disconnect => {
                state.ended = true;
                state.end_reason = Some("disconnect");
                state.records = u64::from(state.framed);
            }
            SseTransition::Idle => {
                state.ended = true;
                state.end_reason = Some("idle");
                state.records = u64::from(state.framed);
            }
        }
        state
    }

    fn preconditions(_state: &Self::State, _transition: &Self::Transition) -> bool {
        true
    }
}

struct SseMachine;

impl StateMachineTest for SseMachine {
    type SystemUnderTest = PassthroughForwarder;
    type Reference = SseRef;

    fn init_test(_ref: &Self::Reference) -> Self::SystemUnderTest {
        PassthroughForwarder::new()
    }

    fn apply(
        mut state: Self::SystemUnderTest,
        _ref_state: &Self::Reference,
        transition: SseTransition,
    ) -> Self::SystemUnderTest {
        if state.ended() {
            return state;
        }
        match transition {
            SseTransition::ObserveFrame => {
                let chunk = encode_frame(Some("message"), r#"{"delta":"x"}"#);
                state.observe(chunk).expect("observe");
            }
            SseTransition::FinishEof => {
                // Clean EOF finalize (PersistTelemetry=TRUE even when unframed).
                let _ = state.finish();
            }
            SseTransition::Disconnect => {
                state.note_disconnect();
            }
            SseTransition::Idle => {
                state.note_idle();
            }
        }
        state
    }

    fn check_invariants(state: &Self::SystemUnderTest, ref_state: &Self::Reference) {
        assert_eq!(state.ended(), ref_state.ended, "ended");
        assert_eq!(state.telemetry().framed, ref_state.framed, "framed");
        assert_eq!(state.records(), ref_state.records, "records");
        if ref_state.ended {
            assert_eq!(
                state.should_persist(),
                ref_state.records >= 1,
                "should_persist vs records"
            );
            // end_reason is modeled in the reference (TLA endReason); SUT exposes it
            // only via records/ended/framed (MustPersistFramed).
            assert!(ref_state.end_reason.is_some());
        }
    }
}

prop_state_machine! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn sse_lifecycle_state_machine(sequential 1..16 => SseMachine);
}

#[test]
fn sse_empty_bytes_are_ignored_by_observe() {
    let mut fwd = PassthroughForwarder::new();
    let out = fwd.observe(Bytes::new()).expect("empty observe");
    assert!(out.is_empty());
    assert!(!fwd.telemetry().framed);
    assert!(!fwd.ended());
}
