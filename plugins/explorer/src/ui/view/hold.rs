use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

use qol_clipboard_owner::Taking;
use qol_sync::Mutex;

use super::ExplorerView;
use crate::relay::Message;
use crate::ui::browse::{label_of, Held};
use crate::PLUGIN_ID;

const COPY_THREAD: &str = "qol-explorer-copy";

static LATEST: AtomicU64 = AtomicU64::new(0);
static WRITING: Mutex<()> = Mutex::new(());

pub(super) fn supersede() -> u64 {
    LATEST.fetch_add(1, Ordering::SeqCst) + 1
}

fn put(turn: u64, held: Held, paths: &[PathBuf]) -> Option<Message> {
    let _writing = WRITING.lock();
    if LATEST.load(Ordering::SeqCst) != turn {
        return None;
    }
    let what = label_of(paths);
    Some(
        match qol_clipboard_owner::put_files(PLUGIN_ID, paths, taking(held)) {
            Ok(()) => Message::info(format!("{} {what}", done(held)), ""),
            Err(error) => {
                log::warn!("[{PLUGIN_ID}] the clipboard refused {what}: {error:#}");
                Message::warn(
                    format!("Could not {} {what} for other apps", attempt(held)),
                    "Pasting inside Explorer still works.",
                )
            }
        },
    )
}

fn taking(held: Held) -> Taking {
    match held {
        Held::Copied => Taking::Copy,
        Held::Cut => Taking::Cut,
    }
}

fn done(held: Held) -> &'static str {
    match held {
        Held::Copied => "Copied",
        Held::Cut => "Cut",
    }
}

fn attempt(held: Held) -> &'static str {
    match held {
        Held::Copied => "copy",
        Held::Cut => "cut",
    }
}

impl ExplorerView {
    pub(super) fn hold(&mut self, held: Held) -> bool {
        if !self.browser.hold(held) {
            return false;
        }
        let paths = self.browser.operands();
        let turn = supersede();
        let outbox = self.browser.message_sender();
        let spawned = thread::Builder::new()
            .name(COPY_THREAD.into())
            .spawn(move || {
                if let Some(message) = put(turn, held, &paths) {
                    if let Err(unsent) = outbox.send(message) {
                        log::info!("[{PLUGIN_ID}] window gone before: {}", unsent.0.line());
                    }
                }
            });
        if let Err(error) = spawned {
            self.browser.post(Message::error(
                "Could not copy for other apps",
                error.to_string(),
            ));
        }
        true
    }
}
