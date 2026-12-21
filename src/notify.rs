//! Notifications.
//!
//! Remote (APNs) pushes are the real channel: the jcode server asks
//! api.jcode.sh to push when a turn finishes, errors, needs input, or wakes,
//! so they arrive with the phone locked or the app killed (see docs/PUSH.md).
//! This module registers for them, installs the `UNUserNotificationCenter`
//! delegate (foreground presentation, taps, inline Reply), registers the
//! actionable categories, and manages the badge.
//!
//! Local banners (`post`) remain as a fallback for the few seconds iOS keeps
//! the socket alive after the user leaves, and are skipped once APNs is live
//! so the user never gets the same news twice.
//!
//! Android supports local channels, notification taps and inline reply. Remote
//! Android delivery is NOT implemented: the server transport is APNs-only, and
//! no FCM registration token is generated or mislabeled as an APNs token.

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use jcode_mobile_core::session::Alert;
use std::sync::Mutex;

/// Notification and lifecycle signals delivered to the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushEvent {
    /// Fresh APNs token (hex). Register it with the account.
    Token(String),
    /// The user tapped a notification (or its Open action).
    Open { session_id: String },
    /// The user answered from the notification's inline Reply field.
    Reply { session_id: String, text: String },
    /// The app came to the foreground.
    Foreground,
    /// True only when the OS reports no default path. False clears that hint
    /// without implying that any particular server is reachable.
    NetworkUnavailable(bool),
}

static TX: Mutex<Option<UnboundedSender<PushEvent>>> = Mutex::new(None);
static PENDING: Mutex<Vec<PushEvent>> = Mutex::new(Vec::new());
/// Session on screen. Pushes for it are not bannered while foregrounded.
static VISIBLE: Mutex<Option<String>> = Mutex::new(None);

fn emit(event: PushEvent) {
    // Keep the receiver-installation lock through queuing. In Rust 2024 an
    // if-let temporary guard would otherwise be dropped before the else arm.
    let installed = TX.lock().unwrap();
    if let Some(tx) = installed.as_ref() {
        let _ = tx.unbounded_send(event);
    } else {
        let mut pending = PENDING.lock().unwrap();
        if pending.len() < 32 { pending.push(event); }
    }
}

#[cfg(any(target_os = "ios", target_os = "android"))]
pub(crate) fn network_unavailable(unavailable: bool) {
    emit(PushEvent::NetworkUnavailable(unavailable));
}

/// Install handlers. Call once from the main thread at startup.
pub fn install() -> UnboundedReceiver<PushEvent> {
    let (tx, rx) = unbounded();
    let mut installed = TX.lock().unwrap();
    for event in PENDING.lock().unwrap().drain(..) { let _ = tx.unbounded_send(event); }
    *installed = Some(tx);
    drop(installed);
    imp::install();
    rx
}

pub fn set_visible_session(id: Option<String>) {
    *VISIBLE.lock().unwrap() = id;
}

/// Registration order matters: iOS banners expose only the first two actions.
/// The desktop preview uses these same lists and text input placeholders.
#[cfg(any(test, not(target_os = "android")))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppleAction {
    Reply,
    Answer,
    Continue,
    Open,
}

#[cfg(any(test, not(target_os = "android")))]
impl AppleAction {
    pub(crate) const TURN: &'static [Self] = &[Self::Reply, Self::Continue, Self::Open];
    pub(crate) const INPUT: &'static [Self] = &[Self::Answer, Self::Open];

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Reply => "Reply",
            Self::Answer => "Answer",
            Self::Continue => "Continue",
            Self::Open => "Open",
        }
    }

    pub(crate) fn placeholder(self) -> Option<&'static str> {
        match self {
            Self::Reply => Some("Message jcode"),
            Self::Answer => Some("Your answer"),
            Self::Continue | Self::Open => None,
        }
    }

    #[cfg(any(target_os = "ios", test))]
    fn identifier_and_symbol(self) -> (&'static str, &'static str) {
        match self {
            Self::Reply => ("REPLY", "arrowshape.turn.up.left"),
            Self::Answer => ("REPLY", "text.bubble"),
            Self::Continue => ("CONTINUE", "arrow.forward"),
            Self::Open => ("OPEN", "arrow.up.right.square"),
        }
    }
}

