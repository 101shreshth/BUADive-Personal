use crate::types::{ModelInfo, ProviderStatus};
use buadive_core::ProviderKind;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

/// Returns a clean environment for spawning vendor CLIs so we NEVER touch T3 Code's live userdata
/// or inherit stale Antigravity/SSH env vars.
pub fn clean_provider_env() -> HashMap<String, String> {
    let mut env: HashMap<String, String> = std::env::vars()
        .filter(|(k, _)| {
            let u = k.to_ascii_uppercase();
            !(u == "GEMINI_HOME"
                || u.starts_with("AGY_ACP_")
                || u.starts_with("AGY_CLI_FORCE")
                || u.starts_with("ANTIGRAVITY_")
                || u == "SSH_CONNECTION"
                || u == "BROWSER"
                || u == "ELECTRON_RUN_AS_NODE")
        })
        .collect();
    env.insert("NO_COLOR".into(), "1".into());
    env.insert("AGY_CLI_DISABLE_AUTO_UPDATE".into(), "true".into());
    env.insert(
        "OPENCODE_CONFIG_CONTENT".into(),
        r#"{"permission":{"*":"deny"}}"#.into(),
    );
    env
}

pub fn command_for_provider(kind: &ProviderKind) -> &'static str {
    match kind {
        ProviderKind::Antigravity => "agy",
        ProviderKind::Codex => "codex",
        ProviderKind::Claude => "claude",
        ProviderKind::Cursor => "cursor-agent",
        ProviderKind::OpenCode => "opencode",
        ProviderKind::Grok => "grok",
        ProviderKind::Kiro => "kiro-cli",
        ProviderKind::Pi => "pi",
        ProviderKind::OpenAiByok => "http",
        ProviderKind::AnthropicByok => "http",
        ProviderKind::GeminiByok => "http",
    }
}

pub fn login_command_for_provider(kind: &ProviderKind) -> &'static str {
    match kind {
        ProviderKind::Antigravity => "agy login",
        ProviderKind::Codex => "codex login",
        ProviderKind::Claude => "claude auth login",
        ProviderKind::Cursor => "cursor-agent login",
        ProviderKind::OpenCode => "opencode auth login",
        ProviderKind::Grok => "grok auth login",
        ProviderKind::Kiro => "kiro-cli login",
        ProviderKind::Pi => "pi login",
        ProviderKind::OpenAiByok => "Set OpenAI API key in Settings",
        ProviderKind::AnthropicByok => "Set Anthropic API key in Settings",
        ProviderKind::GeminiByok => "Set Gemini API key in Settings",
    }
}

pub fn protocol_for_provider(kind: &ProviderKind) -> &'static str {
    match kind {
        ProviderKind::Antigravity | ProviderKind::Cursor | ProviderKind::OpenCode | ProviderKind::Kiro => "acp",
        ProviderKind::Codex => "codex-app-server",
        ProviderKind::Claude => "claude-stream-json",
        ProviderKind::Grok => "grok-cli",
        ProviderKind::Pi => "pi-cli",
        ProviderKind::OpenAiByok | ProviderKind::AnthropicByok | ProviderKind::GeminiByok => "byok-http",
    }
}

