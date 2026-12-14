use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::symlink;
use std::process::Output;

use tempfile::TempDir;

use super::*;
use crate::apps::{self, AppRow, CensusError, CopyId, RunningCopy};
use crate::host_change::ChangeState;
use crate::start::lock::{self, CLAIMED_FILE, LOCK_FILE};
use crate::start::shim::{self, ShimFile};
use crate::start::{
    candidates_in, capture_launch, install_in, plan_launch, read_breaker, record_share_in,
    remove_in, search, sync_shim, BreakerVerdict, Layout, Notice, PathState, ShareOutcome,
    StartRequest,
};

const SHELL: &str = "/bin/sh";
const COMMAND: &str = "qol-test-app";
const SYSTEM_DIRS: [&str; 2] = ["/usr/bin", "/bin"];
const PRINT_ARGS: &str = "for a in \"$@\"; do printf ' [%s]' \"$a\"; done; printf '\\n'\n";

struct Host {
    _root: TempDir,
    shims: PathBuf,
    real: PathBuf,
    other: PathBuf,
    state: PathBuf,
    plugin: PathBuf,
}

fn host() -> Host {
    let root = tempfile::tempdir().unwrap();
    let dir = |name: &str| {
        let path = root.path().join(name);
        fs::create_dir(&path).unwrap();
        path
    };
    let (shims, real, other, state) = (dir("shims"), dir("real"), dir("other"), dir("state"));
    fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
    let plugin = root.path().join("plugin");
    Host {
        _root: root,
        shims,
        real,
        other,
        state,
        plugin,
    }
}

