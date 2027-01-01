use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use qol_window_state::{Reopen, WindowStateStore};
use serde::{Deserialize, Serialize};

use crate::plugins::action_executor::{self, ActionExecutionError};
use crate::plugins::SharedPluginManager;

const REOPEN_FILE: &str = ".reopen-windows.json";
const REOPEN_FRESH_FOR: Duration = Duration::from_secs(120);
const DAEMON_READY_TIMEOUT: Duration = Duration::from_secs(30);
const DAEMON_READY_POLL: Duration = Duration::from_millis(250);
const SETTINGS_READY_TIMEOUT: Duration = Duration::from_secs(30);
const SETTINGS_FALLBACK_PAGE: &str = "__core-plugins";
const SURVIVOR_GRACE: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct ReopenList {
    written_at_ms: u64,
    windows: Vec<Reopen>,
}

pub(crate) fn capture_before_restart() {
    let (Some(store), Ok(dir)) = (
        WindowStateStore::shared(),
        crate::paths::shared_config_dir(),
    ) else {
        return;
    };
    let windows = open_windows(&store, owner_runs);
    match write_list(&dir, &windows, now_ms()) {
        Ok(()) => log::info!(
            "[window-state] {} windows to reopen after restart",
            windows.len()
        ),
        Err(error) => log::warn!("[window-state] failed to record windows to reopen: {error}"),
    }
}

pub(crate) fn discard_reopen_list() {
    let Ok(dir) = crate::paths::shared_config_dir() else {
        return;
    };
    if let Err(error) = std::fs::remove_file(list_path(&dir)) {
        if error.kind() != io::ErrorKind::NotFound {
            log::warn!("[window-state] failed to discard the reopen list: {error}");
        }
    }
}

pub fn reopen_after_restart(
    plugin_manager: SharedPluginManager,
    start_page_took_settings: Receiver<bool>,
) {
    if crate::dev_generation::is_shadow() {
        return;
    }
    let Ok(dir) = crate::paths::shared_config_dir() else {
        return;
    };
    let windows = take_list(&dir, now_ms());
    if windows.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let store = WindowStateStore::shared();
        let still_open = |window: &Reopen| {
            store
                .as_ref()
                .is_some_and(|store| open_by_running_owner(store, window, owner_runs))
        };
        reopen_beside_start_page(windows, start_page_took_settings, still_open, |window| {
            reopen(&plugin_manager, window)
        });
    });
}

fn reopen_beside_start_page(
    windows: Vec<Reopen>,
    start_page_took_settings: Receiver<bool>,
    still_open: impl Fn(&Reopen) -> bool + Sync,
    reopen: impl Fn(Reopen) + Sync,
) {
    let (settings, others): (Vec<Reopen>, Vec<Reopen>) = windows
        .into_iter()
        .partition(|window| matches!(window, Reopen::Settings { .. }));
    std::thread::scope(|scope| {
        scope.spawn(|| reopen_once_closed(others, SURVIVOR_GRACE, &still_open, &reopen));
        if !start_page_took_settings.recv().unwrap_or(false) {
            reopen_once_closed(settings, SURVIVOR_GRACE, &still_open, &reopen);
        }
    });
}

fn owner_runs(pid: u32) -> bool {
    !qol_process::is_pid_gone(pid)
}

fn reopen_once_closed(
    windows: Vec<Reopen>,
    grace: Duration,
    still_open: impl Fn(&Reopen) -> bool,
    mut reopen: impl FnMut(Reopen),
) {
    let deadline = Instant::now() + grace;
    let mut waiting = windows;
    loop {
        let (open, closed): (Vec<Reopen>, Vec<Reopen>) =
            waiting.into_iter().partition(|window| still_open(window));
        closed.into_iter().for_each(&mut reopen);
        if open.is_empty() {
            return;
        }
        if Instant::now() >= deadline {
            for window in &open {
                log::info!("[window-state] {window:?} outlived the restart, so it is not reopened");
            }
            return;
        }
        waiting = open;
        std::thread::sleep(DAEMON_READY_POLL);
    }
}

fn open_by_running_owner(
    store: &WindowStateStore,
    window: &Reopen,
    owner_runs: impl Fn(u32) -> bool,
) -> bool {
    store.list().iter().any(|state| {
        state.open && state.reopen.as_ref() == Some(window) && owner_runs(state.owner_pid)
    })
}

fn reopen(plugin_manager: &SharedPluginManager, window: Reopen) {
    match window {
        Reopen::PluginAction { plugin, action } => {
            run_when_ready(plugin_manager, &plugin, &action);
        }
        Reopen::Settings { page } => {
            let _ = crate::settings_surface::wait_until_ready(SETTINGS_READY_TIMEOUT);
            let page = page.unwrap_or_else(|| SETTINGS_FALLBACK_PAGE.to_string());
            if let Err(error) = crate::settings_surface::request(&page) {
                log::warn!("[window-state] failed to reopen settings on {page}: {error:#}");
            }
        }
    }
}

fn run_when_ready(plugin_manager: &SharedPluginManager, plugin: &str, action: &str) {
    let deadline = std::time::Instant::now() + DAEMON_READY_TIMEOUT;
    loop {
        match action_executor::try_execute_action(plugin_manager, plugin, action) {
            Ok(()) => return,
            Err(ActionExecutionError::DaemonNotReady { .. })
                if std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(DAEMON_READY_POLL);
            }
            Err(error) => {
                log::warn!("[window-state] failed to reopen {plugin}::{action}: {error}");
                return;
            }
        }
    }
}

fn open_windows(store: &WindowStateStore, owner_alive: impl Fn(u32) -> bool) -> Vec<Reopen> {
    let mut windows = Vec::new();
    for state in store.list() {
        let Some(reopen) = state.reopen else {
            continue;
        };
        if state.open && owner_alive(state.owner_pid) && !windows.contains(&reopen) {
            windows.push(reopen);
        }
    }
    windows
}

fn list_path(dir: &Path) -> PathBuf {
    dir.join(REOPEN_FILE)
}

fn write_list(dir: &Path, windows: &[Reopen], now_ms: u64) -> io::Result<()> {
    let list = ReopenList {
        written_at_ms: now_ms,
        windows: windows.to_vec(),
    };
    let json = serde_json::to_vec(&list).map_err(io::Error::other)?;
    qol_fs::atomic_write_durable(&list_path(dir), &json)
}

fn take_list(dir: &Path, now_ms: u64) -> Vec<Reopen> {
    let path = list_path(dir);
    let Ok(bytes) = std::fs::read(&path) else {
        return Vec::new();
    };
    if let Err(error) = std::fs::remove_file(&path) {
        log::warn!("[window-state] failed to delete the reopen list: {error}");
        return Vec::new();
    }
    let Ok(list) = serde_json::from_slice::<ReopenList>(&bytes) else {
        return Vec::new();
    };
    let age = Duration::from_millis(now_ms.saturating_sub(list.written_at_ms));
    if age > REOPEN_FRESH_FOR {
        return Vec::new();
    }
    list.windows
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
