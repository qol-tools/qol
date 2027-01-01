use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

use crate::ProcessEntry;

pub(crate) use super::unix::{
    bind_to_host_lifetime, cancellation_requested, cancellation_signal_count,
    guard_current_process_tree, hide_console_window, install_cancellation_handler, is_group_alive,
    is_pid_alive, isolate_owned_command, kill_group, kill_pid, on_stop_request,
    release_host_lifetime, reload_group, request_stop_if_identity, signal_term_group,
    signal_term_pid, spawn_detached, system_program_path, terminate_group, terminate_owned,
    terminate_pid, try_wait_pid, wait_for_stop_request, wait_pid, CurrentProcessTreeGuard,
};
use super::unix::{pid_t, spawn_released};
pub(crate) use super::unix_containment::{
    own_current_process_tree_with_guardian, process_tree_containment_support,
    run_process_tree_guardian_entry, PreparedSpawn, ProcessTreeGuard,
};

const PID_HEADROOM: usize = 64;

pub(crate) fn spawn_detached_as_app(command: &mut Command) -> io::Result<()> {
    spawn_detached(command, Stdio::null())
}

pub(crate) fn isolate_owned_session(command: &mut Command) -> io::Result<()> {
    unsafe {
        command.pre_exec(|| loop {
            if libc::setsid() != -1 {
                return Ok(());
            }
            let error = raw_preexec_error();
            if error.raw_os_error() != Some(libc::EINTR) {
                return Err(error);
            }
        });
    }
    Ok(())
}

pub(crate) fn spawn_owned(mut command: Command) -> io::Result<(Child, Option<ProcessTreeGuard>)> {
    isolate_owned_command(&mut command)?;
    Ok((command.spawn()?, None))
}

pub(crate) fn spawn_owned_session(
    mut command: Command,
) -> io::Result<(Child, Option<ProcessTreeGuard>)> {
    isolate_owned_session(&mut command)?;
    Ok((spawn_released(&mut command)?, None))
}

fn raw_preexec_error() -> io::Error {
    let code = unsafe { *libc::__error() };
    io::Error::from_raw_os_error(code)
}

pub(crate) fn is_pid_zombie(_pid: u32) -> bool {
    false
}

pub(crate) fn process_identity(pid: u32) -> io::Result<String> {
    let info = bsd_info(pid)?;
    Ok(format!(
        "macos:{}:{}",
        info.pbi_start_tvsec, info.pbi_start_tvusec
    ))
}

pub(crate) fn process_start_time(pid: u32) -> Option<u64> {
    let info = bsd_info(pid).ok()?;
    Some(start_microseconds(
        info.pbi_start_tvsec,
        info.pbi_start_tvusec,
    ))
}

fn start_microseconds(seconds: u64, microseconds: u64) -> u64 {
    seconds
        .saturating_mul(1_000_000)
        .saturating_add(microseconds)
}

fn bsd_info(pid: u32) -> io::Result<libc::proc_bsdinfo> {
    let pid = pid_t(pid)?;
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>();
    let read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            std::ptr::from_mut(&mut info).cast(),
            i32::try_from(size).map_err(|_| io::Error::other("process info is too large"))?,
        )
    };
    if read != i32::try_from(size).unwrap_or(i32::MAX) {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

pub(crate) fn process_identity_matches(actual: &str, expected: &str) -> bool {
    actual == expected
}

pub(crate) fn processes() -> io::Result<Vec<ProcessEntry>> {
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    let capacity = usize::try_from(count).map_err(|_| io::Error::last_os_error())?;
    let mut pids: Vec<libc::pid_t> = vec![0; capacity + PID_HEADROOM];
    let bytes = i32::try_from(pids.len() * std::mem::size_of::<libc::pid_t>()).unwrap_or(i32::MAX);
    let filled = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    pids.truncate(usize::try_from(filled).map_err(|_| io::Error::last_os_error())?);
    Ok(pids
        .into_iter()
        .filter_map(|pid| u32::try_from(pid).ok())
        .filter_map(|pid| {
            let info = bsd_info(pid).ok()?;
            let name: Vec<u8> = info
                .pbi_comm
                .iter()
                .take_while(|unit| **unit != 0)
                .map(|unit| *unit as u8)
                .collect();
            Some(ProcessEntry {
                pid,
                parent: info.pbi_ppid,
                exe: String::from_utf8_lossy(&name).into_owned(),
            })
        })
        .collect())
}

pub(crate) fn process_image_path(pid: u32) -> io::Result<PathBuf> {
    let pid = pid_t(pid)?;
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let capacity = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
    let length = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), capacity) };
    if length <= 0 {
        return Err(io::Error::last_os_error());
    }
    buffer.truncate(length as usize);
    Ok(PathBuf::from(OsString::from_vec(buffer)))
}

