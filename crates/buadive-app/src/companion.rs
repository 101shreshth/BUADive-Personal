use buadive_agent::{
    run_sandbox_deterministic_tests, run_test_case, AgentHarness, TestCaseResult, TestMode,
};
use buadive_core::{
    AppConfig, ProviderKind, ReasoningEffort, SteerEvent, SteeringHub, TraceEventKind,
};
use buadive_providers::{probe_all_providers, ProviderStatus};
use buadive_voice::{IncrementalWordSteerer, SteerDecision, VoiceEngine};
use eframe::egui;
use parking_lot::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveTab {
    Timeline,
    Models,
    Tests,
}

pub struct CompanionApp {
    harness: AgentHarness,
    voice: VoiceEngine,
    hub: SteeringHub,
    config: Arc<RwLock<AppConfig>>,
    runtime: tokio::runtime::Handle,
    open_companion_signal: Arc<AtomicBool>,

    tab: ActiveTab,
    goal_input: String,
    live_word_steer_enabled: bool,
    text_steerer: IncrementalWordSteerer,
    selected_run_id: Option<String>,
    toast_msg: Option<String>,

    providers: Arc<RwLock<Vec<ProviderStatus>>>,
    discovering_providers: Arc<AtomicBool>,

    test_results: Arc<RwLock<Vec<TestCaseResult>>>,
    test_running: Arc<AtomicBool>,
    custom_test_prompt: String,
}

impl CompanionApp {
    pub fn new(
        harness: AgentHarness,
        voice: VoiceEngine,
        hub: SteeringHub,
        config: Arc<RwLock<AppConfig>>,
        runtime: tokio::runtime::Handle,
        open_companion_signal: Arc<AtomicBool>,
    ) -> Self {
        let providers = Arc::new(RwLock::new(Vec::new()));
        let discovering_providers = Arc::new(AtomicBool::new(true));

        // Probe installed BYOS CLIs fast on startup (non-blocking)
        let prov_bg = Arc::clone(&providers);
        let disc_bg = Arc::clone(&discovering_providers);
        runtime.spawn(async move {
            let list = probe_all_providers(false).await;
            *prov_bg.write() = list;
            disc_bg.store(false, Ordering::SeqCst);
        });

        let stride = config.read().voice.steer_word_stride;
        Self {
            harness,
            voice,
            hub,
            config,
            runtime,
            open_companion_signal,
            tab: ActiveTab::Timeline,
            goal_input: String::new(),
            live_word_steer_enabled: true,
            text_steerer: IncrementalWordSteerer::new(stride),
            selected_run_id: None,
            toast_msg: None,
            providers,
            discovering_providers,
            test_results: Arc::new(RwLock::new(Vec::new())),
            test_running: Arc::new(AtomicBool::new(false)),
            custom_test_prompt: "Open Calculator and compute 12 + 34".into(),
        }
    }

    fn copy_to_clipboard(&mut self, text: &str, label: &str) {
        match arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text.to_string())) {
            Ok(_) => self.toast_msg = Some(format!("Copied {} to clipboard!", label)),
            Err(e) => self.toast_msg = Some(format!("Clipboard error: {}", e)),
        }
    }

    fn launch_goal(&mut self, goal: String) {
        let harness = self.harness.clone();
        let cfg = self.config.read().clone();
        self.runtime.spawn(async move {
            let _ = harness.run_task(goal, cfg, None).await;
        });
    }

    fn trigger_live_provider_discovery(&mut self) {
        if self.discovering_providers.swap(true, Ordering::SeqCst) {
            return;
        }
        let prov_bg = Arc::clone(&self.providers);
        let disc_bg = Arc::clone(&self.discovering_providers);
        self.runtime.spawn(async move {
            let list = probe_all_providers(true).await;
            *prov_bg.write() = list;
            disc_bg.store(false, Ordering::SeqCst);
        });
        self.toast_msg = Some("Discovering live CLI models via ACP / app-server...".into());
    }
}

