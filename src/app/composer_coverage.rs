//! Composer and transcript controls exercised through the offline phone UI.
//! Assertions distinguish optimistic local intent from server acknowledgement.
use super::navigation_coverage::{draw, mount, swipe_chat, tap};
use super::*;
use gpui::TestAppContext;

fn entry(id: u64, text: &str) -> TranscriptEntry {
    TranscriptEntry {
        id,
        role: Role::Assistant,
        text: text.into(),
        reasoning: String::new(),
        tool_calls: vec![],
        is_streaming: false,
        is_queued: false,
    }
}

#[gpui::test]
fn edge_swipe_new_session_is_inert_without_account_and_parks_existing_draft(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.account = None;
        app.composer
            .update(cx, |input, cx| input.set_text("Keep header draft 👩🏽‍💻", cx));
        cx.notify();
    });
    swipe_chat(cx, 370., 90.);
    view.read_with(cx, |app, cx| {
        assert_eq!(app.tab_order.len(), 1);
        assert_eq!(app.composer.read(cx).text(), "Keep header draft 👩🏽‍💻");
    });
    view.update(cx, |app, cx| {
        app.account = Some(super::account_coverage::account());
        cx.notify();
    });
    swipe_chat(cx, 370., 90.);
    view.read_with(cx, |app, cx| {
        assert_eq!(app.tab_order.len(), 2);
        assert_eq!(app.active_tab, 1);
        assert!(app.composer.read(cx).text().is_empty());
        assert!(app.connection.is_none());
    });
    tap(cx, "tab-0");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "Keep header draft 👩🏽‍💻");
    });
}

#[gpui::test]
fn composer_action_icons_are_centered_equal_and_keep_full_touch_targets(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    for width in [320., 390., 430.] {
        cx.simulate_resize(gpui::size(px(width), px(844.)));
        for draft in ["", "A draft", "A longer draft\nwith multiple lines\nand a final line"] {
            view.update(cx, |app, cx| {
                app.session.phase = ConnectionPhase::Connected;
                app.session.session_id = Some("offline-icon-fixture".into());
                app.composer.update(cx, |input, cx| input.set_text(draft, cx));
                cx.notify();
            });
            draw(cx);
            let attach = cx.debug_bounds("attach-photo").unwrap();
            let send = cx.debug_bounds("send").unwrap();
            assert_eq!(attach.size, gpui::size(px(44.), px(44.)));
            assert_eq!(send.size, attach.size);
            assert_eq!(attach.center().y, send.center().y);
            for (control, circle, icon) in [
                (attach, "attach-photo-circle", "attach-photo-icon"),
                (send, "send-circle", "send-icon"),
            ] {
                let circle = cx.debug_bounds(circle).unwrap();
                let icon = cx.debug_bounds(icon).unwrap();
                assert_eq!(circle.size, gpui::size(px(36.), px(36.)));
                assert_eq!(icon.size, gpui::size(px(20.), px(20.)));
                assert_eq!(circle.center(), control.center());
                assert_eq!(icon.center(), control.center());
            }
            let input = cx.debug_bounds("composer-input").unwrap();
            assert!(input.left() >= attach.right(), "input overlaps plus target");
            assert!(input.right() <= send.left(), "input overlaps send target");
        }
    }
}

