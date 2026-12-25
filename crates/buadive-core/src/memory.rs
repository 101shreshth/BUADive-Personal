use anyhow::{anyhow, Context, Result};
use chrono::Local;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct MemoryHit {
    pub file: String,
    pub heading: String,
    pub snippet: String,
    pub score: usize,
}

/// Persistent human-readable Markdown memory & scratchpad store (`%APPDATA%\BUADive-Computer\memory\`).
///
/// Maintains:
/// - `scratchpad.md`: active working context, pending messages/drafts, multi-task state (deduplicated by heading)
/// - `memory.md`: durable timestamped long-term facts, drafts, people, preferences (searchable across 1M+ tokens)
/// - `session-log.md`: automatic rolling log of every completed turn so nothing is ever lost after diversions
/// - `notes/<topic>.md`: optional topic-specific markdown files
#[derive(Debug, Clone)]
pub struct MemoryStore {
    root: PathBuf,
}

impl Default for MemoryStore {
    fn default() -> Self {
        Self::new_default()
    }
}

impl MemoryStore {
    pub fn new_default() -> Self {
        let root = crate::AppConfig::config_path()
            .parent()
            .map(|p| p.join("memory"))
            .unwrap_or_else(|| std::env::temp_dir().join("buadive-memory"));
        let store = Self { root };
        let _ = store.ensure_initialized();
        store
    }

    pub fn in_dir(root: PathBuf) -> Self {
        let store = Self { root };
        let _ = store.ensure_initialized();
        store
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn ensure_initialized(&self) -> Result<()> {
        fs::create_dir_all(self.root.join("notes"))
            .with_context(|| format!("failed to create memory dir {}", self.root.display()))?;
        let scratch = self.root.join("scratchpad.md");
        if !scratch.exists() {
            fs::write(
                &scratch,
                "# BUADive Working Scratchpad\n\nActive tasks, drafts, and mid-task context.\n",
            )?;
        }
        let mem = self.root.join("memory.md");
        if !mem.exists() {
            fs::write(
                &mem,
                "# BUADive Long-Term Memory\n\nSaved facts, messages, people, and notes across sessions.\n",
            )?;
        }
        Ok(())
    }

    /// Saves or updates a Markdown entry in `scratchpad.md`, `memory.md`, or `notes/<key>.md`.
    pub fn save(&self, kind: &str, key: &str, content: &str) -> Result<String> {
        self.ensure_initialized()?;
        let key = key.trim();
        let content = content.trim();
        if key.is_empty() || content.is_empty() {
            return Err(anyhow!("memory_save requires non-empty 'key' and 'content'"));
        }
        let stamp = Local::now().format("%Y-%m-%d %H:%M").to_string();
        match kind.trim().to_ascii_lowercase().as_str() {
            "scratchpad" | "scratch" | "task" => {
                let path = self.root.join("scratchpad.md");
                let existing = fs::read_to_string(&path).unwrap_or_default();
                let updated = upsert_markdown_section(&existing, key, &format!("_Updated {}_\n{}", stamp, content));
                fs::write(&path, updated)?;
                Ok(format!("Saved '{}' to scratchpad.md", key))
            }
            "note" | "topic" => {
                let slug = sanitize_slug(key);
                let rel = format!("notes/{}.md", slug);
                let path = self.root.join(&rel);
                let mut f = OpenOptions::new().create(true).append(true).open(&path)?;
                writeln!(f, "\n## [{}] {}\n{}\n", stamp, key, content)?;
                Ok(format!("Saved '{}' to {}", key, rel))
            }
            _ => {
                let path = self.root.join("memory.md");
                let mut f = OpenOptions::new().create(true).append(true).open(&path)?;
                writeln!(f, "\n## [{}] {}\n{}\n", stamp, key, content)?;
                Ok(format!("Saved '{}' to memory.md", key))
            }
        }
    }

    /// Appends a compact one-line turn checkpoint to `session-log.md` for long-horizon recall.
    pub fn append_session_turn(&self, goal: &str, summary: &str) {
        let goal = goal.trim();
        let summary = summary.trim();
        if goal.is_empty() || summary.is_empty() {
            return;
        }
        let _ = self.ensure_initialized();
        let path = self.root.join("session-log.md");
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
            let stamp = Local::now().format("%Y-%m-%d %H:%M:%S");
            let g_clean = goal.replace('\n', " ");
            let s_clean = summary.replace('\n', " ");
            let _ = writeln!(f, "- [{}] **Goal**: {} | **Result**: {}", stamp, g_clean, s_clean);
        }
    }

