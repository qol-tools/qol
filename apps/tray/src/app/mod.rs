mod host_cli;
mod startup_env;

pub(crate) use startup_env::{
    drop_launching_claude_session_env, scrub_inherited_daemon_handoff_env,
};

use anyhow::{Context, Result};
use qol_tray::daemon::Daemon;

#[cfg(feature = "dev")]
static PENDING_HEAL_REPORT: std::sync::OnceLock<qol_tray::dev::boot_contract::HealReport> =
    std::sync::OnceLock::new();
use qol_host_fixes::heal::Trigger;
use qol_tray::features::{self, FeatureRegistry};
use qol_tray::hotkeys;

use qol_sync::Mutex;
use qol_tray::features::profile::choice::ProfileChoice;
use qol_tray::plugins::{PluginManager, SharedPluginManager};
use qol_tray::settings_surface::CoreTool;
use qol_tray::tray::{self, TrayManager};
use qol_tray::updates;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;

pub(crate) fn run() -> Result<()> {
    #[cfg(debug_assertions)]
    let started = std::time::Instant::now();
    #[cfg(not(debug_assertions))]
    let started = ();
    if qol_process::process_tree_guardian_requested() {
        qol_process::run_process_tree_guardian_entry()
            .context("task command process-tree guardian failed")?;
        return Ok(());
    }
    if let Some(result) = qol_tray::settings_surface::run_from_current_args() {
        return result;
    }
    qol_tray::console_guard::guard_console_pipes();

    let invocation = host_cli::from_env();
    let headless_requested = invocation == host_cli::Invocation::HeadlessDaemon;
    if let Some(code) = host_cli::dispatch(invocation) {
        #[cfg(debug_assertions)]
        qol_runtime::probe!(
            "HOST_ENTRY",
            "phase=cli elapsed_ms={}",
            started.elapsed().as_millis()
        );
        #[cfg(not(debug_assertions))]
        let _ = &started;
        std::process::exit(code);
    }

    #[cfg(feature = "dev")]
    let core_log_controls = qol_tray::logging::init_logger();

    #[cfg(not(feature = "dev"))]
    qol_tray::logging::init_logger();

    qol_tray::logging::log_build_identity();
    qol_tray::inherited_children::reap_in_background();
    let headless = qol_tray::headless_mode::select(headless_requested);

    qol_tray::lifeline_handoff::adopt_handed_off_fds();
    qol_tray::relaunch::wait_for_predecessor();

    let generation = qol_tray::dev_generation::current();
    let rolling_restart = qol_tray::dev_generation::is_rolling_restart();
    let mut instance = if generation.is_shadow() || rolling_restart {
        None
    } else {
        let Some(instance) = qol_tray::single_instance::claim() else {
            log::warn!("qol-tray is already running");
            qol_tray::surfaces::native_notifications::show_already_running();
            return Ok(());
        };
        Some(instance)
    };
    let mut owns_host_surface = false;
    updates::recover_interrupted_update();
    qol_tray::installer::ensure_installed_desktop_registration();
    if generation.is_shadow() {
        log::info!("Starting shadow dev generation");
    } else if rolling_restart {
        log::info!("Starting rolling dev restart");
    } else {
        if let Err(e) = qol_tray::installer::bootstrap_current_install() {
            log::error!("Failed to bootstrap current install: {}", e);
        }

        if let Err(e) = qol_tray::paths::init_runtime_dirs() {
            log::error!("Failed to initialize runtime directories: {}", e);
        }

        if let Ok(config_dir) = qol_tray::paths::shared_config_dir() {
            match qol_migrations::run_pre_flight(&config_dir) {
                Ok(reports) if reports.is_empty() => {}
                Ok(reports) => {
                    for report in reports {
                        log::info!(
                            "qol-migrations[pre-flight]: applied {} (archived {} paths)",
                            report.name,
                            report.archived.len()
                        );
                    }
                }
                Err(error) => {
                    log::error!("qol-migrations[pre-flight] failed: {error:#}");
                    qol_tray::migrations::note_pre_flight_failure();
                }
            }
            if let Err(e) = qol_tray::housekeeping::run_startup_cleanup(&config_dir) {
                log::error!("Housekeeping failed: {}", e);
            }
        }

        let drained = qol_tray::config_drain::drain_orphan_runtime_configs();
        if drained > 0 {
            log::info!(
                "[config-drain] folded {drained} orphan plugin config(s) into the host store"
            );
        }

        #[cfg(feature = "dev")]
        {
            if let Ok(config_dir) = qol_tray::paths::shared_config_dir() {
                let env = qol_tray::installer::boot_environment::default_boot_environment();
                let lister = qol_tray::dev::boot_contract::GitWorktreeLister;
                let probe = qol_tray::dev::boot_contract::FsBinaryProbe;
                let report = qol_tray::dev::boot_contract::heal_drift_on_startup(
                    env.as_ref(),
                    &config_dir,
                    &lister,
                    &probe,
                );
                for event in &report.events {
                    log::warn!("[boot-contract] drift observed: {:?}", event);
                }
                for action in &report.actions {
                    log::info!("[boot-contract] applied: {:?}", action);
                }
                for failure in &report.failures {
                    log::error!("[boot-contract] failed: {:?}", failure);
                }
                if !report.events.is_empty() {
                    let _ = PENDING_HEAL_REPORT.set(report);
                }
            }
        }

        owns_host_surface = true;
        log_binding_restore("startup", hotkeys::restore_desktop_bindings());
        features::host_defaults::release_portable_on_start();
    }

    if !headless {
        qol_tray::features::notifications::takeover::start();
    }

    log::info!("Starting QoL Tray daemon...");

    let peer_runtime = Arc::new(Mutex::new(None));
    let starting_peers = peer_runtime.clone();

    #[cfg(feature = "dev")]
    let outcome = tray::run_app(move || app_init(core_log_controls, starting_peers));

    #[cfg(not(feature = "dev"))]
    let outcome = tray::run_app(move || app_init(starting_peers));

    let peer_shutdown = stop_peer_runtime(&peer_runtime);

    qol_tray::features::gpu_driver_sync::stop_watch();

    hotkeys::release_held_keys();
    if owns_host_surface {
        features::host_defaults::release_portable_on_exit();
        features::compositor_sync::release_on_exit();
        log_binding_restore("shutdown", hotkeys::restore_desktop_bindings());
    }
    if let Err(error) = &outcome {
        log::error!("qol-tray could not start: {error:#}");
        instance.take();
        qol_tray::surfaces::native_notifications::show_startup_failed(&format!("{error:#}"));
    }
    outcome.and(peer_shutdown)
}

