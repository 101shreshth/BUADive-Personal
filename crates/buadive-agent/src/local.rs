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
            "oh, ",
            "oh ",
            "hey, ",
            "hey ",
            "yo, ",
            "yo ",
            "bro, ",
            "bro ",
            "okay, ",
            "okay ",
            "ok, ",
            "ok ",
            "alright, ",
            "alright ",
            "cool, ",
            "cool ",
            "nice, ",
            "nice ",
            "yeah, ",
            "yeah ",
            "yes, ",
            "yes ",
            "so, ",
            "so ",
            "but, ",
            "but ",
            "and, ",
            "and ",
            "now, ",
            "now ",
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
    if let Some(action) = instant_scroll(&cmd).or_else(|| instant_nav_hotkey(&cmd)) {
        return Some(action);
    }
    let name = cmd
        .strip_prefix("open ")
        .or_else(|| cmd.strip_prefix("go to "))
        .or_else(|| cmd.strip_prefix("launch "))
        .or_else(|| cmd.strip_prefix("start "))?
        .trim();
    let (name, explicit_browser) = [
        " on my browser",
        " in my browser",
        " on browser",
        " in browser",
        " on the browser",
        " in the browser",
        " in this",
        " here",
    ]
    .iter()
    .find_map(|sfx| name.strip_suffix(sfx).map(|s| (s.trim(), sfx.contains("browser"))))
    .unwrap_or((name, false));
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
        "excalidraw" | "excaliber draw" | "excalibur draw" => {
            Some(("open_url", json!({"url":"https://excalidraw.com/"})))
        }
        "figma" => Some(("open_url", json!({"url":"https://www.figma.com/"}))),
        "krea" | "krea ai" => Some(("open_url", json!({"url":"https://www.krea.ai/"}))),
        "reddit" => Some(("open_url", json!({"url":"https://www.reddit.com/"}))),
        "linkedin" | "linked in" => Some(("open_url", json!({"url":"https://www.linkedin.com/"}))),
        "notion" => Some(("open_url", json!({"url":"https://www.notion.so/"}))),
        "vercel" => Some(("open_url", json!({"url":"https://vercel.com/"}))),
        "perplexity" => Some(("open_url", json!({"url":"https://www.perplexity.ai/"}))),
        "netflix" => Some(("open_url", json!({"url":"https://www.netflix.com/"}))),
        "twitch" => Some(("open_url", json!({"url":"https://www.twitch.tv/"}))),
        "instagram" => Some(("open_url", json!({"url":"https://www.instagram.com/"}))),
        "amazon" => Some(("open_url", json!({"url":"https://www.amazon.com/"}))),
        "wikipedia" => Some(("open_url", json!({"url":"https://www.wikipedia.org/"}))),
        "google drive" | "drive" => Some(("open_url", json!({"url":"https://drive.google.com/"}))),
        "google calendar" | "calendar" => Some(("open_url", json!({"url":"https://calendar.google.com/"}))),
        "google maps" | "maps" => Some(("open_url", json!({"url":"https://maps.google.com/"}))),
        "browser" | "my browser" | "the browser" | "web browser" => {
            Some(("window_control", json!({"action":"focus","title":"browser"})))
        }
        "dia" | "dia browser" => Some(("open_app", json!({"app":"Dia"}))),
        "chess" | "chess.com" | "chess dot com" => Some(("open_url", json!({"url":"https://www.chess.com/"}))),
        "krillion" | "krillian" | "krilion" | "krilian" | "grillian" | "guralian" | "crillion"
        | "krillion game" => Some(("open_url", json!({"url":"https://krillion.io/"}))),
        "downloads" | "my downloads" | "downloads folder" | "file explorer downloads" => {
            Some(("open_path", json!({"path":"Downloads"})))
        }
        "desktop" | "my desktop" | "desktop folder" => Some(("open_path", json!({"path":"Desktop"}))),
        "documents" | "my documents" | "documents folder" => {
            Some(("open_path", json!({"path":"Documents"})))
        }
        "pictures" | "my pictures" | "pictures folder" => {
            Some(("open_path", json!({"path":"Pictures"})))
        }
        "videos" | "my videos" | "videos folder" => Some(("open_path", json!({"path":"Videos"}))),
        "music" | "my music" | "music folder" => Some(("open_path", json!({"path":"Music"}))),
        "file explorer" | "my file explorer" | "files" => Some(("open_app", json!({"app":"explorer"}))),
        "calculator" | "calc" | "notepad" | "spotify" | "discord" | "explorer" | "settings"
        | "paint" | "ms paint" | "microsoft paint" | "blender" | "audacity" | "capcut"
        | "terminal" | "powershell" => {
            let app_key = match name {
                "ms paint" | "microsoft paint" => "paint",
                other => other,
            };
            Some(("open_app", json!({"app": app_key})))
        }
        _ => {
            // Direct bare domain like "excalidraw.com", "krea.ai", "rust-lang.org"
            if !name.contains(char::is_whitespace)
                && [".com", ".ai", ".io", ".org", ".dev", ".app", ".net", ".co", ".gg", ".tv", ".so"]
                    .iter()
                    .any(|tld| name.ends_with(tld) && name.len() > tld.len() + 1)
            {
                return Some(("open_url", json!({"url": format!("https://{name}")})));
            }
            // Explicit "open <X> on my browser" -> instant Google search with 0 LLM turns!
            if explicit_browser && name.len() >= 2 && !name.starts_with("my ") {
                return Some((
                    "open_url",
                    json!({"url": format!("https://www.google.com/search?q={}", encode_query_param(name))}),
                ));
            }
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

/// Instant <20ms local fast-path for unambiguous scroll voice/text commands.
fn instant_scroll(cmd: &str) -> Option<(&'static str, Value)> {
    let normalized = cmd
        .strip_prefix("keep ")
        .unwrap_or(cmd)
        .trim();
    let rest = normalized.strip_prefix("scroll ")?.trim();
    let (dir, amount) = match rest {
        "down" | "down more" | "more down" | "further down" | "more" => ("down", 7),
        "down a bit" | "down a little" | "a bit down" | "a little down" => ("down", 4),
        "down a lot" | "way down" | "all the way down" | "to bottom" | "to the bottom" => ("down", 12),
        "up" | "back up" | "up more" | "more up" | "further up" => ("up", 7),
        "up a bit" | "up a little" | "a bit up" | "a little up" | "back up a bit" | "back up a little" => ("up", 4),
        "up a lot" | "way up" | "all the way up" | "back up a lot" | "to top" | "to the top" => ("up", 12),
        "left" | "more left" | "left more" => ("left", 6),
        "right" | "more right" | "right more" => ("right", 6),
        _ => return None,
    };
    Some(("scroll", json!({"direction": dir, "amount": amount})))
}

/// Instant <20ms local fast-path for standard browser/desktop navigation hotkeys.
fn instant_nav_hotkey(cmd: &str) -> Option<(&'static str, Value)> {
    match cmd {
        "go back" | "navigate back" => Some(("hotkey", json!({"keys": "alt+left"}))),
        "go forward" | "navigate forward" => Some(("hotkey", json!({"keys": "alt+right"}))),
        "refresh" | "reload" | "refresh page" | "reload page" | "refresh this page" | "reload this page" => {
            Some(("hotkey", json!({"keys": "ctrl+r"})))
        }
        "close tab" | "close this tab" => Some(("hotkey", json!({"keys": "ctrl+w"}))),
        "new tab" | "open new tab" | "open a new tab" => Some(("hotkey", json!({"keys": "ctrl+t"}))),
        _ => None,
    }
}

/// Instant YouTube deep-search launcher: turns `"open skydive's launch video on youtube"`,
/// `"play lofi beats on youtube"`, `"put a youtube video about rust"`, or `"search youtube for X"`
/// directly into `open_url("https://www.youtube.com/results?search_query=...")` with zero wasted
/// screenshot/list_apps turns. When the user asked to open/play/watch/put a video, sets
/// `has_trailing_clause = true` so the LLM immediately clicks the matching `/watch?v=` result.
fn youtube_search_launch(goal: &str, is_final: bool) -> Option<LocalLaunch> {
    let cmd = command(goal);
    let (query, should_open_video) = if let Some(q) = cmd
        .strip_prefix("search youtube for ")
        .or_else(|| cmd.strip_prefix("search on youtube for "))
        .or_else(|| cmd.strip_prefix("search youtube "))
    {
        if !is_final {
            return None;
        }
        (q.trim(), false)
    } else if let Some(head) = cmd.strip_suffix(" on youtube") {
        let q = head
            .strip_prefix("open ")
            .or_else(|| head.strip_prefix("play "))
            .or_else(|| head.strip_prefix("watch "))
            .or_else(|| head.strip_prefix("put on "))
            .or_else(|| head.strip_prefix("put "))
            .or_else(|| head.strip_prefix("find "))
            .or_else(|| head.strip_prefix("look up "))
            .or_else(|| head.strip_prefix("pull up "))?
            .trim();
        (q, true)
    } else if is_final {
        let rest = cmd
            .strip_prefix("open ")
            .or_else(|| cmd.strip_prefix("play "))
            .or_else(|| cmd.strip_prefix("watch "))
            .or_else(|| cmd.strip_prefix("put on "))
            .or_else(|| cmd.strip_prefix("put "))?;
        let after_yt = rest
            .strip_prefix("a youtube video ")
            .or_else(|| rest.strip_prefix("youtube video "))
            .or_else(|| rest.strip_prefix("a yt video "))
            .or_else(|| rest.strip_prefix("yt video "))?;
        let q = after_yt
            .strip_prefix("of ")
            .or_else(|| after_yt.strip_prefix("about "))
            .or_else(|| after_yt.strip_prefix("on "))
            .or_else(|| after_yt.strip_prefix("for "))
            .unwrap_or(after_yt)
            .trim();
        (q, true)
    } else {
        return None;
    };

    let clean = query
        .trim_start_matches("a ")
        .trim_start_matches("the ")
        .trim();
    if clean.len() < 2 || matches!(clean, "video" | "videos" | "music" | "something" | "this" | "that" | "it") {
        return None;
    }

    let url = format!(
        "https://www.youtube.com/results?search_query={}",
        encode_query_param(clean)
    );
    Some(LocalLaunch {
        tool: "open_url",
        args: json!({"url": url}),
        has_trailing_clause: should_open_video || !is_final,
    })
}

fn encode_query_param(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    let mut prev_space = false;
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
                prev_space = false;
            }
            b' ' | b'\t' | b'\n' | b'\r' => {
                if !prev_space && !out.is_empty() {
                    out.push('+');
                    prev_space = true;
                }
            }
            other => {
                out.push_str(&format!("%{:02X}", other));
                prev_space = false;
            }
        }
    }
    while out.ends_with('+') {
        out.pop();
    }
    out
}

