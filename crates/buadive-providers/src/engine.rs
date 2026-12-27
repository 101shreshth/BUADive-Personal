use crate::acp::WarmAcpClient;
use crate::byok::WarmByokClient;
use crate::claude_stream::WarmClaudeClient;
use crate::cli_runners::{run_cli_turn_with_opts, CliTurnOptions};
use crate::codex_app::WarmCodexClient;
use crate::readiness::{ReadinessCache, ReadinessKey};
use crate::types::{ProviderCapabilities, TurnDelta, TurnRequest, TurnResponse};
use anyhow::Result;
use buadive_core::{ByokConfig, NetworkMonitor, ProviderKind, ReasoningEffort};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, Mutex, Notify};

/// Unified multi-subscription BYOS + BYOK provider engine with persistent warm sessions across
/// Antigravity/Cursor/Kiro/OpenCode (ACP), Codex (`app-server`), Claude (`stream-json`),
/// BYOK HTTP/2 SSE + prompt caching, and Grok session persistence.
#[derive(Clone)]
pub struct ProviderEngine {
    account: Option<uuid::Uuid>,
    warm_acp: Arc<Mutex<HashMap<(ProviderKind, Option<uuid::Uuid>), Arc<WarmAcpClient>>>>,
    warm_codex: Arc<Mutex<HashMap<Option<uuid::Uuid>, Arc<WarmCodexClient>>>>,
    warm_claude: Arc<Mutex<HashMap<Option<uuid::Uuid>, Arc<WarmClaudeClient>>>>,
    warm_byok: Arc<WarmByokClient>,
    grok_sessions: Arc<Mutex<HashMap<Option<uuid::Uuid>, String>>>,
    cli_cancel: Arc<Notify>,
    readiness: ReadinessCache,
    conn_generations: Arc<parking_lot::Mutex<HashMap<(ProviderKind, Option<uuid::Uuid>), u64>>>,
    network: NetworkMonitor,
}

impl Default for ProviderEngine {
    fn default() -> Self {
        Self {
            account: None,
            warm_acp: Arc::new(Mutex::new(HashMap::new())),
            warm_codex: Arc::new(Mutex::new(HashMap::new())),
            warm_claude: Arc::new(Mutex::new(HashMap::new())),
            warm_byok: Arc::new(WarmByokClient::new()),
            grok_sessions: Arc::new(Mutex::new(HashMap::new())),
            cli_cancel: Arc::new(Notify::new()),
            readiness: ReadinessCache::new(),
            conn_generations: Arc::new(parking_lot::Mutex::new(HashMap::new())),
            network: NetworkMonitor::new(),
        }
    }
}

impl ProviderEngine {
    pub fn for_account(&self, account: Option<uuid::Uuid>) -> Self {
        Self {
            account,
            warm_acp: self.warm_acp.clone(),
            warm_codex: self.warm_codex.clone(),
            warm_claude: self.warm_claude.clone(),
            warm_byok: self.warm_byok.clone(),
            grok_sessions: self.grok_sessions.clone(),
            cli_cancel: self.cli_cancel.clone(),
            readiness: self.readiness.clone(),
            conn_generations: self.conn_generations.clone(),
            network: self.network.clone(),
        }
    }

    pub fn capabilities(kind: &ProviderKind) -> ProviderCapabilities {
        ProviderCapabilities::for_kind(kind)
    }

    pub fn network_monitor(&self) -> &NetworkMonitor {
        &self.network
    }

    pub fn connection_generation(&self, kind: &ProviderKind) -> u64 {
        *self
            .conn_generations
            .lock()
            .get(&(kind.clone(), self.account))
            .unwrap_or(&0)
    }

    fn bump_connection_generation(&self, kind: &ProviderKind) -> u64 {
        let mut guard = self.conn_generations.lock();
        let entry = guard.entry((kind.clone(), self.account)).or_insert(0);
        *entry = entry.saturating_add(1);
        *entry
    }

