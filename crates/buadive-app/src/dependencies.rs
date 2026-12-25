//! Only install the provider chosen by the user. Leave sign-in to the vendor CLI.
use anyhow::{Context, Result, ensure};
use buadive_core::ProviderKind;
use buadive_cursor::AppCatalog;
use buadive_providers::{
    discovery::{command_for_provider, login_command_for_provider, signed_in},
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
    let login = login_command_for_provider(kind);
    if signed_in(kind, &path).await == Some(true) {
        return Ok(format!("{} is signed in.", kind.short_name()));
    }
    let args = login.split_once(' ').context("Missing login arguments")?.1;
    let executable = path.clone();
    let ok = tokio::task::spawn_blocking(move || interactive_login(&executable, args)).await??;
    let confirmed = signed_in(kind, &path).await;
    ensure!(confirmed.unwrap_or(ok), "Sign-in unfinished. Run `{login}` in a terminal, then Refresh models.");
    Ok(format!("{} sign-in finished.", kind.short_name()))
}

// A detached GUI has no usable console handles to inherit. Ask the Windows
// shell to open the vendor CLI (including npm .cmd shims) interactively.
fn interactive_login(exe: &std::path::Path, args: &str) -> Result<bool> {
    use windows::core::{HSTRING,PCWSTR};
    use windows::Win32::{
        Foundation::{CloseHandle, WAIT_OBJECT_0},
        System::{Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
                 Threading::{GetExitCodeProcess, WaitForSingleObject}},
        UI::Shell::{ShellExecuteExW, SHELLEXECUTEINFOW, SEE_MASK_NOCLOSEPROCESS, SEE_MASK_NOASYNC},
    };
    let file = HSTRING::from(exe);
    let params = HSTRING::from(args);
    let dir = HSTRING::from(std::env::temp_dir().as_path());
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            lpFile: PCWSTR(file.as_ptr()), lpParameters: PCWSTR(params.as_ptr()),
            lpDirectory: PCWSTR(dir.as_ptr()), nShow: 1, ..Default::default()
        };
        let launched = ShellExecuteExW(&mut info);
        CoUninitialize();
        launched.context("Could not open the provider sign-in window")?;
        if info.hProcess.is_invalid() { return Ok(false); }
        let mut code = 1;
        let complete = WaitForSingleObject(info.hProcess, 300_000) == WAIT_OBJECT_0
            && GetExitCodeProcess(info.hProcess, &mut code).is_ok();
        let _ = CloseHandle(info.hProcess);
        Ok(complete && code == 0)
    }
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
