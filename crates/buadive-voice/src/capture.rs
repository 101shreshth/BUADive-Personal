use crate::ffi::TranscribeEngine;
use crate::steerer::{IncrementalWordSteerer, SteerDecision};
use crate::vad::SimpleVad;
use anyhow::{anyhow, Result};
use buadive_core::{SteerEvent, SteeringHub, VoiceConfig};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::RwLock;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

#[derive(Debug, Clone, Default)]
pub struct VoiceUiState {
    pub ready: bool,
    pub listening: bool,
    pub backend_label: String,
    pub partial_transcript: String,
    pub rms_level: f32,
    pub waveform: [f32; 16],
    pub last_error: Option<String>,
}

enum VoiceCmd {
    StartListening,
    StopListening,
    Shutdown,
}

/// Manages local WASAPI microphone capture, Nemotron 3.5 streaming STT (`transcribe.dll`),
/// VAD silence finalization, and live ~3-word mid-flight steering into `SteeringHub`.
#[derive(Clone)]
pub struct VoiceEngine {
    tx: mpsc::Sender<VoiceCmd>,
    ui_state: Arc<RwLock<VoiceUiState>>,
    listening_flag: Arc<AtomicBool>,
}

impl VoiceEngine {
    pub fn start(cfg: VoiceConfig, hub: SteeringHub) -> Self {
        let (tx, rx) = mpsc::channel::<VoiceCmd>();
        let ui_state = Arc::new(RwLock::new(VoiceUiState {
            backend_label: "Initializing local STT...".into(),
            ..Default::default()
        }));
        let listening_flag = Arc::new(AtomicBool::new(false));

        let ui_bg = Arc::clone(&ui_state);
        let flag_bg = Arc::clone(&listening_flag);
        std::thread::Builder::new()
            .name("buadive-voice-worker".into())
            .spawn(move || {
                run_voice_worker(cfg, hub, rx, ui_bg, flag_bg);
            })
            .ok();

        Self {
            tx,
            ui_state,
            listening_flag,
        }
    }

    pub fn start_listening(&self) {
        self.listening_flag.store(true, Ordering::SeqCst);
        let _ = self.tx.send(VoiceCmd::StartListening);
    }

    pub fn stop_listening(&self) {
        self.listening_flag.store(false, Ordering::SeqCst);
        let _ = self.tx.send(VoiceCmd::StopListening);
    }

    pub fn toggle_listening(&self) -> bool {
        if self.is_listening() {
            self.stop_listening();
            false
        } else {
            self.start_listening();
            true
        }
    }

    pub fn is_listening(&self) -> bool {
        self.listening_flag.load(Ordering::SeqCst)
    }

    pub fn ui_state(&self) -> VoiceUiState {
        self.ui_state.read().clone()
    }

    pub fn shutdown(&self) {
        self.listening_flag.store(false, Ordering::SeqCst);
        let _ = self.tx.send(VoiceCmd::Shutdown);
    }
}

fn run_voice_worker(
    cfg: VoiceConfig,
    hub: SteeringHub,
    cmd_rx: mpsc::Receiver<VoiceCmd>,
    ui: Arc<RwLock<VoiceUiState>>,
    listening_flag: Arc<AtomicBool>,
) {
    let mut engine: Option<TranscribeEngine> = None;
    if cfg.enabled {
        match TranscribeEngine::load(
            Path::new(&cfg.transcribe_dll_path),
            Path::new(&cfg.stt_model_path),
            cfg.n_threads,
            cfg.use_vulkan,
        ) {
            Ok(eng) => {
                let label = format!("Nemotron 3.5 Streaming (transcribe.cpp {})", eng.version());
                tracing::info!("Local STT ready: {}", label);
                let mut st = ui.write();
                st.ready = true;
                st.backend_label = label;
                st.last_error = None;
                engine = Some(eng);
            }
            Err(e) => {
                tracing::warn!("Local STT unavailable (text steering still active): {e:#}");
                let mut st = ui.write();
                st.ready = false;
                st.backend_label = "Text mode (local STT model/DLL unavailable)".into();
                st.last_error = Some(format!("{e:#}"));
            }
        }
    } else {
        let mut st = ui.write();
        st.backend_label = "Voice disabled in settings".into();
    }

    let mut steerer = IncrementalWordSteerer::new(cfg.steer_word_stride);
    let mut vad = SimpleVad::new(cfg.vad_silence_ms, 32);

    while let Ok(cmd) = cmd_rx.recv() {
        match cmd {
            VoiceCmd::Shutdown => break,
            VoiceCmd::StopListening => {
                let mut st = ui.write();
                st.listening = false;
                st.rms_level = 0.0;
                st.waveform = [0.0; 16];
            }
            VoiceCmd::StartListening => {
                let Some(ref mut stt) = engine else {
                    listening_flag.store(false, Ordering::SeqCst);
                    continue;
                };

                steerer.reset();
                vad.reset();
                {
                    let mut st = ui.write();
                    st.listening = true;
                    st.partial_transcript.clear();
                    st.last_error = None;
                }

                if let Err(e) = capture_and_stream_utterance(
                    stt,
                    &mut steerer,
                    &mut vad,
                    &hub,
                    &ui,
                    &listening_flag,
                    &cmd_rx,
                ) {
                    tracing::warn!("Voice capture ended with error: {e:#}");
                    ui.write().last_error = Some(format!("{e:#}"));
                }

                listening_flag.store(false, Ordering::SeqCst);
                let mut st = ui.write();
                st.listening = false;
                st.rms_level = 0.0;
                st.waveform = [0.0; 16];
            }
        }
    }
}

