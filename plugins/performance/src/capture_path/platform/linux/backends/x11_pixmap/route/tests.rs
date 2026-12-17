use std::cell::{Cell, RefCell};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use qol_host_session::SessionStore;

use super::host::{self, Host, Offer};
use super::plan::{self, PORTAL_NAME};
use super::record::Record;
use super::{
    apply_in, claimed_by, load, prepare, refusal_in, restore_in, run_steps, steps, take_ownership,
    verify_in, Context, Layout, BUS_NAME, DROPIN, OWNER_POLL, OWNER_WAIT, PROOF_OF_CONCEPT_DROPIN,
    ROUTE,
};
use crate::capture_path::{PathError, Refusal};

const DAEMON: u32 = 100;
const CRASHED: u32 = 200;
const SETTINGS: &str = "org.freedesktop.portal.Settings";
const FILE_CHOOSER: &str = "org.freedesktop.portal.FileChooser";
const SYSTEM_PORTALS: &str = "usr/share/xdg-desktop-portal/portals";
const CINNAMON_CONFIG: &str =
    "[preferred]\ndefault=xapp;gtk;\norg.freedesktop.impl.portal.Secret=gnome-keyring;\n";

#[derive(Debug, Clone, PartialEq, Eq)]
enum Call {
    Reload,
    Restart,
    HasOwner(String),
    Offered,
    Pause,
}

struct FakeHost {
    manager: String,
    unit: String,
    dropin: PathBuf,
    backend_owned: bool,
    routed_offer: Offer,
    routed: Cell<bool>,
    fail: RefCell<Option<Call>>,
    calls: RefCell<Vec<Call>>,
}

impl FakeHost {
    fn calls(&self) -> Vec<Call> {
        self.calls.borrow().clone()
    }

    fn forget_calls(&self) {
        self.calls.borrow_mut().clear();
    }

    fn record(&self, call: Call) {
        self.calls.borrow_mut().push(call);
    }
}

impl Host for FakeHost {
    fn manager_environment(&self) -> Result<String, String> {
        Ok(self.manager.clone())
    }

    fn frontend_environment(&self) -> Result<String, String> {
        Ok(self.unit.clone())
    }

    fn reload_manager(&self) -> Result<(), String> {
        self.record(Call::Reload);
        if *self.fail.borrow() == Some(Call::Reload) {
            return Err("reload failed".into());
        }
        Ok(())
    }

    fn restart_frontend(&self) -> Result<(), String> {
        self.record(Call::Restart);
        if *self.fail.borrow() == Some(Call::Restart) {
            return Err("restart failed".into());
        }
        self.routed.set(self.dropin.exists());
        Ok(())
    }

    fn has_owner(&self, bus_name: &str) -> Result<bool, String> {
        self.record(Call::HasOwner(bus_name.to_string()));
        Ok(bus_name != BUS_NAME || self.backend_owned)
    }

    fn offered(&self) -> Result<Offer, String> {
        self.record(Call::Offered);
        if self.routed.get() {
            return Ok(self.routed_offer.clone());
        }
        Ok(stock_offer())
    }

    fn pause(&self, _duration: Duration) {
        self.record(Call::Pause);
    }
}

fn stock_offer() -> Offer {
    Offer {
        interfaces: vec![SETTINGS.into(), FILE_CHOOSER.into()],
        cursor_modes: None,
        source_types: None,
    }
}

