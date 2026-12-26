//! Signed authority (chat stage B, D-64 to D-68). Once an owner device is
//! enrolled, every authority operation of the human channel needs its
//! signature (D-65). A front end asks the kernel to prepare the operation;
//! the kernel writes a statement of what it decides, for one challenge; the
//! device signs the statement, with the owner present (D-64); the front end
//! sends back the challenge and the signature, and the kernel runs the
//! operation it prepared (D-66). The decision's event holds the signature
//! (FR-AUTH-5).
//!
//! The first device, and a recovery, need an elevated caller at the
//! kernel's machine, and are signed by the new key itself (D-67).

use super::*;
use crate::human::Elevation;
use crate::signing::{self, STATEMENT_PURPOSE};

/// An operation prepared for signing, waiting for its signature (D-66).
pub(super) struct Pending {
    request: HumanRequest,
    operation: &'static str,
    statement: String,
    device: String,
    /// The key the signature must verify against: the device's, or the new
    /// key for a first enrolment or a recovery.
    public_key: String,
    /// A first enrolment or a recovery: the caller must be elevated, with a
    /// prompt (D-67).
    at_machine: bool,
    /// What it decides, as it was when prepared.
    subject: Value,
    expires_ms: i64,
}

/// At most this many challenges wait at once; past it, the oldest goes.
const MAX_PENDING: usize = 32;

/// Whether the caller shows the owner is at the kernel's machine (D-67).
fn at_machine(elevation: Elevation) -> Result<(), String> {
    match elevation {
        Elevation::Prompted => Ok(()),
        Elevation::No => Err(
            "the first device, and a recovery, are enrolled only from an elevated `byleave` at \
             the kernel's machine (D-67): run it from a terminal opened as administrator"
                .into(),
        ),
        Elevation::Silent => Err(
            "this `byleave` is elevated, but User Account Control elevates without asking, so \
             nothing shows a person is at the machine (D-67): set it to ask, on the secure \
             desktop"
                .into(),
        ),
    }
}

impl Kernel {
    /// One request from the human channel, given how its caller is elevated
    /// (D-67). Once a device is enrolled, an authority operation arrives
    /// only as `prepare` then `signed` (D-65).
    pub fn handle_human_from(
        &mut self,
        elevation: Elevation,
        request: HumanRequest,
    ) -> HumanResponse {
        let result = match request {
            HumanRequest::Prepare { request, device } => self.prepare(elevation, *request, &device),
            HumanRequest::Signed {
                challenge,
                signature,
            } => self.signed_operation(elevation, &challenge, &signature),
            request => match self.unsigned_refusal(&request) {
                Some(why) => self.refuse_authority(operation_name(&request), why, None),
                None => self.human_op(request),
            },
        };
        match result {
            Ok(result) => HumanResponse::Ok { result },
            Err(message) => HumanResponse::Error { message },
        }
    }

    /// Whether `request` decides something, so that once a device is
    /// enrolled it must be signed (D-65). Answering a role's question
    /// decides nothing: it is data for the role (FR-MCP-8).
    fn authority(&self, request: &HumanRequest) -> bool {
        match request {
            HumanRequest::Answer { escalation, .. } => !escalation
                .parse::<EventId>()
                .is_ok_and(|id| self.state.questions.contains_key(&id)),
            // Opening sets policy only if it names budgets (D-80).
            HumanRequest::OpenRoot { budgets, .. } => {
                budgets.as_ref().is_some_and(super::open_roots::any_budget)
            }
            HumanRequest::SetPolicy { .. }
            | HumanRequest::ReopenRoot { .. }
            | HumanRequest::SetRootBudget { .. }
            | HumanRequest::Undo { .. }
            | HumanRequest::LoadPack { .. }
            | HumanRequest::RemovePack { .. }
            | HumanRequest::ReleaseKillSwitch { .. }
            | HumanRequest::AcceptKnowledge { .. }
            | HumanRequest::RejectKnowledge { .. }
            | HumanRequest::RevertKnowledge { .. }
            | HumanRequest::EnrolDevice { .. }
            | HumanRequest::RevokeDevice { .. }
            | HumanRequest::PairPhone { .. } => true,
            _ => false,
        }
    }