struct PeerRuntime {
    handle: features::linked_devices::PeerHostHandle,
    thread: std::thread::JoinHandle<std::result::Result<(), qol_peers::admin::Error>>,
    exit: tokio::sync::oneshot::Sender<()>,
}

fn stop_peer_runtime(owner: &Mutex<Option<PeerRuntime>>) -> Result<()> {
    let runtime = owner.lock().take();
    if let Some(runtime) = runtime {
        runtime.handle.shutdown();
        let _ = runtime.exit.send(());
        runtime
            .thread
            .join()
            .map_err(|_| anyhow::anyhow!("Peer runtime owner panicked"))??;
    }
    Ok(())
}

fn log_binding_restore(phase: &str, summary: hotkeys::RestoreSummary) {
    for failure in &summary.failures {
        log::warn!("[hotkey-takeover] {phase} restore failed: {failure}");
    }
    if summary.restored == 0
        && summary.abandoned == 0
        && summary.quarantined == 0
        && summary.settled == 0
    {
        return;
    }
    log::info!(
        "[hotkey-takeover] {phase} restore: {} managed shortcut(s) put back, {} left to the user, {} orphan cleanup(s) quarantined, {} settled after desktop restart",
        summary.restored,
        summary.abandoned,
        summary.quarantined,
        summary.settled
    );
}

fn qol_tray_version() -> String {
    #[cfg(feature = "dev")]
    if let Some(override_version) = qol_tray::version::test_version_override() {
        return override_version.to_string();
    }
    env!("CARGO_PKG_VERSION").to_string()
}

fn run_startup_doctor() {
    let report = qol_tray::doctor::auto_fix_startup();
    log::info!("{}", qol_tray::doctor::startup_doctor_summary(&report));
}

struct InitResult {
    shutdown_tx: broadcast::Sender<()>,
    shutdown_rx: broadcast::Receiver<()>,
    update_available: bool,
    plugin_manager: SharedPluginManager,
    feature_registry: Arc<FeatureRegistry>,
    events: Arc<qol_tray::daemon::EventBus>,
    post_pull_task: Option<tokio::task::JoinHandle<()>>,
    linked_devices: features::linked_devices::LinkedDevices,
}

#[cfg(feature = "dev")]
fn app_init(
    core_log_controls: qol_tray::logging::CoreControlsHandle,
    peers: Arc<Mutex<Option<PeerRuntime>>>,
) -> Result<(TrayManager, SharedPluginManager)> {
    app_init_inner(core_log_controls, peers)
}

