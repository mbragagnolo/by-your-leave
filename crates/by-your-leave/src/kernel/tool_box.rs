//! The tool sandbox as a state (P-26, amending D-44's start-up rule).
//!
//! The state is `unproven`, `proven`, `unavailable` or `unsafe`, and a
//! sandboxed call runs only while it is `proven`: the call is the binding
//! gate. A proof is attempted at start and when a pack is loaded, if a loaded
//! pack grants a sandboxed tool, and before a sandboxed call when the state is
//! `unproven` or `unavailable`. A missing engine makes the sandbox
//! `unavailable`, never stops the kernel: an approved action then waits for
//! the human, who answers `retry` or `stop`. A proof that finds a route open
//! makes it `unsafe`, which only a restart whose proof passes clears; at
//! start it still stops the kernel (NFR-SEC-4).
//!
//! While proven, the engine's identity is read before each sandboxed call; a
//! change sets the state back to `unproven`, and a failed read to
//! `unavailable`. A proof older than `tool_sandbox.max_age_seconds` counts as
//! `unproven`. Its age is measured between event timestamps, the proof's and
//! the newest event's, so nothing reads a clock for it and nothing polls.
//! Every change of state is logged as `tool_sandbox.changed`.
//!
//! An adapter may run a listed project's calls in an image of its own
//! (D-114). A proof covers every image a granted tool can run in. A missing
//! per-project image leaves the sandbox proven and holds only that
//! project's calls, as an unavailable sandbox holds every call: each such
//! call proves again first, in case the image has been built since.

use super::*;
use crate::container::{self, Engine, Images, MissingImage, Proof};
use std::collections::BTreeSet;

/// The kernel's view of the tool sandbox.
pub(super) struct ToolBox {
    /// The images of every registered adapter that asks for the sandbox.
    images: BTreeMap<String, Images>,
    state: BoxState,
    /// The `tool_sandbox.changed` that set the state.
    event: Option<EventId>,
    /// The prepared sandbox, while proven.
    ready: Option<Arc<ToolSandbox>>,
    /// Whether a proof has succeeded in this run. Until one has, no call
    /// can have started a container, so a proof may remove what an earlier
    /// run left; after, it must not (#107).
    proven_once: bool,
}

#[derive(Debug, Clone)]
enum BoxState {
    Unproven(String),
    /// `at_ms`: the time of the event that logged the proof.
    Proven {
        at_ms: i64,
        engine: Engine,
    },
    Unavailable(String),
    Unsafe(Vec<String>),
}

impl BoxState {
    fn name(&self) -> &'static str {
        match self {
            BoxState::Unproven(_) => "unproven",
            BoxState::Proven { .. } => "proven",
            BoxState::Unavailable(_) => "unavailable",
            BoxState::Unsafe(_) => "unsafe",
        }
    }

    fn reason(&self) -> Option<String> {
        match self {
            BoxState::Unproven(r) | BoxState::Unavailable(r) => Some(r.clone()),
            BoxState::Unsafe(open) => Some(format!("a route is open: {}", open.join("; "))),
            BoxState::Proven { .. } => None,
        }
    }
}

/// Whether a sandboxed call may run now.
pub(super) enum Gate {
    Run(Arc<ToolSandbox>),
    Unavailable(String),
    Unsafe(String),
}

impl Gate {
    /// Why it may not run, for a call that cannot be held.
    pub(super) fn refusal(&self) -> Option<String> {
        match self {
            Gate::Run(_) => None,
            Gate::Unavailable(r) => Some(format!("the tool sandbox is unavailable: {r}")),
            Gate::Unsafe(r) => Some(format!(
                "the tool sandbox is unsafe until a restart proves it closed: {r}"
            )),
        }
    }
}

impl ToolBox {
    pub(super) fn new(images: BTreeMap<String, Images>) -> Self {
        ToolBox {
            images,
            state: BoxState::Unproven("not proven since the kernel started".into()),
            event: None,
            ready: None,
            proven_once: false,
        }
    }

    pub(super) fn is_unsafe(&self) -> bool {
        matches!(self.state, BoxState::Unsafe(_))
    }

    pub(super) fn open_routes(&self) -> Vec<String> {
        match &self.state {
            BoxState::Unsafe(open) => open.clone(),
            _ => vec![],
        }
    }

