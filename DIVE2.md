# BUA Dive 2

**Design proposal · Windows · Rust · Based on main at `0d32640`**

Start the first useful action while the user is speaking. Keep listening while it runs. When the user changes direction, stop the obsolete work and preserve everything that still applies.

[Experience](#the-experience) · [Execution](#execution-model) · [Voice and memory](#voice-and-memory) · [Desktop](#desktop-control) · [Validation](#validation-and-rollout) · [Research](#research-notes)

## The experience

> “Open YouTube and find Niko Omilana’s most popular video. Play it and comment ‘Good video.’”

| What Dive hears or sees | What should happen |
|---|---|
| “Open YouTube” | Once the selected model is ready, open the site without waiting for the rest of the sentence. |
| “Find Niko…” | Prepare search. Keep the name provisional until it stabilizes. |
| “Most popular video” | Record the ranking requirement. Find the channel’s Videos and Popular controls. Never substitute the latest upload. |
| “Comment…” followed by a pause | Keep an empty comment task attached to the requested video. |
| “Good video.” | Fill that task with the exact words. Do not reinterpret them as a new request or a review of the current work. |
| “Wait, pause it.” | Suspend pending actions, pause playback and keep the comment unsent. |
| “What’s left?” | Explain which video was selected, what was verified and which draft is pending. |

This is one session with multiple instructions. An edit to a partial transcript should never create a second copy of a task. A new, unrelated request should never inherit a previous recipient or permission to post.

### Why start here?

Three observations from development runs point to different fixes. These are individual observations, not performance averages.

- **Slow start.** A YouTube request spent about 4.2 seconds on a model turn about waiting for speech. Opening the URL took 66 ms. Avoid planning from filler and prepare the provider while listening.
- **Lost intent.** A WhatsApp snapshot filled up with chat rows before reaching the composer. A later “Send” lost the draft context. Improve both screen selection and task memory.
- **Slow finish.** A 55.8-second Excalidraw run spent about 5.9 seconds drawing and 34 seconds awaiting visual verification. Separate execution from verification and measure each.

### What stays

Keep Moonshine Medium Streaming and Silero VAD local, Windows UI Automation (UIA) first, and the user’s selected subscription or API provider. Keep the existing notch, tray, Rust desktop executor and independent cursor overlay. The standard install should need no Python, dedicated GPU, second AI account or always-on video upload.

| Research | Adopt first | Evaluate separately |
|---|---|---|
| MiniSkydive | Stream validated actions, wake on relevant screen changes, recall past work on demand | Concurrent planning and verification when the provider supports it |
| GS1 | Rank finite choices and allow “none of these” | A learned decision model if it beats the Rust baseline |
| QwenDive | Point-and-speak selection, bounded gestures, context-aware speech correction | Opt-in speaker recognition |
| AmphionLive | Separate listening, interruption and execution. Recover the opening words of a correction | Spoken responses and optional duplex speech backend |
| Skydive-Neo | Prepare screen context during speech, separate mutable state, gate consequential actions | Native audio-visual inference on suitable hardware |

## Execution model

```mermaid
flowchart TD
    Voice[Moonshine and Silero] --> State[Session state]
    Lens[Text or visual selection] --> State
    Screen[UIA and changed regions] --> State
    State --> Route{Enough evidence?}
    Route -->|Yes| Local[Known action or existing plan]
    Route -->|No| Planner[Selected provider]
    Planner -->|Complete action| Gate
    Local --> Gate{Ready, current and authorized?}
    Gate -->|Yes| Executor[Single desktop executor]
    Gate -->|No| Hold[Hold, refresh or clarify]
    Executor --> Verify[Local check or visual review]
    Verify --> State
    Stop[Stop or Esc] -->|Cancel and release| Executor
```

### 1. Prepare once per active session

On activation, start capture, identify the foreground window, collect a small UIA snapshot, restore session state and check provider readiness concurrently. Skip work already fresh. Cancel preparation when the session ends. Keep idle costs low by avoiding continuous full-screen capture.

Bind readiness to the provider, account identity, endpoint, model, effort and live connection generation. Use a short expiry and coalesce concurrent checks. An installed CLI or a model name in a list alone cannot establish readiness. Reuse a valid acknowledgement from the same session or the first valid plan. Invalidate on logout, account change, rejected model, quota failure, disconnect or settings change.

**If readiness is unknown, hold desktop actions.** If validation fails, discard queued work and show a specific recovery action in Settings. Require a fresh instruction before resuming after a failed check. Stop, microphone controls and Settings always remain available. Do not silently switch accounts, models or providers.

### 2. Decide how much work is necessary

Use a deterministic Rust controller first. Give it the stable instruction, prior task, active window, focused control and a short list of visible candidates. It can execute an eligible known command, continue an existing plan, gather more evidence, consult the selected provider or ask the user.

- Filter out disabled, hidden, stale and wrong-window elements. Rank remaining candidates by role, label, focus, region and task.
- Always include **none of these**. A missing message composer should trigger a targeted UIA query, not a click in browser search.
- For ambiguous controls, inspect their parent or a crop. If ambiguity remains, ask a specific question. Confidence never grants permission.
- Use the same selected model with a short action prompt for simple navigation and a richer prompt for recovery or complex reasoning. Keep both views synchronized through committed results.

### 3. Execute complete commands as they arrive

Today the [harness](crates/buadive-agent/src/harness.rs) extracts a public plan from streamed text. Extend the [provider interface](crates/buadive-providers/src/lib.rs) to advertise whether it supports incremental, ordered tool calls. Prefer complete native tool events. For compatible text streams, use one strict JSON object per line.

```jsonl
{"seq":1,"op":"open_url","url":"https://www.youtube.com/"}
{"seq":2,"op":"wait_for","role":"combo","name":"Search","timeout_ms":3000}
```

The host assigns the run, plan revision and cancellation generation. It validates each complete record against the tool schema, enforces size and time limits, and buffers incomplete records. Reject unexpected operations, conflicting sequence numbers and trailing prose. Providers without reliable streaming keep the full-response parser.

One executor owns desktop input. Deduplicate by run, plan revision and sequence. Recheck window identity, target and cancellation immediately before dispatch. A navigation invalidates old element handles. Wait for the expected destination before resolving the next target. Never replay a streamed action when the final response echoes it. On a lost acknowledgement, inspect the effect before retrying. Never automatically retry a send, purchase or deletion.

### 4. Keep Stop independent

Give Stop and emergency release a direct path to the executor. Prioritize corrections over pending actions, and actions over screenshots or memory compaction. Bound queues and replace outdated observations with the latest relevant one. Never drop a cancellation or a committed result.

Stop increments the cancellation generation, clears outstanding work, cancels provider requests where supported and releases held inputs. Late responses from old generations cannot act. Already completed effects remain in the timeline. Toggling the microphone off only ends capture, as it does today.
