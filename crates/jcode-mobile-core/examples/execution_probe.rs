//! Opt-in operator test for the real mobile connection. Creates one empty
//! on-demand session, never uses a VM and never sends a message. Run with a
//! disposable XDG_CACHE_HOME to keep the probe out of the app's recent list.
use jcode_mobile_core::{
    ApiEvent, Config, Connection, ConnectionOutput, ConnectionPhase, Request, Workspace, cloud,
};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

fn ready(rx: &Receiver<ConnectionOutput>, expected: Option<&str>) -> String {
    let start = Instant::now();
    let mut sid = None;
    let mut runtime = None;
    let mut connected = false;
    loop {
        let output = rx
            .recv_timeout(Duration::from_secs(300).saturating_sub(start.elapsed()))
            .expect("open timed out");
        match output {
            ConnectionOutput::Phase(ConnectionPhase::Failed { reason }) => {
                panic!("workspace failed: {reason}")
            }
            ConnectionOutput::Phase(ConnectionPhase::Connected) => connected = true,
            ConnectionOutput::Event(ApiEvent::Attached { session }) => {
                assert!(cloud::is_execution_session(&session.session_id));
                assert!(expected.is_none_or(|id| session.session_id == id));
                assert!(session.working_dir.as_deref() == Some("/home/jcode"));
                sid = Some(session.session_id);
            }
            ConnectionOutput::Event(ApiEvent::RuntimeInfo {
                session_id,
                provider,
                routes,
                ..
            }) => {
                assert!(provider.as_deref() == Some("serverless"));
                assert!(!routes.is_empty());
                runtime = Some((session_id, routes.len()));
            }
            ConnectionOutput::Event(ApiEvent::History { session_id, .. }) if connected => {
                let (verified, routes) = runtime.expect("missing verified runtime");
                assert!(sid.as_deref() == Some(&session_id) && verified == session_id);
                println!(
                    "attached, serverless, {routes} routes, history in {:.1}s",
                    start.elapsed().as_secs_f32()
                );
                return session_id;
            }
            _ => {}
        }
    }
}

fn main() {
    assert!(std::env::args().nth(1).as_deref() == Some("--confirm-create"));
    assert!(
        std::env::var_os("XDG_CACHE_HOME").is_some(),
        "set a disposable XDG_CACHE_HOME"
    );
    let account = cloud::account_from_jcode_config().expect("sign in to the CLI first");
    let mut config = Config::cloud(account);
    config.workspace = Workspace::Execution;
    config.max_reconnect_attempts = Some(0);
    let (first, rx) = Connection::start_with_channel(config.clone(), None);
    let sid = ready(&rx, None);
    let (second, events) = Connection::start_with_channel(config, Some(sid.clone()));
    ready(&events, Some(&sid));
    second.stop();
    println!("same device reopened the exact session");
    let start = Instant::now();
    loop {
        match rx
            .recv_timeout(Duration::from_secs(150).saturating_sub(start.elapsed()))
            .expect("no sleep")
        {
            ConnectionOutput::Phase(ConnectionPhase::Sleeping) => break,
            ConnectionOutput::Phase(
                ConnectionPhase::Failed { .. } | ConnectionPhase::Disconnected,
            ) => panic!("unexpected disconnect"),
            _ => {}
        }
    }
    println!("idle transport released, waiting for the unmodified guest timeout");
    first.wake();
    first.send(|id| Request::ListSessions { id });
    let start = Instant::now();
    while let Some(left) = Duration::from_secs(240).checked_sub(start.elapsed()) {
        match rx.recv_timeout(left) {
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break,
            Err(_) | Ok(ConnectionOutput::Phase(_)) => {
                panic!("passive probe changed the sleeping link")
            }
            _ => {}
        }
    }
    first.resume();
    ready(&rx, Some(&sid));
    first.stop();
    println!("cold wake preserved session identity and home");
}
