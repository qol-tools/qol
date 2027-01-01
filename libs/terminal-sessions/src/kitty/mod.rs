mod chords;
mod endpoint;
mod parse;
mod program;
mod socket;
mod spawn;

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub use parse::{parse_ls, KittyLs};
pub use program::locate_kitten;

#[cfg(test)]
use endpoint::LegacyEndpointSource;
use endpoint::{Endpoint, EndpointSource, SystemEndpointSource};

use crate::{
    BackendId, Chord, ChordPassage, ChordPassageChange, DeliveryMode, IdentityTagger, ScreenReader,
    SessionBinding, SessionCloser, SessionFacts, SessionFocus, SessionId, SessionInventory,
    SessionSpawner, SpawnIdentity, SpawnRequest, SpawnSurface, TabTitler, TerminalBackend,
    TerminalError, TerminalSnapshot, TextInput,
};

const BACKEND_ID: &str = "kitty";

pub fn backend_id() -> &'static BackendId {
    static ID: std::sync::OnceLock<BackendId> = std::sync::OnceLock::new();
    ID.get_or_init(|| BackendId::new(BACKEND_ID).expect("Kitty backend id is valid"))
}

pub struct KittyBackend {
    runner: Arc<dyn CommandRunner>,
    endpoints: Arc<dyn EndpointSource>,
    calling_client: fn() -> Option<i32>,
}

impl KittyBackend {
    #[cfg(test)]
    fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        Self::with_parts(runner, Arc::new(LegacyEndpointSource))
    }

    #[cfg(test)]
    fn with_parts(runner: Arc<dyn CommandRunner>, endpoints: Arc<dyn EndpointSource>) -> Self {
        Self {
            runner,
            endpoints,
            calling_client: || None,
        }
    }

    fn run_at(
        &self,
        endpoint: &Endpoint,
        operation: &'static str,
        args: &[String],
        stdin: Option<&str>,
    ) -> Result<String, TerminalError> {
        let output = self.runner.run(endpoint, args, stdin).map_err(|source| {
            TerminalError::BackendUnavailable {
                backend: backend_id().clone(),
                source,
            }
        })?;
        qol_runtime::probe!(
            "TERMINAL_SESSIONS",
            "backend={} instance={} operation={} success={} code={:?} stdout_len={}",
            backend_id(),
            endpoint.instance().unwrap_or("legacy"),
            operation,
            output.success,
            output.code,
            output.stdout.len()
        );
        if !output.success {
            return Err(TerminalError::CommandFailed {
                backend: backend_id().clone(),
                operation,
                code: output.code,
                stderr: output.stderr.trim().to_owned(),
            });
        }
        Ok(output.stdout)
    }

    fn sessions_at(&self, endpoint: &Endpoint) -> Result<Vec<SessionFacts>, TerminalError> {
        let body = self.run_at(endpoint, "discover sessions", &strings(["@", "ls"]), None)?;
        Ok(parse_ls(&body, backend_id())?.sessions_for(backend_id(), endpoint.instance()))
    }

    fn sessions(&self) -> Result<(Vec<SessionFacts>, Vec<String>), TerminalError> {
        let endpoints = self.endpoints.endpoints();
        qol_runtime::probe!(
            "TERMINAL_SESSIONS",
            "backend={} operation=discover_instances count={}",
            backend_id(),
            endpoints.len()
        );
        let mut sessions = Vec::new();
        let mut unlisted = Vec::new();
        let mut first_error = None;
        let mut reached = false;
        for endpoint in endpoints {
            match self.sessions_at(&endpoint) {
                Ok(mut discovered) => {
                    reached = true;
                    sessions.append(&mut discovered);
                }
                Err(error) => {
                    unlisted.push(endpoint.native_prefix());
                    first_error.get_or_insert(error);
                }
            }
        }
        if !reached {
            if let Some(error) = first_error {
                return Err(error);
            }
        }
        Ok((sessions, unlisted))
    }

    fn route_target(&self, target: &SessionBinding) -> Result<(Endpoint, u64), TerminalError> {
        let native = target.session_id().native();
        if let Some((instance, window_id)) = split_native_id(native) {
            let endpoint = self
                .endpoints
                .endpoints()
                .into_iter()
                .find(|endpoint| endpoint.instance() == Some(instance))
                .ok_or_else(|| TerminalError::TargetMissing(target.clone()))?;
            qol_runtime::probe!(
                "TERMINAL_SESSIONS",
                "backend={} operation=route instance={} outcome=resolved",
                backend_id(),
                instance
            );
            return Ok((endpoint, window_id));
        }
        let window_id = native
            .parse()
            .map_err(|_| TerminalError::TargetMissing(target.clone()))?;
        let endpoint = self.endpoints.current();
        qol_runtime::probe!(
            "TERMINAL_SESSIONS",
            "backend={} operation=route instance={} outcome=legacy",
            backend_id(),
            endpoint.instance().unwrap_or("legacy")
        );
        Ok((endpoint, window_id))
    }

    fn ensure_capability(
        &self,
        target: &SessionBinding,
        capability: crate::SessionCapabilities,
        label: &'static str,
    ) -> Result<(), TerminalError> {
        let (endpoint, _) = self.route_target(target)?;
        let session = self
            .sessions_at(&endpoint)?
            .into_iter()
            .find(|session| session.id == *target.session_id())
            .ok_or_else(|| TerminalError::TargetMissing(target.clone()))?;
        if session.root_pid != target.root_pid() {
            return Err(TerminalError::TargetChanged {
                target: session.id,
                expected_root_pid: target.root_pid(),
                actual_root_pid: session.root_pid,
            });
        }
        if session.capabilities.contains(capability) {
            return Ok(());
        }
        Err(TerminalError::Unsupported {
            target: target.session_id().clone(),
            capability: label,
        })
    }

    fn read_screen_command(
        &self,
        target: &SessionBinding,
        extent: &str,
    ) -> Result<String, TerminalError> {
        self.get_text(target, &["--extent", extent])
    }

    fn get_text(&self, target: &SessionBinding, options: &[&str]) -> Result<String, TerminalError> {
        let (endpoint, window_id) = self.route_target(target)?;
        let mut args = strings(["@", "get-text", "--match", &matcher(window_id)]);
        args.extend(options.iter().map(|option| (*option).to_owned()));
        self.run_at(&endpoint, "read screen", &args, None)
    }
}

impl Default for KittyBackend {
    fn default() -> Self {
        Self {
            runner: Arc::new(SystemCommandRunner::default()),
            endpoints: Arc::new(SystemEndpointSource),
            calling_client: crate::cli::calling_client,
        }
    }
}

impl TerminalBackend for KittyBackend {
    fn id(&self) -> &BackendId {
        backend_id()
    }

    fn spawner(&self) -> Option<&dyn SessionSpawner> {
        Some(self)
    }

    fn closer(&self) -> Option<&dyn SessionCloser> {
        Some(self)
    }

    fn tab_titler(&self) -> Option<&dyn TabTitler> {
        Some(self)
    }

    fn identity_tagger(&self) -> Option<&dyn IdentityTagger> {
        Some(self)
    }

    fn chord_passage(&self) -> Option<&dyn ChordPassage> {
        Some(self)
    }