#[cfg(any(target_os = "ios", test))]
fn apple_header(alert: &Alert) -> (String, Option<String>) {
    use jcode_core::notification;
    let turn = alert.turn.as_ref();
    let title = notification::title(&alert.title, turn.and_then(|t| t.elapsed_secs));
    let subtitle = turn.and_then(|t| {
        // Preserve the original context when the session has no usable name
        // (including emoji-only titles) or the turn started before we joined.
        if t.elapsed_secs.is_none()
            || title.eq_ignore_ascii_case(&notification::title("", t.elapsed_secs))
        {
            let prompt =
                jcode_mobile_core::session::user_prompt_text(&t.prompt).unwrap_or_default();
            return notification::subtitle(t.todos, prompt);
        }
        let status = if alert.body.starts_with("Error:") {
            "Failed"
        } else {
            "Finished"
        };
        Some(match t.todos {
            Some((done, total)) if total > 0 => {
                let unit = if total == 1 { "task" } else { "tasks" };
                format!("{status} · {}/{total} {unit}", done.min(total))
            }
            _ => status.to_owned(),
        })
    });
    (title, subtitle)
}

/// APNs environment for this build's entitlement.
pub fn push_environment() -> jcode_mobile_core::cloud::PushEnvironment {
    if cfg!(debug_assertions) {
        jcode_mobile_core::cloud::PushEnvironment::Sandbox
    } else {
        jcode_mobile_core::cloud::PushEnvironment::Production
    }
}

pub const BUNDLE_ID: &str = "sh.jcode.mobile.rust";

