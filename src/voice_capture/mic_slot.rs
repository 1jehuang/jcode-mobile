//! Only the native worker may hold this slot, from permission through teardown.
//! A quick undo frees the UI immediately, not the OS microphone. Wait only for
//! an owner already stopping, never queue one live recording behind another.

use super::audio_queue::Control;
use std::{
    sync::{Arc, Condvar, Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};

struct Owner {
    control: Arc<Control>,
    cancel: Arc<AtomicBool>,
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
            if remaining.is_zero() || matches!(owner.control.stopping(&owner.cancel), Ok(false)) {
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
        *slot = Some(Owner {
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
    fn quick_retry_waits_for_canceled_start_or_recording_but_never_a_live_owner() {
        for starting in [true, false] {
            let slot = MicSlot::new();
            let (a, _inbox) = Control::channel();
            let cancel = Arc::new(AtomicBool::new(false));
            let old = slot.reserve(&a, &cancel, || false, BUDGET).unwrap();
            let (b, _inbox) = Control::channel();
            let next = Arc::new(AtomicBool::new(false));
            assert!(slot.reserve(&b, &next, || false, BUDGET).is_err());
            if starting {
                cancel.store(true, Ordering::Release);
            } else {
                a.send(Request::Cancel);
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
                drop(old); // the canceled worker has now deactivated the audio session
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
