use super::super::*;
use crate::platform::build_for_this_os;
use std::fs;

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
const BRANCH: &str = "feat/demo";
const PLUGIN: &str = "qol-demo";

struct Fake {
    number: u64,
    tray: bool,
}

impl Source for Fake {
    fn pull_request(&self, _number: u64) -> Result<PullRequest> {
        Ok(PullRequest {
            head_sha: HEAD.into(),
            head_branch: BRANCH.into(),
            from_fork: false,
        })
    }

    fn live_test_runs(&self, _pull: &PullRequest) -> Result<Vec<Run>> {
        Ok(vec![Run {
            id: 7,
            status: "completed".into(),
            conclusion: "success".into(),
            head_branch: BRANCH.into(),
            url: "https://example.invalid/7".into(),
        }])
    }

    fn job_succeeded(&self, _run: &Run, _job: &str) -> Result<bool> {
        Ok(true)
    }

    fn download(&self, _run: &Run, _artifact: &str, dir: &Path) -> Result<()> {
        let build = build_for_this_os();
        let tag = format!("{PLUGIN}-v1.1.0");
        let file = format!("{PLUGIN}-build");
        let manifest = serde_json::json!({
            "schema": 1,
            "pull_request": self.number,
            "head_sha": HEAD,
            "target": build.target,
            "plugins": [{
                "id": PLUGIN,
                "version": "1.1.0",
                "tag": tag,
                "file": file,
                "bin_name": PLUGIN
            }],
            "tray": if self.tray { TRAY_BINARY } else { "" }
        });
        fs::write(dir.join("manifest.json"), manifest.to_string())?;
        let plugins = dir.join("plugins").join(&tag);
        fs::create_dir_all(&plugins)?;
        fs::copy(std::env::current_exe()?, plugins.join(&file))?;
        if self.tray {
            fs::create_dir_all(dir.join("tray"))?;
            fs::copy(std::env::current_exe()?, dir.join("tray").join(TRAY_BINARY))?;
        }
        Ok(())
    }

    fn open_pulls(&self, _job: &str) -> Result<Vec<OpenPull>> {
        Ok(Vec::new())
    }
}

#[derive(Default)]
struct Recorder {
    lines: Vec<String>,
    events: Vec<String>,
    record_at: Option<PathBuf>,
    caught_up: Vec<Vec<String>>,
    replaced: Vec<Vec<String>>,
    hand_over_fails: bool,
    tray_already_runs: bool,
    reloads: bool,
    fail_reload: bool,
    reloaded: Vec<String>,
}

impl Host for Recorder {
    fn say(&mut self, line: &str) {
        self.lines.push(line.to_string());
    }

    fn run_tray(&mut self, binary: &Path) -> Result<String> {
        let saved = self
            .record_at
            .as_deref()
            .filter(|path| path.is_file())
            .map(|path| State::load(path).unwrap())
            .map(|state| (state.tray.is_some(), state.installed_tray.is_some()));
        self.events
            .push(format!("run {} saved={saved:?}", binary.display()));
        Ok("runs".into())
    }

    fn put_back_tray(
        &mut self,
        try_binary: &Path,
        installed: &Path,
        settle: &mut dyn FnMut() -> Result<()>,
    ) -> Result<TrayBack> {
        settle()?;
        if self.hand_over_fails {
            anyhow::bail!("the installed tray did not start");
        }
        self.events.push(format!(
            "put back {} for {}",
            installed.display(),
            try_binary.display()
        ));
        Ok(TrayBack {
            said: "back".into(),
            started: !self.tray_already_runs,
        })
    }

    fn running_install(&self, _downloads: &Path) -> Result<Option<PathBuf>> {
        Ok(Some(PathBuf::from("/installed/qol-tray")))
    }

    fn tray_build_runs(&self, _try_binary: &Path) -> Result<bool> {
        Ok(!self.tray_already_runs)
    }

    fn catch_up(&mut self, put_back: &[String]) {
        self.caught_up.push(put_back.to_vec());
    }

    fn plugins_replaced(&mut self, plugin_ids: &[String]) {
        self.replaced.push(plugin_ids.to_vec());
    }

    fn reload_plugin(&mut self, id: &str) -> Result<bool> {
        if self.fail_reload {
            anyhow::bail!("plugin refused to load");
        }
        self.reloaded.push(id.to_string());
        Ok(self.reloads)
    }
}

