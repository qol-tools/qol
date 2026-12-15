#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScreenStrategy {
    Summoned,
    Workspace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WindowKey {
    name: &'static str,
    screen: ScreenStrategy,
}

impl WindowKey {
    const fn summoned(name: &'static str) -> Self {
        Self {
            name,
            screen: ScreenStrategy::Summoned,
        }
    }

    const fn workspace(name: &'static str) -> Self {
        Self {
            name,
            screen: ScreenStrategy::Workspace,
        }
    }

    pub const fn as_str(self) -> &'static str {
        self.name
    }

    pub const fn screen(self) -> ScreenStrategy {
        self.screen
    }
}

pub const SETTINGS: WindowKey = WindowKey::summoned("settings");
pub const EXPLORER: WindowKey = WindowKey::workspace("qol-explorer");
pub const CLI_SESSIONS: WindowKey = WindowKey::summoned("qol-cli-sessions");
pub const REMOVEAPP: WindowKey = WindowKey::summoned("qol-removeapp");
pub const IMAGE_VIEWER: WindowKey = WindowKey::workspace("image-viewer");
pub const SHOT_EDITOR: WindowKey = WindowKey::workspace("qol-shot-editor");
pub const LAUNCHER: WindowKey = WindowKey::summoned("launcher");
pub const PERFORMANCE_PICKER: WindowKey = WindowKey::summoned("qol-performance-picker");

pub const ALL: &[WindowKey] = &[
    SETTINGS,
    EXPLORER,
    CLI_SESSIONS,
    REMOVEAPP,
    IMAGE_VIEWER,
    SHOT_EDITOR,
    LAUNCHER,
    PERFORMANCE_PICKER,
];

#[cfg(test)]
mod tests;