#[cfg(not(feature = "dev"))]
fn app_init(peers: Arc<Mutex<Option<PeerRuntime>>>) -> Result<(TrayManager, SharedPluginManager)> {
    app_init_inner(peers)
}

fn app_init_inner(
    #[cfg(feature = "dev")] core_log_controls: qol_tray::logging::CoreControlsHandle,
    peers: Arc<Mutex<Option<PeerRuntime>>>,
) -> Result<(TrayManager, SharedPluginManager)> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let init = rt.block_on(async_init_inner(
        #[cfg(feature = "dev")]
        core_log_controls,
    ))?;
    let handle = init.linked_devices.handle();
    let (exit, exited) = tokio::sync::oneshot::channel();
    let thread = std::thread::spawn(move || {
        rt.block_on(async move {
            let result = init.linked_devices.closed().await;
            let _ = exited.await;
            result
        })
    });
    *peers.lock() = Some(PeerRuntime {
        handle,
        thread,
        exit,
    });
    let tray = TrayManager::new(
        init.feature_registry,
        init.shutdown_tx,
        init.shutdown_rx,
        init.update_available,
        init.events,
        init.post_pull_task,
    );
    log::info!("QoL Tray daemon started successfully");
    let headless = qol_tray::headless_mode::active();
    if !headless && is_first_run() {
        std::thread::spawn(show_first_run_welcome);
    }
    let asks_profile = asks_about_profile(
        features::profile::choice::current(),
        headless,
        qol_tray::dev_generation::is_shadow(),
    );
    let (report, start_page_took_settings) = std::sync::mpsc::channel();
    std::thread::spawn(move || open_start_page(asks_profile, report));
    if !headless {
        qol_tray::window_reopen::reopen_after_restart(
            init.plugin_manager.clone(),
            start_page_took_settings,
        );
    }
    Ok((tray, init.plugin_manager))
}

