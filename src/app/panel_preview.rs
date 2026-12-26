//! Faithful, inert neighboring session panels. Message and composer rendering
//! is shared with the active panel, using the parked tab's own draft and tools.
use crate::ink_border::InkBorder;
use super::*;

impl MobileApp {
    pub(super) fn render_panel_preview(&self, id: u64, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let _perf = crate::perf::span("panel.preview_build");
        let parked = self.parked.iter().find(|p| p.id == id)?;
        let session = &parked.session;
        let mut todos = self.todos_for(Some(parked), t, window, cx);
        let local = session.computer_draft.is_some() || self.computer_session(id).is_some();
        // The preview has its own history, but must never mark a parked
        // transport connected just to hide a transient opening indicator.
        let loaded = self.has_local_history(id) || !session.transcript.is_empty();
        let block = session.error_banner.as_deref().and_then(ProviderBlock::from_detail);
        let opening = parked.lazy_startup && session.session_id.is_some() && !loaded && !self.phone_offline() && block.is_none();
        let mut status = if let Some(issue) = self.link_notice(id, session)
            && issue.kind != connection_feedback::Kind::Connecting
            && (!parked.lazy_startup || self.phone_offline())
        {
            Some(label(issue.title(), issue.color(t), 12.).text_center())
        } else {
            self.connection_status_text_for(id, session)
                .filter(|_| !(parked.lazy_startup && loaded))
                .map(|text| orb_row(text, t.text_muted))
        };
        let earlier = self.earlier_preview_label(id);
        let glass = glass::Glass::default();
        let rate_limit = block.is_none() && session.error_banner.as_deref().is_some_and(jcode_mobile_core::account_usage::is_rate_limit);
        let queue = self.pending_prompts(id, t, cx);
        let empty = session.selected_repo.is_none() && queue.is_none() && earlier.is_none()
            && (block.is_none() || self.room_for_home_notice(window))
            && session.transcript.is_empty() && session.notices.is_empty() && !session.is_reasoning && !rate_limit;
        let feedback = if !empty && (!parked.lazy_startup || self.phone_offline()) {
            self.link_notice(id, session).map(connection_feedback::Placement::Docked)
        } else {
            None
        };
        let body = if empty && opening {
            loading_screen("Opening session…", t, self.started, self.open_space(window) != connection_feedback::OpenSpace::Full).into_any_element()
        } else if empty {
            let recent = if local { None } else { self.render_recent_dirs_for(session, t, cx) };
            self.empty_panel(session, recent, t)
                .children(status.take())
                .when_some(session.error_banner.clone(), |d, error| d.child(banner(&error, t.error, t)))
                .into_any_element()
        } else {
            let mut rows = super::transcript_layout::Rows::default();
            #[cfg(test)]
            { rows.uncoalesced = self.disable_transcript_coalescing; }
            // Keep the inert neighbor's scroll geometry identical to the active
            // panel, including the pager's touch target and one column gap.
            let top = px(if earlier.is_some() { 70. } else { 12. });
            if let Some((label, font)) = earlier {
                let prior = self.earlier_prompt_preview(id, t);
                rows.push(
                    div()
                        .w_full()
                        .h(px(44.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(t.text_muted)
                        .text_size(font)
                        .when(prior.is_none(), |d| d.child(label))
                        .children(prior)
                        .into_any_element(),
                );
            }
            let mut geometry = Vec::with_capacity(session.transcript.len());
            for (entry, prompt_n) in transcript_layout::numbered_entries(session) {
                let key = super::transcript_layout::key(
                    id,
                    entry,
                    prompt_n.unwrap_or_default(),
                    &parked.expanded_notices,
                    self.content_width(),
                );
                let key = key
                    .with_window_scale(window.scale_factor())
                    .with_media(session, geometry.len());
                let height = todos.height(entry.id, self.transcript_heights.get(key));
                geometry.push(transcript_layout::Geometry { key, prompt: prompt_n, height, skip: false });
            }
            self.window_rows(&mut geometry, top, window.viewport_size().height, Some(parked));
            for (index, (entry, layout)) in session.transcript.iter().zip(geometry).enumerate() {
                if layout.skip {
                    rows.hide(layout.height.unwrap());
                } else {
                    let row = div().id(("preview-entry", entry.id))
                        .debug_selector({ let id = entry.id; move || format!("preview-entry-{id}") });
                    let row = row.relative().mt(layout.key.top_margin())
                        .child(self.render_entry(entry, &layout, &parked.expanded_notices, None, session, t, cx));
                    rows.push(transcript_layout::measured_row(row.into_any_element(), layout.key, self.transcript_heights.clone()).into_any_element());
                }
                rows.note_prompt(index, session, layout.prompt, layout.height);
                if let Some(report) = todos.take_after(entry.id) { rows.push(report); }
            }
            for notice in &session.notices {
                rows.push(self.render_live_notice(notice, &parked.expanded_notices, t, cx));
            }
            if let Some(activity) = self.panel_activity(session) {
                parked.preview_activity_orb.update(cx, |orb, cx| orb.set_state(orb_state(activity), cx));
                // A held swipe already redraws. Share the clock with the landing
                // frame without arming a timer for an inactive tab or map card.
                let observed = (!self.map.visible()).then(|| Self::observe_activity(id, session, false, window, cx));
                rows.push(self.activity_row(id, session, activity, observed, t).into_any_element());
            }
            if let Some(queue) = queue { rows.push(queue); }
            if let Some(error) = &session.error_banner {
                rows.push(banner(error, t.error, t).into_any_element());
                if rate_limit { rows.push(account_router_card(session, t).into_any_element()); }
            }
            // Use a private scroll handle. Laying out a preview must not clamp or
            // otherwise alter the real parked scroll when keyboard/size changes.
            let scroll = ScrollHandle::new();
            if parked.follow {
                scroll.scroll_to_bottom();
            } else {
                scroll.set_offset(parked.scroll.offset());
            }
            #[cfg(test)]
            tests::observe_preview_scroll(id, scroll.clone());
            let max = parked.scroll.max_offset().y;
            let offset = if parked.follow { max } else { -parked.scroll.offset().y };
            let show_jump = max - offset >= px(56.);
            let (column, prompt) = pinned_prompt::transcript(rows, id, self.prior_prompt(id), &scroll, &glass, t, cx);
            div().relative().flex_1().min_h_0()
                .child(glass.scroll(&scroll, div().id("preview-transcript").debug_selector(|| "preview-transcript".into())
                    .size_full().overflow_y_scroll().track_scroll(&scroll)
                    .child(column)))
                .children(prompt)
                .children(transcript_scrollbar(parked.scroll.bounds().size.height, max, offset, t))
                .when(show_jump, |d| d.child(Self::jump_overlay()
                    .child(Self::jump_pill(self.jump_status_text_for(session), t, &glass))))
                .into_any_element()
        };
        Some(div().id(("panel-preview", id)).debug_selector(move || format!("panel-preview-{id}"))
            .relative().size_full().flex().flex_col()
            .when_some(status.filter(|_| !empty && feedback.is_none()), |d, status| {
                d.child(div().px(px(14.)).py(px(6.)).ink_bottom(t.text_muted).child(status))
            })
            // Match the destination even on a lazy tab whose summary arrived
            // before its first transcript. Never reuse the active tab's board.
            .child(glass.stack(
                div().relative().flex_1().min_h_0().flex().flex_col().when(empty, |d| d.overflow_hidden()).child(body).into_any_element(),
                todos.pinned, t.background,
            ))
            .child(div().id("preview-composer").debug_selector(|| "preview-composer".into())
                .flex_none().child(self.render_composer_for(session, &parked.preview_composer, &parked.attachments, Some(parked.id), feedback, t, window, cx)))
            // Paint an opaque hit-test layer last. The matching visuals are not
            // live controls until navigation commits, and never take IME focus.
            .child(div().absolute().inset_0().occlude()
                .on_scroll_wheel(cx.listener(|this, event, _, cx| {
                    this.panel_wheel(event, cx);
                    cx.stop_propagation();
                })))
            .into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::navigation_coverage::{draw, mount};
    use gpui::{Modifiers, TestAppContext, VisualTestContext, point};

    // Observe the actual private preview handle without changing release code
    // or substituting the parked handle, whose geometry must remain untouched.
    thread_local! {
        static PREVIEW_SCROLL: std::cell::RefCell<Option<ScrollHandle>> = const { std::cell::RefCell::new(None) };
    }

    pub(super) fn observe_preview_scroll(id: u64, scroll: ScrollHandle) {
        if id == 0 {
            PREVIEW_SCROLL.with(|saved| *saved.borrow_mut() = Some(scroll));
        }
    }

    fn preview_scroll() -> ScrollHandle {
        PREVIEW_SCROLL.with(|saved| saved.borrow().clone().expect("preview scroll rendered"))
    }

    const ENTRY_SELECTORS: [(&str, &str); 18] = [
        ("entry-0", "preview-entry-0"), ("entry-1", "preview-entry-1"),
        ("entry-2", "preview-entry-2"), ("entry-3", "preview-entry-3"),
        ("entry-4", "preview-entry-4"), ("entry-5", "preview-entry-5"),
        ("entry-6", "preview-entry-6"), ("entry-7", "preview-entry-7"),
        ("entry-8", "preview-entry-8"), ("entry-9", "preview-entry-9"),
        ("entry-10", "preview-entry-10"), ("entry-11", "preview-entry-11"),
        ("entry-12", "preview-entry-12"), ("entry-13", "preview-entry-13"),
        ("entry-14", "preview-entry-14"), ("entry-15", "preview-entry-15"),
        ("entry-16", "preview-entry-16"), ("entry-17", "preview-entry-17"),
    ];

    const DRAFT: &str = "Neighbor draft
Second line with emoji 👩🏽‍💻
Third line
Fourth line";

    fn history(id: u64) -> TranscriptEntry {
        TranscriptEntry {
            id,
            role: Role::Assistant,
            text: format!("History item {id}
A second line to preserve measured height."),
            reasoning: String::new(),
            tool_calls: vec![],
            is_streaming: false,
            is_queued: false,
        }
    }

    fn prepare_destination(view: &Entity<MobileApp>, cx: &mut VisualTestContext) {
        view.update(cx, |app, cx| {
            app.session.phase = ConnectionPhase::Connected;
            app.session.session_id = Some("preview-fixture".into());
            app.session.session_title = Some("Neighbor session".into());
            app.session.transcript = (0..18).map(history).collect();
            app.session.transcript[3].tool_calls.push(jcode_mobile_core::ToolCall {
                id: "preview-fixture".into(),
                name: "Read".into(),
                input: "{\"path\":\"fixture.rs\"}".into(),
                output: "First output line
Second output line
Third output line".into(),
                status: ToolStatus::Succeeded,
            });
            app.follow = false;
            app.composer.update(cx, |input, cx| input.set_text(DRAFT, cx));
            cx.notify();
        });
        draw(cx);
        view.update(cx, |app, cx| {
            assert!(app.transcript_scroll.max_offset().y > px(180.));
            app.transcript_scroll.set_offset(point(px(0.), px(-180.)));
            cx.notify();
        });
        draw(cx);
    }

    fn park_and_preview(view: &Entity<MobileApp>, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            window.blur(cx);
            view.update(cx, |app, cx| {
                app.park_active(cx);
                let second = app.next_tab;
                app.next_tab += 1;
                app.active_tab = second;
                app.tab_order.push(second);
                app.composer.update(cx, |input, cx| input.set_text("Current draft", cx));
                // A held touch must not time out between test frames on a busy host.
                app.swipe.touch_phase(gpui::TouchPhase::Started);
                assert!(app.swipe.feed(100., 0., std::time::Instant::now()));
                cx.notify();
            });
        });
        draw(cx);
    }

    fn near(actual: gpui::Pixels, expected: gpui::Pixels, what: &str) {
        assert!((f32::from(actual - expected)).abs() < 1., "{what}: {actual:?} != {expected:?}");
    }

    #[gpui::test]
    fn map_follows_new_rows_without_moving_the_parked_scroll_or_draft(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1., true, false);
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.session.session_id = Some("live-window".into());
            app.session.phase = ConnectionPhase::Connected;
            app.session.transcript = vec![history(0)];
            app.follow = true;
            app.composer.update(cx, |i, cx| i.set_text(DRAFT, cx));
            app.new_tab(cx);
            app.show_session_map(cx);
        });
        draw(cx);
        assert!(cx.debug_bounds("preview-entry-0").is_some());
        assert!(cx.debug_bounds("preview-entry-63").is_none());
        view.update(cx, |app, cx| {
            let parked = &mut app.parked[0];
            assert!(parked.follow);
            parked.session.transcript.extend((1..64).map(history));
            cx.notify();
        });
        // Repeat after the first measurement so culling runs on known heights.
        for _ in 0..3 { draw(cx); }
        let last = cx.debug_bounds("preview-entry-63").expect("the live tail must be painted");
        let composer = cx.debug_bounds("preview-chat-composer").unwrap();
        assert!(last.bottom() <= composer.top() && last.bottom() > composer.top() - px(48.));
        assert!(preview_scroll().max_offset().y > px(1000.));
        assert_eq!(-preview_scroll().offset().y, preview_scroll().max_offset().y);
        view.read_with(cx, |app, cx| {
            assert_eq!(app.active_tab, 1);
            assert_eq!(app.parked[0].scroll.offset().y, px(0.));
            assert_eq!(app.parked[0].preview_composer.read(cx).text(), DRAFT);
        });
        super::super::navigation_coverage::tap(cx, "map-card-0");
        draw(cx);
        assert_eq!(cx.debug_bounds("entry-63"), Some(last));
        assert_eq!(cx.debug_bounds("chat-composer"), Some(composer));
        view.read_with(cx, |app, cx| assert_eq!(app.composer.read(cx).text(), DRAFT));
    }

