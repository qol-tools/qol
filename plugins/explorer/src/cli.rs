#![allow(clippy::print_stdout)]

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{anyhow, Context, Result};
use qol_headless::{Command, CommandResult, DoctorCheck, DoctorCheckResult, HeadlessApp};
use qol_platform::Os;

use crate::activity;
use crate::nav::path;
use crate::thumbs::{self, Flavor};
use crate::PLUGIN_ID;

const OPEN_COMMAND: &str = "open";
const SETTINGS_COMMAND: &str = "settings";
const THUMBNAIL_COMMAND: &str = "thumbnail";
const LARGE_FLAG: &str = "--large";
const ACTIVITY_COMMAND: &str = "activity";
const ACTIVITY_SHOWN: usize = 50;
const SUPPORTED: [Os; 1] = [Os::Linux];

pub fn exit_code(args: impl IntoIterator<Item = String>) -> ExitCode {
    app().run(args)
}

fn app() -> HeadlessApp {
    app_with(crate::app::open, dirs::home_dir)
}

pub fn resident() -> ExitCode {
    match crate::app::serve_resident(|| println!("{}", crate::app::READY)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::error!("the kept ready Explorer could not start: {error:#}");
            ExitCode::FAILURE
        }
    }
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
                .detail("Without a path the window opens in the folder it was last closed in, or on the home folder when no window was closed before.")
                .detail("The setting \"Open where it was last closed\" is on by default; with it off a window without a path opens on the home folder.")
                .detail("A file path opens the file's folder with the file selected.")
                .detail("A path may start with ~ for the home folder.")
                .detail("A path that starts with - is read as a flag, so write ./-name for such a folder.")
                .detail("When the setting \"Keep Explorer ready\" is on, as it is by default, the window opens in the Explorer that qol-tray keeps loaded and this command exits at once; when that Explorer does not answer, or the setting is off, the window opens in this process.")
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
        .command(activity_command(
            Arc::new(activity::file),
            Arc::new(dirs::home_dir),
        ))
        .doctor_checks(doctor_checks())
}

type Locate = Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>;

fn activity_command(file: Locate, home: Locate) -> Command {
    let json_file = Arc::clone(&file);
    Command::new(ACTIVITY_COMMAND)
        .about("Print the folders Explorer windows entered, the file actions they took and how long each window took to open.")
        .usage(format!("{PLUGIN_ID} {ACTIVITY_COMMAND} [count]"))
        .detail(format!(
            "Prints the newest {ACTIVITY_SHOWN} entries, oldest first; a count prints that many instead."
        ))
        .detail("A window adds an entry when it enters a folder, and when a copy, cut, paste, drop, duplicate, trash, delete, rename, new folder, new file, undo or redo ends.")
        .detail("A window also adds an entry once it is shown, with the ms from Explorer starting to the app being ready, the window being made, the folder being listed, the first draw and the window showing.")
        .detail("A window the kept ready Explorer opens counts from the moment it was asked for, has no app ready step, and its entry says kept ready.")
        .detail(format!(
            "Entries are kept in {} in Explorer's data folder, readable by your user only; past {} entries or {} KiB the oldest are dropped.",
            activity::FILE_NAME,
            activity::BOUNDS.entries,
            activity::BOUNDS.bytes / 1024
        ))
        .output("One line per entry: local time, the window's process id and window number as pid:window (the process id alone for entries saved without a window number), and what happened. With --json, an object with file, entries (the saved entries, oldest first) and unreadable (lines that could not be read).")
        .exit_behavior(
            "Exits 64 on a count that is not a positive number or a second argument (1 with --json); non-zero if the file cannot be read.",
        )
        .run_result(move |context| {
            let count = match activity_count(context.args()) {
                Ok(count) => count,
                Err(problem) => return Ok(CommandResult::usage(problem)),
            };
            let (path, read) = read_activity(&file)?;
            let shown = activity::newest(&read.entries, count);
            let home = home();
            let mut result =
                CommandResult::success(activity::lines(shown, home.as_deref(), &chrono::Local));
            if read.unreadable > 0 {
                result.stderr = format!(
                    "{PLUGIN_ID}: skipped {} lines of {} that could not be read\n",
                    read.unreadable,
                    path.display()
                );
            }
            Ok(result)
        })
        .run_json(move |context| {
            let count = activity_count(context.args()).map_err(|problem| anyhow!(problem))?;
            let (path, read) = read_activity(&json_file)?;
            Ok(serde_json::json!({
                "file": path.to_string_lossy(),
                "entries": activity::newest(&read.entries, count),
                "unreadable": read.unreadable,
            }))
        })
}

