//! Deterministic shortcuts only for complete, unambiguous requests or clear
//! multi-clause prefixes ("open docs and type ..."). Never infer account
//! actions or arbitrary URLs from an ambiguous partial transcript.
use buadive_uia::UiSnapshot;
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct LocalLaunch {
    pub tool: &'static str,
    pub args: Value,
    /// True when the user's goal has more instructions after the launch (or is still streaming),
    /// so the harness must continue into the LLM loop after launching instead of calling Done.
    pub has_trailing_clause: bool,
}

fn command(goal: &str) -> String {
    let text = goal
        .trim()
        .trim_end_matches(['.', '!', '?'])
        .to_ascii_lowercase();
    let mut rest = text.as_str().trim();
    loop {
        let before = rest;
        for prefix in [
            "uh, ",
            "uh ",
            "um, ",
            "um ",
            "erm, ",
            "erm ",
            "hey, ",
            "hey ",
            "okay, ",
            "okay ",
            "ok, ",
            "ok ",
            "again you ",
            "can you ",
            "could you ",
            "would you ",
            "please ",
            "just ",
        ] {
            if let Some(stripped) = rest.strip_prefix(prefix) {
                rest = stripped.trim_start();
            }
        }
        if rest == before {
            break;
        }
    }
    rest.to_string()
}

pub fn launch(goal: &str) -> Option<(&'static str, Value)> {
    let cmd = command(goal);
    let name = cmd
        .strip_prefix("open ")
        .or_else(|| cmd.strip_prefix("go to "))
        .or_else(|| cmd.strip_prefix("launch "))
        .or_else(|| cmd.strip_prefix("start "))?
        .trim();
    match name {
        "youtube" | "you tube" => Some(("open_url", json!({"url":"https://www.youtube.com/"}))),
        "google docs" | "docs" | "google doc" | "a google doc" | "new doc" | "new google doc"
        | "a new doc" | "a new google doc" | "blank doc" | "blank google doc" => {
            Some(("open_url", json!({"url":"https://docs.new"})))
        }
        "google sheets" | "sheets" | "new sheet" | "a new sheet" => {
            Some(("open_url", json!({"url":"https://sheets.new"})))
        }
        "google slides" | "slides" | "new slide" | "a new slide" => {
            Some(("open_url", json!({"url":"https://slides.new"})))
        }
        "gmail" | "google mail" => Some(("open_url", json!({"url":"https://mail.google.com/"}))),
        "whatsapp" | "whats app" => Some(("open_url", json!({"url":"https://web.whatsapp.com/"}))),
        "x" | "twitter" => Some(("open_url", json!({"url":"https://x.com/"}))),
        "chatgpt" | "chat gpt" => Some(("open_url", json!({"url":"https://chatgpt.com/"}))),
        "claude" => Some(("open_url", json!({"url":"https://claude.ai/"}))),
        "gemini" => Some(("open_url", json!({"url":"https://gemini.google.com/"}))),
        "github" => Some(("open_url", json!({"url":"https://github.com/"}))),
        "google" => Some(("open_url", json!({"url":"https://www.google.com/"}))),
        "calculator" | "notepad" | "spotify" | "discord" | "explorer" | "settings" | "paint" => {
            Some(("open_app", json!({"app": name})))
        }
        _ => None,
    }
}

/// Dispatches unambiguous launches immediately — including mid-sentence prefixes like
/// "open google docs and" or "open docs and type what's up" so the browser opens in <30ms
/// WHILE the user keeps speaking the follow-up instruction!
/// "Open YouTube Music", by contrast, has no clause delimiter and never dispatches YouTube home.
pub fn early_launch(input: &buadive_core::SteerEvent) -> Option<LocalLaunch> {
    if let Some((tool, args)) = launch(&input.text) {
        return Some(LocalLaunch {
            tool,
            args,
            has_trailing_clause: !input.is_final,
        });
    }
    let cmd = command(&input.text);
    // 1. Mid-sentence trailing conjunction: "open docs and" / "open youtube then"
    if !input.is_final {
        if let Some(start) = cmd
            .strip_suffix(" and")
            .or_else(|| cmd.strip_suffix(" then"))
        {
            if let Some((tool, args)) = launch(start.trim_end_matches(',')) {
                return Some(LocalLaunch {
                    tool,
                    args,
                    has_trailing_clause: true,
                });
            }
        }
    }
    // 2. Multi-clause sentence: "open google docs and type what's up" / "open docs, type hello"
    for sep in [" and ", " then ", ", "] {
        if let Some((head, tail)) = cmd.split_once(sep) {
            if !tail.trim().is_empty() {
                if let Some((tool, args)) = launch(head.trim_end_matches(',')) {
                    return Some(LocalLaunch {
                        tool,
                        args,
                        has_trailing_clause: true,
                    });
                }
            }
        }
    }
    None
}

pub fn playback(goal: &str, snap: &UiSnapshot) -> Option<(&'static str, Value)> {
    let verb = match command(goal).as_str() {
        "pause" | "pause it" | "pause video" | "pause the video" | "pause this video" => "Pause",
        "resume" | "resume video" | "resume the video" | "play it" => "Play",
        _ => return None,
    };
    if !snap.nodes.iter().any(|n| n.role == "doc" && n.value.as_deref()
        .is_some_and(|url| url.starts_with("https://www.youtube.com/watch?"))) { return None; }
    let mut buttons = snap.nodes.iter().filter(|n| n.role == "btn" && n.is_enabled
        && (n.name == format!("{verb} (k)") || n.name == format!("{verb} keyboard shortcut k")));
    let button = buttons.next()?;
    buttons.next().is_none().then(|| ("click", json!({"id": button.id})))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launch_at_a_clear_clause_boundary() {
        use buadive_core::SteerEvent;
        let partial = |text| SteerEvent::voice_partial(text, text, 3);
        let final_ev = |text| SteerEvent::voice_final(text, 6);

        let yt = early_launch(&partial("Open YouTube and")).unwrap();
        assert_eq!((yt.tool, yt.args), launch("Open YouTube").unwrap());
        assert!(yt.has_trailing_clause);

        let docs_mid = early_launch(&partial("Uh, can you open Google Docs and")).unwrap();
        assert_eq!(docs_mid.tool, "open_url");
        assert_eq!(docs_mid.args["url"], "https://docs.new");
        assert!(docs_mid.has_trailing_clause);

        let docs_full = early_launch(&final_ev("Open docs and type what's up")).unwrap();
        assert_eq!(docs_full.tool, "open_url");
        assert_eq!(docs_full.args["url"], "https://docs.new");
        assert!(docs_full.has_trailing_clause);

        assert!(early_launch(&partial("Open YouTube Music")).is_none());
        assert!(early_launch(&partial("Open my account")).is_none());
        assert!(early_launch(&partial("Don't open YouTube")).is_none());
    }

    #[test]
    fn launch_only_exact_goals() {
        assert!(launch("Uh again you open Youtube.").is_some());
        assert_eq!(
            launch("Uh, can you open Google Docs.").unwrap().1["url"],
            "https://docs.new"
        );
        assert!(launch("open youtube and find music").is_none());
        assert!(launch("do not open YouTube").is_none());
        assert!(launch("open youtube.example").is_none());
        assert!(playback("pause it", &UiSnapshot::default()).is_none());
    }
}
