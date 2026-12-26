//! Drawn GPUI raw-touch campaigns. These do not claim native UIKit coverage.

#[gpui::test]
fn simulator_keyboard_long_draft_keeps_editor_and_send_visible(cx: &mut TestAppContext) {
    let _scale = scale_fixture(1.6);
    let (view, cx) = mount(cx);
    let draft = "long editable draft with many wrapped words ".repeat(40);
    for (width, height) in [(390., 844.), (320., 568.), (568., 320.)] {
      for connected in [true, false] {
        resize(&view, cx, width, height);
        view.update(cx, |app, cx| {
            app.session.phase = if connected { ConnectionPhase::Connected } else { ConnectionPhase::Disconnected };
            app.session.session_id = Some("long-draft-fixture".into());
            app.composer.update(cx, |input, cx| input.set_text(draft.clone(), cx));
            cx.notify();
        });
        let composer = view.read_with(cx, |app, _| app.composer.clone());
        cx.update(|window, cx| window.focus(&composer.focus_handle(cx), cx));
        settle(&view, cx);
        let keyboard = cx.debug_bounds("sim-keyboard").expect("keyboard shown");
        let input = cx.debug_bounds("composer-input").expect("editor drawn");
        let send = cx.debug_bounds("send").expect("send drawn");
        assert!(input.top() >= px(68.) && input.bottom() <= keyboard.top(),
            "long draft editor occluded at {width}x{height}: {input:?}, {keyboard:?}");
        assert!(send.top() >= px(68.) && send.bottom() <= keyboard.top(),
            "long draft send occluded at {width}x{height}: {send:?}, {keyboard:?}");
        composer.read_with(cx, |input, _| assert_eq!(input.text(), draft));
      }
    }
}

#[gpui::test]
fn simulator_keyboard_local_long_draft_keeps_routing_label_visible(cx: &mut TestAppContext) {
    let _scale = scale_fixture(1.6);
    let (view, cx) = mount(cx);
    resize(&view, cx, 320., 568.);
    view.update(cx, |app, cx| {
        let local = serde_json::from_value(serde_json::json!({"session_id":"local-footer-fixture","source":"local","live":true,"busy":false,"cwd":"/work/long-repo-name"})).unwrap();
        app.open_local_chat(local, None, cx);
        app.composer.update(cx, |input, cx| input.set_text("long local draft with wrapped words ".repeat(40), cx));
        cx.notify();
    });
    let composer = view.read_with(cx, |app, _| app.composer.clone());
    cx.update(|window, cx| window.focus(&composer.focus_handle(cx), cx));
    settle(&view, cx);
    let keyboard = cx.debug_bounds("sim-keyboard").unwrap();
    let repo = cx.debug_bounds("location").expect("repository while typing");
    assert!(repo.bottom() <= keyboard.top() && repo.size.width >= px(96.));
    assert!(cx.debug_bounds("pill-model").is_none());
    let input = cx.debug_bounds("composer-input").unwrap();
    assert!(input.bottom() <= keyboard.top(), "editor occluded: {input:?}, {keyboard:?}");
    cx.update(|window, cx| window.blur(cx));
    settle(&view, cx);
    assert!(cx.debug_bounds("location").is_some());
    assert!(cx.debug_bounds("pill-model").is_some(), "route details did not return");
}

