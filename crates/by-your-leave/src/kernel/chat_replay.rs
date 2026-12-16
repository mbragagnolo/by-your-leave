//! Chat replay runs (FR-BOT-4): every chatbot turn in a window replayed
//! against candidate bindings, so the owner can compare chat models on their
//! own use before adopting one. A turn is a chatbot invocation's first
//! attempt; each turn and candidate is one replay through the path a single
//! replay takes (`replay.rs`), one at a time, so the log gains only
//! `replay.finished`. The run itself is not history: its record is kept in
//! the replay store beside the replays it made.

use super::*;
use crate::replays::ReplayStore;
use std::sync::mpsc;

/// A run's turns when `--limit` is not given.
pub(super) const DEFAULT_LIMIT: u32 = 50;

/// The refusal a day's budget gives a replay (D-47), from `start_replay`.
const BUDGET_REFUSED: &str = "the replay's model calls are refused";

/// The run in hand: its record, and the replays left to make.
pub(super) struct ChatRun {
    record: Value,
    /// Whether each turn's input names a sensitive goal (D-108).
    sensitive: Vec<bool>,
    queue: VecDeque<(usize, String)>,
    /// The replay running: its turn and candidate.
    current: Option<(usize, String)>,
}

/// What the run does next.
pub(super) enum RunStep {
    /// A replay started: its outcome arrives here.
    Replaying(mpsc::Receiver<replay::ReplayOutcome>),
    /// The run ended, finished or stopped: its view.
    Ended(Value),
}

/// A chatbot turn, as the run chooses it.
struct Turn {
    invocation: EventId,
    trigger: EventId,
    time_ms: i64,
    seq: u64,
    /// The model calls it made when it ran.
    calls: usize,
    sensitive: bool,
}

impl Kernel {
    /// The chatbot's turns in the window, oldest first.
    fn chat_turns(&self, since_ms: i64, until_ms: i64) -> Result<Vec<Turn>, String> {
        let err = |e: LogError| e.to_string();
        let mut turns = Vec::new();
        for (id, inv) in &self.state.invocations {
            if inv.role != CHATBOT || inv.attempt != 1 {
                continue;
            }
            let Some(invoked) = self.log.get(*id).map_err(err)? else {
                continue;
            };
            if invoked.scope.as_str() != CHATBOT
                || invoked.time_ms < since_ms
                || invoked.time_ms > until_ms
            {
                continue;
            }
            let input = match self.state.inputs.get(id) {
                Some(hash) => self.log.get_json(hash).map_err(err)?,
                None => None,
            };
            turns.push(Turn {
                invocation: *id,
                trigger: inv.trigger,
                time_ms: invoked.time_ms,
                seq: invoked.seq,
                calls: inv.model_calls.len(),
                sensitive: input.is_some_and(|i| self.sensitive_input(CHATBOT, &i)),
            });
        }
        turns.sort_by_key(|t| (t.time_ms, t.seq));
        Ok(turns)
    }

    /// Check a run's request, and choose its turns: those it replays, and
    /// how many the limit leaves.
    fn chat_run_turns(
        &self,
        since_ms: i64,
        until_ms: i64,
        models: &[String],
        limit: Option<u32>,
    ) -> Result<(Vec<Turn>, usize), String> {
        if models.is_empty() {
            return Err("name a candidate to replay on: --model BINDING".into());
        }
        if let Some(m) = models.iter().find(|m| !self.config.models.contains_key(*m)) {
            return Err(format!("there is no model binding `{m}`"));
        }
        if until_ms < since_ms {
            return Err("the window ends before it starts: --until is before --since".into());
        }
        let limit = limit.unwrap_or(DEFAULT_LIMIT);
        if limit == 0 {
            return Err("--limit must be at least 1".into());
        }
        let mut turns = self.chat_turns(since_ms, until_ms)?;
        let left = turns.len().saturating_sub(limit as usize);
        turns.truncate(limit as usize);
        Ok((turns, left))
    }

