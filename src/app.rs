//! Root view: owns the Jcode account, the live Cloud connection, and session
//! state, and switches between the sign-in, chat and settings screens.

use crate::ink_border::{InkBorder, ink_divider};
use crate::session_scene::glass;
use jcode_mobile_core::mobile_sync::SessionShortcut;
use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::{
    AnyElement, App, Context, Entity, Hsla, ScrollHandle, SharedString, Window, div, prelude::*, px,
};
use jcode_core::provider_block::ProviderBlock;
use jcode_mobile_core::{
    Account, AccountStore, Config, Connection, ConnectionOutput, ConnectionPhase, LocalIntent,
    Prefs, PrefsStore, Request, Role, SessionState, ToolStatus, TranscriptEntry, Workspace, cloud,
};

use crate::haptics::{self, Haptic};
use crate::text_input::{InputDraft, TextInput, TextInputEvent};

mod a11y;
#[cfg(any(test, all(target_os = "android", debug_assertions)))]
mod android_debug_probe;
mod attachments;
mod inline_html;
pub(crate) mod private_firefox;
mod deep_link_glue;
#[path = "push_glue.rs"]
mod push_glue;
use a11y::A11yExt as _;
#[cfg(test)]
mod account_coverage;
mod account_profile;
mod activity_status;
mod apple_sign_in;
#[cfg(test)]
mod citation_tests;
mod cloud_machine;
#[cfg(test)]
mod cloud_recovery_tests;
#[cfg(test)]
mod composer_coverage;
mod connection_feedback;
#[cfg(test)]
mod coverage_inventory;
mod default_dir;
mod git_info;
#[cfg(test)]
mod haptic_tests;
#[cfg(test)]
mod input_event_coverage;
#[cfg(test)]
mod interaction_fuzz;
mod ios_feel;
mod ios_system;
#[cfg(test)]
mod journey_fuzz;
#[cfg(test)]
mod jump_status_tests;
#[cfg(test)]
mod keyboard_bridge_coverage;
#[cfg(test)]
mod lifecycle_coverage;
#[cfg(test)]
mod local_control_coverage;
mod map_cloud;
#[cfg(test)]
mod modal_ownership_coverage;
#[cfg(test)]
mod navigation_coverage;
mod new_session_overscroll;
mod niri_layout;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod notification_demo;
#[cfg(test)]
mod offline_tests;
#[cfg(test)]
mod open_latency_tests;
mod panel_preview;
mod pinned_prompt;
#[cfg(test)]
mod pinned_prompt_tests;
#[cfg(test)]
mod performance_tests;
#[cfg(test)]
mod preview_geometry_coverage;
mod privacy;
mod provider_accounts;
mod queue_swipe;
mod recent_dirs;
#[cfg(test)]
mod scroll_tests;
mod session_map;
mod session_facts;
mod composer_context;
mod composer_environments;
mod composer_usage;
mod ring_follow;
mod wearables;
mod sidebar;
mod startup_tabs;
mod startup_cloud;
#[cfg(test)]
mod simulator_keyboard_tests;
#[cfg(test)]
mod status_coverage;
mod stream_motion;
mod stream_presentation;
mod swipe_preview;
#[cfg(test)]
mod streaming_tests;
#[cfg(test)]
mod synced_render_tests;
mod synced_sessions;
mod tab_metrics;
mod tab_motion;
mod todo_completion;
mod tool_changes;
mod transcript_layout;
#[cfg(test)]
mod transcript_notice_tests;
mod voice;
#[cfg(test)]
mod zone_swipe_tests;
use crate::theme::{FONT, Theme, with_alpha};
use gpui::Focusable as _;

/// Insets the shell reserves for the notch / home indicator. On iOS these come
/// from UIKit; the desktop preview fakes an iPhone 15-class device.
#[derive(Clone, Copy)]
pub struct SafeArea {
    pub top: f32,
    pub bottom: f32,
}

#[derive(PartialEq)]
enum Screen {
    SignIn,
    Chat,
    Settings,
}

enum SignInOutcome {
    Sent(String),
    Authenticated(Account),
}

pub struct MobileApp {
    /// Test instances never read credentials, connect, or change persistent state.
    offline: bool,
    /// Device-wide path loss, independent of a particular account or server.
    phone_offline_since: Option<std::time::SystemTime>,
    /// A loss and recovery can both happen before a pending handoff finishes.
    /// Only unsubmitted work uses this guard, never a receipt or a read.
    phone_path_epoch: u64,
    connection_advice: Option<connection_feedback::Advice>,
    /// Soft keyboard currently covers the bottom of the screen.
    keyboard_up: bool,
    screen: Screen,
    /// Active connection-open epoch. Empty history completes it without a transcript.
    open_started: Option<std::time::Instant>,
    /// The pending open resumes an existing session, so its history is coming.
    open_resumes: bool,
    /// First frame after launch not yet logged.
    first_frame_pending: bool,
    safe: SafeArea,
    /// Fixed device size for the desktop preview; None on a real phone.
    pub device: Option<(f32, f32)>,
    store: AccountStore,
    ai_sharing: Option<PrefsStore>,
    report_scope: Option<u64>,
    pending_account: Option<privacy::PendingAccount>,
    account: Option<Account>,
    account_profile_requested: bool,
    connection: Option<Connection>,
    session: SessionState,
    // Sign-in form: email, then the 6-digit code.
    email: Entity<TextInput>,
    code: Entity<TextInput>,
    login_token: Option<String>,
    /// Move focus to the code field on the next frame (after the code is mailed).
    focus_code: bool,
    signing_in: bool,
    auth_generation: u64,
    ring: ring_follow::RingFollow,
    wearables: wearables::WearablesLink,
    blur_on_render: bool,
    sign_in_error: Option<String>,
    /// Account deletion: 0 idle, 1 armed (second tap confirms), 2 in flight.
    gesture_guide_open: bool,
    delete_step: u8,
    delete_error: Option<String>,
    /// Browser (Google) sign-in in flight; set to true to cancel polling.
    browser_login: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// Animation clock for the spinning mark.
    started: std::time::Instant,
    composer: Entity<TextInput>,
    voice: voice::VoiceState,
    git_info: git_info::GitState,
    cloud_machine: cloud_machine::MachineState,
    /// Desktop preview's simulated software keyboard state.
    sim_kb: crate::sim_keyboard::SimKeyboard,
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    notification_demo: Option<Box<notification_demo::State>>,
    /// Animated bottom inset (keyboard slide), eased toward the target.
    inset_anim: Option<f32>,
    inset_last: std::time::Instant,
    /// How far the keyboard currently pushes content up (animated).
    kb_lift: f32,
    /// Model/provider picker sheet open.
    model_picker: bool,
    /// Last focused field's keyboard config, kept so it can slide away.
    kb_config: gpui::TextInputConfiguration,
    /// Id of the live tab whose state sits in `connection`/`session`/scroll.
    active_tab: u64,
    next_tab: u64,
    /// Background tabs, in tab order alongside the active one (see `tab_order`).
    parked: Vec<ParkedTab>,
    startup_cloud_seeded: bool,
    /// Tab ids in display order (includes `active_tab`).
    tab_order: Vec<u64>,
    /// Selection motion on the live header only, never on projected panels.
    tab_motion: crate::tabs::Motion,
    transcript_scroll: ScrollHandle,
    html: inline_html::Host,
    todos_expanded: bool,
    todo_scroll: ScrollHandle,
    expanded_completion: Option<u64>,
    scroll_perf_started: Option<std::time::Instant>,
    expanded_notices: std::collections::HashSet<String>,
    follow: bool,
    stream_presentation: stream_presentation::Presentation,
    stream_motion: stream_motion::StreamMotion,
    stream_identity: Option<(u64, Option<String>)>,
    #[cfg(test)]
    animate_stream_in_tests: bool,
    #[cfg(test)]
    stream_test_now: Option<std::time::Instant>,
    /// Long-press on a tab: generation of the pending hold timer.
    tab_hold: Option<u64>,
    /// Last measured chat column width, owned by this window's layout.
    content_width: f32,
    /// The hold already fired, so the release must not also count as a tap.
    hold_fired: bool,
    /// Tab whose options sheet is open.
    tab_menu: Option<u64>,
    feel: ios_feel::Feel,
    /// Session id the empty-screen recent dirs list was last requested for.
    recent_dirs_asked: Option<String>,
    /// Directory sheet opened from the composer's location label.
    dir_picker: bool,
    dir_input: Entity<TextInput>,
    /// Persisted user preferences, including the default new-session directory.
    prefs: Prefs,
    /// Settings field editing `prefs.default_dir`.
    default_dir_input: Entity<TextInput>,
    /// Logical session pager. Review rotates the input and panels together.
    swipe: crate::swipe::Swipe,
    swipe_reads: swipe_preview::Reads,
    spinner_step: usize,
    /// Armed only while a visible text spinner needs another tick.
    spinner_tick: Option<gpui::Task<()>>,
    transcript_heights: transcript_layout::Heights,
    #[cfg(test)]
    disable_transcript_windowing: bool,
    #[cfg(test)]
    disable_transcript_coalescing: bool,
    #[cfg(test)]
    rendered_transcript_rows: usize,
    /// Desktop's thinking orbs: transcript activity and connection/sign-in status.
    activity_orb: Entity<gpui_thinking_orbs::ThinkingOrb>,
    status_orb: Entity<gpui_thinking_orbs::ThinkingOrb>,
    /// One-shot notification, deep link or JCODE_MOBILE_SEND request.
    auto_send: Option<String>,
    auto_send_path: u64,
    /// Explicit send on a sleeping tab. Keep the editor intact until the same
    /// session has reattached. Edits or navigation cancel the send, not the draft.
    waking_draft: Option<(String, String, Vec<u64>)>,
    #[cfg(any(test, all(target_os = "android", debug_assertions)))]
    debug_share_probe: android_debug_probe::Probe,
    attach: attachments::State,
    /// APNs device token (hex) once iOS hands it over.
    push_token: Option<String>,
    /// Account-wide agent status from the Worker (all hosts, all sessions).
    agents_status: Option<jcode_mobile_core::agents::AgentsState>,
    /// Live Activity push tokens registered for this account.
    live_tokens: Vec<String>,
    /// Session drawer (see `sidebar.rs`): target, eased progress, clock,
    /// and the (top, bottom) safe insets it pads by.
    drawer_open: bool,
    drawer_t: f32,
    drawer_last: std::time::Instant,
    drawer_insets: (f32, f32),
    /// Drawer drag-to-close travel (negative px) and last drag event.
    drawer_drag: f32,
    drawer_drag_last: Option<std::time::Instant>,
    /// Drawer touch phases seen, and whether a finger is on the drawer now.
    drawer_phased: bool,
    drawer_finger: bool,
    drawer_tab_swipe: Option<sidebar::TabSwipe>,
    queue_swipe: Option<queue_swipe::Drag>,
    /// Pull-to-open from the left zone of the chat: rightward travel (px)
    /// and its last event. See `sidebar.rs`.
    drawer_pull: Option<f32>,
    drawer_pull_last: Option<std::time::Instant>,
    /// Window position where the current chat pan began (phased touch platforms).
    pan_origin: Option<gpui::Point<gpui::Pixels>>,
    /// Start-screen suggestions list, which scrolls inside the pull area.
    suggestions_scroll: ScrollHandle,
    suggestions_shown: bool,
    /// Drawer session search field.
    drawer_search: Entity<TextInput>,
    drawer_scroll: ScrollHandle,
    synced: synced_sessions::State,
    /// Zoomable overview of the live session windows (session_map.rs).
    map: session_map::State,
    transfer_input: Entity<TextInput>,
    /// Settings "Link existing Jcode account" panel (apple_sign_in.rs).
    apple_link: Option<Entity<apple_sign_in::AppleLinkPanel>>,
}

