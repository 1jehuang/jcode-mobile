//! An idle hint in the editor and a bare microphone revealed by pulling up.
//! Capture state remains available to accessibility without extra visual chrome.
use crate::ink_border::{ink_icon, voice_mark};
use crate::theme::Theme;
use gpui::{AnyElement, Pixels, div, prelude::*, px};

pub const HEIGHT: f32 = crate::voice_gesture::MAX_PULL;
pub const PROCESSING_REST: f32 = 44.0;

/// Part of the placeholder, not a second button or a live microphone.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct PullHint {
    font: Pixels,
    pub width: Pixels,
}

impl PullHint {
    const LABEL: &str = "Pull up to talk";
    const MIC: f32 = 12.;
    const GAP: f32 = 4.;

    pub fn fit(editor_width: f32) -> Self {
        // The bundled JetBrains Mono advances 0.6 em per ASCII glyph. Keep
        // the full instruction on one line and leave room for the caret.
        let ems = Self::LABEL.len() as f32 * 0.6;
        let fit = (editor_width - Self::MIC - Self::GAP - 6.) / ems;
        let font = crate::system::fs(12.).min(px(fit.floor().max(1.)));
        let width = px(Self::MIC + Self::GAP + (ems * f32::from(font)).ceil() + 1.);
        Self { font, width }
    }

    pub fn render(self, t: &Theme) -> gpui::Div {
        div()
            .debug_selector(|| "voice-pull-hint".into())
            .absolute()
            .right_0()
            .top_0()
            .bottom_0()
            .w(self.width)
            .max_w_full()
            .flex()
            .items_center()
            .gap(px(Self::GAP))
            .text_size(self.font)
            .text_color(t.text_secondary)
            .child(ink_icon(
                "icons/microphone.svg",
                Self::MIC,
                16.,
                t.text_secondary,
            ))
            .child(div().min_w_0().whitespace_nowrap().child(Self::LABEL))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Pulling,
    Preparing,
    AwaitingInput,
    Recording,
    DeviceDraft,
    Transcribing,
    Error,
}

impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pulling => "Pull to speak",
            Self::Preparing => "Preparing microphone",
            Self::AwaitingInput => "Waiting for audio",
            Self::Recording => "Listening",
            Self::DeviceDraft => "On-device draft",
            Self::Transcribing => "Transcribing",
            Self::Error => "Microphone unavailable",
        }
    }
    fn instruction(self) -> &'static str {
        match self {
            Self::Pulling => "Pull to start recording",
            Self::Preparing | Self::AwaitingInput => "Wait for audio input before speaking",
            Self::Recording => "Release to send. Swipe back down immediately to discard. Move back down to finish after speaking, or tap cancel to discard",
            Self::DeviceDraft => "Cloud voice limit reached. Stop to review your words. Nothing will be sent automatically.",
            Self::Transcribing => "Turning your voice into text",
            Self::Error => "Check microphone access and try again",
        }
    }
}

pub fn reveal_height(pull: f32, _phase: Phase) -> f32 {
    // Presentation never adds a floor or clips deep pulls. The recognizer owns
    // held travel and the spring, including the compact processing rest.
    if pull.is_finite() { pull.clamp(0., HEIGHT) } else { 0. }
}

fn mic_opacity(height: f32) -> f32 {
    let progress = (height / crate::voice_gesture::START).clamp(0., 1.);
    progress * progress * (3. - 2. * progress)
}

const HISTORY_LEN: usize = 24;
const SIDE_BARS: usize = HISTORY_LEN / 2;
const BAR_WIDTH: f32 = 2.;
const BAR_PITCH: f32 = 4.;
const MAX_PEAK: f32 = 64.;
const SIDE_WIDTH: f32 = (SIDE_BARS - 1) as f32 * BAR_PITCH + BAR_WIDTH;
/// Width required by the waveform and microphone, excluding any touch padding.
pub const LIVE_WIDTH: f32 = SIDE_WIDTH * 2. + 20. + 12.;

fn waveform_amplitudes(levels: &[f32]) -> [f32; HISTORY_LEN] {
    let mut amplitudes = [0.; HISTORY_LEN];
    let recent = &levels[levels.len().saturating_sub(HISTORY_LEN)..];
    for (output, level) in amplitudes[HISTORY_LEN - recent.len()..].iter_mut().zip(recent) {
        *output = if level.is_finite() { level.clamp(0., 1.) } else { 0. };
    }
    amplitudes
}

fn bar_geometry(index: usize, amplitude: f32, reveal: f32) -> (f32, f32, f32) {
    let amplitude = if amplitude.is_finite() { amplitude.clamp(0., 1.) } else { 0. };
    // RMS is linear. A square-root display curve makes normal speech visible
    // without inventing activity during silence or changing the recorded audio.
    let peak = (reveal - 8.).clamp(BAR_WIDTH, MAX_PEAK);
    let height = (BAR_WIDTH + amplitude.sqrt() * (peak - BAR_WIDTH)).min(reveal);
    ((index % SIDE_BARS) as f32 * BAR_PITCH, (reveal - height) / 2., height)
}

