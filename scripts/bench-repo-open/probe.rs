    // Inserted only into the archived cloud_ssh::tests module by measure.sh.
    #[test]
    #[ignore = "synthetic SSH foreground timing, hosted Linux only"]
    fn measure_spare_handoff_loopback() {
        fn snapshot(counts: &Counts) -> Value {
            let [auth, channels, execs, hellos, pings, closes] = [
                &counts.authenticated, &counts.channels, &counts.execs,
                &counts.hellos, &counts.pings, &counts.closes,
            ].map(|count| count.load(Ordering::Relaxed));
            json!({"auth": auth, "channels": channels, "execs": execs,
                   "hellos": hellos, "pings": pings, "closes": closes})
        }

        for trial in 1..=5 {
            for case in ["blocked", "ready", "fresh"] {
                let (server, target, key) = Server::start(case == "blocked", Duration::ZERO);
                let counts = Arc::clone(&server.counts);
                let prepared = PreparedSsh::new(CloudSsh::connect(target, key).unwrap());
                match case {
                    "blocked" => {
                        prepared.refill();
                        // Wait for the API hello itself, not merely channel creation.
                        wait_until(|| counts.hellos.load(Ordering::Relaxed) == 1);
                    }
                    "ready" => {
                        prepared.refill();
                        wait_until(|| prepared.0.state.lock().unwrap().spare.is_some());
                    }
                    "fresh" => {} // Authenticated SSH master, no spare requested.
                    _ => unreachable!(),
                }
                let before = snapshot(&counts);
                let initial = usize::from(case != "fresh");
                assert_eq!(before, json!({"auth": 1, "channels": initial, "execs": initial,
                                          "hellos": initial, "pings": 0, "closes": 0}));

                let start = Instant::now();
                let client = prepared.open_client().unwrap();
                let open = start.elapsed();
                client.ping().unwrap();
                let open_ping = start.elapsed();

                // Leave production automatic refill enabled. Counts at pong may
                // include another speculative channel, not another foreground open.
                let pong = snapshot(&counts);
                assert_eq!(pong["auth"], 1);
                assert_eq!(pong["pings"], 1);
                if case == "blocked" {
                    assert!(pong["hellos"].as_u64().unwrap() >= 2);
                }
                drop(client);
                drop(prepared);
                server.finish();
                eprintln!("SSH_HANDOFF_SAMPLE {}", json!({
                    "trial": trial, "case": case,
                    "open_us": open.as_micros(), "open_ping_us": open_ping.as_micros(),
                    "before": before, "pong": pong, "finished": snapshot(&counts),
                }));
            }
        }
    }
