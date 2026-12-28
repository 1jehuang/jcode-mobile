//! One best-effort read for the visible, attached chat. Direct turns already
//! stream facts. The VM can also change routes while a tool is running.
use super::*;
use crate::{ServingRoute, SessionApiCost, serving};
use jcode_sdk::{ApiRequest, RuntimeCommand};

const INTERVAL: Duration = Duration::from_secs(5);

#[derive(PartialEq)]
struct Snapshot {
    route: ServingRoute,
    environments: Option<Vec<crate::ExecutionEnvironment>>,
}

impl Snapshot {
    fn from_vm(event: ApiEvent, sid: &str) -> Option<Self> {
        let ApiEvent::RuntimeCommandResult {
            command: RuntimeCommand::Info,
            session_id,
            mut data,
            ..
        } = event
        else {
            return None;
        };
        if session_id != sid || data.get("session_id")?.as_str()? != sid || !data.get("mobile_session")?.as_bool()? {
            return None;
        }
        let route = ServingRoute {
            provider: data["provider"].as_str().and_then(serving::provider),
            model: data["model"].as_str().and_then(serving::model),
            auth_method: data["auth_method"].as_str().and_then(serving::method),
            selected_auth_method: None,
            selected_account_masked_email: None,
            session_api_cost: SessionApiCost::parse(&data["session_api_cost"]),
            reasoning_effort: None,
        };
        let environments = data
            .get_mut("execution_environments")
            .and_then(|rows| crate::environments::snapshot(rows.take()).ok().flatten());
        Some(Self { route, environments })
    }
}

pub(super) struct Poll {
    direct: bool,
    next: Instant,
    pending: Option<Receiver<Option<ApiEvent>>>,
    invalidated: bool,
    previous: Option<Snapshot>,
    unsupported: bool,
}

impl Poll {
    pub(super) fn new(direct: bool) -> Self {
        // Direct attachment already included the snapshot.
        let next = if direct {
            Instant::now() + INTERVAL
        } else {
            Instant::now()
        };
        Self {
            direct,
            next,
            pending: None,
            invalidated: false,
            previous: None,
            unsupported: false,
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.invalidated = self.pending.is_some();
        self.previous = None;
        self.next = if self.direct {
            Instant::now() + INTERVAL
        } else {
            Instant::now()
        };
    }

    pub(super) fn tick(&mut self, client: &JcodeClient, sid: &str, busy: bool, emit: &dyn Fn(ConnectionOutput)) {
        if self.unsupported {
            return;
        }
        if let Some(pending) = &self.pending {
            let reply = match pending.try_recv() {
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => None,
                Ok(reply) => reply,
            };
            self.pending = None;
            if !std::mem::take(&mut self.invalidated)
                && let Some(event) = reply
            {
                // Passive errors never become failed turns. Only an explicit
                // rejection or a generic Info result implies a legacy daemon.
                if let ApiEvent::Error { code, .. } = event {
                    use jcode_sdk::api::ErrorCode::{InvalidRequest, UnknownRequest};
                    self.unsupported = matches!(code, InvalidRequest | UnknownRequest);
                } else if !self.direct {
                    // Direct Cloud publishes its checked facts via the lease.
                    if matches!(&event, ApiEvent::RuntimeCommandResult { command: RuntimeCommand::Info, data, .. }
                        if data.get("mobile_session").is_none())
                    {
                        self.unsupported = true;
                    } else if let Some(snapshot) = Snapshot::from_vm(event, sid)
                        && self.previous.as_ref() != Some(&snapshot)
                    {
                        emit(ConnectionOutput::ServingRoute {
                            session_id: sid.into(),
                            route: snapshot.route.clone(),
                        });
                        if let Some(rows) = &snapshot.environments {
                            emit(ConnectionOutput::ExecutionEnvironments {
                                session_id: sid.into(),
                                environments: rows.clone(),
                            });
                        }
                        self.previous = Some(snapshot);
                    }
                }
            }
        }
        if self.unsupported || (self.direct && busy) || Instant::now() < self.next {
            return;
        }
        self.next = Instant::now() + if busy { Duration::from_secs(2) } else { INTERVAL };
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        let request = ApiRequest::RuntimeCommand {
            session_id: sid.into(),
            command: RuntimeCommand::Info,
            args: if self.direct {
                vec![]
            } else {
                vec!["mobile_session".into()]
            },
        };
        let client = client.clone();
        std::thread::spawn(move || {
            let _ = tx.send(client.request(request).ok().map(|f| f.event));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn vm_only_accepts_the_requested_sessions_opt_in_display_snapshot() {
        let data = json!({"mobile_session":true, "session_id":"vm", "provider":"openai",
            "model":"gpt-live", "auth_method":"api_key", "session_api_cost":{"nanos":"31250000"},
            "execution_environments":[{"kind":"device", "name":"desk", "state":"busy"}]});
        let info = |sid: &str, data| ApiEvent::RuntimeCommandResult {
            command: RuntimeCommand::Info,
            session_id: sid.into(),
            data,
            message: "ignored".into(),
        };
        assert!(Snapshot::from_vm(info("other", data.clone()), "vm").is_none());
        assert!(Snapshot::from_vm(info("other", data.clone()), "other").is_none());
        assert!(Snapshot::from_vm(info("vm", json!({"session_id":"vm"})), "vm").is_none());
        let facts = Snapshot::from_vm(info("vm", data), "vm").unwrap();
        assert_eq!(facts.route.provider, Some("openai"));
        assert_eq!(facts.route.session_api_cost.unwrap().nanos, 31_250_000);
        assert_eq!(facts.environments.unwrap()[0].name, "desk");
    }
}
