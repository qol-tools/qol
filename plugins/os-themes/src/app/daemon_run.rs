use std::sync::{mpsc, Arc};

use anyhow::{ensure, Result};

use super::daemon;
use crate::config::Config;
use crate::cursor::{CursorEffect, CursorPlatform, Platform, RunState};

pub fn run() -> Result<()> {
    if daemon::send_ping() {
        return Ok(());
    }

    Platform.install_signal_handlers();

    crate::session::recover();

    let control = Arc::new(RunState::new());
    let (tx, rx) = mpsc::channel();
    ensure!(
        daemon::start_listener(tx),
        "failed to start daemon listener"
    );

    let listener_control = Arc::clone(&control);
    std::thread::spawn(move || handle_daemon_commands(rx, listener_control));

    let result = supervise_effect(control);

    crate::session::restore_on_exit();

    result
}

fn supervise_effect(control: Arc<RunState>) -> Result<()> {
    let effect = Platform.create_effect();
    let result = supervise(
        control.as_ref(),
        effect.as_ref(),
        || crate::config::load(&qol_config::plugin_id_from_env(crate::PLUGIN_ID)),
        crate::animations::apply,
    );
    daemon::cleanup();
    result
}

fn supervise(
    control: &RunState,
    effect: &dyn CursorEffect,
    mut load: impl FnMut() -> Config,
    mut apply_animations: impl FnMut(bool),
) -> Result<()> {
    loop {
        control.reset();
        let config = load();
        apply_animations(config.turn_off_animations);
        let mut result = effect.run(&config, control);
        if result.is_err() && config.turn_off_animations && !control.reload_requested() {
            result = idle_without_effect(effect, config, control, result);
        }
        if control.reload_requested() {
            continue;
        }
        return result;
    }
}

fn idle_without_effect(
    effect: &dyn CursorEffect,
    config: Config,
    control: &RunState,
    failed: Result<()>,
) -> Result<()> {
    if let Err(error) = &failed {
        log::warn!("cursor effect failed, staying up to keep animations off: {error:#}");
    }
    let disabled = Config {
        enabled: false,
        ..config
    };
    effect.run(&disabled, control).and(failed)
}

fn handle_daemon_commands(rx: mpsc::Receiver<daemon::Command>, control: Arc<RunState>) {
    while let Ok(command) = rx.recv() {
        match command {
            daemon::Command::Kill => {
                control.request_shutdown();
                break;
            }
            daemon::Command::Reload => control.request_reload(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    use anyhow::bail;

    use super::*;
    use crate::cursor::RunControl;

    struct ScriptedEffect<'a> {
        control: &'a RunState,
        fails: bool,
        reloads: Mutex<usize>,
        held: AtomicUsize,
    }

    impl CursorEffect for ScriptedEffect<'_> {
        fn run(&self, config: &Config, _control: &dyn RunControl) -> Result<()> {
            if !config.enabled {
                self.held.fetch_add(1, Ordering::SeqCst);
            }
            if config.enabled && self.fails {
                bail!("no display");
            }
            let mut reloads = self.reloads.lock().unwrap();
            if *reloads == 0 {
                self.control.request_shutdown();
                return Ok(());
            }
            *reloads -= 1;
            self.control.request_reload();
            Ok(())
        }
    }

    #[test]
    fn every_loaded_config_applies_the_animation_setting() {
        let cases: [(&str, bool, &[bool], usize, bool); 4] = [
            ("start", false, &[true], 0, true),
            ("synced profile", false, &[false, true, false], 0, true),
            ("failed effect, setting on", true, &[true, false], 1, false),
            ("failed effect, setting off", true, &[false], 0, false),
        ];
        for (label, fails, settings, held, succeeds) in cases {
            let control = RunState::new();
            let effect = ScriptedEffect {
                control: &control,
                fails,
                reloads: Mutex::new(settings.len() - 1),
                held: AtomicUsize::new(0),
            };
            let mut stored = settings.iter();
            let mut applied = Vec::new();

            let result = supervise(
                &control,
                &effect,
                || {
                    let mut config = crate::config::contract_defaults();
                    config.turn_off_animations = *stored.next().expect("one config per start");
                    config
                },
                |turn_off| applied.push(turn_off),
            );

            assert_eq!(applied, settings, "case={label}");
            assert_eq!(effect.held.load(Ordering::SeqCst), held, "case={label}");
            assert_eq!(result.is_ok(), succeeds, "case={label}");
        }
    }
}
