//! Pinned todo board, the mobile counterpart of the TUI's pinned todo card.
//!
//! The authoritative source is the server's persisted todo state
//! (`GetTodoState`), the same snapshot the TUI renders: phases, lanes,
//! blockers, owners, plan and goals. Older servers without that capability
//! fall back to replaying `todo` tool calls from the transcript.

use crate::session::{ToolStatus, TranscriptEntry};
use jcode_sdk::todo::{self as policy, TodoItem, TodoSnapshot, stages};
use serde_json::Value;

/// Display state of one item, mirroring the TUI glyph rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Done,
    Cancelled,
    /// In progress, owned by the coordinator itself (amber in the TUI).
    SelfActive,
    Active,
    /// Waiting on another todo or an external event (⊘).
    Blocked,
    /// Cannot proceed without someone else (✋).
    CompletelyBlocked,
    Open,
}

pub fn mark(t: &TodoItem) -> Mark {
    if policy::todo_requires_user_auth(t) { return Mark::CompletelyBlocked; }
    let incomplete = policy::is_incomplete_todo(t);
    if incomplete && (!t.waiting_on.is_empty() || !t.blocked_by.is_empty()) { return Mark::Blocked; }
    if policy::todo_status_is_completed(&t.status) { return Mark::Done; }
    if policy::todo_status_is_cancelled(&t.status) { return Mark::Cancelled; }
    match t.status.as_str() {
        "in_progress" if t.assigned_to.as_deref() == Some("@self") => Mark::SelfActive,
        "in_progress" => Mark::Active,
        _ => Mark::Open,
    }
}

impl Mark {
    pub fn finished(self) -> bool { matches!(self, Mark::Done | Mark::Cancelled) }
    pub fn active(self) -> bool { matches!(self, Mark::Active | Mark::SelfActive) }
}

#[derive(Debug, Clone)]
pub struct Lane {
    pub name: Option<String>,
    /// Worker ownership (`lane_owner: worker`) or assignee shown as a chip.
    pub owner: Option<String>,
    pub items: Vec<TodoItem>,
}

#[derive(Debug, Clone)]
pub struct Phase {
    pub number: Option<u32>,
    pub lanes: Vec<Lane>,
}

impl Phase {
    pub fn items(&self) -> impl Iterator<Item = &TodoItem> { self.lanes.iter().flat_map(|l| &l.items) }
    pub fn done(&self) -> bool { self.items().all(|t| mark(t).finished()) }
}

#[derive(Debug, Clone, Default)]
pub struct Board {
    pub title: Option<String>,
    pub intention: Option<String>,
    pub phases: Vec<Phase>,
    /// One-line goal/feedback-loop notes keyed by lane (`None` = whole plan).
    pub goals: Vec<(Option<String>, String)>,
}

impl Board {
    pub fn items(&self) -> impl Iterator<Item = &TodoItem> { self.phases.iter().flat_map(|p| p.items()) }
    pub fn is_empty(&self) -> bool { self.items().next().is_none() }
    pub fn staged(&self) -> bool { self.phases.iter().any(|p| p.number.is_some()) }
    /// Index of the first phase with unfinished work.
    pub fn current_phase(&self) -> Option<usize> { self.phases.iter().position(|p| !p.done()) }
    pub fn focus(&self) -> Option<&TodoItem> {
        self.items().find(|t| mark(t).active()).or_else(|| self.items().find(|t| !mark(t).finished()))
    }
    pub fn blockers(&self) -> impl Iterator<Item = (&TodoItem, &str)> {
        self.items().filter_map(|t| t.requires_user_auth.as_ref().filter(|_| policy::todo_requires_user_auth(t)).map(|b| (t, b.reason.as_str())))
    }
}

fn clean(s: Option<&str>) -> Option<String> { s.map(str::trim).filter(|s| !s.is_empty()).map(String::from) }

#[derive(Debug, PartialEq, Eq)]
pub struct FinishedLane {
    pub label: String,
    pub marks: Vec<Mark>,
}