struct Machine {
    _root: tempfile::TempDir,
    places: Places,
    plugin: PathBuf,
}

fn machine() -> Machine {
    let root = tempfile::tempdir().unwrap();
    let places = Places::under(
        &root.path().join("config"),
        &root.path().join("data"),
        &root.path().join("cache"),
    );
    let plugin = places.plugins.join(PLUGIN).join(PLUGIN);
    fs::create_dir_all(plugin.parent().unwrap()).unwrap();
    fs::write(&plugin, b"installed").unwrap();
    Machine {
        _root: root,
        places,
        plugin,
    }
}

fn tried(number: u64, keep_tray: bool) -> Try {
    Try { number, keep_tray }
}

#[test]
fn a_plugin_build_is_swapped_in_and_off_puts_the_installed_one_back() {
    let at = machine();
    let mut host = Recorder::default();
    let fake = Fake {
        number: 412,
        tray: false,
    };
    let outcome = try_build(
        &fake,
        &mut host,
        tried(412, true),
        build_for_this_os(),
        &at.places,
    )
    .unwrap();
    assert_eq!(outcome, Tried::Installed);
    assert_ne!(fs::read(&at.plugin).unwrap(), b"installed");
    let record = State::load(&at.places.state).unwrap();
    assert_eq!(record.pull_request, Some(412));
    assert_eq!(record.tray, None);
    assert!(host.lines[0].starts_with("pull request #412 at 012345678"));
    assert!(host.events.is_empty(), "{:?}", host.events);

    let put_back = turn_off(&mut host, &at.places).unwrap();
    assert_eq!(put_back, [PLUGIN]);
    assert_eq!(fs::read(&at.plugin).unwrap(), b"installed");
    assert!(!at.places.state.exists());
    assert_eq!(
        turn_off(&mut host, &at.places).unwrap(),
        Vec::<String>::new()
    );
    assert_eq!(
        host.lines.last().unwrap(),
        "no pull request build is installed"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn a_tray_build_is_recorded_before_the_tray_hands_over_and_cleared_before_it_comes_back() {
    let at = machine();
    let mut host = Recorder {
        record_at: Some(at.places.state.clone()),
        ..Recorder::default()
    };
    let fake = Fake {
        number: 412,
        tray: true,
    };
    let refused = try_build(
        &fake,
        &mut host,
        tried(412, true),
        build_for_this_os(),
        &at.places,
    )
    .unwrap_err();
    assert_eq!(
        refused.downcast_ref::<RestartsTray>(),
        Some(&RestartsTray::Carries(412))
    );
    try_build(
        &fake,
        &mut host,
        tried(412, false),
        build_for_this_os(),
        &at.places,
    )
    .unwrap();
    assert_eq!(host.events.len(), 1);
    assert!(
        host.events[0].ends_with("saved=Some((true, true))"),
        "{:?}",
        host.events
    );
    let record = State::load(&at.places.state).unwrap();
    assert_eq!(
        record.installed_tray,
        Some(PathBuf::from("/installed/qol-tray"))
    );
    assert!(host
        .lines
        .iter()
        .any(|line| line.ends_with("installed; the tray build starts it")));

    let put_back = turn_off(&mut host, &at.places).unwrap();
    assert_eq!(put_back, [PLUGIN, TRAY_BINARY]);
    assert!(host.events[1].starts_with("put back /installed/qol-tray"));
    assert!(!at.places.state.exists());
}

#[cfg(target_os = "linux")]
#[test]
fn a_plugin_only_build_after_a_tray_build_brings_the_installed_tray_back_and_keeps_its_plugins() {
    let at = machine();
    let mut host = Recorder::default();
    let build = build_for_this_os();
    let with_tray = Fake {
        number: 412,
        tray: true,
    };
    try_build(&with_tray, &mut host, tried(412, false), build, &at.places).unwrap();
    let plugins_only = Fake {
        number: 413,
        tray: false,
    };
    let refused = try_build(
        &plugins_only,
        &mut host,
        tried(413, true),
        build,
        &at.places,
    )
    .unwrap_err();
    assert_eq!(
        refused.downcast_ref::<RestartsTray>(),
        Some(&RestartsTray::Running {
            tried: 413,
            running: 412
        })
    );
    try_build(
        &plugins_only,
        &mut host,
        tried(413, false),
        build,
        &at.places,
    )
    .unwrap();
    let record = State::load(&at.places.state).unwrap();
    assert_eq!(record.pull_request, Some(413));
    assert_eq!(record.tray, None);
    assert_eq!(record.installed_tray, None);
    assert_eq!(record.plugins.len(), 1);
    assert!(record.is_active());
    assert!(host.events[1].starts_with("put back /installed/qol-tray"));
    assert_eq!(host.caught_up, [Vec::<String>::new()]);
    assert!(host
        .lines
        .iter()
        .any(|line| line.ends_with("installed; the installed tray starts it")));
}

#[cfg(target_os = "linux")]
#[test]
fn plugins_are_restarted_when_putting_the_tray_back_started_none() {
    let at = machine();
    let mut host = Recorder {
        tray_already_runs: true,
        ..Recorder::default()
    };
    let build = build_for_this_os();
    let with_tray = Fake {
        number: 412,
        tray: true,
    };
    try_build(&with_tray, &mut host, tried(412, false), build, &at.places).unwrap();
    let plugins_only = Fake {
        number: 413,
        tray: false,
    };
    try_build(
        &plugins_only,
        &mut host,
        tried(413, false),
        build,
        &at.places,
    )
    .unwrap();
    let restarted = format!("  {PLUGIN}: installed; no daemon was running");
    assert_eq!(
        host.lines.iter().filter(|line| **line == restarted).count(),
        1,
        "{:?}",
        host.lines
    );

    try_build(&with_tray, &mut host, tried(412, false), build, &at.places).unwrap();
    host.lines.clear();
    turn_off(&mut host, &at.places).unwrap();
    assert!(host.lines.contains(&restarted), "{:?}", host.lines);
}

#[cfg(target_os = "linux")]
#[test]
fn a_kept_tray_after_a_reboot_is_refused_only_by_a_build_that_carries_one() {
    let at = machine();
    let mut host = Recorder::default();
    let build = build_for_this_os();
    let with_tray = Fake {
        number: 412,
        tray: true,
    };
    try_build(&with_tray, &mut host, tried(412, false), build, &at.places).unwrap();
    host.tray_already_runs = true;
    let refused =
        try_build(&with_tray, &mut host, tried(412, true), build, &at.places).unwrap_err();
    assert_eq!(
        refused.downcast_ref::<RestartsTray>(),
        Some(&RestartsTray::Carries(412))
    );
    let plugins_only = Fake {
        number: 413,
        tray: false,
    };
    try_build(
        &plugins_only,
        &mut host,
        tried(413, true),
        build,
        &at.places,
    )
    .unwrap();
    let record = State::load(&at.places.state).unwrap();
    assert_eq!(record.pull_request, Some(413));
    assert_eq!(record.tray, None);
    assert_eq!(record.installed_tray, None);
    assert_eq!(record.plugins.len(), 1);
    assert_eq!(host.events.len(), 2, "{:?}", host.events);
    assert!(host.events[1].starts_with("put back /installed/qol-tray"));
    let restarted = format!("  {PLUGIN}: installed; no daemon was running");
    assert!(host.lines.contains(&restarted), "{:?}", host.lines);
}

#[cfg(target_os = "linux")]
#[test]
fn a_switch_from_a_plugin_only_build_restarts_what_it_put_back_before_a_tray_build() {
    let at = machine();
    let mut host = Recorder::default();
    let build = build_for_this_os();
    let plugins_only = Fake {
        number: 412,
        tray: false,
    };
    try_build(
        &plugins_only,
        &mut host,
        tried(412, true),
        build,
        &at.places,
    )
    .unwrap();
    let with_tray = Fake {
        number: 413,
        tray: true,
    };
    try_build(&with_tray, &mut host, tried(413, false), build, &at.places).unwrap();
    assert!(
        host.lines.contains(&format!(
            "  {PLUGIN}: put back; installed; no daemon was running"
        )),
        "{:?}",
        host.lines
    );
}

#[cfg(target_os = "linux")]
#[test]
fn a_failed_hand_over_keeps_the_record_so_off_can_run_again() {
    let at = machine();
    let mut host = Recorder::default();
    let build = build_for_this_os();
    let with_tray = Fake {
        number: 412,
        tray: true,
    };
    try_build(&with_tray, &mut host, tried(412, false), build, &at.places).unwrap();
    host.hand_over_fails = true;
    let error = format!("{:#}", turn_off(&mut host, &at.places).unwrap_err());
    assert!(error.contains("did not start"), "{error}");
    let kept = State::load(&at.places.state).unwrap();
    assert_eq!(kept.pull_request, Some(412));
    assert!(kept.tray.is_some());
    assert!(kept.plugins.is_empty());

    host.hand_over_fails = false;
    turn_off(&mut host, &at.places).unwrap();
    assert!(!at.places.state.exists());
}

#[cfg(target_os = "linux")]
#[test]
fn a_failed_hand_over_after_a_plugin_only_build_keeps_the_tray_build_recorded() {
    let at = machine();
    let mut host = Recorder::default();
    let build = build_for_this_os();
    let with_tray = Fake {
        number: 412,
        tray: true,
    };
    try_build(&with_tray, &mut host, tried(412, false), build, &at.places).unwrap();
    host.hand_over_fails = true;
    let plugins_only = Fake {
        number: 413,
        tray: false,
    };
    try_build(
        &plugins_only,
        &mut host,
        tried(413, false),
        build,
        &at.places,
    )
    .unwrap_err();
    let kept = State::load(&at.places.state).unwrap();
    assert_eq!(kept.pull_request, Some(413));
    assert!(kept.tray.is_some());
    assert!(kept.installed_tray.is_some());
    assert_eq!(kept.plugins.len(), 1);

    host.hand_over_fails = false;
    assert_eq!(
        turn_off(&mut host, &at.places).unwrap(),
        [PLUGIN, TRAY_BINARY]
    );
    assert!(!at.places.state.exists());
}

#[test]
fn a_new_build_of_the_tried_pull_request_puts_back_the_plugins_it_no_longer_changes() {
    let at = machine();
    let mut host = Recorder::default();
    let build = build_for_this_os();
    let fake = Fake {
        number: 412,
        tray: false,
    };
    try_build(&fake, &mut host, tried(412, true), build, &at.places).unwrap();
    let gone = at.places.plugins.join("qol-gone").join("qol-gone");
    let backup = at.places.backup_for("qol-gone", "qol-gone");
    for (path, text) in [(&gone, "tried"), (&backup, "installed")] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let mut record = State::load(&at.places.state).unwrap();
    record.plugins.insert(
        0,
        install::Swapped {
            id: "qol-gone".into(),
            target: gone.clone(),
            backup,
            kind: install::SwapKind::Replaced,
        },
    );
    record.save(&at.places.state).unwrap();

    try_build(&fake, &mut host, tried(412, true), build, &at.places).unwrap();
    assert_eq!(fs::read(&gone).unwrap(), b"installed");
    assert_ne!(fs::read(&at.plugin).unwrap(), b"installed");
    let record = State::load(&at.places.state).unwrap();
    let ids: Vec<_> = record
        .plugins
        .iter()
        .map(|swapped| swapped.id.as_str())
        .collect();
    assert_eq!(ids, [PLUGIN]);
    assert_eq!(host.caught_up, [vec!["qol-gone".to_string()]]);
    assert!(host
        .lines
        .iter()
        .any(|line| line == "putting back the plugins #412's new build no longer changes"));

    assert_eq!(turn_off(&mut host, &at.places).unwrap(), [PLUGIN]);
    assert_eq!(fs::read(&at.plugin).unwrap(), b"installed");
}

struct Building;

impl Source for Building {
    fn pull_request(&self, number: u64) -> Result<PullRequest> {
        Fake {
            number,
            tray: false,
        }
        .pull_request(number)
    }

    fn live_test_runs(&self, _pull: &PullRequest) -> Result<Vec<Run>> {
        Ok(vec![Run {
            id: 8,
            status: "in_progress".into(),
            conclusion: String::new(),
            head_branch: BRANCH.into(),
            url: "https://example.invalid/8".into(),
        }])
    }

    fn job_succeeded(&self, _run: &Run, _job: &str) -> Result<bool> {
        Ok(false)
    }

    fn download(&self, _run: &Run, _artifact: &str, _dir: &Path) -> Result<()> {
        anyhow::bail!("nothing is built yet")
    }

    fn open_pulls(&self, _job: &str) -> Result<Vec<OpenPull>> {
        Ok(Vec::new())
    }
}

#[test]
fn a_newer_build_is_a_moved_head_whose_live_test_built_this_machine() {
    let build = build_for_this_os();
    let built = Fake {
        number: 412,
        tray: false,
    };
    let cases: [(&str, &dyn Source, &str, Option<&str>); 3] = [
        ("the tried head is the newest", &built, HEAD, None),
        ("the head moved and is built", &built, "0ld", Some(HEAD)),
        ("the head moved and still builds", &Building, "0ld", None),
    ];
    for (case, source, tried_head, expected) in cases {
        assert_eq!(
            newer_build(source, build, 412, tried_head)
                .unwrap()
                .as_deref(),
            expected,
            "case: {case}"
        );
    }
}

#[test]
fn plugins_replaced_notifies_the_host_only_when_the_tray_stays_running() {
    let build = build_for_this_os();
    let at = machine();
    let mut host = Recorder::default();
    let plugin_only = Fake {
        number: 412,
        tray: false,
    };
    try_build(
        &plugin_only,
        &mut host,
        tried(412, false),
        build,
        &at.places,
    )
    .unwrap();
    assert_eq!(host.replaced, vec![vec![PLUGIN.to_string()]]);

    turn_off(&mut host, &at.places).unwrap();
    assert_eq!(
        host.replaced,
        vec![vec![PLUGIN.to_string()], vec![PLUGIN.to_string()]]
    );

    #[cfg(target_os = "linux")]
    {
        host.replaced.clear();
        let with_tray = Fake {
            number: 413,
            tray: true,
        };
        try_build(&with_tray, &mut host, tried(413, false), build, &at.places).unwrap();
        assert!(host.replaced.is_empty());

        turn_off(&mut host, &at.places).unwrap();
        assert!(host.replaced.is_empty());
    }
}

const NEW: &str = "qol-new";
const NEW_LINE: &str = "  qol-new 0.1.0: installed as a new plugin; ";

struct Adds {
    tray: bool,
    plugin_toml: bool,
}

impl Source for Adds {
    fn pull_request(&self, number: u64) -> Result<PullRequest> {
        Fake {
            number,
            tray: self.tray,
        }
        .pull_request(number)
    }

    fn live_test_runs(&self, pull: &PullRequest) -> Result<Vec<Run>> {
        Fake {
            number: 412,
            tray: self.tray,
        }
        .live_test_runs(pull)
    }

    fn job_succeeded(&self, _run: &Run, _job: &str) -> Result<bool> {
        Ok(true)
    }

    fn download(&self, run: &Run, artifact: &str, dir: &Path) -> Result<()> {
        Fake {
            number: 412,
            tray: self.tray,
        }
        .download(run, artifact, dir)?;
        let path = dir.join("manifest.json");
        let mut manifest: serde_json::Value = serde_json::from_str(&fs::read_to_string(&path)?)?;
        let tag = format!("{NEW}-v0.1.0");
        let file = format!("{NEW}-build");
        let mut entry = serde_json::json!({
            "id": NEW,
            "version": "0.1.0",
            "tag": tag,
            "file": file,
            "bin_name": NEW,
            "contract_files": ["qol-config.toml"]
        });
        if self.plugin_toml {
            entry["plugin_toml"] = true.into();
        }
        manifest["plugins"]
            .as_array_mut()
            .context("the fake manifest has no plugins")?
            .push(entry);
        fs::write(&path, manifest.to_string())?;
        let build = dir.join("plugins").join(&tag);
        fs::create_dir_all(&build)?;
        fs::copy(std::env::current_exe()?, build.join(&file))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(build.join(&file), fs::Permissions::from_mode(0o775))?;
        }
        fs::write(build.join("plugin.toml"), "[plugin]\nid = \"qol-new\"\n")?;
        fs::write(build.join("qol-config.toml"), "page")?;
        Ok(())
    }

    fn open_pulls(&self, _job: &str) -> Result<Vec<OpenPull>> {
        Ok(Vec::new())
    }
}

fn listing(at: &Machine) -> PathBuf {
    let config = at.places.plugins.parent().unwrap().to_path_buf();
    qol_dev_build::registry::save_registry(&config, &qol_dev_build::registry::Registry::default())
        .unwrap();
    config
}

fn listed(config: &Path) -> Vec<String> {
    qol_dev_build::registry::load_registry(config)
        .unwrap()
        .entries
        .into_iter()
        .map(|entry| entry.id)
        .collect()
}

fn new_folder(at: &Machine) -> PathBuf {
    at.places.plugins.join(NEW)
}

fn try_adding(at: &Machine, host: &mut Recorder, plugin_toml: bool) -> Tried {
    try_build(
        &Adds {
            plugin_toml,
            tray: false,
        },
        host,
        tried(412, true),
        build_for_this_os(),
        &at.places,
    )
    .unwrap()
}

#[cfg(target_os = "linux")]
#[test]
fn an_added_plugin_and_tray_are_restored_together_and_legacy_off_cannot_consume_the_record() {
    #[derive(serde::Deserialize)]
    struct LegacyRecord {
        #[serde(rename = "plugins")]
        _plugins: Vec<LegacyPlugin>,
    }
    #[derive(serde::Deserialize)]
    struct LegacyPlugin {
        #[serde(rename = "backup")]
        _backup: PathBuf,
    }

    let at = machine();
    let config = listing(&at);
    let mut host = Recorder::default();
    let source = Adds {
        plugin_toml: true,
        tray: true,
    };
    try_build(
        &source,
        &mut host,
        tried(412, false),
        build_for_this_os(),
        &at.places,
    )
    .unwrap();
    let record = fs::read(&at.places.state).unwrap();
    assert!(serde_json::from_slice::<LegacyRecord>(&record).is_err());
    assert!(State::load(&at.places.state).unwrap().tray.is_some());
    assert_eq!(listed(&config), [NEW]);
    assert_eq!(
        turn_off(&mut host, &at.places).unwrap(),
        [PLUGIN, TRAY_BINARY]
    );
    assert!(!new_folder(&at).exists());
    assert!(listed(&config).is_empty());
    assert!(!at.places.state.exists());
}

#[test]
fn a_plugin_the_pull_request_adds_is_installed_and_off_removes_only_its_files() {
    let at = machine();
    let config = listing(&at);
    let neighbour = at.places.plugins.join("notes.txt");
    fs::write(&neighbour, b"mine").unwrap();
    let mut host = Recorder::default();
    assert_eq!(try_adding(&at, &mut host, true), Tried::Installed);

    let folder = new_folder(&at);
    let mut names: Vec<_> = fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["plugin.toml", "qol-config.toml", NEW]);
    assert_eq!(
        fs::read_to_string(folder.join("qol-config.toml")).unwrap(),
        "page"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(folder.join(NEW)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755, "{mode:o}");
    }
    assert_eq!(listed(&config), [NEW]);
    let record = State::load(&at.places.state).unwrap();
    let kinds: Vec<_> = record
        .plugins
        .iter()
        .map(|swapped| (swapped.id.as_str(), swapped.kind))
        .collect();
    assert_eq!(
        kinds,
        [
            (PLUGIN, install::SwapKind::Replaced),
            (NEW, install::SwapKind::Added)
        ]
    );
    let installed = format!("{NEW_LINE}{RESTART_TO_START}");
    assert!(host.lines.contains(&installed), "{:?}", host.lines);
    assert_eq!(host.reloaded, [NEW]);

    host.lines.clear();
    assert_eq!(turn_off(&mut host, &at.places).unwrap(), [PLUGIN]);
    assert!(!folder.exists());
    assert!(!at.places.plugins.join(format!(".pr-try-{NEW}")).exists());
    assert_eq!(listed(&config), Vec::<String>::new());
    assert_eq!(fs::read(&at.plugin).unwrap(), b"installed");
    assert_eq!(fs::read(&neighbour).unwrap(), b"mine");
    assert!(!at.places.state.exists());
    let removed = format!("  {NEW}: removed; {RESTART_TO_STOP}");
    assert!(host.lines.contains(&removed), "{:?}", host.lines);
}

