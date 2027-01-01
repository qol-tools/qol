use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use qol_process::{run_owned_with_output_timeout, BoundedCommandOutput};
use qol_terminal_sessions::cli::CliLaunchProgram;

const GROUPS: &str = "/sys/fs/cgroup";
const PROCESSES: &str = "cgroup.procs";
const LIMIT: &str = "cpu.max";
const UNLIMITED: &str = "max";
const AGENTS: &str = "agents.slice";
const NO_QUOTA: &str = "infinity";
const ANSWER_WAIT: Duration = Duration::from_secs(5);
const ANSWER_LIMIT: usize = 4096;
const JOIN_WAIT: Duration = Duration::from_secs(2);
const JOIN_POLL: Duration = Duration::from_millis(20);
const SLICE: &str = "qol-switchboard.slice";
const OWN_QUOTA: &str = "CPUQuota=100%";
const SEND_BACK_EVERY: Duration = Duration::from_millis(250);

pub struct OwnCores {
    limited: PathBuf,
}

impl OwnCores {
    pub fn beside_a_limit() -> Option<Self> {
        let groups = Path::new(GROUPS);
        let group = group_of("self")?;
        let limited = is_limited(&group, groups);
        if !limited && !agents_are_limited() {
            return None;
        }
        if !crate::cap::probe_scope(&scope_args()) {
            return None;
        }
        let limited = if limited {
            group
        } else {
            join_the_agents(&group, groups)?
        };
        Some(Self { limited })
    }

    pub fn wrap(&self, launch: &CliLaunchProgram) -> CliLaunchProgram {
        let mut args = scope_args();
        args.push("--".to_owned());
        args.push(launch.program.clone());
        args.extend(launch.args.iter().cloned());
        CliLaunchProgram {
            program: "systemd-run".to_owned(),
            args,
            env: launch.env.clone(),
        }
    }

    pub fn keep(self, pid: u32) -> Keeper {
        let (stop, stopped) = channel::<()>();
        let sender = std::thread::spawn(move || {
            let mut own = None;
            loop {
                let wait = stopped.recv_timeout(SEND_BACK_EVERY);
                own = own.or_else(|| group_of(&pid.to_string()).filter(|group| is_own(group)));
                if let Some(own) = &own {
                    send_back(own, &self.limited, pid);
                }
                if wait != Err(RecvTimeoutError::Timeout) {
                    return;
                }
            }
        });
        Keeper {
            stop: Some(stop),
            sender: Some(sender),
        }
    }
}

pub struct Keeper {
    stop: Option<Sender<()>>,
    sender: Option<JoinHandle<()>>,
}

impl Drop for Keeper {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(sender) = self.sender.take() {
            let _ = sender.join();
        }
    }
}

fn scope_args() -> Vec<String> {
    vec![
        "--user".to_owned(),
        "--scope".to_owned(),
        "--quiet".to_owned(),
        format!("--slice={SLICE}"),
        "-p".to_owned(),
        OWN_QUOTA.to_owned(),
    ]
}

fn join_the_agents(from: &Path, groups: &Path) -> Option<PathBuf> {
    let pid = std::process::id();
    let asked = answer("busctl", &join_args(pid)).is_some();
    let deadline = Instant::now() + JOIN_WAIT;
    while asked && Instant::now() < deadline {
        let joined = group_of("self").filter(|group| is_limited(group, groups));
        if joined.is_some() {
            return joined;
        }
        std::thread::sleep(JOIN_POLL);
    }
    go_back(from, pid);
    None
}

fn go_back(from: &Path, pid: u32) {
    if let Err(error) = std::fs::write(from.join(PROCESSES), pid.to_string()) {
        log::warn!("the switchboard may stay under the agents' CPU limit: {error}");
    }
}

fn agents_are_limited() -> bool {
    let show = [
        "--user",
        "show",
        AGENTS,
        "--value",
        "-p",
        "CPUQuotaPerSecUSec",
    ];
    answer("systemctl", &show.map(str::to_owned)).is_some_and(|shown| is_quota(&shown))
}

fn answer(program: &str, args: &[String]) -> Option<Vec<u8>> {
    let mut command = Command::new(program);
    command.args(args);
    match run_owned_with_output_timeout(command, ANSWER_WAIT, ANSWER_LIMIT) {
        Ok(BoundedCommandOutput::Completed(output)) if output.status.success() => {
            Some(output.stdout.into_bytes())
        }
        _ => None,
    }
}

fn is_quota(shown: &[u8]) -> bool {
    let shown = String::from_utf8_lossy(shown);
    let quota = shown.trim();
    !quota.is_empty() && quota != NO_QUOTA
}

fn join_args(pid: u32) -> Vec<String> {
    let scope = format!("qol-switchboard-launch-{pid}.scope");
    let pid = pid.to_string();
    [
        "--user",
        "call",
        "org.freedesktop.systemd1",
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
        "StartTransientUnit",
        "ssa(sv)a(sa(sv))",
        scope.as_str(),
        "fail",
        "2",
        "Slice",
        "s",
        AGENTS,
        "PIDs",
        "au",
        "1",
        pid.as_str(),
        "0",
    ]
    .map(str::to_owned)
    .to_vec()
}

fn group_of(process: &str) -> Option<PathBuf> {
    let text = std::fs::read_to_string(format!("/proc/{process}/cgroup")).ok()?;
    group_in(&text, Path::new(GROUPS))
}

fn group_in(text: &str, groups: &Path) -> Option<PathBuf> {
    let path = text.lines().find_map(|line| line.strip_prefix("0::/"))?;
    Some(groups.join(path))
}