#[gpui::test]
fn composer_send_disabled_for_disconnected_missing_session_and_blank_input(
    cx: &mut TestAppContext,
) {
    let (view, cx) = mount(cx);
    for (phase, session_id, draft) in [
        (
            ConnectionPhase::Disconnected,
            Some("fixture"),
            "Keep disconnected draft",
        ),
        (
            ConnectionPhase::Connected,
            None,
            "Keep missing-session draft",
        ),
        (ConnectionPhase::Connected, Some("fixture"), "   "),
    ] {
        view.update(cx, |app, cx| {
            app.session.phase = phase;
            app.session.session_id = session_id.map(str::to_owned);
            app.composer
                .update(cx, |input, cx| input.set_text(draft, cx));
            cx.notify();
        });
        let (_, feedback) = haptics::capture(|| tap(cx, "send"));
        assert!(
            feedback.is_empty(),
            "disabled send must not acknowledge an action"
        );
        view.read_with(cx, |app, cx| {
            assert_eq!(app.composer.read(cx).text(), draft);
            assert!(app.session.transcript.is_empty());
            assert!(!app.session.is_processing);
            assert!(app.session.pending_interrupts.is_empty());
            assert!(app.connection.is_none());
        });
    }
}

#[gpui::test]
fn composer_send_records_local_message_then_queues_processing_followup(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("offline-send-fixture".into());
        app.session.error_banner = Some("Old error".into());
        app.composer.update(cx, |input, cx| {
            input.set_text("  First local message  ", cx)
        });
        cx.notify();
    });
    let (_, feedback) = haptics::capture(|| tap(cx, "send"));
    assert_eq!(feedback, [Haptic::Light]);
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "");
        assert_eq!(app.session.transcript.len(), 1);
        let sent = &app.session.transcript[0];
        assert_eq!(sent.role, Role::User);
        assert_eq!(sent.text, "First local message");
        assert!(!sent.is_queued);
        assert!(app.session.is_processing && app.follow);
        assert!(app.session.error_banner.is_none());
        assert!(app.session.pending_interrupts.is_empty());
        assert!(
            app.connection.is_none(),
            "local intent must not create transport"
        );
    });
    view.update(cx, |app, cx| {
        app.composer.update(cx, |input, cx| {
            input.set_text("  Next local instruction  ", cx)
        });
        cx.notify();
    });
    draw(cx);
    assert!(
        cx.debug_bounds("stop").is_none(),
        "a processing draft offers send, not stop"
    );
    tap(cx, "send");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "");
        assert_eq!(app.session.transcript.len(), 2);
        assert_eq!(app.session.transcript[1].text, "Next local instruction");
        assert!(app.session.transcript[1].is_queued);
        assert_eq!(app.session.pending_interrupts, ["Next local instruction"]);
        assert!(
            app.session.is_processing,
            "queueing is not a completion acknowledgement"
        );
        assert!(app.connection.is_none());
    });
    draw(cx);
    assert!(cx.debug_bounds("cloud-queued-1").is_none());
    assert!(cx.debug_bounds("cloud-queued-2").is_some());
    assert!(cx.debug_bounds("prompt-badge-1").is_some());
    assert!(cx.debug_bounds("queue-number-1").is_some());
    assert!(cx.debug_bounds("prompt-badge-2").is_none());
    assert!(
        cx.debug_bounds("stop").is_some(),
        "clearing a processing draft reveals stop"
    );
}

