mod entry;
mod render;
mod store;
#[cfg(test)]
mod tests;
mod trace;
mod writer;

pub use entry::{Act, Done, Entry, Event, Mode, Outcome, Phases, Via, Window};
pub use render::{lines, newest, NOTHING_YET};
pub use store::{append, file, read, Bounds, Read, BOUNDS, FILE_NAME};
pub use writer::{record, start, Recording};

pub fn entered(window: Window, folder: &std::path::Path, via: Via) {
    record(window, Event::entered(folder, via));
}

pub fn acted(window: Window, act: Act, folder: &std::path::Path, done: Done) {
    record(window, Event::acted(act, folder, done));
}

pub fn opened(window: Window, phases: Phases) {
    record(window, Event::Opened(phases));
}
