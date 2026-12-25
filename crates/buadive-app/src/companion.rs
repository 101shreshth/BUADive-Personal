use buadive_agent::{
    run_sandbox_deterministic_tests, run_test_case, AgentHarness, LiveStatus, TestCaseResult,
    TestMode,
};
use buadive_core::{
    AppConfig, ProviderKind, ReasoningEffort, RunTrace, SteerEvent, SteeringHub, TraceEventKind,
};
use buadive_providers::{probe_all_providers, ModelInfo, ProviderStatus};
use buadive_voice::{
    list_input_devices, IncrementalWordSteerer, SteerDecision, VoiceEngine, VoiceUiState,
};
use parking_lot::RwLock;
use rune::{
    col, el, icon, row, text, App, AppHandle, AppSpec, Color, ColorScheme, Cx, El, Icon,
    ScrollSpec, TextEdit, TextStyle, Tx,
};
use rune_kit::{
    Button, ButtonSkin, ButtonVariant, ControlSize, Kit, SegmentedControl, Spinner, Switch,
    TextInput,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

// Crisp 16x16 minimal Lucide-style vector icons
static ICON_TIMELINE: Icon = Icon {
    name: "buadive-timeline",
    view: 16.0,
    body: r#"<path d="M3 4.5H13M3 8H10.5M3 11.5H12" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};
static ICON_MODELS: Icon = Icon {
    name: "buadive-models",
    view: 16.0,
    body: r#"<rect x="2.5" y="2.5" width="4.5" height="4.5" rx="1.2" stroke="currentColor" stroke-width="1.25" fill="none"/><rect x="9" y="2.5" width="4.5" height="4.5" rx="1.2" stroke="currentColor" stroke-width="1.25" fill="none"/><rect x="2.5" y="9" width="4.5" height="4.5" rx="1.2" stroke="currentColor" stroke-width="1.25" fill="none"/><rect x="9" y="9" width="4.5" height="4.5" rx="1.2" stroke="currentColor" stroke-width="1.25" fill="none"/>"#,
};
static ICON_TESTS: Icon = Icon {
    name: "buadive-tests",
    view: 16.0,
    body: r#"<path d="M5.5 3H10.5M6.5 3V6.5L3.4 11.6C2.9 12.4 3.5 13.4 4.4 13.4H11.6C12.5 13.4 13.1 12.4 12.6 11.6L9.5 6.5V3" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
static ICON_MIC: Icon = Icon {
    name: "buadive-mic",
    view: 16.0,
    body: r#"<rect x="6" y="2.2" width="4" height="6.8" rx="2" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M3.8 7.6A4.2 4.2 0 0 0 12.2 7.6M8 11.8V14M5.8 14H10.2" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" fill="none"/>"#,
};
static ICON_SPARK: Icon = Icon {
    name: "buadive-spark",
    view: 16.0,
    body: r#"<path d="M8 1.8L9.6 6.4L14.2 8L9.6 9.6L8 14.2L6.4 9.6L1.8 8L6.4 6.4L8 1.8Z" fill="currentColor"/>"#,
};
static ICON_COPY: Icon = Icon {
    name: "buadive-copy",
    view: 16.0,
    body: r#"<rect x="5.5" y="5.5" width="7.5" height="7.5" rx="1.5" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M3.5 10.5H3A1.2 1.2 0 0 1 1.8 9.3V3A1.2 1.2 0 0 1 3 1.8H9.3A1.2 1.2 0 0 1 10.5 3V3.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" fill="none"/>"#,
};
static ICON_STOP: Icon = Icon {
    name: "buadive-stop",
    view: 16.0,
    body: r#"<rect x="4" y="4" width="8" height="8" rx="1.6" fill="currentColor"/>"#,
};

// Ultra-dark OLED Obsidian palette (sRGB -> Rune linear light space!)
#[inline] fn bg_void() -> Color { Color::srgb(0x050608) }      // True near-black OLED canvas
#[inline] fn bg_sidebar() -> Color { Color::srgb(0x080A0E) }   // Deep obsidian sidebar
#[inline] fn bg_surface() -> Color { Color::srgb(0x0C0E14) }   // Card surface
#[inline] fn bg_elevated() -> Color { Color::srgb(0x12151E) }  // Interactive pills & buttons
#[inline] fn bg_hover() -> Color { Color::srgb(0x191E2A) }     // Hover lift
#[inline] fn bg_code() -> Color { Color::srgb(0x07080C) }      // Monospace code well
#[inline] fn border_subtle() -> Color { Color::srgb(0x1A1E29) } // Hairline divider
#[inline] fn border_strong() -> Color { Color::srgb(0x2A3142) } // Active hairline

#[inline] fn text_primary() -> Color { Color::srgb(0xF0F4FA) } // Crisp off-white
#[inline] fn text_muted() -> Color { Color::srgb(0x8D97AA) }   // Secondary text
#[inline] fn text_dim() -> Color { Color::srgb(0x555E70) }     // Quiet metadata

#[inline] fn accent_cyan() -> Color { Color::srgb(0x38BDF8) }  // Primary electric cyan
#[inline] fn accent_blue() -> Color { Color::srgb(0x60A5FA) }  // Tool calls
#[inline] fn accent_green() -> Color { Color::srgb(0x34D399) } // Ready / Pass
#[inline] fn accent_amber() -> Color { Color::srgb(0xFBBF24) } // DOM events
#[inline] fn accent_violet() -> Color { Color::srgb(0xA78BFA) } // Model thoughts
#[inline] fn accent_red() -> Color { Color::srgb(0xF87171) }   // Stop / Fail

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTab {
    Timeline,
    Models,
    Tests,
}

pub struct AppDeps {
    pub harness: AgentHarness,
    pub voice: VoiceEngine,
    pub hub: SteeringHub,
    pub config: Arc<RwLock<AppConfig>>,
    pub runtime: tokio::runtime::Handle,
    pub open_companion_signal: Arc<AtomicBool>,
}

pub struct CompanionState {
    deps: Option<Arc<AppDeps>>,
    app_handle: Option<AppHandle<CompanionState>>,

    tab: ActiveTab,
    goal_edit: TextEdit,
    custom_test_edit: TextEdit,
    model_edit: TextEdit,
    hotkey_edit: TextEdit,
    openai_key_edit: TextEdit,
    anthropic_key_edit: TextEdit,
    gemini_key_edit: TextEdit,

    live_word_steer: bool,
    text_steerer: IncrementalWordSteerer,
    selected_run_id: Option<String>,
    toast: Option<String>,

    // Cached snapshots updated from background events / sync tick
    cfg_snapshot: AppConfig,
    live_status: LiveStatus,
    voice_ui: VoiceUiState,
    input_devices: Vec<String>,
    runs: Vec<RunTrace>,
    providers: Vec<ProviderStatus>,
    discovering_providers: bool,
    test_results: Vec<TestCaseResult>,
    test_running: bool,
}

impl CompanionState {
    fn from_deps(deps: Arc<AppDeps>, handle: Option<AppHandle<CompanionState>>) -> Self {
        let cfg = deps.config.read().clone();
        let stride = cfg.voice.steer_word_stride;
        Self {
            tab: ActiveTab::Timeline,
            goal_edit: TextEdit::new(""),
            custom_test_edit: TextEdit::new("Open Calculator and compute 57 * 8"),
            model_edit: TextEdit::new(&cfg.model),
            hotkey_edit: TextEdit::new(&cfg.hotkeys.toggle_notch),
            openai_key_edit: TextEdit::new(&cfg.byok.openai_api_key),
            anthropic_key_edit: TextEdit::new(&cfg.byok.anthropic_api_key),
            gemini_key_edit: TextEdit::new(&cfg.byok.gemini_api_key),
            live_word_steer: true,
            text_steerer: IncrementalWordSteerer::new(stride),
            selected_run_id: None,
            toast: None,
            live_status: deps.harness.status(),
            voice_ui: deps.voice.ui_state(),
            input_devices: list_input_devices(),
            runs: deps.harness.traces.runs(),
            providers: Vec::new(),
            discovering_providers: true,
            test_results: Vec::new(),
            test_running: false,
            cfg_snapshot: cfg,
            deps: Some(deps),
            app_handle: handle,
        }
    }

    /// Demo / preview state used for headless `--snap` visual verification.
    pub fn preview_demo() -> Self {
        let cfg = AppConfig::default();
        let mut demo_run = RunTrace::new(
            "open youtube and go to mrbeast",
            "antigravity",
            "gemini-helium-low",
            "low",
        );
        demo_run.events.push(
            buadive_core::TraceEvent::new(
                0,
                TraceEventKind::DomSnapshot,
                "Initial UIA DOM (42 nodes)",
                "WIN: \"Calculator\" (ApplicationFrameHost.exe)\ne8 text \"Display is 456\" @(1706,533)\ne19 btn \"Clear\" @(1784,727) [inv]",
            )
            .with_duration(64),
        );
        demo_run.events.push(buadive_core::TraceEvent::new(
            1,
            TraceEventKind::WordSteer,
            "Live 3-Word Steer (6 words)",
            "Full: \"open youtube and go to mrbeast\" | New: \"go to mrbeast\"",
        ));
        demo_run.events.push(
            buadive_core::TraceEvent::new(
                1,
                TraceEventKind::ModelThought,
                "Plan Thought",
                "Open MrBeast channel videos directly via fast-path URL.",
            )
            .with_duration(1820),
        );
        demo_run.events.push(
            buadive_core::TraceEvent::new(1, TraceEventKind::ToolCall, "Tool: open_url", "")
                .with_tool(
                    "open_url",
                    serde_json::json!({ "url": "https://www.youtube.com/@MrBeast/videos" }),
                ),
        );
        demo_run.events.push(
            buadive_core::TraceEvent::new(
                1,
                TraceEventKind::ToolResult,
                "Opening youtube.com/@MrBeast (485ms)",
                "Opened URL https://www.youtube.com/@MrBeast/videos",
            )
            .with_duration(485),
        );
        demo_run.events.push(
            buadive_core::TraceEvent::new(
                2,
                TraceEventKind::DomChangeSteer,
                "Live UIA DOM Change",
                "~ window changed: \"Main: MrBeast - YouTube\" (Dia.exe)\n+ e25 text \"MrBeast, verified\"\n+ e26 text \"@MrBeast\"",
            )
            .with_duration(88),
        );
        demo_run.events.push(
            buadive_core::TraceEvent::new(
                2,
                TraceEventKind::RunCompleted,
                "Done",
                "Opened YouTube and navigated to MrBeast's channel videos.",
            )
            .with_duration(6420),
        );
        demo_run.total_ms = Some(6420);
        demo_run.success = Some(true);
        let rid = demo_run.run_id.clone();

        Self {
            deps: None,
            app_handle: None,
            tab: ActiveTab::Timeline,
            goal_edit: TextEdit::new(""),
            custom_test_edit: TextEdit::new("Open Calculator and compute 57 * 8"),
            model_edit: TextEdit::new(&cfg.model),
            hotkey_edit: TextEdit::new(&cfg.hotkeys.toggle_notch),
            openai_key_edit: TextEdit::new(""),
            anthropic_key_edit: TextEdit::new(""),
            gemini_key_edit: TextEdit::new(""),
            live_word_steer: true,
            text_steerer: IncrementalWordSteerer::new(3),
            selected_run_id: Some(rid.clone()),
            toast: None,
            live_status: LiveStatus {
                running: false,
                step: 2,
                goal: "open youtube and go to mrbeast".into(),
                status_text: "Ready · Nemotron 3.5 Streaming · Alt+Shift+Space".into(),
                last_run_id: None,
            },
            voice_ui: VoiceUiState {
                ready: true,
                listening: true,
                mic_name: "Microphone (Brio 105)".into(),
                backend_label: "Nemotron 3.5 Streaming (0.6.0)".into(),
                partial_transcript: String::new(),
                last_heard: "open youtube and go to mrbeast".into(),
                rms_level: 0.012,
                waveform: [0.0; 16],
                last_error: None,
            },
            input_devices: vec![
                "Microphone (Brio 105)".into(),
                "Microphone Array (Intel Smart Sound Technology)".into(),
            ],
            runs: vec![demo_run],
            providers: vec![
                ProviderStatus {
                    kind: ProviderKind::Antigravity,
                    id: "antigravity".into(),
                    label: "Antigravity (agy acp)".into(),
                    short_label: "Antigravity".into(),
                    command: "agy".into(),
                    installed: true,
                    executable_path: Some(r"C:\Users\alish\AppData\Local\agy\bin\agy.EXE".into()),
                    protocol: "acp-stdio (warm)".into(),
                    login_command: "agy acp --login".into(),
                    supports_effort: true,
                    effort_levels: vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()],
                    supports_vision: true,
                    models: vec![
                        ModelInfo {
                            id: "gemini-helium-low".into(),
                            name: "Gemini Helium (Low)".into(),
                            description: "Ultra-fast default".into(),
                        },
                        ModelInfo {
                            id: "gemini-4-neon".into(),
                            name: "Gemini 4 Neon".into(),
                            description: "Balanced reasoning".into(),
                        },
                        ModelInfo {
                            id: "gemini-4-carbon".into(),
                            name: "Gemini 4 Carbon".into(),
                            description: "Deep reasoning".into(),
                        },
                    ],
                    source: "live-acp".into(),
                },
                ProviderStatus {
                    kind: ProviderKind::Codex,
                    id: "codex".into(),
                    label: "OpenAI Codex".into(),
                    short_label: "Codex".into(),
                    command: "codex".into(),
                    installed: true,
                    executable_path: Some(r"C:\Users\alish\AppData\Roaming\npm\codex.cmd".into()),
                    protocol: "app-server".into(),
                    login_command: "codex login".into(),
                    supports_effort: true,
                    effort_levels: vec!["low".into(), "medium".into(), "high".into()],
                    supports_vision: true,
                    models: vec![ModelInfo {
                        id: "gpt-5.4".into(),
                        name: "GPT-5.4".into(),
                        description: "OpenAI Codex flagship".into(),
                    }],
                    source: "live-rpc".into(),
                },
                ProviderStatus {
                    kind: ProviderKind::Claude,
                    id: "claude".into(),
                    label: "Claude Code".into(),
                    short_label: "Claude".into(),
                    command: "claude".into(),
                    installed: true,
                    executable_path: Some(r"C:\Users\alish\AppData\Roaming\npm\claude.cmd".into()),
                    protocol: "stream-json".into(),
                    login_command: "claude auth login".into(),
                    supports_effort: true,
                    effort_levels: vec!["low".into(), "medium".into(), "high".into()],
                    supports_vision: true,
                    models: vec![ModelInfo {
                        id: "claude-sonnet-4-6".into(),
                        name: "Claude Sonnet 4.6".into(),
                        description: "Fast Claude model".into(),
                    }],
                    source: "catalog".into(),
                },
            ],
            discovering_providers: false,
            test_results: vec![
                TestCaseResult {
                    name: "Live Calculator (57 * 8 = 456)".into(),
                    mode: TestMode::Live,
                    passed: true,
                    steps: 2,
                    duration_ms: 11720,
                    details: "Batched Clear + 57*8 + Enter, verified Display is 456 via UIA DOM.".into(),
                    run_id: Some(rid.clone()),
                },
                TestCaseResult {
                    name: "3-Word Mid-Flight Voice Steer (YouTube -> MrBeast)".into(),
                    mode: TestMode::Live,
                    passed: true,
                    steps: 3,
                    duration_ms: 16610,
                    details: "Steered mid-flight after 1.2s; Chromium UIA woke Dia.exe and navigated to @MrBeast/videos.".into(),
                    run_id: Some(rid.clone()),
                },
            ],
            test_running: false,
            cfg_snapshot: cfg,
        }
    }

    fn sync_from_live(&mut self) {
        let Some(ref deps) = self.deps else { return };
        self.live_status = deps.harness.status();
        self.voice_ui = deps.voice.ui_state();
        self.runs = deps.harness.traces.runs();
        if self.selected_run_id.is_none() || self.live_status.running {
            if let Some(last) = self.runs.last() {
                self.selected_run_id = Some(last.run_id.clone());
            }
        }
    }

    fn copy_text(&mut self, payload: &str, label: &str) {
        match arboard::Clipboard::new().and_then(|mut cb| cb.set_text(payload.to_string())) {
            Ok(_) => self.toast = Some(format!("Copied {} to clipboard", label)),
            Err(e) => self.toast = Some(format!("Clipboard error: {}", e)),
        }
    }

    fn handle_goal_changed(&mut self) {
        if !self.live_word_steer {
            return;
        }
        let raw = self.goal_edit.text.clone();
        if let SteerDecision::EmitPartial {
            full,
            delta,
            word_count,
            is_initial,
        } = self.text_steerer.on_partial(&raw, true)
        {
            if is_initial && !self.live_status.running {
                self.launch_goal(full);
            } else if let Some(ref deps) = self.deps {
                deps.hub
                    .send(SteerEvent::text_partial(full, delta, word_count));
            }
        }
    }

    fn submit_goal(&mut self) {
        let raw = self.goal_edit.text.trim().to_string();
        if raw.is_empty() {
            return;
        }
        if let SteerDecision::Finalize {
            full, word_count, ..
        } = self.text_steerer.on_final(&raw)
        {
            if self.live_status.running {
                if let Some(ref deps) = self.deps {
                    deps.hub.send(SteerEvent::text_final(full, word_count));
                }
            } else {
                self.launch_goal(full);
            }
        }
        self.goal_edit = TextEdit::new("");
    }

    fn launch_goal(&mut self, goal: String) {
        let Some(deps) = self.deps.clone() else { return };
        let cfg = deps.config.read().clone();
        self.tab = ActiveTab::Timeline;
        let rt = deps.runtime.clone();
        rt.spawn(async move {
            let _ = deps.harness.run_task(goal, cfg, None).await;
        });
    }

    fn toggle_voice(&mut self) {
        if let Some(ref deps) = self.deps {
            deps.voice.toggle_listening();
            self.voice_ui = deps.voice.ui_state();
        }
    }

    fn select_microphone(&mut self, device: Option<String>) {
        self.cfg_snapshot.voice.input_device = device.clone();
        self.cfg_snapshot.voice.always_listening = true;
        if let Some(ref deps) = self.deps {
            deps.voice.set_input_device(device.clone());
            self.voice_ui = deps.voice.ui_state();
        }
        self.commit_config(true);
        self.toast = Some(format!(
            "Switched mic -> {} (always on)",
            device.as_deref().unwrap_or("System Default")
        ));
    }

    fn refresh_microphones(&mut self) {
        self.input_devices = list_input_devices();
        self.toast = Some(format!("Found {} microphone(s)", self.input_devices.len()));
    }

    fn stop_active(&mut self) {
        if let Some(ref deps) = self.deps {
            deps.hub.request_cancel();
            self.toast = Some("Stopped active task (mic still listening)".into());
        }
    }

    fn commit_config(&mut self, save_to_disk: bool) {
        self.cfg_snapshot.model = self.model_edit.text.trim().to_string();
        self.cfg_snapshot.hotkeys.toggle_notch = self.hotkey_edit.text.trim().to_string();
        self.cfg_snapshot.byok.openai_api_key = self.openai_key_edit.text.trim().to_string();
        self.cfg_snapshot.byok.anthropic_api_key = self.anthropic_key_edit.text.trim().to_string();
        self.cfg_snapshot.byok.gemini_api_key = self.gemini_key_edit.text.trim().to_string();

        if let Some(ref deps) = self.deps {
            *deps.config.write() = self.cfg_snapshot.clone();
        }
        if save_to_disk {
            match self.cfg_snapshot.save() {
                Ok(_) => self.toast = Some("Saved settings to AppData".into()),
                Err(e) => self.toast = Some(format!("Save error: {}", e)),
            }
        }
    }

    fn trigger_provider_discovery(&mut self, live: bool) {
        let Some(deps) = self.deps.clone() else { return };
        let Some(handle) = self.app_handle.clone() else { return };
        self.discovering_providers = true;
        if live {
            self.toast = Some("Probing installed CLIs via ACP / app-server...".into());
        }
        deps.runtime.spawn(async move {
            let list = probe_all_providers(live).await;
            handle.update(move |s, _| {
                s.providers = list;
                s.discovering_providers = false;
                if live {
                    s.toast = Some("Discovered live subscription models".into());
                }
            });
        });
    }

    fn run_deterministic_sandbox(&mut self) {
        let Some(deps) = self.deps.clone() else { return };
        let Some(handle) = self.app_handle.clone() else { return };
        if self.test_running {
            return;
        }
        self.test_running = true;
        let cfg = deps.config.read().clone();
        let rt = deps.runtime.clone();
        rt.spawn(async move {
            let res = run_sandbox_deterministic_tests(&deps.harness, &cfg).await;
            handle.update(move |s, _| {
                s.test_results.extend(res);
                s.test_running = false;
            });
        });
    }

    fn run_single_test(&mut self, name: &'static str, goal: String, mode: TestMode) {
        let Some(deps) = self.deps.clone() else { return };
        let Some(handle) = self.app_handle.clone() else { return };
        if self.test_running {
            return;
        }
        self.test_running = true;
        let cfg = deps.config.read().clone();
        let rt = deps.runtime.clone();
        rt.spawn(async move {
            let res = run_test_case(&deps.harness, &cfg, name, goal, mode).await;
            handle.update(move |s, _| {
                s.test_results.push(res);
                s.test_running = false;
                s.sync_from_live();
            });
        });
    }
}

fn dark_obsidian_kit() -> Kit {
    let mut k = rune_theme_opencode::kit(true).clone();
    k.c.page = bg_void();
    k.c.bg_base = bg_surface();
    k.c.bg_deep = bg_code();
    k.c.layer_01 = bg_surface();
    k.c.layer_02 = bg_elevated();
    k.c.layer_03 = bg_hover();
    k.c.layer_04 = Color::srgb(0x212736);
    k.c.bg_button_neutral = bg_elevated();
    k.c.bg_contrast = Color::srgb(0xECF2FA);
    k.c.text_contrast = Color::srgb(0x050608);
    k.c.icon_contrast = Color::srgb(0x050608);
    k.c.border_muted = Color::srgb(0x161A24);
    k.c.border_base = border_subtle();
    k.c.border_strong = border_strong();
    k.c.border_focus = accent_cyan();
    k.c.text_base = text_primary();
    k.c.text_muted = text_muted();
    k.c.text_faint = text_dim();
    k.c.bg_accent = accent_cyan();
    k.c.text_accent = accent_cyan();
    k.c.icon_base = text_primary();
    k.c.icon_muted = text_muted();
    k.c.icon_accent = accent_cyan();
    k
}

pub fn view(s: &CompanionState, _cx: &mut Cx<CompanionState>) -> El {
    let k = dark_obsidian_kit();

    let body = row()
        .w_full()
        .h_full()
        .fill(bg_void())
        .child(build_sidebar(s, &k))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .h_full()
                .child(build_top_composer(s, &k))
                .child(el().w_full().h(1.0).fill(border_subtle()))
                .child(match s.tab {
                    ActiveTab::Timeline => build_timeline_pane(s, &k),
                    ActiveTab::Models => build_models_pane(s, &k),
                    ActiveTab::Tests => build_tests_pane(s, &k),
                }),
        );

    body
}

fn build_sidebar(s: &CompanionState, k: &Kit) -> El {
    let status_dot = if s.voice_ui.listening {
        accent_cyan()
    } else if s.live_status.running {
        accent_blue()
    } else {
        accent_green()
    };

    let brand = row()
        .w_full()
        .px(16.0)
        .pt(18.0)
        .pb(14.0)
        .gap(10.0)
        .items_center()
        .child(
            row()
                .size(26.0, 26.0)
                .radius(7.0)
                .center()
                .fill(accent_cyan().alpha(0.14))
                .border(1.0, accent_cyan().alpha(0.38))
                .child(icon(&ICON_SPARK, 13.0).color(accent_cyan())),
        )
        .child(
            col()
                .gap(1.0)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .child(
                    text("BUADive")
                        .font(TextStyle::new(14.5, 600.0).lh(18.0))
                        .color(text_primary()),
                )
                .child(
                    text(s.cfg_snapshot.model_pill_label())
                        .font(TextStyle::new(11.0, 500.0).lh(14.0))
                        .color(text_muted())
                        .truncate(),
                ),
        )
        .child(el().size(7.0, 7.0).radius(3.5).fill(status_dot));

    let nav_item = |label: &'static str, ic: &'static Icon, tab: ActiveTab, key: &'static str| {
        let active = s.tab == tab;
        row()
            .key(key)
            .w_full()
            .h(34.0)
            .px(12.0)
            .gap(10.0)
            .items_center()
            .radius(7.0)
            .fill(if active { bg_elevated() } else { Color::TRANSPARENT })
            .border(1.0, if active { border_strong() } else { Color::TRANSPARENT })
            .hover(bg_hover())
            .on_press(move |s: &mut CompanionState| s.tab = tab)
            .child(icon(ic, 14.0).color(if active { accent_cyan() } else { text_muted() }))
            .child(
                text(label)
                    .font(TextStyle::new(13.0, if active { 600.0 } else { 400.0 }).lh(16.0))
                    .color(if active { text_primary() } else { text_muted() }),
            )
    };

    let nav = col()
        .w_full()
        .px(10.0)
        .gap(3.0)
        .child(nav_item("Timeline", &ICON_TIMELINE, ActiveTab::Timeline, "nav-timeline"))
        .child(nav_item("Models & BYOS", &ICON_MODELS, ActiveTab::Models, "nav-models"))
        .child(nav_item("Test Runner", &ICON_TESTS, ActiveTab::Tests, "nav-tests"));

    // Recent Runs list
    let mut runs_list = col().w_full().gap(4.0);
    if s.runs.is_empty() {
        runs_list = runs_list.child(
            text("No runs yet. Type above or press Alt+Shift+Space to speak.")
                .font(TextStyle::new(11.5, 400.0).lh(16.0))
                .color(text_dim())
                .wrap()
                .px(6.0)
                .py(8.0),
        );
    } else {
        for run in s.runs.iter().rev().take(24) {
            let rid = run.run_id.clone();
            let selected = s.selected_run_id.as_deref() == Some(run.run_id.as_str());
            let dot = match run.success {
                Some(true) => accent_green(),
                Some(false) => accent_red(),
                None => accent_cyan(),
            };
            let meta = format!("{} · {}ms", short_model(&run.model), run.total_ms.unwrap_or(0));
            runs_list = runs_list.child(
                col()
                    .key(format!("run-{}", run.run_id))
                    .w_full()
                    .px(10.0)
                    .py(8.0)
                    .gap(3.0)
                    .radius(7.0)
                    .fill(if selected { bg_elevated() } else { Color::TRANSPARENT })
                    .border(
                        1.0,
                        if selected {
                            accent_cyan().alpha(0.32)
                        } else {
                            Color::TRANSPARENT
                        },
                    )
                    .hover(bg_hover())
                    .on_press(move |s: &mut CompanionState| {
                        s.selected_run_id = Some(rid.clone());
                        s.tab = ActiveTab::Timeline;
                    })
                    .child(
                        row()
                            .w_full()
                            .gap(7.0)
                            .items_center()
                            .child(el().size(6.0, 6.0).radius(3.0).fill(dot))
                            .child(
                                text(truncate(&run.goal, 26))
                                    .font(TextStyle::new(12.2, 500.0).lh(15.0))
                                    .color(if selected { text_primary() } else { text_muted() })
                                    .truncate()
                                    .grow(1.0)
                                    .shrink()
                                    .min_w(0.0),
                            ),
                    )
                    .child(
                        text(meta)
                            .font(TextStyle::new(10.5, 400.0).lh(13.0).mono())
                            .color(text_dim())
                            .pl(13.0)
                            .truncate(),
                    ),
            );
        }
    }

    let footer = col()
        .w_full()
        .px(14.0)
        .py(12.0)
        .gap(5.0)
        .fill(bg_void())
        .border_sides([1.0, 0.0, 0.0, 0.0], border_subtle())
        .child(
            row()
                .w_full()
                .gap(6.0)
                .items_center()
                .child(
                    el().size(6.0, 6.0).radius(3.0).fill(if s.voice_ui.ready {
                        accent_green()
                    } else {
                        accent_amber()
                    }),
                )
                .child(
                    text(if s.voice_ui.listening {
                        "Always Listening · Nemotron"
                    } else if s.voice_ui.ready {
                        "Mic Muted · Click Voice"
                    } else {
                        "Text Steering Mode"
                    })
                    .font(TextStyle::new(11.0, 500.0).lh(14.0))
                    .color(if s.voice_ui.listening {
                        accent_cyan()
                    } else {
                        text_muted()
                    })
                    .truncate(),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .items_center()
                .child(
                    text("Notch Hotkey")
                        .font(TextStyle::new(10.5, 400.0).lh(13.0))
                        .color(text_dim()),
                )
                .child(
                    row()
                        .px(6.0)
                        .py(2.0)
                        .radius(4.0)
                        .fill(bg_elevated())
                        .border(1.0, border_subtle())
                        .child(
                            text(s.cfg_snapshot.hotkeys.toggle_notch.clone())
                                .font(TextStyle::new(10.0, 500.0).lh(12.0).mono())
                                .color(text_muted()),
                        ),
                ),
        );

    let _ = k;
    col()
        .w(248.0)
        .h_full()
        .fill(bg_sidebar())
        .border_sides([0.0, 1.0, 0.0, 0.0], border_subtle())
        .child(brand)
        .child(nav)
        .child(el().w_full().h(1.0).my(12.0).fill(border_subtle()))
        .child(
            text("RECENT RUNS")
                .font(TextStyle::new(10.0, 600.0).lh(12.0).tracking(0.8))
                .color(text_dim())
                .px(16.0)
                .pb(6.0),
        )
        .child(
            runs_list
                .px(8.0)
                .grow(1.0)
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec::default()),
        )
        .child(footer)
}

