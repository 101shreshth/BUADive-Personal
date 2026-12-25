# BUADive-Computer

An ultra-fast, pure-Rust Windows computer-use agent combining:

- **OpenBUA DOM-First Agent Harness** — compact Windows UI Automation (UIA) DOM snapshots (<500 tokens), automatic post-action DOM diffs, loop recovery, and real-time mid-flight steering.
- **BUABot / T3 Code Multi-Subscription BYOS Engine** — persistent warm `agy acp` (Antigravity / Gemini), `codex app-server`, `claude -p --output-format stream-json`, `cursor`, `opencode`, `grok`, `kiro`, `pi`, plus direct BYOK (OpenAI / Anthropic / Gemini).
- **Skydive-Style Animated Agent Cursor** — click-through always-on-top layered Win32 overlay with glowing cobalt cursor, eased curved glide, click ripple, floating micro action pill, and instant human-override / `Esc` emergency stop.
- **Real-Time UIA DOM-Change Event Steering** — dedicated COM watcher subscribing to `StructureChanged`, `FocusChanged`, `WindowOpened`, `WindowClosed`, and `PropertyChanged` with debounced structural diffs steered live into the agent.
- **Local Streaming Voice + 3-Word Incremental Steering** — zero-cloud local Nemotron 3.5 ASR streaming (`transcribe.dll` via `libloading` + WASAPI `cpal`) + VAD, firing and steering intent every ~3 words while you are still speaking or typing.
- **MacBook Pro–Style Dynamic Notch + Companion Observability App** — zero-idle-spin native Win32 Dynamic Notch pill at top-center of primary monitor (`Alt+Shift+Space`) paired with a full Rust observability app (copyable Markdown/JSON step & run traces, BYOS provider/model/effort settings, and live + sandbox test runner).

## Workspace Crates

| Crate | Purpose |
| --- | --- |
| `buadive-core` | Shared types, persistent config, atomic cancel/steer primitives, structured observability trace store + Markdown/JSON export |
| `buadive-uia` | Native Windows UI Automation (UIA) DOM extractor, Chromium/Electron accessibility wake-up, direct pattern executor, and live event watcher |
| `buadive-cursor` | Skydive-style animated Win32 layered cursor overlay, human-override emergency stop, hybrid `SendInput` / OS executor, and on-demand screenshots |
| `buadive-providers` | Persistent warm ACP (`agy acp`), Codex app-server, Claude stream-json, full BYOS CLI discovery, BYOK HTTP clients, and robust JSON decision parser |
| `buadive-voice` | Native FFI bindings for `transcribe.dll` (Nemotron 3.5 streaming GGUF), WASAPI `cpal` mic capture, VAD, and 3-word incremental steerer |
| `buadive-agent` | OpenBUA-inspired DOM-first computer-use agent loop, mid-flight steering merger, recovery guardrails, and built-in sandbox test target |
| `buadive-app` | Dynamic Notch overlay, system tray, global hotkey (`Alt+Shift+Space`), full Companion Observability App, and CLI benchmark runner |
