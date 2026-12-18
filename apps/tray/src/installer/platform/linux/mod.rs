use anyhow::{Context, Result};
use qol_apps::tray_install::InstallProfile;
use qol_host_fixes::heal::{
    self, Blocker, Detection, Evidence, Heal, Outcome, Placement, Policy, Repaired, Runner,
    Subject, Tier, Trigger,
};
use std::path::{Path, PathBuf};

use self::desktop_entry::format_desktop_exec_command;
use super::InstallerOps;
use crate::paths::xdg_data_home;
use crate::platform::linux::{APP_DESKTOP_ENTRY, SETTINGS_SURFACE_DESKTOP_ENTRY};

pub(in crate::installer) mod desktop_entry;

const ICONS: [(u32, &[u8]); 9] = [
    (16, include_bytes!("../../../../assets/icons/16.png")),
    (22, include_bytes!("../../../../assets/icons/22.png")),
    (24, include_bytes!("../../../../assets/icons/24.png")),
    (32, include_bytes!("../../../../assets/icons/32.png")),
    (48, include_bytes!("../../../../assets/icons/48.png")),
    (64, include_bytes!("../../../../assets/icons/64.png")),
    (128, include_bytes!("../../../../assets/icons/128.png")),
    (256, include_bytes!("../../../../assets/icons/256.png")),
    (512, include_bytes!("../../../../assets/icons/512.png")),
];

pub(super) struct Platform;

impl InstallerOps for Platform {
    fn binary_filename(&self) -> String {
        qol_apps::tray_install::binary_filename().to_string()
    }

    fn install_dir(&self, profile: InstallProfile) -> Result<PathBuf> {
        crate::paths::tray_install_dir(profile)
    }

    fn start_now(&self, binary_path: &Path) -> Result<()> {
        if qol_platform::linux_display_backend() == qol_platform::LinuxDisplayBackend::Unknown {
            log::info!("Skipping auto-start because no GUI session was detected.");
            return Ok(());
        }
        if super::unix_common::is_running("qol-tray") {
            return Ok(());
        }
        super::unix_common::start_now(binary_path)
    }

    fn stop_running(&self, _binary_path: &Path) -> Result<()> {
        super::unix_common::stop_running_by_name("qol-tray")
    }

    fn set_executable_permissions(&self, path: &Path) -> Result<()> {
        super::unix_common::set_executable_permissions(path)
    }

    fn should_bootstrap_current_install(&self, _binary_path: &Path) -> Result<bool> {
        Ok(false)
    }

    fn register_application(&self, binary_path: &Path) -> Result<()> {
        install_icons(&xdg_data_home()?)?;
        install_desktop_entry(binary_path)?;
        refresh_caches();
        Ok(())
    }

    fn ensure_desktop_registration(&self) -> Result<()> {
        let Ok(current_exe) = std::env::current_exe() else {
            return Ok(());
        };
        let owns_production_install = crate::installer::has_install_marker(&current_exe)
            && crate::paths::tray_installed_binary(InstallProfile::Production)
                .is_ok_and(|binary| same_install(&current_exe, &binary));
        ensure_linux_desktop_entries(
            &current_exe,
            owns_production_install,
            owns_production_install,
        )
    }

    fn warn_system_install_conflict(&self) {
        let system_binary = Path::new("/usr/bin/qol-tray");
        if !system_binary.exists() {
            return;
        }
        log::warn!(
            "A system-wide installation exists at {}.\n\
             Run 'sudo apt remove qol-tray' to avoid conflicts.\n\
             The user-local install at ~/.local/bin/ takes precedence if it appears earlier in PATH.",
            system_binary.display()
        );
    }

    fn remove_legacy_install(&self) {}

    fn refresh_after_update(&self, _binary_path: &Path, _installer: Option<&Path>) -> Result<()> {
        Ok(())
    }

    fn uninstall(&self, binary_path: &Path, profile: InstallProfile) -> Result<()> {
        match profile {
            InstallProfile::Production => anyhow::bail!(
                "qol-tray-install uninstall is for Windows; on Linux remove the qol-tray package, or delete {} and its desktop entries",
                binary_path.display()
            ),
            InstallProfile::Development => remove_development_install(binary_path),
        }
    }
}

