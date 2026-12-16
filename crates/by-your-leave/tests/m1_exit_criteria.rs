//! M1 exit criteria (`docs/ROADMAP.md`). One section per criterion.

mod common;

use by_your_leave::log::{
    Actor, CausalTree, Event, EventId, GoalId, LogError, NewEvent, Scope, TaskId, Trust,
};
use common::{TempLog, pack, role};
use serde_json::json;
use std::collections::HashMap;

fn goal_submitted(root: GoalId) -> NewEvent {
    NewEvent::new(
        "goal.submitted",
        pack(),
        Actor::Human,
        json!({ "description": "make a thing" }),
    )
    .in_goal(root, root)
}

// ---------------------------------------------------------------------------
// Criterion 1: events can be appended and read back in order. No update or
// delete exists. [FR-LOG-1]
// ---------------------------------------------------------------------------

/// FR-LOG-1: appended events come back in append order, with strictly
/// increasing sequence numbers and every envelope field intact.
#[test]
fn appended_events_read_back_in_order() {
    let mut t = TempLog::new();
    let root = GoalId::new();
    let task = TaskId::new();

    let mut appended: Vec<Event> = Vec::new();
    let first = t.log.append(goal_submitted(root)).unwrap();
    appended.push(first.clone());
    for i in 0..20 {
        let e = t
            .log
            .append(
                NewEvent::new(
                    "task.assigned",
                    pack(),
                    Actor::Kernel,
                    json!({ "role": "doer", "description": format!("step {i}"), "item": "a" }),
                )
                .in_task(root, root, task)
                .caused_by(first.id),
            )
            .unwrap();
        appended.push(e);
    }

    let read = t.log.read_all().unwrap();
    assert_eq!(read, appended);
    assert!(read.windows(2).all(|w| w[0].seq < w[1].seq));

    // Paged reads give the same order.
    let mut paged = Vec::new();
    let mut after = 0;
    loop {
        let page = t.log.read_after(after, 6).unwrap();
        let Some(last) = page.last() else { break };
        after = last.seq;
        paged.extend(page);
    }
    assert_eq!(paged, appended);
}

/// FR-LOG-1: the log survives a restart unchanged, and appends after the
/// restart continue the sequence.
#[test]
fn log_persists_across_reopen() {
    let mut t = TempLog::new();
    let root = GoalId::new();
    let a = t.log.append(goal_submitted(root)).unwrap();
    let before = t.log.read_all().unwrap();

    let mut t = t.reopen();
    assert_eq!(t.log.read_all().unwrap(), before);
    assert_eq!(t.log.get(a.id).unwrap(), Some(a.clone()));

    let b = t
        .log
        .append(
            NewEvent::new(
                "goal.completed",
                pack(),
                Actor::Kernel,
                json!({ "summary": "done" }),
            )
            .in_goal(root, root)
            .caused_by(a.id),
        )
        .unwrap();
    assert!(b.seq > a.seq);
}

/// FR-LOG-1: the store itself refuses UPDATE, DELETE and REPLACE on the
/// events table, even on a direct connection to the file.
#[test]
fn store_refuses_update_delete_and_replace() {
    let mut t = TempLog::new();
    let e = t.log.append(goal_submitted(GoalId::new())).unwrap();
    let before = t.log.read_all().unwrap();
    let path = t.path();
    drop(t.log);

    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch("PRAGMA recursive_triggers = ON;")
        .unwrap();
    let id = e.id.to_string();
    let attempts = [
        format!("UPDATE events SET payload = '{{}}' WHERE id = '{id}'"),
        format!("DELETE FROM events WHERE id = '{id}'"),
        "DELETE FROM events".to_owned(),
        format!(
            "INSERT OR REPLACE INTO events (seq, id, time_ms, type, schema_version, scope, actor, trust, payload) \
             VALUES (1, '{id}', 0, 'goal.submitted', 1, 'kernel', '{{}}', 'authoritative', '{{}}')"
        ),
        format!(
            "INSERT INTO events (id, time_ms, type, schema_version, scope, actor, trust, payload) \
             VALUES ('{id}', 0, 'x', 1, 'kernel', '{{}}', 'authoritative', '{{}}') \
             ON CONFLICT(id) DO UPDATE SET payload = 'tampered'"
        ),
    ];
    for sql in &attempts {
        let err = conn.execute(sql, []).expect_err(sql);
        assert!(err.to_string().contains("append-only"), "{sql}: {err}");
    }
    drop(conn);

    let log = by_your_leave::log::EventLog::open(&path).unwrap();
    assert_eq!(log.read_all().unwrap(), before);
}

