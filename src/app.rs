//! Root view: owns the Jcode account, the live Cloud connection, and session
//! state, and switches between the sign-in, chat and settings screens.

use crate::ink_border::InkBorder;
use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::{
    AnyElement, App, Context, Entity, Hsla, ScrollHandle, SharedString, Window, div, prelude::*, px,
};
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
mod deep_link_glue;
#[path = "push_glue.rs"]
mod push_glue;
use a11y::A11yExt as _;
#[cfg(test)]
mod account_coverage;
mod account_profile;
mod apple_sign_in;
mod cloud_machine;
#[cfg(test)]
mod composer_coverage;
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
#[cfg(test)]
mod modal_ownership_coverage;
#[cfg(test)]
mod navigation_coverage;
mod new_session_overscroll;
mod niri_layout;
#[cfg(test)]
mod offline_tests;
#[cfg(test)]
mod open_latency_tests;
mod panel_preview;
#[cfg(test)]
mod performance_tests;
#[cfg(test)]
mod preview_geometry_coverage;
mod recent_dirs;
#[cfg(test)]
mod scroll_tests;
mod session_map;
mod sidebar;
mod startup_tabs;
mod startup_cloud;
#[cfg(test)]
mod simulator_keyboard_tests;
#[cfg(test)]
mod status_coverage;
mod stream_motion;
mod stream_presentation;
#[cfg(test)]
mod streaming_tests;
#[cfg(test)]
mod synced_render_tests;
mod synced_sessions;
mod todo_completion;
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

#[derive(Clone, Copy)]
enum SessionShortcut {
    Repo,
    Home,
}

impl SessionShortcut {
    fn label(self) -> &'static str {
        match self {
            Self::Repo => "New session in this repo",
            Self::Home => "New session in home",
        }
    }
}

enum SignInOutcome {
    Sent(String),
    Authenticated(Account),
}

pub struct MobileApp {
    /// Test instances never read credentials, connect, or change persistent state.
    offline: bool,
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
    startup_dismissed: std::collections::HashSet<String>,
    startup_cloud_seeded: bool,
    /// Tab ids in display order (includes `active_tab`).
    tab_order: Vec<u64>,
    /// Animated tab geometry per id, eased toward the desktop layout.
    tab_motion: std::collections::HashMap<u64, crate::tabs::TabGeometry>,
    tab_track_width: f32,
    tab_strip_scroll: ScrollHandle,
    tab_strip_anchor: Option<(u64, usize, u32)>,
    last_frame: std::time::Instant,
    transcript_scroll: ScrollHandle,
    todos_expanded: bool,
    expanded_completion: Option<u64>,
    scroll_perf_started: Option<std::time::Instant>,
    expanded_tools: std::collections::HashSet<String>,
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
    /// Horizontal swipe between tabs, like the desktop workspace pull.
    swipe: crate::swipe::Swipe,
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
    /// Dev hook (JCODE_MOBILE_SEND): message sent once connected.
    auto_send: Option<String>,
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
    /// Pull-to-open from the left zone of the chat: rightward travel (px)
    /// and its last event. See `sidebar.rs`.
    drawer_pull: Option<f32>,
    drawer_pull_last: Option<std::time::Instant>,
    /// Window position where the current chat pan began (phased touch platforms).
    pan_origin: Option<gpui::Point<gpui::Pixels>>,
    /// Start-screen suggestions list, which scrolls inside the pull area.
    suggestions_scroll: ScrollHandle,
    suggestions_shown: bool,
    /// Home screen fetched synced computer sessions once.
    home_synced_asked: bool,
    /// Drawer session search field.
    drawer_search: Entity<TextInput>,
    drawer_scroll: ScrollHandle,
    synced: synced_sessions::State,
    /// Pinch-out map of every live session (session_map.rs).
    map: session_map::State,
    /// Viewport height the map lays out against (set each frame).
    map_height: f32,
    transfer_input: Entity<TextInput>,
    /// Settings "Link existing Jcode account" panel (apple_sign_in.rs).
    apple_link: Option<Entity<apple_sign_in::AppleLinkPanel>>,
}

