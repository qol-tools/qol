use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use qol_terminal_sessions::cli::{CliLaunchProgram, CliSessionInterpreter};

use super::chords;
use super::commands::CommandNode;
use super::LaunchPlan;
use crate::agent_policy::{enforce_tool_model, DispatchPolicy};
use crate::launch::LaunchDefaults;

mod antigravity;
mod claude;
mod pi;

pub(super) use self::antigravity::Antigravity;
pub(super) use self::claude::Claude;
pub(super) use self::pi::Pi;

pub(super) const HARNESS_ENV: &str = "QOL_SWITCHBOARD_HARNESS";
const DEFAULT_AUTO: &str = "auto";

static CLAUDE: Claude = Claude;
static PI: Pi = Pi;
static ANTIGRAVITY: Antigravity = Antigravity;
static ALL: [&dyn SwitchboardHarness; 3] = [&CLAUDE, &PI, &ANTIGRAVITY];

pub(super) fn active() -> &'static dyn SwitchboardHarness {
    &CLAUDE
}

pub(super) fn all() -> &'static [&'static dyn SwitchboardHarness] {
    &ALL
}

pub(super) fn by_id(id: &str) -> Result<&'static dyn SwitchboardHarness> {
    let trimmed = id.trim();
    if trimmed.eq_ignore_ascii_case("antigravity") {
        return Ok(&ANTIGRAVITY);
    }
    all()
        .iter()
        .copied()
        .find(|harness| harness.id().eq_ignore_ascii_case(trimmed))
        .ok_or_else(|| {
            let names: Vec<&str> = all().iter().map(|harness| harness.id()).collect();
            anyhow!(
                "unknown switchboard harness `{}`; expected one of: {}",
                id,
                names.join(", ")
            )
        })
}

pub(super) fn active_for_env() -> Result<&'static dyn SwitchboardHarness> {
    match std::env::var(HARNESS_ENV) {
        Ok(value) if !value.trim().is_empty() => by_id(&value),
        _ => Ok(active()),
    }
}

pub(super) fn resolve(
    explicit_harness: Option<&str>,
    explicit_model: Option<&str>,
    path_env: Option<&str>,
) -> Result<&'static dyn SwitchboardHarness> {
    if let Some(harness) = explicit_harness
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case(DEFAULT_AUTO))
    {
        return by_id(harness);
    }
    if let Some(model) = explicit_model
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if let Some(harness) = infer_for_model(model) {
            return Ok(harness);
        }
    }
    Ok(default_for_environment(path_env))
}

pub fn default_model_for_harness(harness_id: Option<&str>) -> String {
    match harness_id
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case(DEFAULT_AUTO))
        .and_then(|id| by_id(id).ok())
    {
        Some(harness) => harness.resolved_default_model(),
        None => resolve(None, None, None)
            .map(|harness| harness.resolved_default_model())
            .unwrap_or_else(|_| active().resolved_default_model()),
    }
}

fn infer_for_model(model: &str) -> Option<&'static dyn SwitchboardHarness> {
    let defaults = crate::spawn::config_launch_defaults().ok()?;
    let policy = crate::spawn::config_dispatch_policy().ok()?;
    infer_for_model_with(model, &policy, &defaults)
}

pub(super) fn owner_of_model(model: &str) -> Option<&'static dyn SwitchboardHarness> {
    owner_of_model_with(model, infer_for_model(model))
}

fn owner_of_model_with(
    model: &str,
    inferred: Option<&'static dyn SwitchboardHarness>,
) -> Option<&'static dyn SwitchboardHarness> {
    let model = model.trim();
    if model.is_empty() {
        return None;
    }
    inferred.or_else(|| {
        all()
            .iter()
            .copied()
            .find(|harness| harness.default_model() == model)
    })
}

fn infer_for_model_with(
    model: &str,
    policy: &DispatchPolicy,
    defaults: &LaunchDefaults,
) -> Option<&'static dyn SwitchboardHarness> {
    let trimmed = model.trim();
    if trimmed.is_empty() {
        return None;
    }
    if super::agents::admit_for(
        "claude",
        &super::agents::CLAUDE_FAMILIES,
        trimmed,
        defaults,
        policy,
    )
    .is_ok()
        && is_claude_model_name(trimmed, defaults)
    {
        return Some(&CLAUDE);
    }
    if policy
        .tool_models
        .get("pi")
        .is_some_and(|list| !list.is_empty())
        && enforce_tool_model("pi", trimmed, &policy.tool_models).is_ok()
        && !is_claude_model_name(trimmed, defaults)
    {
        return Some(&PI);
    }
    if policy
        .tool_models
        .get("agy")
        .is_some_and(|list| !list.is_empty())
        && enforce_tool_model("agy", trimmed, &policy.tool_models).is_ok()
        && !is_claude_model_name(trimmed, defaults)
    {
        return Some(&ANTIGRAVITY);
    }
    None
}