#[cfg(target_os = "ios")]
mod imp {
    use super::{Alert, AppleAction, PushEvent, emit};
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{AnyThread, MainThreadMarker, define_class, msg_send};
    use objc2_foundation::{NSArray, NSDictionary, NSError, NSNotificationCenter, NSSet, NSString, NSUUID};
    use objc2_ui_kit::{UIApplication, UIApplicationDidBecomeActiveNotification, UIApplicationState};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotification, UNNotificationAction,
        UNNotificationActionIcon, UNNotificationActionOptions, UNNotificationCategory,
        UNNotificationCategoryOptions, UNNotificationPresentationOptions, UNNotificationRequest,
        UNNotificationResponse, UNNotificationSound, UNTextInputNotificationAction,
        UNTextInputNotificationResponse, UNUserNotificationCenter,
        UNUserNotificationCenterDelegate,
    };
    use std::cell::{Cell, RefCell};

    thread_local! {
        static BG_TASK: Cell<Option<usize>> = const { Cell::new(None) };
        static KEEP: RefCell<Vec<Retained<NSObject>>> = const { RefCell::new(Vec::new()) };
        static DELEGATE: RefCell<Option<Retained<PushDelegate>>> = const { RefCell::new(None) };
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "JcodePushDelegate"]
        struct PushDelegate;

        unsafe impl NSObjectProtocol for PushDelegate {}

        unsafe impl UNUserNotificationCenterDelegate for PushDelegate {
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: &UNUserNotificationCenter,
                notification: &UNNotification,
                completion: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
            ) {
                // Foreground: banner unless it is about the session on screen.
                let session = session_of(notification);
                let visible = super::VISIBLE.lock().unwrap().clone();
                let opts = if session.is_some() && session == visible {
                    UNNotificationPresentationOptions::empty()
                } else {
                    UNNotificationPresentationOptions::Banner
                        | UNNotificationPresentationOptions::List
                        | UNNotificationPresentationOptions::Sound
                };
                completion.call((opts,));
            }

            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive(
                &self,
                _center: &UNUserNotificationCenter,
                response: &UNNotificationResponse,
                completion: &block2::DynBlock<dyn Fn()>,
            ) {
                let session = session_of(&response.notification());
                let action = response.actionIdentifier().to_string();
                if let Some(session_id) = session {
                    if action == "REPLY" {
                        let text = response
                            .downcast_ref::<UNTextInputNotificationResponse>()
                            .map(|r| r.userText().to_string())
                            .unwrap_or_default();
                        if !text.trim().is_empty() {
                            emit(PushEvent::Reply { session_id, text });
                        }
                    } else if action == "CONTINUE" {
                        emit(PushEvent::Reply { session_id, text: "Continue".into() });
                    } else if action != "com.apple.UNNotificationDismissActionIdentifier" {
                        emit(PushEvent::Open { session_id });
                    }
                }
                completion.call(());
            }
        }
    );

    fn session_of(notification: &UNNotification) -> Option<String> {
        let info: Retained<NSDictionary> = notification.request().content().userInfo();
        let key = NSString::from_str("session_id");
        let value: Option<Retained<objc2::runtime::AnyObject>> =
            unsafe { msg_send![&*info, objectForKey: &*key] };
        let value = value?;
        let s = value.downcast::<NSString>().ok()?.to_string();
        (!s.is_empty()).then_some(s)
    }

    fn action(kind: AppleAction) -> Retained<UNNotificationAction> {
        let (id, symbol) = kind.identifier_and_symbol();
        let id = NSString::from_str(id);
        let title = NSString::from_str(kind.title());
        let icon = UNNotificationActionIcon::iconWithSystemImageName(&NSString::from_str(symbol));
        if let Some(placeholder) = kind.placeholder() {
            return UNTextInputNotificationAction::actionWithIdentifier_title_options_icon_textInputButtonTitle_textInputPlaceholder(
                &id,
                &title,
                UNNotificationActionOptions::empty(),
                Some(&icon),
                &NSString::from_str("Send"),
                &NSString::from_str(placeholder),
            )
            .into_super();
        }
        let options = if kind == AppleAction::Open {
            UNNotificationActionOptions::Foreground
        } else {
            // Continue sends the preset reply without opening the app.
            UNNotificationActionOptions::empty()
        };
        UNNotificationAction::actionWithIdentifier_title_options_icon(
            &id,
            &title,
            options,
            Some(&icon),
        )
    }

    fn category(id: &str, kinds: &[AppleAction]) -> Retained<UNNotificationCategory> {
        let list: Vec<_> = kinds.iter().copied().map(action).collect();
        let actions = NSArray::from_retained_slice(&list);
        UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
            &NSString::from_str(id),
            &actions,
            &NSArray::new(),
            UNNotificationCategoryOptions::HiddenPreviewsShowTitle,
        )
    }

    pub fn install() {
        let Some(mtm) = MainThreadMarker::new() else { return };
        if UIApplication::sharedApplication(mtm).applicationState() != UIApplicationState::Background {
            crate::ios_ext::monitor_network(true);
        }
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let delegate: Retained<PushDelegate> = unsafe { msg_send![PushDelegate::alloc(), init] };
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        DELEGATE.with(|d| *d.borrow_mut() = Some(delegate));
        center.setNotificationCategories(&NSSet::from_retained_slice(&[
            category("JCODE_TURN", AppleAction::TURN),
            category("JCODE_INPUT", AppleAction::INPUT),
        ]));

        // Foregrounding resets the badge and lets the app refresh state.
        let block = RcBlock::new(|_n: std::ptr::NonNull<objc2_foundation::NSNotification>| {
            jcode_mobile_core::timing::event("ios foreground", "");
            crate::ios_ext::monitor_network(true);
            emit(PushEvent::Foreground);
        });
        let token = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(UIApplicationDidBecomeActiveNotification),
                None,
                None,
                &block,
            )
        };
        KEEP.with(|k| k.borrow_mut().push(unsafe { Retained::cast_unchecked(token) }));

        // Observe lifecycle signals only. Never inspect notification userInfo.
        for (notification, label, stop_monitor) in [
            ("UIApplicationDidEnterBackgroundNotification", "ios background", true),
            ("UIApplicationDidReceiveMemoryWarningNotification", "ios memory warning", false),
        ] {
            let block = RcBlock::new(move |_n: std::ptr::NonNull<objc2_foundation::NSNotification>| {
                if stop_monitor { crate::ios_ext::monitor_network(false); }
                jcode_mobile_core::timing::event(label, "");
            });
            let token = unsafe {
                NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                    Some(&NSString::from_str(notification)),
                    None,
                    None,
                    &block,
                )
            };
            KEEP.with(|k| k.borrow_mut().push(unsafe { Retained::cast_unchecked(token) }));
        }

        gpui_platform::ios::register_for_remote_notifications(|event| {
            use gpui_platform::ios::RemoteNotificationEvent as E;
            match event {
                E::Token(raw) => {
                    Alert::mark_remote_live();
                    emit(PushEvent::Token(jcode_mobile_core::cloud::push_token_hex(&raw)));
                }
                E::RegistrationFailed(e) => log::warn!("push: APNs registration failed: {e}"),
                E::Received { .. } => {}
            }
        });
    }

    pub fn request_permission() {
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let done = RcBlock::new(|granted: Bool, _err: *mut NSError| {
            log::info!("notifications: permission granted={}", granted.as_bool());
        });
        center.requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert
                | UNAuthorizationOptions::Sound
                | UNAuthorizationOptions::Badge
                | UNAuthorizationOptions::ProvidesAppNotificationSettings,
            &done,
        );
    }

    pub fn clear_badge() {
        gpui_platform::ios::set_badge_count(0);
        UNUserNotificationCenter::currentNotificationCenter().removeAllDeliveredNotifications();
    }

    fn in_foreground() -> bool {
        let Some(mtm) = MainThreadMarker::new() else { return false };
        UIApplication::sharedApplication(mtm).applicationState() == UIApplicationState::Active
    }

    pub fn post(alert: &Alert) {
        if in_foreground() || Alert::remote_live() {
            return; // in-app UI shows it, or APNs delivers it
        }
        let (title, subtitle) = super::apple_header(alert);
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&title));
        if let Some(subtitle) = subtitle {
            content.setSubtitle(&NSString::from_str(&subtitle));
        }
        content.setBody(&NSString::from_str(&alert.body));
        content.setSound(Some(&UNNotificationSound::defaultSound()));
        content.setCategoryIdentifier(&NSString::from_str("JCODE_TURN"));
        if let Some(sid) = &alert.session_id {
            content.setThreadIdentifier(&NSString::from_str(sid));
            let info = NSDictionary::from_retained_objects(
                &[&*NSString::from_str("session_id")],
                &[Retained::into_super(Retained::into_super(NSString::from_str(sid)))],
            );
            let info: Retained<NSDictionary> = unsafe { Retained::cast_unchecked(info) };
            unsafe { content.setUserInfo(&info) };
        }
        let id = NSUUID::UUID().UUIDString();
        let req = UNNotificationRequest::requestWithIdentifier_content_trigger(&id, &content, None);
        UNUserNotificationCenter::currentNotificationCenter()
            .addNotificationRequest_withCompletionHandler(&req, None);
    }

    /// Ask iOS for extra runtime so an in-flight turn can finish after the
    /// user switches away. Call when work is in progress.
    pub fn keep_alive(busy: bool) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let app = UIApplication::sharedApplication(mtm);
        BG_TASK.with(|t| match (busy, t.get()) {
            (true, None) => {
                let expire = RcBlock::new(|| {
                    if let Some(mtm) = MainThreadMarker::new() {
                        BG_TASK.with(|t| {
                            if let Some(id) = t.take() {
                                UIApplication::sharedApplication(mtm).endBackgroundTask(id);
                            }
                        });
                    }
                });
                t.set(Some(app.beginBackgroundTaskWithExpirationHandler(Some(&expire))));
            }
            (false, Some(id)) => {
                t.set(None);
                app.endBackgroundTask(id);
            }
            _ => {}
        });
    }
}