// ---------------------------------------------------------------------------
// Criterion 2: an event that does not match its schema is refused. [FR-LOG-3]
// ---------------------------------------------------------------------------

fn assert_refused(t: &mut TempLog, new: NewEvent, check: impl Fn(&LogError) -> bool) {
    let before = t.log.read_all().unwrap();
    let err = t.log.append(new).expect_err("append should be refused");
    assert!(check(&err), "unexpected error: {err}");
    assert_eq!(
        t.log.read_all().unwrap(),
        before,
        "a refused append wrote something"
    );
}

/// FR-LOG-3: payloads that do not match their schema are refused and nothing
/// is written.
#[test]
fn payload_not_matching_schema_is_refused() {
    let mut t = TempLog::new();
    let root = GoalId::new();
    let invalid = |e: &LogError| matches!(e, LogError::InvalidPayload { .. });
    let cases = [
        ("goal.submitted", json!({})),                    // missing field
        ("goal.submitted", json!({ "description": 7 })),  // wrong type
        ("goal.submitted", json!({ "description": "" })), // empty string
        ("goal.submitted", json!({ "description": "x", "extra": 1 })), // unknown field
        ("goal.submitted", json!("just a string")),       // not an object
        ("action.classified", json!({ "class": 4, "basis": "tool" })), // class out of range
        ("timer.fired", json!({ "timer_id": "not-a-uuid" })), // bad format
        (
            "model.called",
            json!({                                         // bad content hash
            "model": "m", "model_version": "1", "request": "abc", "response": "abc",
            "input_tokens": 1, "output_tokens": 1, "cost_micros": 0, "latency_ms": 1 }),
        ),
    ];
    for (ty, payload) in cases {
        let new = NewEvent::new(ty, pack(), Actor::Kernel, payload).in_goal(root, root);
        assert_refused(&mut t, new, invalid);
    }
}

/// FR-LOG-3: an unknown type, or a known type at an unknown schema version,
/// is refused.
#[test]
fn unknown_type_or_version_is_refused() {
    let mut t = TempLog::new();
    let unknown = |e: &LogError| matches!(e, LogError::UnknownType { .. });
    assert_refused(
        &mut t,
        NewEvent::new("goal.teleported", Scope::Kernel, Actor::Kernel, json!({})),
        unknown,
    );
    assert_refused(
        &mut t,
        NewEvent::new(
            "goal.submitted",
            Scope::Kernel,
            Actor::Human,
            json!({ "description": "x" }),
        )
        .schema_version(99),
        unknown,
    );
}

