# BUA Dive

A native Windows desktop assistant. Speak or type a task, then refine it as it runs.

## Install on Windows x64

1. Download [BUA-Dive-Setup.exe](https://github.com/AliSharjeell/BUADive-Computer/releases/latest/download/BUA-Dive-Setup.exe) from the latest release. This link requires a published release with that asset. Close any earlier instance first.
2. Open the installer. It copies the app to `%LOCALAPPDATA%\Programs\BUA Dive`, adds **BUA Dive** to Start and opens the welcome screen. No Rust, Node, Python or GitHub login is required for the app.
3. Choose **Install voice** for local Nemotron transcription, or continue with text. The optional download is about 597 MB. It verifies pinned SHA-256 digests for the model, Silero, transcribe.cpp and ONNX Runtime before installing them in `%LOCALAPPDATA%\BUADive-Computer\voice-0.6`. Existing working speech configurations are preserved.
4. Choose one provider and sign in using its own interface. Onboarding offers Codex and Antigravity. **Settings → Providers** also offers Claude Code, OpenCode and setup guides for other tools. The install buttons use Windows Package Manager and accept its package and source agreements. Windows may ask to approve runtime dependencies. If WinGet is missing, install Microsoft App Installer when prompted, then retry. For direct API access, enter your key in **Controls** and select a matching model. Keys are saved in the local configuration file.

Speech recognition runs locally. Model-based commands send the transcript, relevant screen context and requested screenshots to the selected provider. Only use the app on content you are comfortable sharing. The installer is unsigned.

## Using BUA Dive

- Press **Alt+Shift+Space** to toggle listening. Change it in **Settings → Controls** and click **Save**. Try `Ctrl+Shift+K`. If Windows rejects the shortcut, the current binding stays active. Right-click the tray icon to show the app.
- Listening continues across pauses. One mic session shares a timeline until Stop, a session change or a provider switch. Muting leaves the task running. Use **Stop** on the notch or **Esc** to cancel the task.
- Each three-word speech update carries the sentence so far. For “Open YouTube and go to his channel”, BUA Dive can dispatch the first clause immediately. Remaining words arrive at the next boundary or at silence. Recognition timing depends on the audio, and model calls can still take seconds. Clear launch requests such as “Open YouTube” use a local shortcut.
- The agent pointer is a click-through visual overlay. The executor uses UI Automation or window-targeted click, drag and wheel messages. Some apps ignore those messages. BUA Dive never injects physical mouse input. Keyboard shortcuts and fallback typing still use desktop focus.
- Open **Settings → Updates** to check manually. BUA Dive checks public GitHub releases at launch and every six hours. It stages newer stable installers with a matching GitHub SHA-256 digest. Installed builds apply them on normal exit or when you choose **Install and restart**. Portable builds only install on explicit restart. Updates do not change your settings or voice files.
- To remove the app, exit it and delete the per-user installation folder and Start menu shortcut. Your settings in `%APPDATA%\BUADive-Computer` and optional local speech files are separate.

## Workspace Crates

| Crate | Purpose |
| --- | --- |
| `buadive-core` | Shared types, persistent `%APPDATA%\BUADive-Computer\config.json`, `SteeringHub`, structured `TraceStore` + Markdown/JSON export |
| `buadive-uia` | Native Windows UI Automation (UIA) DOM extractor, Chromium/Electron accessibility wake-up, bounded modal-safe pattern executor, and live event watcher |
| `buadive-cursor` | Skydive-style animated Win32 layered cursor overlay, human-override stop, targeted window messages and keyboard input, installed-app/file catalog, and 480p/720p screenshots |
| `buadive-providers` | Persistent warm ACP (`agy acp`), Codex app-server, Claude stream-json, full BYOS CLI discovery, BYOK HTTP clients, and balanced-brace JSON decision parser |
| `buadive-voice` | Native ABI-verified FFI for `transcribe.dll` (Nemotron 3.5 streaming GGUF), WASAPI `cpal` capture, VAD, and 3-word incremental steerer |
| `buadive-agent` | OpenBUA-inspired DOM-first computer-use agent loop, mid-flight steering merger, recovery guardrails, and out-of-process Win32 sandbox test target |
| `buadive-app` | Dynamic Notch overlay, system tray, global hotkey (`Alt+Shift+Space`), full Companion Observability App, and CLI benchmark runner |

## Developer quick start

```powershell
# Build with the MSVC Rust toolchain and Windows SDK
cargo build --release --workspace

# Launch MacBook Pro Dynamic Notch + System Tray + Companion Observability App
.\target\release\buadive.exe

# Run local tests without sending a desktop snapshot to a model
cargo test --locked --workspace
.\target\release\buadive.exe test-suite --mode native

# Run a live Windows task from CLI with full Markdown trace
.\target\release\buadive.exe run "Open Calculator and compute 57 * 8" --model gemini-helium-low

# Simulate live 3-word mid-flight voice steering
.\target\release\buadive.exe run "open youtube and" --steer-after "go to mrbeast" --steer-delay-ms 1200 --model gemini-helium-low

# Inspect foreground UIA DOM & token count
.\target\release\buadive.exe uia-dump

# Probe all installed BYOS subscription CLIs & discover live models
.\target\release\buadive.exe providers --discover

# Verify local Nemotron 3.5 streaming STT (`transcribe.dll` ABI + streaming feed)
.\target\release\buadive.exe test-stt

# Render headless PNG screenshots of the Rune Companion UI (`timeline`, `models`, `tests`)
.\target\release\buadive.exe snap --out timeline.png --tab timeline
```

## Packaging and releases

Run `.\scripts\package.ps1` from the repository root to create `target\release\BUA-Dive-Setup.exe`. Keep that filename when distributing it. Running `buadive.exe` directly starts the portable version.

For a stable release, update the workspace version and lockfile, push to main, then run [Publish BUA Dive for Windows](https://github.com/AliSharjeell/BUADive-Computer/actions/workflows/windows-release.yml) from main. This manual workflow tests the workspace, builds the installer and creates a GitHub release tagged with the executable version. Pushing commits alone does not publish anything. The public updater needs a stable release with that exact asset name and GitHub's SHA-256 digest. A private repository or an empty release list shows “No public release yet”.

## Historical benchmarks before 0.2.0 (`Antigravity · Gemini Helium (Low)`)

These Windows 11 runs used the earlier implementation. They are not current latency targets.

| Benchmark | Turns | Duration | Notes |
| --- | --- | --- | --- |
| UIA DOM Extraction (`uia-dump`) | — | `37–70 ms` | `~178` tokens compact prompt |
| Local Nemotron 3.5 Streaming STT (`transcribe.cpp 0.6.0`) | — | `999 ms` load / `1 ms` feed | Memory-mapped 533 MiB GGUF, ABI verified |
| Live Windows Calculator (`57 * 8 = 456`) | `2` | `11.7 s` (cold ACP) / `1.0 s` exec | Batched Clear + `57*8` + Enter, live UIA DOM diff verified |
| Live 3-Word Mid-Flight Steer (`"open youtube and"` → `"go to mrbeast"`) | `3` | `16.6 s` | Chromium UIA wake-up on `Dia.exe`, pivoted mid-flight to `@MrBeast/videos` |
| Live Notepad Launch & Typing | `2` | `21.8 s` | Speculative 3-action batch (`open_app` + `wait` + `type_text`), verified via UIA event watcher |
| Live `list_apps` + `list_files` + `480p` Screenshot | `2` | `24.1 s` | `list_apps` `0ms`, `list_files` `1ms`, `480p` `PrintWindow` `197ms` (`88 KB`), visually read by `Gemini Helium Low` |