fn build_top_composer(s: &CompanionState, k: &Kit) -> El {
    let run_skin = ButtonSkin::for_variant(k, ButtonVariant::Contrast)
        .fill(accent_cyan())
        .ink(Color::srgb(0x05070B))
        .icon(Color::srgb(0x05070B));

    let mic_skin = if s.voice_ui.listening {
        ButtonSkin::for_variant(k, ButtonVariant::Contrast)
            .fill(accent_cyan().alpha(0.18))
            .ink(accent_cyan())
            .icon(accent_cyan())
            .ring(Some((1.0, accent_cyan())))
    } else {
        ButtonSkin::for_variant(k, ButtonVariant::Neutral)
            .fill(bg_elevated())
            .ink(text_primary())
            .icon(text_muted())
            .ring(Some((1.0, border_subtle())))
    };

    let input = TextInput::new(&s.goal_edit)
        .width(None)
        .height(36.0)
        .placeholder("Ask BUADive to control Windows (steers live every 3 words)...")
        .on_edit(|s: &mut CompanionState| &mut s.goal_edit)
        .on_change(|s: &mut CompanionState, _| s.handle_goal_changed())
        .on_submit(|s: &mut CompanionState, _| s.submit_goal())
        .build(k)
        .label("Command prompt");

    let run_btn = Button::new("Run")
        .control_size(ControlSize::Large)
        .skin(run_skin)
        .on_press(|s: &mut CompanionState| s.submit_goal())
        .build(k)
        .key("btn-run");

    let mic_btn = Button::new(if s.voice_ui.listening { "Listening" } else { "Mic Muted" })
        .icon(&ICON_MIC)
        .control_size(ControlSize::Large)
        .skin(mic_skin)
        .on_press(|s: &mut CompanionState| s.toggle_voice())
        .build(k)
        .key("btn-voice");

    let mut top_row = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(el().grow(1.0).shrink().min_w(0.0).child(input))
        .child(run_btn)
        .child(mic_btn);

    if s.live_status.running {
        let stop_btn = Button::new("Stop")
            .icon(&ICON_STOP)
            .variant(ButtonVariant::Danger)
            .control_size(ControlSize::Large)
            .on_press(|s: &mut CompanionState| s.stop_active())
            .build(k)
            .key("btn-stop");
        top_row = top_row.child(stop_btn);
    }

    top_row = top_row.child(
        row()
            .pl(6.0)
            .gap(6.0)
            .items_center()
            .child(
                Switch::new(s.live_word_steer)
                    .key("sw-3word")
                    .label("3-Word Live")
                    .track_on_color(accent_cyan())
                    .on_toggle(|s: &mut CompanionState| s.live_word_steer = !s.live_word_steer)
                    .build(k),
            ),
    );

    // Subtle live status strip (error / live transcript / agent step / always-listening status)
    let has_voice_err = s.voice_ui.last_error.is_some();
    let status_text = if let Some(ref err) = s.voice_ui.last_error {
        err.clone()
    } else if s.voice_ui.listening && !s.voice_ui.partial_transcript.is_empty() {
        format!("Hearing live: \"{}\"", s.voice_ui.partial_transcript)
    } else if s.live_status.running && !s.live_status.status_text.is_empty() {
        s.live_status.status_text.clone()
    } else if s.voice_ui.listening {
        if !s.voice_ui.last_heard.is_empty() {
            format!(
                "Always listening ({}) · Last heard: \"{}\"",
                if s.voice_ui.mic_name.is_empty() { "Mic" } else { &s.voice_ui.mic_name },
                s.voice_ui.last_heard
            )
        } else {
            format!(
                "Always listening ({}) · Speak anytime (steers every 3 words) · {}",
                if s.voice_ui.mic_name.is_empty() { "Mic" } else { &s.voice_ui.mic_name },
                s.cfg_snapshot.hotkeys.toggle_notch
            )
        }
    } else if !s.live_status.status_text.is_empty() {
        s.live_status.status_text.clone()
    } else {
        format!(
            "Mic muted · {} · Press {} or click Mic Muted to listen",
            s.voice_ui.backend_label, s.cfg_snapshot.hotkeys.toggle_notch
        )
    };

    let mut status_bar = row().w_full().items_center().gap(8.0);
    if s.live_status.running {
        status_bar = status_bar.child(Spinner::new().size(13.0).color(accent_cyan()).build(k));
    } else if s.voice_ui.listening {
        let dot_color = if s.voice_ui.rms_level > 0.004 {
            accent_cyan()
        } else {
            accent_green()
        };
        status_bar = status_bar.child(el().size(7.0, 7.0).radius(3.5).fill(dot_color));
    }
    status_bar = status_bar
        .child(
            text(status_text)
                .font(TextStyle::new(11.5, 400.0).lh(15.0))
                .color(if has_voice_err {
                    accent_red()
                } else if !s.voice_ui.partial_transcript.is_empty() || s.live_status.running {
                    accent_cyan()
                } else {
                    text_muted()
                })
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        );

    if let Some(ref toast) = s.toast {
        status_bar = status_bar.child(
            row()
                .px(8.0)
                .py(2.0)
                .radius(5.0)
                .fill(accent_green().alpha(0.14))
                .border(1.0, accent_green().alpha(0.35))
                .child(
                    text(toast.clone())
                        .font(TextStyle::new(11.0, 500.0).lh(14.0))
                        .color(accent_green()),
                ),
        );
    }

    col()
        .w_full()
        .px(20.0)
        .py(14.0)
        .gap(8.0)
        .fill(bg_sidebar())
        .child(top_row)
        .child(status_bar)
}

