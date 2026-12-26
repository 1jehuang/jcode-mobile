//! The transcript can suggest one DNS name. Enrollment and device selection
//! are Settings-only, and no callback carries native browser data into GPUI.
use super::{MobileApp, Screen};
use gpui::{App, Context, Window};

const REVIEW: &str = "jcode-private://review/";

/// Parse exactly the form printed by the companion. Don't normalize a URL
/// into a different origin. The native bridge checks the host again.
pub(crate) fn review_host(url: &str) -> Option<&str> {
    let host = url.strip_prefix(REVIEW)?;
    let (_, tld) = host.rsplit_once('.')?;
    (host.len() <= 120
        && tld.len() >= 2
        && tld.bytes().all(|b| b.is_ascii_lowercase())
        && host.split('.').all(|part| {
            (1..=63).contains(&part.len())
                && !part.starts_with('-')
                && !part.ends_with('-')
                && !part.starts_with("xn--")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        }))
    .then_some(host)
}

pub(crate) fn review_tap(host: &str, window: &Window, cx: &mut App) {
    if let Some(Some(app)) = window.root::<MobileApp>() {
        app.update(cx, |app, cx| app.private_firefox(Some(host), cx));
    }
}

#[cfg(target_os = "ios")]
fn bridge() -> Option<unsafe extern "C" fn(*const std::ffi::c_char) -> i32> {
    let symbol = crate::media::symbol(c"jcode_private_firefox_v1")?;
    // SAFETY: the versioned Swift export consumes the nullable C string
    // synchronously. No HTML, chat, server, or credential handle crosses it.
    Some(unsafe {
        std::mem::transmute::<
            *mut std::ffi::c_void,
            unsafe extern "C" fn(*const std::ffi::c_char) -> i32,
        >(symbol)
    })
}

pub(super) fn available() -> bool {
    #[cfg(test)]
    if tests::SHOW_BUTTON.get() {
        return true;
    }
    #[cfg(target_os = "ios")]
    {
        bridge().is_some()
    }
    #[cfg(not(target_os = "ios"))]
    {
        false
    }
}

fn present(_host: Option<&str>) -> bool {
    #[cfg(target_os = "ios")]
    {
        let Some(call) = bridge() else { return false };
        let Ok(host) = _host.map(std::ffi::CString::new).transpose() else {
            return false;
        };
        // SAFETY: the string lives across this call. Only the Settings button
        // below can pass a null pointer to the enrollment-capable sheet.
        unsafe { call(host.as_ref().map_or(std::ptr::null(), |s| s.as_ptr())) == 1 }
    }
    #[cfg(not(target_os = "ios"))]
    {
        false
    }
}

