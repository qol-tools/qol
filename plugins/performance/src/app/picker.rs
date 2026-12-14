use std::io::Read;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::Duration;

use qol_process::OwnedProcessTree;
use qol_sync::Mutex;

use crate::capture_path::{PathError, Pick, PickTrace, Picker, PickerWindow};

const CANCEL_GRACE: Duration = Duration::from_secs(2);

pub(super) struct ChildPicker;

impl Picker for ChildPicker {
    fn open(
        &self,
        preselect: Option<&str>,
        trace: PickTrace,
    ) -> Result<Box<dyn PickerWindow>, PathError> {
        let binary = std::env::current_exe().map_err(|error| {
            PathError::Fault(format!(
                "the monitor picker cannot start: the plugin binary is not found: {error}"
            ))
        })?;
        let mut command = Command::new(binary);
        command
            .args(pick_args(preselect, trace))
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
        Ok(pick_from(&printed))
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

fn pick_args(preselect: Option<&str>, trace: PickTrace) -> Vec<String> {
    let mut args = vec!["pick".to_owned()];
    if let Some(connector) = preselect {
        args.extend(["--preselect".to_owned(), connector.to_owned()]);
    }
    args.extend(["--trace".to_owned(), trace.argument()]);
    args
}

fn pick_from(printed: &str) -> Pick {
    match printed.trim() {
        "" => Pick::Cancelled,
        connector => Pick::Chosen(connector.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::{pick_args, pick_from};
    use crate::capture_path::{Pick, PickTrace};

    #[test]
    fn the_picker_answer_is_one_connector_or_nothing() {
        let cases = [
            ("DP-2\n", Pick::Chosen("DP-2".into())),
            ("HDMI-0", Pick::Chosen("HDMI-0".into())),
            ("  eDP-1 \r\n", Pick::Chosen("eDP-1".into())),
            ("", Pick::Cancelled),
            ("\n", Pick::Cancelled),
            (" \t\n", Pick::Cancelled),
        ];
        for (printed, pick) in cases {
            assert_eq!(pick_from(printed), pick, "printed: {printed:?}");
        }
    }

    #[test]
    fn the_picker_is_asked_to_preselect_only_a_known_monitor() {
        let trace = PickTrace {
            request: 5,
            started_ms: 1_700_000_000_123,
        };
        let cases: [(Option<&str>, &[&str]); 2] = [
            (None, &["pick", "--trace", "5:1700000000123"]),
            (
                Some("DP-2"),
                &["pick", "--preselect", "DP-2", "--trace", "5:1700000000123"],
            ),
        ];
        for (preselect, args) in cases {
            assert_eq!(
                pick_args(preselect, trace),
                args,
                "preselect: {preselect:?}"
            );
        }
    }
}