fn build_timeline_pane(s: &CompanionState, k: &Kit) -> El {
    let selected = s
        .selected_run_id
        .as_deref()
        .and_then(|id| s.runs.iter().find(|r| r.run_id == id))
        .or_else(|| s.runs.last());

    let Some(run) = selected else {
        return col()
            .grow(1.0)
            .w_full()
            .center()
            .gap(10.0)
            .child(
                row()
                    .size(44.0, 44.0)
                    .radius(12.0)
                    .center()
                    .fill(bg_surface())
                    .border(1.0, border_subtle())
                    .child(icon(&ICON_SPARK, 20.0).color(accent_cyan())),
            )
            .child(
                text("Ready for your command")
                    .font(TextStyle::new(16.0, 600.0).lh(20.0))
                    .color(text_primary()),
            )
            .child(
                text("Type in the bar above or press Alt+Shift+Space to speak — BUADive steers live every 3 words.")
                    .font(TextStyle::new(12.5, 400.0).lh(18.0))
                    .color(text_muted()),
            );
    };

    let md_export = run.to_markdown();
    let json_export = run.to_json_pretty();

    let header = row()
        .w_full()
        .px(24.0)
        .py(16.0)
        .gap(12.0)
        .items_center()
        .fill(bg_void())
        .border_sides([0.0, 0.0, 1.0, 0.0], border_subtle())
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(5.0)
                .child(
                    text(run.goal.clone())
                        .font(TextStyle::new(15.5, 600.0).lh(20.0))
                        .color(text_primary())
                        .truncate(),
                )
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(pill_badge(
                            &format!("{} · {}", run.provider, run.model),
                            accent_cyan(),
                        ))
                        .child(pill_badge(
                            &format!("effort: {}", run.reasoning_effort),
                            text_muted(),
                        ))
                        .child(pill_badge(
                            &format!("{} events", run.events.len()),
                            text_muted(),
                        ))
                        .child(pill_badge(
                            &format!("{} ms", run.total_ms.unwrap_or(0)),
                            accent_green(),
                        )),
                ),
        )
        .child(
            Button::new("Copy MD")
                .icon(&ICON_COPY)
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Regular)
                .on_press(move |s: &mut CompanionState| s.copy_text(&md_export, "Markdown trace"))
                .build(k)
                .key("btn-copy-md"),
        )
        .child(
            Button::new("Copy JSON")
                .icon(&ICON_COPY)
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Regular)
                .on_press(move |s: &mut CompanionState| s.copy_text(&json_export, "JSON trace"))
                .build(k)
                .key("btn-copy-json"),
        );

    let mut feed = col().w_full().px(24.0).py(16.0).gap(10.0);
    for (idx, ev) in run.events.iter().enumerate() {
        let (accent, tag) = match ev.kind {
            TraceEventKind::WordSteer | TraceEventKind::UserUtterance => (accent_cyan(), "3-WORD STEER"),
            TraceEventKind::DomChangeSteer => (accent_amber(), "DOM EVENT"),
            TraceEventKind::DomSnapshot => (text_muted(), "UIA DOM"),
            TraceEventKind::ModelThought => (accent_violet(), "THOUGHT"),
            TraceEventKind::ToolCall => (accent_blue(), "TOOL CALL"),
            TraceEventKind::ToolResult => (accent_green(), "RESULT"),
            TraceEventKind::Error => (accent_red(), "ERROR"),
            TraceEventKind::RunCompleted => (accent_green(), "COMPLETED"),
            TraceEventKind::RunCancelled => (accent_red(), "CANCELLED"),
            _ => (text_muted(), "INFO"),
        };

        let step_md = ev.to_markdown();
        let copy_lbl = format!("Step {} {}", ev.step, tag);
        let time_str = ev.timestamp.format("%H:%M:%S%.3f").to_string();

        let mut card_inner = col()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .px(14.0)
            .py(11.0)
            .gap(6.0)
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .items_center()
                    .child(pill_badge(&format!("S{} · {}", ev.step, tag), accent))
                    .child(
                        text(ev.title.clone())
                            .font(TextStyle::new(13.0, 600.0).lh(17.0))
                            .color(text_primary())
                            .truncate()
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0),
                    )
                    .child(
                        text(match ev.duration_ms {
                            Some(ms) => format!("{}ms · {}", ms, time_str),
                            None => time_str,
                        })
                        .font(TextStyle::new(11.0, 400.0).lh(14.0).mono())
                        .color(text_dim()),
                    )
                    .child(
                        Button::new("Copy")
                            .variant(ButtonVariant::GhostMuted)
                            .control_size(ControlSize::Small)
                            .on_press(move |s: &mut CompanionState| s.copy_text(&step_md, &copy_lbl))
                            .build(k)
                            .key(format!("copy-ev-{idx}")),
                    ),
            );

        if let Some(ref args) = ev.tool_args {
            let pretty = serde_json::to_string_pretty(args).unwrap_or_default();
            card_inner = card_inner.child(code_block(&pretty, accent_blue()));
        }

        if !ev.content.trim().is_empty() {
            let is_code = matches!(
                ev.kind,
                TraceEventKind::DomSnapshot | TraceEventKind::DomChangeSteer
            );
            if is_code {
                card_inner = card_inner.child(code_block(ev.content.trim(), text_muted()));
            } else {
                card_inner = card_inner.child(
                    text(ev.content.trim().to_string())
                        .font(TextStyle::new(12.5, 400.0).lh(18.0))
                        .color(text_primary().alpha(0.9))
                        .wrap(),
                );
            }
        }

        let card = row()
            .key(format!("ev-card-{}", ev.id))
            .w_full()
            .radius(9.0)
            .fill(bg_surface())
            .border(1.0, border_subtle())
            .clip_rounded(9.0)
            .child(el().w(3.0).h_full().fill(accent))
            .child(card_inner);

        feed = feed.child(card);
    }

    col()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .w_full()
        .child(header)
        .child(
            feed.grow(1.0)
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec::default()),
        )
}