    /// Why `request` may not run unsigned, if it may not.
    fn unsigned_refusal(&self, request: &HumanRequest) -> Option<String> {
        let operation = operation_name(request);
        if matches!(
            request,
            HumanRequest::EnrolDevice { .. } | HumanRequest::RevokeDevice { .. }
        ) {
            return Some(format!(
                "`{operation}` is always signed (D-67): prepare it, and sign what the kernel \
                 prepares"
            ));
        }
        (self.state.signing() && self.authority(request)).then(|| {
            format!(
                "`{operation}` must be signed by an enrolled device (D-65): prepare it, and sign \
                 what the kernel prepares"
            )
        })
    }

    /// Log a refused authority request (`authority.refused`) and answer it.
    fn refuse_authority(
        &mut self,
        operation: &str,
        reason: String,
        device: Option<&str>,
    ) -> Result<Value, String> {
        let mut payload = json!({ "operation": operation, "reason": reason });
        if let Some(d) = device.filter(|d| !d.is_empty()) {
            payload["device"] = json!(d);
        }
        self.append(NewEvent::new(
            "authority.refused",
            Scope::Kernel,
            Actor::Human,
            payload,
        ))
        .map_err(|e| e.to_string())?;
        Err(reason)
    }

    /// Prepare an authority operation for `device` to sign (D-66): the
    /// statement, its challenge, and the kernel's view of what it decides
    /// (FR-AUTH-7).
    fn prepare(
        &mut self,
        elevation: Elevation,
        request: HumanRequest,
        device: &str,
    ) -> Result<Value, String> {
        let now = self.clock.now();
        self.challenges.retain(|_, p| p.expires_ms >= now);
        let operation = operation_name(&request);
        if !self.authority(&request) {
            return Err(format!(
                "`{operation}` is not an authority operation: send it as it is, unsigned"
            ));
        }
        // Who signs: the new key, for a first enrolment or a recovery; an
        // enrolled device otherwise.
        let (public_key, at_machine_needed) = match &request {
            HumanRequest::EnrolDevice {
                name,
                public_key,
                recover,
            } if *recover || !self.state.signing() => {
                if let Err(why) = at_machine(elevation) {
                    return self.refuse_authority(operation, why, Some(device));
                }
                if device != name {
                    return Err(format!(
                        "the new device signs its own enrolment: prepare it for `{name}`"
                    ));
                }
                signing::public_key(public_key)?;
                (public_key.clone(), true)
            }
            _ => {
                if !self.state.signing() {
                    return Err(
                        "no device is enrolled, so nothing is signed yet: send the operation as \
                         it is (D-65)"
                            .into(),
                    );
                }
                match self.state.devices.get(device) {
                    None => {
                        return self.refuse_authority(
                            operation,
                            format!("device `{device}` is not enrolled"),
                            Some(device),
                        );
                    }
                    Some(d) if d.revoked.is_some() => {
                        return self.refuse_authority(
                            operation,
                            format!("device `{device}` was revoked"),
                            Some(device),
                        );
                    }
                    Some(d) => (d.public_key.clone(), false),
                }
            }
        };
        let subject = self.subject_of(&request)?;
        let view = self.authority_view(&request, &subject)?;
        let challenge = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let expires_ms = now.saturating_add(self.state.challenge_seconds() as i64 * 1000);
        // The head of the log: each signed decision is also a signed
        // checkpoint of the chain (B-90).
        let (seq, hash) = self.log.head().map_err(|e| e.to_string())?;
        let statement = json!({
            "purpose": STATEMENT_PURPOSE,
            "operation": operation,
            "request": request,
            "subject": subject,
            "device": device,
            "key": signing::fingerprint(&public_key)?,
            "challenge": challenge,
            "expires_ms": expires_ms,
            "log": { "seq": seq, "hash": hash },
        })
        .to_string();
        while self.challenges.len() >= MAX_PENDING {
            let Some(oldest) = self
                .challenges
                .iter()
                .min_by_key(|(_, p)| p.expires_ms)
                .map(|(c, _)| c.clone())
            else {
                break;
            };
            self.challenges.remove(&oldest);
        }
        self.challenges.insert(
            challenge.clone(),
            Pending {
                request,
                operation,
                statement: statement.clone(),
                device: device.to_owned(),
                public_key,
                at_machine: at_machine_needed,
                subject,
                expires_ms,
            },
        );
        Ok(json!({
            "challenge": challenge,
            "statement": statement,
            "expires_ms": expires_ms,
            "view": view,
        }))
    }

