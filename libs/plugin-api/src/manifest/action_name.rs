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

    fn state_name(self, thing: &str, on: bool) -> String {
        let state = if on { "on" } else { "off" };
        if self == Self::ToggleMute {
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
    actions
        .values()
        .find_map(|flip| side_name(flip, id))
        .or_else(|| {
            let (verb, thing) = parts(actions.get(id)?)?;
            Some(verb.name(thing))
        })
}

fn side_name(flip: &ActionDeclaration, id: &str) -> Option<String> {
    let switch = flip.switch.as_ref()?;
    let (verb, thing) = parts(flip)?;
    let (on, off) = verb.sides()?;
    [(&switch.on, on), (&switch.off, off)]
        .into_iter()
        .find(|(side, _)| side.as_str() == id)
        .map(|(_, verb)| verb.name(thing))
}

pub(super) fn switched_state(actions: &ActionCatalog, ran: &str) -> Option<String> {
    actions.values().find_map(|flip| {
        let switch = flip.switch.as_ref()?;
        switch.state()?;
        let (verb, thing) = parts(flip)?;
        let on = switch.on == ran;
        (on || switch.off == ran).then(|| capitalized(&verb.state_name(thing, on)))
    })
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
