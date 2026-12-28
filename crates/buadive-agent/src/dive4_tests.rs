//! Replay the boundary between recognition and execution with no desktop, network or wall clock.
//! The last event we can observe here is gate approval, not a visible application effect.
use crate::{
    agenda,
    controller::{decide, ControllerDecision},
    gate::{ActionKey, DispatchCheck, ExecutionGate, GateVerdict},
};
use buadive_core::SteerEvent;
use buadive_voice::{IncrementalWordSteerer, SteerDecision};

fn partial(steerer: &mut IncrementalWordSteerer, hypothesis: &str) -> SteerEvent {
    let (decision, signal) = steerer.on_partial_adaptive(hypothesis, false);
    let SteerDecision::EmitPartial {
        full,
        delta,
        word_count,
        ..
    } = decision
    else {
        panic!("expected a steer for {hypothesis:?}, got {decision:?}");
    };
    SteerEvent::voice_partial(full, delta, word_count)
        .in_session(1)
        .in_utterance(1)
        .with_revision(steerer.revision())
        .with_signal(signal)
}

#[test]
fn stable_prefix_reaches_gate_before_final_and_cannot_replay() {
    for (hypothesis, tool, key, value) in [
        (
            "Open YouTube and show",
            "open_url",
            "url",
            "https://www.youtube.com/",
        ),
        ("Scroll down.", "scroll", "direction", "down"),
    ] {
        let mut speech = IncrementalWordSteerer::new(3);
        let event = partial(&mut speech, hypothesis);
        assert!(!event.is_final);
        let ControllerDecision::ExecuteLocal {
            tool: actual, args, ..
        } = decide(&event, None, None)
        else {
            panic!("planner required for {event:?}")
        };
        assert_eq!(actual, tool);
        assert_eq!(args[key], value);
        let mut gate = ExecutionGate::new();
        let revision = gate.next_plan_revision();
        let mut dispatch = |ready| {
            gate.check_and_commit(&DispatchCheck {
                key: ActionKey {
                    run_id: "voice".into(),
                    plan_revision: revision,
                    seq: 1,
                },
                action_cancel_generation: 0,
                current_cancel_generation: 0,
                action_dom_generation: 0,
                provider_ready: ready,
                tool: actual,
                args: &args,
                bound_window: None,
                current_window: None,
                consequential_authorized: false,
            })
        };
        assert_eq!(dispatch(false), GateVerdict::HoldReadinessUnknown);
        assert_eq!(dispatch(true), GateVerdict::Allow);
        assert!(matches!(dispatch(true), GateVerdict::RejectDuplicate(_)));
    }
}

#[test]
fn stop_and_hold_bypass_stride_while_speaking() {
    for word in ["Stop", "Wait"] {
        let mut speech = IncrementalWordSteerer::new(3);
        partial(&mut speech, "Open YouTube and show");
        let (signal, _) = speech.on_partial_adaptive(word, false);
        assert!(matches!(
            (word, signal),
            ("Stop", SteerDecision::Stop { .. }) | ("Wait", SteerDecision::Hold { .. })
        ));
    }
}

#[test]
fn adding_a_clause_keeps_the_valid_prefix() {
    let mut speech = IncrementalWordSteerer::new(3);
    let prefix = partial(&mut speech, "Open YouTube and show");
    let extended = partial(&mut speech, "Open YouTube and show my channels.");
    assert!(extended.revision > prefix.revision);
    assert_eq!(extended.text, "Open YouTube and show my channels.");
    assert!(agenda::route(&prefix, &extended).is_none());
    assert!(!agenda::revises_plan(&prefix, &extended));
}

#[test]
fn unsafe_or_incomplete_prefix_does_not_qualify_for_local_execution() {
    for text in [
        "Don't open YouTube",
        "Open YouTube Music",
        "Send it",
        "Delete it",
        "Go back",
    ] {
        let e = SteerEvent::voice_partial(text, text, text.split_whitespace().count());
        assert!(
            !matches!(
                decide(&e, None, None),
                ControllerDecision::ExecuteLocal { .. }
            ),
            "{text}"
        );
    }
}
