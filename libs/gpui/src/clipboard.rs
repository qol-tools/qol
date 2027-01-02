use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{App, ClipboardItem};
use qol_plugin_daemon::notification::{self, Notification, NotificationLayout};
use qol_sync::Mutex;

const CARD: &str = "copied";

#[must_use = "call tell to say what was copied, or shown when the window itself shows it"]
pub struct Copied(());

static LATEST: AtomicU64 = AtomicU64::new(0);
static WRITING: Mutex<()> = Mutex::new(());

pub struct Turn(u64);

pub fn take_turn() -> Turn {
    Turn(LATEST.fetch_add(1, Ordering::SeqCst) + 1)
}

impl Turn {
    pub fn write<T>(self, put: impl FnOnce() -> T) -> Option<T> {
        let _writing = WRITING.lock();
        (LATEST.load(Ordering::SeqCst) == self.0).then(put)
    }
}

pub fn copy(cx: &App, item: ClipboardItem) -> Copied {
    let _ = take_turn().write(|| cx.write_to_clipboard(item));
    Copied(())
}

impl Copied {
    pub fn tell(self, cx: &App, title: &'static str) {
        cx.background_executor()
            .spawn(async move {
                notification::send(&Notification {
                    layout: Some(NotificationLayout::banner(None)),
                    ..Notification::new(title, "").key(CARD)
                });
            })
            .detach();
    }

    pub fn shown(self) {}
}

#[cfg(test)]
mod tests {
    use super::take_turn;

    #[test]
    fn a_write_that_waited_never_covers_a_later_copy() {
        let files = take_turn();
        let path = take_turn();
        assert_eq!(path.write(|| "path"), Some("path"));
        assert_eq!(files.write(|| "files"), None);
    }
}