async fn async_init_inner(
    #[cfg(feature = "dev")] core_log_controls: qol_tray::logging::CoreControlsHandle,
) -> Result<InitResult> {
    qol_tray::features::host_blockers::install();
    qol_tray::updates::note_tray_start();
    let shadow_generation = qol_tray::dev_generation::is_shadow();
    let rolling_restart = qol_tray::dev_generation::is_rolling_restart();
    let update_check = if shadow_generation || rolling_restart {
        None
    } else {
        Some(tokio::spawn(check_for_updates()))
    };
    let (shutdown_tx, shutdown_rx) = broadcast::channel::<()>(1);
    let state_server = qol_tray::runtime::RuntimeServer::start();
    if shadow_generation && state_server.state_socket().blocks_generation_handoff() {
        anyhow::bail!(
            "shadow dev generation cannot serve platform state: the runtime state socket at {} did not bind",
            qol_tray::dev_generation::state_socket_path().display()
        );
    }
    qol_tray::features::theme::remember_shown_look();
    qol_tray::settings_surface::prewarm();
    qol_tray::features::gpu_driver_sync::spawn_watch();
    qol_tray::features::connection_health::spawn();
    qol_tray::doctor::spawn_target_cache_watch();
    let plugins_dir = qol_tray::plugins::PluginLoader::ensure_plugin_dir()?;
    let sync_service = Arc::new(qol_tray::sync::SyncService::new(plugins_dir)?);
    let mut plugin_manager = PluginManager::new();
    plugin_manager.load_plugins()?;
    let plugin_manager = plugin_manager.into_shared();
    let linked_devices = features::linked_devices::LinkedDevices::start(
        plugin_manager.clone(),
        shutdown_tx.subscribe(),
    )
    .await;
    if !state_server.attach_peers(linked_devices.handle()) {
        linked_devices.handle().shutdown();
        log::error!("Peer administration unavailable: shared runtime handle was not installed");
    }
    {
        let startup_info = build_startup_info(&plugin_manager);
        qol_tray::logging::file_logger::log_startup(&startup_info);
    }
    let daemon = Daemon::new();
    qol_tray::runtime::install_events(daemon.events.clone());
    #[cfg(feature = "dev")]
    if let Some(report) = PENDING_HEAL_REPORT.get() {
        daemon
            .events
            .send(qol_tray::daemon::DaemonEvent::BootTargetHealed {
                report: report.clone(),
            });
    }
    let mut feature_registry = FeatureRegistry::new();
    feature_registry.register(Box::new(features::plugin_store::Plugins::new()));
    feature_registry.register(Box::new(features::notifications::menu::MuteToggle));
    #[cfg(feature = "dev")]
    feature_registry.register(Box::new(features::mode_toggle::ModeToggle::new()));
    let feature_registry = Arc::new(feature_registry);
    let (health_tx, health_rx) = qol_tray::plugins::daemon_health::channel();
    #[cfg(not(feature = "dev"))]
    drop(health_rx);
    let ui_port = match features::plugin_store::Plugins::start_server(
        plugin_manager.clone(),
        &daemon,
        shutdown_tx.clone(),
        Arc::clone(&sync_service),
        #[cfg(feature = "dev")]
        health_rx,
        #[cfg(feature = "dev")]
        core_log_controls,
    )
    .await
    {
        Ok(port) => port,
        Err(error) => return Err(close_failed_peer_startup(linked_devices, error).await),
    };
    if !shadow_generation && !rolling_restart {
        run_startup_doctor();
        qol_tray::features::compositor_sync::spawn_startup_report();
        features::resident_policy::driver_hold::spawn_follow(Trigger::Startup);
    }
    let launch_pull_factory = if !shadow_generation && !rolling_restart {
        let sync_for_pull = Arc::clone(&sync_service);
        let config_dir = qol_tray::paths::shared_config_dir().ok();
        Some(move |cancellation| {
            let sync = Arc::clone(&sync_for_pull);
            let cd = config_dir.clone();
            tokio::spawn(async move {
                run_launch_profile_tasks(
                    async move {
                        match cd {
                            Some(dir) => run_post_auth_migration_step(&dir).await,
                            None => false,
                        }
                    },
                    async move {
                        sync.pull_on_launch(cancellation)
                            .await
                            .map(|result| result.applied_remote)
                    },
                )
                .await
            })
        })
    } else {
        None
    };
    let post_pull_task = match start_local_daemons_before_launch_pull(
        plugin_manager.clone(),
        launch_pull_factory,
        shutdown_tx.subscribe(),
    )
    .await
    {
        Ok(task) => task,
        Err(error) => return Err(close_failed_peer_startup(linked_devices, error).await),
    };
    if shadow_generation {
        log::info!("Shadow dev generation: deferring hotkey capture until promotion");
    } else {
        hotkeys::start_capture_with_fallback(plugin_manager.clone());
    }
    qol_tray::plugins::daemon_supervisor::spawn_supervisor(
        plugin_manager.clone(),
        shutdown_tx.subscribe(),
        qol_tray::plugins::daemon_health::HealthPublisher::new(
            health_tx,
            ui_port,
            qol_tray::plugins::daemon_health::default_file_path(),
        ),
    );
    {
        let plugin_manager = plugin_manager.clone();
        tokio::task::spawn_blocking(move || sync_launcher_apps(plugin_manager));
    }
    spawn_config_reconcilers(&daemon.config, &plugin_manager);
    if let Err(error) = qol_tray::dev_generation::write_ready_file(ui_port) {
        log::error!("Failed to write dev generation ready file: {}", error);
    }
    let update_available = finished_update_available(update_check).await;
    Ok(InitResult {
        shutdown_tx,
        shutdown_rx,
        update_available,
        plugin_manager,
        feature_registry,
        events: daemon.events.clone(),
        post_pull_task,
        linked_devices,
    })
}

async fn close_failed_peer_startup(
    owner: features::linked_devices::LinkedDevices,
    error: anyhow::Error,
) -> anyhow::Error {
    owner.handle().shutdown();
    match owner.closed().await {
        Ok(()) => error,
        Err(cleanup) => error.context(format!("Peer startup cleanup failed: {cleanup}")),
    }
}

async fn finished_update_available(update_check: Option<tokio::task::JoinHandle<bool>>) -> bool {
    match update_check {
        Some(check) if check.is_finished() => check.await.unwrap_or(false),
        Some(_) => {
            log::debug!("Update check continuing after startup");
            false
        }
        None => false,
    }
}