    /// The signature for a prepared operation (D-66): checked, then the
    /// operation prepared runs, its decision event holding the signature.
    fn signed_operation(
        &mut self,
        elevation: Elevation,
        challenge: &str,
        signature: &str,
    ) -> Result<Value, String> {
        let Some(p) = self.challenges.remove(challenge) else {
            return self.refuse_authority(
                "signed",
                "no challenge of that name is waiting: it was used, it expired, or the kernel \
                 restarted since it was prepared. Prepare the operation again"
                    .into(),
                None,
            );
        };
        let (operation, device) = (p.operation, p.device.clone());
        let refuse = |k: &mut Self, why: String| k.refuse_authority(operation, why, Some(&device));
        if self.clock.now() > p.expires_ms {
            return refuse(
                self,
                "the challenge expired: prepare the operation again".into(),
            );
        }
        if p.at_machine {
            if let Err(why) = at_machine(elevation) {
                return refuse(self, why);
            }
            let recover = matches!(p.request, HumanRequest::EnrolDevice { recover: true, .. });
            if !recover && self.state.signing() {
                return refuse(
                    self,
                    "a device was enrolled since this was prepared: it signs for another".into(),
                );
            }
        } else {
            let active = self
                .state
                .devices
                .get(&p.device)
                .is_some_and(|d| d.revoked.is_none() && d.public_key == p.public_key);
            if !active {
                return refuse(self, format!("device `{device}` was revoked"));
            }
        }
        if let Err(why) = signing::verify(&p.public_key, &p.statement, signature) {
            return refuse(self, why);
        }
        match self.subject_of(&p.request) {
            Ok(now) if now == p.subject => {}
            Ok(_) => {
                return refuse(
                    self,
                    "what was signed has changed since it was prepared: prepare it again".into(),
                );
            }
            Err(e) => {
                return refuse(
                    self,
                    format!("what was signed has changed since it was prepared: {e}"),
                );
            }
        }
        self.signed = Some(json!({
            "device": p.device,
            "key": signing::fingerprint(&p.public_key)?,
            "statement": p.statement,
            "signature": signature.trim().to_ascii_lowercase(),
        }));
        let result = self.human_op(p.request);
        self.signed = None;
        result
    }

    /// A decision event, carrying the signature it was made under, if any
    /// (FR-AUTH-5): then at `signed_version`, the schema that has `signed`.
    pub(super) fn under_signature(&self, mut event: NewEvent, signed_version: u32) -> NewEvent {
        if let Some(s) = &self.signed {
            event.payload["signed"] = s.clone();
            event.schema_version = signed_version;
        }
        event
    }

    /// An event, as a statement names it: its identifier and the content
    /// hash it carries in the chain (FR-LOG-6).
    fn subject_event(&self, id: EventId) -> Result<Value, String> {
        let e = self
            .log
            .get(id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("there is no event {id}"))?;
        Ok(json!({ "event": id.to_string(), "hash": e.hash }))
    }