fn executable(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn search_path(dirs: &[&Path]) -> OsString {
    std::env::join_paths(
        dirs.iter()
            .map(|dir| dir.to_path_buf())
            .chain(SYSTEM_DIRS.iter().map(PathBuf::from)),
    )
    .unwrap()
}

fn layout(host: &Host, dirs: &[&Path]) -> Layout {
    Layout {
        shim_dir: Some(host.shims.clone()),
        state_dir: host.state.clone(),
        plugin: host.plugin.clone(),
        search_path: search_path(dirs),
    }
}

fn app_shim(host: &Host) -> PathBuf {
    host.shims.join(AppRow::discord().command_name())
}

fn known() -> Vec<AppRow> {
    vec![AppRow::discord(), AppRow::slack()]
}

fn test_shim(host: &Host) -> PathBuf {
    let path = host.shims.join(COMMAND);
    let text = shim::start_shim(&host.plugin, &path, COMMAND);
    executable(&path, std::str::from_utf8(&text).unwrap());
    path
}

fn real_program(host: &Host) -> PathBuf {
    let path = host.real.join(COMMAND);
    executable(&path, &format!("#!/bin/sh\nprintf real\n{PRINT_ARGS}"));
    path
}

fn run_shim(shim: &Path, search_path: &OsStr, args: &[&OsStr]) -> Output {
    Command::new(SHELL)
        .arg(shim)
        .args(args)
        .env("PATH", search_path)
        .output()
        .unwrap()
}

fn no_copies(_: &AppRow) -> Result<Vec<RunningCopy>, CensusError> {
    Ok(Vec::new())
}

#[test]
fn the_path_counts_as_claimed_only_while_the_daemon_holds_its_lock() {
    let host = host();
    assert_eq!(lock::path_state(&host.state), PathState::DaemonGone);

    let held = lock::take(&host.state).unwrap();
    assert_eq!(lock::path_state(&host.state), PathState::Released);

    lock::mark_claimed(&host.state).unwrap();
    assert_eq!(lock::path_state(&host.state), PathState::Claimed);

    drop(held);
    assert!(host.state.join(LOCK_FILE).is_file());
    assert!(host.state.join(CLAIMED_FILE).is_file());
    assert_eq!(lock::path_state(&host.state), PathState::DaemonGone);
}

#[test]
fn a_second_daemon_never_takes_the_path() {
    let host = host();
    let first = lock::take(&host.state).unwrap();

    assert_eq!(lock::take(&host.state).unwrap_err(), StartError::Held);
    assert_eq!(lock::path_state(&host.state), PathState::Released);

    drop(first);
    assert!(lock::take(&host.state).is_ok());
}

#[test]
fn shims_come_with_the_claim_and_go_with_the_release() {
    let host = host();
    let layout = layout(&host, &[&host.shims, &host.real]);

    for _ in 0..2 {
        install_in(&layout, &known()).unwrap();
        assert_eq!(shim::classify(&app_shim(&host)).unwrap(), ShimFile::Ours);
        assert!(is_executable(&app_shim(&host)));
        assert!(host.state.join(CLAIMED_FILE).is_file());
    }
    let text = fs::read_to_string(app_shim(&host)).unwrap();
    assert!(text.contains(&format!("plugin='{}'", host.plugin.display())));

    for _ in 0..2 {
        remove_in(&layout).unwrap();
        assert_eq!(shim::classify(&app_shim(&host)).unwrap(), ShimFile::Absent);
        assert!(!host.state.join(CLAIMED_FILE).exists());
    }
}

#[test]
fn disabling_one_app_removes_its_shim_and_the_next_stock_start_gets_an_offer() {
    let host = host();
    let layout = layout(&host, &[&host.shims, &host.real]);
    let _held = lock::take(&host.state).unwrap();
    let discord = AppRow::discord();
    let slack = host.shims.join(AppRow::slack().command_name());
    install_in(&layout, &known()).unwrap();

    let launch = |state| capture_launch(&discord, &host.state, &layout.search_path, |_| state);
    assert!(launch(ChangeState::On).is_some());
    assert!(launch(ChangeState::Off).is_none());
    sync_shim(&layout, &discord, false).unwrap();
    assert_eq!(shim::classify(&app_shim(&host)).unwrap(), ShimFile::Absent);
    assert_eq!(shim::classify(&slack).unwrap(), ShimFile::Ours);
    assert_eq!(lock::path_state(&host.state), PathState::Claimed);

    let notices = candidates_in(&layout, std::slice::from_ref(&discord), |app| {
        Ok(vec![RunningCopy {
            id: CopyId {
                pid: 7,
                started: 42,
            },
            app: app.id.clone(),
            launch: apps::Launch::Paths(Default::default()),
        }])
    });
    assert!(matches!(
        notices.as_slice(),
        [Notice::RunningOutside { pid: 7, .. }]
    ));
    sync_shim(&layout, &discord, true).unwrap();
    assert_eq!(shim::classify(&app_shim(&host)).unwrap(), ShimFile::Ours);
}

#[test]
fn a_file_qol_did_not_write_is_left_alone_and_reported() {
    let host = host();
    let layout = layout(&host, &[&host.shims, &host.real]);
    let target = host.real.join("target");
    fs::write(&target, "#!/bin/sh\necho mine\n").unwrap();
    for kind in ["user script", "symlink", "broken symlink", "folder"] {
        let path = app_shim(&host);
        match kind {
            "user script" => executable(&path, "#!/bin/sh\necho mine\n"),
            "symlink" => symlink(&target, &path).unwrap(),
            "broken symlink" => symlink("/a/b/gone", &path).unwrap(),
            _ => fs::create_dir(&path).unwrap(),
        }
        let before = fs::symlink_metadata(&path).unwrap();

        install_in(&layout, &known()).unwrap();
        let notices = candidates_in(&layout, &known(), no_copies);
        sync_shim(&layout, &AppRow::discord(), false).unwrap();
        remove_in(&layout).unwrap();

        let after = fs::symlink_metadata(&path).unwrap();
        assert_eq!(after.ino(), before.ino(), "kind: {kind}");
        assert_eq!(after.mtime(), before.mtime(), "kind: {kind}");
        assert_eq!(
            shim::classify(&path).unwrap(),
            ShimFile::Foreign,
            "kind: {kind}"
        );
        assert_eq!(
            notices,
            vec![Notice::ForeignShim {
                name: "Discord".into(),
                path: path.clone(),
            }],
            "kind: {kind}"
        );
        if after.is_dir() {
            fs::remove_dir(&path).unwrap();
        } else {
            fs::remove_file(&path).unwrap();
        }
    }
}

#[test]
fn a_shim_folder_off_path_gets_no_shim_and_is_reported() {
    let host = host();
    let layout = layout(&host, &[&host.real]);

    install_in(&layout, &known()).unwrap();

    assert_eq!(shim::classify(&app_shim(&host)).unwrap(), ShimFile::Absent);
    assert_eq!(
        candidates_in(&layout, &known(), no_copies),
        vec![Notice::ShimsOffPath {
            dir: host.shims.clone()
        }]
    );
}

#[test]
fn the_real_program_is_never_the_shim_itself() {
    let host = host();
    let shim = test_shim(&host);
    let real = real_program(&host);
    let linked = host.other.join("linked");
    symlink(&host.shims, &linked).unwrap();
    let copy = host.other.join("copy");
    fs::create_dir(&copy).unwrap();
    fs::copy(&shim, copy.join(COMMAND)).unwrap();
    let not_executable = host.other.join("plain");
    fs::create_dir(&not_executable).unwrap();
    fs::write(not_executable.join(COMMAND), "#!/bin/sh\n").unwrap();
    let cases: [&[&Path]; 5] = [
        &[&host.shims, &host.real],
        &[&host.shims, &host.shims, &host.real],
        &[&linked, &host.shims, &host.real],
        &[&host.shims, &copy, &not_executable, &host.real],
        &[Path::new(""), &host.shims, &host.real],
    ];
    for dirs in cases {
        let path = search_path(dirs);

        assert_eq!(
            search::real_program(COMMAND, &path, Some(&shim)),
            Some(real.clone()),
            "dirs: {dirs:?}"
        );
        let output = run_shim(&shim, &path, &[OsStr::new("a b")]);
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "real [a b]\n",
            "dirs: {dirs:?} stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn without_a_real_program_the_shim_fails_instead_of_calling_itself() {
    let host = host();
    let shim = test_shim(&host);
    let path = search_path(&[&host.shims, &host.shims]);

    assert_eq!(search::real_program(COMMAND, &path, Some(&shim)), None);
    let output = run_shim(&shim, &path, &[]);
    assert_eq!(output.status.code(), Some(127));
    assert!(String::from_utf8_lossy(&output.stderr).contains("not found"));
}

#[test]
fn the_shim_hands_every_start_to_the_plugin_while_it_is_installed() {
    let host = host();
    let shim = test_shim(&host);
    real_program(&host);
    executable(
        &host.plugin,
        &format!("#!/bin/sh\nprintf plugin\n{PRINT_ARGS}"),
    );
    let path = search_path(&[&host.shims, &host.real]);

    let output = run_shim(
        &shim,
        &path,
        &[OsStr::new("--x"), OsStr::new("a b"), OsStr::new("")],
    );

    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("plugin [start] [{COMMAND}] [--] [--x] [a b] []\n")
    );
}

#[test]
fn with_the_plugin_gone_the_shim_starts_the_real_program_untouched() {
    let host = host();
    let shim = test_shim(&host);
    real_program(&host);
    let path = search_path(&[&host.shims, &host.real]);
    let bytes = OsStr::from_bytes(b"a\xffb");

    let output = run_shim(
        &shim,
        &path,
        &[OsStr::new("--x"), bytes, OsStr::new("$HOME")],
    );

    assert!(output.status.success());
    assert_eq!(output.stdout, b"real [--x] [a\xffb] [$HOME]\n".to_vec());
}

#[test]
fn arguments_that_are_not_utf8_reach_the_app_byte_for_byte() {
    let raw = OsString::from_vec(b"\xff\xfe-x".to_vec());
    let request = StartRequest {
        command: COMMAND.into(),
        real: None,
        args: vec![raw.clone(), OsString::from("y")],
    };

    let launch = plan_launch(&request, PathBuf::from("/a/app"), None);

    assert_eq!(launch.args, vec![raw, OsString::from("y")]);
    assert!(launch.set.is_empty());
}

#[test]
fn the_opener_shim_gives_the_opener_the_real_session() {
    let host = host();
    let opener = host.real.join("opener");
    executable(
        &opener,
        "#!/bin/sh\nprintf '%s|%s|%s\\n' \"${QOL_TEST_A-unset}\" \"${QOL_TEST_B-unset}\" \"$1\"\n",
    );
    let path = host.other.join("opener");
    let env = [
        (
            OsString::from("QOL_TEST_A"),
            Some(OsString::from("it's x11")),
        ),
        (OsString::from("QOL_TEST_B"), None),
    ];
    executable(
        &path,
        std::str::from_utf8(&shim::opener_shim(&opener, &env)).unwrap(),
    );

    let output = Command::new(SHELL)
        .arg(&path)
        .arg("https://a.b/?q=1&r='2'")
        .env("PATH", search_path(&[]))
        .env("QOL_TEST_A", "wayland")
        .env("QOL_TEST_B", "fake")
        .output()
        .unwrap();

    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "it's x11|unset|https://a.b/?q=1&r='2'\n"
    );
}

