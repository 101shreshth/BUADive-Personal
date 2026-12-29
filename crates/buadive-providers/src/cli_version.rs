//! Detects vendor CLIs that are too old for the commands BUA Dive runs.
use crate::discovery::{account_env, spawn_cli_command};
use buadive_core::ProviderKind;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

type Version = (u64, u64, u64);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutdatedCli {
    pub installed: String,
    pub required: String,
    pub update_command: String,
}

impl OutdatedCli {
    pub fn message(&self, name: &str) -> String {
        format!(
            "{name} CLI {} is too old. BUA Dive needs {} or later. To update, run: {}",
            self.installed, self.required, self.update_command
        )
    }
}

/// What `--version` said about a CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliVersion {
    /// New enough, or a provider with no minimum.
    Supported,
    Outdated(OutdatedCli),
    /// Timed out, failed to run or printed no version, for example halfway through an update.
    Unknown,
}

fn minimum(kind: &ProviderKind) -> Option<Version> {
    match kind {
        // First release with `agy login`, `agy login --status` and `agy logout`.
        ProviderKind::Antigravity => Some((1, 5, 28)),
        // First release with `codex app-server --listen stdio://`.
        ProviderKind::Codex => Some((0, 100, 0)),
        _ => None,
    }
}

/// Reads `1.5.10`, `codex-cli 0.180.0-alpha.5.1` and similar.
fn parse_version(output: &str) -> Option<(String, Version)> {
    output.split_whitespace().find_map(|word| {
        let word = word.strip_prefix('v').unwrap_or(word);
        let mut parts = word.split(['-', '+']).next()?.split('.').map(|n| n.parse().ok());
        let version = (parts.next()??, parts.next()??, parts.next()??);
        Some((word.to_owned(), version))
    })
}

/// Call this before any other command: Codex releases from before the Rust rewrite have no
/// subcommands and would treat `login status` as a prompt.
pub async fn check_version(kind: &ProviderKind, path: &Path) -> CliVersion {
    let Some(required) = minimum(kind) else { return CliVersion::Supported };
    let Some((installed, version)) = read_version(kind, path).await else { return CliVersion::Unknown };
    if version >= required { return CliVersion::Supported; }
    CliVersion::Outdated(OutdatedCli {
        installed,
        required: format!("{}.{}.{}", required.0, required.1, required.2),
        update_command: update_command(kind, path),
    })
}

async fn read_version(kind: &ProviderKind, path: &Path) -> Option<(String, Version)> {
    let mut cmd = spawn_cli_command(path, &["--version"]);
    cmd.current_dir(std::env::temp_dir()).env_clear().envs(account_env(kind, None).ok()?)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let out = tokio::time::timeout(Duration::from_secs(6), cmd.output()).await.ok()?.ok()?;
    if !out.status.success() { return None; }
    parse_version(&String::from_utf8_lossy(&out.stdout))
}

/// The command that updates this copy, based on where it was installed from.
fn update_command(kind: &ProviderKind, path: &Path) -> String {
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let codex = *kind == ProviderKind::Codex;
    if from_homebrew(path, &target) {
        // Refresh first: an old Homebrew cannot read the current cask definitions.
        let cask = if codex { "codex" } else { "antigravity-cli" };
        return format!("brew update && brew upgrade --cask {cask}");
    }
    #[cfg(windows)]
    if path.components().any(|dir| dir.as_os_str().eq_ignore_ascii_case("WinGet")) {
        let id = if codex { "OpenAI.Codex" } else { "Google.AntigravityCLI" };
        return format!("winget upgrade --exact --id {id}");
    }
    if !codex {
        // `agy` is often missing from the shell's PATH on a Mac, so spell out this copy.
        return if cfg!(windows) { "agy update".into() } else { format!("{} update", shell_quote(path)) };
    }
    if target.components().any(|dir| dir.as_os_str() == ".bun") {
        return "bun install -g @openai/codex@latest".into();
    }
    match npm_prefix(&target) {
        // npm's current prefix can differ from the one this copy lives in.
        Some(prefix) if !cfg!(windows) => {
            format!("npm install -g --prefix {} @openai/codex@latest", shell_quote(&prefix))
        }
        _ => "npm install -g @openai/codex@latest".into(),
    }
}

fn from_homebrew(path: &Path, target: &Path) -> bool {
    // npm packages installed with Homebrew's Node share its bin folder.
    if target.components().any(|dir| dir.as_os_str() == "node_modules") { return false; }
    path.starts_with("/opt/homebrew") || target.components().any(|dir| dir.as_os_str() == "Caskroom")
}