    /// What an authority operation decides, as the kernel's data has it now
    /// (FR-AUTH-3, FR-AUTH-4). The same request gives the same subject
    /// until something it rests on changes.
    fn subject_of(&self, request: &HumanRequest) -> Result<Value, String> {
        let id = |text: &str, what: &str| {
            text.parse::<EventId>()
                .map_err(|_| format!("not {what} id"))
        };
        match request {
            HumanRequest::Answer { escalation, .. } => {
                let e = id(escalation, "an escalation")?;
                if !self.state.pending_escalations().contains(&e) {
                    return Err("no escalation with that id is waiting".into());
                }
                let view = self.escalation_view(e).map_err(|e| e.to_string())?;
                let mut subject = self.subject_event(e)?;
                subject["kind"] = json!(view.kind);
                if view.kind == "action" {
                    let pack = self
                        .log
                        .get(e)
                        .map_err(|e| e.to_string())?
                        .map(|e| e.scope.as_str().to_owned());
                    subject["action"] = json!({
                        "tool": view.tool,
                        "arguments": view.arguments,
                        "class": view.class,
                        "pack": pack,
                    });
                }
                Ok(subject)
            }
            HumanRequest::SetPolicy {
                key,
                value,
                pack,
                global,
            } => {
                policy::check_value(key, value)?;
                let scope = self.policy_scope(key, pack.as_deref(), *global)?;
                let old = self
                    .state
                    .policy_value(scope.as_str(), key)
                    .unwrap_or(Value::Null);
                Ok(json!({ "scope": scope.as_str(), "key": key, "old": old, "new": value }))
            }
            HumanRequest::Undo { action } => {
                // The subject names the proposal however the action was
                // given (D-120), so what is signed does not change.
                let a = id(action, "an action")?;
                let a = self
                    .state
                    .undo_action(a)
                    .ok_or_else(|| format!("there is no action {action}"))?;
                self.subject_event(a)
            }
            HumanRequest::LoadPack { name } => {
                let (dir, _, _) = crate::pack::find(&self.config.pack_dirs, name)?;
                let files = crate::skills::folder_digest(&dir)
                    .map_err(|e| format!("pack `{name}`: {e}"))?;
                Ok(json!({ "pack": name, "files": files }))
            }
            HumanRequest::RemovePack { name } => {
                let p = self.pack_named(Some(name))?;
                Ok(json!({ "pack": name, "version": p.version }))
            }
            HumanRequest::ReleaseKillSwitch { .. } => {
                let e = self
                    .state
                    .kill_switch_event
                    .ok_or_else(|| "the kill switch is not engaged".to_owned())?;
                self.subject_event(e)
            }
            HumanRequest::AcceptKnowledge { proposal, .. }
            | HumanRequest::RejectKnowledge { proposal, .. } => {
                let p = id(proposal, "a proposal")?;
                if !self.state.proposals.contains_key(&p) {
                    return Err(format!("there is no proposal {proposal}"));
                }
                self.subject_event(p)
            }
            HumanRequest::RevertKnowledge { skill, .. } => {
                let accepted = self
                    .live_updates(skill)
                    .last()
                    .and_then(|(_, p)| match &p.status {
                        crate::state::KnowledgeStatus::Accepted { event, .. } => Some(event),
                        _ => None,
                    })
                    .ok_or_else(|| format!("skill `{skill}` has no accepted update in effect"))?;
                self.subject_event(*accepted)
            }
            HumanRequest::EnrolDevice {
                name,
                public_key,
                recover,
            } => {
                let revokes: Vec<&String> = if *recover {
                    self.active_devices()
                } else {
                    Vec::new()
                };
                Ok(json!({
                    "device": name,
                    "key": signing::fingerprint(public_key)?,
                    "recover": recover,
                    "revokes": revokes,
                }))
            }
            HumanRequest::RevokeDevice { name, .. } => {
                let d = self
                    .state
                    .devices
                    .get(name)
                    .filter(|d| d.revoked.is_none())
                    .ok_or_else(|| format!("device `{name}` is not enrolled"))?;
                self.subject_event(d.enrolled)
            }
            HumanRequest::OpenRoot { .. }
            | HumanRequest::ReopenRoot { .. }
            | HumanRequest::SetRootBudget { .. } => self.open_root_subject(request),
            HumanRequest::PairPhone { name, code_hash } => self.pairing_subject(name, code_hash),
            other => Err(format!(
                "`{}` is not an authority operation",
                operation_name(other)
            )),
        }
    }

    /// The kernel's view of what an operation decides, for the front end to
    /// show before the device signs (FR-AUTH-7): for an escalation, the
    /// tool, its arguments, the class, the pack and the raw events; for the
    /// rest, the subject and its event.
    fn authority_view(&self, request: &HumanRequest, subject: &Value) -> Result<Value, String> {
        if let HumanRequest::Answer { escalation, .. } = request {
            let id: EventId = escalation
                .parse()
                .map_err(|_| "not an escalation id".to_owned())?;
            let view = self.escalation_view(id).map_err(|e| e.to_string())?;
            let mut v = to_value(view);
            v["pack"] = subject["action"]["pack"].clone();
            if v["pack"].is_null() {
                v["pack"] = json!(
                    self.log
                        .get(id)
                        .map_err(|e| e.to_string())?
                        .map(|e| e.scope.as_str().to_owned())
                );
            }
            return Ok(v);
        }
        let mut events = Vec::new();
        if let Some(e) = subject["event"].as_str().and_then(|e| e.parse().ok())
            && let Some(event) = self.log.get(e).map_err(|e| e.to_string())?
        {
            events.push(event_json(&event));
        }
        Ok(json!({
            "operation": operation_name(request),
            "subject": subject,
            "events": events,
        }))
    }