    /// What a run would do, starting nothing: its turns, its candidates,
    /// about how many model calls, the turns left out for each hosted
    /// candidate, and those the limit leaves.
    pub(super) fn chat_replay_plan(
        &self,
        since_ms: i64,
        until_ms: i64,
        models: &[String],
        limit: Option<u32>,
    ) -> Result<Value, String> {
        let (turns, left_by_limit) = self.chat_run_turns(since_ms, until_ms, models, limit)?;
        let mut calls = 0;
        let mut left_out = serde_json::Map::new();
        for m in models {
            let local = self.config.model_local(m);
            for t in &turns {
                if t.sensitive && !local {
                    continue;
                }
                calls += t.calls;
            }
            if !local {
                let n = turns.iter().filter(|t| t.sensitive).count();
                left_out.insert(m.clone(), json!(n));
            }
        }
        Ok(json!({
            "turns": turns.len(),
            "since_ms": since_ms,
            "until_ms": until_ms,
            "models": models,
            "calls": calls,
            "left_out": left_out,
            "left_by_limit": left_by_limit,
        }))
    }

    /// Start a run: its plan, with the run's id, or a null `run` when there
    /// is nothing to replay and no run is made. A run begun goes on step by
    /// step (`chat_run_step`); its record says when it has ended.
    pub(super) fn start_chat_run(
        &mut self,
        since_ms: i64,
        until_ms: i64,
        models: &[String],
        limit: Option<u32>,
    ) -> Result<Value, String> {
        if self.supervisor.is_engaged() {
            return Err("the kill switch is engaged: no replay runs while it is".into());
        }
        if self.chat_run.is_some() {
            return Err("a chat replay run is already running: wait for it to end".into());
        }
        let mut plan = self.chat_replay_plan(since_ms, until_ms, models, limit)?;
        let (turns, left_by_limit) = self.chat_run_turns(since_ms, until_ms, models, limit)?;
        if turns.is_empty() {
            plan["run"] = Value::Null;
            return Ok(plan);
        }
        let mut listed = Vec::new();
        for t in &turns {
            listed.push(json!({
                "invocation": t.invocation.to_string(),
                "time_ms": t.time_ms,
                "trigger": self.turn_trigger(t.trigger)?,
                "recorded": self.turn_recorded(t.trigger)?,
                "candidates": {},
            }));
        }
        let record = json!({
            "id": EventId::new().to_string(),
            "time_ms": self.clock.now(),
            "since_ms": since_ms,
            "until_ms": until_ms,
            "models": models,
            "limit": limit.unwrap_or(DEFAULT_LIMIT),
            "status": "running",
            "left_by_limit": left_by_limit,
            "turns": listed,
        });
        self.put_run(&record)?;
        plan["run"] = record["id"].clone();
        let queue = (0..turns.len())
            .flat_map(|i| models.iter().map(move |m| (i, m.clone())))
            .collect();
        self.chat_run = Some(ChatRun {
            record,
            sensitive: turns.iter().map(|t| t.sensitive).collect(),
            queue,
            current: None,
        });
        Ok(plan)
    }