impl MobileApp {
    pub fn new(safe: SafeArea, window: &mut Window, cx: &mut Context<Self>) -> Self {
        inline_html::install();
        // The opt-in Android share probe must be offline before reading any
        // persisted account, not merely replace the rendered transcript.
        let offline = cfg!(test)
            || crate::android_debug_share_probe_enabled()
            || std::env::var("JCODE_MOBILE_DEMO").is_ok();
        use gpui::{Autocapitalize, TextInputAction, TextInputConfiguration, TextInputPurpose};
        let email = cx.new(|cx| {
            let mut t = TextInput::new("you@example.com", cx);
            t.config = TextInputConfiguration {
                input_action: TextInputAction::Next,
                purpose: TextInputPurpose::Email,
                ..Default::default()
            };
            t
        });
        let code = cx.new(|cx| {
            let mut t = TextInput::new("6-digit code", cx);
            t.config = TextInputConfiguration {
                input_action: TextInputAction::Go,
                purpose: TextInputPurpose::OneTimeCode,
                ..Default::default()
            };
            t
        });
        let composer = cx.new(|cx| {
            let mut t = TextInput::new("Message…", cx);
            t.bare = true;
            t.max_lines = 6;
            t.composer_menu = true;
            t.config = TextInputConfiguration {
                autocorrect: true,
                autocapitalize: Autocapitalize::Sentences,
                suggestions: true,
                input_action: TextInputAction::Send,
                purpose: TextInputPurpose::Text,
            };
            t
        });
        for input in [&email, &code] {
            cx.subscribe(input, |this, _, ev, cx| match ev {
                TextInputEvent::Submit => this.sign_in_step(cx),
                TextInputEvent::Changed | TextInputEvent::PastedImage(_) => cx.notify(),
            })
            .detach();
        }
        cx.subscribe(&composer, |this, _, ev, cx| match ev {
            TextInputEvent::Submit => this.send_draft(cx),
            TextInputEvent::Changed => {
                this.native_draft_changed(cx);
                cx.notify();
            }
            TextInputEvent::PastedImage(image) => this.paste_photo(image.clone(), cx),
        })
        .detach();
        let drawer_search = cx.new(|cx| {
            let mut t = TextInput::new("Search sessions", cx);
            t.bare = true;
            t.config = TextInputConfiguration {
                input_action: TextInputAction::Search,
                purpose: TextInputPurpose::Text,
                ..Default::default()
            };
            // Dev hook (JCODE_MOBILE_SEARCH=...): prefill the drawer search.
            if let Ok(q) = std::env::var("JCODE_MOBILE_SEARCH") {
                t.set_text(q, cx);
            }
            t
        });
        cx.subscribe(&drawer_search, |this, _, _, cx| {
            this.drawer_scroll.set_offset(Default::default());
            cx.notify();
        })
        .detach();
        let transfer_input = cx.new(|cx| TextInput::new("What should Jcode do next?", cx));
        cx.subscribe(&transfer_input, |this, _, event, cx| match event {
            TextInputEvent::Submit => this.continue_synced_in_cloud(cx),
            TextInputEvent::Changed | TextInputEvent::PastedImage(_) => cx.notify(),
        })
        .detach();
        let dir_input = cx.new(|cx| {
            let mut t = TextInput::new("/home/ec2-user/src/app", cx);
            t.bare = true;
            t.config = TextInputConfiguration {
                input_action: TextInputAction::Go,
                purpose: TextInputPurpose::Text,
                ..Default::default()
            };
            t
        });
        cx.subscribe(&dir_input, |this, input, ev, cx| match ev {
            TextInputEvent::Submit => {
                let dir = input.read(cx).text().to_string();
                this.change_dir(dir, cx)
            }
            TextInputEvent::Changed | TextInputEvent::PastedImage(_) => cx.notify(),
        })
        .detach();

        let prefs = if offline {
            Prefs::default()
        } else {
            PrefsStore::default_location().load()
        };
        let default_dir_input = cx.new(|cx| {
            let mut t = TextInput::new("Cloud home (server default)", cx);
            t.bare = true;
            t.config = TextInputConfiguration {
                input_action: TextInputAction::Done,
                purpose: TextInputPurpose::Text,
                ..Default::default()
            };
            if let Some(dir) = &prefs.default_dir {
                t.set_text(dir.clone(), cx);
            }
            t
        });
        cx.subscribe(&default_dir_input, |this, input, ev, cx| match ev {
            TextInputEvent::Submit => {
                let dir = input.read(cx).text().to_string();
                this.set_default_dir(&dir, cx);
            }
            TextInputEvent::Changed | TextInputEvent::PastedImage(_) => cx.notify(),
        })
        .detach();

        let store = AccountStore::default_location();
        // Dev convenience: JCODE_MOBILE_USE_CLI_ACCOUNT=1 reuses the jcode CLI login.
        let account = (!offline)
            .then(|| {
                store.load().or_else(|| {
                    std::env::var_os("JCODE_MOBILE_USE_CLI_ACCOUNT")
                        .and_then(|_| cloud::account_from_jcode_config())
                })
            })
            .flatten();
        let mut app = Self {
            offline,
            phone_offline_since: None,
            phone_path_epoch: 0,
            connection_advice: None,
            screen: Screen::SignIn,
            safe,
            device: None,
            store,
            ai_sharing: privacy::permission_store(offline),
            report_scope: None,
            pending_account: None,
            account: None,
            account_profile_requested: false,
            connection: None,
            session: SessionState::default(),
            email,
            code,
            login_token: None,
            focus_code: false,
            signing_in: false,
            auth_generation: 0,
            ring: Default::default(),
            wearables: Default::default(),
            blur_on_render: false,
            // Dev hook: JCODE_MOBILE_ERROR=text shows a sign-in error banner.
            sign_in_error: std::env::var("JCODE_MOBILE_ERROR").ok(),
            gesture_guide_open: false,
            delete_step: 0,
            delete_error: None,
            browser_login: None,
            started: std::time::Instant::now(),
            keyboard_up: false,
            open_started: None,
            open_resumes: false,
            first_frame_pending: true,
            sim_kb: Default::default(),
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            notification_demo: None,
            inset_anim: None,
            inset_last: std::time::Instant::now(),
            kb_lift: 0.,
            model_picker: false,
            kb_config: Default::default(),
            composer,
            voice: voice::VoiceState::default(),
            git_info: git_info::GitState::default(),
            cloud_machine: cloud_machine::MachineState::default(),
            active_tab: 0,
            next_tab: 1,
            parked: Vec::new(),
            startup_cloud_seeded: false,
            tab_order: vec![0],
            tab_motion: Default::default(),
            transcript_scroll: ScrollHandle::new(),
            html: inline_html::Host::default(),
            todos_expanded: false,
            todo_scroll: ScrollHandle::new(),
            expanded_completion: None,
            scroll_perf_started: None,
            expanded_notices: Default::default(),
            follow: true,
            stream_presentation: Default::default(),
            stream_motion: Default::default(),
            stream_identity: None,
            #[cfg(test)]
            animate_stream_in_tests: false,
            #[cfg(test)]
            stream_test_now: None,
            tab_hold: None,
            content_width: 0.,
            hold_fired: false,
            tab_menu: None,
            feel: Default::default(),
            recent_dirs_asked: None,
            dir_picker: false,
            dir_input,
            prefs,
            default_dir_input,
            swipe: Default::default(),
            swipe_reads: Default::default(),
            spinner_step: 0,
            spinner_tick: None,
            transcript_heights: Default::default(),
            #[cfg(test)]
            disable_transcript_windowing: false,
            #[cfg(test)]
            disable_transcript_coalescing: false,
            #[cfg(test)]
            rendered_transcript_rows: 0,
            activity_orb: cx.new(|_| inline_orb()),
            status_orb: cx.new(|_| inline_orb()),
            auto_send: (!offline)
                .then(|| std::env::var("JCODE_MOBILE_SEND").ok())
                .flatten(),
            auto_send_path: 0,
            waking_draft: None,
            #[cfg(any(test, all(target_os = "android", debug_assertions)))]
            debug_share_probe: Default::default(),
            attach: Default::default(),
            push_token: None,
            agents_status: None,
            live_tokens: Vec::new(),
            // Dev hook (JCODE_MOBILE_DRAWER=1): start with the session drawer open.
            drawer_open: std::env::var_os("JCODE_MOBILE_DRAWER").is_some(),
            drawer_t: 0.,
            drawer_last: std::time::Instant::now(),
            drawer_insets: (0., 0.),
            drawer_drag: 0.,
            drawer_drag_last: None,
            drawer_phased: false,
            drawer_finger: false,
            drawer_tab_swipe: None,
            queue_swipe: None,
            drawer_pull: None,
            drawer_pull_last: None,
            pan_origin: None,
            suggestions_scroll: ScrollHandle::new(),
            suggestions_shown: false,
            drawer_search,
            drawer_scroll: ScrollHandle::new(),
            synced: Default::default(),
            map: Default::default(),
            transfer_input,
            apple_link: None,
        };
        if !offline {
            app.install_push(cx);
            // Android opens a separate permission activity even for a fixed
            // denial. Let NativeActivity finish its first GPUI draw before
            // making it handle pause and focus loss for that activity.
            #[cfg(target_os = "android")]
            window.on_next_frame(|_, _| crate::notify::request_permission());
            app.install_deep_links(cx);
        }
        // Native picks and clipboard imports are local operations. The preview
        // needs their completion events too, but fixtures must not share a pump.
        if !offline || !cfg!(test) {
            app.install_media(cx);
        }
        #[cfg(all(target_os = "android", debug_assertions))]
        if let Some(path) = crate::android_debug_share_probe_path() {
            app.prepare_debug_share_fixture();
            // Same platform queue/parser/shared route as real shares. The only
            // fixture substitution is a noncredential synthetic offline account.
            app.install_deep_links(cx);
            app.start_debug_share_probe(path.to_path_buf(), cx);
        }
        // Dev hook: JCODE_MOBILE_DRAFT=text prefills the composer.
        if let Ok(draft) = std::env::var("JCODE_MOBILE_DRAFT") {
            app.composer.update(cx, |c, cx| c.set_text(draft, cx));
        }
        if account.is_none() && !offline && app.store.temporarily_unavailable() {
            // Prewarmed before first unlock (common right after an update):
            // the saved login exists but is unreadable for now. Retry.
            app.retry_locked_account(cx);
        }
        if let Some(account) = account {
            app.connect(account, cx);
            // Dev hook: JCODE_MOBILE_TABS=N opens N session tabs.
            let n: usize = std::env::var("JCODE_MOBILE_TABS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(1);
            for _ in 1..n {
                app.new_tab(cx);
            }
            // Seed the desktop fixture before rendering the first focused
            // frame. Map rendering itself never writes demo content to tabs.
            if std::env::var_os("JCODE_MOBILE_MAP").is_some() {
                for (i, id) in app.tab_order.clone().into_iter().enumerate() {
                    app.map.set_row(id, i % 3);
                    let session = if id == app.active_tab {
                        Some(&mut app.session)
                    } else {
                        app.parked.iter_mut().find(|p| p.id == id).map(|p| &mut p.session)
                    };
                    if let Some(s) = session.filter(|s| s.transcript.is_empty()) {
                        session_map::fill_demo(s, i);
                    }
                }
                app.map.set_open(true);
                app.map.progress = 1.;
            }
        }
        let _ = window;
        app
    }

    /// Desktop dev hook (JCODE_MOBILE_DEMO=todos): an offline chat showing the
    /// pinned todo list and a scrollable transcript, for screenshots.
    pub fn seed_todo_demo(&mut self, expanded: bool) {
        self.todos_expanded = expanded;
        use jcode_mobile_core::ToolCall;
        self.screen = Screen::Chat;
        self.session.phase = ConnectionPhase::Connected;
        let todo = |id: &str, input: &str| ToolCall {
            id: id.into(),
            name: "todo".into(),
            input: input.into(),
            output: String::new(),
            status: ToolStatus::Succeeded,
        };
        let mut id = 0;
        let mut push = |role, text: &str, calls: Vec<ToolCall>| {
            id += 1;
            self.session.transcript.push(TranscriptEntry {
                id,
                role,
                text: text.into(),
                reasoning: String::new(),
                tool_calls: calls,
                is_streaming: false,
                is_queued: false,
            });
        };
        push(
            Role::User,
            "Add a scrollbar and a pinned todo list to the mobile app.",
            vec![],
        );
        push(
            Role::Assistant,
            "Planning the work.",
            vec![todo(
                "t1",
                r#"{"plan":{"user_intention":"Share the pinned todo card","understands_user_intent":"clear"},"phases":[
            {"phase":1,"lanes":[{"lane":"core","items":[{"name":"Read TUI todo card renderer","status":"pending"},{"name":"Use server todo_state","status":"pending"}]}]},
            {"phase":2,"lanes":[{"lane":"ui","owner":"worker","items":[{"name":"Phase and lane sections","status":"pending"},{"name":"Blocker glyphs","status":"pending"}]},{"lane":"git","items":[{"name":"Right-edge pull tab","status":"pending"}]}]},
            {"phase":3,"lanes":[{"lane":"verify","items":[{"name":"Screenshot preview","status":"pending"},{"name":"Ship TestFlight build","status":"pending"}]}]}]}"#,
            )],
        );
        for _ in 0..6 {
            push(
                Role::Assistant,
                "Reading the TUI's pinned todo card: phase pips in the header, purple lane headers with per-lane dot strips, and blocker glyphs.",
                vec![],
            );
        }
        push(
            Role::Assistant,
            "Core done, UI in progress.",
            vec![todo(
                "t2",
                r#"{"update":[{"name":"Read TUI todo card renderer","status":"completed"},{"name":"Use server todo_state","status":"completed"},{"name":"Phase and lane sections","status":"in_progress"},{"name":"Right-edge pull tab","status":"completed"},{"name":"Blocker glyphs","blocked_by":["Phase and lane sections"]},{"name":"Ship TestFlight build","completely_blocked":{"reason":"needs App Store Connect login"}}]}"#,
            )],
        );
    }

    #[cfg(test)]
    fn new_offline(safe: SafeArea, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new(safe, window, cx)
    }

    // MARK: actions

    /// Cancel pending authentication before navigation, logout, or a new flow.
    fn invalidate_auth(&mut self) {
        self.auth_generation = self.auth_generation.wrapping_add(1);
        self.signing_in = false;
        if self.pending_account.take().is_some() {
            self.delete_step = 0;
            self.delete_error = None;
        }
        if let Some(cancel) = self.browser_login.take() {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            crate::web_auth::close();
        }
    }

    fn begin_auth(&mut self) -> u64 {
        self.invalidate_auth();
        self.signing_in = true;
        self.sign_in_error = None;
        self.auth_generation
    }

    fn complete_sign_in(
        &mut self,
        generation: u64,
        result: Result<SignInOutcome, String>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.auth_generation || !self.signing_in {
            return;
        }
        self.signing_in = false;
        match result {
            Ok(SignInOutcome::Sent(token)) => {
                haptics::play(Haptic::Success);
                self.login_token = Some(token);
                self.focus_code = true;
            }
            Ok(SignInOutcome::Authenticated(account)) => {
                if !self.offline {
                    if let Err(e) = self.store.save(&account) {
                        self.sign_in_error = Some(format!("Could not save sign-in: {e}"));
                    }
                }
                self.login_token = None;
                self.code.update(cx, |input, cx| input.set_text("", cx));
                self.adopt_account(account, cx);
            }
            Err(error) if error.is_empty() => {}
            Err(error) => {
                haptics::play(Haptic::Error);
                self.sign_in_error = Some(error);
            }
        }
        cx.notify();
    }

    /// Email step mails a code; code step exchanges it for an account key.
    fn sign_in_step(&mut self, cx: &mut Context<Self>) {
        if self.offline || self.phone_offline() || self.pending_account.is_some() {
            return;
        }
        if self.signing_in {
            return;
        }
        let email = self.email.read(cx).text().trim().to_string();
        let code = self.code.read(cx).text().trim().to_string();
        let token = self.login_token.clone();
        if token.is_none() && !email.contains('@') {
            return;
        }
        if token.is_some() && code.len() < 6 {
            return;
        }
        haptics::play(Haptic::Light);
        let generation = self.begin_auth();
        cx.notify();
        let task = cx.background_spawn(async move {
            match token {
                None => cloud::start_login(&email).map(SignInOutcome::Sent),
                Some(t) => cloud::verify_login(&t, &code).map(SignInOutcome::Authenticated),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| this.complete_sign_in(generation, result, cx))
                .ok();
        })
        .detach();
    }

    fn browser_request_current(
        &self,
        cancel: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> bool {
        !cancel.load(std::sync::atomic::Ordering::Relaxed)
            && self
                .browser_login
                .as_ref()
                .is_some_and(|active| std::sync::Arc::ptr_eq(active, cancel))
    }

    fn complete_browser_sign_in(
        &mut self,
        cancel: &std::sync::Arc<std::sync::atomic::AtomicBool>,
        result: Result<Account, String>,
        cx: &mut Context<Self>,
    ) {
        if !self.browser_request_current(cancel) {
            return;
        }
        self.browser_login = None;
        crate::web_auth::close();
        match result {
            Ok(account) => {
                if !self.offline {
                    if let Err(error) = self.store.save(&account) {
                        self.sign_in_error = Some(format!("Could not save sign-in: {error}"));
                    }
                }
                self.adopt_account(account, cx);
            }
            Err(error) if error.is_empty() => {}
            Err(error) => {
                haptics::play(Haptic::Error);
                self.sign_in_error = Some(error);
            }
        }
        cx.notify();
    }

    /// "Continue with Google": shows Google's account chooser in the in-app
    /// sign-in sheet (system browser where there is none) and polls the device
    /// flow until it is approved, then dismisses the sheet.
    fn google_sign_in(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = self.browser_login.take() {
            c.store(true, std::sync::atomic::Ordering::Relaxed);
            crate::web_auth::close();
            haptics::play(Haptic::Light);
            cx.notify();
            return;
        }
        if self.offline || self.phone_offline() || self.signing_in || self.pending_account.is_some() {
            return;
        }
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.browser_login = Some(cancel.clone());
        haptics::play(Haptic::Light);
        self.sign_in_error = None;
        cx.notify();
        let start = cx.background_spawn(async move { cloud::start_browser_login() });
        cx.spawn(async move |this, cx| {
            let start = match start.await {
                Ok(s) => s,
                Err(e) => {
                    this.update(cx, |this, cx| {
                        this.complete_browser_sign_in(&cancel, Err(e), cx)
                    })
                    .ok();
                    return;
                }
            };
            let url = cloud::google_login_url(&start);
            let dismissed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let opened = this
                .update(cx, |this, cx| {
                    if !this.browser_request_current(&cancel) {
                        return false;
                    }
                    if !crate::web_auth::open(&url, dismissed.clone()) {
                        cx.open_url(&url);
                    }
                    true
                })
                .unwrap_or(false);
            if !opened {
                return;
            }
            let flag = cancel.clone();
            let result = cx
                .background_spawn(async move {
                    cloud::finish_browser_login(
                        &start,
                        || flag.load(std::sync::atomic::Ordering::Relaxed),
                        || dismissed.load(std::sync::atomic::Ordering::Relaxed),
                    )
                })
                .await;
            this.update(cx, |this, cx| {
                this.complete_browser_sign_in(&cancel, result, cx)
            })
            .ok();
        })
        .detach();
    }

    fn retry_locked_account(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let done = this
                    .update(cx, |this, cx| {
                        if this.account.is_some()
                            || this.pending_account.is_some()
                            || this.signing_in
                        {
                            return true;
                        }
                        if let Some(account) = this.store.load() {
                            this.connect(account, cx);
                            cx.notify();
                            return true;
                        }
                        !this.store.temporarily_unavailable()
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    fn connect(&mut self, account: Account, cx: &mut Context<Self>) {
        if self.offline {
            return;
        }
        self.adopt_account(account, cx);
    }

    /// Apply a completed authentication result, with effects guarded at their boundary.
    fn adopt_account(&mut self, account: Account, cx: &mut Context<Self>) {
        self.invalidate_auth();
        self.select_reports(None);
        if self.account.is_some() {
            // A completed login can replace an account without going through
            // sign-out. Never clear the newly persisted credentials here.
            self.unregister_push(cx);
            if !self.offline {
                ios_system::forget_index();
                jcode_mobile_core::transcript_cache::clear_session_list();
            }
            self.discard_account_workspace(cx);
        }
        self.focus_code = false;
        self.blur_on_render = true;
        self.login_token = None;
        self.code.update(cx, |input, cx| input.set_text("", cx));
        haptics::play(Haptic::Success);
        self.git_info = git_info::GitState::default();
        self.cloud_machine = cloud_machine::MachineState::default();
        if let Some(c) = self.connection.take() {
            c.stop();
        }
        self.session = SessionState::default();
        // A successful login is not permission to share content. Until the user
        // chooses, notification replies and deep links see a signed-out app.
        if self
            .ai_sharing
            .as_ref()
            .is_some_and(|store| !store.allows_ai_sharing(&account))
        {
            self.account = None;
            self.pending_account = Some(privacy::PendingAccount::new(account));
            self.screen = Screen::SignIn;
            cx.notify();
            return;
        }
        self.activate_account(account, cx);
    }

    fn activate_account(&mut self, account: Account, cx: &mut Context<Self>) {
        self.select_reports(self.ai_sharing.as_ref().and_then(|s| s.report_scope(&account)));
        if !self.offline
            && let Some(jcode_mobile_core::jcode_sdk::ApiEvent::Sessions { sessions }) =
                jcode_mobile_core::transcript_cache::load_session_list()
        {
            self.session.session_list = sessions;
        }
        self.account = Some(account);
        self.account_profile_requested = false;
        self.synced = Default::default();
        self.transfer_input
            .update(cx, |input, cx| input.set_text("", cx));
        self.register_push(cx);
        self.ensure_account_profile(cx);
        self.begin_startup_local(cx);
        self.sync_ring(false, cx);
        self.sync_wearables(cx);
        #[cfg(target_os = "ios")]
        if !self.offline {
            cx.background_spawn(async { crate::voice_capture::warm_session() }).detach();
        }
        self.screen = Screen::Chat;
        cx.notify();
    }

    /// Open a connection for the active tab, resuming `session_id` if given.
    fn start_connection(&mut self, resume: Option<String>, cx: &mut Context<Self>) {
        self.start_connection_in(resume, None, cx);
    }

    fn execution_session(&self) -> bool {
        self.directory_workspace() == Workspace::Execution
    }

    fn directory_workspace(&self) -> Workspace {
        if self.is_local_chat() { return Workspace::Discover; }
        self.session.cloud_workspace()
    }

    fn open_original_machine(&mut self, cx: &mut Context<Self>) {
        if self.account.is_none() { return; }
        let original = |s: &SessionState| !self.session_is_local_chat(s)
            && s.cloud_workspace() == Workspace::Persistent;
        if !original(&self.session) {
            if let Some(id) = self.parked.iter().find(|p| original(&p.session)).map(|p| p.id) {
                self.focus_tab(id, cx);
            } else {
                self.new_cloud_tab(Workspace::Persistent, cx);
            }
        }
        self.screen = Screen::Chat;
        cx.notify();
    }

    /// A cached VM catalog can be much larger than a new execution home. Its
    /// size is never a reason to show VM directories on an execution tab.
    fn cloud_catalog<'a>(&'a self, session: &'a SessionState) -> &'a [jcode_mobile_core::jcode_sdk::SessionInfo] {
        let workspace = session.cloud_workspace();
        let unbound = workspace == Workspace::Discover || self.session_is_local_chat(session);
        std::iter::once(&session.session_list).chain(std::iter::once(&self.session.session_list))
            .chain(self.parked.iter().map(|p| &p.session.session_list))
            .filter(|list| {
                let Some(first) = list.first() else { return false };
                let owner = Workspace::for_session(&first.session_id);
                (unbound || owner == workspace) && list.iter().all(|s| Workspace::for_session(&s.session_id) == owner)
            })
            .max_by_key(|list| list.len()).map(Vec::as_slice).unwrap_or_default()
    }

    fn start_connection_in(
        &mut self,
        resume: Option<String>,
        working_dir: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.start_connection_target(resume, working_dir, None, cx);
    }

    fn start_connection_target(
        &mut self,
        resume: Option<String>,
        working_dir: Option<String>,
        fork_from: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.open_cloud_connection(resume, working_dir, fork_from, false, Workspace::Discover, cx);
    }

    fn open_cloud_connection(
        &mut self,
        resume: Option<String>,
        working_dir: Option<String>,
        fork_from: Option<String>,
        startup: bool,
        workspace: Workspace,
        cx: &mut Context<Self>,
    ) {
        if self.is_local_chat() {
            return;
        }
        self.claim_cloud_tab();
        self.waking_draft = None;
        let workspace = fork_from.as_deref().or(resume.as_deref())
            .map(Workspace::for_session).unwrap_or(workspace);
        self.session.requested_workspace = workspace;
        // Do this before resolving the saved default: + still shows the home
        // suggestions, but picking a folder commits this editor to a chat.
        if !startup && resume.is_none() && fork_from.is_none() && working_dir.is_some() {
            self.session.selected_repo = session_facts::repo(working_dir.as_deref());
        }
        // Reserve the requested identity before asynchronous discovery or a
        // second navigation can open a duplicate of the in-flight resume.
        if self.session.session_id.is_none() && resume.is_some() {
            self.session.session_id.clone_from(&resume);
            self.remember_active_tab();
        }
        // Discovery can complete while the user is already dictating into
        // this very tab. A startup fallback is not a manual target change.
        if !startup {
            self.cancel_voice(cx);
        }
        if self.offline {
            return;
        }
        self.ensure_account_profile(cx);
        let Some(account) = self.account.clone() else {
            return;
        };
        let explicit = working_dir.is_some();
        let working_dir =
            self.new_session_dir(resume.as_deref(), working_dir, fork_from.as_deref());
        if !startup && explicit && self.session.working_dir.is_none() {
            // Show the location label before the server confirms it.
            self.session.working_dir = working_dir.clone();
        }
        let mut config = Config::cloud(account);
        #[cfg(any(target_os = "ios", target_os = "android"))]
        { config.direct_video_sheet = Some(crate::media::video_sheet); }
        config.workspace = workspace;
        if !startup && resume.is_none() && fork_from.is_none() && workspace != Workspace::Persistent {
            config.prepared = self.synced.next_cloud.take();
        }
        if !explicit && working_dir.is_some() {
            config.directory_workspace = Some(if self.prefs.default_dir_execution {
                Workspace::Execution
            } else { Workspace::Persistent });
        }
        config.restore_recent_on_startup = startup;
        if startup {
            config.startup_tabs = self.synced.layout.history.clone();
        }
        config.working_dir = working_dir;
        config.fork_from = fork_from;
        config.max_reconnect_attempts = Some(6);
        let resumes = resume.is_some();
        let (tx, rx) = unbounded();
        let conn = Connection::start(config, resume, move |o| {
            let _ = tx.unbounded_send(o);
        });
        self.connection = Some(conn);
        // Do not flash the default Disconnected state before the pump runs.
        self.session.apply(ConnectionOutput::Phase(ConnectionPhase::Connecting));
        self.open_started = Some(std::time::Instant::now());
        self.open_resumes = resumes;
        self.stream_motion.reset();
        self.follow = true;
        self.pump(self.active_tab, rx, cx);
    }

    /// Empty history is a completed open, not a wait for a future first message.
    /// Retries and terminal failures also cannot retain an initial-open epoch.
    fn retire_open_latency_for(&mut self, output: &ConnectionOutput) {
        let retire = match output {
            ConnectionOutput::HistoryUnavailable => true,
            ConnectionOutput::Event(jcode_mobile_core::ApiEvent::History { messages, .. }) => {
                messages.is_empty()
            }
            ConnectionOutput::Phase(
                ConnectionPhase::Failed { .. }
                | ConnectionPhase::Disconnected
                | ConnectionPhase::Reconnecting { .. },
            ) => true,
            _ => false,
        };
        if retire {
            self.open_started = None;
        }
    }

    fn take_transcript_open_latency(&mut self) -> Option<Duration> {
        if self.screen != Screen::Chat {
            self.open_started = None;
            return None;
        }
        if self.session.transcript.is_empty() {
            return None;
        }
        self.open_started.take().map(|opened| opened.elapsed())
    }

    fn can_review_cloud_account(&self) -> bool {
        !self.is_local_chat()
            && self.session.phase == ConnectionPhase::Connected
            && self.session.routes.iter().any(|r| r.available)
            && self.session.error_banner.as_deref().is_some_and(|error| {
                error.contains("selected serverless account is not in the uploaded vault")
                    || error == jcode_mobile_core::LOGIN_REFRESH_FAILED
            })
    }

    fn dismiss_chat_error(&mut self, empty: bool, window: &mut Window, cx: &mut Context<Self>) {
        let blocked = self.session.error_banner.as_deref().and_then(ProviderBlock::from_detail).is_some();
        let review = self.can_review_cloud_account();
        self.session.apply_intent(LocalIntent::DismissError);
        if review {
            // A missing explicit pin is not permission to switch accounts,
            // resend the prompt, or replace the current connection.
            window.blur(cx);
            self.model_picker = true;
        } else if !blocked && (empty || matches!(self.session.phase, ConnectionPhase::Failed { .. })) {
            self.reconnect(cx);
        }
        cx.notify();
    }

    fn reconnect(&mut self, cx: &mut Context<Self>) {
        // Keep the existing pump, drafts and in-flight work during path loss.
        if self.phone_offline() {
            return;
        }
        // A manual refresh must not replace the pump that owns the receipt.
        if self.session.recall_in_flight() {
            self.toast("Taking a message back. Refresh in a moment.");
            cx.notify();
            return;
        }
        if self.is_local_chat() {
            self.reconnect_local_chat(cx);
            return;
        }
        if let Some(c) = self.connection.take() {
            c.stop();
        }
        let resume = self.session.session_id.clone();
        let workspace = self.directory_workspace();
        let directory = if resume.is_none() { self.session.working_dir.clone() } else { None };
        let restore = resume.is_none() && directory.is_none() && !self.session.requested_home
            && workspace == Workspace::Persistent;
        self.open_cloud_connection(resume, directory, None, restore, workspace, cx);
        cx.notify();
    }

    // MARK: tabs

    /// + opens a fresh editor, not a startup restore or a command to the laptop.
    fn new_tab(&mut self, cx: &mut Context<Self>) {
        let workspace = self.directory_workspace();
        if self.insert_workspace_tab_after(self.active_tab, cx) {
            self.open_cloud_connection(None, None, None, false, workspace, cx);
            cx.notify();
        }
    }

    fn new_cloud_tab(&mut self, workspace: Workspace, cx: &mut Context<Self>) {
        if !self.insert_empty_tab_after(self.active_tab, cx) {
            return;
        }
        self.open_cloud_connection(None, None, None, workspace == Workspace::Persistent, workspace, cx);
        cx.notify();
    }

    /// Insert beside the source without waking a parked session just to use
    /// its location. `park_active` preserves that tab's draft and attachments.
    fn insert_empty_tab_after(&mut self, source: u64, cx: &mut Context<Self>) -> bool {
        if self.account.is_none() {
            return false;
        }
        let Some(at) = self.tab_order.iter().position(|&tab| tab == source) else {
            return false;
        };
        haptics::play(Haptic::Light);
        let id = self.next_tab;
        self.next_tab += 1;
        self.tab_order.insert(at + 1, id);
        self.map.set_row(id, self.map.row(source));
        self.park_active(cx);
        self.active_tab = id;
        self.follow = true;
        true
    }

    fn park_active(&mut self, cx: &mut Context<Self>) {
        self.queue_swipe = None;
        self.suggestions_scroll = ScrollHandle::new();
        self.synced.folder_pages = 0;
        self.waking_draft = None;
        let lazy_startup = self.park_pending_cloud();
        self.open_started = None;
        self.scroll_perf_started = None;
        self.cancel_voice(cx);
        self.close_camera();
        self.attach.viewer = None;
        let draft = self.composer.read(cx).save_draft();
        let preview_composer = cx.new(|cx| {
            let mut input = TextInput::new("Message…", cx);
            input.bare = true;
            input.max_lines = 6;
            input.read_only = true;
            input.restore_draft(draft.clone(), cx);
            input
        });
        self.parked.push(ParkedTab {
            lazy_startup,
            id: self.active_tab,
            connection: self.connection.take(),
            session: std::mem::take(&mut self.session),
            scroll: std::mem::replace(&mut self.transcript_scroll, ScrollHandle::new()),
            todos_expanded: std::mem::take(&mut self.todos_expanded),
            todo_scroll: std::mem::replace(&mut self.todo_scroll, ScrollHandle::new()),
            expanded_notices: std::mem::take(&mut self.expanded_notices),
            follow: self.follow,
            draft,
            preview_composer,
            preview_activity_orb: cx.new(|_| inline_orb()),
            preview_status_orb: cx.new(|_| inline_orb()),
            auto_send: self.auto_send.take(),
            auto_send_path: self.auto_send_path,
            attachments: std::mem::take(&mut self.attach.pending),
        });
        self.attach.menu = false;
        self.composer.update(cx, |input, cx| {
            input.restore_draft(InputDraft::default(), cx)
        });
    }

    fn focus_tab(&mut self, id: u64, cx: &mut Context<Self>) {
        if id == self.active_tab {
            self.reveal_review_tab(cx);
            self.keep_current_tab();
            self.remember_active_tab();
            return;
        }
        let Some(i) = self.parked.iter().position(|p| p.id == id) else {
            return;
        };
        self.park_active(cx);
        let p = self.parked.swap_remove(i);
        self.activate_parked(p, cx);
        self.reveal_review_tab(cx);
        self.remember_active_tab();
        self.share_focused_tab();
        crate::haptics::play(crate::haptics::Haptic::Selection);
        cx.notify();
    }

    fn activate_parked(&mut self, p: ParkedTab, cx: &mut Context<Self>) {
        self.queue_swipe = None;
        self.waking_draft = None;
        let lazy = p.lazy_startup;
        self.active_tab = p.id;
        self.connection = p.connection;
        self.session = p.session;
        self.transcript_scroll = p.scroll;
        self.todos_expanded = p.todos_expanded;
        self.todo_scroll = p.todo_scroll;
        self.expanded_notices = p.expanded_notices;
        self.follow = p.follow;
        self.auto_send = p.auto_send;
        self.auto_send_path = p.auto_send_path;
        self.attach.pending = p.attachments;
        self.composer
            .update(cx, |input, cx| input.restore_draft(p.draft, cx));
        if self.is_local_chat() {
            self.stream_motion.reset();
            self.activate_startup_local(cx);
        } else if lazy {
            self.stream_motion.reset();
            if let Some(sid) = self.session.session_id.clone() {
                self.start_connection(Some(sid), cx);
            } else {
                // The deferred Cloud tab restores the normal live catalog on
                // first selection, not while the phone is using a computer.
                self.session.session_title = None;
                self.session.phase = ConnectionPhase::Connecting;
                self.open_cloud_connection(None, None, None, true, Workspace::Discover, cx);
            }
        } else if self.auto_send.is_some() {
            // A connection or media batch can finish while parked. There may
            // be no further event to flush the prompt after focus returns.
            self.flush_pending_send(cx);
        }
        self.restore_recalled_prompt(cx);
    }

    fn close_tab(&mut self, id: u64, cx: &mut Context<Self>) {
        self.remove_tab(id, true, cx);
    }

    fn remove_tab(&mut self, id: u64, manual: bool, cx: &mut Context<Self>) {
        if self.tab_order.len() <= 1 {
            return;
        }
        let Some(pos) = self.tab_order.iter().position(|t| *t == id) else {
            return;
        };
        if manual {
            self.keep_current_tab();
            haptics::play(Haptic::Rigid);
        }
        let sibling = if id == self.active_tab {
            let (prev, next) = self.tab_neighbors();
            next.or(prev)
        } else {
            None
        };
        self.forget_tab_focus(id, manual);
        self.tab_order.remove(pos);
        self.cancel_media_for_tab(id);
        self.forget_local_chat(id, cx);
        if id == self.active_tab {
            self.open_started = None;
            self.cancel_voice(cx);
            if let Some(c) = self.connection.take() {
                c.stop();
            }
            let next = sibling.unwrap_or_else(|| self.tab_order[pos.min(self.tab_order.len() - 1)]);
            let i = self.parked.iter().position(|p| p.id == next).unwrap();
            let p = self.parked.swap_remove(i);
            self.attach.menu = false;
            self.activate_parked(p, cx);
            self.remember_active_tab();
        } else if let Some(i) = self.parked.iter().position(|p| p.id == id) {
            if let Some(c) = self.parked.swap_remove(i).connection {
                c.stop();
            }
        }
        self.sync_turn_keepalive();
        cx.notify();
    }

    fn render_tab_menu(&self, id: u64, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let s = self.tab_session(id);
        let title = s
            .and_then(|s| s.session_title.clone())
            .unwrap_or_else(|| "New session".into());
        let session_id = s.and_then(|s| s.session_id.clone());
        let many = self.tab_order.len() > 1;
        let local = s.is_some_and(|s| self.session_is_local_chat(s));
        let row = |key: &'static str, text: &str, color: Hsla, enabled: bool| {
            div()
                .id(key)
                .debug_selector(move || key.into())
                .when(enabled, |d| d.a11y_button(text.to_owned()))
                .flex_none()
                .min_h(px(44.))
                .px(px(12.))
                .py(px(12.))
                .rounded(px(10.))
                .when(enabled, |d| d.cursor_pointer().hover(|d| d.bg(t.surface)))
                .child(label(text.to_owned(), if enabled { color } else { t.text_muted }, 14.))
        };
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.tab_menu = None;
            cx.notify();
        };
        let mut list = div().id(("tm-actions", id)).min_h_0().overflow_y_scroll()
            .flex().flex_col().px(px(8.)).pt(px(6.));
        if id != self.active_tab {
            list = list.child(
                row("tm-open", "Switch to tab", t.text, true).on_click(cx.listener(
                    move |this, _, _, cx| {
                        close(this, cx);
                        this.focus_tab(id, cx)
                    },
                )),
            );
        }
        list = list.child(row("tm-map", "Show map", t.text, true).on_click(
            cx.listener(move |this, _, window, cx| {
                if this.tab_menu == Some(id) {
                    close(this, cx);
                    window.blur(cx);
                    window.dismiss_virtual_keyboard();
                    this.show_session_map(cx);
                }
            }),
        ));
        if let Some(sid) = session_id {
            list = list.child(row("tm-copy", "Copy session ID", t.text, true).on_click(
                cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(sid.clone()));
                    haptics::play(Haptic::Success);
                    close(this, cx)
                }),
            ));
        }
        if !local {
            list = list.child(row("tm-rename", "Rename", t.text, true).on_click(
                cx.listener(move |this, _, _, cx| this.feel_rename_tab(id, cx)),
            ));
        }
        for (key, action) in [
            ("tm-fork", SessionShortcut::Fork),
            ("tm-new-repo", SessionShortcut::Repo),
            ("tm-new-home", SessionShortcut::Home),
        ] {
            let shortcut = self.tab_shortcut(id, action);
            let enabled = shortcut.available();
            list = list.child(row(key, &shortcut.label(false), t.text, enabled).when(enabled, |d| {
                d.on_click(cx.listener(move |this, _, window, cx| {
                    if this.tab_menu == Some(id) {
                        close(this, cx);
                        this.run_shortcut(&shortcut, window, cx);
                    }
                }))
            }));
        }
        list = list
            .child(
                row("tm-others", "Close other tabs", t.text, many).when(many, |d| {
                    d.on_click(cx.listener(move |this, _, _, cx| {
                        close(this, cx);
                        this.focus_tab(id, cx);
                        for other in this.tab_order.clone() {
                            if other != id {
                                this.close_tab(other, cx);
                            }
                        }
                    }))
                }),
            )
            .child(row("tm-close", "Close tab", t.error, many).when(many, |d| {
                d.on_click(cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    this.close_tab(id, cx)
                }))
            }));
        div()
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .bg(gpui::black().opacity(0.5))
            .child(
                div()
                    .id("tm-dismiss")
                    .debug_selector(|| "tm-dismiss".into())
                    .flex_1()
                    .min_h(px(24.))
                    .on_click(cx.listener(move |this, _, _, cx| close(this, cx))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .bg(t.background)
                    .rounded_t(px(18.))
                    .ink_top(t.text_muted)
                    .pt(px(8.))
                    .pb(px(16.))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .justify_center()
                            .child(div().w(px(36.)).h(px(5.)).rounded_full().bg(t.text_muted)),
                    )
                    .child(
                        label(title, t.text_strong, 16.)
                            .px(px(20.))
                            .pt(px(8.))
                            .truncate(),
                    )
                    .child(list),
            )
            .into_any_element()
    }

    fn tab_session(&self, id: u64) -> Option<&SessionState> {
        if id == self.active_tab {
            Some(&self.session)
        } else {
            self.parked.iter().find(|p| p.id == id).map(|p| &p.session)
        }
    }

    fn pump(
        &mut self,
        tab: u64,
        mut rx: UnboundedReceiver<ConnectionOutput>,
        cx: &mut Context<Self>,
    ) {
        // A retry or directory change can reuse the same tab and account
        // while the old socket still has Attach/Disconnected events queued.
        // The epoch moves with the session when the tab is parked.
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_EPOCH: AtomicU64 = AtomicU64::new(1);
        let epoch = NEXT_EPOCH.fetch_add(1, Ordering::Relaxed);
        self.session.connection_epoch = epoch;
        let auth_generation = self.auth_generation;
        let opened = std::time::Instant::now();
        let mut history_logged = false;
        cx.spawn(async move |this, cx| {
            while let Some(first) = rx.next().await {
                // Coalesce bursts of streaming deltas into one frame.
                let mut batch = vec![first];
                while let Ok(o) = rx.try_recv() {
                    batch.push(o);
                }
                let has_history = !history_logged
                    && batch.iter().any(|o| {
                        matches!(
                            o,
                            ConnectionOutput::Event(jcode_mobile_core::ApiEvent::History { .. })
                        )
                    });
                let apply_start = std::time::Instant::now();
                let applied = this
                    .update(cx, |this, cx| {
                        // Stopped sockets can still have queued events. Tab ids
                        // survive logout, so a tab match alone is not ownership.
                        if this.auth_generation != auth_generation
                            || this.tab_session(tab).is_none_or(|s| s.connection_epoch != epoch)
                        {
                            return false;
                        }
                        this.note_review_cloud_activity(&batch);
                        // Apply the whole batch first: Attached can arrive with the
                        // catalog, and the foreground session must not seed itself.
                        let catalog = if this.startup_cloud_seeded {
                            None
                        } else {
                            batch.iter().rev().find_map(ConnectionOutput::live_sessions).map(<[_]>::to_vec)
                        };
                        if tab != this.active_tab {
                            if let Some(p) = this.parked.iter_mut().find(|p| p.id == tab) {
                                for o in batch {
                                    p.session.apply(o);
                                }
                                if std::mem::take(&mut p.session.account_usage_wanted)
                                    && let Some(connection) = &p.connection
                                {
                                    connection.send(|id| Request::AccountUsage { id });
                                }
                                for a in p.session.alerts.drain(..) {
                                    crate::notify::post(&a);
                                }
                                if let Some(sessions) = catalog {
                                    this.seed_startup_cloud(&sessions, cx);
                                }
                            }
                            this.sync_live_activity();
                            cx.notify();
                            return false;
                        }
                        let was = this.session.is_processing;
                        let newly_attached = batch.iter().any(|output| matches!(output,
                            ConnectionOutput::Event(jcode_mobile_core::ApiEvent::Attached { session })
                                if this.session.session_id.as_ref() != Some(&session.session_id)));
                        for o in batch {
                            let history = matches!(&o, ConnectionOutput::Event(jcode_mobile_core::ApiEvent::History { .. }));
                            this.retire_open_latency_for(&o);
                            this.session.apply(o);
                            // A valid snapshot containing only hidden metadata
                            // completes an open just like an empty snapshot.
                            if history && this.session.transcript.is_empty() {
                                this.open_started = None;
                            }
                        }
                        if newly_attached {
                            this.remember_active_tab();
                            if this.execution_session() {
                                this.prepare_next_cloud();
                            }
                        }
                        if let Some(sessions) = catalog {
                            this.seed_startup_cloud(&sessions, cx);
                        }
                        ios_feel::turn_haptic(was, &this.session);
                        if std::mem::take(&mut this.session.account_usage_wanted) {
                            this.send(|id| Request::AccountUsage { id });
                        }
                        for a in this.session.alerts.drain(..) {
                            crate::notify::post(&a);
                        }
                        #[cfg(not(target_os = "android"))]
                        {
                            let busy = this.session.is_processing
                                || this.parked.iter().any(|p| !p.lazy_startup && p.session.is_processing);
                            crate::notify::keep_alive(busy);
                        }
                        this.sync_live_activity();
                        this.flush_pending_send(cx);
                        this.restore_recalled_prompt(cx);
                        // Presentation releases visible blocks in render_chat; raw data is already current.
                        cx.notify();
                        true
                    })
                    .ok();
                if has_history {
                    history_logged = true;
                    if applied == Some(true) {
                        // Only active, auth-owned history application is UI latency.
                        jcode_mobile_core::timing::stage("ui_history_apply", apply_start.elapsed());
                        jcode_mobile_core::timing::stage("ui_open_to_history", opened.elapsed());
                    }
                }
                if applied.is_none() {
                    break;
                }
            }
        })
        .detach();
    }

    fn send(&mut self, build: impl FnOnce(u64) -> Request) {
        if self.offline {
            return;
        }
        if let Some(c) = &self.connection {
            c.send(|id| {
                let request = build(id);
                if matches!(request, Request::SoftInterrupt { .. } | Request::SoftInterruptWithImages { .. }) {
                    self.session.bind_queued_interrupt(id);
                }
                request
            });
        }
    }

    fn queue_external_prompt(&mut self, prompt: Option<String>) {
        self.auto_send = prompt;
        self.auto_send_path = self.phone_path_epoch;
    }

    /// External prompts belong to their tab and must not overwrite work typed
    /// while that tab was connecting. Preserve selection and scroll as well.
    fn flush_pending_send(&mut self, cx: &mut Context<Self>) {
        // Cloud wakeups and notification auto-send never own local editors.
        if self.is_local_chat() { return; }
        if matches!(self.session.phase, ConnectionPhase::Failed { .. } | ConnectionPhase::Disconnected) {
            self.waking_draft = None;
        }
        if self.phone_offline() || self.session.phase != ConnectionPhase::Connected
            || self.session.session_id.is_none() || self.attaching_media()
        {
            return;
        }
        if let Some((sid, text, media)) = self.waking_draft.take()
            && self.session.session_id.as_ref() == Some(&sid)
            && self.composer.read(cx).text() == text
            && self.attach.pending.iter().map(|i| i.id).eq(media)
        {
            self.send_draft(cx);
        }
        // The editor and its media can belong to a still-transcribing voice
        // message. Even temporarily borrowing it would cancel that message.
        if let Some(text) = self.auto_send.take() && !text.trim().is_empty() {
            if self.auto_send_path == self.phone_path_epoch {
                self.submit_ready_cloud(text.trim().to_owned(), Vec::new(), cx);
            } else if let Some(id) = self.session.session_id.clone() {
                // A fresh tab might not have had an ID yet at path loss.
                self.session.save_unsent_prompt(id, text);
                self.restore_recalled_prompt(cx);
            }
        }
    }

    fn send_draft(&mut self, cx: &mut Context<Self>) {
        // Keyboard submit must respect the same guard as the touch control.
        if self.phone_offline() || self.attaching_media() || self.voice.starting || self.voice.recording.is_some()
            || self.voice.busy || self.voice.sending()
        {
            return;
        }
        if self.is_local_chat() {
            self.send_local_draft(cx);
            return;
        }
        let text = self.composer.read(cx).text().trim().to_string();
        if self.session.phase == ConnectionPhase::Sleeping
            && let Some(sid) = self.session.session_id.clone()
            && let Some(connection) = &self.connection
        {
            if !text.is_empty() || !self.attach.pending.is_empty() {
                self.waking_draft = Some((sid, self.composer.read(cx).text().to_owned(),
                    self.attach.pending.iter().map(|image| image.id).collect()));
            }
            connection.resume();
            self.session.phase = ConnectionPhase::Connecting;
            cx.notify();
            return;
        }
        if (text.is_empty() && self.attach.pending.is_empty())
            || self.session.phase != ConnectionPhase::Connected
            || self.session.session_id.is_none()
        {
            return;
        }
        self.cancel_voice(cx);
        let images = std::mem::take(&mut self.attach.pending);
        self.attach.menu = false;
        self.composer.update(cx, |t, cx| t.set_text("", cx));
        self.submit_ready_cloud(text, images, cx);
    }

    fn submit_ready_cloud(
        &mut self, text: String, images: Vec<jcode_mobile_core::SessionImage>, cx: &mut Context<Self>,
    ) {
        static ASKED: std::sync::Once = std::sync::Once::new();
        if !self.offline {
            ASKED.call_once(crate::notify::request_permission);
        }
        self.send_prompt(text, images);
        self.feel_sent();
        self.stream_motion.reset();
        self.follow = true;
        // A new outgoing prompt explicitly resumes native tail following.
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.is_local_chat() {
            return;
        }
        if !self.session.is_processing {
            return;
        }
        haptics::play(Haptic::Medium);
        self.send(|id| Request::Cancel { id });
        cx.notify();
    }

    fn complete_account_deletion(
        &mut self,
        expected: &Account,
        generation: u64,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.auth_generation
            || !account_profile::same_account(self.account_for_cleanup(), expected)
            || self.delete_step != 2
        {
            return;
        }
        self.delete_step = 0;
        match result {
            Ok(()) => self.sign_out(cx),
            Err(error) => self.delete_error = Some(error),
        }
        cx.notify();
    }

    /// First tap arms, second tap deletes the account server-side, then signs out.
    fn delete_account_tap(&mut self, cx: &mut Context<Self>) {
        if self.offline {
            return;
        }
        let Some(account) = self.account_for_cleanup().cloned() else {
            return;
        };
        match self.delete_step {
            0 => {
                haptics::play(Haptic::Warning);
                self.delete_step = 1;
            }
            1 => {
                haptics::play(Haptic::Rigid);
                self.delete_step = 2;
                self.delete_error = None;
                let expected = account.clone();
                let generation = self.auth_generation;
                let task = cx.background_spawn(async move { cloud::delete_account(&account) });
                cx.spawn(async move |this, cx| {
                    let result = task.await;
                    this.update(cx, |this, cx| {
                        if result.is_err()
                            && generation == this.auth_generation
                            && account_profile::same_account(this.account_for_cleanup(), &expected)
                            && this.delete_step == 2
                        {
                            haptics::play(Haptic::Error);
                        }
                        this.complete_account_deletion(&expected, generation, result, cx);
                    })
                    .ok();
                })
                .detach();
            }
            _ => {}
        }
        cx.notify();
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.queue_swipe = None;
        self.select_reports(None);
        if let Some(store) = &self.ai_sharing {
            store.clear_ai_sharing();
        }
        #[cfg(target_os = "android")]
        crate::notify::keep_alive(false);
        // An upgraded installation may have registered its token on an older
        // build. Forget it before dropping a login that declined sharing.
        self.unregister_push(cx);
        self.invalidate_auth();
        self.discard_account_workspace(cx);
        self.sign_in_error = None;
        self.code.update(cx, |input, cx| input.set_text("", cx));
        if self.account.is_some() {
            haptics::play(Haptic::Rigid);
        }
        if !self.offline {
            ios_system::forget_index();
        }
        if !self.offline {
            self.store.clear();
            PrefsStore::default_location().clear_tabs();
            jcode_mobile_core::transcript_cache::clear_session_list();
        }
        self.account = None;
        self.sync_ring(false, cx);
        self.sync_wearables(cx);
        self.login_token = None;
        self.screen = Screen::SignIn;
        cx.notify();
    }
}

