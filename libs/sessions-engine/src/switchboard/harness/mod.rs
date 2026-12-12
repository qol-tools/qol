use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::Result;
use qol_agent_launch::account::LaneExecCommand;
use qol_terminal_sessions::cli::{CliLaunchProgram, CliSessionInterpreter};

use super::agents::ForkAgent;
use super::chords;
use super::commands::CommandNode;
use super::LaunchPlan;

mod claude;

pub(super) use self::claude::Claude;

static CLAUDE: Claude = Claude;

pub(super) fn active() -> &'static dyn SwitchboardHarness {
    &CLAUDE
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Home {
    pub(super) home: PathBuf,
    pub(super) explicit: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Launch {
    pub(super) tool: String,
    pub(super) profile_args: Vec<String>,
    pub(super) env: Vec<(String, String)>,
    pub(super) explicit_home: Option<PathBuf>,
}

pub(super) trait SwitchboardHarness: Send + Sync {
    fn id(&self) -> &'static str;
    fn home(&self, cwd: &Path, warn: &mut dyn FnMut(String)) -> Result<Home>;
    fn launch(&self, plan: &LaunchPlan) -> Result<Launch>;
    fn here_launch(
        &self,
        plan: &LaunchPlan,
        model: &str,
        lane_exec: &LaneExecCommand,
    ) -> Result<CliLaunchProgram>;
    fn role(&self, projects: &[String]) -> String;
    fn role_revision(&self) -> String;
    fn prepare(&self, plan: &LaunchPlan, warn: &mut dyn FnMut(String)) -> Result<()>;
    fn fork_agent(&self, warn: &mut dyn FnMut(String)) -> ForkAgent;
    fn configured_fork_agent(&self) -> Result<ForkAgent, Vec<anyhow::Error>>;
    fn bind_chords(
        &self,
        interpreter: &CliSessionInterpreter,
        plan: &LaunchPlan,
        warn: &mut dyn FnMut(String),
    ) -> chords::Bound;
    fn hook_names(&self) -> &'static [&'static str];
    fn hook(
        &self,
        name: &str,
        args: &[OsString],
        warn: &mut dyn FnMut(String),
    ) -> Option<Result<Vec<String>>>;
    fn auth(&self, args: &[OsString], warn: &mut dyn FnMut(String)) -> Result<Vec<String>>;
    fn command_tree(&self) -> (Option<String>, Vec<CommandNode>);
    fn help(&self) -> String;
    fn stale_assets(&self, dir: &Path, fork: Option<&ForkAgent>) -> Vec<String>;
    fn write_assets(&self, dir: &Path, fork: Option<&ForkAgent>) -> Result<()>;
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use qol_terminal_sessions::cli::{
        CliSessionDescriptor, CliSessionEvidence, CliSessionStrategy, CliTool, CliToolColor,
        CliToolId,
    };
    use qol_terminal_sessions::{
        BackendId, SessionCapabilities, SessionFacts, SessionId, SpawnIdentity, SpawnKey,
        SpawnSurface,
    };

    use super::*;

    use super::super::{
        help, help_with, hooks, live_switchboard, role, role_revision, role_revision_with,
        role_with, tag_args, update,
    };

    const SECOND_ASSET: &str = "second-harness.json";
    const SECOND_BODY: &str = "second assets\n";

    struct Second;

    impl SwitchboardHarness for Second {
        fn id(&self) -> &'static str {
            "second"
        }

        fn home(&self, cwd: &Path, _warn: &mut dyn FnMut(String)) -> Result<Home> {
            Ok(Home {
                home: cwd.join("second-home"),
                explicit: None,
            })
        }

        fn launch(&self, _plan: &LaunchPlan) -> Result<Launch> {
            Ok(Launch {
                tool: "second".to_owned(),
                profile_args: vec!["--second".to_owned()],
                env: vec![("SECOND".to_owned(), "1".to_owned())],
                explicit_home: None,
            })
        }

        fn here_launch(
            &self,
            _plan: &LaunchPlan,
            _model: &str,
            _lane_exec: &LaneExecCommand,
        ) -> Result<CliLaunchProgram> {
            Ok(CliLaunchProgram::new("second"))
        }

        fn role(&self, _projects: &[String]) -> String {
            "second role".to_owned()
        }

        fn role_revision(&self) -> String {
            "second revision.".to_owned()
        }

        fn prepare(&self, plan: &LaunchPlan, _warn: &mut dyn FnMut(String)) -> Result<()> {
            self.write_assets(&plan.cwd, None)
        }

        fn fork_agent(&self, _warn: &mut dyn FnMut(String)) -> ForkAgent {
            ForkAgent::default()
        }

        fn configured_fork_agent(&self) -> Result<ForkAgent, Vec<anyhow::Error>> {
            Ok(ForkAgent::default())
        }

        fn bind_chords(
            &self,
            _interpreter: &CliSessionInterpreter,
            _plan: &LaunchPlan,
            _warn: &mut dyn FnMut(String),
        ) -> chords::Bound {
            chords::Bound::default()
        }

        fn hook_names(&self) -> &'static [&'static str] {
            &["second-hook"]
        }

        fn hook(
            &self,
            name: &str,
            _args: &[OsString],
            _warn: &mut dyn FnMut(String),
        ) -> Option<Result<Vec<String>>> {
            if name == "second-hook" {
                return Some(Ok(vec!["second hook".to_owned()]));
            }
            None
        }

        fn auth(&self, _args: &[OsString], _warn: &mut dyn FnMut(String)) -> Result<Vec<String>> {
            Ok(vec!["second auth".to_owned()])
        }

        fn command_tree(&self) -> (Option<String>, Vec<CommandNode>) {
            (Some("second status".to_owned()), Vec::new())
        }

        fn help(&self) -> String {
            "second help".to_owned()
        }

        fn stale_assets(&self, dir: &Path, _fork: Option<&ForkAgent>) -> Vec<String> {
            let current = std::fs::read_to_string(dir.join(SECOND_ASSET)).ok();
            if current.as_deref() == Some(SECOND_BODY) {
                return Vec::new();
            }
            vec![SECOND_ASSET.to_owned()]
        }

        fn write_assets(&self, dir: &Path, _fork: Option<&ForkAgent>) -> Result<()> {
            std::fs::create_dir_all(dir)?;
            std::fs::write(dir.join(SECOND_ASSET), SECOND_BODY)?;
            Ok(())
        }
    }

    struct SecondStrategy {
        tool: CliTool,
    }

    impl SecondStrategy {
        fn new() -> Self {
            Self {
                tool: CliTool::new(
                    CliToolId::new("second").unwrap(),
                    "Second",
                    CliToolColor::new(1, 2, 3),
                ),
            }
        }
    }

    impl CliSessionStrategy for SecondStrategy {
        fn tool(&self) -> &CliTool {
            &self.tool
        }

        fn matches(&self, _session: &SessionFacts) -> bool {
            true
        }

        fn describe(&self, _session: &SessionFacts) -> CliSessionDescriptor {
            CliSessionDescriptor {
                tool: self.tool.clone(),
                display_name: Some("second".to_owned()),
                external_id: None,
                external_id_authoritative: false,
                has_activity: None,
                evidence: CliSessionEvidence::default(),
            }
        }
    }

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    fn plan(root: &tempfile::TempDir) -> LaunchPlan {
        LaunchPlan::bare(
            "claude-sonnet-5-5",
            "medium",
            root.path().join("switchboard"),
            PathBuf::from("/plugins/qol-cli-sessions/qol-cli-sessions"),
        )
    }

    fn switchboard_facts() -> SessionFacts {
        SessionFacts {
            id: SessionId::new(BackendId::new("kitty").unwrap(), "7").unwrap(),
            root_pid: 10,
            cwd: "/work".to_owned(),
            title: "Terminal".to_owned(),
            at_prompt: true,
            focused: false,
            reported_cmd: None,
            foreground_basenames: vec!["second".to_owned()],
            foreground_pids: Vec::new(),
            capabilities: SessionCapabilities::ALL,
            spawn_identity: Some(SpawnIdentity {
                key: SpawnKey::new("switchboard").unwrap(),
                tool: CliToolId::new("claude").unwrap(),
                surface: SpawnSurface::Tab,
            }),
        }
    }

    #[test]
    fn a_second_harness_supplies_its_own_role_revision_and_help() {
        assert_eq!(role_with(&Second, &[]), "second role");
        assert_eq!(role_revision_with(&Second), "second revision.");
        assert_eq!(help_with(&Second), "second help");
        assert_eq!(role_with(&Claude, &[]), role(&[]));
        assert_eq!(role_revision_with(&Claude), role_revision());
        assert_eq!(help_with(&Claude), help());
        assert_ne!(role_with(&Second, &[]), role_with(&Claude, &[]));
    }

    #[test]
    fn a_second_harness_supplies_the_launch_command() {
        let root = tempfile::tempdir().unwrap();
        let plan = plan(&root);
        assert_eq!(
            Second.launch(&plan).unwrap(),
            Launch {
                tool: "second".to_owned(),
                profile_args: vec!["--second".to_owned()],
                env: vec![("SECOND".to_owned(), "1".to_owned())],
                explicit_home: None,
            }
        );
        let interpreter = CliSessionInterpreter::from_strategies([
            Arc::new(SecondStrategy::new()) as Arc<dyn CliSessionStrategy>
        ])
        .unwrap();
        let facts = [switchboard_facts()];
        assert_eq!(
            live_switchboard(&Second, &interpreter, &facts).map(|held| held.id.to_string()),
            Some("kitty:7".to_owned())
        );
        assert!(
            live_switchboard(&Claude, &interpreter, &facts).is_none(),
            "a session the interpreter reads as another tool is not this harness's switchboard"
        );
    }

    #[test]
    fn a_second_harness_owns_its_assets_and_hooks() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(
            Second.stale_assets(root.path(), None),
            [SECOND_ASSET.to_owned()]
        );

        let dir = root.path();
        let written = update::run_in(&Second, dir, &mut |_| {}).unwrap();
        assert!(written[0].contains(SECOND_ASSET), "{written:?}");
        assert!(dir.join(SECOND_ASSET).is_file());
        let current = update::run_in(&Second, dir, &mut |_| {}).unwrap();
        assert!(!current[0].contains(SECOND_ASSET), "{current:?}");

        assert_eq!(
            hooks::run_with(&Second, &args(&["second-hook"]), &mut |_| {}).unwrap(),
            ["second hook"]
        );
        let error = hooks::run_with(&Claude, &args(&["second-hook"]), &mut |_| {})
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("unknown switchboard hook `second-hook`"),
            "{error}"
        );
    }

    #[test]
    fn the_window_tag_carries_the_active_harness_id() {
        assert_eq!(
            tag_args("42", Second.id()),
            [
                "@",
                "set-user-vars",
                "--match",
                "id:42",
                "qol_session_key=switchboard",
                "qol_session_tool=second",
                "qol_session_surface=tab",
            ]
        );
        assert_eq!(active().id(), "claude");
    }
}