fn routed_offer() -> Offer {
    Offer {
        interfaces: vec![
            SETTINGS.into(),
            FILE_CHOOSER.into(),
            host::SCREENCAST.into(),
        ],
        cursor_modes: Some(3),
        source_types: Some(3),
    }
}

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(root: &Path) -> Self {
        let system = root.join(SYSTEM_PORTALS);
        fs::create_dir_all(&system).unwrap();
        for name in ["gtk.portal", "xapp.portal", "gnome-keyring.portal"] {
            fs::write(system.join(name), format!("[portal]\nDBusName={name}\n")).unwrap();
        }
        fs::write(
            root.join("usr/share/xdg-desktop-portal/x-cinnamon-portals.conf"),
            CINNAMON_CONFIG,
        )
        .unwrap();
        fs::create_dir_all(root.join("run")).unwrap();
        Self {
            root: root.to_path_buf(),
        }
    }

    fn runtime(&self) -> PathBuf {
        self.root.join("run")
    }

    fn layout(&self) -> Layout {
        let runtime = self.runtime();
        Layout {
            route: runtime.join("qol").join(ROUTE),
            dropin: runtime.join(DROPIN).join("qol.conf"),
            runtime,
            system_portals: self.root.join(SYSTEM_PORTALS),
            sysconf_config: self.root.join("etc/xdg-desktop-portal"),
            datadir_config: self.root.join("usr/share/xdg-desktop-portal"),
            proof_of_concept: self.root.join("home/.config").join(PROOF_OF_CONCEPT_DROPIN),
            lock: self.root.join("qol/route.lock"),
            home: Some(self.root.join("home").display().to_string()),
        }
    }

    fn manager(&self) -> String {
        format!(
            "HOME={}\nXDG_CURRENT_DESKTOP=X-Cinnamon\nXDG_CONFIG_DIRS={}\nXDG_DATA_DIRS={}\n",
            self.root.join("home").display(),
            self.root.join("etc/xdg").display(),
            self.root.join("usr/share").display(),
        )
    }

    fn host(&self) -> FakeHost {
        FakeHost {
            manager: self.manager(),
            unit: String::new(),
            dropin: self.layout().dropin,
            backend_owned: true,
            routed_offer: routed_offer(),
            routed: Cell::new(false),
            fail: RefCell::new(None),
            calls: RefCell::new(Vec::new()),
        }
    }

    fn context<'a>(&self, host: &'a FakeHost, pid: u32) -> Context<'a> {
        Context {
            layout: self.layout(),
            host,
            store: SessionStore::new(self.root.join("ledger")),
            pid,
        }
    }

    fn tree(&self) -> Vec<String> {
        let mut found = Vec::new();
        walk(&self.runtime(), &self.runtime(), &self.root, &mut found);
        found.sort();
        found
    }
}

fn walk(dir: &Path, base: &Path, root: &Path, found: &mut Vec<String>) {
    for item in fs::read_dir(dir).unwrap() {
        let path = item.unwrap().path();
        let name = path.strip_prefix(base).unwrap().display().to_string();
        let metadata = fs::symlink_metadata(&path).unwrap();
        if metadata.file_type().is_symlink() {
            let target = fs::read_link(&path).unwrap();
            let shown = target
                .strip_prefix(root)
                .unwrap_or(&target)
                .display()
                .to_string();
            found.push(format!("{name} -> {shown}"));
        } else if metadata.is_dir() {
            found.push(format!("{name}/"));
            walk(&path, base, root, found);
        } else {
            found.push(name);
        }
    }
}

fn applied_tree() -> Vec<String> {
    [
        "qol/",
        "qol/portals/",
        "qol/portals/gnome-keyring.portal -> usr/share/xdg-desktop-portal/portals/gnome-keyring.portal",
        "qol/portals/gtk.portal -> usr/share/xdg-desktop-portal/portals/gtk.portal",
        "qol/portals/portals.conf",
        "qol/portals/qol-performance.portal",
        "qol/portals/xapp.portal -> usr/share/xdg-desktop-portal/portals/xapp.portal",
        "systemd/",
        "systemd/user/",
        "systemd/user/xdg-desktop-portal.service.d/",
        "systemd/user/xdg-desktop-portal.service.d/qol.conf",
    ]
    .iter()
    .map(|line| line.replace("qol-performance.portal", &format!("{PORTAL_NAME}.portal")))
    .collect()
}

fn route_error(result: Result<(), PathError>) -> String {
    match result {
        Err(PathError::Route(reason)) => reason,
        other => panic!("expected a route error, got {other:?}"),
    }
}