// MARK: rendering helpers

/// A background session tab: its own connection and transcript.
struct ParkedTab {
    lazy_startup: bool,
    attachments: Vec<jcode_mobile_core::SessionImage>,
    id: u64,
    connection: Option<Connection>,
    session: SessionState,
    scroll: ScrollHandle,
    todos_expanded: bool,
    todo_scroll: ScrollHandle,
    draft: InputDraft,
    /// Separate, unfocused viewer so a swipe never mounts the active editor twice.
    preview_composer: Entity<TextInput>,
    preview_activity_orb: Entity<gpui_thinking_orbs::ThinkingOrb>,
    preview_status_orb: Entity<gpui_thinking_orbs::ThinkingOrb>,
    auto_send: Option<String>,
    auto_send_path: u64,
    expanded_notices: std::collections::HashSet<String>,
    follow: bool,
}

/// A read-only map: exploring it never starts capture or changes sessions.
fn gesture_map(t: &Theme) -> gpui::Div {
    let zone = |color: Hsla| div().relative().flex().flex_col()
        .items_center().justify_center().min_w_0().rounded(px(12.))
        .bg(color.opacity(0.13)).child(crate::ink_border::ink_frame(12., color));
    div().relative().flex().flex_col().gap(px(8.)).p(px(12.)).rounded(px(18.))
        .bg(t.raised).child(crate::ink_border::ink_frame(18., t.border_focus))
        .child(label("Chat gesture map", t.text_strong, 14.))
        .child(label(format!("Sessions: swipe right from the left edge ({:.0}%).",
            sidebar::PULL_ZONE_SHARE * 100.), t.text_secondary, 12.).whitespace_normal())
        .child(label("In Sessions, swipe left on an open tab to close it. Tap outside the sidebar to dismiss it.", t.text_secondary, 12.).whitespace_normal())
        .child(div().debug_selector(|| "gesture-zones".into()).flex().gap(px(4.)).h(px(124.))
            .child(zone(t.ok).debug_selector(|| "gesture-drawer-zone".into())
                .w(gpui::relative(sidebar::PULL_ZONE_SHARE)).flex_none()
                .child(label("→", t.ok, 18.)))
            .child(zone(t.warning).flex_1().p(px(6.))
                .child(label("← →", t.warning, 21.))
                .child(label("Switch tabs", t.text_strong, 12.))
                .child(label("← Past last: new session", t.text_secondary, 10.))))
        .child(label("Message box", t.text_secondary, 11.))
        .child(div().relative().flex().flex_wrap().justify_center().gap(px(10.)).p(px(10.))
            .rounded(px(18.)).bg(t.selection).child(crate::ink_border::ink_frame(18., t.border_focus))
            .child(label("↑ Voice", t.text_strong, 13.)).child(label("→ Camera", t.text_strong, 13.)))
        .child(label("Voice: pull up from the input line and speak, even while reading older messages. Lift or slide back down to send. Tap × to discard.", t.text_secondary, 12.))
}

fn label(text: impl Into<SharedString>, color: Hsla, size: f32) -> gpui::Div {
    div()
        .text_size(crate::system::fs(size))
        .text_color(color)
        .child(text.into())
}

/// Outlined, fully rounded action (desktop's composer/tab outline language).
fn outline_button(
    id: &'static str,
    text: impl Into<SharedString>,
    enabled: bool,
    t: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .w_full()
        .h(px(44.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .ink_border(
            999.,
            if enabled {
                t.border_focus
            } else {
                t.input_border
            },
        )
        .text_color(if enabled { t.text_strong } else { t.text_muted })
        .text_size(crate::system::fs(14.))
        .when(enabled, |d| d.cursor_pointer().active(|s| s.bg(t.surface)))
        .child(text.into())
}

fn google_mark() -> std::sync::Arc<gpui::Image> {
    static MARK: std::sync::OnceLock<std::sync::Arc<gpui::Image>> = std::sync::OnceLock::new();
    MARK.get_or_init(|| {
        std::sync::Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            include_bytes!("../assets/brand/google-g.png").to_vec(),
        ))
    })
    .clone()
}

fn inline_orb() -> gpui_thinking_orbs::ThinkingOrb {
    use gpui_thinking_orbs::{OrbSize, OrbTheme, ThinkingOrb};
    ThinkingOrb::new()
        .size(OrbSize::Inline)
        .theme(if crate::system::is_light() {
            OrbTheme::Light
        } else {
            OrbTheme::Dark
        })
        .reduced_motion(crate::system::reduce_motion())
}

/// Desktop's mapping (panel_activity.rs) from activity to orb animation.
fn orb_state(activity: &str) -> gpui_thinking_orbs::OrbState {
    use gpui_thinking_orbs::OrbState;
    match activity {
        "thinking" => OrbState::Reasoning,
        "responding" => OrbState::Composing,
        "running tools" => OrbState::Solving,
        _ => OrbState::Working,
    }
}

/// FrameKernel is a stationary environment indicator, never a busy state.
fn activity_shape(activity: &str) -> crate::ink::Shape {
    use crate::ink::Shape;
    match activity {
        "thinking" => Shape::Form,
        "running tools" => Shape::Gear,
        _ => Shape::Donut,
    }
}

/// An ink spinner followed by a status line.
fn orb_row(text: impl Into<SharedString>, color: Hsla) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(crate::ink_border::ink_spinner(20., color))
        .child(label(text, color, 12.))
}

fn spinner_glyph(step: usize) -> &'static str {
    ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"][step % 8]
}

