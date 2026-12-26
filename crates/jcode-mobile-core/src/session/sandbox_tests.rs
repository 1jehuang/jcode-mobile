use super::{ConnectionOutput, ConnectionPhase as Phase, LocalIntent, SessionState};
use ConnectionOutput::{Event, Phase as Link};
use jcode_sdk::api::{ErrorCode, TurnStopReason};
use jcode_sdk::{ApiEvent as E, RuntimeCommand};
use serde_json::json;

const SID: &str = "session_exec-live";
const OTHER: &str = "session_exec-other";

fn hello() -> E {
    E::HelloOk { version: 1, server: "direct".into(), capabilities: vec!["mobile.cloud.v1".into()] }
}

fn attached(id: &str) -> E {
    E::Attached {
        session: serde_json::from_value(json!({"session_id":id, "status":"running", "working_dir":"/sandbox"}))
            .unwrap(),
    }
}

fn report(id: &str, active: bool) -> ConnectionOutput {
    Event(E::RuntimeCommandResult {
        session_id: id.into(),
        command: RuntimeCommand::Info,
        message: Default::default(),
        data: json!({"mobile_sandbox_active":active}),
    })
}

fn running() -> SessionState {
    let mut state = SessionState::default();
    state.apply(Event(hello()));
    state.apply(Event(attached(SID)));
    state.apply(Link(Phase::Connected));
    state
}

#[test]
fn joined_turn_time_is_display_only_and_cannot_cross_a_send_or_session_boundary() {
    let mut s = running();
    let started = |id: &str, at| ConnectionOutput::ActiveTurnStarted {
        session_id: id.into(), started_at_ms: at,
    };
    for invalid in [started(OTHER, 123), started(SID, 0), started(SID, u64::MAX)] {
        s.apply(invalid);
        assert_eq!(s.turn_started_at_ms(), None);
    }
    s.apply(started(SID, 123));
    s.apply(Event(E::History { session_id: SID.into(), messages: vec![], images: vec![] }));
    s.apply(started(SID, 456));
    assert_eq!(s.turn_started_at_ms(), Some(123));
    assert!(s.turn_started().is_none(), "the phone did not send this turn");
    s.apply(Link(Phase::Reconnecting { attempt: 1 }));
    s.apply(started(SID, 789));
    assert_eq!(s.turn_started_at_ms(), None);
    s.apply(Event(hello()));
    s.apply(Event(attached(SID)));
    s.apply(Link(Phase::Connected));
    s.apply(started(SID, 123));
    assert_eq!(s.turn_started_at_ms(), Some(123));
    s.apply(Event(E::TurnDone { session_id: SID.into(), pending_soft_interrupts: None }));
    s.apply(started(SID, 123));
    assert_eq!(s.turn_started_at_ms(), None);
    s.apply_intent(LocalIntent::UserSentMessage("next".into()));
    let local = s.turn_started_at_ms().unwrap();
    s.apply(started(SID, 123));
    s.apply_intent(LocalIntent::UserQueuedInterrupt("follow-up".into()));
    assert_eq!(s.turn_started_at_ms(), Some(local));
    s.apply(Event(attached(OTHER)));
    assert_eq!(s.turn_started_at_ms(), None);
}

#[test]
fn sandbox_is_display_only_for_a_live_direct_turn() {
    let mut s = running();
    s.apply_intent(LocalIntent::UserSentMessage("sandbox".into()));
    s.provider_name = Some("sandbox".into());
    s.model_name = Some("model".into());
    s.server_phase = Some("retrying".into());
    s.status_detail = Some("running tool".into());
    s.apply(Event(E::TokenUsage {
        session_id: SID.into(),
        input: 15,
        output: 8,
        cache_read_input: None,
        cache_creation_input: None,
        effective_budget: Some(1024),
    }));
    let before = s.clone();
    s.apply(report(OTHER, true));
    s.apply(Event(E::RuntimeCommandResult {
        session_id: SID.into(),
        command: RuntimeCommand::Info,
        message: Default::default(),
        data: json!({"execution_machine":"sandbox", "mobile_sandbox_active":"true"}),
    }));
    assert!(!s.sandbox_active());
    s.apply(report(SID, true));
    assert!(s.sandbox_active());
    s.apply(report(OTHER, false));
    s.apply(Event(E::TurnDone { session_id: OTHER.into(), pending_soft_interrupts: None }));
    assert!(s.sandbox_active());
    s.apply(report(SID, false));
    assert_eq!(s, before, "no phase, route, usage, transcript or notification changes");

    for inactive in [
        Link(Phase::Connecting),
        Event(E::HelloOk { version: 1, server: "persistent".into(), capabilities: vec![] }),
        Event(E::TurnDone { session_id: SID.into(), pending_soft_interrupts: None }),
        Event(attached("session_persistent")),
    ] {
        let mut s = running();
        s.apply(inactive);
        let id = s.session_id.clone().unwrap();
        let before = s.clone();
        s.apply(report(&id, true));
        assert!(!s.sandbox_active());
        assert_eq!(s, before, "an inactive report must not be cached for later");
    }
}

