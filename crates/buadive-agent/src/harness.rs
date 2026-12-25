use crate::executor::ToolExecutor;
use crate::prompt::SYSTEM_PROMPT;
use anyhow::Result;
use buadive_core::{
    AppConfig, RunTrace, SteerEvent, SteerSource, SteeringHub, TraceEvent, TraceEventKind,
    TraceStore,
};
use buadive_providers::{
    extract_decision, AgentDecision, ChatImage, ProviderEngine, TurnDelta, TurnRequest,
};
use buadive_uia::UiSnapshot;
use parking_lot::RwLock;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Default)]
pub struct LiveStatus {
    pub running: bool,
    pub step: usize,
    pub goal: String,
    pub status_text: String,
    pub last_run_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AgentRunOutcome {
    pub run_id: String,
    pub latest_input: SteerEvent,
    pub success: bool,
    pub summary: String,
    pub steps_taken: usize,
    pub total_ms: u64,
}

#[derive(Clone)]
pub struct AgentHarness {
    pub providers: ProviderEngine,
    pub executor: ToolExecutor,
    pub traces: TraceStore,
    pub hub: SteeringHub,
    pub live_status: Arc<RwLock<LiveStatus>>,
    pub dom_watch_flag: Option<Arc<std::sync::atomic::AtomicBool>>,
}

impl AgentHarness {
    pub fn new(
        providers: ProviderEngine,
        executor: ToolExecutor,
        traces: TraceStore,
        hub: SteeringHub,
    ) -> Self {
        Self {
            providers,
            executor,
            traces,
            hub,
            live_status: Arc::new(RwLock::new(LiveStatus::default())),
            dom_watch_flag: None,
        }
    }

    pub fn with_dom_watch_flag(mut self, flag: Arc<std::sync::atomic::AtomicBool>) -> Self {
        self.dom_watch_flag = Some(flag);
        self
    }

    pub fn status(&self) -> LiveStatus {
        self.live_status.read().clone()
    }

    pub fn set_status_text(&self, text: impl Into<String>) {
        self.live_status.write().status_text = text.into();
    }

    /// Runs a full observe-plan-act-steer computer-use task with live 3-word user steering
    /// and real-time UIA DOM-change event steering.
    pub async fn run_task(
        &self,
        initial_goal: impl Into<String>,
        cfg: AppConfig,
        pinned_hwnd: Option<isize>,
    ) -> Result<AgentRunOutcome> {
        let mut events = self.hub.subscribe();
        let text = initial_goal.into();
        let initial = SteerEvent::text_final(&text, text.split_whitespace().count());
        self.run_with_events(initial, cfg, pinned_hwnd, None, &mut events).await
    }

