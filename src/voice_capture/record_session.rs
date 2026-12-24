//! Choose the eligible inputs before activation. Never trigger a second,
//! forced route change after capture has started.

use super::Mic;

// AVAudioSessionCategoryOptionAllowBluetoothHFP (formerly AllowBluetooth).
// A2DP is playback-only. High-quality Bluetooth recording adds input latency.
const ALLOW_BLUETOOTH_HFP: usize = 0x4;
const IO_SECONDS: f64 = 0.005;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Profile {
    SoloAmbient,
    Record { default_mode: bool, options: usize },
    Other,
}

impl Mic {
    fn options(self) -> usize {
        match self {
            Mic::Automatic => ALLOW_BLUETOOTH_HFP,
            Mic::PhoneOrWired => 0,
        }
    }
}

/// Deliberately has no permission prompt, activation, recorder or queue API.
pub(super) trait Session {
    fn permitted(&self) -> bool;
    fn profile(&self) -> Profile;
    fn set_record(&self, options: usize) -> Result<(), String>;
    fn preferred_io(&self) -> f64;
    fn prefer_io(&self, seconds: f64);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Setup {
    WarmPull,
    Stream,
    File,
}

/// Don't make a single-event swipe (or an already abandoned one) do a
/// speculative configuration pass before the real one.
pub(super) fn await_start<T>(
    requested: &std::sync::mpsc::Receiver<T>,
    warm: impl FnOnce(),
) -> Option<T> {
    use std::sync::mpsc::TryRecvError;
    match requested.try_recv() {
        Ok(start) => Some(start),
        Err(TryRecvError::Disconnected) => None,
        Err(TryRecvError::Empty) => {
            warm();
            requested.recv().ok()
        }
    }
}

pub(super) fn configure(
    session: &impl Session,
    setup: Setup,
    mic: Mic,
    cancelled: impl Fn() -> bool,
) -> Result<(), String> {
    let check = || {
        if cancelled() {
            Err("Recording interrupted during setup".to_owned())
        } else {
            Ok(())
        }
    };
    check()?;
    if setup == Setup::WarmPull && !session.permitted() {
        return Ok(());
    }
    // Only move work off the first START path from the app's untouched
    // default. Never change another feature's session on a shallow pull.
    let current = session.profile();
    if setup == Setup::WarmPull && current != Profile::SoloAmbient {
        return Ok(());
    }
    // Read back the *shared* profile at every START, including after playback,
    // camera use, an interruption, or a previous fallback without Bluetooth.
    let options = mic.options();
    if current
        != (Profile::Record {
            default_mode: true,
            options,
        })
    {
        check()?;
        if let Err(error) = session.set_record(options) {
            if setup == Setup::WarmPull || options == 0 {
                return Err(error);
            }
            // If iOS rejects the option, preserve ordinary wired/phone input.
            // Never retry activation or switch an already running recording.
            check()?;
            session.set_record(0)?;
        }
    }
    check()?;
    if setup != Setup::File {
        let preferred = session.preferred_io();
        if preferred <= 0. || preferred > IO_SECONDS {
            check()?;
            session.prefer_io(IO_SECONDS);
        }
    }
    check()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::sync::mpsc;

    const DICTATION: Profile = Profile::Record {
        default_mode: true,
        options: ALLOW_BLUETOOTH_HFP,
    };

    fn configure(
        session: &Audio,
        setup: Setup,
        cancelled: impl Fn() -> bool,
    ) -> Result<(), String> {
        super::configure(session, setup, Mic::Automatic, cancelled)
    }

    #[derive(Debug, PartialEq)]
    enum Write {
        Record(usize),
        Io(f64),
    }
    use Write::*;

    struct Audio {
        granted: bool,
        profile: Cell<Profile>,
        io: Cell<f64>,
        failures: Cell<u8>,
        writes: RefCell<Vec<Write>>,
    }

    impl Audio {
        fn new(profile: Profile) -> Self {
            Self {
                granted: true,
                profile: Cell::new(profile),
                io: Cell::new(0.023),
                failures: Cell::new(0),
                writes: RefCell::default(),
            }
        }
    }

    impl Session for Audio {
        fn permitted(&self) -> bool {
            self.granted
        }
        fn profile(&self) -> Profile {
            self.profile.get()
        }
        fn set_record(&self, options: usize) -> Result<(), String> {
            self.writes.borrow_mut().push(Record(options));
            if self.failures.get() != 0 {
                self.failures.set(self.failures.get() - 1);
                return Err("rejected".into());
            }
            self.profile.set(Profile::Record {
                default_mode: true,
                options,
            });
            Ok(())
        }
        fn preferred_io(&self) -> f64 {
            self.io.get()
        }
        fn prefer_io(&self, seconds: f64) {
            self.writes.borrow_mut().push(Io(seconds));
            self.io.set(seconds);
        }
    }

    #[test]
    fn authorized_first_pull_moves_both_writes_before_start_and_repeats_need_neither() {
        let session = Audio::new(Profile::SoloAmbient);
        let (start, requested) = mpsc::sync_channel(1);
        let setup = await_start(&requested, || {
            configure(&session, Setup::WarmPull, || false).unwrap();
            assert_eq!(session.writes.take(), [Record(4), Io(0.005)]);
            start.try_send(Setup::Stream).unwrap();
        })
        .unwrap();
        configure(&session, setup, || false).unwrap();
        configure(&session, Setup::WarmPull, || false).unwrap();
        configure(&session, Setup::Stream, || false).unwrap();
        assert!(session.writes.take().is_empty());
    }

    #[test]
    fn phone_or_wired_skips_hfp_even_during_preflight_and_after_an_automatic_start() {
        let session = Audio::new(Profile::SoloAmbient);
        let local = |setup| super::configure(&session, setup, Mic::PhoneOrWired, || false);
        local(Setup::WarmPull).unwrap();
        assert_eq!(session.writes.take(), [Record(0), Io(0.005)]);
        local(Setup::Stream).unwrap();
        assert!(session.writes.take().is_empty());
        configure(&session, Setup::Stream, || false).unwrap();
        assert_eq!(session.writes.take(), [Record(ALLOW_BLUETOOTH_HFP)]);
        // A shallow gesture may not touch a previous profile. The committed
        // gesture must still clear the previous Bluetooth option before use.
        local(Setup::WarmPull).unwrap();
        assert!(session.writes.take().is_empty());
        local(Setup::Stream).unwrap();
        assert_eq!(session.writes.take(), [Record(0)]);
        session.profile.set(Profile::Other);
        session.failures.set(1);
        assert!(local(Setup::Stream).is_err());
        assert_eq!(session.writes.take(), [Record(0)]);
    }

    #[test]
    fn single_event_start_and_already_discarded_pull_skip_speculation() {
        let (start, requested) = mpsc::sync_channel(1);
        start.send(7).unwrap();
        assert_eq!(
            await_start(&requested, || panic!("late preflight")),
            Some(7)
        );
        drop(start);
        assert_eq!(await_start(&requested, || panic!("stale preflight")), None);
    }

    #[test]
    fn shallow_pull_leaves_ungranted_and_nondefault_sessions_alone() {
        for profile in [Profile::SoloAmbient, Profile::Other, DICTATION] {
            let mut session = Audio::new(profile);
            session.granted = profile != Profile::SoloAmbient;
            configure(&session, Setup::WarmPull, || false).unwrap();
            assert!(session.writes.take().is_empty());
        }
    }

    #[test]
    fn rechecks_mode_and_options_after_playback_and_on_the_file_path() {
        let session = Audio::new(Profile::SoloAmbient);
        configure(&session, Setup::WarmPull, || false).unwrap();
        session.writes.take();
        for profile in [
            Profile::Other,
            Profile::Record {
                default_mode: true,
                options: 0,
            },
            Profile::Record {
                default_mode: false,
                options: 4,
            },
            Profile::Record {
                default_mode: true,
                options: 4 | (1 << 19),
            },
        ] {
            session.profile.set(profile);
            session.io.set(0.002);
            configure(&session, Setup::Stream, || false).unwrap();
            assert_eq!(session.writes.take(), [Record(4)]);
        }
        let file = Audio::new(Profile::Other);
        configure(&file, Setup::File, || false).unwrap();
        assert_eq!(file.writes.take(), [Record(4)]);
    }

    #[test]
    fn rejected_hfp_gets_one_plain_fallback_at_commit_then_can_recover() {
        let session = Audio::new(Profile::SoloAmbient);
        session.failures.set(2);
        assert!(configure(&session, Setup::WarmPull, || false).is_err());
        assert_eq!(session.writes.take(), [Record(4)]);
        configure(&session, Setup::Stream, || false).unwrap();
        assert_eq!(session.writes.take(), [Record(4), Record(0), Io(0.005)]);
        configure(&session, Setup::Stream, || false).unwrap();
        assert_eq!(session.writes.take(), [Record(4)]);
        session.profile.set(Profile::Other);
        session.failures.set(2);
        assert!(configure(&session, Setup::Stream, || false).is_err());
        assert_eq!(session.writes.take(), [Record(4), Record(0)]);
    }

    #[test]
    fn interruption_stops_before_the_next_setter_or_retry() {
        for failures in [0, 1] {
            let session = Audio::new(Profile::SoloAmbient);
            session.failures.set(failures);
            let interrupted = || !session.writes.borrow().is_empty();
            assert!(configure(&session, Setup::Stream, interrupted).is_err());
            assert_eq!(session.writes.take(), [Record(4)]);
            assert!(configure(&session, Setup::WarmPull, || true).is_err());
            assert!(session.writes.take().is_empty());
        }
    }
}
