//! Deterministic shortcuts only for complete, unambiguous requests. Do not
//! infer account actions or arbitrary URLs from a partial transcript.
use buadive_uia::UiSnapshot;
use serde_json::{json, Value};

fn command(goal: &str) -> String {
    let text = goal.trim().trim_end_matches(['.', '!', '?']).to_ascii_lowercase();
    let mut rest = text.as_str();
    for prefix in ["uh, ", "uh ", "again you ", "can you ", "please "] {
        rest = rest.strip_prefix(prefix).unwrap_or(rest);
    }
    rest.to_string()
}

pub fn launch(goal: &str) -> Option<(&'static str, Value)> {
    let cmd = command(goal);
    let name = cmd.strip_prefix("open ").or_else(|| cmd.strip_prefix("go to "))?;
    match name {
        "youtube" | "you tube" => Some(("open_url", json!({"url":"https://www.youtube.com/"}))),
        "github" => Some(("open_url", json!({"url":"https://github.com/"}))),
        "google" => Some(("open_url", json!({"url":"https://www.google.com/"}))),
        "calculator" | "notepad" => Some(("open_app", json!({"app":name}))),
        _ => None,
    }
}

/// Only an explicit conjunction may delimit an early launch. "Open YouTube
/// Music", for example, must never dispatch a YouTube home page instead.
pub fn early_launch(input: &buadive_core::SteerEvent) -> Option<(&'static str, Value)> {
    if !input.is_final {
        let cmd = command(&input.text);
        if let Some(start) = cmd.strip_suffix(" and").or_else(|| cmd.strip_suffix(" then")) {
            return launch(start.trim_end_matches(','));
        }
    }
    launch(&input.text)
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
        assert_eq!(early_launch(&partial("Open YouTube and")), launch("Open YouTube"));
        assert!(early_launch(&partial("Open YouTube Music")).is_none());
        assert!(early_launch(&partial("Open my account")).is_none());
        assert!(early_launch(&partial("Don't open YouTube")).is_none());
    }

    #[test]
    fn launch_only_exact_goals() {
        assert!(launch("Uh again you open Youtube.").is_some());
        assert!(launch("open youtube and find music").is_none());
        assert!(launch("do not open YouTube").is_none());
        assert!(launch("open youtube.example").is_none());
        assert!(playback("pause it", &UiSnapshot::default()).is_none());
    }
}
