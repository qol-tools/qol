#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WindowKey(&'static str);

impl WindowKey {
    pub const fn as_str(self) -> &'static str {
        self.0
    }
}

pub const SETTINGS: WindowKey = WindowKey("settings");
pub const EXPLORER: WindowKey = WindowKey("qol-explorer");
pub const CLI_SESSIONS: WindowKey = WindowKey("qol-cli-sessions");
pub const REMOVEAPP: WindowKey = WindowKey("qol-removeapp");
pub const IMAGE_VIEWER: WindowKey = WindowKey("image-viewer");
pub const SHOT_EDITOR: WindowKey = WindowKey("qol-shot-editor");
pub const LAUNCHER: WindowKey = WindowKey("launcher");
pub const PERFORMANCE_PICKER: WindowKey = WindowKey("qol-performance-picker");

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
