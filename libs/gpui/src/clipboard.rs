use gpui::{App, ClipboardItem};
use qol_plugin_daemon::notification::{self, Notification, NotificationLayout};

const CARD: &str = "copied";

#[must_use = "call tell to say what was copied, or shown when the window itself shows it"]
pub struct Copied(());

pub fn copy(cx: &App, item: ClipboardItem) -> Copied {
    cx.write_to_clipboard(item);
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