#[gpui::test]
fn gutter_numbers_preserve_full_prompt_width_and_queue_positions(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let check_card = |cx: &mut gpui::VisualTestContext, row, name, content| {
        let row = cx.debug_bounds(row).unwrap();
        let number = cx.debug_bounds(name).unwrap();
        let body = cx.debug_bounds(content).unwrap();
        assert!(
            number.size.width > px(0.)
                && number.size.height > px(0.)
                && number.right() < body.left()
                && body.size.width > px(0.)
                && (body.top()..body.bottom()).contains(&number.center().y),
            "{name} must sit beside {content} with a gap: {number:?}, {body:?}"
        );
        cx.update(|window, _| {
            let scale = window.scale_factor();
            let (row, number, body) = (row.scale(scale), number.scale(scale), body.scale(scale));
            let zero = px(0.).scale(scale);
            // The number has its own rounded background, never a rectangle
            // that stretches into the message. The message may be a path.
            let painted = window.painted_quads().iter().any(|q| {
                let r = q.corner_radii;
                !q.background.is_transparent()
                    && [r.top_left, r.top_right, r.bottom_left, r.bottom_right]
                        .into_iter()
                        .all(|radius| radius > zero)
                    && q.bounds.top() >= row.top()
                    && q.bounds.bottom() <= row.bottom()
                    && q.bounds.left() >= zero
                    && q.bounds.right() <= window.viewport_size().width.scale(scale)
                    && q.bounds == number
                    && !q.bounds.intersects(&body)
            });
            assert!(
                painted,
                "{name} needs its own rounded background beside {content}: {number:?}, {body:?} in {row:?}"
            );
        });
        (number, body)
    };
    cx.simulate_resize(gpui::size(px(320.), px(660.)));
    view.update(cx, |app, cx| {
        app.device = Some((320., 660.));
        app.session.phase = ConnectionPhase::Connected;
        app.session.hidden_user_prompts = None;
        app.session.apply_intent(LocalIntent::UserSentMessage("A compact prompt with enough words to wrap near the edge. ".repeat(3)));
        cx.notify();
    });
    draw(cx);
    let original = cx.debug_bounds("entry-1").unwrap();
    assert!(cx.debug_bounds("prompt-badge-1").is_none());
    for (hidden, name, content) in [
        (0, "prompt-badge-1", "prompt-body-1"),
        (98, "prompt-badge-99", "prompt-body-99"),
        (99, "prompt-badge-100", "prompt-body-100"),
        (999, "prompt-badge-1000", "prompt-body-1000"),
    ] {
        view.update(cx, |app, cx| {
            app.session.hidden_user_prompts = Some(hidden);
            cx.notify();
        });
        draw(cx);
        let (badge, body) = check_card(cx, "entry-1", name, content);
        assert_eq!(badge.size.height, px(20.));
        assert_eq!(badge.size.width, px(((hidden + 1).to_string().len() as f32 * 7. + 8.).max(20.)));
        assert_eq!(body.left() - badge.right(), px(6. + 8.));
        assert!(
            body.size.width >= original.size.width * 0.85,
            "{name} crowds out the text"
        );
        assert!(body.right() <= px(314.));
    }
    view.update(cx, |app, cx| {
        app.session.apply_intent(LocalIntent::UserQueuedInterrupt("first".into()));
        app.session.apply_intent(LocalIntent::UserQueuedInterrupt("second".into()));
        cx.notify();
    });
    draw(cx);
    let (first, _) = check_card(cx, "entry-2", "queue-number-1", "queue-body-1");
    let (second, queued_body) = check_card(cx, "entry-3", "queue-number-2", "queue-body-2");
    assert!(first.top() < second.top());
    assert!(cx.debug_bounds("prompt-badge-1001").is_none());
    view.update(cx, |app, cx| {
        app.session.apply(ConnectionOutput::Event(serde_json::from_value(serde_json::json!({
            "ev":"soft_interrupt_injected","session_id":"s","client_ids":[],"point":"remote"
        })).unwrap()));
        cx.notify();
    });
    draw(cx);
    let (_, reindexed) = check_card(cx, "entry-3", "queue-number-1", "queue-body-1");
    assert_eq!(reindexed.size, queued_body.size);
    assert!(cx.debug_bounds("queue-number-2").is_none());
    check_card(cx, "entry-2", "prompt-badge-1001", "prompt-body-1001");
}