/// `<prefix>/lib/node_modules/@openai/codex/…` → `<prefix>`
fn npm_prefix(target: &Path) -> Option<PathBuf> {
    target.ancestors().find(|dir| dir.ends_with("lib/node_modules"))?.ancestors().nth(2).map(Path::to_path_buf)
}

fn shell_quote(path: &Path) -> String {
    let path = path.to_string_lossy();
    if path.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+@".contains(c)) {
        path.into_owned()
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_vendor_version_output() {
        let version = |s| parse_version(s).map(|v| v.1);
        assert_eq!(version("1.5.10\n"), Some((1, 5, 10)));
        assert_eq!(version("0.1.2504161551\n"), Some((0, 1, 2504161551)));
        assert_eq!(version("codex-cli 0.180.0-alpha.5.1\n"), Some((0, 180, 0)));
        assert_eq!(version("agy v1.6.4 (build 7)"), Some((1, 6, 4)));
        assert_eq!(version("Missing OpenAI API key."), None);
        assert_eq!(version(""), None);
    }

    #[test]
    fn minimums_compare_as_numbers() {
        let old = |kind, s| parse_version(s).unwrap().1 < minimum(&kind).unwrap();
        assert!(old(ProviderKind::Antigravity, "1.5.10"));
        assert!(old(ProviderKind::Antigravity, "1.5.9"));
        assert!(!old(ProviderKind::Antigravity, "1.5.28"));
        assert!(!old(ProviderKind::Antigravity, "1.6.0"));
        assert!(old(ProviderKind::Codex, "0.1.2504161551"));
        assert!(old(ProviderKind::Codex, "0.99.0"));
        assert!(!old(ProviderKind::Codex, "0.100.0"));
        assert!(minimum(&ProviderKind::Claude).is_none());
    }

    #[cfg(not(windows))]
    #[test]
    fn update_command_matches_the_installer() {
        use ProviderKind::*;
        let command = |kind, path: &str| update_command(&kind, Path::new(path));
        assert_eq!(command(Antigravity, "/Users/no one/.gemini/bin/agy"), "'/Users/no one/.gemini/bin/agy' update");
        assert_eq!(command(Antigravity, "/opt/homebrew/bin/agy"), "brew update && brew upgrade --cask antigravity-cli");
        assert_eq!(command(Codex, "/opt/homebrew/Caskroom/codex/0.9.0/codex"), "brew update && brew upgrade --cask codex");
        assert_eq!(command(Codex, "/opt/homebrew/lib/node_modules/@openai/codex/dist/cli.js"),
            "npm install -g --prefix /opt/homebrew @openai/codex@latest");
        assert_eq!(command(Codex, "/Users/x/.bun/install/global/node_modules/@openai/codex/bin/codex.js"),
            "bun install -g @openai/codex@latest");
        assert_eq!(command(Codex, "/Users/x/bin/codex"), "npm install -g @openai/codex@latest");
    }

    #[cfg(not(windows))]
    #[tokio::test]
    async fn finds_an_old_npm_codex_through_its_symlink() {
        use std::os::unix::fs::PermissionsExt;
        let made = std::env::temp_dir().join(format!("buadive-codex-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&made).unwrap();
        let root = made.canonicalize().unwrap();
        let package = root.join("lib/node_modules/@openai/codex/dist");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::create_dir(root.join("bin")).unwrap();
        let cli = package.join("cli.js");
        let release = |version: &str| {
            // Anything but `--version` fails, like a prompt sent to the pre-Rust CLI.
            std::fs::write(&cli, format!("#!/bin/sh\n[ \"$*\" = --version ] || exit 9\necho {version}\n")).unwrap();
            std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let link = root.join("bin/codex");
        std::os::unix::fs::symlink(&cli, &link).unwrap();

        release("0.1.2504161551");
        let CliVersion::Outdated(old) = check_version(&ProviderKind::Codex, &link).await else { panic!("not outdated") };
        assert_eq!((old.installed.as_str(), old.required.as_str()), ("0.1.2504161551", "0.100.0"));
        assert_eq!(old.update_command, format!("npm install -g --prefix {} @openai/codex@latest", root.display()));

        release("codex-cli 0.180.0");
        assert_eq!(check_version(&ProviderKind::Codex, &link).await, CliVersion::Supported);
        release("unknown");
        assert_eq!(check_version(&ProviderKind::Codex, &link).await, CliVersion::Unknown);
        release("codex-cli 0.180.0; exit 1");
        assert_eq!(check_version(&ProviderKind::Codex, &link).await, CliVersion::Unknown);
        std::fs::remove_dir_all(root).unwrap();
    }
}
