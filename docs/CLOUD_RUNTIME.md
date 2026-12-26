# Mobile cloud runtime boundary

Mobile cloud inference runs in the shared Jcode serverless runtime. The path
to that runtime depends on the conversation's workspace.

## Direct Cloud sessions

For a fresh Cloud chat, mobile checks enrollment with a read-only
`GET https://api.jcode.sh/v1/cloud/execution`. Only an explicit negative answer
selects the persistent workspace. Existing `session_exec-` IDs and an explicit
`Workspace::Execution` go straight to the runtime. Opening, reconnecting,
browsing the catalog and peeking at history do not admit a sandbox, register
an SSH device or start a VM. A gateway failure does not select another workspace.

```mermaid
flowchart LR
    Phone[Mobile SDK transport] -->|HTTPS metadata and SSE| Runtime[Shared serverless runtime]
    Runtime -->|Tenant BYOK| Model[Model provider]
```

The only runtime origin is `https://runtime.jcode.sh`, with proxies and redirects
disabled. `/health` must advertise `mobile.cloud.v1`, `turns.stream.v1`,
`turns.cancel.v1` and `turn_context.v1`. The account exchange at `/v1/auth/exchange`
uses empty credentials and requires an existing Anthropic or OpenAI default.
The provider used for discovery is not a model preference. When creating a
blank chat, the gateway can select a provider using the account's automatic
pool priorities and cached availability. It saves that choice and returns it
on creation and runtime checks. If it differs from the discovery grant, the
phone gets a matching grant for the same tenant **before** posting the first
prompt. This never retries a failed prompt or changes an existing chat's model.

When you skip the repo picker, the new Direct Cloud chat uses the selected
provider's current gateway default. Before the first send, `get_runtime_info`
and `list_models` report the same model the gateway will request. The phone
does not send `set_model` to confirm it: that would turn the default into an
explicit choice and disable automatic model fallback. If the provider serves
a fallback, the composer shows the model that answered.

On sign-in, foreground and after a new direct attachment, Mobile can prepare
one health check and authorization for the next blank tab. Preparation first
requires positive enrollment. It never opens a session or starts a machine.
The grant is single-use, in memory only, scoped to this login and API origin,
and eligible for at most 90 seconds. A miss runs the normal checks without
waiting for preparation. Discovery still decides the workspace on each new
automatic selection, and the attached session must still pass runtime
validation. Each connection owns its grant. Only the HTTP pool is shared.

- `/v1/mobile/cloud` accepts the SDK request without its local frame envelope and
  uses only the tenant grant. Runtime identity is checked before queued prompts.
- `/v1/mobile/turn` gets a new UUID, the grant, the transient account bearer header
  and the message including attachments. Only this runtime request gets a bearer
  header. The client does not choose or request an execution environment.
- SSE progress carries text, reasoning, tools, todo cards and interrupt receipts.
  Stop and interleave address the exact active turn. Urgent injection and
  withdrawing a queued interrupt are unavailable in v1, not silently acknowledged.
- Ordinary turns run without a sandbox. A workspace tool without a selection
  tells the agent it did not run, so the agent can call `env` with
  `action=sandbox` or explicitly switch to a shared computer and check the
  result before trying that tool. `action=list` only reports status.
  Chats reuse the same account sandbox over independent
  connections. The runtime releases each connection after 60 seconds with no
  outstanding tool calls. The guest has a further 180-second idle grace period
  and a four-hour maximum lifetime.
- Losing the link does not cancel or replay a turn. A partial stream or active
  attachment uses the read-only `/v1/sessions/{session}/turns/{turn}/result`
  lookup. An unknown outcome is shown as such, not retried as a new prompt.

### GitHub in a mobile sandbox

GitHub access is off by default. Sign in on the phone and open **Settings > GitHub**.
Create a short-lived, fine-grained personal access token on GitHub. Choose the
resource owner, **Only select repositories**, and **Contents: Read and write**
for just the repositories you trust the sandbox to work on. Leave unrelated
permissions off. Copy it and tap **Paste and connect** in Settings, never in
chat. This replaces the current token on the clipboard, not any clipboard history.
The phone checks the identity with GitHub and displays the verified username.
This does not test individual repository permissions or bypass organization
approval, protected branches or repository rules.

