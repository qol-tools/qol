use super::model::{Compositor, Output, Probe, SessionFile, SYNC_DISPLAY};
use qol_windowing::{DisplayEnumerator, Platform};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const COMPOSITORS: &[&str] = &[
    "cinnamon",
    "muffin",
    "gnome-shell",
    "mutter",
    "kwin_x11",
    "marco",
    "metacity",
    "xfwm4",
    "budgie-wm",
    "compiz",
    "picom",
    "compton",
];
const SYNC_TO_VBLANK: &str = "__GL_SYNC_TO_VBLANK";
const NVIDIA_GLX: &str = "libGLX_nvidia.so";
const DEBIAN_XSESSIONRC_HOOK: &str = "/etc/X11/Xsession.d/40x11-common_xsessionrc";
const NVIDIA_DRIVER: &str = "/proc/driver/nvidia/version";

fn x11_session() -> bool {
    qol_platform::linux_display_backend() == qol_platform::LinuxDisplayBackend::X11
}

pub(super) fn nvidia_x11_session() -> bool {
    x11_session() && Path::new(NVIDIA_DRIVER).exists()
}

pub(super) fn probe() -> Probe {
    if !x11_session() {
        return Probe::default();
    }
    let Some(compositor) = compositor(Path::new("/proc")) else {
        return Probe::default();
    };
    Probe {
        compositor: Some(compositor),
        outputs: outputs(),
        session_file: session_file(),
    }
}

fn compositor(proc_root: &Path) -> Option<Compositor> {
    let uid = std::fs::metadata(proc_root.join("self")).ok()?.uid();
    let mut found: Vec<Compositor> = std::fs::read_dir(proc_root)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
            let dir = entry.path();
            if std::fs::metadata(&dir).ok()?.uid() != uid {
                return None;
            }
            let comm = std::fs::read_to_string(dir.join("comm")).ok()?;
            let name = comm.trim();
            if !COMPOSITORS.contains(&name) {
                return None;
            }
            let environ = std::fs::read(dir.join("environ")).ok()?;
            let maps = std::fs::read_to_string(dir.join("maps")).ok()?;
            Some(compositor_from(name, pid, &environ, &maps))
        })
        .collect();
    found.sort_by_key(|compositor| (!compositor.nvidia_gl, compositor.pid));
    found.into_iter().next()
}

fn compositor_from(name: &str, pid: u32, environ: &[u8], maps: &str) -> Compositor {
    let var = |key: &str| {
        environ.split(|byte| *byte == 0).find_map(|entry| {
            let value = std::str::from_utf8(entry).ok()?.strip_prefix(key)?;
            value.strip_prefix('=').map(str::to_string)
        })
    };
    Compositor {
        name: name.to_string(),
        pid,
        nvidia_gl: maps.contains(NVIDIA_GLX),
        sync_to_vblank: var(SYNC_TO_VBLANK).as_deref() != Some("0"),
        sync_display: var(SYNC_DISPLAY).filter(|value| !value.is_empty()),
    }
}

fn outputs() -> Vec<Output> {
    Platform
        .snapshot()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|snapshot| {
            Some(Output {
                name: snapshot.handle.connector().to_string(),
                refresh_hz: snapshot.mode?.refresh_hz,
                primary: snapshot.primary,
            })
        })
        .collect()
}

fn session_file() -> Option<SessionFile> {
    let home = crate::paths::user_home_dir().ok()?;
    let name = if Path::new(DEBIAN_XSESSIONRC_HOOK).exists() {
        ".xsessionrc"
    } else {
        ".xprofile"
    };
    let path: PathBuf = home.join(name);
    let sync_display = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| exported_value(&text, SYNC_DISPLAY));
    Some(SessionFile { path, sync_display })
}

fn exported_value(text: &str, key: &str) -> Option<String> {
    text.lines().rev().find_map(|line| {
        let line = line.trim();
        let line = line.strip_prefix("export ").map_or(line, str::trim_start);
        let value = line.strip_prefix(key)?.strip_prefix('=')?;
        let value = value.trim().trim_matches(|c| c == '"' || c == '\'');
        (!value.is_empty()).then(|| value.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_compositor_environment_decides_its_sync_display() {
        let maps =
            "7f00 r-xp 00000000 08:02 1 /usr/lib/x86_64-linux-gnu/libGLX_nvidia.so.580.178.04\n";
        let cases = [
            (
                "unset",
                &b"DISPLAY=:0\0HOME=/h\0"[..],
                maps,
                true,
                true,
                None,
            ),
            (
                "set",
                &b"__GL_SYNC_DISPLAY_DEVICE=DP-2\0"[..],
                maps,
                true,
                true,
                Some("DP-2"),
            ),
            (
                "empty is unset",
                &b"__GL_SYNC_DISPLAY_DEVICE=\0"[..],
                maps,
                true,
                true,
                None,
            ),
            (
                "vblank off",
                &b"__GL_SYNC_TO_VBLANK=0\0"[..],
                maps,
                true,
                false,
                None,
            ),
            (
                "a longer name is another variable",
                &b"__GL_SYNC_DISPLAY_DEVICE_X=DP-2\0"[..],
                maps,
                true,
                true,
                None,
            ),
            (
                "mesa",
                &b""[..],
                "7f00 /usr/lib/libGLX_mesa.so.0\n",
                false,
                true,
                None,
            ),
        ];
        for (name, environ, maps, nvidia_gl, sync_to_vblank, sync_display) in cases {
            let compositor = compositor_from("cinnamon", 7, environ, maps);
            assert_eq!(compositor.nvidia_gl, nvidia_gl, "{name}");
            assert_eq!(compositor.sync_to_vblank, sync_to_vblank, "{name}");
            assert_eq!(compositor.sync_display.as_deref(), sync_display, "{name}");
        }
    }

    #[test]
    fn the_session_file_value_is_its_last_live_export() {
        let key = SYNC_DISPLAY;
        let cases = [
            ("absent", "export PATH=/bin\n", None),
            (
                "exported",
                "export __GL_SYNC_DISPLAY_DEVICE=DP-2\n",
                Some("DP-2"),
            ),
            ("plain", "__GL_SYNC_DISPLAY_DEVICE=DP-0\n", Some("DP-0")),
            (
                "quoted",
                "export __GL_SYNC_DISPLAY_DEVICE=\"DP-2\"\n",
                Some("DP-2"),
            ),
            (
                "commented out",
                "# export __GL_SYNC_DISPLAY_DEVICE=DP-2\n",
                None,
            ),
            (
                "last one wins",
                "export __GL_SYNC_DISPLAY_DEVICE=HDMI-0\nexport __GL_SYNC_DISPLAY_DEVICE=DP-2\n",
                Some("DP-2"),
            ),
        ];
        for (name, text, expected) in cases {
            assert_eq!(exported_value(text, key).as_deref(), expected, "{name}");
        }
    }
}
