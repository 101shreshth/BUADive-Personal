use crate::acp::WarmAcpClient;
use crate::cli_runners::{run_byok_turn, run_cli_turn};
use crate::types::{TurnDelta, TurnRequest, TurnResponse};
use anyhow::Result;
use buadive_core::{ByokConfig, ProviderKind, ReasoningEffort};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{mpsc, Mutex};

/// Unified multi-subscription BYOS + BYOK provider engine with persistent warm ACP sessions.
#[derive(Clone, Default)]
pub struct ProviderEngine {
    account: Option<uuid::Uuid>,
    warm_acp: Arc<Mutex<HashMap<(ProviderKind, Option<uuid::Uuid>), Arc<WarmAcpClient>>>>,
}

impl ProviderEngine {
    pub fn for_account(&self, account: Option<uuid::Uuid>) -> Self {
        Self { account, warm_acp: self.warm_acp.clone() }
    }

    pub async fn disconnect(&self, kind: &ProviderKind) {
        let client = self.warm_acp.lock().await.remove(&(kind.clone(), self.account));
        if let Some(client) = client { client.shutdown().await; }
    }

    pub fn new() -> Self {
        Self::default()
    }

    /// Pre-warms an ACP provider (e.g. `agy acp`) AND a standby configured session in the background
    /// so the very first voice/text turn has 0ms session setup overhead!
    pub async fn warm_up_session(
        &self,
        kind: ProviderKind,
        model: &str,
        effort: ReasoningEffort,
        system_prompt: &str,
    ) -> Result<()> {
        if matches!(
            kind,
            ProviderKind::Antigravity
                | ProviderKind::Cursor
                | ProviderKind::Kiro
        ) {
            let client = self.get_or_connect_acp(kind).await?;
            let _ = client.prewarm_session(model, effort, system_prompt).await;
        }
        Ok(())
    }

    /// Pre-warms an ACP provider process in the background.
    pub async fn warm_up(&self, kind: ProviderKind) -> Result<()> {
        if matches!(
            kind,
            ProviderKind::Antigravity
                | ProviderKind::Cursor
                | ProviderKind::Kiro
        ) {
            let _ = self.get_or_connect_acp(kind).await?;
        }
        Ok(())
    }

    pub async fn send_turn(
        &self,
        kind: &ProviderKind,
        byok: &ByokConfig,
        req: &TurnRequest,
        delta_tx: Option<mpsc::UnboundedSender<TurnDelta>>,
    ) -> Result<TurnResponse> {
        if kind.is_byok() {
            return run_byok_turn(kind, byok, req).await;
        }

        // Primary ACP providers keep a warm persistent process + session
        if matches!(
            kind,
            ProviderKind::Antigravity | ProviderKind::Kiro | ProviderKind::Cursor
        ) {
            let client = self.get_or_connect_acp(kind.clone()).await?;
            match client.send_turn(req, delta_tx.clone()).await {
                Ok(resp) => return Ok(resp),
                Err(first_err) => {
                    // If the warm process died, reconnect once cleanly
                    if !client.is_alive().await {
                        self.warm_acp.lock().await.remove(&(kind.clone(), self.account));
                        let fresh = self.get_or_connect_acp(kind.clone()).await?;
                        let mut retry_req = req.clone();
                        retry_req.new_session = true;
                        return fresh.send_turn(&retry_req, delta_tx).await;
                    }
                    return Err(first_err);
                }
            }
        }

        run_cli_turn(kind, self.account, req, delta_tx).await
    }

    pub async fn cancel_inflight(&self, kind: &ProviderKind) {
        let client = self.warm_acp.lock().await.get(&(kind.clone(), self.account)).cloned();
        if let Some(c) = client {
            c.cancel_active_turn().await;
        }
    }

    pub async fn shutdown_all(&self) {
        let mut guard = self.warm_acp.lock().await;
        for (_, client) in guard.drain() {
            client.shutdown().await;
        }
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