    pub fn readiness_key(
        &self,
        kind: &ProviderKind,
        byok: &ByokConfig,
        model: &str,
        effort: ReasoningEffort,
    ) -> ReadinessKey {
        ReadinessKey::build(
            kind.clone(),
            self.account,
            byok,
            model,
            effort,
            self.connection_generation(kind),
        )
    }

    pub fn is_ready_cached(
        &self,
        kind: &ProviderKind,
        byok: &ByokConfig,
        model: &str,
        effort: ReasoningEffort,
        ttl: Duration,
    ) -> bool {
        let key = self.readiness_key(kind, byok, model, effort);
        self.readiness.fresh_ready(&key, ttl).is_some()
    }

    pub fn mark_ready(
        &self,
        kind: &ProviderKind,
        byok: &ByokConfig,
        model: &str,
        effort: ReasoningEffort,
        latency_ms: u64,
    ) {
        let key = self.readiness_key(kind, byok, model, effort);
        self.readiness.mark_ready(key, latency_ms);
    }

    pub fn invalidate_readiness(&self, kind: &ProviderKind) {
        self.readiness.invalidate_account(kind, self.account);
    }

    /// Coalesced scoped readiness verification: reuses a fresh acknowledgement from the same
    /// session/model/endpoint/generation, coalesces concurrent checks, and holds desktop actions
    /// when readiness is unknown or fails.
    pub async fn ensure_ready<F>(
        &self,
        kind: &ProviderKind,
        byok: &ByokConfig,
        model: &str,
        effort: ReasoningEffort,
        ttl: Duration,
        validate_reply: F,
    ) -> Result<(u64, bool), String>
    where
        F: Fn(&str) -> bool + Send + Sync,
    {
        if model.trim().is_empty() {
            return Err("No model selected. Choose a model in Settings.".into());
        }
        let key = self.readiness_key(kind, byok, model, effort);
        let engine = self.clone();
        let kind_owned = kind.clone();
        let byok_owned = byok.clone();
        let model_owned = model.to_string();
        self.readiness
            .check_coalesced(key, ttl, || async move {
                let started = Instant::now();
                let probe = TurnRequest {
                    model: model_owned.clone(),
                    effort,
                    new_session: true,
                    system_prompt: "No tools. Respond only to this connection check.".into(),
                    prompt: r#"Connection check only. No actions. Return exactly {"done":"READY"}."#
                        .into(),
                    images: vec![],
                };
                match tokio::time::timeout(
                    Duration::from_secs(18),
                    engine.send_turn(&kind_owned, &byok_owned, &probe, None),
                )
                .await
                {
                    Ok(Ok(resp)) if validate_reply(&resp.raw_text) => {
                        Ok(started.elapsed().as_millis() as u64)
                    }
                    Ok(Ok(resp)) => Err(resp.raw_text),
                    Ok(Err(e)) => Err(format!("{e:#}")),
                    Err(_) => {
                        engine.cancel_inflight(&kind_owned).await;
                        Err("Model check timed out.".into())
                    }
                }
            })
            .await
    }

    pub async fn disconnect(&self, kind: &ProviderKind) {
        self.bump_connection_generation(kind);
        self.invalidate_readiness(kind);
        if kind.is_byok() {
            self.warm_byok.reset_session(kind).await;
            return;
        }
        if matches!(kind, ProviderKind::Codex) {
            if let Some(client) = self.warm_codex.lock().await.remove(&self.account) {
                client.shutdown().await;
            }
            return;
        }
        if matches!(kind, ProviderKind::Claude) {
            if let Some(client) = self.warm_claude.lock().await.remove(&self.account) {
                client.shutdown().await;
            }
            return;
        }
        if matches!(kind, ProviderKind::Grok) {
            self.grok_sessions.lock().await.remove(&self.account);
            return;
        }
        if let Some(client) = self.warm_acp.lock().await.remove(&(kind.clone(), self.account)) {
            client.shutdown().await;
        }
    }

