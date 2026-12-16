use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use super::entry::{Event, Window};

pub(super) fn probe(window: Window, event: &Event) {
    match event {
        Event::Entered { folder, via } => qol_runtime::probe!(
            "EXPLORER_NAV",
            "window={} via={} {}",
            window.number(),
            via.key(),
            place(Path::new(folder))
        ),
        Event::Acted {
            act,
            mode,
            of,
            outcome,
            items,
            failed,
            folder,
        } => qol_runtime::probe!(
            "EXPLORER_ACT",
            "window={} act={} mode={} of={} outcome={} items={items} failed={failed} {}",
            window.number(),
            act.key(),
            mode.map_or("none", |mode| mode.key()),
            of.map_or("none", |of| of.key()),
            outcome.key(),
            place(Path::new(folder))
        ),
        Event::Opened(phases) => {
            qol_runtime::probe!(
                "EXPLORER_OPEN",
                "phase=saved window={} shown_ms={} kept_ready={}",
                window.number(),
                phases.shown_ms,
                phases.kept_ready
            )
        }
    }
}

pub(super) fn place(folder: &Path) -> String {
    format!(
        "folder={} depth={}",
        folder_token(folder),
        folder.components().count()
    )
}

fn folder_token(folder: &Path) -> String {
    let mut hasher = DefaultHasher::new();
    folder.hash(&mut hasher);
    format!("{:08x}", hasher.finish() as u32)
}
