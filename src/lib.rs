//! jcode mobile. On Linux/macOS this opens an iPhone-sized preview window
//! (390x844 points, iPhone 15-class safe areas) that talks to a real server.

#[cfg(target_os = "android")]
mod android_input;
#[cfg(target_os = "android")]
mod android_services;

mod app;
mod donut;
mod donut_field;
mod gestures;
mod haptics;
mod ink;
mod spin_math;
mod ink_border;
mod inline_zoom;
mod ios_ext;
mod labels;
mod markdown;
mod media;
mod composer_clipboard;
mod notify;
mod perf;
mod scroll_follow;
mod share;
mod sim_keyboard;
mod platform;
mod session_scene;
mod stream_reveal;
mod swipe;
mod system;
mod tabs;
mod text_input;
mod text_selection;
mod theme;
mod tool_summary;
mod transcript_notice;
mod voice_capture;
mod voice_demo;
mod voice_gesture;
mod voice_stream;
mod voice_visual;
mod web_auth;

use std::borrow::Cow;

use gpui::{App, Bounds, WindowBounds, WindowOptions, prelude::*, px, size};

use app::{MobileApp, SafeArea};

fn load_fonts(cx: &App) {
    let fonts: Vec<Cow<'static, [u8]>> = vec![
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Medium.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Italic.ttf")),
    ];
    cx.text_system()
        .add_fonts(fonts)
        .expect("load bundled fonts");
}

/// Bundled SVG icons (shared with jcode-desktop's `assets/icons`).
pub(crate) struct Assets;

impl gpui::AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(match path {
            "icons/plus.svg" => Some(Cow::Borrowed(include_bytes!("../assets/icons/plus.svg"))),
            "icons/camera.svg" => Some(Cow::Borrowed(include_bytes!("../assets/icons/camera.svg"))),
            "icons/gallery.svg" => Some(Cow::Borrowed(include_bytes!("../assets/icons/gallery.svg"))),
            "icons/file.svg" => Some(Cow::Borrowed(include_bytes!("../assets/icons/file.svg"))),
            "icons/play.svg" => Some(Cow::Borrowed(include_bytes!("../assets/icons/play.svg"))),
            "icons/arrow-up.svg" => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/arrow-up.svg"
            ))),
            "icons/cloud.svg" => Some(Cow::Borrowed(include_bytes!("../assets/icons/cloud.svg"))),
            "icons/laptop.svg" => Some(Cow::Borrowed(include_bytes!("../assets/icons/laptop.svg"))),
            "icons/git-branch.svg" => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/git-branch.svg"
            ))),
            "icons/refresh.svg" => {
                Some(Cow::Borrowed(include_bytes!("../assets/icons/refresh.svg")))
            }
            "icons/microphone.svg" => Some(Cow::Borrowed(include_bytes!(
                "../assets/icons/microphone.svg"
            ))),
            "icons/search.svg" => Some(Cow::Borrowed(include_bytes!("../assets/icons/search.svg"))),
            "icons/settings.svg" => Some(Cow::Borrowed(include_bytes!("../assets/icons/settings.svg"))),
            _ => None,
        })
    }

    fn list(&self, _path: &str) -> gpui::Result<Vec<gpui::SharedString>> {
        Ok(vec![
            "icons/plus.svg".into(),
            "icons/camera.svg".into(),
            "icons/gallery.svg".into(),
            "icons/file.svg".into(),
            "icons/play.svg".into(),
            "icons/microphone.svg".into(),
            "icons/search.svg".into(),
            "icons/settings.svg".into(),
            "icons/arrow-up.svg".into(),
            "icons/cloud.svg".into(),
            "icons/laptop.svg".into(),
            "icons/git-branch.svg".into(),
            "icons/refresh.svg".into(),
        ])
    }
}

#[cfg(all(target_os = "android", debug_assertions))]
static ANDROID_DEBUG_DEMO: std::sync::OnceLock<String> = std::sync::OnceLock::new();
#[cfg(all(target_os = "android", debug_assertions))]
static ANDROID_DEBUG_SHARE_PROBE: std::sync::OnceLock<std::path::PathBuf> =
    std::sync::OnceLock::new();

#[cfg(all(target_os = "android", debug_assertions))]
pub(crate) fn android_debug_share_probe_path() -> Option<&'static std::path::Path> {
    ANDROID_DEBUG_SHARE_PROBE
        .get()
        .map(std::path::PathBuf::as_path)
}

pub(crate) fn android_debug_share_probe_enabled() -> bool {
    #[cfg(all(target_os = "android", debug_assertions))]
    {
        return android_debug_share_probe_path().is_some();
    }
    #[cfg(not(all(target_os = "android", debug_assertions)))]
    {
        false
    }
}

