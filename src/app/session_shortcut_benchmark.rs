//! Wall-clock, opt-in replay. The server advances independently of polling,
//! so polling faster cannot make the simulated computer finish sooner.
use super::*;

#[derive(Clone, Copy)]
struct Scenario {
    fork: bool,
    claim_ms: u64,
    publish_ms: u64,
}

impl Scenario {
    fn serve(self) -> (String, std::thread::JoinHandle<usize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(18);
            let mut submitted = None;
            let mut requests = 0;
            let kind = if self.fork {
                "local_fork"
            } else {
                "local_repo"
            };
            loop {
                assert!(Instant::now() < deadline, "no verified child");
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut input = BufReader::new(&stream);
                let mut headers = String::new();
                while !headers.ends_with("\r\n\r\n") {
                    assert!(input.read_line(&mut headers).unwrap() > 0);
                }
                let route = headers.lines().next().unwrap();
                requests += 1;
                if route.starts_with("POST /v1/mobile/commands ") {
                    assert!(submitted.replace(Instant::now()).is_none(), "replayed POST");
                    let size = headers
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse().unwrap())
                        })
                        .unwrap();
                    let mut body = vec![0; size];
                    input.read_exact(&mut body).unwrap();
                    assert_eq!(
                        serde_json::from_slice::<Value>(&body).unwrap(),
                        json!({"session_id":"parent","kind":kind})
                    );
                }
                let ms = submitted.expect("read before submit").elapsed().as_millis() as u64 + 90;
                let done = self.claim_ms + 500;
                let live = ms >= done + self.publish_ms;
                let status = if ms < self.claim_ms {
                    "queued"
                } else if ms < done {
                    "running"
                } else {
                    "done"
                };
                let session = json!({"session_id":"child","source":"local","host":"xps14","live":live,
                                     "message_count":u8::from(self.fork),"cwd":"/projects/jcode-mobile"});
                let messages = if self.fork {
                    json!([{"role":"assistant","seq":0,"text":ANSWER}])
                } else {
                    json!([])
                };
                let window = json!({"session":session,"messages":messages,"more":false,"older":false,
                                    "revision":"a".repeat(64),"unchanged":false});
                let mut final_read = false;
                let value = if route.starts_with("POST ")
                    || route.starts_with(&format!("GET /v1/mobile/commands/{RECEIPT}?"))
                {
                    json!({"command":{"kind":kind,"command_id":RECEIPT,"session_id":"parent","status":status,
                                      "result_session_id":(status == "done").then_some("child")}})
                } else {
                    assert!(route.starts_with("GET /v1/mobile/sessions/child?"));
                    if route.contains("metadata=1") && !(live && route.contains("live_tail=1")) {
                        json!({"session":session})
                    } else {
                        assert!(route.contains("tail=1"));
                        final_read = live;
                        window
                    }
                };
                let body = value.to_string();
                std::thread::sleep(Duration::from_millis(if self.fork && final_read {
                    450
                } else {
                    180
                }));
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                if final_read {
                    return requests;
                }
            }
        });
        (base, server)
    }

    fn replay(self, cx: &mut TestAppContext) {
        let (view, cx) = setup(cx);
        let (base, server) = self.serve();
        let selector = if self.fork {
            view.update(cx, |app, cx| {
                let mut source = computer_source(app, base, true);
                source.host = Some("xps14".into());
                app.open_local_chat(source, Some("Source draft".into()), cx);
                app.session.transcript = vec![entry(3, Role::Assistant, ANSWER)];
            });
            open_menu(&view, cx, 3);
            "msg-fork"
        } else {
            view.update(cx, |app, cx| {
                let mut source = computer_source(app, base, true);
                source.host = Some("xps14".into());
                source.cwd = Some("/projects/jcode-mobile".into());
                source.message_count = Some(40);
                app.synced.sessions = vec![source];
                app.new_tab(cx);
            });
            "recent-dir-0"
        };
        view.update(cx, |app, _| app.offline = false);
        draw(cx);
        let at = cx.debug_bounds(selector).expect("shortcut not on screen").center();
        let start = Instant::now();
        touch(cx, TouchPhase::Started, at);
        let press = start.elapsed();
        touch(cx, TouchPhase::Ended, at);
        let editor = start.elapsed();
        // A composer under "Opening session" is not a visible destination.
        // The fixture returns identity and history in the same live window,
        // so check both draws: touch-up and the confirmed child below.
        let repo_visible = |cx: &mut VisualTestContext| {
            cx.debug_bounds("composer-input").is_some()
                && cx.debug_bounds("start-suggestions").is_none()
                && cx.debug_bounds("loading-screen").is_none()
                && (cx.debug_bounds("pending-location").is_some() || cx.debug_bounds("location").is_some())
        };
        let destination = !self.fork && repo_visible(cx);
        view.read_with(cx, |app, _| {
            assert_eq!(app.session.computer_draft.as_deref(), Some("xps14"))
        });
        loop {
            cx.dispatcher.run_until_parked();
            if view.read_with(cx, |app, _| app.has_local_history(app.active_tab)) {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(17),
                "missing first history"
            );
            // Real HTTP already occupies wall time. Advance only the simulated
            // wait in between requests on GPUI's deterministic dispatcher.
            let tick = Duration::from_millis(5);
            std::thread::sleep(tick);
            cx.executor().advance_clock(tick);
        }
        draw(cx);
        let ready = start.elapsed();
        if !self.fork {
            assert!(repo_visible(cx));
            let shown = if destination { editor } else { ready };
            eprintln!("repo_destination first_frame={destination} visible_ms={:.2}", shown.as_secs_f64() * 1000.);
        }
        view.update(cx, |app, _| {
            assert_eq!(app.session.session_id.as_deref(), Some("child"));
            assert!(app.local_chat_ready(&app.session));
            assert_eq!(
                app.session.transcript.first().map(|m| m.text.as_str()),
                self.fork.then_some(ANSWER)
            );
            app.offline = true;
        });
        let requests = server.join().unwrap();
        eprintln!(
            "shortcut_replay fork={} claim_ms={} publish_ms={} requests={requests} press_ms={:.2} editor_ms={:.2} ready_ms={}",
            self.fork,
            self.claim_ms,
            self.publish_ms,
            press.as_secs_f64() * 1000.,
            editor.as_secs_f64() * 1000.,
            ready.as_millis()
        );
    }
}

#[gpui::test]
#[ignore = "paced Common repos replay, not iPhone screen or keyboard latency"]
fn benchmark_repo_destination(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    for _ in 0..5 {
        Scenario { fork: false, claim_ms: 330, publish_ms: 400 }.replay(cx);
    }
    cx.executor().forbid_parking();
}

#[gpui::test]
#[ignore = "paced HTTP and GPUI taps, not device/network timings"]
fn benchmark_computer_shortcuts(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    for (fork, claim_ms, publish_ms) in [
        (false, 330, 400),
        (true, 4486, 2700),
        (false, 200, 400),
        (true, 200, 2700),
    ] {
        Scenario {
            fork,
            claim_ms,
            publish_ms,
        }
        .replay(cx);
    }
    cx.executor().forbid_parking();
}
