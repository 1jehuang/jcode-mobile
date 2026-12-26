//! Read a native chat in place. All operations are blocking, for a background
//! executor. Keep the latest snapshot (after taking `history`) only for that
//! account, login and tab. Check those generations again before applying a
//! result or dispatching a prepared message. No SDK attachment or fallback.
use super::*;
use crate::mobile_sync::native_session_id;
use crate::{ApiEvent, ExecutionEnvironment};
use std::fmt;
use uuid::Uuid;

mod send;
pub use send::{PreparedSend, SendOutcome, prepare_send};
#[cfg(all(feature = "continuity-loopback-test", debug_assertions, target_os = "linux"))]
mod fixture;
#[cfg(all(feature = "continuity-loopback-test", debug_assertions, target_os = "linux"))]
pub use fixture::install_test_loopback;
#[cfg(all(feature = "continuity-loopback-test", debug_assertions, target_os = "linux"))]
pub(super) use fixture::test_ports;
#[cfg(test)]
mod tests;

const CAPABILITY: &str = "native.continuity.v1";
const GRANT: &str = "X-Jcode-Tenant-Grant";
const LIMIT: u64 = 32 * 1024 * 1024;
const CHANGED: &str = "This chat changed or is busy. Refresh it before sending.";
const UNSUPPORTED: &str = "This chat isn't available for serverless continuation.";

/// A local prerequisite, not authorization. Health and a verified tenant grant
/// are required even to view a session. Never forward a custom server's key.
pub fn eligible(account: &Account) -> bool {
    #[cfg(all(feature = "continuity-loopback-test", debug_assertions, target_os = "linux"))]
    if test_ports(account).is_some() {
        return true;
    }
    production(account) && bearer(&account.api_key).is_ok()
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Active,
    Ready,
    #[default]
    Blocked,
}

/// `history` is absent for an unchanged cursor or a blocked session. Neither
/// means to clear the prior transcript or replace it with a laptop upload.
#[derive(Clone, Default, Deserialize)]
pub struct Snapshot {
    pub tenant_id: String,
    pub session_id: String,
    pub state: State,
    pub active_turn_id: Option<String>,
    /// The gateway's active turn, not the time this view was refreshed.
    #[serde(default, deserialize_with = "crate::timing::optional_start_ms")]
    pub active_turn_started_at_ms: Option<u64>,
    pub failed_turn_id: Option<String>,
    pub revision: Option<String>,
    pub provider: Option<String>,
    pub reason: Option<String>,
    pub history: Option<ApiEvent>,
    pub cursor: Option<String>,
    #[serde(default, deserialize_with = "crate::environments::snapshot")]
    pub execution_environments: Option<Vec<ExecutionEnvironment>>,
    // Neither wire data nor an unverified display fixture can issue a lease.
    #[serde(skip)]
    proof: Option<Arc<Proof>>,
}

impl fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Snapshot").field("state", &self.state).finish_non_exhaustive()
    }
}

fn valid_uuid(id: &str) -> bool {
    id.len() == 36 && Uuid::parse_str(id).is_ok_and(|u| !u.is_nil())
}

impl Snapshot {
    fn slot(&self) -> Option<Provider> {
        match self.provider.as_deref()? {
            "openai" => Some(Provider::Openai),
            "anthropic" => Some(Provider::Anthropic),
            _ => None,
        }
    }

    /// Gateway readiness only. The relay and local delivery fences are separate.
    pub fn ready(&self) -> bool {
        self.state == State::Ready
            && self.active_turn_id.is_none()
            && self.failed_turn_id.is_none()
            && self.reason.is_none()
            && self.revision.as_deref().is_some_and(valid_uuid)
            && self.slot().is_some()
    }

    /// Never match content, a newer revision, a blocked reason, or elapsed time.
    pub fn confirms(&self, turn_id: &str) -> bool {
        valid_uuid(turn_id)
            && (self.revision.as_deref() == Some(turn_id)
                || self.state == State::Active && self.active_turn_id.as_deref() == Some(turn_id))
    }

    /// For failure display only. A lost tool outcome must not unlock a retry.
    pub fn failed(&self, turn_id: &str) -> bool {
        self.state == State::Blocked && valid_uuid(turn_id) && self.failed_turn_id.as_deref() == Some(turn_id)
    }