fn build_models_pane(s: &CompanionState, k: &Kit) -> El {
    let effort_idx = match s.cfg_snapshot.reasoning_effort {
        ReasoningEffort::Low => 0,
        ReasoningEffort::Medium => 1,
        ReasoningEffort::High => 2,
        ReasoningEffort::XHigh => 3,
    };

    let header = row()
        .w_full()
        .items_center()
        .justify_between()
        .child(
            col()
                .gap(2.0)
                .child(
                    text("Models, Subscriptions & Steering")
                        .font(TextStyle::new(17.0, 600.0).lh(22.0))
                        .color(text_primary()),
                )
                .child(
                    text("BUABot / T3 Code multi-subscription BYOS roster with persistent warm ACP sessions.")
                        .font(TextStyle::new(12.5, 400.0).lh(17.0))
                        .color(text_muted()),
                ),
        )
        .child(
            row()
                .gap(8.0)
                .child(
                    Button::new(if s.discovering_providers {
                        "Discovering..."
                    } else {
                        "Discover Live Models"
                    })
                    .disabled(s.discovering_providers)
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut CompanionState| s.trigger_provider_discovery(true))
                    .build(k)
                    .key("btn-discover"),
                )
                .child(
                    Button::new("Save Settings")
                        .variant(ButtonVariant::Contrast)
                        .control_size(ControlSize::Regular)
                        .on_press(|s: &mut CompanionState| s.commit_config(true))
                        .build(k)
                        .key("btn-save"),
                ),
        );

    // Active Provider chips
    let mut prov_chips = row().w_full().flex_wrap().gap(6.0);
    for p in ProviderKind::all() {
        let active = s.cfg_snapshot.provider == *p;
        let pk = p.clone();
        prov_chips = prov_chips.child(
            row()
                .key(format!("prov-{}", p.id()))
                .px(11.0)
                .py(6.0)
                .radius(7.0)
                .fill(if active {
                    accent_cyan().alpha(0.14)
                } else {
                    bg_elevated()
                })
                .border(
                    1.0,
                    if active {
                        accent_cyan().alpha(0.55)
                    } else {
                        border_subtle()
                    },
                )
                .hover(bg_hover())
                .on_press(move |s: &mut CompanionState| {
                    s.cfg_snapshot.provider = pk.clone();
                    if let Some(found) = s.providers.iter().find(|st| st.kind == pk) {
                        if let Some(first) = found.models.first() {
                            s.cfg_snapshot.model = first.id.clone();
                            s.model_edit = TextEdit::new(&first.id);
                        }
                    }
                    s.commit_config(false);
                })
                .child(
                    text(p.short_name())
                        .font(TextStyle::new(12.0, if active { 600.0 } else { 400.0 }).lh(15.0))
                        .color(if active { accent_cyan() } else { text_muted() }),
                ),
        );
    }

    // Quick-pick models for active provider
    let mut model_chips = row().w_full().flex_wrap().gap(6.0);
    if let Some(active_st) = s.providers.iter().find(|p| p.kind == s.cfg_snapshot.provider) {
        for m in active_st.models.iter().take(14) {
            let selected = s.cfg_snapshot.model == m.id;
            let mid = m.id.clone();
            model_chips = model_chips.child(
                row()
                    .key(format!("mod-{}", m.id))
                    .px(9.0)
                    .py(5.0)
                    .radius(6.0)
                    .fill(if selected { bg_hover() } else { bg_code() })
                    .border(
                        1.0,
                        if selected {
                            accent_cyan().alpha(0.6)
                        } else {
                            border_subtle()
                        },
                    )
                    .hover(bg_hover())
                    .on_press(move |s: &mut CompanionState| {
                        s.cfg_snapshot.model = mid.clone();
                        s.model_edit = TextEdit::new(&mid);
                        s.commit_config(false);
                    })
                    .child(
                        text(m.name.clone())
                            .font(TextStyle::new(11.5, if selected { 600.0 } else { 400.0 }).lh(14.0))
                            .color(if selected { text_primary() } else { text_muted() }),
                    ),
            );
        }
    }

    let active_card = section_card(
        "Active Model & Reasoning Effort",
        col()
            .w_full()
            .gap(12.0)
            .child(prov_chips)
            .child(
                row()
                    .w_full()
                    .gap(12.0)
                    .items_center()
                    .child(
                        col()
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .gap(4.0)
                            .child(field_label("Model ID"))
                            .child(
                                TextInput::new(&s.model_edit)
                                    .width(None)
                                    .on_edit(|s: &mut CompanionState| &mut s.model_edit)
                                    .on_blur(|s: &mut CompanionState, _| s.commit_config(false))
                                    .build(k)
                                    .label("Model ID"),
                            ),
                    )
                    .child(
                        col()
                            .gap(4.0)
                            .child(field_label("Reasoning Effort"))
                            .child(
                                SegmentedControl::new(&["Low", "Medium", "High", "XHigh"], Some(effort_idx))
                                    .key("seg-effort")
                                    .fit()
                                    .on_pick(|s: &mut CompanionState, idx: usize, _| {
                                        s.cfg_snapshot.reasoning_effort = match idx {
                                            0 => ReasoningEffort::Low,
                                            1 => ReasoningEffort::Medium,
                                            2 => ReasoningEffort::High,
                                            _ => ReasoningEffort::XHigh,
                                        };
                                        s.commit_config(false);
                                    })
                                    .build(k),
                            ),
                    ),
            )
            .child(model_chips),
    );

    // Subscription CLI roster table (aligned fixed columns, zero overlap)
    let mut roster = col().w_full().gap(6.0);
    for p in &s.providers {
        let badge_color = if p.installed { accent_green() } else { text_dim() };
        roster = roster.child(
            row()
                .key(format!("roster-{}", p.id))
                .w_full()
                .px(12.0)
                .py(9.0)
                .radius(7.0)
                .fill(bg_code())
                .border(1.0, border_subtle())
                .items_center()
                .gap(12.0)
                .child(
                    text(p.label.clone())
                        .font(TextStyle::new(12.5, 500.0).lh(16.0))
                        .color(text_primary())
                        .w(168.0)
                        .truncate(),
                )
                .child(
                    row()
                        .w(78.0)
                        .child(pill_badge(
                            if p.installed { "Ready" } else { "Not Found" },
                            badge_color,
                        )),
                )
                .child(
                    text(format!("{} · {} models ({})", p.protocol, p.models.len(), p.source))
                        .font(TextStyle::new(11.5, 400.0).lh(15.0).mono())
                        .color(text_muted())
                        .w(265.0)
                        .truncate(),
                )
                .child(
                    text(
                        p.executable_path
                            .clone()
                            .unwrap_or_else(|| p.login_command.clone()),
                    )
                    .font(TextStyle::new(11.0, 400.0).lh(14.0).mono())
                    .color(text_dim())
                    .truncate()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0),
                ),
        );
    }

    let roster_card = section_card("Installed Subscription CLIs (BYOS)", roster);

    // Microphone & Always-On Voice selector card
    let mut mic_chips = row().w_full().flex_wrap().gap(6.0);
    let default_selected = self_mic_matches(&s.cfg_snapshot.voice.input_device, None);
    mic_chips = mic_chips.child(
        row()
            .key("mic-default")
            .px(11.0)
            .py(6.0)
            .radius(7.0)
            .fill(if default_selected {
                accent_cyan().alpha(0.14)
            } else {
                bg_elevated()
            })
            .border(
                1.0,
                if default_selected {
                    accent_cyan().alpha(0.55)
                } else {
                    border_subtle()
                },
            )
            .hover(bg_hover())
            .on_press(|s: &mut CompanionState| s.select_microphone(None))
            .child(
                text("System Default")
                    .font(TextStyle::new(12.0, if default_selected { 600.0 } else { 400.0 }).lh(15.0))
                    .color(if default_selected { accent_cyan() } else { text_muted() }),
            ),
    );
    for (idx, dev) in s.input_devices.iter().enumerate() {
        let selected = self_mic_matches(&s.cfg_snapshot.voice.input_device, Some(dev.as_str()));
        let dev_clone = dev.clone();
        mic_chips = mic_chips.child(
            row()
                .key(format!("mic-dev-{idx}"))
                .px(11.0)
                .py(6.0)
                .radius(7.0)
                .fill(if selected {
                    accent_cyan().alpha(0.14)
                } else {
                    bg_elevated()
                })
                .border(
                    1.0,
                    if selected {
                        accent_cyan().alpha(0.55)
                    } else {
                        border_subtle()
                    },
                )
                .hover(bg_hover())
                .on_press(move |s: &mut CompanionState| s.select_microphone(Some(dev_clone.clone())))
                .child(
                    text(dev.clone())
                        .font(TextStyle::new(12.0, if selected { 600.0 } else { 400.0 }).lh(15.0))
                        .color(if selected { accent_cyan() } else { text_muted() }),
                ),
        );
    }

    let mic_level_pct = (s.voice_ui.rms_level * 1800.0).clamp(4.0, 140.0);
    let voice_card = section_card(
        "Microphone & Always-On Voice (Nemotron 3.5 + Silero Neural VAD)",
        col()
            .w_full()
            .gap(10.0)
            .child(
                row()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(10.0)
                    .child(
                        row()
                            .gap(8.0)
                            .items_center()
                            .child(pill_badge(
                                if s.voice_ui.listening { "ALWAYS ON" } else { "MUTED" },
                                if s.voice_ui.listening { accent_green() } else { accent_amber() },
                            ))
                            .child(
                                text(if s.voice_ui.mic_name.is_empty() {
                                    "Waiting for microphone...".to_string()
                                } else {
                                    format!("Active: {}", s.voice_ui.mic_name)
                                })
                                .font(TextStyle::new(12.0, 500.0).lh(15.0))
                                .color(text_primary())
                                .truncate(),
                            )
                            .child(
                                row()
                                    .w(140.0)
                                    .h(6.0)
                                    .radius(3.0)
                                    .fill(bg_code())
                                    .border(1.0, border_subtle())
                                    .clip_rounded(3.0)
                                    .child(el().w(mic_level_pct).h_full().fill(accent_cyan())),
                            ),
                    )
                    .child(
                        Button::new("Refresh Mics")
                            .variant(ButtonVariant::GhostMuted)
                            .control_size(ControlSize::Small)
                            .on_press(|s: &mut CompanionState| s.refresh_microphones())
                            .build(k)
                            .key("btn-refresh-mics"),
                    ),
            )
            .child(mic_chips)
            .child(toggle_row(
                "Keep Microphone Always On (Auto-Start)",
                "Auto-starts on launch and stays continuously listening across commands until you click Listening to mute",
                s.cfg_snapshot.voice.always_listening,
                "sw-always-listen",
                |s: &mut CompanionState| {
                    s.cfg_snapshot.voice.always_listening = !s.cfg_snapshot.voice.always_listening;
                    if s.cfg_snapshot.voice.always_listening {
                        if let Some(ref deps) = s.deps {
                            deps.voice.start_listening();
                        }
                    } else if let Some(ref deps) = s.deps {
                        deps.voice.stop_listening();
                    }
                    s.commit_config(true);
                },
                k,
            )),
    );

    // Runtime Toggles + Hotkey + BYOK card
    let toggles_card = section_card(
        "Runtime, Cursor & BYOK Keys",
        col()
            .w_full()
            .gap(10.0)
            .child(toggle_row(
                "Animated Skydive Agent Cursor Overlay",
                "Glowing cobalt cursor glide, click ripple, and floating action pill",
                s.cfg_snapshot.animate_cursor,
                "sw-cursor",
                |s: &mut CompanionState| {
                    s.cfg_snapshot.animate_cursor = !s.cfg_snapshot.animate_cursor;
                    s.commit_config(false);
                },
                k,
            ))
            .child(toggle_row(
                "Real-Time Windows DOM-Change Steering",
                "Safe out-of-context WinEvent hooks attached only while a task runs",
                s.cfg_snapshot.dom_event_steering,
                "sw-dom",
                |s: &mut CompanionState| {
                    s.cfg_snapshot.dom_event_steering = !s.cfg_snapshot.dom_event_steering;
                    s.commit_config(false);
                },
                k,
            ))
            .child(toggle_row(
                "Human Mouse Override & Esc Emergency Stop",
                "Immediately aborts automation if you move the mouse decisively or press Esc",
                s.cfg_snapshot.human_override_enabled,
                "sw-override",
                |s: &mut CompanionState| {
                    s.cfg_snapshot.human_override_enabled = !s.cfg_snapshot.human_override_enabled;
                    s.commit_config(false);
                },
                k,
            ))
            .child(
                row()
                    .w_full()
                    .gap(12.0)
                    .pt(6.0)
                    .child(
                        col()
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .gap(4.0)
                            .child(field_label("Dynamic Notch Global Hotkey"))
                            .child(
                                TextInput::new(&s.hotkey_edit)
                                    .width(None)
                                    .on_edit(|s: &mut CompanionState| &mut s.hotkey_edit)
                                    .on_blur(|s: &mut CompanionState, _| s.commit_config(false))
                                    .build(k)
                                    .label("Dynamic Notch Hotkey"),
                            ),
                    )
                    .child(
                        col()
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .gap(4.0)
                            .child(field_label("OpenAI BYOK Key (Optional)"))
                            .child(
                                TextInput::new(&s.openai_key_edit)
                                    .secure()
                                    .width(None)
                                    .placeholder("sk-...")
                                    .on_edit(|s: &mut CompanionState| &mut s.openai_key_edit)
                                    .on_blur(|s: &mut CompanionState, _| s.commit_config(false))
                                    .build(k)
                                    .label("OpenAI BYOK Key"),
                            ),
                    ),
            )
            .child(
                row()
                    .w_full()
                    .gap(12.0)
                    .child(
                        col()
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .gap(4.0)
                            .child(field_label("Anthropic BYOK Key (Optional)"))
                            .child(
                                TextInput::new(&s.anthropic_key_edit)
                                    .secure()
                                    .width(None)
                                    .placeholder("sk-ant-...")
                                    .on_edit(|s: &mut CompanionState| &mut s.anthropic_key_edit)
                                    .on_blur(|s: &mut CompanionState, _| s.commit_config(false))
                                    .build(k)
                                    .label("Anthropic BYOK Key"),
                            ),
                    )
                    .child(
                        col()
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .gap(4.0)
                            .child(field_label("Gemini BYOK Key (Optional)"))
                            .child(
                                TextInput::new(&s.gemini_key_edit)
                                    .secure()
                                    .width(None)
                                    .placeholder("AIza...")
                                    .on_edit(|s: &mut CompanionState| &mut s.gemini_key_edit)
                                    .on_blur(|s: &mut CompanionState, _| s.commit_config(false))
                                    .build(k)
                                    .label("Gemini BYOK Key"),
                            ),
                    ),
            ),
    );

    col()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .w_full()
        .px(24.0)
        .py(20.0)
        .gap(16.0)
        .scroll(ScrollSpec::default())
        .child(header)
        .child(voice_card)
        .child(active_card)
        .child(roster_card)
        .child(toggles_card)
}

