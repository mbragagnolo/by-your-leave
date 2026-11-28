//! A role handler for tests (D-39): a deterministic program in place of a
//! model. It reads the kernel's `Invoke` and answers with the proposal written
//! in the role's instructions, as JSON. If that proposal is work, it adds
//! `inputs`: how many inputs the task was given, to show it read its context.
//! With `ask_model` in the instructions it asks for a model call instead,
//! which a handler may not do. Instructions that are a list of proposals
//! answer with the one at the number of earlier steps toward the goal (the
//! last once past the end), so a handler can act and then hand in work.

use by_your_leave_protocol::{AgentToKernel, KernelToAgent, ModelRequest, check_protocol};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

fn main() {
    let mut line = String::new();
    let _ = io::stdin().lock().read_line(&mut line);
    let reply = match serde_json::from_str::<KernelToAgent>(&line) {
        Ok(KernelToAgent::Invoke {
            protocol,
            role,
            context,
        }) => match check_protocol(protocol) {
            Err(reason) => AgentToKernel::NoProposal { reason },
            Ok(()) if role.instructions.contains("ask_model") => AgentToKernel::ModelRequest {
                request: ModelRequest {
                    system: String::new(),
                    messages: vec![],
                    output_schema: None,
                },
            },
            Ok(()) => match serde_json::from_str::<Value>(&role.instructions) {
                Ok(Value::Array(list)) if !list.is_empty() => {
                    let at = context.history.len().min(list.len() - 1);
                    AgentToKernel::Proposal {
                        output: list[at].clone(),
                    }
                }
                Ok(mut proposal) => {
                    if proposal["work"].is_object() {
                        proposal["work"]["inputs"] = json!(context.inputs.len());
                    }
                    AgentToKernel::Proposal { output: proposal }
                }
                Err(e) => AgentToKernel::NoProposal {
                    reason: format!("the instructions are not a proposal: {e}"),
                },
            },
        },
        _ => AgentToKernel::NoProposal {
            reason: "expected an invoke".into(),
        },
    };
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{}", serde_json::to_string(&reply).unwrap());
    let _ = out.flush();
}