In a new Cloud message, ask the agent to use the sandbox, clone an authorized
repository and push a feature branch. No laptop or laptop sign-in is required.
Ordinary GitHub HTTPS and SSH-form remotes work. Commits default to the linked
username and GitHub noreply email. The integration does not sign in the GitHub
CLI or support LFS. A push request is limited to 32 MiB. If a push loses its
receipt, check the remote branch before trying again.

The phone keeps the token in the protected Jcode sign-in record. Only new
direct Cloud turns and phone continuations on a runtime advertising
`sandbox.github.v1` receive it in a private HTTPS envelope. It is not a chat
message, a model input, a history field or a Git remote. The runtime gives
the selected sandbox a temporary Git-only authorization for each shell call.
Code running in that account's sandbox can use this access while active,
including code from an untrusted checkout. A shared computer does not get it.
**Disconnect** or sign out to stop sharing with future turns. Revoke the
token on GitHub to invalidate it there, including for an ongoing turn.
Disconnecting does not remove files already cloned or undo a push.

### Tool locations below the composer

The cloud at the left of the footer identifies **serverless inference**.
It says nothing about tool access. In a new chat the hollow FrameKernel
mark means no active execution environment. A stationary frame with a core
means a connected sandbox. Tap the mark for its meaning. A named computer
or a persistent Cloud VM keeps its own label. The donut indicates general
work, connecting or refreshing, never an environment change.

When a chat reports locations, they replace the machine mark on the same
line as the runtime. They never add a line or move the editor. **Idle**
describes tools on that target, not the outcome of the turn. Tap abbreviated
states for details or the arrow to page through locations. Context and limit
readings use spare width. Tap the runtime for the full available readings.
Busy and idle sandboxes have a core. Offline sandboxes have an empty frame
and an explicit status. The sidebar summarizes one current location, preferring
busy over idle in report order. A report containing only offline locations
leaves the sidebar frame empty. A disconnected Direct Cloud link hides its
last report without erasing the chat's history.

`execution_environments` is an optional, ordered **display snapshot for one
chat**, not a capability, routing instruction, list of available machines or
request to start one. For example:

```json
{"execution_environments":[
  {"kind":"sandbox","name":"Sandbox 1","state":"idle"},
  {"kind":"device","name":"xps14","state":"busy"}
]}
```

Direct Cloud reads it beside the create/attach event on a verified link, on
SSE progress (including activity-only frames), on recovered `202` progress and
in a successful turn result. Only the read-only result GET opts in with
`X-Jcode-Execution-Environments: 1`. A later snapshot replaces the earlier one,
including `[]` for no usage. Omitted or wholly invalid metadata leaves the
previous snapshot alone. Mobile checks the first 32 entries, keeps the first
valid occurrence of each kind and name, and never extracts locations from
model text, tool results or history. Completion, interruption and disconnection
settle busy indicators. Clearing or replacing the chat retires its locations.

For computer sync the same array is optional inside **live serverless**
`context`. Reports expire after 45 seconds without another typed snapshot.
Neither a swipe-only history read nor another computer can renew them.
On older gateways only a structured `execution_machine` value of
`"sandbox"` marks a sandbox for the current direct turn. A live synced
serverless context can also report that selection, subject to the same
heartbeat limit. This fallback cannot override a fresh typed list, even an
empty one. VM and computer labels continue to work without the extension. See the
[private comparison fixtures](RELEASE_VISUALS.md#execution-environment-previews).

## Persistent workspace connections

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

The persistent VM route remains for existing machine sessions, explicitly chosen
VMs and accounts without enrollment. This does not migrate files or historical
sessions. Custom deployments and paired computers keep their existing transport.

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

This checks the direct Cloud and persistent relay prerequisites using only a
public health GET and, optionally, a local CLI help check. Direct Cloud also
checks the four runtime capabilities above on every connection.
It never wakes a VM, starts a session, uploads credentials, or runs inference.
A nonzero exit blocks rollout when the gateway lacks direct Cloud, streaming,
native context, worker or explicit Stop support, or the companion lacks the
guarded launcher flag. A successful
result proves protocol compatibility, not a deployed mobile inference round trip.
Upgrade the shared runtime first, then cloud companions, then the mobile app.
Retain existing VMs and session state throughout this transition.

## Regression checks

- `justrust test --offline -p jcode-mobile-core --lib execution::tests -- --test-threads=1`
  exercises the Cloud connection and SDK with a local HTTP gateway fixture,
  synthetic credentials and no VM, sandbox or production traffic.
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
