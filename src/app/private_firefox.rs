//! Chat can suggest a DNS name, a public listing or a reviewed step. Pairing is
//! Settings-only. No callback carries private browser data into GPUI.
use super::{MobileApp, Screen};
use gpui::{App, Context, Window};

#[cfg(any(target_os = "ios", test))]
mod handback;

const REVIEW: &str = "jcode-private://review/";

/// Accept the exact catalog grammar shared with the native sheet and helper.
/// The item is a variant-specific listing identifier, not a merchant URL.
fn valid_item(path: &str) -> bool {
    let Some(suffix) = path.strip_prefix("item/v1/") else {
        return false;
    };
    let mut parts = suffix.split('/');
    let (Some(store), Some(item), Some(count), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    if !matches!(count.as_bytes(), [b'1'..=b'9']) {
        return false;
    }
    let numeric = !item.starts_with('0') && item.bytes().all(|b| b.is_ascii_digit());
    match store {
        "homedepot" => numeric && item.len() == 9,
        "amazon" => {
            item.len() == 10
                && item
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        }
        "walmart" => numeric && (5..=15).contains(&item.len()),
        "target" => numeric && item.len() == 8,
        "sandbox" => item == "flat-stone-34-white" && count == "1",
        _ => false,
    }
}

fn step(path: &str) -> Option<i32> {
    match path {
        "step/resume" => Some(1),
        "step/down" => Some(2),
        "step/up" => Some(3),
        _ => None,
    }
}

pub(crate) fn review_target(url: &str) -> Option<&str> {
    let path = url.strip_prefix("jcode-private://")?;
    if step(path).is_some() || (path.len() <= 120 && valid_item(path)) {
        return Some(path);
    }
    review_host(url)
}

/// Parse exactly the form printed by the companion. Don't normalize a URL
/// into a different origin. The native bridge checks the host again.
fn review_host(url: &str) -> Option<&str> {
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

pub(crate) fn review_tap(target: &str, window: &Window, cx: &mut App) {
    if let Some(Some(app)) = window.root::<MobileApp>() {
        app.update(cx, |app, cx| app.private_firefox(Some(target), cx));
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

fn present(_target: Option<&str>) -> bool {
    #[cfg(target_os = "ios")]
    {
        let Some(call) = bridge() else { return false };
        let Ok(target) = _target.map(std::ffi::CString::new).transpose() else {
            return false;
        };
        // SAFETY: the string lives across this call. Only the Settings button
        // below can pass a null pointer to the enrollment-capable sheet.
        unsafe { call(target.as_ref().map_or(std::ptr::null(), |s| s.as_ptr())) == 1 }
    }
    #[cfg(not(target_os = "ios"))]
    {
        false
    }
}

impl MobileApp {
    pub(super) fn private_firefox(&mut self, target: Option<&str>, cx: &mut Context<Self>) {
        if !matches!(
            (&self.screen, target),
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
            #[cfg(any(target_os = "ios", test))]
            if let Some(target) = target
                && handback::handle(self, target, cx)
            {
                cx.notify();
                return;
            }
            // Step links must never reach the v1 launcher, even after expiry.
            if target.is_some_and(|s| step(s).is_some()) {
                self.toast("No private tab is open for this chat.");
                cx.notify();
                return;
            }
            if !present(target) {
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
        for (id, link, review) in [
            (1, "jcode-private://pair/shop.example", false),
            (2, "jcode-private://review/shop.example?fill=1", false),
            (3, "jcode-private://item/v1/target/12345678/1?pay", false),
            (4, "jcode-private://item/v1/homedepot/329867052/1", true),
            (5, "jcode-private://review/shop.example", true),
            (6, "jcode-private://step/resume", true),
            (7, "jcode-private://step/up", true),
            (8, "jcode-private://step/down", true),
            (9, "jcode-private://step/down?click=1", false),
            (10, "jcode-private://step/fill", false),
        ] {
            let (view, cx) = navigation_coverage::mount(cx);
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
                .debug_bounds(
                    [
                        "entry-1", "entry-2", "entry-3", "entry-4", "entry-5", "entry-6",
                        "entry-7", "entry-8", "entry-9", "entry-10",
                    ][id as usize - 1],
                )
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
    fn product_review_is_not_an_arbitrary_url_or_action() {
        for path in [
            "item/v1/homedepot/329867052/1",
            "item/v1/walmart/12345/3",
            "item/v1/amazon/B0A1B2C3D4/2",
            "item/v1/target/12345678/9",
            "item/v1/sandbox/flat-stone-34-white/1",
        ] {
            assert_eq!(
                review_target(&format!("jcode-private://{path}")),
                Some(path)
            );
            assert!(review_target(&format!("jcode-private://review/{path}")).is_none());
        }
        for bad in [
            "item/v1/homedepot/329867052/1#x",
            "item/v1/homedepot/329867052/1?token",
            "item/v1/amazon/0123456789/0",
            "item/v1/amazon/AAAAA%2fBB/2",
            "item/v1/walmart/0000000/1",
            "item/v1/walmart/12345/01",
            "item/v1/walmart/12345/10",
            "item/v1/target/12345678/1/",
            "item/v1/target/12345678/１",
            "item/v1/sandbox/flat-stone-34-white/2",
            "item/v1/example.com/12345/1",
            "item/v2/target/12345678/1",
            "review/item/v1/target/12345678/1",
        ] {
            assert!(
                review_target(&format!("jcode-private://{bad}")).is_none(),
                "{bad}"
            );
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
