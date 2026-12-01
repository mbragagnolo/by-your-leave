//! Retention (D-60, NFR-SEC-3). Events are kept for ever, and so is the
//! hash chain over them; what expires is the private content they point to:
//! the blobs. A blob goes once `retention.days` have passed since the last
//! event that refers to it, unless something still needs it: an unfinished
//! goal, or a knowledge update that is proposed or accepted. Replays, which
//! are not history, are forgotten after the same time.
//!
//! It runs when the human sets the period, at start when no run is waiting,
//! and then once a day, on a timer from the clock (invariant 11).

use super::*;
use crate::replays::ReplayStore;
use crate::state::KnowledgeStatus;

/// The timer that brings the next run.
pub(super) const RETENTION_NEXT: &str = "retention.next";
const DAY_MS: i64 = 86_400_000;

/// Every content hash a payload refers to: any string of 64 hex digits.
fn hashes_in(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s)
            if s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) =>
        {
            out.push(s.clone());
        }
        Value::Array(a) => a.iter().for_each(|x| hashes_in(x, out)),
        Value::Object(m) => m.values().for_each(|x| hashes_in(x, out)),
        _ => {}
    }
}

impl Kernel {
    /// The retention period the human set, in days.
    fn retention_days(&self) -> Option<u64> {
        self.state
            .policy
            .get(&(
                Scope::Kernel.as_str().to_owned(),
                policy::RETENTION_DAYS.to_owned(),
            ))
            .and_then(|v| v.as_u64())
    }

    /// Whether a run is already set for later.
    fn retention_waiting(&self) -> bool {
        self.state
            .timers
            .values()
            .any(|t| t.purpose == RETENTION_NEXT && t.fired.is_none())
    }

    /// At start: run now unless a run is waiting on its timer.
    pub(super) fn retention_at_start(&mut self) -> Result<(), KernelError> {
        if self.retention_days().is_some() && !self.retention_waiting() {
            self.apply_retention(None)?;
        }
        Ok(())
    }

    /// Expire what the period allows, record it (`retention.applied`), and
    /// set the next run a day on.
    pub(super) fn apply_retention(&mut self, cause: Option<&Event>) -> Result<(), KernelError> {
        let Some(days) = self.retention_days() else {
            return Ok(());
        };
        let cutoff = self
            .clock
            .now()
            .saturating_sub((days as i64).saturating_mul(DAY_MS));
        let mut last_use: HashMap<String, i64> = HashMap::new();
        let mut in_use: HashSet<String> = HashSet::new();
        for e in self.log.read_all()? {
            let mut found = Vec::new();
            hashes_in(&e.payload, &mut found);
            // In use: an unfinished goal's, or one filed under a root still
            // open, whose later goals may ask for it (D-80).
            let live = e.goal.is_some_and(|g| {
                !self.goal_finished(g.goal_id) || self.under_open_root(g.root_goal_id)
            });
            for h in found {
                let t = last_use.entry(h.clone()).or_insert(e.time_ms);
                *t = (*t).max(e.time_ms);
                if live {
                    in_use.insert(h);
                }
            }
        }
        // A result a goal still to finish will be given (D-86).
        in_use.extend(self.awaited_results()?);
        for p in self.state.proposals.values() {
            if matches!(
                p.status,
                KnowledgeStatus::Proposed | KnowledgeStatus::Accepted { .. }
            ) {
                in_use.insert(p.content.clone());
            }
        }
        // A blob no event refers to is left alone: it may belong to an event
        // about to be appended.
        let expired: Vec<String> = self
            .log
            .blob_hashes()?
            .into_iter()
            .filter(|h| !in_use.contains(h) && last_use.get(h).is_some_and(|t| *t <= cutoff))
            .collect();
        let removed = self.log.expire_blobs(&expired)?;
        let replays = self.data_dir.join("replays.db");
        if replays.exists() {
            ReplayStore::open(&replays)
                .and_then(|mut s| s.expire(cutoff))
                .map_err(KernelError::Config)?;
        }
        let mut new = NewEvent::new(
            "retention.applied",
            Scope::Kernel,
            Actor::Kernel,
            json!({ "days": days, "cutoff_ms": cutoff, "expired": removed }),
        );
        new.caused_by = cause.map(|c| c.id);
        let applied = self.append(new)?;
        if !self.retention_waiting() {
            self.set_timer(&applied, RETENTION_NEXT, 86_400)?;
        }
        Ok(())
    }

    /// The daily run's timer has fired.
    pub(super) fn retention_due(&mut self, timer: EventId) -> Result<(), KernelError> {
        let Some(t) = self.state.timers.get(&timer).cloned() else {
            return Ok(());
        };
        let Some(set) = self.log.get(timer)? else {
            return Ok(());
        };
        let fired = self.append(kernel_event(
            &set,
            "timer.fired",
            json!({ "timer_id": t.timer_id }),
        ))?;
        self.apply_retention(Some(&fired))
    }
}