    /// For `status`: nothing when no registered adapter asks for it.
    pub(super) fn view(&self) -> Option<ToolSandboxView> {
        if self.images.is_empty() {
            return None;
        }
        Some(ToolSandboxView {
            state: self.state.name().into(),
            reason: self.state.reason(),
            event: self.event.map(|e| e.to_string()),
            engine: match &self.state {
                BoxState::Proven { engine, .. } => {
                    Some(format!("{} (Docker {})", engine.id, engine.version))
                }
                _ => None,
            },
        })
    }
}

impl Kernel {
    /// Whether a pack grants a tool whose adapter asks for the sandbox: to a
    /// role, or as a check criterion.
    pub(super) fn grants_sandboxed(&self, pack: &Pack) -> bool {
        !self.sandboxed_of(pack).is_empty()
    }

    /// The sandboxed adapters whose tools a pack grants, with their images.
    fn sandboxed_of(&self, pack: &Pack) -> BTreeMap<String, Images> {
        let tools = pack
            .roles
            .iter()
            .flat_map(|r| r.tools.iter())
            .chain(pack.criteria.values().flatten().map(|c| &c.tool));
        let mut out = BTreeMap::new();
        for t in tools {
            if let Some(a) = self.registry.adapter_of(t)
                && a.sandbox
                && let Some(images) = self.tool_box.images.get(&a.name)
            {
                out.insert(a.name.clone(), images.clone());
            }
        }
        out
    }

    /// What a proof covers: the images of the sandboxed tools the loaded
    /// packs grant, defaults and per-project ones (D-114). A sandboxed
    /// adapter only registered is never proven.
    fn granted_images(&self) -> BTreeMap<String, Images> {
        self.config
            .packs
            .values()
            .flat_map(|p| self.sandboxed_of(p))
            .collect()
    }

    /// At start: prove the sandbox if a loaded pack grants a sandboxed tool.
    /// An open route stops the kernel (NFR-SEC-4); a missing engine does not.
    pub(super) fn prove_at_start(&mut self) -> Result<(), KernelError> {
        if self.granted_images().is_empty() {
            return Ok(());
        }
        self.prove_tool_sandbox("start", None)?;
        if self.tool_box.is_unsafe() {
            return Err(KernelError::ToolSandboxLeak(self.tool_box.open_routes()));
        }
        Ok(())
    }

    /// Attempt the proof and log its result. Nothing clears `unsafe` but a
    /// restart, so an unsafe sandbox is not proven again.
    pub(super) fn prove_tool_sandbox(
        &mut self,
        trigger: &str,
        cause: Option<&Event>,
    ) -> Result<(), KernelError> {
        if self.tool_box.is_unsafe() {
            return Ok(());
        }
        let images = self.granted_images();
        let covered: BTreeSet<String> = images
            .values()
            .flat_map(Images::all)
            .map(str::to_owned)
            .collect();
        let docker = self
            .options
            .container_engine
            .clone()
            .or_else(container::find_docker);
        let proof = container::prove(
            docker.as_deref(),
            &self.data_dir,
            self.config.project_folders(),
            images,
            self.options.insecure_tool_args.clone(),
            self.host_versioning(),
            !self.tool_box.proven_once,
        );
        let covered = Some(covered.into_iter().collect());
        match proof {
            Proof::Proven(sandbox, engine) => {
                let missing = sandbox.missing().to_vec();
                self.tool_box.ready = Some(Arc::new(*sandbox));
                self.tool_box.proven_once = true;
                self.set_tool_box(
                    BoxState::Proven { at_ms: 0, engine },
                    trigger,
                    cause,
                    covered,
                    &missing,
                )
            }
            Proof::Unavailable(r) => {
                self.set_tool_box(BoxState::Unavailable(r), trigger, cause, covered, &[])
            }
            Proof::Unsafe(open) => {
                self.set_tool_box(BoxState::Unsafe(open), trigger, cause, covered, &[])
            }
        }
    }

