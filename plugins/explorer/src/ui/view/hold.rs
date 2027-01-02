use std::path::PathBuf;
use std::thread;

use qol_clipboard_owner::Taking;
use qol_gpui::clipboard;

use super::ExplorerView;
use crate::relay::Message;
use crate::ui::browse::{label_of, Held};
use crate::PLUGIN_ID;

const COPY_THREAD: &str = "qol-explorer-copy";

fn put(held: Held, paths: &[PathBuf]) -> Message {
    let what = label_of(paths);
    match qol_clipboard_owner::put_files(PLUGIN_ID, paths, taking(held)) {
        Ok(taken) => Message::info(format!("{} {what}", done(held)), elsewhere(held, taken)),
        Err(error) => {
            log::warn!("[{PLUGIN_ID}] the clipboard refused {what}: {error:#}");
            Message::warn(
                format!("Could not {} {what} for other apps", attempt(held)),
                "Pasting inside Explorer still works.",
            )
        }
    }
}

fn elsewhere(held: Held, taken: Taking) -> &'static str {
    match (held, taken) {
        (Held::Cut, Taking::Copy) => "Paste in Explorer to move. Other apps get a copy.",
        (Held::Cut, Taking::Cut) | (Held::Copied, Taking::Copy | Taking::Cut) => "",
    }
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
        let turn = clipboard::take_turn();
        let outbox = self.browser.message_sender();
        let spawned = thread::Builder::new()
            .name(COPY_THREAD.into())
            .spawn(move || {
                if let Some(message) = turn.write_slowly(|| put(held, &paths)) {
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

#[cfg(test)]
mod tests {
    use super::{elsewhere, Held, Taking};

    #[test]
    fn a_cut_says_when_other_apps_only_get_a_copy() {
        assert!(elsewhere(Held::Cut, Taking::Copy).contains("copy"));
        assert_eq!(elsewhere(Held::Cut, Taking::Cut), "");
        assert_eq!(elsewhere(Held::Copied, Taking::Copy), "");
    }
}