    pub fn new() -> Self {
        Self::default()
    }

    /// Pre-warms a persistent provider (`agy acp`, `codex app-server`, `claude stream-json`,
    /// `opencode acp`, `cursor-agent acp`, `kiro-cli acp`) AND a standby configured session/thread
    /// in the background so Turn 1 has 0ms startup overhead!
    pub async fn warm_up_session(
        &self,
        kind: ProviderKind,
        model: &str,
        effort: ReasoningEffort,
        system_prompt: &str,
    ) -> Result<()> {
        if matches!(kind, ProviderKind::Codex) {
            let client = self.get_or_connect_codex().await?;
            client.prewarm_session(model, effort, system_prompt).await?;
            return Ok(());
        }
        if matches!(kind, ProviderKind::Claude) {
            let client = self.get_or_create_claude().await?;
            client.prewarm_session(model, effort).await?;
            return Ok(());
        }
        if is_acp_provider(&kind) {
            let client = self.get_or_connect_acp(kind).await?;
            client.prewarm_session(model, effort, system_prompt).await?;
        }
        Ok(())
    }

    /// Pre-warms a persistent provider process in the background.
    pub async fn warm_up(&self, kind: ProviderKind) -> Result<()> {
        if matches!(kind, ProviderKind::Codex) {
            let _ = self.get_or_connect_codex().await?;
            return Ok(());
        }
        if matches!(kind, ProviderKind::Claude) {
            let _ = self.get_or_create_claude().await?;
            return Ok(());
        }
        if is_acp_provider(&kind) {
            let _ = self.get_or_connect_acp(kind).await?;
        }
        Ok(())
    }

    /// Runs a lightweight concurrent background compaction prompt on an isolated sidecar session
    /// (ACP sidecar `sessionId` or lock-free BYOK HTTP/2 call) without blocking or interfering
    /// with the main active agent turn. Returns `Ok(None)` cleanly on providers without sidecar support.
    pub async fn compact_context(
        &self,
        kind: &ProviderKind,
        byok: &ByokConfig,
        model: &str,
        system_prompt: &str,
        prompt: &str,
    ) -> Result<Option<String>> {
        if kind.is_byok() {
            let text = self
                .warm_byok
                .run_sidecar_prompt(kind, byok, model, ReasoningEffort::Low, system_prompt, prompt)
                .await?;
            return Ok((!text.trim().is_empty()).then_some(text));
        }
        if is_acp_provider(kind) {
            let client = self.get_or_connect_acp(kind.clone()).await?;
            let text = client
                .run_sidecar_prompt(model, ReasoningEffort::Low, system_prompt, prompt)
                .await?;
            return Ok((!text.trim().is_empty()).then_some(text));
        }
        Ok(None)
    }