#[gpui::test]
fn queued_text_uses_the_delivered_bubble_without_a_status_row(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    for (width, scale, text) in [
        (390., 1., "Yes"),
        (320., 1.6, "Keep both lines here"),
        (390., 1., "First line\nSecond line"),
    ] {
        let _settings = crate::system::settings_fixture(scale, false, false);
        cx.simulate_resize(gpui::size(px(width), px(740.)));
        view.update(cx, |app, cx| {
            app.device = Some((width, 740.));
            app.session = SessionState::default();
            app.session.phase = ConnectionPhase::Connected;
            app.session.hidden_user_prompts = Some(0);
            app.session.apply_intent(LocalIntent::UserSentMessage(text.into()));
            app.session.apply_intent(LocalIntent::UserQueuedInterrupt(text.into()));
            cx.notify();
        });
        draw(cx);
        let bounds = |cx: &mut gpui::VisualTestContext, name| cx.debug_bounds(name).unwrap();
        let prompt = bounds(cx, "prompt-body-1");
        let pending = bounds(cx, "queue-body-1");
        assert_eq!(pending.size, prompt.size, "queue changed the shape of {text:?}");
        // Q1 is two points wider than the circular single digit, as on Desktop.
        assert_eq!(pending.left(), prompt.left() + px(2.));
        assert_eq!(bounds(cx, "entry-2").size.height, bounds(cx, "entry-1").size.height);
        assert_eq!(bounds(cx, "queue-number-1").size, gpui::size(px(22.), px(20.)));
        assert_eq!(bounds(cx, "prompt-badge-1").size, gpui::size(px(20.), px(20.)));
        if text == "Yes" {
            assert_eq!(pending.size.height, px(21.));
            assert_eq!(bounds(cx, "entry-2").size.height, px(29.));
            assert!(pending.size.width < px(50.));
        }
    }
}

#[gpui::test]
fn composer_stop_requires_ready_session_and_does_not_fake_cancel_ack(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    for (phase, session_id, ready) in [
        (ConnectionPhase::Disconnected, Some("fixture"), false),
        (ConnectionPhase::Connected, None, false),
        (ConnectionPhase::Connected, Some("fixture"), true),
    ] {
        view.update(cx, |app, cx| {
            app.session.phase = phase;
            app.session.session_id = session_id.map(str::to_owned);
            app.session.is_processing = true;
            app.session.pending_interrupts = vec!["Queued fixture".into()];
            app.composer.update(cx, |input, cx| input.set_text("", cx));
            cx.notify();
        });
        let (_, feedback) = haptics::capture(|| tap(cx, "stop"));
        if ready {
            assert_eq!(feedback, [Haptic::Medium]);
        } else {
            assert!(feedback.is_empty());
        }
        view.read_with(cx, |app, _| {
            assert!(
                app.session.is_processing,
                "stop is only a request until the server acknowledges it"
            );
            assert_eq!(app.session.pending_interrupts, ["Queued fixture"]);
            assert!(app.connection.is_none());
        });
    }
    view.update(cx, |app, cx| {
        app.session.is_processing = false;
        cx.notify();
    });
    draw(cx);
    assert!(
        cx.debug_bounds("stop").is_none(),
        "idle sessions do not expose stop"
    );
    assert!(cx.debug_bounds("send").is_some());
}

#[gpui::test]
fn transcript_tool_badge_is_right_aligned_and_taps_do_not_expand(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let mut message = entry(10, "Fixture tool result");
        message.tool_calls.push(jcode_mobile_core::ToolCall {
            id: "composer-fixture".into(),
            name: "Read".into(),
            preview_intent: None,
            input: serde_json::json!({"path":"very long Unicode 界 path".repeat(50)}).to_string(),
            output: "First output line\nSecond output line\nThird output line".into(),
            status: ToolStatus::Succeeded,
        });
        app.session.transcript.push(message);
        cx.notify();
    });
    for (width, scale) in [(390., 1.), (320., 1.6), (320., 3.1)] {
        let _settings = crate::system::settings_fixture(scale, false, false);
        cx.simulate_resize(gpui::size(px(width), px(844.)));
        view.update(cx, |app, cx| {
            app.device = Some((width, 844.));
            cx.notify();
        });
        draw(cx);
        let row = cx.debug_bounds("tool-composer-fixture").unwrap();
        let tokens = cx.debug_bounds("tool-tokens-composer-fixture").unwrap();
        assert_eq!(tokens.right(), row.right());
        assert!(tokens.left() > row.left() && tokens.size.width > px(0.));
        assert!(row.size.height <= transcript_layout::tool_header_height() + px(1.));
        for id in ["tool-composer-fixture", "tool-tokens-composer-fixture"] {
            tap(cx, id);
            draw(cx);
            assert_eq!(cx.debug_bounds("tool-composer-fixture"), Some(row));
            view.read_with(cx, |app, _| assert!(app.follow && app.expanded_notices.is_empty()));
        }
    }
}

