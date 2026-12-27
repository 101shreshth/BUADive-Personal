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