    pub async fn send_turn(
        &self,
        kind: &ProviderKind,
        byok: &ByokConfig,
        req: &TurnRequest,
        delta_tx: Option<mpsc::UnboundedSender<TurnDelta>>,
    ) -> Result<TurnResponse> {
        if kind.is_byok() {
            return self.warm_byok.send_turn(kind, byok, req, delta_tx).await;
        }

        // Persistent warm `codex app-server` thread (5-10x faster than cold `codex exec`,
        // preserves OpenAI prompt KV-cache, streams live deltas, and supports `turn/interrupt`).
        // Cleanly falls back to `codex exec` if the installed/mock CLI lacks `app-server`.
        if matches!(kind, ProviderKind::Codex) {
            match self.get_or_connect_codex().await {
                Ok(client) => match client.send_turn(req, delta_tx.clone()).await {
                    Ok(resp) => return Ok(resp),
                    Err(first_err) => {
                        if !client.is_alive().await {
                            self.warm_codex.lock().await.remove(&self.account);
                            if let Ok(fresh) = self.get_or_connect_codex().await {
                                let mut retry_req = req.clone();
                                retry_req.new_session = true;
                                return fresh.send_turn(&retry_req, delta_tx).await;
                            }
                        }
                        return Err(first_err);
                    }
                },
                Err(connect_err) => {
                    tracing::warn!(
                        "Warm codex app-server unavailable ({connect_err:#}); falling back to codex exec"
                    );
                    return run_cli_turn_with_opts(
                        kind,
                        self.account,
                        req,
                        delta_tx,
                        CliTurnOptions {
                            resume_session: None,
                            cancel_notify: Some(self.cli_cancel.clone()),
                        },
                    )
                    .await;
                }
            }
        }

        // Persistent warm `claude -p --input-format stream-json` process (0ms respawn,
        // full multi-turn KV-cache memory, native base64 vision images, live streaming).
        // Falls back cleanly to one-shot `claude -p` if stream-json is unsupported.
        if matches!(kind, ProviderKind::Claude) {
            if let Ok(client) = self.get_or_create_claude().await {
                match client.send_turn(req, delta_tx.clone()).await {
                    Ok(resp) => return Ok(resp),
                    Err(err) => {
                        tracing::warn!(
                            "Warm Claude stream-json failed ({err:#}); falling back to one-shot claude -p"
                        );
                    }
                }
            }
            return run_cli_turn_with_opts(
                kind,
                self.account,
                req,
                delta_tx,
                CliTurnOptions {
                    resume_session: None,
                    cancel_notify: Some(self.cli_cancel.clone()),
                },
            )
            .await;
        }

        // Primary ACP providers keep a warm persistent process + session
        if is_acp_provider(kind) {
            match self.get_or_connect_acp(kind.clone()).await {
                Ok(client) => match client.send_turn(req, delta_tx.clone()).await {
                    Ok(resp) => return Ok(resp),
                    Err(first_err) => {
                        if !client.is_alive().await {
                            self.warm_acp
                                .lock()
                                .await
                                .remove(&(kind.clone(), self.account));
                            // An expired prompt already consumed its time budget. Replaying it
                            // with a fresh session hides the delay and loses the user's context.
                            if first_err.to_string().contains("timed out") {
                                return Err(first_err);
                            }
                            if let Ok(fresh) = self.get_or_connect_acp(kind.clone()).await {
                                let mut retry_req = req.clone();
                                retry_req.new_session = true;
                                return fresh.send_turn(&retry_req, delta_tx).await;
                            }
                        }
                        return Err(first_err);
                    }
                },
                Err(acp_err) if matches!(kind, ProviderKind::OpenCode) => {
                    tracing::warn!(
                        "Warm opencode acp unavailable ({acp_err:#}); falling back to opencode run"
                    );
                }
                Err(acp_err) => return Err(acp_err),
            }
        }

        // Grok multi-turn session persistence (`--session-id` on turn 1, `--resume` on turn 2+)
        if matches!(kind, ProviderKind::Grok) {
            let (sid, is_resume) = {
                let mut guard = self.grok_sessions.lock().await;
                if req.new_session || !guard.contains_key(&self.account) {
                    let fresh = uuid::Uuid::new_v4().to_string();
                    guard.insert(self.account, fresh.clone());
                    (fresh, false)
                } else {
                    (guard.get(&self.account).cloned().unwrap(), true)
                }
            };
            let res = run_cli_turn_with_opts(
                kind,
                self.account,
                req,
                delta_tx.clone(),
                CliTurnOptions {
                    resume_session: Some((sid, is_resume)),
                    cancel_notify: Some(self.cli_cancel.clone()),
                },
            )
            .await;
            if res.is_err() && is_resume {
                // If resume failed (e.g. session pruned), start a fresh Grok session cleanly
                let fresh = uuid::Uuid::new_v4().to_string();
                self.grok_sessions
                    .lock()
                    .await
                    .insert(self.account, fresh.clone());
                return run_cli_turn_with_opts(
                    kind,
                    self.account,
                    req,
                    delta_tx,
                    CliTurnOptions {
                        resume_session: Some((fresh, false)),
                        cancel_notify: Some(self.cli_cancel.clone()),
                    },
                )
                .await;
            }
            return res;
        }

        run_cli_turn_with_opts(
            kind,
            self.account,
            req,
            delta_tx,
            CliTurnOptions {
                resume_session: None,
                cancel_notify: Some(self.cli_cancel.clone()),
            },
        )
        .await
    }