#[gpui::test]
fn simulator_keyboard_settings_narrow_reset_preserves_draft(cx: &mut TestAppContext) {
    let _scale = scale_fixture(2.);
    let (view, cx) = mount(cx);
    resize(&view, cx, 320., 568.);
    let expected = Prefs {
        follow_ring: true,
        wearables: true,
        disable_bluetooth_mic: false,
        ..Prefs::default()
    };
    let active = view.update(cx, |app, cx| {
        app.composer
            .update(cx, |input, cx| input.set_text("keep draft", cx));
        app.screen = Screen::Settings;
        app.prefs = Prefs {
            default_dir: Some(format!("/srv/{}", "long-folder".repeat(10))),
            default_dir_execution: true,
            mobile_tab_only: true,
            ..expected.clone()
        };
        cx.notify();
        app.active_tab
    });
    settle(&view, cx);
    assert!(cx.debug_bounds("settings-use-defaults").is_none());
    for selector in ["settings-account", "settings-use-defaults"] {
        for _ in 0..24 {
            let b = cx.debug_bounds(selector).unwrap();
            let bottom = px(540.);
            if b.top() > px(80.) && b.bottom() <= bottom {
                break;
            }
            cx.simulate_event(gpui::ScrollWheelEvent {
                position: gpui::point(px(150.), px(120.)),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-60.))),
                touch_phase: TouchPhase::Moved,
                modifiers: gpui::Modifiers::default(),
            });
            draw(cx);
        }
        tap(cx, selector);
        settle(&view, cx);
        assert!(cx.debug_bounds("sim-keyboard").is_none());
        assert!(cx.debug_bounds("default-dir-input").is_none());
        assert!(cx.debug_bounds("opening-tab").is_none());
    }
    assert!(cx.debug_bounds("settings-use-defaults").is_none());
    view.read_with(cx, |app, cx| {
        assert_eq!(app.prefs, expected);
        assert_eq!(app.active_tab, active);
        assert_eq!(app.session.working_dir.as_deref(), Some("/repo"));
        assert_eq!(app.composer.read(cx).text(), "keep draft");
    });
    tap(cx, "back");
}
use super::navigation_coverage::{draw, mount};
use super::*;
use gpui::{PlatformInput, TestAppContext, TouchEvent, TouchId, TouchPhase, VisualTestContext};

fn scale_fixture(scale: f32) -> crate::system::SettingsFixture {
    crate::system::settings_fixture(scale, false, false)
}

fn settle(view: &Entity<MobileApp>, cx: &mut VisualTestContext) {
    draw(cx);
    view.update(cx, |app, cx| {
        app.inset_anim = None;
        app.feel.g.edge_x = 0.;
        cx.notify();
    });
    draw(cx);
}
fn resize(view: &Entity<MobileApp>, cx: &mut VisualTestContext, w: f32, h: f32) {
    view.update(cx, |app, cx| {
        app.device = Some((w, h));
        cx.notify();
    });
    cx.simulate_resize(gpui::size(px(w), px(h)));
    settle(view, cx);
}
fn tap(cx: &mut VisualTestContext, selector: &'static str) {
    draw(cx);
    let b = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    let viewport = cx.update(|window, _| window.viewport_size());
    assert!(
        b.left() >= px(0.)
            && b.right() <= viewport.width
            && b.top() >= px(0.)
            && b.bottom() <= viewport.height,
        "{selector} outside viewport: {b:?} {viewport:?}"
    );
    for phase in [TouchPhase::Started, TouchPhase::Ended] {
        cx.update(|window, cx| {
            window.dispatch_event(
                PlatformInput::Touch(TouchEvent {
                    id: TouchId(923),
                    phase,
                    position: b.center(),
                    predicted_position: None,
                    force: Some(0.5),
                }),
                cx,
            );
            window.draw(cx).clear(cx);
        });
    }
}

#[gpui::test]
fn simulator_keyboard_directory_narrow_go_is_above_keys(cx: &mut TestAppContext) {
    let _scale = scale_fixture(1.6);
    let (view, cx) = mount(cx);
    resize(&view, cx, 320., 568.);
    tap(cx, "location");
    tap(cx, "dir-input");
    settle(&view, cx);
    let go = cx.debug_bounds("dir-go").unwrap();
    let kb = cx.debug_bounds("sim-keyboard").expect("keyboard open");
    assert!(
        go.bottom() <= kb.top(),
        "directory Go hidden behind keyboard: {go:?} {kb:?}"
    );
    cx.simulate_input("/other");
    tap(cx, "dir-go");
    view.read_with(cx, |app, _| assert!(!app.dir_picker));
}

