use parking_lot::RwLock;
use std::sync::Arc;

#[derive(Debug, Clone, Default)]
pub struct CorrectionContext {
    pub active_window_title: String,
    pub visible_labels: Vec<String>,
    pub installed_apps: Vec<String>,
    pub custom_vocabulary: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorrectionOutcome {
    pub raw_transcript: String,
    pub corrected: String,
    pub applied_replacements: Vec<(String, String)>,
}

impl CorrectionOutcome {
    pub fn was_modified(&self) -> bool {
        !self.applied_replacements.is_empty() && self.corrected != self.raw_transcript
    }
}

/// Pure-Rust context-aware speech normalizer (DIVE2.md §Voice / QwenDive).
///
/// Normalizes technical app/site/channel names using approved vocabulary and live UIA/window
/// context while ALWAYS preserving `raw_transcript` and NEVER rewriting quoted text, dictated
/// messages, recipients, or credentials.
#[derive(Clone, Default)]
pub struct ContextSpeechCorrector {
    ctx: Arc<RwLock<CorrectionContext>>,
}

const BUILTIN_HOMOPHONES: &[(&str, &str)] = &[
    ("x cali draw", "Excalidraw"),
    ("ex cali draw", "Excalidraw"),
    ("excaliber draw", "Excalidraw"),
    ("excalibur draw", "Excalidraw"),
    ("niko om lhew", "Niko Omilana"),
    ("nico om lhew", "Niko Omilana"),
    ("nico omilana", "Niko Omilana"),
    ("mister beast", "MrBeast"),
    ("mr beast", "MrBeast"),
    ("get hub", "GitHub"),
    ("git hub", "GitHub"),
    ("code x", "Codex"),
    ("whats app", "WhatsApp"),
    ("you tube", "YouTube"),
    ("crillion", "Krillion"),
    ("krillian", "Krillion"),
    ("grillian", "Krillion"),
    ("chat gpt", "ChatGPT"),
    ("linked in", "LinkedIn"),
    ("blender five point three", "Blender 5.3"),
    ("bua dive", "BUA Dive"),
];

impl ContextSpeechCorrector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update_context(&self, ctx: CorrectionContext) {
        *self.ctx.write() = ctx;
    }

    pub fn set_visible_labels(&self, window_title: impl Into<String>, labels: Vec<String>) {
        let mut guard = self.ctx.write();
        guard.active_window_title = window_title.into();
        guard.visible_labels = labels;
    }

    pub fn set_installed_apps(&self, apps: Vec<String>) {
        self.ctx.write().installed_apps = apps;
    }

    pub fn correct(&self, raw: &str) -> CorrectionOutcome {
        let original = raw.trim().to_string();
        if original.is_empty() {
            return CorrectionOutcome {
                raw_transcript: original.clone(),
                corrected: original,
                applied_replacements: Vec::new(),
            };
        }

        // Never touch anything containing credential markers.
        let low_full = original.to_ascii_lowercase();
        if ["password", "passcode", "api key", "secret", "otp", "pin code", "verification code"]
            .iter()
            .any(|kw| low_full.contains(kw))
        {
            return CorrectionOutcome {
                raw_transcript: original.clone(),
                corrected: original,
                applied_replacements: Vec::new(),
            };
        }

        // Split into editable command prefix and protected dictated/quoted tail!
        let protected_start = protected_payload_start(&original);
        let (editable_part, protected_part) = original.split_at(protected_start);

        let mut working = editable_part.to_string();
        let mut applied = Vec::new();

        // 1. Approved technical/brand homophone normalization on word boundaries
        for &(from, to) in BUILTIN_HOMOPHONES {
            if let Some(updated) = replace_phrase_ci(&working, from, to) {
                applied.push((from.to_string(), to.to_string()));
                working = updated;
            }
        }

        // 2. Context-aware fuzzy matching against visible UIA labels / active window / custom vocab
        let ctx_snapshot = self.ctx.read().clone();
        let candidates = build_context_vocabulary(&ctx_snapshot);
        if !candidates.is_empty() {
            working = apply_context_vocab(&working, &candidates, &mut applied);
        }

        let corrected = format!("{}{}", working, protected_part);
        CorrectionOutcome {
            raw_transcript: original,
            corrected,
            applied_replacements: applied,
        }
    }
}

/// Finds the byte offset where quoted text or a dictated message payload begins so that
/// message bodies, comments, and quoted literals are NEVER rewritten!
fn protected_payload_start(s: &str) -> usize {
    let mut earliest = s.len();

    // Protect from the first quote onward
    for q in ['"', '\'', '“', '‘'] {
        if let Some(pos) = s.find(q) {
            // Skip apostrophes inside contractions like "don't" or "MrBeast's"
            if q == '\'' {
                let before_alnum = s[..pos].chars().next_back().is_some_and(|c| c.is_alphanumeric());
                let after_alnum = s[pos + 1..].chars().next().is_some_and(|c| c.is_alphanumeric());
                if before_alnum && after_alnum {
                    continue;
                }
            }
            earliest = earliest.min(pos);
        }
    }

    // Protect dictated message payloads after verbs like "type ", "comment ", "say ", "write "
    let low = s.to_ascii_lowercase();
    for marker in [
        "comment ",
        "type ",
        "write ",
        "say ",
        "reply ",
        "text them ",
        "message him ",
        "message her ",
        "tell him ",
        "tell her ",
        "tell them ",
    ] {
        if let Some(pos) = find_word_boundary_marker(&low, marker) {
            earliest = earliest.min(pos + marker.len());
        }
    }

    // Ensure valid UTF-8 char boundary
    while earliest > 0 && !s.is_char_boundary(earliest) {
        earliest -= 1;
    }
    earliest
}