#[test]
fn a_clean_apply_writes_the_route_and_restarts_the_frontend_after_the_backend() {
    let root = tempfile::tempdir().unwrap();
    let fixture = Fixture::new(root.path());
    let host = fixture.host();
    let context = fixture.context(&host, DAEMON);

    apply_in(&context).unwrap();

    let route = &context.layout.route;
    assert_eq!(fixture.tree(), applied_tree());
    assert_eq!(
        fs::read_to_string(route.join(format!("{PORTAL_NAME}.portal"))).unwrap(),
        plan::portal_text(BUS_NAME)
    );
    assert_eq!(
        fs::read_to_string(route.join("portals.conf")).unwrap(),
        format!("{CINNAMON_CONFIG}org.freedesktop.impl.portal.ScreenCast={PORTAL_NAME};\n")
    );
    assert_eq!(
        fs::read_to_string(&context.layout.dropin).unwrap(),
        plan::dropin_text(route)
    );
    assert_eq!(
        host.calls(),
        vec![
            Call::Offered,
            Call::Reload,
            Call::HasOwner(BUS_NAME.into()),
            Call::Restart,
            Call::HasOwner(host::FRONTEND_BUS.into()),
        ]
    );
    verify_in(&context).unwrap();
    assert_eq!(claimed_by(&context.store, DAEMON, |_| false), Ok(true));
}

#[test]
fn applying_again_writes_nothing_and_restarts_nothing() {
    let root = tempfile::tempdir().unwrap();
    let fixture = Fixture::new(root.path());
    let host = fixture.host();
    let context = fixture.context(&host, DAEMON);
    apply_in(&context).unwrap();
    let record = load(&context.store).unwrap();
    host.forget_calls();

    apply_in(&context).unwrap();

    assert_eq!(host.calls(), Vec::new());
    assert_eq!(fixture.tree(), applied_tree());
    assert_eq!(load(&context.store).unwrap(), record);
}

#[test]
fn a_route_left_for_running_apps_is_adopted_by_the_next_daemon_without_a_restart() {
    let root = tempfile::tempdir().unwrap();
    let fixture = Fixture::new(root.path());
    let host = fixture.host();
    apply_in(&fixture.context(&host, CRASHED)).unwrap();
    host.forget_calls();
    let next = fixture.context(&host, DAEMON);

    apply_in(&next).unwrap();

    assert_eq!(host.calls(), Vec::new());
    assert_eq!(fixture.tree(), applied_tree());
    assert_eq!(
        load(&next.store).unwrap().map(|record| record.owner_pid),
        Some(DAEMON)
    );
    verify_in(&next).unwrap();
}

#[test]
fn a_crash_after_any_step_of_apply_is_recovered_by_restore() {
    let total = {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let host = fixture.host();
        let context = fixture.context(&host, CRASHED);
        let manager = host::parse_environment(&fixture.manager());
        steps(&prepare(&context, &manager).unwrap()).len()
    };
    for crash_after in 0..=total {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let host = fixture.host();
        let crashed = fixture.context(&host, CRASHED);
        let manager = host::parse_environment(&fixture.manager());
        let record = prepare(&crashed, &manager).unwrap();
        run_steps(&crashed, &record, crash_after).unwrap();
        host.forget_calls();

        let next = fixture.context(&host, DAEMON);
        restore_in(&next).unwrap();

        assert_eq!(
            fixture.tree(),
            Vec::<String>::new(),
            "crash after {crash_after}"
        );
        assert_eq!(
            load(&next.store).unwrap(),
            None,
            "crash after {crash_after}"
        );
        let expected = if crash_after > 1 {
            vec![Call::Reload, Call::Restart]
        } else {
            Vec::new()
        };
        assert_eq!(host.calls(), expected, "crash after {crash_after}");
    }
}

#[test]
fn a_crash_after_any_step_of_apply_is_recovered_by_the_next_apply() {
    let total = {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let host = fixture.host();
        let context = fixture.context(&host, CRASHED);
        let manager = host::parse_environment(&fixture.manager());
        steps(&prepare(&context, &manager).unwrap()).len()
    };
    for crash_after in 0..=total {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let host = fixture.host();
        let crashed = fixture.context(&host, CRASHED);
        let manager = host::parse_environment(&fixture.manager());
        let record = prepare(&crashed, &manager).unwrap();
        run_steps(&crashed, &record, crash_after).unwrap();

        let next = fixture.context(&host, DAEMON);
        apply_in(&next).unwrap();

        assert_eq!(fixture.tree(), applied_tree(), "crash after {crash_after}");
        let recovered = load(&next.store).unwrap().unwrap();
        assert!(recovered.complete, "crash after {crash_after}");
        assert_eq!(recovered.owner_pid, DAEMON, "crash after {crash_after}");
        verify_in(&next).unwrap();
    }
}

