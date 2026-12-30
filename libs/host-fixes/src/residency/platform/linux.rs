use anyhow::Result;
use std::ffi::{CStr, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

const REQUESTER: &str = "PKEXEC_UID";
const PASSWD_BUFFER: usize = 4096;

pub(crate) fn device_id() -> Result<String> {
    let owner = crate::policy::stable_host_owner("residency")?;
    Ok(owner.as_str().to_string())
}

pub(crate) fn requester_config_root() -> Option<PathBuf> {
    if !crate::privilege::is_elevated() {
        return None;
    }
    let requester = std::env::var(REQUESTER).ok()?;
    config_root_of(&requester, home_of)
}

fn config_root_of(requester: &str, home: impl Fn(u32) -> Option<PathBuf>) -> Option<PathBuf> {
    let uid = requester.parse::<u32>().ok().filter(|uid| *uid != 0)?;
    Some(home(uid)?.join(".config").join(qol_config::NAMESPACE))
}

fn home_of(uid: u32) -> Option<PathBuf> {
    let mut buffer = vec![0 as libc::c_char; PASSWD_BUFFER];
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    let status = unsafe {
        libc::getpwuid_r(
            uid,
            &mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        )
    };
    if status != 0 || found.is_null() || entry.pw_dir.is_null() {
        return None;
    }
    let home = unsafe { CStr::from_ptr(entry.pw_dir) };
    Some(PathBuf::from(OsStr::from_bytes(home.to_bytes()))).filter(|home| home.is_absolute())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_root_helper_reads_the_profile_of_the_user_who_asked() {
        let home = |uid: u32| (uid == 1000).then(|| PathBuf::from("/home/someone"));
        let cases = [
            ("1000", Some("/home/someone/.config/qol-tray")),
            ("1001", None),
            ("0", None),
            ("", None),
            ("-1", None),
            ("1000; id", None),
        ];
        for (requester, expected) in cases {
            assert_eq!(
                config_root_of(requester, home),
                expected.map(PathBuf::from),
                "{requester:?}"
            );
        }
    }

    #[test]
    fn a_looked_up_home_is_absolute() {
        let home = home_of(0).expect("root has a passwd entry");
        assert!(home.is_absolute(), "{}", home.display());
    }
}
