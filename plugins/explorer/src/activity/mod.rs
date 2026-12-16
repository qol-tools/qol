mod entry;
mod render;
mod store;
#[cfg(test)]
mod tests;
mod trace;
mod writer;

pub use entry::{Act, Done, Entry, Event, Mode, Outcome, Phases, Via};
pub use render::{lines, newest, NOTHING_YET};
pub use store::{append, file, read, Bounds, Read, BOUNDS, FILE_NAME};
pub use writer::{record, start, Recording};

pub fn entered(folder: &std::path::Path, via: Via) {
    record(Event::entered(folder, via));
}

pub fn acted(act: Act, folder: &std::path::Path, done: Done) {
    record(Event::acted(act, folder, done));
}

pub fn opened(phases: Phases) {
    record(Event::Opened(phases));
}
