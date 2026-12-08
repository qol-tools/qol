use qol_sync::Mutex;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;

use super::input::backends::hid_helper;
use super::input::{selection, InputState};
use super::karabiner::backend::{Backend, Installed};
use super::karabiner::store::Store;
use super::karabiner::{canary, hotkeys};
use super::layout::{LayoutSnapshot, LayoutStore};
use super::tap::TapState;
use crate::config::{KeyBackendChoice, RemapConfig};
use crate::control::Host;
use crate::platform::engine::{self, remap};

const LAYOUT_POLL: Duration = Duration::from_secs(1);

struct Services {
    state: Arc<TapState>,
    layouts: Arc<LayoutStore>,
    karabiner: Option<Arc<Mutex<Backend<Installed>>>>,
}

impl Services {
    fn choose(&self, choice: KeyBackendChoice) {
        self.state
            .input()
            .allow_helper(selection::helper_allowed(choice));
        let Some(karabiner) = &self.karabiner else {
            return;
        };
        let config = self.state.config();
        let layout = self.layouts.get();
        karabiner
            .lock()
            .apply(choice, &config, &layout, self.state.input());
    }
}

impl engine::Remapper for Services {
    fn swap_config(&self, config: remap::ResolvedConfig, raw: &RemapConfig) {
        self.state.swap_config(config);
        self.choose(raw.key_backend);
    }

    fn idle(&self) {
        self.layouts.refresh();
        let Some(karabiner) = &self.karabiner else {
            return;
        };
        let config = self.state.config();
        let layout = self.layouts.get();
        let lease = {
            let mut backend = karabiner.lock();
            backend.idle(&config, &layout, self.state.input());
            backend.lease(layout.physical)
        };
        self.state.input().set_hotkeys_relayed(
            lease
                .as_ref()
                .is_some_and(|(_, lease)| lease.lease && lease.unrelayed.is_empty()),
        );
        if let Some((relay, lease)) = lease {
            hotkeys::send_lease(&relay, &lease);
        }
    }

    fn stop(self) {
        if let Some(karabiner) = &self.karabiner {
            let mut backend = karabiner.lock();
            backend.stop();
            self.state.input().set_hotkeys_relayed(false);
            if let Some((relay, lease)) = backend.lease(self.layouts.get().physical) {
                hotkeys::send_lease(&relay, &lease);
            }
        }
    }
}

fn watch_canary(karabiner: Arc<Mutex<Backend<Installed>>>, state: Arc<TapState>) {
    let restoring = Arc::clone(&karabiner);
    let endpoint = canary::listen(move || {
        let config = state.config();
        restoring.lock().restore(&config);
    });
    karabiner.lock().set_canary(endpoint);
}

fn follow_hotkeys(
    karabiner: Arc<Mutex<Backend<Installed>>>,
    state: Arc<TapState>,
    layouts: Arc<LayoutStore>,
) {
    hotkeys::follow(move |hotkeys| {
        let config = state.config();
        let layout = layouts.get();
        karabiner.lock().follow_hotkeys(hotkeys, &config, &layout);
    });
}

pub(crate) fn run(host: &Host) -> Result<()> {
    let layouts = Arc::new(LayoutStore::new(
        LayoutSnapshot::read_current().unwrap_or_else(|error| {
            log::warn!("no keyboard layout to type characters with: {error}");
            LayoutSnapshot::empty()
        }),
    ));

    engine::serve(
        host,
        LAYOUT_POLL,
        std::convert::identity,
        |resolved, raw| {
            let choice = raw.key_backend;
            let input = Arc::new(InputState::default());
            input.allow_helper(selection::helper_allowed(choice));
            let app_tracker = super::app_tracker::AppTracker::start();
            let state = Arc::new(TapState::new(resolved, app_tracker, Arc::clone(&input)));
            let karabiner = match Store::locate(&host.plugin_id) {
                Ok(store) => Some(Arc::new(Mutex::new(Backend::new(Installed(store))))),
                Err(error) => {
                    log::warn!("Karabiner-Elements backend unavailable: {error:#}");
                    None
                }
            };
            let services = Services {
                state: Arc::clone(&state),
                layouts: Arc::clone(&layouts),
                karabiner,
            };
            if let Some(karabiner) = &services.karabiner {
                watch_canary(Arc::clone(karabiner), Arc::clone(&state));
            }
            services.choose(choice);
            if let Some(karabiner) = &services.karabiner {
                follow_hotkeys(
                    Arc::clone(karabiner),
                    Arc::clone(&state),
                    Arc::clone(&layouts),
                );
            }
            super::tap::start_tap(Arc::clone(&state));
            hid_helper::start(Arc::clone(&state), Arc::clone(&layouts));
            super::secure_input::watch(Arc::clone(state.input()));
            Ok(services)
        },
    )
}
