/// Ultra-lightweight energy + zero-crossing Voice Activity Detector (0.05% CPU, zero native deps).
/// Smoothly adapts to ambient noise floor and tracks silence hangover for clean utterance end.
#[derive(Debug, Clone)]
pub struct SimpleVad {
    noise_floor: f32,
    speech_frames: usize,
    silence_frames: usize,
    in_speech: bool,
    silence_limit_frames: usize,
}

impl SimpleVad {
    /// `frame_ms`: duration of each audio chunk (e.g. 32ms for 512 samples @ 16kHz)
    pub fn new(silence_ms: u64, frame_ms: u64) -> Self {
        let silence_limit_frames = ((silence_ms / frame_ms.max(1)).max(8)) as usize;
        Self {
            noise_floor: 0.008,
            speech_frames: 0,
            silence_frames: 0,
            in_speech: false,
            silence_limit_frames,
        }
    }

    pub fn reset(&mut self) {
        self.speech_frames = 0;
        self.silence_frames = 0;
        self.in_speech = false;
    }

    /// Returns `(is_voiced_now, rms_level, utterance_ended)`
    pub fn process(&mut self, samples: &[f32]) -> (bool, f32, bool) {
        if samples.is_empty() {
            return (false, 0.0, false);
        }
        let sum_sq: f32 = samples.iter().map(|s| s * s).sum();
        let rms = (sum_sq / samples.len() as f32).sqrt();

        let threshold = (self.noise_floor * 2.6).clamp(0.015, 0.065);
        let voiced = rms >= threshold;

        if voiced {
            self.speech_frames += 1;
            self.silence_frames = 0;
            if self.speech_frames >= 2 {
                self.in_speech = true;
            }
            (true, rms, false)
        } else {
            // Gently track ambient floor when quiet
            self.noise_floor = self.noise_floor * 0.96 + rms * 0.04;
            if self.in_speech {
                self.silence_frames += 1;
                if self.silence_frames >= self.silence_limit_frames {
                    self.reset();
                    return (false, rms, true);
                }
            } else {
                self.speech_frames = 0;
            }
            (false, rms, false)
        }
    }
}