pub fn fallback_models(kind: &ProviderKind) -> Vec<ModelInfo> {
    let items: &[(&str, &str)] = match kind {
        ProviderKind::Antigravity => &[
            ("gemini-helium-low", "Gemini Helium (Low)"),
            ("gemini-helium-medium", "Gemini Helium (Medium)"),
            ("gemini-helium-high", "Gemini Helium (High)"),
            ("gemini-4-neon-low", "Gemini Neon (Low)"),
            ("gemini-4-neon-medium", "Gemini Neon (Medium)"),
            ("gemini-4-neon-high", "Gemini Neon (High)"),
            ("gemini-4-carbon-low", "Gemini Carbon (Low)"),
            ("gemini-4-carbon-medium", "Gemini Carbon (Medium)"),
            ("claude-sonnet-5-5-low", "Claude Sonnet 5.5 (Low)"),
            ("claude-opus-5-5-low", "Claude Opus 5.5 (Low)"),
        ],
        ProviderKind::Codex => &[
            ("gpt-5.4", "GPT-5.4"),
            ("gpt-5.3-codex", "GPT-5.3 Codex"),
            ("o4-mini", "o4-mini"),
        ],
        ProviderKind::Claude => &[
            ("haiku", "Claude Haiku"),
            ("sonnet", "Claude Sonnet"),
            ("opus", "Claude Opus"),
        ],
        ProviderKind::Cursor => &[("auto", "Auto"), ("sonnet-4.5", "Sonnet 4.5")],
        ProviderKind::OpenCode => &[("opencode/glm-5.3-flash-free", "GLM 5.3 Flash"), ("opencode/big-pickle", "Big Pickle")],
        ProviderKind::Grok => &[("grok-4.7", "Grok 4.7"), ("grok-4.6", "Grok 4.6")],
        ProviderKind::Kiro => &[("auto", "Auto"), ("claude-haiku-4.5", "Claude Haiku 4.5")],
        ProviderKind::Pi => &[("default", "Default")],
        ProviderKind::OpenAiByok => &[("gpt-4.1-mini", "GPT-4.1 Mini"), ("gpt-4.1", "GPT-4.1"), ("gpt-4o-mini", "GPT-4o Mini")],
        ProviderKind::AnthropicByok => &[("claude-3-5-haiku-latest", "Claude 3.5 Haiku"), ("claude-sonnet-4-20250514", "Claude Sonnet 4")],
        ProviderKind::GeminiByok => &[("gemini-2.5-flash", "Gemini 2.5 Flash"), ("gemini-2.5-pro", "Gemini 2.5 Pro")],
    };
    items
        .iter()
        .map(|(id, name)| ModelInfo {
            id: (*id).to_string(),
            name: (*name).to_string(),
            description: String::new(),
        })
        .collect()
}