impl MobileApp {
    /// Only the browser button and live tool rows use this textual spinner.
    /// Orbs own their animation clocks. Idle/disconnected screens need no poll.
    fn needs_spinner_tick(&self) -> bool {
        match self.screen {
            Screen::SignIn => self.login_token.is_none() && self.browser_login.is_some(),
            Screen::Settings => false,
            Screen::Chat => self.session.transcript.iter().any(|entry| {
                entry.tool_calls.iter().any(|call| {
                    matches!(
                        call.status,
                        ToolStatus::StreamingInput | ToolStatus::Running
                    )
                })
            }),
        }
    }

    fn sync_spinner_tick(&mut self, cx: &mut Context<Self>) {
        if !self.needs_spinner_tick() || crate::system::reduce_motion() {
            self.spinner_tick = None;
        } else if self.spinner_tick.is_none() {
            self.spinner_tick = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(125))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.spinner_tick = None;
                    if this.needs_spinner_tick() && !crate::system::reduce_motion() {
                        this.spinner_step = (this.spinner_step + 1) % 8;
                        cx.notify();
                    }
                });
            }));
        }
    }

    // Preserve the 44pt buttons at large type without letting their text
    // spill past the background (especially when dimmed on a dark screen).
    fn provider_font(&self, base: f32, title: &str, mark_and_gap: f32) -> gpui::Pixels {
        let room = self.content_width() - 40. - 16. - mark_and_gap;
        crate::system::fs(base).min(px((room / (0.6 * title.chars().count() as f32)).max(11.)))
    }

    fn render_sign_in(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.pending_account.is_some() {
            return self.render_ai_permission(t, cx);
        }
        let code_step = self.login_token.is_some();
        let height = self.usable_height(window);
        let compact = height + self.kb_lift < 580. || crate::system::text_scale() > 1.25;
        let gap = if compact { 8. } else { 14. };
        // On a short keyboard viewport keep the active field, submit button
        // and explanation together. A pending browser login can still be canceled.
        let providers = !code_step
            && (!self.keyboard_up || height >= 360. || self.browser_login.is_some());
        // Reserve the guidance lines, not a fixed 220pt of bottom padding.
        // Going offline (or from 9s to 10s) must not move the tap targets.
        const HELP: &str = "Check Wi-Fi or mobile data.";
        let line = crate::system::fs(18.);
        let help_width = HELP.len() as f32 * 0.6 * f32::from(crate::system::fs(13.));
        let status_height = line * if help_width > self.content_width() - 40. { 3. } else { 2. };
        // Keep an explicit action: the iOS number pad has no return key.
        let status: Option<String> = match (code_step, self.signing_in) {
            _ if let Some(phone) = self.phone_notice() => {
                phone.schedule("sign-in-outage", window, cx);
                Some(format!("{}\n{HELP}", phone.title()))
            }
            (false, true) => Some("Sending a code…".into()),
            (true, true) => Some("Signing in…".into()),
            (true, false) => Some(format!(
                "Enter the code sent to\n{}",
                self.email.read(cx).text().trim()
            )),
            (false, false) => None,
        };
        let apple = (providers && !cfg!(target_os = "android")).then(|| self.render_apple_button(cx));
        // Only spare space goes below the form. Keep the whole stack scrollable
        // for large accessibility sizes, long account errors and landscape.
        div()
            .id("sign-in")
            .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
                window.blur(cx);
                window.dismiss_virtual_keyboard();
            })
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .px(px(20.))
            .when(height < 480., |d| d.child(div().flex_1().min_h_0()))
            .when(height >= 480., |d| d.child(
                div()
                    .flex_auto()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(gap))
                    .pb(px(gap))
                    .child(crate::donut::spinning_donut(
                        if compact { 80. } else { 140. },
                        t.text_strong,
                        self.started,
                    ))
                    .child(
                        label("Sign in to Jcode Cloud", t.text_strong, 22.)
                            .debug_selector(|| "sign-in-heading".into())
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .text_center()
                            .line_height(crate::system::fs(30.)),
                    ),
            ))
            .child(
                div()
                    .id("sign-in-form")
                    .w_full()
                    .min_w_0()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(gap))
                    .pb(px(gap))
                    .when_some(self.sign_in_error.clone(), |d, e| {
                        d.child(banner(&e, t.error, t))
                    })
                    .children(apple)
                    // Apple is offered alongside Google on iOS and in the
                    // phone preview. Both use the same Jcode account backend.
                    .when(providers, |d| {
                        let waiting = self.browser_login.is_some();
                        let title = if waiting {
                            format!("{} Google · Tap to cancel", spinner_glyph(self.spinner_step))
                        } else {
                            "Continue with Google".to_owned()
                        };
                        d.child(
                            div()
                                .id("google")
                                .debug_selector(|| "google".into())
                                .w_full()
                                .h(px(44.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap(px(10.))
                                .rounded_full()
                                .bg(gpui::white())
                                .text_color(gpui::black())
                                .text_size(self.provider_font(14., &title, if waiting { 0. } else { 28. }))
                                .cursor_pointer()
                                .active(|s| s.opacity(0.85))
                                .when(!waiting && self.phone_offline(), |d| d.opacity(0.6))
                                .when(!waiting, |d| {
                                    d.child(gpui::img(google_mark()).size(px(18.)).flex_none())
                                })
                                .child(title)
                                .on_click(cx.listener(|this, _, _, cx| this.google_sign_in(cx))),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(ink_divider(t.border).flex_1())
                                .child(label("or use email", t.text_muted, 12.))
                                .child(ink_divider(t.border).flex_1()),
                        )
                    })
                    .child(
                        div()
                            .id(if code_step {
                                "code-input"
                            } else {
                                "email-input"
                            })
                            .debug_selector(move || {
                                if code_step {
                                    "code-input".into()
                                } else {
                                    "email-input".into()
                                }
                            })
                            .w_full()
                            .child(if code_step {
                                self.code.clone()
                            } else {
                                self.email.clone()
                            }),
                    )
                    .child(
                        outline_button(
                            "submit-sign-in",
                            if self.signing_in {
                                if code_step {
                                    "Signing in…"
                                } else {
                                    "Sending code…"
                                }
                            } else if code_step {
                                "Verify code"
                            } else {
                                "Send code"
                            },
                            !self.signing_in && !self.phone_offline(),
                            t,
                        )
                        .a11y_text_button()
                        .flex_none()
                        .on_click(cx.listener(|this, _, _, cx| this.sign_in_step(cx))),
                    )
                    .child(div().min_h(status_height).when_some(status, |d, s| {
                        let row = if self.signing_in && !self.phone_offline() {
                            orb_row(s, t.text_secondary)
                        } else {
                            div().child(
                                label(s, t.text_secondary, 13.)
                                    .w_full()
                                    .min_w_0()
                                    .line_height(line)
                                    .whitespace_normal()
                                    .text_center(),
                            )
                        };
                        d.child(row.w_full().min_w_0().flex().justify_center()
                            .id("sign-in-status")
                            .debug_selector(|| "sign-in-status".into())
                            .when_some(self.phone_notice(), |d, issue| d
                                .role(gpui::Role::Status)
                                .aria_label(format!("{}. {HELP}", issue.spoken_title()))))
                    }))
                    .when(code_step && !self.signing_in, |d| {
                        d.child(
                            div()
                                .id("use-other-email")
                                .debug_selector(|| "use-other-email".into())
                                .w_full()
                                .flex()
                                .justify_center()
                                .cursor_pointer()
                                .child(label("Use a different email", t.text_muted, 12.))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.invalidate_auth();
                                    this.login_token = None;
                                    this.code.update(cx, |input, cx| input.set_text("", cx));
                                    this.sign_in_error = None;
                                    window.focus(&this.email.focus_handle(cx), cx);
                                    cx.notify()
                                })),
                        )
                    }),
            )
            .child(div().flex_1().flex_grow(2.).min_h_0())
            .when(self.shows_privacy_policy() && !code_step && !self.keyboard_up, |d| {
                d.child(privacy::policy_button(t))
            })
            .into_any_element()
    }

    /// Reserve one full tap target to the right of the fitted workspace strip.
    fn render_header(
        &mut self,
        tab: u64,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.render_session_tabs(tab, false, t, window, cx)
    }

    /// The overview keeps the same tab positions as the chat. Its stationary
    /// header is the only interactive strip above the projected chat panels.
    fn render_session_tabs(
        &mut self,
        tab: u64,
        overview: bool,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        use crate::ink_border::tab_mark;
        const LEFT: f32 = 10.;
        const RIGHT: f32 = 2.;
        const ADD: f32 = 44.;
        const BAR_CENTER: f32 = 21.; // Centre above the focus underline.
        const BAR_HEIGHT: f32 = 24.;
        let viewport = (self.content_width() - LEFT - RIGHT - ADD).max(40.);
        let live = tab == self.active_tab;
        let number = self.tab_workspace(tab).number();
        let digits = (number.ilog10() + 1) as f32;
        let number_width = (8. * digits).min(viewport * 0.75);
        let slots = self.tab_strip_slots(tab, viewport, number_width, overview, window, cx);
        let mut strip = div()
            .id("session-tabs")
            .debug_selector(move || if overview { "map-tab-viewport" } else { "session-tab-viewport" }.into())
            .role(gpui::Role::TabList)
            .relative()
            .flex_none()
            .overflow_hidden()
            .w(px(viewport))
            .h(px(44.));
        if let Some(selected) = slots.iter().find(|s| s.id == tab) {
            // The number belongs to the group, not to a tab or the traveling
            // underline. Fade it in against the group's first mark as it opens.
            let (label_left, opacity) = tab_metrics::workspace_label(&slots, selected.group_start, number_width);
            strip = strip.child(
                div()
                    .debug_selector(move || if overview { format!("map-workspace-number-{number}") } else { format!("workspace-number-{number}") })
                    .absolute().left(px(label_left)).top(px(BAR_CENTER - 8.))
                    .w(px(number_width)).h(px(16.)).line_height(px(16.))
                    .text_size(px(1.5 * number_width / digits))
                    .text_center().whitespace_nowrap().text_color(t.text_strong)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .opacity(opacity)
                    .child(number.to_string()),
            );
            // Stretch between marks, then contract back to the resting stroke.
            let x: f32 = slots.iter().map(|s| s.center * s.focus).sum();
            let width = slots.iter().map(|s| {
                s.focus * (s.width.clamp(8., 14.) + 16. * (1. - s.focus))
            }).sum::<f32>().min(22.);
            strip = strip.child(
                tab_mark(width, 2., t.text_strong, 1.)
                    .debug_selector(move || if overview { "map-tab-focus" } else { "tab-focus" }.into())
                    .absolute()
                    .left(px((x - width / 2.).clamp(0., viewport - width)))
                    .bottom(px(3.)),
            );
        }
        // Snap shared edges, not each width independently. Otherwise a
        // fractional slot can steal a pixel from the next tap target.
        let scale = window.scale_factor();
        let snap = |x: f32| (x * scale).round() / scale;
        for slot in slots {
            let left = snap(slot.left);
            let right = snap(slot.left + slot.width);
            let id = slot.id;
            let focused = id == tab;
            let tile = self.laptop_tile(id);
            let s = self.tab_session(id);
            let metrics = s.map(|session| tab_metrics::Metrics::read(session, self.computer_session(id)))
                .unwrap_or_default();
            let mut title = s.and_then(|s| s.session_title.clone()).unwrap_or_else(|| "New session".into());
            if let Some(tile) = tile {
                title.push_str(", ");
                title.push_str(&tile.description());
            } else if focused {
                title = format!("Workspace {number}, {title}");
            }
            metrics.describe(&mut title);
            let busy =
                s.is_some_and(|s| matches!(s.phase, ConnectionPhase::Connected) && s.is_processing);
            if busy {
                title.push_str(", working");
            }
            let held = live && self.feel.g.tab_scrub().is_some_and(|(origin, dx)| {
                if dx.abs() < crate::gestures::SLOP {
                    origin == id
                } else {
                    focused
                }
            });
            let width = tab_metrics::mark_width(&slot);
            let progress = metrics.progress();
            // The track is already faint. Keep it legible in unfocused tabs.
            let opacity = 0.82 + 0.18 * slot.focus;
            let center = slot.center - left;
            let mark = if busy {
                let animate = live && (overview || !self.map.visible());
                div().flex_none().w(px(width)).h(px(BAR_HEIGHT)).child(
                    div().size_full()
                        .debug_selector(move || if overview { format!("map-tab-flow-{id}") } else { format!("tab-flow-{id}") })
                        .child(crate::ink_border::inkflow(id, metrics.ink(t), progress, animate)),
                )
            } else {
                tab_mark(width, BAR_HEIGHT, metrics.ink(t), progress)
            };
            strip = strip.child(
                div()
                    .id(("tab", id))
                    .debug_selector(move || if overview { format!("map-tab-{id}") } else { format!("tab-{id}") })
                    .role(gpui::Role::Tab)
                    .aria_label(title)
                    .aria_selected(focused)
                    .absolute()
                    .left(px(left))
                    .bottom_0()
                    .w(px(right - left))
                    .h(px(44.))
                    .cursor_pointer()
                    .when(held, |d| d.rounded_full().bg(t.text_strong.opacity(0.12)))
                    .child(
                        mark.opacity(opacity)
                            .debug_selector(move || if overview { format!("map-tab-mark-{id}") } else { format!("tab-mark-{id}") })
                            .absolute().left(px(center - width / 2.)).top(px(BAR_CENTER - BAR_HEIGHT / 2.)),
                    )
                    .when(live && !overview, |d| d.child(self.feel_tab_hit(id)))
                    // The root recognizer owns hold-to-scrub; quick taps switch.
                    .on_mouse_up(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, _| this.tab_hold = None),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tab_hold = None;
                        if overview {
                            this.open_map_session(id, cx);
                        } else if !std::mem::take(&mut this.hold_fired) {
                            this.focus_tab(id, cx);
                        }
                    })),
            );
        }
        let connected = self.account.is_some();
        div()
            .flex()
            .items_center()
            .pl(px(LEFT))
            .pr(px(RIGHT))
            .h(px(48.))
            .bg(t.background)
            .child(strip)
            .child(
                div()
                    .id("new-session")
                    .debug_selector(move || if overview { "map-new-session" } else { "new-session" }.into())
                    .flex_none()
                    .size(px(ADD))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(crate::ink_border::ink_icon(
                        "icons/plus.svg", 22., 22., if connected { t.text_strong } else { t.text_muted },
                    ))
                    .when(live && connected, |d| {
                        d.a11y_button("New session")
                            .cursor_pointer()
                            .active(|s| s.bg(t.surface))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if overview {
                                    if !this.map.interactive() { return; }
                                    this.map.set_open(false);
                                }
                                this.new_tab(cx);
                            }))
                    }),
            )
    }

    /// Ignore interleaved slots from other map rows. In particular, a manually
    /// opened Cloud tab can sit between two windows on the same computer.
    fn workspace_tabs(&self, origin: u64) -> impl Iterator<Item = u64> + '_ {
        let workspace = self.tab_workspace(origin);
        self.tab_order.iter().copied().filter(move |&id| self.tab_workspace(id) == workspace)
    }

    fn tab_neighbors(&self) -> (Option<u64>, Option<u64>) {
        let mut tabs = self.workspace_tabs(self.active_tab);
        let mut previous = None;
        while let Some(id) = tabs.next() {
            if id == self.active_tab {
                return (previous, tabs.next());
            }
            previous = Some(id);
        }
        (None, None)
    }

    fn end_swipe(&mut self, cx: &mut Context<Self>) {
        self.end_swipe_with(true, cx);
    }

    fn end_swipe_with(&mut self, allow_new: bool, cx: &mut Context<Self>) {
        if !self.end_review_pan() {
            self.cancel_panel_swipe();
            cx.notify();
            return;
        }
        self.swipe_reads.end_drag();
        let extent = self.swipe_extent();
        let (prev, next) = self.swipe_neighbors();
        let now = std::time::Instant::now();
        let offer_new = self.new_session_overscroll_ready(allow_new, next.is_some());
        let mut navigated = offer_new;
        if let crate::swipe::Release::Switch(dir) =
            self.swipe
                .release(extent, prev.is_some(), next.is_some(), now)
        {
            if let Some(id) = if dir < 0 { prev } else { next } {
                self.record_review_page(dir, id);
                self.focus_tab(id, cx);
                navigated = true;
            }
        }
        if offer_new {
            self.swipe.restart_spent();
            self.new_tab(cx);
        } else if navigated {
            self.swipe.mark_spent();
        }
        cx.notify();
    }

    /// Window-level end of a touch. The panel's own listener only hears events
    /// over its hitbox, so a lift elsewhere would leave the drag held forever.
    pub(crate) fn finish_panel_touch(
        &mut self,
        ev: &gpui::ScrollWheelEvent,
        cx: &mut Context<Self>,
    ) {
        let ending = matches!(
            ev.touch_phase,
            gpui::TouchPhase::Ended | gpui::TouchPhase::Cancelled
        );
        if ending && self.swipe_engaged() {
            self.panel_wheel(ev, cx);
        }
    }

    /// A lift reported without a scroll end still ends the drag.
    pub(crate) fn finish_panel_lift(&mut self, cx: &mut Context<Self>) {
        self.pan_origin = None;
        if self.drawer_pull.is_some() {
            self.swipe.touch_phase(gpui::TouchPhase::Ended);
            self.end_drawer_pull(cx);
            return;
        }
        if self.swipe.finger_down() {
            self.swipe.touch_phase(gpui::TouchPhase::Ended);
            if self.swipe.dragging() {
                self.end_swipe(cx);
            }
        }
    }

    fn swipe_engaged(&self) -> bool {
        self.swipe.dragging() || self.swipe.finger_down() || self.drawer_pull.is_some()
            || self.holding_review_slide()
    }

    fn cancel_panel_swipe(&mut self) {
        self.pan_origin = None;
        self.cancel_review_slide();
        self.end_review_pan();
        self.swipe_reads.end_drag();
        self.swipe.touch_phase(gpui::TouchPhase::Cancelled);
        self.swipe.cancel(self.swipe_extent(), std::time::Instant::now());
    }

    /// Both the active viewport and the inert neighbor shield own the same
    /// drag. Crossing their boundary must not lose movement or cancellation.
    fn panel_wheel(&mut self, ev: &gpui::ScrollWheelEvent, cx: &mut Context<Self>) {
        if self.review_is_empty() && self.drawer_pull.is_none() && !self.pull_opens_drawer(ev.position) {
            // There is no scroller here. Cancel any fling at lift so the next
            // tap can immediately show Backlog or leave review.
            cx.try_global::<crate::platform::PanInput>().and_then(crate::platform::PanInput::free_pan);
            return;
        }
        if self.begin_review_slide(ev, cx) {
            return;
        }
        self.panel_pan(ev, false, cx);
    }

    fn panel_pan(&mut self, ev: &gpui::ScrollWheelEvent, vertical: bool, cx: &mut Context<Self>) {
        let _perf = crate::perf::span("panel.scroll_input");
        let coasting = self.swipe.touch_phase(ev.touch_phase);
        if ev.touch_phase == gpui::TouchPhase::Started {
            self.pan_origin = Some(ev.position);
            if self.swipe.finish_settle() {
                cx.notify();
            }
        }
        // A pan that began in the left zone owns the drawer until it ends.
        if self.drawer_pull.is_some() {
            self.drawer_pull_wheel(ev, cx);
            return;
        }
        if ev.touch_phase == gpui::TouchPhase::Cancelled {
            self.cancel_panel_swipe();
            cx.notify();
            return;
        }
        // Session paging ends at the lift, whether it switched tabs or snapped
        // back. Letting a canceled swipe's fling feed recognition again can
        // reopen a partial panel after the finger is already off the glass.
        if coasting {
            return;
        }
        let d = ev.delta.pixel_delta(px(20.));
        let was_active = self.swipe.active;
        let was_dragging = self.swipe.dragging();
        if self
            .swipe
            .feed(f32::from(d.x), f32::from(d.y), std::time::Instant::now())
        {
            // A rightward pan that began on the input line goes straight to
            // the camera (upward is voice).
            if !vertical && !was_active && self.swipe.dx > 0. && self.pan_opens_camera(ev.position) {
                self.swipe.restart_spent();
                self.pan_origin = None;
                self.open_camera(cx);
                return;
            }
            // Left 10% of the screen pulls the session drawer open. The rest
            // keeps paging between tabs.
            if !vertical && !was_active && self.swipe.dx > 0. && self.pull_opens_drawer(ev.position) {
                let travel = self.swipe.dx;
                self.swipe.restart_spent();
                self.begin_drawer_pull(travel, ev.touch_phase == gpui::TouchPhase::Ended, cx);
                return;
            }
            // Review preserves horizontal control gestures, not tab paging.
            if !vertical && self.doom_scrolling() {
                self.swipe.restart_spent();
                return;
            }
        } else if self.swipe.dx != 0. && vertical == self.doom_scrolling() {
            let (prev, next) = self.swipe_neighbors();
            if (self.swipe.dx < 0. && next.is_some())
                || (self.swipe.dx > 0. && prev.is_some()
                    && (vertical || (!self.pan_opens_camera(ev.position) && !self.pull_opens_drawer(ev.position))))
            {
                self.swipe.peek_neighbor();
            }
        }
        if was_dragging || self.swipe.dragging() {
            if ev.touch_phase != gpui::TouchPhase::Ended {
                self.prepare_swipe_preview(cx);
            }
            cx.notify();
        }
        if ev.touch_phase == gpui::TouchPhase::Ended {
            self.pan_origin = None;
            self.end_swipe_with(!coasting, cx);
        }
    }

    /// Move the chat and its inert neighbor together, leaving the header fixed.
    fn render_chat(
        &mut self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.tick_git_summary(cx);
        let vertical = self.doom_scrolling();
        let extent = self.swipe_extent();
        let now = std::time::Instant::now();
        // Trackpads without touch phases: a pause ends the gesture.
        // A finger still on the glass decides by lifting, not by pausing.
        if self.swipe.dragging()
            && !self.swipe.finger_down()
            && self
                .swipe
                .last_event
                .is_some_and(|e| now.duration_since(e) > crate::swipe::IDLE_END)
        {
            self.end_swipe(cx);
        }
        self.settle_idle_drawer_pull(now, window, cx);
        let (prev, next) = self.swipe_neighbors();
        let (offset, settling) =
            self.swipe
                .panel_offset(extent, prev.is_some(), next.is_some(), now);
        let neighbor = if offset < 0. {
            next
        } else if offset > 0. {
            prev
        } else {
            None
        };
        self.prepare_swipe_preview(cx);
        self.resume_local_tail_if_following();
        self.reconcile_pending_prompts();
        let preview = neighbor.and_then(|id| self.render_panel_preview(id, t, window, cx));
        if settling || self.swipe.dragging() {
            window.request_animation_frame();
        }
        let slide = self.review_slide_offset(window, cx);
        let inner = self.empty_review(t, cx).unwrap_or_else(|| {
            self.render_chat_inner(t, window, cx, !settling && offset == 0. && slide == 0.)
        });
        let new_session_progress = self.can_overscroll_to_new_session()
            .then(|| self.swipe.new_session_preview(next.is_some())).flatten();
        let panels = div()
            .id("chat-swipe")
            .relative()
            .when(vertical, |d| d.child(self.review_panel_recorder(gpui::point(px(slide), px(offset)))))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_scroll_wheel(
                cx.listener(|this, ev: &gpui::ScrollWheelEvent, _window, cx| {
                    // The window-level handler already finished this touch.
                    let ending = matches!(
                        ev.touch_phase,
                        gpui::TouchPhase::Ended | gpui::TouchPhase::Cancelled
                    );
                    if ending && !this.swipe_engaged() {
                        return;
                    }
                    this.panel_wheel(ev, cx);
                }),
            )
            .child(
                div()
                    .relative()
                    .when(vertical, |d| d.top(px(offset)).left(px(slide)))
                    .when(!vertical, |d| d.left(px(offset)))
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(inner),
            )
            .when_some(preview, |d, preview| {
                let adjacent = if offset < 0. { extent + offset } else { offset - extent };
                d.child(
                    div()
                        .absolute()
                        .when(vertical, |d| d.top(px(adjacent)).left_0().h_full())
                        .when(!vertical, |d| d.top_0().bottom_0().left(px(adjacent)))
                        .w_full()
                        .overflow_hidden()
                        .bg(t.background)
                        .child(preview),
                )
            })
            .children(self.review_slide_cue(slide, t))
            // A moving Jump or Send button can cross under the next tap.
            // Finish the landing against the *resting* reader, like a new pan.
            .when(vertical && (settling || slide != 0.), |d| d.child(
                div().id("review-landing").absolute().inset_0().occlude()
                    .on_scroll_wheel(cx.listener(|this, event, _, cx| {
                        this.panel_wheel(event, cx);
                        cx.stop_propagation();
                    }))
                    .on_click(cx.listener(Self::review_landing_click)),
            ))
            .when_some(new_session_progress, |d, progress| {
                d.child(self.render_new_session_overscroll(progress, t, cx))
            })
            .into_any_element();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .relative()
            .child(self.render_header(self.active_tab, t, window, cx))
            .child(panels)
            .when(self.git_info.open, |d| {
                d.child(self.render_git_panel(t, cx))
            })
            .into_any_element()
    }

    fn render_chat_inner(
        &mut self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
        stationary: bool,
    ) -> AnyElement {
        let _perf = crate::perf::span("transcript.build");
        let identity = (self.active_tab, self.session.session_id.clone());
        if self.stream_identity.as_ref() != Some(&identity) {
            self.stream_motion.reset();
            self.stream_identity = Some(identity);
        }
        self.note_local_history_render();
        #[cfg(test)]
        let now = self.stream_test_now.unwrap_or_else(std::time::Instant::now);
        #[cfg(not(test))]
        let now = std::time::Instant::now();
        #[cfg(test)]
        let instant = crate::system::reduce_motion() || !self.animate_stream_in_tests;
        #[cfg(not(test))]
        let instant = crate::system::reduce_motion();
        #[cfg(test)]
        self.stream_motion.set_now_for_test(now);
        let presentation =
            self.stream_presentation
                .prepare(self.active_tab, &self.session, now, instant);
        if presentation.animating {
            window.request_animation_frame();
        }
        // Native layout remains authoritative. Motion affects painting only.
        // Render only knows the previous layout's maximum. Easing toward that
        // stale maximum made each streamed chunk (and thinking-row transition)
        // drift behind, then catch up on later orb/animation frames. GPUI applies
        // this request after measuring the new content, before painting it.
        let max = self.transcript_scroll.max_offset().y;
        // Wheel input can temporarily put the native handle beyond either
        // boundary. GPUI clamps it during prepaint, after we build the rows.
        // Cull against that clamped destination, not the unbounded overshoot,
        // or the first frame at the boundary contains only hidden spacers.
        let off = (-self.transcript_scroll.offset().y).clamp(px(0.), max);
        if self.follow {
            self.transcript_scroll.scroll_to_bottom();
        }
        let at_bottom = self.follow || max - off < px(56.);
        let earlier = self.earlier_history_control(t, window, cx);
        let has_earlier = earlier.is_some();
        let entries = &self.session.transcript;
        let mut todos = self.todos_for(None, t, window, cx);
        let mut rows = transcript_layout::Rows::default();
        if let Some(control) = earlier {
            rows.push(control);
        }
        #[cfg(test)]
        {
            rows.uncoalesced = self.disable_transcript_coalescing;
        }
        let viewport = self.transcript_scroll.bounds().size.height;
        // Native layout is authoritative for unknown heights. Window measured
        // rows from the reader's anchored edge, not the last painted offset.
        let mut geometry = Vec::with_capacity(entries.len());
        for (e, prompt_n) in transcript_layout::numbered_entries(&self.session) {
            let visible = presentation.rows.get(&e.id);
            let text = visible.map_or(e.text.as_str(), |row| &e.text[..row.text_len]);
            let reasoning = visible.map_or(e.reasoning.as_str(), |row| {
                &e.reasoning[..row.reasoning_len]
            });
            let key = if visible.is_some() {
                transcript_layout::key_visible(
                    self.active_tab,
                    e,
                    prompt_n.unwrap_or_default(),
                    &self.expanded_notices,
                    self.content_width(),
                    text,
                    reasoning,
                )
            } else {
                transcript_layout::key(
                    self.active_tab,
                    e,
                    prompt_n.unwrap_or_default(),
                    &self.expanded_notices,
                    self.content_width(),
                )
            };
            let key = key
                .with_window_scale(window.scale_factor())
                .with_media(&self.session, geometry.len());
            geometry.push(transcript_layout::Geometry {
                key,
                prompt: prompt_n,
                height: todos.height(e.id, self.transcript_heights.get(key)),
                skip: false,
            });
        }
        // 44px touch target plus the flex column's 14px row gap.
        let top = px(if has_earlier { 70. } else { 12. });
        self.window_rows(&mut geometry, top, window.viewport_size().height, None);
        let reader = (!self.follow && (has_earlier || self.stream_motion.prepending()))
            .then_some(&self.stream_motion);
        #[cfg(test)]
        {
            self.rendered_transcript_rows = 0;
        }
        for (index, (e, layout)) in entries.iter().zip(geometry).enumerate() {
            if layout.skip {
                rows.hide(layout.height.unwrap());
            } else {
                let row = div().id(("entry", e.id)).debug_selector({
                    let id = e.id;
                    move || format!("entry-{id}")
                });
                #[cfg(test)]
                {
                    self.rendered_transcript_rows += 1;
                }
                let el = self.render_entry(
                    e,
                    &layout,
                    &self.expanded_notices,
                    presentation.rows.get(&e.id),
                    &self.session,
                    t,
                    cx,
                );
                rows.push(
                    transcript_layout::measured_row(
                        row.relative().mt(layout.key.top_margin())
                            .child(self.feel_hit(e.id, el))
                            .into_any_element(),
                        layout.key,
                        self.transcript_heights.clone(),
                    )
                    .track_reader(reader)
                    .into_any_element(),
                );
            }
            rows.note_prompt(index, &self.session, layout.prompt, layout.height);
            if let Some(report) = todos.take_after(e.id) {
                rows.push(report);
            }
        }
        let notices: Vec<_> = self
            .session
            .notices
            .iter()
            .map(|notice| self.render_live_notice(notice, &self.expanded_notices, t, cx))
            .collect();
        if let Some(a) = self.activity() {
            let ticking = at_bottom && self.delayed_activity(self.active_tab, &self.session).is_none();
            let observed = Self::observe_activity(self.active_tab, &self.session, ticking, window, cx);
            self.activity_orb
                .update(cx, |o, cx| o.set_state(orb_state(a), cx));
            // Live notices ("Interrupted") share the activity row's steady
            // group. Left in the eased content they bounced down and back up
            // on every streamed chunk while the spinner below held still.
            rows.push(
                stream_motion::steady_activity(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(14.))
                        .children(notices)
                        .child(
                            self.activity_row(self.active_tab, &self.session, a, Some(observed), t)
                                .id("transcript-activity")
                                .debug_selector(|| "transcript-activity".into()),
                        ),
                    self.stream_motion.clone(),
                    self.follow,
                )
                .into_any_element(),
            );
        } else {
            for notice in notices {
                rows.push(notice);
            }
        }
        let queue = self.pending_prompts(self.active_tab, t, cx);
        let has_queue = queue.is_some();
        if let Some(queue) = queue {
            rows.push(queue);
        }
        let chat_error = if self.can_review_cloud_account()
            && self.session.error_banner.as_deref() == Some(jcode_mobile_core::LOGIN_REFRESH_FAILED)
        {
            Some("Cloud couldn't refresh the provider login. Tap to choose another model, or sign in again on your computer.".to_owned())
        } else if self.can_review_cloud_account() {
            Some("This cloud account is unavailable. Tap to choose a model and account.".to_owned())
        } else {
            self.session.error_banner.clone()
        };
        let block = chat_error.as_deref().and_then(ProviderBlock::from_detail);
        let spoken = block.map(|b| format!("{}. {} Dismiss.", ProviderBlock::TITLE, b.detail()));
        if let Some(err) = chat_error.as_deref() {
            rows.push(
                banner(err, t.error, t)
                    .id("err")
                    .debug_selector(|| "err".into())
                    .when_some(spoken.clone(), |d, label| d.a11y_button(label))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.dismiss_chat_error(false, window, cx);
                    }))
                    .into_any_element(),
            );
            if block.is_none() && jcode_mobile_core::account_usage::is_rate_limit(err) {
                rows.push(account_router_card(&self.session, t).into_any_element());
            }
        }
        // An explicitly chosen repo already has an editor and a destination.
        // Render its normal transcript (and docked connection status) even
        // before the first attachment, including a confirmed empty history.
        let empty = self.session.selected_repo.is_none()
            && !has_earlier
            && !has_queue
            && entries.is_empty()
            && self.session.notices.is_empty()
            && !self.session.is_reasoning
            && if block.is_some() {
                self.room_for_home_notice(window)
            } else {
                !self.session.error_banner.as_deref().is_some_and(jcode_mobile_core::account_usage::is_rate_limit)
            };
        if (empty && !self.is_local_chat()) || self.drawer_open
            || self.screen_width(window) >= ios_system::WIDE_MIN
        {
            self.keep_visible_inventory_fresh(cx);
        }
        let recent = if empty && !self.is_local_chat() {
            self.render_recent_dirs(t, cx)
        } else {
            None
        };
        self.suggestions_shown = recent.is_some();
        let glass = glass::Glass::default();
        if stationary && inline_html::available() && self.html_unobstructed() {
            self.html.begin(self.active_tab, &self.transcript_scroll, &glass);
        }
        let opening = empty && chat_error.is_none()
            && ((self.open_resumes && self.open_started.is_some()) || self.opening_local_history());
        let problem = self.connection_problem(opening, window, cx);
        if let Some(notice) = problem {
            notice.schedule("chat-outage", window, cx);
        }
        use connection_feedback::{Kind, Notice, OpenSpace, Placement};
        let space = if empty { self.open_space(window) } else { OpenSpace::Full };
        let compact = space != OpenSpace::Full;
        let composer_only = space == OpenSpace::ComposerOnly && chat_error.is_none();
        let feedback = match problem {
            // A retained outbox card is real content, even before the first
            // history arrives. Keep it visible alongside a safe read retry.
            Some(p) if has_queue && self.is_local_chat() && self.may_retry_read(p) => {
                rows.push(div().w_full().h(px(48.)).flex_none().flex()
                    .child(self.connection_panel(p, true, t, cx)).into_any_element());
                Some(Placement::Panel(p))
            }
            Some(p) if !empty || composer_only => Some(Placement::Docked(p)),
            Some(p) if chat_error.is_none()
                && (opening || (self.session.session_id.is_some() && recent.is_none()) || self.keyboard_up) => Some(Placement::Panel(p)),
            // A cached transcript must not jump when progress becomes slow
            // or the fresh snapshot arrives. Share the same fixed-height row.
            None if (opening && composer_only) || (!empty && matches!(self.session.phase,
                ConnectionPhase::Connecting | ConnectionPhase::Provisioning { .. })) => {
                Some(Placement::Docked(Notice::new(Kind::Connecting, None)))
            }
            None if opening && compact => Some(Placement::Opening),
            _ => None,
        };
        let body = if composer_only && feedback.is_some() {
            div().flex_1().min_h_0().into_any_element()
        } else if empty && let Some(Placement::Panel(problem)) = feedback {
            self.connection_panel(problem, compact, t, cx)
        } else if opening {
            loading_screen("Opening session…", t, self.started, compact).into_any_element()
        } else if empty {
            self.empty_panel(&self.session, recent, t)
                .when(!self.feel_reconnect_visible(), |d| {
                    d.child(self.connection_status(problem, t))
                })
                .when_some(chat_error, |d, e| {
                    d.child(
                        banner(&e, t.error, t)
                            .id("err-empty")
                            .debug_selector(|| "err-empty".into())
                            .when_some(spoken, |d, label| d.a11y_button(label))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dismiss_chat_error(true, window, cx);
                            })),
                    )
                })
                .into_any_element()
        } else {
            let (column, prompt) = pinned_prompt::transcript(
                rows, self.active_tab, self.prior_prompt(self.active_tab), &self.transcript_scroll, &glass, t, cx,
            );
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(glass.scroll(&self.transcript_scroll,
                    div()
                        // Stateful descendants (for example code-pane scroll)
                        // must not reuse another tab's same-sequence row state.
                        .id(("transcript", self.active_tab))
                        .size_full()
                        .overflow_y_scroll()
                        // Session paging owns horizontal deltas, including its fling.
                        .restrict_scroll_to_axis()
                        .track_scroll(&self.transcript_scroll)
                        .on_click(cx.listener(Self::transcript_click))
                        .on_scroll_wheel(cx.listener(
                            |this, ev: &gpui::ScrollWheelEvent, window, cx| {
                                let _perf = crate::perf::span("transcript.scroll_input");
                                // Keep the oldest event if several inputs land before
                                // the next draw, so queuing latency remains visible.
                                if this.scroll_perf_started.is_none() {
                                    this.scroll_perf_started = crate::perf::start();
                                }
                                let max = this.transcript_scroll.max_offset().y;
                                let off = -this.transcript_scroll.offset().y;
                                let delta = ev.delta.pixel_delta(window.line_height());
                                // GPUI applies scrolling separately. Use direction to
                                // release immediately, regardless of listener order
                                // or how far the streaming animation trails the end.
                                if delta.y.abs() >= delta.x.abs() {
                                    if delta.y > px(0.) {
                                        this.reading_back();
                                    }
                                    if this.follow && delta.y > px(0.) {
                                        this.stream_motion.release(&this.transcript_scroll);
                                    }
                                    this.follow = crate::scroll_follow::follow_after_scroll(
                                        this.follow,
                                        f32::from(delta.y),
                                        f32::from(max - off),
                                    );
                                }
                                cx.notify();
                            },
                        ))
                        .child(stream_motion::stream_motion(
                            column,
                            self.transcript_scroll.clone(),
                            self.stream_motion.clone(),
                            self.follow,
                            instant,
                        ))
                        .child({
                            let scroll_started = self.scroll_perf_started.take();
                            gpui::canvas(
                                |_, _, _| (),
                                move |_, _, _, _| {
                                    if let Some(started) = scroll_started {
                                        crate::perf::record(
                                            "transcript.scroll_to_paint",
                                            started.elapsed(),
                                        );
                                    }
                                },
                            )
                            .absolute()
                            .inset_0()
                        }),
                ))
                .children(prompt)
                .when_some(transcript_scrollbar(viewport, max, off, t), |d, bar| {
                    d.child(bar)
                })
                .when((!at_bottom && max > px(0.)) || self.local_tail_waiting(), |d| {
                    let now = sidebar::now_ms();
                    let (status, next) = self.panel_jump_status(&self.session, now);
                    let spoken: SharedString = if let Some(next) = next {
                        // Reuse one wakeup across redraws. GPUI drops this task when
                        // the pill disappears, changes age, or resumes live status.
                        window.use_keyed_state(("jump-age", next), cx, |_, cx| {
                            cx.spawn(async move |clock, cx| {
                                cx.background_executor().timer(Duration::from_millis(next - now)).await;
                                let _ = clock.update(cx, |_, cx| cx.notify());
                            })
                        });
                        format!("Jump to {status}").into()
                    } else {
                        "Jump to latest".into()
                    };
                    d.child(Self::jump_overlay().child(
                        Self::jump_pill(status, t, &glass)
                            .id("jump")
                            .debug_selector(|| "jump".into())
                            .a11y_button(spoken)
                            .block_mouse_except_scroll()
                            .cursor_pointer()
                            .active(|s| s.opacity(0.7))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.stream_motion.reset();
                                this.follow = true;
                                // The next layout anchors to the current tail.
                                cx.notify()
                            })),
                    ))
                })
                .children(self.render_review_notice(t, &glass, window, cx))
                .into_any_element()
        };
        // Keep double-tap Exit available on a blank review tab too.
        let body = if empty && self.doom_scrolling() {
            div().id("review-blank").flex_1().min_h_0().flex().flex_col()
                .on_click(cx.listener(Self::transcript_click)).child(body).into_any_element()
        } else { body };
        let camera = self.render_camera_pane(self.camera_unobstructed(), cx);
        let body = self.feel_transcript(body, t, !empty && camera.is_none());
        let content = div()
            .flex()
            .flex_col()
            .size_full()
            .when(
                !empty && feedback.is_none()
                    && !self.feel_reconnect_visible()
                    && !matches!(
                        self.session.phase,
                        ConnectionPhase::Connected | ConnectionPhase::Failed { .. }
                    ),
                |d| {
                    d.child(
                        div()
                            .px(px(14.))
                            .py(px(6.))
                            .ink_bottom(t.text_muted)
                            .child(self.connection_status(None, t)),
                    )
                },
            )
            .child(glass.stack(body, todos.pinned, t.background))
            .children(camera)
            .child(self.render_composer(feedback, t, window, cx))
            .children(self.render_connection_advice(feedback, t, &glass))
            .into_any_element();
        self.feel_voice_surface(content, t, cx)
    }

    /// The clients share the card. Mobile owns touch, swipe previews, keyboard
    /// clearance and the placement of a finished report below its reply.
    fn todos_for(
        &self,
        parked: Option<&ParkedTab>,
        t: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> todo_completion::Placement {
        use jcode_gpui_components::pinned_todo::{PinnedTodo, Task};
        use jcode_mobile_core::{jcode_sdk::todo::canonical_todo_status, todos};

        let preview = parked.is_some();
        let (tab, session) = parked.map_or((self.active_tab, &self.session), |p| (p.id, &p.session));
        let snapshot = todos::snapshot(session);
        if snapshot.todos.is_empty() {
            return Default::default();
        }
        // Swipe previews belong to the parked tab, not the active tab. Never
        // combine a transcript replay with a computer's window counts.
        let progress = session.todo_state.as_ref()
            .and_then(|_| self.computer_session(tab)?.todo_progress());
        let completion = todo_completion::finished(&snapshot, progress);
        let finished = completion.is_some();
        let expanded = if finished {
            self.expanded_completion == Some(tab)
        } else {
            parked.map_or(self.todos_expanded, |p| p.todos_expanded)
        };
        let height = self.device.map_or(f32::from(window.viewport_size().height), |(_, h)| h);
        let top = if self.device.is_some() { self.safe.top } else { f32::from(window.window_insets().safe_area.top) };
        let available = height - self.inset_anim.unwrap_or_default() - top;
        // Budget the tab strip, editor and at least one readable pending row.
        // A tap on the compact card dismisses the keyboard before expanding.
        let inline = !finished && self.keyboard_up && available < 180. + f32::from(crate::system::fs(130.));
        let id = match (preview, finished) {
            (true, true) => "preview-todo-completion",
            (false, true) => "todo-completion",
            (true, false) => "preview-pinned-todos",
            (false, false) => "pinned-todos",
        };
        let card = div().id(id).debug_selector(move || id.into()).min_w_0().flex_none()
            .when(!finished, |d| d.bg(t.surface.opacity(0.30)))
            .when(!preview, |d| {
                let description = if finished { "Completed todos" } else { "Todo list" };
                d.a11y_button(description).cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if this.active_tab != tab { return; }
                        if inline { this.blur_on_render = true; }
                        if finished {
                            this.expanded_completion = (!expanded).then_some(tab);
                        } else {
                            this.todos_expanded = inline || !this.todos_expanded;
                        }
                        cx.notify();
                    }))
            });
        if let Some(completion) = &completion && !expanded {
            let title = snapshot.plan.title.as_deref().or(session.session_title.as_deref());
            let compact = todo_completion::summary(title, completion, session.todo_finished_at_ms, t);
            let report = card.min_h(px(44.)).py(px(4.))
                .when(session.transcript.is_empty(), |d| d.mx(px(14.)))
                .child(compact).into_any_element();
            return todo_completion::Placement::completed(&session.transcript, report);
        }
        let tasks: Vec<_> = snapshot.todos.iter()
            .map(|item| Task {
                text: &item.content,
                status: canonical_todo_status(&item.status).unwrap_or("pending"),
                phase: item.stage,
                lane: item.group.as_deref(),
                owner: item.assigned_to.as_deref().or(item.lane_owner.as_deref()),
                auth: item.requires_user_auth.as_ref().map(|auth| auth.reason.as_str()),
                waiting: !item.waiting_on.is_empty(),
                waiting_reason: item.waiting_reason.as_deref(),
                blocked_by: &item.blocked_by,
            })
            .collect();
        let plan = &snapshot.plan;
        let view = PinnedTodo {
            title: plan.title.as_deref(),
            intention: plan.user_intention.as_deref(),
            understanding: plan.understands_user_intent.map(|state| state.as_str()),
            tasks: &tasks,
            expanded,
            dark: t.background.l < 0.5,
            font_size: crate::system::fs,
        };
        if inline {
            return todo_completion::Placement::pinned(
                card.mx(px(14.)).my(px(2.)).px(px(10.)).h(px(44.))
                    .flex().items_center().rounded(px(10.)).ink_border(10., t.text_muted)
                    .child(view.render_inline_with(t, progress)).into_any_element(),
            );
        }
        let margin = px(14.);
        let padding = px(12.);
        // A percentage inside the scroll view can reflow the heading and
        // status when a neighbor mounts. Measure against the full chat column
        // even when only a slice is visible. Inline reports use their row.
        let width = (px(self.content_width()) - (margin + padding) * 2.).max(px(1.));
        let body = view.render_with_progress(t, progress).when(!finished, |d| d.w(width)).when(expanded, |d| {
            d.children(snapshot.goals.iter().filter_map(|goal| {
                let note = goal.feedback_loop.as_deref()?.trim();
                let lane = goal.group.as_deref().map(str::trim).filter(|s| !s.is_empty());
                let prefix = lane.map(|name| format!("{name} · ")).unwrap_or_default();
                (!note.is_empty()).then(|| label(format!("{prefix}↻ {note}"), t.text_secondary, 11.))
            }))
        });
        // A preview must show the same part of a tall board without mutating
        // its scroll geometry or taking over a horizontal panel gesture.
        let scroll = if let Some(p) = parked {
            let preview = ScrollHandle::new();
            preview.set_offset(p.todo_scroll.offset());
            preview
        } else {
            self.todo_scroll.clone()
        };
        let card = card
            .when(!finished || session.transcript.is_empty(), |d| d.mx(margin))
            .my(px(6.))
            .px(padding)
            .py(px(9.))
            .rounded(px(12.))
            .ink_border(12., t.text_muted)
            .child(div()
                .id(("todo-list", tab))
                .w_full().min_w_0()
                .max_h(px((available * 0.55).clamp(44., 420.)))
                .overflow_y_scroll().restrict_scroll_to_axis().track_scroll(&scroll)
                .child(body))
            .into_any_element();
        if finished {
            todo_completion::Placement::completed(&session.transcript, card)
        } else {
            todo_completion::Placement::pinned(card)
        }
    }

    /// Leave room for the fixed home illustration, the scaled title and
    /// explanation, and a multi-line draft. Otherwise the notice itself is
    /// scrollable transcript content, even before any history has arrived.
    fn room_for_home_notice(&self, window: &Window) -> bool {
        // 160pt illustration and gutters, seven notice lines, six editor
        // lines, then the repository and route rows.
        self.chat_height(window) >= 160. + 15. * f32::from(crate::system::fs(20.))
    }

    /// Both focused and parked chats use the same home layout. The live
    /// panel alone owns reconnect gestures and dismissible banners.
    fn empty_panel(&self, session: &SessionState, recent: Option<AnyElement>, t: &Theme) -> gpui::Div {
        const GUTTER: f32 = 16.;
        let login = self.account.as_ref().filter(|_| !self.session_is_local_chat(session))
            .map(account_profile::login_label);
        let version = version_label();
        let size = version_size(version, self.content_width() - 2. * GUTTER);
        div()
            .flex_1().min_h_0().flex().flex_col()
            .px(px(GUTTER)).pb(px(14.)).gap(px(12.)).pt(px(12.))
            .child(
                div().flex_none().flex().flex_col().items_center().gap(px(6.))
                    .child(crate::donut::animated_donut(88., t.text_strong, self.started))
                    .child(div()
                        .debug_selector(|| "version-label".into())
                        .text_size(size)
                        .text_color(t.text_secondary)
                        .max_w_full()
                        .whitespace_nowrap()
                        .text_center()
                        .child(version))
                    .when_some(login, |d, login| d.child(
                        label(login.clone(), t.text_secondary, 12.)
                            .id("home-login")
                            .debug_selector(|| "home-login".into())
                            .role(gpui::Role::Label).aria_label(login)
                            .max_w_full().min_w_0().truncate().text_center(),
                    )),
            )
            .when(recent.is_none(), |d| d.child(div().flex_1()))
            .children(recent)
    }

    /// The same diagnosis applies to an empty session and a loaded chat.
    fn connection_status_text(&self) -> Option<String> {
        self.connection_status_text_for(self.active_tab, &self.session)
    }

    fn connection_status_text_for(&self, tab: u64, session: &SessionState) -> Option<String> {
        let issue = self.link_notice(tab, session)?;
        if issue.kind == connection_feedback::Kind::Connecting {
            return Some(match &session.phase {
                ConnectionPhase::Provisioning { message } => message.clone(),
                _ => "Connecting to Jcode Cloud…".into(),
            });
        }
        Some(issue.title())
    }

    fn connection_status(&self, problem: Option<connection_feedback::Notice>, t: &Theme) -> AnyElement {
        let (row, text) = if let Some(issue) = problem {
            (label(issue.title(), issue.color(t), 12.).text_center(), issue.spoken())
        } else if let Some(text) = self.connection_status_text() {
            (orb_row(text.clone(), t.text_muted), text)
        } else {
            return div().into_any_element();
        };
        row.id("connection-status")
            .debug_selector(|| "connection-status".into())
            .role(gpui::Role::Status).aria_label(text)
            .into_any_element()
    }

    fn activity(&self) -> Option<&'static str> {
        self.panel_activity(&self.session)
    }

    fn panel_activity(&self, session: &SessionState) -> Option<&'static str> {
        // Both visible review panels passed the live readiness check. A
        // computer seed can still have its original processing flag until
        // its own poll arrives. Keep ordinary panels and the map unchanged.
        if self.doom_scrolling() && !self.map.visible() {
            return None;
        }
        Self::activity_for(session)
    }

    fn jump_overlay() -> gpui::Div {
        div().absolute().left(px(14.)).right(px(14.)).bottom_0().flex().justify_center()
    }

    /// Floating transcript feedback shares a single face. Hit targets and
    /// backdrop measurements belong to the caller, not the pill's text.
    fn glass_pill(t: &Theme) -> gpui::Div {
        div().relative().min_w_0().max_w_full().min_h(px(26.))
            .px(px(10.)).py(px(4.)).gap(px(5.)).rounded_full()
            .flex().items_center().bg(glass::pill(t.surface)).shadow_sm()
            .child(crate::ink_border::ink_frame(999., t.border_focus.opacity(0.8)))
            .text_color(t.text_strong).text_size(crate::system::fs(11.))
            .line_height(crate::system::fs(16.))
    }

    fn jump_pill(status: String, t: &Theme, glass: &glass::Glass) -> gpui::Div {
        // Bias the visible face down, leaving the extra hit area above it
        // rather than extending it into the Git controls or composer.
        div()
            .min_h(px(44.)).max_w_full().min_w_0()
            .flex().items_end().justify_center().pb(px(4.))
            .child(
                Self::glass_pill(t)
                    .debug_selector(|| "jump-face".into())
                    .child(glass.jump_face())
                    .child(div().flex_none().child("↓"))
                    .child(div().min_w_0().truncate().child(status)),
            )
    }

    #[cfg(test)]
    fn jump_status_text(&self) -> String {
        self.jump_status_text_for(&self.session)
    }

    fn jump_status_text_for(&self, session: &SessionState) -> String {
        self.panel_jump_status(session, sidebar::now_ms()).0
    }

    /// Preview panels share the label but never start timers.
    fn panel_jump_status(&self, session: &SessionState, now: u64) -> (String, Option<u64>) {
        Self::jump_label(session, now, self.panel_activity(session))
    }

    #[cfg(test)]
    fn jump_status_at(session: &SessionState, now: u64) -> (String, Option<u64>) {
        Self::jump_label(session, now, Self::activity_for(session))
    }

    fn jump_label(session: &SessionState, now: u64, activity: Option<&str>) -> (String, Option<u64>) {
        let status = match activity {
            None if let Some(end) = session.turn_finished_at_ms.filter(|&ms| ms > 0 && ms <= now) => {
                let (age, next) = sidebar::time_ago_and_next(end, now);
                return (format!("Latest · {age}"), Some(next));
            }
            None => "Latest".into(),
            Some("thinking") => "Thinking".into(),
            Some("running tools") => {
                let call = session.transcript.last().and_then(|entry| {
                    entry.tool_calls.iter().find(|call| {
                        matches!(
                            call.status,
                            ToolStatus::StreamingInput | ToolStatus::Running
                        )
                    })
                });
                match call {
                    Some(call) => match crate::tool_summary::call_headline(call) {
                        Some(description) => format!("{} · {description}", call.name),
                        None => call.name.clone(),
                    },
                    None => "Running tools".into(),
                }
            }
            Some("responding") => "Responding".into(),
            Some(_) => "Working".into(),
        };
        (status, None)
    }

    fn activity_for(session: &SessionState) -> Option<&'static str> {
        if session.is_reasoning {
            return Some("thinking");
        }
        if !session.is_processing {
            return None;
        }
        let Some(last) = session
            .transcript
            .last()
            .filter(|e| e.role == Role::Assistant)
        else {
            return Some("working");
        };
        if last
            .tool_calls
            .iter()
            .any(|c| matches!(c.status, ToolStatus::StreamingInput | ToolStatus::Running))
        {
            return Some("running tools");
        }
        Some(if last.text.is_empty() {
            "working"
        } else {
            "responding"
        })
    }

    fn render_entry(
        &self,
        e: &TranscriptEntry,
        layout: &transcript_layout::Geometry,
        expanded_notices: &std::collections::HashSet<String>,
        visible: Option<&stream_presentation::Row>,
        session: &SessionState,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let _perf = crate::perf::span("transcript.entry_build");
        if let Some(notice) = crate::transcript_notice::for_entry(e) {
            return self.render_notice(
                notice,
                format!("notice-{}", e.id),
                crate::transcript_notice::expansion_key(e.id),
                expanded_notices,
                session.images_for(e.id),
                t,
                cx,
            );
        }
        if layout.key.photo_caption {
            return crate::markdown::render_illustrated(&e.text, t, None, vec![]);
        }
        self.render_regular_entry(e, layout, visible, session, t, cx)
    }

    fn render_live_notice(
        &self,
        notice: &jcode_mobile_core::session::Notice,
        expanded_notices: &std::collections::HashSet<String>,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut parsed =
            crate::transcript_notice::parse(&notice.message, true).unwrap_or_else(|| {
                crate::transcript_notice::Notice {
                    title: format!(
                        "Notification · {}",
                        notice.message.lines().next().unwrap_or("")
                    ),
                    detail: &notice.message,
                    glyph: "·",
                    swarm: false,
                }
            });
        if notice.kind == jcode_mobile_core::session::NoticeKind::Compaction {
            parsed.title = format!(
                "Compaction · {}",
                notice.message.lines().next().unwrap_or("")
            );
        }
        self.render_notice(
            parsed,
            format!("live-notice-{}", notice.id),
            format!("live-notice:{}", notice.id),
            expanded_notices,
            &[],
            t,
            cx,
        )
    }

    fn render_notice(
        &self,
        notice: crate::transcript_notice::Notice<'_>,
        id: String,
        key: String,
        expanded_notices: &std::collections::HashSet<String>,
        images: &[jcode_mobile_core::SessionImage],
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let expandable = !notice.swarm;
        let expanded = expandable && expanded_notices.contains(&key);
        let (token_label, token_color) = notice.badge(t);
        let header_id = id.clone();
        let selector = |part: &str| {
            if let Some(n) = id.strip_prefix("notice-") {
                format!("notice-{part}-{n}")
            } else {
                format!("{id}-{part}")
            }
        };
        let tokens_id = selector("tokens");
        let images_id = selector("images");
        let detail_id = selector("detail");
        return div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .id(SharedString::from(id.clone()))
                    .debug_selector(move || header_id.clone())
                    .flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(6.))
                    .text_size(crate::system::fs(12.))
                    .text_color(t.text_secondary)
                    .when(expandable, |row| row.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.stream_motion.release(&this.transcript_scroll);
                        this.follow = false;
                        if !this.expanded_notices.remove(&key) {
                            this.expanded_notices.insert(key.clone());
                        }
                        haptics::play(Haptic::Selection);
                        cx.notify();
                    })))
                    .child(
                        div()
                            .flex_none()
                            .text_color(t.text_muted)
                            .child(notice.glyph),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .debug_selector({
                                let id = id.clone();
                                move || format!("{id}-summary")
                            })
                            .child(notice.title),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(token_color)
                            .debug_selector(move || tokens_id.clone())
                            .child(token_label),
                    )
                    .when(expandable, |row| row.child(
                        div()
                            .flex_none()
                            .text_color(t.text_muted)
                            .child(if expanded { "▴" } else { "▾" }),
                    )),
            )
            // Images remain available even when the machine text is collapsed.
            .children(
                self.render_prompt_photos(images, t, cx)
                    .map(|photos| photos.debug_selector(move || images_id.clone())),
            )
            .when(expanded, |d| {
                d.child(
                    div()
                        .debug_selector(move || detail_id.clone())
                        .pl(px(13.))
                        .ink_left(t.border_focus)
                        .child(crate::markdown::render(notice.detail, t, crate::markdown::Source::Notice)),
                )
            })
            .into_any_element();
    }

    /// A queue position isn't a delivered turn. Keep its label until the real
    /// receipt arrives, but use the transcript's own text, gutter and photos.
    fn pending_card(
        position: impl Into<Option<usize>>,
        stage: &'static str,
        text: &str,
        photos: Option<gpui::Div>,
        t: &Theme,
    ) -> gpui::Div {
        use unicode_segmentation::UnicodeSegmentation;
        let text = jcode_mobile_core::session::user_prompt_text(text).unwrap_or_default().trim();
        let text = match text.grapheme_indices(true).nth(256) {
            Some((end, _)) => format!("{}…", &text[..end]),
            None => text.to_owned(),
        };
        pinned_prompt::card(position.into(), Some(stage), text, photos, t).flex_none().min_w_0()
    }

    fn render_regular_entry(
        &self,
        e: &TranscriptEntry,
        layout: &transcript_layout::Geometry,
        visible: Option<&stream_presentation::Row>,
        session: &SessionState,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let prompt_n = layout.prompt;
        let images = session.images_for(e.id);
        match e.role {
            Role::User if e.is_queued => {
                let id = e.id;
                let active = std::ptr::eq(session, &self.session);
                let rejected = session.rejection(id);
                let ready = active && self.cloud_swipe_ready(id);
                let stage = if rejected.is_some() { "Not sent" }
                    else if session.interrupt_unconfirmed(id) { "Delivery unconfirmed" }
                    else if session.recalling_interrupt(id) { "Taking back…" }
                    else if ready || !active { "Queued" } else { "Submitted" };
                Self::pending_card(
                    prompt_n,
                    stage, &e.text, self.render_prompt_photos(images, t, cx), t,
                )
                .debug_selector(move || format!("cloud-queued-{id}"))
                .when_some(rejected, |row, reason| {
                    row.child(self.edit_rejected_prompt(id, reason, active, t, cx))
                })
                .when(ready, |row| self.swipe_to_recall(row, queue_swipe::Source::Cloud(id), t, cx))
                .into_any_element()
            }
            Role::User => pinned_prompt::card(
                prompt_n,
                None,
                pinned_prompt::caption(&e.text, images)
                    .map_or_else(|| e.text.trim().to_owned(), |text| text.into_owned()),
                self.render_prompt_photos(images, t, cx),
                t,
            )
            .into_any_element(),
            Role::System | Role::Swarm => label(e.text.clone(), t.text_muted, 12.).into_any_element(),
            Role::Assistant => {
                let mut col = div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(transcript_layout::TOOL_GAP));
                let reasoning = visible.map_or(e.reasoning.as_str(), |row| {
                    &e.reasoning[..row.reasoning_len]
                });
                let text = visible.map_or(e.text.as_str(), |row| &e.text[..row.text_len]);
                if !reasoning.is_empty() {
                    col = col.child(match visible {
                        Some(row) => crate::markdown::render_reasoning_streaming(
                            reasoning,
                            t,
                            row.reasoning_fade,
                        ),
                        None => crate::markdown::render_reasoning(reasoning, t),
                    });
                }
                col = col.children(self.tool_rows(layout.key, &e.tool_calls, t));
                if !images.is_empty() {
                    let photos = self.render_assistant_photos(images, t, cx);
                    col = col.child(crate::markdown::render_illustrated(
                        text, t, visible.map(|row| row.text_fade), photos,
                    ));
                } else if !text.is_empty() {
                    let body = match visible {
                        Some(row) => crate::markdown::render_streaming(text, t, row.text_fade),
                        None => crate::markdown::render(text, t, crate::markdown::Source::Reply),
                    };
                    col = col.child(div().pt(px(4.)).child(body));
                }
                col.into_any_element()
            }
        }
    }

    /// Inert tool history. The headline yields to changes and output tokens, and
    /// the trailing column stays aligned even when there's no headline.
    fn tool_line(&self, call: &jcode_mobile_core::ToolCall, t: &Theme) -> AnyElement {
        let (glyph, color) = match &call.status {
            ToolStatus::StreamingInput | ToolStatus::Running => {
                (spinner_glyph(self.spinner_step), t.warning)
            }
            ToolStatus::Unknown => ("·", t.text_muted),
            ToolStatus::Succeeded => ("✓", t.ok),
            ToolStatus::Failed(_) => ("✗", t.error),
        };
        let headline = crate::tool_summary::call_headline(call);
        div()
            .debug_selector({
                let id = call.id.clone();
                move || format!("tool-{id}")
            })
            .flex()
            .w_full()
            .min_w_0()
            .flex_none()
            .h(transcript_layout::tool_header_height())
            .line_height(transcript_layout::tool_header_height())
            .items_center()
            .gap(px(6.))
            .text_size(crate::system::fs(12.))
            .child(div().flex_none().text_color(color).child(glyph))
            .child(
                div().min_w_0().max_w(px(104.)).truncate()
                    .text_color(t.text).child(call.name.clone()),
            )
            .child(
                div().flex_1().min_w_0().truncate().text_color(t.text_secondary)
                    .when_some(headline, |d, text| d.debug_selector({
                        let id = call.id.clone();
                        move || format!("tool-headline-{id}")
                    }).child(format!("· {text}"))),
            )
            .children(tool_changes::metrics(call, t, self.content_width()))
            .into_any_element()
    }

    fn usable_height(&self, window: &Window) -> f32 {
        let height = self.device.map_or(f32::from(window.viewport_size().height), |(_, h)| h);
        let (top, base) = if self.device.is_some() {
            (self.safe.top, self.safe.bottom)
        } else {
            let safe = window.window_insets().safe_area;
            (f32::from(safe.top), f32::from(safe.bottom))
        };
        (height - top - base - self.kb_lift).max(0.)
    }

    fn chat_height(&self, window: &Window) -> f32 {
        (self.usable_height(window) - 48.).max(0.)
    }

    /// Phone editor with session-specific route and execution metadata.
    fn render_composer(
        &self,
        feedback: Option<connection_feedback::Placement>,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.render_composer_for(
            &self.session,
            &self.composer,
            &self.attach.pending,
            None,
            feedback,
            t,
            window,
            cx,
        )
    }

    fn render_composer_for(
        &self,
        session: &SessionState,
        composer: &Entity<TextInput>,
        pending: &[jcode_mobile_core::SessionImage],
        preview_tab: Option<u64>,
        feedback: Option<connection_feedback::Placement>,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let preview = preview_tab.is_some();
        let editable = (!preview && self.voice.sending()).then(|| self.unreserved_attachments());
        let pending = editable.as_deref().unwrap_or(pending);
        let tab = preview_tab.unwrap_or(self.active_tab);
        let computer = self.computer_session(tab);
        let hosted_view = self.shows_native_context(tab);
        let local = session.computer_draft.is_some() || computer.is_some();
        let hosted = computer.and_then(|_| self.native_status_for(session));
        // Removing media cannot resolve an earlier tool or a pending check.
        let text_only = hosted.is_some_and(|status| status.ready()) && !pending.is_empty();
        let moving_to_cloud = local
            && session
                .session_id
                .as_deref()
                .is_some_and(|id| self.local_transfer_in_flight(id));
        let processing = session.is_processing;
        let sleeping = !local && session.phase == ConnectionPhase::Sleeping;
        let attaching = !preview && self.attaching_media();
        let delivery = local.then(|| self.local_delivery_status(session)).flatten();
        let ready = !attaching && !text_only
            && session.session_id.is_some()
            && if local {
                self.local_chat_ready(session)
                    && (!self.offline || session.phase == ConnectionPhase::Connected)
            } else {
                sleeping || session.phase == ConnectionPhase::Connected
            };
        let cloud_failover = ready && local && self.local_chat_cloud_failover(session);
        let has_text = !composer.read(cx).text().trim().is_empty() || !pending.is_empty();
        let focused = !preview && composer.read(cx).is_focused(window);
        let send_enabled = !self.phone_offline() && ready && (has_text || sleeping);
        // GPUI can synthesize both mouse events on lift. If verification
        // lands while a finger is on disabled Send, it isn't a new tap.
        // This timestamp lives only for consecutive enabled editor frames.
        let first_prompt = !preview && session.selected_repo.is_some() && session.transcript.is_empty();
        let enabled_at = (first_prompt && send_enabled).then(|| {
            *window.use_keyed_state(("repo-send", tab), cx, |_, _| std::time::Instant::now()).read(cx)
        });
        // A six-line draft must not grow through the software keyboard on
        // compact phones. Keep the draft intact and let TextInput scroll its
        // caret within a viewport-sized number of visible lines instead.
        let available = self.chat_height(window);
        let compact = self.keyboard_up && available < 240.;
        let line_height = f32::from(crate::system::fs(20.));
        // Reserve composer chrome and metadata before budgeting visible rows.
        // The phone can play the original movie, but direct Cloud has no
        // submitting computer for video reads. Disclose what leaves the phone
        // before Send, including on a sleeping tab or a parked preview.
        let video_frames = (cfg!(any(target_os = "ios", target_os = "android")) || (cfg!(target_os = "linux") && self.offline))
            && !local && session.cloud_workspace() == Workspace::Execution
            && pending.iter().any(|item| item.is_video());
        let tray = if pending.is_empty() { 0. } else { 64. }
            + if video_frames { line_height } else { 0. };
        let choosing = !preview && self.attach.menu;
        // The attachment icons share the repository row. Only reserve the
        // extra height for their touch targets, not a separate toolbar.
        let menu = if choosing { (44. - git_info::summary_height()).max(0.) } else { 0. };
        // The repository and metadata rows include their touch padding.
        // Adding Git beside the folder never takes a line from the editor.
        let gap = if compact { 1. } else { 2. };
        // Activity and usage share the single metadata line. A report arriving
        // or expiring must not move the editor or change the draft's line limit.
        let context_height = git_info::summary_height() + composer_context::line_height() + 4. * gap;
        // Reserve both the full button targets and the bare input’s 10pt
        // insets on the first frame after a Dynamic Type change.
        let editor_height = (line_height + 20.).max(COMPOSER_BUTTON_SIZE);
        let gutter = 12.;
        let input_gap = 4.;
        let row_width = self.content_width() - 2. * gutter;
        // Reserve one full touch target above the editor for the compact
        // warning and retry. Don't repeat the connecting note underneath it.
        let (problem, panel) = match feedback {
            Some(connection_feedback::Placement::Docked(issue)) => (Some(issue), false),
            Some(connection_feedback::Placement::Panel(_) | connection_feedback::Placement::Opening) => (None, true),
            None => (None, false),
        };
        // Use one fixed-height slot from submission through acknowledgment.
        // Only a different action (such as a transfer) needs a separate note.
        let awaiting_receipt = local && self.awaiting_message_receipt(tab);
        let separate_delivery = local && !compact && !awaiting_receipt && self.pending_computer_delivery(tab);
        let show_note = hosted.is_some() || delivery.is_some()
            || !ready && (attaching || (!panel && (problem.is_none() || separate_delivery)));
        let reserve = editor_height + context_height + if panel && self.keyboard_up { 44. } else { 0. }
            + if show_note { line_height + gap } else { 0. } + tray + menu;
        // In a very short landscape keyboard viewport, keep the editable
        // line, send button and routing warning ahead of the repository.
        let show_repository = choosing || !compact || available >= reserve;
        let plan_space = if self.keyboard_up && session.todo_state.as_ref().is_some_and(|s| !s.todos.is_empty()) {
            48.
        } else { 0. };
        let spare = available - reserve - plan_space;
        let camera_height = if choosing {
            self.attach.viewfinder_height(row_width, available, spare)
        } else {
            0.
        };
        let spare = spare - camera_height;
        let max_lines = (spare / line_height).floor().clamp(1., 6.) as usize;
        let voice_hint = (!preview && self.show_voice_hint()).then(|| {
            crate::voice_visual::PullHint::fit(row_width - 2. * (COMPOSER_BUTTON_SIZE + input_gap))
        });
        let input = composer.read(cx);
        if input.visible_lines != Some(max_lines) || input.voice_hint != voice_hint {
            composer.update(cx, |input, cx| {
                input.visible_lines = Some(max_lines);
                input.voice_hint = voice_hint;
                cx.notify();
            });
        }
        let badge = problem.filter(|_| self.keyboard_up || (show_repository && !choosing));
        let (repository, metadata) = self.render_composer_context(
            session, computer, preview_tab, cloud_failover, hosted_view, badge, show_repository, t, window, cx,
        );
        let repository = if choosing {
            div().flex_none().w_full().flex().items_center().gap(px(attachments::ACTION_GAP))
                .child(div().flex_1().min_w_0().child(repository))
                .child(self.attachment_actions(t, cx))
        } else {
            repository
        };
        div()
            .id("chat-composer")
            .children(self.render_attachment_tray(pending, preview, t, cx))
            .when(video_frames, |d| d.child(
                label("Cloud gets video frames only, no audio", t.text_secondary, 11.)
                    .debug_selector(|| "video-frames-disclosure".into())
                    .px(px(4.)).min_w_0().flex_none()
            ))
            .debug_selector(move || {
                if preview {
                    "preview-chat-composer"
                } else {
                    "chat-composer"
                }
                .into()
            })
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .gap(px(gap))
            .px(px(gutter))
            .py(px(gap))
            .relative()
            .bg(glass::editor(t.background))
            .when_some(
                if preview
                    || self.voice.auto_send
                    || self.feel.voice_gesture.active()
                    || self.feel.voice_gesture.pull > 0.5
                {
                    None
                } else {
                    self.voice.status()
                },
                |d, status| {
                    d.child(
                        label(status, t.text_muted, 10.5)
                            .debug_selector(|| "voice-status".into())
                            .px(px(8.)),
                    )
                },
            )
            .when(!preview && local, |d| d.children(self.local_review_control(t, cx)))
            .when(!preview && session.has_recalled_prompt(), |d| d.child(self.recalled_control(t, cx)))
            .when(show_note, |d| {
                // Allow for the frame, status insets and 0.6em mono advance.
                let cells = ((self.content_width() - 40.) / (0.6 * f32::from(crate::system::fs(10.5)))) as usize;
                d.child(
                    label(
                        if attaching && self.attach.holding_video() {
                            "Release to attach video"
                        } else if attaching {
                            "Preparing attachment…"
                        } else if hosted.is_some() && moving_to_cloud {
                            "Creating separate Cloud copy…"
                        } else if text_only {
                            const REMOVE: &str = "Serverless accepts text only. Remove attachments.";
                            if cells < REMOVE.len() { "Remove attachments" } else { REMOVE }
                        } else if moving_to_cloud {
                            "Moving session to cloud…"
                        } else if let Some(status) = delivery.as_deref() {
                            status
                        } else if let Some(status) = hosted {
                            status.composer_label(cells)
                        } else if self.phone_offline() {
                            "Phone offline. Draft kept."
                        } else if awaiting_receipt {
                            "Delivery pending"
                        } else if session.computer_draft.is_some() && matches!(session.phase, ConnectionPhase::Provisioning { .. }) {
                            "Starting session… You can keep typing."
                        } else if session.computer_draft.is_some() && session.selected_repo.is_some() {
                            "Not connected. Draft kept."
                        } else if local && session.phase == ConnectionPhase::Connected {
                            "Waiting to send. Your draft stays here."
                        } else if local && matches!(session.phase, ConnectionPhase::Provisioning { .. }) {
                            "Checking session…"
                        } else if local {
                            "Computer sync unavailable. Your draft stays here."
                        } else if matches!(
                            session.phase,
                            ConnectionPhase::Failed { .. } | ConnectionPhase::Disconnected | ConnectionPhase::Reconnecting { .. }
                        ) {
                            "Cloud not ready. Draft kept."
                        } else {
                            "Connecting… Keep typing."
                        }.to_owned(),
                        if hosted.is_some() { t.text_secondary } else { t.text_muted },
                        10.5,
                    )
                    .when(problem.is_none(), |d| d.debug_selector(|| "composer-connection-status".into()))
                    .truncate()
                    .px(px(8.)),
                )
            })
            .when(
                !preview && local && self.local_delivery_uncertain(session),
                |d| {
                    d.child(
                        outline_button(
                            "local-delivery-checked",
                            "I checked the computer. Allow another message",
                            true,
                            t,
                        )
                        .on_click(
                            cx.listener(|this, _, _, cx| this.acknowledge_local_delivery(cx)),
                        ),
                    )
                },
            )
            .children(self.tray_viewfinder(camera_height, t, cx))
            .children(problem.filter(|_| badge.is_none()).map(|p| p.render_pill(self, self.content_width() - 24., preview, t, cx).1))
            .when(show_repository, |d| d.child(repository))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(input_gap))
                    .min_h(px(editor_height))
                    .relative()
                    .rounded(px(editor_height / 2.))
                    .bg(with_alpha(t.background, 0.28))
                    .when(!preview, |d| d.child(self.composer_recorder()))
                    .child(crate::ink_border::ink_frame(
                        editor_height / 2.,
                        if focused { t.text } else { t.text_muted },
                    ))
                    .child(
                        round_button("attach-photo", if choosing { "×" } else { "+" }, t.text_secondary, !preview && (choosing || !hosted_view), t)
                            .a11y_button(if choosing { "Close attachments" } else { "Add attachment" })
                            .when(!preview && (choosing || !hosted_view), |d| {
                                d.on_click(
                                    cx.listener(|this, _, _, cx| this.toggle_attach_menu(cx)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id("composer-input")
                            .debug_selector(move || {
                                if preview {
                                    "preview-composer-input"
                                } else {
                                    "composer-input"
                                }
                                .into()
                            })
                            .flex_1()
                            .min_w_0()
                            .child(composer.clone()),
                    )
                    .child(
                        if !preview
                            && (self.voice.busy
                                || self.voice.starting
                                || self.voice.recording.is_some()
                                || self.voice.sending())
                        {
                            // Reuse the existing send slot. Never insert rows during a voice pull.
                            round_button("cancel-dictation", "×", t.error, true, t)
                                .a11y_button("Discard voice recording")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    haptics::play(Haptic::Light);
                                    this.cancel_voice_animated(cx);
                                    cx.notify();
                                }))
                        } else if processing && !has_text && !local {
                            round_button("stop", "■", t.error, ready, t)
                                .a11y_button("Stop response")
                                .when(ready, |d| {
                                    d.on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
                                })
                        } else {
                            round_button(
                                "send",
                                if sleeping && !has_text { "↻" } else { "↑" },
                                t.text_strong,
                                send_enabled,
                                t,
                            )
                            .a11y_button(if attaching {
                                "Preparing attachment"
                            } else if self.phone_offline() {
                                "Phone offline. Your draft stays here."
                            } else if text_only {
                                "Remove attachments to send on serverless"
                            } else if let Some(status) = hosted {
                                if status.ready() { "Send in this serverless chat" } else { status.label() }
                            } else if awaiting_receipt && !ready {
                                "Waiting for delivery confirmation"
                            } else if !ready {
                                "Waiting for connection"
                            } else if sleeping && !has_text {
                                "Resume workspace"
                            } else if cloud_failover {
                                "Continue in cloud"
                            } else if local {
                                "Send to computer"
                            } else if processing {
                                "Queue follow-up"
                            } else {
                                "Send message"
                            })
                            .when(focused && first_prompt, |d| {
                                d.on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                                    let pressed = cx.try_global::<crate::platform::PanInput>()
                                        .and_then(crate::platform::PanInput::tap_started);
                                    if !send_enabled || pressed.zip(enabled_at).is_some_and(|(down, at)| down < at) {
                                        window.prevent_default();
                                        cx.stop_propagation();
                                    }
                                })
                            })
                            .when(send_enabled, |d| {
                                d.on_click(cx.listener(move |this, _, _, cx| {
                                    let pressed = cx.try_global::<crate::platform::PanInput>()
                                        .and_then(crate::platform::PanInput::tap_started);
                                    let since = this.feel.recalled_at.max(enabled_at);
                                    if pressed.zip(since).is_none_or(|(down, at)| down >= at) {
                                        this.send_draft(cx);
                                    }
                                }))
                            })
                        },
                    ),
            )
            .child(metadata)
    }

    /// Bottom sheet listing every model route, grouped by model. Tapping one
    /// switches the session to that model on that provider.
    fn render_model_picker(&self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        use jcode_mobile_core::routes::{method_label, route_spec};
        let current_model = self.session.model_name.clone().unwrap_or_default();
        let current_provider = self.session.provider_name.clone().unwrap_or_default();
        let mut rows = div().flex().flex_col().gap(px(2.));
        let mut last_model = String::new();
        let routes = &self.session.routes;
        if routes.is_empty() {
            // Older servers: only bare model names.
            for (i, m) in self.session.available_models.iter().enumerate() {
                let spec = m.clone();
                let selected = *m == current_model;
                rows = rows.child(
                    picker_row(("bare", i), m.clone(), String::new(), selected, true, t).on_click(
                        cx.listener(move |this, _, _, cx| this.pick_model(spec.clone(), cx)),
                    ),
                );
            }
        }
        for (i, r) in routes.iter().enumerate() {
            if r.model != last_model {
                last_model = r.model.clone();
                rows = rows.child(
                    label(r.model.clone(), t.text_strong, 13.)
                        .pt(px(10.))
                        .pb(px(2.))
                        .px(px(4.)),
                );
            }
            let spec = route_spec(r);
            let selected =
                r.model == current_model && r.provider.eq_ignore_ascii_case(&current_provider);
            let detail = [
                method_label(r),
                if r.available { "" } else { r.detail.as_str() },
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
            let row = picker_row(
                ("route", i),
                r.provider.clone(),
                detail,
                selected,
                r.available,
                t,
            );
            rows = rows.child(if r.available {
                row.on_click(cx.listener(move |this, _, _, cx| this.pick_model(spec.clone(), cx)))
            } else {
                row
            });
        }
        let empty = routes.is_empty() && self.session.available_models.is_empty();
        div()
            // The modal owns its whole backdrop. Otherwise a row can close
            // the sheet and the same click can reopen it via metadata below.
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .bg(gpui::black().opacity(self.feel_backdrop()))
            .child(
                div()
                    .id("picker-dismiss")
                    .debug_selector(|| "model-dismiss".into())
                    .flex_1()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.feel_close_sheet();
                        cx.notify()
                    })),
            )
            .child(
                div()
                    .relative()
                    .top(px(self.feel_sheet_offsets().0))
                    .left(px(self.feel_sheet_offsets().1))
                    .mb(px(-self.feel_sheet_offsets().2))
                    .child(self.feel_sheet_recorder())
                    .flex()
                    .flex_col()
                    .max_h(px(520.))
                    .bg(t.background)
                    .rounded_t(px(18.))
                    .ink_top(t.text_muted)
                    .pt(px(8.))
                    .pb(px(12.))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .justify_center()
                            .child(div().w(px(36.)).h(px(5.)).rounded_full().bg(t.text_muted)),
                    )
                    .child(label("Model", t.text_strong, 16.).px(px(16.)).pt(px(8.)))
                    .child(
                        div()
                            .id("picker-list")
                            .debug_selector(|| "model-picker-list".into())
                            .flex_1()
                            .overflow_y_scroll()
                            .px(px(12.))
                            .pb(px(8.))
                            .child(if empty {
                                let message = if let Some(issue) = self.link_notice(self.active_tab, &self.session)
                                    && issue.kind != connection_feedback::Kind::Connecting
                                {
                                    issue.spoken()
                                } else if matches!(self.session.phase, ConnectionPhase::Failed { .. }) {
                                    "Cloud connection failed. Reconnect to load models.".to_owned()
                                } else if connection_feedback::slow_wait(("models-wait", self.session.connection_epoch), window, cx) {
                                    "Models are slow to load. Check your connection.".to_owned()
                                } else {
                                    "Loading models…".to_owned()
                                };
                                label(message, t.text_secondary, 13.)
                                    .whitespace_normal().p(px(8.))
                                    .into_any_element()
                            } else {
                                rows.into_any_element()
                            }),
                    ),
            )
            .into_any_element()
    }

    fn pick_model(&mut self, spec: String, cx: &mut Context<Self>) {
        self.model_picker = false;
        let current = self.session.model_name.as_deref();
        let unchanged = if self.session.routes.is_empty() {
            current == Some(spec.as_str())
        } else {
            self.session.routes.iter().any(|route| {
                Some(route.model.as_str()) == current
                    && self
                        .session
                        .provider_name
                        .as_deref()
                        .is_some_and(|provider| route.provider.eq_ignore_ascii_case(provider))
                    && jcode_mobile_core::routes::route_spec(route) == spec
            })
        };
        if !unchanged {
            haptics::play(Haptic::Selection);
        }
        self.send(|id| Request::SetModel { id, model: spec });
        cx.notify();
    }

    fn settings_machine_label(&self) -> String {
        if self.is_local_chat() {
            self.local_chat_host()
                .filter(|host| !host.trim().is_empty())
                .unwrap_or("Your computer")
                .to_owned()
        } else if self.execution_session() {
            "On-demand workspace".to_owned()
        } else {
            "jcode-cloud".to_owned()
        }
    }

    fn render_settings(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.session;
        let info = [
            (
                "Account",
                self.account.as_ref().and_then(|a| a.email.clone()),
            ),
            ("Machine", Some(self.settings_machine_label())),
            ("Version", s.server_version.clone()),
            ("Model", s.model_name.clone()),
            ("Provider", s.provider_name.clone()),
            ("Session", s.session_id.clone()),
            (
                "Tokens",
                Some(format!("↑{} ↓{}", s.token_input, s.token_output)),
            ),
        ];
        let apple_link = self.render_apple_link(cx);
        let machine = self.render_cloud_machine(t, cx);
        let default_dir = self.render_default_dir(t, cx);
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(48.))
                    .px(px(14.))
                    .bg(t.background)
                    .child(
                        div()
                            .id("back").debug_selector(|| "back".into()).a11y_button("Back")
                            .cursor_pointer()
                            .text_color(t.text_strong)
                            .text_size(crate::system::fs(13.))
                            .child("‹ back")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.feel_back();
                                cx.notify()
                            })),
                    )
                    .child(div().flex_1().flex().justify_center().child(label("settings", t.text_strong, 13.)))
                    .child(div().w(px(48.))),
            )
            .child(
                div().id("settings").flex_1().overflow_y_scroll().child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(14.))
                        .p(px(16.))
                        .child(outline_button("gesture-guide", if self.gesture_guide_open { "Hide gesture guide" } else { "Show gesture guide" }, true, t)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.gesture_guide_open = !this.gesture_guide_open;
                                cx.notify();
                            })))
                        .when(self.gesture_guide_open, |d| d.child(
                            gesture_map(t)
                        ))
                        .child(div().flex().flex_col().gap(px(8.)).children(info.into_iter().map(|(k, v)| {
                            div()
                                .flex()
                                .justify_between()
                                .gap(px(12.))
                                .text_size(crate::system::fs(12.))
                                .child(div().flex_none().text_color(t.text_muted).child(k))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(t.text)
                                        .child(v.unwrap_or_else(|| "—".into())),
                                )
                        })))
                        .child(ink_divider(t.border))
                        .child(default_dir)
                        .when(private_firefox::available(), |panel| panel.child(
                            outline_button("private-firefox", "Private Firefox", true, t)
                                .on_click(cx.listener(|this, _, _, cx| this.private_firefox(None, cx))),
                        ))
                        .child(self.render_opening_tab(t, cx))
                        .child(self.render_ring_setting(t, cx))
                        // Bluetooth is iPhone only. The offline preview shows the same row for review.
                        .when(self.offline || cfg!(any(target_os = "ios", test)), |d| d.child(self.render_wearables_setting(t, cx)))
                        .when(
                            cfg!(target_os = "ios")
                                || (cfg!(target_os = "linux") && self.offline && self.device.is_some()),
                            |d| d.child(self.render_dictation_settings(t, cx)),
                        )
                        .child(ink_divider(t.border))
                        .child(outline_button("new", "New session", true, t).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.new_tab(cx);
                                this.screen = Screen::Chat;
                            },
                        )))
                        .child(outline_button("clear", "Clear conversation", !self.is_local_chat(), t).on_click(cx.listener(
                            |this, _, _, cx| {
                                if this.is_local_chat() { return; }
                                haptics::play(Haptic::Rigid);
                                this.session.apply_intent(LocalIntent::ClearedConversation);
                                this.sync_turn_keepalive();
                                this.send(|id| Request::Clear { id });
                                this.screen = Screen::Chat;
                                cx.notify()
                            },
                        )))
                        .when(self.is_local_chat(), |d| d.child(label(
                            "To clear this conversation, use Jcode on your computer.", t.text_muted, 11.,
                        )))
                        .child(machine)
                        .children(apple_link)
                        .when(self.shows_privacy_policy(), |d| {
                            d.when(self.ai_sharing.is_some() || self.offline, |d| {
                                d.child(self.render_reports_choice(t, cx))
                            })
                                .child(privacy::policy_button(t))
                                .child(label(privacy::WITHDRAW, t.text_secondary, 12.)
                                    .id("sharing-withdrawal")
                                    .whitespace_normal()
                                    .role(gpui::Role::Label).aria_label(privacy::WITHDRAW))
                        })
                        .child(
                            outline_button("sign-out", "Sign out", true, t)
                                .text_color(t.error)
                                .a11y_text_button()
                                .on_click(cx.listener(|this, _, _, cx| this.sign_out(cx))),
                        )
                        .child(self.render_account_deletion(t, cx)),
                ),
            )
            .into_any_element()
    }
}

