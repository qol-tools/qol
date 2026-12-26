use gpui::SharedString;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Word(&'static str);

impl Word {
    pub const BACK: Self = Self("back");
    pub const CLOSE: Self = Self("close");
    pub const CANCEL: Self = Self("cancel");

    pub const MOVE: Self = Self("move");
    pub const CHANGE: Self = Self("change");
    pub const STEP: Self = Self("step");
    pub const SCROLL: Self = Self("scroll");
    pub const SNAP: Self = Self("snap");
    pub const SWITCH: Self = Self("switch");
    pub const NEXT: Self = Self("next");
    pub const PREVIOUS: Self = Self("previous");
    pub const FORWARD: Self = Self("forward");
    pub const BACK_IN_TIME: Self = Self("back in time");
    pub const DISPLAY: Self = Self("display");
    pub const DEVICES: Self = Self("devices");
    pub const ITS_SETTINGS: Self = Self("its settings");
    pub const ON: Self = Self("on");
    pub const OFF: Self = Self("off");

    pub const OPEN: Self = Self("open");
    pub const ADD: Self = Self("add");
    pub const CHOOSE: Self = Self("choose");
    pub const SELECT: Self = Self("select");
    pub const DONE: Self = Self("done");
    pub const CREATE: Self = Self("create");
    pub const SHARE: Self = Self("share");
    pub const FOCUS: Self = Self("focus");
    pub const CONTINUE: Self = Self("continue");
    pub const CONFIRM: Self = Self("confirm");
    pub const FLIP: Self = Self("flip");
    pub const EDIT: Self = Self("edit");
    pub const RUN: Self = Self("run");
    pub const RECORD: Self = Self("record");
    pub const COPY: Self = Self("copy");
    pub const COPY_ALL: Self = Self("copy all");
    pub const COPY_PATH: Self = Self("copy path");
    pub const PASTE: Self = Self("paste");
    pub const PREVIEW: Self = Self("preview");
    pub const TICK: Self = Self("tick");
    pub const UNTICK: Self = Self("untick");

    pub const REORDER: Self = Self("reorder");
    pub const PICK_UP: Self = Self("pick up");
    pub const PUT_DOWN: Self = Self("put down");
    pub const LET_GO: Self = Self("let go to put down");

    pub const REMOVE: Self = Self("remove");
    pub const RENAME: Self = Self("rename");
    pub const DECLINE: Self = Self("decline");
    pub const TURN_ON: Self = Self("turn on");
    pub const TURN_OFF: Self = Self("turn off");
    pub const REFRESH: Self = Self("refresh");
    pub const LINK: Self = Self("link");
    pub const UNLINK: Self = Self("unlink");
    pub const APPROVE: Self = Self("approve");
    pub const REJECT: Self = Self("reject");
    pub const RECOVER: Self = Self("recover");
    pub const ABANDON: Self = Self("abandon");
    pub const CONNECT: Self = Self("connect");
    pub const DISCONNECT: Self = Self("disconnect");
    pub const EXPORT: Self = Self("export");
    pub const IMPORT: Self = Self("import");
    pub const USE: Self = Self("use");
    pub const USE_HERE: Self = Self("use here");
    pub const NEW: Self = Self("new");
    pub const OPEN_GITHUB: Self = Self("open github");
    pub const SYNC: Self = Self("sync");
    pub const REVIEW: Self = Self("review");
    pub const BACKUPS: Self = Self("backups");
    pub const SIGN_IN: Self = Self("sign in");
    pub const START: Self = Self("start");
    pub const TRY: Self = Self("try");
    pub const RETRY: Self = Self("retry");
    pub const RETRY_ALL: Self = Self("retry all");

    pub const INSTALL: Self = Self("install");
    pub const UNINSTALL: Self = Self("uninstall");
    pub const UPDATE: Self = Self("update");
    pub const UPDATE_ALL: Self = Self("update all");
    pub const CHECK_NOW: Self = Self("check now");
    pub const RESTART: Self = Self("restart");
    pub const KEEP: Self = Self("keep");
    pub const FILL_IN: Self = Self("fill in");
    pub const SAVE: Self = Self("save");
    pub const DISCARD: Self = Self("discard");
    pub const MAKE_PRIMARY: Self = Self("make primary");

    pub const ACK: Self = Self("ack");
    pub const WAKE: Self = Self("wake");
    pub const FOLD: Self = Self("fold");
    pub const CLOSE_WINDOW: Self = Self("close window");
    pub const QUIT_APP: Self = Self("quit app");
    pub const TRASH_OR_DELETE: Self = Self("switch trash or delete");
    pub const TRASH_ANYWAY: Self = Self("move to trash anyway");
    pub const ZOOM: Self = Self("zoom");
    pub const FIT: Self = Self("fit");

    pub const FILTER: Self = Self("filter");
    pub const SEARCH_PLUGINS: Self = Self("search every plugin");
    pub const NAME: Self = Self("name");
    pub const REPO: Self = Self("owner/repo");
    pub const TIME: Self = Self("a time");

    pub const NEW_LINE: Self = Self("new line");
    pub const ACTIVATE: Self = Self("activate");
    pub const DRAW: Self = Self("draw");
    pub const TEXT: Self = Self("text");
    pub const HUE: Self = Self("hue");
    pub const SMALLER: Self = Self("smaller");
    pub const LARGER: Self = Self("larger");
    pub const LINE: Self = Self("line");
    pub const UNDO: Self = Self("undo");
    pub const PIN: Self = Self("pin");

    pub const fn text(self) -> &'static str {
        self.0
    }

    pub fn with(self, tool: &str) -> HintLabel {
        HintLabel(format!("{} with {tool}", self.0).into())
    }

    pub fn within(self, place: &str) -> HintLabel {
        HintLabel::from(self).within(place)
    }
}

impl From<Word> for SharedString {
    fn from(word: Word) -> Self {
        SharedString::new_static(word.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HintLabel(SharedString);

impl HintLabel {
    pub fn from_plugin(text: &str) -> Self {
        let text = text.trim_end_matches(['…', '.']).trim();
        let mut letters = text.chars();
        let lowered: String = letters
            .next()
            .map(|first| first.to_lowercase().chain(letters).collect())
            .unwrap_or_default();
        Self(lowered.into())
    }

    pub fn within(self, place: &str) -> Self {
        Self(format!("{} in {place}", self.0).into())
    }

    pub fn text(&self) -> &str {
        &self.0
    }
}

impl From<Word> for HintLabel {
    fn from(word: Word) -> Self {
        Self(word.into())
    }
}

impl From<HintLabel> for SharedString {
    fn from(label: HintLabel) -> Self {
        label.0
    }
}
