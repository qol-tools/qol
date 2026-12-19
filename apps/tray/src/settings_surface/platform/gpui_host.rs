use qol_sync::{Condvar, Mutex};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{bail, Context};
use gpui::{App, AppContext, Application};
use qol_gpui::command_loop::LoopFlow;
use qol_gpui::monitor::MonitorTracker;
use qol_gpui::settings_panel::SettingsActivation;
use qol_gpui::settings_panel::{
    AttentionFeed, CustomPanelNoticeTone, CustomPanelNotifier, PanelSource, PanelSourceGroup,
    SettingsPanel, SettingsRuntime, SettingsWindowHost,
};
use qol_gpui::toast::{Toast, ToastHost, ToastLayout, ToastTone};
use qol_host_defaults::RowControl;
use qol_plugin_daemon::daemon::{self as core_daemon, DaemonConfig, ReadResult, SocketSource};
use qol_runtime::protocol::{DaemonRequest, DaemonResponse, NotificationLayout, NotificationMeta};
use sha2::{Digest, Sha256};

use crate::features::host_defaults::{self, PluginRow};
use crate::settings_surface::{CoreTool, HostBoot};
#[derive(Debug)]
enum Command {
    Open(String),
    Toast(Box<ToastCommand>),
    ThemeChanged,
    PluginsChanged,
    Kill,
}

#[derive(Debug)]
struct ToastCommand {
    group: String,
    source: String,
    mark: Option<String>,
    title: String,
    body: String,
    level: String,
    action: Option<(String, String)>,
    artifact: Option<String>,
    layout: Option<NotificationLayout>,
    activate: Option<ToastActivation>,
    meta: NotificationMeta,
}

#[derive(Debug, PartialEq, serde::Deserialize)]
#[serde(untagged)]
enum ToastActivation {
    MirrorBanner {
        mirror_banner_id: String,
    },
    Plugin {
        plugin: String,
        action: String,
        #[serde(default)]
        input: serde_json::Value,
    },
}

impl ToastActivation {
    fn run(&self, cx: &mut App) {
        let (route, body) = match self {
            Self::Plugin {
                plugin,
                action,
                input,
            } => (
                qol_conventions::api_routes::plugin_action(plugin, action),
                Some(input.to_string()),
            ),
            Self::MirrorBanner { mirror_banner_id } => (
                qol_conventions::api_routes::notification_mirror_activate(mirror_banner_id),
                None,
            ),
        };
        let body_owned = body;
        cx.background_spawn(async move {
            let body_ref = body_owned.as_deref();
            if let Err(error) = super::native_tools::data::request_text(
                qol_runtime::local_http::Method::Post,
                &route,
                body_ref,
                super::native_tools::data::REQUEST_TIMEOUT,
            ) {
                log::warn!("[toast] activation {route} failed: {error:#}");
            }
        })
        .detach();
    }
}

fn validated_activation(value: &serde_json::Value) -> Option<ToastActivation> {
    let activation = serde_json::from_value::<ToastActivation>(value.clone()).ok()?;
    match &activation {
        ToastActivation::Plugin { plugin, action, .. } => {
            (qol_plugin_api::manifest::is_valid_plugin_id(plugin)
                && crate::plugins::manifest::is_valid_action_id(action))
            .then_some(activation)
        }
        ToastActivation::MirrorBanner { mirror_banner_id } => {
            is_valid_mirror_banner_id(mirror_banner_id).then_some(activation)
        }
    }
}

fn is_valid_mirror_banner_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

fn config() -> DaemonConfig {
    DaemonConfig {
        socket: SocketSource::Path(crate::settings_surface::socket_path()),
        support_replace_existing: false,
    }
}

pub(in crate::settings_surface) fn request(plugin_id: &str) -> anyhow::Result<bool> {
    if !crate::paths::is_safe_path_component(plugin_id) {
        bail!("invalid plugin ID for native settings: {plugin_id}");
    }
    if forward_open(plugin_id) {
        qol_runtime::probe!(
            "SURFACE_ACTIVATION",
            "plugin={plugin_id} phase=dispatch outcome=forwarded"
        );
        return Ok(true);
    }
    spawn_host(Some(plugin_id)).context("failed to launch the native settings surface host")?;
    qol_runtime::probe!(
        "SURFACE_ACTIVATION",
        "plugin={plugin_id} phase=dispatch outcome=spawned"
    );
    Ok(true)
}

const PREWARM_WATCH_WINDOW: Duration = Duration::from_secs(30);
const PREWARM_WATCH_INTERVAL: Duration = Duration::from_secs(1);

struct HostReadiness {
    ready: Mutex<bool>,
    signal: Condvar,
}

impl HostReadiness {
    const fn new() -> Self {
        Self {
            ready: Mutex::new(false),
            signal: Condvar::new(),
        }
    }

    fn mark_ready(&self) {
        let mut ready = self.ready.lock();
        if *ready {
            return;
        }
        *ready = true;
        self.signal.notify_all();
    }

    fn wait(&self, timeout: Duration) -> bool {
        let ready = self.ready.lock();
        if *ready {
            return true;
        }
        let (ready, _) = self
            .signal
            .wait_timeout_while(ready, timeout, |ready| !*ready);
        *ready
    }
}

static SETTINGS_HOST_READY: HostReadiness = HostReadiness::new();

pub(in crate::settings_surface) fn wait_until_ready(timeout: Duration) -> bool {
    SETTINGS_HOST_READY.wait(timeout)
}

pub(in crate::settings_surface) fn prewarm() {
    if crate::dev_generation::is_shadow() {
        return;
    }
    std::thread::spawn(|| {
        let mut handover_broken = stop();
        let deadline = std::time::Instant::now() + PREWARM_WATCH_WINDOW;
        loop {
            let token_ready =
                crate::features::plugin_store::server::security::current_token().is_some();
            if token_ready {
                if spawn_replacement_after_handover(
                    core_daemon::send_ping(&config()),
                    handover_broken,
                ) {
                    let outcome = if spawn_host(None).is_ok() {
                        if handover_broken {
                            "challenged"
                        } else {
                            "spawned"
                        }
                    } else {
                        "spawn_failed"
                    };
                    #[cfg(not(debug_assertions))]
                    let _ = &outcome;
                    qol_runtime::probe!(
                        "SURFACE_ACTIVATION",
                        "plugin=none phase=prewarm outcome={outcome}"
                    );
                    handover_broken = false;
                } else {
                    SETTINGS_HOST_READY.mark_ready();
                }
            }
            if std::time::Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(PREWARM_WATCH_INTERVAL);
        }
    });
}

fn spawn_replacement_after_handover(ping_alive: bool, handover_broken: bool) -> bool {
    !ping_alive || handover_broken
}

fn spawn_host(plugin_id: Option<&str>) -> anyhow::Result<()> {
    let spawn_started = std::time::Instant::now();
    let executable = std::env::current_exe().context("failed to locate qol-tray executable")?;
    let resolved_plugin = plugin_id.unwrap_or("none");
    #[cfg(not(debug_assertions))]
    let _ = &resolved_plugin;
    qol_runtime::probe!(
        "SURFACE_ACTIVATION",
        "plugin={resolved_plugin} phase=resolve outcome=resolved elapsed_ms={}",
        spawn_started.elapsed().as_millis()
    );
    let mut command = std::process::Command::new(executable);
    command.arg(crate::settings_surface::HOST_ARGUMENT);
    if let Some(plugin_id) = plugin_id {
        command.arg(plugin_id);
    }
    command
        .env(
            qol_conventions::ENV_PLUGIN_ID,
            qol_conventions::SETTINGS_SURFACE_APP_ID,
        )
        .env(
            qol_conventions::ENV_STATE_SOCKET,
            crate::dev_generation::state_socket_path(),
        )
        .env_remove(qol_conventions::ENV_DAEMON_SOCKET)
        .env_remove(qol_conventions::ENV_DAEMON_LISTENER_FD)
        .env_remove(qol_conventions::ENV_DAEMON_REPLACE_EXISTING)
        .env_remove("XMODIFIERS");
    if let Some(token) = crate::features::plugin_store::server::security::current_token() {
        command.env(qol_conventions::ENV_HTTP_TOKEN, token);
    }
    crate::features::theme::apply_accent_env(&mut command);
    crate::features::theme::apply_theme_name_env(&mut command);
    let spawned = qol_process::spawn_detached(&mut command);
    let outcome = if spawned.is_ok() {
        "spawned"
    } else {
        "spawn_failed"
    };
    #[cfg(not(debug_assertions))]
    let _ = &outcome;
    qol_runtime::probe!(
        "SURFACE_ACTIVATION",
        "plugin={resolved_plugin} phase=spawn outcome={outcome} elapsed_ms={}",
        spawn_started.elapsed().as_millis()
    );
    spawned?;
    Ok(())
}

pub(in crate::settings_surface) fn apply_theme(native: &str, accent: &str) -> bool {
    core_daemon::send_action(&config(), &format!("theme {native} {accent}"), true)
}

pub(in crate::settings_surface) fn plugins_changed() -> bool {
    core_daemon::send_action(&config(), "plugins", true)
}

pub(in crate::settings_surface) fn stop() -> bool {
    let config = config();
    qol_runtime::probe!(
        "SURFACE_ACTIVATION",
        "plugin=none phase=stop-request test_process={}",
        cfg!(test)
    );
    let stopped = core_daemon::send_kill(&config);
    let deadline = std::time::Instant::now() + Duration::from_secs(1);
    while stopped && core_daemon::send_ping(&config) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let handover_broken = stopped && core_daemon::send_ping(&config);
    let outcome = if !stopped {
        "not_running"
    } else if handover_broken {
        "timeout"
    } else {
        "stopped"
    };
    #[cfg(not(debug_assertions))]
    let _ = &outcome;
    qol_runtime::probe!(
        "SURFACE_ACTIVATION",
        "plugin=none phase=stop outcome={outcome}"
    );
    handover_broken
}

pub(in crate::settings_surface) fn run(boot: HostBoot) -> anyhow::Result<()> {
    match boot {
        HostBoot::Warm => {
            let result = run_host(None);
            if let Err(error) = &result {
                #[cfg(not(debug_assertions))]
                let _ = error;
                qol_runtime::probe!(
                    "SURFACE_ACTIVATION",
                    "plugin=none phase=host outcome=failed error={error}"
                );
            }
            result
        }
        HostBoot::Open(plugin_id) => {
            let result = run_host(Some(plugin_id.clone()));
            if let Err(error) = &result {
                #[cfg(not(debug_assertions))]
                let _ = error;
                qol_runtime::probe!(
                    "SURFACE_ACTIVATION",
                    "plugin={plugin_id} phase=host outcome=failed error={error}"
                );
            }
            result
        }
    }
}

