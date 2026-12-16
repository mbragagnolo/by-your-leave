//! Earlier results (D-81, D-86). A role in a goal filed under an open root
//! is given a list of the goals filed under that root before its own, and
//! of the goals the orchestrator routed for each, built by code from the
//! log. A role in a routed goal is also given the goals it comes after. Each
//! entry has a short handle the kernel assigns from its place: `e3` for the
//! third earlier goal, `e3.2` for the second goal of its routing, `b1` for
//! the first goal this one comes after. The role asks for one whole result
//! with `{"goal_result": "<handle>"}`; the kernel logs `result.loaded` and
//! invokes the role again, the result now one of its steps.
//!
//! Handles never change during a goal's life: the goals filed before its
//! own are fixed when it is filed, and a routing's goals have their place
//! from the moment of routing, submitted or not.

use super::*;

/// How much of an entry's description and outcome the list gives, in
/// characters (D-81): the list is in every invocation.
const MAX_ENTRY_CHARS: usize = 300;

/// One goal a role may be told about and ask for.
pub(super) struct Askable {
    pub handle: String,
    /// `None` for a goal of a routing that was never submitted.
    pub goal: Option<GoalId>,
    pub pack: String,
    pub description: String,
}

fn cut(text: &str) -> String {
    if text.chars().count() > MAX_ENTRY_CHARS {
        format!(
            "{}… (cut)",
            text.chars().take(MAX_ENTRY_CHARS).collect::<String>()
        )
    } else {
        text.to_owned()
    }
}