fn remove_development_install(binary_path: &Path) -> Result<()> {
    let directory = binary_path
        .parent()
        .context("development install directory has no parent")?;
    match std::fs::remove_dir_all(directory) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("Failed to remove {}", directory.display()))
        }
    }
    if let Some(root) = directory.parent() {
        let _ = std::fs::remove_dir(root);
    }
    Ok(())
}

fn icon_apps_dir(data_dir: &Path, size: u32) -> PathBuf {
    data_dir
        .join("icons")
        .join("hicolor")
        .join(format!("{size}x{size}"))
        .join("apps")
}

fn install_icons(data_dir: &Path) -> Result<bool> {
    let mut changed = false;
    for (size, data) in ICONS {
        let icon_dir = icon_apps_dir(data_dir, size);
        std::fs::create_dir_all(&icon_dir)?;
        changed |= write_if_changed(&icon_dir.join("qol-tray.png"), data)?;
    }
    Ok(changed)
}

struct IconHeal {
    data_dir: PathBuf,
}

impl Heal for IconHeal {
    fn id(&self) -> &'static str {
        "desktop.app_icons"
    }

    fn context(&self) -> heal::Context {
        heal::Context::Desktop
    }

    fn triggers(&self) -> &'static [Trigger] {
        &[Trigger::Startup]
    }

    fn tier(&self) -> Tier {
        Tier::Automatic
    }

    fn residency(&self) -> Placement {
        Placement::Anywhere
    }

    fn detect(&self, _why: &Trigger) -> Detection {
        let stale: Vec<Subject> = ICONS
            .iter()
            .filter(|(size, data)| {
                let path = icon_apps_dir(&self.data_dir, *size).join("qol-tray.png");
                !std::fs::read(path).is_ok_and(|existing| existing == *data)
            })
            .map(|(size, _)| Subject::new(*size, format!("{size}x{size}")))
            .collect();
        if stale.is_empty() {
            Detection::Healthy
        } else {
            Detection::Broken(Evidence::new(stale, Vec::new()))
        }
    }

    fn repair(&self, evidence: &Evidence) -> Result<Repaired> {
        install_icons(&self.data_dir)?;
        Ok(Repaired {
            subjects: evidence.repairable.len(),
        })
    }

    fn blocker(&self, _evidence: &Evidence) -> Blocker {
        Blocker::new(
            self.id(),
            "QoL Tray has no icon in the app menu",
            format!(
                "qol could not write its icons under {}. Make that folder writable, then restart QoL Tray.",
                self.data_dir.join("icons").display()
            ),
        )
    }
}

fn install_desktop_entry(binary_path: &Path) -> Result<()> {
    write_desktop_entries(&xdg_data_home()?, binary_path, true)?;
    Ok(())
}

fn same_install(a: &Path, b: &Path) -> bool {
    crate::installer::boot_environment::paths_equal_canonicalized(a, b)
}

fn ensure_linux_desktop_entries(
    binary_path: &Path,
    installed: bool,
    include_app_entry: bool,
) -> Result<()> {
    let icons_changed = installed && heal_icons();
    if write_desktop_entries(&xdg_data_home()?, binary_path, include_app_entry)? || icons_changed {
        refresh_caches();
    }
    Ok(())
}

fn heal_icons() -> bool {
    let data_dir = match xdg_data_home() {
        Ok(data_dir) => data_dir,
        Err(error) => {
            log::warn!("app icon self-heal failed: {error:#}");
            return false;
        }
    };
    Runner::new(Policy::once())
        .run(&IconHeal { data_dir }, &Trigger::Startup)
        .iter()
        .any(|record| record.outcome == Outcome::Healed)
}

