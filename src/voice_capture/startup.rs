//! One capture's clock. No audio, device identifiers, wall timestamps, or text.
//! The UI retains only this small receipt, not the recorder or its buffers.
use std::{
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

pub(crate) type Receipt = Arc<Reading>;

/// Neither task waits on the other. A late or unavailable route must never
/// prevent a timing reading or hold up processing the next packet.
#[derive(Default)]
pub(crate) struct Reading {
    pub audio: OnceLock<FirstAudio>,
    pub input: OnceLock<Input>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Input {
    BuiltIn,
    Bluetooth,
    Other,
    Unknown,
}

/// Worker-side milestones, measured on the same monotonic clock as the gesture.
pub(super) struct Setup {
    pub pull: Option<super::PullTiming>,
    pub direct: bool,
    pub sent: Instant,
    pub worker: Instant,
    pub reserved: Instant,
    pub permitted: Instant,
    pub configured: Instant,
    pub activated: Instant,
    pub ready: Instant,
}

pub(crate) struct FirstAudio {
    pub direct: bool,
    pub start: Instant,
    pub travel: Option<Duration>,
    pub ready: Duration,
    pub audio: Duration,
    pub longest: (&'static str, Duration),
}

impl Setup {
    pub(super) fn finish(self, pcm: Instant) -> FirstAudio {
        let start = self.pull.map_or(self.sent, |p| p.start);
        let mut prev = start;
        let mut longest = ("Dispatch", Duration::ZERO);
        // AudioQueueStart can deliver real samples *before* it returns. Stop
        // charging the input path there, not at the later UI-ready signal.
        for (step, at) in [
            ("Dispatch", self.sent),
            ("Worker setup", self.worker),
            ("Waiting for mic", self.reserved),
            ("Permission", self.permitted),
            ("Audio settings", self.configured),
            ("iOS activation", self.activated),
            (
                if self.direct {
                    "Starting input"
                } else {
                    "Recorder fallback"
                },
                self.ready,
            ),
            (
                if self.direct {
                    "Waiting for samples"
                } else {
                    "Reading audio file"
                },
                pcm,
            ),
        ] {
            let elapsed = at.min(pcm).saturating_duration_since(prev);
            if elapsed > longest.1 {
                longest = (step, elapsed);
            }
            prev = at;
        }
        FirstAudio {
            direct: self.direct,
            start,
            travel: self.pull.map(|p| start.saturating_duration_since(p.swipe)),
            ready: self.ready.saturating_duration_since(start),
            audio: pcm.saturating_duration_since(start),
            longest,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice_capture::PullTiming;

    #[test]
    fn five_ms_after_ready_can_still_mean_two_seconds_after_start() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let pull = PullTiming {
            swipe: start - ms(85),
            start,
        };
        for slow in 0..8 {
            let at = |i| start + ms(if i >= slow { 1995 } else { 0 });
            let setup = Setup {
                pull: Some(pull),
                direct: true,
                sent: at(0),
                worker: at(1),
                reserved: at(2),
                permitted: at(3),
                configured: at(4),
                activated: at(5),
                ready: at(6),
            };
            let report = setup.finish(start + ms(2000));
            assert_eq!(report.ready, if slow == 7 { ms(0) } else { ms(1995) });
            assert_eq!(report.audio, ms(2000));
            assert_eq!(report.travel, Some(ms(85)));
            assert_eq!(
                report.longest.1,
                if slow == 7 { ms(2000) } else { ms(1995) }
            );
            if slow == 5 {
                assert_eq!(report.longest.0, "iOS activation");
            }
        }
    }

    #[test]
    fn early_callback_is_not_charged_for_a_late_ready_or_confused_with_wav() {
        let sent = Instant::now();
        let ms = Duration::from_millis;
        let setup = |direct| Setup {
            pull: None,
            direct,
            sent,
            worker: sent,
            reserved: sent,
            permitted: sent,
            configured: sent,
            activated: sent + ms(20),
            ready: sent + ms(1020),
        };
        let early = setup(true).finish(sent + ms(25));
        assert_eq!(early.ready, ms(1020));
        assert_eq!(early.audio, ms(25));
        assert_eq!(early.longest, ("iOS activation", ms(20)));
        assert_eq!(early.travel, None);
        let file = setup(false).finish(sent + ms(1070));
        assert_eq!(file.longest, ("Recorder fallback", ms(1000)));
        assert_eq!(file.audio, ms(1070));
    }
}
