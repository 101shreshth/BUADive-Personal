# BUADive-Computer

An ultra-fast, **100% pure-Rust Windows computer-use agent** (single standalone GPU-rendered native binary, zero Electron/WebView2 bloat) combining:

- **OpenBUA DOM-First Agent Harness** — compact Windows UI Automation (UIA) DOM snapshots (<500 tokens), speculative multi-action batching with DOM-shift-safe ID resolution, automatic post-action DOM diffs, loop recovery, and real-time mid-flight steering.
- **BUABot / T3 Code Multi-Subscription BYOS Engine** — persistent warm `agy acp` (Antigravity / Gemini), `codex app-server`, `claude -p --output-format stream-json`, `cursor`, `opencode`, `grok`, `kiro`, `pi`, plus direct BYOK (OpenAI / Anthropic / Gemini) with live CLI install detection, model discovery, and reasoning effort controls.
- **Skydive-Style Animated Agent Cursor** — click-through always-on-top Win32 layered overlay (`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST`) with glowing cobalt/cyan cursor, eased Bezier glide, click ripple, floating micro action pill, and instant human-override / `Esc` emergency stop.
- **Instant Installed-Apps, Files/Folders & Adaptive 480p/720p Screenshots** — indexes Start Menu `.lnk` shortcuts, Windows built-ins, and UWP Store AUMIDs (`Get-StartApps`) for instant launching, direct file/folder browsing & opening, Chromium/Electron UIA accessibility wake-up (`WM_GETOBJECT` honeypot), bounded modal-safe `InvokePattern` + `LegacyIAccessible.DoDefaultAction`, and `PrintWindow(PW_RENDERFULLCONTENT)` / `BitBlt` fallback screenshots at `480p` (fast default) or `720p` (dense text).
- **Real-Time UIA DOM-Change Event Steering** — safe on-demand out-of-context `SetWinEventHook` watcher (`WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS`, attached only while a task runs — zero idle desktop overhead!) with debounced structural UIA diffs steered live into the running agent.
- **Local Streaming Voice + 3-Word Incremental Steering** — zero-cloud local Nemotron 3.5 ASR streaming (`nemotron-3.5-asr-streaming-0.6b-Q5_K_M.gguf` via native `transcribe.dll` FFI with ABI verification + `cpal` WASAPI capture + stateful 17-tap Hann-windowed sinc 16 kHz resampler + VAD with 384 ms pre-speech ring buffer), firing and steering intent every ~3 words while you are still speaking or typing.
- **MacBook Pro–Style Dynamic Notch + GPU-Rendered Rune Companion App** — zero-idle-spin native Win32 pitch-black Dynamic Notch at top-center of primary monitor (`Alt+Shift+Space`, non-conflicting with Handy's `Alt+Space` / `Ctrl+Shift+Space`) + System Tray icon + ultra-dark OLED Obsidian Companion App built in pure Rust with **[Rune (`anomalyco/rune`)](https://github.com/anomalyco/rune)** featuring a copyable Markdown/JSON Observability Timeline, BYOS/BYOK Model Settings, and Sandbox & Live Desktop Test Runner.

## Workspace Crates

| Crate | Purpose |
| --- | --- |
| `buadive-core` | Shared types, persistent `%APPDATA%\BUADive-Computer\config.json`, `SteeringHub`, structured `TraceStore` + Markdown/JSON export |
| `buadive-uia` | Native Windows UI Automation (UIA) DOM extractor, Chromium/Electron accessibility wake-up, bounded modal-safe pattern executor, and live event watcher |
| `buadive-cursor` | Skydive-style animated Win32 layered cursor overlay, human-override stop, hybrid `SendInput` executor, installed-app/file catalog, and 480p/720p screenshots |
| `buadive-providers` | Persistent warm ACP (`agy acp`), Codex app-server, Claude stream-json, full BYOS CLI discovery, BYOK HTTP clients, and balanced-brace JSON decision parser |
| `buadive-voice` | Native ABI-verified FFI for `transcribe.dll` (Nemotron 3.5 streaming GGUF), WASAPI `cpal` capture, VAD, and 3-word incremental steerer |
| `buadive-agent` | OpenBUA-inspired DOM-first computer-use agent loop, mid-flight steering merger, recovery guardrails, and out-of-process Win32 sandbox test target |
| `buadive-app` | Dynamic Notch overlay, system tray, global hotkey (`Alt+Shift+Space`), full Companion Observability App, and CLI benchmark runner |

## Quick Start

```powershell
# Build optimized standalone release binary
cargo build --release --workspace

# Launch MacBook Pro Dynamic Notch + System Tray + Companion Observability App
.\target\release\buadive.exe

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

## Real-World Benchmarks (`Antigravity · Gemini Helium (Low)`)

Verified live on Windows 11 with `buadive.exe` (`--release`):

| Benchmark | Turns | Duration | Notes |
| --- | --- | --- | --- |
| UIA DOM Extraction (`uia-dump`) | — | `37–70 ms` | `~178` tokens compact prompt |
| Local Nemotron 3.5 Streaming STT (`transcribe.cpp 0.6.0`) | — | `999 ms` load / `1 ms` feed | Memory-mapped 533 MiB GGUF, ABI verified |
| Live Windows Calculator (`57 * 8 = 456`) | `2` | `11.7 s` (cold ACP) / `1.0 s` exec | Batched Clear + `57*8` + Enter, live UIA DOM diff verified |
| Live 3-Word Mid-Flight Steer (`"open youtube and"` → `"go to mrbeast"`) | `3` | `16.6 s` | Chromium UIA wake-up on `Dia.exe`, pivoted mid-flight to `@MrBeast/videos` |
| Live Notepad Launch & Typing | `2` | `21.8 s` | Speculative 3-action batch (`open_app` + `wait` + `type_text`), verified via UIA event watcher |
| Live `list_apps` + `list_files` + `480p` Screenshot | `2` | `24.1 s` | `list_apps` `0ms`, `list_files` `1ms`, `480p` `PrintWindow` `197ms` (`88 KB`), visually read by `Gemini Helium Low` |
