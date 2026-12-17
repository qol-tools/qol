use std::io::{self, BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;

use qol_sync::Mutex;

use crate::capture_path::{PathError, Pick, PickTrace, Picker, PickerWindow, SourceTypes};
use crate::picker_link::{decode_reply, encode, Command as Order, HOST_ARGUMENT};

use router::{Answer, Pending};

mod router;

#[cfg(test)]
mod tests;

const CANCEL_GRACE: Duration = Duration::from_secs(2);

type Lines = Box<dyn Iterator<Item = String> + Send>;

pub(super) type Look = (Option<String>, Option<String>);

pub(super) struct Helper {
    pub(super) lines: Lines,
    pub(super) input: Box<dyn Write + Send>,
    pub(super) stop: Box<dyn FnOnce() + Send>,
}

pub(super) trait Launch: Send + Sync + 'static {
    fn launch(&self) -> io::Result<Helper>;
}

pub(super) struct ProcessLaunch;

impl Launch for ProcessLaunch {
    fn launch(&self) -> io::Result<Helper> {
        let binary = std::env::current_exe()?;
        let mut command = Command::new(binary);
        command
            .arg(HOST_ARGUMENT)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let (mut child, tree) = qol_process::spawn_owned(command)?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            tree.terminate_and_wait(&mut child, CANCEL_GRACE)?;
            return Err(io::Error::other("the picker helper has no pipes"));
        };
        let lines = BufReader::new(stdout).lines().map_while(Result::ok);
        Ok(Helper {
            lines: Box::new(lines),
            input: Box::new(stdin),
            stop: Box::new(move || {
                if let Err(error) = tree.terminate_and_wait(&mut child, CANCEL_GRACE) {
                    log::warn!("the picker helper did not close cleanly: {error}");
                }
            }),
        })
    }
}

struct Live {
    generation: u64,
    input: Box<dyn Write + Send>,
    stop: Box<dyn FnOnce() + Send>,
}

impl Live {
    fn send(&mut self, line: &str) -> io::Result<()> {
        self.input.write_all(line.as_bytes())?;
        self.input.flush()
    }

    fn end(self) {
        let Live { input, stop, .. } = self;
        drop(input);
        stop();
    }
}

#[derive(Default)]
struct State {
    live: Option<Live>,
    pending: Pending,
    look: Option<Look>,
    generation: u64,
}

impl State {
    fn send(&mut self, line: &str) -> io::Result<()> {
        match self.live.as_mut() {
            Some(live) => live.send(line),
            None => Ok(()),
        }
    }
}

struct Inner<L> {
    launcher: L,
    state: Mutex<State>,
    next_id: AtomicU64,
}

pub(super) struct HelperPicker<L: Launch = ProcessLaunch> {
    inner: Arc<Inner<L>>,
}

impl<L: Launch> Inner<L> {
    fn ensure_live(self: &Arc<Self>, state: &mut State) -> Result<(u64, bool), PathError> {
        if let Some(live) = &state.live {
            return Ok((live.generation, false));
        }
        let helper = self
            .launcher
            .launch()
            .map_err(|error| PathError::Fault(format!("the picker did not start: {error}")))?;
        state.generation += 1;
        let generation = state.generation;
        let Helper { lines, input, stop } = helper;
        let mut live = Live {
            generation,
            input,
            stop,
        };
        if let Some((native, accent)) = state.look.clone() {
            if let Err(error) = live.send(&encode(&Order::Theme { native, accent })) {
                log::warn!("the picker helper was not told the theme: {error}");
            }
        }
        let reader = self.clone();
        let spawned = thread::Builder::new()
            .name("performance-picker-replies".into())
            .spawn(move || reader.read_replies(generation, lines));
        if let Err(error) = spawned {
            live.end();
            return Err(PathError::Fault(format!(
                "the picker helper cannot be listened to: {error}"
            )));
        }
        state.live = Some(live);
        Ok((generation, true))
    }

    fn read_replies(&self, generation: u64, lines: Lines) {
        for line in lines {
            match decode_reply(&line) {
                Ok(reply) => {
                    let id = reply.id();
                    let mut state = self.state.lock();
                    if state.live.as_ref().map(|live| live.generation) != Some(generation) {
                        break;
                    }
                    let delivered = state.pending.deliver(id, reply.into_answer());
                    if !delivered {
                        log::info!("the picker answered request {id} after it was settled");
                    }
                }
                Err(problem) => {
                    log::warn!("the picker helper said something unreadable: {problem}");
                    break;
                }
            }
        }
        self.lost(generation);
    }

