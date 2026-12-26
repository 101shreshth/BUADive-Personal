//! Manual Windows integration test. Use a temporary APPDATA and a built BUADIVE_TEST_EXE.
//! Only the sandbox window is observed. The model endpoint runs on loopback.
use buadive_agent::{AgentHarness, ToolExecutor};
use buadive_core::{AppConfig, ProviderKind, SteerEvent, SteeringHub, TraceStore};
use buadive_cursor::AppCatalog;
use buadive_providers::ProviderEngine;
use buadive_uia::UiaEngine;
use serde_json::{Value, json};
use std::{
    process::{Child, Command},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    time::timeout,
};

struct Sandbox(Child);
impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn event(n: u64, goal: &str) -> SteerEvent {
    SteerEvent::voice_final(goal, goal.split_whitespace().count())
        .in_session(123)
        .in_utterance(n)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "Starts a temporary Windows sandbox and a scripted loopback provider"]
async fn interruptions_resume_in_reverse_order_without_replaying_steps() {
    let root = std::path::PathBuf::from(std::env::var_os("APPDATA").unwrap());
    assert!(
        root.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("buadive-test-")
    );
    let state = root.join("sandbox.json");
    let _sandbox = Sandbox(
        Command::new(std::env::var_os("BUADIVE_TEST_EXE").unwrap())
            .args(["sandbox-window", "--state-file"])
            .arg(&state)
            .spawn()
            .unwrap(),
    );
    let hwnd = timeout(Duration::from_secs(10), async {
        loop {
            if let Some(hwnd) = std::fs::read(&state)
                .ok()
                .and_then(|data| serde_json::from_slice::<Value>(&data).ok())
                .and_then(|s| s["hwnd"].as_i64())
                .filter(|&h| h != 0)
            {
                break hwnd as isize;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap();
    let hub = SteeringHub::new();
    let traces = TraceStore::new();
    let mut trace = traces.subscribe();
    let mut rx = hub.subscribe();
    let harness = AgentHarness::new(
        ProviderEngine::new(),
        ToolExecutor::new(UiaEngine::start().unwrap(), None, AppCatalog::new_indexed()),
        traces,
        hub.clone(),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut cfg = AppConfig::default();
    cfg.provider = ProviderKind::OpenAiByok;
    cfg.byok.openai_base_url = format!("http://{}", listener.local_addr().unwrap());
    cfg.byok.openai_api_key = "sandbox".into();
    cfg.animate_cursor = false;

    let server = async {
        for n in 0..5 {
            let mut stream = BufReader::new(listener.accept().await.unwrap().0);
            let mut length = 0;
            loop {
                let mut line = String::new();
                assert!(stream.read_line(&mut line).await.unwrap() > 0);
                if line.trim().is_empty() {
                    break;
                }
                if let Some(v) = line.to_lowercase().strip_prefix("content-length: ") {
                    length = v.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            stream.read_exact(&mut body).await.unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            let prompt = body["messages"][1]["content"][0]["text"].as_str().unwrap();
            let decision = match n {
                0 => json!({"steps":[{"tool":"list_apps","args":{"query":"calculator"}},
                    {"tool":"wait","args":{"wait_for":"IMPOSSIBLE_TEST_MARKER","ms":30000}}]}),
                1 => {
                    assert!(prompt.contains("USER GOAL: Check the second item"));
                    hub.send(event(3, "Check the third item"));
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
                2 => {
                    assert!(prompt.contains("USER GOAL: Check the third item"));
                    json!({"steps":[{"tool":"done","args":{"summary":"Third item checked"}}]})
                }
                3 => {
                    assert!(
                        prompt.contains("[RESUMED TASK]")
                            && prompt.contains("GOAL: Check the second item")
                    );
                    json!({"done":"Second item checked"})
                }
                _ => {
                    assert!(
                        prompt.contains("[RESUMED TASK]")
                            && prompt.contains("GOAL: Check the first item")
                    );
                    assert!(prompt.contains("installed apps"), "lost list_apps progress");
                    json!({"done":"First item checked"})
                }
            };
            let json =
                json!({"choices":[{"message":{"content":decision.to_string()}}]}).to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{}",
                json.len(),
                json
            );
            stream
                .get_mut()
                .write_all(response.as_bytes())
                .await
                .unwrap();
            if n == 0 {
                while let Ok((_, e)) = trace.recv().await {
                    if e.title == "Tool: wait" {
                        hub.send(event(2, "Check the second item"));
                        break;
                    }
                }
            }
        }
    };
    let run = harness.run_with_events(
        event(1, "Check the first item"),
        cfg,
        Some(hwnd),
        None,
        &mut rx,
    );
    let (result, _) = timeout(Duration::from_secs(24), async { tokio::join!(run, server) })
        .await
        .unwrap();
    let result = result.unwrap();
    assert!(result.success);
    assert_eq!(result.summary, "First item checked");
    let run = harness.traces.latest_run().unwrap();
    assert_eq!(
        run.events
            .iter()
            .filter(|e| e.title == "Resuming task")
            .count(),
        2
    );
    assert_eq!(
        run.events
            .iter()
            .filter(|e| e.title == "Tool: list_apps")
            .count(),
        1
    );
}