impl Kernel {
    /// The goals a routed goal comes after (D-79), in the routing's order,
    /// each with its handle `b1`, `b2`… and the routing's entry for it.
    pub(super) fn predecessors(
        &self,
        goal: Option<crate::log::GoalContext>,
    ) -> Result<Vec<(String, GoalId, Value)>, KernelError> {
        let s = &self.state;
        let Some(g) = goal else { return Ok(vec![]) };
        let Some(rid) = s.routed_goal.get(&g.goal_id) else {
            return Ok(vec![]);
        };
        let Some(r) = s.routings.get(rid) else {
            return Ok(vec![]);
        };
        let Some(mine) = r
            .items
            .iter()
            .find(|(_, id)| **id == g.goal_id)
            .map(|(n, _)| *n)
        else {
            return Ok(vec![]);
        };
        let Some(routed) = self.log.get(*rid)? else {
            return Ok(vec![]);
        };
        let goals = routed.payload["goals"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let after = goals.get(mine).map(after_of).unwrap_or_default();
        let mut out = Vec::new();
        for (n, p) in goals.iter().enumerate() {
            let Some(id) = p["id"].as_str() else { continue };
            if !after.contains(&id) {
                continue;
            }
            let Some(before) = r.items.get(&n) else {
                continue;
            };
            out.push((format!("b{}", out.len() + 1), *before, p.clone()));
        }
        Ok(out)
    }

    /// The goals filed under the same open root before this goal's own
    /// (D-80, D-81), in log order, each followed by the goals the
    /// orchestrator routed for it. Empty for a goal under no open root.
    pub(super) fn earlier_goals(
        &self,
        goal: Option<crate::log::GoalContext>,
    ) -> Result<Vec<Askable>, KernelError> {
        let s = &self.state;
        let Some(g) = goal else { return Ok(vec![]) };
        let mine = g.root_goal_id;
        let Some(root) = s.open_root_of(mine) else {
            return Ok(vec![]);
        };
        let Some(open) = s.open_roots.get(&root) else {
            return Ok(vec![]);
        };
        let earlier = match open.filed.iter().position(|f| *f == mine) {
            Some(p) => &open.filed[..p],
            None => &open.filed[..],
        };
        let mut out = Vec::new();
        for (i, f) in earlier.iter().enumerate() {
            let Some(state) = s.goals.get(f) else {
                continue;
            };
            let handle = format!("e{}", i + 1);
            out.push(Askable {
                handle: handle.clone(),
                goal: Some(*f),
                pack: state.pack.clone(),
                description: state.description.clone(),
            });
            // The routing of the request itself, not of a need beneath it.
            let routing = s
                .routings
                .iter()
                .find(|(_, r)| r.need.is_none() && r.goal.is_some_and(|c| c.goal_id == *f));
            let Some((rid, r)) = routing else { continue };
            let Some(routed) = self.log.get(*rid)? else {
                continue;
            };
            for (n, p) in routed.payload["goals"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                out.push(Askable {
                    handle: format!("{handle}.{}", n + 1),
                    goal: r.items.get(&n).copied(),
                    pack: p["pack"].as_str().unwrap_or_default().to_owned(),
                    description: p["description"].as_str().unwrap_or_default().to_owned(),
                });
            }
        }
        Ok(out)
    }

    /// Everything a role may ask for: the earlier goals, then the goals its
    /// goal comes after.
    fn askable(&self, goal: Option<crate::log::GoalContext>) -> Result<Vec<Askable>, KernelError> {
        let mut out = self.earlier_goals(goal)?;
        for (handle, g, p) in self.predecessors(goal)? {
            out.push(Askable {
                handle,
                goal: Some(g),
                pack: p["pack"].as_str().unwrap_or_default().to_owned(),
                description: p["description"].as_str().unwrap_or_default().to_owned(),
            });
        }
        Ok(out)
    }

    /// An entry's outcome as the list gives it: completed with its
    /// summary, failed with its reason, unfinished, or not started.
    fn outcome_of(&self, goal: Option<GoalId>) -> Result<(&'static str, String), KernelError> {
        let Some(goal) = goal else {
            return Ok(("not started", String::new()));
        };
        Ok(match self.goal_result(goal)? {
            Some((GoalStatus::Failed { reason }, _)) => ("failed", reason),
            Some((status, output)) if status.is_final() || self.goal_finished(goal) => (
                "completed",
                output
                    .and_then(|o| o["summary"].as_str().map(str::to_owned))
                    .unwrap_or_default(),
            ),
            _ => ("unfinished", String::new()),
        })
    }

    /// The list of earlier goals as a role's context gives it (D-81): each
    /// entry's handle, pack, description and outcome, the text cut at a
    /// fixed size. Built by code, with no model call.
    /// To a hosted role, a sensitive pack's goal is listed with its outcome
    /// and no text of it (D-108).
    pub(super) fn earlier_goals_context(
        &self,
        goal: Option<crate::log::GoalContext>,
        hosted: bool,
    ) -> Result<Vec<Value>, KernelError> {
        let mut out = Vec::new();
        for a in self.earlier_goals(goal)? {
            let (outcome, mut text) = self.outcome_of(a.goal)?;
            if hosted && self.sensitive_pack(&a.pack) {
                text.clear();
            }
            let mut entry = json!({
                "handle": a.handle,
                "pack": a.pack,
                "description": cut(&a.description),
                "outcome": outcome,
            });
            if !text.is_empty() {
                let key = if outcome == "failed" {
                    "reason"
                } else {
                    "summary"
                };
                entry[key] = json!(cut(&text));
            }
            out.push(entry);
        }
        Ok(out)
    }

    /// A role asks for an earlier goal's whole result (D-81, D-86). The
    /// handle must be one it was given, for a goal that completed with work
    /// of its own, and not one already loaded on this line of work; a hosted
    /// role may not load a sensitive pack's (D-108).
    /// Otherwise the request is rejected as invalid output, with the reason.
    pub(super) fn load_result(
        &mut self,
        invoked: &Event,
        role: &RoleConfig,
        attempt: u32,
        handle: &str,
    ) -> Result<(), KernelError> {
        let refuse = |why: String| Err::<(), _>(vec![why]);
        let found = if role.routes {
            None
        } else {
            self.askable(invoked.goal)?
                .into_iter()
                .find(|a| a.handle == handle)
        };
        let checked = match &found {
            Some(a) if self.hosted_role(role) && self.sensitive_pack(&a.pack) => refuse(format!(
                "goal `{handle}` is a sensitive pack's: its result reaches no hosted model \
                 (D-108)"
            )),
            None => refuse(format!(
                "`{handle}` is not a goal you may ask for: use a handle from the list of \
                 earlier goals, or of the goals this goal comes after"
            )),
            Some(Askable { goal: None, .. }) => refuse(format!(
                "goal `{handle}` never started, so it has no result"
            )),
            Some(Askable { goal: Some(g), .. }) => match self.goal_result(*g)? {
                Some((GoalStatus::Failed { reason }, _)) => refuse(format!(
                    "goal `{handle}` failed ({reason}), so it has no result"
                )),
                _ if !self.goal_finished(*g) => refuse(format!(
                    "goal `{handle}` has not finished, so it has no result yet"
                )),
                _ if self.goal_output_hash(*g)?.is_none() => {
                    let routed: Vec<String> = self
                        .earlier_goals(invoked.goal)?
                        .into_iter()
                        .filter(|a| a.handle.starts_with(&format!("{handle}.")))
                        .map(|a| format!("`{}`", a.handle))
                        .collect();
                    refuse(if routed.is_empty() {
                        format!("goal `{handle}` handed in no work of its own")
                    } else {
                        format!(
                            "goal `{handle}` handed in no work of its own: ask for the goals \
                             routed for it, {}",
                            routed.join(", ")
                        )
                    })
                }
                _ if self.result_loaded(invoked.goal, *g) => refuse(format!(
                    "you already loaded the result of goal `{handle}`: it is in your steps"
                )),
                _ => Ok(()),
            },
        };
        if let Err(reasons) = checked {
            return self.reject(invoked, &role.name, attempt, reasons);
        }
        let goal = found.and_then(|a| a.goal).expect("checked above");
        let mut payload = json!({ "goal": goal.to_string(), "handle": handle });
        if self.goal_output_expired(goal)? {
            payload["expired"] = json!(true);
        } else {
            payload["content"] = json!(self.goal_output_hash(goal)?.expect("checked above"));
        }
        self.append(kernel_event(invoked, "result.loaded", payload))?;
        Ok(())
    }

    /// Whether this line of work already loaded the result of `goal`.
    fn result_loaded(&self, at: Option<crate::log::GoalContext>, goal: GoalId) -> bool {
        let Some(g) = at else { return false };
        self.state
            .steps
            .get(&g.thread())
            .into_iter()
            .flatten()
            .any(|id| {
                self.state
                    .results_loaded
                    .get(id)
                    .is_some_and(|(_, l)| *l == goal)
            })
    }

    /// A loaded result as a step of the history (D-81): where it was
    /// loaded, so loading one moves nothing before it (B-73).
    pub(super) fn result_step(&self, id: EventId) -> Result<Option<Step>, KernelError> {
        let Some((handle, goal)) = self.state.results_loaded.get(&id) else {
            return Ok(None);
        };
        let Some(e) = self.log.get(id)? else {
            return Ok(None);
        };
        let (pack, description) = self
            .state
            .goals
            .get(goal)
            .map(|g| (g.pack.clone(), g.description.clone()))
            .unwrap_or_default();
        let work = match e.payload["content"].as_str() {
            Some(h) => self.log.get_json(h)?,
            None => None,
        };
        let expired =
            e.payload["expired"] == true || (work.is_none() && e.payload["content"].is_string());
        Ok(Some(Step::Result {
            handle: handle.clone(),
            pack,
            description,
            work: if expired { None } else { work },
            expired,
        }))
    }
}