fn is_claude_model_name(model: &str, defaults: &LaunchDefaults) -> bool {
    let resolved = defaults.alias(Some(model.to_owned())).unwrap_or_default();
    let lower = resolved.to_ascii_lowercase();
    lower.starts_with("claude-")
        || super::agents::CLAUDE_FAMILIES
            .iter()
            .any(|family| *family == lower)
}

fn default_for_environment(path_env: Option<&str>) -> &'static dyn SwitchboardHarness {
    if let Ok(value) = std::env::var(HARNESS_ENV) {
        if let Ok(harness) = by_id(&value) {
            return harness;
        }
    }
    if let (Ok(defaults), Ok(policy)) = (
        crate::spawn::config_launch_defaults(),
        crate::spawn::config_dispatch_policy(),
    ) {
        if let Some(harness) = infer_for_defaults(&policy, &defaults) {
            return harness;
        }
    }
    let claude_on_path = command_exists("claude", path_env);
    let pi_on_path = command_exists("pi", path_env);
    let agy_on_path = command_exists("agy", path_env);
    if !claude_on_path && pi_on_path {
        return &PI;
    }
    if !claude_on_path && !pi_on_path && agy_on_path {
        return &ANTIGRAVITY;
    }
    &CLAUDE
}

fn infer_for_defaults(
    policy: &DispatchPolicy,
    defaults: &LaunchDefaults,
) -> Option<&'static dyn SwitchboardHarness> {
    let model = defaults.alias(policy.default_model.clone())?;
    infer_for_model_with(&model, policy, defaults)
}