fn write_desktop_entries(
    data_dir: &Path,
    binary_path: &Path,
    include_app_entry: bool,
) -> Result<bool> {
    let apps_dir = data_dir.join("applications");
    let icon_dir = data_dir.join("icons/hicolor/scalable/apps");
    std::fs::create_dir_all(&apps_dir)?;
    std::fs::create_dir_all(&icon_dir)?;
    let icon = qol_theme::Mark::Settings
        .app_svg()
        .context("missing Settings icon")?;
    let icon_name = format!("{}.svg", qol_conventions::SETTINGS_SURFACE_APP_ID);
    let icon_changed = write_if_changed(&icon_dir.join(icon_name), icon.as_bytes())?;
    let app_changed = if include_app_entry {
        write_if_changed(
            &apps_dir.join(APP_DESKTOP_ENTRY),
            render_app_desktop_entry(binary_path).as_bytes(),
        )?
    } else {
        false
    };
    let settings_changed = write_if_changed(
        &apps_dir.join(SETTINGS_SURFACE_DESKTOP_ENTRY),
        render_settings_surface_desktop_entry(binary_path).as_bytes(),
    )?;
    Ok(app_changed || settings_changed || icon_changed)
}

fn write_if_changed(path: &Path, content: &[u8]) -> Result<bool> {
    if std::fs::read(path).is_ok_and(|existing| existing == content) {
        return Ok(false);
    }
    std::fs::write(path, content).with_context(|| format!("Failed to write {}", path.display()))?;
    Ok(true)
}

fn render_app_desktop_entry(binary_path: &Path) -> String {
    let exec = format_desktop_exec_command(binary_path, &[]);
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=QoL Tray\n\
         Comment=Quality of Life Tray daemon\n\
         Exec={}\n\
         Icon={}\n\
         Terminal=false\n\
         Categories=Utility;\n\
         StartupNotify=false\n",
        exec,
        qol_conventions::TRAY_ICON_NAME
    )
}

fn render_settings_surface_desktop_entry(binary_path: &Path) -> String {
    let exec = format_desktop_exec_command(binary_path, &[]);
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={}\n\
         Comment=Quality of Life settings surfaces\n\
         Exec={}\n\
         Icon={}\n\
         Terminal=false\n\
         NoDisplay=true\n\
         StartupNotify=false\n\
         StartupWMClass={}\n",
        qol_conventions::SETTINGS_SURFACE_DISPLAY_NAME,
        exec,
        qol_conventions::SETTINGS_SURFACE_APP_ID,
        qol_conventions::SETTINGS_SURFACE_APP_ID
    )
}