    /// Go on with the run in hand: start its next replay, or end it. A turn
    /// left out, refused or failed before its replay starts is recorded and
    /// the run goes on to the next.
    pub(super) fn chat_run_step(&mut self) -> RunStep {
        loop {
            if self.chat_run.is_none() {
                return RunStep::Ended(Value::Null);
            }
            if self.supervisor.is_engaged() {
                return RunStep::Ended(self.end_chat_run("stopped"));
            }
            let next = self.chat_run.as_mut().and_then(|r| r.queue.pop_front());
            let Some((turn, model)) = next else {
                return RunStep::Ended(self.end_chat_run("finished"));
            };
            let (invocation, sensitive) = {
                let run = self.chat_run.as_ref().expect("a run in hand");
                (
                    run.record["turns"][turn]["invocation"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                    run.sensitive[turn],
                )
            };
            // A sensitive pack's content reaches no hosted model (D-108).
            if sensitive && !self.config.model_local(&model) {
                self.set_candidate(turn, &model, json!({ "left_out": "sensitive" }));
                continue;
            }
            match self.start_replay(&invocation, Some(&model)) {
                Ok(rx) => {
                    if let Some(run) = self.chat_run.as_mut() {
                        run.current = Some((turn, model));
                    }
                    return RunStep::Replaying(rx);
                }
                Err(_) if self.supervisor.is_engaged() => {
                    return RunStep::Ended(self.end_chat_run("stopped"));
                }
                Err(e) if e.starts_with(BUDGET_REFUSED) => {
                    self.set_candidate(turn, &model, json!({ "refused": e }));
                }
                Err(e) => self.set_candidate(turn, &model, json!({ "failed": e })),
            }
        }
    }

    /// The run's replay came back: keep it as a single replay is kept, and
    /// note it in the run.
    pub(super) fn chat_run_replayed(&mut self, outcome: Option<replay::ReplayOutcome>) {
        let Some((turn, model)) = self.chat_run.as_mut().and_then(|r| r.current.take()) else {
            return;
        };
        let entry = match outcome.map(|o| self.finish_replay(o)) {
            Some(Ok(record)) => json!({ "replay": record["id"] }),
            Some(Err(e)) => json!({ "failed": e }),
            None => json!({ "failed": "the replay stopped without a result" }),
        };
        self.set_candidate(turn, &model, entry);
    }

    /// Run a whole run and wait for it: for a caller in the dispatcher's own
    /// thread, as `replay_now` is.
    pub(super) fn chat_replay_now(
        &mut self,
        since_ms: i64,
        until_ms: i64,
        models: &[String],
        limit: Option<u32>,
    ) -> Result<Value, String> {
        let plan = self.start_chat_run(since_ms, until_ms, models, limit)?;
        if plan["run"].is_null() {
            return Ok(plan);
        }
        loop {
            match self.chat_run_step() {
                RunStep::Replaying(rx) => {
                    let outcome = rx.recv().ok();
                    self.chat_run_replayed(outcome);
                }
                RunStep::Ended(view) => return Ok(view),
            }
        }
    }

    /// The runs kept, newest first, with their totals; or one run with its
    /// turns too.
    pub(super) fn replay_runs(&self, run: Option<&str>) -> Result<Value, String> {
        let path = self.data_dir.join("replays.db");
        let store = if path.exists() {
            Some(ReplayStore::open(&path)?)
        } else {
            None
        };
        match run {
            Some(id) => {
                let record = match &store {
                    Some(s) => s.run(id)?,
                    None => None,
                }
                .ok_or_else(|| format!("there is no replay run `{id}`"))?;
                self.run_view(store.as_ref(), record, true)
            }
            None => {
                let runs = match &store {
                    Some(s) => s.runs()?,
                    None => Vec::new(),
                };
                runs.into_iter()
                    .map(|r| self.run_view(store.as_ref(), r, false))
                    .collect::<Result<Vec<_>, _>>()
                    .map(Value::Array)
            }
        }
    }

    fn set_candidate(&mut self, turn: usize, model: &str, entry: Value) {
        let Some(run) = self.chat_run.as_mut() else {
            return;
        };
        run.record["turns"][turn]["candidates"][model] = entry;
        let record = run.record.clone();
        // The record is kept as the run goes, so a stopped kernel leaves it
        // as far as it got; a failure to keep it does not stop the run.
        let _ = self.put_run(&record);
    }

    /// End the run in hand and keep its record: its view.
    fn end_chat_run(&mut self, status: &str) -> Value {
        let Some(mut run) = self.chat_run.take() else {
            return Value::Null;
        };
        run.record["status"] = json!(status);
        run.record["ended_ms"] = json!(self.clock.now());
        let _ = self.put_run(&run.record);
        ReplayStore::open(&self.data_dir.join("replays.db"))
            .and_then(|s| self.run_view(Some(&s), run.record, false))
            .unwrap_or(Value::Null)
    }

    fn put_run(&self, record: &Value) -> Result<(), String> {
        ReplayStore::open(&self.data_dir.join("replays.db"))?.put_run(record)
    }

    /// A run as it is read: a run still `running` that is not the one in
    /// hand was stopped with the kernel. Its totals come from its replays;
    /// with `turns`, each candidate's reply or reason too.
    fn run_view(
        &self,
        store: Option<&ReplayStore>,
        mut record: Value,
        turns: bool,
    ) -> Result<Value, String> {
        let in_hand = self
            .chat_run
            .as_ref()
            .is_some_and(|r| r.record["id"] == record["id"]);
        if record["status"] == "running" && !in_hand {
            record["status"] = json!("stopped");
        }
        let models: Vec<String> = record["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m.as_str().map(str::to_owned))
            .collect();
        let mut totals = serde_json::Map::new();
        for m in &models {
            totals.insert(
                m.clone(),
                json!({ "replies": 0, "failed_or_refused": 0, "left_out": 0,
                        "tokens": 0, "time_ms": 0 }),
            );
        }
        let count = |t: &mut serde_json::Map<String, Value>, m: &str, key: &str, n: u64| {
            if let Some(v) = t.get_mut(m) {
                v[key] = json!(v[key].as_u64().unwrap_or(0) + n);
            }
        };
        if let Some(list) = record["turns"].as_array_mut() {
            for turn in list {
                for m in &models {
                    let entry = turn["candidates"][m.as_str()].clone();
                    let shown = if let Some(id) = entry["replay"].as_str() {
                        let replay = match store {
                            Some(s) => s.get(id)?,
                            None => None,
                        }
                        .unwrap_or(Value::Null);
                        let calls = replay["calls"].as_array().cloned().unwrap_or_default();
                        let tokens = calls
                            .iter()
                            .map(|c| {
                                c["input_tokens"].as_u64().unwrap_or(0)
                                    + c["output_tokens"].as_u64().unwrap_or(0)
                            })
                            .sum();
                        let time = calls
                            .iter()
                            .map(|c| c["latency_ms"].as_u64().unwrap_or(0))
                            .sum();
                        count(&mut totals, m, "tokens", tokens);
                        count(&mut totals, m, "time_ms", time);
                        match (&replay["proposal"], replay["error"].as_str()) {
                            (Value::Null, error) => {
                                count(&mut totals, m, "failed_or_refused", 1);
                                json!({ "replay": id, "failed":
                                    error.unwrap_or("the replay's record is gone") })
                            }
                            (proposal, _) => {
                                count(&mut totals, m, "replies", 1);
                                reply_of(id, proposal)
                            }
                        }
                    } else if entry.get("failed").is_some() || entry.get("refused").is_some() {
                        count(&mut totals, m, "failed_or_refused", 1);
                        entry
                    } else if entry.get("left_out").is_some() {
                        count(&mut totals, m, "left_out", 1);
                        entry
                    } else {
                        json!({ "not_replayed": true })
                    };
                    if turns {
                        turn["candidates"][m.as_str()] = shown;
                    }
                }
            }
        }
        record["totals"] = Value::Object(totals);
        if !turns && let Some(o) = record.as_object_mut() {
            o.remove("turns");
        }
        Ok(record)
    }

    /// What woke a turn: the owner's message, or the kernel's note.
    fn turn_trigger(&self, trigger: EventId) -> Result<Value, String> {
        let Some(e) = self.log.get(trigger).map_err(|e| e.to_string())? else {
            return Ok(json!({ "from": "kernel", "text": "" }));
        };
        let p = &e.payload;
        Ok(match e.event_type.as_str() {
            "chat.said" => json!({ "from": "owner", "text": p["text"] }),
            "chat.goal_finished" => {
                let mut text = format!(
                    "goal {} {}",
                    p["goal"].as_str().unwrap_or("?"),
                    p["outcome"].as_str().unwrap_or("ended")
                );
                if let Some(r) = p["reason"].as_str() {
                    text.push_str(&format!(": {r}"));
                }
                json!({ "from": "kernel", "text": text })
            }
            other => json!({ "from": "kernel", "text": other }),
        })
    }

    /// What a turn ended with when it ran: the chatbot's reply, or why it
    /// gave none. The nearest `chat.replied` or `chat.failed` among what its
    /// trigger caused.
    fn turn_recorded(&self, trigger: EventId) -> Result<Value, String> {
        let err = |e: LogError| e.to_string();
        let mut frontier = VecDeque::from([trigger]);
        let mut seen = 0;
        while let Some(id) = frontier.pop_front() {
            seen += 1;
            if seen > 1000 {
                break;
            }
            for e in self.log.effects_of(id).map_err(err)? {
                if e.scope.as_str() == CHATBOT {
                    match e.event_type.as_str() {
                        "chat.replied" => return Ok(json!({ "reply": e.payload["text"] })),
                        "chat.failed" => return Ok(json!({ "failed": e.payload["reason"] })),
                        _ => {}
                    }
                }
                frontier.push_back(e.id);
            }
        }
        Ok(json!({ "failed": "the turn's end is not in the log" }))
    }
}

/// A candidate's reply, from what its replay proposed.
fn reply_of(id: &str, proposal: &Value) -> Value {
    let work = &proposal["work"];
    let text = match work["reply"].as_str() {
        Some(t) => json!(t),
        None => json!(proposal.to_string()),
    };
    json!({
        "replay": id,
        "reply": text,
        "requests": work["requests"].as_array().cloned().unwrap_or_default(),
    })
}
