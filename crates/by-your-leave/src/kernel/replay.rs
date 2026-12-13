//! Replay (FR-AUD-1 to FR-AUD-3, `ARCHITECTURE.md` section 11). Any role
//! invocation whose input the log holds (`role.started`) can be run again in
//! a fresh sandboxed agent process: on the recorded model responses, to show
//! that the same input gives the same requests, or against another model
//! binding, to compare. A replay never acts: what the role proposes is kept
//! and nothing else happens to it. Its results go to the replay store
//! (`replays.rs`), and the log gains only `replay.finished`, from the human.
//!
//! The agent runs on a thread of its own, as an invocation does, so the
//! dispatcher is free meanwhile; the outcome comes back to be recorded.

use super::*;
use crate::config::ModelBinding;
use crate::replays::ReplayStore;
use std::sync::mpsc;
use std::time::Duration;

/// A replay's result, back from its thread.
pub struct ReplayOutcome {
    pub(super) record: Value,
    pub(super) blobs: Vec<(String, Vec<u8>)>,
}

/// One model call the invocation made, as the log holds it.
struct Recorded {
    request: String,
    response: Value,
    model_version: String,
}

/// What the replay's thread needs: everything is copied, nothing borrowed.
struct Job {
    id: EventId,
    invocation: EventId,
    binding_name: String,
    binding: ModelBinding,
    command: PathBuf,
    /// The model calls to answer from, when replaying on the recorded
    /// responses.
    recorded: Option<Vec<Recorded>>,
    invoke: KernelToAgent,
    input: String,
    original: Value,
    max_calls: usize,
    deadline: Duration,
    /// When it started, by the clock.
    started_ms: i64,
    supervisor: Arc<Supervisor>,
}

