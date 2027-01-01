use buadive_core::{AppConfig, ProviderKind};
use buadive_providers::{ProviderEngine, TurnRequest};
use std::time::Instant;

fn planning_fixture() -> (&'static str, &'static str) {
    let sys = r#"You plan actions for a Windows UI Automation renderer. Output one JSON object only. No external tools or shell. Batch independent actions in order:
{"thought":"short plan","steps":[{"tool":"click","args":{"id":"e1"}}]}
Available tools: type_text {id,text,clear,press_enter}, click {id}, toggle {id}, done {summary}."#;
    let prompt = r#"GOAL: Type 'BUADive' into the edit box, click Submit Query, toggle Enable Turbo, and click Increment Counter, then call done.
UI:
e2 edit "" @(180,95) [val]
e3 btn "Submit Query" @(350,95) [inv]
e4 check "Enable Turbo" (unchecked) @(120,145) [tog]
e5 btn "Increment Counter" @(310,145) [inv]"#;
    (sys, prompt)
}

/// Explicit, synthetic subscription benchmark. Does not use the desktop or saved tasks.
#[tokio::test]
#[ignore = "Uses signed-in provider quota for a fixed series of planning prompts"]
async fn effort_switch_latency() -> anyhow::Result<()> {
    use buadive_core::ReasoningEffort::{Low, Medium, High, XHigh};
    let cfg = AppConfig::load();
    let engine = ProviderEngine::new().with_cli_isolation(true);
    let (sys, prompt) = planning_fixture();
    let mut failed = 0;
    for (provider, model) in [
        (ProviderKind::Antigravity, "gemini-helium"),
        (ProviderKind::Antigravity, "gemini-4-hydrogen"),
        (ProviderKind::Claude, "claude-sonnet-5-6"),
        (ProviderKind::Codex, "gpt-6.1-terra"),
    ] {
        if std::env::var("DIVE_BENCH_PROVIDER").is_ok_and(|p| p != provider.id()) { continue; }
        let google = provider == ProviderKind::Antigravity;
        let levels = if google { vec![Low, Medium, High, XHigh] }
            else { vec![Low, Low, Medium, Medium, Low, Low, Medium, Medium, Low] };
        let mut previous = None;
        for effort in levels {
            let mode = match previous {
                None => "first",
                Some(e) if e == effort => "repeat",
                Some(_) => "switch",
            };
            let req = TurnRequest {
                system_prompt: sys.into(), prompt: prompt.into(), images: vec![], model: model.into(),
                effort, codex_fast: false, new_session: previous.is_none(),
            };
            let start = Instant::now();
            let response = tokio::time::timeout(std::time::Duration::from_secs(50),
                engine.send_turn(&provider, cfg.api(), &req, None)).await;
            let ms = start.elapsed().as_millis();
            let valid = match response {
                Ok(Ok(r)) => {
                    let text = r.raw_text.trim().trim_start_matches("```json").trim_end_matches("```").trim();
                    serde_json::from_str::<serde_json::Value>(text).ok().is_some_and(|v| {
                        let steps = &v["steps"];
                        ["type_text","click","toggle","click","done"].iter().enumerate()
                            .all(|(i,t)| steps[i]["tool"] == *t)
                            && ["e2","e3","e4","e5"].iter().enumerate()
                                .all(|(i,id)| steps[i]["args"]["id"] == *id)
                            && steps[0]["args"]["text"] == "BUADive"
                    })
                },
                Ok(Err(err)) => { eprintln!("Provider failure: {err}"); false },
                Err(_) => { eprintln!("Timeout"); false },
            };
            println!("PAIR,{model},{},{mode},{ms},{valid}", effort.as_str());
            if !valid { failed += 1; }
            previous = Some(effort);
        }
        engine.disconnect(&provider).await;
    }
    engine.shutdown_all().await;
    anyhow::ensure!(failed == 0, "{failed} invalid responses");
    Ok(())
}

