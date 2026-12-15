use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewState {
    pub folder: Option<PathBuf>,
    pub selected: Option<PathBuf>,
    pub anchor: Option<PathBuf>,
    pub anchor_offset: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Resume {
    pub selected: Option<PathBuf>,
    pub anchor: Option<PathBuf>,
    pub offset: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Start {
    pub folder: PathBuf,
    pub resume: Option<Resume>,
}

impl ViewState {
    pub fn start(
        self,
        explicit: Option<PathBuf>,
        home: PathBuf,
        is_folder: impl Fn(&Path) -> bool,
    ) -> Start {
        if let Some(folder) = explicit {
            return Start {
                folder,
                resume: None,
            };
        }
        match self.folder {
            Some(folder) if is_folder(&folder) => Start {
                folder,
                resume: Some(Resume {
                    selected: self.selected,
                    anchor: self.anchor,
                    offset: self.anchor_offset,
                }),
            },
            _ => Start {
                folder: home,
                resume: None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved() -> ViewState {
        ViewState {
            folder: Some(PathBuf::from("/data/photos")),
            selected: Some(PathBuf::from("/data/photos/b.png")),
            anchor: Some(PathBuf::from("/data/photos/a.png")),
            anchor_offset: 14.0,
        }
    }

    fn home() -> PathBuf {
        PathBuf::from("/home/me")
    }

    #[test]
    fn an_explicit_folder_wins_over_the_saved_state() {
        let start = saved().start(Some(PathBuf::from("/srv")), home(), |_| true);
        assert_eq!(
            start,
            Start {
                folder: PathBuf::from("/srv"),
                resume: None
            }
        );
    }

    #[test]
    fn no_explicit_folder_resumes_the_saved_one() {
        let start = saved().start(None, home(), |folder| folder == Path::new("/data/photos"));
        assert_eq!(start.folder, PathBuf::from("/data/photos"));
        assert_eq!(
            start.resume,
            Some(Resume {
                selected: Some(PathBuf::from("/data/photos/b.png")),
                anchor: Some(PathBuf::from("/data/photos/a.png")),
                offset: 14.0,
            })
        );
    }

    #[test]
    fn a_missing_saved_folder_falls_back_to_home() {
        let start = saved().start(None, home(), |_| false);
        assert_eq!(
            start,
            Start {
                folder: home(),
                resume: None
            }
        );
    }

    #[test]
    fn nothing_saved_starts_at_home() {
        let start = ViewState::default().start(None, home(), |_| true);
        assert_eq!(start.folder, home());
        assert_eq!(start.resume, None);
    }

    #[test]
    fn a_state_written_by_an_older_build_still_loads() {
        let state: ViewState = serde_json::from_str(r#"{"folder":"/x"}"#).unwrap();
        assert_eq!(state.folder, Some(PathBuf::from("/x")));
        assert_eq!(state.anchor_offset, 0.0);
    }
}
