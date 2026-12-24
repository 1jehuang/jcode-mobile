# Repo tap and Cloud handoff replay

Use trusted **local commit IDs** for both Mobile versions and their shared
`../jcode` sibling. From the Mobile root, with Bash, Git, tar, Python 3 and
`JCODE_SCRATCH_DIR` set to a private directory:

```sh
scripts/bench-repo-open/measure.sh --check "$BEFORE" "$AFTER" "$JCODE_PIN"
scripts/bench-repo-open/measure.sh         "$BEFORE" "$AFTER" "$JCODE_PIN"
```

`--check` only prepares Git archives, checks identical Mobile locks and
installs the same `session_shortcut_benchmark.rs` Git blob and `probe.rs`
in both test modules. Neither checkout is changed. The second command needs
hosted Linux JustRust. It runs four locked tests one at a time with local
fallback disabled. Keep `inputs.txt`, both raw logs and hosted profiles per
side, and the summaries. To re-read a side offline, set `WORK` to the printed
workspace and run:

```sh
python3 scripts/bench-repo-open/summary.py "$WORK/before-repo.log" "$WORK/before-cloud.log"
```

* **Common repos:** five GPUI taps. Loopback models 330 ms pickup, 500 ms
  creation, 400 ms publication and 180 ms per HTTP response. Status uses time
  since the POST plus 90 ms, independent of poll count. From touch-down,
  `visible_ms` checks for folder and composer without loader or suggestions at
  touch-up (`first_frame`) or at the verified child/history draw (`ready_ms`).
  Those are the only two observations. `editor_ms` alone can include a hidden
  editor. A quicker visible destination does not mean quicker creation.
* **Cloud:** five rounds on authenticated loopback SSH. `blocked` withholds
  the spare's first API hello reply. `ready` has a spare, `fresh` has none.
  `open_us` ends when `open_client` returns. `open_ping_us` runs from that same
  start through first pong. Authentication and setup are outside both timers.
  Automatic refill stays on, so pong counts can include speculative channels.

Compare medians for the **same endpoint and case**. Rerun both exact public
versions for public results. These are synthetic Linux timings, not device,
keyboard, real network or end-to-end session measurements.