    fn active_devices(&self) -> Vec<&String> {
        self.state
            .devices
            .iter()
            .filter(|(_, d)| d.revoked.is_none())
            .map(|(n, _)| n)
            .collect()
    }

    /// Every device, revoked ones too (D-64).
    pub(super) fn devices_view(&self) -> Value {
        Value::Array(
            self.state
                .devices
                .iter()
                .map(|(name, d)| {
                    json!({
                        "name": name,
                        "key": d.key,
                        "enrolled": d.enrolled.to_string(),
                        "revoked": d.revoked.map(|r| r.to_string()),
                    })
                })
                .collect(),
        )
    }

    /// Enrol a device (D-67), once its signature has been checked: the
    /// first, a later one, or a recovery that revokes every other.
    pub(super) fn enrol_device(
        &mut self,
        name: &str,
        public_key: &str,
        recover: bool,
    ) -> Result<Value, String> {
        let signed = self
            .signed
            .clone()
            .ok_or_else(|| "a device is enrolled only by a signature (D-67)".to_owned())?;
        let name = name.trim();
        if name.is_empty()
            || name.len() > 64
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err("a device's name is 1 to 64 letters, digits, `-` or `_`".into());
        }
        if self
            .state
            .devices
            .get(name)
            .is_some_and(|d| d.revoked.is_none())
        {
            return Err(format!("device `{name}` is already enrolled"));
        }
        signing::public_key(public_key)?;
        let key = signing::fingerprint(public_key)?;
        let how = if recover {
            "recovery"
        } else if signed["device"] == name {
            "first"
        } else {
            "device"
        };
        let others: Vec<String> = if recover {
            self.active_devices().into_iter().cloned().collect()
        } else {
            Vec::new()
        };
        // The new device first, so that the revocations it signs in a
        // recovery are by a device the log knows (FR-AUTH-5).
        self.append(NewEvent::new(
            "device.enrolled",
            Scope::Kernel,
            Actor::Human,
            json!({
                "name": name,
                "public_key": public_key.trim().to_ascii_lowercase(),
                "key": key,
                "how": how,
                "signed": signed,
            }),
        ))
        .map_err(|e| e.to_string())?;
        for other in &others {
            self.append(NewEvent::new(
                "device.revoked",
                Scope::Kernel,
                Actor::Human,
                json!({
                    "name": other,
                    "reason": "replaced by a recovery at the kernel's machine",
                    "signed": signed,
                }),
            ))
            .map_err(|e| e.to_string())?;
        }
        self.challenges.retain(|_, p| !others.contains(&p.device));
        Ok(json!({ "enrolled": name, "revoked": others }))
    }

    /// Revoke a device, once the signature of an enrolled one has been
    /// checked. The last one cannot be: signing cannot be turned off from
    /// the channel (D-65).
    pub(super) fn revoke_device(&mut self, name: &str, reason: &str) -> Result<Value, String> {
        let signed = self
            .signed
            .clone()
            .ok_or_else(|| "a device is revoked only by a signature (D-67)".to_owned())?;
        if reason.trim().is_empty() {
            return Err("give a reason".into());
        }
        if !self
            .state
            .devices
            .get(name)
            .is_some_and(|d| d.revoked.is_none())
        {
            return Err(format!("device `{name}` is not enrolled"));
        }
        if self.active_devices().len() == 1 {
            return Err(format!(
                "`{name}` is the last device: enrol another first, or replace it by a recovery \
                 at the kernel's machine (D-65, D-67)"
            ));
        }
        self.append(NewEvent::new(
            "device.revoked",
            Scope::Kernel,
            Actor::Human,
            json!({ "name": name, "reason": reason, "signed": signed }),
        ))
        .map_err(|e| e.to_string())?;
        self.challenges.retain(|_, p| p.device != name);
        Ok(json!({ "revoked": name }))
    }
}
