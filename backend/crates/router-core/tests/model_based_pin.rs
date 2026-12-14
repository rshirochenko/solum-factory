//! Model-based tests for session-pin transitions (mirrors `factory/specs/tla/session_pin`).

use chrono::{Duration, Utc};
use proptest::prelude::*;
use proptest::test_runner::Config as ProptestConfig;
use proptest_state_machine::ReferenceStateMachine;
use proptest_state_machine::{prop_state_machine, StateMachineTest};
use router_core::{
    MemorySessionPinStore, NewSessionPin, SessionPin, SessionPinStore, DEFAULT_PIN_TTL,
    SESSION_KEY_LEN,
};
use tokio::runtime::Runtime;
use uuid::Uuid;

#[derive(Clone, Debug)]
enum PinTransition {
    Create,
    Touch,
    Expire,
    Delete,
    UpsertAbsentOrExpired,
    StaleCas,
}

#[derive(Clone, Debug)]
struct PinRef {
    present: bool,
    turn_count: i32,
    fresh: bool,
    first_pinned_generation: u64,
}

impl ReferenceStateMachine for PinRef {
    type State = Self;
    type Transition = PinTransition;

    fn init_state() -> BoxedStrategy<Self::State> {
        Just(Self {
            present: false,
            turn_count: 0,
            fresh: false,
            first_pinned_generation: 0,
        })
        .boxed()
    }

    fn transitions(_state: &Self::State) -> BoxedStrategy<Self::Transition> {
        prop_oneof![
            2 => Just(PinTransition::Create),
            3 => Just(PinTransition::Touch),
            1 => Just(PinTransition::Expire),
            1 => Just(PinTransition::Delete),
            1 => Just(PinTransition::UpsertAbsentOrExpired),
            1 => Just(PinTransition::StaleCas),
        ]
        .boxed()
    }

    fn apply(mut state: Self::State, transition: &Self::Transition) -> Self::State {
        match transition {
            PinTransition::Create => {
                if !state.present || !state.fresh {
                    state.present = true;
                    state.turn_count = 1;
                    state.fresh = true;
                    state.first_pinned_generation = state.first_pinned_generation.saturating_add(1);
                }
            }
            PinTransition::Touch => {
                if state.present && state.fresh {
                    state.turn_count = state.turn_count.saturating_add(1);
                    state.fresh = true;
                }
            }
            PinTransition::Expire => {
                if state.present {
                    state.fresh = false;
                }
            }
            PinTransition::Delete => {
                state.present = false;
                state.turn_count = 0;
                state.fresh = false;
            }
            PinTransition::UpsertAbsentOrExpired => {
                if !state.present || !state.fresh {
                    state.present = true;
                    state.turn_count = 1;
                    state.fresh = true;
                    state.first_pinned_generation = state.first_pinned_generation.saturating_add(1);
                }
            }
            PinTransition::StaleCas => {
                // No reference mutation: stale CAS must be a no-op.
            }
        }
        state
    }
}

struct PinMachine;

struct PinSut {
    store: MemorySessionPinStore,
    session_key: [u8; SESSION_KEY_LEN],
    installation_id: Uuid,
    /// Wall-clock offset seconds from a fixed epoch used by the test.
    now_offset_secs: i64,
    first_pinned_at: Option<chrono::DateTime<Utc>>,
}

impl PinSut {
    fn now(&self) -> chrono::DateTime<Utc> {
        Utc::now() + Duration::seconds(self.now_offset_secs)
    }

    fn sample(&self, now: chrono::DateTime<Utc>) -> SessionPin {
        SessionPin::new(NewSessionPin {
            session_key: self.session_key,
            installation_id: self.installation_id,
            provider: "anthropic".into(),
            model: "claude-haiku-4-5".into(),
            reason: "model-based".into(),
            strategy: "stub".into(),
            now,
            ttl: DEFAULT_PIN_TTL,
        })
    }
}