fn hash_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl Kernel {
    /// Check a replay can run, start its agent, and hand back where its
    /// outcome will arrive.
    pub(super) fn start_replay(
        &mut self,
        invocation: &str,
        model: Option<&str>,
    ) -> Result<mpsc::Receiver<ReplayOutcome>, String> {
        let err = |e: LogError| e.to_string();
        if self.supervisor.is_engaged() {
            return Err("the kill switch is engaged: no replay runs while it is".into());
        }
        let id: EventId = invocation
            .parse()
            .map_err(|_| format!("`{invocation}` is not a role invocation"))?;
        let Some(inv) = self.state.invocations.get(&id).cloned() else {
            return Err(format!("`{invocation}` is not a role invocation"));
        };
        let Some(input) = self.state.inputs.get(&id).cloned() else {
            return Err(
                "this invocation's input is not in the log: it ran before inputs were \
                 recorded (FR-AUD-1)"
                    .into(),
            );
        };
        let expired = |k: &Kernel, hash: &str| -> Result<String, String> {
            Ok(if k.log.blob_expired(hash).map_err(err)? {
                "this invocation's content has expired under the retention policy (D-60), \
                 so it cannot be replayed"
                    .into()
            } else {
                format!("the payload {hash} is missing from the log")
            })
        };
        let Some(input_doc) = self.log.get_json(&input).map_err(err)? else {
            return Err(expired(self, &input)?);
        };
        let held = input_doc.clone();
        let invoke: KernelToAgent = serde_json::from_value(input_doc)
            .map_err(|e| format!("the recorded input cannot be read: {e}"))?;
        let Some(invoked) = self.log.get(id).map_err(err)? else {
            return Err(format!("`{invocation}` is not a role invocation"));
        };
        let pack = invoked.scope.as_str().to_owned();
        let sensitive = self.sensitive_input(&pack, &held);
        let Some(role) = self.role_of(&invoked, &inv.role).cloned() else {
            return Err(format!(
                "role `{}` of pack `{pack}` is no longer configured",
                inv.role
            ));
        };
        let handler = self
            .handlers
            .get(&(pack.clone(), role.name.clone()))
            .cloned();
        if handler.is_some() && model.is_some() {
            return Err("a handler makes no model calls, so it has no model to replay on".into());
        }
        let binding_name = model.unwrap_or(&role.model).to_owned();
        let Some(binding) = self.config.models.get(&binding_name).cloned() else {
            return Err(format!("there is no model binding `{binding_name}`"));
        };
        // A sensitive pack's input reaches no hosted model (D-108); its
        // recorded responses call none.
        if model.is_some() && sensitive && !self.config.model_local(&binding_name) {
            return Err(format!(
                "invocation {invocation} is a sensitive pack's: replay it on a local binding, \
                 not `{binding_name}`"
            ));
        }
        let recorded = if model.is_none() {
            let mut calls = Vec::new();
            for c in &inv.model_calls {
                let Some(response) = self.log.get_json(&c.response).map_err(err)? else {
                    return Err(expired(self, &c.response)?);
                };
                calls.push(Recorded {
                    request: c.request.clone(),
                    response,
                    model_version: c.model_version.clone(),
                });
            }
            Some(calls)
        } else {
            // New model calls are spent today, by the installation (D-47).
            if let Some(reason) = self.day_refusal(Scope::Kernel.as_str(), None, false) {
                return Err(format!("the replay's model calls are refused: {reason}"));
            }
            None
        };
        let original = match &inv.outcome {
            Some(crate::state::Outcome::Accepted { event }) => {
                match self.log.get(*event).map_err(err)? {
                    Some(e) => json!({ "type": e.event_type, "payload": e.payload }),
                    None => Value::Null,
                }
            }
            Some(crate::state::Outcome::Rejected { reasons, .. }) => {
                json!({ "type": "role.output_rejected", "payload": { "reasons": reasons } })
            }
            None => Value::Null,
        };
        let adapter = self
            .config
            .adapters
            .get(&binding.adapter)
            .ok_or_else(|| format!("there is no model adapter `{}`", binding.adapter))?;
        let command = resolve(&self.options.adapter_dir, &adapter.command);
        let agent = match &handler {
            Some((path, _)) => self.sandbox.spawn_program(path),
            None => self.sandbox.spawn(),
        }
        .map_err(|e| format!("could not start the agent process: {e}"))?;
        let deadline = Duration::from_secs(
            self.pack_of(&invoked)
                .map_or(self.config.deadlines.invocation_s, |p| {
                    p.deadlines.invocation_s
                }),
        );
        let job = Job {
            id: EventId::new(),
            invocation: id,
            binding_name,
            binding,
            command,
            recorded,
            invoke,
            input,
            original,
            max_calls: self.config.max_model_calls_per_invocation as usize,
            deadline,
            started_ms: self.clock.now(),
            supervisor: self.supervisor.clone(),
        };
        // Watched like an invocation: the kernel's stop ends it, and so does
        // its deadline, which the clock brings (invariant 11). A replay is
        // not history, so its deadline is armed without a `timer.set`; when
        // it fires the dispatcher finds no timer of that id and does nothing
        // more. Only the two directions of the agent go to the thread.
        let guard = self.supervisor.watch_agent(job.id, agent.killer());
        self.clock.arm(
            EventId::new(),
            self.clock.after(deadline.as_millis() as u64),
            Some(job.id),
        );
        let (writer, reader) = agent.split();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(run_replay(job, writer, reader, guard));
        });
        Ok(rx)
    }

    /// Keep a replay's results apart from the history and record that it
    /// ran (`replay.finished`).
    pub(super) fn finish_replay(&mut self, outcome: ReplayOutcome) -> Result<Value, String> {
        let r = &outcome.record;
        let mut store = ReplayStore::open(&self.data_dir.join("replays.db"))?;
        store.put(r, &outcome.blobs)?;
        let mut payload = json!({
            "invocation": r["invocation"],
            "replay": r["id"],
            "model": r["model"],
            "calls": r["calls"].as_array().map_or(0, |c| c.len()),
            "cost_micros": r["cost_micros"],
            "outcome": match (&r["proposal"], r["error"].as_str()) {
                (Value::Null, Some(_)) => "no_proposal",
                _ => "proposal",
            },
        });
        if let Some(same) = r["identical"].as_bool() {
            payload["identical"] = json!(same);
        }
        self.append(NewEvent::new(
            "replay.finished",
            Scope::Kernel,
            Actor::Human,
            payload,
        ))
        .map_err(|e| e.to_string())?;
        Ok(outcome.record)
    }

    /// Run a replay and wait for it: for a caller in the dispatcher's own
    /// thread, as the tests are.
    pub(super) fn replay_now(
        &mut self,
        invocation: &str,
        model: Option<&str>,
    ) -> Result<Value, String> {
        let rx = self.start_replay(invocation, model)?;
        let outcome = rx
            .recv()
            .map_err(|_| "the replay stopped without a result".to_owned())?;
        self.finish_replay(outcome)
    }

    /// The replays kept, of one invocation or all.
    pub(super) fn replays(&self, invocation: Option<&str>) -> Result<Value, String> {
        let path = self.data_dir.join("replays.db");
        if !path.exists() {
            return Ok(json!([]));
        }
        Ok(Value::Array(ReplayStore::open(&path)?.list(invocation)?))
    }
}

