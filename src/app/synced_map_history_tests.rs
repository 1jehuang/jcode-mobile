use super::*;
use crate::app::navigation_coverage::mount;
use gpui::TestAppContext;
use serde_json::json;
use std::io::{BufRead, BufReader, Write};

fn local() -> SyncedSession {
    serde_json::from_value(json!({"session_id":"map-tab", "source":"local", "live":true})).unwrap()
}

#[gpui::test]
fn map_read_cannot_outlive_its_scope_or_overwrite_an_activation(cx: &mut TestAppContext) {
    let (view, cx) = mount(cx);
    view.update(cx, |app, cx| {
        let origin = app.active_tab;
        app.open_local_chat(local(), Some("Parked draft".into()), cx);
        let tab = app.active_tab;
        app.map.show_for_test();
        app.offline = false;
        assert!(
            app.load_map_histories(cx).is_none(),
            "active chat owns its reads"
        );
        app.focus_tab(origin, cx);
        let owner = app.account.clone().unwrap();
        let generation = app.auth_generation;
        let read = MapRead {
            tab,
            id: local().session_id,
            poll: 0,
            validated: None,
        };
        assert!(read.current(app, &owner, generation));
        assert!(!read.current(app, &owner, generation + 1));
        let mut other = owner.clone();
        other.api_key.push('2');
        assert!(!read.current(app, &other, generation));
        app.map.set_open(false);
        assert!(!read.current(app, &owner, generation));
        app.map.show_for_test();
        app.parked[0].session.session_id = Some("other".into());
        assert!(!read.current(app, &owner, generation));
        app.parked[0].session.session_id = Some(read.id.clone());
        assert!(read.current(app, &owner, generation));

        let window = TranscriptWindow {
            session: local(),
            messages: Some(vec![]),
            older: false,
            revision: None,
            prior_prompt: None,
            prompt_count: None,
        };
        app.apply_local_tail(tab, Ok(window.into()), None);
        assert!(
            app.has_local_history(tab),
            "a validated empty window is ready"
        );
        assert!(!read.current(app, &owner, generation));
        let read = MapRead {
            validated: app.synced.chats[&tab].history.validated,
            ..read
        };
        assert!(read.current(app, &owner, generation));
        app.focus_tab(tab, cx);
        assert_eq!(app.composer.read(cx).text(), "Parked draft");
        app.focus_tab(origin, cx);
        assert!(!read.current(app, &owner, generation));
        // Retire the newly activated normal poll before its first GET.
        app.auth_generation += 1;
        app.offline = true;
    });
}

#[gpui::test]
fn map_only_reads_parked_windows_and_revalidates_without_activating(cx: &mut TestAppContext) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let mut revision = "a".repeat(64);
        for step in 0..5 {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut lines = BufReader::new(&stream).lines().map(Result::unwrap);
            let validator = if step == 0 {
                String::new()
            } else {
                format!("&if_window={revision}")
            };
            assert_eq!(
                lines.next().unwrap(),
                format!("GET /v1/mobile/sessions/map-tab?after_seq=-1&tail=1&prompt_hint=1{validator} HTTP/1.1")
            );
            let headers: Vec<_> = lines.take_while(|s| !s.is_empty()).collect();
            assert!(
                headers
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case("Authorization: Bearer navigation-fixture"))
            );
            if step == 2 {
                revision = "b".repeat(64);
            }
            if step == 3 {
                revision = "c".repeat(64);
            }
            let mut body = json!({
                "session":{"session_id":"map-tab","source":"local","live":true,"busy":true,"updated_at_ms":if step==0 {1} else {2}},
                "revision":revision, "more":false, "older":true, "unchanged":step==1,
                "messages":if step==1 { json!([]) } else { json!([{"seq":400,"role":"user","text":"Ready"}]) }
            });
            if step == 0 {
                body["prompt_count"] = json!(99);
            }
            if step == 2 {
                body["prompt_count"] = json!(100);
            }
            let body = body.to_string();
            let status = if step == 4 { 503 } else { 200 };
            write!(stream, "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    let (view, cx) = mount(cx);
    let (active, tab, task) = view.update(cx, |app, cx| {
        app.account.as_mut().unwrap().api_base = base;
        app.composer
            .update(cx, |draft, cx| draft.set_text("Keep writing", cx));
        app.seed_startup_local(&local(), cx);
        let tab = app.parked[0].id;
        let mut cloud = SessionState::default();
        cloud.session_id = Some("cloud".into());
        app.seed_startup_tab(cloud, cx).unwrap();
        app.map.show_for_test();
        assert!(app.load_map_histories(cx).is_none());
        app.offline = false;
        app.map.set_open(false);
        assert!(app.load_map_histories(cx).is_none());
        app.map.show_for_test();
        assert!(!app.has_local_history(tab));
        (app.active_tab, tab, app.load_map_histories(cx).unwrap())
    });
    cx.foreground_executor().clone().block_test(task);
    let mut buffer = view.read_with(cx, |app, _| {
        assert!(app.has_local_history(tab));
        assert_eq!(
            app.earlier_preview_label(tab).as_ref().map(|(text, _)| text.as_str()),
            Some("Load earlier messages")
        );
        assert_eq!(app.tab_session(tab).unwrap().hidden_user_prompts, Some(98));
        let rows = &app.tab_session(tab).unwrap().transcript;
        assert_eq!(rows[0].text, "Ready");
        rows.as_ptr()
    });
    for step in 1..=4 {
        let task = view.update(cx, |app, cx| {
            assert!(app.load_map_histories(cx).is_none(), "fresh window");
            if step == 1 {
                let mut newer = local();
                newer.updated_at_ms = Some(2);
                app.synced.sessions.push(newer);
            } else {
                app.synced.chats.get_mut(&tab).unwrap().history.validated =
                    Some(Instant::now() - Duration::from_secs(60));
            }
            app.load_map_histories(cx).unwrap()
        });
        cx.foreground_executor().clone().block_test(task);
        view.read_with(cx, |app, cx| {
            let p = app.parked.iter().find(|p| p.id == tab).unwrap();
            if matches!(step, 1 | 4) {
                assert_eq!(p.session.transcript.as_ptr(), buffer);
            }
            buffer = p.session.transcript.as_ptr();
            let expected = match step {
                1 => Some(98),
                2 => Some(99),
                _ => None,
            };
            assert_eq!(p.session.hidden_user_prompts, expected, "step {step}");
            assert_eq!(p.session.transcript[0].text, "Ready");
            assert!(p.lazy_startup && p.connection.is_none());
            assert!(matches!(
                p.session.phase,
                ConnectionPhase::Provisioning { .. }
            ));
            assert!(!p.session.is_processing && p.session.error_banner.is_none());
            assert_eq!(app.synced.chats[&tab].poll_generation, 0);
            assert_eq!(app.active_tab, active);
            assert_eq!(app.composer.read(cx).text(), "Keep writing");
            assert!(app.parked[1].session.transcript.is_empty());
        });
    }
    server.join().unwrap();
}