fn refresh_caches() {
    let data_dir = xdg_data_home().ok();
    if let Some(dir) = &data_dir {
        let _ = std::process::Command::new("update-desktop-database")
            .arg(dir.join("applications"))
            .output();
        let _ = std::process::Command::new("gtk-update-icon-cache")
            .args(["--force", "--ignore-theme-index"])
            .arg(dir.join("icons").join("hicolor"))
            .output();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_heal_meets_the_contract() {
        heal::conformance(&IconHeal {
            data_dir: PathBuf::new(),
        });
    }

    #[test]
    fn the_icon_heal_rewrites_only_missing_or_stale_icons() {
        let temp = tempfile::tempdir().expect("temp dir");
        let icons = IconHeal {
            data_dir: temp.path().to_path_buf(),
        };
        let Detection::Broken(evidence) = icons.detect(&Trigger::Startup) else {
            panic!("an empty data dir has no icons");
        };
        assert_eq!(evidence.repairable.len(), ICONS.len());

        assert!(install_icons(temp.path()).expect("install icons"));
        assert_eq!(icons.detect(&Trigger::Startup), Detection::Healthy);

        let (size, _) = ICONS[0];
        std::fs::write(
            icon_apps_dir(temp.path(), size).join("qol-tray.png"),
            b"stale",
        )
        .expect("corrupt icon");
        let Detection::Broken(evidence) = icons.detect(&Trigger::Startup) else {
            panic!("a stale icon is drift");
        };
        assert_eq!(evidence.repairable, vec![Subject::new(size, "16x16")]);
        icons.repair(&evidence).expect("repair icons");
        assert_eq!(icons.detect(&Trigger::Startup), Detection::Healthy);
    }

    #[test]
    fn desktop_entry_launches_the_tray_without_a_url_scheme() {
        let entry = render_app_desktop_entry(Path::new("/home/u/.local/bin/qol-tray"));
        assert!(!entry.contains("MimeType="));
        assert!(entry
            .lines()
            .any(|line| line == "Exec=\"/home/u/.local/bin/qol-tray\""));
        assert!(entry.contains("Type=Application"));
    }

    #[test]
    fn settings_desktop_entry_matches_the_settings_surface_window_class() {
        let entry = render_settings_surface_desktop_entry(Path::new("/home/u/.local/bin/qol-tray"));
        assert_eq!(
            entry,
            format!(
                "[Desktop Entry]\n\
                 Type=Application\n\
                 Name={}\n\
                 Comment=Quality of Life settings surfaces\n\
                 Exec=\"/home/u/.local/bin/qol-tray\"\n\
                 Icon={}\n\
                 Terminal=false\n\
                 NoDisplay=true\n\
                 StartupNotify=false\n\
                 StartupWMClass={}\n",
                qol_conventions::SETTINGS_SURFACE_DISPLAY_NAME,
                qol_conventions::SETTINGS_SURFACE_APP_ID,
                qol_conventions::SETTINGS_SURFACE_APP_ID
            )
        );
        assert!(entry.lines().any(|line| line == "Type=Application"));
        assert!(entry.lines().any(|line| line == "Terminal=false"));
    }

    #[test]
    fn desktop_entry_self_heal_writes_the_pinned_installer_render_and_skips_unchanged_files() {
        let temp = tempfile::tempdir().expect("temp dir");
        let apps_dir = temp.path().join("applications");
        std::fs::create_dir_all(&apps_dir).expect("apps dir");
        let binary = Path::new("/home/u/.local/bin/qol-tray");

        assert!(write_desktop_entries(temp.path(), binary, true).expect("first heal write"));

        let app_entry = std::fs::read_to_string(apps_dir.join("qol-tray.desktop")).unwrap();
        let settings_entry =
            std::fs::read_to_string(apps_dir.join("qol-settings-surface.desktop")).unwrap();
        assert_eq!(app_entry, render_app_desktop_entry(binary));
        assert_eq!(
            settings_entry,
            render_settings_surface_desktop_entry(binary)
        );

        assert!(!write_desktop_entries(temp.path(), binary, true).expect("idempotent heal write"));
    }

    #[test]
    fn self_heal_without_app_entry_writes_only_the_settings_surface_entry() {
        let temp = tempfile::tempdir().expect("temp dir");
        let apps_dir = temp.path().join("applications");
        std::fs::create_dir_all(&apps_dir).expect("apps dir");
        let binary = Path::new("/home/u/target/qol-dev/runtime/abc/qol-tray");

        assert!(write_desktop_entries(temp.path(), binary, false).expect("dev heal write"));

        assert!(!apps_dir.join("qol-tray.desktop").exists());
        let icon = temp
            .path()
            .join("icons/hicolor/scalable/apps/qol-settings-surface.svg");
        assert_eq!(
            std::fs::read_to_string(&icon).unwrap(),
            qol_theme::Mark::Settings.app_svg().unwrap()
        );
        std::fs::remove_file(&icon).unwrap();
        assert!(write_desktop_entries(temp.path(), binary, false).unwrap());
        assert!(icon.is_file());
        let settings_entry =
            std::fs::read_to_string(apps_dir.join("qol-settings-surface.desktop")).unwrap();
        assert!(settings_entry
            .lines()
            .any(|line| line == "StartupWMClass=qol-settings-surface"));
        assert!(settings_entry
            .lines()
            .any(|line| line == format!("Icon={}", qol_conventions::SETTINGS_SURFACE_APP_ID)));
    }

    #[test]
    fn icon_self_heal_replaces_stale_art_and_skips_current_art() {
        let temp = tempfile::tempdir().expect("temp dir");
        let stale_dir = temp.path().join("icons/hicolor/64x64/apps");
        std::fs::create_dir_all(&stale_dir).expect("icon dir");
        std::fs::write(stale_dir.join("qol-tray.png"), b"old art").expect("stale icon");

        assert!(install_icons(temp.path()).expect("first heal write"));

        for (size, data) in ICONS {
            let path = temp
                .path()
                .join(format!("icons/hicolor/{size}x{size}/apps/qol-tray.png"));
            assert_eq!(std::fs::read(&path).unwrap(), data, "{size}px icon");
        }
        assert!(!install_icons(temp.path()).expect("idempotent heal write"));
    }
}