#[gpui::test]
fn transcript_jump_control_restores_follow_without_discarding_draft(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.session.transcript.push(entry(
            20,
            &"Long fixture transcript paragraph.\n\n".repeat(100),
        ));
        app.follow = false;
        app.composer
            .update(cx, |input, cx| input.set_text("Keep while jumping", cx));
        cx.notify();
    });
    draw(cx);
    view.update(cx, |app, cx| {
        assert!(app.transcript_scroll.max_offset().y > px(100.));
        app.transcript_scroll
            .set_offset(gpui::point(px(0.), px(0.)));
        app.follow = false;
        cx.notify();
    });
    tap(cx, "jump");
    view.read_with(cx, |app, cx| {
        assert!(
            app.follow,
            "jump requests animated following, not synchronous final position"
        );
        assert_eq!(app.composer.read(cx).text(), "Keep while jumping");
        assert_eq!(app.session.transcript.len(), 1);
    });
}

#[gpui::test]
fn transcript_and_empty_error_banners_dismiss_safely_offline(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    for with_history in [false, true] {
        view.update(cx, |app, cx| {
            app.session.transcript = if with_history {
                vec![entry(30, "Preserved history")]
            } else {
                vec![]
            };
            app.session.error_banner = Some("Synthetic connection failure".into());
            app.session.phase = ConnectionPhase::Failed {
                reason: "Offline fixture".into(),
            };
            app.session.session_id = Some("offline-banner-fixture".into());
            app.composer.update(cx, |input, cx| {
                input.set_text("Keep while reconnecting", cx)
            });
            cx.notify();
        });
        tap(cx, if with_history { "err" } else { "err-empty" });
        view.read_with(cx, |app, cx| {
            assert!(app.session.error_banner.is_none());
            assert_eq!(app.composer.read(cx).text(), "Keep while reconnecting");
            assert_eq!(app.session.transcript.len(), usize::from(with_history));
            assert_eq!(
                app.session.session_id.as_deref(),
                Some("offline-banner-fixture")
            );
            assert!(
                app.connection.is_none(),
                "banner reconnect must respect offline transport boundary"
            );
        });
        draw(cx);
        assert!(
            cx.debug_bounds(if with_history { "err" } else { "err-empty" })
                .is_none()
        );
    }
}