/// Let silence recede without losing the baseline. Normal speech reaches full
/// ink well before the peak, so quiet syllables still read on both themes.
fn ink_pressure(amplitude: f32) -> f32 {
    (0.65 + amplitude.sqrt()).min(1.)
}

pub fn render(pull: f32, phase: Phase, elapsed: f32, reduce_motion: bool, t: &Theme) -> AnyElement {
    render_live(pull, phase, elapsed, reduce_motion, t, &[])
}

/// Render the newest 24 normalized amplitude samples, oldest to newest.
/// Empty history and zero samples are static silence marks, never synthetic motion.
pub fn render_live(pull: f32, phase: Phase, _elapsed: f32, reduce_motion: bool, t: &Theme, levels: &[f32]) -> AnyElement {
    let height = reveal_height(pull, phase);
    let ink = match phase {
        Phase::Error => t.error,
        Phase::Recording => t.ok,
        Phase::DeviceDraft => t.warning,
        _ => t.accent,
    };
    let microphone = div()
        .debug_selector(|| "voice-overscroll-mic".into())
        .w(px(20.)).h(px(26.)).flex_none()
        .child(ink_icon("icons/microphone.svg", 20., 26., ink));
    let amplitudes = waveform_amplitudes(levels);
    let side = |start: usize| {
        div().relative().w(px(SIDE_WIDTH)).h(px(height)).flex_none()
            .children((0..SIDE_BARS).map(|index| {
                let amplitude = amplitudes[start + index];
                let (left, top, height) = bar_geometry(index, amplitude, height);
                // Apply pressure to the element, not the cached pen texture.
                voice_mark((start + index) as u8, BAR_WIDTH, height, ink)
                    .debug_selector(move || format!("voice-bar-{}", start + index))
                    .absolute().left(px(left)).top(px(top))
                    .opacity(ink_pressure(amplitude))
            }))
    };
    // Reduced motion only removes the decorative reveal easing. Live signal
    // samples still update directly, with no interpolation or elapsed-time animation.
    let opacity = if reduce_motion { if height > 0. { 1. } else { 0. } } else { mic_opacity(height) };
    let signal = div().flex().items_center().gap(px(6.)).w(px(LIVE_WIDTH)).h(px(height)).flex_none()
        .debug_selector(|| "voice-live-waveform".into())
        .child(side(0)).child(microphone).child(side(SIDE_BARS));
    div()
        .id("voice-control")
        .debug_selector(|| "voice-control".into())
        .role(gpui::Role::Status)
        .aria_label(format!("{}. {}", phase.label(), phase.instruction()))
        .w_full().h(px(height)).flex_none().overflow_hidden()
        .flex().items_center().justify_center()
        .child(signal.opacity(opacity))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn waveform_uses_only_recent_actual_samples_and_pads_silence() {
        assert_eq!(waveform_amplitudes(&[]), [0.; HISTORY_LEN]);
        let short = waveform_amplitudes(&[0.25, 0.75]);
        assert_eq!(&short[..22], &[0.; 22]);
        assert_eq!(&short[22..], &[0.25, 0.75]);
        let history: Vec<_> = (0..30).map(|n| n as f32 / 30.).collect();
        assert_eq!(waveform_amplitudes(&history).as_slice(), &history[6..]);
    }
    #[test]
    fn waveform_sanitizes_nonfinite_and_out_of_range_levels() {
        let levels = waveform_amplitudes(&[f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1., 2., 0.5]);
        assert_eq!(&levels[18..], &[0., 0., 0., 0., 1., 0.5]);
    }
    #[test]
    fn waveform_ink_tracks_signal_and_keeps_silence_visible() {
        let levels = waveform_amplitudes(&[f32::NAN, 0., 0.01, 0.04, 0.25, 1.]);
        let strokes = levels.map(ink_pressure);
        assert!((0.6..1.).contains(&strokes[0]));
        assert!(strokes[..20].iter().all(|&a| a == strokes[0]));
        assert!(strokes[19..=22].windows(2).all(|p| p[0] < p[1]));
        assert_eq!(&strokes[22..], &[1., 1.]);
    }
    #[test]
    fn equal_levels_have_distinct_stable_pen_paths_and_clear_gutters() {
        let mut paths = std::collections::HashSet::new();
        for slot in 0..HISTORY_LEN as u8 {
            let line = crate::ink::voice_stroke(12, 48, slot);
            assert_eq!(line, crate::ink::voice_stroke(12, 48, slot));
            let dot = crate::ink::voice_stroke(12, 6, slot);
            for row in line.chunks_exact(12).chain(dot.chunks_exact(12)) {
                assert_eq!((row[0], row[11]), (0., 0.));
                assert!(row.iter().any(|a| *a > 0.2));
            }
            // Compare silhouettes, not the grain or opacity of the ink.
            let path: Vec<_> = line.chunks_exact(12).map(|row| {
                (row.iter().position(|a| *a > 0.4), row.iter().rposition(|a| *a > 0.4))
            }).collect();
            assert!(path.windows(2).any(|pair| pair[0] != pair[1]));
            assert!(paths.insert(path));
        }
    }
    #[test]
    fn equal_levels_have_similar_weight_and_stay_centered() {
        // The 12-pixel stamp spans four points. Check the visible ink after
        // taper, tremor and grain, not just the path's control points.
        for height in [6, 48] {
            let mut lightest = f32::MAX;
            let mut heaviest = 0_f32;
            for slot in 0..HISTORY_LEN as u8 {
                let stamp = crate::ink::voice_stroke(12, height, slot);
                let weight = stamp.iter().sum::<f32>();
                lightest = lightest.min(weight);
                heaviest = heaviest.max(weight);
                for row in stamp.chunks_exact(12) {
                    let offset = row.iter().enumerate()
                        .map(|(x, a)| (x as f32 - 5.5) * a).sum::<f32>() / row.iter().sum::<f32>();
                    assert!(offset.abs() <= 1.2, "slot {slot} leans more than 0.4 pt");
                }
            }
            assert!(heaviest <= lightest * 1.25, "uneven ink at height {height}");
        }
    }
    #[test]
    fn waveform_peaks_use_the_reveal_without_clipping_or_inventing_sound() {
        assert_eq!(LIVE_WIDTH, 124.);
        for index in 0..HISTORY_LEN {
            for amplitude in [0., 0.5, 1., -1., 2., f32::NAN, f32::INFINITY] {
                for reveal in [0., 1., 16., 32., 52., 100., HEIGHT] {
                    let (left, top, height) = bar_geometry(index, amplitude, reveal);
                    assert!(left >= 0. && left + BAR_WIDTH <= SIDE_WIDTH);
                    assert!((0. ..=MAX_PEAK).contains(&height));
                    assert!(top >= 0. && top + height <= reveal);
                    assert_eq!(top + height / 2., reveal / 2.);
                }
            }
        }
        assert_eq!(bar_geometry(0, 0., 52.), (0., 25., 2.));
        assert_eq!(bar_geometry(11, 1., 52.), (44., 4., 44.));
        assert_eq!(bar_geometry(11, 1., 100.), (44., 18., 64.));
        assert!(bar_geometry(0, 0.04, 52.).2 > 10.);
    }
    #[test]
    fn wait_for_the_first_level_before_announcing_listening() {
        assert_eq!(Phase::Preparing.label(), "Preparing microphone");
        assert_eq!(Phase::AwaitingInput.label(), "Waiting for audio");
        for phase in [Phase::Preparing, Phase::AwaitingInput] {
            assert_eq!(phase.instruction(), "Wait for audio input before speaking");
        }
        assert_eq!(Phase::Recording.label(), "Listening");
    }
    #[test]
    fn recording_explains_release_to_send() {
        assert!(Phase::Recording.instruction().contains("Release to send"));
        assert!(Phase::Recording.instruction().contains("Swipe back down immediately to discard"));
        assert!(Phase::Recording.instruction().contains("Move back down to finish"));
        assert!(Phase::Recording.instruction().contains("cancel"));
    }
    #[test]
    fn mic_reveal_tracks_pull_and_is_bounded() {
        for phase in [Phase::Pulling, Phase::Recording] {
            assert_eq!(reveal_height(0., phase), 0.);
            assert_eq!(reveal_height(16., phase), 16.);
            assert_eq!(reveal_height(32., phase), 32.);
            assert_eq!(reveal_height(64., phase), 64.);
            assert_eq!(reveal_height(160., phase), HEIGHT);
            for pull in [-1., f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                assert_eq!(reveal_height(pull, phase), 0.);
            }
        }
    }
    #[test]
    fn async_phase_changes_never_move_the_reveal() {
        for phase in [Phase::Pulling, Phase::Preparing, Phase::AwaitingInput, Phase::Recording, Phase::DeviceDraft, Phase::Transcribing, Phase::Error] {
            for pull in [0., 8., 16., 32., 44., 64., 96., 120., HEIGHT] {
                assert_eq!(reveal_height(pull, phase), pull);
            }
        }
    }
    #[test]
    fn opacity_eases_in_without_changing_icon_geometry() {
        assert_eq!(mic_opacity(0.), 0.);
        assert_eq!(mic_opacity(crate::voice_gesture::START / 2.), 0.5);
        assert_eq!(mic_opacity(crate::voice_gesture::START), 1.);
        let mut previous = 0.;
        for height in 0..=160 {
            let opacity = mic_opacity(height as f32);
            assert!((previous..=1.).contains(&opacity));
            previous = opacity;
        }
    }
}