async fn start_local_daemons_before_launch_pull<F>(
    plugin_manager: SharedPluginManager,
    launch_pull_factory: Option<F>,
    mut shutdown_rx: broadcast::Receiver<()>,
) -> Result<Option<tokio::task::JoinHandle<()>>>
where
    F: FnOnce(Arc<qol_process::CancellationToken>) -> tokio::task::JoinHandle<anyhow::Result<bool>>,
{
    autostart_plugin_daemons(Arc::clone(&plugin_manager)).await;
    let Some(launch_pull_factory) = launch_pull_factory else {
        return Ok(None);
    };
    let lifecycle_cancellation = plugin_manager.lock().lifecycle_cancellation();
    if !matches!(
        shutdown_rx.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ) {
        lifecycle_cancellation.cancel();
        return Ok(None);
    }
    let launch_pull = launch_pull_factory(Arc::clone(&lifecycle_cancellation));
    let post_pull_task = tokio::spawn(reconcile_after_launch_pull(
        launch_pull,
        plugin_manager,
        shutdown_rx,
        lifecycle_cancellation,
    ));
    Ok(Some(post_pull_task))
}

async fn reconcile_after_launch_pull(
    mut launch_pull: tokio::task::JoinHandle<anyhow::Result<bool>>,
    plugin_manager: SharedPluginManager,
    mut shutdown_rx: broadcast::Receiver<()>,
    lifecycle_cancellation: Arc<qol_process::CancellationToken>,
) {
    let pull_result = tokio::select! {
        _ = shutdown_rx.recv() => {
            lifecycle_cancellation.cancel();
            launch_pull.abort();
            return;
        }
        result = &mut launch_pull => result,
    };
    let profile_changed = match pull_result {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => {
            log::error!("Cloud profile pull on launch failed: {error:#}");
            return;
        }
        Err(error) => {
            if !lifecycle_cancellation.is_cancelled() {
                log::error!("Cloud profile launch task failed: {error}");
            }
            return;
        }
    };
    if !profile_changed || lifecycle_cancellation.is_cancelled() {
        return;
    }

    let cancellation_for_reconcile = Arc::clone(&lifecycle_cancellation);
    let reconcile = tokio::task::spawn_blocking(move || {
        if cancellation_for_reconcile.is_cancelled() {
            return;
        }
        materialize_installed_runtime_configs();
        if cancellation_for_reconcile.is_cancelled() {
            return;
        }
        if let Err(error) = plugin_manager.lock().reconcile_profile_generation() {
            log::error!("Failed to reconcile daemons after profile pull: {error:#}");
        }
        if cancellation_for_reconcile.is_cancelled() {
            return;
        }
        show_profile_host_settings(&plugin_manager);
    });
    tokio::pin!(reconcile);
    tokio::select! {
        _ = shutdown_rx.recv() => {
            lifecycle_cancellation.cancel();
            reconcile.as_ref().abort();
        }
        result = &mut reconcile => {
            if let Err(error) = result {
                log::error!("Post-pull daemon reconciliation task failed: {error}");
            }
        }
    }
}

async fn run_launch_profile_tasks<M, P>(migration: M, pull: P) -> anyhow::Result<bool>
where
    M: std::future::Future<Output = bool>,
    P: std::future::Future<Output = anyhow::Result<bool>>,
{
    let migration_changed = migration.await;
    let pull_changed = pull.await?;
    Ok(migration_changed || pull_changed)
}

async fn run_post_auth_migration_step(config_dir: &std::path::Path) -> bool {
    let started = std::time::Instant::now();
    trace_post_auth_migration("start", "running", 0, "");
    match qol_tray::migrations_startup::run_post_auth_if_authed(config_dir).await {
        Ok(true) => {
            trace_post_auth_migration(
                "finish",
                "applied",
                started.elapsed().as_millis() as u64,
                "",
            );
            true
        }
        Ok(false) => {
            trace_post_auth_migration(
                "finish",
                "skipped",
                started.elapsed().as_millis() as u64,
                "no pending migration",
            );
            false
        }
        Err(error) => {
            log::error!("qol-migrations[post-auth] failed: {error:#}");
            trace_post_auth_migration(
                "finish",
                "failed",
                started.elapsed().as_millis() as u64,
                "migration error",
            );
            true
        }
    }
}

fn trace_post_auth_migration(event: &str, outcome: &str, duration_ms: u64, reason: &str) {
    #[cfg(debug_assertions)]
    qol_runtime::probe!(
        "PROFILE_MIGRATION",
        "event={event} outcome={outcome} duration_ms={duration_ms} reason={reason}"
    );
    #[cfg(not(debug_assertions))]
    let _ = (event, outcome, duration_ms, reason);
}

async fn autostart_plugin_daemons(plugin_manager: SharedPluginManager) {
    if let Err(error) = tokio::task::spawn_blocking(move || {
        if qol_tray::dev_generation::daemon_autostart_held() {
            log::info!("Shadow dev generation: deferring plugin daemon autostart until promotion");
            return;
        }
        plugin_manager.lock().reconcile_and_autostart_daemons();
    })
    .await
    {
        log::error!("daemon autostart task failed: {}", error);
    }
}

