//! Explicit text only. No SDK commands, computer messages, copies, streams or
//! retries. Drop a ticket if any local generation changed during preflight.
use super::*;

#[derive(Debug, PartialEq, Eq)]
pub enum SendOutcome {
    /// Exact durable receipt. Continue polling for the authoritative transcript.
    Accepted,
    /// No request was made, or the gateway definitively refused admission.
    Rejected(String),
    /// Keep the draft. Only a later exact turn ID can establish acceptance.
    Uncertain,
}

/// One short-lived, non-cloneable dispatch permit. Not a reservation: a
/// concurrent sender is still fenced by the gateway's atomic revision check.
pub struct PreparedSend {
    view: Arc<View>,
    generation: u64,
    auth: Authorization,
    revision: String,
    content: String,
    turn_id: String,
    checked: (SystemTime, Instant),
}

impl fmt::Debug for PreparedSend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PreparedSend")
    }
}

impl Fence {
    fn allows(&self, generation: u64) -> bool {
        self.generation == generation && !self.posting && self.unconfirmed.is_none()
    }
}

/// Recheck the selected account, capability, provider, committed revision and
/// relay. The caller must also rule out local deliveries and recheck login,
/// tab and draft generations before consuming the permit on a worker thread.
pub fn prepare_send(
    account: &Account,
    expected: &Snapshot,
    content: &str,
) -> std::result::Result<PreparedSend, String> {
    let content = content.trim();
    if content.is_empty() || content.len() > 200_000 {
        return Err("Enter a text message up to 200,000 bytes.".into());
    }
    expected
        .proof(account, &expected.session_id)
        .and_then(|proof| proof.prepare(expected, content))
        .map_err(|e| e.message)
}

impl Proof {
    fn prepare(&self, expected: &Snapshot, content: &str) -> Result<PreparedSend> {
        let view = &self.view;
        let provider = self.ready_provider.ok_or_else(|| fatal(CHANGED))?;
        let revision = self.revision.as_ref().ok_or_else(|| fatal(CHANGED))?;
        let matches = |s: &Snapshot| {
            s.ready() && s.slot() == Some(provider) && s.revision.as_ref() == Some(revision) && s.cursor == self.cursor
        };
        if !matches(expected) || !view.fence.lock().unwrap().allows(self.generation) {
            return Err(fatal(CHANGED));
        }
        if !view.gateway.enabled(&view.account)? {
            return Err(fatal(UNSUPPORTED));
        }
        let capabilities = view.capable()?;
        // A viewer's provider can differ from the current committed provider.
        // Never choose a fallback slot, change tenants or upload a login.
        let grant = view.gateway.authorize(&view.account.api_key, Some(provider), Some(&self.auth.grant.tenant))?;
        let current = view.snapshot(&grant, Some(self))?;
        if !matches(&current) {
            return Err(fatal(CHANGED));
        }
        // Last network operation before the UI's final local checks. Neither a
        // slow metadata read nor a suspended app gets a fresh dispatch window.
        let checked = (SystemTime::now(), Instant::now());
        if !view.relay_offline()? || !view.fence.lock().unwrap().allows(self.generation) {
            return Err(fatal(CHANGED));
        }
        Ok(PreparedSend {
            view: view.clone(),
            generation: self.generation,
            auth: Authorization { grant, capabilities },
            revision: revision.clone(),
            content: content.to_owned(),
            turn_id: Uuid::new_v4().to_string(),
            checked,
        })
    }
}

impl PreparedSend {
    /// Record before dispatch so a lost reply cannot result in a second POST.
    pub fn turn_id(&self) -> &str {
        &self.turn_id
    }

    pub fn submit(self, account: &Account) -> SendOutcome {
        const FRESH: Duration = Duration::from_secs(5);
        {
            let mut fence = self.view.fence.lock().unwrap();
            if !self.view.owns(account)
                || !fence.allows(self.generation)
                || self.auth.grant.renew_at <= Instant::now()
                || self.checked.1.elapsed() >= FRESH
                || !self.checked.0.elapsed().is_ok_and(|age| age < FRESH)
            {
                return SendOutcome::Rejected(CHANGED.into());
            }
            fence.generation += 1;
            fence.posting = true;
            fence.unconfirmed = Some(self.turn_id.clone());
        }
        let outcome = self.post();
        let mut fence = self.view.fence.lock().unwrap();
        fence.posting = false;
        if matches!(outcome, SendOutcome::Rejected(_)) {
            fence.unconfirmed = None;
        }
        outcome
    }

    fn post(&self) -> SendOutcome {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Receipt {
            session_id: String,
            tenant_id: String,
            turn_id: String,
        }
        let Ok(auth) = bearer(&self.view.account.api_key) else {
            return SendOutcome::Rejected(CHANGED.into());
        };
        // Start on a fresh connection. No stale pooled socket replay, shared
        // account state, proxy or redirect may carry this request a second time.
        let config = agent_config();
        #[cfg(any(test, all(feature = "continuity-loopback-test", debug_assertions, target_os = "linux")))]
        let config = config.https_only(self.view.gateway.loopback.is_none());
        let agent: ureq::Agent = config.build().into();
        let post = agent
            .post(self.view.gateway.url("/v1/mobile/native-turn"))
            .header(GRANT, self.auth.grant.header.clone())
            .header("Authorization", auth)
            .header("X-Jcode-Turn-Id", self.turn_id.as_str());
        let request = serde_json::json!({
            "session_id": self.view.id,
            "revision": self.revision,
            "content": self.content,
        });
        let response = match self.view.gateway.github_for_turn(&self.auth.capabilities, &self.view.account.api_key) {
            Some(login) => send_linked_turn(post, CAPABILITY, login, request),
            None => post
                .header("X-Jcode-Capabilities", CAPABILITY)
                .header("Cache-Control", "no-store")
                .send_json(request),
        };
        let Ok(response) = response else { return SendOutcome::Uncertain };
        match response.status().as_u16() {
            202 => match read::<Receipt>(response, 202, SMALL) {
                Ok(r)
                    if r.session_id == self.view.id
                        && r.tenant_id == self.auth.grant.tenant
                        && r.turn_id == self.turn_id =>
                {
                    SendOutcome::Accepted
                }
                _ => SendOutcome::Uncertain,
            },
            409 => SendOutcome::Rejected(CHANGED.into()),
            code @ (400 | 401 | 403 | 404 | 413 | 422 | 429) => SendOutcome::Rejected(http_error(code).message),
            _ => SendOutcome::Uncertain,
        }
    }
}