    pub async fn cancel_inflight(&self, kind: &ProviderKind) {
        if kind.is_byok() {
            self.warm_byok.cancel_inflight();
            return;
        }
        if matches!(kind, ProviderKind::Codex) {
            let client = self.warm_codex.lock().await.get(&self.account).cloned();
            if let Some(c) = client {
                c.cancel_active_turn().await;
            }
            self.cli_cancel.notify_waiters();
            return;
        }
        if matches!(kind, ProviderKind::Claude) {
            let client = self.warm_claude.lock().await.get(&self.account).cloned();
            if let Some(c) = client {
                c.cancel_active_turn().await;
            }
            self.cli_cancel.notify_waiters();
            return;
        }
        let client = self
            .warm_acp
            .lock()
            .await
            .get(&(kind.clone(), self.account))
            .cloned();
        if let Some(c) = client {
            c.cancel_active_turn().await;
        }
        self.cli_cancel.notify_waiters();
    }

    pub async fn shutdown_all(&self) {
        let mut guard = self.warm_acp.lock().await;
        for (_, client) in guard.drain() {
            client.shutdown().await;
        }
        drop(guard);
        let mut cguard = self.warm_codex.lock().await;
        for (_, client) in cguard.drain() {
            client.shutdown().await;
        }
        drop(cguard);
        let mut clguard = self.warm_claude.lock().await;
        for (_, client) in clguard.drain() {
            client.shutdown().await;
        }
        self.cli_cancel.notify_waiters();
    }

    async fn get_or_connect_codex(&self) -> Result<Arc<WarmCodexClient>> {
        {
            let guard = self.warm_codex.lock().await;
            if let Some(existing) = guard.get(&self.account) {
                if existing.is_alive().await {
                    return Ok(Arc::clone(existing));
                }
            }
        }

        let connected = Arc::new(WarmCodexClient::connect(self.account).await?);
        self.warm_codex
            .lock()
            .await
            .insert(self.account, Arc::clone(&connected));
        Ok(connected)
    }

    async fn get_or_create_claude(&self) -> Result<Arc<WarmClaudeClient>> {
        {
            let guard = self.warm_claude.lock().await;
            if let Some(existing) = guard.get(&self.account) {
                return Ok(Arc::clone(existing));
            }
        }
        let created = Arc::new(WarmClaudeClient::new(self.account)?);
        self.warm_claude
            .lock()
            .await
            .insert(self.account, Arc::clone(&created));
        Ok(created)
    }

    async fn get_or_connect_acp(&self, kind: ProviderKind) -> Result<Arc<WarmAcpClient>> {
        {
            let guard = self.warm_acp.lock().await;
            if let Some(existing) = guard.get(&(kind.clone(), self.account)) {
                if existing.is_alive().await {
                    return Ok(Arc::clone(existing));
                }
            }
        }

        let connected = Arc::new(WarmAcpClient::connect(kind.clone(), self.account).await?);
        self.warm_acp
            .lock()
            .await
            .insert((kind, self.account), Arc::clone(&connected));
        Ok(connected)
    }
}

fn is_acp_provider(kind: &ProviderKind) -> bool {
    matches!(
        kind,
        ProviderKind::Antigravity
            | ProviderKind::Cursor
            | ProviderKind::Kiro
            | ProviderKind::OpenCode
    )
}