impl eframe::App for CompanionApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Bring companion window to foreground if Notch "App" button was clicked
        if self.open_companion_signal.swap(false, Ordering::SeqCst) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }

        let live = self.harness.status();
        let voice_ui = self.voice.ui_state();

        // Reactive low-power repaint: only tick fast when running or listening!
        if live.running || voice_ui.listening || self.test_running.load(Ordering::SeqCst) {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(600));
        }

        // Top Bar: Brand + Live Command Input + Voice + Stop + Tabs
        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.heading(
                    egui::RichText::new("BUADive-Computer")
                        .color(egui::Color32::from_rgb(56, 200, 255))
                        .strong(),
                );
                let pill = self.config.read().model_pill_label();
                ui.label(
                    egui::RichText::new(format!("  [{}]", pill))
                        .color(egui::Color32::from_rgb(160, 210, 255))
                        .monospace(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .selectable_label(self.tab == ActiveTab::Tests, "Test Runner")
                        .clicked()
                    {
                        self.tab = ActiveTab::Tests;
                    }
                    if ui
                        .selectable_label(self.tab == ActiveTab::Models, "Models & BYOS")
                        .clicked()
                    {
                        self.tab = ActiveTab::Models;
                    }
                    if ui
                        .selectable_label(self.tab == ActiveTab::Timeline, "Observability Timeline")
                        .clicked()
                    {
                        self.tab = ActiveTab::Timeline;
                    }
                });
            });

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let resp = ui.add_sized(
                    [ui.available_width() - 250.0, 28.0],
                    egui::TextEdit::singleline(&mut self.goal_input)
                        .hint_text("Type a Windows task (steers live every 3 words) or press Enter..."),
                );

                // Live 3-word steering while typing in Companion App too!
                if resp.changed() && self.live_word_steer_enabled {
                    if let SteerDecision::EmitPartial {
                        full,
                        delta,
                        word_count,
                        is_initial,
                    } = self.text_steerer.on_partial(&self.goal_input, true)
                    {
                        if is_initial && !live.running {
                            self.launch_goal(full);
                        } else {
                            self.hub
                                .send(SteerEvent::text_partial(full, delta, word_count));
                        }
                    }
                }

                let enter_pressed = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.button("Run").clicked() || enter_pressed) && !self.goal_input.trim().is_empty() {
                    let raw = self.goal_input.trim().to_string();
                    if let SteerDecision::Finalize {
                        full, word_count, ..
                    } = self.text_steerer.on_final(&raw)
                    {
                        if live.running {
                            self.hub.send(SteerEvent::text_final(full, word_count));
                        } else {
                            self.launch_goal(full);
                        }
                    }
                    self.goal_input.clear();
                }

                let mic_lbl = if voice_ui.listening { "Stop Mic" } else { "Voice" };
                if ui.button(mic_lbl).clicked() {
                    self.voice.toggle_listening();
                }

                if ui
                    .add_enabled(live.running, egui::Button::new("Stop"))
                    .clicked()
                {
                    self.hub.request_cancel();
                }

                ui.checkbox(&mut self.live_word_steer_enabled, "3-Word");
            });

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let status_color = if live.running {
                    egui::Color32::from_rgb(96, 185, 255)
                } else {
                    egui::Color32::from_rgb(130, 215, 165)
                };
                let status_str = if voice_ui.listening {
                    format!("Listening: {}", voice_ui.partial_transcript)
                } else if !live.status_text.is_empty() {
                    live.status_text.clone()
                } else {
                    format!("Idle · {} · Notch Hotkey: {}", voice_ui.backend_label, self.config.read().hotkeys.toggle_notch)
                };
                ui.label(egui::RichText::new(status_str).color(status_color).small());
                if let Some(ref toast) = self.toast_msg {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(toast)
                                .color(egui::Color32::from_rgb(250, 210, 100))
                                .small(),
                        );
                    });
                }
            });
            ui.add_space(4.0);
        });

        match self.tab {
            ActiveTab::Timeline => self.render_timeline_tab(ctx),
            ActiveTab::Models => self.render_models_tab(ctx),
            ActiveTab::Tests => self.render_tests_tab(ctx),
        }
    }
}

