use std::io;
use std::path::{Path, PathBuf};

pub(crate) fn pid_running(image: &Path) -> io::Result<Option<u32>> {
    let processes = qol_process::processes()?;
    Ok(matching_pid(
        processes
            .into_iter()
            .map(|process| (process.pid, process.exe)),
        image,
        |pid| qol_process::process_image_path(pid).ok(),
    ))
}

fn matching_pid(
    processes: impl IntoIterator<Item = (u32, String)>,
    image: &Path,
    image_of: impl Fn(u32) -> Option<PathBuf>,
) -> Option<u32> {
    let name = image.file_name()?.to_str()?;
    processes
        .into_iter()
        .filter(|(_, comm)| !comm.is_empty() && name.starts_with(comm.as_str()))
        .find(|(pid, _)| image_of(*pid).is_some_and(|path| path == image))
        .map(|(pid, _)| pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    type Listed = &'static [(u32, &'static str)];

    const DAEMON: &str = "/Library/Application Support/org.pqrs/Karabiner-DriverKit-VirtualHIDDevice/Applications/Karabiner-VirtualHIDDevice-Daemon.app/Contents/MacOS/Karabiner-VirtualHIDDevice-Daemon";

    #[test]
    fn a_process_matches_only_when_it_runs_that_exact_program() {
        let image = |pid: u32| match pid {
            7 => Some(PathBuf::from(DAEMON)),
            8 => Some(PathBuf::from("/tmp/Karabiner-VirtualHIDDevice-Daemon")),
            _ => None,
        };
        let cases: [(Listed, Option<u32>); 5] = [
            (&[(7, "Karabiner-Virtu")], Some(7)),
            (&[(8, "Karabiner-Virtu"), (7, "Karabiner-Virtu")], Some(7)),
            (&[(8, "Karabiner-Virtu")], None),
            (&[(7, "launchd")], None),
            (&[(9, "Karabiner-Virtu")], None),
        ];
        for (processes, expected) in cases {
            let listed = processes.iter().map(|(pid, comm)| (*pid, comm.to_string()));
            assert_eq!(
                matching_pid(listed, Path::new(DAEMON), image),
                expected,
                "{processes:?}"
            );
        }
    }
}
