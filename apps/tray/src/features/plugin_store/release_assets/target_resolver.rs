use anyhow::Result;
use qol_platform::Os;

pub(in crate::features::plugin_store) use qol_plugin_index::AssetArch as SupportedArch;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::features::plugin_store) struct PlatformTarget {
    pub(in crate::features::plugin_store) os: SupportedOs,
    pub(in crate::features::plugin_store) arch: SupportedArch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::features::plugin_store) struct SupportedOs(Os);

impl PlatformTarget {
    pub(in crate::features::plugin_store) fn current() -> Result<Self> {
        super::super::platform::release_target()
    }
}

impl SupportedOs {
    pub(in crate::features::plugin_store) fn from_token(token: &str) -> Result<Self> {
        match Os::from_name(token) {
            Some(os) => Ok(Self(os)),
            None => anyhow::bail!("unsupported OS for release asset resolution: {}", token),
        }
    }
}

pub(in crate::features::plugin_store) fn resolve_asset_pattern(
    pattern: &str,
    target: PlatformTarget,
) -> String {
    qol_plugin_index::asset_name(pattern, target.os.0, target.arch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_asset_pattern_linux_x86_64() {
        let target = PlatformTarget {
            os: SupportedOs(Os::Linux),
            arch: SupportedArch::X86_64,
        };
        assert_eq!(
            resolve_asset_pattern("qol-alt-tab-{os}-{arch}", target),
            "qol-alt-tab-linux-x86_64"
        );
    }

    #[test]
    fn resolve_asset_pattern_windows_appends_exe() {
        let target = PlatformTarget {
            os: SupportedOs(Os::Windows),
            arch: SupportedArch::Aarch64,
        };
        assert_eq!(
            resolve_asset_pattern("qol-launcher-{os}-{arch}", target),
            "qol-launcher-windows-aarch64.exe"
        );
    }
}
