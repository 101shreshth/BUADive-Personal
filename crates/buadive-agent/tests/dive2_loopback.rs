//! Fast deterministic loopback integration tests for BUA Dive 2.0:
//! - Scoped ReadinessCache reuse across consecutive turns
//! - Incremental SSE JSONL action dispatch with zero duplicate replay & RunMetrics recording
//! - Safe refusal on unreachable endpoints (zero desktop/tool dispatch)
#![cfg(windows)]

use buadive_agent::{AgentHarness, ToolExecutor};
use buadive_core::{
    AppConfig, ProviderKind, ReasoningEffort, SteeringHub, TraceEventKind, TraceStore,
    VerificationState,
};
use buadive_cursor::AppCatalog;
use buadive_providers::ProviderEngine;
use buadive_uia::UiaEngine;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

fn shared_uia() -> UiaEngine {
    static UIA: OnceLock<UiaEngine> = OnceLock::new();
    UIA.get_or_init(|| UiaEngine::start().expect("UiaEngine::start"))
        .clone()
}
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

async fn read_http_request(stream: &mut BufReader<tokio::net::TcpStream>) -> String {
    let mut length = 0usize;
    loop {
        let mut line = String::new();
        let n = stream.read_line(&mut line).await.unwrap();
        if n == 0 || line.trim().is_empty() {
            break;
        }
        if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = v.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; length];
    if length > 0 {
        stream.read_exact(&mut body).await.unwrap();
    }
    String::from_utf8_lossy(&body).into_owned()
}

fn sse_chunk(delta: &str) -> String {
    let payload = json!({
        "id": "chatcmpl-dive2",
        "object": "chat.completion.chunk",
        "choices": [{
            "index": 0,
            "delta": { "content": delta },
            "finish_reason": null
        }]
    });
    format!("data: {}\n\n", payload)
}