#[test]
fn failed_reload_or_restart_keeps_recovery_after_the_files_are_gone() {
    for failed in [Call::Reload, Call::Restart] {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let host = fixture.host();
        let context = fixture.context(&host, CRASHED);
        apply_in(&context).unwrap();
        host.forget_calls();
        *host.fail.borrow_mut() = Some(failed.clone());
        assert!(restore_in(&context).is_err());
        assert!(fixture.tree().is_empty());
        assert!(context.load().unwrap().unwrap().restoring);
        if failed == Call::Reload {
            assert_eq!(host.calls(), [Call::Reload]);
        }
        *host.fail.borrow_mut() = None;
        host.forget_calls();
        let next = fixture.context(&host, DAEMON);
        restore_in(&next).unwrap();
        assert_eq!(host.calls(), [Call::Reload, Call::Restart]);
        assert_eq!(next.load().unwrap(), None);
    }
}

#[test]
fn restore_spares_edited_and_foreign_files() {
    let root = tempfile::tempdir().unwrap();
    let fixture = Fixture::new(root.path());
    let host = fixture.host();
    let context = fixture.context(&host, DAEMON);
    apply_in(&context).unwrap();
    let route = context.layout.route.clone();
    let dropin_folder = context.layout.dropin.parent().unwrap().to_path_buf();
    fs::write(route.join("portals.conf"), "edited\n").unwrap();
    fs::write(route.join("notes.txt"), "foreign\n").unwrap();
    fs::remove_file(route.join("gtk.portal")).unwrap();
    std::os::unix::fs::symlink(
        root.path().join("elsewhere.portal"),
        route.join("gtk.portal"),
    )
    .unwrap();
    fs::write(dropin_folder.join("other.conf"), "[Service]\n").unwrap();
    host.forget_calls();

    restore_in(&context).unwrap();

    assert_eq!(
        fixture.tree(),
        vec![
            "qol/",
            "qol/portals/",
            "qol/portals/gtk.portal -> elsewhere.portal",
            "qol/portals/notes.txt",
            "qol/portals/portals.conf",
            "systemd/",
            "systemd/user/",
            "systemd/user/xdg-desktop-portal.service.d/",
            "systemd/user/xdg-desktop-portal.service.d/other.conf",
        ]
    );
    assert_eq!(
        fs::read_to_string(route.join("portals.conf")).unwrap(),
        "edited\n"
    );
    assert_eq!(
        fs::read_to_string(route.join("notes.txt")).unwrap(),
        "foreign\n"
    );
    assert_eq!(load(&context.store).unwrap(), None);
    assert_eq!(host.calls(), vec![Call::Reload, Call::Restart]);
}

#[test]
fn restore_leaves_folders_that_were_there_before() {
    let root = tempfile::tempdir().unwrap();
    let fixture = Fixture::new(root.path());
    let host = fixture.host();
    let context = fixture.context(&host, DAEMON);
    fs::create_dir_all(context.layout.dropin.parent().unwrap()).unwrap();

    apply_in(&context).unwrap();
    restore_in(&context).unwrap();

    assert_eq!(
        fixture.tree(),
        vec![
            "systemd/",
            "systemd/user/",
            "systemd/user/xdg-desktop-portal.service.d/",
        ]
    );
}