fn find_word_boundary_marker(low: &str, marker: &str) -> Option<usize> {
    let mut offset = 0usize;
    while let Some(rel) = low[offset..].find(marker) {
        let pos = offset + rel;
        let boundary_ok = pos == 0
            || !low[..pos]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric());
        if boundary_ok {
            return Some(pos);
        }
        offset = pos + 1;
    }
    None
}

fn replace_phrase_ci(text: &str, needle_low: &str, replacement: &str) -> Option<String> {
    let low = text.to_ascii_lowercase();
    let mut result = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut changed = false;

    while let Some(rel) = low[cursor..].find(needle_low) {
        let start = cursor + rel;
        let end = start + needle_low.len();
        let left_ok = start == 0
            || !low[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric());
        let right_ok = end >= low.len()
            || !low[end..]
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric());

        if left_ok && right_ok && text.is_char_boundary(start) && text.is_char_boundary(end) {
            result.push_str(&text[cursor..start]);
            if &text[start..end] != replacement {
                changed = true;
            }
            result.push_str(replacement);
            cursor = end;
        } else {
            result.push_str(&text[cursor..end]);
            cursor = end;
        }
    }
    if !changed {
        return None;
    }
    result.push_str(&text[cursor..]);
    Some(result)
}

fn build_context_vocabulary(ctx: &CorrectionContext) -> Vec<String> {
    let mut vocab = Vec::new();
    for src in ctx
        .custom_vocabulary
        .iter()
        .chain(ctx.installed_apps.iter())
        .chain(ctx.visible_labels.iter())
    {
        let clean = src.trim();
        if clean.len() >= 5 && clean.len() <= 32 && clean.split_whitespace().count() <= 2 {
            if !vocab.iter().any(|v: &String| v.eq_ignore_ascii_case(clean)) {
                vocab.push(clean.to_string());
            }
        }
    }
    vocab
}

fn apply_context_vocab(
    text: &str,
    vocab: &[String],
    applied: &mut Vec<(String, String)>,
) -> String {
    // Only consider single-word fuzzy replacements for tokens >= 6 chars with edit distance == 1
    // (tight precision so normal English verbs/nouns are never corrupted!).
    let single_vocab: Vec<&str> = vocab
        .iter()
        .map(String::as_str)
        .filter(|v| !v.contains(char::is_whitespace) && v.len() >= 6)
        .collect();
    if single_vocab.is_empty() {
        return text.to_string();
    }

    let mut tokens: Vec<String> = text.split_whitespace().map(str::to_string).collect();
    for tok in &mut tokens {
        let trimmed = tok.trim_matches(|c: char| !c.is_alphanumeric());
        if trimmed.len() < 6 {
            continue;
        }
        let low = trimmed.to_ascii_lowercase();
        if is_common_english_word(&low) {
            continue;
        }
        let mut best: Option<(&str, usize)> = None;
        let mut ambiguous = false;
        for &cand in &single_vocab {
            let clow = cand.to_ascii_lowercase();
            if clow == low {
                best = None;
                break;
            }
            if clow.as_bytes().first() != low.as_bytes().first() {
                continue;
            }
            let d = levenshtein(&low, &clow);
            if d == 1 {
                if best.is_some() {
                    ambiguous = true;
                } else {
                    best = Some((cand, d));
                }
            }
        }
        if !ambiguous {
            if let Some((cand, _)) = best {
                applied.push((trimmed.to_string(), cand.to_string()));
                *tok = tok.replacen(trimmed, cand, 1);
            }
        }
    }
    tokens.join(" ")
}

fn is_common_english_word(w: &str) -> bool {
    matches!(
        w,
        "search" | "popular" | "videos" | "channel" | "window" | "browser" | "button" | "scroll"
            | "please" | "second" | "minute" | "folder" | "before" | "change" | "switch" | "return"
            | "delete" | "remove" | "cancel" | "finish" | "upload" | "create" | "making" | "trying"
    )
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0usize; b.len() + 1];
    for (i, &ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_technical_names_and_preserves_raw_transcript() {
        let corr = ContextSpeechCorrector::new();
        let out = corr.correct("Open X Cali draw and find Niko om lhew");
        assert_eq!(out.raw_transcript, "Open X Cali draw and find Niko om lhew");
        assert_eq!(out.corrected, "Open Excalidraw and find Niko Omilana");
        assert!(out.was_modified());
        assert_eq!(out.applied_replacements.len(), 2);
    }

    #[test]
    fn never_rewrites_quoted_text_dictated_messages_or_credentials() {
        let corr = ContextSpeechCorrector::new();

        // Dictated comment payload stays 100% verbatim!
        let c1 = corr.correct("Open You Tube and comment 'x cali draw is awesome'");
        assert_eq!(c1.corrected, "Open YouTube and comment 'x cali draw is awesome'");

        // Message after "type " stays 100% verbatim!
        let c2 = corr.correct("Go to Whats App and type get hub code x");
        assert_eq!(c2.corrected, "Go to WhatsApp and type get hub code x");

        // Credential context is never touched
        let c3 = corr.correct("Enter my password x cali draw");
        assert!(!c3.was_modified());
        assert_eq!(c3.corrected, c3.raw_transcript);
    }

    #[test]
    fn uses_live_context_vocabulary_for_tight_single_edit_typos() {
        let corr = ContextSpeechCorrector::new();
        corr.set_installed_apps(vec!["Blender".into(), "Audacity".into(), "Spotless".into()]);
        let out = corr.correct("Open Blendar");
        assert_eq!(out.corrected, "Open Blender");
        assert_eq!(out.raw_transcript, "Open Blendar");
    }
}