    fn set_tool_box(
        &mut self,
        state: BoxState,
        trigger: &str,
        cause: Option<&Event>,
        images: Option<Vec<String>>,
        missing: &[MissingImage],
    ) -> Result<(), KernelError> {
        let mut payload = json!({ "state": state.name(), "trigger": trigger });
        match &state {
            BoxState::Proven { engine, .. } => {
                payload["engine"] = json!({
                    "id": engine.id,
                    "version": engine.version,
                    "kernel": engine.kernel,
                });
            }
            BoxState::Unsafe(open) => {
                payload["reason"] = json!("a route is open");
                payload["open_routes"] = json!(open);
            }
            BoxState::Unproven(r) | BoxState::Unavailable(r) => payload["reason"] = json!(r),
        }
        if let Some(i) = images {
            payload["images"] = json!(i);
        }
        // D-114: the per-project images the proof did not find; version 2.
        let version = if missing.is_empty() {
            1
        } else {
            payload["missing"] = missing
                .iter()
                .map(|m| json!({ "adapter": m.adapter, "project": m.project, "image": m.image }))
                .collect();
            2
        };
        let mut new = NewEvent::new(
            "tool_sandbox.changed",
            Scope::Kernel,
            Actor::Kernel,
            payload,
        )
        .schema_version(version);
        if let Some(c) = cause {
            new = new.caused_by(c.id);
        }
        let e = self.append(new)?;
        let state = match state {
            BoxState::Proven { engine, .. } => BoxState::Proven {
                at_ms: e.time_ms,
                engine,
            },
            other => {
                self.tool_box.ready = None;
                other
            }
        };
        self.tool_box.state = state;
        self.tool_box.event = Some(e.id);
        Ok(())
    }

    /// Before a sandboxed call of `adapter` for `project`: whether it may
    /// run. `cause` is what asks for it (an approval, or the human's
    /// `retry`), and causes what is logged. A call whose project's image was
    /// missing at the last proof waits while it still is; once it is there,
    /// the sandbox is proven again, so the new image is proven before
    /// anything runs in it (D-114).
    pub(super) fn sandbox_gate(
        &mut self,
        cause: &Event,
        adapter: &str,
        project: Option<&str>,
    ) -> Result<Gate, KernelError> {
        let gate = self.sandbox_gate_any(cause)?;
        let missing = match &gate {
            Gate::Run(sb) => sb.missing_for(adapter, project).cloned(),
            _ => None,
        };
        let (Gate::Run(sb), Some(missing)) = (&gate, missing) else {
            return Ok(gate);
        };
        if !sb.has_image(&missing.image) {
            return Ok(Gate::Unavailable(missing.reason()));
        }
        self.prove_tool_sandbox(self.proof_trigger(cause), Some(cause))?;
        let gate = self.current_gate();
        Ok(match &gate {
            Gate::Run(sb) => match sb.missing_for(adapter, project) {
                Some(m) => Gate::Unavailable(m.reason()),
                None => gate,
            },
            _ => gate,
        })
    }