/// FR-LOG-3: a valid event of every catalogue type can be appended, so no
/// schema is accidentally unsatisfiable.
#[test]
fn every_catalogue_type_accepts_a_valid_payload() {
    let mut t = TempLog::new();
    let uuid = EventId::new().to_string();
    let hash = "a".repeat(64);
    let signed = json!({ "device": "desktop", "key": hash, "statement": "s", "signature": "00ff" });
    let samples: HashMap<&str, serde_json::Value> = HashMap::from([
        ("goal.submitted", json!({ "description": "d" })),
        ("goal.completed", json!({ "summary": "s" })),
        ("goal.failed", json!({ "reason": "r" })),
        ("goal.cancelled", json!({ "reason": "r" })),
        ("goal.closed", json!({ "reason": "r" })),
        (
            "goal.reopened",
            json!({ "budgets": { "spend_micros": 1, "model_calls": 2, "actions": 3 } }),
        ),
        (
            "plan.created",
            json!({ "items": [{
                "task_id": uuid, "id": "a", "role": "doer", "brief": "d", "after": [], "fields": {}
            }] }),
        ),
        (
            "task.assigned",
            json!({ "role": "doer", "description": "d", "item": "a" }),
        ),
        ("task.completed", json!({ "summary": "s", "skipped": true })),
        ("task.failed", json!({ "reason": "r" })),
        (
            "task.reopened",
            json!({ "item": "a", "role": "r", "from": "b", "reasons": ["x"], "by": "pack", "reopens": ["b"] }),
        ),
        ("task.blocked", json!({ "need": "n" })),
        ("task.resumed", json!({ "reason": "r" })),
        ("task.timed_out", json!({ "timer_id": uuid })),
        (
            "goals.routed",
            json!({ "goals": [{ "pack": "p", "description": "d" }] }),
        ),
        ("role.invoked", json!({ "role": "doer", "attempt": 1 })),
        (
            "role.output_rejected",
            json!({ "role": "doer", "attempt": 1, "reasons": ["bad"] }),
        ),
        (
            "skill.loaded",
            json!({ "skill": "s", "version": "1", "file": "reference/a.md", "content": hash }),
        ),
        (
            "result.loaded",
            json!({ "goal": uuid, "handle": "e1", "content": hash }),
        ),
        (
            "model.called",
            json!({ "model": "m", "model_version": "1", "request": hash, "response": hash,
            "input_tokens": 1, "output_tokens": 2, "cost_micros": 0, "latency_ms": 3 }),
        ),
        ("work.produced", json!({ "summary": "s", "output": hash })),
        ("check.passed", json!({ "criterion": "c" })),
        ("check.failed", json!({ "criterion": "c", "reason": "r" })),
        ("action.proposed", json!({ "tool": "t", "arguments": {} })),
        (
            "action.classified",
            json!({ "class": 1, "basis": "declared" }),
        ),
        ("action.approved", json!({ "by": "policy" })),
        ("action.rejected", json!({ "by": "human", "reason": "r" })),
        ("action.escalated", json!({ "reason": "r" })),
        (
            "action.executed",
            json!({ "duration_ms": 5, "output": hash }),
        ),
        ("action.failed", json!({ "error": "e" })),
        (
            "action.undone",
            json!({ "action_event_id": uuid, "output": hash }),
        ),
        ("observation.recorded", json!({ "content": hash })),
        (
            "project.synced",
            json!({ "action_event_id": uuid, "project": "alpha", "direction": "in",
                    "from": null, "to": "0123abcd" }),
        ),
        (
            "escalation.raised",
            json!({ "question": "q", "options": ["a", "b"] }),
        ),
        ("escalation.answered", json!({ "answer": "a" })),
        (
            "policy.changed",
            json!({ "key": "threshold", "old": 2, "new": 1 }),
        ),
        ("killswitch.engaged", json!({ "reason": "r" })),
        ("killswitch.released", json!({ "reason": "r" })),
        (
            "knowledge.proposed",
            json!({ "skill": "s", "base_version": "1", "change": "c", "evidence": [uuid] }),
        ),
        ("knowledge.accepted", json!({ "new_version": "2" })),
        ("knowledge.rejected", json!({ "reason": "r" })),
        (
            "timer.set",
            json!({ "timer_id": uuid, "fires_at_ms": 1000, "purpose": "p" }),
        ),
        ("timer.fired", json!({ "timer_id": uuid })),
        (
            "pack.loaded",
            json!({ "name": "p", "version": "1", "limits": {} }),
        ),
        ("pack.removed", json!({ "name": "p" })),
        ("tool.registered", json!({ "name": "t", "version": "1" })),
        (
            "model_adapter.registered",
            json!({ "name": "m", "network": ["api.example.com:443"] }),
        ),
        (
            "commit_identity.changed",
            json!({ "name": "Shoggoth", "email": "shoggoth@localhost" }),
        ),
        (
            "tool_sandbox.changed",
            json!({ "state": "proven", "trigger": "start", "images": ["i:1"],
                    "engine": { "id": "E1", "version": "29.1.2", "kernel": "6.6" } }),
        ),
        ("skill.registered", json!({ "name": "s", "version": "1" })),
        ("config.warning", json!({ "code": "c", "message": "m" })),
        (
            "client.refused",
            json!({ "operation": "answer", "reason": "r" }),
        ),
        ("chat.said", json!({ "text": "hello" })),
        (
            "chat.replied",
            json!({ "text": "hi", "requests": [{ "op": "status" }] }),
        ),
        (
            "chat.handled",
            json!({ "results": [{ "op": "status", "result": {} }, { "op": "x", "error": "e" }] }),
        ),
        (
            "chat.goal_finished",
            json!({ "goal": uuid, "outcome": "failed", "reason": "r" }),
        ),
        ("chat.refused", json!({ "reason": "r" })),
        ("chat.failed", json!({ "reason": "r" })),
        ("role.started", json!({ "input": hash })),
        ("review.sampled", json!({ "action": uuid, "rate": 0.05 })),
        ("sample.reviewed", json!({ "verdict": "ok", "note": "n" })),
        ("knowledge.reverted", json!({ "reason": "r" })),
        (
            "replay.finished",
            json!({ "invocation": uuid, "replay": uuid, "model": "m", "calls": 1,
                    "cost_micros": 0, "identical": true, "outcome": "action.proposed" }),
        ),
        (
            "retention.applied",
            json!({ "days": 30, "cutoff_ms": 1000, "expired": 2 }),
        ),
        (
            "device.enrolled",
            json!({ "name": "desktop", "public_key": "00ff", "key": "0".repeat(64),
                    "how": "first", "signed": signed.clone() }),
        ),
        (
            "device.revoked",
            json!({ "name": "laptop", "reason": "r", "signed": signed.clone() }),
        ),
        (
            "authority.refused",
            json!({ "operation": "set_policy", "reason": "r", "device": "laptop" }),
        ),
        (
            "phone.paired",
            json!({ "name": "pixel", "code_hash": hash, "claim_by_ms": 600_000, "signed": signed.clone() }),
        ),
        (
            "phone.claimed",
            json!({ "name": "pixel", "session_hash": hash }),
        ),
        ("phone.unpaired", json!({ "name": "pixel", "reason": "r" })),
    ]);
    let types: Vec<(String, u32)> = t
        .log
        .catalogue()
        .types()
        .map(|(ty, v)| (ty.to_owned(), v))
        .collect();
    let distinct: std::collections::BTreeSet<&str> =
        types.iter().map(|(t, _)| t.as_str()).collect();
    assert_eq!(
        distinct.len(),
        samples.len(),
        "a catalogue type has no sample here"
    );
    // Later versions whose sample differs from the first version's.
    let later: HashMap<(&str, u32), serde_json::Value> = HashMap::from([
        (
            ("pack.loaded", 3),
            json!({ "name": "p", "version": "1", "limits": {}, "sensitive": false }),
        ),
        (
            ("model_adapter.registered", 2),
            json!({ "name": "m", "network": ["localhost:11434"], "local": true }),
        ),
        (
            ("tool.registered", 2),
            json!({ "name": "t", "version": "1", "network": null }),
        ),
        (
            ("escalation.answered", 2),
            json!({ "answer": "approve", "signed": signed.clone() }),
        ),
        (
            ("action.approved", 2),
            json!({ "by": "human", "delay_seconds": 600 }),
        ),
        (
            ("action.classified", 2),
            json!({ "class": 1, "basis": "b", "amount": 12 }),
        ),
        (
            ("goal.submitted", 3),
            json!({ "description": "d", "parent": uuid, "depth": 1 }),
        ),
        (
            ("goal.submitted", 4),
            json!({ "description": "d", "learn": {
                "pack": "p", "role": "r", "check": "c",
                "failures": [{ "event": uuid, "reason": "r", "work": { "summary": "s" } }],
                "skills": [{ "name": "s", "version": "1", "file": "SKILL.md", "text": "t" }]
            } }),
        ),
        (
            ("goal.submitted", 5),
            json!({ "description": "d", "open": true, "budgets": { "spend_micros": 1 },
                    "signed": signed.clone() }),
        ),
        (
            ("goal.submitted", 6),
            json!({ "description": "d", "under": uuid, "project": "p", "simulate": false }),
        ),
        (
            ("escalation.raised", 4),
            json!({ "question": "q", "options": ["approve", "reject"], "quoted": ["their words"] }),
        ),
        (
            ("model.called", 2),
            json!({ "model": "m", "model_version": "v", "request": hash, "response": hash,
                    "input_tokens": 1, "output_tokens": 1, "cost_micros": 0, "latency_ms": 1,
                    "requests": 2 }),
        ),
        (
            ("goal.submitted", 7),
            json!({ "description": "d", "parent": uuid, "depth": 1, "item": 0 }),
        ),
        (
            ("goals.routed", 2),
            json!({ "goals": [
                { "id": "a", "pack": "p", "description": "d" },
                { "pack": "q", "description": "e", "after": ["a"] }
            ] }),
        ),
        (
            ("policy.changed", 3),
            json!({ "key": "budget.actions", "old": 40, "new": 50, "goal": uuid }),
        ),
        (
            ("knowledge.accepted", 2),
            json!({ "new_version": "2", "note": "n" }),
        ),
        (
            ("knowledge.proposed", 2),
            json!({ "skill": "s", "file": "SKILL.md", "base_version": "1", "content": hash,
                    "rationale": "r", "evidence": [uuid], "from_observation": false }),
        ),
        (
            ("escalation.raised", 5),
            json!({ "question": "q", "options": ["answer", "retry", "stop"],
                    "quoted": ["the need", "why"], "need": uuid }),
        ),
        (
            ("task.resumed", 3),
            json!({ "blocked": uuid, "met": true, "outcomes": [], "answer": "a" }),
        ),
        (
            ("goal.submitted", 8),
            json!({ "description": "d", "project": "p", "project_from": "config" }),
        ),
        (
            ("goal.submitted", 9),
            json!({ "description": "d", "parent": uuid, "depth": 1, "project": "p",
                    "project_from": "config" }),
        ),
        (
            ("goal.submitted", 10),
            json!({ "description": "d", "under": uuid, "project": "p", "project_from": "config" }),
        ),
        (
            ("goal.submitted", 11),
            json!({ "description": "d", "parent": uuid, "depth": 1, "item": 0, "project": "p",
                    "project_from": "config" }),
        ),
        (
            ("task.resumed", 2),
            json!({ "blocked": uuid, "met": true, "outcomes": [
                { "goal": uuid, "pack": "p", "status": "completed", "summary": "s" }
            ] }),
        ),
    ]);
    for (ty, v) in types {
        let payload = later
            .get(&(ty.as_str(), v))
            .or_else(|| samples.get(ty.as_str()))
            .unwrap_or_else(|| panic!("no sample for {ty}"));
        t.log
            .append(
                NewEvent::new(&ty, Scope::Kernel, Actor::Kernel, payload.clone()).schema_version(v),
            )
            .unwrap_or_else(|e| panic!("{ty} v{v}: {e}"));
    }
}

