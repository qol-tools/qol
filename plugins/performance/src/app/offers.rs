use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use qol_plugin_daemon::notification::{Notification, NotificationLayout, NotificationLevel};

use crate::apps::{self, AppRow, CensusError, Launch};
use crate::host_change::{self, ChangeState};
use crate::start::{self, Notice};

use super::{actions, notices, settings, CLAIMED};

const SCAN_EVERY: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Offer {
    TurnOn,
    Restart,
}

pub(super) fn watch() {
    let spawned = thread::Builder::new()
        .name("performance-offers".into())
        .spawn(|| {
            let mut known = apps::remembered();
            loop {
                scan(&mut known);
                thread::sleep(SCAN_EVERY);
            }
        });
    if let Err(error) = spawned {
        log::warn!("apps that start the old way are not noticed: {error}");
    }
}

fn scan(known: &mut Vec<AppRow>) {
    let now = settings::known_apps();
    settings::refresh_listing(&now);
    if now != *known {
        *known = now;
        if CLAIMED.load(Ordering::SeqCst) {
            if let Err(error) = start::refresh_shims() {
                log::warn!("a newly seen app gets no start shim: {error}");
            }
        }
    }
    if !CLAIMED.load(Ordering::SeqCst) || !settings::offers_enabled() {
        return;
    }
    match start::notices_after_claim() {
        Ok(due) => due.iter().for_each(announce),
        Err(error) => log::warn!("cannot tell which apps run outside the GPU path: {error}"),
    }
}

fn announce(notice: &Notice) {
    match notice {
        Notice::RunningOutside { command, pid, .. } => offer_copy(command, *pid),
        Notice::ForeignShim { .. } | Notice::ShimsOffPath { .. } => {
            if let Some(toast) = notices::shim_toast(notice) {
                notices::show(&toast);
            }
        }
    }
}

fn offer_copy(command: &str, pid: u32) {
    let Some(app) = apps::by_command(command) else {
        return;
    };
    let copies = match apps::running(&app) {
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
    if !copies
        .iter()
        .any(|copy| copy.id.pid == pid && lacks_path(&copy.launch, &app))
    {
        return;
    }
    let Some(offer) = offer_for(&host_change::state(&app)) else {
        return;
    };
    notices::show(&offer_toast(&app, offer));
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
    let name = &app.name;
    match offer {
        Offer::TurnOn => Notification::new(
            format!("{name} can share your screen much faster"),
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn discord() -> AppRow {
        AppRow::discord()
    }

    fn paths(ids: &[&str]) -> Launch {
        Launch::Paths(ids.iter().map(|id| id.to_string()).collect::<BTreeSet<_>>())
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
            assert_eq!(lacks_path(&launch, &discord()), miss, "case: {index}");
        }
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
        let toast = offer_toast(&discord(), Offer::TurnOn);

        assert_eq!(toast.title, "Discord can share your screen much faster");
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
        let toast = offer_toast(&discord(), Offer::Restart);

        assert_eq!(toast.title, "Discord needs a restart");
        assert_eq!(toast.meta.key.as_deref(), Some("offer-discord"));
        assert_eq!(toast.meta.duration_ms, Some(0));
        assert!(toast.body.contains("Quit Discord and start it again"));
        assert!(toast.activate.is_none());
    }

    #[test]
    fn no_offer_text_holds_an_em_dash() {
        let toasts = [
            offer_toast(&discord(), Offer::TurnOn),
            offer_toast(&discord(), Offer::Restart),
        ];
        for toast in toasts {
            assert!(!toast.title.contains('\u{2014}'), "title: {}", toast.title);
            assert!(!toast.body.contains('\u{2014}'), "body: {}", toast.body);
        }
    }
}
