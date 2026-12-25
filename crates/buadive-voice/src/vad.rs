/// Adaptive, quiet-mic-friendly Voice Activity Detector with pre-speech ring buffer support.
#[derive(Debug, Clone)]
pub struct SimpleVad {
    noise_floor: f32,
    speech_frames: usize,
    silence_frames: usize,
    in_speech: bool,
    silence_limit_frames: usize,
    calibrated_frames: usize,
}

impl SimpleVad {
    /// `frame_ms`: duration of each audio chunk (32ms for 512 samples @ 16kHz)
    pub fn new(silence_ms: u64, frame_ms: u64) -> Self {
        let silence_limit_frames = ((silence_ms / frame_ms.max(1)).max(12)) as usize;
        Self {
            noise_floor: 0.0025,
            speech_frames: 0,
            silence_frames: 0,
            in_speech: false,
            silence_limit_frames,
            calibrated_frames: 0,
        }
    }

    pub fn reset(&mut self) {
        self.noise_floor = 0.0025;
        self.speech_frames = 0;
        self.silence_frames = 0;
        self.in_speech = false;
        self.calibrated_frames = 0;
    }

    pub fn is_in_speech(&self) -> bool {
        self.in_speech
    }

    /// Returns `(is_voiced_now, rms_level, utterance_ended)`
    pub fn process(&mut self, samples: &[f32]) -> (bool, f32, bool) {
        if samples.is_empty() {
            return (false, 0.0, false);
        }
        let sum_sq: f32 = samples.iter().map(|s| s * s).sum();
        let rms = (sum_sq / samples.len() as f32).sqrt();

        // Warm-up ambient noise floor on first 4 quiet frames (~128ms)
        if self.calibrated_frames < 4 && !self.in_speech {
            self.noise_floor = if self.calibrated_frames == 0 {
                rms.clamp(0.0008, 0.02)
            } else {
                self.noise_floor * 0.6 + rms.clamp(0.0008, 0.02) * 0.4
            };
            self.calibrated_frames += 1;
        }

        // Sensitive threshold for laptop built-in mics (RMS often 0.005–0.025 when speaking normally)
        let threshold = (self.noise_floor * 2.2 + 0.0025).clamp(0.0045, 0.045);
        let voiced = rms >= threshold;

        if voiced {
            self.speech_frames += 1;
            self.silence_frames = 0;
            if self.speech_frames >= 2 {
                self.in_speech = true;
            }
            (true, rms, false)
        } else {
            // Gently track ambient noise floor only when quiet
            self.noise_floor = (self.noise_floor * 0.96 + rms * 0.04).clamp(0.0008, 0.025);
            if self.in_speech {
                self.silence_frames += 1;
                if self.silence_frames >= self.silence_limit_frames {
                    self.in_speech = false;
                    self.speech_frames = 0;
                    self.silence_frames = 0;
                    return (false, rms, true);
                }
            } else {
                self.speech_frames = 0;
            }
            (false, rms, false)
        }
    }
}