    fn read_screen_from_snapshot(
        &self,
        snapshot: &TerminalSnapshot,
        target: &SessionBinding,
    ) -> Result<String, TerminalError> {
        snapshot.validate_screen_target(target)?;
        self.read_screen_command(target, "screen")
    }

    fn current_session_id(&self) -> Option<SessionId> {
        self.caller_session_id(current_window_id())
    }
}

impl SessionInventory for KittyBackend {
    fn discover(&self) -> Result<Vec<SessionFacts>, TerminalError> {
        self.sessions().map(|(sessions, _)| sessions)
    }

    fn discover_partial(&self) -> Result<(Vec<SessionFacts>, Vec<String>), TerminalError> {
        self.sessions()
    }
}

impl ScreenReader for KittyBackend {
    fn read_screen(&self, target: &SessionBinding) -> Result<String, TerminalError> {
        self.ensure_capability(
            target,
            crate::SessionCapabilities::SCREEN_READING,
            "screen reading",
        )?;
        self.read_screen_command(target, "screen")
    }

    fn read_screen_relaxed(&self, target: &SessionBinding) -> Result<String, TerminalError> {
        self.read_screen_command(target, "screen")
    }

    fn read_screen_unscrolled(&self, target: &SessionBinding) -> Result<String, TerminalError> {
        self.read_screen_command(target, "all")
    }

    fn read_screen_styled(&self, target: &SessionBinding) -> Result<String, TerminalError> {
        self.get_text(target, &["--extent", "screen", "--ansi"])
    }
}

impl SessionFocus for KittyBackend {
    fn focus(&self, target: &SessionBinding) -> Result<(), TerminalError> {
        self.ensure_capability(target, crate::SessionCapabilities::FOCUS, "focus")?;
        let (endpoint, window_id) = self.route_target(target)?;
        self.run_at(
            &endpoint,
            "focus session",
            &strings(["@", "focus-window", "--match", &matcher(window_id)]),
            None,
        )
        .map(drop)
    }
}

impl SessionCloser for KittyBackend {
    fn close(&self, target: &SessionBinding) -> Result<(), TerminalError> {
        self.ensure_capability(target, crate::SessionCapabilities::NONE, "close")?;
        let (endpoint, window_id) = self.route_target(target)?;
        self.run_at(
            &endpoint,
            "close session",
            &strings(["@", "close-window", "--match", &matcher(window_id)]),
            None,
        )
        .map(drop)
    }
}

impl TabTitler for KittyBackend {
    fn set_tab_title(&self, target: &SessionBinding, title: &str) -> Result<(), TerminalError> {
        self.ensure_capability(target, crate::SessionCapabilities::NONE, "tab title")?;
        let (endpoint, window_id) = self.route_target(target)?;
        self.run_at(
            &endpoint,
            "set tab title",
            &strings([
                "@",
                "set-tab-title",
                "--match",
                &format!("window_id:{window_id}"),
                title,
            ]),
            None,
        )
        .map(drop)
    }
}

impl IdentityTagger for KittyBackend {
    fn tag_identity(
        &self,
        target: &SessionBinding,
        identity: &SpawnIdentity,
    ) -> Result<(), TerminalError> {
        self.ensure_capability(target, crate::SessionCapabilities::NONE, "identity tag")?;
        let (endpoint, window_id) = self.route_target(target)?;
        let mut args = strings([
            "@",
            "set-user-vars",
            "--match",
            &format!("window_id:{window_id}"),
        ]);
        args.extend(spawn::identity_vars(identity));
        self.run_at(&endpoint, "tag session identity", &args, None)
            .map(drop)
    }
}

impl ChordPassage for KittyBackend {
    fn pass_chords(
        &self,
        target: &SessionBinding,
        chords: &[Chord],
    ) -> Result<ChordPassageChange, TerminalError> {
        let (endpoint, _) = self.route_target(target)?;
        let listing = self.run_at(&endpoint, "discover sessions", &strings(["@", "ls"]), None)?;
        let listing = parse_ls(&listing, backend_id())?;
        let effective = chords::effective_config_file(&listing)
            .and_then(|file| std::fs::read_to_string(file).ok());
        let session = listing
            .sessions_for(backend_id(), endpoint.instance())
            .into_iter()
            .find(|session| session.id == *target.session_id())
            .ok_or_else(|| TerminalError::TargetMissing(target.clone()))?;
        if session.root_pid != target.root_pid() {
            return Err(TerminalError::TargetChanged {
                target: session.id,
                expected_root_pid: target.root_pid(),
                actual_root_pid: session.root_pid,
            });
        }
        let Some(identity) = session.spawn_identity else {
            return Err(TerminalError::Unsupported {
                target: session.id,
                capability: "chord passage to a session without a spawn key",
            });
        };
        let lines = chords
            .iter()
            .map(|chord| chords::config_line(&identity.key, chord))
            .collect();
        let missing = chords::missing(lines, effective.as_deref());
        if missing.is_empty() {
            return Ok(ChordPassageChange::AlreadyOpen);
        }
        let mut args = strings(["@", "load-config"]);
        for line in &missing {
            args.push("--override".to_owned());
            args.push(chords::override_argument(line));
        }
        self.run_at(&endpoint, "let chords through", &args, None)?;
        Ok(ChordPassageChange::Opened)
    }
}

impl TextInput for KittyBackend {
    fn send_text(
        &self,
        target: &SessionBinding,
        text: &str,
        mode: DeliveryMode,
    ) -> Result<(), TerminalError> {
        self.ensure_capability(target, crate::SessionCapabilities::TEXT_INPUT, "text input")?;
        if text.is_empty() {
            return Ok(());
        }
        let (endpoint, window_id) = self.route_target(target)?;
        if mode == DeliveryMode::Submit {
            self.run_at(
                &endpoint,
                "insert text",
                &strings([
                    "@",
                    "send-text",
                    "--match",
                    &matcher(window_id),
                    "--stdin",
                    "--bracketed-paste=auto",
                ]),
                Some(text),
            )?;
            self.ensure_capability(target, crate::SessionCapabilities::TEXT_INPUT, "text input")?;
            let (endpoint, window_id) = self.route_target(target)?;
            return self
                .run_at(
                    &endpoint,
                    "submit text",
                    &strings([
                        "@",
                        "send-text",
                        "--match",
                        &matcher(window_id),
                        "--stdin",
                        "--bracketed-paste=disable",
                    ]),
                    Some("\r"),
                )
                .map(drop);
        }
        self.run_at(
            &endpoint,
            "insert text",
            &strings([
                "@",
                "send-text",
                "--match",
                &matcher(window_id),
                "--stdin",
                "--bracketed-paste=auto",
            ]),
            Some(text),
        )
        .map(drop)
    }

    fn send_key(&self, target: &SessionBinding, key: &str) -> Result<(), TerminalError> {
        self.ensure_capability(target, crate::SessionCapabilities::TEXT_INPUT, "text input")?;
        let (endpoint, window_id) = self.route_target(target)?;
        self.run_at(
            &endpoint,
            "send key",
            &strings(["@", "send-key", "--match", &matcher(window_id), key]),
            None,
        )
        .map(drop)
    }
}

impl SessionSpawner for KittyBackend {
    fn supports(&self, _surface: SpawnSurface) -> bool {
        true
    }