const HOST_LISTENER_RETRIES: usize = 5;
const HOST_LISTENER_RETRY_INTERVAL: Duration = Duration::from_millis(200);

fn start_listener_with_retry(config: &DaemonConfig, command_tx: &mpsc::Sender<Command>) -> bool {
    for attempt in 1..=HOST_LISTENER_RETRIES {
        if core_daemon::start_request_listener(config, command_tx.clone(), parse_request) {
            return true;
        }
        if attempt < HOST_LISTENER_RETRIES {
            qol_runtime::probe!(
                "SURFACE_ACTIVATION",
                "plugin=none phase=bind outcome=lost attempt={attempt}"
            );
            std::thread::sleep(HOST_LISTENER_RETRY_INTERVAL);
        }
    }
    false
}

fn run_host(initial: Option<String>) -> anyhow::Result<()> {
    if let Some(plugin_id) = &initial {
        if !crate::paths::is_safe_path_component(plugin_id) {
            bail!("invalid plugin ID for native settings: {plugin_id}");
        }
        if forward_open(plugin_id) {
            qol_runtime::probe!(
                "SURFACE_ACTIVATION",
                "plugin={plugin_id} phase=courier outcome=forwarded"
            );
            return Ok(());
        }
    }

    let config = config();
    let socket_path =
        core_daemon::socket_path(&config).context("native settings socket path is unavailable")?;
    let socket_parent = socket_path
        .parent()
        .context("native settings socket path has no parent")?;
    qol_fs::create_private_dir(socket_parent)
        .context("failed to create the native settings socket directory")?;
    let (command_tx, command_rx) = mpsc::channel();
    if !start_listener_with_retry(&config, &command_tx) {
        return match &initial {
            Some(plugin_id) => {
                if forward_open(plugin_id) {
                    qol_runtime::probe!(
                        "SURFACE_ACTIVATION",
                        "plugin={plugin_id} phase=courier outcome=forwarded_after_race"
                    );
                    return Ok(());
                }
                bail!("native settings surface singleton could not start or accept a request")
            }
            None => {
                qol_runtime::probe!(
                    "SURFACE_ACTIVATION",
                    "plugin=none phase=prewarm outcome=already_running"
                );
                Ok(())
            }
        };
    }

    let boot_label = initial.as_deref().unwrap_or("none");
    #[cfg(not(debug_assertions))]
    let _ = &boot_label;
    qol_runtime::probe!(
        "SURFACE_ACTIVATION",
        "plugin={boot_label} phase=host outcome=started elapsed_ms={}",
        super::process_elapsed_ms().map_or_else(|| "unavailable".to_owned(), |ms| ms.to_string())
    );
    Application::new().run(move |cx: &mut App| {
        qol_gpui::fonts::install(cx);
        qol_gpui::platform::set_accessory_policy();
        qol_gpui::popup_window::keep_framed_windows_in_dock();
        qol_gpui::keepalive::open_keepalive(cx, Some(qol_conventions::SETTINGS_SURFACE_APP_ID));
        let tracker = MonitorTracker::start(cx);
        let toast_host = ToastHost::new(tracker.clone());
        let host = Rc::new(RefCell::new(SettingsWindowHost::default()));
        let loaded_stamp = Rc::new(RefCell::new(None));
        host.borrow_mut()
            .set_custom_notifier(custom_notifier(toast_host.clone()));
        if let Some(plugin_id) = initial {
            let activation_host = host.clone();
            let activation_stamp = loaded_stamp.clone();
            let activation_tracker = tracker.clone();
            cx.spawn(async move |cx| {
                activate(
                    activation_host.clone(),
                    activation_stamp,
                    activation_tracker,
                    plugin_id,
                    cx,
                )
                .await;
                remember_active_page(&activation_host, cx);
            })
            .detach();
        }
        spawn_command_loop(command_rx, host, loaded_stamp, tracker, toast_host, cx);
    });
    core_daemon::cleanup(&config);
    Ok(())
}

fn spawn_command_loop(
    command_rx: mpsc::Receiver<Command>,
    host: Rc<RefCell<SettingsWindowHost>>,
    loaded_stamp: Rc<RefCell<Option<PanelContractStamp>>>,
    tracker: MonitorTracker,
    toast_host: ToastHost,
    cx: &mut App,
) {
    qol_gpui::command_loop::spawn_command_loop(cx, command_rx, move |cx, command| {
        let host = host.clone();
        let loaded_stamp = loaded_stamp.clone();
        let tracker = tracker.clone();
        let toast_host = toast_host.clone();
        async move {
            match command {
                Command::Open(plugin_id) => {
                    qol_runtime::probe!(
                        "SURFACE_ACTIVATION",
                        "plugin={plugin_id} phase=command outcome=received"
                    );
                    activate(host.clone(), loaded_stamp, tracker, plugin_id, &cx).await;
                    remember_active_page(&host, &cx);
                    LoopFlow::Continue
                }
                Command::Toast(toast) => {
                    let ToastCommand {
                        group,
                        source,
                        mark,
                        title,
                        body,
                        level,
                        action,
                        artifact,
                        layout,
                        activate,
                        meta,
                    } = *toast;
                    show_toast_in_host(
                        toast_host, group, source, mark, title, body, level, action, artifact,
                        layout, activate, meta, &cx,
                    );
                    LoopFlow::Continue
                }
                Command::ThemeChanged => {
                    let _ = cx.update(|cx| cx.refresh_windows());
                    LoopFlow::Continue
                }
                Command::PluginsChanged => {
                    refresh_open_panel(host, loaded_stamp, tracker, &cx).await;
                    LoopFlow::Continue
                }
                Command::Kill => {
                    remember_active_page(&host, &cx);
                    qol_runtime::probe!(
                        "SURFACE_ACTIVATION",
                        "plugin=none phase=host outcome=stop_requested"
                    );
                    LoopFlow::Stop
                }
            }
        }
    });
}

fn remember_active_page(host: &Rc<RefCell<SettingsWindowHost>>, cx: &gpui::AsyncApp) {
    let host = host.clone();
    let _ = cx.update(move |cx| host.borrow_mut().remember_active_page(cx));
}

fn notice_timeout(tone: CustomPanelNoticeTone) -> Option<Duration> {
    match tone {
        CustomPanelNoticeTone::Failure => Some(Duration::from_secs(8)),
        CustomPanelNoticeTone::Success => None,
    }
}

fn custom_notifier(toast_host: ToastHost) -> CustomPanelNotifier {
    Rc::new(move |tone, message, cx| {
        let toast = Toast::new(
            qol_conventions::SETTINGS_SURFACE_DISPLAY_NAME,
            message,
            ToastLayout::default(),
        )
        .source(qol_conventions::SETTINGS_SURFACE_DISPLAY_NAME)
        .tone(match tone {
            CustomPanelNoticeTone::Success => ToastTone::Success,
            CustomPanelNoticeTone::Failure => ToastTone::Danger,
        });
        let toast = if let Some(timeout) = notice_timeout(tone) {
            toast.timeout(timeout)
        } else {
            toast
        };
        if let Err(error) = toast_host.show(toast, cx) {
            log::warn!("[toast] settings notice failed: {error:#}");
        }
    })
}

#[allow(clippy::too_many_arguments)]
fn show_toast_in_host(
    toast_host: ToastHost,
    group: String,
    source: String,
    mark: Option<String>,
    title: String,
    body: String,
    level: String,
    action: Option<(String, String)>,
    artifact: Option<String>,
    layout: Option<NotificationLayout>,
    activate: Option<ToastActivation>,
    meta: NotificationMeta,
    cx: &gpui::AsyncApp,
) {
    let result = cx.update(move |cx| {
        let (anchor, width, height, style) = layout
            .as_ref()
            .map(|layout| {
                (
                    layout.anchor.as_deref(),
                    layout.width,
                    layout.height,
                    layout.style.as_deref(),
                )
            })
            .unwrap_or((None, None, None, None));
        let mut toast = Toast::new(
            title,
            body,
            ToastLayout::for_push(anchor, width, height, style),
        )
        .group(group)
        .source(source)
        .tone(toast_tone(&level));
        if let Some(mark) = mark.as_deref().and_then(qol_theme::Mark::from_name) {
            toast = toast.mark(mark);
        }
        if let Some(value) = layout.and_then(|layout| layout.value) {
            toast = toast.value(value);
        }
        if let Some(path) = artifact {
            toast = toast.artifact(path);
        } else if let Some((label, payload)) = action {
            let open = payload.clone();
            toast = toast
                .action(label, move |_cx| crate::paths::open_url(&open))
                .on_activate(move |_cx| crate::paths::open_url(&payload));
        } else if let Some(activate) = activate {
            toast = toast.on_activate(move |cx| {
                activate.run(cx);
                Ok(())
            });
        }
        let toast = apply_meta(toast, meta);
        if let Err(error) = toast_host.show(toast, cx) {
            log::warn!("[toast] render failed: {error:#}");
        }
    });
    if let Err(error) = result {
        log::warn!("[toast] app update failed: {error:#}");
    }
}

fn apply_meta(toast: Toast, meta: NotificationMeta) -> Toast {
    let toast = match meta.duration_ms {
        Some(0) => toast.persistent(),
        Some(ms) => toast.timeout(Duration::from_millis(ms)),
        None => toast,
    };
    let toast = match meta.key {
        Some(key) => toast.key(key),
        None => toast,
    };
    match meta.image {
        Some(path) => toast.image(path),
        None => toast,
    }
}

fn toast_tone(level: &str) -> ToastTone {
    match level {
        "info" => ToastTone::Info,
        "warn" => ToastTone::Warning,
        "error" => ToastTone::Danger,
        _ => ToastTone::Neutral,
    }
}

