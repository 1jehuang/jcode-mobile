//! One live, device-only lease. Swift owns the window and the authenticated
//! connection. The only data it can return is (local ticket, closed/confirmed).
//! No callback is allowed to choose a recipient, URL, text or attachment.
use super::{MobileApp, Screen, step, valid_item};
use crate::app::ConnectionPhase;
use futures::{StreamExt, channel::mpsc};
use gpui::{Context, EntityId};
use std::{
    cell::RefCell,
    hash::{DefaultHasher, Hash, Hasher},
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Clone, PartialEq, Eq)]
struct Origin {
    owner: EntityId,
    login: u64,
    server: String,
    tab: u64,
    session: String,
    connection: u64,
    network: u64,
    computer: Option<Computer>,
}

#[derive(Clone, PartialEq, Eq)]
struct Computer {
    host: Option<String>,
    source: String,
    runtime: Option<String>,
    native: bool,
}

impl Origin {
    fn current(app: &MobileApp, cx: &Context<MobileApp>) -> Option<Self> {
        if !matches!(app.screen, Screen::Chat)
            || app.phone_offline()
            || app.session.computer_draft.is_some()
        {
            return None;
        }
        let session = app.session.session_id.as_ref().filter(|s| !s.is_empty())?;
        let computer = if app.is_local_chat() {
            let row = app.computer_session(app.active_tab)?;
            if row.session_id != *session {
                return None;
            }
            Some(Computer {
                host: row.host.clone(),
                source: row.source.clone(),
                runtime: row.runtime.clone(),
                native: app.native_status_for(&app.session).is_some(),
            })
        } else {
            None
        };
        Some(Self {
            owner: cx.entity_id(),
            login: app.auth_generation,
            server: app.account.as_ref()?.api_base.clone(),
            tab: app.active_tab,
            session: session.clone(),
            connection: app.session.connection_epoch,
            network: app.phone_path_epoch,
            computer,
        })
    }
}

// Don't send an old continuation after a newer request from another device.
// History refreshes can renumber entries, so don't compare local entry IDs.
fn last_prompt(app: &MobileApp) -> Option<u64> {
    let entry = app
        .session
        .transcript
        .iter()
        .rev()
        .find(|e| e.is_prompt())?;
    let mut h = DefaultHasher::new();
    // Also distinguish a repeated request with the same wording.
    let prompts = app
        .session
        .transcript
        .iter()
        .filter(|e| e.is_prompt())
        .count();
    prompts
        .saturating_add(app.session.hidden_user_prompts.unwrap_or(0))
        .hash(&mut h);
    entry.text.hash(&mut h);
    Some(h.finish())
}

fn message(target: &str) -> String {
    // Keep identical to the native review screen. The target was public in
    // the original chat, not taken from a browser frame or a redirect.
    format!(
        "Continue the task from {target}. My private Firefox tab stays open. You can suggest a step with jcode-private://step/resume, jcode-private://step/down or jcode-private://step/up as a Markdown link. No order or account action is authorized."
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Private,
    Confirmed,
    Held,
}

struct Lease {
    id: u64,
    origin: Origin,
    target: String,
    prompt: Option<u64>,
    phase: Phase,
    notify: mpsc::UnboundedSender<()>,
}

// GPUI and the Swift exports both run on the main thread. Don't store this in
// app state that could be synced, serialized or saved in the navigation stack.
thread_local! {
    static LIVE: RefCell<Option<Lease>> = const { RefCell::new(None) };
}

extern "C" fn event(id: u64, action: i32) {
    LIVE.with_borrow_mut(|slot| {
        let Some(lease) = slot.as_mut().filter(|lease| lease.id == id) else {
            return;
        };
        if action != 1 {
            // Dropping the only sender also disarms an already queued return.
            *slot = None;
        } else if lease.phase == Phase::Private {
            lease.phase = Phase::Confirmed;
            if lease.notify.unbounded_send(()).is_err() {
                *slot = None;
            }
        }
    });
}

fn revoke(id: u64) {
    if LIVE.with_borrow(|slot| slot.as_ref().is_some_and(|lease| lease.id == id)) {
        event(id, 0);
        native::step(id, 0);
    }
}

fn deliver(app: &mut MobileApp, text: String, cx: &mut Context<MobileApp>) -> bool {
    if app.session.phase != ConnectionPhase::Connected
        || app.session.is_processing
        || !app.session.pending_interrupts.is_empty()
        || app.auto_send.is_some()
        || app.waking_draft.is_some()
        || app.voice.starting
        || app.voice.recording.is_some()
        || app.voice.busy
        || app.voice.sending()
        || app.attaching_media()
        || app.attach.holding_video()
    {
        return false;
    }
    if app.is_local_chat() {
        // Reuse the editor-independent path. It cannot transfer a computer
        // conversation to Cloud and it never takes the user's draft or media.
        return !app.pending_computer_delivery(app.active_tab)
            && !app.local_chat_cloud_failover(&app.session)
            && app.local_chat_ready(&app.session)
            && app.send_local_voice(&text, &[], cx);
    }
    if app.connection.is_none() && !(cfg!(test) && app.offline) {
        return false;
    }
    app.submit_ready_cloud(text, vec![], cx);
    true
}

fn confirmed(id: u64, app: &mut MobileApp, cx: &mut Context<MobileApp>) {
    let Some((origin, target, prompt)) = LIVE.with_borrow_mut(|slot| {
        let lease = slot
            .as_mut()
            .filter(|s| s.id == id && s.phase == Phase::Confirmed)?;
        lease.phase = Phase::Held;
        Some((lease.origin.clone(), lease.target.clone(), lease.prompt))
    }) else {
        return;
    };
    if Origin::current(app, cx).as_ref() != Some(&origin) {
        revoke(id);
        return;
    }
    if prompt == last_prompt(app) && deliver(app, message(&target), cx) {
        app.toast("Tap the original link to resume Private Firefox.");
    } else {
        // Never retry automatically, especially not on a different route.
        app.toast("Message not sent. Reopen the original link to try again.");
    }
    cx.notify();
}

fn register(origin: Origin, target: &str, app: &MobileApp, cx: &mut Context<MobileApp>) -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let (notify, mut events) = mpsc::unbounded();
    LIVE.replace(Some(Lease {
        id,
        origin: origin.clone(),
        target: target.into(),
        prompt: last_prompt(app),
        phase: Phase::Private,
        notify,
    }));
    let change = cx.observe_self(move |app, cx| {
        if Origin::current(app, cx).as_ref() != Some(&origin) {
            revoke(id);
        }
    });
    let release = cx.on_release(move |_, _| revoke(id));
    cx.spawn(async move |this, cx| {
        let _guards = (change, release);
        while events.next().await.is_some() {
            if this.update(cx, |app, cx| confirmed(id, app, cx)).is_err() {
                revoke(id);
                break;
            }
        }
    })
    .detach();
    id
}