fn is_own(group: &Path) -> bool {
    group.parent().is_some_and(|slice| slice.ends_with(SLICE))
}

fn is_limited(group: &Path, groups: &Path) -> bool {
    group
        .ancestors()
        .take_while(|ancestor| *ancestor != groups)
        .filter_map(|ancestor| std::fs::read_to_string(ancestor.join(LIMIT)).ok())
        .any(|limit| {
            limit
                .split_whitespace()
                .next()
                .is_some_and(|quota| quota != UNLIMITED)
        })
}

fn send_back(own: &Path, limited: &Path, stays: u32) {
    let Ok(processes) = std::fs::read_to_string(own.join(PROCESSES)) else {
        return;
    };
    let stays = stays.to_string();
    for process in processes.lines().filter(|process| *process != stays) {
        if let Err(error) = std::fs::write(limited.join(PROCESSES), process) {
            log::debug!("process {process} stays in the switchboard's own limit: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_on_the_group_or_on_any_group_above_it_counts() {
        let root = tempfile::tempdir().unwrap();
        let slice = root.path().join("agents.slice");
        let window = slice.join("window.scope");
        std::fs::create_dir_all(&window).unwrap();
        assert!(!is_limited(&window, root.path()));

        for (outer, inner, limited) in [
            ("max 100000\n", "max 100000\n", false),
            ("280000 100000\n", "max 100000\n", true),
            ("max 100000\n", "50000 100000\n", true),
        ] {
            std::fs::write(slice.join(LIMIT), outer).unwrap();
            std::fs::write(window.join(LIMIT), inner).unwrap();
            assert_eq!(is_limited(&window, root.path()), limited, "{outer} {inner}");
        }
    }

    #[test]
    fn only_a_slice_with_a_quota_limits_the_agents() {
        for (shown, limited) in [("2.800000s\n", true), ("infinity\n", false), ("\n", false)] {
            assert_eq!(is_quota(shown.as_bytes()), limited, "{shown:?}");
        }
    }

    #[test]
    fn the_launcher_joins_the_agents_in_a_scope_of_its_own() {
        let args = join_args(41);
        assert!(args.contains(&"qol-switchboard-launch-41.scope".to_owned()));
        assert!(args.ends_with(
            &["Slice", "s", "agents.slice", "PIDs", "au", "1", "41", "0"].map(str::to_owned)
        ));
    }

    #[test]
    fn a_launcher_that_could_not_join_returns_to_its_group() {
        let root = tempfile::tempdir().unwrap();
        go_back(root.path(), 41);
        assert_eq!(
            std::fs::read_to_string(root.path().join(PROCESSES)).unwrap(),
            "41"
        );
    }

    #[test]
    fn only_a_command_that_succeeds_answers() {
        for (script, expected) in [
            ("printf yes", Some(b"yes".to_vec())),
            ("printf no; exit 1", None),
        ] {
            let args = ["-c".to_owned(), script.to_owned()];
            assert_eq!(answer("sh", &args), expected, "{script}");
        }
        assert_eq!(answer("/nonexistent/program", &[]), None);
    }

    #[test]
    fn the_group_of_a_process_is_read_from_the_unified_line() {
        let groups = Path::new("/groups");
        assert_eq!(
            group_in("1:name=systemd:/old\n0::/a.slice/b.scope\n", groups),
            Some(PathBuf::from("/groups/a.slice/b.scope"))
        );
        assert_eq!(group_in("1:name=systemd:/old\n", groups), None);
    }

    #[test]
    fn only_a_scope_right_under_the_switchboard_slice_is_its_own() {
        assert!(is_own(Path::new(
            "/g/qol.slice/qol-switchboard.slice/run-1.scope"
        )));
        assert!(!is_own(Path::new("/g/agents.slice/kitty-1.scope")));
        assert!(!is_own(Path::new("/g/qol.slice/qol-switchboard.slice")));
    }

    #[test]
    fn everything_but_the_switchboard_goes_back_under_the_limit() {
        let root = tempfile::tempdir().unwrap();
        let own = root.path().join("own");
        let limited = root.path().join("limited");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(&limited).unwrap();

        std::fs::write(own.join(PROCESSES), "41\n").unwrap();
        send_back(&own, &limited, 41);
        assert!(!limited.join(PROCESSES).exists());

        std::fs::write(own.join(PROCESSES), "41\n412\n").unwrap();
        send_back(&own, &limited, 41);
        assert_eq!(
            std::fs::read_to_string(limited.join(PROCESSES)).unwrap(),
            "412"
        );
    }

    #[test]
    fn the_switchboard_starts_in_a_scope_with_one_core_of_its_own() {
        let own = OwnCores {
            limited: PathBuf::from("/g/agents.slice/kitty-1.scope"),
        };
        let mut launch = CliLaunchProgram::new("claude");
        launch.args = vec!["--model".to_owned(), "sonnet".to_owned()];
        launch.env = vec![("KEY".to_owned(), "value".to_owned())];

        let wrapped = own.wrap(&launch);

        assert_eq!(wrapped.program, "systemd-run");
        assert_eq!(
            wrapped.args.join(" "),
            "--user --scope --quiet --slice=qol-switchboard.slice -p CPUQuota=100% -- claude --model sonnet"
        );
        assert_eq!(wrapped.env, launch.env);
    }

    #[test]
    fn the_keeper_stops_when_it_is_dropped() {
        let own = OwnCores {
            limited: PathBuf::from("/nonexistent"),
        };
        drop(own.keep(std::process::id()));
    }
}
