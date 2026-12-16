use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use super::entry::Event;

pub(super) fn probe(event: &Event) {
    match event {
        Event::Entered { folder, via } => qol_runtime::probe!(
            "EXPLORER_NAV",
            "via={} {}",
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
            "act={} mode={} of={} outcome={} items={items} failed={failed} {}",
            act.key(),
            mode.map_or("none", |mode| mode.key()),
            of.map_or("none", |of| of.key()),
            outcome.key(),
            place(Path::new(folder))
        ),
        Event::Opened(phases) => {
            qol_runtime::probe!("EXPLORER_OPEN", "phase=saved shown_ms={}", phases.shown_ms)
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
