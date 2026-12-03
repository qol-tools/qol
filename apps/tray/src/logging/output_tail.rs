use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use qol_sync::{Condvar, Mutex};

const KEPT_LINES: usize = 200;
const KEPT_LINE_BYTES: usize = 2048;

#[derive(Default)]
pub(crate) struct OutputTail {
    state: Mutex<State>,
    drained: Condvar,
}

#[derive(Default)]
struct State {
    lines: VecDeque<String>,
    feeds: usize,
}

pub(crate) struct Feed(Arc<OutputTail>);

impl OutputTail {
    pub(crate) fn feed(self: &Arc<Self>) -> Feed {
        self.state.lock().feeds += 1;
        Feed(self.clone())
    }

    pub(crate) fn lines_once_drained(&self, wait: Duration) -> Vec<String> {
        let state = self.state.lock();
        let (state, _) = self
            .drained
            .wait_timeout_while(state, wait, |state| state.feeds > 0);
        state.lines.iter().cloned().collect()
    }
}

impl Feed {
    pub(crate) fn remember(&self, line: &str) {
        let line = clip(line).to_owned();
        let mut state = self.0.state.lock();
        if state.lines.len() >= KEPT_LINES {
            state.lines.pop_front();
        }
        state.lines.push_back(line);
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        let mut state = self.0.state.lock();
        state.feeds = state.feeds.saturating_sub(1);
        drop(state);
        self.0.drained.notify_all();
    }
}

fn clip(line: &str) -> &str {
    if line.len() <= KEPT_LINE_BYTES {
        return line;
    }
    let mut end = KEPT_LINE_BYTES;
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    &line[..end]
}

type Tails = Mutex<HashMap<String, Arc<OutputTail>>>;

fn tails() -> &'static Tails {
    static TAILS: OnceLock<Tails> = OnceLock::new();
    TAILS.get_or_init(Default::default)
}

pub(crate) fn open(plugin_id: &str) -> Arc<OutputTail> {
    let tail = Arc::new(OutputTail::default());
    tails().lock().insert(plugin_id.to_owned(), tail.clone());
    tail
}

pub(crate) fn take(plugin_id: &str) -> Option<Arc<OutputTail>> {
    tails().lock().remove(plugin_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tail_keeps_only_the_newest_lines() {
        let tail = Arc::new(OutputTail::default());
        let feed = tail.feed();
        for index in 0..KEPT_LINES + 5 {
            feed.remember(&format!("line {index}"));
        }
        drop(feed);
        let lines = tail.lines_once_drained(Duration::ZERO);
        assert_eq!(lines.len(), KEPT_LINES);
        assert_eq!(lines[0], "line 5");
    }

    #[test]
    fn a_long_line_is_clipped_on_a_char_boundary() {
        let line = "é".repeat(KEPT_LINE_BYTES);
        let clipped = clip(&line);
        assert!(clipped.len() <= KEPT_LINE_BYTES);
        assert!(clipped.len() > KEPT_LINE_BYTES - 2);
        assert_eq!(clip("short"), "short");
    }

    #[test]
    fn the_lines_wait_for_every_feed_to_close() {
        let tail = Arc::new(OutputTail::default());
        let feed = tail.feed();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            feed.remember("last words");
        });
        let lines = tail.lines_once_drained(Duration::from_secs(10));
        writer.join().unwrap();
        assert_eq!(lines, vec!["last words".to_string()]);
    }

    #[test]
    fn an_open_feed_only_delays_the_lines_until_the_wait_ends() {
        let tail = Arc::new(OutputTail::default());
        let feed = tail.feed();
        feed.remember("still running");
        let lines = tail.lines_once_drained(Duration::from_millis(10));
        assert_eq!(lines, vec!["still running".to_string()]);
    }

    #[test]
    fn a_new_tail_replaces_the_old_one_for_a_plugin() {
        let first = open("tail-test-plugin");
        let second = open("tail-test-plugin");
        assert!(!Arc::ptr_eq(&first, &second));
        assert!(Arc::ptr_eq(&take("tail-test-plugin").unwrap(), &second));
        assert!(take("tail-test-plugin").is_none());
    }
}
