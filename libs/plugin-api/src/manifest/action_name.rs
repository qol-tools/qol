use super::{ActionCatalog, ActionDeclaration};
use serde::{Deserialize, Serialize};

pub(super) const SWITCHES: [(Verb, Verb, Verb); 2] = [
    (Verb::Toggle, Verb::TurnOn, Verb::TurnOff),
    (Verb::ToggleMute, Verb::Mute, Verb::Unmute),
];

pub(super) const STEPS: [Verb; 6] = [
    Verb::Brighten,
    Verb::Cool,
    Verb::Dim,
    Verb::TurnDown,
    Verb::TurnUp,
    Verb::Warm,
];

pub(super) const GLIDES: [Verb; 4] = [
    Verb::GlideDown,
    Verb::GlideLeft,
    Verb::GlideRight,
    Verb::GlideUp,
];

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Seen {
    OnScreen,
    Hidden,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct DeclaredResult {
    pub seen: Seen,
    pub why: String,
}

impl DeclaredResult {
    pub(super) fn fault(&self, verb: Option<Verb>) -> Option<&'static str> {
        if self.why.trim().is_empty() {
            return Some("has a result without a why");
        }
        (verb.map(Verb::seen) == Some(self.seen))
            .then_some("has a result that its verb already gives")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionResult {
    pub seen: Seen,
    pub name: String,
    pub done: String,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Verb {
    Add,
    Apply,
    Arrange,
    Brighten,
    Capture,
    Center,
    Clear,
    Connect,
    Cool,
    Copy,
    Dim,
    Disconnect,
    Fix,
    Focus,
    Forget,
    GlideDown,
    GlideLeft,
    GlideRight,
    GlideUp,
    Grow,
    JumpTo,
    List,
    Lock,
    Maximize,
    Minimize,
    MoveToLeftDisplay,
    MoveToRightDisplay,
    Mute,
    Open,
    Pair,
    Pin,
    Press,
    Preview,
    Reclaim,
    Reconnect,
    Record,
    Release,
    Reload,
    Remove,
    Rename,
    Reopen,
    Restore,
    Resume,
    Run,
    Set,
    Show,
    SnapBottom,
    SnapLeft,
    SnapRight,
    Snapshot,
    Start,
    StartOrStop,
    Stop,
    Supersede,
    Switch,
    SwitchTo,
    Take,
    Toggle,
    ToggleMute,
    Trust,
    TurnDown,
    TurnOff,
    TurnOn,
    TurnUp,
    Unmute,
    Untrust,
    Use,
    View,
    Warm,
}

impl Verb {
    pub fn name(self, thing: &str) -> String {
        match self {
            Self::Add => format!("Add {thing}"),
            Self::Apply => format!("Apply {thing}"),
            Self::Arrange => format!("Arrange {thing}"),
            Self::Brighten => format!("Brighten {thing}"),
            Self::Capture => format!("Capture {thing}"),
            Self::Center => format!("Center {thing}"),
            Self::Clear => format!("Clear {thing}"),
            Self::Connect => format!("Connect {thing}"),
            Self::Cool => format!("Cool {thing}"),
            Self::Copy => format!("Copy {thing}"),
            Self::Dim => format!("Dim {thing}"),
            Self::Disconnect => format!("Disconnect {thing}"),
            Self::Fix => format!("Fix {thing}"),
            Self::Focus => format!("Focus {thing}"),
            Self::Forget => format!("Forget {thing}"),
            Self::GlideDown => format!("Glide {thing} down"),
            Self::GlideLeft => format!("Glide {thing} left"),
            Self::GlideRight => format!("Glide {thing} right"),
            Self::GlideUp => format!("Glide {thing} up"),
            Self::Grow => format!("Grow {thing}"),
            Self::JumpTo => format!("Jump to {thing}"),
            Self::List => format!("List {thing}"),
            Self::Lock => format!("Lock {thing}"),
            Self::Maximize => format!("Maximize {thing}"),
            Self::Minimize => format!("Minimize {thing}"),
            Self::MoveToLeftDisplay => format!("Move {thing} to left display"),
            Self::MoveToRightDisplay => format!("Move {thing} to right display"),
            Self::Mute => format!("Mute {thing}"),
            Self::Open => format!("Open {thing}"),
            Self::Pair => format!("Pair {thing}"),
            Self::Pin => format!("Pin {thing}"),
            Self::Press => format!("Press {thing}"),
            Self::Preview => format!("Preview {thing}"),
            Self::Reclaim => format!("Reclaim {thing}"),
            Self::Reconnect => format!("Reconnect {thing}"),
            Self::Record => format!("Record {thing}"),
            Self::Release => format!("Release {thing}"),
            Self::Reload => format!("Reload {thing}"),
            Self::Remove => format!("Remove {thing}"),
            Self::Rename => format!("Rename {thing}"),
            Self::Reopen => format!("Reopen {thing}"),
            Self::Restore => format!("Restore {thing}"),
            Self::Resume => format!("Resume {thing}"),
            Self::Run => format!("Run {thing}"),
            Self::Set => format!("Set {thing}"),
            Self::Show => format!("Show {thing}"),
            Self::SnapBottom => format!("Snap {thing} to bottom"),
            Self::SnapLeft => format!("Snap {thing} left"),
            Self::SnapRight => format!("Snap {thing} right"),
            Self::Snapshot => format!("Snapshot {thing}"),
            Self::Start => format!("Start {thing}"),
            Self::StartOrStop => format!("Start or stop {thing}"),
            Self::Stop => format!("Stop {thing}"),
            Self::Supersede => format!("Supersede {thing}"),
            Self::Switch => format!("Switch {thing}"),
            Self::SwitchTo => format!("Switch to {thing}"),
            Self::Take => format!("Take {thing}"),
            Self::Toggle => format!("Toggle {thing}"),
            Self::ToggleMute => format!("Toggle {thing} mute"),
            Self::Trust => format!("Trust {thing}"),
            Self::TurnDown => format!("Turn {thing} down"),
            Self::TurnOff => format!("Turn {thing} off"),
            Self::TurnOn => format!("Turn {thing} on"),
            Self::TurnUp => format!("Turn {thing} up"),
            Self::Unmute => format!("Unmute {thing}"),
            Self::Untrust => format!("Untrust {thing}"),
            Self::Use => format!("Use {thing}"),
            Self::View => format!("View {thing}"),
            Self::Warm => format!("Warm {thing}"),
        }
    }

    pub fn seen(self) -> Seen {
        match self {
            Self::Arrange
            | Self::Center
            | Self::Focus
            | Self::GlideDown
            | Self::GlideLeft
            | Self::GlideRight
            | Self::GlideUp
            | Self::Grow
            | Self::JumpTo
            | Self::List
            | Self::Lock
            | Self::Maximize
            | Self::Minimize
            | Self::MoveToLeftDisplay
            | Self::MoveToRightDisplay
            | Self::Open
            | Self::Preview
            | Self::Reopen
            | Self::Restore
            | Self::Show
            | Self::SnapBottom
            | Self::SnapLeft
            | Self::SnapRight
            | Self::SwitchTo
            | Self::View => Seen::OnScreen,
            Self::Add
            | Self::Apply
            | Self::Brighten
            | Self::Capture
            | Self::Clear
            | Self::Connect
            | Self::Cool
            | Self::Copy
            | Self::Dim
            | Self::Disconnect
            | Self::Fix
            | Self::Forget
            | Self::Mute
            | Self::Pair
            | Self::Pin
            | Self::Press
            | Self::Reclaim
            | Self::Reconnect
            | Self::Record
            | Self::Release
            | Self::Reload
            | Self::Remove
            | Self::Rename
            | Self::Resume
            | Self::Run
            | Self::Set
            | Self::Snapshot
            | Self::Start
            | Self::StartOrStop
            | Self::Stop
            | Self::Supersede
            | Self::Switch
            | Self::Take
            | Self::Toggle
            | Self::ToggleMute
            | Self::Trust
            | Self::TurnDown
            | Self::TurnOff
            | Self::TurnOn
            | Self::TurnUp
            | Self::Unmute
            | Self::Untrust
            | Self::Use
            | Self::Warm => Seen::Hidden,
        }
    }

    fn done(self, thing: &str) -> String {
        match self {
            Self::Add => format!("Added {thing}"),
            Self::Apply => format!("Applied {thing}"),
            Self::Arrange => format!("Arranged {thing}"),
            Self::Brighten => format!("{} brighter", capitalized(thing)),
            Self::Capture => format!("Captured {thing}"),
            Self::Center => format!("Centered {thing}"),
            Self::Clear => format!("Cleared {thing}"),
            Self::Connect => format!("Connected {thing}"),
            Self::Cool => format!("{} cooler", capitalized(thing)),
            Self::Copy => format!("Copied {thing}"),
            Self::Dim => format!("{} dimmer", capitalized(thing)),
            Self::Disconnect => format!("Disconnected {thing}"),
            Self::Fix => format!("Fixed {thing}"),
            Self::Focus => format!("Focused {thing}"),
            Self::Forget => format!("Forgot {thing}"),
            Self::GlideDown => format!("Moved {thing} down"),
            Self::GlideLeft => format!("Moved {thing} left"),
            Self::GlideRight => format!("Moved {thing} right"),
            Self::GlideUp => format!("Moved {thing} up"),
            Self::Grow => format!("{} bigger", capitalized(thing)),
            Self::JumpTo => format!("Jumped to {thing}"),
            Self::List => format!("Listed {thing}"),
            Self::Lock => format!("Locked {thing}"),
            Self::Maximize => format!("Maximized {thing}"),
            Self::Minimize => format!("Minimized {thing}"),
            Self::MoveToLeftDisplay => format!("Moved {thing} to left display"),
            Self::MoveToRightDisplay => format!("Moved {thing} to right display"),
            Self::Mute => self.state_name(thing, true),
            Self::Open => format!("Opened {thing}"),
            Self::Pair => format!("Paired {thing}"),
            Self::Pin => format!("Pinned {thing}"),
            Self::Press => format!("Pressed {thing}"),
            Self::Preview => format!("Previewed {thing}"),
            Self::Reclaim => format!("Reclaimed {thing}"),
            Self::Reconnect => format!("Reconnected {thing}"),
            Self::Record => format!("Recorded {thing}"),
            Self::Release => format!("Released {thing}"),
            Self::Reload => format!("Reloaded {thing}"),
            Self::Remove => format!("Removed {thing}"),
            Self::Rename => format!("Renamed {thing}"),
            Self::Reopen => format!("Reopened {thing}"),
            Self::Restore => format!("Restored {thing}"),
            Self::Resume => format!("Resumed {thing}"),
            Self::Run => format!("Ran {thing}"),
            Self::Set => format!("Set {thing}"),
            Self::Show => format!("Showed {thing}"),
            Self::SnapBottom => format!("Snapped {thing} to bottom"),
            Self::SnapLeft => format!("Snapped {thing} left"),
            Self::SnapRight => format!("Snapped {thing} right"),
            Self::Snapshot => format!("Saved a snapshot of {thing}"),
            Self::Start => format!("Started {thing}"),
            Self::StartOrStop => format!("Started or stopped {thing}"),
            Self::Stop => format!("Stopped {thing}"),
            Self::Supersede => format!("Superseded {thing}"),
            Self::Switch => format!("Switched {thing}"),
            Self::SwitchTo => format!("Switched to {thing}"),
            Self::Take => format!("Took {thing}"),
            Self::Toggle | Self::ToggleMute => format!("Switched {thing}"),
            Self::Trust => format!("Trusted {thing}"),
            Self::TurnDown => format!("{} lower", capitalized(thing)),
            Self::TurnOff => self.state_name(thing, false),
            Self::TurnOn => self.state_name(thing, true),
            Self::TurnUp => format!("{} higher", capitalized(thing)),
            Self::Unmute => self.state_name(thing, false),
            Self::Untrust => format!("Untrusted {thing}"),
            Self::Use => format!("Used {thing}"),
            Self::View => format!("Showed {thing}"),
            Self::Warm => format!("{} warmer", capitalized(thing)),
        }
    }

    fn state_name(self, thing: &str, on: bool) -> String {
        let state = if on { "on" } else { "off" };
        if matches!(self, Self::ToggleMute | Self::Mute | Self::Unmute) {
            return format!("{thing} mute {state}");
        }
        format!("{thing} {state}")
    }

    pub(super) fn sides(self) -> Option<(Self, Self)> {
        SWITCHES
            .into_iter()
            .find(|(flip, _, _)| *flip == self)
            .map(|(_, on, off)| (on, off))
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum DeclaredVerb {
    Listed(Verb),
    Unlisted(String),
}

pub(super) fn action_name(actions: &ActionCatalog, id: &str) -> Option<String> {
    let (verb, thing) = spoken(actions, id)?;
    Some(verb.name(thing))
}

pub(super) fn action_result(actions: &ActionCatalog, ran: &str) -> Option<ActionResult> {
    let (verb, thing) = spoken(actions, ran)?;
    let declared = actions.get(ran).and_then(|action| action.result.as_ref());
    Some(ActionResult {
        seen: declared.map_or_else(|| verb.seen(), |result| result.seen),
        name: verb.name(thing),
        done: capitalized(&verb.done(thing)),
    })
}

fn spoken<'a>(actions: &'a ActionCatalog, id: &str) -> Option<(Verb, &'a str)> {
    actions
        .values()
        .find_map(|flip| side_parts(flip, id))
        .or_else(|| parts(actions.get(id)?))
}

fn side_parts<'a>(flip: &'a ActionDeclaration, id: &str) -> Option<(Verb, &'a str)> {
    let switch = flip.switch.as_ref()?;
    let (verb, thing) = parts(flip)?;
    let (on, off) = verb.sides()?;
    [(&switch.on, on), (&switch.off, off)]
        .into_iter()
        .find(|(side, _)| side.as_str() == id)
        .map(|(_, verb)| (verb, thing))
}

fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

pub(super) fn parts(action: &ActionDeclaration) -> Option<(Verb, &str)> {
    let Some(DeclaredVerb::Listed(verb)) = action.verb else {
        return None;
    };
    let thing = action.thing.as_deref()?.trim();
    (!thing.is_empty()).then_some((verb, thing))
}