pub fn resolve_executable(command: &str) -> Option<PathBuf> {
    if command == "http" {
        return None;
    }
    let exts = [".exe", ".EXE", ".cmd", ".CMD", ".bat", ".BAT", ""];

    // 1. Scan PATH
    if let Ok(path_env) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_env) {
            for ext in exts {
                let candidate = dir.join(format!("{}{}", command, ext));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    // 2. Well-known Windows user install paths
    let local_app = std::env::var("LOCALAPPDATA").unwrap_or_default();
    let appdata = std::env::var("APPDATA").unwrap_or_default();
    let userprofile = std::env::var("USERPROFILE").unwrap_or_default();

    let extra_dirs = [
        PathBuf::from(&local_app).join(r"Microsoft\WinGet\Links"),
        PathBuf::from(&local_app).join(r"Microsoft\WindowsApps"),
        PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_default()).join(r"WinGet\Links"),
        PathBuf::from(&local_app).join("agy").join("bin"),
        PathBuf::from(&appdata).join("npm"),
        PathBuf::from(&userprofile).join(".grok").join("bin"),
        PathBuf::from(&userprofile).join(".local").join("bin"),
    ];
    for dir in extra_dirs {
        for ext in exts {
            let candidate = dir.join(format!("{}{}", command, ext));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

pub async fn signed_in(kind: &ProviderKind, path: &Path) -> Option<bool> {
    let args: &[&str] = match kind {
        ProviderKind::Antigravity => &["login", "--status"],
        ProviderKind::Codex => &["login", "status"],
        ProviderKind::Claude => &["auth", "status"],
        _ => return None,
    };
    let mut cmd = spawn_cli_command(path, args);
    cmd.current_dir(std::env::temp_dir()).env_clear().envs(clean_provider_env())
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let status = tokio::time::timeout(Duration::from_secs(6), cmd.status()).await.ok()?.ok()?;
    match status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

pub async fn discover_provider(kind: ProviderKind, live_discover: bool) -> ProviderStatus {
    let command = command_for_provider(&kind);
    let exe = resolve_executable(command);
    let installed = kind.is_byok() || exe.is_some();
    let signed_in = match &exe {
        Some(path) => signed_in(&kind, path).await,
        None => None,
    };

    let (supports_effort, effort_levels) = match kind {
        ProviderKind::Antigravity => (true, vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()]),
        ProviderKind::Codex => (true, vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()]),
        ProviderKind::Claude => (true, vec!["low".into(), "medium".into(), "high".into()]),
        ProviderKind::OpenCode | ProviderKind::Pi => (true, vec!["low".into(), "medium".into(), "high".into()]),
        _ => (false, vec![]),
    };
    let supports_vision = !matches!(kind, ProviderKind::Grok | ProviderKind::Kiro | ProviderKind::Pi);

    let mut models = fallback_models(&kind);
    let mut source = "presets".to_string();

    if live_discover && !kind.is_byok() {
        if let Some(ref exe_path) = exe {
            if let Ok(Some(live)) = probe_live_models(&kind, exe_path).await {
                if !live.is_empty() {
                    models = live;
                    source = "CLI".to_string();
                }
            }
        }
    }

    ProviderStatus {
        id: kind.id().to_string(),
        label: kind.display_name().to_string(),
        short_label: kind.short_name().to_string(),
        command: command.to_string(),
        executable_path: exe.map(|p| p.to_string_lossy().to_string()),
        installed,
        signed_in,
        login_command: login_command_for_provider(&kind).to_string(),
        protocol: protocol_for_provider(&kind).to_string(),
        supports_effort,
        effort_levels,
        supports_vision,
        models,
        source,
        kind,
    }
}

pub async fn probe_all_providers(live_discover: bool) -> Vec<ProviderStatus> {
    let mut handles = Vec::new();
    for kind in ProviderKind::all().iter().cloned() {
        handles.push(tokio::spawn(async move {
            discover_provider(kind, live_discover).await
        }));
    }
    let mut out = Vec::new();
    for h in handles {
        if let Ok(st) = h.await {
            out.push(st);
        }
    }
    out
}

async fn probe_live_models(kind: &ProviderKind, exe: &Path) -> Result<Option<Vec<ModelInfo>>, anyhow::Error> {
    match kind {
        ProviderKind::Antigravity | ProviderKind::OpenCode | ProviderKind::Cursor | ProviderKind::Kiro => {
            probe_acp_models(kind, exe).await
        }
        ProviderKind::Codex => probe_codex_models(exe).await,
        _ => Ok(None),
    }
}

async fn probe_acp_models(kind: &ProviderKind, exe: &Path) -> Result<Option<Vec<ModelInfo>>, anyhow::Error> {
    let cwd = std::env::temp_dir();
    let mut cmd = spawn_cli_command(exe, &["acp"]);
    cmd.current_dir(&cwd)
        .env_clear()
        .envs(clean_provider_env())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW

    let mut child = cmd.spawn()?;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut lines = BufReader::new(stdout).lines();

    let res = tokio::time::timeout(Duration::from_secs(12), async {
        send_rpc(&mut stdin, 1, "initialize", json!({
            "protocolVersion": 1,
            "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false } },
            "clientInfo": { "name": "BUADive-Computer", "title": "BUADive-Computer", "version": "0.1.0" }
        })).await?;
        let _ = read_rpc_response(&mut lines, 1).await?;

        if matches!(kind, ProviderKind::Antigravity) {
            send_rpc(&mut stdin, 2, "authenticate", json!({ "methodId": "oauth-personal" })).await?;
            let _ = read_rpc_response(&mut lines, 2).await?;
        }

        send_rpc(&mut stdin, 3, "session/new", json!({ "cwd": cwd.to_string_lossy(), "mcpServers": [] })).await?;
        let sess = read_rpc_response(&mut lines, 3).await?;
        let mut models = Vec::new();
        if let Some(arr) = sess.pointer("/models/availableModels").and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(id) = item.get("modelId").or_else(|| item.get("id")).and_then(|v| v.as_str()) {
                    let name = item.get("name").and_then(|v| v.as_str()).unwrap_or(id);
                    models.push(ModelInfo {
                        id: id.to_string(),
                        name: name.to_string(),
                        description: item.get("description").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    });
                }
            }
        }
        Ok::<_, anyhow::Error>(Some(models))
    }).await;

    let _ = child.kill().await;
    match res {
        Ok(Ok(m)) => Ok(m),
        _ => Ok(None),
    }
}