    fn proof(&self, account: &Account, id: &str) -> Result<&Proof> {
        self.proof
            .as_deref()
            .filter(|proof| {
                proof.view.owns(account)
                    && proof.view.id == id
                    && self.session_id == id
                    && self.tenant_id == proof.auth.grant.tenant
                    && self.cursor == proof.cursor
                    && self.revision == proof.revision
                    && self.active_turn_id == proof.active_turn_id
            })
            .ok_or_else(|| fatal(CHANGED))
    }

    fn valid(&self, tenant: &str, id: &str, known: Option<&Proof>) -> bool {
        if self.tenant_id != tenant
            || self.session_id != id
            || self.provider.is_some() && self.slot().is_none()
            || self.revision.as_deref().is_some_and(|v| !valid_uuid(v))
            || self
                .cursor
                .as_deref()
                .is_some_and(|c| c.len() != 64 || !c.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
        {
            return false;
        }
        if self.state == State::Blocked {
            return self.active_turn_id.is_none()
                && self.history.is_none()
                && self.cursor.is_none()
                && self.failed_turn_id.as_deref().is_none_or(|v| valid_uuid(v) && Some(v) != self.revision.as_deref())
                && matches!(
                    self.reason.as_deref(),
                    None | Some("legacy" | "failed" | "unknown_outcome" | "interrupted" | "handoff" | "unsupported")
                );
        }
        if self.failed_turn_id.is_some()
            || self.reason.is_some()
            || match self.state {
                State::Ready => self.active_turn_id.is_some(),
                State::Active => {
                    !self.active_turn_id.as_deref().is_some_and(valid_uuid) || self.active_turn_id == self.revision
                }
                State::Blocked => unreachable!(),
            }
        {
            return false;
        }
        match &self.history {
            Some(ApiEvent::History { session_id, messages, .. }) => {
                session_id == id && messages.len() <= 4096 && (self.state != State::Active || !messages.is_empty())
            }
            // The validator includes the active and committed IDs. An omitted
            // History must not smuggle in a different turn's receipt.
            None => {
                self.cursor.is_some()
                    && known.is_some_and(|p| {
                        self.cursor == p.cursor
                            && self.revision == p.revision
                            && self.active_turn_id == p.active_turn_id
                    })
            }
            _ => false,
        }
    }
}

// The view belongs to a single tab, never a global session ID or grant cache.
// A replacement read invalidates older results and unspent preflights. The UI
// additionally fences login, tab, draft and outstanding computer commands.
#[derive(Default)]
struct Fence {
    generation: u64,
    posting: bool,
    unconfirmed: Option<String>,
}

struct View {
    gateway: Gateway,
    account: Account,
    id: String,
    fence: Mutex<Fence>,
}

struct ReadGrant {
    grant: Grant,
    started: SystemTime,
}

impl ReadGrant {
    fn fresh(&self) -> bool {
        // Monotonic time can pause in the background. Recheck presence and
        // account authorization regularly, including after rollback or sleep.
        self.grant.renew_at > Instant::now() && self.started.elapsed().is_ok_and(|age| age < Duration::from_secs(120))
    }
}

struct Proof {
    view: Arc<View>,
    auth: Arc<ReadGrant>,
    generation: u64,
    cursor: Option<String>,
    revision: Option<String>,
    active_turn_id: Option<String>,
    ready_provider: Option<Provider>,
}

impl View {
    fn new(account: &Account, id: &str, gateway: Gateway) -> Result<Arc<Self>> {
        #[cfg(all(feature = "continuity-loopback-test", debug_assertions, target_os = "linux"))]
        let gateway = match test_ports(account) {
            Some(ports) => gateway.for_test_ports(ports),
            None => gateway,
        };
        if !gateway.account_origin(account) || !eligible(account) || !native_session_id(id) {
            return Err(fatal(UNSUPPORTED));
        }
        Ok(Arc::new(Self { gateway, account: account.clone(), id: id.to_owned(), fence: Mutex::default() }))
    }

    fn owns(&self, account: &Account) -> bool {
        self.account.api_key == account.api_key && self.account.api_base == account.api_base
    }

    fn capable(&self) -> Result<TurnCapabilities> {
        self.gateway.capabilities(&[CAPABILITY], UNSUPPORTED)
    }

