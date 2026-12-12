use std::ffi::OsString;
use std::path::Path;

use anyhow::{anyhow, bail, Result};
use serde_json::json;

use super::agents::ForkAgent;
use super::harness::{self, SwitchboardHarness};
use super::paths;

pub(super) const UPDATE: &str = "update";

pub(super) fn run(args: &[OsString], warn: &mut dyn FnMut(String)) -> Result<Vec<String>> {
    run_with(harness::active(), args, warn)
}

pub(super) fn run_with(
    harness: &dyn SwitchboardHarness,
    args: &[OsString],
    warn: &mut dyn FnMut(String),
) -> Result<Vec<String>> {
    if !args.is_empty() {
        bail!("usage: qol sessions switchboard update");
    }
    let dir =
        paths::switchboard_dir().ok_or_else(|| anyhow!("the sessions data folder is not known"))?;
    run_in(harness, &dir, warn)
}

pub(super) fn run_in(
    harness: &dyn SwitchboardHarness,
    dir: &Path,
    warn: &mut dyn FnMut(String),
) -> Result<Vec<String>> {
    let fork = harness
        .configured_fork_agent()
        .map_err(|errors| {
            for error in errors {
                warn(format!("the fork agent files stay as they are: {error:#}"));
            }
        })
        .ok();
    let stale = stale_with(harness, dir, fork.as_ref());
    if !stale.is_empty() {
        harness.write_assets(dir, fork.as_ref())?;
    }
    Ok(vec![json!({ "stale": stale }).to_string()])
}

fn stale_with(
    harness: &dyn SwitchboardHarness,
    dir: &Path,
    fork: Option<&ForkAgent>,
) -> Vec<String> {
    harness.stale_assets(dir, fork)
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::plugin;

    #[test]
    fn a_fresh_folder_is_stale_until_written_and_then_current() {
        let root = tempfile::TempDir::new().unwrap();
        let fork = ForkAgent::default();
        let claude = harness::Claude;
        let before = stale_with(&claude, root.path(), Some(&fork));
        assert!(
            before.contains(&"plugin/hooks/register.tsx".to_owned()),
            "{before:?}"
        );
        assert!(
            before
                .iter()
                .any(|file| file.starts_with(".claude/agents/")),
            "{before:?}"
        );

        claude.write_assets(root.path(), Some(&fork)).unwrap();
        assert_eq!(
            stale_with(&claude, root.path(), Some(&fork)),
            Vec::<String>::new()
        );

        let module = plugin::dir(root.path()).join("hooks/register.tsx");
        std::fs::write(&module, "an older build").unwrap();
        std::fs::write(
            plugin::dir(root.path()).join("hooks/register.ts"),
            "retired",
        )
        .unwrap();
        assert_eq!(
            stale_with(&claude, root.path(), Some(&fork)),
            vec![
                "plugin/hooks/register.tsx".to_owned(),
                "plugin/hooks/register.ts".to_owned()
            ]
        );
        let agent = root.path().join(".claude/agents/project-fork.md");
        std::fs::write(&agent, "an older prompt").unwrap();
        assert!(stale_with(&claude, root.path(), Some(&fork))
            .contains(&".claude/agents/project-fork.md".to_owned()));
        assert!(!stale_with(&claude, root.path(), None)
            .iter()
            .any(|file| file.starts_with(".claude/agents/")));
    }

    #[test]
    fn update_takes_no_arguments() {
        let mut warn = |_: String| {};
        assert!(run(&[OsString::from("--check")], &mut warn).is_err());
    }
}
