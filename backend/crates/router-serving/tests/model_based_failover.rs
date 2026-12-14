//! Model-based tests for failover transitions (mirrors `factory/specs/tla/failover`).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use proptest::prelude::*;
use proptest::test_runner::Config as ProptestConfig;
use proptest_state_machine::ReferenceStateMachine;
use proptest_state_machine::{prop_state_machine, StateMachineTest};
use router_core::Decision;
use router_serving::{
    AttemptError, AttemptFailure, FailoverError, FailoverExecutor, FailoverPlan, FailoverPolicy,
};
use tokio::runtime::Runtime;

#[derive(Clone, Debug)]
enum Outcome {
    Success,
    Retryable,
    NonRetryable,
    CommittedFail,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Terminal {
    Ok,
    Committed,
    NonRetryable,
    Exhausted,
}

#[derive(Clone, Debug)]
struct FailoverRef {
    max_attempts: usize,
    candidate_count: usize,
    script: Vec<Outcome>,
    terminal: Option<Terminal>,
}

impl FailoverRef {
    fn budget(&self) -> usize {
        self.max_attempts.min(self.candidate_count).max(1)
    }

    /// Returns `Some` only when the script has reached a terminal failover state.
    fn apply_oracle(
        script: &[Outcome],
        max_attempts: usize,
        candidate_count: usize,
    ) -> Option<Terminal> {
        let budget = max_attempts.min(candidate_count).max(1);
        let mut attempts = 0usize;
        for outcome in script.iter().take(budget) {
            attempts += 1;
            match outcome {
                Outcome::Success => return Some(Terminal::Ok),
                Outcome::CommittedFail => return Some(Terminal::Committed),
                Outcome::NonRetryable => return Some(Terminal::NonRetryable),
                Outcome::Retryable => {
                    if attempts >= budget {
                        return Some(Terminal::Exhausted);
                    }
                }
            }
        }
        None
    }
}

impl ReferenceStateMachine for FailoverRef {
    type State = Self;
    type Transition = Outcome;

    fn init_state() -> BoxedStrategy<Self::State> {
        (1usize..4, 2usize..5)
            .prop_map(|(max_attempts, candidate_count)| Self {
                max_attempts,
                candidate_count,
                script: Vec::new(),
                terminal: None,
            })
            .boxed()
    }

    fn transitions(state: &Self::State) -> BoxedStrategy<Self::Transition> {
        if state.terminal.is_some() {
            return Just(Outcome::Success).boxed();
        }
        prop_oneof![
            3 => Just(Outcome::Retryable),
            2 => Just(Outcome::Success),
            1 => Just(Outcome::NonRetryable),
            1 => Just(Outcome::CommittedFail),
        ]
        .boxed()
    }

    fn apply(mut state: Self::State, transition: &Self::Transition) -> Self::State {
        if state.terminal.is_some() {
            return state;
        }
        state.script.push(transition.clone());
        state.terminal =
            Self::apply_oracle(&state.script, state.max_attempts, state.candidate_count);
        state
    }

    fn preconditions(_state: &Self::State, _transition: &Self::Transition) -> bool {
        // Always accept; `apply` no-ops once terminal so fixed-length sequences can finish.
        true
    }
}

struct FailoverMachine;

impl StateMachineTest for FailoverMachine {
    type SystemUnderTest = ();
    type Reference = FailoverRef;

    fn init_test(_ref: &Self::Reference) -> Self::SystemUnderTest {}

    fn apply(
        _state: Self::SystemUnderTest,
        ref_state: &Self::Reference,
        _transition: Outcome,
    ) -> Self::SystemUnderTest {
        let Some(expected) = ref_state.terminal else {
            return;
        };
        let rt = Runtime::new().expect("runtime");
        let got = rt.block_on(run_executor(ref_state));
        assert_eq!(
            got,
            Some(expected),
            "executor terminal diverged from TLA-style oracle; script={:?}",
            ref_state.script
        );
    }

    fn check_invariants(_state: &Self::SystemUnderTest, ref_state: &Self::Reference) {
        let oracle = FailoverRef::apply_oracle(
            &ref_state.script,
            ref_state.max_attempts,
            ref_state.candidate_count,
        );
        assert_eq!(ref_state.terminal, oracle);
        assert!(ref_state.script.len() <= ref_state.budget());
    }
}

async fn run_executor(ref_state: &FailoverRef) -> Option<Terminal> {
    let policy = FailoverPolicy::new(ref_state.max_attempts);
    let exec = FailoverExecutor::new(policy);
    let mut decisions = Vec::new();
    for i in 0..ref_state.candidate_count {
        decisions.push(Decision::new(
            if i == 0 { "anthropic" } else { "openai" },
            format!("model-{i}"),
            "model-based",
        ));
    }
    let primary = decisions.remove(0);
    let plan = FailoverPlan::new(primary).with_fallbacks(decisions);

    let script = Arc::new(ref_state.script.clone());
    let idx = Arc::new(AtomicUsize::new(0));
    let idx_c = idx.clone();
    let script_c = script.clone();

    let result = exec
        .execute(&plan, |_decision, _rescue| {
            let i = idx_c.fetch_add(1, Ordering::SeqCst);
            let outcome = script_c.get(i).cloned().unwrap_or(Outcome::Retryable);
            async move {
                match outcome {
                    Outcome::Success => Ok("ok"),
                    Outcome::Retryable => Err(AttemptFailure::new(AttemptError::from_status(
                        503,
                        "retryable",
                    ))),
                    Outcome::NonRetryable => Err(AttemptFailure::new(AttemptError::from_status(
                        400,
                        "non-retryable",
                    ))),
                    Outcome::CommittedFail => {
                        Err(AttemptFailure::committed(AttemptError::Committed))
                    }
                }
            }
        })
        .await;

    Some(match result {
        Ok(_) => Terminal::Ok,
        Err(FailoverError::Committed { .. }) => Terminal::Committed,
        Err(FailoverError::NonRetryable { .. }) => Terminal::NonRetryable,
        Err(FailoverError::Exhausted { .. }) => Terminal::Exhausted,
        Err(FailoverError::EmptyPlan) => panic!("empty plan"),
    })
}

prop_state_machine! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn failover_state_machine(sequential 1..12 => FailoverMachine);
}