#[test]
fn a_reload_failure_is_reported_and_off_can_still_clean_up() {
    let at = machine();
    let config = listing(&at);
    let mut host = Recorder {
        fail_reload: true,
        ..Recorder::default()
    };
    let source = Adds {
        plugin_toml: true,
        tray: false,
    };
    let error = try_build(
        &source,
        &mut host,
        tried(412, true),
        build_for_this_os(),
        &at.places,
    )
    .unwrap_err();
    assert!(error.to_string().contains("could not load"));
    host.fail_reload = false;
    turn_off(&mut host, &at.places).unwrap();
    assert!(listed(&config).is_empty());
    assert!(!new_folder(&at).exists());
}

#[test]
fn a_tray_that_reloads_starts_and_stops_the_added_plugin() {
    let at = machine();
    listing(&at);
    let mut host = Recorder {
        reloads: true,
        ..Recorder::default()
    };
    try_adding(&at, &mut host, true);
    turn_off(&mut host, &at.places).unwrap();
    assert_eq!(host.reloaded, [NEW, NEW]);
    for line in [
        format!("{NEW_LINE}{TRAY_STARTED_IT}"),
        format!("  {NEW}: removed; {TRAY_STOPPED_IT}"),
    ] {
        assert!(host.lines.contains(&line), "{line}: {:?}", host.lines);
    }
}