#[test]
fn only_running_copies_outside_the_path_are_candidates() {
    let host = host();
    let layout = layout(&host, &[&host.shims, &host.real]);
    install_in(&layout, &known()).unwrap();
    let paths = |ids: &[&str]| apps::Launch::Paths(ids.iter().map(|id| id.to_string()).collect());
    let copy = |pid, started, launch| RunningCopy {
        id: CopyId { pid, started },
        app: "discord".into(),
        launch,
    };
    let copies = |app: &AppRow| {
        Ok(match app.id.as_str() {
            "discord" => vec![
                copy(10, 1, paths(&[])),
                copy(20, 2, paths(&["gpu_capture"])),
                copy(30, 3, paths(&["other"])),
                copy(40, 4, apps::Launch::Unreadable("denied".into())),
            ],
            _ => vec![copy(50, 5, paths(&[]))],
        })
    };

    let found: Vec<(u32, u64)> = candidates_in(&layout, &known(), copies)
        .into_iter()
        .map(|notice| match notice {
            Notice::RunningOutside { pid, started, .. } => (pid, started),
            other => panic!("notice: {other:?}"),
        })
        .collect();

    assert_eq!(found, vec![(10, 1), (30, 3), (50, 5)]);
}

#[test]
fn a_census_that_cannot_answer_raises_no_notice() {
    let host = host();
    let layout = layout(&host, &[&host.shims, &host.real]);
    install_in(&layout, &known()).unwrap();

    let notices = candidates_in(&layout, &known(), |_: &AppRow| {
        Err(CensusError::Io("no proc".into()))
    });

    assert!(notices.is_empty(), "notices: {notices:?}");
}

