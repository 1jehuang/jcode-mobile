#!/usr/bin/env bash
# Offline contract check: Node 20+, ../solosystems-backend, and swiftc. No iOS SDK needed.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

node --input-type=module <<'NODE'
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { buildApnsPayload, mergeContentState } from '../solosystems-backend/workers/api/src/push.js';

const read = file => JSON.parse(readFileSync(`src/app/notification_demo/${file}`));
const now = 1797580800; // 2026-12-18 08:00 UTC
const agent = (id, title, state, detail, origin, age) => ({
  session_id: `session_preview_${id}`, title, state, detail, origin, since: age == null ? 0 : now - age,
});
const todos = (session, done, active, total) => ({ ...session, todos: { done, active, total } });
const notes = agent('notes', 'Release notes', 'waiting', 'Awaiting input', 'Cloud', 38);
const build = agent('build', 'iOS build', 'error', 'Signing failed', 'Laptop', 51);
const login = { ...agent('login', 'Fix login', 'running', 'Running tests', 'Cloud', 252), plan: 'Fix sign-in' };
const checks = agent('checks', 'Watch CI', 'running', 'Checking results', 'Cloud', 96);
const packaging = { ...build, state: 'running', detail: 'Packaging app',
  plan: 'Fix provisioning and package the next beta for testers' };
const busy = [
  // The Worker counts sync and tests toward progress even though only six rows fit.
  [todos(notes, 5, 1, 8), checks, todos(login, 7, 1, 12),
    todos(agent('sync', 'Sync settings', 'running', 'Updating schema', 'Cloud', 420), 1, 1, 2)],
  [todos(packaging, 1, 1, 3),
    todos(agent('docs', 'Update docs', 'running', 'Checking links', 'Laptop', 155), 2, 1, 6),
    todos(agent('tests', 'Test checkout', 'running', 'Running tests', 'Laptop', 513), 3, 1, 5)],
  [agent('review', 'Review API changes', 'waiting', 'Awaiting approval')], // Older host.
];
const activities = [
  ['Mixed', [[todos(login, 7, 1, 12), todos(notes, 2, 1, 4)], [todos(build, 1, 0, 3)]]],
  ['Running', [[checks]]],
  ['Waiting', [[notes]]],
  ['Failed', [[build]]],
  ['Plan', [[todos(login, 3, 1, 7)]]],
  ['Busy', busy],
  ['Ended', []],
].map(([name, snapshots]) => ({ name, state: mergeContentState(snapshots, now) }));
assert.deepEqual(read('activity.json'), activities);

const alerts = [
  ['turn_done', login, 42, '4m 12s', '3/4 Can you fix the login bug?', 'Fixed token refresh. All 12 tests pass.'],
  ['turn_error', build, 43, '51s', '1/3 Build the iPhone app', 'Signing failed. The distribution certificate has expired.'],
  ['needs_input', notes, 44, '38s', 'Draft the release notes', 'Should I include the new keyboard shortcuts?'],
  ['wake', checks, null, null, null, 'All checks passed. The pull request is ready for review.'],
];
for (const [index, [kind, session, turn_id, duration, session_name, body]] of alerts.entries()) {
  const payload = buildApnsPayload({
    kind, session_id: session.session_id, turn_id, session_name, body,
    session_title: duration ? `${session.title} · ${duration}` : session.title,
    duration_secs: duration ? now - session.since : undefined,
  }, index + 1);
  assert.deepEqual(read(`${kind}.apns`), { 'Simulator Target Bundle': 'sh.jcode.mobile.rust', ...payload });
}
const quiet=buildApnsPayload({
  kind:'turn_done', session_id:'session_preview_history', turn_id:45, duration_secs:736,
  session_title:'Restore conversation history when switching between two computers · 12m 16s',
  session_name:'6/6 Keep my place in the conversation when I reconnect on my laptop',
  body:'Restored scroll position and unsent drafts when you reconnect. All six checks passed, including switching computers during a reply. No saved conversations were changed.',
}, 5, {demoted:true});
assert.deepEqual(read('quiet.apns'), {'Simulator Target Bundle': 'sh.jcode.mobile.rust', ...quiet});
console.log('Worker: 7 activities, 4 alerts and 1 quiet variant match');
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
    ("Mixed", 3, "1 needs input, 1 failed, 1 running", "waiting", "Needs input", "questionmark.bubble", 10/19),
    ("Running", 1, "1 running", "running", "Running", "hammer", nil),
    ("Waiting", 1, "1 needs input", "waiting", "Needs input", "questionmark.bubble", nil),
    ("Failed", 1, "1 failed", "error", "Failed", "exclamationmark.triangle", nil),
    ("Plan", 1, "1 running", "running", "Running", "hammer", 3/7),
    ("Busy", 8, "2 need input, 6 running", "waiting", "Needs input", "questionmark.bubble", 19/36),
    ("Ended", 0, "All agents idle", "idle", "Idle", "checkmark.circle", nil),
]
let origins = ["Cloud": "cloud.fill", "Laptop": "laptopcomputer"]
check(fixtures.count == expected.count, "fixture count")
for (fixture, (name, count, headline, top, label, symbol, progress)) in zip(fixtures, expected) {
    let state = fixture.state, key = JcodeActivityText.top(state)
    let title = JcodeActivityText.headline(state), icon = JcodeActivityText.symbol(key)
    let status = JcodeActivityText.label(key), value = state.progress.map { String($0) } ?? "nil"
    print("\(fixture.name): \(title) | \(key) (\(status)) | \(value) | \(icon)")
    check(fixture.name == name && state.total == count && title == headline && key == top &&
          status == label && icon == symbol && state.progress == progress, name)
    for item in state.items {
        check(item.originSymbol == (origins[item.origin ?? ""] ?? "circle.fill"), "\(item.id) origin")
        check(item.name == (item.plan ?? item.title), "\(item.id) name")
        check(item.sinceDate?.timeIntervalSince1970 == item.since.map(Double.init), "\(item.id) timer")
    }
}
SWIFT
swiftc -I "$tmp" "$tmp/ActivityKit.o" ios-ext/Sources/JcodeLiveShared/Attributes.swift \
  "$tmp/main.swift" -o "$tmp/check"
"$tmp/check" < src/app/notification_demo/activity.json