impl CompanionApp {
    fn render_timeline_tab(&mut self, ctx: &egui::Context) {
        let runs = self.harness.traces.runs();
        if self.selected_run_id.is_none() {
            self.selected_run_id = runs.last().map(|r| r.run_id.clone());
        } else if let Some(last) = runs.last() {
            if self.harness.status().running {
                self.selected_run_id = Some(last.run_id.clone());
            }
        }

        egui::SidePanel::left("runs_sidebar")
            .resizable(true)
            .default_width(240.0)
            .show(ctx, |ui| {
                ui.add_space(6.0);
                ui.strong("Runs");
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if runs.is_empty() {
                        ui.label("No runs yet. Type a task or press Alt+Shift+Space to speak!");
                    }
                    for run in runs.iter().rev() {
                        let selected = self.selected_run_id.as_deref() == Some(run.run_id.as_str());
                        let badge = match run.success {
                            Some(true) => "OK",
                            Some(false) => "ERR",
                            None => "RUN",
                        };
                        let label = format!(
                            "[{}] {}\n{} · {}ms",
                            badge,
                            truncate(&run.goal, 28),
                            run.model,
                            run.total_ms.unwrap_or(0)
                        );
                        if ui.selectable_label(selected, label).clicked() {
                            self.selected_run_id = Some(run.run_id.clone());
                        }
                        ui.add_space(4.0);
                    }
                });
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            let selected_run = self
                .selected_run_id
                .as_deref()
                .and_then(|id| runs.iter().find(|r| r.run_id == id))
                .or_else(|| runs.last())
                .cloned();

            let Some(run) = selected_run else {
                ui.centered_and_justified(|ui| {
                    ui.label("Run a task from the Dynamic Notch (Alt+Shift+Space) or the bar above to inspect the full observability trace.");
                });
                return;
            };

            ui.horizontal(|ui| {
                ui.strong(format!("Goal: {}", run.goal));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Copy Full Trace (JSON)").clicked() {
                        let json = run.to_json_pretty();
                        self.copy_to_clipboard(&json, "full JSON trace");
                    }
                    if ui.button("Copy Full Trace (MD)").clicked() {
                        let md = run.to_markdown();
                        self.copy_to_clipboard(&md, "full Markdown trace");
                    }
                });
            });
            ui.label(
                egui::RichText::new(format!(
                    "Model: {} / {} ({}) · Events: {} · Total: {} ms",
                    run.provider,
                    run.model,
                    run.reasoning_effort,
                    run.events.len(),
                    run.total_ms.unwrap_or(0)
                ))
                .small()
                .weak(),
            );
            ui.separator();

            let mut copy_step_payload: Option<(String, String)> = None;
            egui::ScrollArea::vertical()
                .stick_to_bottom(self.harness.status().running)
                .show(ui, |ui| {
                    for ev in &run.events {
                        let (accent, tag) = match ev.kind {
                            TraceEventKind::WordSteer | TraceEventKind::UserUtterance => {
                                (egui::Color32::from_rgb(34, 211, 238), "STEER")
                            }
                            TraceEventKind::DomChangeSteer => {
                                (egui::Color32::from_rgb(251, 191, 36), "DOM-EVT")
                            }
                            TraceEventKind::DomSnapshot => {
                                (egui::Color32::from_rgb(148, 163, 184), "UIA-DOM")
                            }
                            TraceEventKind::ModelThought => {
                                (egui::Color32::from_rgb(192, 132, 252), "THOUGHT")
                            }
                            TraceEventKind::ToolCall => {
                                (egui::Color32::from_rgb(96, 165, 250), "TOOL")
                            }
                            TraceEventKind::ToolResult => {
                                (egui::Color32::from_rgb(52, 211, 153), "RESULT")
                            }
                            TraceEventKind::Error => {
                                (egui::Color32::from_rgb(248, 113, 113), "ERROR")
                            }
                            TraceEventKind::RunCompleted => {
                                (egui::Color32::from_rgb(74, 222, 128), "DONE")
                            }
                            _ => (egui::Color32::from_rgb(180, 190, 210), "INFO"),
                        };

                        egui::Frame::group(ui.style())
                            .fill(egui::Color32::from_rgb(18, 22, 32))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!("[S{} {}]", ev.step, tag))
                                            .color(accent)
                                            .strong()
                                            .monospace(),
                                    );
                                    ui.strong(&ev.title);
                                    if let Some(ms) = ev.duration_ms {
                                        ui.label(
                                            egui::RichText::new(format!("({}ms)", ms))
                                                .small()
                                                .weak(),
                                        );
                                    }
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.small_button("Copy Step").clicked() {
                                                copy_step_payload =
                                                    Some((ev.to_markdown(), format!("Step {} {}", ev.step, tag)));
                                            }
                                            ui.label(
                                                egui::RichText::new(
                                                    ev.timestamp.format("%H:%M:%S%.3f").to_string(),
                                                )
                                                .small()
                                                .weak(),
                                            );
                                        },
                                    );
                                });
                                if let Some(ref args) = ev.tool_args {
                                    ui.label(
                                        egui::RichText::new(
                                            serde_json::to_string(args).unwrap_or_default(),
                                        )
                                        .monospace()
                                        .small()
                                        .color(egui::Color32::from_rgb(185, 220, 255)),
                                    );
                                }
                                if !ev.content.trim().is_empty() {
                                    ui.label(
                                        egui::RichText::new(ev.content.trim())
                                            .monospace()
                                            .small(),
                                    );
                                }
                            });
                        ui.add_space(4.0);
                    }
                });

            if let Some((payload, lbl)) = copy_step_payload {
                self.copy_to_clipboard(&payload, &lbl);
            }
        });
    }

    fn render_models_tab(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("BYOS Subscriptions & Models");
                    let busy = self.discovering_providers.load(Ordering::SeqCst);
                    if ui
                        .add_enabled(!busy, egui::Button::new(if busy { "Discovering..." } else { "Discover Live Models" }))
                        .clicked()
                    {
                        self.trigger_live_provider_discovery();
                    }
                    if ui.button("Save Settings").clicked() {
                        match self.config.read().save() {
                            Ok(_) => self.toast_msg = Some("Settings saved to AppData!".into()),
                            Err(e) => self.toast_msg = Some(format!("Save error: {e}")),
                        }
                    }
                });
                ui.separator();

                let providers = self.providers.read().clone();
                let mut cfg = self.config.write();

                ui.horizontal(|ui| {
                    ui.label("Active Provider:");
                    egui::ComboBox::from_id_salt("provider_combo")
                        .selected_text(cfg.provider.display_name())
                        .show_ui(ui, |ui| {
                            for p in ProviderKind::all() {
                                if ui.selectable_label(cfg.provider == *p, p.display_name()).clicked() {
                                    cfg.provider = p.clone();
                                    if let Some(found) = providers.iter().find(|s| s.kind == *p) {
                                        if let Some(first) = found.models.first() {
                                            cfg.model = first.id.clone();
                                        }
                                    }
                                }
                            }
                        });

                    ui.label("Effort:");
                    egui::ComboBox::from_id_salt("effort_combo")
                        .selected_text(cfg.reasoning_effort.label())
                        .show_ui(ui, |ui| {
                            for eff in [
                                ReasoningEffort::Low,
                                ReasoningEffort::Medium,
                                ReasoningEffort::High,
                                ReasoningEffort::XHigh,
                            ] {
                                ui.selectable_value(&mut cfg.reasoning_effort, eff, eff.label());
                            }
                        });
                });

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Active Model ID:");
                    ui.text_edit_singleline(&mut cfg.model);
                });

                if let Some(active_st) = providers.iter().find(|p| p.kind == cfg.provider) {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Quick Pick:");
                        for m in active_st.models.iter().take(12) {
                            if ui
                                .selectable_label(cfg.model == m.id, &m.name)
                                .clicked()
                            {
                                cfg.model = m.id.clone();
                            }
                        }
                    });
                }

                ui.add_space(10.0);
                ui.strong("Installed Subscription CLIs (BUABot / T3 Code BYOS Roster)");
                egui::Grid::new("providers_grid")
                    .striped(true)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        ui.strong("Provider");
                        ui.strong("Status");
                        ui.strong("Protocol");
                        ui.strong("Models");
                        ui.strong("Login / Path");
                        ui.end_row();
                        for p in &providers {
                            ui.label(&p.label);
                            let st_text = if p.installed {
                                egui::RichText::new("Ready").color(egui::Color32::from_rgb(74, 222, 128))
                            } else {
                                egui::RichText::new("Not Installed").color(egui::Color32::from_rgb(248, 113, 113))
                            };
                            ui.label(st_text);
                            ui.label(&p.protocol);
                            ui.label(format!("{} ({})", p.models.len(), p.source));
                            ui.label(
                                p.executable_path
                                    .as_deref()
                                    .unwrap_or(&p.login_command),
                            );
                            ui.end_row();
                        }
                    });

                ui.add_space(12.0);
                ui.strong("Direct BYOK API Keys (Optional)");
                ui.horizontal(|ui| {
                    ui.label("OpenAI Key:");
                    ui.add(egui::TextEdit::singleline(&mut cfg.byok.openai_api_key).password(true));
                });
                ui.horizontal(|ui| {
                    ui.label("Anthropic Key:");
                    ui.add(egui::TextEdit::singleline(&mut cfg.byok.anthropic_api_key).password(true));
                });
                ui.horizontal(|ui| {
                    ui.label("Gemini Key:");
                    ui.add(egui::TextEdit::singleline(&mut cfg.byok.gemini_api_key).password(true));
                });

                ui.add_space(12.0);
                ui.strong("Voice, Cursor, UIA Steering & Hotkeys");
                ui.checkbox(&mut cfg.animate_cursor, "Animate Skydive-style agent cursor overlay");
                ui.checkbox(&mut cfg.dom_event_steering, "Enable real-time UIA DOM-change event steering");
                ui.checkbox(&mut cfg.human_override_enabled, "Enable human mouse override & Esc emergency stop");
                ui.horizontal(|ui| {
                    ui.label("Dynamic Notch Hotkey:");
                    ui.text_edit_singleline(&mut cfg.hotkeys.toggle_notch);
                    ui.label("(Default Alt+Shift+Space — avoids Handy's Alt+Space)");
                });
                ui.horizontal(|ui| {
                    ui.label("3-Word Steer Stride:");
                    ui.add(egui::Slider::new(&mut cfg.voice.steer_word_stride, 1..=8));
                });
                ui.horizontal(|ui| {
                    ui.label("transcribe.dll:");
                    ui.text_edit_singleline(&mut cfg.voice.transcribe_dll_path);
                });
                ui.horizontal(|ui| {
                    ui.label("Nemotron GGUF:");
                    ui.text_edit_singleline(&mut cfg.voice.stt_model_path);
                });
            });
        });
    }

    fn render_tests_tab(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Built-in Test Runner (Sandbox & Live Desktop)");
            ui.label("Verify UIA extraction, animated cursor execution, 3-word live steering, and Gemini Helium (Low) benchmarks.");
            ui.separator();

            let busy = self.test_running.load(Ordering::SeqCst);

            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(!busy, egui::Button::new("1. Sandbox UIA Deterministic Suite"))
                    .clicked()
                {
                    let h = self.harness.clone();
                    let cfg = self.config.read().clone();
                    let out = Arc::clone(&self.test_results);
                    let flag = Arc::clone(&self.test_running);
                    flag.store(true, Ordering::SeqCst);
                    self.runtime.spawn(async move {
                        let res = run_sandbox_deterministic_tests(&h, &cfg).await;
                        out.write().extend(res);
                        flag.store(false, Ordering::SeqCst);
                    });
                }

                if ui
                    .add_enabled(!busy, egui::Button::new("2. Sandbox Agent Test (Active Model)"))
                    .clicked()
                {
                    self.spawn_single_test(
                        "Sandbox End-to-End (LLM)",
                        "In the BUADive Sandbox Target window, type 'Hello Rust' into the text box, click Submit Query, toggle Enable Turbo, and click Increment Counter, then finish.",
                        TestMode::Sandbox,
                    );
                }

                if ui
                    .add_enabled(!busy, egui::Button::new("3. Live: Calculator (12 + 34)"))
                    .clicked()
                {
                    self.spawn_single_test(
                        "Live Calculator 12+34",
                        "Open Calculator and compute 12 + 34, then report the displayed result.",
                        TestMode::Live,
                    );
                }

                if ui
                    .add_enabled(!busy, egui::Button::new("4. Live: YouTube -> MrBeast"))
                    .clicked()
                {
                    self.spawn_single_test(
                        "Live YouTube MrBeast",
                        "Open YouTube and go directly to MrBeast's channel videos.",
                        TestMode::Live,
                    );
                }

                if ui.button("Clear Results").clicked() {
                    self.test_results.write().clear();
                }
            });

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label("Custom Live Test:");
                ui.text_edit_singleline(&mut self.custom_test_prompt);
                if ui
                    .add_enabled(!busy, egui::Button::new("Run Live"))
                    .clicked()
                {
                    let p = self.custom_test_prompt.clone();
                    self.spawn_single_test("Custom Live Task", &p, TestMode::Live);
                }
            });

            ui.add_space(8.0);
            ui.separator();

            let results = self.test_results.read().clone();
            egui::ScrollArea::vertical().show(ui, |ui| {
                if results.is_empty() {
                    ui.label("No test runs recorded yet.");
                    return;
                }
                for r in results.iter().rev() {
                    let color = if r.passed {
                        egui::Color32::from_rgb(74, 222, 128)
                    } else {
                        egui::Color32::from_rgb(248, 113, 113)
                    };
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(if r.passed { "PASS" } else { "FAIL" })
                                    .color(color)
                                    .strong()
                                    .monospace(),
                            );
                            ui.strong(&r.name);
                            ui.label(format!("· {:?} · {} steps · {} ms", r.mode, r.steps, r.duration_ms));
                            if let Some(ref rid) = r.run_id {
                                if ui.small_button("View Trace").clicked() {
                                    self.selected_run_id = Some(rid.clone());
                                    self.tab = ActiveTab::Timeline;
                                }
                            }
                        });
                        ui.label(egui::RichText::new(&r.details).small().monospace());
                    });
                    ui.add_space(4.0);
                }
            });
        });
    }

    fn spawn_single_test(&self, name: &str, goal: &str, mode: TestMode) {
        let h = self.harness.clone();
        let cfg = self.config.read().clone();
        let out = Arc::clone(&self.test_results);
        let flag = Arc::clone(&self.test_running);
        let name = name.to_string();
        let goal = goal.to_string();
        flag.store(true, Ordering::SeqCst);
        self.runtime.spawn(async move {
            let res = run_test_case(&h, &cfg, name, goal, mode).await;
            out.write().push(res);
            flag.store(false, Ordering::SeqCst);
        });
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max.saturating_sub(1)).collect::<String>())
    }
}