impl StateMachineTest for PinMachine {
    type SystemUnderTest = PinSut;
    type Reference = PinRef;

    fn init_test(_ref: &Self::Reference) -> Self::SystemUnderTest {
        PinSut {
            store: MemorySessionPinStore::new(),
            session_key: [7u8; SESSION_KEY_LEN],
            installation_id: Uuid::from_u128(65),
            now_offset_secs: 0,
            first_pinned_at: None,
        }
    }

    fn apply(
        mut state: Self::SystemUnderTest,
        _ref_state: &Self::Reference,
        transition: PinTransition,
    ) -> Self::SystemUnderTest {
        let rt = Runtime::new().expect("runtime");
        rt.block_on(async {
            let now = state.now();
            match transition {
                PinTransition::Create => {
                    let pin = state.sample(now);
                    let wrote = state
                        .store
                        .upsert_absent_or_expired(pin.clone(), now)
                        .await
                        .expect("create");
                    if wrote {
                        state.first_pinned_at = Some(pin.first_pinned_at);
                    }
                }
                PinTransition::Touch => {
                    if let Some(mut pin) = state
                        .store
                        .get(&state.session_key, SessionPin::DEFAULT_ROLE)
                        .await
                        .expect("get")
                    {
                        if pin.is_fresh(now) {
                            let expected = pin.turn_count;
                            pin.touch(now, DEFAULT_PIN_TTL);
                            let _ = state
                                .store
                                .compare_and_swap(pin.clone(), expected)
                                .await
                                .expect("cas");
                            state.first_pinned_at = Some(pin.first_pinned_at);
                        }
                    }
                }
                PinTransition::Expire => {
                    // Advance clock beyond TTL so is_fresh becomes false.
                    state.now_offset_secs += DEFAULT_PIN_TTL.num_seconds() + 5;
                }
                PinTransition::Delete => {
                    state
                        .store
                        .delete(&state.session_key, SessionPin::DEFAULT_ROLE)
                        .await
                        .expect("delete");
                    state.first_pinned_at = None;
                }
                PinTransition::UpsertAbsentOrExpired => {
                    let pin = state.sample(now);
                    let wrote = state
                        .store
                        .upsert_absent_or_expired(pin.clone(), now)
                        .await
                        .expect("upsert absent/expired");
                    if wrote {
                        state.first_pinned_at = Some(pin.first_pinned_at);
                    }
                }
                PinTransition::StaleCas => {
                    if let Some(mut pin) = state
                        .store
                        .get(&state.session_key, SessionPin::DEFAULT_ROLE)
                        .await
                        .expect("get")
                    {
                        let stale_expected = pin.turn_count.saturating_sub(1);
                        pin.touch(now, DEFAULT_PIN_TTL);
                        let ok = state
                            .store
                            .compare_and_swap(pin, stale_expected)
                            .await
                            .expect("stale cas");
                        assert!(!ok, "stale CAS must not overwrite");
                    }
                }
            }
        });
        state
    }

    fn check_invariants(state: &Self::SystemUnderTest, ref_state: &Self::Reference) {
        let rt = Runtime::new().expect("runtime");
        rt.block_on(async {
            let now = state.now();
            let got = state
                .store
                .get(&state.session_key, SessionPin::DEFAULT_ROLE)
                .await
                .expect("get");
            match (ref_state.present, got) {
                (false, None) => {}
                (true, Some(pin)) => {
                    assert_eq!(pin.turn_count, ref_state.turn_count);
                    assert_eq!(pin.is_fresh(now), ref_state.fresh);
                    if let Some(first) = state.first_pinned_at {
                        assert_eq!(pin.first_pinned_at, first);
                    }
                }
                (present, got) => panic!("pin presence mismatch: ref={present} sut={got:?}"),
            }
        });
    }
}

prop_state_machine! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn session_pin_state_machine(sequential 1..20 => PinMachine);
}