fn picker_row(
    id: (&'static str, usize),
    title: String,
    detail: String,
    selected: bool,
    available: bool,
    t: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(gpui::ElementId::NamedInteger(id.0.into(), id.1 as u64))
        .debug_selector(move || format!("model-row-{}-{}", id.0, id.1))
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(10.))
        .when(selected, |d| d.bg(t.surface))
        .when(available, |d| d.cursor_pointer())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(label(
                    title,
                    if available { t.text } else { t.text_muted },
                    14.,
                ))
                .when(!detail.is_empty(), |d| {
                    d.child(label(detail, t.text_muted, 11.))
                }),
        )
        .when(selected, |d| d.child(label("✓", t.text_strong, 14.)))
}

const COMPOSER_BUTTON_SIZE: f32 = 44.;

fn round_button(
    id: &'static str,
    glyph: &'static str,
    fg: Hsla,
    enabled: bool,
    t: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .size(px(COMPOSER_BUTTON_SIZE))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .text_color(fg)
        .when(enabled, |d| d.cursor_pointer().active(|s| s.opacity(0.7)))
        .when(!enabled, |d| d.opacity(0.4))
        // Keep a 44-point touch target, but inset the painted circle. Fixed
        // vector geometry avoids font baseline drift and accessibility scaling
        // making the two actions appear different sizes.
        .child(
            div()
                .debug_selector(move || format!("{id}-circle"))
                .size(px(36.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .ink_border(999., t.text_muted)
                .child(
                    div()
                        .debug_selector(move || format!("{id}-icon"))
                        .size(px(20.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(20.))
                        .line_height(px(20.))
                        .child(match glyph {
                            "+" => crate::ink_border::ink_icon("icons/plus.svg", 20., 20., fg)
                                .into_any_element(),
                            "↑" => {
                                crate::ink_border::ink_icon("icons/arrow-up.svg", 20., 20., fg)
                                    .into_any_element()
                            }
                            _ => div().child(glyph).into_any_element(),
                        }),
                ),
        )
}

/// Thin overlay thumb showing transcript position. Hidden when nothing scrolls.
fn transcript_scrollbar(
    viewport: gpui::Pixels,
    max: gpui::Pixels,
    off: gpui::Pixels,
    t: &Theme,
) -> Option<gpui::Div> {
    let (vp, max, off) = (f32::from(viewport), f32::from(max), f32::from(off));
    if vp <= 0. || max <= 1. {
        return None;
    }
    let track = vp - 8.;
    let thumb = (track * vp / (vp + max)).clamp(28_f32.min(track), track);
    let top = 4. + (track - thumb) * (off / max).clamp(0., 1.);
    Some(
        div()
            .debug_selector(|| "transcript-scrollbar".into())
            .absolute()
            .right(px(2.))
            .top(px(top))
            .w(px(3.))
            .h(px(thumb))
            .rounded_full()
            .bg(t.text_muted.opacity(0.45)),
    )
}

/// The TUI's account router block: every routed account with what is left,
/// so a rate limit shows at a glance whether another account can carry on.
fn account_router_card(session: &SessionState, t: &Theme) -> gpui::Div {
    let now = sidebar::now_ms();
    let mut card = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(6.))
        .px(px(10.))
        .py(px(8.))
        .rounded(px(6.))
        .ink_border(6., with_alpha(t.text_muted, 0.3))
        .debug_selector(|| "account-router".into())
        .child(label("Account router", t.text_muted, 11.));
    if session.account_usage.is_empty() {
        card = card.child(label("No account usage reported yet", t.text_muted, 11.));
    }
    for mut row in session.account_usage.iter().cloned() {
        row.discard_expired(now);
        card = card.child(provider_accounts::account_row(&row, session.is_active_account(&row), now, t));
    }
    card
}

fn banner(msg: &str, tint: Hsla, t: &Theme) -> gpui::Div {
    // The reducer already replaced the wire message with an exact, safe detail.
    // Never re-parse arbitrary provider errors on the render path.
    let block = ProviderBlock::from_detail(msg);
    let (symbol, tint) = if block.is_some() {
        (ProviderBlock::SYMBOL, t.metric_colors().1)
    } else {
        ("✗", tint)
    };
    div()
        .w_full()
        .when(block.is_some(), |d| d.flex_none().min_h(px(44.)))
        .relative()
        .px(px(10.))
        .py(px(8.))
        .rounded(px(6.))
        .bg(with_alpha(tint, 0.06))
        .ink_border(6., with_alpha(tint, 0.3))
        .overflow_hidden()
        .child(label(symbol, tint, 12.).absolute().left(px(10.)).top(px(8.)))
        // Use block layout, not a flex text item: native GPUI can otherwise
        // reserve wrapped height while painting an intrinsic-width single line.
        .child(
            div().pl(px(20.))
                .when(block.is_some(), |d| d.child(
                    label(ProviderBlock::TITLE, tint, 13.)
                        .debug_selector(|| "provider-block-title".into())
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .w_full().whitespace_normal().mb(px(3.)),
                ))
                .child(label(msg.to_string(), t.text, 12.)
                    .debug_selector(|| "banner-text".into())
                    .w_full()
                    .whitespace_normal()),
        )
}

/// Logs a frame build that blows the budget badly enough to feel like a hang.
struct FrameTimer(std::time::Instant);

impl Drop for FrameTimer {
    fn drop(&mut self) {
        let build = self.0.elapsed();
        if build > std::time::Duration::from_millis(50) {
            jcode_mobile_core::timing::stage("ui slow frame build", build);
        }
    }
}

impl Render for MobileApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _perf = crate::perf::span("app.build");
        // Always-on: logs launch-to-first-render, tap-to-transcript-render and
        // slow (>50ms) frame builds to gpui.log via conn_timing.
        let _frame = FrameTimer(std::time::Instant::now());
        if std::mem::take(&mut self.first_frame_pending) {
            jcode_mobile_core::timing::stage(
                "app first render",
                jcode_mobile_core::timing::process_start().elapsed(),
            );
        }
        if let Some(elapsed) = self.take_transcript_open_latency() {
            jcode_mobile_core::timing::stage("ui open to transcript render", elapsed);
            jcode_mobile_core::timing::event(
                "ui transcript render",
                &format!("entries={}", self.session.transcript.len()),
            );
        }
        if self.screen == Screen::Chat {
            self.sync_review_stack(cx);
        }
        if !self.offline {
            let visible = self.session.session_id.clone().filter(|_| !self.review_is_empty());
            crate::notify::set_visible_session(visible);
        }
        self.system_tick(window, cx);
        self.sync_spinner_tick(cx);
        self.feel_prepare_voice(window, cx);
        self.park_camera_off_chat();
        if std::mem::take(&mut self.blur_on_render) {
            window.blur(cx);
            window.dismiss_virtual_keyboard();
        }
        // Real phone: UIKit safe-area insets. Preview: the faked device insets.
        if std::mem::take(&mut self.focus_code) {
            window.focus(&self.code.focus_handle(cx), cx);
        }
        // Preview: the simulated keyboard shows whenever a field is focused
        // (JCODE_MOBILE_KEYBOARD=1 forces it, =0 disables it).
        let focused_input = self.focused_text_input(window, cx);
        let kb_env = std::env::var("JCODE_MOBILE_KEYBOARD").ok();
        let sim_kb = self.device.is_some()
            && kb_env.as_deref() != Some("0")
            && (focused_input.is_some() || kb_env.is_some());
        let sim_keyboard_height = self
            .device
            .map_or(0., |(w, h)| crate::sim_keyboard::height_for_viewport(w, h));
        let (top, bottom) = if self.device.is_none() {
            let e = window.window_insets().effective();
            (f32::from(e.top), f32::from(e.bottom))
        } else {
            let kb = if sim_kb { sim_keyboard_height } else { 0. };
            (self.safe.top, self.safe.bottom.max(kb))
        };
        self.keyboard_up = f32::from(window.window_insets().ime.bottom) > 0. || sim_kb;
        // Ease the bottom inset instead of jumping, so the layout slides with
        // the keyboard (UIKit's own curve is ~250ms).
        let now = std::time::Instant::now();
        let dt = now.duration_since(self.inset_last).as_secs_f32().min(0.05);
        self.inset_last = now;
        let shown = match self.inset_anim {
            _ if crate::system::reduce_motion() => bottom,
            None => bottom,
            Some(v) => {
                let next = v + (bottom - v) * (1. - (-dt * 16.).exp());
                if (bottom - next).abs() < 0.5 {
                    bottom
                } else {
                    next
                }
            }
        };
        self.inset_anim = Some(shown);
        if shown != bottom {
            window.request_animation_frame();
        }
        let bottom = shown;
        let base = if self.device.is_none() {
            f32::from(window.window_insets().safe_area.bottom)
        } else {
            self.safe.bottom
        };
        self.kb_lift = (bottom - base).max(0.);
        if let Some(i) = &focused_input {
            self.kb_config = i.read(cx).config.clone();
        }
        // The simulated keyboard stays on screen while it slides away.
        let kb_visible = self.device.is_some() && bottom > self.safe.bottom + 0.5;
        let t = Theme::get(cx);
        let body = match self.screen {
            Screen::SignIn => self.render_sign_in(&t, window, cx),
            Screen::Chat => self.render_chat(&t, window, cx),
            Screen::Settings => self.render_settings(&t, cx),
        };
        let body = if let (Some(id), Screen::Chat) = (self.tab_menu, &self.screen) {
            div()
                .relative()
                .size_full()
                .flex()
                .flex_col()
                .child(body)
                .child(self.render_tab_menu(id, &t, cx))
                .into_any_element()
        } else {
            body
        };
        let body = if self.model_picker && matches!(self.screen, Screen::Chat) {
            div()
                .relative()
                .size_full()
                .flex()
                .flex_col()
                .child(body)
                .child(self.render_model_picker(&t, window, cx))
                .into_any_element()
        } else {
            body
        };
        let body = if self.dir_picker && matches!(self.screen, Screen::Chat) {
            div()
                .relative()
                .size_full()
                .flex()
                .flex_col()
                .child(body)
                .child(self.render_dir_picker(&t, cx))
                .into_any_element()
        } else {
            body
        };
        let body = self.feel_wrap(body, &t, window, cx);
        let body = self.render_session_map(body, &t, window, cx);
        let body = self.wrap_wide(body, &t, window, cx);
        self.drawer_insets = (top, base);
        let drawer = self.render_drawer(&t, window, cx);
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        let body = match &self.notification_demo {
            Some(demo) => {
                let short = self.device.is_some_and(|(_, h)| h - top - bottom < 210.);
                demo.render(body, self.safe, short, &t, cx)
            }
            None => body,
        };
        let viewer = self.render_draft_viewer(window, &t, cx);
        let viewing = viewer.is_some();
        let screen = div()
            .relative()
            .flex()
            .flex_col()
            .bg(if viewing { gpui::black() } else { t.background })
            .text_color(t.text)
            .font_family(FONT)
            .pt(px(top))
            .pb(px(bottom))
            .overflow_hidden()
            .capture_any_mouse_down(cx.listener(|this, _, _, _| this.keep_current_tab()))
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                this.keep_current_tab();
                if (cfg!(target_os = "android") || this.attach.viewer.is_some())
                    && event.keystroke.key == "escape"
                    && this.system_back(window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            // Tapping outside a field dismisses the keyboard, like iOS.
            .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
                window.blur(cx);
                window.dismiss_virtual_keyboard();
            })
            // Pinch to a chosen overview scale. Inline photos own their own pinches.
            .on_pinch(
                cx.listener(move |this, ev: &gpui::PinchEvent, _, cx| {
                    this.keep_current_tab();
                    if this.attach.viewer.is_none() {
                        this.session_map_pinch(ev, cx);
                    }
                }),
            )
            // Don't mount the chat's capture-phase gestures behind an open photo.
            .when(!viewing, |d| d.child(body).children(drawer))
            .children(viewer)
            // A software keyboard belongs above every app overlay, as UIKit
            // does. The drawer must not occlude its own search/transfer keys.
            .when(kb_visible, |d| {
                let this = cx.entity().downgrade();
                let on_key: std::rc::Rc<dyn Fn(crate::sim_keyboard::Key, &mut Window, &mut App)> =
                    std::rc::Rc::new(move |key, window, cx| {
                        this.update(cx, |this, cx| this.sim_key(key, window, cx))
                            .ok();
                    });
                d.relative().child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .h(px(sim_keyboard_height))
                        .bottom(px(bottom - sim_keyboard_height))
                        .child(crate::sim_keyboard::render(
                            &self.sim_kb,
                            &self.kb_config,
                            self.safe.bottom,
                            sim_keyboard_height,
                            on_key,
                            &t,
                        )),
                )
            });
        // Flush the authoritative surface list even if this frame no longer
        // has a chat (viewer, settings, sign-out or a covered transcript).
        let screen = screen.children(self.html.finish(self.html_unobstructed(), cx));
        // Dev hook (JCODE_MOBILE_FRAMELESS): bare screen for App Store screenshots.
        if self.device.is_some() && std::env::var_os("JCODE_MOBILE_FRAMELESS").is_some() {
            return screen.size_full().into_any_element();
        }
        let paint_cutout = self.safe.top >= 47.;
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        let paint_cutout = paint_cutout && !self.notification_demo.as_ref().is_some_and(|demo| demo.replaces_camera());
        match self.device {
            // Preview: an exact-size device screen centred in whatever window
            // the compositor gives us (tiling WMs ignore the requested size).
            Some((w, h)) => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::rgb(0x161616))
                .child(
                    screen
                        .relative()
                        .w(px(w))
                        .h(px(h))
                        .flex_none()
                        .rounded(px(48.))
                        .border_1()
                        .border_color(t.input_border)
                        .when(paint_cutout, |d| {
                            d.child(
                                // Only paint hardware inside its reserved safe area.
                                div()
                                    .absolute()
                                    .top(px(11.))
                                    .left(px(w / 2. - 63.))
                                    .w(px(126.))
                                    .h(px(36.))
                                    .rounded_full()
                                    .bg(gpui::black())
                                    .border_1()
                                    .border_color(t.border),
                            )
                        })
                        .when(self.safe.bottom >= 13., |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .bottom(px(8.))
                                    .left(px(w / 2. - 67.))
                                    .w(px(134.))
                                    .h(px(5.))
                                    .rounded_full()
                                    .bg(t.text),
                            )
                        })
                        // GPUI overflow clipping is rectangular, even on a
                        // rounded div. Paint the bezel last so drawers and
                        // sheets cannot leak into the preview's corners.
                        .child(preview_corner_mask())
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .rounded(px(48.))
                                .border_1()
                                .border_color(t.input_border),
                        ),
                )
                .into_any_element(),
            None => screen.size_full().into_any_element(),
        }
    }
}

