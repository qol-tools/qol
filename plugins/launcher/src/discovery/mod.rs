mod content;
pub mod details;
pub mod entry_store;
mod file_cache;
mod file_scan;
mod legacy_store;
mod platform;
pub mod search;
#[cfg(debug_assertions)]
mod trace;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub use qol_apps::AppEntry;
use qol_plugin_api::launcher_actions::{self, ActionEntry};
use qol_plugin_api::launcher_flows::{self, FlowEntry};
use qol_runtime::protocol::{RuntimeEvent, RuntimeEventKind};
use qol_runtime::PlatformStateClient;
use qol_sync::Mutex;
use qol_watch::{WatchNotice, WatchRoot};

use details::AppFace;
use platform::AppRoot;

enum WatchSignal {
    FsPaths(Vec<PathBuf>),
    FsFailed(String),
    Listening,
    HostHint(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
}

pub struct PreloadedEntries {
    pub app_entries: Arc<Vec<AppEntry>>,
    pub app_faces: Arc<HashMap<PathBuf, AppFace>>,
    pub file_entries: Arc<Vec<FileEntry>>,
    pub flow_entries: Arc<Vec<FlowEntry>>,
    pub action_entries: Arc<Vec<ActionEntry>>,
}

impl PreloadedEntries {
    pub fn empty() -> Self {
        Self {
            app_entries: Arc::new(Vec::new()),
            app_faces: Arc::new(HashMap::new()),
            file_entries: Arc::new(Vec::new()),
            flow_entries: Arc::new(Vec::new()),
            action_entries: Arc::new(Vec::new()),
        }
    }
}

pub struct SharedEntryState {
    pub entries: Arc<PreloadedEntries>,
    pub loaded_once: bool,
}

impl SharedEntryState {
    pub fn pending() -> Self {
        Self {
            entries: Arc::new(PreloadedEntries::empty()),
            loaded_once: false,
        }
    }
}

pub type SharedEntries = Arc<Mutex<SharedEntryState>>;

pub(crate) struct DiscoveryPaths {
    pub(crate) application_roots: Vec<PathBuf>,
    pub(crate) file_roots: Vec<PathBuf>,
    pub(crate) cache: Option<PathBuf>,
}

pub(crate) fn paths(extra_file_scan_roots: Vec<PathBuf>) -> DiscoveryPaths {
    DiscoveryPaths {
        application_roots: platform::app_roots()
            .into_iter()
            .map(|root| root.path)
            .collect(),
        file_roots: configured_file_roots(extra_file_scan_roots),
        cache: file_cache::cache_path(),
    }
}

pub fn recent_files() -> Vec<PathBuf> {
    platform::recent_files(entry_store::RECENT_LIMIT)
}

pub fn load_file_entries(extra_file_scan_roots: Vec<PathBuf>) -> Vec<FileEntry> {
    let roots = configured_file_roots(extra_file_scan_roots);
    load_file_entries_from_roots(&roots)
}

fn load_flow_entries() -> Vec<FlowEntry> {
    let Some(path) = launcher_flows::flows_path() else {
        return Vec::new();
    };
    launcher_flows::read_flows(&path)
}

fn load_action_entries() -> Vec<ActionEntry> {
    let Some(path) = launcher_actions::actions_path() else {
        return Vec::new();
    };
    let mut entries = launcher_actions::read_actions(&path);
    entries.retain(|entry| entry.plugin_id != crate::PLUGIN_ID);
    entries
}

fn load_file_entries_from_roots(roots: &[PathBuf]) -> Vec<FileEntry> {
    if let Some(entries) = file_cache::load(roots) {
        return entries;
    }
    let entries = file_scan::scan_files(roots.to_vec());
    file_cache::store(roots, &entries);
    entries
}

fn configured_file_roots(extra_file_scan_roots: Vec<PathBuf>) -> Vec<PathBuf> {
    merge_file_roots(platform::file_watch_roots(), extra_file_scan_roots)
}

pub(crate) fn merge_file_roots(
    mut default_roots: Vec<PathBuf>,
    extra_roots: Vec<PathBuf>,
) -> Vec<PathBuf> {
    default_roots.extend(extra_roots);
    default_roots.sort();
    default_roots.dedup();
    default_roots
}

const DEBOUNCE: Duration = Duration::from_secs(2);
const RECV_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_PENDING: Duration = Duration::from_secs(10);

#[derive(Default)]
struct AppCache {
    by_root: HashMap<PathBuf, Vec<AppEntry>>,
    faces: HashMap<PathBuf, AppFace>,
}

impl AppCache {
    fn rescan(&mut self, root: &AppRoot, changed: &HashSet<PathBuf>) {
        self.by_root
            .insert(root.path.clone(), platform::scan_root(root));
        let live: HashSet<&PathBuf> = self.by_root.values().flatten().map(|e| &e.path).collect();
        self.faces.retain(|path, _| {
            live.contains(path) && !changed.iter().any(|stale| path.starts_with(stale))
        });
    }

