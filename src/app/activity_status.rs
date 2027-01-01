//! One terminal-style activity line. The computer sync feed has a busy bit and
//! structured tools, not the Cloud socket's per-request usage events.
use super::*;
use jcode_mobile_core::{
    agents::{AgentItem, AgentState, AgentsState},
    mobile_sync::SyncedSession,
};

const UPLOADING: &str = "uploading media";

// The view only schedules repaints. Its lifetime says nothing about how
// long the current request has been running on the other end.
#[derive(Default)]
struct ActivityTick {
    tick: Option<gpui::Task<()>>,
}

impl ActivityTick {
    fn schedule(&mut self, needs_tick: bool, cx: &mut Context<Self>) {
        if !needs_tick {
            self.tick = None;
        } else if self.tick.is_none() {
            self.tick = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let _ = this.update(cx, |this, cx| {
                    this.tick = None;
                    cx.notify();
                });
            }));
        }
    }
}

impl MobileApp {
    /// The spinner repaints only its own view. Tick the elapsed label once a
    /// second at the visible tail, even with Reduce Motion or an inactive window.
    pub(super) fn schedule_activity(
        tab: u64,
        ticking: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let clock =
            window.use_keyed_state(("activity-clock", tab), cx, |_, _| ActivityTick::default());
        clock.update(cx, |clock, cx| {
            clock.schedule(ticking && crate::ink_border::window_visible(window), cx);
        });
    }

    fn activity_source(
        &self,
        tab: u64,
        session: &SessionState,
        now_ms: u64,
    ) -> (Option<&AgentItem>, Option<u64>) {
        let local = self.computer_session(tab);
        let agent = self
            .agents_status
            .as_ref()
            .filter(|_| !self.hosted_turn_projected(tab))
            .and_then(|agents| running_agent(local, session, agents, (now_ms / 1000) as i64));
        let agent_start = agent
            .and_then(|a| a.since)
            .and_then(|s| (s as u64).checked_mul(1000));
        let start = match local {
            None => session.turn_started_at_ms().or(agent_start),
            Some(row) if session.session_id.as_ref() == Some(&row.session_id) => {
                self.synced_turn_started_at_ms(tab, agent_start)
            }
            Some(_) => None,
        };
        (agent, start)
    }

    pub(super) fn activity_started_at_ms(
        &self,
        tab: u64,
        session: &SessionState,
        now_ms: u64,
    ) -> Option<u64> {
        self.activity_source(tab, session, now_ms).1
    }

    fn activity_line(&self, tab: u64, session: &SessionState, activity: &str, now_ms: u64) -> Line {
        let (agent, start) = self.activity_source(tab, session, now_ms);
        Line::new(
            session,
            activity,
            self.computer_session(tab),
            agent,
            now_ms,
            start,
        )
    }

