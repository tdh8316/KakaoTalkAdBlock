//! The UI only changes a request, reads a short status or joins at shutdown.
//! No Win32 calls, channel waits or signature checks happen under the state lock.

use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex, MutexGuard,
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use windows::core::Result;

use super::{Journal, Process, Status, events, find_target, monitor, restore, window};
use crate::cosmetic::discovery::ImageCheck;

const POLL: Duration = Duration::from_secs(1);
const WORKER_FAILED: &str = "창 관리 작업이 비정상적으로 종료되었습니다.";

struct State {
    enabled: bool,
    closing: bool,
    generation: u64,
    status: Status,
    pending: Option<[u16; 4]>,
    notified: HashSet<[u16; 4]>,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(in crate::win) struct Controller {
    state: Arc<Mutex<State>>,
    wake: SyncSender<()>,
    worker: Option<JoinHandle<()>>,
}

impl Controller {
    pub(in crate::win) fn new() -> Self {
        Self::start(find_target)
    }

    fn start<P: Client>(discover: impl FnMut() -> Result<Option<P>> + Send + 'static) -> Self {
        let state = Arc::new(Mutex::new(State {
            enabled: false,
            closing: false,
            generation: 0,
            status: Status::Disabled,
            pending: None,
            notified: HashSet::new(),
        }));
        let (wake, rx) = sync_channel(1);
        let shared = state.clone();
        let worker = match thread::Builder::new()
            .name("cosmetic".into())
            .spawn(move || supervise(&shared, rx, discover))
        {
            Ok(worker) => Some(worker),
            Err(e) => {
                lock(&state).status =
                    Status::Error(format!("창 관리 작업을 시작할 수 없습니다. {e}"));
                None
            }
        };
        Self {
            state,
            wake,
            worker,
        }
    }

    pub(in crate::win) fn set_enabled(&self, enabled: bool) {
        let mut state = lock(&self.state);
        if self.worker.is_none() || state.closing {
            return;
        }
        if state.enabled == enabled {
            // A failed session has already stopped. An explicit OFF action
            // acknowledges that error without starting any new work.
            if !enabled && matches!(state.status, Status::Error(_)) {
                state.status = Status::Disabled;
            }
            return;
        }
        state.enabled = enabled;
        state.pending = None;
        // OFF followed immediately by ON must invalidate the old journal,
        // even if the bounded channel coalesces both notifications.
        state.generation = state.generation.wrapping_add(1);
        if !enabled {
            state.status = Status::Restoring;
        } else if state.status != Status::Restoring {
            state.status = Status::Checking;
        }
        drop(state);
        let _ = self.wake.try_send(());
    }

    pub(in crate::win) fn pending_notice(&self) -> Option<[u16; 4]> {
        lock(&self.state).pending
    }

    pub(in crate::win) fn acknowledge_notice(&self, version: [u16; 4]) {
        let mut state = lock(&self.state);
        state.notified.insert(version);
        if state.pending == Some(version) {
            state.pending = None;
        }
    }

    pub(in crate::win) fn status(&self) -> Status {
        if self.worker.as_ref().is_some_and(JoinHandle::is_finished) {
            return Status::Error(WORKER_FAILED.into());
        }
        lock(&self.state).status.clone()
    }

    pub(in crate::win) fn shutdown(&mut self) -> std::result::Result<(), String> {
        if let Some(worker) = self.worker.take() {
            {
                let mut state = lock(&self.state);
                state.closing = true;
                if state.enabled {
                    state.status = Status::Restoring;
                }
            }
            let _ = self.wake.try_send(());
            if worker.join().is_err() {
                lock(&self.state).status = Status::Error(WORKER_FAILED.into());
            }
        }
        match self.status() {
            Status::Error(message) => Err(message),
            _ => Ok(()),
        }
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

/// One user request can span any number of distinct process instances.
pub(super) struct Activation<'a> {
    state: &'a Mutex<State>,
    generation: u64,
    wake: &'a Receiver<()>,
}

impl Activation<'_> {
    pub(super) fn cancelled(&self) -> bool {
        let state = lock(self.state);
        state.closing || state.generation != self.generation
    }

    pub(super) fn report(&self, status: Status) {
        let mut state = lock(self.state);
        if !state.closing && state.generation == self.generation {
            if matches!(status, Status::Waiting | Status::Checking) {
                state.pending = None;
            }
            state.status = status;
        }
    }

    fn run<P: Client>(&self, discover: &mut impl FnMut() -> Result<Option<P>>) -> Result<()> {
        // Consume the startup signal. A concurrent control change also changes
        // the generation, so draining the channel cannot lose the request.
        let _ = self.wake.try_recv();
        while !self.cancelled() {
            let Some(process) = discover()? else {
                self.report(Status::Waiting);
                let _ = self.wake.recv_timeout(POLL);
                continue;
            };
            if self.cancelled() {
                break;
            }
            self.report(Status::Checking);
            let ImageCheck::Signed(version) = process.image_check() else {
                // Avoid repeating a failed check on each tick for the same instance.
                self.report(Status::Unsupported);
                while !self.cancelled() && process.running() {
                    let _ = self.wake.recv_timeout(POLL);
                }
                continue;
            };
            if !process.running() {
                continue;
            }
            {
                let mut state = lock(self.state);
                if state.closing || state.generation != self.generation {
                    break;
                }
                if !state.notified.contains(&version) {
                    state.pending = Some(version);
                }
            }
            process.watch(self)?;
        }
        Ok(())
    }
}

fn supervise<P: Client>(
    shared: &Mutex<State>,
    rx: Receiver<()>,
    mut discover: impl FnMut() -> Result<Option<P>>,
) {
    loop {
        let generation = {
            let mut state = lock(shared);
            if (state.closing || !state.enabled) && !matches!(state.status, Status::Error(_)) {
                state.status = Status::Disabled;
            }
            if state.closing {
                return;
            }
            state.enabled.then_some(state.generation)
        };
        let Some(generation) = generation else {
            if rx.recv().is_err() {
                return;
            }
            continue;
        };
        let activation = Activation {
            state: shared,
            generation,
            wake: &rx,
        };
        if let Err(e) = activation.run(&mut discover) {
            // Never retry a failed mutation/restore automatically. Preserve
            // the failure even if the user requested shutdown during cleanup.
            let mut state = lock(shared);
            state.enabled = false;
            state.pending = None;
            state.status = Status::Error(e.to_string());
        }
    }
}

/// A handle is discovered, verified, monitored and dropped on the worker.
/// Tests substitute process lifetimes without bypassing Win32 validation.
trait Client {
    fn running(&self) -> bool;
    fn image_check(&self) -> ImageCheck;
    fn watch(&self, request: &Activation<'_>) -> Result<()>;
}

impl Client for Process {
    fn running(&self) -> bool {
        self.is_running()
    }

    fn image_check(&self) -> ImageCheck {
        Process::image_check(self)
    }

    fn watch(&self, request: &Activation<'_>) -> Result<()> {
        let _dpi = window::ThreadDpi::physical_pixels()?;
        let mut hook = match events::Registration::attach(self.info.key.pid) {
            Ok(hook) => hook,
            Err(_) if !self.is_running() => return Ok(()),
            Err(e) => return Err(e),
        };
        let mut journal = Journal::new(self);
        let result = monitor(self, &mut journal, &hook, request);
        request.report(Status::Restoring);
        let cleanup = restore(&mut journal);
        let unhook = hook.detach();
        cleanup?;
        unhook?;
        // A normal client exit can race a scan. The next discovery must
        // verify the new process and install a fresh PID-specific hook.
        if self.is_running() {
            result?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