fn materialize_installed_runtime_configs() {
    match qol_tray::plugins::PluginConfigManager::new()
        .and_then(|manager| manager.materialize_installed_runtime_configs())
    {
        Ok(count) => log::info!("Materialized runtime config for {count} installed plugin(s)"),
        Err(error) => {
            log::error!("Failed to materialize runtime configs after profile pull: {error:#}")
        }
    }
}

fn sync_launcher_apps(plugin_manager: SharedPluginManager) {
    features::launcher_apps::trigger_full_sync_with_manager(&plugin_manager);
}

fn spawn_config_reconcilers(
    config: &qol_tray::daemon::ConfigBus,
    plugin_manager: &SharedPluginManager,
) {
    use qol_tray::daemon::ConfigKind;
    use qol_tray::reconcile::spawn_reconciler;

    spawn_reconciler(
        config,
        &[
            ConfigKind::Hotkeys,
            ConfigKind::Plugins,
            ConfigKind::Profile,
        ],
        qol_tray::hotkeys::trigger_reload,
    );

    let pm_for_launcher = plugin_manager.clone();
    spawn_reconciler(
        config,
        &[
            ConfigKind::Shortcuts,
            ConfigKind::Plugins,
            ConfigKind::Profile,
        ],
        move || {
            features::launcher_apps::trigger_full_sync_with_manager(&pm_for_launcher);
        },
    );

    let pm_for_plugins = plugin_manager.clone();
    spawn_reconciler(
        config,
        &[ConfigKind::Plugins, ConfigKind::Profile],
        move || {
            if let Err(error) = pm_for_plugins.lock().reconcile_profile_generation() {
                log::error!("Failed to reconcile plugin generation after config event: {error:#}");
            }
        },
    );

    let pm_for_host_settings = plugin_manager.clone();
    spawn_reconciler(
        config,
        &[ConfigKind::Plugins, ConfigKind::Profile],
        move || show_profile_host_settings(&pm_for_host_settings),
    );
}

fn show_profile_host_settings(plugin_manager: &SharedPluginManager) {
    features::theme::show_current_look(plugin_manager);
    features::notifications::takeover::poke();
    features::resident_policy::driver_hold::spawn_follow(Trigger::SettingsChanged);
}

fn build_startup_info(pm: &SharedPluginManager) -> String {
    let plugins_desc = pm
        .lock()
        .plugins()
        .map(|p| {
            let id = &p.id;
            let version = &p.manifest.plugin.version;
            match p.manifest.build.commit.as_deref() {
                Some(c) => format!("{}@{}@{}", id, version, c),
                None => format!("{}@{}", id, version),
            }
        })
        .collect::<Vec<_>>()
        .join(", ");

    let os_info = qol_tray::paths::current_os_subdir();
    format!("{}, plugins: [{}]", os_info, plugins_desc)
}

fn first_run_marker_path() -> Option<std::path::PathBuf> {
    qol_tray::paths::shared_config_dir()
        .ok()
        .map(|d| d.join(".first-run-done"))
}

fn is_first_run() -> bool {
    first_run_marker_path()
        .map(|p| !p.exists())
        .unwrap_or(false)
}

fn show_first_run_welcome() {
    if let Some(path) = first_run_marker_path() {
        record_first_run(&path);
    }

    qol_tray::surfaces::native_notifications::show_first_run();
}

fn record_first_run(marker: &std::path::Path) {
    let recorded = marker
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(marker, ""));
    if let Err(error) = recorded {
        log::warn!(
            "Failed to record the first run in {}: {error}",
            marker.display()
        );
    }
}

fn asks_about_profile(choice: ProfileChoice, headless: bool, shadow: bool) -> bool {
    !headless && !shadow && choice == ProfileChoice::Unasked
}

fn start_page(asks_profile: bool, updated: bool) -> Option<CoreTool> {
    if asks_profile {
        return Some(CoreTool::Profiles);
    }
    updated.then_some(CoreTool::Updates)
}

fn report_unless_asking(asks_profile: bool, report: Sender<bool>) -> Option<Sender<bool>> {
    if asks_profile {
        return Some(report);
    }
    let _ = report.send(false);
    None
}

fn takes_settings_window(opened: &Result<bool>) -> bool {
    matches!(opened, Ok(true))
}

