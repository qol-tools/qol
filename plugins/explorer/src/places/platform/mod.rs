#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod fallback;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub(crate) use fallback::{
    file_id, is_executable, is_hidden, is_hidden_item, is_link_loop, is_pseudo_fs, mount_points,
    mounts, special_kind, system_root, user_folders,
};
#[cfg(target_os = "linux")]
pub(crate) use linux::{
    file_id, is_executable, is_hidden, is_hidden_item, is_link_loop, is_pseudo_fs, mount_points,
    mounts, special_kind, system_root, user_folders,
};
#[cfg(target_os = "macos")]
pub(crate) use macos::{
    file_id, is_executable, is_hidden, is_hidden_item, is_link_loop, is_pseudo_fs, mount_points,
    mounts, special_kind, system_root, user_folders,
};
#[cfg(target_os = "windows")]
pub(crate) use windows::{
    file_id, is_executable, is_hidden, is_hidden_item, is_link_loop, is_pseudo_fs, mount_points,
    mounts, special_kind, system_root, user_folders,
};

#[cfg(all(
    test,
    not(any(target_os = "linux", target_os = "macos", target_os = "windows"))
))]
pub(crate) use fallback::hide;
#[cfg(all(test, target_os = "linux"))]
pub(crate) use linux::hide;
#[cfg(all(test, target_os = "macos"))]
pub(crate) use macos::hide;
#[cfg(all(test, target_os = "windows"))]
pub(crate) use windows::hide;