type SkippedCase = (&'static str, bool, fn(&Machine), &'static str);

#[test]
fn a_plugin_that_cannot_be_added_is_skipped_and_nothing_of_it_is_written() {
    let cases: [SkippedCase; 5] = [
        (
            "a build from before plugin.toml travelled",
            false,
            |at| {
                listing(at);
            },
            "not installed here, skipped",
        ),
        (
            "a folder without its binary",
            true,
            |at| {
                listing(at);
                fs::create_dir_all(new_folder(at)).unwrap();
            },
            "its folder here holds no build of it, skipped",
        ),
        (
            "a tray that never listed its plugins",
            true,
            |_| {},
            "the tray has not listed its plugins here yet, skipped",
        ),
        (
            "a plugin listed from another folder",
            true,
            |at| {
                let config = listing(at);
                plugin_list::add(&config, NEW, Path::new("/src/qol-new")).unwrap();
            },
            "listed from another folder here, skipped",
        ),
        (
            "an unreadable plugin list",
            true,
            |at| {
                let config = listing(at);
                fs::write(config.join("plugin-registry.json"), "not json").unwrap();
            },
            "the tray's plugin list is unreadable, skipped",
        ),
    ];
    for (case, plugin_toml, arrange, reason) in cases {
        let at = machine();
        arrange(&at);
        let before = fs::read_dir(&at.places.plugins).unwrap().count();
        let mut host = Recorder::default();
        assert_eq!(
            try_adding(&at, &mut host, plugin_toml),
            Tried::Installed,
            "case: {case}"
        );
        let skipped = format!("  {NEW}: {reason}");
        assert!(
            host.lines.contains(&skipped),
            "case: {case} {:?}",
            host.lines
        );
        assert_eq!(
            fs::read_dir(&at.places.plugins).unwrap().count(),
            before,
            "case: {case}"
        );
        let ids: Vec<_> = State::load(&at.places.state)
            .unwrap()
            .plugins
            .into_iter()
            .map(|swapped| swapped.id)
            .collect();
        assert_eq!(ids, [PLUGIN], "case: {case}");
        assert!(host.reloaded.is_empty(), "case: {case}");
    }
}