#[gpui::test]
fn provider_block_fits_and_dismisses_without_reconnecting_or_routing(cx: &mut TestAppContext) {
    use jcode_mobile_core::jcode_sdk::{ApiEvent, api::ErrorCode};

    for (width, height, scale, light) in [(390., 844., 1., false), (320., 568., 1.6, true)] {
        let _settings = crate::system::settings_fixture(scale, true, light);
        let (view, cx) = mount(cx);
        cx.simulate_resize(gpui::size(px(width), px(height)));
        for with_history in [false, true] {
            view.update(cx, |app, cx| {
                app.device = Some((width, height));
                app.session.phase = ConnectionPhase::Connected;
                app.session.session_id = Some("provider-block".into());
                app.session.routes = serde_json::from_value(serde_json::json!([
                    {"model":"model","provider":"OpenAI","api_method":"serverless:openai","available":true,"detail":""}
                ])).unwrap();
                app.session.transcript = if with_history { vec![entry(7, "Preserved history")] } else { vec![] };
                app.session.apply(ConnectionOutput::Event(ApiEvent::Error {
                    code: ErrorCode::InvalidRequest,
                    message: "invalid_request (cyber_policy): quota; selected serverless account is not in the uploaded vault".into(),
                }));
                app.composer.update(cx, |input, cx| input.set_text("Keep this draft", cx));
                cx.notify();
            });
            draw(cx);
            let target = if with_history || height == 568. { "err" } else { "err-empty" };
            let card = cx.debug_bounds(target).unwrap();
            let title = cx.debug_bounds("provider-block-title").unwrap();
            let detail = cx.debug_bounds("banner-text").unwrap();
            assert!(card.left() >= px(0.) && card.right() <= px(width));
            assert!(card.size.height >= px(44.) && card.bottom() <= cx.debug_bounds("chat-composer").unwrap().top());
            assert!(title.top() >= card.top() && title.bottom() <= detail.top());
            assert!(detail.left() > card.left() && detail.right() < card.right() && detail.bottom() <= card.bottom());
            assert!(cx.debug_bounds("account-router").is_none());
            cx.update(|window, cx| {
                let tint = with_alpha(Theme::get(cx).metric_colors().1, 0.06);
                assert!(window.painted_quads().iter().any(|quad| {
                    quad.bounds == card.scale(window.scale_factor()) && quad.background.as_solid() == Some(tint)
                }), "warning tint missing for light={light}");
            });
            tap(cx, target);
            draw(cx);
            assert!(cx.debug_bounds("provider-block-title").is_none());
            view.read_with(cx, |app, cx| {
                assert!(app.session.error_banner.is_none() && !app.session.account_usage_wanted);
                assert!(!app.model_picker && app.connection.is_none() && app.auto_send.is_none());
                assert_eq!(app.session.phase, ConnectionPhase::Connected);
                assert_eq!(app.session.transcript.len(), usize::from(with_history));
                assert_eq!(app.composer.read(cx).text(), "Keep this draft");
            });
        }
    }
}

#[gpui::test]
fn missing_cloud_account_opens_routes_without_retrying_or_changing_a_pin(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    for with_history in [false, true] {
        view.update(cx, |app, cx| {
            app.session.phase = ConnectionPhase::Connected;
            app.session.session_id = Some("cloud-route".into());
            app.session.model_name = Some("fixture-model".into());
            app.session.provider_name = Some("OpenAI".into());
            app.session.routes = serde_json::from_value(serde_json::json!([
                {"model":"fixture-model","provider":"OpenAI","api_method":"openai-oauth@work","available":false,"detail":"Missing account"},
                {"model":"fixture-model","provider":"OpenAI","api_method":"serverless:openai","available":true,"detail":""}
            ])).unwrap();
            app.session.transcript = if with_history { vec![entry(7, "Keep history")] } else { vec![] };
            app.session.error_banner = Some("409: selected serverless account is not in the uploaded vault".into());
            app.composer.update(cx, |input, cx| input.set_text("Keep my draft", cx));
            app.attach.pending = vec![jcode_mobile_core::SessionImage::new("image/jpeg", vec![9])];
            cx.notify();
        });
        tap(cx, if with_history { "err" } else { "err-empty" });
        view.update(cx, |app, cx| {
            assert!(app.model_picker && app.session.error_banner.is_none());
            assert_eq!(app.session.phase, ConnectionPhase::Connected);
            assert_eq!(app.session.routes[0].api_method, "openai-oauth@work");
            app.feel.g.sheet_y = 0.;
            cx.notify();
        });
        tap(cx, "model-row-route-0");
        view.read_with(cx, |app, _| assert!(app.model_picker));
        tap(cx, "model-row-route-1");
        view.read_with(cx, |app, cx| {
            assert!(!app.model_picker);
            assert_eq!(app.session.session_id.as_deref(), Some("cloud-route"));
            assert_eq!(app.session.transcript.len(), usize::from(with_history));
            assert_eq!(app.composer.read(cx).text(), "Keep my draft");
            assert_eq!(app.attach.pending.len(), 1);
            assert!(app.auto_send.is_none());
        });
    }
}