#[test]
fn a_typed_report_supersedes_legacy_hints_even_when_empty() {
    use crate::{EnvironmentKind, EnvironmentState, ExecutionEnvironment};
    let mut s = running();
    s.apply(report(SID, true));
    assert!(s.sandbox_active());
    let snapshot = |environments| ConnectionOutput::ExecutionEnvironments { session_id: SID.into(), environments };
    s.apply(snapshot(vec![]));
    s.apply(report(SID, true));
    assert!(!s.sandbox_active());
    assert!(s.local_turn.sandbox.is_none());
    for state in [EnvironmentState::Busy, EnvironmentState::Idle, EnvironmentState::Offline] {
        s.apply(snapshot(vec![ExecutionEnvironment { kind: EnvironmentKind::Sandbox, name: "Sandbox 1".into(), state }]));
        s.apply(report(SID, false));
        assert_eq!(s.sandbox_active(), state != EnvironmentState::Offline);
    }
}

#[test]
fn sandbox_never_survives_link_handoff_reattach_or_turn_end() {
    let mut live = running();
    live.apply(report(SID, true));
    live.apply(Event(E::TextDone { session_id: SID.into(), message_id: None }));
    live.apply(Event(E::History { session_id: SID.into(), messages: vec![], images: vec![] }));
    assert!(live.sandbox_active(), "text end and same-turn history do not end tools");

    for boundary in [
        Link(Phase::Disconnected),
        Link(Phase::Sleeping),
        Link(Phase::Connecting),
        Link(Phase::Provisioning { message: "waking".into() }),
        Link(Phase::Reconnecting { attempt: 1 }),
        Link(Phase::Failed { reason: "offline".into() }),
        Event(hello()),
        Event(attached(SID)),
        Event(attached(OTHER)),
        Event(E::MessageAccepted { session_id: SID.into() }),
        Event(E::SessionStatus { session_id: SID.into(), status: "idle".into(), pending_soft_interrupts: None }),
        Event(E::SessionStatus { session_id: SID.into(), status: "cancelled".into(), pending_soft_interrupts: None }),
        Event(E::TurnDone { session_id: SID.into(), pending_soft_interrupts: None }),
        Event(E::TurnStopped {
            session_id: SID.into(),
            reason: TurnStopReason::Interrupted,
            message: "Interrupted".into(),
            provider_stop_reason: None,
        }),
        Event(E::Error { code: ErrorCode::Internal, message: "failed".into() }),
    ] {
        let mut s = live.clone();
        s.apply(boundary.clone());
        assert!(!s.sandbox_active(), "{boundary:?}");
        s.apply(Link(Phase::Connected));
        s.apply(Event(E::SessionStatus {
            session_id: SID.into(),
            status: "running".into(),
            pending_soft_interrupts: None,
        }));
        assert!(!s.sandbox_active(), "no stale state after {boundary:?}");
    }
    for intent in [LocalIntent::UserSentMessage("next".into()), LocalIntent::ClearedConversation, LocalIntent::Reset] {
        let mut s = live.clone();
        s.apply_intent(intent);
        assert!(!s.sandbox_active());
    }
    let mut replaced = live.clone();
    replaced.connection_epoch += 1;
    assert!(!replaced.sandbox_active());
    let mut switched = live.clone();
    switched.session_id = Some(OTHER.into());
    assert!(!switched.sandbox_active());
    live.apply_synced_messages(vec![]);
    assert!(!live.sandbox_active());
}