    fn fill_faces(&mut self) -> bool {
        let missing: Vec<&AppEntry> = self
            .by_root
            .values()
            .flatten()
            .filter(|entry| !self.faces.contains_key(&entry.path))
            .collect();
        let found: Vec<(PathBuf, AppFace)> = missing
            .into_iter()
            .map(|entry| (entry.path.clone(), details::app_face(entry)))
            .collect();
        let filled = !found.is_empty();
        self.faces.extend(found);
        filled
    }

    fn rescan_all(&mut self, roots: &[AppRoot]) {
        for root in roots {
            self.rescan(root, &HashSet::from([root.path.clone()]));
        }
    }

    fn snapshot(&self) -> Vec<AppEntry> {
        let mut entries: Vec<AppEntry> = self
            .by_root
            .values()
            .flat_map(|v| v.iter().cloned())
            .collect();
        entries.sort_by_key(|e| e.name.to_lowercase());
        entries.dedup_by(|a, b| a.name.to_lowercase() == b.name.to_lowercase());
        entries
    }
}

fn publish(
    entries: &SharedEntries,
    published: &std::sync::mpsc::Sender<Arc<PreloadedEntries>>,
    cache: &AppCache,
    file_entries: &Arc<Vec<FileEntry>>,
    flow_entries: &Arc<Vec<FlowEntry>>,
    action_entries: &Arc<Vec<ActionEntry>>,
) {
    let apps = cache.snapshot();
    let faces = apps
        .iter()
        .filter_map(|entry| Some((entry.path.clone(), cache.faces.get(&entry.path)?.clone())))
        .collect();
    let fresh = Arc::new(PreloadedEntries {
        app_entries: Arc::new(apps),
        app_faces: Arc::new(faces),
        file_entries: file_entries.clone(),
        flow_entries: flow_entries.clone(),
        action_entries: action_entries.clone(),
    });
    {
        let mut guard = entries.lock();
        guard.entries = fresh.clone();
        guard.loaded_once = true;
    }
    let _ = published.send(fresh);
}

fn find_containing_root<'a>(path: &Path, roots: &'a [AppRoot]) -> Option<&'a AppRoot> {
    roots
        .iter()
        .filter(|r| path.starts_with(&r.path))
        .max_by_key(|r| r.path.as_os_str().len())
}

fn find_containing_file_root<'a>(path: &Path, roots: &'a [PathBuf]) -> Option<&'a PathBuf> {
    roots
        .iter()
        .filter(|root| path.starts_with(root))
        .max_by_key(|root| root.as_os_str().len())
}

fn spawn_host_subscriber(tx: std::sync::mpsc::Sender<WatchSignal>) {
    std::thread::spawn(move || {
        let client = PlatformStateClient::from_env();
        let subscription = client.subscribe(vec![RuntimeEventKind::LauncherAppsSynced]);
        if tx.send(WatchSignal::Listening).is_err() {
            return;
        }
        let Some(mut sub) = subscription else {
            log::warn!("index: host subscribe failed; running on fs watcher only");
            return;
        };
        log::debug!("index: subscribed to LauncherAppsSynced");
        while let Some(event) = sub.next_event() {
            if let RuntimeEvent::LauncherAppsSynced { dir } = event {
                if tx.send(WatchSignal::HostHint(dir)).is_err() {
                    break;
                }
            }
        }
    });
}

