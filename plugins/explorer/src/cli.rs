use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{anyhow, Context, Result};
use qol_headless::{Command, CommandResult, DoctorCheck, DoctorCheckResult, HeadlessApp};
use qol_platform::Os;

use crate::nav::path;
use crate::thumbs::{self, Flavor};
use crate::PLUGIN_ID;

const OPEN_COMMAND: &str = "open";
const SETTINGS_COMMAND: &str = "settings";
const THUMBNAIL_COMMAND: &str = "thumbnail";
const LARGE_FLAG: &str = "--large";
const SUPPORTED: [Os; 1] = [Os::Linux];

pub fn exit_code(args: impl IntoIterator<Item = String>) -> ExitCode {
    app().run(args)
}

fn app() -> HeadlessApp {
    app_with(crate::ui::open, dirs::home_dir)
}

fn app_with<Open>(open: Open, home: fn() -> Option<PathBuf>) -> HeadlessApp
where
    Open: Fn(Option<PathBuf>) -> Result<()> + Send + Sync + 'static,
{
    HeadlessApp::new(PLUGIN_ID, PLUGIN_ID)
        .about("Browse folders and pick files from the keyboard.")
        .default_command([OPEN_COMMAND])
        .command(
            Command::new(OPEN_COMMAND)
                .about("Open the Explorer window.")
                .usage(format!("{PLUGIN_ID} {OPEN_COMMAND} [path]"))
                .detail("Without a path the window opens on the home folder, or where it was last closed when the setting \"Open where it was last closed\" is on.")
                .detail("A file path opens the file's folder with the file selected.")
                .detail("A path may start with ~ for the home folder.")
                .detail("A path that starts with - is read as a flag, so write ./-name for such a folder.")
                .output("No stdout on success.")
                .exit_behavior(
                    "Exits 64 on an unknown flag or a second path; non-zero if the window cannot be opened.",
                )
                .run_result(move |context| {
                    let start = match context.args() {
                        [] => None,
                        [flag, ..] if flag.starts_with('-') => {
                            return Ok(CommandResult::usage(format!(
                                "{PLUGIN_ID}: unknown flag {flag:?}"
                            )))
                        }
                        [input] => Some(path::resolve(
                            input,
                            &home_folder(home)?,
                            &std::env::current_dir().context("no current folder")?,
                        )),
                        [_, extra, ..] => {
                            return Ok(CommandResult::usage(format!(
                                "{PLUGIN_ID}: unexpected argument {extra:?}"
                            )))
                        }
                    };
                    open(start)?;
                    Ok(CommandResult::success(""))
                }),
        )
        .command(
            Command::new(SETTINGS_COMMAND)
                .about("Open the Explorer settings page in qol-tray.")
                .usage(format!("{PLUGIN_ID} {SETTINGS_COMMAND}"))
                .output("No stdout on success.")
                .exit_behavior("Exits non-zero if qol-tray cannot open the settings page.")
                .run_result(|_| {
                    qol_apps::desktop_integration::open_plugin_settings_via_tray(PLUGIN_ID)
                        .context("failed to open the Explorer settings")?;
                    Ok(CommandResult::success(""))
                }),
        )
        .command(
            Command::new(THUMBNAIL_COMMAND)
                .about("Print the path of a preview image for a file.")
                .usage(format!("{PLUGIN_ID} {THUMBNAIL_COMMAND} <file> [{LARGE_FLAG}]"))
                .detail("The preview is 128 px on its long side, or 256 px with --large.")
                .detail("A preview another file manager already made is reused; otherwise an installed thumbnailer makes one in qol's cache folder.")
                .output("The preview's PNG path on stdout.")
                .exit_behavior(
                    "Exits 64 without a file or on an unknown flag; non-zero if no preview can be made for the file.",
                )
                .run_result(|context| {
                    let (file, flavor) = match context.args() {
                        [file] => (file, Flavor::Normal),
                        [file, flag] if flag == LARGE_FLAG => (file, Flavor::Large),
                        [] => {
                            return Ok(CommandResult::usage(format!(
                                "{PLUGIN_ID}: {THUMBNAIL_COMMAND} needs a file"
                            )))
                        }
                        [_, extra, ..] => {
                            return Ok(CommandResult::usage(format!(
                                "{PLUGIN_ID}: unexpected argument {extra:?}"
                            )))
                        }
                    };
                    let file = std::path::absolute(file).context("no current folder")?;
                    let preview = thumbs::thumbnail(&file, flavor)
                        .with_context(|| format!("no preview for {}", file.display()))?;
                    Ok(CommandResult::success(format!("{}\n", preview.display())))
                }),
        )
        .doctor_checks(doctor_checks())
}

fn home_folder(home: fn() -> Option<PathBuf>) -> Result<PathBuf> {
    home().ok_or_else(|| anyhow!("the home folder is not known"))
}

fn doctor_checks() -> Vec<DoctorCheck> {
    vec![
        DoctorCheck::new(
            "platform_supported",
            "Verify the current platform is declared by the plugin.",
            || Ok(platform_supported_result(Os::current())),
        ),
        DoctorCheck::new(
            "config_readable",
            "Read and validate the Explorer view settings without changing them.",
            || Ok(config_readable_result()),
        ),
    ]
}