/// Drive the agent through the recorded input, answering each model call
/// from the record or from the binding's model. Nothing it proposes is
/// acted on.
fn run_replay(
    job: Job,
    mut writer: crate::sandbox::AgentWriter,
    mut reader: crate::sandbox::AgentReader,
    guard: AgentGuard,
) -> ReplayOutcome {
    let mut calls: Vec<Value> = Vec::new();
    let mut blobs: Vec<(String, Vec<u8>)> = Vec::new();
    let mut cost_micros = 0u64;
    let mut identical = job.recorded.as_ref().map(|_| true);
    let mut proposal = Value::Null;
    let mut error: Option<String> = None;

    if let Err(e) = writer.send(&job.invoke) {
        error = Some(format!("could not reach the agent process: {e}"));
    } else {
        loop {
            match reader.recv() {
                Some(AgentToKernel::ModelRequest { request }) => {
                    let index = calls.len();
                    if index >= job.max_calls {
                        error = Some(format!(
                            "more than {} model calls in one invocation",
                            job.max_calls
                        ));
                        break;
                    }
                    let request_doc = json!({
                        "adapter": job.binding.adapter,
                        "settings": job.binding.settings,
                        "request": request,
                    });
                    let request_bytes = serde_json::to_vec(&request_doc).unwrap_or_default();
                    let request_hash = hash_hex(&request_bytes);
                    let reply = match &job.recorded {
                        Some(recorded) => {
                            let Some(rec) = recorded.get(index) else {
                                identical = Some(false);
                                error = Some(
                                    "the replay asked for more model calls than the invocation \
                                     made"
                                        .into(),
                                );
                                break;
                            };
                            let matches = rec.request == request_hash;
                            if !matches {
                                identical = Some(false);
                            }
                            calls.push(json!({
                                "index": index,
                                "request": request_hash,
                                "recorded_request": rec.request,
                                "matches": matches,
                                "model_version": rec.model_version,
                            }));
                            reply_from_response_doc(&rec.response)
                        }
                        None => {
                            let call = AdapterCall {
                                protocol: PROTOCOL_VERSION,
                                settings: job.binding.settings.clone(),
                                request,
                            };
                            let reply = gateway::call(&job.command, &call, &job.supervisor, job.id);
                            let (doc, mut entry) = match &reply {
                                AdapterReply::Ok { exchange } => {
                                    let r = &exchange.response;
                                    let cost = job.binding.price.cost_micros(r);
                                    cost_micros += cost;
                                    (
                                        json!({
                                            "provider_request": exchange.provider_request,
                                            "provider_response": exchange.provider_response,
                                            "response": r,
                                        }),
                                        json!({
                                            "model_version": r.model_version,
                                            "input_tokens": r.input_tokens,
                                            "output_tokens": r.output_tokens,
                                            "cost_micros": cost,
                                            "latency_ms": exchange.latency_ms,
                                        }),
                                    )
                                }
                                AdapterReply::Error { error } => (
                                    json!({
                                        "provider_request": error.provider_request,
                                        "provider_response": error.provider_response,
                                        "error": error,
                                    }),
                                    json!({
                                        "model_version": "none",
                                        "cost_micros": 0,
                                        "latency_ms": error.latency_ms,
                                        "error": format!("{}: {}", error.kind, error.message),
                                    }),
                                ),
                            };
                            let response_bytes = serde_json::to_vec(&doc).unwrap_or_default();
                            let response_hash = hash_hex(&response_bytes);
                            entry["index"] = json!(index);
                            entry["request"] = json!(request_hash);
                            entry["response"] = json!(response_hash);
                            calls.push(entry);
                            blobs.push((request_hash, request_bytes));
                            blobs.push((response_hash, response_bytes));
                            reply_from_response_doc(&doc)
                        }
                    };
                    if writer.send(&reply).is_err() {
                        error = Some("the agent process stopped during a model call".into());
                        break;
                    }
                }
                Some(AgentToKernel::Proposal { output }) => {
                    proposal = output;
                    break;
                }
                Some(AgentToKernel::NoProposal { reason }) => {
                    error = Some(reason);
                    break;
                }
                Some(AgentToKernel::ProbeResults { .. }) | None => {
                    error = Some("the agent process ended without a proposal".into());
                    break;
                }
            }
        }
    }
    writer.finish();
    if job.supervisor.timed_out(job.id) {
        error = Some(format!(
            "the replay did not finish within its {} s deadline",
            job.deadline.as_secs()
        ));
    }
    drop(guard);
    if let Some(recorded) = &job.recorded
        && calls.len() != recorded.len()
    {
        identical = Some(false);
    }
    ReplayOutcome {
        record: json!({
            "id": job.id.to_string(),
            "invocation": job.invocation.to_string(),
            "model": job.binding_name,
            "input": job.input,
            "time_ms": job.started_ms,
            "identical": identical,
            "calls": calls,
            "cost_micros": cost_micros,
            "proposal": proposal,
            "error": error,
            "original": job.original,
        }),
        blobs,
    }
}
