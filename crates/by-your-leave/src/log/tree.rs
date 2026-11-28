//! Rebuilding the tree of events from cause links alone (FR-LOG-4).

use std::collections::HashMap;

use super::envelope::{Event, EventId};

/// The forest formed by `caused_by` links. Events with no cause, or whose
/// cause is not among the events given, are roots.
pub struct CausalTree {
    events: HashMap<EventId, Event>,
    children: HashMap<EventId, Vec<EventId>>,
    roots: Vec<EventId>,
}

impl CausalTree {
    /// Build from events in log order. Children keep log order.
    pub fn from_events(events: impl IntoIterator<Item = Event>) -> Self {
        let events: Vec<Event> = events.into_iter().collect();
        let known: std::collections::HashSet<EventId> = events.iter().map(|e| e.id).collect();
        let mut children: HashMap<EventId, Vec<EventId>> = HashMap::new();
        let mut roots = Vec::new();
        for e in &events {
            match e.caused_by {
                Some(cause) if known.contains(&cause) => {
                    children.entry(cause).or_default().push(e.id)
                }
                _ => roots.push(e.id),
            }
        }
        Self {
            events: events.into_iter().map(|e| (e.id, e)).collect(),
            children,
            roots,
        }
    }

    pub fn roots(&self) -> &[EventId] {
        &self.roots
    }

    pub fn get(&self, id: EventId) -> Option<&Event> {
        self.events.get(&id)
    }

    pub fn children(&self, id: EventId) -> &[EventId] {
        self.children.get(&id).map_or(&[], Vec::as_slice)
    }

    pub fn parent(&self, id: EventId) -> Option<EventId> {
        let cause = self.events.get(&id)?.caused_by?;
        self.events.contains_key(&cause).then_some(cause)
    }

    /// `root` and every event descended from it, depth first, in log order.
    pub fn subtree(&self, root: EventId) -> Vec<EventId> {
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if !self.events.contains_key(&id) {
                continue;
            }
            out.push(id);
            stack.extend(self.children(id).iter().rev());
        }
        out
    }
}