#[gpui::test]
fn simulator_keyboard_landscape_directory_go_remains_reachable(cx: &mut TestAppContext) {
    let _scale = scale_fixture(2.);
    let (view, cx) = mount(cx);
    resize(&view, cx, 568., 320.);
    tap(cx, "location");
    tap(cx, "dir-input");
    settle(&view, cx);
    let go = cx.debug_bounds("dir-go").unwrap();
    let kb = cx.debug_bounds("sim-keyboard").expect("keyboard open");
    assert!(
        go.top() >= px(20.) && go.bottom() <= kb.top(),
        "landscape Go occluded: {go:?}, {kb:?}"
    );
    for (index, selector) in [
        "sim-key-0",
        "sim-key-1",
        "sim-key-2",
        "sim-key-3",
        "sim-key-4",
        "sim-key-5",
        "sim-key-6",
        "sim-key-7",
        "sim-key-8",
        "sim-key-9",
        "sim-key-10",
        "sim-key-11",
        "sim-key-12",
        "sim-key-13",
        "sim-key-14",
        "sim-key-15",
        "sim-key-16",
        "sim-key-17",
        "sim-key-18",
        "sim-key-19",
        "sim-key-20",
        "sim-key-21",
        "sim-key-22",
        "sim-key-23",
        "sim-key-24",
        "sim-key-25",
        "sim-key-26",
        "sim-key-27",
        "sim-key-28",
        "sim-key-29",
        "sim-key-30",
    ]
    .into_iter()
    .enumerate()
    {
        let key = cx.debug_bounds(selector).unwrap();
        assert!(
            key.top() >= kb.top() && key.bottom() <= kb.bottom() && key.bottom() <= px(320.),
            "landscape key {index} out of keyboard: {key:?}"
        );
    }
    let before = view.read_with(cx, |app, cx| app.dir_input.read(cx).text().to_owned());
    tap(cx, "sim-key-0");
    view.read_with(cx, |app, cx| {
        let after = app.dir_input.read(cx).text();
        assert!(after.contains('q'));
        assert_eq!(after.len(), before.len() + 1);
    });
    tap(cx, "sim-key-30");
    settle(&view, cx);
    view.read_with(cx, |app, _| assert!(!app.dir_picker));
}

#[gpui::test]
fn simulator_keyboard_narrow_model_selection_with_composer_focused(cx: &mut TestAppContext) {
    let _scale = scale_fixture(1.6);
    let (view, cx) = mount(cx);
    resize(&view, cx, 320., 568.);
    view.update(cx, |app, cx| {
        app.session.available_models = vec!["fixture-one".into(), "fixture-two".into()];
        cx.notify();
    });
    tap(cx, "composer-input");
    settle(&view, cx);
    assert!(cx.debug_bounds("pill-model").is_none(), "model pill shows under the input with the keyboard up");
    cx.update(|window, cx| window.blur(cx));
    settle(&view, cx);
    tap(cx, "pill-model");
    view.update(cx, |app, cx| {
        assert!(app.model_picker);
        app.feel.g.sheet_y = 0.;
        app.feel.g.edge_x = 0.;
        cx.notify();
    });
    settle(&view, cx);
    tap(cx, "model-row-bare-1");
    view.read_with(cx, |app, _| assert!(!app.model_picker));
}

#[gpui::test]
fn simulator_keyboard_narrow_rename_return_preserves_draft(cx: &mut TestAppContext) {
    let _scale = scale_fixture(2.);
    let (view, cx) = mount(cx);
    resize(&view, cx, 320., 568.);
    view.update(cx, |app, cx| {
        app.composer
            .update(cx, |input, cx| input.set_text("草稿👩🏽‍💻", cx));
        app.feel_rename_tab(app.active_tab, cx);
    });
    settle(&view, cx);
    cx.simulate_input("renamed");
    tap(cx, "sim-key-30");
    cx.run_until_parked();
    settle(&view, cx);
    view.read_with(cx, |app, cx| {
        assert_eq!(app.session.session_title.as_deref(), Some("renamed"));
        assert_eq!(app.composer.read(cx).text(), "草稿👩🏽‍💻");
    });
}
