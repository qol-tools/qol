use qol_runtime::protocol::{RuntimeEvent, RuntimeEventKind};
use qol_runtime::{PlatformStateClient, Subscription};

use crate::capture_path::DisplayChanges;

#[derive(Default)]
pub(super) struct RuntimeDisplays {
    subscription: Option<Subscription>,
}

impl DisplayChanges for RuntimeDisplays {
    fn next_change(&mut self) -> bool {
        if self.subscription.is_none() {
            self.subscription =
                PlatformStateClient::from_env().subscribe(vec![RuntimeEventKind::MonitorsChanged]);
        }
        let Some(subscription) = self.subscription.as_mut() else {
            log::warn!("qol-tray does not report monitor changes");
            return false;
        };
        loop {
            match subscription.next_event() {
                Some(RuntimeEvent::MonitorsChanged { .. }) => return true,
                Some(_) => {}
                None => return false,
            }
        }
    }
}
