use std::process::ExitCode;

use anyhow::{anyhow, bail, Context, Result};
use qol_conventions::image_viewer::{OpenRequest, VIEW_ACTION};
use qol_gpui::image::decode::{is_viewable, VIEWABLE_EXTENSIONS};
use qol_headless::{Command, CommandResult, DoctorCheck, DoctorCheckResult, HeadlessApp};
use qol_plugin_api::host_exec::{self, ACTION_INVOKE_TIMEOUT};

use crate::album::images_beside;
use crate::PLUGIN_ID;

pub fn exit_code(args: impl IntoIterator<Item = String>) -> ExitCode {
    app().run(args)
}

fn app() -> HeadlessApp {
    app_with(invoke_through_tray, tray_token_readable)
}

fn app_with<Invoke>(invoke: Invoke, tray_token_readable: fn() -> bool) -> HeadlessApp
where
    Invoke: Fn(&OpenRequest) -> Result<()> + Send + Sync + 'static,
{
    HeadlessApp::new(PLUGIN_ID, PLUGIN_ID)
        .about("Show pictures in one resident Image Viewer window.")
        .command(
            Command::new(VIEW_ACTION)
                .about("Show a picture, with the rest of its folder one key press away.")
                .usage(format!("{PLUGIN_ID} {VIEW_ACTION} <path>"))
                .detail(format!(
                    "The path must be a picture of a type the viewer opens ({}); a relative path is read from the current folder.",
                    VIEWABLE_EXTENSIONS.join(", ")
                ))
                .detail("The window steps through every such picture in the same folder, sorted by file name.")
                .detail("The request goes through qol-tray, which starts the viewer's resident process on the first picture, so qol-tray must be running.")
                .detail("A path that starts with - is read as a flag, so write ./-name for such a file.")
                .output("No stdout on success.")
                .exit_behavior(
                    "Exits 64 without a path, with a second path or on an unknown flag; non-zero if the file is not a picture the viewer opens or qol-tray cannot open it.",
                )
                .run_result(move |context| run_open(context.args(), &invoke)),
        )
        .doctor_checks(doctor_checks(tray_token_readable))
}

fn run_open(
    args: &[String],
    invoke: &impl Fn(&OpenRequest) -> Result<()>,
) -> Result<CommandResult> {
    let input = match args {
        [] => {
            return Ok(CommandResult::usage(format!(
                "{PLUGIN_ID}: {VIEW_ACTION} needs the path of a picture"
            )))
        }
        [flag, ..] if flag.starts_with('-') => {
            return Ok(CommandResult::usage(format!(
                "{PLUGIN_ID}: unknown flag {flag:?}"
            )))
        }
        [input] => input,
        [_, extra, ..] => {
            return Ok(CommandResult::usage(format!(
                "{PLUGIN_ID}: unexpected argument {extra:?}"
            )))
        }
    };
    let path = std::path::absolute(input).context("no current folder")?;
    if !is_viewable(&path) {
        bail!(
            "{} is not a picture type the viewer opens ({})",
            path.display(),
            VIEWABLE_EXTENSIONS.join(", ")
        );
    }
    if !path.is_file() {
        bail!("there is no picture at {}", path.display());
    }
    let images = images_beside(&path)
        .with_context(|| format!("the folder of {} could not be read", path.display()))?;
    invoke(&OpenRequest::new(path, images, None))?;
    Ok(CommandResult::success(""))
}

fn invoke_through_tray(request: &OpenRequest) -> Result<()> {
    let input = serde_json::to_value(request).context("the open request could not be encoded")?;
    host_exec::invoke_plugin_action(PLUGIN_ID, VIEW_ACTION, &input, ACTION_INVOKE_TIMEOUT)
        .map(|_| ())
        .map_err(|error| anyhow!("the picture could not be opened: {error}"))
}

fn tray_token_readable() -> bool {
    host_exec::read_auth_token().is_ok()
}

fn doctor_checks(tray_token_readable: fn() -> bool) -> Vec<DoctorCheck> {
    vec![
        DoctorCheck::new(
            "platform_supported",
            "Verify the current platform is declared by the plugin.",
            platform_supported_check,
        ),
        DoctorCheck::new(
            "tray_route",
            "Verify qol-tray's access token is readable, which the view command needs to reach it.",
            move || Ok(tray_route_result(tray_token_readable())),
        ),
    ]
}

fn platform_supported_check() -> Result<DoctorCheckResult> {
    Ok(platform_supported_result(crate::platform::current_support()))
}