#[test]
fn every_known_app_gets_a_start_shim_named_by_its_command_and_none_else_does() {
    let host = host();
    let layout = layout(&host, &[&host.shims, &host.real]);

    install_in(&layout, &known()).unwrap();

    for app in known() {
        assert_eq!(
            shim::classify(&host.shims.join(app.command_name())).unwrap(),
            ShimFile::Ours,
            "row: {app:?}"
        );
    }
    assert_eq!(
        shim::classify(&host.shims.join("other")).unwrap(),
        ShimFile::Absent
    );
}

#[test]
fn the_release_removes_every_shim_qol_wrote_even_for_an_app_no_longer_known() {
    let host = host();
    let layout = layout(&host, &[&host.shims, &host.real]);
    install_in(&layout, &known()).unwrap();
    let mine = host.shims.join("mine");
    executable(&mine, "#!/bin/sh\necho mine\n");

    remove_in(&layout).unwrap();

    for app in known() {
        assert_eq!(
            shim::classify(&host.shims.join(app.command_name())).unwrap(),
            ShimFile::Absent,
            "row: {app:?}"
        );
    }
    assert_eq!(shim::classify(&mine).unwrap(), ShimFile::Foreign);
}

#[test]
fn two_failed_shares_switch_the_path_off_across_a_daemon_restart() {
    let host = host();
    let failed = |reason: &str| ShareOutcome::Failed(reason.into());

    assert_eq!(
        record_share_in(&host.state, &failed("a")).unwrap(),
        BreakerVerdict::Keep
    );
    assert_eq!(
        record_share_in(&host.state, &ShareOutcome::Shared).unwrap(),
        BreakerVerdict::Keep
    );
    assert_eq!(
        record_share_in(&host.state, &failed("b")).unwrap(),
        BreakerVerdict::Keep
    );
    assert_eq!(read_breaker(&host.state).off_reason(), None);
    assert_eq!(
        record_share_in(&host.state, &failed("c")).unwrap(),
        BreakerVerdict::SwitchOff("c".into())
    );
    assert_eq!(
        record_share_in(&host.state, &failed("d")).unwrap(),
        BreakerVerdict::Keep
    );
    assert_eq!(read_breaker(&host.state).off_reason(), Some("c"));
}

#[test]
fn the_state_folder_must_be_private_to_the_user() {
    let host = host();
    assert_eq!(private_to_user(&host.state), Ok(()));

    fs::set_permissions(&host.state, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        private_to_user(&host.state),
        Err(StartError::StateFolder(_))
    ));

    let linked = host.other.join("state-link");
    symlink(&host.real, &linked).unwrap();
    assert!(private_to_user(&linked).is_err());
    assert!(private_to_user(&host.other.join("missing")).is_err());
}

#[test]
fn the_login_time_comes_from_the_session_or_the_boot() {
    let session = "# This is private data. Do not parse.\nUID=1000\nREALTIME=1797055150595660\n\
                   MONOTONIC=17507247\n";
    assert_eq!(
        session_realtime(session),
        Some(Duration::from_micros(1_797_055_150_595_660))
    );
    assert_eq!(session_realtime("UID=1000\n"), None);
    assert_eq!(session_realtime("REALTIME=x\n"), None);
    assert_eq!(
        kernel_boot("cpu 1 2 3\nbtime 1797055132\nprocesses 9\n"),
        Some(Duration::from_secs(1_797_055_132))
    );
    assert_eq!(kernel_boot("cpu 1 2 3\n"), None);
}