    #[gpui::test]
    fn unpinned_transcript_fades_only_at_scrolled_edges(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        prepare_destination(&view, cx);
        let handle = view.read_with(cx, |app, _| app.transcript_scroll.clone());
        let viewport = handle.bounds();
        let edges = |cx: &mut VisualTestContext| cx.update(|window, _| {
            let scale = window.scale_factor();
            let mut strip = viewport;
            strip.size.height = px(32.);
            let quads = window.painted_quads();
            let top = quads.iter().any(|q| q.bounds == strip.scale(scale));
            strip.origin.y = viewport.bottom() - strip.size.height;
            let bottom = quads.iter().any(|q| q.bounds == strip.scale(scale));
            (top, bottom)
        });
        assert_eq!(edges(cx), (true, true));
        view.update(cx, |_, cx| {
            handle.set_offset(point(px(0.), px(0.)));
            cx.notify();
        });
        draw(cx);
        assert_eq!(edges(cx), (false, true));
        view.update(cx, |_, cx| {
            handle.scroll_to_bottom();
            cx.notify();
        });
        draw(cx);
        assert_eq!(edges(cx), (true, false));
    }

    #[gpui::test]
    fn board_underpaint_keeps_native_scroll_and_preview_geometry(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1., true, false);
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.seed_todo_demo(false);
            // A single native line paints a quad. Wrapped prompts instead
            // use an outline path that painted_quads() cannot observe.
            app.session.transcript[0].text = "Review the changes".into();
            app.session.transcript.extend((20..50).map(history));
            app.follow = false;
            cx.notify();
        });
        draw(cx);
        let handle = view.read_with(cx, |app, _| app.transcript_scroll.clone());
        view.update(cx, |_, cx| {
            handle.set_offset(point(px(0.), px(0.)));
            cx.notify();
        });
        draw(cx);
        let board = cx.debug_bounds("pinned-todos").unwrap();
        let first = cx.debug_bounds("entry-1").unwrap();
        assert!(first.top() >= handle.bounds().top() && handle.bounds().top() >= board.bottom(),
            "first {first:?}, viewport {:?}, board {board:?}", handle.bounds());
        let delta = board.center().y - first.center().y;
        view.update(cx, |_, cx| {
            handle.set_offset(point(px(0.), delta));
            cx.notify();
        });
        draw(cx);

        let check = |cx: &mut VisualTestContext, card, row, scroll: &ScrollHandle| {
            let card = cx.debug_bounds(card).unwrap();
            let row = cx.debug_bounds(row).unwrap();
            near(card.center().y, row.center().y, "row behind board");
            assert!(row.bottom() <= scroll.bounds().top(), "outside the native hit-test clip");
            cx.update(|window, _| {
                let scale = window.scale_factor();
                let quads = window.painted_quads();
                let face = quads.iter().find(|q| q.bounds == card.scale(scale)).expect("card tint");
                let prompt = quads.iter().find(|q| {
                    // 8pt extension, 20pt badge and 6pt gap.
                    q.bounds.left() == (row.left() + px(18.)).scale(scale)
                        && q.bounds.top() == row.top().scale(scale)
                        && q.bounds.size.height == row.size.height.scale(scale)
                        && q.bounds.size.width > px(100.).scale(scale)
                        && q.bounds.right() <= (row.right() + px(8.)).scale(scale)
                }).expect("real inline prompt background, not a copy of the pin");
                assert!(prompt.order < face.order, "board must paint last");
                assert!(prompt.content_mask.bounds.top() <= prompt.bounds.top());
                assert!(quads.iter().any(|q| prompt.order < q.order && q.order < face.order
                    && q.bounds.intersect(&prompt.bounds) == prompt.bounds
                    && q.background.as_solid().is_some_and(|color| color.is_opaque())),
                    "the pinned prompt must not echo through the translucent board");
            });
        };
        check(cx, "pinned-todos", "entry-1", &handle);
        park_and_preview(&view, cx);
        let preview = preview_scroll();
        check(cx, "preview-pinned-todos", "preview-entry-1", &preview);
        assert_eq!(preview.offset(), handle.offset());
        assert_eq!(preview.max_offset(), handle.max_offset());
    }

    #[gpui::test]
    fn provider_block_stays_visible_and_inert_in_the_parked_panel(cx: &mut TestAppContext) {
        use jcode_mobile_core::jcode_sdk::{ApiEvent, TurnStopReason};

        for with_history in [false, true] {
            let (view, cx) = mount(cx);
            view.update(cx, |app, cx| {
                app.session.phase = ConnectionPhase::Connected;
                app.session.session_id = Some("parked".into());
                if with_history { app.session.transcript.push(history(1)); }
                app.session.apply(ConnectionOutput::Event(ApiEvent::TurnStopped {
                    session_id: "parked".into(), reason: TurnStopReason::ProviderGuardrail,
                    provider_stop_reason: Some("refusal".into()), message: "quota in private detail".into(),
                }));
                cx.notify();
            });
            draw(cx);
            let title = cx.debug_bounds("provider-block-title").unwrap();
            let detail = cx.debug_bounds("banner-text").unwrap();
            park_and_preview(&view, cx);
            let preview = cx.debug_bounds("banner-text").expect("parked detail");
            assert_eq!(cx.debug_bounds("provider-block-title").unwrap().size, title.size);
            assert_eq!(preview.size, detail.size);
            near(preview.top(), detail.top(), "parked block");
            assert!(cx.debug_bounds("account-router").is_none());
            assert!(cx.debug_bounds("err").is_none() && cx.debug_bounds("err-empty").is_none());
            let point = point(preview.right() - px(10.), preview.center().y);
            assert!(point.x > px(0.) && cx.debug_bounds("panel-preview-0").unwrap().contains(&point));
            cx.simulate_click(point, Modifiers::default());
            draw(cx);
            view.read_with(cx, |app, cx| {
                assert_eq!(app.active_tab, 1);
                assert_eq!(app.composer.read(cx).text(), "Current draft");
                assert!(app.session.error_banner.is_none());
                let block = ProviderBlock::from_stop_reason("refusal").unwrap();
                assert_eq!(app.parked[0].session.error_banner.as_deref(), Some(block.detail()));
            });
        }
    }

    #[gpui::test]
    fn previous_panel_replays_its_own_board_during_swipe(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.seed_todo_demo(false);
            assert!(app.session.todo_state.is_none(), "exercise transcript fallback");
            cx.notify();
        });
        draw(cx);
        let before = cx.debug_bounds("pinned-todos").expect("active todo card");
        park_and_preview(&view, cx);
        let preview = cx.debug_bounds("preview-pinned-todos").expect("previous tab's board");
        assert_eq!(preview.size, before.size);
        near(preview.top(), before.top(), "previous board");
        assert!(cx.debug_bounds("pinned-todos").is_none());
        view.update(cx, |app, cx| {
            app.swipe = Default::default();
            app.focus_tab(0, cx);
            assert!(app.swipe.feed(-112., 0., std::time::Instant::now()));
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("pinned-todos").is_some());
        assert!(cx.debug_bounds("preview-pinned-todos").is_none(), "active board leaked to neighbor");
    }

    #[gpui::test]
    fn pinned_prompt_stays_with_its_parked_chat(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        prepare_destination(&view, cx);
        view.update(cx, |app, cx| {
            app.session.transcript[0].role = Role::User;
            app.session.transcript[0].text = "Previous tab".into();
            cx.notify();
        });
        draw(cx);
        let before = cx.debug_bounds("pinned-prompt-0-1").unwrap();
        park_and_preview(&view, cx);
        let preview = cx.debug_bounds("preview-pinned-prompt-0-1").unwrap();
        assert_eq!(preview.size, before.size);
        near(preview.top(), before.top(), "parked prompt");
        assert!(cx.debug_bounds("pinned-prompt-0-1").is_none());
        view.read_with(cx, |app, _| assert_eq!(app.parked[0].scroll.offset().y, px(-180.)));
    }

    #[gpui::test]
    fn parked_reconnect_keeps_the_destination_in_place_until_focus(cx: &mut TestAppContext) {
        let _settings = crate::system::settings_fixture(1.6, true, true);
        let (view, cx) = mount(cx);
        prepare_destination(&view, cx);
        let scroll = view.read_with(cx, |app, _| app.transcript_scroll.clone());
        let before = (scroll.bounds(), scroll.offset(), scroll.max_offset());
        park_and_preview(&view, cx);
        view.update(cx, |app, cx| {
            app.session.phase = ConnectionPhase::Connected;
            app.parked[0].session.apply(ConnectionOutput::Phase(
                ConnectionPhase::Reconnecting { attempt: 1 },
            ));
            cx.notify();
        });
        draw(cx);
        let preview = preview_scroll();
        assert_eq!(preview.bounds().size, before.0.size);
        assert_eq!(preview.offset(), before.1);
        assert_eq!(preview.max_offset(), before.2);
        assert!(cx.debug_bounds("connection-status").is_none(), "neighbor is inert");
        view.update(cx, |app, cx| {
            app.swipe = Default::default();
            app.focus_tab(0, cx);
            assert_eq!(app.composer.read(cx).text(), DRAFT);
        });
        draw(cx);
        assert!(cx.debug_bounds("connection-status").is_some());
        assert!(cx.debug_bounds("retry-connection").is_none());
        assert_eq!((scroll.bounds(), scroll.offset(), scroll.max_offset()), before);
    }

    #[gpui::test]
    fn saved_scroll_and_multiline_draft_preview_match_destination_geometry(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        prepare_destination(&view, cx);
        let destination_composer = cx.debug_bounds("chat-composer").unwrap();
        let destination_left = destination_composer.left();
        let destination_tool = cx.debug_bounds("tool-preview-fixture").expect("destination tool row");
        let destination_range = view.read_with(cx, |app, _| app.transcript_scroll.max_offset());
        let destination_offset = view.read_with(cx, |app, _| app.transcript_scroll.offset());
        let materialized: Vec<_> = ENTRY_SELECTORS.iter()
            .filter_map(|(selector, preview)| cx.debug_bounds(selector).map(|bounds| (*preview, bounds)))
            .collect();
        assert_eq!(materialized.len(), view.read_with(cx, |app, _| app.rendered_transcript_rows));
        assert!(!materialized.is_empty(), "geometry comparison must not be vacuous");
        // Build a complete oracle, including rows that an enlarged text scale
        // correctly culls. Restore optimized rendering before making a preview.
        view.update(cx, |app, cx| { app.disable_transcript_windowing = true; cx.notify(); });
        draw(cx);
        let destination_entries: Vec<_> = ENTRY_SELECTORS.iter()
            .map(|(selector, preview)| (*preview, cx.debug_bounds(selector).expect("full reference row")))
            .collect();
        view.read_with(cx, |app, _| {
            assert_eq!(app.rendered_transcript_rows, ENTRY_SELECTORS.len());
            assert_eq!(app.transcript_scroll.max_offset(), destination_range);
            assert_eq!(app.transcript_scroll.offset(), destination_offset);
        });
        for (selector, bounds) in &materialized {
            assert_eq!(*bounds, destination_entries.iter().find(|(id, _)| id == selector).unwrap().1);
        }
        view.update(cx, |app, cx| { app.disable_transcript_windowing = false; cx.notify(); });
        draw(cx);
        let header = cx.debug_bounds("session-tab-viewport").unwrap();
        park_and_preview(&view, cx);
        let panel = cx.debug_bounds("panel-preview-0").unwrap();
        let composer = cx.debug_bounds("preview-composer").unwrap();
        near(composer.origin.y, destination_composer.origin.y, "composer vertical position");
        near(composer.size.height, destination_composer.size.height, "multiline composer height");
        near(composer.size.width, destination_composer.size.width, "composer width");
        let preview_tool = cx.debug_bounds("tool-preview-fixture").expect("preview tool row");
        near(preview_tool.origin.y, destination_tool.origin.y, "tool vertical offset");
        near(preview_tool.origin.x - panel.origin.x, destination_tool.origin.x - destination_left, "tool horizontal inset");
        near(preview_tool.size.width, destination_tool.size.width, "tool width");
        near(preview_tool.size.height, destination_tool.size.height, "tool row height");
        for (selector, _) in &materialized {
            assert!(cx.debug_bounds(selector).is_some(), "destination row {selector} missing from preview");
        }
        let mut compared = 0;
        for (selector, destination) in destination_entries {
            let Some(preview) = cx.debug_bounds(selector) else { continue };
            compared += 1;
            near(preview.origin.y, destination.origin.y, "saved scroll message offset");
            near(preview.origin.x - panel.origin.x, destination.origin.x - destination_left, "message horizontal inset");
            near(preview.size.width, destination.size.width, "message width");
            near(preview.size.height, destination.size.height, "message height");
        }
        assert!(compared >= materialized.len(), "every materialized preview row must match the complete oracle");
        assert_eq!(preview_scroll().max_offset(), destination_range, "coalesced preview must retain the complete scroll range");
        assert_eq!(preview_scroll().offset(), destination_offset);
        assert_eq!(cx.debug_bounds("session-tab-viewport").unwrap(), header);
        assert!(cx.debug_bounds("git-pull-handle").is_none());
        cx.update(|window, cx| view.update(cx, |app, cx| {
            for _ in 0..20 {
                assert!(app.render_panel_preview(0, &Theme::pure_black(), window, cx).is_some());
                assert!(app.render_panel_preview(u64::MAX, &Theme::pure_black(), window, cx).is_none());
            }
            assert_eq!(app.active_tab, 1);
            assert_eq!(app.composer.read(cx).text(), "Current draft");
            assert_eq!(app.parked.len(), 1);
            let parked = &app.parked[0];
            assert_eq!(parked.scroll.offset().y, px(-180.));
            assert_eq!(parked.scroll.max_offset(), destination_range);
            assert_eq!(parked.preview_composer.read(cx).text(), DRAFT);
            assert!(parked.expanded_notices.is_empty());
            assert!(!parked.follow);
            app.swipe = Default::default();
            app.focus_tab(0, cx);
            assert_eq!(app.composer.read(cx).text(), DRAFT);
            assert_eq!(app.session.session_title.as_deref(), Some("Neighbor session"));
            assert_eq!(app.transcript_scroll.offset().y, px(-180.));
        }));
        draw(cx);
        view.read_with(cx, |app, _| {
            assert_eq!(app.transcript_scroll.max_offset(), destination_range);
            assert_eq!(app.transcript_scroll.offset(), destination_offset);
        });
        near(cx.debug_bounds("chat-composer").unwrap().origin.y, composer.origin.y, "focused destination composer");
    }

    #[gpui::test]
    fn wheel_over_preview_continues_and_commits_without_idle_timeout(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        prepare_destination(&view, cx);
        park_and_preview(&view, cx);
        let panel = cx.debug_bounds("panel-preview-0").unwrap();
        let at = point(panel.right() - px(30.), panel.top() + px(100.));
        assert!(at.x > px(0.) && at.x < px(390.));
        for (phase, dx) in [(gpui::TouchPhase::Moved, 40.), (gpui::TouchPhase::Ended, 0.)] {
            cx.simulate_event(gpui::ScrollWheelEvent {
                position: at,
                delta: gpui::ScrollDelta::Pixels(point(px(dx), px(0.))),
                modifiers: Modifiers::default(),
                touch_phase: phase,
            });
            draw(cx);
            if phase == gpui::TouchPhase::Moved {
                view.read_with(cx, |app, _| {
                    assert_eq!(app.active_tab, 1);
                    assert_eq!(app.swipe.dx, 140., "preview wheel must not bubble into a second dispatch");
                });
            }
        }
        view.read_with(cx, |app, cx| {
            assert_eq!(app.active_tab, 0, "release over the preview must commit immediately");
            assert!(!app.swipe.active && app.swipe.last_event.is_none());
            assert_eq!(app.composer.read(cx).text(), DRAFT);
            assert_eq!(app.parked.len(), 1);
        });
    }

    #[gpui::test]
    fn destination_ignores_horizontal_fling_then_scrolls_vertically(cx: &mut TestAppContext) {
        use gpui::TouchPhase::{Started, Moved, Ended};
        let (view, cx) = mount(cx);
        prepare_destination(&view, cx);
        park_and_preview(&view, cx);
        let at = point(px(160.), px(280.));
        let wheel = |phase, dx, dy, cx: &mut VisualTestContext| {
            cx.simulate_event(gpui::ScrollWheelEvent {
                position: at, delta: gpui::ScrollDelta::Pixels(point(px(dx), px(dy))),
                modifiers: Modifiers::default(), touch_phase: phase,
            });
            draw(cx);
        };
        wheel(Started, 40., 0., cx);
        wheel(Ended, 0., 0., cx);
        view.update(cx, |app, cx| {
            assert_eq!(app.active_tab, 0);
            // Finish only the visual landing, not the gesture or its momentum state.
            app.swipe.panel_offset(390., false, true, std::time::Instant::now() + crate::swipe::SETTLE);
            cx.notify();
        });
        draw(cx);
        wheel(Moved, 48., 0., cx);
        view.read_with(cx, |app, _| assert_eq!(app.transcript_scroll.offset().y, px(-180.),
            "the previous tab's horizontal fling must not scroll destination history"));
        wheel(Started, 0., 24., cx);
        wheel(Moved, 0., 36., cx);
        view.read_with(cx, |app, _| assert_eq!(app.transcript_scroll.offset().y, px(-120.),
            "the next vertical gesture must scroll the destination immediately"));
    }

    #[gpui::test]
    fn lift_outside_the_panel_never_leaves_the_swipe_parked_between_sessions(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        prepare_destination(&view, cx);
        park_and_preview(&view, cx);
        let panel = cx.debug_bounds("panel-preview-0").unwrap();
        let inside = point(panel.right() - px(30.), panel.top() + px(100.));
        // The header sits above the swipe panel and has no wheel listener.
        let outside = point(px(195.), px(4.));
        for (phase, at, dx) in [
            (gpui::TouchPhase::Started, inside, 0.),
            (gpui::TouchPhase::Moved, inside, 40.),
            (gpui::TouchPhase::Ended, outside, 0.),
        ] {
            cx.simulate_event(gpui::ScrollWheelEvent {
                position: at,
                delta: gpui::ScrollDelta::Pixels(point(px(dx), px(0.))),
                modifiers: Modifiers::default(),
                touch_phase: phase,
            });
            draw(cx);
        }
        view.read_with(cx, |app, _| {
            assert!(!app.swipe.active && !app.swipe.finger_down(), "swipe stayed held after the lift");
            assert_eq!(app.active_tab, 0, "a committed drag must still switch");
        });
    }

    #[gpui::test]
    fn preview_taps_do_not_expand_send_or_focus_either_editor(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        prepare_destination(&view, cx);
        park_and_preview(&view, cx);
        let panel = cx.debug_bounds("panel-preview-0").unwrap();
        let composer = cx.debug_bounds("preview-composer").unwrap();
        let tool = cx.debug_bounds("tool-preview-fixture").unwrap();
        let visible_x = (panel.right() - px(30.)).min(px(100.));
        assert!(visible_x > px(0.));
        for position in [
            point(visible_x, tool.origin.y + px(16.)),
            point(visible_x, composer.origin.y + px(25.)),
            point(panel.right() - px(32.), composer.origin.y + px(30.)),
        ] {
            assert!(panel.contains(&position), "tap must hit the visible preview");
            cx.simulate_click(position, Modifiers::default());
            draw(cx);
        }
        cx.update(|window, cx| view.read_with(cx, |app, cx| {
            assert_eq!(app.active_tab, 1);
            assert_eq!(app.composer.read(cx).text(), "Current draft");
            assert!(app.session.transcript.is_empty());
            assert!(app.expanded_notices.is_empty());
            assert!(!app.composer.read(cx).is_focused(window));
            let parked = &app.parked[0];
            assert_eq!(parked.session.transcript.len(), 18);
            assert_eq!(parked.preview_composer.read(cx).text(), DRAFT);
            assert!(!parked.preview_composer.read(cx).is_focused(window));
            assert!(parked.expanded_notices.is_empty());
            assert_eq!(parked.scroll.offset().y, px(-180.));
        }));
    }

    #[gpui::test]
    fn raw_drag_termination_settles_the_panel_without_a_scroll_end(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        prepare_destination(&view, cx);
        park_and_preview(&view, cx);
        for phase in [gpui::TouchPhase::Cancelled, gpui::TouchPhase::Ended] {
            view.update(cx, |app, cx| {
                app.swipe = Default::default();
                app.swipe.touch_phase(gpui::TouchPhase::Started);
                assert!(app.swipe.feed(140., 0., std::time::Instant::now()));
                cx.notify();
            });
            draw(cx);
            cx.simulate_event(gpui::TouchDragEvent {
                phase,
                start_position: point(px(100.), px(200.)),
                position: point(px(240.), px(4.)),
            });
            draw(cx);
            view.update(cx, |app, _| {
                assert!(!app.swipe.active && !app.swipe.finger_down(), "raw termination left the panel held");
                assert_eq!(app.active_tab, if phase == gpui::TouchPhase::Ended { 0 } else { 1 });
                let now = std::time::Instant::now() + crate::swipe::SETTLE;
                assert_eq!(app.swipe.panel_offset(390., true, true, now), (0., false));
            });
        }
    }

    #[gpui::test]
    fn momentum_after_a_short_or_edge_swipe_never_reopens_the_panel(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        prepare_destination(&view, cx);
        park_and_preview(&view, cx);
        view.update(cx, |app, cx| {
            app.swipe = Default::default();
            // A pull beyond NEW_SESSION_COMMIT intentionally creates a session.
            // Keep this edge-cancellation fixture below that creation threshold.
            for dx in [-60., 60., -180.] {
                let at = point(px(195.), px(200.));
                let event = |phase, dx| gpui::ScrollWheelEvent {
                    position: at,
                    delta: gpui::ScrollDelta::Pixels(point(px(dx), px(0.))),
                    modifiers: Modifiers::default(),
                    touch_phase: phase,
                };
                app.panel_wheel(&event(gpui::TouchPhase::Started, 0.), cx);
                app.panel_wheel(&event(gpui::TouchPhase::Moved, dx), cx);
                app.panel_wheel(&event(gpui::TouchPhase::Ended, 0.), cx);
                assert_eq!(app.active_tab, 1, "short/edge drag must snap back");
                for momentum in [300., -300., 80., -80.] {
                    app.panel_wheel(&event(gpui::TouchPhase::Moved, momentum), cx);
                    assert!(!app.swipe.active, "released fling reopened a partial panel");
                    assert_eq!(app.swipe.dx, 0.);
                    assert_eq!(app.active_tab, 1);
                }
                app.panel_wheel(&event(gpui::TouchPhase::Ended, 0.), cx);
                let now = std::time::Instant::now() + crate::swipe::SETTLE;
                assert_eq!(app.swipe.panel_offset(390., true, false, now), (0., false));
            }
            // Ignoring a fling must not suppress the next deliberate swipe.
            app.swipe.touch_phase(gpui::TouchPhase::Started);
            assert!(app.swipe.feed(140., 0., std::time::Instant::now()));
            app.swipe.touch_phase(gpui::TouchPhase::Ended);
            app.end_swipe(cx);
            assert_eq!(app.active_tab, 0);
        });
    }

    #[gpui::test]
    fn momentum_after_a_committed_swipe_does_not_swipe_again(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        prepare_destination(&view, cx);
        park_and_preview(&view, cx);
        let panel = cx.debug_bounds("panel-preview-0").unwrap();
        let at = point(panel.right() - px(30.), panel.top() + px(100.));
        let mut wheel = |cx: &mut VisualTestContext, phase, dx: f32| {
            cx.simulate_event(gpui::ScrollWheelEvent {
                position: at,
                delta: gpui::ScrollDelta::Pixels(point(px(dx), px(0.))),
                modifiers: Modifiers::default(),
                touch_phase: phase,
            });
            draw(cx);
        };
        wheel(cx, gpui::TouchPhase::Started, 0.);
        wheel(cx, gpui::TouchPhase::Moved, 40.);
        wheel(cx, gpui::TouchPhase::Ended, 0.);
        view.read_with(cx, |app, _| assert_eq!(app.active_tab, 0));
        // The fling that follows the lift, in both directions.
        for dx in [300., -300., -300., -300.] {
            wheel(cx, gpui::TouchPhase::Moved, dx);
            view.read_with(cx, |app, _| {
                assert!(!app.swipe.active && app.swipe.dx == 0., "momentum restarted a swipe");
            });
        }
        wheel(cx, gpui::TouchPhase::Ended, 0.);
        view.read_with(cx, |app, _| {
            assert_eq!(app.active_tab, 0, "momentum switched tabs a second time");
            assert_eq!(app.parked.len(), 1, "momentum opened a new session");
        });
    }
}
