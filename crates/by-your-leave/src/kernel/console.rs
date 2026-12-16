//! The console's reads (FR-HUM-2): search the log, follow an event to its
//! causes and to everything it caused, and show a goal's tree of tasks and
//! the goals beneath it. They read the log and the projection and append
//! nothing.

use super::*;
use std::collections::BTreeSet;

/// Events a search returns when no limit is given, and the most it returns.
const SEARCH_LIMIT: u64 = 100;
const SEARCH_MAX: u64 = 1000;
/// How deep a trace follows effects, and how many it shows in all: a goal's
/// first event causes the whole goal.
const TRACE_DEPTH: usize = 16;
const TRACE_EFFECTS: usize = 500;

impl Kernel {
    /// Events matching every filter given, in log order (FR-HUM-2). A type
    /// ending in `*` matches by prefix; a goal matches its own events and
    /// those of the goals beneath it; text matches the payload or the actor,
    /// whatever the case. A page is the first matches after `after_seq`, or
    /// the last before `before_seq` (D-110), oldest first either way.
    pub(super) fn search_log(
        &self,
        event_type: Option<&str>,
        goal: Option<&str>,
        text: Option<&str>,
        after_seq: Option<u64>,
        before_seq: Option<u64>,
        limit: Option<u64>,
    ) -> Result<Value, String> {
        if after_seq.is_some() && before_seq.is_some() {
            return Err("page forward (`after_seq`) or backward (`before_seq`), not both".into());
        }
        let goal: Option<GoalId> = match goal {
            Some(g) => Some(g.parse().map_err(|_| "not a goal id".to_owned())?),
            None => None,
        };
        let text = text.map(str::to_lowercase).filter(|t| !t.is_empty());
        let limit = limit.unwrap_or(SEARCH_LIMIT).clamp(1, SEARCH_MAX) as usize;
        let type_matches = |t: &str| match event_type {
            None => true,
            Some(want) => match want.strip_suffix('*') {
                Some(prefix) => t.starts_with(prefix),
                None => t == want,
            },
        };
        let tree = goal.map(|g| self.goal_and_beneath(g));
        let events = self
            .log
            .read_after(after_seq.unwrap_or(0), usize::MAX)
            .map_err(|e| e.to_string())?;
        let matching = events
            .iter()
            .take_while(|e| before_seq.is_none_or(|b| e.seq < b))
            .filter(|e| type_matches(&e.event_type))
            .filter(|e| match &tree {
                Some(tree) => e.goal.is_some_and(|g| tree.contains(&g.goal_id)),
                None => true,
            })
            .filter(|e| match &text {
                Some(t) => {
                    let actor = serde_json::to_string(&e.actor).unwrap_or_default();
                    format!("{} {actor}", e.payload)
                        .to_lowercase()
                        .contains(t.as_str())
                }
                None => true,
            });
        let (found, more) = page(matching, limit, before_seq.is_some());
        let found: Vec<Value> = found.into_iter().map(event_json).collect();
        Ok(json!({ "events": found, "more": more }))
    }

    /// A goal and every goal beneath it.
    fn goal_and_beneath(&self, goal: GoalId) -> BTreeSet<GoalId> {
        let mut tree = BTreeSet::from([goal]);
        let mut grew = true;
        while grew {
            grew = false;
            for (id, g) in &self.state.goals {
                if g.parent.is_some_and(|p| tree.contains(&p)) && tree.insert(*id) {
                    grew = true;
                }
            }
        }
        tree
    }

    /// An event, its causes back to the first, and what it caused (FR-HUM-2).
    pub(super) fn trace(&self, event: &str) -> Result<Value, String> {
        let id: EventId = event.parse().map_err(|_| "not an event id".to_owned())?;
        let err = |e: LogError| e.to_string();
        let Some(e) = self.log.get(id).map_err(err)? else {
            return Err(format!("there is no event {event}"));
        };
        let mut causes = Vec::new();
        let mut cause = e.caused_by;
        while let Some(c) = cause {
            let Some(c) = self.log.get(c).map_err(err)? else {
                break;
            };
            cause = c.caused_by;
            causes.push(event_json(&c));
        }
        causes.reverse();
        let mut budget = TRACE_EFFECTS;
        let effects = self.effects(id, TRACE_DEPTH, &mut budget).map_err(err)?;
        Ok(json!({
            "event": event_json(&e),
            "causes": causes,
            "effects": effects,
            "complete": budget > 0,
        }))
    }

