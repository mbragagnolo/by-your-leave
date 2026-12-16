//! Long-running work under one root goal (D-80). A root goal opened to stay
//! open is one piece of work: later goals are filed under it, by the human
//! or by a chat, for one pack or several, over weeks. It belongs to no pack
//! and wakes no role. A goal filed under it is a root of its own, so its
//! pack's root-goal limits, the depth limit and every existing total keep
//! their meaning; the open root adds its own budgets, on the total of
//! everything filed under it over its whole life.
//!
//! The human or the model client that opened it closes it; only the human
//! reopens it, setting its budgets again, signed once a device is enrolled.

use super::*;
use crate::protocol::human::{OpenRootView, RootBudgets};

impl Kernel {
    /// Open a root goal that stays open (D-80), from `actor`: the human, or
    /// a model client, which opens it with the default budgets.
    pub(super) fn open_root(
        &mut self,
        actor: Actor,
        description: &str,
        budgets: Option<&RootBudgets>,
    ) -> Result<GoalId, String> {
        if description.trim().is_empty() {
            return Err("an open root needs a description".into());
        }
        let goal = GoalId::new();
        let mut payload = json!({ "description": description, "open": true });
        if let Some(b) = budgets.filter(|b| any_budget(b)) {
            payload["budgets"] = to_value(b);
        }
        let event = self.under_signature(
            NewEvent::new("goal.submitted", Scope::Kernel, actor, payload)
                .schema_version(5)
                .in_goal(goal, goal),
            5,
        );
        self.append(event).map_err(|e| e.to_string())?;
        Ok(goal)
    }

    /// An open root that is still open, from its ID as text.
    fn open_root_named(&self, root: &str) -> Result<GoalId, String> {
        let id: GoalId = root
            .parse()
            .map_err(|_| format!("`{root}` is not a goal id"))?;
        match self.state.open_roots.get(&id) {
            None => Err(format!("goal {root} is not a root opened to stay open")),
            Some(r) if r.closed => Err(format!(
                "root {root} is closed: it takes no new goal. The human may reopen it"
            )),
            Some(_) => Ok(id),
        }
    }

    /// Whether `client` opened the open root `root` names.
    pub(super) fn client_opened(&self, client: &str, root: &str) -> bool {
        root.parse::<GoalId>()
            .ok()
            .filter(|id| self.state.open_roots.contains_key(id))
            .and_then(|id| self.state.goals.get(&id))
            .is_some_and(|g| g.client.as_deref() == Some(client))
    }

    /// File a goal under an open root (D-80): a root of its own, for its pack
    /// or, with none named, for the orchestrator, as any goal.
    pub(super) fn file_goal(
        &mut self,
        actor: Actor,
        under: &str,
        pack: Option<&str>,
        description: &str,
        project: Option<&str>,
        simulate: bool,
    ) -> Result<GoalId, String> {
        if description.trim().is_empty() {
            return Err("a goal needs a description".into());
        }
        let root = self.open_root_named(under)?;
        let scope = self.goal_scope(pack)?;
        if let Some(p) = project
            && !valid_project_name(p)
        {
            return Err(format!(
                "`{p}` is not a project name: a project is one plain folder name"
            ));
        }
        let goal = GoalId::new();
        let mut payload = json!({ "description": description, "under": root.to_string() });
        let (project, from_config) = self.goal_project(&scope, project);
        if let Some(p) = project {
            payload["project"] = json!(p);
        }
        if from_config {
            payload["project_from"] = json!("config");
        }
        if simulate {
            payload["simulate"] = json!(true);
        }
        self.append(
            NewEvent::new("goal.submitted", scope, actor, payload)
                .schema_version(if from_config { 10 } else { 6 })
                .in_goal(goal, goal),
        )
        .map_err(|e| e.to_string())?;
        Ok(goal)
    }

    /// Close an open root: it takes no new goal, and the goals under it run
    /// to their end. It stops something, so it is never signed.
    pub(super) fn close_root(
        &mut self,
        actor: Actor,
        root: &str,
        reason: Option<&str>,
    ) -> Result<Value, String> {
        let id = self.open_root_named(root)?;
        let mut payload = json!({});
        if let Some(r) = reason.map(str::trim).filter(|r| !r.is_empty()) {
            payload["reason"] = json!(r);
        }
        self.append(NewEvent::new("goal.closed", Scope::Kernel, actor, payload).in_goal(id, id))
            .map_err(|e| e.to_string())?;
        Ok(json!({ "closed": id.to_string() }))
    }

    /// A closed root, from its ID as text.
    fn closed_root_named(&self, root: &str) -> Result<GoalId, String> {
        let id: GoalId = root
            .parse()
            .map_err(|_| format!("`{root}` is not a goal id"))?;
        match self.state.open_roots.get(&id) {
            None => Err(format!("goal {root} is not a root opened to stay open")),
            Some(r) if !r.closed => Err(format!("root {root} is open: there is nothing to reopen")),
            Some(_) => Ok(id),
        }
    }

    /// The budgets a reopening gives `root`: each one named, and the value
    /// it has for each one left out.
    fn reopened_budgets(&self, root: GoalId, b: &RootBudgets) -> Value {
        let now = self.state.root_budgets(root);
        json!({
            "spend_micros": b.spend_micros.unwrap_or(now.spend_micros),
            "model_calls": b.model_calls.unwrap_or(now.model_calls),
            "actions": b.actions.unwrap_or(now.actions),
        })
    }