    fn spawn(&self, request: &SpawnRequest) -> Result<SessionId, TerminalError> {
        self.spawn_at(
            request,
            self.caller_window(current_window_id()),
            std::env::var("PATH").ok().as_deref(),
        )
    }
}

impl KittyBackend {
    fn caller_session_id(&self, own_window_id: Option<u64>) -> Option<SessionId> {
        let (endpoint, window_id) = self.caller_window(own_window_id)?;
        SessionId::new(backend_id().clone(), endpoint.native_id(window_id)).ok()
    }

    fn caller_window(&self, own_window_id: Option<u64>) -> Option<(Endpoint, u64)> {
        if let Some(window_id) = own_window_id {
            return Some((self.endpoints.current(), window_id));
        }
        let client = (self.calling_client)()?;
        self.endpoints.endpoints().into_iter().find_map(|endpoint| {
            let session = self
                .sessions_at(&endpoint)
                .ok()?
                .into_iter()
                .find(|session| session.foreground_pids.contains(&client))?;
            let window_id = session.id.native().rsplit('.').next()?.parse().ok()?;
            Some((endpoint, window_id))
        })
    }

    fn spawn_at(
        &self,
        request: &SpawnRequest,
        caller: Option<(Endpoint, u64)>,
        path: Option<&str>,
    ) -> Result<SessionId, TerminalError> {
        let (endpoint, caller_window_id) = match caller {
            Some((endpoint, window_id)) => (endpoint, Some(window_id)),
            None => (self.endpoints.current(), None),
        };
        let layout = self.layout_at(&endpoint);
        let keep_focus = layout.as_ref().is_none_or(KittyLs::has_focus);
        let anchor_window_id = match request.in_active_window {
            true => layout.as_ref().and_then(KittyLs::active_window_id),
            false => caller_window_id,
        };
        let argv = spawn::launch_argv(request, path, anchor_window_id, keep_focus)?;
        let stdout = self.run_at(&endpoint, "spawn session", &argv, None)?;
        let window_id =
            spawn::parse_spawned_window_id(&stdout).ok_or_else(|| TerminalError::SpawnFailed {
                backend: backend_id().clone(),
                message: format!("kitten returned an invalid window id `{}`", stdout.trim()),
            })?;
        self.verify_spawned_identity(&endpoint, window_id, &request.identity)?;
        let session_id = SessionId::new(backend_id().clone(), endpoint.native_id(window_id))
            .expect("Kitty endpoint and window ids are valid terminal session identities");
        qol_runtime::probe!(
            "TERMINAL_SESSIONS",
            "backend={} instance={} operation=spawn surface={} window_id={} outcome=ok",
            backend_id(),
            endpoint.instance().unwrap_or("legacy"),
            spawn::surface_tag(request.identity.surface),
            window_id
        );
        Ok(session_id)
    }

    fn layout_at(&self, endpoint: &Endpoint) -> Option<KittyLs> {
        self.run_at(endpoint, "read focus", &strings(["@", "ls"]), None)
            .ok()
            .and_then(|body| parse_ls(&body, backend_id()).ok())
    }

    fn verify_spawned_identity(
        &self,
        endpoint: &Endpoint,
        window_id: u64,
        expected: &SpawnIdentity,
    ) -> Result<(), TerminalError> {
        let target = SessionId::new(backend_id().clone(), endpoint.native_id(window_id))
            .expect("Kitty endpoint and window ids are valid terminal session identities");
        let sessions = self.sessions_at(endpoint)?;
        let live = sessions
            .into_iter()
            .find(|session| session.id == target)
            .ok_or_else(|| TerminalError::SpawnFailed {
                backend: backend_id().clone(),
                message: format!("spawned window {window_id} is missing from discovery"),
            })?;
        if live.spawn_identity.as_ref() != Some(expected) {
            return Err(TerminalError::SpawnFailed {
                backend: backend_id().clone(),
                message: format!(
                    "spawned window {window_id} carries identity {:?} instead of {expected:?}",
                    live.spawn_identity.as_ref()
                ),
            });
        }
        Ok(())
    }
}

fn current_window_id() -> Option<u64> {
    std::env::var("KITTY_WINDOW_ID")
        .ok()
        .and_then(|value| value.trim().parse().ok())
}

fn split_native_id(native: &str) -> Option<(&str, u64)> {
    let (instance, window_id) = native.rsplit_once('.')?;
    let window_id = window_id.parse().ok()?;
    (!instance.is_empty()).then_some((instance, window_id))
}

fn matcher(window_id: u64) -> String {
    format!("id:{window_id}")
}

fn strings<const N: usize>(values: [&str; N]) -> Vec<String> {
    values.into_iter().map(str::to_owned).collect()
}

trait CommandRunner: Send + Sync {
    fn run(
        &self,
        endpoint: &Endpoint,
        args: &[String],
        stdin: Option<&str>,
    ) -> std::io::Result<CommandOutput>;
}

const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

struct SystemCommandRunner {
    program: PathBuf,
    timeout: Duration,
}

impl Default for SystemCommandRunner {
    fn default() -> Self {
        Self {
            program: program::kitten_program(),
            timeout: COMMAND_TIMEOUT,
        }
    }
}

impl CommandRunner for SystemCommandRunner {
    fn run(
        &self,
        endpoint: &Endpoint,
        args: &[String],
        stdin: Option<&str>,
    ) -> std::io::Result<CommandOutput> {
        if let Some(path) = endpoint.socket_path() {
            if let Some(output) = socket::try_run(path, args, stdin) {
                return Ok(output);
            }
        }
        self.spawn_kitten(endpoint, args, stdin)
    }
}

impl SystemCommandRunner {
    fn spawn_kitten(
        &self,
        endpoint: &Endpoint,
        args: &[String],
        stdin: Option<&str>,
    ) -> std::io::Result<CommandOutput> {
        let mut command = Command::new(&self.program);
        command.args(routed_args(endpoint, args));
        if stdin.is_some() {
            command.stdin(Stdio::piped());
        }
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn()?;
        if let Some(input) = stdin {
            if let Some(mut child_stdin) = child.stdin.take() {
                let payload = input.to_owned();
                std::thread::spawn(move || {
                    let _ = child_stdin.write_all(payload.as_bytes());
                });
            }
        }
        wait_with_timeout(&mut child, self.timeout)
    }
}

fn routed_args(endpoint: &Endpoint, args: &[String]) -> Vec<String> {
    let Some(listen_on) = endpoint.listen_on() else {
        return args.to_vec();
    };
    let Some((marker, rest)) = args.split_first() else {
        return Vec::new();
    };
    if marker != "@" {
        return args.to_vec();
    }
    let mut routed = Vec::with_capacity(args.len() + 2);
    routed.extend(strings(["@", "--to", listen_on]));
    routed.extend_from_slice(rest);
    routed
}

fn wait_with_timeout(child: &mut Child, timeout: Duration) -> std::io::Result<CommandOutput> {
    let stdout_reader = child
        .stdout
        .take()
        .map(|mut pipe| std::thread::spawn(move || drain(&mut pipe)));
    let stderr_reader = child
        .stderr
        .take()
        .map(|mut pipe| std::thread::spawn(move || drain(&mut pipe)));
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("child did not finish within {}s", timeout.as_secs()),
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let stdout = join_drain(stdout_reader);
    let stderr = join_drain(stderr_reader);
    Ok(CommandOutput {
        success: status.success(),
        code: status.code(),
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    })
}

