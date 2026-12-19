#!/usr/bin/env bash
# Offline contract check: Node 20+, ../solosystems-backend, and swiftc. No iOS SDK needed.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

node --input-type=module <<'NODE'
import assert from 'node:assert/strict';
import { readFileSync, writeFileSync } from 'node:fs';
import { buildApnsPayload, handleAgentsStatus } from '../solosystems-backend/workers/api/src/push.js';

function fixture(file, data) {
  const path = 'src/app/notification_demo/' + file;
  if (process.env.UPDATE_NOTIFICATION_FIXTURES === '1') writeFileSync(path, JSON.stringify(data, null, 2) + '\n');
  assert.deepEqual(JSON.parse(readFileSync(path)), data);
}
const now = 1797580800; // 2026-12-18 08:00 UTC
const agent = (id, title, state, detail, origin, age) => ({
  session_id: `session_preview_${id}`, title, state, detail, origin, since: age == null ? 0 : now - age,
});
const todos = (session, done, active, total) => ({ ...session, todos: { done, active, total } });
const notes = agent('notes', 'Release notes', 'waiting', 'Awaiting input', 'Cloud', 38);
const build = agent('build', 'iOS build', 'error', 'Signing failed', 'Laptop', 51);
const login = { ...agent('login', 'Fix login', 'running', 'Running tests', 'Cloud', 252), plan: 'Fix sign-in' };
const checks = agent('checks', 'Watch CI', 'running', 'Checking results', 'Cloud', 96);
const docs = agent('docs', 'Update docs', 'running', 'Checking links', 'Laptop', 155);
const tests = agent('tests', 'Test checkout', 'waiting', 'Awaiting input', 'Laptop', 72);
const packaging = { ...build, state: 'running', detail: 'Packaging app',
  plan: 'Fix provisioning and package the next beta for testers' };
const busy = [
  // The Worker counts sync and tests toward progress even though only six rows fit.
  [todos(notes, 5, 1, 8), checks, todos(login, 7, 1, 12),
    todos(agent('sync', 'Sync settings', 'running', 'Updating schema', 'Cloud', 420), 1, 1, 2)],
  [todos(packaging, 1, 1, 3),
    todos(docs, 2, 1, 6),
    todos(agent('tests', 'Test checkout', 'running', 'Running tests', 'Laptop', 513), 3, 1, 5)],
  [agent('review', 'Review API changes', 'waiting', 'Awaiting approval')], // Older host.
];
const tile = (column, row) => ({ output: 1, workspace: 2, column, row });
const positions = new Map([[build.session_id, tile(3, 2)], [docs.session_id, tile(1, 1)], [tests.session_id, tile(3, 1)]]);
// Run the Worker's actual account projection. Only the two D1 inputs and
// clock are synthetic. No coordinates come from an alert sender or title.
Date.now = () => now * 1000;
async function activity(snapshots) {
  const DB = {prepare(sql) { return {bind(_, ...ids) { return {
    first: async () => null,
    all: async () => ({ results: sql.includes('agent_host_status')
      ? snapshots.map(s => ({ sessions_json: JSON.stringify(s) }))
      : ids.filter(id => positions.has(id)).map(id => ({session_id:id, source:'local',
          live_at:new Date(Date.now()).toISOString(),
          live_layout_json:JSON.stringify({...positions.get(id), focused:false, active:true})})) }),
  }; }}; }};
  const response = await handleAgentsStatus({method:'GET'}, {DB}, async () => ({auth:{account_id:'offline'}}));
  return (await response.json()).state;
}
const activities = await Promise.all([
  ['Mixed', [[todos(login, 7, 1, 12), todos(notes, 2, 1, 4)], [todos(build, 1, 0, 3)]]],
  ['Running', [[checks]]],
  ['Waiting', [[notes]]],
  ['Failed', [[build]]],
  ['Plan', [[todos(login, 3, 1, 7)]]],
  ['Workspace', [[todos(tests, 3, 1, 5), todos(build, 1, 0, 3), todos(docs, 2, 1, 6)]]],
  ['Busy', busy],
  ['Ended', []],
].map(async ([name, snapshots]) => ({ name, state: await activity(snapshots) })));
fixture('activity.json', activities);

const alerts = [
  ['turn_done', login, 42, '4m 12s', '3/4 Can you fix the login bug?', 'Fixed token refresh. All 12 tests pass.'],
  ['turn_error', build, 43, '51s', '1/3 Build the iPhone app', 'Signing failed. The distribution certificate has expired.'],
  ['needs_input', notes, 44, '38s', 'Draft the release notes', 'Should I include the new keyboard shortcuts?'],
  ['wake', checks, null, null, null, 'All checks passed. The pull request is ready for review.'],
];
for (const [index, [kind, session, turn_id, duration, session_name, body]] of alerts.entries()) {
  const payload = buildApnsPayload({
    kind, session_id: session.session_id, turn_id, session_name, body, origin: session.origin,
    session_title: duration ? `${session.title} · ${duration}` : session.title,
    duration_secs: duration ? now - session.since : undefined,
  }, index + 1, {position:positions.get(session.session_id)});
  fixture(`${kind}.apns`, { 'Simulator Target Bundle': 'sh.jcode.mobile.rust', ...payload });
}
const quiet=buildApnsPayload({
  kind:'turn_done', session_id:'session_preview_history', turn_id:45, duration_secs:736, origin:'Cloud',
  session_title:'Restore conversation history when switching between two computers · 12m 16s',
  session_name:'6/6 Keep my place in the conversation when I reconnect on my laptop',
  body:'Restored scroll position and unsent drafts when you reconnect. All six checks passed, including switching computers during a reply. No saved conversations were changed.',
}, 5, {demoted:true});
fixture('quiet.apns', {'Simulator Target Bundle': 'sh.jcode.mobile.rust', ...quiet});
console.log('Worker: 8 activities, 4 alerts and 1 quiet variant match');
NODE