/// True means the request is consumed. Only an ordinary initial review can
/// fall back to v1, and only when no live tab exists.
pub(super) fn handle(app: &mut MobileApp, target: &str, cx: &mut Context<MobileApp>) -> bool {
    let origin = Origin::current(app, cx);
    let live = LIVE.with_borrow(|slot| {
        slot.as_ref().map(|s| {
            (
                s.id,
                Some(&s.origin) == origin.as_ref(),
                s.target == target,
                s.phase,
            )
        })
    });
    if let Some((id, same_chat, same_target, phase)) = live {
        if !same_chat {
            revoke(id);
            app.toast("The original chat changed. Private Firefox closed.");
        } else if phase != Phase::Held || (!same_target && step(target).is_none()) {
            app.toast("Reopen the original link and tap Done first.");
        } else if native::step(id, step(target).unwrap_or(1)) {
            LIVE.with_borrow_mut(|slot| {
                if let Some(lease) = slot.as_mut().filter(|s| s.id == id) {
                    lease.prompt = last_prompt(app);
                    lease.phase = Phase::Private;
                }
            });
        } else {
            revoke(id);
            app.toast("Private Firefox could not resume. Open a new review.");
        }
        return true;
    }
    if step(target).is_some() {
        app.toast("No private tab is open for this chat.");
        return true;
    }
    if target.starts_with("item/v1/sandbox/") {
        return false;
    }
    if !valid_item(target) && super::review_host(&format!("{}{target}", super::REVIEW)).is_none() {
        return true;
    }
    let Some(origin) = origin else { return false };
    let Some(open) = native::launcher() else {
        return false;
    };
    let id = register(origin, target, app, cx);
    if !open(target, id) {
        revoke(id);
        app.toast("Close the open sheet and try Private Firefox again.");
    }
    true
}

#[cfg(target_os = "ios")]
mod native {
    use std::ffi::{CString, c_char, c_void};
    type Open = unsafe extern "C" fn(*const c_char, u64, extern "C" fn(u64, i32)) -> i32;
    type Step = unsafe extern "C" fn(u64, i32) -> i32;

    pub(super) fn launcher() -> Option<impl FnOnce(&str, u64) -> bool> {
        crate::media::symbol(c"jcode_private_firefox_step_v2")?;
        let symbol = crate::media::symbol(c"jcode_private_firefox_v2")?;
        // SAFETY: the synchronous Swift export copies the argument and only
        // retains our static callback. It rejects off-main invocations.
        let open = unsafe { std::mem::transmute::<*mut c_void, Open>(symbol) };
        Some(move |target: &str, id| {
            let Ok(name) = CString::new(target) else {
                return false;
            };
            unsafe { open(name.as_ptr(), id, super::event) == 1 }
        })
    }

    pub(super) fn step(id: u64, action: i32) -> bool {
        let Some(symbol) = crate::media::symbol(c"jcode_private_firefox_step_v2") else {
            return false;
        };
        // SAFETY: exact scalar ABI, no pointers or session data.
        unsafe { std::mem::transmute::<*mut c_void, Step>(symbol)(id, action) == 1 }
    }
}

#[cfg(all(test, not(target_os = "ios")))]
mod native {
    thread_local! {
        pub(super) static CALLS: std::cell::RefCell<Vec<(u64, i32)>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    pub(super) fn launcher() -> Option<fn(&str, u64) -> bool> {
        Some(|_, id| step(id, -1))
    }
    pub(super) fn step(id: u64, action: i32) -> bool {
        CALLS.with_borrow_mut(|calls| calls.push((id, action)));
        true
    }
}

#[cfg(all(test, not(target_os = "ios")))]
mod tests;