/// The same polygon is used for painting and geometry regressions. No GPU or
/// screenshot acceptance is implied by inspecting these vertices.
fn preview_corner_polygon(
    bounds: gpui::Bounds<gpui::Pixels>,
    right: bool,
    bottom: bool,
) -> Option<[gpui::Point<gpui::Pixels>; 50]> {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    if !width.is_finite()
        || !height.is_finite()
        || width <= 0.
        || height <= 0.
        || !f32::from(bounds.origin.x).is_finite()
        || !f32::from(bounds.origin.y).is_finite()
    {
        return None;
    }
    let radius = 48_f32.min(width / 2.).min(height / 2.);
    Some(std::array::from_fn(|index| {
        let (x, y) = match index {
            0 => (0., 0.),
            1 => (radius, 0.),
            _ => {
                let angle = std::f32::consts::FRAC_PI_2 * (index - 1) as f32 / 48.;
                (radius * (1. - angle.sin()), radius * (1. - angle.cos()))
            }
        };
        bounds.origin
            + gpui::point(
                px(if right { width - x } else { x }),
                px(if bottom { height - y } else { y }),
            )
    }))
}

fn preview_corner_mask() -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            for (right, bottom) in [(false, false), (true, false), (false, true), (true, true)] {
                let Some(vertices) = preview_corner_polygon(bounds, right, bottom) else {
                    continue;
                };
                let mut path = gpui::PathBuilder::fill();
                path.move_to(vertices[0]);
                for vertex in &vertices[1..] {
                    path.line_to(*vertex);
                }
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, gpui::rgb(0x161616));
                }
            }
        },
    )
    .absolute()
    .inset_0()
}

