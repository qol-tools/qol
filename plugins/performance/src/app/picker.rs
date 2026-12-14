use std::io::Read;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::Duration;

use qol_process::OwnedProcessTree;
use qol_sync::Mutex;

use crate::capture_path::{PathError, Pick, PickTrace, Picker, PickerWindow, Source, SourceTypes};

const CANCEL_GRACE: Duration = Duration::from_secs(2);

pub(super) struct ChildPicker;

impl Picker for ChildPicker {
    fn open(
        &self,
        types: SourceTypes,
        preselect: Option<&str>,
        trace: PickTrace,
    ) -> Result<Box<dyn PickerWindow>, PathError> {
        let binary = std::env::current_exe().map_err(|error| {
            PathError::Fault(format!(
                "the share picker cannot start: the plugin binary is not found: {error}"
            ))
        })?;
        let mut command = Command::new(binary);
        command
            .args(pick_args(types, preselect, trace))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let (mut child, tree) = qol_process::spawn_owned(command)
            .map_err(|error| PathError::Fault(format!("the picker did not start: {error}")))?;
        trace.mark("picker_spawned");
        let stdout = child.stdout.take();
        Ok(Box::new(PickerChild {
            child: Mutex::new(Some((child, tree))),
            stdout: Mutex::new(stdout),
        }))
    }
}

struct PickerChild {
    child: Mutex<Option<(Child, OwnedProcessTree)>>,
    stdout: Mutex<Option<ChildStdout>>,
}

impl PickerWindow for PickerChild {
    fn wait(&self) -> Result<Pick, PathError> {
        let printed = self.printed()?;
        let Some((mut child, _tree)) = self.child.lock().take() else {
            return Ok(Pick::Cancelled);
        };
        let status = child
            .wait()
            .map_err(|error| PathError::Fault(format!("the picker was lost: {error}")))?;
        if !status.success() {
            return Err(PathError::Fault(format!("the picker exited with {status}")));
        }
        pick_from(&printed)
    }

    fn cancel(&self) {
        let Some((mut child, tree)) = self.child.lock().take() else {
            return;
        };
        if let Err(error) = tree.terminate_and_wait(&mut child, CANCEL_GRACE) {
            log::warn!("the picker did not close cleanly: {error}");
        }
    }
}

impl PickerChild {
    fn printed(&self) -> Result<String, PathError> {
        let mut printed = String::new();
        if let Some(stdout) = self.stdout.lock().as_mut() {
            stdout.read_to_string(&mut printed).map_err(|error| {
                PathError::Fault(format!("the picker answer is unreadable: {error}"))
            })?;
        }
        Ok(printed)
    }
}

fn pick_args(types: SourceTypes, preselect: Option<&str>, trace: PickTrace) -> Vec<String> {
    let mut args = vec!["pick".to_owned(), "--types".to_owned(), types.flag()];
    if let Some(connector) = preselect {
        args.extend(["--preselect".to_owned(), connector.to_owned()]);
    }
    args.extend(["--trace".to_owned(), trace.argument()]);
    args
}

fn pick_from(printed: &str) -> Result<Pick, PathError> {
    match printed.trim() {
        "" => Ok(Pick::Cancelled),
        line => Source::parse(line).map(Pick::Chosen).ok_or_else(|| {
            PathError::Fault(format!("the picker answered with `{line}`, not a source"))
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::{pick_args, pick_from};
    use crate::capture_path::{PathError, Pick, PickTrace, Source, SourceTypes};

    #[test]
    fn the_picker_answer_is_one_typed_source_or_nothing() {
        let cases = [
            (
                "monitor:DP-2\n",
                Pick::Chosen(Source::Monitor("DP-2".into())),
            ),
            (
                "monitor:HDMI-0",
                Pick::Chosen(Source::Monitor("HDMI-0".into())),
            ),
            (
                "  monitor:eDP-1 \r\n",
                Pick::Chosen(Source::Monitor("eDP-1".into())),
            ),
            (
                "window:77594631\n",
                Pick::Chosen(Source::Window(77_594_631)),
            ),
            ("", Pick::Cancelled),
            ("\n", Pick::Cancelled),
            (" \t\n", Pick::Cancelled),
        ];
        for (printed, pick) in cases {
            assert_eq!(pick_from(printed), Ok(pick), "printed: {printed:?}");
        }
    }

    #[test]
    fn an_answer_that_names_no_source_is_a_fault() {
        for printed in ["DP-2\n", "window:\n", "window:x", "monitor:", "screen:1"] {
            assert!(
                matches!(pick_from(printed), Err(PathError::Fault(_))),
                "printed: {printed:?}"
            );
        }
    }

    #[test]
    fn the_picker_is_asked_for_the_source_types_and_to_preselect_only_a_known_monitor() {
        let trace = PickTrace {
            request: 5,
            started_ms: 1_700_000_000_123,
        };
        let cases: [(SourceTypes, Option<&str>, &[&str]); 4] = [
            (
                SourceTypes::Monitors,
                None,
                &["pick", "--types", "1", "--trace", "5:1700000000123"],
            ),
            (
                SourceTypes::Windows,
                None,
                &["pick", "--types", "2", "--trace", "5:1700000000123"],
            ),
            (
                SourceTypes::Both,
                Some("DP-2"),
                &[
                    "pick",
                    "--types",
                    "3",
                    "--preselect",
                    "DP-2",
                    "--trace",
                    "5:1700000000123",
                ],
            ),
            (
                SourceTypes::Monitors,
                Some("HDMI-0"),
                &[
                    "pick",
                    "--types",
                    "1",
                    "--preselect",
                    "HDMI-0",
                    "--trace",
                    "5:1700000000123",
                ],
            ),
        ];
        for (types, preselect, args) in cases {
            assert_eq!(
                pick_args(types, preselect, trace),
                args,
                "types: {types:?} preselect: {preselect:?}"
            );
        }
    }
}
