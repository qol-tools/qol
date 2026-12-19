use super::*;
use std::fs;

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod swaps;
mod tray_sim;

fn with_tray() -> State {
    State {
        pull_request: Some(412),
        tray: Some("/t/qol-tray".into()),
        ..State::default()
    }
}

fn plugins_only() -> State {
    State {
        pull_request: Some(412),
        ..State::default()
    }
}

fn keeping(number: u64) -> Try {
    Try {
        number,
        keep_tray: true,
    }
}

fn restarting(number: u64) -> Try {
    Try {
        number,
        keep_tray: false,
    }
}

#[test]
fn keep_tray_is_refused_before_the_download_only_while_the_tried_tray_build_runs() {
    let refused = |tried| {
        Some(RestartsTray::Running {
            tried,
            running: 412,
        })
    };
    let cases = [
        (
            "another pull request",
            keeping(413),
            with_tray(),
            true,
            refused(413),
        ),
        (
            "the tried pull request",
            keeping(412),
            with_tray(),
            true,
            refused(412),
        ),
        (
            "the installed tray runs after a reboot",
            keeping(412),
            with_tray(),
            false,
            None,
        ),
        (
            "the try may restart the tray",
            restarting(413),
            with_tray(),
            true,
            None,
        ),
        (
            "no tray build is tried",
            keeping(413),
            plugins_only(),
            true,
            None,
        ),
        (
            "nothing is tried",
            keeping(413),
            State::default(),
            true,
            None,
        ),
    ];
    for (name, request, state, build_runs, expected) in cases {
        assert_eq!(
            tray_step::refusal(request, &state, build_runs),
            expected,
            "{name}"
        );
    }
}

#[test]
fn a_try_starts_its_tray_build_or_brings_the_installed_tray_back() {
    let cases = [
        (
            "a kept tray and a first build that carries one",
            keeping(412),
            true,
            plugins_only(),
            Err(RestartsTray::Carries(412)),
        ),
        (
            "a kept tray and a newer build that carries one",
            keeping(412),
            true,
            with_tray(),
            Err(RestartsTray::Carries(412)),
        ),
        (
            "a first build that carries the tray",
            restarting(412),
            true,
            plugins_only(),
            Ok(TrayStep::Starts),
        ),
        (
            "a newer build that carries the tray",
            restarting(412),
            true,
            with_tray(),
            Ok(TrayStep::Starts),
        ),
        (
            "a plugins-only build after a tray build",
            restarting(413),
            false,
            with_tray(),
            Ok(TrayStep::ComesBack),
        ),
        (
            "a kept tray and a plugins-only build after a tray build that no longer runs",
            keeping(413),
            false,
            with_tray(),
            Ok(TrayStep::ComesBack),
        ),
        (
            "a kept tray and a plugins-only build",
            keeping(413),
            false,
            plugins_only(),
            Ok(TrayStep::Stays),
        ),
        (
            "a plugins-only build",
            restarting(413),
            false,
            State::default(),
            Ok(TrayStep::Stays),
        ),
    ];
    for (name, request, carries_tray, state, expected) in cases {
        assert_eq!(
            tray_step::step(request, carries_tray, &state),
            expected,
            "{name}"
        );
    }
}

#[test]
fn updating_a_try_keeps_the_tray_unless_the_tried_build_replaced_it() {
    let cases = [
        ("nothing is tried", State::default(), None),
        ("a plugins-only try", plugins_only(), Some(keeping(412))),
        (
            "a try with a tray build",
            with_tray(),
            Some(restarting(412)),
        ),
    ];
    for (name, state, expected) in cases {
        assert_eq!(update_try(&state), expected, "{name}");
    }
}

#[test]
fn the_refusals_name_the_pull_requests() {
    assert!(RestartsTray::Carries(412)
        .to_string()
        .contains("#412 also replaces qol-tray"));
    assert!(RestartsTray::Running {
        tried: 413,
        running: 412
    }
    .to_string()
    .contains("runs pull request #412's build"));
}

#[test]
fn the_installed_tray_is_the_first_one_on_disk() {
    let root = tempfile::tempdir().unwrap();
    let user = root
        .path()
        .join("home/Applications/QoL Tray.app/Contents/MacOS/qol-tray");
    let system = root
        .path()
        .join("Applications/QoL Tray.app/Contents/MacOS/qol-tray");
    let binaries = [user.clone(), system.clone()];
    assert_eq!(first_installed(&binaries), Some(user.clone()));
    fs::create_dir_all(system.parent().unwrap()).unwrap();
    fs::write(&system, b"tray").unwrap();
    assert_eq!(first_installed(&binaries), Some(system.clone()));
    fs::create_dir_all(user.parent().unwrap()).unwrap();
    fs::write(&user, b"tray").unwrap();
    assert_eq!(first_installed(&binaries), Some(user));
    assert_eq!(first_installed(&[]), None);
}

#[test]
fn a_recorded_install_wins_over_the_default_places() {
    let recorded = PathBuf::from("/Applications/QoL Tray.app/Contents/MacOS/qol-tray");
    let state = State {
        installed_tray: Some(recorded.clone()),
        ..State::default()
    };
    assert_eq!(installed_tray(&state).unwrap(), recorded);
}

#[test]
fn plain_name_refuses_paths() {
    for good in ["qol-cli-sessions", "qol-cli-sessions-v0.127.1"] {
        assert!(plain_name(good), "{good}");
    }
    for bad in ["", ".", "..", "a/b", "../a", "a\\b", "/abs"] {
        assert!(!plain_name(bad), "{bad}");
    }
}