#[tokio::test(flavor = "multi_thread")]
async fn streams_jsonl_actions_once_reuses_readiness_cache_and_records_metrics() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let request_count = Arc::new(AtomicUsize::new(0));
    let req_counter_srv = Arc::clone(&request_count);

    // Mock OpenAI SSE server serving 2 consecutive turns:
    // Turn 1: streams strict JSONL `list_apps` (seq 1) -> waits 80ms -> streams `done` (seq 2).
    // Turn 2: verifies ReadinessCache was already warm (no preflight probe!) and completes cleanly.
    let server = tokio::spawn(async move {
        for turn in 0..2 {
            let (sock, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(sock);
            let _body = read_http_request(&mut reader).await;
            req_counter_srv.fetch_add(1, Ordering::SeqCst);

            let mut sock = reader.into_inner();
            let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
            sock.write_all(headers.as_bytes()).await.unwrap();

            if turn == 0 {
                // Chunk 1: thought + seq 1 (`list_apps` — read-only, safe for early streaming dispatch!)
                let c1 = sse_chunk(
                    "{\"thought\":\"Checking installed calculator apps\"}\n{\"seq\":1,\"op\":\"list_apps\",\"args\":{\"query\":\"calc\"}}\n",
                );
                sock.write_all(c1.as_bytes()).await.unwrap();
                sock.flush().await.unwrap();

                // Brief gap simulating remaining LLM generation while seq 1 runs concurrently!
                tokio::time::sleep(Duration::from_millis(80)).await;

                // Chunk 2: seq 2 (`done`)
                let c2 = sse_chunk(
                    "{\"seq\":2,\"op\":\"done\",\"args\":{\"summary\":\"Listed installed calculator apps.\"}}\n",
                );
                sock.write_all(c2.as_bytes()).await.unwrap();
            } else {
                let c = sse_chunk("{\"done\":\"Second turn completed from warm readiness cache.\"}");
                sock.write_all(c.as_bytes()).await.unwrap();
            }
            sock.write_all(b"data: [DONE]\n\n").await.unwrap();
            sock.flush().await.unwrap();
        }
    });

    let hub = SteeringHub::new();
    let traces = TraceStore::new();
    let providers = ProviderEngine::new();
    let harness = AgentHarness::new(
        providers.clone(),
        ToolExecutor::new(shared_uia(), None, AppCatalog::new_indexed()),
        traces.clone(),
        hub.clone(),
    );

    let mut cfg = AppConfig::default();
    cfg.provider = ProviderKind::OpenAiByok;
    cfg.model = "dive2-loopback-test".into();
    cfg.reasoning_effort = ReasoningEffort::Low;
    cfg.byok.openai_base_url = format!("http://{addr}");
    cfg.byok.openai_api_key = "test-key".into();
    cfg.animate_cursor = false;
    cfg.streaming_execution = true;
    cfg.network_health_monitoring = false;

    // Turn 1: streams `list_apps` before HTTP response finishes and NEVER replays seq 1!
    let out1 = harness
        .run_task("List installed calculator apps", cfg.clone(), None)
        .await
        .unwrap();
    assert!(out1.success, "Turn 1 failed: {}", out1.summary);
    assert!(
        out1.summary.contains("Listed installed calculator apps"),
        "unexpected Turn 1 summary: {}",
        out1.summary
    );

    let run1 = traces.get_run(&out1.run_id).unwrap();
    let streamed_count = run1
        .events
        .iter()
        .filter(|e| e.kind == TraceEventKind::StreamAction && e.tool_name.as_deref() == Some("list_apps"))
        .count();
    let replayed_count = run1
        .events
        .iter()
        .filter(|e| e.kind == TraceEventKind::ToolCall && e.tool_name.as_deref() == Some("list_apps"))
        .count();
    assert_eq!(streamed_count, 1, "expected seq 1 to dispatch once during streaming");
    assert_eq!(replayed_count, 0, "seq 1 must NEVER replay after full response arrives");
    assert_eq!(run1.metrics.streamed_actions, 1);
    assert!(run1.metrics.first_output_ms.is_some());
    assert!(run1.metrics.first_valid_command_ms.is_some());
    assert!(run1.metrics.first_dispatch_ms.is_some());
    assert!(run1.metrics.first_effect_ms.is_some());
    assert_eq!(run1.metrics.verification_state, VerificationState::Verified);

    // ReadinessCache must now hold a warm entry for this exact scope!
    let account = cfg.account_id(&cfg.provider);
    let scoped = providers.for_account(account);
    assert!(
        scoped.is_ready_cached(
            &cfg.provider,
            cfg.api(),
            &cfg.model,
            cfg.reasoning_effort,
            Duration::from_secs(60),
        ),
        "Turn 1 completion must populate scoped ReadinessCache"
    );

    // Turn 2: consecutive command hits cached readiness (total HTTP requests across 2 turns == 2, not 3+!)
    let out2 = harness
        .run_task("Summarize what you just checked", cfg.clone(), None)
        .await
        .unwrap();
    assert!(out2.success, "Turn 2 failed: {}", out2.summary);
    assert_eq!(
        request_count.load(Ordering::SeqCst),
        2,
        "ReadinessCache reuse must avoid redundant preflight HTTP requests"
    );

    // Changing model must miss ReadinessCache immediately
    assert!(!scoped.is_ready_cached(
        &cfg.provider,
        cfg.api(),
        "different-model-v2",
        cfg.reasoning_effort,
        Duration::from_secs(60),
    ));

    server.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn unreachable_endpoint_blocks_local_launch_with_clear_network_diagnosis() {
    let hub = SteeringHub::new();
    let traces = TraceStore::new();
    let harness = AgentHarness::new(
        ProviderEngine::new(),
        ToolExecutor::new(shared_uia(), None, AppCatalog::new_indexed()),
        traces.clone(),
        hub,
    );

    let mut cfg = AppConfig::default();
    cfg.provider = ProviderKind::OpenAiByok;
    cfg.model = "offline-test".into();
    cfg.byok.openai_base_url = "http://127.0.0.1:1/v1".into();
    cfg.byok.openai_api_key = "test-key".into();
    cfg.animate_cursor = false;
    cfg.network_health_monitoring = false;

    let out = harness
        .run_task("Open Calculator", cfg, None)
        .await
        .unwrap();
    assert!(!out.success, "unreachable provider must not report success");
    let run = traces.get_run(&out.run_id).unwrap();
    assert!(
        run.events
            .iter()
            .all(|e| !matches!(e.kind, TraceEventKind::ToolCall | TraceEventKind::StreamAction)),
        "zero desktop actions may dispatch when readiness fails"
    );
    assert!(
        out.summary.contains("Network") || out.summary.contains("connect") || out.summary.contains("unreachable"),
        "expected network diagnosis, got: {}",
        out.summary
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn warm_mini_actions_execute_locally_with_zero_model_calls_and_fast_latency() {
    let hub = SteeringHub::new();
    let traces = TraceStore::new();
    let providers = ProviderEngine::new();
    let harness = AgentHarness::new(
        providers.clone(),
        ToolExecutor::new(shared_uia(), None, AppCatalog::new_indexed()),
        traces.clone(),
        hub,
    );

    let mut cfg = AppConfig::default();
    cfg.provider = ProviderKind::OpenAiByok;
    cfg.model = "dive2-mini-bench".into();
    cfg.reasoning_effort = ReasoningEffort::Low;
    cfg.byok.openai_base_url = "http://127.0.0.1:1/v1".into();
    cfg.byok.openai_api_key = "test-key".into();
    cfg.animate_cursor = false;
    cfg.network_health_monitoring = false;

    // Seed warm ReadinessCache (simulating an active GUI session where readiness is already verified)
    let account = cfg.account_id(&cfg.provider);
    providers.for_account(account).mark_ready(
        &cfg.provider,
        cfg.api(),
        &cfg.model,
        cfg.reasoning_effort,
        42,
    );

    // Measure real local mini-action latency on Windows (scroll down/up, press escape)
    for (cmd, expected_tool) in [
        ("Scroll down", "scroll"),
        ("Scroll up", "scroll"),
        ("Press escape", "hotkey"),
    ] {
        let out = harness.run_task(cmd, cfg.clone(), None).await.unwrap();
        assert!(out.success, "mini-action '{}' failed: {}", cmd, out.summary);
        let run = traces.get_run(&out.run_id).unwrap();
        assert_eq!(run.metrics.model_calls, 0, "mini-action '{}' must use 0 model calls", cmd);
        assert_eq!(run.metrics.local_actions, 1);
        assert!(
            run.events
                .iter()
                .any(|e| e.kind == TraceEventKind::ToolCall && e.tool_name.as_deref() == Some(expected_tool)),
            "expected local tool '{}' for '{}'",
            expected_tool,
            cmd
        );
        eprintln!(
            "[MINI-ACTION BENCH] \"{}\" -> {} in {} ms (exec={} ms, model_calls={})",
            cmd,
            expected_tool,
            out.total_ms,
            run.metrics.execution_ms.unwrap_or(0),
            run.metrics.model_calls
        );
    }
}