/// Separate service latency from desktop inspection and tool execution.
#[tokio::test]
#[ignore = "Uses one real request on the selected subscription"]
async fn text_only_latency() -> anyhow::Result<()> {
    let cfg = AppConfig::load();
    anyhow::ensure!(
        cfg.provider == ProviderKind::Antigravity,
        "Select Antigravity first"
    );
    let engine = ProviderEngine::new().for_account(cfg.account_id(&cfg.provider));
    let request = TurnRequest {
        system_prompt: "Connection check. No tools.".into(),
        prompt: "Reply with exactly READY.".into(),
        images: vec![],
        model: cfg.model.clone(),
        effort: cfg.reasoning_effort,
        codex_fast: false,
        new_session: true,
    };
    let start = Instant::now();
    let result = engine
        .send_turn(&cfg.provider, cfg.api(), &request, None)
        .await;
    println!(
        "{} text-only wall time: {:?}",
        cfg.model_pill_label(),
        start.elapsed()
    );
    engine.shutdown_all().await;
    let response = result?;
    anyhow::ensure!(
        response
            .raw_text
            .trim()
            .trim_end_matches('.')
            .eq_ignore_ascii_case("ready"),
        "Provider returned an unexpected reply"
    );
    Ok(())
}

/// Measures pure warm-session turn latency (excluding CLI cold-start) across multiple
/// subscription models on a compact 4-control UIA planning prompt.
#[tokio::test]
#[ignore = "Runs one compact warm planning turn per tested subscription model"]
async fn warm_model_shootout() -> anyhow::Result<()> {
    use buadive_core::ReasoningEffort;
    let cfg = AppConfig::load();
    let engine = ProviderEngine::new();
    let (sys, prompt) = planning_fixture();

    let targets: &[(ProviderKind, &str)] = &[
        (ProviderKind::OpenCode, "opencode/deepseek-v4.1-flash-free"),
        (ProviderKind::Codex, "gpt-6.1-terra"),
        (ProviderKind::Codex, "gpt-6.3-astra"),
        (ProviderKind::Codex, "gpt-6.2-sol"),
        (ProviderKind::Codex, "gpt-6-luna"),
        (ProviderKind::Antigravity, "gemini-4-neon"),
        (ProviderKind::Antigravity, "gemini-helium"),
    ];

    // Pre-warm each provider CLI once off-the-clock so cold start is strictly 0ms.
    for (prov, warmup_model) in [
        (ProviderKind::OpenCode, "opencode/deepseek-v4.1-flash-free"),
        (ProviderKind::Codex, "gpt-6.1-terra"),
        (ProviderKind::Antigravity, "gemini-helium"),
    ] {
        let warm_req = TurnRequest {
            system_prompt: "Connection check. No tools.".into(),
            prompt: "Reply OK.".into(),
            images: vec![],
            model: warmup_model.into(),
            effort: ReasoningEffort::Low,
            codex_fast: false,
            new_session: true,
        };
        let _ = engine.send_turn(&prov, cfg.api(), &warm_req, None).await;
    }

    println!("\n=== WARM MODEL SHOOTOUT (0ms CLI cold start, low effort) ===");
    for (prov, model) in targets {
        let req = TurnRequest {
            system_prompt: sys.into(),
            prompt: prompt.into(),
            images: vec![],
            model: (*model).into(),
            effort: ReasoningEffort::Low,
            codex_fast: false,
            new_session: true,
        };
        let t0 = Instant::now();
        match engine.send_turn(prov, cfg.api(), &req, None).await {
            Ok(resp) => {
                let ms = t0.elapsed().as_millis();
                let parsed = buadive_providers::extract_decision(&resp.raw_text);
                let step_cnt = match &parsed {
                    Ok(buadive_providers::AgentDecision::Steps { steps, .. }) => steps.len(),
                    Ok(_) => 1,
                    Err(_) => 0,
                };
                println!(
                    "WARM | {:<11} | {:<34} | {:>5} ms | valid={} | steps={}",
                    prov.id(),
                    model,
                    ms,
                    parsed.is_ok(),
                    step_cnt
                );
            }
            Err(e) => {
                println!(
                    "WARM | {:<11} | {:<34} | {:>5} ms | ERR: {e:#}",
                    prov.id(),
                    model,
                    t0.elapsed().as_millis()
                );
            }
        }
    }
    engine.shutdown_all().await;
    Ok(())
}
