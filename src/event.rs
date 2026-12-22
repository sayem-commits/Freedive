use crate::models::downloader::DownloadProgress;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::lock;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum AgentEvent {
    Status { text: String },
    TaskStarted { goal: String },
    StepStarted { index: usize, description: String },
    StepFinished { index: usize, ok: bool, detail: String },
    Thinking { text: String },
    AssistantText { text: String },
    Speaking { text: String },
    Listening { hint: String },
    Transcript { text: String },
    Progress(DownloadProgress),
    OverlayClear,
    TaskFinished { summary: String },
    TaskStopped,
    ModelsChanged,
    ConfigChanged,
    Error { message: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TimestampedEvent {
    pub unix_ms: u64,
    pub event: AgentEvent,
}

/// Simple fan-out event bus used by the native HUD, terminal CLI, and tests.
#[derive(Clone, Default)]
pub struct EventBus {
    inner: Arc<Mutex<BusInner>>,
}

#[derive(Default)]
struct BusInner {
    next_id: u64,
    subs: Vec<(u64, crossbeam_channel::Sender<TimestampedEvent>)>,
    recent: Vec<TimestampedEvent>,
}

pub struct EventSubscription {
    id: u64,
    bus: EventBus,
    pub receiver: crossbeam_channel::Receiver<TimestampedEvent>,
}

impl Drop for EventSubscription {
    fn drop(&mut self) {
        let mut inner = lock(&self.bus.inner);
        inner.subs.retain(|(id, _)| *id != self.id);
    }
}

impl EventBus {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn subscribe(&self) -> EventSubscription {
        let (tx, rx) = crossbeam_channel::unbounded();
        let id = {
            let mut inner = lock(&self.inner);
            inner.next_id += 1;
            let id = inner.next_id;
            for past in inner.recent.iter().rev().take(40).rev() {
                let _ = tx.send(past.clone());
            }
            inner.subs.push((id, tx));
            id
        };
        EventSubscription {
            id,
            bus: self.clone(),
            receiver: rx,
        }
    }

    pub fn emit(&self, event: AgentEvent) {
        let ev = TimestampedEvent {
            unix_ms: now_unix_ms(),
            event,
        };
        let mut inner = lock(&self.inner);
        inner.recent.push(ev.clone());
        if inner.recent.len() > 120 {
            let drop = inner.recent.len() - 120;
            inner.recent.drain(..drop);
        }
        inner.subs.retain(|(_, tx)| tx.send(ev.clone()).is_ok());
    }

    pub fn status(&self, text: impl Into<String>) {
        self.emit(AgentEvent::Status { text: text.into() });
    }

    pub fn error(&self, message: impl Into<String>) {
        self.emit(AgentEvent::Error {
            message: message.into(),
        });
    }
}

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bus_delivers_to_active_subscribers_only() {
        let bus = EventBus::new();
        let sub_a = bus.subscribe();
        bus.emit(AgentEvent::Status { text: "one".into() });
        {
            let sub_b = bus.subscribe();
            bus.status("two");
            assert!(sub_b.receiver.try_iter().any(|e| matches!(e.event, AgentEvent::Status { ref text } if text == "two")));
        }
        bus.emit(AgentEvent::TaskStopped);
        assert_eq!(sub_a.receiver.try_iter().count(), 3); // initial recent replay is empty on creation
    }
}