#[test]
fn apply_never_overwrites_a_file_it_did_not_write() {
    let root = tempfile::tempdir().unwrap();
    let fixture = Fixture::new(root.path());
    let host = fixture.host();
    let context = fixture.context(&host, DAEMON);
    let dropin = context.layout.dropin.clone();
    fs::create_dir_all(dropin.parent().unwrap()).unwrap();
    fs::write(&dropin, "[Service]\nforeign\n").unwrap();

    let reason = route_error(apply_in(&context));

    assert!(reason.contains(&dropin.display().to_string()), "{reason}");
    assert_eq!(fs::read_to_string(&dropin).unwrap(), "[Service]\nforeign\n");
    assert_eq!(
        fixture.tree(),
        vec![
            "systemd/",
            "systemd/user/",
            "systemd/user/xdg-desktop-portal.service.d/",
            "systemd/user/xdg-desktop-portal.service.d/qol.conf",
        ]
    );
    assert_eq!(load(&context.store).unwrap(), None);
    assert_eq!(host.calls(), Vec::new());
}

#[test]
fn a_failed_verification_takes_the_route_away_at_once() {
    let without = |name: &str| {
        let mut offer = routed_offer();
        offer.interfaces.retain(|interface| interface != name);
        offer
    };
    let with = |cursor_modes: Option<u32>, source_types: Option<u32>| Offer {
        cursor_modes,
        source_types,
        ..routed_offer()
    };
    let cases = [
        (without(host::SCREENCAST), "does not offer ScreenCast"),
        (with(Some(1), Some(3)), "cursor modes 1, not 3"),
        (with(Some(7), Some(3)), "cursor modes 7, not 3"),
        (with(None, Some(3)), "cursor modes none, not 3"),
        (with(Some(3), Some(1)), "source types 1, not 3"),
        (with(Some(3), Some(2)), "source types 2, not 3"),
        (with(Some(3), Some(7)), "source types 7, not 3"),
        (with(Some(3), None), "source types none, not 3"),
        (without(FILE_CHOOSER), FILE_CHOOSER),
    ];
    for (offer, words) in cases {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let host = FakeHost {
            routed_offer: offer.clone(),
            ..fixture.host()
        };
        let context = fixture.context(&host, DAEMON);
        apply_in(&context).unwrap();
        host.forget_calls();

        let reason = route_error(verify_in(&context));

        assert!(reason.contains(words), "offer: {offer:?} reason: {reason}");
        assert!(
            reason.contains("taken away again"),
            "offer: {offer:?} reason: {reason}"
        );
        assert_eq!(fixture.tree(), Vec::<String>::new(), "offer: {offer:?}");
        assert_eq!(load(&context.store).unwrap(), None, "offer: {offer:?}");
        assert_eq!(
            host.calls(),
            vec![Call::Offered, Call::Reload, Call::Restart],
            "offer: {offer:?}"
        );
    }
}

#[test]
fn verify_refuses_a_route_that_is_not_in_place() {
    let root = tempfile::tempdir().unwrap();
    let fixture = Fixture::new(root.path());
    let host = fixture.host();
    let context = fixture.context(&host, DAEMON);

    let reason = route_error(verify_in(&context));

    assert!(reason.contains("not in place"), "{reason}");
    assert_eq!(host.calls(), Vec::new());
}

#[test]
fn the_frontend_restarts_only_once_the_backend_owns_its_name() {
    let root = tempfile::tempdir().unwrap();
    let fixture = Fixture::new(root.path());
    let host = FakeHost {
        backend_owned: false,
        ..fixture.host()
    };
    let context = fixture.context(&host, DAEMON);

    let reason = route_error(apply_in(&context));

    let attempts = usize::try_from(OWNER_WAIT.as_millis() / OWNER_POLL.as_millis()).unwrap();
    let calls = host.calls();
    assert!(reason.contains(BUS_NAME), "{reason}");
    assert!(reason.contains("taken away again"), "{reason}");
    assert_eq!(calls.iter().filter(|c| **c == Call::Restart).count(), 1);
    assert_eq!(
        calls.iter().filter(|call| **call == Call::Pause).count(),
        attempts
    );
    assert_eq!(
        calls
            .iter()
            .filter(|call| **call == Call::HasOwner(BUS_NAME.into()))
            .count(),
        attempts
    );
    assert_eq!(calls[calls.len() - 2..], [Call::Reload, Call::Restart]);
    assert_eq!(fixture.tree(), Vec::<String>::new());
    assert_eq!(load(&context.store).unwrap(), None);
}