#[test]
fn a_new_build_reinstalls_an_added_plugin_and_one_that_drops_it_removes_it() {
    let at = machine();
    let config = listing(&at);
    let mut host = Recorder::default();
    try_adding(&at, &mut host, true);
    fs::write(new_folder(&at).join("qol-config.toml"), "edited").unwrap();
    try_adding(&at, &mut host, true);
    assert_eq!(
        fs::read_to_string(new_folder(&at).join("qol-config.toml")).unwrap(),
        "page"
    );
    assert_eq!(State::load(&at.places.state).unwrap().plugins.len(), 2);
    assert_eq!(listed(&config), [NEW]);

    let without = Fake {
        number: 412,
        tray: false,
    };
    try_build(
        &without,
        &mut host,
        tried(412, true),
        build_for_this_os(),
        &at.places,
    )
    .unwrap();
    assert!(!new_folder(&at).exists());
    assert_eq!(listed(&config), Vec::<String>::new());
    let ids: Vec<_> = State::load(&at.places.state)
        .unwrap()
        .plugins
        .into_iter()
        .map(|swapped| swapped.id)
        .collect();
    assert_eq!(ids, [PLUGIN]);
    assert!(host
        .lines
        .contains(&format!("  {NEW}: removed; {RESTART_TO_STOP}")));
}

