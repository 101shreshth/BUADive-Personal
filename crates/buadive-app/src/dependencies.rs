//! Only install the provider chosen by the user. Leave sign-in to the vendor CLI.
use anyhow::{Context, Result, ensure};
use buadive_core::ProviderKind;
use buadive_cursor::AppCatalog;
use buadive_providers::{
    discovery::{command_for_provider, login_command_for_provider, spawn_cli_command},
    resolve_executable,
};

pub fn package(kind: &ProviderKind) -> Option<&'static str> {
    use ProviderKind::*;
    Some(match kind {
        Codex => "OpenAI.Codex",
        Antigravity => "Google.AntigravityCLI",
        Claude => "Anthropic.ClaudeCode",
        OpenCode => "Anomaly.OpenCode",
        _ => return None,
    })
}

fn guide(kind: &ProviderKind) -> Option<&'static str> {
    use ProviderKind::*;
    Some(match kind {
        Cursor => "https://cursor.com/docs/cli/installation",
        Kiro => "https://kiro.dev/docs/cli/",
        Grok => "https://docs.x.ai/",
        Pi => "https://pi.dev/",
        _ => return None,
    })
}

async fn winget(id: &str) -> Result<()> {
    let Some(path) = resolve_executable("winget") else {
        AppCatalog::open_url("https://apps.microsoft.com/detail/9nblggh4nns1")?;
        anyhow::bail!("Get App Installer from Microsoft, then retry.");
    };
    let status = tokio::process::Command::new(path)
        .args([
            "install",
            "--exact",
            "--id",
            id,
            "--source",
            "winget",
            "--silent",
            "--disable-interactivity",
            "--accept-source-agreements",
            "--accept-package-agreements",
        ])
        .creation_flags(0x08000000)
        .status()
        .await
        .context("Windows Package Manager could not start")?;
    ensure!(
        status.success(),
        "WinGet could not install {id} ({status}). Check App Installer and retry."
    );
    Ok(())
}

pub async fn speech_runtime() -> Result<()> {
    let system = std::path::PathBuf::from(
        std::env::var_os("SystemRoot").context("Missing Windows directory")?,
    )
    .join("System32");
    if [
        "vcruntime140.dll",
        "vcruntime140_1.dll",
        "msvcp140.dll",
        "msvcp140_1.dll",
    ]
    .iter()
    .any(|name| !system.join(name).is_file())
    {
        winget("Microsoft.VCRedist.2015+.x64").await?;
    }
    Ok(())
}

pub async fn setup(kind: &ProviderKind, installed: bool) -> Result<String> {
    let command = command_for_provider(kind);
    if !installed {
        if let Some(id) = package(kind) {
            winget(id).await?;
            ensure!(
                resolve_executable(command).is_some(),
                "Installed. Restart BUA Dive to refresh the Windows path."
            );
            return Ok(format!(
                "{} installed. Choose Sign in to connect your account.",
                kind.short_name()
            ));
        }
        AppCatalog::open_url(guide(kind).context("Use an API key in Controls")?)?;
        return Ok("Follow the provider instructions, then refresh models.".into());
    }
    let path = resolve_executable(command)
        .context("Provider missing. Refresh models and install it again.")?;
    let args: Vec<_> = login_command_for_provider(kind)
        .split_ascii_whitespace()
        .skip(1)
        .collect();
    let status = spawn_cli_command(&path, &args)
        .creation_flags(0x00000010)
        .current_dir(std::env::temp_dir())
        .status()
        .await?;
    ensure!(status.success(), "Sign-in did not complete. Try again.");
    Ok(format!("{} sign-in finished.", kind.short_name()))
}

#[test]
fn every_subscription_has_an_install_path() {
    for kind in ProviderKind::all_byos() {
        assert!(package(kind).is_some() || guide(kind).is_some());
        assert_eq!(
            login_command_for_provider(kind).split_whitespace().next(),
            Some(command_for_provider(kind))
        );
    }
    assert_eq!(package(&ProviderKind::Codex), Some("OpenAI.Codex"));
}