    /// Reads one of the memory markdown files (`scratchpad.md`, `memory.md`, `session-log.md`, or `notes/<name>.md`).
    pub fn read(&self, file: &str, max_chars: usize) -> Result<String> {
        self.ensure_initialized()?;
        let clean = file.trim().replace('\\', "/");
        if clean.contains("..") || clean.starts_with('/') {
            return Err(anyhow!("invalid memory file path '{}'", file));
        }
        let rel = if clean.is_empty() || clean.eq_ignore_ascii_case("scratchpad") {
            "scratchpad.md".to_string()
        } else if clean.eq_ignore_ascii_case("memory") {
            "memory.md".to_string()
        } else if clean.eq_ignore_ascii_case("session-log") || clean.eq_ignore_ascii_case("log") {
            "session-log.md".to_string()
        } else if clean.ends_with(".md") {
            clean
        } else {
            format!("notes/{}.md", sanitize_slug(&clean))
        };
        let path = self.root.join(&rel);
        if !path.is_file() {
            return Ok(format!("({} does not exist yet)", rel));
        }
        let raw = fs::read_to_string(&path)?;
        let total = raw.chars().count();
        if total <= max_chars {
            Ok(raw)
        } else {
            // Keep the newest tail (most recent entries!) when truncating
            let skip = total - max_chars;
            let tail: String = raw.chars().skip(skip).collect();
            Ok(format!("…(truncated older entries)\n{}", tail))
        }
    }

    /// Fast full-text keyword search across ALL `.md` files in `memory/` (including `notes/*.md`).
    pub fn search(&self, query: &str, max_hits: usize) -> Result<Vec<MemoryHit>> {
        self.ensure_initialized()?;
        let q_low = query.trim().to_ascii_lowercase();
        let terms: Vec<String> = q_low
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| {
                w.len() >= 2
                    && !matches!(
                        *w,
                        "the" | "and" | "for" | "that" | "this" | "with" | "from" | "what" | "was" | "were" | "did"
                    )
            })
            .map(|w| w.to_string())
            .collect();
        if terms.is_empty() {
            return Ok(Vec::new());
        }

        let mut files: Vec<(String, PathBuf)> = Vec::new();
        for name in ["scratchpad.md", "memory.md", "session-log.md"] {
            let p = self.root.join(name);
            if p.is_file() {
                files.push((name.to_string(), p));
            }
        }
        if let Ok(entries) = fs::read_dir(self.root.join("notes")) {
            for e in entries.flatten() {
                let p = e.path();
                if p.extension().and_then(|s| s.to_str()) == Some("md") {
                    if let Some(fname) = p.file_name().and_then(|s| s.to_str()) {
                        files.push((format!("notes/{}", fname), p));
                    }
                }
            }
        }

        let mut hits = Vec::new();
        for (rel, path) in files {
            let Ok(content) = fs::read_to_string(&path) else {
                continue;
            };
            let blocks = split_markdown_blocks(&content);
            let total_blocks = blocks.len().max(1);
            for (idx, (heading, body)) in blocks.into_iter().enumerate() {
                let combined = format!("{}\n{}", heading, body);
                let low = combined.to_ascii_lowercase();
                let mut score = 0usize;
                for term in &terms {
                    if low.contains(term) {
                        score += 10;
                    }
                }
                if score == 0 {
                    continue;
                }
                if !q_low.is_empty() && low.contains(&q_low) {
                    score += 25;
                }
                // Slight recency preference for newer entries in append-only files
                score += (idx * 3) / total_blocks;
                let snippet: String = combined.trim().chars().take(360).collect();
                hits.push(MemoryHit {
                    file: rel.clone(),
                    heading,
                    snippet,
                    score,
                });
            }
        }

        hits.sort_by(|a, b| b.score.cmp(&a.score));
        hits.truncate(max_hits.max(1));
        Ok(hits)
    }

    /// Returns a compact summary of active `scratchpad.md` sections + recent `memory.md` headings
    /// for lightweight prompt injection (< 900 chars).
    pub fn compact_prompt_context(&self, max_chars: usize) -> String {
        let mut out = String::new();
        if let Ok(scratch) = fs::read_to_string(self.root.join("scratchpad.md")) {
            let blocks = split_markdown_blocks(&scratch);
            let mut active: Vec<String> = blocks
                .into_iter()
                .filter(|(h, b)| !h.starts_with("# BUADive") && !b.trim().is_empty())
                .rev()
                .take(4)
                .map(|(h, b)| {
                    let body_short: String = b.trim().replace('\n', " ").chars().take(160).collect();
                    format!("- {}: {}", h.trim_start_matches('#').trim(), body_short)
                })
                .collect();
            active.reverse();
            if !active.is_empty() {
                out.push_str("[SCRATCHPAD (scratchpad.md)]:\n");
                out.push_str(&active.join("\n"));
                out.push('\n');
            }
        }
        if let Ok(mem) = fs::read_to_string(self.root.join("memory.md")) {
            let headings: Vec<String> = mem
                .lines()
                .filter(|l| l.starts_with("## "))
                .rev()
                .take(6)
                .map(|l| l.trim_start_matches('#').trim().to_string())
                .collect();
            if !headings.is_empty() {
                out.push_str("[SAVED MEMORY KEYS (use memory_search to recall)]: ");
                out.push_str(&headings.join(" | "));
                out.push('\n');
            }
        }
        if out.chars().count() > max_chars {
            out.chars().take(max_chars).collect()
        } else {
            out
        }
    }
}