impl MobileApp {
    /// Keep keyboard visibility, configuration, and keystroke routing on the
    /// same field inventory, including fields in transient overlays.
    fn focused_text_input(&self, window: &Window, cx: &App) -> Option<Entity<TextInput>> {
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        if let Some(demo) = &self.notification_demo && demo.reply.read(cx).is_focused(window) {
            return Some(demo.reply.clone());
        }
        [
            &self.email,
            &self.code,
            &self.composer,
            &self.drawer_search,
            &self.dir_input,
            &self.transfer_input,
            &self.default_dir_input,
        ]
        .into_iter()
        .find(|input| input.read(cx).is_focused(window))
        .cloned()
        .or_else(|| self.focused_rename_input(window, cx))
        .or_else(|| self.shortcut_input().filter(|i| i.read(cx).is_focused(window)).cloned())
        .or_else(|| {
            self.apple_link
                .as_ref()
                .and_then(|panel| panel.read(cx).focused_input(window, cx))
        })
    }

    /// A tap on the simulated keyboard, routed to the focused field.
    fn sim_key(
        &mut self,
        key: crate::sim_keyboard::Key,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::sim_keyboard::Key;
        let Some(input) = self.focused_text_input(window, cx) else {
            return;
        };
        match self.sim_kb.press(&key) {
            Some(Key::Char(c)) => input.update(cx, |t, cx| t.sim_insert(&c, window, cx)),
            Some(Key::Space) => input.update(cx, |t, cx| t.sim_insert(" ", window, cx)),
            Some(Key::Backspace) => input.update(cx, |t, cx| t.sim_backspace(window, cx)),
            Some(Key::Return) => {
                // "next" on the email field moves on like iOS, then sends the code.
                input.update(cx, |t, cx| t.sim_submit(cx));
            }
            _ => {}
        }
        cx.notify();
    }
}

