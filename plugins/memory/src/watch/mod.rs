use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

use qol_sync::Mutex;
use qol_watch::{Watch, WatchError, WatchRoot};

use crate::ingest::{self, IngestRoots};
use crate::warm::WarmState;

const SETTLE_WINDOW: Duration = Duration::from_millis(250);

pub struct WatchHandle {
    _watch: Watch,
}

pub fn spawn(roots: IngestRoots, state: Arc<Mutex<WarmState>>) -> Result<WatchHandle, WatchError> {
    let watch_roots: Vec<WatchRoot> = roots
        .roots
        .iter()
        .map(|root| WatchRoot::deep(root.path.clone()))
        .collect();
    let (watch, batches) = qol_watch::settled(&watch_roots, SETTLE_WINDOW)?;
    std::thread::Builder::new()
        .name("qol-memory-watch".to_owned())
        .spawn(move || drain(batches, roots, state))
        .map_err(|error| WatchError::NoWatchableRoot(error.to_string()))?;
    Ok(WatchHandle { _watch: watch })
}

pub fn flush_ingest_state(state: &Mutex<WarmState>) {
    if let Err(error) = state.lock().flush_ingest_state() {
        log::warn!("ingest state save failed: {error:#}");
        qol_runtime::probe!("QOL_MEMORY_WATCH", "event=state_save_failed error={error}");
    }
}

fn drain(batches: Receiver<Vec<PathBuf>>, roots: IngestRoots, state: Arc<Mutex<WarmState>>) {
    loop {
        let batch = match batches.recv_timeout(ingest::state::SAVE_INTERVAL) {
            Ok(batch) => batch,
            Err(RecvTimeoutError::Timeout) => {
                flush_ingest_state(&state);
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => {
                flush_ingest_state(&state);
                return;
            }
        };
        let paths: Vec<PathBuf> = batch
            .into_iter()
            .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("jsonl"))
            .filter(|path| !ingest::is_ignored(&roots, path))
            .collect();
        if paths.is_empty() {
            continue;
        }
        let (store, compactions, notes_runs_kept) = {
            let mut warm = state.lock();
            let store = warm.store().clone();
            let compactions = match warm.ingest(&roots, &paths) {
                Ok(report) => report.compactions,
                Err(error) => {
                    log::warn!("transcript ingest failed: {error:#}");
                    qol_runtime::probe!("QOL_MEMORY_WATCH", "event=ingest_failed error={error}");
                    0
                }
            };
            (store, compactions, warm.notes_runs_kept())
        };
        if compactions == 0 {
            continue;
        }
        match crate::distill::run(&store, notes_runs_kept) {
            Ok(report) if !report.unchanged => {
                let mut warm = state.lock();
                warm.invalidate_notes_index();
            }
            Ok(_) => {}
            Err(error) if crate::distill::is_busy(&error) => {}
            Err(error) => {
                log::warn!("watch distill failed: {error:#}");
                qol_runtime::probe!("QOL_MEMORY_WATCH", "event=distill_failed error={error}");
            }
        }
    }
}