fn platform_supported_result(support: crate::platform::PlatformSupport) -> DoctorCheckResult {
    if support.supported {
        return DoctorCheckResult::ok(
            "platform_supported",
            format!("{} is supported.", support.name),
        );
    }
    DoctorCheckResult::fail(
        "platform_supported",
        format!("{} is not declared by this plugin.", support.name),
    )
    .with_fix("Run the plugin on Linux, macOS or Windows.")
}

fn tray_route_result(token_readable: bool) -> DoctorCheckResult {
    if token_readable {
        return DoctorCheckResult::ok(
            "tray_route",
            "qol-tray's access token is readable, so the view command can reach it.",
        );
    }
    DoctorCheckResult::warn(
        "tray_route",
        "qol-tray's access token cannot be read, so the view command cannot reach qol-tray.",
    )
    .with_fix("Start qol-tray, then run the check again.")
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use qol_headless::{DoctorReport, DoctorStatus, EXIT_SUCCESS, EXIT_USAGE};

    use super::*;

    fn app_that_records() -> (HeadlessApp, mpsc::Receiver<OpenRequest>) {
        let (sender, receiver) = mpsc::channel();
        let app = app_with(
            move |request| {
                sender
                    .send(request.clone())
                    .map_err(|error| anyhow!("{error}"))
            },
            || true,
        );
        (app, receiver)
    }

    fn folder_with(names: &[&str]) -> tempfile::TempDir {
        let folder = tempfile::tempdir().expect("temp folder");
        for name in names {
            std::fs::write(folder.path().join(name), b"x").expect("write file");
        }
        folder
    }

    fn open_args(path: &std::path::Path) -> Vec<String> {
        vec!["view".to_string(), path.display().to_string()]
    }

    #[test]
    fn open_sends_the_picture_with_its_folder_sorted_by_name() {
        let folder = folder_with(&["b10.png", "b2.png", "a.jpg", "notes.txt"]);
        let (app, receiver) = app_that_records();
        let picked = folder.path().join("b2.png");

        let execution = app.execute(open_args(&picked));

        assert_eq!(execution.exit_code, EXIT_SUCCESS, "{}", execution.stderr);
        let request = receiver.try_recv().expect("one request");
        assert_eq!(request.path, picked);
        assert_eq!(
            request.images,
            vec![
                folder.path().join("a.jpg"),
                folder.path().join("b2.png"),
                folder.path().join("b10.png"),
            ]
        );
        assert_eq!(request.monitor, None);
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn open_without_a_usable_path_never_reaches_qol_tray() {
        let folder = folder_with(&["notes.txt"]);
        let (app, receiver) = app_that_records();
        let cases: Vec<(&str, Vec<String>)> = vec![
            ("no path", vec!["view".to_string()]),
            ("a flag", vec!["view".to_string(), "--all".to_string()]),
            (
                "two paths",
                vec!["view".to_string(), "a.png".to_string(), "b.png".to_string()],
            ),
            ("not a picture", open_args(&folder.path().join("notes.txt"))),
            ("missing file", open_args(&folder.path().join("gone.png"))),
        ];

        for (name, args) in cases {
            let execution = app.execute(args);
            assert_ne!(execution.exit_code, EXIT_SUCCESS, "{name}");
        }
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn usage_mistakes_exit_with_the_usage_code() {
        let (app, _receiver) = app_that_records();
        for args in [
            vec!["view"],
            vec!["view", "--all"],
            vec!["view", "a.png", "b.png"],
        ] {
            let execution = app.execute(args.iter().map(|arg| (*arg).to_string()));
            assert_eq!(execution.exit_code, EXIT_USAGE, "args: {args:?}");
        }
    }

    #[test]
    fn a_failed_request_is_reported_to_the_caller() {
        let folder = folder_with(&["a.png"]);
        let app = app_with(|_| Err(anyhow!("tray down")), || true);

        let execution = app.execute(open_args(&folder.path().join("a.png")));

        assert_ne!(execution.exit_code, EXIT_SUCCESS);
        assert!(
            execution.stderr.contains("tray down"),
            "{}",
            execution.stderr
        );
    }

    #[test]
    fn help_first_and_final_are_equivalent() {
        let (app, _receiver) = app_that_records();
        let first = app.execute(["help".to_string(), "view".to_string()]);
        let final_token = app.execute(["view".to_string(), "help".to_string()]);

        assert_eq!(first.exit_code, EXIT_SUCCESS);
        assert_eq!(first.stdout, final_token.stdout);
        assert!(first.stdout.contains("Does not support --json."));
        assert!(first.stdout.contains("<path>"));
        assert!(first.stdout.contains("sorted by file name"));
    }

    #[test]
    fn doctor_help_first_and_final_are_equivalent() {
        let (app, _receiver) = app_that_records();
        let first = app.execute(["help".to_string(), "doctor".to_string()]);
        let final_token = app.execute(["doctor".to_string(), "help".to_string()]);

        assert_eq!(first.exit_code, EXIT_SUCCESS);
        assert_eq!(first.stdout, final_token.stdout);
        assert!(first.stdout.contains("Run read-only health checks."));
        assert!(first.stdout.contains("platform_supported"));
        assert!(first.stdout.contains("tray_route"));
    }

    #[test]
    fn doctor_json_is_stable_in_both_global_flag_positions() {
        let (app, _receiver) = app_that_records();
        let before = app.execute(["--json".to_string(), "doctor".to_string()]);
        let after = app.execute(["doctor".to_string(), "--json".to_string()]);

        assert_eq!(before.exit_code, EXIT_SUCCESS);
        assert_eq!(before.stdout, after.stdout);
        let report: DoctorReport =
            serde_json::from_str(&before.stdout).expect("doctor output must be valid JSON");
        assert_eq!(report.plugin_id, PLUGIN_ID);
        assert_eq!(report.checks.len(), 2);
        assert!(report
            .checks
            .iter()
            .all(|check| !check.id.is_empty() && !check.message.is_empty()));
        assert_eq!(
            report
                .checks
                .iter()
                .find(|check| check.id == "tray_route")
                .expect("tray check must exist")
                .status,
            DoctorStatus::Ok
        );
    }

    #[test]
    fn the_tray_route_check_follows_the_token() {
        let readable = tray_route_result(true);
        assert_eq!(readable.status, DoctorStatus::Ok);
        assert_eq!(readable.fix, None);

        let missing = tray_route_result(false);
        assert_eq!(missing.status, DoctorStatus::Warn);
        assert_eq!(
            missing.fix.as_deref(),
            Some("Start qol-tray, then run the check again.")
        );
    }

    #[test]
    fn platform_support_results_match_the_manifest_contract() {
        let cases = [
            (qol_platform::Os::Linux.name(), true, DoctorStatus::Ok, None),
            (qol_platform::Os::Macos.name(), true, DoctorStatus::Ok, None),
            (
                qol_platform::Os::Windows.name(),
                true,
                DoctorStatus::Ok,
                None,
            ),
            (
                "other",
                false,
                DoctorStatus::Fail,
                Some("Run the plugin on Linux, macOS or Windows."),
            ),
        ];

        for (name, supported, status, fix) in cases {
            let result =
                platform_supported_result(crate::platform::PlatformSupport { name, supported });

            assert_eq!(result.status, status, "platform: {name}");
            assert_eq!(
                result.message,
                if supported {
                    format!("{name} is supported.")
                } else {
                    format!("{name} is not declared by this plugin.")
                },
                "platform: {name}"
            );
            assert_eq!(result.fix.as_deref(), fix, "platform: {name}");
        }
    }

    #[test]
    fn doctor_and_help_never_send_a_request() {
        let cases = [
            vec!["doctor"],
            vec!["--json", "doctor"],
            vec!["doctor", "--json"],
            vec!["help"],
            vec!["help", "doctor"],
            vec!["doctor", "help"],
            vec!["help", "view"],
            vec!["view", "help"],
        ];

        for args in cases {
            let (app, receiver) = app_that_records();
            let execution = app.execute(args.iter().map(|arg| (*arg).to_string()));

            assert_eq!(execution.exit_code, EXIT_SUCCESS, "args: {args:?}");
            assert!(receiver.try_recv().is_err(), "args: {args:?}");
        }
    }

    #[test]
    fn unsupported_json_is_rejected_before_open_runs() {
        let folder = folder_with(&["a.png"]);
        let (app, receiver) = app_that_records();
        let execution = app.execute([
            "view".to_string(),
            folder.path().join("a.png").display().to_string(),
            "--json".to_string(),
        ]);

        assert_eq!(execution.exit_code, EXIT_USAGE);
        assert!(execution.stderr.contains("does not support --json"));
        assert!(receiver.try_recv().is_err());
    }
}
