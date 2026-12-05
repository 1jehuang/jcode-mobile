# Routed account identity

The composer account pill uses only `SessionState.account_masked_email`, received from the serving session's harness `RuntimeInfo` / `ModelInfo` events. It never reads the Jcode Cloud login email or interprets `account_label` as an email.

Upstream flow: the provider's `active_oauth_account_email()` identifies the effective credential, the daemon masks its local part before serializing `provider_oauth_masked_email`, and the harness forwards that value as `account_masked_email`. API-key routes and unknown identities produce no email. The existing raw `provider_oauth_email` telemetry gate remains unchanged and is not used by this UI.

The format matches desktop, for example `jeremy1@example.com` becomes `j***1@example.com`. Only that masked address is displayed, without a provider or nickname. Older daemons / harnesses, unavailable identities, and non-OAuth routes display the neutral `Account` label. Authoritative snapshots and session attachment clear stale identity rather than displaying another account's email.

## Deployment

The SDK revision pinned by `crates/jcode-mobile-core/Cargo.toml` contains the additive daemon, harness protocol, translation, and SDK changes. To display the masked address, the serving daemon and harness bridge must both run that revision (or a descendant containing those changes), and the mobile app must be rebuilt. Updating the app alone is safe but shows `Account` on older servers.

Deployment and daemon / bridge restarts require coordination. No daemon was activated or restarted as part of this implementation.