fn capture_and_stream_utterance(
    stt: &mut TranscribeEngine,
    steerer: &mut IncrementalWordSteerer,
    vad: &mut SimpleVad,
    hub: &SteeringHub,
    ui: &Arc<RwLock<VoiceUiState>>,
    listening_flag: &Arc<AtomicBool>,
    cmd_rx: &mpsc::Receiver<VoiceCmd>,
) -> Result<()> {
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or_else(|| anyhow!("no default microphone found"))?;
    let default_cfg = device.default_input_config()?;
    let src_rate = default_cfg.sample_rate().0;
    let channels = default_cfg.channels() as usize;

    let (pcm_tx, pcm_rx) = mpsc::sync_channel::<Vec<f32>>(64);
    let err_fn = |err| tracing::warn!("cpal audio input error: {err}");

    let stream = match default_cfg.sample_format() {
        cpal::SampleFormat::F32 => device.build_input_stream(
            &default_cfg.into(),
            move |data: &[f32], _| {
                let mono = downsample_to_16k_mono(data, channels, src_rate);
                let _ = pcm_tx.try_send(mono);
            },
            err_fn,
            None,
        )?,
        cpal::SampleFormat::I16 => device.build_input_stream(
            &default_cfg.into(),
            move |data: &[i16], _| {
                let f32s: Vec<f32> = data.iter().map(|&s| s as f32 / 32768.0).collect();
                let mono = downsample_to_16k_mono(&f32s, channels, src_rate);
                let _ = pcm_tx.try_send(mono);
            },
            err_fn,
            None,
        )?,
        cpal::SampleFormat::U16 => device.build_input_stream(
            &default_cfg.into(),
            move |data: &[u16], _| {
                let f32s: Vec<f32> = data
                    .iter()
                    .map(|&s| (s as f32 - 32768.0) / 32768.0)
                    .collect();
                let mono = downsample_to_16k_mono(&f32s, channels, src_rate);
                let _ = pcm_tx.try_send(mono);
            },
            err_fn,
            None,
        )?,
        other => return Err(anyhow!("unsupported mic sample format {:?}", other)),
    };

    stt.begin_stream()?;
    stream.play()?;

    let mut acc: Vec<f32> = Vec::with_capacity(2048);
    let mut last_partial = String::new();
    let mut wave_idx = 0usize;

    while listening_flag.load(Ordering::SeqCst) {
        // Check if StopListening/Shutdown arrived
        while let Ok(c) = cmd_rx.try_recv() {
            if matches!(c, VoiceCmd::StopListening | VoiceCmd::Shutdown) {
                listening_flag.store(false, Ordering::SeqCst);
            }
        }
        if !listening_flag.load(Ordering::SeqCst) {
            break;
        }

        let chunk = match pcm_rx.recv_timeout(Duration::from_millis(40)) {
            Ok(c) => c,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };

        acc.extend_from_slice(&chunk);
        while acc.len() >= 512 {
            let frame: Vec<f32> = acc.drain(..512).collect();
            let (_voiced, rms, ended) = vad.process(&frame);

            {
                let mut st = ui.write();
                st.rms_level = rms;
                st.waveform[wave_idx % 16] = (rms * 14.0).clamp(0.08, 1.0);
                wave_idx += 1;
            }

            if let Ok(text) = stt.feed(&frame) {
                if !text.is_empty() && text != last_partial {
                    last_partial = text.clone();
                    ui.write().partial_transcript = text.clone();

                    if let SteerDecision::EmitPartial {
                        full,
                        delta,
                        word_count,
                        ..
                    } = steerer.on_partial(&text, false)
                    {
                        hub.send(SteerEvent::voice_partial(full, delta, word_count));
                    }
                }
            }

            if ended && !last_partial.is_empty() {
                listening_flag.store(false, Ordering::SeqCst);
                break;
            }
        }
    }

    drop(stream);

    // Finalize Nemotron stream and emit final utterance steer
    let final_text = stt.finalize().unwrap_or_else(|_| last_partial.clone());
    let chosen = if final_text.trim().is_empty() {
        last_partial
    } else {
        final_text
    };
    ui.write().partial_transcript = chosen.clone();

    if let SteerDecision::Finalize {
        full, word_count, ..
    } = steerer.on_final(&chosen)
    {
        hub.send(SteerEvent::voice_final(full, word_count));
    }

    Ok(())
}

fn downsample_to_16k_mono(interleaved: &[f32], channels: usize, src_rate: u32) -> Vec<f32> {
    let ch = channels.max(1);
    let frames = interleaved.len() / ch;
    let mut mono = Vec::with_capacity(frames);
    for i in 0..frames {
        let mut sum = 0.0f32;
        for c in 0..ch {
            sum += interleaved[i * ch + c];
        }
        mono.push(sum / ch as f32);
    }

    if src_rate == 16000 || mono.is_empty() {
        return mono;
    }

    let ratio = src_rate as f64 / 16000.0;
    let out_len = ((mono.len() as f64) / ratio).max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = (pos.floor() as usize).min(mono.len() - 1);
        let next = (idx + 1).min(mono.len() - 1);
        let frac = (pos - idx as f64) as f32;
        out.push(mono[idx] * (1.0 - frac) + mono[next] * frac);
    }
    out
}
