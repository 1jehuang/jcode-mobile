# Cloud startup latency, November 6, 2026

## December 5: rejected companion launcher was retried as a dead connection

A fresh build of `startup_stages` reproduced a failed launch against the saved
cloud account. SSH authenticated in about 529 ms, but the API stream closed
before hello. Mobile discarded that authenticated master, repeated control-plane
provisioning, and failed again after about 4 seconds. Read-only, host-key-pinned
SSH confirmed that the deployed companion reported `v0.99.1-dev` and rejected
`--serverless`. The older diagnostic executable connected successfully because
it predated the guarded serverless launcher, so it was not a valid baseline for
the current app. No inference was submitted by these diagnostics.

The SSH channel pump now preserves a nonzero process exit or launch failure as
`StartupFailed`, rather than losing it as a generic stream closure. It briefly
allows exit-status to follow EOF and never exposes remote stderr, which may
contain credentials. Cloud connect propagates that error without throwing away
SSH and reprovisioning. The connection loop treats explicit startup failures as
terminal instead of adding six exponential retries. A clean stream closure or
network disconnect remains retryable. Attach/create and runtime validation also
have distinct progress messages instead of retaining the API-opening label.

This is not a companion update or a mobile release. Existing cloud companions
must support the guarded serverless command, and a new mobile build must ship
the retry fix. A compatible public runtime health check alone does not establish
companion compatibility or physical-phone startup latency.

Validation: hosted core tests passed 180 tests with 4 intentionally ignored
(`20261205-201007613-2397178`). The rebuilt live probe stopped with the sanitized
`StartupFailed` error in about 0.8 seconds, with one authentication and no
control-plane fallback. This measures rejection latency, not successful session
startup. No deployed companion or app binary was replaced.

### Follow-through: companion repaired on the saved account's cloud host

The previous paragraph records the initial source-only validation. Follow-up
work built a portable companion using hosted `justrust zigbuild --remote
--profile selfdev -p jcode --bin jcode --target
x86_64-unknown-linux-gnu.2.17 --features linux-compat-vendored-openssl`
(`20261205-201557642-2420079`). The packaging script verified the AL2023 ABI and
the rollout check verified both guarded help and shared-runtime capabilities.
The candidate answered a real serverless hello before activation. A dependency
bundle was also tried, but rejected before activation because its explicit
dynamic-loader wrapper broke child-daemon spawning. The portable ELF does not
have that problem.

The account host's existing managed runtime updater checksum-verified package
`d2ac5ed118d1d9bf9938553c63453a6aef06960c2362ec9f138275afd05f1ec6` and
selected `v1.4.1-dev` with `push` followed by `activate-live`. The old package
remains recorded as the previous release. No daemon restart/reload or inference
request was performed. This updates that account host, not the fleet image.

The freshly rebuilt mobile startup probe then passed three cold connections
through the real launcher: API hello in 909/917/887 ms, and existing-session
attachment in 1236/1212/1188 ms total. An additional read-only protocol check
verified `hello_ok`, `attached`, and matching-session `runtime_info` with
provider `serverless`. No new session or prompt was created by these checks.
These are real mobile-core transport measurements from Linux, not physical
iPhone launch-time measurements. The server-side incompatibility is repaired
for existing app builds too. The clearer progress and fail-fast retry changes
still require a future mobile build to ship.

## Why a four-second estimate was not a launch-time guarantee

The mobile connection has separate control-plane wake/key registration, TCP/SSH authentication, remote API process startup/hello, and session create/attach stages. The previous two-second deadline covered channel open, remote exec, and API hello together. If a waking or loaded machine took longer, the app discarded successful SSH authentication, retried cloud setup, and added exponential reconnect backoff. With six retries, the backoff alone can add 61 seconds (1 + 2 + 4 + 8 + 16 + 30), excluding all network and startup work.

An in-memory warm master and preopened API channel help later connections in the same process. They do not survive iOS terminating the app. The five-minute master cache and 30-second spare lifetime are unchanged. Neither a warm benchmark nor a Linux cold connection establishes release-iPhone launch time.

## Fix

- Cache successfully authenticated SSH before opening the API channel. An API hello timeout no longer discards that authentication.
- Preserve a live master on an API-level error so the normal retry can open another independent channel without repeating cloud host/key setup.
- Allow 15 seconds total for foreground remote channel/exec/API hello startup. This is an allowance, not a predicted wait or a guaranteed completion time.
- Separately bound SSH channel establishment to two seconds. A peer that cannot acknowledge a new channel is treated as disconnected and goes back through the authenticated control plane, rather than consuming the longer process-start budget on every retry.
- Keep speculative background spare creation bounded to two seconds. An abandoned refill must not retain an evicted master for 15 seconds.
- Distinguish checking the cloud machine, connecting SSH, and opening the session in visible progress messages.

Host-key pinning, ephemeral key registration, credential/endpoint scoping, separate session channels, request timeouts, and sign-out cache clearing remain intact.

## Measurements

Opt-in live-account receipt `20261106-033127969-1685970`, Linux debug core, one cold and one warm pass against the installed real cloud binary:

| Cumulative milestone | Cold | Warm |
| --- | ---: | ---: |
| Control plane returned host | 1332 ms | reused |
| SSH authenticated | 2481 ms | reused |
| API hello complete | 2830 ms | <1 ms |
| Ping complete | 2917 ms | 300 ms |
| List one session complete | 3019 ms | 387 ms |
| Attach existing session complete | 3253 ms | 486 ms |

The benchmark performs ping and list before attach to expose functioning API milestones. Thus the attach totals include those extra calls, unlike the normal direct-attach path. It does not create conversations or submit model requests. This is a single diagnostic sample, not a before/after distribution, device benchmark, force-quit relaunch guarantee, or measured speedup. The host was reachable, not necessarily booting from a stopped state.

Run locally because saved account credentials must remain on the device executing the test:

```sh
justrust test --local -p jcode-mobile-core benchmark_real_cloud_startup -- --ignored --nocapture --test-threads=1
```

The ignored test emits stage timings but no credentials or conversation content. Do not run it concurrently with other tests that alter the process-global cloud cache.

## Regression coverage and remaining acceptance

SSH fixtures cover a hello delayed beyond the former two-second deadline with exactly one authentication, a short timed-out API probe followed by a successful channel on the same master, an authenticated but unresponsive peer, independent session channels, spare reuse/expiry, and eviction without interrupting active clients. Full core receipt `20261106-033101912-1678968` passed 59 tests before the final stale-peer regression was added. Final focused receipt `20261106-033425130-1727736` passed all 21 cloud-related tests, including the stale-peer and slow-hello regressions. Core check receipt `20261106-033424535-1727558` also passed. Hosted builds had recently failed, so justrust's automatic local fallback was used for these receipts.

Still required before claiming an iPhone startup SLA: capture a release build's real launch-to-attached timing on the phone, including force-quit launch, long suspension, network switching, poor cellular service, stopped cloud host, and large session history. These changes fix identified retry amplification. They do not prove the cause of every long wait reported on a previously shipped build.