async fn probe_codex_models(exe: &Path) -> Result<Option<Vec<ModelInfo>>, anyhow::Error> {
    let cwd = std::env::temp_dir();
    let mut cmd = spawn_cli_command(exe, &["app-server", "--listen", "stdio://"]);
    cmd.current_dir(&cwd)
        .env_clear()
        .envs(clean_provider_env())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);

    let mut child = cmd.spawn()?;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut lines = BufReader::new(stdout).lines();

    let res = tokio::time::timeout(Duration::from_secs(10), async {
        let init_line = json!({"id": 1, "method": "initialize", "params": {"clientInfo": {"name": "buadive", "version": "0.1.0"}}});
        stdin.write_all(format!("{}\n", init_line).as_bytes()).await?;
        stdin.flush().await?;
        let _ = read_rpc_response(&mut lines, 1).await?;

        let list_line = json!({"id": 2, "method": "model/list", "params": {"limit": 100, "includeHidden": false}});
        stdin.write_all(format!("{}\n", list_line).as_bytes()).await?;
        stdin.flush().await?;
        let resp = read_rpc_response(&mut lines, 2).await?;
        let mut models = Vec::new();
        if let Some(arr) = resp.get("data").and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(id) = item.get("model").or_else(|| item.get("id")).and_then(|v| v.as_str()) {
                    let name = item.get("displayName").or_else(|| item.get("name")).and_then(|v| v.as_str()).unwrap_or(id);
                    models.push(ModelInfo {
                        id: id.to_string(),
                        name: name.to_string(),
                        description: item.get("description").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    });
                }
            }
        }
        Ok::<_, anyhow::Error>(Some(models))
    }).await;

    let _ = child.kill().await;
    match res {
        Ok(Ok(m)) => Ok(m),
        _ => Ok(None),
    }
}

/// Spawns `.cmd`/`.bat` shims via `cmd.exe /C` on Windows, and `.exe` directly.
pub fn spawn_cli_command(exe: &Path, args: &[&str]) -> Command {
    let ext = exe
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "cmd" || ext == "bat" {
        let mut cmd = Command::new("cmd.exe");
        cmd.arg("/D").arg("/C").arg(exe);
        for a in args {
            cmd.arg(a);
        }
        cmd
    } else {
        let mut cmd = Command::new(exe);
        for a in args {
            cmd.arg(a);
        }
        cmd
    }
}

async fn send_rpc(stdin: &mut tokio::process::ChildStdin, id: u64, method: &str, params: Value) -> Result<(), anyhow::Error> {
    let payload = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
    stdin.write_all(format!("{}\n", payload).as_bytes()).await?;
    stdin.flush().await?;
    Ok(())
}

async fn read_rpc_response(
    lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    expected_id: u64,
) -> Result<Value, anyhow::Error> {
    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            if val.get("id").and_then(|v| v.as_u64()) == Some(expected_id) {
                if let Some(err) = val.get("error") {
                    return Err(anyhow::anyhow!("RPC error: {}", err));
                }
                return Ok(val.get("result").cloned().unwrap_or(Value::Null));
            }
        }
    }
    Err(anyhow::anyhow!("RPC stream closed before response {}", expected_id))
}
