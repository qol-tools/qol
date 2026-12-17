use std::ffi::OsString;
use std::path::{Path, PathBuf};

const SESSION_TYPE: &str = "XDG_SESSION_TYPE";
const COMPOSITOR: &str = "WAYLAND_DISPLAY";
const TOOLKIT: &str = "GDK_BACKEND";
const RUNTIME_DIR: &str = "XDG_RUNTIME_DIR";
const SESSION_WAYLAND_ON_X11: &str = "wayland-x11";
const SESSION_WAYLAND: &str = "wayland";
const TOOLKIT_X11: &str = "x11";
const OZONE_X11: &str = "--ozone-platform=x11";
const NO_COMPOSITOR: &str = "qol-no-compositor";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureRecipe {
    SessionValue,
    OzoneSwitch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureSession {
    pub set: Vec<(OsString, OsString)>,
    pub leading_args: Vec<OsString>,
    pub opener_env: Vec<(OsString, Option<OsString>)>,
}

pub fn capture_session(recipe: CaptureRecipe) -> CaptureSession {
    let runtime_dir = std::env::var_os(RUNTIME_DIR)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from);
    capture_session_from(recipe, runtime_dir.as_deref(), std::process::id(), |name| {
        std::env::var_os(name)
    })
}

pub fn capture_session_from(
    recipe: CaptureRecipe,
    runtime_dir: Option<&Path>,
    salt: u32,
    current: impl Fn(&str) -> Option<OsString>,
) -> CaptureSession {
    let session_value = match recipe {
        CaptureRecipe::SessionValue => SESSION_WAYLAND_ON_X11,
        CaptureRecipe::OzoneSwitch => SESSION_WAYLAND,
    };
    let set = vec![
        (OsString::from(SESSION_TYPE), OsString::from(session_value)),
        (
            OsString::from(COMPOSITOR),
            OsString::from(missing_compositor(runtime_dir, salt)),
        ),
        (OsString::from(TOOLKIT), OsString::from(TOOLKIT_X11)),
    ];
    match recipe {
        CaptureRecipe::SessionValue => CaptureSession {
            set,
            leading_args: Vec::new(),
            opener_env: Vec::new(),
        },
        CaptureRecipe::OzoneSwitch => CaptureSession {
            set,
            leading_args: vec![OsString::from(OZONE_X11)],
            opener_env: [SESSION_TYPE, COMPOSITOR, TOOLKIT]
                .into_iter()
                .map(|name| (OsString::from(name), current(name)))
                .collect(),
        },
    }
}

fn missing_compositor(runtime_dir: Option<&Path>, salt: u32) -> String {
    (0u32..)
        .map(|attempt| format!("{NO_COMPOSITOR}-{salt}-{attempt}"))
        .find(|name| runtime_dir.is_none_or(|dir| dir.join(name).symlink_metadata().is_err()))
        .unwrap_or_else(|| format!("{NO_COMPOSITOR}-{salt}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value<'a>(session: &'a CaptureSession, name: &str) -> Option<&'a OsString> {
        session
            .set
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    }

    fn nothing(_: &str) -> Option<OsString> {
        None
    }

    #[test]
    fn each_recipe_sets_the_verified_session() {
        let cases = [
            (CaptureRecipe::SessionValue, "wayland-x11", 0),
            (CaptureRecipe::OzoneSwitch, "wayland", 1),
        ];
        for (recipe, session_type, leading) in cases {
            let session = capture_session_from(recipe, None, 7, nothing);

            assert_eq!(
                value(&session, "XDG_SESSION_TYPE"),
                Some(&OsString::from(session_type)),
                "recipe: {recipe:?}"
            );
            assert_eq!(
                value(&session, "GDK_BACKEND"),
                Some(&OsString::from("x11")),
                "recipe: {recipe:?}"
            );
            assert_eq!(session.leading_args.len(), leading, "recipe: {recipe:?}");
            assert_eq!(session.set.len(), 3, "recipe: {recipe:?}");
        }
    }

    #[test]
    fn only_the_ozone_recipe_switches_ozone_and_gives_openers_the_real_session() {
        let real = |name: &str| (name == "XDG_SESSION_TYPE").then(|| OsString::from("x11"));
        let plain = capture_session_from(CaptureRecipe::SessionValue, None, 1, real);
        let ozone = capture_session_from(CaptureRecipe::OzoneSwitch, None, 1, real);

        assert!(plain.leading_args.is_empty());
        assert!(plain.opener_env.is_empty());
        assert_eq!(
            ozone.leading_args,
            vec![OsString::from("--ozone-platform=x11")]
        );
        assert_eq!(
            ozone.opener_env,
            vec![
                (
                    OsString::from("XDG_SESSION_TYPE"),
                    Some(OsString::from("x11"))
                ),
                (OsString::from("WAYLAND_DISPLAY"), None),
                (OsString::from("GDK_BACKEND"), None),
            ]
        );
    }

    #[test]
    fn the_compositor_name_never_names_a_socket_that_exists() {
        let dir = tempfile::tempdir().unwrap();
        for taken in 0..3 {
            std::fs::write(dir.path().join(format!("qol-no-compositor-9-{taken}")), "").unwrap();
        }
        let session =
            capture_session_from(CaptureRecipe::SessionValue, Some(dir.path()), 9, nothing);
        let name = value(&session, "WAYLAND_DISPLAY").unwrap();

        assert_eq!(name, &OsString::from("qol-no-compositor-9-3"));
        assert!(dir.path().join(name).symlink_metadata().is_err());
    }

    #[test]
    fn without_a_runtime_folder_the_first_name_is_used() {
        let session = capture_session_from(CaptureRecipe::OzoneSwitch, None, 4, nothing);

        assert_eq!(
            value(&session, "WAYLAND_DISPLAY"),
            Some(&OsString::from("qol-no-compositor-4-0"))
        );
    }
}