fn config_readable_result() -> DoctorCheckResult {
    match crate::config::inspect() {
        Ok(inspection) => DoctorCheckResult::ok(
            "config_readable",
            inspection.source.map_or_else(
                || "No saved view settings; Explorer opens with the defaults.".to_string(),
                |path| format!("View settings at {} are valid.", path.display()),
            ),
        ),
        Err(error) => DoctorCheckResult::fail("config_readable", error.to_string())
            .with_fix("Change the view settings on Explorer's settings page to rewrite them."),
    }
}

fn platform_supported_result(os: Option<Os>) -> DoctorCheckResult {
    let label = os.map_or_else(qol_platform::os::current_label, Os::label);
    if os.is_some_and(|os| SUPPORTED.contains(&os)) {
        return DoctorCheckResult::ok("platform_supported", format!("{label} is supported."));
    }
    DoctorCheckResult::fail(
        "platform_supported",
        format!("{label} is not declared by this plugin."),
    )
    .with_fix("Run Explorer on Linux.")
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use qol_headless::{DoctorReport, DoctorStatus, Execution, EXIT_SUCCESS, EXIT_USAGE};

    use super::*;

    fn test_home() -> Option<PathBuf> {
        Some(std::env::temp_dir().join("explorer-test-home"))
    }

    fn run(args: &[&str]) -> (Execution, Vec<Option<PathBuf>>) {
        let opened = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&opened);
        let app = app_with(
            move |start| {
                sink.lock().unwrap().push(start);
                Ok(())
            },
            test_home,
        );
        let execution = app.execute(args.iter().map(|arg| (*arg).to_string()));
        let opened = opened.lock().unwrap().clone();
        (execution, opened)
    }

    #[test]
    fn open_starts_where_it_was_left_or_on_the_given_path() {
        let home = test_home().unwrap();
        let elsewhere = std::env::temp_dir().join("srv").join("data");
        let typed = elsewhere.to_str().unwrap();
        let cases: [(&[&str], Option<PathBuf>); 4] = [
            (&[], None),
            (&["open"], None),
            (&["open", "~/Git"], Some(home.join("Git"))),
            (&["open", typed], Some(elsewhere.clone())),
        ];
        for (args, expected) in cases {
            let (execution, opened) = run(args);
            assert_eq!(execution.exit_code, EXIT_SUCCESS, "args: {args:?}");
            assert_eq!(opened, vec![expected], "args: {args:?}");
        }
    }

    #[test]
    fn open_rejects_a_second_path() {
        let (execution, opened) = run(&["open", "/a", "/b"]);
        assert_eq!(execution.exit_code, EXIT_USAGE);
        assert!(execution.stderr.contains("unexpected argument \"/b\""));
        assert!(opened.is_empty());
    }

    #[test]
    fn open_rejects_a_flag_it_does_not_know() {
        for flag in ["--bogus", "-h"] {
            let (execution, opened) = run(&["open", flag]);
            assert_eq!(execution.exit_code, EXIT_USAGE, "flag: {flag}");
            assert!(
                execution.stderr.contains(&format!("unknown flag {flag:?}")),
                "flag: {flag}, stderr: {}",
                execution.stderr
            );
            assert!(opened.is_empty(), "flag: {flag}");
        }
        let (execution, opened) = run(&["open", "./-name"]);
        assert_eq!(execution.exit_code, EXIT_SUCCESS);
        assert_eq!(opened.len(), 1);
        assert!(
            opened[0]
                .as_ref()
                .is_some_and(|path| path.ends_with("-name")),
            "{opened:?}"
        );
    }

    #[test]
    fn help_first_and_final_are_equivalent() {
        let (first, _) = run(&["help", "open"]);
        let (final_token, _) = run(&["open", "help"]);
        assert_eq!(first.exit_code, EXIT_SUCCESS);
        assert_eq!(first.stdout, final_token.stdout);
        assert!(first.stdout.contains("Does not support --json."));
    }

    #[test]
    fn doctor_and_help_never_open_the_window() {
        let cases: [&[&str]; 6] = [
            &["doctor"],
            &["--json", "doctor"],
            &["doctor", "--json"],
            &["help"],
            &["help", "open"],
            &["open", "help"],
        ];
        for args in cases {
            let (execution, opened) = run(args);
            assert_eq!(execution.exit_code, EXIT_SUCCESS, "args: {args:?}");
            assert!(opened.is_empty(), "args: {args:?}");
        }
    }

    #[test]
    fn doctor_json_is_stable_in_both_global_flag_positions() {
        let (before, _) = run(&["--json", "doctor"]);
        let (after, _) = run(&["doctor", "--json"]);
        assert_eq!(before.exit_code, EXIT_SUCCESS);
        assert_eq!(before.stdout, after.stdout);
        let report: DoctorReport =
            serde_json::from_str(&before.stdout).expect("doctor output must be valid JSON");
        assert_eq!(report.plugin_id, PLUGIN_ID);
        assert_eq!(report.checks.len(), 2);
    }

    #[test]
    fn only_declared_platforms_are_supported() {
        let cases = [
            (Some(Os::Linux), DoctorStatus::Ok),
            (Some(Os::Macos), DoctorStatus::Fail),
            (Some(Os::Windows), DoctorStatus::Fail),
            (None, DoctorStatus::Fail),
        ];
        for (os, status) in cases {
            let result = platform_supported_result(os);
            assert_eq!(result.status, status, "os: {os:?}");
            assert_eq!(
                result.fix.is_some(),
                status == DoctorStatus::Fail,
                "os: {os:?}"
            );
        }
    }
}