pub(crate) fn start(
    entries: SharedEntries,
    published: std::sync::mpsc::Sender<Arc<PreloadedEntries>>,
    extra_file_scan_roots: Vec<PathBuf>,
) {
    std::thread::spawn(move || {
        let roots = platform::app_roots();
        let file_roots = configured_file_roots(extra_file_scan_roots);
        let mut cache = AppCache::default();
        cache.rescan_all(&roots);
        let mut file_entries = Arc::new(load_file_entries_from_roots(&file_roots));
        let mut flow_entries = Arc::new(load_flow_entries());
        let mut action_entries = Arc::new(load_action_entries());
        publish(
            &entries,
            &published,
            &cache,
            &file_entries,
            &flow_entries,
            &action_entries,
        );
        log::debug!("index: initial load complete ({} roots)", roots.len());
        if cache.fill_faces() {
            publish(
                &entries,
                &published,
                &cache,
                &file_entries,
                &flow_entries,
                &action_entries,
            );
        }

        if roots.is_empty() && file_roots.iter().all(|root| !root.is_dir()) {
            log::info!("index: no watch roots, exiting watcher thread");
            return;
        }

        let (tx, rx) = std::sync::mpsc::channel::<WatchSignal>();
        let fs_tx = tx.clone();
        let mut watch_roots = roots
            .iter()
            .map(platform::app_watch_root)
            .collect::<Vec<_>>();
        watch_roots.extend(
            file_roots
                .iter()
                .filter(|root| root.is_dir())
                .map(WatchRoot::deep),
        );
        let watcher = match qol_watch::watch(&watch_roots, move |notice| {
            let signal = match notice {
                WatchNotice::Changed(paths) => WatchSignal::FsPaths(paths),
                WatchNotice::Failed(error) => WatchSignal::FsFailed(error),
            };
            let _ = fs_tx.send(signal);
        }) {
            Ok(watcher) => watcher,
            Err(error) => {
                log::warn!("index: failed to create watcher: {error}");
                return;
            }
        };
        for rejected in watcher.rejected_roots() {
            log::warn!(
                "index: watch failed for {}: {}",
                rejected.path.display(),
                rejected.reason
            );
        }

        spawn_host_subscriber(tx);

        let mut dirty: HashMap<PathBuf, HashSet<PathBuf>> = HashMap::new();
        let mut dirty_files: HashSet<PathBuf> = HashSet::new();
        let mut pending_since: Option<Instant> = None;
        loop {
            let timeout = match pending_since {
                Some(since) => DEBOUNCE.min(MAX_PENDING.saturating_sub(since.elapsed())),
                None => RECV_TIMEOUT,
            };
            let timed_out = match rx.recv_timeout(timeout) {
                Ok(WatchSignal::FsPaths(paths)) => {
                    for path in &paths {
                        if let Some(root) = find_containing_root(path, &roots) {
                            if let Some(app) = platform::app_change(root, path) {
                                dirty.entry(root.path.clone()).or_default().insert(app);
                            }
                        }
                        if find_containing_file_root(path, &file_roots).is_some() {
                            dirty_files.insert(path.clone());
                        }
                    }
                    false
                }
                Ok(WatchSignal::FsFailed(e)) => {
                    log::warn!("index: watcher error: {e}");
                    false
                }
                Ok(WatchSignal::Listening) => {
                    flow_entries = Arc::new(load_flow_entries());
                    action_entries = Arc::new(load_action_entries());
                    publish(
                        &entries,
                        &published,
                        &cache,
                        &file_entries,
                        &flow_entries,
                        &action_entries,
                    );
                    for root in &roots {
                        dirty
                            .entry(root.path.clone())
                            .or_default()
                            .insert(root.path.clone());
                    }
                    false
                }
                Ok(WatchSignal::HostHint(dir)) => {
                    let fresh_flows = Arc::new(load_flow_entries());
                    let fresh_actions = Arc::new(load_action_entries());
                    let plugins_changed = fresh_flows.as_ref() != flow_entries.as_ref()
                        || fresh_actions.as_ref() != action_entries.as_ref();
                    flow_entries = fresh_flows;
                    action_entries = fresh_actions;
                    if let Some(root) = find_containing_root(&dir, &roots) {
                        dirty
                            .entry(root.path.clone())
                            .or_default()
                            .insert(root.path.clone());
                        log::debug!(
                            "index: host hint for {} -> rescan {}",
                            dir.display(),
                            root.path.display()
                        );
                    } else if plugins_changed {
                        publish(
                            &entries,
                            &published,
                            &cache,
                            &file_entries,
                            &flow_entries,
                            &action_entries,
                        );
                    } else {
                        log::warn!(
                            "index: host hint {} matches no root, ignoring",
                            dir.display()
                        );
                    }
                    false
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => true,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            };

            if dirty.is_empty() && dirty_files.is_empty() {
                pending_since = None;
                continue;
            }
            let since = *pending_since.get_or_insert_with(Instant::now);
            if !timed_out && since.elapsed() < MAX_PENDING {
                continue;
            }
            pending_since = None;

            let dirty_now: Vec<(PathBuf, HashSet<PathBuf>)> = dirty.drain().collect();
            for (dirty_path, changed) in &dirty_now {
                if let Some(root) = roots.iter().find(|r| r.path == *dirty_path) {
                    cache.rescan(root, changed);
                }
            }
            log::debug!(
                "index: rescanned {} root(s): {}",
                dirty_now.len(),
                dirty_now
                    .iter()
                    .map(|(root, changed)| format!(
                        "{} ({} changed)",
                        root.display(),
                        changed.len()
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            let mut publish_needed = !dirty_now.is_empty();
            cache.fill_faces();
            if !dirty_files.is_empty() {
                let changed_count = dirty_files.len();
                let refreshed = file_scan::refresh_files(&file_entries, &file_roots, &dirty_files);
                dirty_files.clear();
                let files_changed = file_entries.as_ref() != &refreshed;
                if files_changed {
                    file_entries = Arc::new(refreshed);
                    file_cache::store(&file_roots, &file_entries);
                    publish_needed = true;
                }
                qol_runtime::probe!(
                    "LAUNCHER_INDEX",
                    "kind=files paths={} entries={} outcome={}",
                    changed_count,
                    file_entries.len(),
                    if files_changed { "changed" } else { "noop" },
                );
                log::debug!(
                    "index: refreshed {changed_count} file path(s), {} entries, {}",
                    file_entries.len(),
                    if files_changed {
                        "changed"
                    } else {
                        "unchanged"
                    }
                );
            }
            if publish_needed {
                publish(
                    &entries,
                    &published,
                    &cache,
                    &file_entries,
                    &flow_entries,
                    &action_entries,
                );
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{file_cache::roots_fingerprint, merge_file_roots};
    use std::path::PathBuf;

    #[test]
    fn extra_file_roots_merge_deduplicate_sort_and_change_fingerprint() {
        let defaults = vec![PathBuf::from("/z/default"), PathBuf::from("/a/default")];
        let merged = merge_file_roots(
            defaults.clone(),
            vec![PathBuf::from("/m/extra"), PathBuf::from("/a/default")],
        );

        assert_eq!(
            merged,
            vec![
                PathBuf::from("/a/default"),
                PathBuf::from("/m/extra"),
                PathBuf::from("/z/default")
            ]
        );
        assert_ne!(roots_fingerprint(&defaults), roots_fingerprint(&merged));
    }

    #[test]
    fn empty_extra_file_roots_preserve_sorted_defaults() {
        let defaults = vec![PathBuf::from("/z/default"), PathBuf::from("/a/default")];

        assert_eq!(
            merge_file_roots(defaults, Vec::new()),
            vec![PathBuf::from("/a/default"), PathBuf::from("/z/default")]
        );
    }
}