    fn lost(&self, generation: u64) {
        let (live, cancelled) = {
            let mut state = self.state.lock();
            let cancelled = state.pending.lose(generation);
            let ours = state
                .live
                .as_ref()
                .is_some_and(|live| live.generation == generation);
            (if ours { state.live.take() } else { None }, cancelled)
        };
        if cancelled > 0 {
            log::warn!(
                "the picker helper stopped with {cancelled} request(s) open, so they are cancelled"
            );
        }
        if let Some(live) = live {
            live.end();
        }
    }
}

impl<L: Launch> HelperPicker<L> {
    pub(super) fn new(launcher: L) -> Self {
        Self {
            inner: Arc::new(Inner {
                launcher,
                state: Mutex::new(State::default()),
                next_id: AtomicU64::new(1),
            }),
        }
    }

    pub(super) fn warm(&self) {
        let mut state = self.inner.state.lock();
        if let Err(error) = self.inner.ensure_live(&mut state) {
            log::warn!("the share picker helper did not warm up: {error}");
        }
    }

    pub(super) fn follow_look(&self, look: Look) {
        let mut state = self.inner.state.lock();
        let (native, accent) = look.clone();
        state.look = Some(look);
        if let Err(error) = state.send(&encode(&Order::Theme { native, accent })) {
            log::warn!("the picker helper was not told the theme: {error}");
        }
    }

    pub(super) fn shutdown(&self) {
        let live = {
            let mut state = self.inner.state.lock();
            state.pending.lose_all();
            state.live.take()
        };
        if let Some(live) = live {
            live.end();
        }
    }
}

impl<L: Launch> Drop for HelperPicker<L> {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl<L: Launch> Picker for HelperPicker<L> {
    fn open(
        &self,
        types: SourceTypes,
        preselect: Option<&str>,
        trace: PickTrace,
    ) -> Result<Box<dyn PickerWindow>, PathError> {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let answered = {
            let mut state = self.inner.state.lock();
            let (generation, spawned) = self.inner.ensure_live(&mut state)?;
            if spawned {
                trace.mark("picker_spawned");
            }
            let answered = state.pending.register(id, generation);
            let line = encode(&Order::open(id, types, preselect, Some(trace)));
            if let Err(error) = state.send(&line) {
                state.pending.forget(id);
                state.pending.lose(generation);
                let dead = state.live.take();
                drop(state);
                if let Some(dead) = dead {
                    dead.end();
                }
                return Err(PathError::Fault(format!(
                    "the picker helper is not reachable: {error}"
                )));
            }
            answered
        };
        trace.mark("picker_sent");
        Ok(Box::new(HelperWindow {
            id,
            inner: self.inner.clone(),
            answered: Mutex::new(Some(answered)),
        }))
    }
}

struct HelperWindow<L> {
    id: u64,
    inner: Arc<Inner<L>>,
    answered: Mutex<Option<Receiver<Answer>>>,
}

impl<L: Launch> PickerWindow for HelperWindow<L> {
    fn wait(&self) -> Result<Pick, PathError> {
        let Some(answered) = self.answered.lock().take() else {
            return Ok(Pick::Cancelled);
        };
        answered.recv().unwrap_or(Ok(Pick::Cancelled))
    }

    fn cancel(&self) {
        let mut state = self.inner.state.lock();
        if !state.pending.cancel(self.id) {
            return;
        }
        if let Err(error) = state.send(&encode(&Order::Cancel { id: self.id })) {
            log::warn!("the picker helper was not told to cancel: {error}");
        }
    }
}

static SHARED: OnceLock<Arc<HelperPicker>> = OnceLock::new();

pub(super) fn shared() -> Arc<HelperPicker> {
    SHARED
        .get_or_init(|| Arc::new(HelperPicker::new(ProcessLaunch)))
        .clone()
}

pub(super) fn warm() {
    shared().warm();
}

pub(super) fn follow_look(look: Look) {
    shared().follow_look(look);
}

pub(super) fn shutdown() {
    shared().shutdown();
}