    /// The last agent phase may be stale while waiting for the transport.
    /// Report what the phone knows without marking the turn done or failed.
    pub(super) fn delayed_activity(
        &self,
        tab: u64,
        session: &SessionState,
    ) -> Option<&'static str> {
        use connection_feedback::Kind;
        match self.link_notice(tab, session)?.kind {
            Kind::Phone => Some("Updates paused while phone is offline"),
            Kind::Relay(_) | Kind::Hosted => Some("Sync paused"),
            Kind::Interrupted => Some("Checking for your reply"),
            Kind::Slow => Some("Updates delayed"),
            _ => None,
        }
    }

    pub(super) fn render_activity_row(
        &self,
        tab: u64,
        session: &SessionState,
        activity: &str,
        t: &Theme,
    ) -> (gpui::Div, bool) {
        if let Some(status) = self.delayed_activity(tab, session) {
            // Reserve the same height as the ink spinner and one line.
            return (
                div()
                    .w_full()
                    .min_w_0()
                    .min_h(px(20.))
                    .flex()
                    .items_center()
                    .child(label(status, t.text_secondary, 12.).min_w_0().truncate()),
                false,
            );
        }
        let mut line = self.activity_line(tab, session, activity, sidebar::now_ms());
        let mut spoken = None;
        if let Some((phase, summary)) = session.cloud_activity(&line.phase)
            && let Some(detail) = line.fields.last_mut()
            && session.status_detail.as_ref() == Some(detail)
        {
            spoken = Some(format!("{} {} · {detail}", line.phase, line.time.as_deref().unwrap_or_default()));
            line.phase = phase.into();
            *detail = summary;
        }
        let timed = line.time.is_some();
        // Give the phase and time first claim on one line. Truncate the long
        // tail independently so neither a tool intent nor Dynamic Type reflows
        // the steady group or squeezes the original 20 px product object.
        let row = div()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(crate::ink_border::ink_object_spinner(
                activity_shape(activity),
                20.,
                t.text_strong,
            ))
            .child(
                div()
                    .id(("activity-text", tab))
                    .when_some(spoken, |d, label| d.role(gpui::Role::Label).aria_label(label))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .child(
                        label(format!("{}…", line.phase), t.text_secondary, 12.)
                            .when(line.phase == UPLOADING, |d| {
                                d.debug_selector(|| "activity-uploading".into())
                            })
                            .min_w_0()
                            .truncate(),
                    )
                    .when_some(line.time, |d, time| {
                        d.child(
                            label(format!(" {time}"), t.text_muted, 12.)
                                .flex_none()
                                .whitespace_nowrap()
                                .debug_selector(|| "activity-elapsed".into()),
                        )
                    })
                    .when(!line.fields.is_empty(), |d| {
                        d.child(
                            label(format!(" · {}", line.fields.join(" · ")), t.text_muted, 12.)
                                .flex_1()
                                .min_w_0()
                                .truncate(),
                        )
                    }),
            );
        (row, timed)
    }
}

/// Match the live activity's freshness window. A transferred session can still
/// have a running Cloud item with the same ID as the old computer transcript.
fn running_agent<'a>(
    local: Option<&SyncedSession>,
    session: &SessionState,
    agents: &'a AgentsState,
    now: i64,
) -> Option<&'a AgentItem> {
    let id = session
        .session_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())?;
    if agents.updated_at <= 0 || !(0..=45).contains(&now.saturating_sub(agents.updated_at)) {
        return None;
    }
    let host = match local {
        Some(row) if row.can_message() && row.busy && row.session_id == id => {
            session_facts::clean(row.host.as_deref())
                .filter(|h| !h.eq_ignore_ascii_case("Cloud"))?
        }
        None if !jcode_mobile_core::cloud::is_execution_session(id) => "Cloud",
        _ => return None,
    };
    agents.items.iter().find(|item| {
        item.state == AgentState::Running
            && item.id == id
            && item
                .since
                .is_none_or(|since| since > 0 && since <= agents.updated_at)
            && item
                .origin
                .as_deref()
                .is_some_and(|origin| origin.eq_ignore_ascii_case(host))
    })
}

struct Line {
    phase: String,
    time: Option<String>,
    fields: Vec<String>,
}