/// FR-LOG-3: every schema file on disk is in the catalogue and every
/// catalogue entry has a file, so the two cannot drift apart.
#[test]
fn schema_files_match_catalogue() {
    let t = TempLog::new();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/kernel");
    let mut on_disk = Vec::new();
    for ty in std::fs::read_dir(&dir).unwrap() {
        let ty = ty.unwrap();
        for v in std::fs::read_dir(ty.path()).unwrap() {
            let name = v.unwrap().file_name().into_string().unwrap();
            let version: u32 = name.strip_suffix(".json").unwrap().parse().unwrap();
            on_disk.push((ty.file_name().into_string().unwrap(), version));
        }
    }
    on_disk.sort();
    let mut listed: Vec<(String, u32)> = t
        .log
        .catalogue()
        .types()
        .map(|(ty, v)| (ty.to_owned(), v))
        .collect();
    listed.sort();
    assert_eq!(on_disk, listed);
}

/// FR-LOG-3, FR-LOG-4: a cause that is not in the log is refused.
#[test]
fn unknown_cause_is_refused() {
    let mut t = TempLog::new();
    let missing = EventId::new();
    assert_refused(
        &mut t,
        goal_submitted(GoalId::new()).caused_by(missing),
        |e| matches!(e, LogError::UnknownCause(id) if *id == missing),
    );
}