#[cfg(target_os = "android")]
pub(crate) fn android_foreground() { emit(PushEvent::Foreground); }

#[cfg(target_os = "android")]
pub(crate) fn android_reply(session_id: String, text: String) {
    if !session_id.is_empty() && !text.trim().is_empty() {
        emit(PushEvent::Reply { session_id, text });
    }
}

#[cfg(target_os = "android")]
mod imp {
    pub fn install() {
        log::warn!("Android remote push is unavailable: server registration supports APNs only, not FCM");
        let _ = crate::android_services::call_bool("notificationPermission", "");
    }
    pub fn clear_badge() { let _ = crate::android_services::call_bool("clearNotifications", ""); }
    pub fn request_permission() { let _ = crate::android_services::call_bool("notificationPermission", ""); }
    // A foreground-admitted, nonrenewable lease only. No push or killed-process guarantee.
    pub fn keep_alive(busy: bool) {
        let _ = crate::android_services::call_bool("keepAlive", if busy { "true" } else { "false" });
    }
    pub fn post(alert: &super::Alert) {
        let json = serde_json::json!({"session_id": alert.session_id, "title": alert.title, "body": alert.body});
        let _ = crate::android_services::call_bool("postNotification", &json.to_string());
    }
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod imp {
    use super::Alert;
    pub fn install() {}
    pub fn request_permission() {}
    pub fn clear_badge() {}
    pub fn post(alert: &Alert) {
        log::info!("notification: {}: {}", alert.title, alert.body);
    }
    pub fn keep_alive(_busy: bool) {}
}

pub use imp::{clear_badge, keep_alive, post, request_permission};

#[cfg(test)]
mod tests {
    use super::*;
    use jcode_mobile_core::session::AlertTurn;