fn build_tests_pane(s: &CompanionState, k: &Kit) -> El {
    let busy = s.test_running;
    let header = row()
        .w_full()
        .items_center()
        .justify_between()
        .child(
            col()
                .gap(2.0)
                .child(
                    text("Test Runner & Benchmarks")
                        .font(TextStyle::new(17.0, 600.0).lh(22.0))
                        .color(text_primary()),
                )
                .child(
                    text("Verify native UIA extraction, animated cursor, 480p/720p screenshots, and Gemini Helium (Low) latency.")
                        .font(TextStyle::new(12.5, 400.0).lh(17.0))
                        .color(text_muted()),
                ),
        )
        .child(
            Button::new("Clear Results")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut CompanionState| s.test_results.clear())
                .build(k)
                .key("btn-clear-tests"),
        );

    let suite_row = row()
        .w_full()
        .flex_wrap()
        .gap(8.0)
        .child(
            Button::new("1. Sandbox UIA (Deterministic)")
                .disabled(busy)
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Large)
                .on_press(|s: &mut CompanionState| s.run_deterministic_sandbox())
                .build(k)
                .key("btn-t1"),
        )
        .child(
            Button::new("2. Sandbox End-to-End (LLM)")
                .disabled(busy)
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Large)
                .on_press(|s: &mut CompanionState| {
                    s.run_single_test(
                        "Sandbox End-to-End (LLM)",
                        "In the BUADive Sandbox Target window, type 'Hello Rune' into the text box, click Submit Query, toggle Enable Turbo, and click Increment Counter, then call done.".into(),
                        TestMode::Sandbox,
                    );
                })
                .build(k)
                .key("btn-t2"),
        )
        .child(
            Button::new("3. Live: Calculator (57 * 8)")
                .disabled(busy)
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Large)
                .on_press(|s: &mut CompanionState| {
                    s.run_single_test(
                        "Live Calculator 57*8",
                        "Open Calculator and compute 57 * 8, then report the result.".into(),
                        TestMode::Live,
                    );
                })
                .build(k)
                .key("btn-t3"),
        )
        .child(
            Button::new("4. Live: YouTube -> MrBeast")
                .disabled(busy)
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Large)
                .on_press(|s: &mut CompanionState| {
                    s.run_single_test(
                        "Live YouTube MrBeast",
                        "Open YouTube and go directly to MrBeast's channel videos.".into(),
                        TestMode::Live,
                    );
                })
                .build(k)
                .key("btn-t4"),
        );

    let custom_bar = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(
            el().grow(1.0).shrink().min_w(0.0).child(
                TextInput::new(&s.custom_test_edit)
                    .width(None)
                    .placeholder("Custom live desktop benchmark prompt...")
                    .on_edit(|s: &mut CompanionState| &mut s.custom_test_edit)
                    .build(k)
                    .label("Custom benchmark prompt"),
            ),
        )
        .child(
            Button::new("Run Live Benchmark")
                .disabled(busy)
                .variant(ButtonVariant::Contrast)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut CompanionState| {
                    let p = s.custom_test_edit.text.trim().to_string();
                    if !p.is_empty() {
                        s.run_single_test("Custom Live Task", p, TestMode::Live);
                    }
                })
                .build(k)
                .key("btn-custom-test"),
        );

    let mut results_col = col().w_full().gap(8.0);
    if s.test_results.is_empty() {
        results_col = results_col.child(
            text("No test runs yet. Click any benchmark above to verify live performance.")
                .font(TextStyle::new(12.5, 400.0).lh(17.0))
                .color(text_dim())
                .py(10.0),
        );
    } else {
        for (i, r) in s.test_results.iter().rev().enumerate() {
            let accent = if r.passed { accent_green() } else { accent_red() };
            let mut row_top = row()
                .w_full()
                .gap(8.0)
                .items_center()
                .child(pill_badge(if r.passed { "PASS" } else { "FAIL" }, accent))
                .child(
                    text(r.name.clone())
                        .font(TextStyle::new(13.0, 600.0).lh(17.0))
                        .color(text_primary())
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                )
                .child(
                    text(format!("{:?} · {} steps · {} ms", r.mode, r.steps, r.duration_ms))
                        .font(TextStyle::new(11.0, 400.0).lh(14.0).mono())
                        .color(text_muted()),
                );
            if let Some(ref rid) = r.run_id {
                let rid = rid.clone();
                row_top = row_top.child(
                    Button::new("Inspect Trace")
                        .variant(ButtonVariant::GhostMuted)
                        .control_size(ControlSize::Small)
                        .on_press(move |s: &mut CompanionState| {
                            s.selected_run_id = Some(rid.clone());
                            s.tab = ActiveTab::Timeline;
                        })
                        .build(k)
                        .key(format!("btn-tr-{i}")),
                );
            }
            results_col = results_col.child(
                col()
                    .key(format!("res-{i}"))
                    .w_full()
                    .px(14.0)
                    .py(11.0)
                    .gap(5.0)
                    .radius(8.0)
                    .fill(bg_code())
                    .border(1.0, border_subtle())
                    .child(row_top)
                    .child(
                        text(r.details.clone())
                            .font(TextStyle::new(11.5, 400.0).lh(16.0).mono())
                            .color(text_muted())
                            .wrap(),
                    ),
            );
        }
    }

    col()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .w_full()
        .px(24.0)
        .py(20.0)
        .gap(16.0)
        .scroll(ScrollSpec::default())
        .child(header)
        .child(section_card("Benchmark Presets", col().w_full().gap(10.0).child(suite_row).child(custom_bar)))
        .child(section_card("Results", results_col))
}