pub(crate) fn finished(snapshot: &TodoSnapshot) -> bool {
    !snapshot.todos.is_empty() && snapshot.todos.iter().all(|item| mark(item).finished())
}

/// The TUI collapses phases into one strip per lane in first-seen order.
/// Unnamed items come last, distinct from a real lane named "other".
pub fn finished_lanes(snapshot: &TodoSnapshot) -> Option<Vec<FinishedLane>> {
    if !finished(snapshot) {
        return None;
    }
    let mut lanes: Vec<FinishedLane> = Vec::new();
    let mut unnamed = Vec::new();
    for item in &snapshot.todos {
        let label = item.group.as_deref().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
        if label.is_empty() {
            unnamed.push(mark(item));
        } else if let Some(lane) = lanes.iter_mut().find(|lane| lane.label == label) {
            lane.marks.push(mark(item));
        } else {
            lanes.push(FinishedLane { label, marks: vec![mark(item)] });
        }
    }
    if !unnamed.is_empty() {
        let label = if lanes.is_empty() { "Todo completion" } else { "other" };
        lanes.push(FinishedLane { label: label.into(), marks: unnamed });
    }
    Some(lanes)
}

pub(crate) fn is_todo(name: &str) -> bool {
    name.eq_ignore_ascii_case("todo") || name.eq_ignore_ascii_case("todowrite")
}

/// Anchor the report to its own turn, not to subsequent user messages. A
/// bounded history may include the final answer but not the tool call.
pub fn last_change(transcript: &[TranscriptEntry]) -> Option<usize> {
    transcript.iter().rposition(|entry| entry.tool_calls.iter().any(|call| {
        is_todo(&call.name) && call.status == ToolStatus::Succeeded
    }))
}

/// Use the successful mutation's timestamp, never the time the phone opened
/// the session. Skip later goal assessments, failed calls and incomplete pairs.
pub(crate) fn completion_time<'a>(messages: impl Iterator<Item = &'a crate::mobile_sync::SyncedMessage>) -> Option<u64> {
    let mut candidate = None;
    let mut completed = None;
    for message in messages {
        for call in &message.tool_calls {
            if !is_todo(&call.name) { continue; }
            let input = &call.input;
            let terminal = ["todos", "update", "add"].iter().any(|key| {
                input[*key].as_array().is_some_and(|items| items.iter().any(|item| {
                    item["status"].as_str().is_some_and(|s| policy::todo_status_is_completed(s)
                        || policy::todo_status_is_cancelled(s))
                }))
            }) || input["cancel"].as_array().is_some_and(|items| !items.is_empty());
            if terminal {
                candidate = Some((&call.id, message.created_at.as_deref()));
            }
        }
        for result in &message.tool_results {
            if let Some((id, start)) = candidate && *id == result.tool_use_id {
                if !result.is_error {
                    completed = message.created_at.as_deref().or(start);
                }
                candidate = None;
            }
        }
    }
    completed.and_then(crate::timing::timestamp_ms)
}

// These are display-only migrations. Never send the synthesized legacy wait
// back to the server as a real background-task dependency.
const LEGACY_EXTERNAL_WAIT: &str = "mobile:legacy-external-blocker";

fn normalize_item(value: &mut Value) {
    let Some(fields) = value.as_object_mut() else { return };
    if !fields.contains_key("requires_user_auth") {
        if let Some(blocker) = fields.get("completely_blocked").cloned() {
            fields.insert("requires_user_auth".into(), blocker);
        }
    }
    if let Some(wait) = fields.get("waiting_on").filter(|v| v.is_object()).cloned() {
        fields.insert("waiting_on".into(), wait.get("ids").cloned().unwrap_or(Value::Null));
        fields.insert("waiting_reason".into(), wait.get("reason").cloned().unwrap_or(Value::Null));
    } else if !fields.contains_key("waiting_on") {
        if let Some(blocker) = fields.get("external_blocker").cloned() {
            let ids = if blocker.is_null() { serde_json::json!([]) } else { serde_json::json!([LEGACY_EXTERNAL_WAIT]) };
            fields.insert("waiting_on".into(), ids);
            fields.insert("waiting_reason".into(), blocker.get("reason").cloned().unwrap_or(Value::Null));
        }
    }
}