/// The envelope's trust field comes from the actor, never from the caller.
#[test]
fn trust_is_derived_from_actor() {
    let mut t = TempLog::new();
    let cases = [
        (Actor::Human, Trust::Authoritative),
        (Actor::Orchestrator, Trust::Authoritative),
        (Actor::Kernel, Trust::Authoritative),
        (role("doer"), Trust::Proposal),
        (
            Actor::Tool {
                name: "fs".to_owned(),
            },
            Trust::Observation,
        ),
    ];
    for (actor, trust) in cases {
        let e = t
            .log
            .append(NewEvent::new(
                "observation.recorded",
                Scope::Kernel,
                actor,
                json!({ "content": "b".repeat(64) }),
            ))
            .unwrap();
        assert_eq!(e.trust, trust);
        assert_eq!(t.log.get(e.id).unwrap().unwrap().trust, trust);
    }
}

/// The name `kernel` is reserved and cannot be used as a pack name.
#[test]
fn kernel_is_not_a_pack_name() {
    assert!(Scope::pack("kernel").is_err());
    assert!(Scope::pack("").is_err());
    assert_eq!(Scope::pack("games").unwrap().as_str(), "games");
}

// ---------------------------------------------------------------------------
// Criterion 3: a tree of events can be rebuilt from cause links alone.
// [FR-LOG-4]
// ---------------------------------------------------------------------------

