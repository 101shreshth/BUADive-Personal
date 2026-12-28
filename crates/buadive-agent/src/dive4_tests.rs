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

// Remove each ignore as its implementation lands. Run explicitly against V3 to reproduce the misses.
#[test]
fn same_length_correction_emits_a_new_revision_before_silence() {
    let mut speech = IncrementalWordSteerer::new(3);
    let old = partial(&mut speech, "Go to X.");
    let new = partial(&mut speech, "Go to Excalidraw.");
    assert_eq!(new.text, "Go to Excalidraw.");
    assert!(new.revision > old.revision);
}

#[test]
fn replacing_a_target_invalidates_the_pending_plan() {
    let mut speech = IncrementalWordSteerer::new(3);
    let old = partial(&mut speech, "Go to X.");
    let corrected = SteerEvent::voice_final("Go to Excalidraw.", 3)
        .in_session(1)
        .in_utterance(1)
        .with_revision(old.revision + 1);
    assert!(agenda::revises_plan(&old, &corrected));
}

#[test]
fn d41_unchanged_final_shortened_hypothesis_target_suffix_and_late_token_fence() {
    // 1. Unchanged final allocates strictly higher revision without revising plan!
    let mut speech = IncrementalWordSteerer::new(3);
    let p1 = partial(&mut speech, "Open YouTube now.");
    let fin = speech
        .finalize_utterance(&p1.text)
        .expect("unchanged final still emits UtteranceEnd");
    assert!(!fin.text_changed);
    assert!(fin.revision > p1.revision);
    let end_ev = SteerEvent::utterance_end(fin.full, fin.word_count, fin.revision)
        .in_session(1)
        .in_utterance(1);
    assert!(!agenda::revises_plan(&p1, &end_ev));
    assert!(agenda::route(&p1, &end_ev).is_none());

    // 2. Shortened hypothesis invalidates pending plan immediately!
    let mut s2 = IncrementalWordSteerer::new(3);
    let long_p = partial(&mut s2, "Open YouTube and go to studio.");
    let short_p = partial(&mut s2, "Open Excalidraw.");
    assert!(short_p.revision > long_p.revision);
    assert!(agenda::revises_plan(&long_p, &short_p));

    // 3. Target-changing suffix ("Open YouTube" -> "Open YouTube Studio") invalidates plan,
    //    whereas additive clause ("Open YouTube and show" -> "...my channels.") preserves it!
    let yt_base = SteerEvent::voice_partial("Open YouTube", "Open YouTube", 2)
        .in_session(1)
        .in_utterance(5)
        .with_revision(1);
    let yt_studio = SteerEvent::voice_final("Open YouTube Studio", 3)
        .in_session(1)
        .in_utterance(5)
        .with_revision(2);
    assert!(agenda::revises_plan(&yt_base, &yt_studio));

    // 4. Out-of-order old revision is rejected as stale and cannot revive invalidated work!
    assert!(agenda::is_stale_revision(&yt_studio, &yt_base));
    assert!(!agenda::revises_plan(&yt_studio, &yt_base));

    // 5. Late provider token from superseded intent_generation is fenced at the ExecutionGate!
    let hub = buadive_core::SteeringHub::new();
    let old_gen = hub.intent_generation();
    let new_gen = hub.bump_intent_generation();
    let mut gate = ExecutionGate::new();
    assert_eq!(
        gate.check_intent_generation(old_gen, new_gen),
        GateVerdict::RejectStaleIntentGeneration {
            expected: new_gen,
            got: old_gen,
        }
    );
    assert_eq!(gate.check_intent_generation(new_gen, new_gen), GateVerdict::Allow);
}

#[test]
fn acknowledgement_does_not_interrupt_a_drawing() {
    let drawing = SteerEvent::voice_final("Draw a house.", 3)
        .in_session(1)
        .in_utterance(1);
    let thanks = SteerEvent::voice_final("Thank you.", 2)
        .in_session(1)
        .in_utterance(2);
    let change = agenda::route(&drawing, &thanks);
    assert!(
        change.is_none(),
        "acknowledgment stole the active task: {change:?}"
    );
    assert!(agenda::is_standalone_acknowledgment("Thank you."));
    // Dictated courtesy phrases inside a draft command are preserved!
    assert!(!agenda::is_standalone_acknowledgment("Draft a reply saying thank you."));
}

