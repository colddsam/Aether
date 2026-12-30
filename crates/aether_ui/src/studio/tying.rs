//! Works out automatic weights while the editor goes on: on a thread, or in browsers a few
//! milliseconds in each frame.

use aether_core::dcc::rigging::NewBone;
use aether_core::{CommandBus, EngineCommand, EntityId, RigId, Scene, SkinJob};

use super::sentence;
use crate::state::EditorState;

/// What a mesh is tied to.
#[derive(Clone, Debug)]
pub(super) enum Skeleton {
    Known(RigId),
    New { name: String, bones: Vec<NewBone> },
}

impl Skeleton {
    fn job(&self, scene: &Scene, id: EntityId) -> Result<SkinJob, String> {
        match self {
            Self::Known(rig) => SkinJob::new(scene, id, *rig),
            Self::New { name, bones } => {
                SkinJob::with_new_rig(scene, id, name.clone(), bones.clone())
            }
        }
        .map_err(|e| e.to_string())
    }
}

/// Weights that are on their way.
pub(super) struct Tying {
    pub entity: EntityId,
    skeleton: Skeleton,
    work: work::Work,
    /// The scene that it is for. Another can have an entity with the same number.
    scene: u64,
}

impl Tying {
    pub fn progress(&self) -> f32 {
        self.work.progress()
    }
}

/// Begins to tie a mesh to a skeleton with automatic weights. The scene changes once they are
/// there.
pub(super) fn start(state: &mut EditorState, scene: &Scene, entity: EntityId, skeleton: Skeleton) {
    match skeleton.job(scene, entity) {
        Ok(job) => {
            state.studio.message = None;
            let work = work::Work::new(job);
            let scene = state.studio.rig.scene;
            state.studio.rig.tying = Some(Tying { entity, skeleton, work, scene });
        }
        Err(error) => state.studio.message = Some(sentence(&error)),
    }
}

/// Goes on with the work, and ties the mesh when it is done.
pub(super) fn go_on(ctx: &egui::Context, state: &mut EditorState, bus: &CommandBus) {
    let scene = bus.scene();
    state.studio.rig.scene = bus.scenes_opened();
    // What the pointer is changing right now would be one undo step with this, or stale at once.
    if state.studio.rig.is_stroking() || state.studio.modal.is_some() {
        return;
    }
    let Some(mut tying) = state.studio.rig.tying.take() else { return };
    ctx.request_repaint();
    if !(tying.scene == bus.scenes_opened() && scene.contains(tying.entity)) {
        return;
    }
    let job = match tying.work.poll() {
        work::State::Running => return state.studio.rig.tying = Some(tying),
        work::State::Lost => {
            return state.studio.message = Some("Automatic weights failed.".to_owned());
        }
        work::State::Done(job) => job,
    };
    if !job.is_current(scene) {
        // The mesh or a bone has changed since.
        return start(state, scene, tying.entity, tying.skeleton);
    }
    match job.finish(scene) {
        Ok(command @ EngineCommand::Batch { .. }) => {
            if matches!(tying.skeleton, Skeleton::New { .. }) {
                state.studio.rig.choose(1);
            }
            state.command(command);
        }
        Ok(_) => {}
        Err(error) => state.studio.message = Some(sentence(&error.to_string())),
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod work {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::mpsc::{Receiver, TryRecvError, channel};

    use aether_core::SkinJob;

    pub enum State {
        Running,
        Done(Box<SkinJob>),
        Lost,
    }

    #[derive(Default)]
    struct Shared {
        /// Bits of a number from 0 to 1.
        progress: AtomicU32,
        is_cancelled: AtomicBool,
    }

    pub struct Work {
        done: Receiver<Box<SkinJob>>,
        shared: Arc<Shared>,
    }

    impl Work {
        pub fn new(mut job: SkinJob) -> Self {
            let shared = Arc::new(Shared::default());
            let (finished, done) = channel();
            let seen = shared.clone();
            std::thread::spawn(move || {
                while !job.advance() {
                    seen.progress.store(job.progress().to_bits(), Ordering::Relaxed);
                    if seen.is_cancelled.load(Ordering::Relaxed) {
                        return;
                    }
                }
                // Nobody may be waiting any more.
                let _ = finished.send(Box::new(job));
            });
            Self { done, shared }
        }

        pub fn progress(&self) -> f32 {
            f32::from_bits(self.shared.progress.load(Ordering::Relaxed))
        }

        pub fn poll(&mut self) -> State {
            match self.done.try_recv() {
                Ok(job) => State::Done(job),
                Err(TryRecvError::Empty) => State::Running,
                Err(TryRecvError::Disconnected) => State::Lost,
            }
        }
    }

    impl Drop for Work {
        fn drop(&mut self) {
            self.shared.is_cancelled.store(true, Ordering::Relaxed);
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod work {
    use aether_core::SkinJob;
    use web_time::{Duration, Instant};

    /// A frame has 16 ms, most of which others need.
    const SLICE: Duration = Duration::from_millis(4);

    pub enum State {
        Running,
        Done(Box<SkinJob>),
        #[expect(dead_code, reason = "only threads get lost")]
        Lost,
    }

    pub struct Work(Option<Box<SkinJob>>);

    impl Work {
        pub fn new(job: SkinJob) -> Self {
            Self(Some(Box::new(job)))
        }

        pub fn progress(&self) -> f32 {
            self.0.as_ref().map_or(1.0, |job| job.progress())
        }

        pub fn poll(&mut self) -> State {
            let start = Instant::now();
            while let Some(job) = &mut self.0 {
                if job.advance() {
                    return self.0.take().map_or(State::Running, State::Done);
                }
                if start.elapsed() > SLICE {
                    break;
                }
            }
            State::Running
        }
    }
}