type CrashStep = (&'static str, fn(&Machine, &Path));

#[test]
fn off_after_a_crash_at_any_install_step_removes_what_the_step_left() {
    let steps: [CrashStep; 4] = [
        ("recorded, nothing written", |_, _| {}),
        ("staged", |at, _| {
            let staging = at.places.plugins.join(format!(".pr-try-{NEW}"));
            fs::create_dir_all(&staging).unwrap();
            fs::write(staging.join(NEW), b"half").unwrap();
        }),
        ("moved into place", |at, _| {
            fs::create_dir_all(new_folder(at)).unwrap();
            fs::write(new_folder(at).join(NEW), b"build").unwrap();
        }),
        ("listed", |at, config| {
            fs::create_dir_all(new_folder(at)).unwrap();
            fs::write(new_folder(at).join(NEW), b"build").unwrap();
            plugin_list::add(config, NEW, &new_folder(at)).unwrap();
        }),
    ];
    for (step, arrange) in steps {
        let at = machine();
        let config = listing(&at);
        State {
            pull_request: Some(412),
            head_sha: Some(HEAD.into()),
            plugins: vec![install::Swapped {
                id: NEW.into(),
                target: new_folder(&at).join(NEW),
                backup: at.places.backup_for(NEW, NEW),
                kind: install::SwapKind::Added,
            }],
            ..State::default()
        }
        .save(&at.places.state)
        .unwrap();
        arrange(&at, &config);
        let mut host = Recorder::default();
        assert_eq!(
            turn_off(&mut host, &at.places).unwrap(),
            Vec::<String>::new(),
            "step: {step}"
        );
        let left: Vec<_> = fs::read_dir(&at.places.plugins)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(left, [PLUGIN], "step: {step}");
        assert_eq!(listed(&config), Vec::<String>::new(), "step: {step}");
        assert!(!at.places.state.exists(), "step: {step}");
    }
}

#[test]
fn off_with_an_unreadable_plugin_list_still_removes_the_added_plugin_and_puts_back_the_rest() {
    let at = machine();
    let config = listing(&at);
    let mut host = Recorder::default();
    try_adding(&at, &mut host, true);
    fs::write(config.join("plugin-registry.json"), "not json").unwrap();
    host.lines.clear();
    assert_eq!(turn_off(&mut host, &at.places).unwrap(), [PLUGIN]);
    assert!(!new_folder(&at).exists());
    assert_eq!(fs::read(&at.plugin).unwrap(), b"installed");
    assert!(!at.places.state.exists());
    let kept = format!("  {NEW}: its entry stays in the tray's plugin list");
    assert!(
        host.lines.iter().any(|line| line.starts_with(&kept)),
        "{:?}",
        host.lines
    );
    assert!(host
        .lines
        .contains(&format!("  {NEW}: removed; {RESTART_TO_STOP}")));
}

#[test]
fn a_new_build_without_plugin_toml_removes_the_added_plugin_and_tries_the_rest() {
    let at = machine();
    let config = listing(&at);
    let mut host = Recorder::default();
    try_adding(&at, &mut host, true);
    host.lines.clear();
    assert_eq!(try_adding(&at, &mut host, false), Tried::Installed);
    assert!(!new_folder(&at).exists());
    assert_eq!(listed(&config), Vec::<String>::new());
    let ids: Vec<_> = State::load(&at.places.state)
        .unwrap()
        .plugins
        .into_iter()
        .map(|swapped| swapped.id)
        .collect();
    assert_eq!(ids, [PLUGIN]);
    assert_ne!(fs::read(&at.plugin).unwrap(), b"installed");
    for line in [
        format!("  {NEW}: the new build carries no plugin.toml"),
        format!("  {NEW}: removed; {RESTART_TO_STOP}"),
    ] {
        assert!(host.lines.contains(&line), "{line}: {:?}", host.lines);
    }
}
