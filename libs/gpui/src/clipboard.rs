use futures::channel::oneshot;
use gpui::{App, ClipboardItem};
use qol_plugin_daemon::notification::{self, Notification, NotificationLayout};
use qol_sync::Mutex;

const CARD: &str = "copied";

#[must_use = "call tell to say what was copied, or shown when the window itself shows it"]
pub struct Copied(());

struct Line {
    latest: u64,
    writing: bool,
    waiting: Option<oneshot::Sender<()>>,
}

static LINE: Mutex<Line> = Mutex::new(Line {
    latest: 0,
    writing: false,
    waiting: None,
});
static SLOW_WRITER: Mutex<()> = Mutex::new(());

pub struct Turn(u64);

pub fn take_turn() -> Turn {
    let mut line = LINE.lock();
    line.latest += 1;
    Turn(line.latest)
}

impl Turn {
    fn is_latest(&self) -> bool {
        LINE.lock().latest == self.0
    }

    fn start(&self) -> Option<Writing> {
        let mut line = LINE.lock();
        if line.latest != self.0 {
            return None;
        }
        line.writing = true;
        Some(Writing)
    }

    pub fn write_slowly<T>(self, put: impl FnOnce() -> T) -> Option<T> {
        let _only = SLOW_WRITER.lock();
        let _writing = self.start()?;
        let done = put();
        self.is_latest().then_some(done)
    }
}

struct Writing;

impl Drop for Writing {
    fn drop(&mut self) {
        let mut line = LINE.lock();
        line.writing = false;
        if let Some(waiting) = line.waiting.take() {
            let _ = waiting.send(());
        }
    }
}

fn wait_for_the_writer() -> Option<oneshot::Receiver<()>> {
    let mut line = LINE.lock();
    if !line.writing {
        return None;
    }
    let (ended, end) = oneshot::channel();
    line.waiting = Some(ended);
    Some(end)
}

pub fn copy(cx: &App, item: ClipboardItem) -> Copied {
    let turn = take_turn();
    let Some(end) = wait_for_the_writer() else {
        cx.write_to_clipboard(item);
        return Copied(());
    };
    cx.spawn(async move |cx| {
        if end.await.is_err() {
            return;
        }
        let _ = cx.update(|cx| {
            if turn.is_latest() {
                cx.write_to_clipboard(item);
            }
        });
    })
    .detach();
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
    use gpui::{ClipboardItem, TestAppContext};

    use super::{copy, take_turn};

    fn text(cx: &TestAppContext) -> Option<String> {
        cx.read_from_clipboard().and_then(|item| item.text())
    }

    #[gpui::test]
    fn a_copy_never_waits_and_the_latest_one_stays(cx: &mut TestAppContext) {
        cx.update(|cx| copy(cx, ClipboardItem::new_string("first".into())).shown());
        assert_eq!(text(cx).as_deref(), Some("first"));

        let files = take_turn();
        let told = files.write_slowly(|| {
            for later in ["second", "third"] {
                cx.update(|cx| copy(cx, ClipboardItem::new_string(later.into())).shown());
            }
            assert_eq!(text(cx).as_deref(), Some("first"));
            "files"
        });
        assert_eq!(told, None);
        cx.run_until_parked();
        assert_eq!(text(cx).as_deref(), Some("third"));

        let stale = take_turn();
        let fresh = take_turn();
        assert_eq!(fresh.write_slowly(|| "fresh"), Some("fresh"));
        assert_eq!(stale.write_slowly(|| "stale"), None);
    }
}
