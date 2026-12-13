use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use qol_plugin_daemon::notification::{Notification, NotificationLayout, NotificationLevel};

use crate::apps::{self, AppRow, CensusError, CopyId, Evidence, Launch, RunningCopy};
use crate::host_change::{self, ChangeState};
use crate::start::{self, Notice};

use super::{actions, notices, settings, CLAIMED};

const SCAN_EVERY: Duration = Duration::from_secs(2);
const CLOSED_SHOWN_FOR: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Offer {
    TurnOn,
    Restart,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OpenOffer {
    key: String,
    app: &'static str,
    name: &'static str,
    pid: u32,
    started: u64,
}

pub(super) fn watch() {
    let spawned = thread::Builder::new()
        .name("performance-offers".into())
        .spawn(|| {
            let mut open = Vec::new();
            loop {
                scan(&mut open);
                thread::sleep(SCAN_EVERY);
            }
        });
    if let Err(error) = spawned {
        log::warn!("apps that start the old way are not noticed: {error}");
    }
}

fn scan(open: &mut Vec<OpenOffer>) {
    for toast in close_finished(open, still_runs, is_on) {
        notices::show(&toast);
    }
    if !CLAIMED.load(Ordering::SeqCst) || !settings::offers_enabled() {
        return;
    }
    match start::notices_after_claim() {
        Ok(due) => due.iter().for_each(|notice| announce(notice, open)),
        Err(error) => log::warn!("cannot tell which apps run outside the GPU path: {error}"),
    }
}

fn announce(notice: &Notice, open: &mut Vec<OpenOffer>) {
    match notice {
        Notice::RunningOutside { command, pid, .. } => offer_copy(command, *pid, open),
        Notice::ForeignShim { .. } | Notice::ShimsOffPath { .. } => {
            if let Some(toast) = notices::shim_toast(notice) {
                notices::show(&toast);
            }
        }
    }
}

fn offer_copy(command: &str, pid: u32, open: &mut Vec<OpenOffer>) {
    let Some(app) = apps::by_command(command).filter(|app| tells_about(app)) else {
        return;
    };
    let copies = match apps::running(app) {
        Ok(copies) => copies,
        Err(CensusError::Unsupported(why)) => {
            log::debug!("the running copies of {} are not listed: {why}", app.name);
            return;
        }
        Err(CensusError::Io(why)) => {
            log::warn!("cannot list the running copies of {}: {why}", app.name);
            return;
        }
    };
    let Some(copy) = copies
        .iter()
        .find(|copy| copy.id.pid == pid && lacks_path(&copy.launch, app))
    else {
        return;
    };
    let Some(offer) = offer_for(&host_change::state(app)) else {
        return;
    };
    notices::show(&offer_toast(app, offer));
    open.push(open_offer(app, copy));
}

fn open_offer(app: &AppRow, copy: &RunningCopy) -> OpenOffer {
    OpenOffer {
        key: offer_key(app),
        app: app.id,
        name: app.name,
        pid: copy.id.pid,
        started: copy.id.started,
    }
}

fn tells_about(app: &AppRow) -> bool {
    matches!(app.evidence, Evidence::Verified)
}

fn lacks_path(launch: &Launch, app: &AppRow) -> bool {
    app.paths.iter().any(|path| launch.lacks(*path))
}

fn offer_for(state: &ChangeState) -> Option<Offer> {
    match state {
        ChangeState::Off => Some(Offer::TurnOn),
        ChangeState::On => Some(Offer::Restart),
        ChangeState::Drifted(_) | ChangeState::Unavailable(_) => None,
    }
}

fn offer_key(app: &AppRow) -> String {
    format!("offer-{}", app.id)
}

fn offer_toast(app: &AppRow, offer: Offer) -> Notification {
    let name = app.name;
    match offer {
        Offer::TurnOn => Notification::new(
            format!("{name} can run much faster"),
            format!(
                "{name} started without qol's faster path, so sharing your screen from it is \
                 slow. Click here to turn the faster path on."
            ),
        )
        .level(NotificationLevel::Info)
        .layout(NotificationLayout::banner(None))
        .key(offer_key(app))
        .until_dismissed()
        .activate(actions::open_settings_request()),
        Offer::Restart => Notification::new(
            format!("{name} needs a restart"),
            format!(
                "qol's faster path is on, but this copy of {name} started before that. Quit \
                 {name} and start it again to use it."
            ),
        )
        .level(NotificationLevel::Info)
        .layout(NotificationLayout::banner(None))
        .key(offer_key(app))
        .until_dismissed(),
    }
}

fn still_runs(offer: &OpenOffer) -> bool {
    apps::still_runs(CopyId {
        pid: offer.pid,
        started: offer.started,
    })
}

fn is_on(offer: &OpenOffer) -> bool {
    apps::row(offer.app)
        .map(host_change::state)
        .is_some_and(|state| matches!(state, ChangeState::On))
}

fn close_finished(
    open: &mut Vec<OpenOffer>,
    still_runs: impl Fn(&OpenOffer) -> bool,
    is_on: impl Fn(&OpenOffer) -> bool,
) -> Vec<Notification> {
    let (running, closed): (Vec<OpenOffer>, Vec<OpenOffer>) =
        std::mem::take(open).into_iter().partition(still_runs);
    *open = running;
    let mut told: Vec<&str> = Vec::new();
    let mut toasts = Vec::new();
    for copy in &closed {
        let key = copy.key.as_str();
        if open.iter().any(|other| other.key == key) || told.contains(&key) {
            continue;
        }
        told.push(key);
        toasts.push(closed_toast(copy, is_on(copy)));
    }
    toasts
}

fn closed_toast(copy: &OpenOffer, path_is_on: bool) -> Notification {
    let name = copy.name;
    let body = if path_is_on {
        format!("Start {name} again and it runs on the faster path.")
    } else {
        format!("Turn on the faster path in Performance settings to start {name} on it.")
    };
    Notification::new(format!("{name} closed"), body)
        .level(NotificationLevel::Info)
        .layout(NotificationLayout::banner(None))
        .key(copy.key.clone())
        .stay(CLOSED_SHOWN_FOR)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn discord() -> &'static AppRow {
        apps::row("discord").expect("the app table has Discord")
    }

    fn paths(ids: &[&str]) -> Launch {
        Launch::Paths(ids.iter().map(|id| id.to_string()).collect::<BTreeSet<_>>())
    }

    fn open(pid: u32) -> OpenOffer {
        open_offer(
            discord(),
            &RunningCopy {
                id: CopyId { pid, started: 7 },
                app: "discord",
                launch: paths(&[]),
            },
        )
    }

    #[test]
    fn a_copy_is_a_miss_only_when_its_launch_lacks_the_apps_path() {
        let cases = [
            (paths(&[]), true),
            (paths(&["other"]), true),
            (paths(&["gpu_capture"]), false),
            (paths(&["other", "gpu_capture"]), false),
            (Launch::Unreadable("no access".into()), false),
        ];
        for (index, (launch, miss)) in cases.into_iter().enumerate() {
            assert_eq!(lacks_path(&launch, discord()), miss, "case: {index}");
        }
    }

    #[test]
    fn only_a_verified_app_is_told_about() {
        let told: Vec<&str> = apps::APPS
            .iter()
            .filter(|app| tells_about(app))
            .map(|app| app.id)
            .collect();

        assert!(told.contains(&"discord"));
        assert!(apps::APPS
            .iter()
            .filter(|app| matches!(app.evidence, Evidence::Unverified))
            .all(|app| !tells_about(app)));
    }

    #[test]
    fn the_change_state_decides_which_offer_a_miss_gets() {
        let cases = [
            (ChangeState::Off, Some(Offer::TurnOn)),
            (ChangeState::On, Some(Offer::Restart)),
            (ChangeState::Drifted("changed".into()), None),
            (ChangeState::Unavailable("no dpkg".into()), None),
        ];
        for (index, (state, offer)) in cases.into_iter().enumerate() {
            assert_eq!(offer_for(&state), offer, "case: {index}");
        }
    }

    #[test]
    fn the_turn_on_offer_stays_until_dismissed_and_a_click_opens_the_settings() {
        let toast = offer_toast(discord(), Offer::TurnOn);

        assert_eq!(toast.title, "Discord can run much faster");
        assert_eq!(toast.meta.key.as_deref(), Some("offer-discord"));
        assert_eq!(toast.layout, Some(NotificationLayout::banner(None)));
        assert_eq!(toast.meta.duration_ms, Some(0));
        assert!(toast.body.contains("started without qol's faster path"));
        assert!(toast.body.contains("Click here to turn"));
        let activate = toast.activate.expect("a click opens the settings");
        assert_eq!(activate.action, "open_settings");
    }

    #[test]
    fn the_restart_offer_says_to_restart_and_has_no_click() {
        let toast = offer_toast(discord(), Offer::Restart);

        assert_eq!(toast.title, "Discord needs a restart");
        assert_eq!(toast.meta.key.as_deref(), Some("offer-discord"));
        assert_eq!(toast.meta.duration_ms, Some(0));
        assert!(toast.body.contains("Quit Discord and start it again"));
        assert!(toast.activate.is_none());
    }

    #[test]
    fn a_copy_that_quit_swaps_its_offer_for_a_closed_toast_that_fades() {
        let mut offers = vec![open(1)];

        let toasts = close_finished(&mut offers, |_| false, |_| true);

        assert!(offers.is_empty());
        assert_eq!(toasts.len(), 1);
        assert_eq!(toasts[0].title, "Discord closed");
        assert_eq!(toasts[0].meta.key.as_deref(), Some("offer-discord"));
        assert_eq!(toasts[0].level, NotificationLevel::Info);
        assert_eq!(
            toasts[0].meta.duration_ms,
            Some(CLOSED_SHOWN_FOR.as_millis() as u64)
        );
        assert!(toasts[0].body.contains("runs on the faster path"));
    }

    #[test]
    fn the_closed_toast_points_to_the_settings_while_the_path_is_off() {
        let mut offers = vec![open(1)];

        let toasts = close_finished(&mut offers, |_| false, |_| false);

        assert!(toasts[0].body.contains("Performance settings"));
    }

    #[test]
    fn a_copy_that_still_runs_keeps_its_offer_and_says_nothing() {
        let mut offers = vec![open(1), open(2)];

        let toasts = close_finished(&mut offers, |offer| offer.pid == 2, |_| true);

        assert_eq!(
            offers.iter().map(|offer| offer.pid).collect::<Vec<_>>(),
            [2]
        );
        assert!(toasts.is_empty());
    }

    #[test]
    fn two_copies_of_one_app_share_a_toast_that_closes_only_with_the_last() {
        let mut offers = vec![open(1), open(2), open(3)];

        let first = close_finished(&mut offers, |offer| offer.pid != 1, |_| true);
        let rest = close_finished(&mut offers, |_| false, |_| true);

        assert!(first.is_empty());
        assert_eq!(rest.len(), 1);
        assert!(offers.is_empty());
    }

    #[test]
    fn no_offer_text_holds_an_em_dash() {
        let toasts = [
            offer_toast(discord(), Offer::TurnOn),
            offer_toast(discord(), Offer::Restart),
            closed_toast(&open(1), true),
            closed_toast(&open(1), false),
        ];
        for toast in toasts {
            assert!(!toast.title.contains('\u{2014}'), "title: {}", toast.title);
            assert!(!toast.body.contains('\u{2014}'), "body: {}", toast.body);
        }
    }
}