#[gpui::test]
fn long_error_banner_wraps_inside_its_flex_slot_without_interaction(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    let message = "Your message was saved, but the desktop is offline. Reconnect the desktop to continue this conversation without losing your draft or sending it twice.";
    for with_history in [false, true] {
        for width in [390., 320.] {
            cx.simulate_resize(gpui::size(px(width), px(844.)));
            for _ in 0..3 {
                // Polls rebuild the same warning without any click or resize to
                // repair a stale text layout after its first appearance.
                view.update(cx, |app, cx| {
                    app.session.transcript = if with_history {
                        vec![entry(31, "Preserved history")]
                    } else {
                        vec![]
                    };
                    app.session.error_banner = Some(message.into());
                    cx.notify();
                });
                draw(cx);
                let card = cx
                    .debug_bounds(if with_history { "err" } else { "err-empty" })
                    .unwrap();
                let text = cx.debug_bounds("banner-text").unwrap();
                assert!(text.size.width < card.size.width - px(20.));
                assert!(text.size.height > crate::system::fs(12.) * 2.);
                assert!(text.left() > card.left() && text.right() < card.right());
                assert!(text.top() >= card.top() && text.bottom() <= card.bottom());
            }
        }
    }
}

#[gpui::test]
fn metadata_picker_actions_preserve_each_tabs_unsent_draft(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        app.composer
            .update(cx, |input, cx| input.set_text("First tab draft", cx));
        app.new_tab(cx);
        app.session.working_dir = Some("/second-repo".into());
        app.session.phase = ConnectionPhase::Connected;
        app.session.session_id = Some("second-vm".into());
        app.session.auth_method = Some("api_key".into());
        app.session.model_name = Some("fixture-model".into());
        app.session.available_models = vec!["fixture-model".into()];
        app.composer
            .update(cx, |input, cx| input.set_text("Second tab draft", cx));
        cx.notify();
    });
    for selector in ["pill-model", "pill-account"] {
        tap(cx, selector);
        draw(cx);
        view.update(cx, |app, cx| {
            assert!(
                app.model_picker,
                "metadata control {selector} must open the picker"
            );
            app.feel.g.sheet_y = 0.;
            app.feel.g.edge_x = 0.;
            cx.notify();
        });
        draw(cx);
        let row = cx.debug_bounds("model-row-bare-0").unwrap();
        let clip = cx.debug_bounds("model-picker-list").unwrap();
        assert!(
            clip.contains(&row.center()),
            "model row must be inside the real scroll viewport"
        );
        // At large text sizes this point also overlaps the underlying account
        // pill. The sheet must occlude it, not close and immediately reopen.
        if crate::system::fs(14.) >= px(22.) {
            assert!(
                cx.debug_bounds("pill-account").unwrap().contains(&row.center()),
                "large-text fixture must exercise the underlying account overlap"
            );
        }
        tap(cx, "model-row-bare-0");
        view.read_with(cx, |app, cx| {
            assert!(!app.model_picker);
            assert_eq!(app.composer.read(cx).text(), "Second tab draft");
            assert!(app.session.transcript.is_empty());
        });
    }
    tap(cx, "location");
    tap(cx, "dir-dismiss");
    tap(cx, "tab-0");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "First tab draft")
    });
    tap(cx, "location");
    tap(cx, "dir-dismiss");
    tap(cx, "tab-1");
    view.read_with(cx, |app, cx| {
        assert_eq!(app.composer.read(cx).text(), "Second tab draft");
        assert_eq!(app.session.working_dir.as_deref(), Some("/second-repo"));
        assert!(app.session.transcript.is_empty());
        assert!(app.connection.is_none());
    });
}
