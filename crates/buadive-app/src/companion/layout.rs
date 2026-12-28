//! Window metrics are in logical points. Only the empty timeline uses the ribbon.
//! Its pixel buffer is shared across sizes and the spring changes paint, not layout.
use super::*;

pub(super) const SIDEBAR: f32 = 240.;
const BAR: f32 = 46.;

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub compact: bool,
    pub stack: bool,
    width: f32,
    height: f32,
}

impl Layout {
    pub fn new((width, height): (f32, f32)) -> Self {
        let compact = width < 800. || height < 400.;
        let width = (width - if compact { 0. } else { SIDEBAR }).max(0.);
        Self {
            compact,
            stack: width < 500.,
            width,
            height: (height - 34. - if compact { BAR } else { 0. }).max(0.),
        }
    }

    fn ribbon_width(self) -> f32 {
        // Reserve room for the composer, headline, shortcut and margins.
        let reserved = if self.stack { 244. } else { 208. };
        ((self.width - 44.) * 0.88)
            .min((self.height - reserved) * 3.5)
            .clamp(0., 460.)
    }

    pub fn home(self, s: &CompanionState, motion: bool, composer: El) -> El {
        let width = self.ribbon_width();
        let mut pane = col()
            .key("home")
            .grow(1.)
            .shrink()
            .min_h(0.)
            .min_w(0.)
            .w_full()
            .center()
            .gap(12.)
            .clip_rounded(0.);
        if width >= 100. {
            let wave = crate::art::light(width, 1.).key("home-ribbon");
            let wave = if motion {
                // Use the existing microphone snapshot. No frame timer or image rebuild.
                let level = if s.voice_ui.listening {
                    level(&s.voice_ui)
                } else {
                    0.
                };
                wave.scale(1. + 0.075 * level)
                    .scale_motion(rune::Spring::new(0.18, 0.))
                    .hover_scale(1.022)
            } else {
                wave
            };
            pane = pane.child(wave);
        }
        let small = self.width < 430.;
        if self.height >= if self.stack { 188. } else { 146. } {
            pane = pane.child(
                text(if s.voice_ui.listening { "Listening…" } else { "What can I do for you?" })
                    .key("home-heading")
                    .font(inter_style(if small { 23. } else { 31. }, 560.))
                    .color(text_primary())
                    .truncate(),
            );
            if self.height > 275. {
                let shortcut = &s.cfg_snapshot.hotkeys.toggle_notch;
                let tip = if s.voice_ui.listening {
                    "Speak naturally or type below".to_owned()
                } else if small {
                    format!("{shortcut} to speak")
                } else {
                    format!("Type a task or press {} to speak", shortcut.replace('+', " + "))
                };
                let mut hint = row().key("home-hint").h(19.).gap(7.).items_center();
                if s.voice_ui.listening {
                    let mut meter = row().key("voice-level").h_full().items_center().gap(2.);
                    for (i, sample) in s
                        .voice_ui
                        .waveform
                        .iter()
                        .rev()
                        .step_by(3)
                        .take(5)
                        .enumerate()
                    {
                        let amplitude = if motion {
                            (sample - 0.12).clamp(0., 0.88)
                        } else {
                            0.
                        };
                        meter = meter.child(
                            el().size(4., 4.)
                                .radius(2.)
                                .fill(Color::srgb(
                                    [0xAE91EF, 0xD39DDC, 0xFFC391, 0xAFD5C7, 0x7FE3D4][i],
                                ))
                                .scale(0.65 + 0.65 * amplitude)
                                .scale_motion(rune::Spring::new(0.16, 0.)),
                        );
                    }
                    hint = hint.child(meter);
                }
                pane = pane.child(hint.child(text(tip).font(inter_style(14., 430.).lh(19.)).color(text_muted()).truncate()));
            }
        }
        pane.child(composer.max_w(736.))
    }
}

// Quantization suppresses background noise and unnecessary visual updates.
pub fn level(voice: &VoiceUiState) -> f32 {
    let peak = voice
        .waveform
        .iter()
        .rev()
        .take(4)
        .copied()
        .fold(0., f32::max);
    ((peak - 0.12).max(0.) * 12.).round().min(10.) / 10.
}

pub fn navigation(s: &CompanionState) -> El {
    let item = |key: &'static str, label: &'static str, active: bool| {
        row()
            .key(key)
            .role("button")
            .label(label)
            .px(10.)
            .h(30.)
            .center()
            .radius(7.)
            .fill(if active {
                bg_hover()
            } else {
                Color::TRANSPARENT
            })
            .hover(bg_elevated())
            .press_scale(0.96)
            .child(text(label).font(inter_style(12., 550.)).color(if active {
                text_primary()
            } else {
                text_muted()
            }))
    };
    row()
        .key("compact-navigation")
        .w_full()
        .h(BAR)
        .px(10.)
        .gap(2.)
        .items_center()
        .fill(bg_sidebar())
        .border_sides([0., 0., 1., 0.], border_subtle())
        .child(
            item(
                "mobile-timeline",
                "Timeline",
                !s.menu_open && s.tab == ActiveTab::Timeline,
            )
            .on_press(|s: &mut CompanionState| {
                s.menu_open = false;
                s.fresh_session = false;
                s.tab = ActiveTab::Timeline;
            }),
        )
        .child(
            item(
                "mobile-settings",
                "Settings",
                !s.menu_open && s.tab == ActiveTab::Models,
            )
            .on_press(|s: &mut CompanionState| {
                s.menu_open = false;
                s.tab = ActiveTab::Models;
            }),
        )
        .child(
            item("mobile-recent", "Recent", s.menu_open)
                .on_press(|s: &mut CompanionState| s.menu_open = !s.menu_open),
        )
        .child(
            text(s.cfg_snapshot.model_effort_label())
                .pl(6.)
                .grow(1.)
                .min_w(0.)
                .shrink()
                .truncate()
                .font(inter_style(11., 450.))
                .color(text_dim()),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ribbon_keeps_padding_through_a_live_resize() {
        for w in 300..=1600 {
            for h in [220., 350., 540., 1136.] {
                let l = Layout::new((w as f32, h));
                assert!(l.ribbon_width() * 1.10 + 32. <= l.width);
                assert!(l.ribbon_width() / 3.5 <= (l.height - 208.).max(0.) + 0.01);
            }
        }
        assert!(Layout::new((633., 1136.)).compact);
        assert!(Layout::new((390., 600.)).stack);
        assert!(!Layout::new((1140., 720.)).compact);
    }
}