/// Preserve old mobile caches before the modern SDK discards legacy blockers.
pub fn deserialize_optional_snapshot<'de, D>(deserializer: D) -> Result<Option<TodoSnapshot>, D::Error>
where D: serde::Deserializer<'de> {
    use serde::Deserialize;
    let Some(mut value) = Option::<Value>::deserialize(deserializer)? else { return Ok(None) };
    if let Some(todos) = value.get_mut("todos").and_then(Value::as_array_mut) {
        for todo in todos { normalize_item(todo); }
    }
    serde_json::from_value(value).map(Some).map_err(serde::de::Error::custom)
}

fn apply_pause_patch(todo: &mut TodoItem, patch: &Value) {
    let mut patch = patch.clone();
    normalize_item(&mut patch);
    if let Some(auth) = patch.get("requires_user_auth") {
        todo.requires_user_auth = serde_json::from_value(auth.clone()).ok();
    }
    if let Some(wait) = patch.get("waiting_on") {
        todo.waiting_on = serde_json::from_value(wait.clone()).unwrap_or_default();
        todo.waiting_reason = patch.get("waiting_reason").and_then(Value::as_str).map(String::from);
    } else if let Some(reason) = patch.get("waiting_reason") {
        todo.waiting_reason = reason.as_str().map(String::from);
    }
}

pub fn board(snapshot: &TodoSnapshot) -> Board {
    let refs: Vec<&TodoItem> = snapshot.todos.iter().collect();
    let phases = stages::stage_layout(&refs).into_iter().map(|stage| Phase {
        number: stage.number,
        lanes: stage.lanes.into_iter().map(|lane| {
            let items: Vec<TodoItem> = lane.items.iter().map(|&i| refs[i].clone()).collect();
            let owner = items.iter().find_map(|t| t.assigned_to.clone().filter(|a| a != "@self"));
            Lane { name: lane.group, owner, items }
        }).collect(),
    }).collect();
    let goals = snapshot.goals.iter().filter_map(|g| {
        clean(g.feedback_loop.as_deref()).map(|f| (clean(g.group.as_deref()), f))
    }).collect();
    Board {
        title: clean(snapshot.plan.title.as_deref()),
        intention: clean(snapshot.plan.user_intention.as_deref()),
        phases,
        goals,
    }
}

/// Fallback for servers without `todo_state`: replay todo tool calls.
pub fn from_transcript(transcript: &[TranscriptEntry]) -> TodoSnapshot {
    let mut snap = TodoSnapshot::default();
    for call in transcript.iter().flat_map(|e| &e.tool_calls) {
        if is_todo(&call.name)
            && !matches!(call.status, ToolStatus::StreamingInput | ToolStatus::Failed(_))
        {
            apply(&mut snap, &call.input);
        }
    }
    snap
}

fn item(v: &Value, phase: Option<u32>, lane: Option<&str>, owner: Option<&str>) -> Option<TodoItem> {
    let mut normalized = v.clone();
    normalize_item(&mut normalized);
    // Tool inputs omit required persisted fields such as id and priority.
    let mut fields = serde_json::to_value(TodoItem::default()).ok()?;
    fields.as_object_mut()?.extend(normalized.as_object()?.clone());
    let mut t: TodoItem = serde_json::from_value(fields).ok()?;
    t.content = v.get("name").or_else(|| v.get("content")).or_else(|| v.get("title"))?.as_str()?.to_string();
    if t.status.is_empty() { t.status = "pending".into(); }
    if t.id.is_empty() { t.id = t.content.clone(); }
    if t.stage.is_none() { t.stage = phase; }
    if t.group.is_none() { t.group = lane.map(String::from); }
    if t.assigned_to.is_none() { t.assigned_to = owner.map(String::from); }
    Some(t)
}

