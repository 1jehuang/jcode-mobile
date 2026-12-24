//! The input preference is device-wide. The last startup reading is in memory
//! only, scoped to this account and recording, and requires no log export.
use super::*;

#[cfg(any(target_os = "ios", all(test, target_os = "linux")))]
pub(in crate::app) struct LastMic {
    receipt: crate::voice_capture::startup::Receipt,
    pub(super) meter: Option<std::time::Instant>,
    pub(super) words: Option<std::time::Instant>,
}

#[cfg(any(target_os = "ios", all(test, target_os = "linux")))]
impl LastMic {
    pub(super) fn new(receipt: crate::voice_capture::startup::Receipt) -> Self {
        Self {
            receipt,
            meter: None,
            words: None,
        }
    }

    fn summary(&self) -> Option<String> {
        use crate::voice_capture::startup::Input;
        let report = self.receipt.audio.get()?;
        let input = match self.receipt.input.get().copied().unwrap_or(Input::Unknown) {
            Input::BuiltIn => "Built-in mic",
            Input::Bluetooth => "Bluetooth mic",
            Input::Other => "External mic",
            Input::Unknown => "Input unknown",
        };
        let mut lines = vec![format!("Last dictation · {input}")];
        if let Some(travel) = report.travel {
            lines.push(format!("Swipe to start: {} ms", travel.as_millis()));
        }
        let audio = if report.direct {
            "First audio"
        } else {
            "First audio file data"
        };
        let mut events = vec![
            format!("Mic ready {} ms", report.ready.as_millis()),
            format!("{audio} {} ms", report.audio.as_millis()),
        ];
        for (name, at) in [("meter", self.meter), ("live words", self.words)] {
            if let Some(at) = at {
                let ms = at.saturating_duration_since(report.start).as_millis();
                events.push(format!("{name} {ms} ms"));
            }
        }
        lines.push(format!("From start: {}", events.join(" · ")));
        let (step, duration) = report.longest;
        lines.push(format!(
            "Longest mic step: {step} ({} ms)",
            duration.as_millis()
        ));
        Some(lines.join("\n"))
    }
}

impl MobileApp {
    pub(in crate::app) fn render_dictation_settings(
        &self,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (title, hint) = if self.prefs.disable_bluetooth_mic {
            (
                "Bluetooth mic: Off",
                "Dictation uses your phone or a wired mic. Turn on to allow a headset.",
            )
        } else {
            (
                "Bluetooth mic: Auto",
                "iOS picks the dictation mic. If your headset is slow to start, try turning this off.",
            )
        };
        let column = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                outline_button("dictation-mic", title, true, t)
                    // Leave clearance for the curved ends even in a 320 pt
                    // preview at an enlargement above iOS's 1.6× limit here.
                    .text_size(crate::system::fs(14.).min(px(22.5)))
                    .a11y_button(title)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.prefs.disable_bluetooth_mic = !this.prefs.disable_bluetooth_mic;
                        if !this.offline
                            && PrefsStore::default_location().save(&this.prefs).is_err()
                        {
                            this.prefs.disable_bluetooth_mic = !this.prefs.disable_bluetooth_mic;
                            this.toast("Could not save the microphone setting.");
                        } else {
                            crate::haptics::play(crate::haptics::Haptic::Selection);
                        }
                        cx.notify();
                    })),
            )
            .child(label(hint, t.text_secondary, 11.));
        #[cfg(any(target_os = "ios", all(test, target_os = "linux")))]
        let column = column.when_some(
            self.voice.last_mic.as_ref().and_then(LastMic::summary),
            |d, text| {
                d.child(label(text, t.text, 11.).debug_selector(|| "dictation-timing".into()))
            },
        );
        column.into_any_element()
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::app::account_coverage::{account, mount, settle_settings_fixture, tap};
    use crate::voice_capture::{
        Mic,
        startup::{FirstAudio, Input},
    };
    use gpui::TestAppContext;
    use std::time::Instant;

    fn reading(input: Input, direct: bool) -> LastMic {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let mut last = LastMic::new(Default::default());
        assert!(last.summary().is_none());
        assert!(
            last.receipt
                .audio
                .set(FirstAudio {
                    direct,
                    start,
                    travel: Some(ms(45)),
                    ready: ms(1995),
                    audio: ms(2000),
                    longest: ("iOS activation", ms(1995)),
                })
                .is_ok()
        );
        assert!(last.summary().unwrap().contains("Input unknown"));
        last.receipt.input.set(input).unwrap();
        last.meter = Some(start + ms(2008));
        last.words = Some(start + ms(2450));
        last
    }

    #[test]
    fn startup_summary_uses_actual_input_and_same_clock_not_ready_time() {
        let text = reading(Input::Bluetooth, true).summary().unwrap();
        for item in [
            "Bluetooth mic",
            "Swipe to start: 45 ms",
            "Mic ready 1995 ms",
            "First audio 2000 ms",
            "meter 2008 ms",
            "live words 2450 ms",
            "iOS activation (1995 ms)",
        ] {
            assert!(text.contains(item), "{text}");
        }
        let mut file = reading(Input::Unknown, false);
        file.meter = None;
        file.words = None;
        let text = file.summary().unwrap();
        assert!(text.contains("Input unknown") && text.contains("First audio file data"));
        assert!(!text.contains("meter") && !text.contains("words"));
    }

    #[gpui::test]
    fn dictation_mic_taps_are_reversible_and_timings_are_account_local(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        for (width, scale) in [(390., 1.), (320., 1.6), (320., 1.8)] {
            let _style = crate::system::settings_fixture(scale, scale > 1., width < 390.);
            cx.simulate_resize(gpui::size(px(width), px(844.)));
            view.update(cx, |app, cx| {
                assert!(app.offline && app.voice.last_mic.is_none());
                app.account = Some(account());
                app.device = Some((width, 844.));
                app.screen = Screen::Settings;
                app.voice.last_mic = Some(reading(Input::Other, true));
                assert_eq!(app.dictation_mic(), Mic::PhoneOrWired);
                assert_eq!(app.dictation_mic(), Mic::default());
                cx.notify();
            });
            settle_settings_fixture(&view, cx);
            for selector in ["dictation-mic", "dictation-timing"] {
                let b = cx.debug_bounds(selector).unwrap();
                assert!(
                    b.left() >= px(0.) && b.right() <= px(width),
                    "{selector}: {b:?}"
                );
            }
            tap(cx, "dictation-mic");
            view.read_with(cx, |app, _| {
                assert_eq!(app.dictation_mic(), Mic::Automatic);
                assert!(
                    app.voice
                        .last_mic
                        .as_ref()
                        .unwrap()
                        .summary()
                        .unwrap()
                        .contains("External mic")
                );
                assert!(app.voice.preparation.is_none() && !app.voice.starting);
            });
            tap(cx, "dictation-mic");
            view.update(cx, |app, cx| {
                assert_eq!(app.dictation_mic(), Mic::PhoneOrWired);
                app.sign_out(cx);
                assert!(app.voice.last_mic.is_none());
            });
        }
    }
}
