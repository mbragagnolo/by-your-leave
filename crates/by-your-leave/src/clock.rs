//! The clock (FR-DSP-3, D-5): the only source of time. Every deadline in
//! By Your Leave is a timer: the kernel logs `timer.set`, arms the clock, and the
//! clock tells it when the time has come. Nothing else in the kernel reads the
//! time to decide anything (the log stamps each event, and that is all).
//!
//! The clock's thread sleeps until its next timer is due, or until a new one
//! is armed. It does not wake to check: with no timer set it waits for ever
//! (invariant 11).

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::log::EventId;

/// A timer that has come due: its `timer.set` event, and the tag of the work
/// to stop, if the timer guards running work.
pub type OnDue = Box<dyn Fn(EventId, Option<EventId>) + Send>;

type Entry = (i64, EventId, Option<EventId>);

#[derive(Default)]
struct State {
    timers: BinaryHeap<Reverse<Entry>>,
    stop: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

pub struct Clock {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Clock {
    pub fn start(on_due: OnDue) -> Self {
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        let thread = std::thread::spawn(move || {
            let mut state = s.state.lock().unwrap();
            loop {
                if state.stop {
                    return;
                }
                let next = state.timers.peek().map(|Reverse(t)| *t);
                state = match next {
                    None => s.wake.wait(state).unwrap(),
                    Some((at, timer, interrupt)) => {
                        let now = now_ms();
                        if now >= at {
                            state.timers.pop();
                            drop(state);
                            on_due(timer, interrupt);
                            s.state.lock().unwrap()
                        } else {
                            let wait = Duration::from_millis((at - now) as u64);
                            s.wake.wait_timeout(state, wait).unwrap().0
                        }
                    }
                };
            }
        });
        Self {
            shared,
            thread: Some(thread),
        }
    }

    /// Call back with `timer` at `fires_at_ms`, or at once if that is past.
    pub fn arm(&self, timer: EventId, fires_at_ms: i64, interrupt: Option<EventId>) {
        self.shared
            .state
            .lock()
            .unwrap()
            .timers
            .push(Reverse((fires_at_ms, timer, interrupt)));
        self.shared.wake.notify_all();
    }

    /// The time `delay_ms` from now, for a new timer.
    /// The time now, in milliseconds since the Unix epoch: for what is
    /// decided by the day, such as the daily budgets (D-47).
    pub fn now(&self) -> i64 {
        now_ms()
    }

    pub fn after(&self, delay_ms: u64) -> i64 {
        now_ms().saturating_add(delay_ms as i64)
    }
}

impl Drop for Clock {
    fn drop(&mut self) {
        self.shared.state.lock().unwrap().stop = true;
        self.shared.wake.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn timers_fire_in_order_and_a_past_one_fires_at_once() {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let clock = Clock::start(Box::new(move |t, _| tx.lock().unwrap().send(t).unwrap()));
        let (a, b, c) = (EventId::new(), EventId::new(), EventId::new());
        clock.arm(b, clock.after(300), None);
        clock.arm(a, clock.after(100), None);
        clock.arm(c, 0, None);
        let got: Vec<EventId> = (0..3)
            .map(|_| rx.recv_timeout(Duration::from_secs(5)).unwrap())
            .collect();
        assert_eq!(got, [c, a, b]);
    }
}