/// Explicit debug opt-in only. Java supplies its own private files directory,
/// never a path from an external Intent or a persisted account.
#[cfg(all(target_os = "android", debug_assertions))]
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jcode_mobile_JcodeActivity_nativeConfigureDebugShareProbe(
    mut env: jni::JNIEnv,
    _: jni::objects::JClass,
    directory: jni::objects::JString,
) {
    if !android_debug_demo_enabled() {
        return;
    }
    if let Ok(directory) = env.get_string(&directory) {
        let directory: String = directory.into();
        let _ = ANDROID_DEBUG_SHARE_PROBE
            .set(std::path::PathBuf::from(directory).join("incoming-share-state.json"));
    }
}

fn android_debug_demo() -> Option<&'static str> {
    #[cfg(all(target_os = "android", debug_assertions))]
    {
        return ANDROID_DEBUG_DEMO.get().map(String::as_str);
    }
    #[cfg(not(all(target_os = "android", debug_assertions)))]
    {
        None
    }
}

pub(crate) fn android_debug_demo_enabled() -> bool {
    android_debug_demo().is_some()
}

/// Debug-only test route into existing shared GPUI demo data, never a Java UI.
#[cfg(all(target_os = "android", debug_assertions))]
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_jcode_mobile_JcodeActivity_nativeConfigureDebugDemo(
    mut env: jni::JNIEnv,
    _: jni::objects::JClass,
    mode: jni::objects::JString,
) {
    if let Ok(mode) = env.get_string(&mode) {
        let mode: String = mode.into();
        if matches!(
            mode.as_str(),
            "todos"
                | "todos-expanded"
                | "git"
                | "git-expanded"
                | "git-loading"
                | "git-error"
                | "git-clean"
        ) {
            let _ = ANDROID_DEBUG_DEMO.set(mode);
        }
    }
}

pub fn run() {
    run_with_application(|| platform::application(gpui_platform::current_platform(false)));
}

/// Android's NativeActivity glue enters the exact same app and renderer.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: gpui_platform::android_activity::AndroidApp) {
    android_logging::init();
    log::info!("jcode-mobile: shared GPUI NativeActivity bootstrap");
    run_with_application(|| {
        platform::application(std::rc::Rc::new(gpui_platform::android::AndroidPlatform::new(app)))
    });
}

#[cfg(target_os = "android")]
mod android_logging {
    use std::ffi::{CString, c_char, c_int};