    /// What a proof asked for by `cause` is logged as.
    fn proof_trigger(&self, cause: &Event) -> &'static str {
        if cause.event_type == "escalation.answered" {
            "retry"
        } else {
            "action"
        }
    }

    /// Whether a sandboxed call may run, by the state alone.
    fn current_gate(&self) -> Gate {
        match &self.tool_box.state {
            BoxState::Proven { .. } => {
                Gate::Run(self.tool_box.ready.clone().expect("proven means prepared"))
            }
            BoxState::Unsafe(open) => Gate::Unsafe(open.join("; ")),
            BoxState::Unproven(r) | BoxState::Unavailable(r) => Gate::Unavailable(r.clone()),
        }
    }

    /// The gate for any sandboxed call, whatever its project.
    fn sandbox_gate_any(&mut self, cause: &Event) -> Result<Gate, KernelError> {
        if let BoxState::Proven { at_ms, engine } = self.tool_box.state.clone() {
            let max_s = self.state.tool_sandbox_max_age();
            let age_ms = self.newest_event_ms()?.saturating_sub(at_ms);
            if age_ms > (max_s.saturating_mul(1000)).min(i64::MAX as u64) as i64 {
                self.set_tool_box(
                    BoxState::Unproven(format!(
                        "the last proof is older than {} ({max_s} s)",
                        policy::TOOL_SANDBOX_MAX_AGE
                    )),
                    "age",
                    Some(cause),
                    None,
                    &[],
                )?;
            } else {
                let ready = self.tool_box.ready.clone().expect("proven means prepared");
                match container::engine_identity(ready.docker()) {
                    Ok(now) if now == engine => return Ok(Gate::Run(ready)),
                    Ok(now) => self.set_tool_box(
                        BoxState::Unproven(format!(
                            "the container engine changed, from {} (Docker {}, kernel {}) to {} \
                             (Docker {}, kernel {})",
                            engine.id,
                            engine.version,
                            engine.kernel,
                            now.id,
                            now.version,
                            now.kernel
                        )),
                        "engine_changed",
                        Some(cause),
                        None,
                        &[],
                    )?,
                    Err(e) => self.set_tool_box(
                        BoxState::Unavailable(e),
                        "engine_failed",
                        Some(cause),
                        None,
                        &[],
                    )?,
                }
            }
        }
        if !self.tool_box.is_unsafe() {
            self.prove_tool_sandbox(self.proof_trigger(cause), Some(cause))?;
        }
        Ok(self.current_gate())
    }

    /// After a sandboxed call failed: if the engine no longer answers, the
    /// sandbox is unavailable.
    pub(super) fn after_sandboxed_error(&mut self, cause: &Event) -> Result<(), KernelError> {
        if !matches!(self.tool_box.state, BoxState::Proven { .. }) {
            return Ok(());
        }
        let Some(ready) = self.tool_box.ready.clone() else {
            return Ok(());
        };
        if let Err(e) = container::engine_identity(ready.docker()) {
            self.set_tool_box(
                BoxState::Unavailable(e),
                "engine_failed",
                Some(cause),
                None,
                &[],
            )?;
        }
        Ok(())
    }

    /// The time of the newest event in the log.
    fn newest_event_ms(&self) -> Result<i64, KernelError> {
        let (seq, _) = self.log.head()?;
        Ok(self
            .log
            .read_after(seq.saturating_sub(1), 1)?
            .first()
            .map_or(0, |e| e.time_ms))
    }

    /// What asks for a sandboxed call of `action`: the human's last answer
    /// to a sandbox hold of it, if it was held, else `default`.
    pub(super) fn sandbox_cause(
        &self,
        action: EventId,
        default: &Event,
    ) -> Result<Event, KernelError> {
        Ok(match self.state.sandbox_answer(action) {
            Some(answer) => self.log.get(answer)?.unwrap_or_else(|| default.clone()),
            None => default.clone(),
        })
    }

    /// An action whose sandbox is unavailable waits for the human (P-26),
    /// who answers `retry` or `stop`: an approved one before it runs, and one
    /// whose tool classifies its own calls before it is classified. With no
    /// answer by the escalation deadline, it is rejected (D-36).
    pub(super) fn sandbox_hold(
        &mut self,
        cause: &Event,
        action: EventId,
        tool: &str,
        reason: String,
        approved: bool,
    ) -> Result<(), KernelError> {
        let (waits, then) = if approved {
            (
                "is approved and waits for you".to_owned(),
                "the action runs",
            )
        } else {
            (
                format!(
                    "waits for you before it is classified, since `{tool}` classifies its own \
                     calls in the sandbox"
                ),
                "the action is classified and goes on",
            )
        };
        let question = format!(
            "The tool sandbox is unavailable, so `{tool}` cannot run yet: {reason}. The action \
             {waits}. Answer `retry` once that is fixed: the sandbox is proven \
             again and, if the proof passes, {then}. Or answer `stop` to reject the action."
        );
        self.append(
            kernel_event(
                cause,
                "escalation.raised",
                json!({
                    "question": question,
                    "options": ["retry", "stop"],
                    "sandbox": { "action_event_id": action.to_string(), "reason": reason },
                }),
            )
            .schema_version(3),
        )?;
        Ok(())
    }

    /// The human's answer to a sandbox hold: `retry` runs the action through
    /// the gate again; `stop` rejects it, and the role is told.
    pub(super) fn answer_sandbox_hold(
        &mut self,
        answered: &Event,
        action: EventId,
    ) -> Result<(), KernelError> {
        let Some(a) = self.state.actions.get(&action) else {
            return Ok(());
        };
        if a.finished() {
            return Ok(());
        }
        if answered.payload["answer"] == "retry" {
            // Held before it ran, or before it was classified.
            match a.approved {
                Some((approved, _)) => self.queue.push_back((approved, Hook::Execute)),
                None => self.queue.push_back((action, Hook::Classify)),
            }
            return Ok(());
        }
        let reason = answered.payload["note"]
            .as_str()
            .unwrap_or("the human stopped it while the tool sandbox was unavailable")
            .to_owned();
        self.append(kernel_event(
            answered,
            "action.rejected",
            json!({ "by": "human", "reason": reason }),
        ))?;
        Ok(())
    }
}