impl Line {
    fn new(
        session: &SessionState,
        activity: &str,
        local: Option<&SyncedSession>,
        agent: Option<&AgentItem>,
        now_ms: u64,
        started_at_ms: Option<u64>,
    ) -> Self {
        let time = started_at_ms
            .filter(|&start| start > 0)
            .and_then(|start| now_ms.checked_sub(start))
            .map(|ms| format_elapsed(ms / 1000));
        let mut fields = Vec::new();
        if local.is_none() {
            if let Some((input, output)) = session.live_tokens() {
                fields.push(format!("↑{} ↓{}", tokens(input), tokens(output)));
            }
            let queued = session.pending_interrupts.len();
            if queued > 0 {
                fields.push(format!("+{queued} queued"));
            }
        }
        let last = session
            .transcript
            .iter()
            .rev()
            .find(|entry| !entry.is_queued)
            .filter(|entry| entry.role == Role::Assistant);
        let tool = last.and_then(|entry| {
            entry.tool_calls.iter().find(|call| {
                matches!(
                    call.status,
                    ToolStatus::Running | ToolStatus::StreamingInput
                )
            })
        });
        let phase = if local.is_none() && session.uploading_media() {
            UPLOADING.to_owned()
        } else if session.is_reasoning {
            "thinking".to_owned()
        } else if let Some(call) = tool {
            let action = if call.status == ToolStatus::StreamingInput {
                "preparing"
            } else {
                "running"
            };
            if call.input.len() <= 128 * 1024
                && let Some(detail) = crate::tool_summary::call_headline(call)
            {
                fields.push(one_line(&detail));
            }
            let name = session_facts::clean(Some(&call.name)).unwrap_or("tool");
            format!("{action} {}", one_line(name))
        } else if let Some(row) = local {
            if let Some(detail) = agent.and_then(|item| session_facts::clean(Some(&item.detail))) {
                fields.push(one_line(detail));
            } else if let Some(snapshot) = &session.todo_state {
                if let Some((done, total)) =
                    row.todo_progress().filter(|(done, total)| done < total)
                {
                    fields.push(format!("{done}/{total} done"));
                }
                if let Some(task) = snapshot.todos.iter().find(|item| {
                    jcode_mobile_core::jcode_sdk::todo::canonical_todo_status(&item.status)
                        == Some("in_progress")
                }) {
                    fields.push(one_line(&task.content));
                }
            }
            // Older computers can report a finished tool before they publish
            // the next step. Never imply that a completed card is still live.
            if fields.is_empty()
                && let Some(call) = last.and_then(|entry| entry.tool_calls.last())
                && matches!(call.status, ToolStatus::Succeeded | ToolStatus::Failed(_))
                && let Some(name) = session_facts::clean(Some(&call.name))
            {
                fields.push(format!("last: {}", one_line(name)));
                if let Some(intent) = call.preview_intent() {
                    fields.push(one_line(intent));
                }
            }
            // A synced assistant row is an archived snapshot, not a text stream.
            "working".to_owned()
        } else if last.is_some_and(|entry| entry.is_streaming && !entry.text.is_empty()) {
            "streaming".to_owned()
        } else {
            let phase = session_facts::clean(session.server_phase.as_deref()).unwrap_or(activity);
            one_line(match phase {
                "sending_request" | "sending request" => "sending context",
                "waiting_for_response" => "waiting for response",
                "authenticating" => "refreshing auth",
                "streaming" if last.is_some_and(|entry| !entry.is_streaming) => "working",
                other => other,
            })
        };
        if local.is_none()
            && let Some(detail) = &session.status_detail
        {
            fields.push(one_line(detail));
        }
        fields.retain(|field| !field.is_empty());
        Self {
            phase,
            time,
            fields,
        }
    }
}