fn drain(pipe: &mut impl Read) -> Vec<u8> {
    let mut buffer = Vec::new();
    let _ = pipe.read_to_end(&mut buffer);
    buffer
}

fn join_drain(reader: Option<std::thread::JoinHandle<Vec<u8>>>) -> Vec<u8> {
    reader
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default()
}

#[derive(Debug)]
struct CommandOutput {
    success: bool,
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::endpoint::{Endpoint, EndpointSource};
    use super::{
        routed_args, strings, wait_with_timeout, CommandOutput, CommandRunner, KittyBackend,
        SystemCommandRunner,
    };
    use crate::cli::{CliLaunchProgram, CliToolId};
    use crate::{
        kitty::backend_id, Chord, ChordPassage, ChordPassageChange, DeliveryMode, ScreenReader,
        SessionBinding, SessionCapabilities, SessionCloser, SessionFacts, SessionFocus, SessionId,
        SessionInventory, SpawnIdentity, SpawnKey, SpawnRequest, SpawnSurface, TabTitler,
        TerminalBackend, TerminalError, TerminalSessionService, TerminalSnapshot, TextInput,
    };

    type RecordedCall = (Option<String>, Vec<String>, Option<String>);

    #[derive(Default)]
    struct FakeRunner {
        calls: Mutex<Vec<RecordedCall>>,
        outputs: Mutex<VecDeque<std::io::Result<CommandOutput>>>,
    }