fn open_start_page(asks_profile: bool, report: Sender<bool>) {
    let report = report_unless_asking(asks_profile, report);
    let resumed = qol_tray::updates::resume_after_restart();
    let Some(page) = start_page(asks_profile, resumed.is_some()) else {
        return;
    };
    let _ = qol_tray::settings_surface::wait_until_ready(Duration::from_secs(30));
    if let Some(resumed) = &resumed {
        announce_host_update(resumed);
    }
    let opened = qol_tray::settings_surface::request_core_tool(page);
    if let Some(report) = report {
        let _ = report.send(takes_settings_window(&opened));
    }
    if let Err(error) = opened {
        log::warn!("Failed to open {page:?} at start: {error:#}");
    }
    if resumed.is_some() {
        qol_tray::updates::finish_restart_resume();
    }
}

fn announce_host_update(resumed: &qol_tray::updates::ResumedUpdate) {
    log::info!(
        "qol-tray updated from v{}, resumed {} plugin updates",
        resumed.from_version,
        resumed.queued_plugins
    );
    qol_tray::surfaces::show_plugin_notification(
        None,
        "qol-tray updated",
        &updated_notification_body(resumed, qol_tray::updates::current_version()),
        qol_runtime::protocol::NotificationLevel::Info,
        None,
        None,
        None,
        None,
        qol_runtime::protocol::NotificationMeta::default(),
    );
}

fn updated_notification_body(resumed: &qol_tray::updates::ResumedUpdate, current: &str) -> String {
    match (resumed.queued_plugins, resumed.dropped_plugins) {
        (_, dropped) if dropped > 0 => format!(
            "Now running v{current}. Plugin updates did not continue after a failed start; \
             run Update all again."
        ),
        (0, _) => format!("Now running v{current}"),
        (1, _) => format!("Now running v{current}. Updating 1 plugin."),
        (queued, _) => format!("Now running v{current}. Updating {queued} plugins."),
    }
}