fn sanitize_slug(raw: &str) -> String {
    let slug: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect();
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "note".to_string()
    } else {
        trimmed.chars().take(48).collect()
    }
}

fn upsert_markdown_section(existing: &str, key: &str, new_body: &str) -> String {
    let target_header = format!("## {}", key);
    let target_low = target_header.to_ascii_lowercase();
    let lines: Vec<&str> = existing.lines().collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len() + 4);
    let mut replaced = false;
    let mut skipping = false;

    for line in lines {
        if line.starts_with("## ") {
            if skipping {
                skipping = false;
            }
            if line.trim().to_ascii_lowercase() == target_low {
                out.push(target_header.clone());
                out.push(new_body.to_string());
                out.push(String::new());
                replaced = true;
                skipping = true;
                continue;
            }
        }
        if !skipping {
            out.push(line.to_string());
        }
    }

    if !replaced {
        if !out.last().is_some_and(|l| l.trim().is_empty()) {
            out.push(String::new());
        }
        out.push(target_header);
        out.push(new_body.to_string());
        out.push(String::new());
    }
    out.join("\n")
}

fn split_markdown_blocks(content: &str) -> Vec<(String, String)> {
    let mut blocks = Vec::new();
    let mut cur_heading = String::new();
    let mut cur_body = String::new();

    for line in content.lines() {
        if line.starts_with("# ") || line.starts_with("## ") || line.starts_with("### ") {
            if !cur_heading.is_empty() || !cur_body.trim().is_empty() {
                blocks.push((cur_heading.clone(), cur_body.clone()));
            }
            cur_heading = line.trim().to_string();
            cur_body.clear();
        } else if line.starts_with("- [") {
            // Session log lines are each their own searchable unit
            if !cur_heading.is_empty() || !cur_body.trim().is_empty() {
                blocks.push((cur_heading.clone(), cur_body.clone()));
                cur_heading.clear();
                cur_body.clear();
            }
            blocks.push(("session-log".to_string(), line.to_string()));
        } else {
            cur_body.push_str(line);
            cur_body.push('\n');
        }
    }
    if !cur_heading.is_empty() || !cur_body.trim().is_empty() {
        blocks.push((cur_heading, cur_body));
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_updates_scratchpad_and_recalls_across_long_memory() {
        let dir = std::env::temp_dir().join(format!("buadive-mem-test-{}", uuid::Uuid::new_v4()));
        let store = MemoryStore::in_dir(dir.clone());

        store
            .save("memory", "Message for Ahmad", "Tell Ahmad the build ships at 8 PM sharp.")
            .unwrap();
        store
            .save("scratchpad", "Active Task", "Step 1: check Gmail, Step 2: reply to Ahmad")
            .unwrap();
        store
            .save("scratchpad", "Active Task", "Step 2: reply to Ahmad on WhatsApp")
            .unwrap();
        store.append_session_turn("Open Gmail", "Summarized 4 emails including NayaPay.");

        let scratch = store.read("scratchpad.md", 4000).unwrap();
        assert!(scratch.contains("reply to Ahmad on WhatsApp"));
        assert!(!scratch.contains("Step 1: check Gmail"));

        let hits = store.search("Ahmad build ships", 5).unwrap();
        assert!(!hits.is_empty());
        assert_eq!(hits[0].file, "memory.md");
        assert!(hits[0].snippet.contains("8 PM sharp"));

        let log_hits = store.search("NayaPay Gmail", 5).unwrap();
        assert!(log_hits.iter().any(|h| h.file == "session-log.md"));

        let ctx = store.compact_prompt_context(900);
        assert!(ctx.contains("Active Task"));
        assert!(ctx.contains("Message for Ahmad"));

        let _ = fs::remove_dir_all(&dir);
    }
}