impl MobileApp {
    pub fn new(safe: SafeArea, window: &mut Window, cx: &mut Context<Self>) -> Self {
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
            TextInputEvent::Changed => cx.notify(),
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
            screen: Screen::SignIn,
            safe,
            device: None,
            store,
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
            startup_dismissed: Default::default(),
            startup_cloud_seeded: false,
            tab_order: vec![0],
            tab_motion: Default::default(),
            tab_track_width: 0.0,
            tab_strip_scroll: ScrollHandle::new(),
            tab_strip_anchor: None,
            last_frame: std::time::Instant::now(),
            transcript_scroll: ScrollHandle::new(),
            todos_expanded: false,
            expanded_completion: None,
            scroll_perf_started: None,
            expanded_tools: Default::default(),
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
            drawer_pull: None,
            drawer_pull_last: None,
            pan_origin: None,
            suggestions_scroll: ScrollHandle::new(),
            suggestions_shown: false,
            home_synced_asked: false,
            drawer_search,
            drawer_scroll: ScrollHandle::new(),
            synced: Default::default(),
            map: Default::default(),
            map_height: 844.,
            transfer_input,
            apple_link: None,
        };
        if !offline {
            app.install_push(cx);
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
            // Dev hook: JCODE_MOBILE_MAP=1 starts zoomed out, tabs spread over strips.
            if std::env::var_os("JCODE_MOBILE_MAP").is_some() {
                for (i, id) in app.tab_order.clone().into_iter().enumerate() {
                    app.map.set_row(id, i % 3);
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
                r#"{"plan":{"user_intention":"Bring the TUI pinned todo card to mobile"},"phases":[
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
        if self.offline {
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
        if self.offline || self.signing_in {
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
                        if this.account.is_some() || this.signing_in {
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
        // Reserve the requested identity before asynchronous discovery or a
        // second navigation can open a duplicate of the in-flight resume.
        if self.session.session_id.is_none() && resume.is_some() {
            self.session.session_id.clone_from(&resume);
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
        config.workspace = workspace;
        if !explicit && working_dir.is_some() {
            config.directory_workspace = Some(if self.prefs.default_dir_execution {
                Workspace::Execution
            } else { Workspace::Persistent });
        }
        config.restore_recent_on_startup = startup;
        config.working_dir = working_dir;
        config.fork_from = fork_from;
        config.max_reconnect_attempts = Some(6);
        let resumes = resume.is_some();
        let (tx, rx) = unbounded();
        let conn = Connection::start(config, resume, move |o| {
            let _ = tx.unbounded_send(o);
        });
        self.connection = Some(conn);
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
            && !self.session.routes.is_empty()
            && self.session.error_banner.as_deref().is_some_and(|error| {
                error.contains("selected serverless account is not in the uploaded vault")
            })
    }

    fn dismiss_chat_error(&mut self, empty: bool, window: &mut Window, cx: &mut Context<Self>) {
        let review = self.can_review_cloud_account();
        self.session.apply_intent(LocalIntent::DismissError);
        if review {
            // A missing explicit pin is not permission to switch accounts,
            // resend the prompt, or replace the current connection.
            window.blur(cx);
            self.model_picker = true;
        } else if empty || matches!(self.session.phase, ConnectionPhase::Failed { .. }) {
            self.reconnect(cx);
        }
        cx.notify();
    }

    fn reconnect(&mut self, cx: &mut Context<Self>) {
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

    /// Desktop's + : a fresh session in a new tab, focused.
    fn new_tab(&mut self, cx: &mut Context<Self>) {
        self.new_cloud_tab(Workspace::Discover, cx);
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
        self.waking_draft = None;
        let lazy_startup = self.park_pending_cloud();
        self.open_started = None;
        self.scroll_perf_started = None;
        self.cancel_voice(cx);
        self.close_camera();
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
            expanded_tools: std::mem::take(&mut self.expanded_tools),
            follow: self.follow,
            draft,
            preview_composer,
            preview_activity_orb: cx.new(|_| inline_orb()),
            preview_status_orb: cx.new(|_| inline_orb()),
            auto_send: self.auto_send.take(),
            attachments: std::mem::take(&mut self.attach.pending),
        });
        self.attach.menu = false;
        self.composer.update(cx, |input, cx| {
            input.restore_draft(InputDraft::default(), cx)
        });
    }

    fn focus_tab(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(i) = self.parked.iter().position(|p| p.id == id) else {
            return;
        };
        self.park_active(cx);
        let p = self.parked.swap_remove(i);
        self.activate_parked(p, cx);
        crate::haptics::play(crate::haptics::Haptic::Selection);
        cx.notify();
    }

    fn activate_parked(&mut self, p: ParkedTab, cx: &mut Context<Self>) {
        self.waking_draft = None;
        let lazy = p.lazy_startup;
        self.active_tab = p.id;
        self.connection = p.connection;
        self.session = p.session;
        self.transcript_scroll = p.scroll;
        self.expanded_tools = p.expanded_tools;
        self.follow = p.follow;
        self.auto_send = p.auto_send;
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
    }

    fn close_tab(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.tab_order.len() <= 1 {
            return;
        }
        let Some(pos) = self.tab_order.iter().position(|t| *t == id) else {
            return;
        };
        self.keep_current_tab();
        haptics::play(Haptic::Rigid);
        if let Some(sid) = self.tab_session(id).and_then(|s| s.session_id.clone()) {
            self.startup_dismissed.insert(sid);
        }
        self.tab_order.remove(pos);
        self.cancel_media_for_tab(id);
        self.forget_local_chat(id);
        self.tab_motion.remove(&id);
        if id == self.active_tab {
            self.open_started = None;
            self.cancel_voice(cx);
            if let Some(c) = self.connection.take() {
                c.stop();
            }
            let next = self.tab_order[pos.min(self.tab_order.len() - 1)];
            let i = self.parked.iter().position(|p| p.id == next).unwrap();
            let p = self.parked.swap_remove(i);
            self.attach.menu = false;
            self.activate_parked(p, cx);
        } else if let Some(i) = self.parked.iter().position(|p| p.id == id) {
            if let Some(c) = self.parked.swap_remove(i).connection {
                c.stop();
            }
        }
        self.sync_turn_keepalive();
        cx.notify();
    }

    /// Resolve again at click time. Never interpret a computer-local directory
    /// on a Cloud machine or fall through to Home for a missing repo path.
    fn shortcut_target(&self, id: u64, shortcut: SessionShortcut) -> Option<(Workspace, Option<String>)> {
        self.account.as_ref()?;
        let source = self.tab_session(id)?;
        if self.session_is_local_chat(source) {
            return None;
        }
        let dir = match shortcut {
            SessionShortcut::Repo => {
                let path = source.repo_root.as_ref().or(source.working_dir.as_ref())?;
                Some(jcode_mobile_core::prefs::normalize_dir(path)?)
            }
            SessionShortcut::Home => None,
        };
        Some((source.cloud_workspace(), dir))
    }

    fn start_from_tab(&mut self, id: u64, shortcut: SessionShortcut, cx: &mut Context<Self>) {
        let Some((workspace, dir)) = self.shortcut_target(id, shortcut) else { return };
        if !self.insert_empty_tab_after(id, cx) {
            return;
        }
        self.session.requested_home = dir.is_none();
        self.session.working_dir = dir.clone();
        self.open_cloud_connection(None, dir, None, false, workspace, cx);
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
        let can_fork = self.account.is_some() && !self.offline && session_id.is_some() && !local;
        let row = |key: &'static str, text: &'static str, color: Hsla, enabled: bool| {
            div()
                .id(key)
                .debug_selector(move || key.into())
                .when(enabled, |d| d.a11y_button(text))
                .flex_none()
                .min_h(px(44.))
                .px(px(12.))
                .py(px(12.))
                .rounded(px(10.))
                .when(enabled, |d| d.cursor_pointer().hover(|d| d.bg(t.surface)))
                .child(label(text, if enabled { color } else { t.text_muted }, 14.))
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
        if let Some(sid) = session_id {
            list = list.child(row("tm-copy", "Copy session ID", t.text, true).on_click(
                cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(sid.clone()));
                    haptics::play(Haptic::Success);
                    close(this, cx)
                }),
            ));
        }
        list = list
            .child(
                row("tm-rename", "Rename", t.text, !local).when(!local, |d| {
                    d.on_click(cx.listener(move |this, _, _, cx| this.feel_rename_tab(id, cx)))
                }),
            )
            .child(
                row(
                    "tm-fork",
                    "Fork session",
                    if can_fork { t.text } else { t.text_muted },
                    can_fork,
                )
                .when(can_fork, |d| {
                    d.on_click(cx.listener(move |this, _, _, cx| this.fork_tab(id, cx)))
                }),
            );
        for (key, shortcut) in [("tm-new-repo", SessionShortcut::Repo), ("tm-new-home", SessionShortcut::Home)] {
            let enabled = self.shortcut_target(id, shortcut).is_some();
            list = list.child(row(key, shortcut.label(), t.text, enabled).when(enabled, |d| {
                d.on_click(cx.listener(move |this, _, _, cx| {
                    if this.tab_menu == Some(id) {
                        close(this, cx);
                        this.start_from_tab(id, shortcut, cx);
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
                        for o in batch {
                            this.retire_open_latency_for(&o);
                            this.session.apply(o);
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

    fn send(&self, build: impl FnOnce(u64) -> Request) {
        if self.offline {
            return;
        }
        if let Some(c) = &self.connection {
            c.send(build);
        }
    }

    /// External prompts belong to their tab and must not overwrite work typed
    /// while that tab was connecting. Preserve selection and scroll as well.
    fn flush_pending_send(&mut self, cx: &mut Context<Self>) {
        if matches!(self.session.phase, ConnectionPhase::Failed { .. } | ConnectionPhase::Disconnected) {
            self.waking_draft = None;
        }
        if self.session.phase != ConnectionPhase::Connected || self.session.session_id.is_none()
            || self.attaching_media()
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
        let Some(text) = self.auto_send.take() else {
            return;
        };
        let draft = self.composer.read(cx).save_draft();
        self.composer
            .update(cx, |input, cx| input.set_text(text, cx));
        let photos = std::mem::take(&mut self.attach.pending);
        // An external prompt never claims the user's in-progress media pick.
        self.send_ready_draft(cx);
        self.attach.pending = photos;
        self.composer
            .update(cx, |input, cx| input.restore_draft(draft, cx));
    }

    fn send_draft(&mut self, cx: &mut Context<Self>) {
        // Keyboard submit must respect the same guard as the touch control.
        if self.attaching_media() || self.voice.starting || self.voice.recording.is_some()
            || self.voice.busy || self.voice.sending()
        {
            return;
        }
        self.send_ready_draft(cx);
    }

    fn send_ready_draft(&mut self, cx: &mut Context<Self>) {
        if self.is_local_chat() {
            self.send_local_draft(cx);
            return;
        }
        let mut text = self.composer.read(cx).text().trim().to_string();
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
        static ASKED: std::sync::Once = std::sync::Once::new();
        self.cancel_voice(cx);
        if !self.offline {
            ASKED.call_once(crate::notify::request_permission);
        }
        let images = std::mem::take(&mut self.attach.pending);
        if text.is_empty() {
            text = attachments::caption(&images);
        }
        self.send_prompt(text, images);
        self.attach.menu = false;
        self.feel_sent();
        self.composer.update(cx, |t, cx| t.set_text("", cx));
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
            || !account_profile::same_account(self.account.as_ref(), expected)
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
        let Some(account) = self.account.clone() else {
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
                            && account_profile::same_account(this.account.as_ref(), &expected)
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
        #[cfg(target_os = "android")]
        crate::notify::keep_alive(false);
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
        self.unregister_push(cx);
        if !self.offline {
            self.store.clear();
            jcode_mobile_core::transcript_cache::clear_session_list();
        }
        self.account = None;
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
    draft: InputDraft,
    /// Separate, unfocused viewer so a swipe never mounts the active editor twice.
    preview_composer: Entity<TextInput>,
    preview_activity_orb: Entity<gpui_thinking_orbs::ThinkingOrb>,
    preview_status_orb: Entity<gpui_thinking_orbs::ThinkingOrb>,
    auto_send: Option<String>,
    expanded_tools: std::collections::HashSet<String>,
    follow: bool,
}

/// A read-only map: exploring it never starts capture or changes sessions.
fn gesture_map(t: &Theme) -> gpui::Div {
    let zone = |arrow, title, color: Hsla| div().relative().flex().flex_col()
        .items_center().justify_center().min_w_0().p(px(6.)).rounded(px(12.))
        .bg(color.opacity(0.13)).child(crate::ink_border::ink_frame(12., color))
        .child(label(arrow, color, 21.)).child(label(title, t.text_strong, 12.));
    div().relative().flex().flex_col().gap(px(8.)).p(px(12.)).rounded(px(18.))
        .bg(t.raised).child(crate::ink_border::ink_frame(18., t.border_focus))
        .child(label("Chat gesture map", t.text_strong, 14.))
        .child(label("Start in the colored area. Follow the arrow.", t.text_secondary, 12.))
        .child(div().flex().gap(px(4.)).h(px(124.))
            .child(zone("→", "Sessions", t.ok).w(gpui::relative(0.30)))
            .child(zone("← →", "Switch tabs", t.warning).flex_1()
                .child(label("← Past last: new session", t.text_secondary, 10.))))
        .child(label("Message box", t.text_secondary, 11.))
        .child(div().relative().flex().flex_wrap().justify_center().gap(px(10.)).p(px(10.))
            .rounded(px(18.)).bg(t.selection).child(crate::ink_border::ink_frame(18., t.border_focus))
            .child(label("↑ Voice", t.text_strong, 13.)).child(label("→ Camera", t.text_strong, 13.)))
        .child(label("Voice: at the newest message, pull up and speak. Slide back down to send, or pull farther and lift to lock. Tap × to discard.", t.text_secondary, 12.))
}

fn label(text: impl Into<SharedString>, color: Hsla, size: f32) -> gpui::Div {
    div()
        .text_size(crate::system::fs(size))
        .text_color(color)
        .child(text.into())
}

/// Desktop's `composer_pill`: 22px rounded-full chip on prompt paper,
/// 10.5px dim text that truncates.
fn pill(id: &'static str, text: impl Into<SharedString>, t: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .a11y_text_button()
        .flex_none()
        .h(px(22.))
        .px(px(10.))
        .flex()
        .items_center()
        .rounded_full()
        .ink_border(999., t.text_muted)
        .text_size(crate::system::fs(10.5))
        .text_color(t.text_secondary)
        .whitespace_nowrap()
        .overflow_hidden()
        .cursor_pointer()
        .child(div().min_w_0().truncate().child(text.into()))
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

/// Which product object turns for an activity: the form tower while
/// reasoning, the jcode donut while writing, the justrust gear while tools
/// run, and the kernel for everything else.
fn activity_shape(activity: &str) -> crate::ink::Shape {
    use crate::ink::Shape;
    match activity {
        "thinking" => Shape::Form,
        "responding" => Shape::Donut,
        "running tools" => Shape::Gear,
        _ => Shape::Kernel,
    }
}

/// An ink spinner followed by a status line.
fn orb_row(shape: crate::ink::Shape, text: impl Into<SharedString>, color: Hsla) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(crate::ink_border::ink_object_spinner(shape, 20., color))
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

    fn render_sign_in(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let code_step = self.login_token.is_some();
        // Keep an explicit action: the iOS number pad has no return key.
        let status: Option<String> = match (code_step, self.signing_in) {
            (false, true) => Some("Sending a code…".into()),
            (true, true) => Some("Signing in…".into()),
            (true, false) => Some(format!(
                "We emailed a code to {}. Enter it above.",
                self.email.read(cx).text().trim()
            )),
            (false, false) => None,
        };
        let apple =
            (!code_step && !cfg!(target_os = "android")).then(|| self.render_apple_button(cx));
        // Fixed layout: branding fills whatever space is left above, the form
        // is pinned to the bottom. The screen's bottom padding grows with the
        // keyboard, so the form rides up above it and nothing else moves.
        div()
            .id("sign-in")
            .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
                window.blur(cx);
                window.dismiss_virtual_keyboard();
            })
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .px(px(20.))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(18.))
                    .child(crate::donut::spinning_donut(
                        140.,
                        t.text_strong,
                        self.started,
                    ))
                    .child(
                        label("Sign in to Jcode Cloud", t.text_strong, 22.)
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .text_center()
                            .line_height(crate::system::fs(30.)),
                    ),
            )
            .child(
                div()
                    .id("sign-in-form")
                    .w_full()
                    .min_w_0()
                    .max_h_full()
                    .overflow_y_scroll()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    // Keyboard hidden: a spacer holds the form near the
                    // middle. It shrinks as the keyboard slides up, so the
                    // form glides onto the keyboard instead of jumping.
                    .pb(px(16. + (220. - self.kb_lift).max(0.)))
                    .when_some(self.sign_in_error.clone(), |d, e| {
                        d.child(banner(&e, t.error, t))
                    })
                    .children(apple)
                    // Apple is offered alongside Google on iOS and in the
                    // phone preview. Both use the same Jcode account backend.
                    .when(!code_step, |d| {
                        let waiting = self.browser_login.is_some();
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
                                .text_size(crate::system::fs(14.))
                                .cursor_pointer()
                                .active(|s| s.opacity(0.85))
                                .when(!waiting, |d| {
                                    d.child(gpui::img(google_mark()).size(px(18.)).flex_none())
                                })
                                .child(if waiting {
                                    format!(
                                        "{} Waiting for Google… (tap to cancel)",
                                        spinner_glyph(self.spinner_step)
                                    )
                                } else {
                                    "Continue with Google".into()
                                })
                                .on_click(cx.listener(|this, _, _, cx| this.google_sign_in(cx))),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(div().flex_1().h(px(1.)).bg(t.border))
                                .child(label("or use email", t.text_muted, 12.))
                                .child(div().flex_1().h(px(1.)).bg(t.border)),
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
                            !self.signing_in,
                            t,
                        )
                        .a11y_text_button()
                        .flex_none()
                        .on_click(cx.listener(|this, _, _, cx| this.sign_in_step(cx))),
                    )
                    .when_some(status, |d, s| {
                        let row = if self.signing_in {
                            orb_row(crate::ink::Shape::Kernel, s, t.text_secondary)
                        } else {
                            div().child(
                                label(s, t.text_secondary, 13.)
                                    .w_full()
                                    .min_w_0()
                                    .whitespace_normal()
                                    .text_center(),
                            )
                        };
                        d.child(row.w_full().min_w_0().flex().justify_center())
                    })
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
            .into_any_element()
    }

    /// Fixed menu and add controls flank a horizontally scrollable session strip.
    fn render_header(&mut self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::tabs;
        // Phone width minus side buttons and padding.
        let width = self.content_width();
        let viewport = (width - 2. * 10. - 2. * 44. - 2. * 6.).max(40.);
        let count = self.tab_order.len();
        let positioned = self.tab_order.iter().any(|&id| self.laptop_tile(id).is_some());
        let track = tabs::strip_width(viewport, count, positioned);
        let selected = self
            .tab_order
            .iter()
            .position(|id| *id == self.active_tab)
            .unwrap_or(0);
        let preview = self.swipe.preview(selected > 0, selected + 1 < count);
        let destination =
            preview.map(|(direction, progress)| ((selected as i32 + direction) as usize, progress));
        let morph = destination.filter(|_| !crate::system::reduce_motion());
        let targets = if let Some((target, progress)) = morph {
            tabs::swipe_layout(track, count, selected, target, progress)
        } else {
            tabs::layout(track, count, selected)
        };
        // Reveal a newly selected session, but never fight manual strip scrolling.
        let anchor = (self.active_tab, count, viewport.to_bits());
        if self.tab_strip_anchor != Some(anchor) || self.tab_track_width != track {
            let x = tabs::reveal_offset(viewport, track, &targets, selected);
            self.tab_strip_scroll.set_offset(gpui::point(px(-x), px(0.)));
            self.tab_strip_anchor = Some(anchor);
        }
        // Ease toward targets; snap on first sight or track change.
        let now = std::time::Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32().min(0.05);
        self.last_frame = now;
        let snap = self.tab_track_width != track;
        self.tab_track_width = track;
        let mut moving = false;
        let geometry: Vec<tabs::TabGeometry> = self
            .tab_order
            .iter()
            .zip(&targets)
            .map(|(id, target)| {
                let g = self.tab_motion.entry(*id).or_insert(*target);
                if snap || morph.is_some() {
                    *g = *target;
                } else {
                    moving |= tabs::step_toward(g, *target, dt);
                }
                *g
            })
            .collect();
        if moving {
            cx.notify();
        }
        let visual_selected = morph
            .filter(|(_, progress)| *progress >= 0.5)
            .map(|(target, _)| target)
            .unwrap_or(selected);
        let order = tabs::paint_order(count, visual_selected);
        let mut strip = div()
            .id("session-tabs")
            .role(gpui::Role::TabList)
            .relative()
            .flex_none()
            .w(px(track))
            .h(px(44.));
        for &pos in &order {
            let id = self.tab_order[pos];
            let mut g = geometry[pos];
            let focused = pos == selected;
            // Derive the outline from animated geometry so cancellation and
            // tap-driven switches fade with the size, rather than jumping.
            let outline_weight = ((g.height - (tabs::TAB_HEIGHT - 2.0)) / 2.0).clamp(0.0, 1.0);
            let tile = self.laptop_tile(id);
            if tile.is_some() {
                g.height += 10.;
            }
            let visible = g.width;
            let s = self.tab_session(id);
            let title: SharedString = s
                .and_then(|s| s.session_title.clone())
                .unwrap_or_else(|| "New session".into())
                .into();
            // Busy tabs show the ink spinner; idle ones show only the title.
            let busy =
                s.is_some_and(|s| matches!(s.phase, ConnectionPhase::Connected) && s.is_processing);
            let pad = (visible / 12.).min(6.);
            // Focused tab lifts slightly off the bar; others sit flush with it.
            let held = self.feel.g.tab_scrub().is_some_and(|(origin, dx)| {
                if dx.abs() < crate::gestures::SLOP {
                    origin == id
                } else {
                    focused
                }
            });
            let bg = if held {
                t.accent.opacity(0.18)
            } else if focused {
                t.raised
            } else {
                t.background
            };
            // Keep inactive labels and outlines visible against the header.
            let content = div()
                .absolute()
                .top(px((44. - g.height) / 2.))
                .h(px(g.height))
                .left_0()
                .w(px(visible))
                .px(px(pad))
                .flex()
                .justify_center()
                .items_center()
                .gap(px((visible / 12.).min(6.)))
                .overflow_hidden()
                .when(visible > 14. && busy, |d| {
                    d.child(crate::ink_border::ink_spinner(13., t.text))
                })
                .when(visible > 40., |d| {
                    let color = if focused { t.text_strong } else { t.text_secondary };
                    let name = label(title.clone(), color, 12.).min_w_0().truncate();
                    if let Some(tile) = tile {
                        let color = if focused { t.accent } else { t.text_muted };
                        d.child(div().flex().flex_col().min_w_0().items_center()
                            .child(name.max_w_full())
                            .child(label(tile.caption(), color, 9.)
                                .debug_selector(move || format!("tab-workspace-{id}"))
                                .max_w_full().truncate()))
                    } else {
                        d.child(name)
                    }
                });
            strip = strip.child(
                div()
                    .id(("tab", id))
                    .debug_selector(move || format!("tab-{id}"))
                    .role(gpui::Role::Tab)
                    .aria_label(match tile {
                        Some(tile) => format!("{title}, {}", tile.description()).into(),
                        None => title,
                    })
                    .aria_selected(focused)
                    .absolute()
                    .left(px(g.left))
                    .bottom_0()
                    .w(px(g.width))
                    .h(px(44.))
                    .cursor_pointer()
                    // Preserve the compact pill while making the full row a
                    // forgiving touch target, including its long-press area.
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .top(px((44. - g.height) / 2.))
                            .h(px(g.height))
                            .rounded_full()
                            .bg(bg)
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .when(!held, |d| d.opacity(0.45 + 0.55 * outline_weight))
                                    .child(crate::ink_border::ink_frame(
                                        g.height / 2.,
                                        if held { t.text } else { t.text_muted },
                                    )),
                            ),
                    )
                    .child(content)
                    .child(self.feel_tab_hit(id))
                    // The root recognizer owns hold-to-scrub; quick taps switch.
                    .on_mouse_up(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, _| this.tab_hold = None),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tab_hold = None;
                        if !std::mem::take(&mut this.hold_fired) {
                            this.focus_tab(id, cx);
                        }
                    })),
            );
        }
        let connected = self.account.is_some();
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .h(px(48.))
            .bg(t.background)
            .child(
                div()
                    .id("menu")
                    .a11y_button("Sessions")
                    .debug_selector(|| "menu".into())
                    .flex_none()
                    .size(px(44.))
                    .rounded_full()
                    .active(|s| s.bg(t.surface))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(t.text_secondary)
                    .text_size(crate::system::fs(16.))
                    .cursor_pointer()
                    .child(crate::ink_border::ink_icon(
                        "icons/menu.svg",
                        20.,
                        20.,
                        t.text_secondary,
                    ))
                    .on_click(cx.listener(|this, _, window, cx| this.open_drawer(window, cx))),
            )
            .child(div().id("session-tab-viewport").debug_selector(|| "session-tab-viewport".into())
                .w(px(viewport)).h(px(44.)).flex_none().overflow_x_scroll()
                .track_scroll(&self.tab_strip_scroll).child(strip))
            .child(
                div()
                    .id("new-session")
                    .a11y_button("New session")
                    .debug_selector(|| "new-session".into())
                    .flex_none()
                    .size(px(44.))
                    .rounded_full()
                    .when(connected, |d| d.active(|s| s.bg(t.surface)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(if connected {
                        t.text_strong
                    } else {
                        t.text_muted
                    })
                    .text_size(crate::system::fs(20.))
                    .cursor_pointer()
                    .child(crate::ink_border::ink_icon(
                        "icons/plus.svg",
                        22.,
                        22.,
                        if connected {
                            t.text_strong
                        } else {
                            t.text_muted
                        },
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.new_tab(cx))),
            )
    }

    /// Tab ids left and right of the active one.
    fn tab_neighbors(&self) -> (Option<u64>, Option<u64>) {
        let i = self
            .tab_order
            .iter()
            .position(|id| *id == self.active_tab)
            .unwrap_or(0);
        let prev = i
            .checked_sub(1)
            .and_then(|p| self.tab_order.get(p).copied());
        (prev, self.tab_order.get(i + 1).copied())
    }

    fn end_swipe(&mut self, cx: &mut Context<Self>) {
        self.end_swipe_with(true, cx);
    }

    fn end_swipe_with(&mut self, allow_new: bool, cx: &mut Context<Self>) {
        let width = self.content_width();
        let (prev, next) = self.tab_neighbors();
        let now = std::time::Instant::now();
        let offer_new = self.new_session_overscroll_ready(allow_new, next.is_some());
        let mut navigated = offer_new;
        if let crate::swipe::Release::Switch(dir) =
            self.swipe
                .release(width, prev.is_some(), next.is_some(), now)
        {
            if let Some(id) = if dir < 0 { prev } else { next } {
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
            if self.swipe.active {
                self.end_swipe(cx);
            }
        }
    }

    fn swipe_engaged(&self) -> bool {
        self.swipe.active || self.swipe.finger_down() || self.drawer_pull.is_some()
    }

    /// Both the active viewport and the inert neighbor shield own the same
    /// drag. Crossing their boundary must not lose movement or cancellation.
    fn panel_wheel(&mut self, ev: &gpui::ScrollWheelEvent, cx: &mut Context<Self>) {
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
            self.pan_origin = None;
            self.swipe
                .cancel(self.content_width(), std::time::Instant::now());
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
        if self
            .swipe
            .feed(f32::from(d.x), f32::from(d.y), std::time::Instant::now())
        {
            // A rightward pan that began on the input line goes straight to
            // the camera (upward is voice).
            if !was_active && self.swipe.dx > 0. && self.pan_opens_camera(ev.position) {
                self.swipe.restart_spent();
                self.pan_origin = None;
                self.open_camera(cx);
                return;
            }
            // Left 30% of the screen pulls the session drawer open. The rest
            // keeps paging between tabs.
            if !was_active && self.swipe.dx > 0. && self.pull_opens_drawer(ev.position) {
                let travel = self.swipe.dx;
                self.swipe.restart_spent();
                self.begin_drawer_pull(travel, ev.touch_phase == gpui::TouchPhase::Ended, cx);
                return;
            }
            cx.notify();
        }
        if ev.touch_phase == gpui::TouchPhase::Ended {
            self.pan_origin = None;
            self.end_swipe_with(!coasting, cx);
        }
    }

    /// Chat panel that slides with a horizontal swipe and settles into the neighbor tab.
    fn render_chat(
        &mut self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.tick_git_summary(cx);
        let width = self.content_width();
        let now = std::time::Instant::now();
        // Trackpads without touch phases: a pause ends the gesture.
        // A finger still on the glass decides by lifting, not by pausing.
        if self.swipe.active
            && !self.swipe.finger_down()
            && self
                .swipe
                .last_event
                .is_some_and(|e| now.duration_since(e) > crate::swipe::IDLE_END)
        {
            self.end_swipe(cx);
        }
        self.settle_idle_drawer_pull(now, window, cx);
        let (prev, next) = self.tab_neighbors();
        let (offset, settling) =
            self.swipe
                .panel_offset(width, prev.is_some(), next.is_some(), now);
        let neighbor = if offset < 0. {
            next
        } else if offset > 0. {
            prev
        } else {
            None
        };
        let preview = neighbor.and_then(|id| self.render_panel_preview(id, t, window, cx));
        if settling || self.swipe.active {
            window.request_animation_frame();
        }
        let inner = self.render_chat_inner(t, window, cx);
        let new_session_progress = self
            .account
            .as_ref()
            .and_then(|_| self.swipe.new_session_preview(next.is_some()));
        let panels = div()
            .id("chat-swipe")
            .relative()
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
                    .left(px(offset))
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(inner),
            )
            .when_some(preview, |d, preview| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(if offset < 0. {
                            width + offset
                        } else {
                            -width + offset
                        }))
                        .w(px(width))
                        .overflow_hidden()
                        .bg(t.background)
                        .child(preview),
                )
            })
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
            .child(self.render_header(t, cx))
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
    ) -> AnyElement {
        let _perf = crate::perf::span("transcript.build");
        let identity = (self.active_tab, self.session.session_id.clone());
        if self.stream_identity.as_ref() != Some(&identity) {
            self.stream_motion.reset();
            self.stream_identity = Some(identity);
        }
        self.resume_local_tail_if_following();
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
        let earlier = self.earlier_history_control(t, cx);
        let has_earlier = earlier.is_some();
        let entries = &self.session.transcript;
        let mut todos = self.todos_for(self.active_tab, &self.session, false, t, cx);
        let mut prompt_n = 0;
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
        for e in entries {
            if crate::transcript_notice::is_prompt(e) {
                prompt_n += 1;
            }
            let visible = presentation.rows.get(&e.id);
            let text = visible.map_or(e.text.as_str(), |row| &e.text[..row.text_len]);
            let reasoning = visible.map_or(e.reasoning.as_str(), |row| {
                &e.reasoning[..row.reasoning_len]
            });
            let key = if visible.is_some() {
                transcript_layout::key_visible(
                    self.active_tab,
                    e,
                    prompt_n,
                    &self.expanded_tools,
                    self.content_width(),
                    text,
                    reasoning,
                )
            } else {
                transcript_layout::key(
                    self.active_tab,
                    e,
                    prompt_n,
                    &self.expanded_tools,
                    self.content_width(),
                )
            };
            let key = key
                .with_window_scale(window.scale_factor())
                .with_images(self.session.images_for(e.id));
            geometry.push(transcript_layout::Geometry {
                key,
                prompt: prompt_n,
                height: todos.height(e.id, self.transcript_heights.get(key)),
                skip: false,
            });
        }
        // 44px touch target plus the flex column's 14px row gap.
        let top = px(if has_earlier { 70. } else { 12. });
        self.window_rows(&mut geometry, top, window.viewport_size().height);
        #[cfg(test)]
        {
            self.rendered_transcript_rows = 0;
        }
        for (e, layout) in entries.iter().zip(geometry) {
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
                    layout.prompt,
                    &self.expanded_tools,
                    presentation.rows.get(&e.id),
                    self.session.images_for(e.id),
                    t,
                    cx,
                );
                rows.push(
                    transcript_layout::measured_row(
                        row.relative()
                            .child(self.feel_hit(crate::gestures::Target::Message(e.id), el))
                            .into_any_element(),
                        layout.key,
                        self.transcript_heights.clone(),
                    )
                    .into_any_element(),
                );
            }
            if let Some(report) = todos.take_after(e.id) {
                rows.push(report);
            }
        }
        let notices: Vec<_> = self
            .session
            .notices
            .iter()
            .map(|notice| self.render_live_notice(notice, &self.expanded_tools, t, cx))
            .collect();
        if let Some(a) = self.activity() {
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
                            orb_row(activity_shape(a), a, t.text_muted)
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
        let chat_error = if self.can_review_cloud_account() {
            Some("This cloud account is unavailable. Tap to choose a model and account.".to_owned())
        } else {
            self.session.error_banner.clone()
        };
        if let Some(err) = chat_error.as_deref() {
            rows.push(
                banner(err, t.error, t)
                    .id("err")
                    .debug_selector(|| "err".into())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.dismiss_chat_error(false, window, cx);
                    }))
                    .into_any_element(),
            );
            if jcode_mobile_core::account_usage::is_rate_limit(err) {
                rows.push(account_router_card(&self.session, t).into_any_element());
            }
        }
        let empty = !has_earlier
            && entries.is_empty()
            && self.session.notices.is_empty()
            && !self.session.is_reasoning
            && !self.session.error_banner.as_deref().is_some_and(jcode_mobile_core::account_usage::is_rate_limit);
        if empty && !self.is_local_chat() && !self.home_synced_asked && !cfg!(test) {
            // The home screen lists live sessions on the user's computers.
            self.home_synced_asked = true;
            self.refresh_synced_sessions(cx);
        }
        let recent = if empty && !self.is_local_chat() {
            self.render_recent_dirs(t, cx)
        } else {
            None
        };
        self.suggestions_shown = recent.is_some();
        let body = if empty
            && ((self.open_resumes && self.open_started.is_some()) || self.opening_local_history())
        {
            loading_screen("Opening session…", t, self.started).into_any_element()
        } else if empty {
            // Desktop's fresh session: the question sits just above the composer,
            // with recent cloud dirs as quick nav in the space above it.
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .px(px(16.))
                .pb(px(14.))
                .gap(px(12.))
                .pt(px(12.))
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(6.))
                        .child(crate::donut::animated_donut(
                            88.,
                            t.text_strong,
                            self.started,
                        ))
                        .child(label(crate::app::version_label(), t.text_muted, 12.)),
                )
                .when(recent.is_none(), |d| d.child(div().flex_1()))
                .children(recent)
                .when(!self.feel_reconnect_visible(), |d| {
                    d.child(self.connection_status(t))
                })
                .when_some(chat_error, |d, e| {
                    d.child(
                        banner(&e, t.error, t)
                            .id("err-empty")
                            .debug_selector(|| "err-empty".into())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dismiss_chat_error(true, window, cx);
                            })),
                    )
                })
                .into_any_element()
        } else {
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        // Stateful descendants (for example code-pane scroll)
                        // must not reuse another tab's same-sequence row state.
                        .id(("transcript", self.active_tab))
                        .size_full()
                        .overflow_y_scroll()
                        // Session paging owns horizontal deltas, including its fling.
                        .restrict_scroll_to_axis()
                        .track_scroll(&self.transcript_scroll)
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
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(14.))
                                .px(px(14.))
                                .py(px(12.))
                                .children(rows.finish()),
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
                )
                .when_some(transcript_scrollbar(viewport, max, off, t), |d, bar| {
                    d.child(bar)
                })
                .when((!at_bottom && max > px(0.)) || self.local_tail_waiting(), |d| {
                    d.child(
                        div()
                            .absolute()
                            .left(px(14.))
                            .right(px(14.))
                            .bottom(px(8.))
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .id("jump")
                                    .debug_selector(|| "jump".into())
                                    .a11y_button("Jump to latest")
                                    .relative()
                                    .min_h(px(44.))
                                    .max_w_full()
                                    .min_w_0()
                                    .px(px(16.))
                                    .gap(px(8.))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(t.background)
                                    .child(crate::ink_border::ink_frame(999., t.border_focus))
                                    .text_color(t.text_strong)
                                    .cursor_pointer()
                                    .active(|s| s.bg(t.surface))
                                    .text_size(crate::system::fs(12.))
                                    .child(div().flex_none().child("↓"))
                                    // The arrow replaces orb_row's spinner here: this
                                    // overlay has no animation clock or layout easing.
                                    .child(
                                        div().min_w_0().truncate().child(self.jump_status_text()),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.stream_motion.reset();
                                        this.follow = true;
                                        // The next layout anchors to the current tail.
                                        cx.notify()
                                    })),
                            ),
                    )
                })
                .into_any_element()
        };
        let body = self.feel_transcript(body, t);
        let content = div()
            .flex()
            .flex_col()
            .size_full()
            .when(
                !empty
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
                            .child(self.connection_status(t)),
                    )
                },
            )
            .children(todos.pinned)
            .child(body)
            .children(self.render_camera_pane(self.camera_unobstructed(), cx))
            .child(self.render_composer(t, window, cx))
            .into_any_element();
        self.feel_voice_surface(content, t, cx)
    }

    /// Pinned todo board, the mobile form of the TUI's pinned todo card.
    /// Source is the server's todo state (phases, lanes, owners, blockers,
    /// plan, goals); older servers fall back to replaying todo tool calls.
    ///
    /// Collapsed: plan intention, `phase 1 ●●● phase 2 ●○` pip header, the
    /// active item and any ✋ blockers. Expanded: every phase as a section,
    /// lanes as purple headers with owner chips and per-lane pips.
    fn todos_for(
        &self,
        tab: u64,
        session: &SessionState,
        preview: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> todo_completion::Placement {
        use jcode_mobile_core::todos::{self, Mark};
        let fallback;
        let snapshot = match &session.todo_state {
            Some(s) => s,
            None => {
                fallback = todos::from_transcript(&session.transcript);
                &fallback
            }
        };
        if snapshot.todos.is_empty() {
            return Default::default();
        }
        let lanes = todos::finished_lanes(snapshot);
        let finished = lanes.is_some();
        let expanded = if finished { self.expanded_completion == Some(tab) } else { self.todos_expanded };
        let id = match (preview, finished) {
            (true, true) => "preview-todo-completion",
            (false, true) => "todo-completion",
            (true, false) => "preview-pinned-todos",
            (false, false) => "pinned-todos",
        };
        let card = div().id(id).debug_selector(move || id.into()).min_w_0().flex_none()
            .when(!preview, |d| {
                let description = if finished { "Completed todos" } else { "Todo list" };
                d.a11y_button(description).cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.active_tab != tab { return; }
                        if finished {
                            this.expanded_completion = (!expanded).then_some(tab);
                        } else {
                            this.todos_expanded = !this.todos_expanded;
                        }
                        cx.notify();
                    }))
            });
        if let Some(lanes) = &lanes && !expanded {
            let title = snapshot.plan.title.as_deref().or(session.session_title.as_deref());
            let compact = todo_completion::summary(title, lanes, session.todo_finished_at_ms, t);
            let report = card.min_h(px(44.)).py(px(4.))
                .when(session.transcript.is_empty(), |d| d.mx(px(14.)))
                .child(compact).into_any_element();
            return todo_completion::Placement::completed(&session.transcript, report);
        }
        let board = todos::board(snapshot);
        let c = |r: u8, g: u8, b: u8| -> Hsla {
            gpui::Rgba {
                r: r as f32 / 255.,
                g: g as f32 / 255.,
                b: b as f32 / 255.,
                a: 1.,
            }
            .into()
        };
        let done_c = c(100, 180, 100);
        let active_c = c(110, 160, 245);
        let self_c = c(255, 200, 100);
        let warn_c = c(225, 165, 90);
        let lane_c = c(190, 165, 235);
        let meta_c = c(155, 165, 180);
        let dim_c = c(120, 120, 135);
        let pip_of = move |m: Mark| match m {
            Mark::Done => ("●", done_c),
            Mark::Cancelled => ("✗", c(190, 105, 115)),
            Mark::SelfActive => ("●", self_c),
            Mark::Active => ("●", active_c),
            Mark::Blocked => ("⊘", warn_c),
            Mark::CompletelyBlocked => ("✋", warn_c),
            Mark::Open => ("○", c(90, 90, 105)),
        };
        let pips = move |items: Vec<&jcode_mobile_core::jcode_sdk::todo::TodoItem>| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .children(items.into_iter().map(move |x| {
                    let (g, col) = pip_of(todos::mark(x));
                    label(g, col, 11.)
                }))
        };
        let item_row = move |x: &jcode_mobile_core::jcode_sdk::todo::TodoItem| {
            let m = todos::mark(x);
            let (g, gc) = match m {
                Mark::Done => ("✓", c(105, 190, 125)),
                Mark::Open => ("○", c(135, 145, 160)),
                _ => pip_of(m),
            };
            let tc = match m {
                Mark::Done => c(135, 150, 145),
                Mark::Cancelled => c(145, 130, 135),
                Mark::Active | Mark::SelfActive => c(170, 190, 220),
                _ => c(155, 170, 195),
            };
            let note = x
                .requires_user_auth
                .as_ref()
                .filter(|_| !m.finished())
                .map(|b| b.reason.clone())
                .or_else(|| {
                    (!x.blocked_by.is_empty() && !m.finished())
                        .then(|| format!("after {}", x.blocked_by.join(", ")))
                });
            div()
                .flex()
                .items_start()
                .gap(px(8.))
                .min_w_0()
                .child(label(g, gc, 13.).flex_none().w(px(14.)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            label(x.content.clone(), tc, 13.)
                                .when(m == Mark::Cancelled, |d| d.line_through()),
                        )
                        .when_some(note, |d, n| d.child(label(n, warn_c, 11.))),
                )
        };
        let current = board.current_phase();
        let staged = board.staged();
        let total = board.items().count();
        let done = board.items().filter(|x| todos::mark(x).finished()).count();
        let all_done = done == total;

        // Header pips, labelled per phase like the TUI (`phase 1 ●●●  phase 2 ●○`).
        let header_pips = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(10.))
            .gap_y(px(2.))
            .flex_1()
            .min_w_0()
            .children(board.phases.iter().enumerate().map(|(i, p)| {
                let lc = if Some(i) == current {
                    active_c
                } else if p.done() {
                    done_c
                } else {
                    dim_c
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .when_some(p.number.filter(|_| staged), |d, n| {
                        d.child(label(format!("{n}"), lc, 11.))
                    })
                    .child(pips(p.items().collect()))
            }));
        let header = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .min_w_0()
            .child(header_pips)
            .child(
                label(
                    if all_done {
                        "✓ done".to_string()
                    } else {
                        format!("{done}/{total}")
                    },
                    if all_done { done_c } else { meta_c },
                    12.,
                )
                .flex_none(),
            )
            .child(label(if expanded { "▴" } else { "▾" }, meta_c, 12.).flex_none());
        let intention = board.intention.clone().or(board.title.clone());
        let blockers: Vec<_> = board
            .blockers()
            .map(|(x, r)| format!("✋ {}: {r}", x.content))
            .collect();

        let lane_view = |lane: &todos::Lane, named: bool| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .when(named, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .min_w_0()
                            .child(
                                label(
                                    lane.name.clone().unwrap_or_else(|| "other".into()),
                                    lane_c,
                                    12.,
                                )
                                .font_weight(gpui::FontWeight::BOLD),
                            )
                            .when_some(lane.owner.clone(), |d, o| {
                                d.child(
                                    div()
                                        .px(px(5.))
                                        .rounded(px(4.))
                                        .ink_border(4., t.text_muted)
                                        .child(label(o, meta_c, 10.)),
                                )
                            })
                            .child(pips(lane.items.iter().collect())),
                    )
                })
                .children(lane.items.iter().map(|x| item_row(x)))
        };
        let body = if expanded {
            div()
                .id(if preview { "preview-todo-list" } else { "todo-list" })
                .max_h(px(360.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(10.))
                .pt(px(8.))
                .children(board.phases.iter().enumerate().map(|(i, p)| {
                    let named = p.lanes.iter().any(|l| l.name.is_some());
                    let n_done = p.items().filter(|x| todos::mark(x).finished()).count();
                    let n = p.items().count();
                    let lc = if Some(i) == current {
                        active_c
                    } else if p.done() {
                        done_c
                    } else {
                        dim_c
                    };
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .when_some(p.number.filter(|_| staged), |d, num| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .pb(px(2.))
                                    .ink_bottom(t.text_muted)
                                    .child(
                                        label(format!("Phase {num}"), lc, 12.)
                                            .font_weight(gpui::FontWeight::BOLD),
                                    )
                                    .child(label(
                                        if p.done() {
                                            "✓".into()
                                        } else {
                                            format!("{n_done}/{n}")
                                        },
                                        lc,
                                        11.,
                                    ))
                                    .when(Some(i) == current, |d| {
                                        d.child(label("current", active_c, 10.))
                                    }),
                            )
                        })
                        .children(p.lanes.iter().map(|l| lane_view(l, named)))
                }))
                .children(board.goals.iter().map(|(g, f)| {
                    label(
                        format!(
                            "{}↻ {f}",
                            g.as_ref().map(|g| format!("{g} · ")).unwrap_or_default()
                        ),
                        meta_c,
                        11.,
                    )
                }))
                .into_any_element()
        } else {
            div()
                .pt(px(6.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .children(board.focus().map(|x| {
                    let lane = board
                        .phases
                        .iter()
                        .flat_map(|p| &p.lanes)
                        .find(|l| l.items.iter().any(|i| i.id == x.id))
                        .and_then(|l| l.name.clone());
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .when_some(lane, |d, l| d.child(label(l, lane_c, 11.)))
                        .child(item_row(x))
                }))
                .into_any_element()
        };
        let card = card
                .when(!finished || session.transcript.is_empty(), |d| d.mx(px(14.)))
                .my(px(6.))
                .px(px(12.))
                .py(px(9.))
                .rounded(px(12.))
                .ink_border(12., t.text_muted)
                .when_some(intention, |d, i| {
                    d.child(label(i, meta_c, 11.).truncate().pb(px(4.)))
                })
                .child(header)
                .when(!all_done || expanded, |d| d.child(body))
                .children(
                    blockers
                        .into_iter()
                        .map(|b| label(b, warn_c, 11.).pt(px(4.))),
                )
                .into_any_element();
        if finished {
            todo_completion::Placement::completed(&session.transcript, card)
        } else {
            todo_completion::Placement::pinned(card)
        }
    }

    /// Provisioning/connecting line shown on an empty session.
    fn connection_status_text(&self) -> Option<String> {
        Self::connection_status_text_for(&self.session)
    }

    fn connection_status_text_for(session: &SessionState) -> Option<String> {
        Some(match &session.phase {
            ConnectionPhase::Connected | ConnectionPhase::Failed { .. } => return None,
            ConnectionPhase::Connecting => "Connecting to Jcode Cloud…".to_string(),
            ConnectionPhase::Provisioning { message } => message.clone(),
            ConnectionPhase::Reconnecting { attempt } => format!("Reconnecting ({attempt})…"),
            ConnectionPhase::Disconnected => "Disconnected".into(),
            ConnectionPhase::Sleeping => "Workspace paused · Send to resume".into(),
        })
    }

    fn connection_status(&self, t: &Theme) -> AnyElement {
        let Some(text) = self.connection_status_text() else {
            return div().into_any_element();
        };
        orb_row(crate::ink::Shape::Kernel, text, t.text_muted)
            .id("connection-status")
            .debug_selector(|| "connection-status".into())
            .into_any_element()
    }

    fn activity(&self) -> Option<&'static str> {
        Self::activity_for(&self.session)
    }

    /// Same activity precedence and tool headline as the transcript rows.
    /// Keep this purely data driven so a settled pill never schedules a frame.
    fn jump_status_text(&self) -> String {
        match self.activity() {
            None => "Latest".into(),
            Some("thinking") => "Thinking".into(),
            Some("running tools") => {
                let call = self.session.transcript.last().and_then(|entry| {
                    entry.tool_calls.iter().find(|call| {
                        matches!(
                            call.status,
                            ToolStatus::StreamingInput | ToolStatus::Running
                        )
                    })
                });
                match call {
                    Some(call) => match crate::tool_summary::cached_headline(&call.input) {
                        Some(description) => format!("{} · {description}", call.name),
                        None => call.name.clone(),
                    },
                    None => "Running tools".into(),
                }
            }
            Some("responding") => "Responding".into(),
            Some(_) => "Working".into(),
        }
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
        prompt_n: usize,
        expanded_tools: &std::collections::HashSet<String>,
        visible: Option<&stream_presentation::Row>,
        images: &[jcode_mobile_core::SessionImage],
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let _perf = crate::perf::span("transcript.entry_build");
        if let Some(notice) = crate::transcript_notice::for_entry(e) {
            return self.render_notice(
                notice,
                format!("notice-{}", e.id),
                crate::transcript_notice::expansion_key(e.id),
                expanded_tools,
                images,
                t,
                cx,
            );
        }
        self.render_regular_entry(e, prompt_n, expanded_tools, visible, images, t, cx)
    }

    fn render_live_notice(
        &self,
        notice: &jcode_mobile_core::session::Notice,
        expanded_tools: &std::collections::HashSet<String>,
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
                    initially_expanded: false,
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
            expanded_tools,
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
        expanded_tools: &std::collections::HashSet<String>,
        images: &[jcode_mobile_core::SessionImage],
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let expanded = notice.initially_expanded ^ expanded_tools.contains(&key);
        let token_label = crate::transcript_notice::token_badge(notice.estimated_tokens());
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
                    .cursor_pointer()
                    .text_size(crate::system::fs(12.))
                    .text_color(t.text_secondary)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.stream_motion.release(&this.transcript_scroll);
                        this.follow = false;
                        if !this.expanded_tools.remove(&key) {
                            this.expanded_tools.insert(key.clone());
                        }
                        haptics::play(Haptic::Selection);
                        cx.notify();
                    }))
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
                            .text_color(t.text_muted)
                            .debug_selector(move || tokens_id.clone())
                            .child(token_label),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(t.text_muted)
                            .child(if expanded { "▴" } else { "▾" }),
                    ),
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
                        .pl(px(12.))
                        .border_l_1()
                        .border_color(t.border_focus)
                        .child(crate::markdown::render(notice.detail, t)),
                )
            })
            .into_any_element();
    }

    fn render_regular_entry(
        &self,
        e: &TranscriptEntry,
        prompt_n: usize,
        expanded_tools: &std::collections::HashSet<String>,
        visible: Option<&stream_presentation::Row>,
        images: &[jcode_mobile_core::SessionImage],
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match e.role {
            // Desktop prompt: round number badge beside a USER_BG card.
            Role::User => {
                let bg = Theme::prompt_background(0);
                let badge_w =
                    crate::system::fs((prompt_n.to_string().len() as f32 * 7. + 8.).max(20.));
                div()
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .when(e.is_queued, |d| d.opacity(0.6))
                    .child(
                        div()
                            .flex_none()
                            .mt(px(4.))
                            .w(badge_w)
                            .h(crate::system::fs(20.))
                            .rounded_full()
                            .bg(bg)
                            .text_center()
                            .text_size(crate::system::fs(10.))
                            .line_height(crate::system::fs(20.))
                            .text_color(t.text_secondary)
                            .child(prompt_n.to_string()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_shrink_1()
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(8.))
                            .bg(bg)
                            .text_size(crate::system::fs(13.5))
                            .line_height(crate::system::fs(21.))
                            .text_color(t.text_strong)
                            .children(self.render_prompt_photos(images, t, cx))
                            .child(e.text.clone()),
                    )
                    .into_any_element()
            }
            Role::System => label(e.text.clone(), t.text_muted, 12.).into_any_element(),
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
                col = col.children(self.tool_rows(&e.tool_calls, expanded_tools, t, cx));
                col = col.children(self.render_assistant_photos(images, t, cx));
                if !text.is_empty() {
                    let body = match visible {
                        Some(row) => crate::markdown::render_streaming(text, t, row.text_fade),
                        None => crate::markdown::render(text, t),
                    };
                    col = col.child(div().pt(px(4.)).child(body));
                }
                col.into_any_element()
            }
        }
    }

    /// Desktop/TUI tool row: `✓ name · headline`, tap to expand output.
    fn tool_line(
        &self,
        call: &jcode_mobile_core::ToolCall,
        expanded_tools: &std::collections::HashSet<String>,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let expanded = expanded_tools.contains(&call.id);
        let (glyph, color) = match &call.status {
            ToolStatus::StreamingInput | ToolStatus::Running => {
                (spinner_glyph(self.spinner_step), t.warning)
            }
            ToolStatus::Unknown => ("·", t.text_muted),
            ToolStatus::Succeeded => ("✓", t.ok),
            ToolStatus::Failed(_) => ("✗", t.error),
        };
        let headline = crate::tool_summary::cached_headline(&call.input).unwrap_or_default();
        let id = call.id.clone();
        div()
            .id(SharedString::from(format!("tool-{}", call.id)))
            .debug_selector({
                let id = call.id.clone();
                move || format!("tool-{id}")
            })
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                // Opening output is a reading action, not new streamed content.
                // Keep the shared tool header in view while reading output.
                this.stream_motion.release(&this.transcript_scroll);
                this.follow = false;
                if !this.expanded_tools.remove(&id) {
                    this.expanded_tools.insert(id.clone());
                }
                haptics::play(Haptic::Selection);
                cx.notify()
            }))
            .child(
                div()
                    .debug_selector({
                        let id = call.id.clone();
                        move || format!("tool-header-{id}")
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
                        div()
                            .flex_shrink_0()
                            .max_w(px(104.))
                            .truncate()
                            .text_color(t.text)
                            .child(call.name.clone()),
                    )
                    .when(!headline.is_empty(), |d| {
                        d.child(div().flex_none().text_color(t.text_muted).child("·"))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(t.text_secondary)
                                    .child(headline),
                            )
                    }),
            )
            .when(expanded, |d| {
                let failure = match &call.status {
                    ToolStatus::Failed(message) => Some(message.as_str()),
                    _ => None,
                };
                let body =
                    crate::tool_output::body(&call.output, failure, &call.input).into_owned();
                d.child(
                    div()
                        .mt(px(4.))
                        .ml(px(6.))
                        .pl(px(10.))
                        .py(px(4.))
                        .border_l_1()
                        .border_color(t.border_focus)
                        .text_size(crate::system::fs(11.))
                        .text_color(t.text_secondary)
                        .child(body),
                )
            })
            .into_any_element()
    }

    /// Phone composer: 44pt actions inside a 22px-radius focused outline,
    /// then desktop's pill row: model, effort, `Provider · Auth` on the left,
    /// the machine chip on the right.
    fn render_composer(
        &self,
        t: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.render_composer_for(
            &self.session,
            &self.composer,
            &self.attach.pending,
            false,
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
        preview: bool,
        t: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let local = self.session_is_local_chat(session);
        let cloud_failover = local && self.local_chat_cloud_failover(session);
        let moving_to_cloud = local
            && session
                .session_id
                .as_deref()
                .is_some_and(|id| self.local_transfer_in_flight(id));
        let processing = session.is_processing;
        let sleeping = !local && session.phase == ConnectionPhase::Sleeping;
        let attaching = !preview && self.attaching_media();
        let ready = !attaching && session.session_id.is_some()
            && (sleeping || (session.phase == ConnectionPhase::Connected
                && (!local || self.local_chat_ready(session)))
                || (cloud_failover && !self.offline && self.local_chat_ready(session)));
        let has_text = !composer.read(cx).text().trim().is_empty() || !pending.is_empty();
        let focused = !preview && composer.read(cx).is_focused(window);
        // A six-line draft must not grow through the software keyboard on
        // compact phones. Keep the draft intact and let TextInput scroll its
        // caret within a viewport-sized number of visible lines instead.
        let height = self
            .device
            .map_or(f32::from(window.viewport_size().height), |(_, h)| h);
        let (top, base) = if self.device.is_some() {
            (self.safe.top, self.safe.bottom)
        } else {
            let safe = window.window_insets().safe_area;
            (f32::from(safe.top), f32::from(safe.bottom))
        };
        let available = (height - top - base - self.kb_lift - 48.).max(0.);
        let compact = self.keyboard_up && available < 240.;
        let line_height = f32::from(crate::system::fs(20.));
        // Reserve composer chrome and metadata before budgeting visible rows.
        let tray = if pending.is_empty() { 0. } else { 64. };
        let menu = if !preview && self.attach.menu {
            52.
        } else {
            0.
        };
        let reserve = if local { 84. + line_height * 2. } else { 84. } + tray + menu;
        let max_lines = ((available - reserve) / line_height).floor().clamp(1., 6.) as usize;
        if composer.read(cx).visible_lines != Some(max_lines) {
            composer.update(cx, |input, cx| {
                input.visible_lines = Some(max_lines);
                cx.notify();
            });
        }
        let model_raw = session.model_name.clone();
        let model = crate::labels::pretty_model(model_raw.as_deref());
        let effort = session
            .reasoning_effort
            .clone()
            .filter(|e| !e.trim().is_empty() && model_raw.is_some());
        let account = crate::labels::routed_account_label(session.account_masked_email.as_deref());
        let open_picker = cx.listener(|this, _, window, cx| {
            window.blur(cx);
            if !this.model_picker {
                haptics::play(Haptic::Light);
            }
            this.model_picker = true;
            cx.notify();
        });
        div()
            .id("chat-composer")
            .children(self.render_attachment_tray(pending, preview, t, cx))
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
            .gap(px(4.))
            .px(px(12.))
            .pt(px(if compact { 2. } else { 6. }))
            .pb(px(if compact { 2. } else { 8. }))
            .bg(t.background)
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
            .when(!ready, |d| {
                d.child(
                    label(
                        if attaching {
                            "Preparing attachment…"
                        } else if moving_to_cloud {
                            "Moving session to cloud…"
                        } else if local && compact {
                            "Waiting for your computer"
                        } else if local {
                            "Waiting for your computer or message delivery. Your draft stays here."
                        } else if matches!(
                            session.phase,
                            ConnectionPhase::Failed { .. } | ConnectionPhase::Disconnected
                        ) {
                            "Not connected. Your draft stays here."
                        } else {
                            "Connecting… You can keep typing."
                        },
                        t.text_muted,
                        10.5,
                    )
                    .debug_selector(|| "composer-connection-status".into())
                    .px(px(8.)),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(4.))
                    .min_h(px(52.))
                    .relative()
                    .rounded(px(26.))
                    .child(self.composer_recorder())
                    .child(crate::ink_border::ink_frame(
                        26.,
                        if focused { t.text } else { t.text_muted },
                    ))
                    .child(
                        round_button("attach-photo", "+", t.text_secondary, !preview, t)
                            .a11y_button("Attach photo or video")
                            .when(!preview, |d| {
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
                                if sleeping && !has_text { "↻" } else if ready { "↑" } else { "…" },
                                t.text_strong,
                                ready && (has_text || sleeping),
                                t,
                            )
                            .a11y_button(if attaching {
                                "Preparing attachment"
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
                            .when(ready && (has_text || sleeping), |d| {
                                d.on_click(cx.listener(|this, _, _, cx| this.send_draft(cx)))
                            })
                        },
                    ),
            )
            // With the keyboard up, nothing sits under the input line: the
            // model, effort, provider and directory return when it closes.
            .when(local && !self.keyboard_up, |d| {
                d.child(
                    label(
                        if moving_to_cloud {
                            "Moving session to cloud…"
                        } else if cloud_failover {
                            if compact {
                                "Offline · Sends in cloud"
                            } else {
                                "Computer is offline · Sending continues in cloud"
                            }
                        } else if compact {
                            "On your computer"
                        } else {
                            "On your computer · Messages run there, not in cloud"
                        },
                        t.text_muted,
                        10.5,
                    )
                    .debug_selector(|| "local-chat-location".into())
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
            .when(!local && !self.keyboard_up, |d| {
                d.child(
                    div()
                        .id("chat-metadata")
                        .debug_selector(move || {
                            if preview {
                                "preview-chat-metadata"
                            } else {
                                "chat-metadata"
                            }
                            .into()
                        })
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(4.))
                        .px(px(4.))
                        .overflow_hidden()
                        .child(
                            div()
                                .flex()
                                .flex_auto()
                                .items_center()
                                .gap(px(4.))
                                .min_w_0()
                                .overflow_hidden()
                                .child(
                                    pill("pill-model", model, t)
                                        .flex_shrink_1()
                                        .min_w(px(48.))
                                        .on_click(open_picker),
                                )
                                .when_some(effort, |d, e| {
                                    d.child(
                                        pill("pill-effort", e, t).flex_shrink_1().min_w(px(24.)),
                                    )
                                })
                                .child(
                                    pill("pill-account", account, t)
                                        .flex_shrink_1()
                                        .min_w(px(40.))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            window.blur(cx);
                                            if !this.model_picker {
                                                haptics::play(Haptic::Light);
                                            }
                                            this.model_picker = true;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child({
                            // Desktop's location label: cloud icon, repo name,
                            // then its dim parent path on the cloud VM.
                            let (name, parent) =
                                crate::labels::cloud_location(session.working_dir.as_deref());
                            div()
                                .id("location")
                                .debug_selector(move || {
                                    if preview {
                                        "preview-location"
                                    } else {
                                        "location"
                                    }
                                    .into()
                                })
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_dir_picker(window, cx)
                                }))
                                .flex_shrink(8.)
                                .min_w_0()
                                .px(px(4.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(crate::ink_border::ink_icon(
                                    "icons/cloud.svg",
                                    14.,
                                    9.,
                                    t.text_secondary,
                                ))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_shrink_1()
                                        .truncate()
                                        .text_size(crate::system::fs(11.5))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(t.text_secondary)
                                        .child(name),
                                )
                                .children(if preview {
                                    None
                                } else {
                                    self.render_git_summary(t, cx)
                                })
                                .when_some(parent, |d, p| {
                                    d.child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(crate::system::fs(10.5))
                                            .text_color(t.text_muted)
                                            .child(p),
                                    )
                                })
                        }),
                )
            })
    }

    /// Bottom sheet listing every model route, grouped by model. Tapping one
    /// switches the session to that model on that provider.
    fn render_model_picker(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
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
                                label("Loading models…", t.text_muted, 13.)
                                    .p(px(8.))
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
                        .child(div().h(px(1.)).bg(t.border))
                        .child(default_dir)
                        .child(div().h(px(1.)).bg(t.border))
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
                        .child(
                            outline_button("sign-out", "Sign out", true, t)
                                .text_color(t.error)
                                .on_click(cx.listener(|this, _, _, cx| this.sign_out(cx))),
                        )
                        .child(
                            outline_button(
                                "delete-account",
                                match self.delete_step {
                                    0 => "Delete account",
                                    1 => "Tap again to permanently delete",
                                    _ => "Deleting account…",
                                },
                                self.account.is_some() && self.delete_step < 2,
                                t,
                            )
                            .text_color(t.error)
                            .on_click(cx.listener(|this, _, _, cx| this.delete_account_tap(cx))),
                        )
                        .when(self.delete_step == 1, |d| {
                            d.child(label(
                                "Cancels your subscription and erases your jcode.sh account. This cannot be undone.",
                                t.text_muted,
                                11.,
                            ))
                        })
                        .when_some(self.delete_error.clone(), |d, e| d.child(label(e, t.error, 11.))),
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
        .size(px(44.))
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
    use jcode_mobile_core::account_usage::AccountStatus;
    let pct_color = |left: u8| match left {
        0 => t.error,
        1..=20 => t.warning,
        _ => t.ok,
    };
    let bar = |left: u8| {
        div()
            .w(px(36.))
            .h(px(3.))
            .rounded(px(2.))
            .bg(with_alpha(t.text_muted, 0.25))
            .child(div().h_full().rounded(px(2.)).w(px(36. * (100 - left) as f32 / 100.)).bg(pct_color(left)))
    };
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
    for row in &session.account_usage {
        let dot = match row.status() {
            AccountStatus::Available => t.ok,
            AccountStatus::Unknown => t.warning,
            AccountStatus::Exhausted => t.error,
        };
        let active = session.is_active_account(row);
        let mut windows = div().flex().flex_wrap().items_center().gap_x(px(8.)).gap_y(px(2.)).pl(px(14.));
        for w in &row.windows {
            windows = windows.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(label(w.label.clone(), t.text_muted, 11.))
                    .child(bar(w.left_pct))
                    .child(label(format!("{}% left", w.left_pct), pct_color(w.left_pct), 11.)),
            );
        }
        if let Some(n) = row.banked_resets {
            windows = windows.child(label(format!("↻ {n} reset{}", if n == 1 { "" } else { "s" }), t.ok, 11.));
        }
        if row.error.is_some() || row.windows.is_empty() {
            let note = row.error.clone().unwrap_or_else(|| "usage unknown".into());
            windows = windows.child(label(note, t.text_muted, 11.).whitespace_normal());
        }
        card = card.child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().size(px(7.)).rounded_full().bg(dot))
                        .child(label(row.provider, if active { t.text_strong } else { t.text_muted }, 12.))
                        .child(label(row.name.clone(), if active { t.text_strong } else { t.text }, 12.))
                        .when(active, |d| d.child(label("· this session", t.accent, 11.))),
                )
                .child(windows),
        );
    }
    card
}

fn banner(msg: &str, tint: Hsla, t: &Theme) -> gpui::Div {
    div()
        .w_full()
        .relative()
        .px(px(10.))
        .py(px(8.))
        .rounded(px(6.))
        .bg(with_alpha(tint, 0.06))
        .ink_border(6., with_alpha(tint, 0.3))
        .overflow_hidden()
        .child(label("✗", tint, 12.).absolute().left(px(10.)).top(px(8.)))
        // Use block layout, not a flex text item: native GPUI can otherwise
        // reserve wrapped height while painting an intrinsic-width single line.
        .child(
            div().pl(px(20.)).child(
                label(msg.to_string(), t.text, 12.)
                    .debug_selector(|| "banner-text".into())
                    .w_full()
                    .whitespace_normal(),
            ),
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
        if !self.offline {
            crate::notify::set_visible_session(self.session.session_id.clone());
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
            Screen::SignIn => self.render_sign_in(&t, cx),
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
                .child(self.render_model_picker(&t, cx))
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
        let body = match self.render_session_map(&t, window, cx) {
            Some(map) => div()
                .relative()
                .size_full()
                .flex()
                .flex_col()
                .child(body)
                .child(map)
                .into_any_element(),
            None => body,
        };
        let body = self.wrap_wide(body, &t, window, cx);
        self.drawer_insets = (top, base);
        let drawer = self.render_drawer(&t, window, cx);
        let viewer = self.image_viewer(&t, cx);
        let viewing = viewer.is_some();
        let body = viewer.unwrap_or(body);
        let screen = div()
            .relative()
            .flex()
            .flex_col()
            .bg(t.background)
            .text_color(t.text)
            .font_family(FONT)
            .pt(px(top))
            .pb(px(bottom))
            .overflow_hidden()
            .capture_any_mouse_down(cx.listener(|this, _, _, _| this.keep_current_tab()))
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                this.keep_current_tab();
                if event.keystroke.key == "escape" && this.close_image(cx) {
                    cx.stop_propagation();
                    return;
                }
                if cfg!(target_os = "android")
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
            // Two-finger pinch out: zoom to the map of live sessions.
            .on_pinch(
                cx.listener(move |this, ev: &gpui::PinchEvent, _, cx| {
                    this.keep_current_tab();
                    if !viewing { this.session_map_pinch(ev, cx) }
                }),
            )
            .child(body)
            // A software keyboard belongs above every app overlay, as UIKit
            // does. The drawer must not occlude its own search/transfer keys.
            .when(!viewing, |d| d.children(drawer))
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
        // Dev hook (JCODE_MOBILE_FRAMELESS): bare screen for App Store screenshots.
        if self.device.is_some() && std::env::var_os("JCODE_MOBILE_FRAMELESS").is_some() {
            return screen.size_full().into_any_element();
        }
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
                        .when(self.safe.top >= 47., |d| {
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
            for selector in ["menu", "new-session", "send"] {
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
            let tab = cx.debug_bounds("tab-0").expect("tab rendered");
            assert!(tab.size.height >= px(44.));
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

/// "Jcode Mobile v0.1.0 · build 1793919915": the build number is the
/// CFBundleVersion TestFlight lists, so installs are told apart on screen.
pub(crate) fn version_label() -> &'static str {
    static LABEL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    LABEL.get_or_init(|| {
        let build = jcode_mobile_core::crash::bundle_version().unwrap_or_else(|| "dev".into());
        format!(
            "Jcode Mobile v{} · build {build}",
            env!("CARGO_PKG_VERSION")
        )
    })
}

/// Full-area loading state: the spinning ink donut over a quiet caption.
pub(crate) fn loading_screen(
    caption: &'static str,
    t: &crate::theme::Theme,
    started: std::time::Instant,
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
        .child(crate::donut::animated_donut(120., t.text_strong, started))
        .child(label(caption, t.text_muted, 13.))
}
