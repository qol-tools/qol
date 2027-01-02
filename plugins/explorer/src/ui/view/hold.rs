use std::path::PathBuf;
use std::thread;

use futures::channel::oneshot;
use gpui::{AsyncApp, Context, WeakEntity};
use qol_clipboard_owner::{Files, Taking};
use qol_gpui::clipboard;

use super::ExplorerView;
use crate::ops::Transfer;
use crate::relay::Message;
use crate::ui::browse::{label_of, Browser, Held};
use crate::PLUGIN_ID;

const COPY_THREAD: &str = "qol-explorer-copy";
const PASTE_THREAD: &str = "qol-explorer-paste";

type Offered = anyhow::Result<Option<(Held, Vec<PathBuf>)>>;

fn offered() -> Offered {
    Ok(qol_clipboard_owner::files()?.and_then(still_there))
}

fn still_there(files: Files) -> Option<(Held, Vec<PathBuf>)> {
    let Files { mut paths, taking } = files;
    if taking == Taking::Copy {
        return Some((Held::Copied, paths));
    }
    paths.retain(|path| path.symlink_metadata().is_ok());
    (!paths.is_empty()).then_some((Held::Cut, paths))
}

fn put(held: Held, paths: &[PathBuf]) -> Message {
    let what = label_of(paths);
    match qol_clipboard_owner::put_files(PLUGIN_ID, paths, taking(held)) {
        Ok(taken) => Message::info(format!("{} {what}", done(held)), elsewhere(held, taken)),
        Err(error) => {
            log::warn!("[{PLUGIN_ID}] the clipboard refused {what}: {error:#}");
            Message::warn(
                format!("Could not {} {what}", attempt(held)),
                "Another app may be using the clipboard. Try again.",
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
        match spawned {
            Ok(copying) => self.copying = Some(copying),
            Err(error) => self.browser.post(Message::error(
                "Could not copy for other apps",
                error.to_string(),
            )),
        }
        true
    }

    pub(super) fn paste(
        &mut self,
        into: fn(&mut Browser) -> Option<Transfer>,
        cx: &mut Context<Self>,
    ) -> bool {
        let copying = self.copying.take();
        let folder = self.browser.folder().to_path_buf();
        let (found, finding) = oneshot::channel();
        let spawned = thread::Builder::new()
            .name(PASTE_THREAD.into())
            .spawn(move || {
                if copying.is_some_and(|copying| copying.join().is_err()) {
                    log::warn!("[{PLUGIN_ID}] the last copy did not finish");
                }
                let _ = found.send(offered());
            });
        if let Err(error) = spawned {
            self.browser
                .post(Message::error("Could not paste", error.to_string()));
            return true;
        }
        cx.spawn(async move |view: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Ok(offered) = finding.await else {
                return;
            };
            let _ = view.update(cx, |view, cx| {
                match offered {
                    Ok(files) => view.browser.take_up(files),
                    Err(error) => log::warn!(
                        "[{PLUGIN_ID}] pasting what this window copied, the clipboard cannot be read: {error:#}"
                    ),
                }
                let transfer = if view.browser.folder() == folder {
                    into(&mut view.browser)
                } else {
                    view.browser.paste_into(folder)
                };
                if let Some(transfer) = transfer {
                    view.browser.begin(transfer);
                }
                cx.notify();
            });
        })
        .detach();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{elsewhere, still_there, Files, Held, Taking};

    #[test]
    fn a_cut_forgets_files_that_were_already_moved() {
        let temp = tempfile::tempdir().unwrap();
        let here = temp.path().join("here.txt");
        let moved = temp.path().join("moved.txt");
        std::fs::write(&here, "a").unwrap();
        let read = |paths: &[&std::path::PathBuf], taking| {
            still_there(Files {
                paths: paths.iter().map(|path| (*path).clone()).collect(),
                taking,
            })
        };
        assert_eq!(
            read(&[&here, &moved], Taking::Cut),
            Some((Held::Cut, vec![here.clone()]))
        );
        assert_eq!(read(&[&moved], Taking::Cut), None);
        assert_eq!(
            read(&[&moved], Taking::Copy),
            Some((Held::Copied, vec![moved]))
        );
    }

    #[test]
    fn a_cut_says_when_other_apps_only_get_a_copy() {
        assert!(elsewhere(Held::Cut, Taking::Copy).contains("copy"));
        assert_eq!(elsewhere(Held::Cut, Taking::Cut), "");
        assert_eq!(elsewhere(Held::Copied, Taking::Copy), "");
    }
}
