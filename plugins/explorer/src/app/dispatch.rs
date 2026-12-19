use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command as Process, Stdio};
use std::sync::mpsc::{self, Sender};
use std::thread;

use super::daemon::{self, Command};
use super::route::{self, OpenPlan, Reload, Resident as State, Route, RESIDENT_COMMAND};
use super::wire::{self, Wire, READY};
use super::ENV_DISPATCHED;

const OPEN_COMMAND: &str = "open";
const SETTINGS_COMMAND: &str = "settings";

pub fn run() {
    qol_runtime::probe!("EXPLORER_DISPATCH", "start pid={}", std::process::id());
    let (tx, rx) = mpsc::channel();
    if !daemon::start_listener(tx.clone()) {
        qol_runtime::probe!("EXPLORER_DISPATCH", "exit reason=listener-unavailable");
        return;
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(error) => {
            log::error!(
                "Explorer does not know its own program path, so it cannot open windows: {error}"
            );
            daemon::cleanup();
            return;
        }
    };
    let mut dispatcher = Dispatcher::new(exe, crate::config::load().keep_ready, tx);
    dispatcher.reload(dispatcher.keep_ready);
    while let Ok(command) = rx.recv() {
        match command {
            Command::Open(path) => dispatcher.open(path),
            Command::Settings => dispatcher.cold(&[SETTINGS_COMMAND]),
            Command::Reload => dispatcher.reload(crate::config::load().keep_ready),
            Command::Theme(line) => dispatcher.theme(line),
            Command::ResidentReady(generation) => dispatcher.ready(generation),
            Command::ResidentGone(generation, status) => dispatcher.gone(generation, &status),
            Command::Kill => break,
        }
    }
    daemon::cleanup();
    qol_runtime::probe!("EXPLORER_DISPATCH", "exit reason=kill");
}

struct Resident {
    generation: u32,
    input: ChildStdin,
    ready: bool,
}

struct Dispatcher {
    exe: PathBuf,
    keep_ready: bool,
    resident: Option<Resident>,
    generation: u32,
    theme: Option<String>,
    events: Sender<Command>,
}

impl Dispatcher {
    fn new(exe: PathBuf, keep_ready: bool, events: Sender<Command>) -> Self {
        Self {
            exe,
            keep_ready,
            resident: None,
            generation: 0,
            theme: None,
            events,
        }
    }

    fn state(&self) -> State {
        match &self.resident {
            None => State::Absent,
            Some(resident) if resident.ready => State::Ready,
            Some(_) => State::Starting,
        }
    }

    fn open(&mut self, path: Option<PathBuf>) {
        let asked_ms = wire::now_ms();
        let OpenPlan { route, start } = route::plan_open(self.keep_ready, self.state());
        if start {
            self.start_resident();
        }
        let path_args: Vec<&Path> = path.as_deref().into_iter().collect();
        match route {
            Route::Forward => {
                let order = Wire::Open {
                    path: path.clone(),
                    asked_ms,
                };
                if !self.send(&order) {
                    log::warn!("the kept ready Explorer did not take a window, so it opens cold");
                    self.cold_open(&path_args);
                }
            }
            Route::ColdWhileStarting => {
                log::warn!("no kept ready Explorer is ready yet, so this window opens cold");
                self.cold_open(&path_args);
            }
            Route::Cold => self.cold_open(&path_args),
        }
    }

    fn cold_open(&self, path: &[&Path]) {
        let mut args = vec![Path::new(OPEN_COMMAND)];
        args.extend_from_slice(path);
        self.cold(&args);
    }

    fn cold<S: AsRef<std::ffi::OsStr>>(&self, args: &[S]) {
        let mut process = self.child_process();
        process
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        match process.spawn() {
            Ok(child) => {
                qol_runtime::probe!("EXPLORER_DISPATCH", "cold pid={}", child.id());
                reap(child);
            }
            Err(error) => log::error!("Explorer could not start a window: {error}"),
        }
    }

    fn reload(&mut self, keep_ready: bool) {
        self.keep_ready = keep_ready;
        let plan = route::plan_reload(keep_ready, self.state());
        qol_runtime::probe!(
            "EXPLORER_DISPATCH",
            "reload keep_ready={keep_ready} plan={plan:?}"
        );
        match plan {
            Reload::Start => self.start_resident(),
            Reload::Forward => {
                if !self.send(&Wire::Reload) {
                    log::warn!("the kept ready Explorer did not take a settings reload");
                }
            }
            Reload::Retire => self.retire(),
            Reload::Nothing => {}
        }
    }

    fn theme(&mut self, line: String) {
        if let Some(order) = Wire::theme(&line) {
            if self.resident.is_some() && !self.send(&order) {
                log::warn!("the kept ready Explorer did not take the theme");
            }
        }
        self.theme = Some(line);
    }