    impl FakeRunner {
        fn with_outputs(outputs: Vec<CommandOutput>) -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
                outputs: Mutex::new(outputs.into_iter().map(Ok).collect()),
            })
        }

        fn with_results(outputs: Vec<std::io::Result<CommandOutput>>) -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
                outputs: Mutex::new(outputs.into()),
            })
        }
    }

    impl CommandRunner for FakeRunner {
        fn run(
            &self,
            endpoint: &Endpoint,
            args: &[String],
            stdin: Option<&str>,
        ) -> std::io::Result<CommandOutput> {
            self.calls.lock().unwrap().push((
                endpoint.instance().map(str::to_owned),
                args.to_vec(),
                stdin.map(str::to_owned),
            ));
            self.outputs.lock().unwrap().pop_front().unwrap()
        }
    }

    struct FixedEndpointSource {
        endpoints: Vec<Endpoint>,
        current: Endpoint,
    }

    impl FixedEndpointSource {
        fn new(endpoints: Vec<Endpoint>) -> Arc<Self> {
            Arc::new(Self {
                current: endpoints[0].clone(),
                endpoints,
            })
        }
    }

    impl EndpointSource for FixedEndpointSource {
        fn endpoints(&self) -> Vec<Endpoint> {
            self.endpoints.clone()
        }

        fn current(&self) -> Endpoint {
            self.current.clone()
        }
    }

    #[test]
    fn current_session_identity_uses_the_backend_contract() {
        let backend = KittyBackend::with_runner(FakeRunner::with_outputs(Vec::new()));
        assert_eq!(
            backend.caller_session_id(Some(42)).unwrap(),
            SessionId::new(backend_id().clone(), "42").unwrap()
        );
        assert!(backend.caller_session_id(None).is_none());
    }

    #[test]
    fn current_session_identity_includes_the_terminal_instance() {
        let backend = KittyBackend::with_parts(
            FakeRunner::with_outputs(Vec::new()),
            FixedEndpointSource::new(vec![Endpoint::fixture("k1_2", "unix:/tmp/kitty-1")]),
        );

        assert_eq!(
            backend.caller_session_id(Some(42)).unwrap(),
            SessionId::new(backend_id().clone(), "k1_2.42").unwrap()
        );
    }

    #[test]
    fn a_chat_without_a_window_of_its_own_is_the_window_that_shows_it() {
        let shown = |pid: i32| {
            format!(
                r#"[{{"tabs":[{{"windows":[{{"id":42,"title":"Chat","cwd":"/a","pid":900,"foreground_processes":[{{"pid":{pid},"cmdline":["claude"]}}]}}]}}]}}]"#
            )
        };
        let endpoints = || {
            FixedEndpointSource::new(vec![
                Endpoint::fixture("k1_1", "unix:/tmp/kitty-1"),
                Endpoint::fixture("k1_2", "unix:/tmp/kitty-2"),
            ])
        };
        let cases = [
            ([shown(7), shown(4242)], Some("k1_2.42")),
            ([shown(4242), shown(7)], Some("k1_1.42")),
            ([shown(7), shown(8)], None),
        ];
        for (screens, expected) in cases {
            let runner = FakeRunner::with_outputs(screens.into_iter().map(success).collect());
            let mut backend = KittyBackend::with_parts(runner, endpoints());
            backend.calling_client = || Some(4242);

            let current = backend.caller_session_id(None);

            assert_eq!(current.as_ref().map(SessionId::native), expected);
        }
    }

    #[test]
    fn a_window_of_its_own_wins_over_the_window_that_shows_the_chat() {
        let runner = FakeRunner::with_outputs(Vec::new());
        let mut backend = KittyBackend::with_runner(runner.clone());
        backend.calling_client = || Some(4242);

        assert_eq!(backend.caller_session_id(Some(7)).unwrap().native(), "7");
        assert!(runner.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn discovery_keeps_equal_window_ids_from_distinct_instances() {
        let runner = FakeRunner::with_outputs(vec![success(ls(42, 900)), success(ls(42, 901))]);
        let endpoints = FixedEndpointSource::new(vec![
            Endpoint::fixture("k1_1", "unix:/tmp/kitty-1"),
            Endpoint::fixture("k1_2", "unix:/tmp/kitty-2"),
        ]);
        let backend = KittyBackend::with_parts(runner.clone(), endpoints);

        let sessions = backend.discover().unwrap();

        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].id.native(), "k1_1.42");
        assert_eq!(sessions[1].id.native(), "k1_2.42");
        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls[0].0.as_deref(), Some("k1_1"));
        assert_eq!(calls[1].0.as_deref(), Some("k1_2"));
    }

    #[test]
    fn unreachable_sibling_does_not_hide_reachable_sessions() {
        let runner = FakeRunner::with_results(vec![
            Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionRefused,
                "stale",
            )),
            Ok(success(ls(42, 901))),
        ]);
        let endpoints = FixedEndpointSource::new(vec![
            Endpoint::fixture("k1_1", "unix:/tmp/kitty-1"),
            Endpoint::fixture("k1_2", "unix:/tmp/kitty-2"),
        ]);
        let backend = KittyBackend::with_parts(runner, endpoints);

        let sessions = backend.discover().unwrap();

        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id.native(), "k1_2.42");
    }

    #[test]
    fn a_snapshot_does_not_cover_the_instance_it_could_not_list() {
        let runner = FakeRunner::with_results(vec![
            Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "busy")),
            Ok(success(ls(42, 901))),
        ]);
        let endpoints = FixedEndpointSource::new(vec![
            Endpoint::fixture("k1_1", "unix:/tmp/kitty-1"),
            Endpoint::fixture("k1_2", "unix:/tmp/kitty-2"),
        ]);
        let backend = Arc::new(KittyBackend::with_parts(runner, endpoints));
        let terminals =
            TerminalSessionService::from_backends([backend as Arc<dyn TerminalBackend>]).unwrap();
        let id = |native: &str| SessionId::new(backend_id().clone(), native).unwrap();

        let snapshot = terminals.snapshot().unwrap();

        assert!(!snapshot.covers(&id("k1_1.17")));
        assert!(snapshot.covers(&id("k1_2.42")));
        assert!(snapshot.covers(&id("k1_2.17")));
    }

    #[test]
    fn target_operations_route_to_the_encoded_instance() {
        let runner = FakeRunner::with_outputs(vec![success(ls(42, 901)), success(String::new())]);
        let endpoints = FixedEndpointSource::new(vec![
            Endpoint::fixture("k1_1", "unix:/tmp/kitty-1"),
            Endpoint::fixture("k1_2", "unix:/tmp/kitty-2"),
        ]);
        let backend = KittyBackend::with_parts(runner.clone(), endpoints);
        let target = SessionBinding::new(
            SessionId::new(backend_id().clone(), "k1_2.42").unwrap(),
            901,
        )
        .unwrap();

        backend.focus(&target).unwrap();

        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert!(calls.iter().all(|call| call.0.as_deref() == Some("k1_2")));
        assert_eq!(calls[1].1, ["@", "focus-window", "--match", "id:42"]);
    }

    #[test]
    fn close_validates_the_target_then_closes_the_window() {
        let runner = FakeRunner::with_outputs(vec![success(ls(42, 900)), success(String::new())]);
        let backend = KittyBackend::with_runner(runner.clone());
        let target = binding(42, 900);

        backend.close(&target).unwrap();

        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].1, ["@", "ls"]);
        assert_eq!(calls[1].1, ["@", "close-window", "--match", "id:42"]);
    }

    #[test]
    fn tab_title_validates_the_target_then_names_the_window_tab() {
        let runner = FakeRunner::with_outputs(vec![success(ls(42, 900)), success(String::new())]);
        let backend = KittyBackend::with_runner(runner.clone());

        backend
            .set_tab_title(&binding(42, 900), "#239 ci-speed")
            .unwrap();

        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].1, ["@", "ls"]);
        assert_eq!(
            calls[1].1,
            [
                "@",
                "set-tab-title",
                "--match",
                "window_id:42",
                "#239 ci-speed"
            ]
        );

        let runner = FakeRunner::with_outputs(vec![success(ls(42, 901))]);
        let backend = KittyBackend::with_runner(runner.clone());
        let error = backend.close(&binding(42, 900)).unwrap_err();
        assert!(matches!(error, TerminalError::TargetChanged { .. }));
        assert_eq!(runner.calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn explicit_endpoints_add_kitten_to_routing_without_changing_the_command() {
        let endpoint = Endpoint::fixture("k1_2", "unix:/tmp/kitty-2");

        assert_eq!(
            routed_args(
                &endpoint,
                &strings(["@", "focus-window", "--match", "id:42"])
            ),
            [
                "@",
                "--to",
                "unix:/tmp/kitty-2",
                "focus-window",
                "--match",
                "id:42"
            ]
        );
    }

    #[test]
    fn submit_pastes_text_then_sends_carriage_return() {
        let runner = FakeRunner::with_outputs(vec![
            success(ls(42, 900)),
            success(String::new()),
            success(ls(42, 900)),
            success(String::new()),
        ]);
        let backend = KittyBackend::with_runner(runner.clone());
        let target = binding(42, 900);

        backend
            .send_text(&target, "cargo test", DeliveryMode::Submit)
            .unwrap();

        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 4);
        assert_eq!(calls[0].1, ["@", "ls"]);
        assert_eq!(
            calls[1].1,
            [
                "@",
                "send-text",
                "--match",
                "id:42",
                "--stdin",
                "--bracketed-paste=auto"
            ]
        );
        assert_eq!(calls[1].2.as_deref(), Some("cargo test"));
        assert_eq!(calls[2].1, ["@", "ls"]);
        assert_eq!(
            calls[3].1,
            [
                "@",
                "send-text",
                "--match",
                "id:42",
                "--stdin",
                "--bracketed-paste=disable"
            ]
        );
        assert_eq!(calls[3].2.as_deref(), Some("\r"));
    }

    #[test]
    fn send_key_delivers_a_key_event_to_the_window() {
        let runner = FakeRunner::with_outputs(vec![success(ls(42, 900)), success(String::new())]);
        let backend = KittyBackend::with_runner(runner.clone());
        let target = binding(42, 900);

        backend.send_key(&target, "ctrl+c").unwrap();

        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1].1, ["@", "send-key", "--match", "id:42", "ctrl+c"]);
        assert_eq!(calls[1].2, None);
    }

    #[test]
    fn submit_blocks_when_target_changes_between_writes() {
        let runner = FakeRunner::with_outputs(vec![
            success(ls(42, 900)),
            success(String::new()),
            success(ls(42, 901)),
        ]);
        let backend = KittyBackend::with_runner(runner.clone());
        let target = binding(42, 900);

        let error = backend
            .send_text(&target, "cargo test", DeliveryMode::Submit)
            .unwrap_err();

        assert!(error.to_string().contains("changed process"));
        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[2].1, ["@", "ls"]);
        assert_eq!(calls[1].2.as_deref(), Some("cargo test"));
    }

    #[test]
    fn insert_stays_bracketed_without_submit() {
        let runner = FakeRunner::with_outputs(vec![success(ls(42, 900)), success(String::new())]);
        let backend = KittyBackend::with_runner(runner.clone());
        let target = binding(42, 900);

        backend
            .send_text(&target, "cargo test", DeliveryMode::Insert)
            .unwrap();

        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(
            calls[1].1,
            [
                "@",
                "send-text",
                "--match",
                "id:42",
                "--stdin",
                "--bracketed-paste=auto"
            ]
        );
        assert_eq!(calls[1].2.as_deref(), Some("cargo test"));
    }

    #[test]
    fn changed_process_blocks_delivery() {
        let runner = FakeRunner::with_outputs(vec![success(ls(42, 901))]);
        let backend = KittyBackend::with_runner(runner.clone());

        let error = backend
            .send_text(&binding(42, 900), "hello", DeliveryMode::Insert)
            .unwrap_err();

        assert!(error.to_string().contains("changed process"));
        assert_eq!(runner.calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn snapshot_screen_reads_validate_binding_before_command() {
        let runner = FakeRunner::with_outputs(vec![success(ls(42, 901))]);
        let backend = Arc::new(KittyBackend::with_runner(runner.clone()));
        let service =
            TerminalSessionService::from_backends([backend.clone() as Arc<dyn TerminalBackend>])
                .unwrap();
        let snapshot = service.snapshot().unwrap();

        let error = backend
            .read_screen_from_snapshot(&snapshot, &binding(42, 900))
            .unwrap_err();

        assert!(matches!(error, TerminalError::TargetChanged { .. }));
        assert_eq!(runner.calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn snapshot_screen_reads_validate_capability_before_command() {
        let runner = FakeRunner::with_outputs(Vec::new());
        let backend = KittyBackend::with_runner(runner.clone());
        let target = binding(42, 900);
        let snapshot = TerminalSnapshot::new(vec![SessionFacts {
            id: target.session_id().clone(),
            root_pid: target.root_pid(),
            cwd: "/a".to_owned(),
            title: "Terminal".to_owned(),
            at_prompt: false,
            focused: false,
            reported_cmd: None,
            foreground_basenames: Vec::new(),
            foreground_pids: Vec::new(),
            capabilities: SessionCapabilities::NONE,
            spawn_identity: None,
        }]);

        let error = backend
            .read_screen_from_snapshot(&snapshot, &target)
            .unwrap_err();

        assert!(matches!(error, TerminalError::Unsupported { .. }));
        assert!(runner.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn snapshot_reuses_discovery_and_unchanged_screen_reads() {
        let runner =
            FakeRunner::with_outputs(vec![success(ls(42, 900)), success("screen".to_owned())]);
        let backend = KittyBackend::with_runner(runner.clone());
        let service =
            TerminalSessionService::from_backends([Arc::new(backend) as Arc<dyn TerminalBackend>])
                .unwrap();
        let snapshot = service.snapshot().unwrap();
        let target = binding(42, 900);

        assert_eq!(
            service.read_screen_from(&snapshot, &target).unwrap(),
            "screen"
        );
        assert_eq!(
            service.read_screen_from(&snapshot, &target).unwrap(),
            "screen"
        );

        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].1, ["@", "ls"]);
        assert_eq!(
            calls[1].1,
            ["@", "get-text", "--match", "id:42", "--extent", "screen"]
        );
    }

    #[test]
    fn relaxed_screen_reads_skip_discovery_and_the_capability_recheck() {
        let runner = FakeRunner::with_outputs(vec![success("screen".to_owned())]);
        let backend = KittyBackend::with_runner(runner.clone());
        let target = binding(42, 900);

        assert_eq!(backend.read_screen_relaxed(&target).unwrap(), "screen");

        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].1,
            ["@", "get-text", "--match", "id:42", "--extent", "screen"]
        );
    }

    #[test]
    fn styled_reads_ask_kitty_for_the_visible_screen_with_ansi_styling() {
        let runner = FakeRunner::with_outputs(vec![success("\u{1b}[2mghost".to_owned())]);
        let backend = KittyBackend::with_runner(runner.clone());
        let target = binding(42, 900);

        assert_eq!(
            backend.read_screen_styled(&target).unwrap(),
            "\u{1b}[2mghost"
        );

        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].1,
            ["@", "get-text", "--match", "id:42", "--extent", "screen", "--ansi"]
        );
    }

    #[test]
    fn unscrolled_reads_use_kitty_history_extent_for_the_same_window() {
        let runner = FakeRunner::with_outputs(vec![success("history\nscreen".to_owned())]);
        let backend = KittyBackend::with_runner(runner.clone());
        let target = binding(42, 900);

        assert_eq!(
            backend.read_screen_unscrolled(&target).unwrap(),
            "history\nscreen"
        );

        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].1,
            ["@", "get-text", "--match", "id:42", "--extent", "all"]
        );
    }

    #[test]
    fn wait_cycle_emits_only_window_matching_get_text_commands() {
        let mut outputs = Vec::new();
        for _ in 0..9 {
            outputs.push(success("idle".to_owned()));
        }
        outputs.push(success(ls(42, 900)));
        for _ in 0..10 {
            outputs.push(success("idle".to_owned()));
        }
        outputs.push(success(ls(42, 900)));
        for _ in 0..6 {
            outputs.push(success("idle".to_owned()));
        }
        outputs.push(success("done\nQOL_BRIDGE_DONE_wait".to_owned()));
        outputs.push(success("done\nQOL_BRIDGE_DONE_wait".to_owned()));
        let runner = FakeRunner::with_outputs(outputs);
        let backend = Arc::new(KittyBackend::with_runner(runner.clone()));
        let terminals =
            TerminalSessionService::from_backends(vec![backend as Arc<dyn TerminalBackend>])
                .unwrap();
        let (rx, _stop) = ticker();

        let outcome = terminals
            .wait_for_completion(
                &binding(42, 900),
                "QOL_BRIDGE_DONE_wait",
                Duration::from_secs(60),
                rx,
                true,
                true,
                &|| None,
                Duration::from_secs(3600),
            )
            .unwrap();

        assert!(outcome.completed);
        assert_eq!(outcome.reads, 27);
        let calls = runner.calls.lock().unwrap();
        let get_text: Vec<&Vec<String>> = calls
            .iter()
            .map(|call| &call.1)
            .filter(|args| args.first().map(String::as_str) == Some("@"))
            .filter(|args| args.get(1).map(String::as_str) == Some("get-text"))
            .collect();
        assert_eq!(get_text.len(), 27);
        for args in get_text {
            assert_eq!(
                args,
                &["@", "get-text", "--match", "id:42", "--extent", "screen"]
            );
            assert_eq!(
                args.iter().filter(|arg| arg.as_str() == "--match").count(),
                1
            );
        }
        assert_eq!(calls.iter().filter(|call| call.1 == ["@", "ls"]).count(), 2);
    }

    struct StopSignal(Arc<std::sync::atomic::AtomicBool>);

    impl Drop for StopSignal {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn ticker() -> (std::sync::mpsc::Receiver<()>, StopSignal) {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let tick_stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            while !tick_stop.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = tx.try_send(());
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        (rx, StopSignal(stop))
    }

    fn binding(id: u64, root_pid: i32) -> SessionBinding {
        SessionBinding::new(
            SessionId::new(backend_id().clone(), id.to_string()).unwrap(),
            root_pid,
        )
        .unwrap()
    }

    fn switchboard_chords() -> Vec<Chord> {
        vec![Chord::ctrl("xx").unwrap(), Chord::ctrl("xc").unwrap()]
    }

    const CLOSE_OVERRIDE: &str =
        r"map=--when-focus-on var:qol_session_key=switchboard ctrl+x>ctrl+x send_text all \x18\x18";
    const INTERRUPT_OVERRIDE: &str =
        r"map=--when-focus-on var:qol_session_key=switchboard ctrl+x>ctrl+c send_text all \x18\x03";

    #[test]
    fn chords_pass_through_a_mapping_scoped_to_the_keyed_window() {
        let runner = FakeRunner::with_outputs(vec![
            success(ls_with_identity(42, "switchboard", "claude", "tab")),
            success(String::new()),
        ]);
        let backend = KittyBackend::with_runner(runner.clone());

        let change = backend
            .pass_chords(&binding(42, 900), &switchboard_chords())
            .unwrap();

        assert_eq!(change, ChordPassageChange::Opened);
        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].1, ["@", "ls"]);
        assert_eq!(
            calls[1].1,
            [
                "@",
                "load-config",
                "--override",
                CLOSE_OVERRIDE,
                "--override",
                INTERRUPT_OVERRIDE
            ]
        );
    }

    #[test]
    fn chords_the_running_kitty_already_passes_reload_nothing() {
        let cache = tempfile::tempdir().unwrap();
        let effective = cache.path().join("effective-config");
        std::fs::create_dir_all(&effective).unwrap();
        std::fs::write(
            effective.join("12140"),
            format!(
                "font_size 12.5\n{}\n{}\n",
                CLOSE_OVERRIDE.replacen('=', " ", 1),
                INTERRUPT_OVERRIDE.replacen('=', " ", 1)
            ),
        )
        .unwrap();
        let env = serde_json::json!({
            "KITTY_PID": "12140",
            "KITTY_CACHE_DIRECTORY": cache.path(),
        });
        let listing = format!(
            r#"[{{"id":1,"tabs":[{{"windows":[{{"id":42,"title":"Switchboard","cwd":"/work/project","pid":900,"env":{env},"user_vars":{{"qol_session_key":"switchboard","qol_session_tool":"claude","qol_session_surface":"tab"}}}}]}}]}}]"#
        );
        let runner = FakeRunner::with_outputs(vec![success(listing.clone())]);
        let backend = KittyBackend::with_runner(runner.clone());

        let change = backend
            .pass_chords(&binding(42, 900), &switchboard_chords())
            .unwrap();

        assert_eq!(change, ChordPassageChange::AlreadyOpen);
        assert_eq!(runner.calls.lock().unwrap().len(), 1);

        let runner =
            FakeRunner::with_outputs(vec![success(listing.clone()), success(String::new())]);
        let backend = KittyBackend::with_runner(runner.clone());
        let more = [Chord::ctrl("xc").unwrap(), Chord::ctrl("xk").unwrap()];

        let change = backend.pass_chords(&binding(42, 900), &more).unwrap();

        assert_eq!(change, ChordPassageChange::Opened);
        assert_eq!(
            runner.calls.lock().unwrap()[1].1,
            [
                "@",
                "load-config",
                "--override",
                r"map=--when-focus-on var:qol_session_key=switchboard ctrl+x>ctrl+k send_text all \x18\x0b"
            ]
        );
    }

    #[test]
    fn chords_do_not_pass_to_a_window_that_changed_or_has_no_key() {
        let runner = FakeRunner::with_outputs(vec![success(ls_without_identity(42))]);
        let backend = KittyBackend::with_runner(runner.clone());
        let error = backend
            .pass_chords(&binding(42, 900), &switchboard_chords())
            .unwrap_err();
        assert!(matches!(error, TerminalError::Unsupported { .. }));
        assert_eq!(runner.calls.lock().unwrap().len(), 1);

        let runner = FakeRunner::with_outputs(vec![success(ls_with_identity(
            42,
            "switchboard",
            "claude",
            "tab",
        ))]);
        let backend = KittyBackend::with_runner(runner.clone());
        let error = backend
            .pass_chords(&binding(42, 901), &switchboard_chords())
            .unwrap_err();
        assert!(matches!(error, TerminalError::TargetChanged { .. }));
        assert_eq!(runner.calls.lock().unwrap().len(), 1);
    }

    fn spawn_request(surface: SpawnSurface) -> SpawnRequest {
        SpawnRequest {
            identity: SpawnIdentity {
                key: SpawnKey::new("voice-42").unwrap(),
                tool: CliToolId::new("codex").unwrap(),
                surface,
            },
            launch: CliLaunchProgram {
                program: "codex".to_owned(),
                args: vec!["--full-auto".to_owned()],
                env: Vec::new(),
            },
            cwd: "/work/project".into(),
            title: None,
            in_active_window: false,
        }
    }

    fn ls_with_identity(id: u64, key: &str, tool: &str, surface: &str) -> String {
        format!(
            r#"[{{"id":1,"tabs":[{{"windows":[{{"id":{id},"title":"Spawned","cwd":"/work/project","pid":900,"user_vars":{{"qol_session_key":"{key}","qol_session_tool":"{tool}","qol_session_surface":"{surface}"}}}}]}}]}}]"#
        )
    }

    fn ls_without_identity(id: u64) -> String {
        format!(
            r#"[{{"id":1,"tabs":[{{"windows":[{{"id":{id},"title":"Spawned","cwd":"/work/project","pid":900}}]}}]}}]"#
        )
    }

    #[test]
    fn spawner_capability_supports_both_surfaces() {
        let backend = KittyBackend::with_runner(FakeRunner::with_outputs(Vec::new()));

        let spawner = backend.spawner().expect("kitty exposes a spawner");

        assert!(spawner.supports(SpawnSurface::Tab));
        assert!(spawner.supports(SpawnSurface::OsWindow));
    }

    #[test]
    fn spawn_launches_an_anchored_tab_into_the_current_endpoint() {
        let runner = FakeRunner::with_outputs(vec![
            success(FOCUSED_LS.to_owned()),
            success("77\n".to_owned()),
            success(ls_with_identity(77, "voice-42", "codex", "tab")),
        ]);
        let endpoints =
            FixedEndpointSource::new(vec![Endpoint::fixture("k1_2", "unix:/tmp/kitty-2")]);
        let backend = KittyBackend::with_parts(runner.clone(), endpoints);

        let session = backend
            .spawn_at(
                &spawn_request(SpawnSurface::Tab),
                Some((Endpoint::fixture("k1_2", "unix:/tmp/kitty-2"), 42)),
                Some("/usr/bin:/bin"),
            )
            .unwrap();

        assert_eq!(session.backend().to_string(), "kitty");
        assert_eq!(session.native(), "k1_2.77");
        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].1, ["@", "ls"]);
        assert_eq!(calls[1].0.as_deref(), Some("k1_2"));
        assert_eq!(
            calls[1].1,
            [
                "@",
                "launch",
                "--type",
                "tab",
                "--next-to",
                "id:42",
                "--dont-take-focus",
                "--env",
                "PATH=/usr/bin:/bin",
                "--cwd",
                "/work/project",
                "--var",
                "qol_session_key=voice-42",
                "--var",
                "qol_session_tool=codex",
                "--var",
                "qol_session_surface=tab",
                "--",
                "codex",
                "--full-auto",
            ]
        );
        assert_eq!(calls[2].1, ["@", "ls"]);
    }

    #[test]
    fn spawn_in_the_active_window_anchors_the_tab_on_kittys_last_used_window() {
        let layout = r#"[{"is_focused":false,"last_focused":false,"tabs":[{"is_active":true,"windows":[{"id":11,"title":"a","pid":1,"is_active":true}]}]},
{"is_focused":false,"last_focused":true,"tabs":[{"is_active":true,"windows":[{"id":15,"title":"b","pid":2,"is_active":true}]}]}]"#;
        let runner = FakeRunner::with_outputs(vec![
            success(layout.to_owned()),
            success("77\n".to_owned()),
            success(ls_with_identity(77, "voice-42", "codex", "tab")),
        ]);
        let backend = KittyBackend::with_runner(runner.clone());
        let mut request = spawn_request(SpawnSurface::Tab);
        request.in_active_window = true;

        backend
            .spawn_at(&request, Some((Endpoint::legacy(), 42)), None)
            .unwrap();

        let calls = runner.calls.lock().unwrap();
        assert_eq!(
            calls[1].1[..6],
            ["@", "launch", "--type", "tab", "--next-to", "id:15"]
        );
        assert_ne!(calls[1].1[6], "--dont-take-focus");
    }

    #[test]
    fn spawn_launches_an_os_window_without_an_anchor_or_path() {
        let runner = FakeRunner::with_outputs(vec![
            success(FOCUSED_LS.to_owned()),
            success("77\n".to_owned()),
            success(ls_with_identity(77, "voice-42", "codex", "os_window")),
        ]);
        let backend = KittyBackend::with_runner(runner.clone());

        let session = backend
            .spawn_at(&spawn_request(SpawnSurface::OsWindow), None, None)
            .unwrap();

        assert_eq!(session.native(), "77");
        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[1].0, None);
        assert_eq!(
            calls[1].1,
            [
                "@",
                "launch",
                "--type",
                "os-window",
                "--dont-take-focus",
                "--cwd",
                "/work/project",
                "--var",
                "qol_session_key=voice-42",
                "--var",
                "qol_session_tool=codex",
                "--var",
                "qol_session_surface=os_window",
                "--",
                "codex",
                "--full-auto",
            ]
        );
    }

    #[test]
    fn spawn_fails_closed_on_unparseable_window_ids() {
        for stdout in [
            "",
            "   ",
            "garbage",
            "77 88",
            "-1",
            "0",
            "0\n",
            "77\n88",
            "99999999999999999999999999",
        ] {
            let runner = FakeRunner::with_outputs(vec![
                success(FOCUSED_LS.to_owned()),
                success(stdout.to_owned()),
            ]);
            let backend = KittyBackend::with_runner(runner.clone());

            let error = backend
                .spawn_at(&spawn_request(SpawnSurface::OsWindow), None, None)
                .unwrap_err();

            assert!(
                matches!(error, TerminalError::SpawnFailed { .. }),
                "stdout: {stdout:?}"
            );
            assert_eq!(runner.calls.lock().unwrap().len(), 2, "stdout: {stdout:?}");
        }
    }

    #[test]
    fn spawn_fails_when_the_spawned_window_is_missing_from_discovery() {
        let runner = FakeRunner::with_outputs(vec![
            success(FOCUSED_LS.to_owned()),
            success("77\n".to_owned()),
            success(ls_with_identity(78, "voice-42", "codex", "os_window")),
        ]);
        let backend = KittyBackend::with_runner(runner.clone());

        let error = backend
            .spawn_at(&spawn_request(SpawnSurface::OsWindow), None, None)
            .unwrap_err();

        assert!(error.to_string().contains("missing from discovery"));
        assert_eq!(runner.calls.lock().unwrap().len(), 3);
    }

    #[test]
    fn spawn_fails_when_the_spawned_window_carries_a_different_identity() {
        let bodies = [
            ls_with_identity(77, "other-key", "codex", "tab"),
            ls_without_identity(77),
        ];
        for body in bodies {
            let runner = FakeRunner::with_outputs(vec![
                success(FOCUSED_LS.to_owned()),
                success("77\n".to_owned()),
                success(body),
            ]);
            let backend = KittyBackend::with_runner(runner.clone());

            let error = backend
                .spawn_at(&spawn_request(SpawnSurface::OsWindow), None, None)
                .unwrap_err();

            assert!(matches!(error, TerminalError::SpawnFailed { .. }));
            assert!(error.to_string().contains("instead of"));
            assert_eq!(runner.calls.lock().unwrap().len(), 3);
        }
    }

    #[test]
    fn spawn_fails_closed_when_a_tab_has_no_current_window() {
        let runner = FakeRunner::with_outputs(vec![success(FOCUSED_LS.to_owned())]);
        let backend = KittyBackend::with_runner(runner.clone());

        let error = backend
            .spawn_at(&spawn_request(SpawnSurface::Tab), None, None)
            .unwrap_err();

        assert!(error
            .to_string()
            .contains("missing Kitty terminal identity"));
        assert!(error.to_string().contains("KITTY_WINDOW_ID"));
        assert!(!runner
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|call| call.1.get(1).map(String::as_str) == Some("launch")));
    }

    #[test]
    fn spawn_leaves_focus_alone_when_no_kitty_window_is_focused() {
        for (focus, expected) in [
            (FOCUSED_LS, true),
            (UNFOCUSED_LS, false),
            ("not json", true),
        ] {
            let runner = FakeRunner::with_outputs(vec![
                success(focus.to_owned()),
                success("77\n".to_owned()),
                success(ls_with_identity(77, "voice-42", "codex", "tab")),
            ]);
            let backend = KittyBackend::with_runner(runner.clone());

            backend
                .spawn_at(
                    &spawn_request(SpawnSurface::Tab),
                    Some((Endpoint::legacy(), 42)),
                    None,
                )
                .unwrap();

            let calls = runner.calls.lock().unwrap();
            assert_eq!(
                calls[1].1.iter().any(|arg| arg == "--dont-take-focus"),
                expected,
                "ls: {focus}"
            );
        }
    }

    const FOCUSED_LS: &str =
        r#"[{"id":1,"is_focused":false,"tabs":[]},{"id":2,"is_focused":true,"tabs":[]}]"#;
    const UNFOCUSED_LS: &str = r#"[{"id":1,"is_focused":false,"tabs":[]},{"id":2,"tabs":[]}]"#;

    fn ls(id: u64, root_pid: i32) -> String {
        format!(
            r#"[{{"tabs":[{{"windows":[{{"id":{id},"title":"Terminal","cwd":"/a","pid":{root_pid}}}]}}]}}]"#
        )
    }

    fn success(stdout: String) -> CommandOutput {
        CommandOutput {
            success: true,
            code: Some(0),
            stdout,
            stderr: String::new(),
        }
    }

    fn script(unix: &str, windows: &str) -> Vec<String> {
        let argv = if cfg!(windows) {
            vec!["powershell", "-NoProfile", "-Command", windows]
        } else {
            vec!["sh", "-c", unix]
        };
        argv.into_iter().map(str::to_owned).collect()
    }

    fn shell_command(argv: &[String]) -> std::process::Command {
        let mut command = std::process::Command::new(&argv[0]);
        command.args(&argv[1..]);
        command
    }

    #[test]
    fn wait_with_timeout_kills_a_hung_child() {
        let mut child = shell_command(&script("exec sleep 60", "Start-Sleep 60"))
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let started = std::time::Instant::now();
        let error = wait_with_timeout(&mut child, Duration::from_millis(300)).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn wait_with_timeout_collects_large_output_without_deadlock() {
        let mut child = shell_command(&script(
            "head -c 200000 /dev/zero | tr '\\0' x",
            "[Console]::Out.Write('x' * 200000)",
        ))
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
        let output = wait_with_timeout(&mut child, Duration::from_secs(10)).unwrap();
        assert!(output.success);
        assert_eq!(output.stdout.len(), 200_000);
    }

    #[test]
    fn system_runner_times_out_while_stdin_is_unread() {
        let sleep = script("exec sleep 60", "Start-Sleep 60");
        let runner = SystemCommandRunner {
            program: std::path::PathBuf::from(&sleep[0]),
            timeout: Duration::from_millis(300),
        };
        let started = std::time::Instant::now();
        let error = runner
            .run(
                &Endpoint::legacy(),
                &sleep[1..],
                Some("x".repeat(100_000).as_str()),
            )
            .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
