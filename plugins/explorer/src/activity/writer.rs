use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use qol_sync::Mutex;

use super::entry::{Entry, Event, Window};
use super::store::{self, Bounds, FILE_NAME};
use super::trace;

const THREAD: &str = "qol-explorer-activity";
const GATHER: Duration = Duration::from_secs(1);
const FLUSH_WAIT: Duration = Duration::from_secs(2);

static SINK: Mutex<Option<Sender<Entry>>> = Mutex::new(None);

pub fn record(window: Window, event: Event) {
    trace::probe(window, &event);
    let sink = SINK.lock();
    let Some(sink) = sink.as_ref() else {
        return;
    };
    if sink.send(Entry::now(window, event)).is_err() {
        log::debug!("the activity writer has stopped, so an entry was dropped");
    }
}

#[must_use]
pub struct Recording {
    finished: Option<Receiver<()>>,
}

pub fn start() -> Recording {
    let Some(folder) = store::folder() else {
        log::warn!("the data folder is not known, so Explorer's activity is not saved");
        return Recording { finished: None };
    };
    let (sender, entries) = channel();
    let (done, finished) = channel();
    let spawned = thread::Builder::new().name(THREAD.into()).spawn(move || {
        Saver::new(folder, store::BOUNDS).run(&entries, GATHER);
        if done.send(()).is_err() {
            log::debug!("nobody waited for the activity writer to finish");
        }
    });
    match spawned {
        Ok(_) => {
            *SINK.lock() = Some(sender);
            Recording {
                finished: Some(finished),
            }
        }
        Err(error) => {
            log::warn!("could not start the thread that saves Explorer's activity: {error}");
            Recording { finished: None }
        }
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        SINK.lock().take();
        let Some(finished) = self.finished.take() else {
            return;
        };
        if finished.recv_timeout(FLUSH_WAIT).is_err() {
            log::warn!(
                "Explorer's last activity was not saved within {} s",
                FLUSH_WAIT.as_secs()
            );
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Saved {
    Written,
    Warned,
    Quiet,
}

pub(super) struct Saver {
    folder: PathBuf,
    bounds: Bounds,
    failing: bool,
}

impl Saver {
    pub(super) fn new(folder: PathBuf, bounds: Bounds) -> Self {
        Self {
            folder,
            bounds,
            failing: false,
        }
    }

    pub(super) fn run(&mut self, entries: &Receiver<Entry>, gather: Duration) {
        while let Ok(first) = entries.recv() {
            let mut batch = vec![first];
            let open = gather_into(entries, &mut batch, gather);
            self.save(&batch);
            if !open {
                return;
            }
        }
    }

    pub(super) fn save(&mut self, batch: &[Entry]) -> Saved {
        match store::append(&self.folder, batch, self.bounds) {
            Ok(()) => {
                self.failing = false;
                Saved::Written
            }
            Err(error) if self.failing => {
                log::debug!(
                    "still could not save activity to {}: {error}",
                    file_in(&self.folder).display()
                );
                Saved::Quiet
            }
            Err(error) => {
                self.failing = true;
                log::warn!(
                    "could not save {} activity entries to {}: {error}",
                    batch.len(),
                    file_in(&self.folder).display()
                );
                Saved::Warned
            }
        }
    }
}

fn gather_into(entries: &Receiver<Entry>, batch: &mut Vec<Entry>, window: Duration) -> bool {
    let until = Instant::now() + window;
    loop {
        match entries.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(entry) => batch.push(entry),
            Err(RecvTimeoutError::Timeout) => return true,
            Err(RecvTimeoutError::Disconnected) => return false,
        }
    }
}

fn file_in(folder: &Path) -> PathBuf {
    folder.join(FILE_NAME)
}