pub(crate) fn process_arguments(pid: u32) -> io::Result<Vec<String>> {
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid_t(pid)?];
    let mut size: libc::size_t = 0;
    let sized = unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            name.len() as libc::c_uint,
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if sized != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0u8; size];
    let read = unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            name.len() as libc::c_uint,
            buffer.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if read != 0 {
        return Err(io::Error::last_os_error());
    }
    buffer.truncate(size);
    procargs_arguments(&buffer)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "unreadable process arguments"))
}

fn procargs_arguments(buffer: &[u8]) -> Option<Vec<String>> {
    const COUNT_BYTES: usize = std::mem::size_of::<libc::c_int>();
    let count = libc::c_int::from_ne_bytes(buffer.get(..COUNT_BYTES)?.try_into().ok()?);
    let count = usize::try_from(count).ok()?;
    let rest = buffer.get(COUNT_BYTES..)?;
    let executable_end = rest.iter().position(|byte| *byte == 0)?;
    let mut parts = rest[executable_end..]
        .split(|byte| *byte == 0)
        .skip_while(|part| part.is_empty());
    let arguments = parts
        .by_ref()
        .take(count)
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .collect::<Vec<_>>();
    (arguments.len() == count).then_some(arguments)
}

#[cfg(test)]
mod tests {
    use super::*;
    use qol_platform::Os;

    #[test]
    fn procargs_skip_the_executable_path_and_its_padding() {
        let mut buffer = 2i32.to_ne_bytes().to_vec();
        buffer.extend_from_slice(b"/Applications/QoL Tray.app/Contents/MacOS/qol-tray\0\0\0\0");
        buffer.extend_from_slice(b"qol-tray\0--headless\0HOME=/Users/u\0");
        assert_eq!(
            procargs_arguments(&buffer),
            Some(vec!["qol-tray".to_string(), "--headless".to_string()])
        );
        assert_eq!(procargs_arguments(&buffer[..2]), None);
        buffer[..4].copy_from_slice(&9i32.to_ne_bytes());
        assert_eq!(procargs_arguments(&buffer), None);
    }

    #[test]
    fn process_arguments_reads_a_running_command_line() {
        let mut child = Command::new("sleep").arg("5").spawn().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let arguments = loop {
            let arguments = process_arguments(child.id()).unwrap_or_default();
            if arguments.len() == 2 || std::time::Instant::now() >= deadline {
                break arguments;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(arguments, ["sleep", "5"]);
    }

    #[test]
    fn verified_containment_fails_closed() {
        let result = own_current_process_tree_with_guardian(Command::new("unused"));
        let error = match result {
            Ok(_) => panic!("macOS unexpectedly accepted verified process-tree containment"),
            Err(error) => error,
        };

        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    }

    #[test]
    fn process_identity_uses_the_process_start_generation() {
        let identity = process_identity(std::process::id()).unwrap();
        let fields = identity.split(':').collect::<Vec<_>>();

        assert_eq!(fields.len(), 3);
        assert_eq!(fields[0], Os::Macos.name());
        assert!(fields[1].parse::<u64>().is_ok());
        assert!(fields[2].parse::<u64>().is_ok());
    }

    #[test]
    fn start_time_is_the_identity_generation_in_microseconds() {
        let pid = std::process::id();
        let identity = process_identity(pid).unwrap();
        let fields = identity.split(':').collect::<Vec<_>>();
        let seconds = fields[1].parse::<u64>().unwrap();
        let microseconds = fields[2].parse::<u64>().unwrap();

        assert_eq!(
            process_start_time(pid),
            Some(start_microseconds(seconds, microseconds))
        );
        assert_eq!(start_microseconds(2, 500_000), 2_500_000);
        assert_eq!(start_microseconds(u64::MAX, 1), u64::MAX);
        assert_eq!(process_start_time(0), None);
    }
}