pub fn init(cx: &mut App) {
    crate::system::install(cx);
    crate::text_input::bind_keys(cx);
}

#[cfg(test)]
mod monkey_tests {
    //! Headless random-gesture stress test. It drives the real MobileApp through
    //! gpui's test platform with mouse-to-touch emulation, so render-only APIs
    //! called from touch/scroll listeners panic here instead of on a phone.
    use super::*;
    use gpui::{
        Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
        ScrollDelta, ScrollWheelEvent, TestAppContext, point, px,
    };

    fn rng(seed: &mut u64) -> f32 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed % 10_000) as f32 / 10_000.
    }

    #[gpui::test]
    fn drafts_stay_with_their_tabs_and_return_when_active_tab_closes(cx: &mut TestAppContext) {
        cx.update(init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            MobileApp::new(
                SafeArea {
                    top: 47.,
                    bottom: 34.,
                },
                window,
                cx,
            )
        });
        view.update(cx, |app, cx| {
            let first = app.active_tab;
            app.composer
                .update(cx, |input, cx| input.set_text("First draft 👋", cx));
            app.park_active(cx);
            assert_eq!(app.composer.read(cx).text(), "");
            let second = app.next_tab;
            app.next_tab += 1;
            app.active_tab = second;
            app.tab_order.push(second);
            app.composer
                .update(cx, |input, cx| input.set_text("Second draft", cx));
            app.focus_tab(first, cx);
            assert_eq!(app.composer.read(cx).text(), "First draft 👋");
            app.focus_tab(second, cx);
            assert_eq!(app.composer.read(cx).text(), "Second draft");
            app.close_tab(second, cx);
            assert_eq!(app.active_tab, first);
            assert_eq!(app.composer.read(cx).text(), "First draft 👋");
            assert!(app.parked.is_empty());
        });
    }

    #[gpui::test]
    fn primary_touch_targets_fit_small_phones_and_offline_send_preserves_draft(
        cx: &mut TestAppContext,
    ) {
        cx.update(init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut app = MobileApp::new(
                SafeArea {
                    top: 20.,
                    bottom: 0.,
                },
                window,
                cx,
            );
            app.screen = Screen::Chat;
            app.session.phase = ConnectionPhase::Connecting;
            app.composer
                .update(cx, |input, cx| input.set_text("Keep this draft", cx));
            app
        });
        for (width, height) in [(320., 568.), (375., 667.), (390., 844.)] {
            view.update(cx, |app, cx| {
                app.device = Some((width, height));
                cx.notify();
            });
            cx.simulate_resize(gpui::size(px(width), px(height)));
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
            for selector in ["tab-0", "new-session", "send"] {
                let bounds = cx.debug_bounds(selector).expect("primary control rendered");
                assert!(
                    bounds.size.width >= px(44.) && bounds.size.height >= px(44.),
                    "{selector}: {bounds:?}"
                );
                assert!(
                    bounds.left() >= px(0.) && bounds.right() <= px(width),
                    "{selector}: {bounds:?}"
                );
            }
            let version = cx.debug_bounds("version-label").expect("empty chat version");
            assert!(version.left() >= px(16.) && version.right() <= px(width - 16.));
            assert!(version.size.height <= px(22.), "version wrapped: {version:?}");
            let send = cx.debug_bounds("send").unwrap();
            cx.simulate_click(send.center(), Modifiers::default());
            view.read_with(cx, |app, cx| {
                assert_eq!(app.composer.read(cx).text(), "Keep this draft");
                assert!(app.session.transcript.is_empty());
            });
        }
    }

    fn check_outside_tap_unfocuses_both_onboarding_fields(cx: &mut TestAppContext) {
        cx.update(init);
        for code_step in [false, true] {
            // A fresh window keeps this deterministic, independent of the
            // stress test's scroll momentum and pending multi-tap gestures.
            let (view, cx) = cx.add_window_view(|window, cx| {
                let mut app = MobileApp::new(
                    SafeArea {
                        top: 47.,
                        bottom: 34.,
                    },
                    window,
                    cx,
                );
                app.device = Some((390., 844.));
                app.login_token = code_step.then(|| "offline-test-token".to_string());
                app
            });
            cx.simulate_resize(gpui::size(px(390.), px(844.)));
            let input = view.read_with(cx, |app, _| {
                if code_step {
                    app.code.clone()
                } else {
                    app.email.clone()
                }
            });
            cx.update(|window, cx| {
                window.set_emulate_touch_from_mouse(true);
                window.focus(&input.focus_handle(cx), cx);
                window.draw(cx).clear(cx);
            });
            cx.simulate_click(point(px(10.), px(70.)), Modifiers::default());
            cx.update(|window, cx| {
                assert!(!input.read(cx).is_focused(window), "code_step={code_step}")
            });
        }
    }

    #[gpui::test]
    fn random_gestures_on_every_screen_do_not_panic(cx: &mut TestAppContext) {
        check_outside_tap_unfocuses_both_onboarding_fields(cx);
        cx.update(init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut app = MobileApp::new(
                SafeArea {
                    top: 47.,
                    bottom: 34.,
                },
                window,
                cx,
            );
            app.device = Some((390., 844.));
            app.synced = synced_sessions::State::fixture();
            app
        });
        cx.simulate_resize(gpui::size(px(390.), px(844.)));
        cx.update(|window, _| window.set_emulate_touch_from_mouse(true));
        cx.run_until_parked();
        let send = |input: PlatformInput, cx: &mut gpui::VisualTestContext| match input {
            PlatformInput::MouseDown(e) => cx.simulate_event(e),
            PlatformInput::MouseMove(e) => cx.simulate_event(e),
            PlatformInput::MouseUp(e) => cx.simulate_event(e),
            PlatformInput::ScrollWheel(e) => cx.simulate_event(e),
            _ => {}
        };
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        for (screen, code_step) in [
            (Screen::SignIn, false),
            (Screen::SignIn, true),
            (Screen::Chat, false),
            (Screen::Settings, false),
            (Screen::Chat, false),
        ] {
            view.update(cx, |app, cx| {
                app.screen = screen;
                app.drawer_open = matches!(app.screen, Screen::Chat);
                app.drawer_t = if app.drawer_open { 1. } else { 0. };
                app.login_token = code_step.then(|| "offline-test-token".to_string());
                if code_step {
                    app.email.update(cx, |input, cx| {
                        input.set_text(
                            "a-long-email-address-for-narrow-phone-layout@example.com",
                            cx,
                        )
                    });
                    app.focus_code = true;
                }
                cx.notify();
            });
            cx.run_until_parked();
            for _ in 0..150 {
                let p = point(px(rng(&mut seed) * 390.), px(rng(&mut seed) * 844.));
                let kind = rng(&mut seed);
                send(
                    PlatformInput::MouseDown(MouseDownEvent {
                        button: MouseButton::Left,
                        position: p,
                        modifiers: Modifiers::default(),
                        click_count: 1,
                        first_mouse: false,
                    }),
                    cx,
                );
                let mut end = p;
                if kind > 0.4 {
                    let (dx, dy) = ((rng(&mut seed) - 0.5) * 400., (rng(&mut seed) - 0.5) * 400.);
                    for s in 1..=6 {
                        end = point(p.x + px(dx * s as f32 / 6.), p.y + px(dy * s as f32 / 6.));
                        send(
                            PlatformInput::MouseMove(MouseMoveEvent {
                                position: end,
                                pressed_button: Some(MouseButton::Left),
                                modifiers: Modifiers::default(),
                            }),
                            cx,
                        );
                    }
                }
                send(
                    PlatformInput::MouseUp(MouseUpEvent {
                        button: MouseButton::Left,
                        position: end,
                        modifiers: Modifiers::default(),
                        click_count: 1,
                    }),
                    cx,
                );
                if kind > 0.85 {
                    send(
                        PlatformInput::ScrollWheel(ScrollWheelEvent {
                            position: end,
                            delta: ScrollDelta::Pixels(point(
                                px(0.),
                                px((rng(&mut seed) - 0.5) * 600.),
                            )),
                            ..Default::default()
                        }),
                        cx,
                    );
                }
            }
        }
    }
}

/// Keep source timestamps and commit IDs in diagnostics. Only an installed
/// bundle has a build number to match against TestFlight.
pub(crate) fn version_label() -> &'static str {
    static LABEL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    LABEL.get_or_init(|| {
        format_version_label(
            env!("CARGO_PKG_VERSION"),
            jcode_mobile_core::crash::testflight_ordinal(),
        )
    })
}

fn format_version_label(version: &str, ordinal: Option<u32>) -> String {
    let title = format!("Jcode version ({version}), dev");
    match ordinal {
        Some(number) => format!("{title} (#{number})"),
        None => title,
    }
}

/// JetBrains Mono advances 0.6 em per ASCII glyph. Respect Dynamic Type up
/// to the largest half-point size that fits the entire build number.
fn version_size(text: &str, available: f32) -> gpui::Pixels {
    let fit = (available - 2.) / (0.6 * text.len().max(1) as f32);
    crate::system::fs(12.).min(px((2. * fit).floor() / 2.)).max(px(1.))
}

#[test]
fn mobile_version_fits_one_line_with_the_testflight_ordinal() {
    let installed = format_version_label("0.1.0", Some(87));
    assert_eq!(installed, "Jcode version (0.1.0), dev (#87)");
    assert_eq!(format_version_label("0.1.0", Some(88)), "Jcode version (0.1.0), dev (#88)");
    assert_eq!(format_version_label("0.1.0", None), "Jcode version (0.1.0), dev");
    assert!(!version_label().contains(['\n', '+']));
    for scale in [1., 1.4, 2.] {
        let _settings = crate::system::settings_fixture(scale, true, false);
        for available in [248., 288., 358., 578.] {
            let size = f32::from(version_size(&installed, available));
            assert!(size >= 10. && (size * 0.6 * installed.len() as f32).ceil() <= available);
        }
        assert_eq!(version_size(&installed, 650.), crate::system::fs(12.));
    }
}

/// Full-area loading state: the spinning ink donut over a quiet caption.
pub(crate) fn loading_screen(
    caption: &'static str,
    t: &crate::theme::Theme,
    started: std::time::Instant,
    compact: bool,
) -> impl IntoElement {
    div()
        .debug_selector(|| "loading-screen".into())
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(14.))
        .when(!compact, |d| d.child(crate::donut::animated_donut(120., t.text_strong, started)))
        .child(label(caption, t.text_muted, 13.))
}