# Make canImport(ActivityKit) true without changing a line of the shared Swift helpers.
tmp=$(mktemp -d "${JCODE_SCRATCH_DIR:-${TMPDIR:-/tmp}}/notification-demo.XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
cat > "$tmp/ActivityKit.swift" <<'SWIFT'
public protocol ActivityAttributes: Codable { associatedtype ContentState: Codable & Hashable }
SWIFT
swiftc -parse-as-library -emit-module -emit-object -module-name ActivityKit \
  -emit-module-path "$tmp/ActivityKit.swiftmodule" "$tmp/ActivityKit.swift" -o "$tmp/ActivityKit.o"
cat > "$tmp/main.swift" <<'SWIFT'
import Foundation
struct Fixture: Codable {
    let name: String
    let state: JcodeAgentsAttributes.ContentState
}
func check(_ matches: Bool, _ context: String) {
    if !matches {
        print("Swift parity failed: \(context)")
        exit(1)
    }
}
let data = FileHandle.standardInput.readDataToEndOfFile()
let fixtures = try JSONDecoder().decode([Fixture].self, from: data)
let original = try JSONSerialization.jsonObject(with: data) as! NSArray
let roundTrip = try JSONSerialization.jsonObject(with: JSONEncoder().encode(fixtures)) as! NSArray
check(original == roundTrip, "Codable dropped or changed fixture fields")

let expected: [(String, Int, String, String, String, String, Double?)] = [
    ("Mixed", 3, "1 needs input, 1 failed, 1 running", "waiting", "Needs input", "questionmark.bubble.fill", 10/19),
    ("Running", 1, "1 running", "running", "Running", "waveform", nil),
    ("Waiting", 1, "1 needs input", "waiting", "Needs input", "questionmark.bubble.fill", nil),
    ("Failed", 1, "1 failed", "error", "Failed", "exclamationmark.triangle.fill", nil),
    ("Plan", 1, "1 running", "running", "Running", "waveform", 3/7),
    ("Workspace", 3, "1 needs input, 1 failed, 1 running", "waiting", "Needs input", "questionmark.bubble.fill", 6/14),
    ("Busy", 8, "2 need input, 6 running", "waiting", "Needs input", "questionmark.bubble.fill", 19/36),
    ("Ended", 0, "All agents idle", "idle", "Idle", "checkmark.circle", nil),
]
let shorthand = ["RN", "Watch CI", "Release", "W2 D1", "Fix login", "W2 D1", "RN", "0"]
check(fixtures.map { $0.state.compactLabel } == shorthand, "compact target")
let workspace = fixtures.first { $0.name == "Workspace" }!.state
check(workspace.items.map(\.location) == ["W2 D1 · C3 R1", "W2 D1 · C3 R2", "W2 D1 · C1 R1"], "position order")
check(workspace.presented(stale: false) == workspace, "fresh positions")
let stale = workspace.presented(stale: true)
check(stale.items.allSatisfy { $0.tile == nil } && stale.compactLabel == "TC" &&
      stale.items.map(\.id) == workspace.items.map(\.id), "stale links, not positions")
var large = fixtures.first { $0.name == "Busy" }!.state
for i in large.items.indices {
    large.items[i].title = String(repeating: "👩🏽‍💻", count: 100)
    large.items[i].detail = large.items[i].title
}
let bounded = large.forLocalActivity()
let encoded = try JSONEncoder().encode(bounded)
check(encoded.count <= 3800 && bounded.items.first?.id == large.items.first?.id &&
      bounded.more == large.total - bounded.items.count && bounded.todosTotal == large.todosTotal,
      "bounded local activity preserves priority, progress and overflow")
var probe = workspace.items[0]
probe.origin = "Cloud"
check(probe.tile == nil, "Cloud position")
probe.origin = "Laptop"
probe.position?.column = 42
check(probe.tile?.fitsGrid == false && probe.location.contains("C42"), "distant column")
probe.position?.row = 0
check(probe.tile == nil, "invalid position")
probe.title = " "
probe.plan = "Fallback"
check(probe.name == "Fallback", "missing title")
check(fixtures.count == expected.count, "fixture count")
for (fixture, (name, count, headline, top, label, symbol, progress)) in zip(fixtures, expected) {
    let state = fixture.state, key = JcodeActivityText.top(state)
    check(state.forLocalActivity() == state, "normal payload is unchanged")
    let title = JcodeActivityText.headline(state), icon = JcodeActivityText.symbol(key)
    let status = JcodeActivityText.label(key), value = state.progress.map { String($0) } ?? "nil"
    print("\(fixture.name): \(title) | \(key) (\(status)) | \(value) | \(icon)")
    check(fixture.name == name && state.total == count && title == headline && key == top &&
          status == label && icon == symbol && state.progress == progress, name)
    for item in state.items {
        check((item.tile != nil) == (item.origin == "Laptop"), "\(item.id) location")
        check(item.name == item.title && item.spoken.contains(item.title), "\(item.id) name")
        check(state.hidden(showing: 3) == max(count - 3, 0), "\(name) hidden")
        check(item.sinceDate?.timeIntervalSince1970 == item.since.map(Double.init), "\(item.id) timer")
    }
}
SWIFT
swiftc -I "$tmp" "$tmp/ActivityKit.o" ios-ext/Sources/JcodeLiveShared/Attributes.swift \
  "$tmp/main.swift" -o "$tmp/check"
"$tmp/check" < src/app/notification_demo/activity.json