    #[link(name = "log")]
    unsafe extern "C" {
        fn __android_log_write(priority: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    }

    struct Logger;
    static LOGGER: Logger = Logger;
    impl log::Log for Logger {
        fn enabled(&self, metadata: &log::Metadata) -> bool {
            metadata.level() <= log::Level::Info
        }
        fn log(&self, record: &log::Record) {
            if !self.enabled(record.metadata()) {
                return;
            }
            let priority = match record.level() {
                log::Level::Error => 6,
                log::Level::Warn => 5,
                log::Level::Info => 4,
                _ => 3,
            };
            let message = format!("{}: {}", record.target(), record.args()).replace('\0', " ");
            if let Ok(message) = CString::new(message) {
                // Both strings are NUL-terminated and live for this synchronous call.
                unsafe {
                    __android_log_write(priority, c"JcodeGPUI".as_ptr(), message.as_ptr());
                }
            }
        }
        fn flush(&self) {}
    }
    pub fn init() {
        if log::set_logger(&LOGGER).is_ok() {
            log::set_max_level(log::LevelFilter::Info);
        }
    }
}

fn run_with_application(make_application: impl FnOnce() -> (gpui::Application, platform::PanInput)) {
    // Desktop fixtures must be offline even before MobileApp::new:
    // diagnostics and the pending-crash uploader can read saved credentials.
    let offline_demo = !cfg!(any(target_os = "ios", target_os = "android"))
        && std::env::var_os("JCODE_MOBILE_DEMO").is_some();
    let notification_demo = offline_demo
        && std::env::var("JCODE_MOBILE_DEMO").as_deref() == Ok("notifications");
    let _ = jcode_mobile_core::timing::process_start();
    // Open the opt-in local sink before input arrives, not on the first scroll.
    let _ = perf::start();
    if !offline_demo && std::env::var_os("JCODE_VOICE_DEMO").is_some() {
        voice_demo::run();
        return;
    }
    if !offline_demo {
        // Don't let an offline demo panic replace a report uploaded on a later launch.
        let crash_path = jcode_mobile_core::crash::default_path();
        jcode_mobile_core::crash::install_hook(crash_path.clone());
        // On iOS the active login starts these only after a separate opt-in.
        if !cfg!(target_os = "ios") && !android_debug_demo_enabled() {
            jcode_mobile_core::diagnostics::start();
            std::thread::spawn(move || {
                let account = jcode_mobile_core::cloud::AccountStore::default_location().load();
                // Startup may go straight to a computer. Don't dial SSH until
                // discovery selects Cloud or the user explicitly asks for it.
                if let Err(e) = jcode_mobile_core::crash::upload_pending(&crash_path, account.as_ref())
                {
                    log::warn!("jcode-mobile: crash upload failed: {e}");
                }
            });
        }
    }
    let (application, pan_input) = make_application();
    let application = application.with_assets(Assets);
    // jcode:// deep links (share extension, Shortcuts, Live Activity taps).
    if !notification_demo {
        application.on_open_urls(ios_ext::handle_urls);
    }
    application.run(move |cx: &mut App| {
        cx.set_global(pan_input);
        jcode_mobile_core::timing::stage(
            "app launched",
            jcode_mobile_core::timing::process_start().elapsed(),
        );
        log::info!("jcode-mobile: launched");
        load_fonts(cx);
        jcode_mobile_core::timing::stage(
            "app fonts loaded",
            jcode_mobile_core::timing::process_start().elapsed(),
        );
        log::info!("jcode-mobile: fonts loaded");
        app::init(cx);
        // JCODE_MOBILE_SIZE=WxH overrides the device (e.g. 375x667 for an SE).
        let (w, h) = std::env::var("JCODE_MOBILE_SIZE")
            .ok()
            .and_then(|s| {
                let (a, b) = s.split_once('x')?;
                Some((a.parse().ok()?, b.parse().ok()?))
            })
            .unwrap_or((390.0f32, 844.0f32));
        let safe = if cfg!(target_os = "android") {
            SafeArea {
                top: 0.0,
                bottom: 0.0,
            }
        } else if h >= 800.0 {
            SafeArea {
                top: 47.0,
                bottom: 34.0,
            }
        } else {
            SafeArea {
                top: 20.0,
                bottom: 0.0,
            }
        };
        let pad = if std::env::var_os("JCODE_MOBILE_FRAMELESS").is_some() {
            0.
        } else {
            40.
        };
        let bounds = Bounds::centered(None, size(px(w + pad), px(h + pad)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                app_id: Some("jcode-mobile".into()),
                ..Default::default()
            },
            |window, cx| {
                cx.new(|cx| {
                    // Desktop preview: the mouse acts as a finger, so drags go
                    // through gpui's touch recognizer exactly like on the phone
                    // (touch-phase pans, taps, long press). JCODE_MOBILE_MOUSE=1
                    // restores plain mouse input.
                    if !cfg!(any(target_os = "ios", target_os = "android"))
                        && std::env::var_os("JCODE_MOBILE_MOUSE").is_none()
                    {
                        window.set_emulate_touch_from_mouse(true);
                    }
                    let mut app = MobileApp::new(safe, window, cx);
                    if !cfg!(any(target_os = "ios", target_os = "android")) {
                        app.device = Some((w, h));
                        #[cfg(not(any(target_os = "ios", target_os = "android")))]
                        if notification_demo {
                            app.seed_notification_demo(cx);
                        }
                        if let Ok(demo) = std::env::var("JCODE_MOBILE_DEMO").as_deref()
                            && demo.starts_with("todos")
                        {
                            app.seed_todo_demo(demo == "todos-expanded");
                        }
                        if let Ok(demo) = std::env::var("JCODE_MOBILE_DEMO").as_deref()
                            && demo.starts_with("git")
                        {
                            app.seed_todo_demo(false);
                            app.seed_git_demo(demo);
                        }
                    }
                    #[cfg(all(target_os = "android", debug_assertions))]
                    if let Some(demo) = android_debug_demo() {
                        app.seed_todo_demo(demo == "todos-expanded");
                        if demo.starts_with("git") {
                            app.seed_git_demo(demo);
                        }
                        log::info!("jcode-mobile: shared GPUI debug demo {demo}");
                    }
                    app
                })
            },
        )
        .expect("open window");
        // Dev hook: JCODE_MOBILE_OPEN_URL=jcode://new?text=hi simulates a deep link.
        if !notification_demo && let Ok(url) = std::env::var("JCODE_MOBILE_OPEN_URL") {
            ios_ext::handle_urls(vec![url]);
        }
        log::info!("jcode-mobile: window opened");
        cx.activate(true);
    });
}
