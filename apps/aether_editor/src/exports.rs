//! Exports for other programs. They work on a copy of the scene on another thread, one after the
//! other, so that editing goes on. Browsers have no threads and do them at once.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use aether_ui::ModelExport;

/// Tells which share is done, and hears whether to go on.
pub type GoOn<'a> = &'a dyn Fn(f32) -> bool;
type Work<T> = Box<dyn FnOnce(GoOn<'_>) -> T + Send>;

/// Jobs that end with a `T`.
pub struct Exports<T> {
    running: Option<Running<T>>,
    waiting: VecDeque<(String, Work<T>)>,
}

struct Running<T> {
    name: String,
    state: Arc<State>,
    answer: Receiver<T>,
}

#[derive(Default)]
struct State {
    /// Bits of a number from 0 to 1.
    share: AtomicU32,
    stop: AtomicBool,
}

/// How a job ended.
#[derive(Debug, PartialEq)]
pub enum End<T> {
    /// With what it found, and whether someone cancelled it meanwhile.
    Done(T, bool),
    /// It broke down. This is its name.
    Broken(String),
}

impl<T> Default for Exports<T> {
    fn default() -> Self {
        Self { running: None, waiting: VecDeque::new() }
    }
}

impl<T: Send + 'static> Exports<T> {
    /// Does it after those before it.
    pub fn add(&mut self, name: String, work: impl FnOnce(GoOn<'_>) -> T + Send + 'static) {
        self.waiting.push_back((name, Box::new(work)));
        self.begin();
    }

    fn begin(&mut self) {
        if self.running.is_some() {
            return;
        }
        let Some((name, work)) = self.waiting.pop_front() else { return };
        let state = Arc::new(State::default());
        let (sender, answer) = channel();
        let shared = state.clone();
        let run = move || {
            let go_on = |share: f32| {
                shared.share.store(share.to_bits(), Ordering::Relaxed);
                !shared.stop.load(Ordering::Relaxed)
            };
            // The window may be gone when it is done.
            drop(sender.send(work(&go_on)));
        };
        #[cfg(not(target_arch = "wasm32"))]
        std::thread::spawn(run);
        #[cfg(target_arch = "wasm32")]
        run();
        self.running = Some(Running { name, state, answer });
    }

    /// A job that has ended since the last call.
    pub fn poll(&mut self) -> Option<End<T>> {
        let running = self.running.as_ref()?;
        let answer = match running.answer.try_recv() {
            Err(TryRecvError::Empty) => return None,
            other => other.ok(),
        };
        let running = self.running.take()?;
        self.begin();
        let stopped = running.state.stop.load(Ordering::Relaxed);
        Some(answer.map_or(End::Broken(running.name), |answer| End::Done(answer, stopped)))
    }

    /// Stops the one that is running. Those behind it go on.
    pub fn cancel(&self) {
        if let Some(running) = &self.running {
            running.state.stop.store(true, Ordering::Relaxed);
        }
    }

    /// What the interface shows.
    pub fn view(&self) -> Option<ModelExport<'_>> {
        self.running.as_ref().map(|r| ModelExport {
            name: &r.name,
            share: f32::from_bits(r.state.share.load(Ordering::Relaxed)),
            stopping: r.state.stop.load(Ordering::Relaxed),
            waiting: self.waiting.len(),
        })
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn wait<T: Send + 'static>(exports: &mut Exports<T>) -> End<T> {
        let start = Instant::now();
        loop {
            if let Some(end) = exports.poll() {
                return end;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "it never ends");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn jobs_follow_each_other_and_do_not_hold_up_the_caller() {
        let mut exports = Exports::default();
        let (release, gate) = channel();
        exports.add("first".into(), move |go_on| {
            assert!(go_on(0.25));
            gate.recv().unwrap();
            1
        });
        exports.add("second".into(), |_| 2);
        assert_eq!(exports.poll(), None);
        let start = Instant::now();
        while exports.view().unwrap().share != 0.25 {
            assert!(start.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(1));
        }
        let view = exports.view().unwrap();
        assert_eq!((view.name, view.waiting, view.stopping), ("first", 1, false));
        release.send(()).unwrap();
        assert_eq!(wait(&mut exports), End::Done(1, false));
        assert_eq!(wait(&mut exports), End::Done(2, false));
        assert!(exports.view().is_none() && exports.poll().is_none());
    }

    #[test]
    fn cancelling_stops_only_the_job_that_runs() {
        let mut exports = Exports::default();
        exports.cancel();
        let until_stopped = |go_on: GoOn<'_>| {
            while go_on(0.5) {
                std::thread::sleep(Duration::from_millis(1));
            }
            "stopped"
        };
        exports.add("long".into(), until_stopped);
        exports.add("next".into(), |go_on| if go_on(0.0) { "done" } else { "stopped" });
        exports.cancel();
        assert!(exports.view().unwrap().stopping);
        assert_eq!(wait(&mut exports), End::Done("stopped", true));
        assert_eq!(wait(&mut exports), End::Done("done", false));
    }

    #[test]
    fn a_job_that_breaks_down_does_not_block_the_next() {
        let mut exports = Exports::default();
        exports.add("bad".into(), |_| panic!("on purpose"));
        exports.add("good".into(), |_| 3);
        assert_eq!(wait(&mut exports), End::Broken("bad".into()));
        assert_eq!(wait(&mut exports), End::Done(3, false));
    }
}