fn activity_count(args: &[String]) -> std::result::Result<usize, String> {
    match args {
        [] => Ok(ACTIVITY_SHOWN),
        [count] => count
            .parse::<usize>()
            .ok()
            .filter(|count| *count > 0)
            .ok_or_else(|| {
                format!("{PLUGIN_ID}: the count must be a positive number, not {count:?}")
            }),
        [_, extra, ..] => Err(format!("{PLUGIN_ID}: unexpected argument {extra:?}")),
    }
}

fn read_activity(file: &Locate) -> Result<(PathBuf, activity::Read)> {
    let path = file().ok_or_else(|| anyhow!("the data folder is not known"))?;
    let read =
        activity::read(&path).with_context(|| format!("could not read {}", path.display()))?;
    Ok((path, read))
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
        DoctorCheck::new(
            "keep_ready",
            "Check that the Explorer daemon answers when \"Keep Explorer ready\" is on.",
            || {
                Ok(keep_ready_result(
                    crate::config::load().keep_ready,
                    crate::app::dispatcher_answers,
                ))
            },
        ),
    ]
}

fn keep_ready_result(keep_ready: bool, answers: impl FnOnce() -> bool) -> DoctorCheckResult {
    if !keep_ready {
        return DoctorCheckResult::ok(
            "keep_ready",
            "Keep Explorer ready is off, so each window starts its own Explorer process.",
        );
    }
    if answers() {
        return DoctorCheckResult::ok(
            "keep_ready",
            "Keep Explorer ready is on and the Explorer daemon answers, so windows open in the Explorer kept loaded.",
        );
    }
    DoctorCheckResult::warn(
        "keep_ready",
        "Keep Explorer ready is on but no Explorer daemon answers, so each window starts its own Explorer process.",
    )
    .with_fix("Start qol-tray, which runs the Explorer daemon.")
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
        assert_eq!(report.checks.len(), 3);
    }

    #[test]
    fn keep_ready_asks_the_daemon_only_when_it_is_on() {
        let cases = [
            (false, false, DoctorStatus::Ok, false),
            (false, true, DoctorStatus::Ok, false),
            (true, true, DoctorStatus::Ok, true),
            (true, false, DoctorStatus::Warn, true),
        ];
        for (keep_ready, answers, status, asked) in cases {
            let was_asked = std::cell::Cell::new(false);
            let result = keep_ready_result(keep_ready, || {
                was_asked.set(true);
                answers
            });
            assert_eq!(
                result.status, status,
                "keep_ready={keep_ready} answers={answers}"
            );
            assert_eq!(
                was_asked.get(),
                asked,
                "keep_ready={keep_ready} answers={answers}"
            );
        }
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

    fn activity_app(file: Option<PathBuf>) -> HeadlessApp {
        HeadlessApp::new(PLUGIN_ID, PLUGIN_ID).command(activity_command(
            Arc::new(move || file.clone()),
            Arc::new(|| Some(PathBuf::from("/home/u"))),
        ))
    }

    fn saved_activity(lines: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::TempDir::new().unwrap();
        let file = dir.path().join(activity::FILE_NAME);
        std::fs::write(&file, lines).unwrap();
        (dir, file)
    }

    const TWO_ENTRIES: &str = concat!(
        r#"{"at_ms":1000,"pid":7,"kind":"entered","folder":"/home/u/a","via":"pin"}"#,
        "\n",
        r#"{"at_ms":2000,"pid":7,"kind":"acted","act":"trash","outcome":"partial","items":2,"failed":1,"folder":"/home/u/a"}"#,
        "\n",
    );

    #[test]
    fn activity_prints_the_newest_entries_oldest_first() {
        let (_dir, file) = saved_activity(TWO_ENTRIES);
        let app = activity_app(Some(file));
        let cases: [(&[&str], &[&str]); 3] = [
            (
                &["activity"],
                &[
                    "entered ~/a by pin",
                    "trash, 2 items in ~/a, partial (1 failed)",
                ],
            ),
            (
                &["activity", "2"],
                &["entered ~/a by pin", "trash, 2 items"],
            ),
            (
                &["activity", "1"],
                &["trash, 2 items in ~/a, partial (1 failed)"],
            ),
        ];
        for (args, expected) in cases {
            let execution = app.execute(args.iter().map(|arg| (*arg).to_string()));
            assert_eq!(execution.exit_code, EXIT_SUCCESS, "args: {args:?}");
            let lines: Vec<&str> = execution.stdout.lines().collect();
            assert_eq!(lines.len(), expected.len(), "args: {args:?} {lines:?}");
            for (line, wanted) in lines.iter().zip(expected) {
                assert!(line.contains("      7  "), "pid column: {line}");
                assert!(line.contains(wanted), "args: {args:?} line: {line}");
            }
            assert!(execution.stderr.is_empty(), "args: {args:?}");
        }
    }

    #[test]
    fn activity_json_holds_the_saved_entries_unchanged() {
        let (_dir, file) = saved_activity(&format!("garbage\n{TWO_ENTRIES}"));
        let app = activity_app(Some(file.clone()));
        for args in [["--json", "activity"], ["activity", "--json"]] {
            let execution = app.execute(args.iter().map(|arg| (*arg).to_string()));
            assert_eq!(execution.exit_code, EXIT_SUCCESS, "args: {args:?}");
            let value: serde_json::Value = serde_json::from_str(&execution.stdout).unwrap();
            let saved: Vec<serde_json::Value> = TWO_ENTRIES
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(
                value,
                serde_json::json!({
                    "file": file.to_string_lossy(),
                    "entries": saved,
                    "unreadable": 1,
                }),
                "args: {args:?}"
            );
        }
    }

    #[test]
    fn activity_reports_lines_it_skipped_on_stderr() {
        let (_dir, file) = saved_activity(&format!("garbage\n{TWO_ENTRIES}{{}}\n"));
        let execution = activity_app(Some(file)).execute(["activity".to_string()]);
        assert_eq!(execution.exit_code, EXIT_SUCCESS);
        assert_eq!(execution.stdout.lines().count(), 2);
        assert!(
            execution.stderr.contains("skipped 2 lines"),
            "{}",
            execution.stderr
        );
    }

    #[test]
    fn activity_without_a_file_says_nothing_is_saved() {
        let dir = tempfile::TempDir::new().unwrap();
        let app = activity_app(Some(dir.path().join(activity::FILE_NAME)));
        let execution = app.execute(["activity".to_string()]);
        assert_eq!(execution.exit_code, EXIT_SUCCESS);
        assert_eq!(execution.stdout, activity::NOTHING_YET);
        let json = app.execute(["--json".to_string(), "activity".to_string()]);
        let value: serde_json::Value = serde_json::from_str(&json.stdout).unwrap();
        assert_eq!(value["entries"], serde_json::json!([]));
    }

    #[test]
    fn activity_rejects_a_bad_count() {
        let (_dir, file) = saved_activity(TWO_ENTRIES);
        let app = activity_app(Some(file));
        let cases: [&[&str]; 5] = [
            &["activity", "0"],
            &["activity", "-3"],
            &["activity", "many"],
            &["activity", "1.5"],
            &["activity", "1", "2"],
        ];
        for args in cases {
            let execution = app.execute(args.iter().map(|arg| (*arg).to_string()));
            assert_eq!(execution.exit_code, EXIT_USAGE, "args: {args:?}");
            assert!(execution.stdout.is_empty(), "args: {args:?}");
            let mut json = vec!["--json"];
            json.extend_from_slice(args);
            let execution = app.execute(json.iter().map(|arg| (*arg).to_string()));
            assert_ne!(execution.exit_code, EXIT_SUCCESS, "args: {json:?}");
            assert!(execution.stdout.is_empty(), "args: {json:?}");
        }
    }

    #[test]
    fn activity_fails_when_it_cannot_read() {
        let dir = tempfile::TempDir::new().unwrap();
        let cases = [None, Some(dir.path().to_path_buf())];
        for file in cases {
            let execution = activity_app(file.clone()).execute(["activity".to_string()]);
            assert_ne!(execution.exit_code, EXIT_SUCCESS, "file: {file:?}");
            assert_ne!(execution.exit_code, EXIT_USAGE, "file: {file:?}");
            assert!(execution.stdout.is_empty(), "file: {file:?}");
        }
    }

    #[test]
    fn activity_help_names_its_json_output() {
        let (first, _) = run(&["help", "activity"]);
        let (final_token, _) = run(&["activity", "help"]);
        assert_eq!(first.exit_code, EXIT_SUCCESS);
        assert_eq!(first.stdout, final_token.stdout);
        assert!(
            first.stdout.contains("Supports --json."),
            "{}",
            first.stdout
        );
        assert!(
            first.stdout.contains(activity::FILE_NAME),
            "{}",
            first.stdout
        );
    }
}