    /// Reopen a closed root, with its budgets set again (D-80). The human's
    /// alone; once a device is enrolled the one signed statement covers the
    /// reopening and the budgets, since one statement signs one event.
    pub(super) fn reopen_root(&mut self, root: &str, b: &RootBudgets) -> Result<Value, String> {
        let id = self.closed_root_named(root)?;
        let budgets = self.reopened_budgets(id, b);
        let event = self.under_signature(
            NewEvent::new(
                "goal.reopened",
                Scope::Kernel,
                Actor::Human,
                json!({ "budgets": budgets }),
            )
            .in_goal(id, id),
            1,
        );
        self.append(event).map_err(|e| e.to_string())?;
        Ok(json!({ "reopened": id.to_string(), "budgets": budgets }))
    }

    /// An open root's budget `key`, and the value it is set to, checked.
    fn root_budget_change(
        &self,
        root: &str,
        key: &str,
        value: &Value,
    ) -> Result<(GoalId, Value), String> {
        if !policy::root_budget_key(key) {
            return Err(format!(
                "an open root's own budgets are `{}`, `{}` and `{}`",
                policy::BUDGET_SPEND,
                policy::BUDGET_CALLS,
                policy::BUDGET_ACTIONS
            ));
        }
        policy::check_value(key, value)?;
        let id: GoalId = root
            .parse()
            .map_err(|_| format!("`{root}` is not a goal id"))?;
        if !self.state.open_roots.contains_key(&id) {
            return Err(format!("goal {root} is not a root opened to stay open"));
        }
        Ok((id, json!(self.state.root_budget(id, key))))
    }

    /// Set one of an open root's own budgets (D-80): a policy change, for
    /// that root, signed once a device is enrolled.
    pub(super) fn set_root_budget(
        &mut self,
        root: &str,
        key: &str,
        value: Value,
    ) -> Result<Value, String> {
        let (id, old) = self.root_budget_change(root, key, &value)?;
        if old == value {
            return Ok(json!({ "changed": false }));
        }
        let event = self.under_signature(
            NewEvent::new(
                "policy.changed",
                Scope::Kernel,
                Actor::Human,
                json!({ "key": key, "old": old, "new": value, "goal": id.to_string() }),
            )
            .schema_version(3)
            .in_goal(id, id),
            3,
        );
        self.append(event).map_err(|e| e.to_string())?;
        Ok(json!({ "changed": true }))
    }

    /// What an open-root operation decides, for a signed statement
    /// (FR-AUTH-3): the same request gives the same subject until something
    /// it rests on changes.
    pub(super) fn open_root_subject(&self, request: &HumanRequest) -> Result<Value, String> {
        match request {
            HumanRequest::OpenRoot {
                description,
                budgets,
            } => Ok(json!({ "open": description, "budgets": budgets })),
            HumanRequest::ReopenRoot { goal, budgets } => {
                let id = self.closed_root_named(goal)?;
                Ok(json!({
                    "reopen": id.to_string(),
                    "budgets": self.reopened_budgets(id, budgets),
                    "used": self.state.root_used(id),
                }))
            }
            HumanRequest::SetRootBudget { goal, key, value } => {
                let (id, old) = self.root_budget_change(goal, key, value)?;
                Ok(json!({ "goal": id.to_string(), "key": key, "old": old, "new": value }))
            }
            other => Err(format!(
                "`{}` is not an open-root operation",
                operation_name(other)
            )),
        }
    }

    /// Why an open root's own budgets refuse the next model call, or the
    /// next action, of the goal whose root is `root` (D-80), if they do.
    pub(super) fn open_root_refusal(&self, root: Option<GoalId>, action: bool) -> Option<String> {
        let open = self.state.open_root_of(root?)?;
        let used = self.state.root_used(open);
        let budgets = self.state.root_budgets(open);
        let refused = if action {
            policy::action_refused(used, budgets)
        } else {
            policy::model_call_refused(used, budgets)
        };
        refused.map(|r| format!("open root {open}'s own budget: {r}, over its whole life"))
    }

    /// Whether `root` is filed under an open root that is still open: what
    /// its goals refer to is then kept from expiring (D-60, D-80).
    pub(super) fn under_open_root(&self, root: GoalId) -> bool {
        self.state
            .open_root_of(root)
            .and_then(|r| self.state.open_roots.get(&r))
            .is_some_and(|r| !r.closed)
    }

    /// Every root opened to stay open, with the goals filed under it and its
    /// spend against its own budgets.
    pub(super) fn open_root_views(&self) -> Vec<OpenRootView> {
        self.state
            .open_roots
            .iter()
            .filter_map(|(id, r)| {
                let g = self.state.goals.get(id)?;
                let b = self.state.root_budgets(*id);
                let u = self.state.root_used(*id);
                Some(OpenRootView {
                    id: id.to_string(),
                    description: g.description.clone(),
                    open: !r.closed,
                    client: g.client.clone(),
                    goals: r.filed.iter().map(|f| f.to_string()).collect(),
                    budget_spend_micros: b.spend_micros,
                    budget_model_calls: b.model_calls,
                    budget_actions: b.actions,
                    used_spend_micros: u.spend_micros,
                    used_model_calls: u.model_calls,
                    used_actions: u.actions,
                })
            })
            .collect()
    }
}

/// Whether a request names any budget.
pub(super) fn any_budget(b: &RootBudgets) -> bool {
    b.spend_micros.is_some() || b.model_calls.is_some() || b.actions.is_some()
}