/// Instant <15ms fast-path for `"open (my) file explorer and go to downloads/desktop/documents"`
/// and `"search <query> on google"` / `"google <query>"` (when final).
fn direct_folder_or_web_search(goal: &str, is_final: bool) -> Option<LocalLaunch> {
    let cmd = command(goal);
    for (needle, folder) in [
        ("go to downloads", "Downloads"),
        ("to downloads", "Downloads"),
        ("go to desktop", "Desktop"),
        ("go to documents", "Documents"),
        ("go to pictures", "Pictures"),
        ("go to videos", "Videos"),
    ] {
        if cmd.contains("explorer") && cmd.ends_with(needle) {
            return Some(LocalLaunch {
                tool: "open_path",
                args: json!({"path": folder}),
                has_trailing_clause: !is_final,
            });
        }
    }
    if is_final {
        let google_q = cmd
            .strip_prefix("google ")
            .or_else(|| cmd.strip_prefix("search google for "))
            .or_else(|| cmd.strip_prefix("search on google for "))
            .or_else(|| {
                cmd.strip_suffix(" on google").and_then(|h| {
                    h.strip_prefix("search ")
                        .or_else(|| h.strip_prefix("search for "))
                        .or_else(|| h.strip_prefix("look up "))
                })
            });
        if let Some(q) = google_q.map(str::trim).filter(|q| q.len() >= 2) {
            return Some(LocalLaunch {
                tool: "open_url",
                args: json!({"url": format!("https://www.google.com/search?q={}", encode_query_param(q))}),
                has_trailing_clause: false,
            });
        }
    }
    None
}

