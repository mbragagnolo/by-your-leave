//! Sampled review of actions that ran without asking (FR-POL-8, D-61). The
//! human is shown a share of them after the fact. Nothing waits for a
//! sample: it is how the human's attention reaches what the threshold let
//! through (`ARCHITECTURE.md` section 13).

use super::*;

impl Kernel {
    /// The action `approved` belongs to, if the policy approved it, a role
    /// proposed it, and it falls in the sample at the rate in force then.
    fn sample_due(&self, approved: &Event) -> Option<EventId> {
        let s = &self.state;
        let action = *s.action_of.get(&approved.id)?;
        let a = s.actions.get(&action)?;
        // The human approved an escalated action: they have seen it. A
        // check the kernel runs on work is not a role's action.
        if a.escalated.is_some() || a.criterion.is_some() || approved.payload["by"] != "policy" {
            return None;
        }
        let rate = s.sample_rate_at(approved.scope.as_str(), approved.seq);
        policy::sampled(&action.0, rate).then_some(action)
    }

    /// `Hook::Sample`: whether there is nothing (more) to do.
    pub(super) fn sample_handled(&self, approved: &Event) -> bool {
        self.sample_due(approved)
            .is_none_or(|a| self.state.sampled_actions.contains(&a))
    }

    /// Put an approved action in the sample (on `action.approved`).
    pub(super) fn sample(&mut self, approved: &Event) -> Result<(), KernelError> {
        let Some(action) = self.sample_due(approved) else {
            return Ok(());
        };
        let rate = self
            .state
            .sample_rate_at(approved.scope.as_str(), approved.seq);
        self.append(kernel_event(
            approved,
            "review.sampled",
            json!({ "action": action.to_string(), "rate": rate }),
        ))?;
        Ok(())
    }

    /// The sampled actions not yet reviewed, or all of them, each with its
    /// raw events and what the tool returned (FR-HUM-1).
    pub(super) fn samples(&self, all: bool) -> Result<Value, String> {
        let err = |e: LogError| e.to_string();
        let mut out = Vec::new();
        for (id, sample) in &self.state.samples {
            if !all && sample.reviewed.is_some() {
                continue;
            }
            let Some(a) = self.state.actions.get(&sample.action) else {
                continue;
            };
            let mut ids = vec![sample.action];
            ids.extend(a.classified.as_ref().map(|c| c.0));
            ids.extend(a.approved.as_ref().map(|c| c.0));
            ids.extend(a.executed);
            ids.extend(a.observation.as_ref().map(|c| c.0));
            ids.extend(a.failed.as_ref().map(|c| c.0));
            ids.extend(a.undone);
            let mut events = Vec::new();
            for e in ids {
                if let Some(e) = self.log.get(e).map_err(err)? {
                    events.push(event_json(&e));
                }
            }
            let result = match &a.observation {
                Some((_, hash)) => self.log.get_json(hash).map_err(err)?,
                None => None,
            };
            let pack = self
                .log
                .get(*id)
                .map_err(err)?
                .map(|e| e.scope.as_str().to_owned());
            out.push(json!({
                "id": id.to_string(),
                "action": sample.action.to_string(),
                "goal": sample.goal.map(|g| g.goal_id.to_string()),
                "pack": pack,
                "role": a.role,
                "tool": a.tool,
                "arguments": a.arguments,
                "class": a.classified.as_ref().map(|c| c.1),
                "rate": sample.rate,
                "result": result,
                "reviewed": sample.reviewed.as_ref().map(|(_, verdict, note)| {
                    json!({ "verdict": verdict, "note": note })
                }),
                "events": events,
            }));
        }
        Ok(Value::Array(out))
    }

    /// The human's review of a sample: `ok`, or `concern`. A concern changes
    /// nothing by itself; it is on record for the human to act on.
    pub(super) fn review_sample(
        &mut self,
        sample: &str,
        verdict: &str,
        note: Option<String>,
    ) -> Result<Value, String> {
        if !matches!(verdict, "ok" | "concern") {
            return Err(format!("a review is `ok` or `concern`, not `{verdict}`"));
        }
        let id: EventId = sample.parse().map_err(|_| "not a sample id".to_owned())?;
        let Some(s) = self.state.samples.get(&id) else {
            return Err(format!("there is no sample {sample}"));
        };
        if s.reviewed.is_some() {
            return Err("that sample is already reviewed".into());
        }
        let Some(e) = self.log.get(id).map_err(|e| e.to_string())? else {
            return Err(format!("there is no sample {sample}"));
        };
        let mut payload = json!({ "verdict": verdict });
        if let Some(n) = note.filter(|n| !n.trim().is_empty()) {
            payload["note"] = json!(n);
        }
        let mut new = NewEvent::new("sample.reviewed", e.scope.clone(), Actor::Human, payload)
            .caused_by(e.id);
        new.goal = e.goal;
        let reviewed = self.append(new).map_err(|e| e.to_string())?;
        Ok(json!({ "reviewed": reviewed.id.to_string() }))
    }
}
