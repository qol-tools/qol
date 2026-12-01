pub mod bridge;
mod chord;
pub mod cli;
pub mod closed;
pub mod console;
mod error;
pub mod kitty;
pub mod marker;
mod model;
pub mod park;
pub mod parking;
mod platform;
mod service;
mod spawn;

pub use chord::{Chord, ChordCommand, ChordError, CtrlKey};
pub use error::{IdentityError, TerminalError};
pub use model::{
    BackendId, DeliveryMode, SessionBinding, SessionCapabilities, SessionFacts, SessionId,
    TerminalSnapshot,
};
pub use service::{
    screen_contains_ignoring_whitespace, ChordPassage, ChordPassageChange, IdentityTagger,
    ScreenReader, SessionCloser, SessionFocus, SessionInventory, TabTitler, TerminalBackend,
    TerminalSessionService, TextInput, WaitOutcome,
};
pub use spawn::{SessionSpawner, SpawnIdentity, SpawnKey, SpawnRequest, SpawnSurface};