    fn effects(
        &self,
        id: EventId,
        depth: usize,
        budget: &mut usize,
    ) -> Result<Vec<Value>, LogError> {
        let mut out = Vec::new();
        if depth == 0 {
            return Ok(out);
        }
        for e in self.log.effects_of(id)? {
            if *budget == 0 {
                break;
            }
            *budget -= 1;
            let below = self.effects(e.id, depth - 1, budget)?;
            out.push(json!({ "event": event_json(&e), "effects": below }));
        }
        Ok(out)
    }

    /// A goal, whether it is finished, the tasks of its plan in plan order,
    /// and the goals submitted for it, each as a tree of its own (FR-HUM-2).
    pub(super) fn goal_tree(&self, goal: &str) -> Result<Value, String> {
        let id: GoalId = goal.parse().map_err(|_| "not a goal id".to_owned())?;
        if !self.state.goals.contains_key(&id) {
            return Err(format!("there is no goal {goal}"));
        }
        let events = self.log.read_all().map_err(|e| e.to_string())?;
        let mut per_task: BTreeMap<uuid::Uuid, u64> = BTreeMap::new();
        for e in &events {
            if let Some(t) = e.goal.and_then(|g| g.task_id) {
                *per_task.entry(t.0).or_default() += 1;
            }
        }
        Ok(self.tree_of(id, &per_task, 0))
    }

    fn tree_of(&self, id: GoalId, per_task: &BTreeMap<uuid::Uuid, u64>, depth: u32) -> Value {
        let s = &self.state;
        let tasks: Vec<Value> = s
            .plans
            .get(&id)
            .map(|(_, order)| order.as_slice())
            .unwrap_or_default()
            .iter()
            .filter_map(|t| s.tasks.get(t).map(|task| (t, task)))
            .map(|(t, task)| {
                let status = if task.completed.is_some() {
                    "completed"
                } else if task.failed.is_some() {
                    "failed"
                } else if task.assigned.is_some() {
                    "working"
                } else {
                    "waiting"
                };
                json!({
                    "id": t.0.to_string(),
                    "item": task.item,
                    "role": task.role,
                    "brief": task.brief,
                    "after": task.after,
                    "status": status,
                    "events": per_task.get(&t.0).copied().unwrap_or(0),
                })
            })
            .collect();
        let mut children: Vec<GoalId> = s
            .goals
            .iter()
            .filter(|(_, g)| g.parent == Some(id))
            .map(|(c, _)| *c)
            .collect();
        children.sort();
        // Depth is bounded by the orchestrator's limit (FR-UP-5); this only
        // guards against a log that says otherwise.
        let goals: Vec<Value> = if depth < 32 {
            children
                .into_iter()
                .map(|c| self.tree_of(c, per_task, depth + 1))
                .collect()
        } else {
            Vec::new()
        };
        json!({
            "goal": self.goal_view(id).map(to_value).unwrap_or(Value::Null),
            // Whether the kernel holds the goal finished, as the result read
            // says it: a goal produced with no checker is, though its status
            // reads `produced` (#82). The page offers no cancel for it.
            "finished": self.goal_finished(id),
            "tasks": tasks,
            "goals": goals,
        })
    }
}

/// One page of `matching`, which is in log order: its first `limit`, or
/// with `backward` its last `limit`, oldest first either way; and whether a
/// match was left out on the far side (`more`).
fn page<T>(mut matching: impl Iterator<Item = T>, limit: usize, backward: bool) -> (Vec<T>, bool) {
    if !backward {
        let found: Vec<T> = matching.by_ref().take(limit).collect();
        return (found, matching.next().is_some());
    }
    let mut found = std::collections::VecDeque::with_capacity(limit + 1);
    let mut more = false;
    for m in matching {
        found.push_back(m);
        if found.len() > limit {
            found.pop_front();
            more = true;
        }
    }
    (found.into(), more)
}

#[cfg(test)]
mod tests {
    use super::page;

    #[test]
    fn forward_takes_the_first_and_says_more_when_one_is_left() {
        assert_eq!(page(1..=5, 2, false), (vec![1, 2], true));
        assert_eq!(page(1..=2, 2, false), (vec![1, 2], false));
        assert_eq!(page(1..=1, 2, false), (vec![1], false));
    }

    #[test]
    fn backward_takes_the_last_oldest_first_and_says_more_when_one_is_left_below() {
        assert_eq!(page(1..=5, 2, true), (vec![4, 5], true));
        assert_eq!(page(1..=2, 2, true), (vec![1, 2], false));
        assert_eq!(page(1..=1, 2, true), (vec![1], false));
    }

    #[test]
    fn nothing_matching_gives_an_empty_page_and_no_more() {
        assert_eq!(page(std::iter::empty::<u64>(), 3, false), (vec![], false));
        assert_eq!(page(std::iter::empty::<u64>(), 3, true), (vec![], false));
    }
}