fn section_card(title: &str, content: El) -> El {
    col()
        .w_full()
        .px(16.0)
        .py(16.0)
        .gap(12.0)
        .radius(10.0)
        .fill(bg_surface())
        .border(1.0, border_subtle())
        .child(
            text(title.to_string())
                .font(TextStyle::new(13.0, 600.0).lh(17.0))
                .color(text_primary()),
        )
        .child(content)
}

fn field_label(label: &str) -> El {
    text(label.to_string())
        .font(TextStyle::new(11.5, 500.0).lh(14.0))
        .color(text_muted())
}

fn pill_badge(label: &str, color: Color) -> El {
    row()
        .px(7.0)
        .py(2.0)
        .radius(5.0)
        .fill(color.alpha(0.11))
        .border(1.0, color.alpha(0.28))
        .child(
            text(label.to_string())
                .font(TextStyle::new(10.5, 600.0).lh(13.0).mono())
                .color(color),
        )
}

fn code_block(content: &str, color: Color) -> El {
    el()
        .w_full()
        .px(10.0)
        .py(8.0)
        .radius(6.0)
        .fill(bg_code())
        .border(1.0, border_subtle())
        .child(
            text(content.to_string())
                .font(TextStyle::new(11.5, 400.0).lh(16.0).mono())
                .color(color)
                .wrap(),
        )
}

