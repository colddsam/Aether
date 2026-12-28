//! Carries requests from server threads to the thread that owns the scene.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use crate::protocol::{AgentRequest, AgentResult};

type Reply = Box<dyn FnOnce(AgentResult) + Send>;

/// A request waiting for its answer.
pub struct PendingRequest {
    pub request: AgentRequest,
    reply: Reply,
}

impl PendingRequest {
    pub fn split(self) -> (AgentRequest, impl FnOnce(AgentResult)) {
        (self.request, self.reply)
    }
}

/// Main-thread end of the queue.
pub struct AgentQueue {
    receiver: Receiver<PendingRequest>,
}

impl AgentQueue {
    pub fn poll(&self) -> Option<PendingRequest> {
        self.receiver.try_recv().ok()
    }
}

/// Server end of the queue.
#[derive(Clone)]
pub struct AgentHandle {
    sender: Sender<PendingRequest>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl AgentHandle {
    /// Queues a request and wakes the main thread. If the app is gone, `reply` is dropped.
    pub fn send(&self, request: AgentRequest, reply: impl FnOnce(AgentResult) + Send + 'static) {
        if self.sender.send(PendingRequest { request, reply: Box::new(reply) }).is_ok() {
            (self.wake)();
        }
    }
}

/// Creates a queue; `wake` must make the main thread poll it soon.
pub fn agent_queue(wake: impl Fn() + Send + Sync + 'static) -> (AgentHandle, AgentQueue) {
    let (sender, receiver) = channel();
    (AgentHandle { sender, wake: Arc::new(wake) }, AgentQueue { receiver })
}
