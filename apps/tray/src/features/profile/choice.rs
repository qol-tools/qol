use std::io::{ErrorKind, Write};
use std::path::PathBuf;

use anyhow::Result;
use serde::{Deserialize, Serialize};

const CHOICE_FILE: &str = "profile-choice.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileChoice {
    Unasked,
    Unanswered,
    Made,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Record {
    made: bool,
}

pub fn current() -> ProfileChoice {
    let syncs = !matches!(super::registry::load_sync_target(), Ok(None));
    decide(read_record(), syncs)
}

pub fn record_asked() -> Result<()> {
    let path = path()?;
    crate::file_io::ensure_parent_dir(&path)?;
    let unanswered = serde_json::to_vec(&Record { made: false })?;
    match std::fs::File::create_new(&path) {
        Ok(mut file) => Ok(file.write_all(&unanswered)?),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error.into()),
    }
}

pub fn record_made() -> Result<()> {
    write(Record { made: true })
}

fn decide(record: Option<Record>, syncs: bool) -> ProfileChoice {
    if syncs {
        return ProfileChoice::Made;
    }
    match record {
        None => ProfileChoice::Unasked,
        Some(Record { made: false }) => ProfileChoice::Unanswered,
        Some(Record { made: true }) => ProfileChoice::Made,
    }
}

fn path() -> Result<PathBuf> {
    Ok(crate::paths::shared_config_dir()?.join(CHOICE_FILE))
}

fn read_record() -> Option<Record> {
    let path = path().ok()?;
    if !path.exists() {
        return None;
    }
    Some(crate::file_io::read_json(&path).unwrap_or(Record { made: false }))
}

fn write(record: Record) -> Result<()> {
    let path = path()?;
    crate::file_io::ensure_parent_dir(&path)?;
    crate::file_io::atomic_write(&path, &serde_json::to_vec(&record)?)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::features::profile::registry::{save_sync_target, SyncTarget};
    use crate::features::profile::sync::SyncService;

    fn fresh_env() -> (TempDir, crate::paths::TestPathRootGuard) {
        let tmp = TempDir::new().unwrap();
        let guard = crate::paths::push_test_path_root(tmp.path());
        (tmp, guard)
    }

    fn ran_before() {
        let dir = crate::paths::shared_config_dir().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(".first-run-done"), "").unwrap();
        std::fs::create_dir_all(crate::paths::profile_dir().unwrap()).unwrap();
    }

    fn link(auto_created: bool) {
        save_sync_target(&SyncTarget {
            repo_url: "/a/b/profiles.git".to_string(),
            auto_created,
        })
        .unwrap();
    }

    #[test]
    fn an_install_that_ran_before_and_never_chose_is_still_asked() {
        let (_tmp, _guard) = fresh_env();
        ran_before();

        assert_eq!(current(), ProfileChoice::Unasked);
    }

    #[test]
    fn a_computer_that_syncs_a_profile_is_never_asked() {
        for auto_created in [true, false] {
            let (_tmp, _guard) = fresh_env();
            ran_before();
            link(auto_created);

            assert_eq!(
                current(),
                ProfileChoice::Made,
                "auto_created: {auto_created}"
            );
        }
    }

    #[test]
    fn a_question_that_was_shown_is_not_raised_at_the_next_start() {
        let (_tmp, _guard) = fresh_env();

        record_asked().unwrap();
        assert_eq!(current(), ProfileChoice::Unanswered);

        record_made().unwrap();
        assert_eq!(current(), ProfileChoice::Made);

        record_asked().unwrap();
        assert_eq!(current(), ProfileChoice::Made);
    }

    #[test]
    fn an_answer_given_at_once_is_never_overwritten_by_the_shown_report() {
        for round in 0..64 {
            let tmp = TempDir::new().unwrap();
            let together = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                for record in [record_asked, record_made] {
                    let (together, root) = (&together, tmp.path());
                    scope.spawn(move || {
                        let _guard = crate::paths::push_test_path_root(root);
                        together.wait();
                        record().unwrap();
                    });
                }
            });
            let _guard = crate::paths::push_test_path_root(tmp.path());

            assert_eq!(current(), ProfileChoice::Made, "round: {round}");
        }
    }

    #[test]
    fn a_record_that_cannot_be_read_never_opens_a_window() {
        let (_tmp, _guard) = fresh_env();
        ran_before();
        std::fs::write(path().unwrap(), "not json").unwrap();

        assert_eq!(current(), ProfileChoice::Unanswered);
    }

    #[tokio::test]
    async fn stopping_sync_keeps_the_choice() {
        let (_tmp, _guard) = fresh_env();
        ran_before();
        link(true);
        let service = SyncService::new(crate::paths::plugins_dir().unwrap()).unwrap();

        service.disconnect().await.unwrap();

        assert_eq!(current(), ProfileChoice::Made);
    }
}