async fn check_for_updates() -> bool {
    if cfg!(feature = "dev") {
        return false;
    }
    match updates::check_for_updates().await {
        Ok(has_update) => has_update,
        Err(e) => {
            log::debug!("Update check failed: {}", e);
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        asks_about_profile, finished_update_available, reconcile_after_launch_pull,
        report_unless_asking, run_launch_profile_tasks, start_local_daemons_before_launch_pull,
        start_page, takes_settings_window, updated_notification_body, CoreTool, ProfileChoice,
    };
    use qol_tray::plugins::PluginManager;
    use std::sync::mpsc::TryRecvError;
    use std::sync::Arc;
    use tokio::sync::oneshot;
    use tokio::time::{timeout, Duration};

    #[test]
    fn a_start_asks_about_the_profile_once_and_never_headless() {
        let cases = [
            (ProfileChoice::Unasked, false, false, true),
            (ProfileChoice::Unasked, true, false, false),
            (ProfileChoice::Unasked, false, true, false),
            (ProfileChoice::Unanswered, false, false, false),
            (ProfileChoice::Made, false, false, false),
        ];
        for (choice, headless, shadow, expected) in cases {
            assert_eq!(
                asks_about_profile(choice, headless, shadow),
                expected,
                "choice: {choice:?} headless: {headless} shadow: {shadow}"
            );
        }
    }

    #[test]
    fn the_profile_question_comes_before_the_updates_page() {
        let cases = [
            (true, true, Some(CoreTool::Profiles)),
            (true, false, Some(CoreTool::Profiles)),
            (false, true, Some(CoreTool::Updates)),
            (false, false, None),
        ];
        for (asks_profile, updated, expected) in cases {
            assert_eq!(
                start_page(asks_profile, updated),
                expected,
                "asks_profile: {asks_profile} updated: {updated}"
            );
        }
    }

    #[test]
    fn only_an_opened_profile_question_takes_the_settings_window() {
        let cases = [
            (Ok(true), true),
            (Ok(false), false),
            (Err(anyhow::anyhow!("no host")), false),
        ];
        for (opened, expected) in cases {
            assert_eq!(
                takes_settings_window(&opened),
                expected,
                "opened: {opened:?}"
            );
        }
    }

    #[test]
    fn a_start_that_asks_nothing_reports_before_it_waits_for_settings() {
        let cases = [(false, Ok(false)), (true, Err(TryRecvError::Empty))];
        for (asks_profile, expected) in cases {
            let (report, start_page_took_settings) = std::sync::mpsc::channel();

            let held = report_unless_asking(asks_profile, report);

            assert_eq!(
                start_page_took_settings.try_recv(),
                expected,
                "asks_profile: {asks_profile}"
            );
            assert_eq!(held.is_some(), asks_profile);
        }
    }

    #[test]
    fn updated_notification_says_what_continues_after_the_restart() {
        let cases = [
            (0, 0, "Now running v3.67.0"),
            (1, 0, "Now running v3.67.0. Updating 1 plugin."),
            (4, 0, "Now running v3.67.0. Updating 4 plugins."),
            (
                0,
                2,
                "Now running v3.67.0. Plugin updates did not continue after a failed start; \
                 run Update all again.",
            ),
        ];
        for (queued_plugins, dropped_plugins, expected) in cases {
            let resumed = qol_tray::updates::ResumedUpdate {
                from_version: "3.66.1".to_string(),
                queued_plugins,
                dropped_plugins,
            };
            assert_eq!(updated_notification_body(&resumed, "3.67.0"), expected);
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn pending_update_check_does_not_hold_startup() {
        let pending = tokio::spawn(std::future::pending::<bool>());

        let available = timeout(
            Duration::from_secs(5),
            finished_update_available(Some(pending)),
        )
        .await
        .unwrap();

        assert!(!available);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn launch_migration_precedes_pull_and_either_change_requests_reconcile() {
        for (migration_changed, pull_changed, expected) in [
            (false, false, false),
            (false, true, true),
            (true, false, true),
            (true, true, true),
        ] {
            let order = Arc::new(std::sync::Mutex::new(Vec::new()));
            let migration_order = Arc::clone(&order);
            let pull_order = Arc::clone(&order);

            let changed = run_launch_profile_tasks(
                async move {
                    migration_order.lock().unwrap().push("migration");
                    migration_changed
                },
                async move {
                    pull_order.lock().unwrap().push("pull");
                    Ok(pull_changed)
                },
            )
            .await
            .unwrap();

            assert_eq!(changed, expected);
            assert_eq!(*order.lock().unwrap(), ["migration", "pull"]);
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn local_daemons_start_before_a_pending_launch_pull() {
        let manager = PluginManager::new().into_shared();
        let (release_tx, release_rx) = oneshot::channel();
        let post_pull_task = start_local_daemons_before_launch_pull(
            manager,
            Some(|_| {
                tokio::spawn(async move {
                    release_rx.await.unwrap();
                    anyhow::bail!("test pull remains pending until local startup completes")
                })
            }),
            tokio::sync::broadcast::channel(1).1,
        )
        .await
        .unwrap()
        .expect("launch pull reconciliation is tracked");
        assert!(!post_pull_task.is_finished());
        release_tx.send(()).unwrap();
        timeout(Duration::from_secs(5), post_pull_task)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn shutdown_cancels_pending_launch_pull_reconciliation() {
        let manager = PluginManager::new().into_shared();
        let cancellation = manager.lock().lifecycle_cancellation();
        let (release_tx, release_rx) = oneshot::channel();
        let launch_pull = tokio::spawn(async move {
            release_rx.await.unwrap();
            anyhow::bail!("test pull should have been cancelled")
        });
        let (shutdown_tx, shutdown_rx) = tokio::sync::broadcast::channel(1);
        let task = tokio::spawn(reconcile_after_launch_pull(
            launch_pull,
            Arc::clone(&manager),
            shutdown_rx,
            Arc::clone(&cancellation),
        ));
        tokio::task::yield_now().await;
        shutdown_tx.send(()).unwrap();
        let _ = release_tx.send(());
        timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap();
        assert!(cancellation.is_cancelled());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn shutdown_reaches_a_detached_blocking_launch_pull() {
        let manager = PluginManager::new().into_shared();
        let (observed_tx, observed_rx) = oneshot::channel();
        let (shutdown_tx, shutdown_rx) = tokio::sync::broadcast::channel(1);
        let post_pull_task = start_local_daemons_before_launch_pull(
            manager,
            Some(move |cancellation: Arc<qol_process::CancellationToken>| {
                tokio::spawn(async move {
                    tokio::task::spawn_blocking(move || {
                        while !cancellation.is_cancelled() {
                            std::thread::yield_now();
                        }
                        let _ = observed_tx.send(());
                        Ok(false)
                    })
                    .await?
                })
            }),
            shutdown_rx,
        )
        .await
        .unwrap()
        .unwrap();

        shutdown_tx.send(()).unwrap();
        timeout(Duration::from_secs(5), post_pull_task)
            .await
            .unwrap()
            .unwrap();
        timeout(Duration::from_secs(5), observed_rx)
            .await
            .unwrap()
            .unwrap();
    }
}