/// Apply one todo tool input. Unparseable input leaves the snapshot unchanged.
pub fn apply(snap: &mut TodoSnapshot, input: &str) {
    let Ok(v) = serde_json::from_str::<Value>(input) else { return };
    let list = &mut snap.todos;
    if let Some(todos) = v.get("todos").and_then(Value::as_array) {
        *list = todos.iter().filter_map(|t| item(t, None, None, None)).collect();
    }
    if let Some(phases) = v.get("phases").and_then(Value::as_array) {
        *list = phases.iter().flat_map(|p| {
            let n = p.get("phase").and_then(Value::as_u64).map(|n| n as u32);
            p.get("lanes").and_then(Value::as_array).into_iter().flatten().flat_map(move |l| {
                let lane = l.get("lane").and_then(Value::as_str);
                let owner = l.get("owner").and_then(Value::as_str);
                l.get("items").and_then(Value::as_array).into_iter().flatten().filter_map(move |i| item(i, n, lane, owner))
            })
        }).collect();
    }
    for r in v.get("remove").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
        list.retain(|t| t.content != r);
    }
    for a in v.get("add").and_then(Value::as_array).into_iter().flatten() {
        let after = a.get("after").and_then(Value::as_str).and_then(|n| list.iter().position(|t| t.content == n));
        let inherit = after.map(|i| (list[i].stage, list[i].group.clone()));
        let phase = a.get("phase").and_then(Value::as_u64).map(|n| n as u32).or(inherit.as_ref().and_then(|x| x.0));
        let lane = a.get("lane").and_then(Value::as_str).or_else(|| inherit.as_ref()?.1.as_deref());
        let Some(t) = item(a, phase, lane, None) else { continue };
        match after { Some(i) => list.insert(i + 1, t), None => list.push(t) }
    }
    for u in v.get("update").and_then(Value::as_array).into_iter().flatten() {
        let Some(name) = u.get("name").and_then(Value::as_str) else { continue };
        let Some(t) = list.iter_mut().find(|t| t.content == name) else { continue };
        if let Some(s) = u.get("status").and_then(Value::as_str) { t.status = s.into(); }
        if let Some(n) = u.get("rename_to").and_then(Value::as_str) { t.content = n.into(); }
        if let Some(l) = u.get("lane").and_then(Value::as_str) { t.group = Some(l.into()); }
        if let Some(p) = u.get("phase").and_then(Value::as_u64) { t.stage = Some(p as u32); }
        apply_pause_patch(t, u);
        if let Some(b) = u.get("blocked_by") { t.blocked_by = serde_json::from_value(b.clone()).unwrap_or_default(); }
    }
    for c in v.get("cancel").and_then(Value::as_array).into_iter().flatten() {
        if let Some(name) = c.get("name").and_then(Value::as_str) {
            list.retain(|t| t.content != name);
        }
    }
    if let Some(plan) = v.get("plan") {
        if let Some(i) = plan.get("user_intention").and_then(Value::as_str) { snap.plan.user_intention = Some(i.into()); }
        if let Some(i) = plan.get("title").and_then(Value::as_str) { snap.plan.title = Some(i.into()); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completion_time_survives_paging_and_ignores_failed_updates_and_later_activity() {
        let messages = serde_json::from_value::<Vec<crate::mobile_sync::SyncedMessage>>(serde_json::json!([
            {"seq": 4, "role":"assistant", "text":"", "tool_calls":[{"id":"one","name":"todo","input":{"update":[{"name":"task","status":"completed"}]}}]},
            {"seq": 5, "role":"tool", "text":"", "created_at":"2026-12-16T21:07:00-08:00", "tool_results":[{"tool_use_id":"one","content":"ok"}]},
            {"seq": 6, "role":"assistant", "text":"", "tool_calls":[{"id":"two","name":"todo","input":{"update":[{"name":"late","status":"completed"}]}}]},
            {"seq": 7, "role":"tool", "text":"", "created_at":"2026-12-17T05:10:00Z", "tool_results":[{"tool_use_id":"two","content":"failed","is_error":true}]},
            {"seq": 8, "role":"assistant", "text":"Done", "created_at":"2026-12-17T05:12:00Z"}
        ])).unwrap();
        let mut state = crate::SessionState::default();
        let pages = crate::session::SyncedPages::default().prepend(messages[1..].to_vec(), true).install(&mut state);
        assert_eq!(state.todo_finished_at_ms, None);
        pages.prepend(messages[..1].to_vec(), false).install(&mut state);
        assert_eq!(state.todo_finished_at_ms, crate::timing::timestamp_ms("2026-12-17T05:07:00Z"));
        assert_eq!(last_change(&state.transcript), Some(0));
        state.apply_synced_messages(vec![]);
        assert_eq!(state.todo_finished_at_ms, None);
    }

    #[test]
    fn completion_clock_only_starts_on_observed_transition() {
        let mut session = crate::SessionState::default();
        session.session_id = Some("here".into());
        let event = |id: &str, status: &str| {
            let mut state = TodoSnapshot::default();
            apply(&mut state, &serde_json::json!({"todos":[{"name":"task","status":status}]}).to_string());
            crate::ConnectionOutput::Event(crate::ApiEvent::TodoState { session_id: id.into(), state })
        };
        session.apply(event("here", "completed"));
        assert_eq!(session.todo_finished_at_ms, None);
        session.apply(event("here", "pending"));
        session.apply(event("other", "completed"));
        assert_eq!(session.todo_finished_at_ms, None);
        session.apply(event("here", "completed"));
        let original = session.todo_finished_at_ms.unwrap();
        session.apply(event("here", "completed"));
        assert_eq!(session.todo_finished_at_ms, Some(original));
        session.apply(event("here", "in_progress"));
        assert_eq!(session.todo_finished_at_ms, None);
    }

    #[test]
    fn completion_waits_for_every_lane_and_combines_repeated_phases() {
        let mut s = TodoSnapshot::default();
        assert_eq!(finished_lanes(&s), None);
        apply(&mut s, r#"{"todos":[{"name":"ungrouped","status":"completed"},{"name":"first","status":"completed","group":"  one  lane ","stage":1},{"name":"other","status":"cancelled","group":"two","stage":2}] ,"add":[{"name":"last","lane":"one lane","phase":3,"status":"pending"}]}"#);
        assert_eq!(finished_lanes(&s), None);
        apply(&mut s, r#"{"update":[{"name":"last","status":"completed"}]}"#);
        assert_eq!(finished_lanes(&s).unwrap(), [
            FinishedLane { label: "one lane".into(), marks: vec![Mark::Done, Mark::Done] },
            FinishedLane { label: "two".into(), marks: vec![Mark::Cancelled] },
            FinishedLane { label: "other".into(), marks: vec![Mark::Done] },
        ]);
        apply(&mut s, r#"{"update":[{"name":"last","status":"in_progress"}]}"#);
        assert!(finished_lanes(&s).is_none());
        apply(&mut s, r#"{"cancel":[{"name":"last"},{"name":"first"},{"name":"other"}]}"#);
        assert_eq!(finished_lanes(&s).unwrap()[0].label, "Todo completion");
    }

    #[test]
    fn modern_pauses_replay_and_clear_without_losing_item_fields() {
        let mut s = TodoSnapshot::default();
        apply(&mut s, r#"{"todos":[{"name":"login","status":"in_progress","assigned_to":"@self","requires_user_auth":{"reason":"2FA"}},{"name":"job","status":"pending","waiting_on":{"ids":["task-1"],"reason":"build"}}]}"#);
        assert_eq!(mark(&s.todos[0]), Mark::CompletelyBlocked);
        assert_eq!(board(&s).blockers().next().unwrap().1, "2FA");
        assert_eq!(s.todos[0].assigned_to.as_deref(), Some("@self"));
        assert_eq!(mark(&s.todos[1]), Mark::Blocked);
        assert_eq!(s.todos[1].waiting_reason.as_deref(), Some("build"));
        apply(&mut s, r#"{"update":[{"name":"login","requires_user_auth":null},{"name":"job","waiting_on":null}]}"#);
        assert_eq!(mark(&s.todos[0]), Mark::SelfActive);
        assert_eq!(mark(&s.todos[1]), Mark::Open);
        assert!(s.todos[1].waiting_reason.is_none());
    }

    #[test]
    fn legacy_external_blockers_and_finished_items() {
        let mut s = TodoSnapshot::default();
        apply(&mut s, r#"{"todos":[{"name":"wait","status":"pending","external_blocker":{"reason":"API unavailable"}}]}"#);
        assert_eq!(mark(&s.todos[0]), Mark::Blocked);
        apply(&mut s, r#"{"update":[{"name":"wait","external_blocker":null}]}"#);
        assert_eq!(mark(&s.todos[0]), Mark::Open);
        apply(&mut s, r#"{"update":[{"name":"wait","completely_blocked":{"reason":"credential"},"status":"completed"}]}"#);
        assert_eq!(mark(&s.todos[0]), Mark::Done);
        assert_eq!(board(&s).blockers().count(), 0);
    }

    #[test]
    fn legacy_snapshot_cache_adapter_and_modern_precedence() {
        #[derive(serde::Deserialize)]
        struct Cache {
            #[serde(default, deserialize_with = "deserialize_optional_snapshot")]
            snapshot: Option<TodoSnapshot>,
        }
        let mut snapshot = serde_json::to_value(TodoSnapshot::default()).unwrap();
        let mut todo = serde_json::to_value(TodoItem::default()).unwrap();
        todo["content"] = serde_json::json!("cached");
        todo["status"] = serde_json::json!("pending");
        todo["completely_blocked"] = serde_json::json!({"reason":"old credential"});
        snapshot["todos"] = serde_json::json!([todo]);
        let cache: Cache = serde_json::from_value(serde_json::json!({"snapshot":snapshot})).unwrap();
        let s = cache.snapshot.unwrap();
        assert_eq!(mark(&s.todos[0]), Mark::CompletelyBlocked);
        assert_eq!(board(&s).blockers().next().unwrap().1, "old credential");
        snapshot["todos"][0]["requires_user_auth"] = Value::Null;
        let cache: Cache = serde_json::from_value(serde_json::json!({"snapshot":snapshot})).unwrap();
        assert_eq!(mark(&cache.snapshot.unwrap().todos[0]), Mark::Open);
        assert!(serde_json::from_str::<Cache>(r#"{"snapshot":null}"#).unwrap().snapshot.is_none());
        assert!(serde_json::from_str::<Cache>("{}").unwrap().snapshot.is_none());
    }

    #[test]
    fn phases_lanes_and_patches() {
        let mut s = TodoSnapshot::default();
        apply(&mut s, r#"{"plan":{"user_intention":"ship it"},"phases":[
            {"phase":1,"lanes":[{"lane":"core","items":[{"name":"x","status":"pending"},{"name":"y","status":"pending"}]}]},
            {"phase":2,"lanes":[{"lane":"ui","owner":"worker","items":[{"name":"z","status":"pending"}]},{"lane":"docs","items":[{"name":"w","status":"pending"}]}]}]}"#);
        let b = board(&s);
        assert_eq!(b.intention.as_deref(), Some("ship it"));
        assert_eq!(b.phases.len(), 2);
        assert_eq!(b.phases[1].lanes.len(), 2);
        assert_eq!(b.phases[1].lanes[0].owner.as_deref(), Some("worker"));
        apply(&mut s, r#"{"update":[{"name":"x","status":"completed"},{"name":"y","status":"in_progress"},{"name":"w","completely_blocked":{"reason":"needs API key"}}],"add":[{"name":"v","status":"pending","after":"y"}]}"#);
        let b = board(&s);
        assert_eq!(b.phases[0].lanes[0].items.len(), 3);
        assert_eq!(mark(&b.phases[0].lanes[0].items[0]), Mark::Done);
        assert_eq!(b.focus().unwrap().content, "y");
        assert_eq!(b.current_phase(), Some(0));
        assert_eq!(b.blockers().next().unwrap().1, "needs API key");
        apply(&mut s, r#"{"remove":["v"]}"#);
        assert_eq!(board(&s).phases[0].lanes[0].items.len(), 2);
        apply(&mut s, "not json");
        assert_eq!(s.todos.len(), 4);
    }
}
