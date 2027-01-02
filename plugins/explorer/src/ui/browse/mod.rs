mod counts;
mod info;
mod launch;
mod ops;
mod ops_activity;
mod ops_close;
mod ops_edit;
mod ops_job;
#[cfg(test)]
mod ops_tests;
mod ops_text;
mod pace;
mod path_field;
#[cfg(test)]
mod tests;
mod watch;

use std::collections::{HashMap, HashSet};
use std::mem;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SendError, Sender, TryRecvError};
use std::time::{Duration, Instant};

use futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use gpui::Keystroke;
use qol_gpui::text_edit::{apply_edit_key, Clipboard, EditKey, TextField, TextPress};
use qol_gpui::{PathEdit, PathKey};
use qol_watch::WatchError;

use super::keys::Step;
use super::resume::Resume;
use crate::activity::{self, Via, Window};
use crate::listing::{
    self, Entry, EntryKind, Listing, ListingEvent, ListingRead, ListingState, Pass, SortOrder,
};
use crate::nav::{merged, History, Jump, Picks, Spot};
use crate::props::Props;
use crate::relay::{Level, Message};
use counts::LiveCounts;
use ops::Work;
pub use ops::{Held, MoveRecord, MoveState, Stepping};
pub(crate) use ops_text::{
    copy_only_note, erase_lines, erase_word_typed, label_of, short_note, ERASE_WORD,
};
use pace::Pace;
use path_field::PathField;
use watch::FolderWatch;

