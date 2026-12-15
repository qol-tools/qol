use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::Command;

use qol_plugin_daemon::daemon::{DaemonConfig, SocketSource};

use qol_runtime::{local_ipc, protocol::SubscribeAck};

use super::super::Serving;
use super::*;

const CHILD_ROOT: &str = "QOL_PERFORMANCE_SHUTDOWN_TEST";

#[test]
fn tray_stop_closes_both_screen_and_window_shares() {
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        sharing_daemon(root.into());
        return;
    }
    for host_lost in [false, true] {
        stop_child(host_lost);
    }
}

fn stop_child(host_lost: bool) {
    let root = tempfile::tempdir().unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .arg("tray_stop_closes_both_screen_and_window_shares")
        .env_clear()
        .env(CHILD_ROOT, root.path());
    if let Some(paths) = std::env::var_os("LD_LIBRARY_PATH") {
        command.env("LD_LIBRARY_PATH", paths);
    }
    if host_lost {
        command.env("QOL_TRAY_STATE_SOCKET", root.path().join("state.sock"));
    }
    let (mut child, _tree) = qol_process::spawn_owned(command).unwrap();
    if !host_lost {
        eventually("the test process is sharing", || {
            root.path().join("ready").is_file()
        });
        qol_process::terminate_owned(&mut child, Duration::from_secs(3)).unwrap();
    }
    assert!(qol_process::wait_for_exit_or_terminate(&mut child, WAIT)
        .unwrap()
        .success());
    assert!(
        root.path().join("closed").is_file(),
        "host lost: {host_lost}"
    );
}

fn sharing_daemon(root: PathBuf) {
    let lifeline = std::env::var_os("QOL_TRAY_STATE_SOCKET")
        .map(|path| local_ipc::bind_listener(std::path::Path::new(&path)).unwrap());
    let config = DaemonConfig {
        socket: SocketSource::Path(root.join("daemon.sock")),
        support_replace_existing: false,
    };
    crate::app::run_daemon(&config, move |stopped| {
        let portal = portal();
        let serving = Serving {
            supervisor: portal.supervisor.clone(),
        };
        portal.frontend.ready(FIRST, "browser", 1);
        let screen = portal.streaming(FIRST, ASK, 42);
        portal.frontend.ready_for(SECOND, "browser", 2, 1);
        let started = portal.frontend.start(FRONTEND, SECOND, ASK_AGAIN);
        portal
            .picker
            .window(1)
            .choose(Pick::Chosen(Source::Window(77)));
        let window = portal.launcher.capture(1);
        window.node(43);
        assert_eq!(portal.frontend.response(started).0, SUCCESS);

        if let Some(listener) = lifeline {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = String::new();
            BufReader::new(&stream).read_line(&mut request).unwrap();
            let ack = serde_json::to_string(&SubscribeAck::Subscribed).unwrap();
            writeln!(stream, "{ack}").unwrap();
        } else {
            std::fs::write(root.join("ready"), []).unwrap();
        }
        assert_eq!(
            stopped.recv_timeout(WAIT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        drop(serving);
        assert!(portal.frontend.closed(FIRST, WAIT));
        assert!(portal.frontend.closed(SECOND, WAIT));
        assert!(screen.stopped() && window.stopped());
        assert!(portal.supervisor.create(FIRST, "browser").is_err());
        std::fs::write(root.join("closed"), []).unwrap();
    })
    .unwrap();
}