fn one_line(text: &str) -> String {
    text.chars()
        .take(180)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn tokens(n: u64) -> String {
    match n {
        0..1000 => n.to_string(),
        1000..1_000_000 => format!("{:.0}k", n as f64 / 1_000.),
        _ => format!("{:.1}M", n as f64 / 1_000_000.),
    }
}

fn format_elapsed(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m {}s", secs / 60, secs % 60),
        _ => format!("{}h {}m", secs / 3600, secs / 60 % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::navigation_coverage::{draw, mount};
    use gpui::TestAppContext;
    use jcode_mobile_core::mobile_sync::SyncedTranscript;
    use serde_json::json;

    #[test]
    fn generic_work_turns_the_donut_not_the_sandbox_mark() {
        use crate::ink::Shape;
        for activity in ["working", "responding", "unknown"] {
            assert_eq!(activity_shape(activity), Shape::Donut);
        }
        assert_eq!(activity_shape("thinking"), Shape::Form);
        assert_eq!(activity_shape("running tools"), Shape::Gear);
    }

    fn event(value: serde_json::Value) -> ConnectionOutput {
        ConnectionOutput::Event(serde_json::from_value(value).unwrap())
    }

    fn computer() -> SyncedSession {
        serde_json::from_value(json!({
            "session_id":"local", "host":"Laptop", "source":"local", "live":true,
            "busy":true, "updated_at_ms":1,
            "todos":[{"id":"task", "priority":"high", "content":"Check\nresults", "status":"in_progress"}],
            "todo_progress":{"done":3, "total":5}
        }))
        .unwrap()
    }

    fn sync(app: &mut MobileApp, messages: serde_json::Value) {
        let history = SyncedTranscript {
            session: computer(),
            messages: serde_json::from_value(messages).unwrap(),
        };
        app.apply_local_poll(app.active_tab, Ok(history), None);
    }

    #[test]
    fn provider_phases_and_usage_are_scoped_to_this_turn() {
        let mut session = SessionState::default();
        session.session_id = Some("live".into());
        session.apply_intent(LocalIntent::UserSentMessage("Start".into()));
        let start = session.turn_started().unwrap();
        let line = |s: &SessionState| {
            Line::new(s, MobileApp::activity_for(s).unwrap(), None, None, 0, None)
        };
        session.apply(event(
            json!({"ev":"connection_phase", "session_id":"live", "phase":"sending request"}),
        ));
        assert_eq!(line(&session).phase, "sending context");
        assert!(line(&session).fields.is_empty());
        session.apply(event(
            json!({"ev":"token_usage", "session_id":"live", "input":12000, "output":81}),
        ));
        session.apply(event(
            json!({"ev":"token_usage", "session_id":"other", "input":5, "output":6}),
        ));
        session.apply(event(
            json!({"ev":"text_delta", "session_id":"live", "text":"Result"}),
        ));
        session.apply_intent(LocalIntent::UserQueuedInterrupt("Wait".into()));
        assert_eq!(session.turn_started(), Some(start));
        assert_eq!(line(&session).phase, "streaming");
        assert_eq!(line(&session).fields, ["↑12k ↓81", "+1 queued"]);
        session.apply(event(json!({"ev":"background_progress", "session_id":"live", "task_id":"bg", "label":"Build", "summary":"50%\ncomplete"})));
        session.is_reasoning = true;
        assert_eq!(line(&session).phase, "thinking");
        assert_eq!(line(&session).fields.last().unwrap(), "Build: 50% complete");
        session.apply(event(json!({"ev":"turn_done", "session_id":"live"})));
        assert!(MobileApp::activity_for(&session).is_none());
        assert_eq!(session.turn_started(), None);
        assert_eq!(session.token_output, 81, "settings keep the last usage");
        session.apply_intent(LocalIntent::UserSentMessage("New".into()));
        assert!(line(&session).fields.is_empty());
        assert_eq!(line(&session).phase, "working");
        session.apply(event(
            json!({"ev":"token_usage", "session_id":"live", "input":9, "output":0}),
        ));
        assert_eq!(line(&session).fields, ["↑9 ↓0"]);
        session.apply(ConnectionOutput::Phase(ConnectionPhase::Reconnecting {
            attempt: 1,
        }));
        assert!(session.live_tokens().is_none());
        assert!(session.turn_started().is_none());
    }

    #[test]
    fn synced_tools_and_progress_never_borrow_cloud_metrics() {
        let row = computer();
        let mut s = SessionState::default();
        s.session_id = Some(row.session_id.clone());
        s.is_processing = true;
        s.todo_state = row.todo_snapshot();
        s.apply(event(
            json!({"ev":"token_usage", "session_id":"local", "input":123, "output":42}),
        ));
        s.apply_synced_messages(
            serde_json::from_value(json!([{
                "seq":1, "role":"assistant", "text":"", "tool_calls":[{
                    "id":"call", "name":"bash", "input":{"intent":"Check the build"}
                }]
            }]))
            .unwrap(),
        );
        let line = |s: &SessionState| {
            Line::new(
                s,
                MobileApp::activity_for(s).unwrap(),
                Some(&row),
                None,
                900_000,
                Some(836_000),
            )
        };
        assert_eq!(line(&s).phase, "running bash");
        assert_eq!(line(&s).time.as_deref(), Some("1m 4s"));
        assert_eq!(line(&s).fields, ["Check the build"]);
        s.transcript[0].tool_calls[0].status = ToolStatus::Succeeded;
        assert_eq!(line(&s).phase, "working");
        assert_eq!(line(&s).fields, ["3/5 done", "Check results"]);
        s.todo_state = None;
        assert_eq!(line(&s).fields, ["last: bash"]);
        s.transcript[0].tool_calls[0].status = ToolStatus::Unknown;
        assert!(line(&s).fields.is_empty());
    }

    #[test]
    fn continuity_tools_keep_only_live_intents_in_working_details() {
        let row = computer();
        for (role, phase, details) in [
            ("tool_start", "preparing bash", vec!["Check the build"]),
            ("tool_running", "running bash", vec!["Check the build"]),
            (
                "tool_succeeded",
                "working",
                vec!["last: bash", "Check the build"],
            ),
            (
                "tool_failed",
                "working",
                vec!["last: bash", "Check the build"],
            ),
            ("tool", "working", vec!["last: bash"]),
        ] {
            let messages = serde_json::from_value(json!([{
                "role":role, "content":if role == "tool" { "output" } else { "" },
                "tool":{"id":"step", "name":"bash", "input":{"intent":"Check the build"}}
            }]))
            .unwrap();
            let session = SessionState::from_continuity_history(
                row.session_id.clone(),
                messages,
                vec![],
                true,
            );
            let line = Line::new(&session, "working", Some(&row), None, 0, None);
            assert_eq!(line.phase, phase);
            assert_eq!(line.fields, details);
        }
    }

    #[test]
    fn only_fresh_matching_running_agents_supply_synced_turn_time() {
        let row = computer();
        let mut s = SessionState::default();
        s.session_id = Some(row.session_id.clone());
        s.is_processing = true;
        let mut agents: AgentsState = serde_json::from_value(json!({
            "running":1, "waiting":0, "errored":0, "updatedAt":4999,
            "items":[{"id":"local", "title":"Build", "origin":"laptop", "state":"running", "detail":"read", "since":1340}]
        })).unwrap();
        let agent = running_agent(Some(&row), &s, &agents, 5000).unwrap();
        let line = Line::new(
            &s,
            "working",
            Some(&row),
            Some(agent),
            5_000_000,
            agent.since.map(|s| s as u64 * 1000),
        );
        assert_eq!(line.time.as_deref(), Some("1h 1m"));
        assert_eq!(line.fields, ["read"]);
        assert!(running_agent(Some(&row), &s, &agents, 5100).is_none());
        assert!(running_agent(Some(&row), &s, &agents, 4900).is_none());
        assert!(running_agent(None, &s, &agents, 5000).is_none());
        agents.items[0].since = Some(5001);
        assert!(running_agent(Some(&row), &s, &agents, 5000).is_none());
        agents.items[0].since = None;
        let agent = running_agent(Some(&row), &s, &agents, 5000).unwrap();
        for date in [None, Some(0), Some(5_000_001)] {
            let line = Line::new(&s, "working", Some(&row), Some(agent), 5_000_000, date);
            assert_eq!(line.time, None);
            assert_eq!(line.phase, "working");
        }
        agents.items[0].state = AgentState::Waiting;
        assert!(running_agent(Some(&row), &s, &agents, 5000).is_none());
        agents.items[0].state = AgentState::Running;
        agents.items[0].origin = Some("Cloud".into());
        assert!(running_agent(Some(&row), &s, &agents, 5000).is_none());
        assert!(running_agent(None, &s, &agents, 5000).is_some());
        agents.items[0].id = "another session".into();
        assert!(running_agent(None, &s, &agents, 5000).is_none());
    }

    #[gpui::test]
    fn cloud_reattach_displays_the_gateway_time_without_claiming_a_local_send(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, _| {
            let id = "session_exec-live";
            let start = 1_735_689_600_750;
            for age in [64_000, 3_700_000] {
                app.session.apply(event(json!({"ev":"hello_ok", "version":1, "server":"direct", "capabilities":["mobile.cloud.v1"]})));
                app.session.apply(event(json!({"ev":"attached", "session":{"session_id":id,"status":"running","working_dir":"/sandbox"}})));
                app.session.apply(ConnectionOutput::Phase(ConnectionPhase::Connected));
                let time = |app: &MobileApp| app.activity_line(app.active_tab, &app.session, "working", start + age).time;
                assert!(time(app).is_none());
                app.session.apply(ConnectionOutput::ActiveTurnStarted { session_id: id.into(), started_at_ms: start });
                assert_eq!(time(app), Some(format_elapsed(age / 1000)));
                assert_eq!(app.session.turn_started(), None);
                app.session.apply(ConnectionOutput::Phase(ConnectionPhase::Reconnecting { attempt: 1 }));
            }
        });
    }

    #[gpui::test]
    fn joining_a_running_chat_uses_the_original_request_not_the_view_or_tool(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.open_local_chat(computer(), None, cx);
            let tab = app.active_tab;
            let request = json!({"seq":7, "role":"user", "text":"Test it", "created_at":"2025-01-01T00:00:00.750Z"});
            let start = 1_735_689_600_750;
            let line = |app: &MobileApp, age: u64| app.activity_line(tab, &app.session, "working", start + age);
            sync(app, json!([request]));
            assert_eq!(line(app, 64_000).time.as_deref(), Some("1m 4s"));
            app.session.connection_epoch += 1;
            sync(app, json!([request, {"seq":8, "role":"assistant", "text":"",
                "created_at":"2025-01-01T00:01:10Z", "tool_calls":[{"id":"x", "name":"bash", "input":{}}]}]));
            assert_eq!(line(app, 73_000).phase, "running bash");
            assert_eq!(line(app, 73_000).time.as_deref(), Some("1m 13s"));
            app.agents_status = Some(serde_json::from_value(json!({
                "running":1, "waiting":0, "errored":0, "updatedAt":1735689672,
                "items":[{"id":"local", "title":"Build", "origin":"Laptop", "state":"running", "since":1735689602}]
            })).unwrap());
            assert_eq!(line(app, 73_000).time.as_deref(), Some("1m 11s"));
            assert_eq!(line(app, 130_000).time.as_deref(), Some("2m 10s"));
            sync(app, json!([request, {"seq":9, "role":"user", "text":"Try again"}]));
            assert!(line(app, 150_000).time.is_none());
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("transcript-activity").is_some());
        assert!(cx.debug_bounds("activity-elapsed").is_none());
    }

    #[gpui::test]
    fn elapsed_label_only_ticks_when_armed(cx: &mut TestAppContext) {
        let clock = cx.new(|_| ActivityTick::default());
        clock.update(cx, |clock, cx| {
            clock.schedule(true, cx);
            assert!(clock.tick.is_some());
        });
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(900));
        clock.update(cx, |clock, cx| clock.schedule(true, cx));
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        clock.update(cx, |clock, cx| {
            assert!(
                clock.tick.is_none(),
                "another render must not postpone the tick"
            );
            clock.schedule(true, cx);
            clock.schedule(false, cx);
            assert!(clock.tick.is_none());
        });
    }

    #[gpui::test]
    fn narrow_synced_row_keeps_time_and_one_line_across_phase_changes(cx: &mut TestAppContext) {
        let (view, cx) = mount(cx);
        view.update(cx, |app, cx| {
            app.open_local_chat(computer(), None, cx);
            sync(app, json!([{"seq":1, "role":"user", "text":"Check", "created_at":"2025-01-01T00:00:00Z"}]));
            cx.notify();
        });
        for (width, scale) in [(320., 1.), (320., 1.5), (390., 1.)] {
            let _settings = crate::system::settings_fixture(scale, true, false);
            cx.simulate_resize(gpui::size(px(width), px(844.)));
            view.update(cx, |app, cx| {
                app.device = Some((width, 844.));
                app.session.is_reasoning = true;
                cx.notify();
            });
            draw(cx);
            let before = cx.debug_bounds("transcript-activity").unwrap();
            view.update(cx, |app, cx| {
                app.session.is_reasoning = false;
                sync(app, json!([{"seq":1, "role":"user", "text":"Check", "created_at":"2025-01-01T00:00:00Z"}, {
                    "seq":2, "role":"assistant", "text":"", "tool_calls":[{
                        "id":"call", "name":"long tool 世界".repeat(20), "input":{"intent":"Huge\ndescription 世界".repeat(20)}
                    }]
                }]));
                cx.notify();
            });
            draw(cx);
            let row = cx.debug_bounds("transcript-activity").unwrap();
            let elapsed = cx.debug_bounds("activity-elapsed").unwrap();
            assert_eq!(row.size.height, before.size.height);
            assert!(
                row.size.height <= px(30.) && row.left() >= px(0.) && row.right() <= px(width),
                "{row:?}"
            );
            assert!(
                elapsed.size.width > px(0.) && elapsed.right() <= row.right(),
                "{elapsed:?} vs {row:?}"
            );
        }
        view.update(cx, |app, cx| {
            app.session.is_processing = false;
            cx.notify();
        });
        draw(cx);
        assert!(cx.debug_bounds("transcript-activity").is_none());
    }
}