async fn refresh_open_panel(
    host: Rc<RefCell<SettingsWindowHost>>,
    loaded_stamp: Rc<RefCell<Option<PanelContractStamp>>>,
    tracker: MonitorTracker,
    cx: &gpui::AsyncApp,
) {
    let focus_host = host.clone();
    let Ok(Some(focus)) = cx.update(move |cx| focus_host.borrow_mut().active_source_id(cx)) else {
        return;
    };
    let loaded = cx
        .background_spawn(async move { load_unified_panel_with_stamp() })
        .await;
    let refreshed = match loaded {
        Ok((mut panel, runtimes, stamp)) => {
            panel.focus = Some(focus);
            match qol_gpui::settings_panel::prepare_many_from_async(panel, runtimes, cx).await {
                Ok(prepared) => {
                    let custom_factories = super::native_tools::factories(CoreTool::Plugins);
                    let result = cx
                        .update(move |cx| {
                            host.borrow_mut().refresh_prepared(
                                prepared,
                                custom_factories,
                                &tracker,
                                cx,
                            )
                        })
                        .and_then(|result| result);
                    if matches!(result, Ok(true)) {
                        *loaded_stamp.borrow_mut() = Some(stamp);
                    }
                    result
                }
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    };
    if let Err(error) = refreshed {
        log::warn!("Settings panel could not reload its plugin list: {error:#}");
    }
}

async fn activate(
    host: Rc<RefCell<SettingsWindowHost>>,
    loaded_stamp: Rc<RefCell<Option<PanelContractStamp>>>,
    tracker: MonitorTracker,
    plugin_id: String,
    cx: &gpui::AsyncApp,
) {
    cx.background_spawn(async { super::native_tools::check_updates() })
        .await;
    let previous_stamp = loaded_stamp.borrow().clone();
    let contracts_stale = match previous_stamp {
        Some(previous) => {
            cx.background_spawn(async move {
                current_panel_contract_stamp().is_ok_and(|current| current != previous)
            })
            .await
        }
        None => false,
    };
    if let Some(tool) = CoreTool::from_wire_id(&plugin_id) {
        let page_id = tool.page_wire_id().to_string();
        let force_replace =
            contracts_stale || matches!(tool, CoreTool::AddHotkey | CoreTool::AddShortcut);
        let focused = if force_replace {
            Ok(false)
        } else {
            let activation_host = host.clone();
            let activation_tracker = tracker.clone();
            let page_id = page_id.clone();
            cx.update(move |cx| {
                activation_host
                    .borrow_mut()
                    .present_active(&page_id, &activation_tracker, cx)
            })
        };
        if matches!(focused, Ok(true)) {
            qol_runtime::probe!(
                "SURFACE_ACTIVATION",
                "tool={} phase=activate outcome=focused visible_windows=1",
                tool.wire_id()
            );
            return;
        }
        let loaded = cx
            .background_spawn(async move { load_unified_panel_with_stamp() })
            .await;
        let activation = match loaded {
            Ok((mut panel, runtimes, stamp)) => {
                if !panel
                    .sources
                    .iter()
                    .any(|source| source.plugin_id == page_id)
                {
                    Err(anyhow::anyhow!(
                        "core settings source is not available in the unified panel"
                    ))
                } else {
                    panel.focus = Some(page_id);
                    match qol_gpui::settings_panel::prepare_many_from_async(panel, runtimes, cx)
                        .await
                    {
                        Ok(prepared) => {
                            let activation_host = host.clone();
                            let activation_tracker = tracker.clone();
                            let custom_factories = super::native_tools::factories(tool);
                            let result = cx
                                .update(move |cx| {
                                    let mut host = activation_host.borrow_mut();
                                    if force_replace {
                                        host.activate_prepared_with_custom_force(
                                            prepared,
                                            custom_factories,
                                            &activation_tracker,
                                            cx,
                                        )
                                    } else {
                                        host.activate_prepared_with_custom(
                                            prepared,
                                            custom_factories,
                                            &activation_tracker,
                                            cx,
                                        )
                                    }
                                })
                                .and_then(|result| result);
                            if result.is_ok() {
                                *loaded_stamp.borrow_mut() = Some(stamp);
                            }
                            result
                        }
                        Err(error) => Err(error),
                    }
                }
            }
            Err(error) => Err(error),
        };
        match activation {
            Ok(activation) => qol_runtime::probe!(
                "SURFACE_ACTIVATION",
                "tool={} phase=activate outcome={} visible_windows=1",
                tool.wire_id(),
                activation_name(activation)
            ),
            Err(error) => {
                qol_runtime::probe!(
                    "SURFACE_ACTIVATION",
                    "tool={} phase=activate outcome=failed error={error}",
                    tool.wire_id()
                );
            }
        }
        return;
    }
    if !contracts_stale {
        let focused_host = host.clone();
        let focused_tracker = tracker.clone();
        let focused_plugin_id = plugin_id.clone();
        match cx.update(move |cx| {
            focused_host
                .borrow_mut()
                .present_active(&focused_plugin_id, &focused_tracker, cx)
        }) {
            Ok(true) => {
                qol_runtime::probe!(
                    "SURFACE_ACTIVATION",
                    "plugin={plugin_id} phase=activate outcome=focused visible_windows=1"
                );
                return;
            }
            Ok(false) => {}
            Err(error) => {
                #[cfg(not(debug_assertions))]
                let _ = &error;
                qol_runtime::probe!(
                    "SURFACE_ACTIVATION",
                    "plugin={plugin_id} phase=activate outcome=app_update_failed error={error}"
                );
                return;
            }
        }
    }

    let loaded = cx
        .background_spawn(async move { load_unified_panel_with_stamp() })
        .await;
    let activation = match loaded {
        Ok((mut panel, runtimes, stamp)) => {
            if !panel
                .sources
                .iter()
                .any(|source| source.plugin_id == plugin_id)
            {
                Err(match load_panel(&plugin_id) {
                    Ok(_) => {
                        anyhow::anyhow!("plugin is not available in the unified settings panel")
                    }
                    Err(error) => error,
                })
            } else {
                panel.focus = Some(plugin_id.clone());
                match qol_gpui::settings_panel::prepare_many_from_async(panel, runtimes, cx).await {
                    Ok(prepared) => {
                        let activation_host = host.clone();
                        let custom_factories = super::native_tools::factories(CoreTool::Shortcuts);
                        let result = cx
                            .update(move |cx| {
                                let mut host = activation_host.borrow_mut();
                                if contracts_stale {
                                    host.activate_prepared_with_custom_force(
                                        prepared,
                                        custom_factories,
                                        &tracker,
                                        cx,
                                    )
                                } else {
                                    host.activate_prepared_with_custom(
                                        prepared,
                                        custom_factories,
                                        &tracker,
                                        cx,
                                    )
                                }
                            })
                            .and_then(|result| result);
                        if result.is_ok() {
                            *loaded_stamp.borrow_mut() = Some(stamp);
                        }
                        result
                    }
                    Err(error) => Err(error),
                }
            }
        }
        Err(error) => Err(error),
    };
    match activation {
        Ok(activation) => {
            #[cfg(not(debug_assertions))]
            let _ = &activation;
            qol_runtime::probe!(
                "SURFACE_ACTIVATION",
                "plugin={plugin_id} phase=activate outcome={} visible_windows=1",
                activation_name(activation)
            )
        }
        Err(error) => {
            #[cfg(not(debug_assertions))]
            let _ = &error;
            qol_runtime::probe!(
                "SURFACE_ACTIVATION",
                "plugin={plugin_id} phase=activate outcome=failed error={error}"
            );
        }
    }
}

fn load_panel(plugin_id: &str) -> anyhow::Result<(SettingsPanel, SettingsRuntime)> {
    if plugin_id == qol_conventions::CORE_PANEL_ID {
        return Ok(load_core_panel());
    }
    load_plugin_panel(plugin_id)
}

fn load_core_panel() -> (SettingsPanel, SettingsRuntime) {
    let mut panel = SettingsPanel::single(
        qol_conventions::CORE_PANEL_ID.to_string(),
        include_str!("core-config.toml").to_string(),
        qol_conventions::SETTINGS_SURFACE_DISPLAY_NAME.to_string(),
    );
    panel.sources[0].heading = "General".to_string();
    let runtime = SettingsRuntime::tray_core();
    (panel, runtime)
}

fn notifications_source() -> (PanelSource, SettingsRuntime) {
    let plugin_id = CoreTool::Notifications.wire_id();
    (
        PanelSource {
            plugin_id: plugin_id.to_string(),
            contract: include_str!("notifications-config.toml").to_string(),
            heading: "Notifications".to_string(),
            group: PanelSourceGroup::Core,
            custom: false,
            mark: qol_theme::Mark::Notifications,
        },
        SettingsRuntime::tray(plugin_id),
    )
}

fn load_plugin_panel(plugin_id: &str) -> anyhow::Result<(SettingsPanel, SettingsRuntime)> {
    load_plugin_panel_with(plugin_id, &host_defaults::row_for_plugin)
}

fn load_plugin_panel_with(
    plugin_id: &str,
    host_rows: HostRows<'_>,
) -> anyhow::Result<(SettingsPanel, SettingsRuntime)> {
    let plugin_root = crate::plugins::paths::resolve_plugin_root(plugin_id)?;
    let (source, runtime) = load_plugin_source_from_root(plugin_id, &plugin_root, host_rows)?;
    let mut panel = SettingsPanel::single(
        plugin_id.to_string(),
        source.contract,
        format!("{} Settings", source.heading),
    );
    panel.sources[0].heading = source.heading;
    panel.sources[0].mark = source.mark;
    panel.dev = !crate::mode::is_production_mode();
    Ok((panel, runtime))
}

struct PluginSettingsSource {
    contract: String,
    heading: String,
    mark: qol_theme::Mark,
}

type HostRows<'a> = &'a dyn Fn(&str) -> Option<PluginRow>;

const HOST_DEFAULT_ID: &str = qol_gpui::settings_panel::LEAD_SECTION_ID;
const HOST_DEFAULT_POLL: Duration = Duration::from_secs(2);
const HOST_DEFAULT_READ_ONLY_LABEL: &str = "Kept by the system";
const HOST_DEFAULT_SECTION_LABEL: &str = "Default";
const HOST_DEFAULT_SECTION_DESCRIPTION: &str = "Whether qol or the system does this job.";
const BARE_CONTRACT: &str = "schema_version = 1\n";

fn plugin_host_row(
    manifest: &crate::plugins::manifest::PluginManifest,
    plugin_id: &str,
    host_rows: HostRows<'_>,
) -> Option<PluginRow> {
    if manifest.default_for.is_empty() {
        return None;
    }
    host_rows(plugin_id)
}

fn load_plugin_source_from_root(
    plugin_id: &str,
    plugin_root: &Path,
    host_rows: HostRows<'_>,
) -> anyhow::Result<(PluginSettingsSource, SettingsRuntime)> {
    let manifest = crate::plugins::manifest::PluginManifest::read_from_dir(plugin_root)?;
    let row = plugin_host_row(&manifest, plugin_id, host_rows);
    load_plugin_source(plugin_id, plugin_root, &manifest, row.as_ref())
}

fn load_plugin_source(
    plugin_id: &str,
    plugin_root: &Path,
    manifest: &crate::plugins::manifest::PluginManifest,
    row: Option<&PluginRow>,
) -> anyhow::Result<(PluginSettingsSource, SettingsRuntime)> {
    let loaded = crate::plugins::config::load_combined_contracts_from_root(plugin_root)?;
    let contract = settings_contract(plugin_root, loaded.is_some(), row)?;
    let runtime_contract = loaded.and_then(|(_, runtime_contract)| runtime_contract);
    let mut runtime = SettingsRuntime::tray(plugin_id);
    if row.is_some() {
        runtime = runtime.poll_query_every(host_defaults::ROW_QUERY, HOST_DEFAULT_POLL);
    }
    if let Some(runtime_contract) = runtime_contract.as_ref() {
        for (name, query) in &runtime_contract.queries {
            runtime = runtime.poll_query_every(name, Duration::from_millis(query.poll_interval_ms));
            if query.is_pushed_here() {
                runtime = runtime.pushed_query(name);
            }
        }
        for (name, stream) in &runtime_contract.streams {
            runtime = runtime.throttle_stream(name, Duration::from_millis(stream.throttle_ms));
        }
    }
    Ok((
        PluginSettingsSource {
            contract,
            heading: rail_label(manifest),
            mark: crate::features::launcher_apps::icon::manifest_mark(plugin_id, manifest),
        },
        runtime,
    ))
}

fn settings_contract(
    plugin_root: &Path,
    has_contract: bool,
    row: Option<&PluginRow>,
) -> anyhow::Result<String> {
    if !has_contract {
        let Some(row) = row else {
            bail!("plugin has no settings contract");
        };
        return with_host_default_row(BARE_CONTRACT, row);
    }
    let contract =
        std::fs::read_to_string(crate::plugins::paths::config_contract_path(plugin_root))
            .context("failed to read the plugin settings contract")?;
    match row {
        Some(row) => with_host_default_row(&contract, row),
        None => Ok(contract),
    }
}

fn with_host_default_row(contract: &str, row: &PluginRow) -> anyhow::Result<String> {
    let mut table: toml::Table =
        toml::from_str(contract).context("the plugin settings contract is not valid TOML")?;
    put_first(&mut table, "section", host_default_section())?;
    put_first(&mut table, "field", host_default_field(row))?;
    toml::to_string(&table).context("failed to write the plugin settings contract")
}

fn put_first(table: &mut toml::Table, kind: &str, entry: toml::Table) -> anyhow::Result<()> {
    let slot = table
        .entry(kind)
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    let toml::Value::Table(entries) = slot else {
        bail!("the plugin settings contract declares `{kind}` as something other than a table");
    };
    if entries.contains_key(HOST_DEFAULT_ID) {
        bail!("the plugin settings contract already declares {kind} `{HOST_DEFAULT_ID}`");
    }
    let rest = std::mem::take(entries);
    entries.insert(HOST_DEFAULT_ID.to_string(), toml::Value::Table(entry));
    for (id, value) in rest {
        entries.insert(id, value);
    }
    Ok(())
}

fn text(value: &str) -> toml::Value {
    toml::Value::String(value.to_string())
}

fn host_default_section() -> toml::Table {
    toml::Table::from_iter([
        ("label".to_string(), text(HOST_DEFAULT_SECTION_LABEL)),
        (
            "description".to_string(),
            text(HOST_DEFAULT_SECTION_DESCRIPTION),
        ),
    ])
}

fn host_default_field(row: &PluginRow) -> toml::Table {
    let mut field = toml::Table::from_iter([
        ("label".to_string(), text(&row.label)),
        ("description".to_string(), text(&row.description)),
        ("section".to_string(), text(HOST_DEFAULT_ID)),
    ]);
    let control = match &row.control {
        RowControl::Switch { .. } => switch_control(),
        RowControl::Button { label } => button_control(label),
        RowControl::ReadOnly => read_only_control(),
    };
    field.extend(control);
    field
}

fn switch_control() -> toml::Table {
    toml::Table::from_iter([
        ("type".to_string(), text("action")),
        ("action".to_string(), text(host_defaults::ROW_ACTION)),
        ("active_action".to_string(), text(host_defaults::ROW_ACTION)),
        ("active_query".to_string(), text(host_defaults::ROW_QUERY)),
        ("active_value_from".to_string(), text("on")),
        ("variant".to_string(), text("toggle")),
    ])
}

fn button_control(label: &str) -> toml::Table {
    let labels = toml::Table::from_iter([
        ("false".to_string(), text(label)),
        ("true".to_string(), text(label)),
    ]);
    toml::Table::from_iter([
        ("type".to_string(), text("action")),
        ("action".to_string(), text(host_defaults::ROW_ACTION)),
        ("active_query".to_string(), text(host_defaults::ROW_QUERY)),
        ("active_value_from".to_string(), text("on")),
        ("label_map".to_string(), toml::Value::Table(labels)),
    ])
}

fn read_only_control() -> toml::Table {
    let labels =
        toml::Table::from_iter([("read_only".to_string(), text(HOST_DEFAULT_READ_ONLY_LABEL))]);
    toml::Table::from_iter([
        ("type".to_string(), text("status")),
        ("query".to_string(), text(host_defaults::ROW_QUERY)),
        ("value_from".to_string(), text("control")),
        ("label_map".to_string(), toml::Value::Table(labels)),
    ])
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PluginContractStamp {
    id: String,
    path: std::path::PathBuf,
    manifest: Option<[u8; 32]>,
    config: Option<[u8; 32]>,
    runtime: Option<[u8; 32]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PanelContractStamp {
    plugins: Vec<PluginContractStamp>,
}

fn contract_file_digest(path: &Path) -> Option<[u8; 32]> {
    let bytes = std::fs::read(path).ok()?;
    Some(Sha256::digest(bytes).into())
}

fn stamp_for_resolved(resolved: &[crate::plugins::resolver::ResolvedPlugin]) -> PanelContractStamp {
    let mut plugins: Vec<PluginContractStamp> = resolved
        .iter()
        .map(|plugin| PluginContractStamp {
            id: plugin.id.to_string(),
            path: plugin.path.clone(),
            manifest: contract_file_digest(&plugin.path.join("plugin.toml")),
            config: contract_file_digest(&crate::plugins::paths::config_contract_path(
                &plugin.path,
            )),
            runtime: contract_file_digest(&crate::plugins::paths::runable_contract_path(
                &plugin.path,
            )),
        })
        .collect();
    plugins.sort_by(|left, right| {
        left.id
            .cmp(&right.id)
            .then_with(|| left.path.cmp(&right.path))
    });
    PanelContractStamp { plugins }
}

fn current_panel_contract_stamp() -> anyhow::Result<PanelContractStamp> {
    Ok(stamp_for_resolved(&resolved_plugins()?))
}

#[cfg(test)]
fn load_unified_panel() -> anyhow::Result<(SettingsPanel, Vec<SettingsRuntime>)> {
    load_unified_panel_with(&host_defaults::row_for_plugin)
}

fn load_unified_panel_with_stamp(
) -> anyhow::Result<(SettingsPanel, Vec<SettingsRuntime>, PanelContractStamp)> {
    load_unified_panel_inner(&host_defaults::row_for_plugin)
}

struct EligiblePlugin {
    label: String,
    resolved: crate::plugins::resolver::ResolvedPlugin,
    manifest: crate::plugins::manifest::PluginManifest,
    row: Option<PluginRow>,
}

#[cfg(test)]
fn load_unified_panel_with(
    host_rows: HostRows<'_>,
) -> anyhow::Result<(SettingsPanel, Vec<SettingsRuntime>)> {
    let (panel, runtimes, _) = load_unified_panel_inner(host_rows)?;
    Ok((panel, runtimes))
}

fn load_unified_panel_inner(
    host_rows: HostRows<'_>,
) -> anyhow::Result<(SettingsPanel, Vec<SettingsRuntime>, PanelContractStamp)> {
    let (core_panel, core_runtime) = load_core_panel();
    let mut sources = vec![core_panel
        .sources
        .into_iter()
        .next()
        .expect("core panel has one source")];
    let mut runtimes = vec![core_runtime];
    let (notifications_source, notifications_runtime) = notifications_source();
    sources.push(notifications_source);
    runtimes.push(notifications_runtime);
    for (tool, heading, mark) in [
        (CoreTool::Shortcuts, "Shortcuts", qol_theme::Mark::Shortcuts),
        (CoreTool::Hotkeys, "Hotkeys", qol_theme::Mark::Hotkeys),
        (CoreTool::Updates, "Updates", qol_theme::Mark::Updates),
        (
            CoreTool::LinkedDevices,
            "Linked devices",
            qol_theme::Mark::LinkedDevices,
        ),
        (CoreTool::Profiles, "Profiles", qol_theme::Mark::Profiles),
        (CoreTool::Plugins, "Plugins", qol_theme::Mark::Plugins),
    ] {
        sources.push(PanelSource {
            plugin_id: tool.wire_id().to_string(),
            contract: String::new(),
            heading: heading.to_string(),
            group: PanelSourceGroup::Core,
            custom: true,
            mark,
        });
        runtimes.push(SettingsRuntime::empty());
    }
    let mut eligible = Vec::new();
    let resolved = resolved_plugins()?;
    let stamp = stamp_for_resolved(&resolved);
    let installed_plugins = resolved.len();
    for resolved in resolved {
        let manifest = match crate::plugins::manifest::PluginManifest::read_from_dir(&resolved.path)
        {
            Ok(manifest) => manifest,
            Err(error) => {
                log::warn!("unified settings skips {}: {error:#}", resolved.id);
                continue;
            }
        };
        if !manifest.plugin.supports_current_platform() {
            continue;
        }
        let row = plugin_host_row(&manifest, resolved.id.as_str(), host_rows);
        if row.is_none() && !crate::plugins::paths::has_config(&resolved.path) {
            continue;
        }
        eligible.push(EligiblePlugin {
            label: rail_label(&manifest),
            resolved,
            manifest,
            row,
        });
    }
    eligible.sort_by(|left, right| left.label.cmp(&right.label));
    for EligiblePlugin {
        resolved,
        manifest,
        row,
        ..
    } in eligible
    {
        let plugin_id = resolved.id.to_string();
        match load_plugin_source(&plugin_id, &resolved.path, &manifest, row.as_ref()) {
            Ok((source, runtime)) => {
                sources.push(PanelSource {
                    plugin_id,
                    contract: source.contract,
                    heading: source.heading,
                    group: PanelSourceGroup::Plugin,
                    custom: false,
                    mark: source.mark,
                });
                runtimes.push(runtime);
            }
            Err(error) => {
                log::warn!("unified settings skips {plugin_id}: {error:#}");
            }
        }
    }
    Ok((
        SettingsPanel {
            sources,
            heading: qol_conventions::SETTINGS_SURFACE_DISPLAY_NAME.to_string(),
            focus: None,
            attention: Some(AttentionFeed {
                runtime: SettingsRuntime::tray_core(),
                query: "attention".to_string(),
            }),
            version: Some(format!("Version {}", crate::updates::current_version()).into()),
            installed_plugins: Some(installed_plugins),
            dev: !crate::mode::is_production_mode(),
        },
        runtimes,
        stamp,
    ))
}

fn resolved_plugins() -> anyhow::Result<Vec<crate::plugins::resolver::ResolvedPlugin>> {
    let plugins_dir = crate::plugins::PluginLoader::ensure_plugin_dir()?;
    let config_dir = crate::paths::shared_config_dir()?;
    let registry = crate::plugins::registry::ensure_registry_initialized(&config_dir, &plugins_dir)
        .map_err(|error| anyhow::anyhow!("plugin registry is unavailable: {error}"))?;
    Ok(crate::plugins::resolver::resolve_effective_registry(&registry, &config_dir).plugins)
}

fn rail_label(manifest: &crate::plugins::manifest::PluginManifest) -> String {
    let menu_label = manifest.menu.label.trim();
    if !menu_label.is_empty() {
        return menu_label.to_string();
    }
    manifest.plugin.name.trim().to_string()
}

fn forward_open(plugin_id: &str) -> bool {
    let config = config();
    matches!(
        core_daemon::send_request(
            &config,
            "open",
            serde_json::json!({ "plugin_id": plugin_id }),
            Duration::from_millis(500),
        ),
        Ok(DaemonResponse::Handled { .. })
    )
}

#[allow(clippy::too_many_arguments)]
pub(in crate::settings_surface) fn show_toast(
    source: crate::settings_surface::ToastSource<'_>,
    title: &str,
    body: &str,
    level: &str,
    action: Option<(&str, &str)>,
    artifact: Option<&str>,
    layout: Option<NotificationLayout>,
    activate: Option<crate::settings_surface::ToastActivate<'_>>,
    meta: NotificationMeta,
) -> anyhow::Result<bool> {
    let config = config();
    let action =
        action.map(|(label, payload)| serde_json::json!({ "label": label, "payload": payload }));
    let activate = activate.map(|activate| match activate {
        crate::settings_surface::ToastActivate::Plugin { plugin, request } => serde_json::json!({
            "plugin": plugin,
            "action": request.action,
            "input": request.input,
        }),
        crate::settings_surface::ToastActivate::MirrorBanner { id } => serde_json::json!({
            "mirror_banner_id": id,
        }),
    });
    Ok(matches!(
        core_daemon::send_request(
            &config,
            "toast",
            serde_json::json!({
                "group": source.group,
                "source": source.name,
                "mark": source.mark,
                "title": title,
                "body": body,
                "level": level,
                "action": action,
                "artifact": artifact,
                "layout": layout,
                "activate": activate,
                "meta": meta,
            }),
            Duration::from_millis(500),
        ),
        Ok(DaemonResponse::Handled { .. })
    ))
}

fn parse_request(request: &DaemonRequest) -> ReadResult<Command> {
    match request.action.as_str() {
        "ping" => ReadResult::Handled,
        "kill" => ReadResult::Command(Command::Kill),
        "plugins" => ReadResult::Command(Command::PluginsChanged),
        action if action == "theme" || action.starts_with("theme ") => {
            ReadResult::Command(Command::ThemeChanged)
        }
        "open" => request
            .input
            .get("plugin_id")
            .and_then(serde_json::Value::as_str)
            .filter(|plugin_id| crate::paths::is_safe_path_component(plugin_id))
            .map(|plugin_id| ReadResult::Command(Command::Open(plugin_id.to_string())))
            .unwrap_or_else(|| ReadResult::Error("open requires a valid plugin_id".into())),
        "toast" => {
            let text = |key: &str| {
                request
                    .input
                    .get(key)
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string)
            };
            let title = request
                .input
                .get("title")
                .and_then(serde_json::Value::as_str);
            let body = request
                .input
                .get("body")
                .and_then(serde_json::Value::as_str);
            let level = request
                .input
                .get("level")
                .and_then(serde_json::Value::as_str);
            let action = request
                .input
                .get("action")
                .and_then(serde_json::Value::as_object)
                .and_then(validated_action);
            let artifact = request
                .input
                .get("artifact")
                .and_then(serde_json::Value::as_str)
                .filter(|artifact| crate::paths::is_existing_absolute_path(artifact))
                .map(str::to_string);
            let layout = request
                .input
                .get("layout")
                .and_then(|value| serde_json::from_value::<NotificationLayout>(value.clone()).ok());
            let activate = request.input.get("activate").and_then(validated_activation);
            let meta = validated_meta(request.input.get("meta"));
            match (title, body, level) {
                (Some(title), Some(body), Some(level)) => {
                    ReadResult::Command(Command::Toast(Box::new(ToastCommand {
                        group: text("group").or(text("source")).unwrap_or_default(),
                        source: text("source").unwrap_or_default(),
                        mark: text("mark"),
                        title: title.to_string(),
                        body: body.to_string(),
                        level: level.to_string(),
                        action,
                        artifact,
                        layout,
                        activate,
                        meta,
                    })))
                }
                _ => ReadResult::Error("toast requires title, body and level".into()),
            }
        }
        _ => ReadResult::Fallback,
    }
}

fn validated_meta(meta: Option<&serde_json::Value>) -> NotificationMeta {
    let mut meta = meta
        .and_then(|value| serde_json::from_value::<NotificationMeta>(value.clone()).ok())
        .unwrap_or_default();
    meta.image = meta
        .image
        .filter(|image| crate::paths::is_existing_absolute_path(image));
    meta
}

fn validated_action(
    action: &serde_json::Map<String, serde_json::Value>,
) -> Option<(String, String)> {
    let label = action.get("label").and_then(serde_json::Value::as_str)?;
    let payload = action.get("payload").and_then(serde_json::Value::as_str)?;
    if label.trim().is_empty() {
        return None;
    }
    if !crate::paths::is_existing_absolute_path(payload) {
        return None;
    }
    Some((label.to_string(), payload.to_string()))
}

fn activation_name(activation: SettingsActivation) -> &'static str {
    match activation {
        SettingsActivation::Focused => "focused",
        SettingsActivation::Opened => "opened",
        SettingsActivation::Replaced => "replaced",
    }
}

#[cfg(test)]
mod tests {
    use super::ToastCommand;
    use qol_plugin_daemon::daemon::ReadResult;
    use qol_runtime::protocol::{DaemonRequest, NotificationMeta};

    use super::{
        config, notice_timeout, parse_request, spawn_replacement_after_handover, Command,
        HostReadiness,
    };

    #[test]
    fn notice_timeout_gives_failure_a_fixed_lifetime_and_success_the_tone_default() {
        use std::time::Duration;

        use qol_gpui::settings_panel::CustomPanelNoticeTone;

        assert_eq!(
            notice_timeout(CustomPanelNoticeTone::Failure),
            Some(Duration::from_secs(8))
        );
        assert_eq!(notice_timeout(CustomPanelNoticeTone::Success), None);
    }

    #[test]
    fn manager_shutdown_contacts_only_the_isolated_settings_host() {
        use std::io::{BufRead, Write};

        let super::SocketSource::Path(path) = config().socket else {
            panic!("settings host must have an explicit socket");
        };
        assert!(!path.starts_with(qol_config::runtime_dir().unwrap()));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let listener = qol_runtime::local_ipc::bind_listener(&path).unwrap();
        let responder = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            drop(listener);
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut line = String::new();
            std::io::BufReader::new(&stream)
                .read_line(&mut line)
                .unwrap();
            let request: DaemonRequest = serde_json::from_str(&line).unwrap();
            assert_eq!(request.action, "kill");
            stream.write_all(b"{\"status\":\"handled\"}\n").unwrap();
        });
        crate::plugins::PluginManager::new().shutdown();
        responder.join().unwrap();
    }

    #[test]
    fn core_panel_carries_every_wired_field_in_a_valid_contract() {
        let (panel, _runtime) = super::load_core_panel();
        assert_eq!(panel.primary_plugin_id(), qol_conventions::CORE_PANEL_ID);
        assert_eq!(
            panel.heading,
            qol_conventions::SETTINGS_SURFACE_DISPLAY_NAME
        );
        let spec = qol_config::contract::parse_spec_str(&panel.sources[0].contract)
            .expect("core contract must parse");
        for (name, kind) in [
            ("native_theme", qol_config::contract::FieldKind::Select),
            ("accent", qol_config::contract::FieldKind::Select),
            ("residency", qol_config::contract::FieldKind::Boolean),
            (
                "try_pull_request_builds",
                qol_config::contract::FieldKind::Boolean,
            ),
        ] {
            let field = spec.field(name).unwrap_or_else(|| panic!("missing {name}"));
            assert_eq!(field.kind, kind, "wrong kind for {name}");
        }
        for moved in ["handler", "message_seconds", "do_not_disturb"] {
            assert!(
                spec.field(moved).is_none(),
                "{moved} lives on Notifications"
            );
        }
        assert!(spec.field("profile").is_none(), "profile lives on Profiles");
        qol_config::normalized::resolve_config(&spec, &serde_json::json!({}))
            .expect("core contract must resolve with no stored values");
    }

    #[test]
    fn settings_read_a_plugin_from_its_installed_copy_when_its_dev_link_is_gone() {
        use crate::plugins::registry::{Entry, Registry, Slot, SlotSource};

        let root = tempfile::TempDir::new().unwrap();
        let _paths = crate::paths::push_test_path_root(root.path());
        let installed = root.path().join("installed").join("plugin-foo");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::write(
            installed.join("plugin.toml"),
            "[plugin]\nid = \"plugin-foo\"\nname = \"Foo\"\ndescription = \"\"\nversion = \"1.0.0\"\n\n[capabilities]\ngpui = true\n\n[menu]\nlabel = \"Foo\"\nitems = []\n",
        )
        .unwrap();
        std::fs::write(
            installed.join("qol-config.toml"),
            "schema_version = 1\ntitle = \"Foo\"\ndescription = \"Foo settings.\"\n\n[field.enabled]\ntype = \"boolean\"\nconfig_key = \"general.enabled\"\nlabel = \"Enabled\"\ndefault = true\n",
        )
        .unwrap();
        let deleted_worktree = root.path().join("deleted-worktree").join("plugin-foo");
        let config_dir = crate::paths::shared_config_dir().unwrap();
        std::fs::create_dir_all(&config_dir).unwrap();
        crate::plugins::registry::save_registry(
            &config_dir,
            &Registry {
                version: 1,
                entries: vec![Entry {
                    id: "plugin-foo".to_string(),
                    active: Slot {
                        path: deleted_worktree.clone(),
                        source: SlotSource::DevLink {
                            origin_path: deleted_worktree,
                        },
                    },
                    fallback: Some(Slot {
                        path: installed,
                        source: SlotSource::ReleaseAsset,
                    }),
                }],
            },
        )
        .unwrap();

        let (unified, _) = super::load_unified_panel().unwrap();
        let listed = unified
            .sources
            .iter()
            .find(|source| source.plugin_id == "plugin-foo")
            .expect("the unified settings list plugin-foo");
        assert_eq!(listed.heading, "Foo");
        let (single, _) = super::load_plugin_panel("plugin-foo").unwrap();
        assert_eq!(single.sources[0].heading, "Foo");
    }

    fn register_test_plugin(plugin_id: &str, plugin_root: &std::path::Path) {
        use crate::plugins::registry::{Entry, Registry, Slot, SlotSource};
        let config_dir = crate::paths::shared_config_dir().unwrap();
        std::fs::create_dir_all(&config_dir).unwrap();
        let mut registry =
            crate::plugins::registry::load_registry(&config_dir).unwrap_or(Registry {
                version: 1,
                entries: Vec::new(),
            });
        registry.entries.push(Entry {
            id: plugin_id.to_string(),
            active: Slot {
                path: plugin_root.to_path_buf(),
                source: SlotSource::ReleaseAsset,
            },
            fallback: None,
        });
        crate::plugins::registry::save_registry(&config_dir, &registry).unwrap();
    }

    const TEST_CONTRACT: &str = r#"schema_version = 1
title = "Test"

[field.enabled]
type = "boolean"
label = "Enabled"
default = true
"#;

    fn install_test_plugin(
        root: &std::path::Path,
        plugin_id: &str,
        manifest: &str,
        contract: Option<&str>,
    ) {
        let installed = root.join("installed").join(plugin_id);
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::write(installed.join("plugin.toml"), manifest).unwrap();
        if let Some(contract) = contract {
            std::fs::write(installed.join("qol-config.toml"), contract).unwrap();
        }
        register_test_plugin(plugin_id, &installed);
    }

    #[test]
    fn a_plugin_without_a_contract_has_no_settings_page() {
        let root = tempfile::TempDir::new().unwrap();
        let _paths = crate::paths::push_test_path_root(root.path());
        install_test_plugin(
            root.path(),
            "plugin-session",
            r#"[plugin]
id = "plugin-session"
name = "Session"
description = "Lock the screen."
version = "1.0.0"

[action.lock]
label = "Lock Screen"
args = ["lock"]

[menu]
label = "Session"
items = []

[[shortcuts]]
id = "lock"
name = "Lock Screen"
action = "lock"
"#,
            None,
        );

        let (unified, _) = super::load_unified_panel().unwrap();
        assert!(
            unified
                .sources
                .iter()
                .all(|source| source.plugin_id != "plugin-session"),
            "the rail lists no page for a plugin with nothing to set"
        );
        let refused = super::load_plugin_panel("plugin-session").err();
        assert!(
            refused.is_some_and(|error| format!("{error:#}").contains("no settings contract")),
            "opening its settings directly finds no page either"
        );
    }

    const HOST_ROW_CONTRACT: &str = r#"schema_version = 1
title = "Files"

[section.tools]
label = "Tools"

[field.enabled]
type = "boolean"
label = "Enabled"
default = true

[field.tool]
type = "boolean"
label = "Tool"
section = "tools"
default = false
"#;

    fn host_row_manifest(plugin_id: &str, declares_role: bool) -> String {
        let role = if declares_role {
            "\n[[default_for]]\nrole = \"folder.open\"\naction = \"open\"\n"
        } else {
            ""
        };
        format!(
            "[plugin]\nid = \"{plugin_id}\"\nname = \"Files\"\ndescription = \"\"\nversion = \"1.0.0\"\n\n[menu]\nlabel = \"Files\"\nitems = []\n\n[action.open]\nlabel = \"Open\"\nargs = [\"open\"]\n{role}"
        )
    }

    fn host_row(control: qol_host_defaults::RowControl) -> super::PluginRow {
        super::PluginRow {
            label: "Use instead of Nemo".to_string(),
            description: "Opens folders in qol.".to_string(),
            control,
        }
    }

    fn switch_row() -> super::PluginRow {
        host_row(qol_host_defaults::RowControl::Switch { on: false })
    }

    fn keys<V>(map: &qol_config::contract::IndexMap<String, V>) -> Vec<&str> {
        map.keys().map(String::as_str).collect()
    }

    #[test]
    fn a_host_row_is_the_first_section_and_field_of_a_plugin_with_a_contract() {
        let root = tempfile::TempDir::new().unwrap();
        let _paths = crate::paths::push_test_path_root(root.path());
        install_test_plugin(
            root.path(),
            "plugin-files",
            &host_row_manifest("plugin-files", true),
            Some(HOST_ROW_CONTRACT),
        );

        let (unified, _) = super::load_unified_panel_with(&|_| Some(switch_row())).unwrap();
        let listed = unified
            .sources
            .iter()
            .find(|source| source.plugin_id == "plugin-files")
            .expect("plugin-files is listed");
        let spec = qol_config::contract::parse_spec_str(&listed.contract).unwrap();
        assert_eq!(keys(&spec.sections), ["host_default", "tools"]);
        assert_eq!(keys(&spec.fields), ["host_default", "enabled", "tool"]);
        let field = spec.field("host_default").unwrap();
        assert_eq!(field.kind, qol_config::contract::FieldKind::Action);
        assert_eq!(field.label.as_deref(), Some("Use instead of Nemo"));
        assert_eq!(field.section.as_deref(), Some("host_default"));
        assert_eq!(
            field.action.as_deref(),
            Some(super::host_defaults::ROW_ACTION)
        );
        assert_eq!(
            field.active_query.as_deref(),
            Some(super::host_defaults::ROW_QUERY)
        );
        assert_eq!(field.active_value_from.as_deref(), Some("on"));
        assert_eq!(field.variant.as_deref(), Some("toggle"));
        assert!(
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).is_ok(),
            "the injected contract resolves"
        );
        assert_eq!(
            spec.section("tools").unwrap().label.as_deref(),
            Some("Tools")
        );
    }

    #[test]
    fn the_host_default_section_has_its_own_label_and_a_description() {
        let row = switch_row();
        let contract = super::with_host_default_row(super::BARE_CONTRACT, &row).unwrap();
        let spec = qol_config::contract::parse_spec_str(&contract).unwrap();
        let section = spec.section("host_default").unwrap();
        let field = spec.field("host_default").unwrap();
        let section_label = section.label.as_deref().unwrap_or_default().trim();
        let field_label = field.label.as_deref().unwrap_or_default().trim();
        assert!(!section_label.is_empty());
        assert!(!section_label.eq_ignore_ascii_case(field_label));
        assert!(section
            .description
            .as_deref()
            .is_some_and(|description| !description.trim().is_empty()));
    }

    #[test]
    fn a_plugin_that_declares_a_role_without_a_contract_gets_a_one_row_page() {
        let root = tempfile::TempDir::new().unwrap();
        let _paths = crate::paths::push_test_path_root(root.path());
        install_test_plugin(
            root.path(),
            "plugin-files",
            &host_row_manifest("plugin-files", true),
            None,
        );

        let (unified, runtimes) = super::load_unified_panel_with(&|_| Some(switch_row())).unwrap();
        let index = unified
            .sources
            .iter()
            .position(|source| source.plugin_id == "plugin-files")
            .expect("the rail lists the plugin");
        assert_eq!(runtimes.len(), unified.sources.len());
        let spec = qol_config::contract::parse_spec_str(&unified.sources[index].contract).unwrap();
        assert_eq!(keys(&spec.sections), ["host_default"]);
        assert_eq!(keys(&spec.fields), ["host_default"]);

        let (single, _) = super::load_plugin_panel_with("plugin-files", &|_| Some(switch_row()))
            .expect("opening its settings directly finds the page");
        assert_eq!(single.sources[0].contract, unified.sources[index].contract);

        let (without_row, _) = super::load_unified_panel_with(&|_| None).unwrap();
        assert!(
            without_row
                .sources
                .iter()
                .all(|source| source.plugin_id != "plugin-files"),
            "a role the host cannot show leaves no page"
        );
        let refused = super::load_plugin_panel_with("plugin-files", &|_| None).err();
        assert!(refused.is_some_and(|error| format!("{error:#}").contains("no settings contract")));
    }

    #[test]
    fn a_plugin_without_a_declared_role_keeps_its_contract_untouched() {
        let root = tempfile::TempDir::new().unwrap();
        let _paths = crate::paths::push_test_path_root(root.path());
        install_test_plugin(
            root.path(),
            "plugin-files",
            &host_row_manifest("plugin-files", false),
            Some(HOST_ROW_CONTRACT),
        );

        let (unified, _) = super::load_unified_panel_with(&|_| Some(switch_row())).unwrap();
        let listed = unified
            .sources
            .iter()
            .find(|source| source.plugin_id == "plugin-files")
            .expect("plugin-files is listed");
        assert_eq!(listed.contract, HOST_ROW_CONTRACT);
    }

    #[test]
    fn a_button_row_and_a_read_only_row_map_to_their_own_fields() {
        use qol_config::contract::FieldKind;
        use qol_host_defaults::RowControl;

        let button = host_row(RowControl::Button {
            label: "Allow".to_string(),
        });
        let contract = super::with_host_default_row(HOST_ROW_CONTRACT, &button).unwrap();
        let spec = qol_config::contract::parse_spec_str(&contract).unwrap();
        let field = spec.field("host_default").unwrap();
        assert_eq!(field.kind, FieldKind::Action);
        assert_eq!(field.variant, None);
        let labels = field.label_map.as_ref().unwrap();
        assert_eq!(labels.get("false").map(String::as_str), Some("Allow"));
        assert_eq!(labels.get("true").map(String::as_str), Some("Allow"));
        assert!(qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).is_ok());

        let read_only = host_row(RowControl::ReadOnly);
        let contract = super::with_host_default_row(HOST_ROW_CONTRACT, &read_only).unwrap();
        let spec = qol_config::contract::parse_spec_str(&contract).unwrap();
        let field = spec.field("host_default").unwrap();
        assert_eq!(field.kind, FieldKind::Status);
        assert_eq!(
            field.query.as_deref(),
            Some(super::host_defaults::ROW_QUERY)
        );
        assert_eq!(field.action, None);
        assert!(qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).is_ok());
    }

    #[test]
    fn a_contract_that_already_declares_the_host_row_is_refused() {
        let contract = format!(
            "{HOST_ROW_CONTRACT}\n[field.host_default]\ntype = \"boolean\"\ndefault = false\n"
        );
        assert!(super::with_host_default_row(&contract, &switch_row()).is_err());
    }

    #[test]
    fn unified_rail_renders_a_contract_even_without_gpui_capability() {
        let root = tempfile::TempDir::new().unwrap();
        let _paths = crate::paths::push_test_path_root(root.path());
        let plugin_dir = root.path().join("installed").join("plugin-memory");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("plugin.toml"),
            r#"[plugin]
id = "plugin-memory"
name = "Memory"
description = "Memory settings."
version = "1.0.0"

[menu]
label = "Memory"
items = []
"#,
        )
        .unwrap();
        std::fs::write(
            plugin_dir.join("qol-config.toml"),
            r#"schema_version = 1
title = "Memory"
description = "Author-defined description."

[field.verify_answers]
type = "boolean"
label = "Experimental"
default = false
"#,
        )
        .unwrap();
        register_test_plugin("plugin-memory", &plugin_dir);

        let (unified, _) = super::load_unified_panel().unwrap();
        let listed = unified
            .sources
            .iter()
            .find(|source| source.plugin_id == "plugin-memory")
            .expect("plugin-memory is listed in the rail");
        assert_eq!(listed.heading, "Memory");
        let spec =
            qol_config::contract::parse_spec_str(&listed.contract).expect("author contract parses");
        assert_eq!(
            spec.description.as_deref(),
            Some("Author-defined description."),
            "the rail shows the author's contract"
        );
        assert!(
            spec.fields.contains_key("verify_answers"),
            "the author's fields are visible in the rail"
        );
    }

    #[test]
    fn unified_rail_label_prefers_menu_label_over_plugin_name() {
        let root = tempfile::TempDir::new().unwrap();
        let _paths = crate::paths::push_test_path_root(root.path());
        install_test_plugin(
            root.path(),
            "plugin-monitor",
            r#"[plugin]
id = "plugin-monitor"
name = "Monitor"
description = ""
version = "1.0.0"

[menu]
label = "Display"
items = []
"#,
            Some(TEST_CONTRACT),
        );

        let (unified, _) = super::load_unified_panel().unwrap();
        let listed = unified
            .sources
            .iter()
            .find(|source| source.plugin_id == "plugin-monitor")
            .expect("plugin-monitor is listed");
        assert_eq!(listed.heading, "Display");

        let (single, _) = super::load_plugin_panel("plugin-monitor").unwrap();
        assert_eq!(single.sources[0].heading, "Display");
    }

    #[test]
    fn unified_rail_skips_plugins_that_do_not_support_the_current_platform() {
        let root = tempfile::TempDir::new().unwrap();
        let _paths = crate::paths::push_test_path_root(root.path());
        let current = qol_platform::Os::current().expect("test runs on a supported OS");
        let other_platform = qol_platform::Os::ALL
            .into_iter()
            .find(|os| *os != current)
            .expect("another supported OS exists")
            .name();
        install_test_plugin(
            root.path(),
            "plugin-other-os",
            &format!(
                r#"[plugin]
id = "plugin-other-os"
name = "Other OS"
description = "Only runs on another OS."
version = "1.0.0"
platforms = ["{other_platform}"]

[action.open]
label = "Open"
args = ["open"]

[menu]
label = "Other OS"
items = []
"#
            ),
            Some(TEST_CONTRACT),
        );
        install_test_plugin(
            root.path(),
            "plugin-every-os",
            r#"[plugin]
id = "plugin-every-os"
name = "Every OS"
description = "Runs anywhere."
version = "1.0.0"

[action.open]
label = "Open"
args = ["open"]

[menu]
label = "Every OS"
items = []
"#,
            Some(TEST_CONTRACT),
        );

        let (unified, _) = super::load_unified_panel().unwrap();
        let plugin_ids: Vec<&str> = unified
            .sources
            .iter()
            .map(|source| source.plugin_id.as_str())
            .collect();
        assert!(
            !plugin_ids.contains(&"plugin-other-os"),
            "the rail hides a plugin whose [plugin].platforms excludes {}",
            current.name()
        );
        assert!(
            plugin_ids.contains(&"plugin-every-os"),
            "the rail keeps a plugin with no platforms list"
        );
    }

    #[test]
    fn rail_label_prefers_menu_label_then_falls_back_to_plugin_name() {
        for (menu_label, expected) in [
            ("Menu Label", "Menu Label"),
            ("", "Fallback"),
            ("   ", "Fallback"),
        ] {
            let manifest: crate::plugins::manifest::PluginManifest = toml::from_str(&format!(
                r#"[plugin]
id = "x"
name = "Fallback"
description = ""
version = "1.0.0"
[menu]
label = "{menu_label}"
items = []
"#
            ))
            .expect("manifest parse");
            assert_eq!(
                super::rail_label(&manifest),
                expected,
                "menu label {menu_label:?}"
            );
        }
    }

    #[test]
    fn every_bundled_plugin_yields_a_rail_label_and_its_contract_parses() {
        use crate::plugins::manifest::PluginManifest;
        use qol_config::contract::parse_spec_str;

        let plugins_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
        let mut discovered = 0usize;
        for entry in std::fs::read_dir(&plugins_dir)
            .unwrap_or_else(|error| panic!("read {}: {error}", plugins_dir.display()))
        {
            let entry = entry.expect("plugin dir entry");
            if !entry.metadata().expect("metadata").is_dir() {
                continue;
            }
            let manifest_path = entry.path().join("plugin.toml");
            if !manifest_path.exists() {
                continue;
            }
            let text = std::fs::read_to_string(&manifest_path)
                .unwrap_or_else(|error| panic!("read {}: {error}", manifest_path.display()));
            let manifest: PluginManifest = toml::from_str(&text)
                .unwrap_or_else(|error| panic!("parse {}: {error}", manifest_path.display()));
            let folder = entry.file_name().to_string_lossy().into_owned();

            let label = super::rail_label(&manifest);
            assert!(
                !label.is_empty(),
                "plugin at {folder} must produce a non-empty rail label"
            );

            let contract_path = entry.path().join("qol-config.toml");
            if contract_path.exists() {
                let contract = std::fs::read_to_string(&contract_path)
                    .unwrap_or_else(|error| panic!("read {}: {error}", contract_path.display()));
                parse_spec_str(&contract).unwrap_or_else(|error| {
                    panic!("rail contract for {folder} must parse: {error:?}")
                });
            }
            discovered += 1;
        }
        assert!(
            discovered >= 10,
            "expected at least ten bundled plugins; found {discovered}"
        );
    }

    #[test]
    fn notifications_page_carries_every_notification_field() {
        let (source, _runtime) = super::notifications_source();
        assert_eq!(source.plugin_id, "__core-notifications");
        assert_eq!(source.mark, qol_theme::Mark::Notifications);
        let spec = qol_config::contract::parse_spec_str(&source.contract)
            .expect("notifications contract must parse");
        for (name, kind) in [
            ("handler", qol_config::contract::FieldKind::Select),
            ("other_apps_shown", qol_config::contract::FieldKind::Select),
            ("other_apps_hidden", qol_config::contract::FieldKind::Select),
            ("takeover", qol_config::contract::FieldKind::Status),
            ("takeover_needs", qol_config::contract::FieldKind::Status),
            ("placement", qol_config::contract::FieldKind::Placement),
            ("do_not_disturb", qol_config::contract::FieldKind::Status),
            ("message_seconds", qol_config::contract::FieldKind::Number),
        ] {
            let field = spec.field(name).unwrap_or_else(|| panic!("missing {name}"));
            assert_eq!(field.kind, kind, "wrong kind for {name}");
        }
        let resolved = qol_config::normalized::resolve_config(&spec, &serde_json::json!({}))
            .expect("notifications contract must resolve with no stored values");
        let placement = resolved
            .sections
            .iter()
            .flat_map(|section| section.fields.iter())
            .find(|field| field.id == "placement")
            .expect("placement resolves");
        assert_eq!(
            placement.value,
            qol_config::contract::FieldDefault::String("top-right".into())
        );
    }

    #[test]
    fn settings_socket_lives_in_the_private_runtime_tree() {
        let root = tempfile::tempdir().unwrap();
        let _guard = crate::paths::push_test_path_root(root.path());

        let path = qol_plugin_daemon::daemon::socket_path(&config()).unwrap();

        assert_eq!(
            path.parent(),
            Some(crate::paths::runtime_dir().join("sockets").as_path())
        );
    }

    #[test]
    fn a_long_runtime_dir_shortens_the_settings_socket_name() {
        let root = tempfile::tempdir().unwrap();
        let _guard = crate::paths::push_test_path_root(&root.path().join("r".repeat(120)));

        let path = qol_plugin_daemon::daemon::socket_path(&config()).unwrap();

        assert_eq!(
            path.parent(),
            Some(crate::paths::runtime_dir().join("sockets").as_path())
        );
        assert_ne!(
            path.file_name(),
            Some(std::ffi::OsStr::new(
                qol_conventions::SETTINGS_SURFACE_SOCKET_FILE
            ))
        );
    }

    #[test]
    fn activation_protocol_rejects_untrusted_plugin_ids() {
        let cases = [
            ("plugin-a", true),
            ("../plugin-a", false),
            ("plugin/a", false),
            ("", false),
        ];
        for (plugin_id, valid) in cases {
            let request = DaemonRequest {
                action: "open".into(),
                input: serde_json::json!({ "plugin_id": plugin_id }),
            };
            let parsed = parse_request(&request);
            assert_eq!(
                matches!(parsed, ReadResult::Command(Command::Open(_))),
                valid,
                "plugin_id={plugin_id:?}"
            );
        }
    }

    #[test]
    fn plugins_request_reloads_the_open_panel() {
        let request = DaemonRequest {
            action: "plugins".into(),
            input: serde_json::Value::Null,
        };
        assert!(matches!(
            parse_request(&request),
            ReadResult::Command(Command::PluginsChanged)
        ));
    }

    fn parsed_toast(result: ReadResult<Command>) -> ToastCommand {
        match result {
            ReadResult::Command(Command::Toast(toast)) => *toast,
            _ => panic!("toast request did not parse as a command"),
        }
    }

    #[test]
    fn toast_protocol_groups_by_plugin_id_and_names_the_plugin() {
        let toast = |input: serde_json::Value| {
            let ToastCommand {
                group,
                source,
                mark,
                ..
            } = parsed_toast(parse_request(&DaemonRequest {
                action: "toast".into(),
                input,
            }));
            (group, source, mark)
        };
        assert_eq!(
            toast(serde_json::json!({
                "group": "qol-shot", "source": "Shot", "mark": "shot", "title": "t", "body": "b", "level": "info",
            })),
            (
                "qol-shot".to_string(),
                "Shot".to_string(),
                Some("shot".to_string())
            )
        );
        assert_eq!(
            toast(serde_json::json!({
                "source": "Shot", "title": "t", "body": "b", "level": "info",
            })),
            ("Shot".to_string(), "Shot".to_string(), None)
        );
    }

    #[test]
    fn toast_protocol_accepts_complete_payloads_and_drops_invalid_actions() {
        let existing = tempfile::tempdir().unwrap();
        let existing_path = existing.path().join("target");
        std::fs::write(&existing_path, "x").unwrap();
        let payload = existing_path.to_str().unwrap().to_string();
        let request = DaemonRequest {
            action: "toast".into(),
            input: serde_json::json!({
                "title": "title",
                "body": "body",
                "level": "warn",
                "action": { "label": "open", "payload": payload },
            }),
        };
        {
            let ToastCommand {
                group,
                source,
                mark,
                title,
                body,
                level,
                action,
                artifact,
                layout,
                activate,
                meta,
            } = parsed_toast(parse_request(&request));
            assert_eq!(activate, None);
            assert_eq!(group, "");
            assert_eq!(source, "");
            assert_eq!(mark, None);
            assert_eq!(title, "title");
            assert_eq!(body, "body");
            assert_eq!(level, "warn");
            assert_eq!(action, Some(("open".to_string(), payload)));
            assert_eq!(artifact, None);
            assert_eq!(layout, None);
            assert_eq!(meta, NotificationMeta::default());
        }

        let incomplete = DaemonRequest {
            action: "toast".into(),
            input: serde_json::json!({ "title": "title" }),
        };
        assert!(matches!(parse_request(&incomplete), ReadResult::Error(_)));

        let missing_payload = DaemonRequest {
            action: "toast".into(),
            input: serde_json::json!({
                "title": "title",
                "body": "body",
                "level": "info",
                "action": { "label": "open", "payload": "/does/not/exist" },
            }),
        };
        let action = parsed_toast(parse_request(&missing_payload)).action;
        assert_eq!(action, None);
    }

    #[test]
    fn toast_protocol_carries_a_plugin_activation_and_drops_invalid_ones() {
        let toast = |activate: serde_json::Value| {
            let ToastCommand { activate, .. } = parsed_toast(parse_request(&DaemonRequest {
                action: "toast".into(),
                input: serde_json::json!({
                    "title": "title",
                    "body": "body",
                    "level": "info",
                    "activate": activate,
                }),
            }));
            activate
        };
        assert_eq!(
            toast(serde_json::json!({
                "plugin": "qol-cli-sessions",
                "action": "focus",
                "input": { "session": "kitty:42" },
            })),
            Some(super::ToastActivation::Plugin {
                plugin: "qol-cli-sessions".into(),
                action: "focus".into(),
                input: serde_json::json!({ "session": "kitty:42" }),
            })
        );
        let cases = [
            serde_json::json!({ "plugin": "../core", "action": "focus" }),
            serde_json::json!({ "plugin": "qol-cli-sessions", "action": "a/b" }),
            serde_json::json!({ "action": "focus" }),
            serde_json::Value::Null,
        ];
        for case in cases {
            assert_eq!(toast(case.clone()), None, "{case}");
        }
    }

    #[test]
    fn toast_protocol_carries_a_mirror_banner_activation_and_drops_invalid_ids() {
        let toast = |activate: serde_json::Value| {
            let ToastCommand { activate, .. } = parsed_toast(parse_request(&DaemonRequest {
                action: "toast".into(),
                input: serde_json::json!({
                    "title": "title",
                    "body": "body",
                    "level": "info",
                    "activate": activate,
                }),
            }));
            activate
        };
        assert_eq!(
            toast(serde_json::json!({ "mirror_banner_id": "mb-0000000000000001" })),
            Some(super::ToastActivation::MirrorBanner {
                mirror_banner_id: "mb-0000000000000001".into(),
            })
        );
        let too_long = "a".repeat(33);
        let cases = [
            serde_json::json!({ "mirror_banner_id": "" }),
            serde_json::json!({ "mirror_banner_id": "../core" }),
            serde_json::json!({ "mirror_banner_id": "has space" }),
            serde_json::json!({ "mirror_banner_id": too_long }),
        ];
        for case in cases {
            assert_eq!(toast(case.clone()), None, "{case}");
        }
    }

    #[test]
    fn toast_protocol_carries_a_semantic_layout_override() {
        let request = DaemonRequest {
            action: "toast".into(),
            input: serde_json::json!({
                "title": "title",
                "body": "body",
                "level": "info",
                "layout": {
                    "anchor": "bottom-right",
                    "width": 400.0,
                    "height": 84.0,
                    "style": "compact",
                },
            }),
        };
        let layout = parsed_toast(parse_request(&request)).layout;
        let layout = layout.expect("layout override parsed");
        assert_eq!(layout.anchor.as_deref(), Some("bottom-right"));
        assert_eq!(layout.width, Some(400.0));
        assert_eq!(layout.height, Some(84.0));
        assert_eq!(layout.style.as_deref(), Some("compact"));

        let malformed = DaemonRequest {
            action: "toast".into(),
            input: serde_json::json!({
                "title": "title",
                "body": "body",
                "level": "info",
                "layout": "bottom-right",
            }),
        };
        let layout = parsed_toast(parse_request(&malformed)).layout;
        assert_eq!(layout, None);
    }

    #[test]
    fn toast_protocol_resolves_the_artifact_only_for_an_existing_absolute_path() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("shot.png");
        std::fs::write(&file, b"x").unwrap();
        let existing = file.to_str().unwrap().to_string();
        let request_for = |artifact: &str| DaemonRequest {
            action: "toast".into(),
            input: serde_json::json!({
                "title": "title",
                "body": "body",
                "level": "info",
                "artifact": artifact,
            }),
        };

        {
            let ToastCommand { artifact, .. } =
                parsed_toast(parse_request(&request_for(&existing)));
            assert_eq!(artifact, Some(existing));
        }

        let missing = tmp.path().join("gone.png").to_string_lossy().into_owned();
        let artifact = parsed_toast(parse_request(&request_for(&missing))).artifact;
        assert_eq!(artifact, None);
    }

    #[test]
    fn toast_protocol_reads_the_meta_and_keeps_only_an_existing_image() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("shot.png");
        std::fs::write(&file, b"x").unwrap();
        let existing = file.to_str().unwrap().to_string();
        let missing = tmp.path().join("gone.png").to_string_lossy().into_owned();
        let meta_of = |meta: Option<serde_json::Value>| {
            let mut input = serde_json::json!({ "title": "t", "body": "b", "level": "info" });
            if let Some(meta) = meta {
                input["meta"] = meta;
            }
            let ToastCommand { meta, .. } = parsed_toast(parse_request(&DaemonRequest {
                action: "toast".into(),
                input,
            }));
            meta
        };
        let meta = |duration_ms, key: Option<&str>, image: Option<&str>| NotificationMeta {
            duration_ms,
            key: key.map(str::to_string),
            image: image.map(str::to_string),
        };
        let cases = [
            (None, meta(None, None, None)),
            (
                Some(serde_json::json!({ "duration_ms": 0, "key": "saved", "image": existing })),
                meta(Some(0), Some("saved"), Some(existing.as_str())),
            ),
            (
                Some(serde_json::json!({ "duration_ms": 2500, "image": missing })),
                meta(Some(2500), None, None),
            ),
            (
                Some(serde_json::json!({ "image": "shot.png" })),
                meta(None, None, None),
            ),
            (Some(serde_json::json!("soon")), meta(None, None, None)),
        ];
        for (input, want) in cases {
            assert_eq!(meta_of(input.clone()), want, "{input:?}");
        }
    }

    #[test]
    fn a_timed_out_handover_still_spawns_a_replacement() {
        assert!(spawn_replacement_after_handover(false, false));
        assert!(!spawn_replacement_after_handover(true, false));
        assert!(
            spawn_replacement_after_handover(true, true),
            "a host that accepted the kill but never died must still get a challenger"
        );
    }

    #[test]
    fn readiness_wait_returns_at_once_when_already_marked() {
        let readiness = HostReadiness::new();
        readiness.mark_ready();
        assert!(readiness.wait(std::time::Duration::from_secs(5)));
    }

    #[test]
    fn readiness_wait_wakes_when_another_thread_marks_it() {
        use std::sync::Arc;

        let readiness = Arc::new(HostReadiness::new());
        let marker = Arc::clone(&readiness);
        let handle = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            marker.mark_ready();
        });
        assert!(readiness.wait(std::time::Duration::from_secs(5)));
        handle.join().unwrap();
    }

    #[test]
    fn readiness_wait_times_out_without_a_mark() {
        let readiness = HostReadiness::new();
        assert!(!readiness.wait(std::time::Duration::from_millis(20)));
    }

    #[test]
    fn panel_contract_stamp_detects_replaced_config_contract() {
        let _env = crate::test_support::env_lock().blocking_lock();
        let root = tempfile::tempdir().unwrap();
        let _path_root = crate::paths::push_test_path_root(root.path());
        install_test_plugin(
            root.path(),
            "qol-cli-sessions",
            r#"
manifest_version = 2

[plugin]
id = "qol-cli-sessions"
name = "CLI Sessions"
description = "Switchboard"
version = "0.1.0"

[menu]
label = "CLI Sessions"
items = []
"#,
            Some(
                r#"
schema_version = 1

[field.mode]
type = "string"
label = "Mode"
default = "a"
"#,
            ),
        );
        let plugin_root = root.path().join("installed").join("qol-cli-sessions");

        let (before_panel, _, before_stamp) = super::load_unified_panel_with_stamp().unwrap();
        assert_eq!(super::current_panel_contract_stamp().unwrap(), before_stamp);
        assert!(before_panel
            .sources
            .iter()
            .any(|source| source.plugin_id == "qol-cli-sessions"
                && source.contract.contains("default = \"a\"")));

        std::fs::write(
            plugin_root.join("qol-config.toml"),
            r#"
schema_version = 1

[field.mode]
type = "string"
label = "Mode"
default = "b"
"#,
        )
        .unwrap();

        let after_stamp = super::current_panel_contract_stamp().unwrap();
        assert_ne!(after_stamp, before_stamp);
        let (after_panel, _, reloaded_stamp) = super::load_unified_panel_with_stamp().unwrap();
        assert_eq!(reloaded_stamp, after_stamp);
        assert!(after_panel
            .sources
            .iter()
            .any(|source| source.plugin_id == "qol-cli-sessions"
                && source.contract.contains("default = \"b\"")));
    }
}