    fn ready(&mut self, generation: u32) {
        if let Some(resident) = self.resident.as_mut() {
            if resident.generation == generation {
                resident.ready = true;
                qol_runtime::probe!(
                    "EXPLORER_DISPATCH",
                    "resident ready generation={generation}"
                );
            }
        }
    }

    fn gone(&mut self, generation: u32, status: &str) {
        let Some(resident) = self.resident.as_ref() else {
            log::debug!("a retired kept ready Explorer ended: {status}");
            return;
        };
        if resident.generation != generation {
            log::debug!("a retired kept ready Explorer ended: {status}");
            return;
        }
        let was_ready = resident.ready;
        self.resident = None;
        if !route::restart_after_exit(self.keep_ready, was_ready) {
            log::error!(
                "the kept ready Explorer ended before it was ready ({status}); the next window starts it again"
            );
            return;
        }
        log::warn!("the kept ready Explorer ended ({status}), so it starts again");
        self.start_resident();
    }

    fn retire(&mut self) {
        let Some(mut resident) = self.resident.take() else {
            return;
        };
        log::info!("Keep Explorer ready is off, so the kept ready Explorer closes once its windows are closed");
        if let Err(error) = write_order(&mut resident.input, &Wire::Retire) {
            log::debug!("the kept ready Explorer had already ended: {error}");
        }
    }

    fn send(&mut self, order: &Wire) -> bool {
        let Some(resident) = self.resident.as_mut() else {
            return false;
        };
        match write_order(&mut resident.input, order) {
            Ok(()) => true,
            Err(error) => {
                log::warn!("the kept ready Explorer stopped reading orders: {error}");
                self.resident = None;
                false
            }
        }
    }

    fn start_resident(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let mut process = self.child_process();
        process
            .arg(RESIDENT_COMMAND)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut child = match process.spawn() {
            Ok(child) => child,
            Err(error) => {
                log::error!("Explorer could not start the kept ready Explorer: {error}");
                return;
            }
        };
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            log::error!("the kept ready Explorer started without its pipes");
            reap(child);
            return;
        };
        qol_runtime::probe!(
            "EXPLORER_DISPATCH",
            "resident start pid={} generation={generation}",
            child.id()
        );
        if let Err(error) = watch(child, output, generation, self.events.clone()) {
            log::error!("Explorer could not watch the kept ready Explorer: {error}");
            return;
        }
        self.resident = Some(Resident {
            generation,
            input,
            ready: false,
        });
        if let Some(theme) = self.theme.as_deref().and_then(Wire::theme) {
            if !self.send(&theme) {
                log::warn!("the kept ready Explorer did not take the theme");
            }
        }
    }

    fn child_process(&self) -> Process {
        child_process(&self.exe, self.theme.as_deref())
    }
}

pub(super) fn child_process(exe: &Path, theme: Option<&str>) -> Process {
    let mut process = Process::new(exe);
    qol_conventions::scrub_launched_child_env(&mut process);
    process.env(ENV_DISPATCHED, "1").stderr(Stdio::inherit());
    let Some((native, accent)) = theme.and_then(qol_plugin_daemon::daemon::theme_override_args)
    else {
        return process;
    };
    if let Some(native) = native {
        process.env(qol_conventions::ENV_THEME_NAME, native);
    }
    if let Some(accent) = accent {
        process.env(qol_conventions::ENV_THEME_ACCENT, accent);
    }
    process
}

fn write_order(input: &mut ChildStdin, order: &Wire) -> io::Result<()> {
    input.write_all(order.line().as_bytes())?;
    input.flush()
}

fn reap(mut child: Child) {
    let spawned = thread::Builder::new()
        .name("qol-explorer-reap".into())
        .spawn(move || {
            if let Err(error) = child.wait() {
                log::debug!("an Explorer window process could not be waited for: {error}");
            }
        });
    if let Err(error) = spawned {
        log::debug!("no thread waits for an Explorer window process: {error}");
    }
}

fn watch(
    mut child: Child,
    output: ChildStdout,
    generation: u32,
    events: Sender<Command>,
) -> io::Result<()> {
    thread::Builder::new()
        .name("qol-explorer-resident".into())
        .spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else {
                    break;
                };
                if line.trim() == READY && events.send(Command::ResidentReady(generation)).is_err()
                {
                    return;
                }
            }
            let status = match child.wait() {
                Ok(status) => status.to_string(),
                Err(error) => format!("not known: {error}"),
            };
            if events
                .send(Command::ResidentGone(generation, status))
                .is_err()
            {
                log::debug!("the Explorer dispatcher ended before its kept ready Explorer");
            }
        })
        .map(drop)
}
