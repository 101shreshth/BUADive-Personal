//! Deterministic shortcuts only for complete, unambiguous requests or clear
//! multi-clause prefixes ("open docs and type ...", "open blender, delete cube").
//! Also resolves installed Windows apps via `AppCatalog` so ANY installed app
//! launches in <25ms mid-sentence while the user is still speaking!
use buadive_cursor::AppCatalog;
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

#[allow(dead_code)]
pub fn launch(goal: &str) -> Option<(&'static str, Value)> {
    launch_with_catalog(goal, None)
}

pub fn launch_with_catalog(goal: &str, apps: Option<&AppCatalog>) -> Option<(&'static str, Value)> {
    // Preserve exact case for direct URLs (e.g. file:///C:/Users/... or https://...)
    let trimmed = goal.trim().trim_end_matches(['.', '!', '?']);
    let low = trimmed.to_ascii_lowercase();
    for prefix in ["open ", "go to ", "launch ", "start "] {
        if low.starts_with(prefix) {
            let raw_target = trimmed[prefix.len()..].trim();
            if raw_target.contains("://") && !raw_target.contains(char::is_whitespace) {
                return Some(("open_url", json!({"url": raw_target})));
            }
        }
    }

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
        "calculator" | "calc" | "notepad" | "spotify" | "discord" | "explorer" | "settings"
        | "paint" | "blender" | "audacity" | "capcut" | "terminal" | "powershell" => {
            Some(("open_app", json!({"app": name})))
        }
        _ => {
            // Dynamically match any installed Windows app in AppCatalog (exact or clean prefix match, >= 4 chars)
            if name.len() >= 4 && !name.contains('.') && !name.starts_with("my ") && !name.starts_with("the ") {
                if let Some(catalog) = apps {
                    if let Some(best) = catalog.search(Some(name), 1).into_iter().next() {
                        let best_low = best.name.to_ascii_lowercase();
                        let clean_prefix = best_low == name
                            || best_low
                                .strip_prefix(name)
                                .is_some_and(|rest| rest.starts_with(' ') || rest.starts_with('-'));
                        if clean_prefix {
                            return Some(("open_app", json!({"app": best.name})));
                        }
                    }
                }
            }
            None
        }
    }
}

/// Dispatches unambiguous launches immediately — including mid-sentence prefixes like
/// "open google docs and", "open calculator and", or "open blender, delete the cube"
/// so the browser or desktop app opens in <25ms WHILE the user keeps speaking!
pub fn early_launch(input: &buadive_core::SteerEvent, apps: Option<&AppCatalog>) -> Option<LocalLaunch> {
    if let Some((tool, args)) = launch_with_catalog(&input.text, apps) {
        return Some(LocalLaunch {
            tool,
            args,
            has_trailing_clause: !input.is_final,
        });
    }
    let raw = input.text.trim().trim_end_matches(['.', '!', '?']);
    let low = raw.to_ascii_lowercase();

    // 1. Trailing conjunction (works even on a paused partial like "Open Calculator and")
    for suffix in [" and", " then", ","] {
        if let Some(head) = low.strip_suffix(suffix) {
            let head_raw = &raw[..head.len()];
            if let Some((tool, args)) = launch_with_catalog(head_raw.trim_end_matches(','), apps) {
                return Some(LocalLaunch {
                    tool,
                    args,
                    has_trailing_clause: true,
                });
            }
        }
    }
    // 2. Multi-clause sentence: "open google docs and type what's up" / "open blender, dismiss splash"
    for sep in [" and ", " then ", ", "] {
        if let Some(pos) = low.find(sep) {
            let head_raw = &raw[..pos];
            let tail = &raw[pos + sep.len()..];
            if !tail.trim().is_empty() {
                if let Some((tool, args)) = launch_with_catalog(head_raw.trim_end_matches(','), apps) {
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

        let yt = early_launch(&partial("Open YouTube and"), None).unwrap();
        assert_eq!((yt.tool, yt.args), launch("Open YouTube").unwrap());
        assert!(yt.has_trailing_clause);

        let docs_mid = early_launch(&partial("Uh, can you open Google Docs and"), None).unwrap();
        assert_eq!(docs_mid.tool, "open_url");
        assert_eq!(docs_mid.args["url"], "https://docs.new");
        assert!(docs_mid.has_trailing_clause);

        let docs_full = early_launch(&final_ev("Open docs and type what's up"), None).unwrap();
        assert_eq!(docs_full.tool, "open_url");
        assert_eq!(docs_full.args["url"], "https://docs.new");
        assert!(docs_full.has_trailing_clause);

        let blender_comma = early_launch(&final_ev("Open Blender, delete the cube"), None).unwrap();
        assert_eq!(blender_comma.tool, "open_app");
        assert_eq!(blender_comma.args["app"], "blender");
        assert!(blender_comma.has_trailing_clause);

        let file_url = early_launch(
            &final_ev("Open file:///C:/Temp/Form.html and fill Full Name"),
            None,
        )
        .unwrap();
        assert_eq!(file_url.tool, "open_url");
        assert_eq!(file_url.args["url"], "file:///C:/Temp/Form.html");
        assert!(file_url.has_trailing_clause);

        assert!(early_launch(&partial("Open YouTube Music"), None).is_none());
        assert!(early_launch(&partial("Open my account"), None).is_none());
        assert!(early_launch(&partial("Don't open YouTube"), None).is_none());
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