    pub async fn run_with_events(
        &self, mut input: SteerEvent, cfg: AppConfig, pinned_hwnd: Option<isize>,
        resume: Option<&AgentRunOutcome>, steer_rx: &mut tokio::sync::broadcast::Receiver<SteerEvent>,
    ) -> Result<AgentRunOutcome> {
        let started = Instant::now();
        input.text = input.text.trim().to_string();
        {
            let mut status = self.live_status.write();
            anyhow::ensure!(!status.running, "Another task is already active");
            self.hub.reset_for_run();
            status.running = true;
        }
        if let Some(ref flag) = self.dom_watch_flag {
            flag.store(cfg.dom_event_steering, std::sync::atomic::Ordering::SeqCst);
        }

        let (run_id, offset) = resume.and_then(|prior| {
            let id = &prior.run_id;
            self.traces.resume(id, &input.text).map(|step| (id.to_string(), step))
        }).unwrap_or_else(|| (self.traces.start_run(RunTrace::new(
            &input.text, cfg.provider.id(), &cfg.model, cfg.reasoning_effort.as_str(),
        )), 0));

        {
            let mut st = self.live_status.write();
            st.running = true;
            st.step = 0;
            st.goal = input.text.clone();
            st.status_text = format!("Starting: {}", input.text);
            st.last_run_id = Some(run_id.clone());
        }

        let continuation = resume.filter(|prev| prev.run_id == run_id && input.extends(&prev.latest_input));
        let event = if continuation.is_some() {
            TraceEvent::new(offset, TraceEventKind::WordSteer,
                format!("Live continuation ({} words)", input.word_count), format!("Full: \"{}\"", input.text))
        } else {
            TraceEvent::new(offset, TraceEventKind::RunStarted,
                format!("Started ({} · {})", cfg.provider.short_name(), cfg.model), format!("Goal: {}", input.text))
        };
        self.traces.push_event(&run_id, event);

        // Capture initial foreground (or pinned sandbox) UIA DOM (high-signal, pruned!)
        let mut last_snap: Option<UiSnapshot> = match pinned_hwnd {
            None if crate::local::early_launch(&input).is_some() => None,
            Some(hwnd) => {
                let _ = self.executor.focus_hwnd(hwnd);
                tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                self.executor.uia.snapshot_window(hwnd, 90).await.ok()
            }
            None => self.executor.uia.snapshot_foreground(90).await.ok(),
        };

        if let Some(ref snap) = last_snap {
            self.traces.push_event(
                &run_id,
                TraceEvent::new(
                    offset,
                    TraceEventKind::DomSnapshot,
                    format!("Initial UIA DOM ({} nodes)", snap.nodes.len()),
                    snap.to_compact_prompt(75),
                )
                .with_duration(snap.captured_ms),
            );
        }

        let mut pending_images: Vec<ChatImage> = Vec::new();
        let mut last_action_report = String::new();
        let mut last_tool_sig = String::new();
        let mut repeat_count = 0usize;
        let mut recovery_note = String::new();
        let mut final_success = false;
        let mut final_summary = String::new();
        let mut steps_taken = 0usize;

        let mut needs_session = true;
        let mut used_provider = false;
        for round in 1..=cfg.max_steps {
            let step = offset + round;
            if self.hub.is_cancelled() {
                final_summary = "Cancelled by user.".into();
                self.traces.push_event(
                    &run_id,
                    TraceEvent::new(step, TraceEventKind::RunCancelled, "Run Cancelled", &final_summary),
                );
                break;
            }

            steps_taken = round;
            self.live_status.write().step = step;

            let pending_launch = if round == 1 && pinned_hwnd.is_none() {
                crate::local::early_launch(&input).map(|action| (input.clone(), action))
            } else { None };
            // Drain any queued 3-word user steers & coalesce DOM-change steers (keep latest 2!)
            let mut steer_notes = Vec::new();
            let mut dom_steers = Vec::new();
            while let Ok(ev) = steer_rx.try_recv() {
                if ev.source == SteerSource::DomChange {
                    dom_steers.push(ev);
                } else {
                    self.apply_steer_event(&run_id, step, &ev, &mut input, &mut steer_notes);
                }
            }
            let dom_len = dom_steers.len();
            for ev in dom_steers.into_iter().skip(dom_len.saturating_sub(2)) {
                self.apply_steer_event(&run_id, step, &ev, &mut input, &mut steer_notes);
            }

            if last_action_report.is_empty() && pinned_hwnd.is_none() {
                let prefix = pending_launch.filter(|(first, _)| input.extends(first));
                let has_more = prefix.is_some();
                let direct = prefix.map(|(_, action)| action).or_else(|| crate::local::early_launch(&input)).or_else(|| {
                    crate::local::playback(&input.text, last_snap.as_ref()?)
                });
                if let Some((tool, args)) = direct {
                    self.traces.push_event(&run_id, TraceEvent::new(step, TraceEventKind::ToolCall,
                        format!("Local · {tool}"), "").with_tool(tool, args.clone()));
                    match self.executor.execute_observed(tool, &args, last_snap.as_ref(), &cfg, tool == "click").await {
                        Ok(action) => {
                            self.traces.push_event(&run_id, TraceEvent::new(step, TraceEventKind::ToolResult,
                                &action.summary, &action.output).with_duration(action.duration_ms));
                            last_action_report = action.output;
                            last_snap = action.new_snapshot;
                            if self.hub.is_cancelled() || action.aborted_by_user {
                                final_summary = "Cancelled by user.".into();
                                break;
                            }
                            let mut redirected = has_more;
                            while let Ok(ev) = steer_rx.try_recv() {
                                if ev.is_user_intent() {
                                    self.apply_steer_event(&run_id, step, &ev, &mut input, &mut steer_notes);
                                    redirected = true;
                                }
                            }
                            if redirected {
                                if last_snap.is_none() { last_snap = self.executor.uia.snapshot_foreground(90).await.ok(); }
                                continue;
                            }
                            final_success = true;
                            final_summary = last_action_report;
                            self.traces.push_event(&run_id, TraceEvent::new(step, TraceEventKind::RunCompleted,
                                "Done", &final_summary).with_duration(started.elapsed().as_millis() as u64));
                            break;
                        }
                        Err(e) => {
                            self.traces.push_event(&run_id, TraceEvent::new(step, TraceEventKind::Error,
                                "Local action failed", e.to_string()));
                            last_snap = self.executor.uia.snapshot_foreground(90).await.ok();
                        }
                    }
                }
            }

            if last_snap.is_none() && pinned_hwnd.is_none() {
                last_snap = self.executor.uia.snapshot_foreground(90).await.ok();
            }
            // Build compact prompt for this step
            let mut turn_prompt = String::with_capacity(2048);
            if round == 1 {
                turn_prompt.push_str(&format!("USER GOAL: {}\n", input.text));
            } else {
                turn_prompt.push_str(&format!("GOAL: {}\n", input.text));
                if !last_action_report.is_empty() {
                    turn_prompt.push_str(&format!("LAST RESULT:\n{}\n", last_action_report));
                }
            }
            if let Some(prev) = continuation.filter(|prev| prev.success && input.extends(&prev.latest_input)) {
                turn_prompt.push_str(&format!(
                    "Already executed during this sentence: {}. Continue from the current screen without repeating it.\n",
                    prev.summary
                ));
            }
            if !input.is_final {
                turn_prompt.push_str("Live partial input. Begin clear navigation now. Do not guess missing words or commit irreversible actions from incomplete speech.\n");
            }
            if !steer_notes.is_empty() {
                turn_prompt.push_str(&steer_notes.join("\n"));
                turn_prompt.push('\n');
            }
            if !recovery_note.is_empty() {
                turn_prompt.push_str(&format!("[RECOVERY]: {}\n", recovery_note));
                recovery_note.clear();
            }
            if let Some(ref snap) = last_snap {
                turn_prompt.push_str("\nCURRENT SCREEN UIA DOM:\n");
                turn_prompt.push_str(&snap.to_compact_prompt(75));
            }
            turn_prompt.push_str("\nReply with ONE JSON object for the next step (or {\"done\":\"...\"}):");

            self.set_status_text(format!("Step {} · Thinking...", step));

            let req = TurnRequest {
                system_prompt: SYSTEM_PROMPT.to_string(),
                prompt: turn_prompt,
                images: std::mem::take(&mut pending_images),
                model: cfg.model.clone(),
                effort: cfg.reasoning_effort,
                new_session: needs_session,
            };

            needs_session = false;
            used_provider = true;
            let (delta_tx, mut delta_rx) = mpsc::unbounded_channel::<TurnDelta>();
            let status_arc = Arc::clone(&self.live_status);
            let stream_watcher = tokio::spawn(async move {
                while let Some(d) = delta_rx.recv().await {
                    if let TurnDelta::Thought(th) = d {
                        let snippet: String = th.trim().chars().take(48).collect();
                        if !snippet.is_empty() {
                            status_arc.write().status_text = format!("Thinking: {}…", snippet);
                        }
                    }
                }
            });

            // Race model turn against live user-steer interrupt or cancel!
            let turn_future = self
                .providers
                .send_turn(&cfg.provider, &cfg.byok, &req, Some(delta_tx));
            tokio::pin!(turn_future);

            let mut interrupted_by_steer: Option<SteerEvent> = None;
            let mut restarted_for_steer = false;
            let turn_res = loop {
                tokio::select! {
                    res = &mut turn_future => break Some(res),
                    ev_res = steer_rx.recv() => {
                        if let Ok(ev) = ev_res {
                            if self.hub.is_cancelled() {
                                self.providers.cancel_inflight(&cfg.provider).await;
                                break None;
                            }
                            if ev.is_user_intent() {
                                if ev.extends(&input) {
                                    // Continuous speech can outrun inference. Let the current
                                    // plan finish once and carry the newest text forward.
                                    self.apply_steer_event(&run_id, step, &ev, &mut input, &mut steer_notes);
                                    interrupted_by_steer = Some(ev);
                                    continue;
                                }
                                // User spoke/typed a new or updated intent while model was thinking!
                                // Cancel the obsolete in-flight turn immediately so we don't waste 2-3s waiting for it!
                                self.apply_steer_event(&run_id, step, &ev, &mut input, &mut steer_notes);
                                interrupted_by_steer = Some(ev);
                                self.providers.cancel_inflight(&cfg.provider).await;
                                restarted_for_steer = true;
                                break None;
                            } else if ev.source == SteerSource::DomChange {
                                self.traces.push_event(
                                    &run_id,
                                    TraceEvent::new(step, TraceEventKind::DomChangeSteer, "DOM Changed (mid-turn)", &ev.text),
                                );
                            }
                        }
                    }
                }
            };
            stream_watcher.abort();

            if restarted_for_steer && !self.hub.is_cancelled() {
                if let Some(st_ev) = interrupted_by_steer.take() {
                    recovery_note = format!(
                        "User updated goal mid-flight to: \"{}\". Act immediately on this updated goal.",
                        st_ev.text
                    );
                }
                continue;
            }

            if self.hub.is_cancelled() {
                final_summary = "Cancelled by user.".into();
                self.traces.push_event(
                    &run_id,
                    TraceEvent::new(step, TraceEventKind::RunCancelled, "Run Cancelled", &final_summary),
                );
                break;
            }

            let resp = match turn_res {
                Some(Ok(r)) => r,
                Some(Err(e)) => {
                    let msg = format!("Model turn error: {e:#}");
                    self.traces.push_event(
                        &run_id,
                        TraceEvent::new(step, TraceEventKind::Error, "Provider Error", &msg),
                    );
                    final_summary = msg;
                    break;
                }
                None => break,
            };

            if !resp.thoughts.trim().is_empty() {
                self.traces.push_event(
                    &run_id,
                    TraceEvent::new(
                        step,
                        TraceEventKind::ModelThought,
                        format!("Model Reasoning ({}ms)", resp.elapsed_ms),
                        resp.thoughts.trim(),
                    )
                    .with_duration(resp.elapsed_ms),
                );
            }

            let decision = match extract_decision(&resp.raw_text) {
                Ok(d) => d,
                Err(e) => {
                    self.traces.push_event(
                        &run_id,
                        TraceEvent::new(
                            step,
                            TraceEventKind::Error,
                            "Parse Recovery",
                            format!("{e}\nRaw output:\n{}", resp.raw_text),
                        )
                        .with_duration(resp.elapsed_ms),
                    );
                    recovery_note =
                        "Your last response was not valid JSON. Reply ONLY with {\"tool\":\"...\",\"args\":{...}} or {\"done\":\"...\"}."
                            .into();
                    continue;
                }
            };

            match decision {
                AgentDecision::Done { thought, summary } => {
                    if let Some(th) = thought {
                        self.traces.push_event(
                            &run_id,
                            TraceEvent::new(step, TraceEventKind::ModelThought, "Plan Thought", th),
                        );
                    }
                    // If a new user voice/text steer arrived during this turn, don't finish early!
                    if let Some(st_ev) = interrupted_by_steer.take() {
                        recovery_note = format!(
                            "User just added more instruction mid-flight: \"{}\". Continue fulfilling the updated goal.",
                            st_ev.text
                        );
                        continue;
                    }
                    final_success = true;
                    final_summary = summary;
                    self.traces.push_event(
                        &run_id,
                        TraceEvent::new(step, TraceEventKind::RunCompleted, "Done", &final_summary)
                            .with_duration(started.elapsed().as_millis() as u64),
                    );
                    break;
                }

                AgentDecision::Steps { thought, steps } => {
                    if let Some(th) = thought {
                        self.traces.push_event(
                            &run_id,
                            TraceEvent::new(step, TraceEventKind::ModelThought, "Plan Thought", th)
                                .with_duration(resp.elapsed_ms),
                        );
                    }

                    let mut batch_reports = Vec::new();
                    let mut aborted = false;

                    // Pre-resolve IDs against the snapshot this batch was planned on so mid-batch
                    // DOM insertions (like Calculator's Expression label) never cause ID shifts!
                    let pre_batch_snap = last_snap.clone();
                    let batch_steps: Vec<_> = steps.into_iter().take(6).collect();
                    let batch_len = batch_steps.len();

                    for (idx, mut planned) in batch_steps.into_iter().enumerate() {
                        let mut redirected = false;
                        while let Ok(ev) = steer_rx.try_recv() {
                            if ev.is_user_intent() {
                                redirected = true;
                                self.apply_steer_event(&run_id, step, &ev, &mut input, &mut steer_notes);
                            }
                        }
                        if redirected { break; }
                        if interrupted_by_steer.is_some() {
                            // Never apply edits, clicks or a "done" from a shorter goal.
                            // Keep at most one observation useful for the updated turn.
                            if idx > 0 || !matches!(planned.tool.as_str(), "inspect" | "list_windows" | "list_apps") {
                                recovery_note = "The sentence continued. Use the latest full goal.".into();
                                break;
                            }
                        }
                        if self.hub.is_cancelled() {
                            aborted = true;
                            break;
                        }
                        if planned.tool == "done" {
                            final_success = true;
                            final_summary = planned
                                .args
                                .get("summary")
                                .and_then(|v| v.as_str())
                                .unwrap_or("Completed.")
                                .to_string();
                            self.traces.push_event(
                                &run_id,
                                TraceEvent::new(step, TraceEventKind::RunCompleted, "Done", &final_summary),
                            );
                            aborted = true;
                            break;
                        }

                        // If this is step 2+ of a batch and references an ID from pre_batch_snap,
                        // enrich with its exact element name so re-lookup survives DOM shifts!
                        if idx > 0 {
                            if let (Some(pre), Some(obj)) = (&pre_batch_snap, planned.args.as_object_mut()) {
                                if !obj.contains_key("name") {
                                    if let Some(id_str) = obj.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()) {
                                        if let Some(orig) = pre.find_node(Some(&id_str), None) {
                                            if !orig.name.is_empty() {
                                                obj.insert("name".into(), serde_json::Value::String(orig.name.clone()));
                                                obj.remove("id");
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        // Loop guard check
                        let sig = format!("{}:{}", planned.tool, planned.args);
                        if sig == last_tool_sig {
                            repeat_count += 1;
                            if repeat_count >= 2 {
                                recovery_note = format!(
                                    "Repeated '{}' with no progress. Try a different element, hotkey, coordinate click, or screenshot(resolution=\"480p\").",
                                    planned.tool
                                );
                            }
                        } else {
                            last_tool_sig = sig;
                            repeat_count = 0;
                        }

                        self.set_status_text(format!("Step {} · {}", step, planned.tool));
                        self.traces.push_event(
                            &run_id,
                            TraceEvent::new(
                                step,
                                TraceEventKind::ToolCall,
                                format!("Tool: {}", planned.tool),
                                "",
                            )
                            .with_tool(&planned.tool, planned.args.clone()),
                        );

                        match self
                            .executor
                            .execute(&planned.tool, &planned.args, last_snap.as_ref(), &cfg)
                            .await
                        {
                            Ok(exec) => {
                                self.set_status_text(&exec.summary);
                                self.traces.push_event(
                                    &run_id,
                                    TraceEvent::new(
                                        step,
                                        TraceEventKind::ToolResult,
                                        format!("{} ({}ms)", exec.summary, exec.duration_ms),
                                        &exec.output,
                                    )
                                    .with_duration(exec.duration_ms),
                                );
                                batch_reports.push(format!("- {}: {}", exec.tool, exec.output));

                                if let Some(img) = exec.attached_image {
                                    pending_images.push(img);
                                }
                                if let Some(new_snap) = exec.new_snapshot {
                                    if idx + 1 == batch_len {
                                        if let Some(ref prev) = last_snap {
                                            if let Some(diff) = new_snap.diff_from(prev) {
                                                self.traces.push_event(
                                                    &run_id,
                                                    TraceEvent::new(
                                                        step,
                                                        TraceEventKind::DomSnapshot,
                                                        format!("Post-action DOM Diff ({} nodes)", new_snap.nodes.len()),
                                                        diff,
                                                    )
                                                    .with_duration(new_snap.captured_ms),
                                                );
                                            }
                                        }
                                    }
                                    last_snap = Some(new_snap);
                                }
                                if exec.aborted_by_user {
                                    aborted = true;
                                    final_summary = "Paused/cancelled by user override.".into();
                                    break;
                                }
                            }
                            Err(err) => {
                                let emsg = format!("Error in {}: {err:#}", planned.tool);
                                self.traces.push_event(
                                    &run_id,
                                    TraceEvent::new(step, TraceEventKind::Error, "Tool Error", &emsg),
                                );
                                batch_reports.push(format!("- {} ERROR: {err:#}", planned.tool));
                                break;
                            }
                        }
                    }

                    if !batch_reports.is_empty() {
                        last_action_report = batch_reports.join("\n");
                    }
                    if aborted {
                        break;
                    }
                }
            }
        }

        if self.hub.is_cancelled() && final_summary.is_empty() {
            final_summary = "Cancelled by user.".into();
        }
        if final_summary.is_empty() {
            final_summary = format!("Reached max steps ({}).", cfg.max_steps);
        }

        if let Some(ref c) = self.executor.cursor {
            c.hide();
        }
        if let Some(ref flag) = self.dom_watch_flag {
            flag.store(false, std::sync::atomic::Ordering::SeqCst);
        }

        let total_ms = started.elapsed().as_millis() as u64;
        self.traces.finish_run(&run_id, final_success, &final_summary);
        {
            let mut st = self.live_status.write();
            st.running = false;
            st.status_text = if final_success {
                format!("Done ({}ms): {}", total_ms, final_summary)
            } else {
                final_summary.clone()
            };
        }

        // Publish only after both status and total duration are committed, so a
        // local task shorter than a UI frame cannot leave the UI showing Running.
        self.traces.push_event(&run_id, TraceEvent::new(offset + steps_taken,
            TraceEventKind::StatusUpdate, "Ready", "").with_duration(total_ms));

        if used_provider {
            // Pre-warm the NEXT standby ACP session in the background so the next command has 0ms setup!
            let bg_providers = self.providers.clone();
            let bg_provider = cfg.provider.clone();
            let bg_model = cfg.model.clone();
            let bg_effort = cfg.reasoning_effort;
            tokio::spawn(async move {
                let _ = bg_providers
                    .warm_up_session(bg_provider, &bg_model, bg_effort, SYSTEM_PROMPT)
                    .await;
            });
        }

        Ok(AgentRunOutcome {
            latest_input: input,
            run_id,
            success: final_success,
            summary: final_summary,
            steps_taken,
            total_ms,
        })
    }

    fn apply_steer_event(
        &self,
        run_id: &str,
        step: usize,
        ev: &SteerEvent,
        input: &mut SteerEvent,
        notes: &mut Vec<String>,
    ) {
        match ev.source {
            SteerSource::VoicePartial
            | SteerSource::VoiceFinal
            | SteerSource::TextPartial
            | SteerSource::TextFinal => {
                *input = ev.clone();
                self.traces.update_goal(run_id, &ev.text);
                self.live_status.write().goal = ev.text.clone();
                let label = if ev.is_final {
                    "Final Utterance Steer"
                } else {
                    "Live 3-Word Steer"
                };
                self.traces.push_event(
                    run_id,
                    TraceEvent::new(
                        step,
                        TraceEventKind::WordSteer,
                        format!("{} ({} words)", label, ev.word_count),
                        format!(
                            "Full: \"{}\"{}",
                            ev.text,
                            ev.delta
                                .as_deref()
                                .map(|d| format!(" | New: \"{}\"", d))
                                .unwrap_or_default()
                        ),
                    ),
                );
                notes.push(format!("[LIVE USER STEER]: Full updated goal is now: \"{}\"", ev.text));
            }
            SteerSource::DomChange => {
                self.traces.push_event(
                    run_id,
                    TraceEvent::new(step, TraceEventKind::DomChangeSteer, "Live UIA DOM Change", &ev.text),
                );
                notes.push(format!("[DOM CHANGED]:\n{}", ev.text));
            }
            SteerSource::SystemRecovery => {
                notes.push(format!("[SYSTEM]: {}", ev.text));
            }
        }
    }
}