const REFRESH_QUIET: Duration = Duration::from_millis(150);
const STALLED_AFTER: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opening {
    Nothing,
    Folder,
    File(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathStep {
    Stay { changed: bool },
    Arrived,
    Closed,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Drained {
    pub changed: bool,
    pub scroll: Option<f32>,
    pub anchor: Option<(usize, f32)>,
    pub cursor_shift: isize,
    pub wake_in: Option<Duration>,
}

#[cfg(test)]
impl Drained {
    fn nap(&self) -> Duration {
        const SHORTEST: Duration = Duration::from_millis(2);
        const LONGEST: Duration = Duration::from_millis(20);
        self.wake_in.map_or(SHORTEST, |wake| wake.min(LONGEST))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub count: String,
    pub failure: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Selection {
    picks: Picks,
    cursor: usize,
    chosen: Option<PathBuf>,
}

pub struct Browser {
    home: PathBuf,
    history: History,
    listing: Listing,
    read: Option<ListingRead>,
    rows: Vec<usize>,
    cursor: usize,
    cursor_off: bool,
    chosen: Option<PathBuf>,
    picks: Picks,
    jump: Jump,
    show_hidden: bool,
    order: SortOrder,
    filter: Option<TextField>,
    filtered_out: usize,
    arriving: Option<Spot>,
    resuming: Option<Resume>,
    progressed_at: Instant,
    landing: Option<PathBuf>,
    failure: Option<String>,
    path: Option<PathField>,
    incoming: Option<Listing>,
    counts: LiveCounts,
    shown: Range<usize>,
    followed: Range<usize>,
    changed_at: Option<Instant>,
    listed: Pace,
    pseudo: bool,
    watch: FolderWatch,
    wake: UnboundedSender<()>,
    wakes: Option<UnboundedReceiver<()>>,
    outbox: Sender<Message>,
    messages: Option<Receiver<Message>>,
    ops: ops::Ops,
    props: Option<Props>,
    via: Via,
    window: Window,
    first_listing: FirstListing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Listed {
    pub at: Instant,
    pub entries: usize,
    pub failed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FirstListing {
    Awaited,
    Ready(Listed),
    Taken,
}

impl Browser {
    pub fn new(start: PathBuf, home: PathBuf, show_hidden: bool) -> Self {
        let (start, landing, hidden_file) = folder_showing(start);
        let (wake, wakes) = mpsc::unbounded();
        let (outbox, messages) = std::sync::mpsc::channel();
        let mut browser = Self {
            home,
            history: History::new(start.clone()),
            listing: Listing::new(start.clone()),
            read: None,
            rows: Vec::new(),
            cursor: 0,
            cursor_off: false,
            chosen: None,
            picks: Picks::new(),
            jump: Jump::new(),
            show_hidden: show_hidden || hidden_file,
            order: SortOrder::default(),
            filter: None,
            filtered_out: 0,
            arriving: None,
            resuming: None,
            progressed_at: Instant::now(),
            landing: None,
            failure: None,
            path: None,
            incoming: None,
            counts: LiveCounts::default(),
            shown: 0..0,
            followed: 0..0,
            changed_at: None,
            listed: Pace::default(),
            pseudo: false,
            watch: FolderWatch::default(),
            wake,
            wakes: Some(wakes),
            outbox,
            messages: Some(messages),
            ops: ops::Ops::new(),
            props: None,
            via: Via::Start,
            window: Window::next(),
            first_listing: FirstListing::Awaited,
        };
        browser.arrive(Spot::at(start));
        browser.landing = landing;
        browser
    }

    pub fn window(&self) -> Window {
        self.window
    }

    pub fn take_first_listing(&mut self) -> Option<Listed> {
        let FirstListing::Ready(listed) = self.first_listing else {
            return None;
        };
        self.first_listing = FirstListing::Taken;
        Some(listed)
    }

    pub fn resume(&mut self, at: Resume) {
        if let Some(spot) = self.arriving.as_mut() {
            spot.entry = at.selected.clone();
        }
        self.resuming = Some(at);
    }

    fn resumed_anchor(&mut self) -> Option<(usize, f32)> {
        let at = self.resuming.take()?;
        let row = self.row_of(at.anchor.as_deref()?)?;
        Some((row, at.offset))
    }

    pub fn take_wakes(&mut self) -> Option<UnboundedReceiver<()>> {
        self.wakes.take()
    }

    pub fn waker(&self) -> impl Fn() + Send + Clone + 'static {
        waker(&self.wake)
    }

    pub fn take_messages(&mut self) -> Option<Receiver<Message>> {
        self.messages.take()
    }

    pub(crate) fn message_sender(&self) -> Sender<Message> {
        self.outbox.clone()
    }

    pub fn post(&mut self, message: Message) {
        let Err(SendError(message)) = self.outbox.send(message) else {
            return;
        };
        if message.level != Level::Info {
            self.failure = Some(message.line());
        }
    }

    pub fn unshown_sink(&self) -> impl Fn(Message) + Send + 'static {
        let sender = self.ops.sender();
        let wake = self.waker();
        move |message| {
            let _ = sender.send(Work::Unshown(message));
            wake();
        }
    }

    #[cfg(test)]
    pub fn posted(&self) -> Vec<Message> {
        self.messages
            .as_ref()
            .map(|messages| messages.try_iter().collect())
            .unwrap_or_default()
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn folder(&self) -> &Path {
        &self.history.current().folder
    }

    pub fn listing(&self) -> &Listing {
        &self.listing
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    pub fn entry(&self, row: usize) -> Option<&Entry> {
        self.rows
            .get(row)
            .map(|&index| &self.listing.entries()[index])
    }

    pub fn shown_files(&self) -> impl Iterator<Item = &Path> {
        self.rows
            .iter()
            .map(|&index| &self.listing.entries()[index])
            .filter(|entry| !entry.opens_as_folder)
            .map(|entry| entry.path.as_path())
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn shows_hidden(&self) -> bool {
        self.show_hidden
    }

    pub fn order(&self) -> SortOrder {
        self.order
    }

    pub fn filter_field(&self) -> Option<&TextField> {
        self.filter.as_ref()
    }

    pub fn press_filter(&mut self, press: &TextPress) {
        if let Some(field) = self.filter.as_mut() {
            field.press_text(press);
        }
    }

    pub fn filter_open(&self) -> bool {
        self.filter.is_some()
    }

    pub fn unmatched_filter(&self) -> Option<&str> {
        let typed = self.filter_text();
        let searched = *self.listing.state() == ListingState::Done && !typed.is_empty();
        (searched && self.rows.is_empty()).then_some(typed)
    }

    fn filter_text(&self) -> &str {
        self.filter.as_ref().map_or("", TextField::text)
    }

    pub fn drag_paths(&self, path: &Path) -> Vec<PathBuf> {
        self.carried(path, false)
    }

    pub fn carried(&self, path: &Path, additive: bool) -> Vec<PathBuf> {
        if self.picks.is_picked(path) {
            return self.picks.paths().map(Path::to_path_buf).collect();
        }
        self.picks
            .paths()
            .filter(|_| additive)
            .map(Path::to_path_buf)
            .chain(std::iter::once(path.to_path_buf()))
            .collect()
    }

    pub fn lift(&mut self, row: usize, additive: bool, scroll: f32) -> bool {
        let Some(path) = self.entry(row).map(|entry| entry.path.clone()) else {
            return false;
        };
        if !self.picks.is_picked(&path) {
            self.picks.set(self.carried(&path, additive));
        }
        self.place_cursor(row, scroll);
        true
    }

    pub fn selection(&self) -> Selection {
        Selection {
            picks: self.picks.clone(),
            cursor: self.cursor,
            chosen: self.chosen.clone(),
        }
    }

    pub fn restore(&mut self, selection: &Selection, scroll: f32) {
        self.picks = selection.picks.clone();
        self.place_cursor(selection.cursor, scroll);
        self.chosen = selection.chosen.clone();
    }

    pub fn pick_boxed(&mut self, base: &Selection, touched: &[usize], additive: bool) {
        let boxed: Vec<PathBuf> = touched
            .iter()
            .filter_map(|&row| self.entry(row).map(|entry| entry.path.clone()))
            .collect();
        let kept = base.picks.paths().map(Path::to_path_buf);
        self.picks.set(merged(kept, boxed, additive));
    }

    pub fn clear_selection(&mut self) {
        self.picks.clear();
        self.chosen = None;
        self.cursor_off = true;
    }

    pub fn show_cursor(&mut self) {
        self.cursor_off = false;
    }

    pub fn cursor_entry(&self) -> Option<&Entry> {
        if self.cursor_off {
            return None;
        }
        self.entry(self.cursor)
    }

    pub fn jump_run(&self, now: Instant) -> &str {
        self.jump.run(now)
    }

    pub fn path_edit(&self) -> Option<&PathEdit> {
        self.path.as_ref().map(PathField::edit)
    }

    pub fn path_open(&self) -> bool {
        self.path.is_some()
    }

    pub fn arriving(&self) -> bool {
        self.arriving.is_some()
    }

    pub fn stalled(&self, now: Instant) -> bool {
        self.arriving.is_some()
            && now.saturating_duration_since(self.progressed_at) >= STALLED_AFTER
    }

    #[cfg(test)]
    pub fn reading(&self) -> bool {
        self.read.is_some() || self.path.as_ref().is_some_and(PathField::reading)
    }

    #[cfg(test)]
    pub fn follows_counts(&self) -> bool {
        self.counts.following()
    }

    #[cfg(all(test, unix))]
    pub fn follows_links(&self) -> bool {
        self.watch.follows_links()
    }

    #[cfg(all(test, unix))]
    pub fn follows_link_to(&self, file: &Path) -> bool {
        self.watch.follows_link_to(file)
    }

    pub fn show_rows(&mut self, rows: Range<usize>) {
        self.shown = rows;
        if self.arriving.is_none()
            && !counts::still_covers(&self.followed, &self.shown, self.rows.len())
        {
            self.follow_counts();
        }
    }

    pub fn note(&self) -> Note {
        let count = if let Some(text) = self.ops_note() {
            text
        } else {
            let base = if !self.picks.is_empty() {
                self.picked_note()
            } else if *self.listing.state() == ListingState::Done {
                qol_gpui::plural(self.rows.len(), "item", "items")
            } else {
                String::new()
            };
            hidden_by_filter(base, self.filter_text(), self.filtered_out)
        };
        Note {
            count,
            failure: self.failure.clone(),
        }
    }

    fn picked_note(&self) -> String {
        let here = self.picks.count_in(self.folder());
        let elsewhere = self.picks.len() - here;
        let others = self.picks.folder_count() - usize::from(here > 0);
        let folders = if others == 1 {
            "another folder"
        } else {
            "other folders"
        };
        match (here, elsewhere) {
            (_, 0) => format!("{here} picked"),
            (0, _) => format!("{elsewhere} picked in {folders}"),
            _ => format!("{here} picked, {elsewhere} in {folders}"),
        }
    }

    pub fn fail(&mut self, title: String) {
        self.post(Message::error(title, ""));
    }

    pub fn drain(&mut self, now: Instant) -> Drained {
        let reading = self.read.is_some();
        let events = drain_events(&mut self.read);
        if reading && self.read.is_none() {
            self.listed.finish(now);
        }
        if !events.is_empty() {
            self.progressed_at = now;
        }
        let mut drained = Drained::default();
        if self.incoming.is_some() {
            let before = self.cursor as isize;
            drained.changed = self.apply_incoming(events);
            drained.cursor_shift = self.cursor as isize - before;
            if self.read.is_none() {
                self.incoming = None;
            }
        } else if !events.is_empty() {
            for event in events {
                self.listing.apply(event);
            }
            self.refresh_rows();
            drained.changed = true;
            if let Some((scroll, cursor_shift)) = self.settle_arrival() {
                drained.scroll = Some(scroll);
                drained.cursor_shift = cursor_shift;
                drained.anchor = self.resumed_anchor();
            }
        }
        drained.changed |= self.apply_recounts(now);
        drained.changed |= self.drain_ops();
        drained.changed |= self.refresh_props();
        let show_hidden = self.show_hidden;
        if let Some(field) = self.path.as_mut() {
            drained.changed |= field.drain(show_hidden);
        }
        let recount_in =
            self.counts
                .recount_when_due(now, &self.history.current().folder, waker(&self.wake));
        drained.wake_in = [self.refresh_when_due(now), recount_in]
            .into_iter()
            .flatten()
            .min();
        drained
    }

    pub fn go(&mut self, folder: PathBuf, scroll: f32) -> bool {
        if folder == self.folder() {
            return false;
        }
        let landing = crate::nav::path::child_toward(&folder, self.folder());
        self.remember(scroll);
        let spot = self.history.go(folder).clone();
        self.arrive(spot);
        self.landing = landing;
        true
    }

    pub fn up(&mut self, scroll: f32) -> bool {
        let Some(parent) = self.folder().parent().map(Path::to_path_buf) else {
            return false;
        };
        self.via = Via::Up;
        self.go(parent, scroll)
    }

    pub fn back(&mut self, scroll: f32) -> bool {
        self.remember(scroll);
        let Some(spot) = self.history.back().cloned() else {
            return false;
        };
        self.via = Via::Back;
        self.arrive(spot);
        true
    }

    pub fn forward(&mut self, scroll: f32) -> bool {
        self.remember(scroll);
        let Some(spot) = self.history.forward().cloned() else {
            return false;
        };
        self.via = Via::Forward;
        self.arrive(spot);
        true
    }

    pub fn entering(&mut self, via: Via) {
        self.via = via;
    }

    pub fn open(&mut self, scroll: f32) -> Opening {
        if self.loading() {
            return Opening::Nothing;
        }
        let Some(entry) = self.cursor_entry() else {
            return Opening::Nothing;
        };
        if !entry.opens_as_folder {
            let file = entry.path.clone();
            self.failure = None;
            return Opening::File(file);
        }
        let folder = entry.path.clone();
        self.go(folder, scroll);
        Opening::Folder
    }

    pub fn set_cursor(&mut self, row: usize) -> bool {
        self.cursor_off = false;
        if row >= self.rows.len() || row == self.cursor {
            return false;
        }
        self.cursor = row;
        true
    }

    pub fn place_cursor(&mut self, row: usize, scroll: f32) -> bool {
        let Some(entry) = self.entry(row).map(|entry| entry.path.clone()) else {
            return false;
        };
        self.jump.reset();
        if let Some(spot) = self.arriving.as_mut() {
            spot.cursor = row;
            spot.entry = Some(entry.clone());
            spot.scroll = scroll;
            self.landing = None;
        }
        self.cursor = row;
        self.cursor_off = false;
        self.chosen = Some(entry);
        true
    }

    pub fn move_cursor(&mut self, step: Step, page: usize, columns: usize) -> bool {
        self.jump.reset();
        let moved = self.set_cursor(self.stepped(step, page, columns));
        if moved {
            self.choose_cursor();
        }
        moved
    }

    fn choose_cursor(&mut self) {
        self.chosen = self.entry(self.cursor).map(|entry| entry.path.clone());
    }

    pub fn extend_range(&mut self, step: Step, page: usize, columns: usize) -> bool {
        if columns == 1 && matches!(step, Step::Left | Step::Right) {
            return false;
        }
        self.range_to(self.stepped(step, page, columns))
    }

    pub fn click_to(&mut self, row: usize, scroll: f32) -> bool {
        let had_picks = !self.picks.is_empty();
        self.picks.clear();
        self.place_cursor(row, scroll) || had_picks
    }

    pub fn range_to(&mut self, row: usize) -> bool {
        if self.loading() || row >= self.rows.len() {
            return false;
        }
        self.jump.reset();
        let rows = Self::shown_of(&self.rows, &self.listing);
        self.picks.extend_range(&rows, self.cursor, row);
        self.cursor = row;
        self.cursor_off = false;
        self.choose_cursor();
        true
    }

    pub fn end_range(&mut self) {
        self.picks.end_range();
    }

    pub fn toggle_pick(&mut self) -> bool {
        let Some(path) = self.entry(self.cursor).map(|entry| entry.path.clone()) else {
            return false;
        };
        self.picks.toggle(&path);
        true
    }

    pub fn click_pick(&mut self, row: usize) -> bool {
        if self.picks.is_empty() && self.cursor_is_chosen() {
            self.add_pick(self.cursor);
        }
        self.add_pick(row)
    }

    fn cursor_is_chosen(&self) -> bool {
        let cursor = self.entry(self.cursor).map(|entry| entry.path.as_path());
        cursor.is_some() && cursor == self.chosen.as_deref()
    }

    pub fn add_pick(&mut self, row: usize) -> bool {
        let Some(path) = self.entry(row).map(|entry| entry.path.clone()) else {
            return false;
        };
        self.picks.add(&path);
        true
    }

    pub fn pick_all(&mut self) -> bool {
        let rows = Self::shown_of(&self.rows, &self.listing);
        self.picks.all(&rows);
        true
    }

    pub fn dismiss(&mut self) -> bool {
        if self.moves_open() {
            return self.toggle_moves();
        }
        if self.props.take().is_some() {
            return true;
        }
        let changed = !self.picks.is_empty() || self.failure.is_some();
        let changed = self.dismiss_ops() || changed;
        self.picks.clear();
        self.failure = None;
        changed
    }

    pub fn toggle_hidden(&mut self) -> bool {
        let at = self.entry(self.cursor).map(|entry| entry.path.clone());
        self.picks.end_range();
        self.show_hidden = !self.show_hidden;
        self.refresh_rows();
        if !self.show_hidden && *self.listing.state() == ListingState::Done {
            self.forget_vanished_picks();
        }
        if let Some(row) = at.and_then(|path| self.row_of(&path)) {
            self.cursor = row;
        }
        if self.arriving.is_none() {
            self.follow_counts();
        }
        if let Some(field) = self.path.as_mut() {
            field.refresh_suggestions(self.show_hidden);
        }
        true
    }

    pub fn jump(&mut self, typed: char, now: Instant) -> bool {
        let rows = Self::shown_of(&self.rows, &self.listing);
        let found = self
            .jump
            .type_char(typed, now, &rows, self.cursor, |entry| {
                entry.display.as_str()
            });
        if let Some(row) = found {
            self.cursor = row;
            self.choose_cursor();
        }
        true
    }

    pub fn run_takes(&self, typed: char, now: Instant) -> bool {
        let rows = Self::shown_of(&self.rows, &self.listing);
        self.jump
            .continues(typed, now, &rows, |entry| entry.display.as_str())
    }

    fn shown_of<'a>(rows: &[usize], listing: &'a Listing) -> Vec<&'a Entry> {
        rows.iter()
            .map(|&index| &listing.entries()[index])
            .collect()
    }

    pub fn resort(&mut self, order: SortOrder) -> bool {
        if order == self.order {
            return false;
        }
        self.order = order;
        self.reshape(false);
        true
    }

    pub fn open_filter(&mut self) -> bool {
        if self.filter.is_some() || self.path.is_some() {
            return false;
        }
        self.filter = Some(TextField::new());
        self.jump.reset();
        true
    }

    pub fn close_filter(&mut self) -> bool {
        if self.filter.take().is_none() {
            return false;
        }
        self.reshape(false);
        true
    }

    pub fn filter_key(&mut self, keystroke: &Keystroke, clipboard: &dyn Clipboard) -> bool {
        let Some(field) = self.filter.as_mut() else {
            return false;
        };
        match apply_edit_key(field, keystroke, clipboard) {
            EditKey::Changed => {
                self.reshape(true);
                true
            }
            EditKey::Handled => true,
            EditKey::Ignored => false,
        }
    }

    fn reshape(&mut self, home_on_loss: bool) {
        let at = self.entry(self.cursor).map(|entry| entry.path.clone());
        self.picks.end_range();
        self.jump.reset();
        self.refresh_rows();
        if *self.listing.state() == ListingState::Done {
            self.forget_vanished_picks();
        }
        match at.and_then(|path| self.row_of(&path)) {
            Some(row) => self.cursor = row,
            None if home_on_loss => self.cursor = 0,
            None => {}
        }
        if self.arriving.is_none() {
            self.follow_counts();
        }
    }

    pub fn edit_path(&mut self) -> bool {
        if self.path.is_some() {
            return false;
        }
        self.close_filter();
        let mut field = PathField::open(self.folder(), &self.home, self.wake.clone());
        field.refresh(&self.home, self.show_hidden);
        self.path = Some(field);
        self.failure = None;
        true
    }

    pub fn close_path(&mut self) -> bool {
        if self.path.take().is_none() {
            return false;
        }
        self.failure = None;
        true
    }

    pub fn path_key(
        &mut self,
        keystroke: &Keystroke,
        clipboard: &dyn Clipboard,
        scroll: f32,
    ) -> PathStep {
        let Some(field) = self.path.as_mut() else {
            return PathStep::Closed;
        };
        match field.key(keystroke, clipboard) {
            PathKey::Changed => {
                self.failure = None;
                field.refresh(&self.home, self.show_hidden);
                PathStep::Stay { changed: true }
            }
            PathKey::Handled => PathStep::Stay { changed: true },
            PathKey::Ignored => PathStep::Stay { changed: false },
            PathKey::Cancel => {
                self.close_path();
                PathStep::Closed
            }
            PathKey::Submit => self.submit_path(scroll),
        }
    }

    pub fn pick_suggestion(&mut self, index: usize, scroll: f32) -> PathStep {
        let Some(field) = self.path.as_mut() else {
            return PathStep::Closed;
        };
        if !field.pick(index) {
            return PathStep::Stay { changed: false };
        }
        self.submit_path(scroll)
    }

    pub fn press_path(&mut self, press: &TextPress) {
        if let Some(field) = self.path.as_mut() {
            field.press_text(press);
        }
    }

    fn submit_path(&mut self, scroll: f32) -> PathStep {
        let Some(folder) = self.path.as_ref().map(|field| field.folder(&self.home)) else {
            return PathStep::Closed;
        };
        let target = match folder {
            Ok(target) => target,
            Err(error) => {
                self.failure = Some(error.reason.to_string());
                return PathStep::Stay { changed: true };
            }
        };
        self.path = None;
        self.via = Via::PathField;
        if self.go(target, scroll) {
            return PathStep::Arrived;
        }
        PathStep::Closed
    }

    fn remember(&mut self, scroll: f32) {
        if self.arriving.is_none() {
            let entry = self.entry(self.cursor).map(|entry| entry.path.clone());
            self.history.remember(self.cursor, entry, scroll);
        }
    }

    fn loading(&self) -> bool {
        *self.listing.state() == ListingState::Loading
    }

    fn arrive(&mut self, spot: Spot) {
        self.resuming = None;
        self.incoming = None;
        self.counts = LiveCounts::default();
        self.shown = spot.cursor..spot.cursor + 1;
        self.followed = 0..0;
        self.changed_at = None;
        self.listed = Pace::default();
        self.listed.start(Instant::now());
        self.pseudo = crate::places::is_pseudo_fs(&spot.folder);
        let watched = self.watch.arm(&spot.folder, waker(&self.wake));
        warn_unwatched(&spot.folder, watched);
        self.read = Some(listing::start(
            spot.folder.clone(),
            Pass::WithCounts,
            waker(&self.wake),
        ));
        self.listing = Listing::new(spot.folder.clone());
        self.rows.clear();
        self.cursor = 0;
        self.cursor_off = false;
        self.chosen = None;
        self.jump.reset();
        self.picks.end_range();
        self.failure = None;
        self.path = None;
        self.filter = None;
        self.filtered_out = 0;
        self.landing = None;
        self.ops.leave_folder();
        activity::entered(
            self.window,
            &spot.folder,
            mem::replace(&mut self.via, Via::Key),
        );
        self.arriving = Some(spot);
        self.progressed_at = Instant::now();
    }

    fn settle_arrival(&mut self) -> Option<(f32, isize)> {
        if self.loading() {
            return None;
        }
        let spot = self.arriving.take()?;
        let landing = self.landing.take();
        let failed = matches!(self.listing.state(), ListingState::Failed(_));
        if self.first_listing == FirstListing::Awaited {
            self.first_listing = FirstListing::Ready(Listed {
                at: Instant::now(),
                entries: self.listing.entries().len(),
                failed,
            });
        }
        if failed {
            return Some((0.0, 0));
        }
        self.follow_counts();
        self.follow_links();
        self.forget_vanished_picks();
        self.cursor = spot.cursor.min(self.rows.len().saturating_sub(1));
        if let Some(row) = landing.and_then(|child| self.row_of(&child)) {
            self.cursor = row;
            return Some((spot.scroll, 0));
        }
        let Some(row) = spot.entry.and_then(|entry| self.row_of(&entry)) else {
            return Some((spot.scroll, 0));
        };
        self.cursor = row;
        Some((spot.scroll, row as isize - spot.cursor as isize))
    }

    fn forget_vanished_picks(&mut self) {
        let folder = &self.history.current().folder;
        let shown: HashSet<&Path> = self
            .rows
            .iter()
            .map(|&index| self.listing.entries()[index].path.as_path())
            .collect();
        self.picks
            .retain(|path| path.parent() != Some(folder.as_path()) || shown.contains(path));
    }

    fn refresh_when_due(&mut self, now: Instant) -> Option<Duration> {
        if self.watch.changed() && self.changed_at.is_none() {
            self.changed_at = Some(now);
        }
        if self.loading() || self.incoming.is_some() {
            return None;
        }
        let polled = self
            .polls()
            .then(|| self.listed.started().map(|started| started + POLL))
            .flatten();
        let wanted = self
            .changed_at
            .map(|changed| changed + REFRESH_QUIET)
            .into_iter()
            .chain(polled)
            .min()?;
        let due = self.listed.next(wanted);
        if now < due {
            return Some(due - now);
        }
        self.changed_at = None;
        self.refresh(now);
        None
    }

    fn polls(&self) -> bool {
        *self.listing.state() == ListingState::Done
            && (self.pseudo || !self.watch.watches(self.folder()))
    }

    fn refresh(&mut self, now: Instant) {
        self.listed.start(now);
        let folder = self.folder().to_path_buf();
        self.read = Some(listing::start(
            folder.clone(),
            Pass::WithCounts,
            waker(&self.wake),
        ));
        let mut incoming = Listing::new(folder);
        incoming.carry_counts(&self.listing);
        self.incoming = Some(incoming);
    }

    fn apply_incoming(&mut self, events: Vec<ListingEvent>) -> bool {
        let done = self.incoming.as_mut().is_some_and(|incoming| {
            for event in events {
                incoming.apply(event);
            }
            *incoming.state() != ListingState::Loading
        });
        if !done {
            return false;
        }
        let Some(fresh) = self.incoming.take() else {
            return false;
        };
        let at = self
            .entry(self.cursor)
            .map(|entry| (entry.path.clone(), entry.id));
        let was_chosen = at
            .as_ref()
            .is_some_and(|(path, _)| self.chosen.as_ref() == Some(path));
        let before = mem::replace(&mut self.listing, fresh);
        self.refresh_rows();
        if let Some(row) = at.and_then(|(path, id)| self.row_following(&path, id, &before)) {
            self.cursor = row;
            if was_chosen {
                self.choose_cursor();
            }
        }
        let failed = matches!(self.listing.state(), ListingState::Failed(_));
        if !failed {
            self.follow_renamed_picks(&before);
            self.forget_vanished_picks();
        }
        self.follow_counts();
        let folder = self.folder().to_path_buf();
        let watched = self.watch.rearm(&folder, failed, waker(&self.wake));
        warn_unwatched(&folder, watched);
        self.follow_links();
        true
    }

    fn apply_recounts(&mut self, now: Instant) -> bool {
        let counts = self.counts.drain(now);
        if counts.is_empty() {
            return false;
        }
        if let Some(incoming) = self.incoming.as_mut() {
            incoming.apply(ListingEvent::Counts(counts.clone()));
        }
        self.listing.apply(ListingEvent::Counts(counts));
        true
    }

    fn follow_counts(&mut self) {
        self.followed = counts::follow_window(&self.shown, self.rows.len());
        if self.pseudo {
            self.counts = LiveCounts::default();
            return;
        }
        let folders = self.rows[self.followed.clone()]
            .iter()
            .map(|&index| &self.listing.entries()[index])
            .filter(|entry| entry.opens_as_folder)
            .map(|entry| entry.path.clone())
            .collect();
        self.counts
            .follow(folders, self.listing.started(), waker(&self.wake));
    }

    fn follow_links(&mut self) {
        let links = self
            .listing
            .entries()
            .iter()
            .filter(|entry| {
                !entry.opens_as_folder
                    && matches!(entry.kind, EntryKind::Link | EntryKind::BrokenLink)
            })
            .map(|entry| entry.path.clone());
        let folder = self.folder().to_path_buf();
        self.watch.follow_links(&folder, links, waker(&self.wake));
    }

    fn follow_renamed_picks(&mut self, before: &Listing) {
        if self.picks.is_empty() {
            return;
        }
        let listed: HashSet<&Path> = self
            .listing
            .entries()
            .iter()
            .map(|entry| entry.path.as_path())
            .collect();
        let mut gone: HashMap<(u64, u64), Vec<&Path>> = HashMap::new();
        for entry in before.entries() {
            if let Some(id) = entry.id.filter(|_| !listed.contains(entry.path.as_path())) {
                gone.entry(id).or_default().push(entry.path.as_path());
            }
        }
        gone.retain(|_, paths| paths.iter().any(|path| self.picks.is_picked(path)));
        if gone.is_empty() {
            return;
        }
        let known: HashSet<&Path> = before
            .entries()
            .iter()
            .map(|entry| entry.path.as_path())
            .collect();
        let mut appeared: HashMap<(u64, u64), Vec<PathBuf>> = HashMap::new();
        for entry in self.listing.entries() {
            if let Some(id) = entry.id.filter(|_| !known.contains(entry.path.as_path())) {
                appeared.entry(id).or_default().push(entry.path.clone());
            }
        }
        for (id, from) in gone {
            let to = appeared.remove(&id).unwrap_or_default();
            let picked: Vec<&Path> = from
                .into_iter()
                .filter(|path| self.picks.is_picked(path))
                .collect();
            for (from, to) in picked.into_iter().zip(to) {
                self.picks.rename(from, to);
            }
        }
    }

    fn refresh_rows(&mut self) {
        let visible = self.listing.visible_indices(self.show_hidden);
        let shown = visible.len();
        let narrowed: Vec<usize> = match self.filter.as_ref().map(TextField::text) {
            Some(text) if !text.is_empty() => {
                let entries = self.listing.entries();
                visible
                    .into_iter()
                    .filter(|&index| {
                        crate::nav::contains_ignoring_case(&entries[index].display, text)
                    })
                    .collect()
            }
            _ => visible,
        };
        self.filtered_out = shown - narrowed.len();
        self.rows = listing::arrange(
            self.listing.entries(),
            narrowed,
            self.order,
            super::columns::kind_label,
        );
        self.cursor = self.cursor.min(self.rows.len().saturating_sub(1));
    }

    pub fn row_of(&self, path: &Path) -> Option<usize> {
        self.rows
            .iter()
            .position(|&index| self.listing.entries()[index].path == path)
    }

    fn row_following(
        &self,
        path: &Path,
        id: Option<(u64, u64)>,
        before: &Listing,
    ) -> Option<usize> {
        self.row_of(path).or_else(|| {
            let id = id?;
            self.rows.iter().position(|&index| {
                let entry = &self.listing.entries()[index];
                entry.id == Some(id) && !before.entries().iter().any(|old| old.path == entry.path)
            })
        })
    }

    fn stepped(&self, step: Step, page: usize, columns: usize) -> usize {
        let last = self.rows.len().saturating_sub(1);
        let across = columns > 1;
        match step {
            Step::List(step) => step.across(columns, self.rows.len(), self.cursor, page),
            Step::Left if across => self.cursor.saturating_sub(1),
            Step::Right if across => (self.cursor + 1).min(last),
            Step::Left | Step::Right => self.cursor,
        }
    }
}

fn hidden_by_filter(base: String, text: &str, hidden: usize) -> String {
    if text.is_empty() {
        return base;
    }
    let hidden = format!("{hidden} hidden by filter");
    if base.is_empty() {
        hidden
    } else {
        format!("{base}, {hidden}")
    }
}

fn folder_showing(start: PathBuf) -> (PathBuf, Option<PathBuf>, bool) {
    let file = std::fs::metadata(&start)
        .ok()
        .filter(|metadata| !metadata.is_dir());
    match (start.parent(), start.file_name(), file) {
        (Some(parent), Some(name), Some(metadata)) => (
            parent.to_path_buf(),
            Some(start.clone()),
            crate::places::is_hidden(name, &metadata),
        ),
        _ => (start, None, false),
    }
}

fn warn_unwatched(folder: &Path, watched: Result<(), WatchError>) {
    if let Err(error) = watched {
        log::warn!(
            "{} cannot be watched, watching its nearest parent instead: {error}",
            folder.display()
        );
    }
}

fn waker(wake: &UnboundedSender<()>) -> impl Fn() + Send + Clone + 'static {
    let wake = wake.clone();
    move || {
        let _ = wake.unbounded_send(());
    }
}

fn drain_events(read: &mut Option<ListingRead>) -> Vec<ListingEvent> {
    let mut events = Vec::new();
    let Some(active) = read.as_ref() else {
        return events;
    };
    loop {
        match active.events().try_recv() {
            Ok(event) => events.push(event),
            Err(TryRecvError::Empty) => return events,
            Err(TryRecvError::Disconnected) => break,
        }
    }
    *read = None;
    events
}