/// Dispatches unambiguous launches immediately — including mid-sentence prefixes like
/// "open google docs and", "open calculator and", or "open blender, delete the cube"
/// so the browser or desktop app opens in <25ms WHILE the user keeps speaking!
pub fn early_launch(input: &buadive_core::SteerEvent, apps: Option<&AppCatalog>) -> Option<LocalLaunch> {
    if let Some(special) = direct_folder_or_web_search(&input.text, input.is_final) {
        return Some(special);
    }
    if let Some((tool, args)) = launch_with_catalog(&input.text, apps) {
        return Some(LocalLaunch {
            tool,
            args,
            has_trailing_clause: !input.is_final,
        });
    }
    if let Some(yt) = youtube_search_launch(&input.text, input.is_final) {
        return Some(yt);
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

/// Location questions point to an existing control or text. Preserve filenames and punctuation.
pub(crate) fn location_query(goal: &str) -> Option<String> {
    let cmd = command(goal);
    let mut q = ["show me where ", "show where ", "where exactly is ", "where is ",
        "where's ", "where’s ", "where can i find ", "where does it say ", "point out ",
        "point to ", "highlight ", "locate ", "find on screen "]
        .iter().find_map(|prefix| cmd.strip_prefix(prefix))?.trim();
    for suffix in [" please", " on my screen", " on the screen", " on this page", " on screen",
        " written", " located", " shown", " is", " appears"] {
        q = q.strip_suffix(suffix).unwrap_or(q).trim();
    }
    for prefix in ["is ", "it says ", "it reads ", "i can find ", "the ", "file named ",
        "file called ", "file ", "words ", "word ", "phrase ", "text "] {
        q = q.strip_prefix(prefix).unwrap_or(q).trim();
    }
    for suffix in [" file", " button", " link"] {
        q = q.strip_suffix(suffix).unwrap_or(q).trim();
    }
    let q = q.trim_matches(['"', '\'', '“', '”', '‘', '’']).trim();
    (!q.is_empty()).then(|| q.to_lowercase())
}

fn contains_phrase(text: &str, q: &str) -> bool {
    text.match_indices(q).any(|(i, _)| {
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        !text[..i].chars().next_back().is_some_and(is_word)
            && !text[i + q.len()..].chars().next().is_some_and(is_word)
    })
}

pub(crate) fn point_out(goal: &str, snap: &UiSnapshot) -> Option<LocalLaunch> {
    let q = location_query(goal)?;
    let mut best = 0;
    let mut hit = None;
    for node in &snap.nodes {
        if node.rect.is_empty() || matches!(node.role.as_str(), "doc" | "window" | "pane") {
            continue;
        }
        let mut score = 0;
        for field in [node.name.as_str(), node.value.as_deref().unwrap_or("")] {
            let text = field.trim().to_lowercase();
            if text == q {
                score = 2;
                break;
            }
            // Never silently select the wrong file by matching a prefix like setup.exe.bak.
            if !q.contains('.') && q.chars().count() >= 3 && contains_phrase(&text, &q) {
                score = 1;
            }
        }
        if score > best {
            best = score;
            hit = Some(node);
        } else if score == best && hit.is_some_and(|n| n.rect != node.rect) {
            hit = None;
        }
    }
    let node = hit?;
    let label = if best == 2 && node.name.eq_ignore_ascii_case(&q) {
        node.name.as_str()
    } else { &q };
    Some(LocalLaunch {
        tool: "annotate_screen",
        args: json!({"id": node.id, "label": label, "arrow": false}),
        has_trailing_clause: false,
    })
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
    fn location_questions_highlight_one_visible_match_without_opening_it() {
        let make = |name: &str, top| serde_json::from_value::<buadive_uia::UiNode>(json!({
            "id": format!("e{top}"), "role":"item", "name":name, "actions":[],
            "rect":{"left":12, "top":top, "right":252, "bottom":top+24}
        })).unwrap();
        let mut snap = UiSnapshot::default();
        snap.nodes.push(make("Report.pdf", 10));
        snap.nodes.push(make("Report.pdf.bak", 40));
        snap.nodes.push(make("Your payment is due on Friday", 70));
        for goal in ["Show me where the file Report.pdf is", "Where is report.pdf?",
            "Can you point to the Report.pdf file?"] {
            let launch = point_out(goal, &snap).unwrap();
            assert_eq!(launch.tool, "annotate_screen");
            assert_eq!(launch.args["id"], "e10");
        }
        for goal in ["Where is 'payment' written?", "Show me where it says payment is due",
            "Show me where payment is written",
            "Where does it say Friday?"] {
            assert_eq!(point_out(goal, &snap).unwrap().args["id"], "e70");
        }
        snap.nodes.push(make("Payment history", 100));
        for goal in ["Where is payment written", "Where is pay", "Open Report.pdf",
            "Where is missing.pdf", "Show me where report.pdf is and open it"] {
            assert!(point_out(goal, &snap).is_none(), "{goal}");
        }
    }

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

    #[test]
    fn fast_paths_scroll_nav_and_youtube_video_queries() {
        use buadive_core::SteerEvent;
        let final_ev = |text| SteerEvent::voice_final(text, 6);
        let partial_ev = |text| SteerEvent::voice_partial(text, text, 4);

        let sc = early_launch(&final_ev("Can you scroll down?"), None).unwrap();
        assert_eq!(sc.tool, "scroll");
        assert_eq!(sc.args["direction"], "down");
        assert!(!sc.has_trailing_clause);

        let sc_up = early_launch(&final_ev("Please scroll back up."), None).unwrap();
        assert_eq!(sc_up.tool, "scroll");
        assert_eq!(sc_up.args["direction"], "up");
        assert_eq!(sc_up.args["amount"], 7);

        let sc_lot = early_launch(&final_ev("Scroll back up a lot"), None).unwrap();
        assert_eq!(sc_lot.args["amount"], 12);

        let yt = early_launch(&final_ev("Can you open sky dive's launch video on youtube?"), None).unwrap();
        assert_eq!(yt.tool, "open_url");
        assert_eq!(
            yt.args["url"],
            "https://www.youtube.com/results?search_query=sky+dive%27s+launch+video"
        );
        assert!(yt.has_trailing_clause);

        let yt_put = early_launch(&final_ev("Put a youtube video about rust async"), None).unwrap();
        assert_eq!(yt_put.tool, "open_url");
        assert_eq!(
            yt_put.args["url"],
            "https://www.youtube.com/results?search_query=rust+async"
        );
        assert!(yt_put.has_trailing_clause);

        let yt_search = early_launch(&final_ev("Search youtube for blender donut"), None).unwrap();
        assert_eq!(yt_search.tool, "open_url");
        assert!(!yt_search.has_trailing_clause);

        // Partial "Search youtube for..." waits until utterance finishes so query isn't cut off
        assert!(early_launch(&partial_ev("Search youtube for blender"), None).is_none());

        let back = early_launch(&final_ev("Go back"), None).unwrap();
        assert_eq!(back.tool, "hotkey");
        assert_eq!(back.args["keys"], "alt+left");

        let browser_q = early_launch(&final_ev("Can you open Krillian on my browser?"), None).unwrap();
        assert_eq!(browser_q.tool, "open_url");
        assert_eq!(browser_q.args["url"], "https://krillion.io/");
        assert!(!browser_q.has_trailing_clause);

        let browser_other = early_launch(&final_ev("Can you open zombocom on my browser?"), None).unwrap();
        assert_eq!(browser_other.tool, "open_url");
        assert_eq!(browser_other.args["url"], "https://www.google.com/search?q=zombocom");

        let excal = early_launch(&final_ev("Open excalidraw"), None).unwrap();
        assert_eq!(excal.args["url"], "https://excalidraw.com/");

        let bare = early_launch(&final_ev("Open krea.ai"), None).unwrap();
        assert_eq!(bare.args["url"], "https://krea.ai");

        let dl = early_launch(&final_ev("Can you open my file explorer and go to downloads"), None).unwrap();
        assert_eq!(dl.tool, "open_path");
        assert_eq!(dl.args["path"], "Downloads");
        assert!(!dl.has_trailing_clause);

        let chess = early_launch(&final_ev("Cool so can you go to chess.com"), None).unwrap();
        assert_eq!(chess.args["url"], "https://www.chess.com/");

        let li = early_launch(&final_ev("But can you open LinkedIn"), None).unwrap();
        assert_eq!(li.args["url"], "https://www.linkedin.com/");

        let g = early_launch(&final_ev("Search rust async on google"), None).unwrap();
        assert_eq!(g.args["url"], "https://www.google.com/search?q=rust+async");

        let br = early_launch(&final_ev("Ok, can you open my browser?"), None).unwrap();
        assert_eq!(br.tool, "window_control");
        assert_eq!(br.args["title"], "browser");

        let kr = early_launch(&final_ev("Can you open grillian in this."), None).unwrap();
        assert_eq!(kr.tool, "open_url");
        assert_eq!(kr.args["url"], "https://krillion.io/");
    }
}
