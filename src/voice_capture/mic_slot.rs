//! Serialize inactive preferences and actual mic ownership on native workers.
//! A quick undo frees the UI immediately, not the OS microphone. Wait only for
//! setup writes or teardown, never queue one live recording behind another.

use super::audio_queue::Control;
use std::{
    sync::{Arc, Condvar, Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};

enum Owner {
    Warming,
    Capture {
        control: Arc<Control>,
        cancel: Arc<AtomicBool>,
    },
}

pub(super) struct MicSlot {
    owner: Mutex<Option<Owner>>,
    released: Condvar,
}

pub(super) struct Reservation<'a>(&'a MicSlot);

impl MicSlot {
    pub(super) const fn new() -> Self {
        Self {
            owner: Mutex::new(None),
            released: Condvar::new(),
        }
    }

    /// A delayed read of the shared audio route belongs to this recording
    /// only while this exact reservation is live and not stopping.
    pub(super) fn is_recording(&self, expected: &Arc<Control>) -> bool {
        self.owner.try_lock().is_ok_and(|slot| {
            matches!(slot.as_ref(), Some(Owner::Capture { control, cancel })
                if Arc::ptr_eq(control, expected) && matches!(control.stopping(cancel), Ok(false)))
        })
    }

    /// Don't wait for a previous owner, hold the lock across OS calls, or
    /// keep the slot while waiting for START. A real request can still abort.
    pub(super) fn warm_if_idle(&self, warm: impl FnOnce()) {
        let Ok(mut owner) = self.owner.try_lock() else {
            return;
        };
        if owner.is_some() {
            return;
        }
        *owner = Some(Owner::Warming);
        drop(owner);
        let _release = Reservation(self);
        warm();
    }

    pub(super) fn reserve(
        &self,
        control: &Arc<Control>,
        cancel: &Arc<AtomicBool>,
        abandoned: impl Fn() -> bool,
        timeout: Duration,
    ) -> Result<Reservation<'_>, String> {
        let deadline = Instant::now() + timeout;
        let mut slot = self.owner.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if abandoned() || control.stopping(cancel)? {
                return Err("Recording interrupted during setup".into());
            }
            let Some(owner) = &*slot else { break };
            let remaining = deadline.saturating_duration_since(Instant::now());
            let live = matches!(owner, Owner::Capture { control, cancel }
                if matches!(control.stopping(cancel), Ok(false)));
            if remaining.is_zero() || live {
                return Err(
                    "Another microphone recording is starting, recording, or cleaning up".into(),
                );
            }
            // Release wakes us directly. Recheck cancellation and interruptions
            // even if a preceding OS teardown is taking unusually long.
            (slot, _) = self
                .released
                .wait_timeout(slot, remaining.min(Duration::from_millis(20)))
                .unwrap_or_else(|e| e.into_inner());
        }
        *slot = Some(Owner::Capture {
            control: control.clone(),
            cancel: cancel.clone(),
        });
        Ok(Reservation(self))
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        *self.0.owner.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.0.released.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice_capture::audio_queue::Request;
    use std::sync::{atomic::Ordering, mpsc};

    const BUDGET: Duration = Duration::from_secs(1);

    #[test]
    fn inactive_setup_skips_a_busy_slot_including_teardown() {
        let slot = MicSlot::new();
        let (control, _inbox) = Control::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        assert!(!control.has_request());
        let owner = slot.reserve(&control, &cancel, || false, BUDGET).unwrap();
        assert!(slot.is_recording(&control));
        slot.warm_if_idle(|| panic!("active microphone"));
        control.send(Request::Stop);
        assert!(!slot.is_recording(&control));
        assert!(control.has_request());
        slot.warm_if_idle(|| panic!("still deactivating"));
        drop(owner);
        let mut warmed = false;
        let (next, _inbox) = Control::channel();
        slot.warm_if_idle(|| {
            assert!(!slot.is_recording(&next));
            slot.warm_if_idle(|| panic!("concurrent preflight"));
            assert!(
                slot.owner.try_lock().is_ok(),
                "OS calls must not hold the lock"
            );
            assert!(
                slot.reserve(&next, &cancel, || false, Duration::ZERO)
                    .is_err()
            );
            assert!(slot.reserve(&next, &cancel, || true, BUDGET).is_err());
            warmed = true;
        });
        assert!(warmed);
        let _owner = slot
            .reserve(&next, &cancel, || false, Duration::ZERO)
            .unwrap();
        assert!(!slot.is_recording(&control));
        assert!(slot.is_recording(&next));
    }

    #[test]
    fn repeated_start_waits_for_stop_or_cancel_but_never_a_live_owner() {
        for request in [None, Some(Request::Cancel), Some(Request::Stop)] {
            let slot = MicSlot::new();
            let (a, _inbox) = Control::channel();
            let cancel = Arc::new(AtomicBool::new(false));
            let old = slot.reserve(&a, &cancel, || false, BUDGET).unwrap();
            let (b, _inbox) = Control::channel();
            let next = Arc::new(AtomicBool::new(false));
            assert!(slot.reserve(&b, &next, || false, BUDGET).is_err());
            if let Some(request) = request {
                a.send(request);
            } else {
                cancel.store(true, Ordering::Release); // Cancel during startup.
            }
            assert!(slot.reserve(&b, &next, || false, Duration::ZERO).is_err());
            let (tx, rx) = mpsc::channel();
            std::thread::scope(|scope| {
                let retry = scope.spawn(|| {
                    let _new = slot
                        .reserve(
                            &b,
                            &next,
                            || {
                                tx.send(()).unwrap();
                                false
                            },
                            BUDGET,
                        )
                        .unwrap();
                });
                rx.recv_timeout(BUDGET).unwrap();
                assert!(!retry.is_finished());
                drop(old); // the previous worker has now deactivated the audio session
                retry.join().unwrap();
            });
            assert!(slot.reserve(&b, &next, || false, Duration::ZERO).is_ok());
        }
    }

    #[test]
    fn aborted_retry_cannot_steal_the_next_pull() {
        let slot = MicSlot::new();
        let (a, _inbox) = Control::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let old = slot.reserve(&a, &cancel, || false, BUDGET).unwrap();
        a.send(Request::Stop);
        let (b, _inbox) = Control::channel();
        assert!(slot.reserve(&b, &cancel, || true, BUDGET).is_err());
        let (tx, rx) = mpsc::channel();
        std::thread::scope(|scope| {
            let retry = scope.spawn(|| {
                slot.reserve(
                    &b,
                    &cancel,
                    || {
                        tx.send(()).unwrap();
                        false
                    },
                    BUDGET,
                )
                .is_err()
            });
            rx.recv_timeout(BUDGET).unwrap();
            b.send(Request::Interrupt);
            drop(old);
            assert!(retry.join().unwrap());
        });
        let (c, _inbox) = Control::channel();
        assert!(slot.reserve(&c, &cancel, || false, Duration::ZERO).is_ok());
    }
}