fn command_exists(program: &str, path_env: Option<&str>) -> bool {
    let candidates = path_env
        .map(std::ffi::OsString::from)
        .or_else(|| std::env::var_os("PATH"));
    let Some(paths) = candidates else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| {
        let candidate = dir.join(program);
        candidate.is_file() || candidate.with_extension("exe").is_file()
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Home {
    pub(super) home: PathBuf,
    pub(super) explicit: Option<PathBuf>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct ForkDefaults {
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
    pub(super) models: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Launch {
    pub(super) tool: String,
    pub(super) profile_args: Vec<String>,
    pub(super) env: Vec<(String, String)>,
    pub(super) explicit_home: Option<PathBuf>,
}

pub fn model_options(harness_id: &str) -> Vec<String> {
    by_id(harness_id)
        .map(|harness| harness.model_options())
        .unwrap_or_default()
}

pub fn effort_options(harness_id: &str, model: &str) -> Vec<(&'static str, &'static str)> {
    by_id(harness_id)
        .map(|harness| harness.effort_options(model))
        .unwrap_or_default()
}

pub(super) trait SwitchboardHarness: Send + Sync {
    fn id(&self) -> &'static str;
    fn default_model(&self) -> &'static str;
    fn default_effort(&self) -> &'static str;
    fn resolved_default_model(&self) -> String {
        self.default_model().to_owned()
    }
    fn model_options(&self) -> Vec<String> {
        vec![self.resolved_default_model()]
    }
    fn effort_options(&self, _model: &str) -> Vec<(&'static str, &'static str)> {
        vec![
            ("low", "Low"),
            ("medium", "Medium"),
            ("high", "High"),
            ("xhigh", "Extra high"),
            ("max", "Max"),
        ]
    }
    fn fork_defaults(&self, warn: &mut dyn FnMut(String)) -> ForkDefaults;
    fn home(&self, cwd: &Path, warn: &mut dyn FnMut(String)) -> Result<Home>;
    fn launch(&self, plan: &LaunchPlan) -> Result<Launch>;
    fn here_launch(&self, plan: &LaunchPlan, model: &str) -> Result<CliLaunchProgram>;
    fn board_pane_launch(&self, _plan: &LaunchPlan, _model: &str) -> Option<CliLaunchProgram> {
        None
    }
    fn role(&self, projects: &[String]) -> String;
    fn role_revision(&self) -> String;
    fn prepare(&self, plan: &LaunchPlan, warn: &mut dyn FnMut(String)) -> Result<()>;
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
    fn stale_assets(&self, dir: &Path, warn: &mut dyn FnMut(String)) -> Vec<String>;
    fn write_assets(&self, dir: &Path, warn: &mut dyn FnMut(String)) -> Result<()>;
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

        fn default_model(&self) -> &'static str {
            "second-model"
        }

        fn default_effort(&self) -> &'static str {
            "medium"
        }

        fn fork_defaults(&self, _warn: &mut dyn FnMut(String)) -> ForkDefaults {
            ForkDefaults::default()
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

        fn here_launch(&self, _plan: &LaunchPlan, _model: &str) -> Result<CliLaunchProgram> {
            Ok(CliLaunchProgram::new("second"))
        }

        fn role(&self, _projects: &[String]) -> String {
            "second role".to_owned()
        }

        fn role_revision(&self) -> String {
            "second revision.".to_owned()
        }

        fn prepare(&self, plan: &LaunchPlan, warn: &mut dyn FnMut(String)) -> Result<()> {
            self.write_assets(&plan.cwd, warn)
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

        fn stale_assets(&self, dir: &Path, _warn: &mut dyn FnMut(String)) -> Vec<String> {
            let current = std::fs::read_to_string(dir.join(SECOND_ASSET)).ok();
            if current.as_deref() == Some(SECOND_BODY) {
                return Vec::new();
            }
            vec![SECOND_ASSET.to_owned()]
        }

        fn write_assets(&self, dir: &Path, _warn: &mut dyn FnMut(String)) -> Result<()> {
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
                tool: CliToolId::new("second").unwrap(),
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
        let mut stale = switchboard_facts();
        stale.spawn_identity.as_mut().unwrap().tool = CliToolId::new("claude").unwrap();
        assert!(
            live_switchboard(&Second, &interpreter, &[stale]).is_none(),
            "a tab tagged with another harness's tool is not this harness's switchboard"
        );
    }

    #[test]
    fn a_second_harness_owns_its_assets_and_hooks() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(
            Second.stale_assets(root.path(), &mut |_| {}),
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
        assert_eq!(by_id("pi").unwrap().id(), "pi");
        assert_eq!(by_id("claude").unwrap().id(), "claude");
        assert_eq!(by_id("agy").unwrap().id(), "agy");
        assert_eq!(by_id("antigravity").unwrap().id(), "agy");
        assert!(by_id("unknown").is_err());

        let policy = DispatchPolicy {
            tool_models: std::collections::BTreeMap::from([
                ("pi".to_owned(), vec!["deepseek-flash".to_owned()]),
                ("agy".to_owned(), vec!["gemini-4-neon-medium".to_owned()]),
                ("claude".to_owned(), vec!["claude-opus-*".to_owned()]),
            ]),
            ..DispatchPolicy::default()
        };
        let defaults = LaunchDefaults::default();
        assert_eq!(
            infer_for_model_with("deepseek-flash", &policy, &defaults).map(|h| h.id()),
            Some("pi")
        );
        assert_eq!(
            infer_for_model_with("gemini-4-neon-medium", &policy, &defaults).map(|h| h.id()),
            Some("agy")
        );
        assert_eq!(
            infer_for_model_with("claude-opus-5-5", &policy, &defaults).map(|h| h.id()),
            Some("claude")
        );
        let owner = |model: &str| {
            owner_of_model_with(model, infer_for_model_with(model, &policy, &defaults))
                .map(|harness| harness.id())
        };
        assert_eq!(owner("claude-opus-5-5"), Some("claude"));
        assert_eq!(owner("deepseek-flash"), Some("pi"));
        assert_eq!(owner("claude-sonnet-5-5"), Some("claude"));
        assert_eq!(owner("unlisted-model"), None);
        assert_eq!(owner(" "), None);
        let pi_policy = DispatchPolicy {
            default_model: Some("deepseek-flash".to_owned()),
            ..policy.clone()
        };
        assert_eq!(
            infer_for_defaults(&pi_policy, &defaults).map(|h| h.id()),
            Some("pi")
        );
        let agy_policy = DispatchPolicy {
            default_model: Some("gemini-4-neon-medium".to_owned()),
            ..policy
        };
        assert_eq!(
            infer_for_defaults(&agy_policy, &defaults).map(|h| h.id()),
            Some("agy")
        );
        assert!(!model_options("agy").is_empty());
        assert_eq!(effort_options("agy", "gemini-4-neon-medium").len(), 5);
    }
}
