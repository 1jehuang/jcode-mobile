# Mobile cloud runtime boundary

Mobile cloud inference must run in the shared Jcode serverless runtime, not in
an account's persistent cloud VM. The VM is an interim workspace execution
environment while the replacement kernel-backed environments are developed.

## Transitional connection

```mermaid
flowchart LR
    Phone[Mobile app] -->|Pinned SSH, harness frames| Relay[Cloud workspace protocol relay]
    Relay -->|HTTPS, tenant grant| Runtime[Shared serverless agent runtime]
    Runtime -->|Tenant BYOK| Model[Model provider]
    Runtime -->|Reverse execution protocol| Worker[Cloud workspace worker]
    Worker --> Files[Workspace files and tools]
```

`cloud_ssh::REMOTE_COMMAND` explicitly launches
`jcode --no-update --serverless api --stdio --require-serverless-context`.
The flag is mandatory regardless
of the machine's configuration defaults. There is no retry using a local
inference command if serverless authentication or startup fails. Before marking
a cloud connection ready or sending queued messages, mobile checks the attached
session's `RuntimeInfo` and requires provider `serverless`. An older companion,
missing identity, another session's identity, or a local provider fails closed.
Custom/paired computer connections retain their existing behavior.

The `--require-serverless-context` flag also acts as a companion version guard:
older binaries reject it before opening a relay that could drop conversation
history. A context-capable relay must verify the gateway's context capability
before submitting a turn. It also requires `turns.cancel.v1`: explicit Stop is
forwarded using a unique turn token and clears the stopped turn's recovery
checkpoint. Disconnecting the phone alone does not cancel a durable cloud turn.
Upgrade the companion and shared runtime together.

The companion CLI must wait for serverless authentication before opening the API
bridge. Gateway-backed turns attach a reverse workspace worker before inference.
Queued mobile create, message, and local-to-cloud transfer commands must likewise
invoke `jcode --serverless run`, never plain `jcode run`. The computer-local
continuation runner is separate and must not be migrated to cloud implicitly.

## What this does not claim

This is not yet a VM-free mobile connection. SSH, the harness protocol relay,
legacy session metadata/transcript synchronization, and the workspace still use
the account's VM. This change does not destroy VMs, move files, migrate historical
sessions between accounts, or implement the future kernel-backed pool. Existing
sessions with explicit model/account pins that the gateway cannot represent are
blocked without changing those pins or silently billing a different account.
Removing the relay requires a directly authenticated mobile harness endpoint on the shared
runtime, with session discovery, streaming, cancellation, attachments, and model
selection parity. Do not replace that requirement with a fabricated hostname or
a silent local fallback.

Mobile and the companion CLI changes must be deployed together. Building the
mobile core does not update the companion on existing cloud machines, and a Git
commit does not publish a TestFlight or Android build. Old companions must report
an upgrade/error rather than run inference on the VM.

## Rollout compatibility gate

Before publishing a mobile build, run:

```sh
python3 scripts/cloud-runtime-readiness.py
python3 scripts/cloud-runtime-readiness.py --companion /path/to/candidate/jcode
```

This performs only a public health GET and, optionally, a local CLI help check.
It never wakes a VM, starts a session, uploads credentials, or runs inference.
A nonzero exit blocks rollout when the gateway lacks native context or explicit
Stop support, or the companion lacks the guarded launcher flag. A successful
result proves protocol compatibility, not a deployed mobile inference round trip.
Upgrade the shared runtime first, then cloud companions, then the mobile app.
Retain existing VMs and session state throughout this transition.

## Regression checks

- `python3 scripts/cloud-runtime-readiness-test.py`

- `justrust check -p jcode-mobile-core`
- `justrust test -p jcode-mobile-core --lib`
- Launcher tests run the actual production shell command against an isolated fake
  executable and verify both the explicit flag and failure exit propagation.
- Pinned local SSH fixtures exercise independent API channels with the same
  serverless launcher. They are not proof of a deployed inference round trip.
- Runtime identity tests reject local providers, absent identity, and wrong
  session identity, even if the model display name says "serverless".
- Companion tests cover queued cloud command routing, serverless API startup,
  and reverse execution worker readiness and lifetime.
