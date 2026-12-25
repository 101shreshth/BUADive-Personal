use crate::discovery::{clean_provider_env, command_for_provider, resolve_executable, spawn_cli_command};
use crate::types::{TurnDelta, TurnRequest, TurnResponse};
use anyhow::{anyhow, Context, Result};
use buadive_core::{ByokConfig, ProviderKind, ReasoningEffort};
use base64::Engine;
use serde_json::{json, Value};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

/// Executes a turn via non-ACP subscription CLI (`codex exec`, `claude -p --output-format stream-json`,
/// `opencode run`, `cursor-agent -p`, `grok`, `pi`).
pub async fn run_cli_turn(
    kind: &ProviderKind,
    req: &TurnRequest,
    delta_tx: Option<mpsc::UnboundedSender<TurnDelta>>,
) -> Result<TurnResponse> {
    let started = Instant::now();
    let cmd_name = command_for_provider(kind);
    let exe = resolve_executable(cmd_name)
        .ok_or_else(|| anyhow!("CLI '{}' not found in PATH", cmd_name))?;

    let workdir = std::env::temp_dir().join(format!("buadive-cli-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&workdir)?;

    let combined_prompt = if req.system_prompt.is_empty() {
        req.prompt.clone()
    } else {
        format!("{}\n\n{}", req.system_prompt, req.prompt)
    };

    // Materialize images to temp files for Codex `--image`
    let mut image_paths = Vec::new();
    for (i, img) in req.images.iter().enumerate() {
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(&img.base64_data) {
            let ext = if img.mime_type.contains("png") { "png" } else { "jpg" };
            let p = workdir.join(format!("screen-{}.{}", i + 1, ext));
            if std::fs::write(&p, bytes).is_ok() {
                image_paths.push(p);
            }
        }
    }

    let mut args: Vec<String> = Vec::new();
    match kind {
        ProviderKind::Codex => {
            args.extend([
                "exec".into(),
                "--skip-git-repo-check".into(),
                "--sandbox".into(),
                "read-only".into(),
                "--ephemeral".into(),
                "-c".into(),
                format!("model_reasoning_effort=\"{}\"", req.effort.as_str()),
            ]);
            for p in &image_paths {
                args.push("--image".into());
                args.push(p.to_string_lossy().to_string());
            }
            if !req.model.is_empty() && req.model != "default" {
                args.push("--model".into());
                args.push(req.model.clone());
            }
            args.push("-".into());
        }
        ProviderKind::Claude => {
            let claude_eff = match req.effort {
                ReasoningEffort::XHigh => "high",
                other => other.as_str(),
            };
            args.extend([
                "-p".into(),
                "--tools".into(),
                "".into(),
                "--output-format".into(),
                "stream-json".into(),
                "--verbose".into(),
                "--include-partial-messages".into(),
                "--effort".into(),
                claude_eff.into(),
            ]);
            if !req.model.is_empty() && req.model != "default" {
                args.push("--model".into());
                args.push(req.model.clone());
            }
        }
        ProviderKind::OpenCode => {
            args.extend(["run".into(), "--format".into(), "json".into()]);
            if !req.model.is_empty() && req.model != "default" {
                args.push("--model".into());
                args.push(req.model.clone());
            }
        }
        ProviderKind::Cursor => {
            args.extend(["-p".into(), "--output-format".into(), "text".into()]);
            if !req.model.is_empty() && req.model != "default" {
                args.push("--model".into());
                args.push(req.model.clone());
            }
        }
        ProviderKind::Grok => {
            let prompt_file = workdir.join("task.txt");
            std::fs::write(&prompt_file, &combined_prompt)?;
            args.extend([
                "--no-auto-update".into(),
                "--tools".into(),
                "".into(),
                "--prompt-file".into(),
                prompt_file.to_string_lossy().to_string(),
            ]);
            if !req.model.is_empty() && req.model != "default" {
                args.push("--model".into());
                args.push(req.model.clone());
            }
        }
        ProviderKind::Pi => {
            args.extend([
                "--print".into(),
                "--no-tools".into(),
                "--thinking".into(),
                req.effort.as_str().into(),
            ]);
            if !req.model.is_empty() && req.model != "default" {
                args.push("--model".into());
                args.push(req.model.clone());
            }
        }
        _ => return Err(anyhow!("unsupported CLI provider {:?}", kind)),
    }

    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let mut cmd = spawn_cli_command(&exe, &arg_refs);
    cmd.current_dir(&workdir)
        .env_clear()
        .envs(clean_provider_env())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);

    let mut child = cmd.spawn().with_context(|| format!("spawn {} failed", exe.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        if !matches!(kind, ProviderKind::Grok) {
            let _ = stdin.write_all(combined_prompt.as_bytes()).await;
        }
        let _ = stdin.shutdown().await;
    }

    let stdout = child.stdout.take().unwrap();
    let mut lines = BufReader::new(stdout).lines();
    let mut raw_text = String::new();
    let mut thoughts = String::new();

    let read_res = tokio::time::timeout(Duration::from_secs(90), async {
        while let Some(line) = lines.next_line().await? {
            if matches!(kind, ProviderKind::Claude) {
                let t = line.trim();
                if t.starts_with('{') {
                    if let Ok(evt) = serde_json::from_str::<Value>(t) {
                        if evt.get("type").and_then(|v| v.as_str()) == Some("stream_event") {
                            if let Some(delta) = evt.pointer("/event/delta") {
                                let dtype = delta.get("type").and_then(|v| v.as_str()).unwrap_or("");
                                if dtype == "thinking_delta" {
                                    if let Some(th) = delta.get("thinking").and_then(|v| v.as_str()) {
                                        thoughts.push_str(th);
                                        if let Some(ref tx) = delta_tx {
                                            let _ = tx.send(TurnDelta::Thought(th.to_string()));
                                        }
                                    }
                                } else if dtype == "text_delta" {
                                    if let Some(tx_s) = delta.get("text").and_then(|v| v.as_str()) {
                                        raw_text.push_str(tx_s);
                                        if let Some(ref tx) = delta_tx {
                                            let _ = tx.send(TurnDelta::Text(tx_s.to_string()));
                                        }
                                    }
                                }
                            }
                        } else if evt.get("type").and_then(|v| v.as_str()) == Some("result")
                            && raw_text.is_empty()
                        {
                            if let Some(r) = evt.get("result").and_then(|v| v.as_str()) {
                                raw_text.push_str(r);
                            }
                        }
                    }
                }
            } else if matches!(kind, ProviderKind::OpenCode) {
                if let Ok(evt) = serde_json::from_str::<Value>(line.trim()) {
                    if evt.get("type").and_then(|v| v.as_str()) == Some("text") {
                        if let Some(txt) = evt.pointer("/part/text").and_then(|v| v.as_str()) {
                            raw_text.push_str(txt);
                        }
                    }
                }
            } else {
                raw_text.push_str(&line);
                raw_text.push('\n');
            }
        }
        Ok::<_, anyhow::Error>(())
    })
    .await;

    let _ = child.wait().await;
    let _ = std::fs::remove_dir_all(&workdir);

    read_res??;
    Ok(TurnResponse {
        raw_text,
        thoughts,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

/// Direct BYOK HTTP client (OpenAI, Anthropic, Gemini REST APIs).
pub async fn run_byok_turn(
    kind: &ProviderKind,
    byok: &ByokConfig,
    req: &TurnRequest,
) -> Result<TurnResponse> {
    let started = Instant::now();
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()?;

    let raw_text = match kind {
        ProviderKind::OpenAiByok => {
            if byok.openai_api_key.trim().is_empty() {
                return Err(anyhow!("OpenAI API key is empty — set it in Settings"));
            }
            let base = if byok.openai_base_url.trim().is_empty() {
                "https://api.openai.com/v1"
            } else {
                byok.openai_base_url.trim_end_matches('/')
            };
            let mut user_parts = vec![json!({ "type": "text", "text": req.prompt })];
            for img in &req.images {
                user_parts.push(json!({
                    "type": "image_url",
                    "image_url": { "url": format!("data:{};base64,{}", img.mime_type, img.base64_data) }
                }));
            }
            let body = json!({
                "model": req.model,
                "messages": [
                    { "role": "system", "content": req.system_prompt },
                    { "role": "user", "content": user_parts }
                ],
                "temperature": 0.1
            });
            let resp: Value = http
                .post(format!("{}/chat/completions", base))
                .bearer_auth(byok.openai_api_key.trim())
                .json(&body)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            resp.pointer("/choices/0/message/content")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        }
        ProviderKind::AnthropicByok => {
            if byok.anthropic_api_key.trim().is_empty() {
                return Err(anyhow!("Anthropic API key is empty — set it in Settings"));
            }
            let mut content = vec![json!({ "type": "text", "text": req.prompt })];
            for img in &req.images {
                content.push(json!({
                    "type": "image",
                    "source": {
                        "type": "base64",
                        "media_type": img.mime_type,
                        "data": img.base64_data
                    }
                }));
            }
            let body = json!({
                "model": req.model,
                "max_tokens": 1024,
                "system": req.system_prompt,
                "messages": [{ "role": "user", "content": content }]
            });
            let resp: Value = http
                .post("https://api.anthropic.com/v1/messages")
                .header("x-api-key", byok.anthropic_api_key.trim())
                .header("anthropic-version", "2023-06-01")
                .json(&body)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            resp.pointer("/content/0/text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        }
        ProviderKind::GeminiByok => {
            if byok.gemini_api_key.trim().is_empty() {
                return Err(anyhow!("Gemini API key is empty — set it in Settings"));
            }
            let mut parts = vec![json!({ "text": req.prompt })];
            for img in &req.images {
                parts.push(json!({
                    "inline_data": {
                        "mime_type": img.mime_type,
                        "data": img.base64_data
                    }
                }));
            }
            let body = json!({
                "system_instruction": { "parts": [{ "text": req.system_prompt }] },
                "contents": [{ "role": "user", "parts": parts }],
                "generationConfig": { "temperature": 0.1 }
            });
            let url = format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent?key={}",
                req.model,
                byok.gemini_api_key.trim()
            );
            let resp: Value = http
                .post(url)
                .json(&body)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            resp.pointer("/candidates/0/content/parts/0/text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        }
        _ => return Err(anyhow!("not a BYOK provider")),
    };

    Ok(TurnResponse {
        raw_text,
        thoughts: String::new(),
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}