fn toggle_row(
    title: &str,
    subtitle: &str,
    checked: bool,
    key: &'static str,
    on_toggle: impl Fn(&mut CompanionState) + 'static,
    k: &Kit,
) -> El {
    row()
        .w_full()
        .py(4.0)
        .items_center()
        .justify_between()
        .gap(12.0)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(title.to_string())
                        .font(TextStyle::new(13.0, 500.0).lh(16.0))
                        .color(text_primary()),
                )
                .child(
                    text(subtitle.to_string())
                        .font(TextStyle::new(11.5, 400.0).lh(15.0))
                        .color(text_dim()),
                ),
        )
        .child(
            Switch::new(checked)
                .key(key)
                .label(title)
                .hide_label()
                .track_on_color(accent_cyan())
                .on_toggle(on_toggle)
                .build(k),
        )
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max.saturating_sub(1)).collect::<String>())
    }
}

fn self_mic_matches(configured: &Option<String>, candidate: Option<&str>) -> bool {
    match (configured.as_deref().map(str::trim).filter(|s| !s.is_empty()), candidate) {
        (None, None) => true,
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

fn short_model(m: &str) -> String {
    m.replace("gemini-4-", "").replace("gemini-", "")
}

/// Launches the pure-Rust GPU-rendered Rune Companion App window.
pub fn run_rune_companion(deps: Arc<AppDeps>) {
    let spec = AppSpec::<CompanionState> {
        fonts: rune_theme_opencode::FONTS,
        families: rune_theme_opencode::FAMILIES,
        ..AppSpec::new(
            "BUADive-Computer",
            (1140.0, 720.0),
            CompanionState::preview_demo,
            view,
        )
    };

    let app = App::new(spec).color_scheme(ColorScheme::Dark);
    let handle = app.handle();
    let ready_handle = handle.clone();
    let init_handle = handle.clone();
    let init_deps = Arc::clone(&deps);
    let ready_deps = Arc::clone(&deps);

    app.init(move || CompanionState::from_deps(Arc::clone(&init_deps), Some(init_handle.clone())))
        .on_ready(move |_| {
            // 1. Initial fast CLI install probe (non-blocking)
            let probe_handle = ready_handle.clone();
            let probe_deps = Arc::clone(&ready_deps);
            probe_deps.runtime.spawn(async move {
                let list = probe_all_providers(false).await;
                probe_handle.update(move |s, _| {
                    s.providers = list;
                    s.discovering_providers = false;
                });
            });

            // 2. Reactive TraceStore event stream -> pushes UI updates immediately (0% idle spin!)
            let trace_handle = ready_handle.clone();
            let trace_deps = Arc::clone(&ready_deps);
            let trace_rt = trace_deps.runtime.clone();
            trace_rt.spawn(async move {
                let mut rx = trace_deps.harness.traces.subscribe();
                while rx.recv().await.is_ok() {
                    trace_handle.update(|s, _| s.sync_from_live());
                }
            });

            // 3. Lightweight heartbeat ONLY while voice/agent is active or Notch requested Companion focus
            let pulse_handle = ready_handle.clone();
            let pulse_deps = Arc::clone(&ready_deps);
            let pulse_rt = pulse_deps.runtime.clone();
            pulse_rt.spawn(async move {
                let mut was_active = false;
                loop {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    let running = pulse_deps.harness.status().running;
                    let listening = pulse_deps.voice.is_listening();
                    let open_req = pulse_deps
                        .open_companion_signal
                        .swap(false, Ordering::SeqCst);

                    if running || listening || was_active || open_req {
                        pulse_handle.update(move |s, tx: &mut Tx| {
                            s.sync_from_live();
                            if open_req {
                                tx.instant();
                            }
                        });
                    }
                    was_active = running || listening;
                }
            });
        })
        .run();
}

/// Renders the Rune UI headlessly to a PNG file (zero display required!) so we can visually inspect it.
pub fn render_headless_snap(out_path: &str, tab: ActiveTab) -> anyhow::Result<()> {
    use rune::render::cpu_boot::{CpuPainter, Scene, Target};

    let mut state = CompanionState::preview_demo();
    state.tab = tab;
    let w_pt = 1180.0f32;
    let h_pt = 740.0f32;
    let scale = 1.5f32;
    let mut rt = rune::Runtime::new(state, view, (w_pt, h_pt), rune::Env::new(true, scale));
    for font_bytes in rune_theme_opencode::FONTS {
        rt.add_font(font_bytes.to_vec());
    }
    rt.set_font_families(
        rune_theme_opencode::FAMILIES.0,
        rune_theme_opencode::FAMILIES.1,
    );
    rt.frame(0.0);
    rt.frame(0.1);

    let px_w = (w_pt * scale).round() as u32;
    let px_h = (h_pt * scale).round() as u32;
    let stride = px_w as usize * 4;
    let mut bgra = vec![0u8; stride * px_h as usize];
    let mut painter = CpuPainter::new(2);
    {
        let core = rt.core_mut();
        painter.fill_masks(&mut core.text.atlas);
        let scene = Scene::new(
            &core.instances,
            &core.text.atlas,
            &core.images,
            (px_w, px_h),
            core.clear_color(),
        )
        .srgb_blend(core.srgb_blend());
        painter
            .paint(&scene, &mut Target::with_stride(&mut bgra, px_w, px_h, stride))
            .map_err(|e| anyhow::anyhow!("Rune CpuPainter failed: {:?}", e))?;
    }

    // Convert BGRA (premultiplied) -> straight RGBA for FramePixels::to_png()
    let mut rgba = vec![0u8; bgra.len()];
    for (src, dst) in bgra.chunks_exact(4).zip(rgba.chunks_exact_mut(4)) {
        let a = src[3];
        if a == 255 {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = 255;
        } else if a > 0 {
            let af = a as f32 / 255.0;
            dst[0] = ((src[2] as f32 / af).round().clamp(0.0, 255.0)) as u8;
            dst[1] = ((src[1] as f32 / af).round().clamp(0.0, 255.0)) as u8;
            dst[2] = ((src[0] as f32 / af).round().clamp(0.0, 255.0)) as u8;
            dst[3] = a;
        }
    }

    let fp = rune::FramePixels {
        width: px_w,
        height: px_h,
        scale,
        rgba: rgba.into(),
    };
    let png = fp
        .to_png()
        .ok_or_else(|| anyhow::anyhow!("FramePixels::to_png returned None"))?;
    std::fs::write(out_path, png)?;
    Ok(())
}