#[test]
fn d42_profile_repeat_deduplicates_scroll_repeat_runs_twice_and_tab_switch_invalidates_edit() {
    use crate::task_record::{DraftKind, SendAuthVerdict, TaskRecord};

    // 1. Four repeated "my profile" requests while link is pending stay on ONE task & ONE navigation!
    let p1 = SteerEvent::voice_final("Open my profile.", 3).in_session(2).in_utterance(1);
    for (uid, phrase) in [
        (2, "My profile."),
        (3, "Click my profile."),
        (4, "Go to my profile."),
    ] {
        let rep = SteerEvent::voice_final(phrase, phrase.split_whitespace().count())
            .in_session(2)
            .in_utterance(uid);
        assert!(
            agenda::route(&p1, &rep).is_none(),
            "repeated profile request should refine in place, not stack detour: {phrase}"
        );
    }
    let mut rec = TaskRecord::from_utterance(&p1);
    assert_eq!(rec.begin_scoped_intent("navigate", "profile"), Some(1));
    // Still pending -> repeated calls deduplicate to None (single navigation!)
    assert_eq!(rec.begin_scoped_intent("navigate", "profile"), None);
    assert_eq!(rec.begin_scoped_intent("navigate", "profile"), None);

    // 2. Repeating "scroll down" AFTER a completed scroll schedules a 2nd independent scroll!
    let occ1 = rec.begin_scoped_intent("scroll", "recent_list").unwrap();
    assert_eq!(occ1, 1);
    rec.complete_scoped_intent("scroll", "recent_list", occ1);
    let occ2 = rec.begin_scoped_intent("scroll", "recent_list").unwrap();
    assert_eq!(occ2, 2);

    // 3. Dictating "Thank you." into an open pending reply slot fills the draft verbatim!
    let reply_open = SteerEvent::voice_final("Comment", 1).in_session(3).in_utterance(1);
    let mut draft_rec = TaskRecord::from_utterance(&reply_open);
    let thanks_body = SteerEvent::voice_final("Thank you.", 2).in_session(3).in_utterance(2);
    assert!(draft_rec.try_fill_pending_draft(&thanks_body));
    assert_eq!(draft_rec.draft.as_ref().unwrap().text.as_deref(), Some("Thank you."));

    // 4. Changing browser tabs in the SAME window (identical HWND!) invalidates edit/send binding!
    draft_rec.bind_target_context(
        777,
        "Dia.exe",
        "LinkedIn Feed",
        "Ali",
        Some("https://www.linkedin.com/feed/".into()),
        Some("reply_editor_3".into()),
    );
    draft_rec.set_draft(DraftKind::Comment, "Thank you.", Some("reply_editor_3".into()));
    let still_valid = draft_rec.observe_live_context(
        777, // SAME browser HWND!
        Some("Ali"),
        Some("https://github.com/AliSharjeell"),
        Some("GitHub"),
        None,
    );
    assert!(!still_valid, "tab/site change within same HWND must invalidate binding");
    assert!(matches!(
        draft_rec.authorize_standalone_send(777, Some("Ali")),
        SendAuthVerdict::TargetInvalidated { .. }
    ));

    // 5. Destructive delete goals are flagged so they are never silently resurrected after a detour!
    assert!(agenda::is_destructive_goal("Delete the draft"));
    assert!(agenda::is_destructive_goal("Remove this message"));
    assert!(!agenda::is_destructive_goal("Draw a house"));
}

#[test]
#[ignore = "D4.3: a longer inset sidebar can beat a focused popup"]
fn scroll_lands_in_focused_popup_despite_dense_sidebar() {
    use buadive_uia::{Rect, UiNode, UiSnapshot};
    let mut snap = UiSnapshot::default();
    snap.window.rect = Rect {
        left: 0,
        top: 0,
        right: 3072,
        bottom: 1920,
    };
    // Same role on both sides, no ScrollPattern or Menu layer. Mirror to rule out x-based fixes.
    for (sidebar, popup) in [(408, 2540), (2540, 408)] {
        snap.nodes.clear();
        for (left, count) in [(sidebar, 12), (popup, 6)] {
            for i in 0..count {
                let top = 260 + 72 * i;
                snap.nodes.push(UiNode {
                    id: format!("e{}", snap.nodes.len() + 1),
                    role: "item".into(),
                    name: format!("Row {i}"),
                    is_enabled: true,
                    has_focus: left == popup && i == 2,
                    rect: Rect {
                        left,
                        top,
                        right: left + 320,
                        bottom: top + 64,
                    },
                    ..Default::default()
                });
            }
        }
        let ((x, y), _) =
            crate::executor::resolve_scroll_target_point(&snap, None, None, None).unwrap();
        assert!(
            (popup..popup + 320).contains(&x) && (260..684).contains(&y),
            "scroll at ({x}, {y}) missed focused list starting at {popup}"
        );
    }
}