    #[test]
    fn apple_actions_keep_category_order_and_identifiers() {
        let registered = |actions: &[AppleAction]| {
            actions
                .iter()
                .map(|action| {
                    let (id, symbol) = action.identifier_and_symbol();
                    (id, action.title(), symbol, action.placeholder())
                })
                .collect::<Vec<_>>()
        };
        let open = ("OPEN", "Open", "arrow.up.right.square", None);
        assert_eq!(
            registered(AppleAction::TURN),
            [
                (
                    "REPLY",
                    "Reply",
                    "arrowshape.turn.up.left",
                    Some("Message jcode")
                ),
                ("CONTINUE", "Continue", "arrow.forward", None),
                open,
            ]
        );
        assert_eq!(
            registered(AppleAction::INPUT),
            [
                ("REPLY", "Answer", "text.bubble", Some("Your answer")),
                open,
            ]
        );
    }

    #[test]
    fn apple_fallback_renders_turn_metadata_without_changing_the_original_alert() {
        let mut alert = Alert {
            title: "✅ Fix login".into(),
            body: "The reply".into(),
            session_id: Some("s".into()),
            turn: Some(AlertTurn {
                elapsed_secs: Some(252),
                todos: Some((3, 4)),
                prompt: "Retry\n the login".into(),
            }),
        };
        assert_eq!(
            apple_header(&alert),
            (
                "Fix login · 4m 12s".into(),
                Some("Finished · 3/4 tasks".into())
            )
        );
        assert_eq!(alert.title, "✅ Fix login");
        assert_eq!(alert.body, "The reply");
        alert.body = "Error: signing failed".into();
        assert_eq!(
            apple_header(&alert).1.as_deref(),
            Some("Failed · 3/4 tasks")
        );
        alert.turn.as_mut().unwrap().todos = Some((2, 1));
        assert_eq!(apple_header(&alert).1.as_deref(), Some("Failed · 1/1 task"));
        alert.turn.as_mut().unwrap().todos = None;
        assert_eq!(apple_header(&alert).1.as_deref(), Some("Failed"));
        alert.body = "Handled Error: signing failed".into();
        assert_eq!(apple_header(&alert).1.as_deref(), Some("Finished"));
    }

    #[test]
    fn apple_fallback_keeps_context_for_unnamed_or_untimed_turns_but_not_wakes() {
        let mut alert = Alert {
            title: "jcode".into(),
            body: "The reply".into(),
            session_id: None,
            turn: Some(AlertTurn {
                elapsed_secs: Some(12),
                todos: Some((3, 4)),
                prompt: "Retry\n the login".into(),
            }),
        };
        for name in ["jcode", "", "✅"] {
            alert.title = name.into();
            assert_eq!(
                apple_header(&alert),
                ("jcode · 12s".into(), Some("3/4 Retry the login".into()))
            );
        }
        alert.title = "Fix login".into();
        alert.turn = Some(AlertTurn {
            elapsed_secs: None,
            todos: Some((3, 4)),
            prompt: "DM from fox: internal".into(),
        });
        assert_eq!(
            apple_header(&alert),
            ("Fix login".into(), Some("3/4".into()))
        );
        alert.turn = None;
        assert_eq!(apple_header(&alert), ("Fix login".into(), None));
    }
}