#[test]
fn a_second_daemon_cannot_take_the_route_from_the_first() {
    let root = tempfile::tempdir().unwrap();
    let lock = root.path().join("qol/route.lock");
    let first = qol_sync::Mutex::new(None);
    let second = qol_sync::Mutex::new(None);

    assert_eq!(take_ownership(&first, &lock), Ok(()));
    assert_eq!(take_ownership(&first, &lock), Ok(()));
    assert_eq!(
        take_ownership(&second, &lock),
        Err(PathError::Refused(Refusal::Owned))
    );

    *first.lock() = None;
    assert_eq!(take_ownership(&second, &lock), Ok(()));
}

#[test]
fn the_path_is_claimed_only_by_a_complete_route_of_a_live_owner() {
    let root = tempfile::tempdir().unwrap();
    let store = SessionStore::new(root.path().join("ledger"));
    let records = store.owner_store(crate::PLUGIN_ID);
    assert_eq!(claimed_by(&store, DAEMON, |_| true), Ok(false));

    let cases = [
        (Record::new(DAEMON, Vec::new(), Vec::new()), false, false),
        (Record::new(DAEMON, Vec::new(), Vec::new()), true, false),
        (
            Record::new(DAEMON, Vec::new(), Vec::new()).completed(),
            false,
            true,
        ),
        (
            Record::new(CRASHED, Vec::new(), Vec::new()).completed(),
            false,
            false,
        ),
        (
            Record::new(CRASHED, Vec::new(), Vec::new()).completed(),
            true,
            true,
        ),
    ];
    for (record, others_alive, claimed) in cases {
        records.write(&record).unwrap();
        let alive: fn(u32) -> bool = if others_alive { |_| true } else { |_| false };
        assert_eq!(
            claimed_by(&store, DAEMON, alive),
            Ok(claimed),
            "record: {record:?} others alive: {others_alive}"
        );
    }
}

#[derive(Debug, Clone, Copy)]
enum UnitEnvironment {
    Empty,
    Text(&'static str),
    OwnRoute,
}

#[test]
fn claiming_is_refused_beside_another_portal_folder_or_the_proof_of_concept() {
    let cases = [
        (false, "", UnitEnvironment::Empty, None),
        (
            false,
            "XDG_DESKTOP_PORTAL_DIR=/a/b\n",
            UnitEnvironment::Empty,
            Some(Refusal::PortalDirSet("/a/b".into())),
        ),
        (
            false,
            "",
            UnitEnvironment::Text("A=1 XDG_DESKTOP_PORTAL_DIR=/c/d"),
            Some(Refusal::PortalDirSet("/c/d".into())),
        ),
        (false, "", UnitEnvironment::OwnRoute, None),
        (true, "", UnitEnvironment::Empty, None),
        (
            true,
            "XDG_DESKTOP_PORTAL_DIR=/a/b\n",
            UnitEnvironment::Text("XDG_DESKTOP_PORTAL_DIR=/c/d"),
            None,
        ),
    ];
    for (proof_of_concept, manager_extra, unit, expected) in cases {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let unit_text = match unit {
            UnitEnvironment::Empty => String::new(),
            UnitEnvironment::Text(text) => text.to_string(),
            UnitEnvironment::OwnRoute => format!(
                "XDG_DESKTOP_PORTAL_DIR={}",
                fixture.layout().route.display()
            ),
        };
        let host = FakeHost {
            manager: format!("{}{manager_extra}", fixture.manager()),
            unit: unit_text,
            ..fixture.host()
        };
        let context = fixture.context(&host, DAEMON);
        let poc = context.layout.proof_of_concept.clone();
        let expected = if proof_of_concept {
            fs::create_dir_all(poc.parent().unwrap()).unwrap();
            fs::write(&poc, "[Service]\n").unwrap();
            Some(Refusal::ProofOfConcept(poc))
        } else {
            expected
        };

        assert_eq!(
            refusal_in(&context),
            Ok(expected.clone()),
            "manager: {manager_extra:?} unit: {unit:?}"
        );
        assert_eq!(fixture.tree(), Vec::<String>::new(), "unit: {unit:?}");
    }
}