impl MobileApp {
    pub(super) fn private_firefox(&mut self, host: Option<&str>, cx: &mut Context<Self>) {
        if !matches!(
            (&self.screen, host),
            (Screen::Settings, None) | (Screen::Chat, Some(_))
        ) {
            return;
        }
        if self.voice.starting
            || self.voice.recording.is_some()
            || self.voice.sending()
            || self.attach.holding_video()
        {
            self.toast("Finish recording before opening Private Firefox.");
        } else if self.offline || !available() {
            self.toast("Private Firefox needs a supported iPhone.");
        } else {
            self.close_camera();
            self.dismiss_attach_menu();
            self.blur_on_render = true;
            if !present(host) {
                self.toast("Close the open sheet and try Private Firefox again.");
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{account_coverage, navigation_coverage};
    use gpui::{TestAppContext, TouchPhase, point, px, size};

    thread_local! {
        // Exercise the same Settings layout. The offline gate still forbids native calls.
        pub(super) static SHOW_BUTTON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    #[gpui::test]
    fn private_firefox_settings_tap_is_local_and_guards_recording(cx: &mut TestAppContext) {
        let (view, cx) = account_coverage::mount(cx);
        view.update(cx, |app, cx| {
            app.account = Some(account_coverage::account());
            app.screen = Screen::Settings;
            app.composer
                .update(cx, |input, cx| input.set_text("untouched", cx));
            cx.notify();
        });
        account_coverage::settle_settings_fixture(&view, cx);
        #[cfg(not(target_os = "ios"))]
        assert!(cx.debug_bounds("private-firefox").is_none());
        SHOW_BUTTON.set(true);
        for (width, scale) in [(390., 1.), (320., 1.6)] {
            let _settings = crate::system::settings_fixture(scale, true, true);
            cx.simulate_resize(size(px(width), px(844.)));
            view.update(cx, |app, cx| {
                app.device = Some((width, 844.));
                app.voice.starting = false;
                cx.notify();
            });
            account_coverage::settle_settings_fixture(&view, cx);
            let bounds = cx.debug_bounds("private-firefox").unwrap();
            assert!(bounds.left() >= px(0.) && bounds.right() <= px(width));
            account_coverage::tap(cx, "private-firefox");
            view.update(cx, |app, _| {
                assert_eq!(
                    app.test_toast(),
                    Some("Private Firefox needs a supported iPhone.")
                );
                app.voice.starting = true;
            });
            account_coverage::tap(cx, "private-firefox");
            view.read_with(cx, |app, cx| {
                assert_eq!(
                    app.test_toast(),
                    Some("Finish recording before opening Private Firefox.")
                );
                assert!(matches!(app.screen, Screen::Settings) && app.voice.starting);
                assert_eq!(app.composer.read(cx).text(), "untouched");
                assert!(app.session.transcript.is_empty());
            });
        }
        SHOW_BUTTON.set(false);
        assert!(cx.cx.opened_url().is_none());
    }

    #[gpui::test]
    fn private_firefox_chat_tap_never_dispatches_to_the_os(cx: &mut TestAppContext) {
        let (view, cx) = navigation_coverage::mount(cx);
        for (id, link, review) in [
            (1, "jcode-private://pair/shop.example", false),
            (2, "jcode-private://review/shop.example?fill=1", false),
            (3, "jcode-private://review/shop.example", true),
        ] {
            view.update(cx, |app, cx| {
                app.session.apply_synced_messages(
                    serde_json::from_value(serde_json::json!([
                        {"seq": id, "role": "assistant", "text": format!("[Review site]({link})")}
                    ]))
                    .unwrap(),
                );
                cx.notify();
            });
            navigation_coverage::draw(cx);
            view.read_with(cx, |app, _| assert!(app.test_toast().is_none()));
            let entry = cx
                .debug_bounds(["entry-1", "entry-2", "entry-3"][id as usize - 1])
                .unwrap();
            let pos = point(entry.left() + px(26.), entry.top() + px(15.));
            for phase in [TouchPhase::Started, TouchPhase::Ended] {
                navigation_coverage::touch_at(cx, 40 + id, phase, pos);
            }
            view.read_with(cx, |app, _| {
                assert_eq!(
                    app.test_toast(),
                    review.then_some("Private Firefox needs a supported iPhone.")
                );
                assert!(matches!(app.screen, Screen::Chat));
                assert_eq!(app.session.transcript.len(), 1);
            });
            assert!(cx.cx.opened_url().is_none());
        }
    }

    #[test]
    fn agent_review_cannot_choose_transport_enroll_or_authorize() {
        assert_eq!(
            review_host("jcode-private://review/shop-1.checkout.example"),
            Some("shop-1.checkout.example")
        );
        for bad in [
            "jcode-private://pair/host.test",
            "jcode-private://review/",
            "jcode://review/host.test",
            "jcode-private://review/merchant.test?fill=true",
            "jcode-private://review/merchant.test#approve",
            "jcode-private://review/merchant.test/",
            "jcode-private://review/127.0.0.1",
            "jcode-private://review/xn--lookalike.test",
            "jcode-private://review/user@host.test",
            "jcode-private://review/host.test:443",
            "jcode-private://review/a..test",
            "jcode-private://review/host.TEST",
            "jcode-private://review/host.test\0",
            "jcode-private://review/host.test%2fpath",
            "jcode-private://review/bаnk.example",
        ] {
            assert!(review_host(bad).is_none());
        }
    }
}