/// FR-LOG-4: run a small task tree interleaved with an unrelated goal, then
/// rebuild both trees from a fresh read of the log using cause links only, and
/// compare with what the run recorded.
#[test]
fn tree_rebuilds_from_cause_links() {
    let mut t = TempLog::new();
    let mut expected_parent: HashMap<EventId, Option<EventId>> = HashMap::new();
    let mut record = |t: &mut TempLog, new: NewEvent| -> EventId {
        let cause = new.caused_by;
        let e = t.log.append(new).unwrap();
        expected_parent.insert(e.id, cause);
        e.id
    };

    let g1 = GoalId::new();
    let g2 = GoalId::new();
    let (t1, t2) = (TaskId::new(), TaskId::new());

    let root1 = record(&mut t, goal_submitted(g1));
    let root2 = record(&mut t, goal_submitted(g2)); // unrelated, interleaved
    let plan = record(
        &mut t,
        NewEvent::new(
            "plan.created",
            pack(),
            role("planner"),
            json!({ "items": [
                { "task_id": t1.0.to_string(), "id": "a", "role": "doer", "brief": "a",
                  "after": [], "fields": {} },
                { "task_id": t2.0.to_string(), "id": "b", "role": "doer", "brief": "b",
                  "after": [], "fields": {} },
            ]}),
        )
        .in_goal(g1, g1)
        .caused_by(root1),
    );
    let mut leaves = Vec::new();
    for task in [t1, t2] {
        let assigned = record(
            &mut t,
            NewEvent::new(
                "task.assigned",
                pack(),
                Actor::Kernel,
                json!({ "role": "doer", "description": "x", "item": "a" }),
            )
            .in_task(g1, g1, task)
            .caused_by(plan),
        );
        let work = record(
            &mut t,
            NewEvent::new(
                "work.produced",
                pack(),
                role("doer"),
                json!({ "output": "b".repeat(64) }),
            )
            .in_task(g1, g1, task)
            .caused_by(assigned),
        );
        // Unrelated goal makes progress between steps.
        record(
            &mut t,
            NewEvent::new(
                "goal.cancelled",
                pack(),
                Actor::Human,
                json!({ "reason": "noise" }),
            )
            .in_goal(g2, g2)
            .caused_by(root2),
        );
        leaves.push(record(
            &mut t,
            NewEvent::new(
                "check.passed",
                pack(),
                role("checker"),
                json!({ "criterion": "c" }),
            )
            .in_task(g1, g1, task)
            .caused_by(work),
        ));
    }
    record(
        &mut t,
        NewEvent::new(
            "goal.completed",
            pack(),
            Actor::Kernel,
            json!({ "summary": "ok" }),
        )
        .in_goal(g1, g1)
        .caused_by(leaves[1]),
    );

    // Rebuild from a fresh read after a restart, using only cause links.
    let t = t.reopen();
    let tree = CausalTree::from_events(t.log.read_all().unwrap());

    assert_eq!(tree.roots(), &[root1, root2]);
    for (id, cause) in &expected_parent {
        assert_eq!(tree.parent(*id), *cause, "parent of {id}");
    }

    let shape = |root| -> Vec<String> {
        tree.subtree(root)
            .into_iter()
            .map(|id| {
                let depth = std::iter::successors(Some(id), |&i| tree.parent(i)).count() - 1;
                format!("{}{}", "  ".repeat(depth), tree.get(id).unwrap().event_type)
            })
            .collect()
    };
    assert_eq!(
        shape(root1),
        [
            "goal.submitted",
            "  plan.created",
            "    task.assigned",
            "      work.produced",
            "        check.passed",
            "    task.assigned",
            "      work.produced",
            "        check.passed",
            "          goal.completed",
        ]
    );
    assert_eq!(
        shape(root2),
        ["goal.submitted", "  goal.cancelled", "  goal.cancelled"]
    );

    // Every event of goal 1 is in its tree, and none of goal 2's.
    let in_tree: std::collections::HashSet<_> = tree.subtree(root1).into_iter().collect();
    for e in t.log.read_all().unwrap() {
        let of_g1 = e.goal.is_some_and(|g| g.root_goal_id == g1);
        assert_eq!(in_tree.contains(&e.id), of_g1, "{} {}", e.event_type, e.id);
    }
}

// ---------------------------------------------------------------------------
// Criterion 4: the previous-hash field exists in the envelope. It was
// reserved here and is filled and checked from M8. [FR-LOG-6]
// ---------------------------------------------------------------------------

/// The envelope carries `prev_hash` and the store has a column for it. From
/// M8 the first event is chained to `GENESIS` (`m8_exit_criteria`).
#[test]
fn previous_hash_field_is_in_the_envelope_and_the_store() {
    let mut t = TempLog::new();
    let e = t.log.append(goal_submitted(GoalId::new())).unwrap();
    assert_eq!(e.prev_hash.as_deref(), Some(by_your_leave::log::GENESIS));
    assert_eq!(t.log.get(e.id).unwrap().unwrap().prev_hash, e.prev_hash);
    let serialized = serde_json::to_value(&e).unwrap();
    assert!(serialized.as_object().unwrap().contains_key("prev_hash"));

    let conn = rusqlite::Connection::open(t.path()).unwrap();
    let columns: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info('events')")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(columns.contains(&"prev_hash".to_owned()), "{columns:?}");
}