    // Unlike the backwards-compatible list, this exact read has no default
    // for either heartbeat field. Missing presence is not proof of absence.
    fn relay_offline(&self) -> Result<bool> {
        #[derive(Deserialize)]
        struct Metadata {
            session: Presence,
        }
        #[derive(Deserialize)]
        struct Presence {
            session_id: String,
            source: String,
            runtime: Option<String>,
            live: bool,
            busy: bool,
            pending_delivery: Option<bool>,
        }
        let path = format!("/mobile/sessions/{}?metadata=1&limit=1&after_seq=-1", self.id);
        let response = self
            .gateway
            .agent
            .get(self.gateway.api_url(&path))
            .header("Authorization", bearer(&self.account.api_key)?)
            .header("Cache-Control", "no-cache, no-store")
            .call()
            .map_err(unreachable)?;
        let Metadata { session } = read(response, 200, 1024 * 1024)?;
        if session.session_id != self.id
            || session.source != "local"
            || session.runtime.as_deref() != Some("serverless")
        {
            return Err(fatal(UNSUPPORTED));
        }
        Ok(!session.live && !session.busy && session.pending_delivery == Some(false))
    }

    fn snapshot(&self, grant: &Grant, known: Option<&Proof>) -> Result<Snapshot> {
        let path = format!("/v1/sessions/{}/continuity", self.id);
        let mut request = self
            .gateway
            .agent
            .get(self.gateway.url(&path))
            .header(GRANT, grant.header.clone())
            .header("Cache-Control", "no-cache, no-store")
            .header("X-Jcode-Continuity-View", "mobile")
            .header("X-Jcode-Phone-Tool-Intents", "1")
            .header("X-Jcode-Phone-Tool-Metrics", "1");
        if let Some(cursor) = known.and_then(|p| p.cursor.as_deref()) {
            request = request.header("X-Jcode-Continuity-Known", cursor);
        }
        let snapshot: Snapshot = read(request.call().map_err(unreachable)?, 200, LIMIT)?;
        if !snapshot.valid(&grant.tenant, &self.id, known) {
            return Err(fatal(INVALID));
        }
        Ok(snapshot)
    }

    fn refresh(self: &Arc<Self>, previous: Option<&Proof>) -> Result<Snapshot> {
        let generation = {
            let mut fence = self.fence.lock().unwrap();
            if fence.posting {
                return Err(fatal(CHANGED));
            }
            fence.generation += 1;
            fence.generation
        };
        let auth = match previous {
            Some(p) if p.auth.fresh() => p.auth.clone(),
            _ => {
                self.relay_offline()?; // Live and pending chats can still be viewed.
                self.capable()?;
                let tenant = previous.map(|p| p.auth.grant.tenant.as_str());
                let started = SystemTime::now();
                // A signed account grant is enough to read. A provider login in
                // the vault is required separately, only before a new turn.
                let (grant, _) = self.gateway.exchange(&self.account.api_key, Provider::Anthropic, tenant)?;
                if grant.tenant == "local"
                    || grant.tenant.len() > 128
                    || !grant.tenant.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                {
                    return Err(fatal(INVALID));
                }
                Arc::new(ReadGrant { grant, started })
            }
        };
        let mut snapshot = self.snapshot(&auth.grant, previous)?;
        let mut fence = self.fence.lock().unwrap();
        if fence.generation != generation {
            return Err(fatal(CHANGED));
        }
        if fence.unconfirmed.as_deref().is_some_and(|id| snapshot.confirms(id)) {
            fence.unconfirmed = None;
        }
        snapshot.proof = Some(Arc::new(Proof {
            view: self.clone(),
            auth,
            generation,
            cursor: snapshot.cursor.clone(),
            revision: snapshot.revision.clone(),
            active_turn_id: snapshot.active_turn_id.clone(),
            ready_provider: if snapshot.ready() { snapshot.slot() } else { None },
        }));
        Ok(snapshot)
    }
}

/// Poll, optionally reusing this tab's authenticated cursor and short-lived
/// grant. A failed or superseded read never downgrades to a relay transcript.
pub fn refresh(account: &Account, id: &str, known: Option<&Snapshot>) -> std::result::Result<Snapshot, String> {
    match known {
        Some(snapshot) => snapshot.proof(account, id).and_then(|p| p.view.refresh(Some(p))),
        None => View::new(account, id, Gateway::for_connection(&crate::Config::cloud(account.clone())))
            .and_then(|view| view.refresh(None)),
    }
    .map_err(|e| e.message)
}
