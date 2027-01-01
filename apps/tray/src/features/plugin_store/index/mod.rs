mod catalog;
mod document;
mod fetch;
mod host;
#[cfg(test)]
mod install_tests;
mod registry;
mod stage;

use crate::features::plugin_store::release_assets::PlatformTarget;
pub(crate) use catalog::list_plugins;
pub(crate) use document::IndexedRelease;
pub(crate) use fetch::{blob_client, load_every_platform};
pub(crate) use host::{host_release_of, latest_host_release, IndexedHostAsset, IndexedHostRelease};
pub(crate) use registry::download_asset;
pub(crate) use stage::{load_config_contract, stage_release};

pub(crate) fn substitute_version(
    document: &qol_plugin_index::IndexDocument,
    plugin_id: &str,
    pinned: &str,
) -> anyhow::Result<Option<String>> {
    Ok(catalog::substitute_version(
        document.clone(),
        plugin_id,
        pinned,
        qol_platform::os::current_name(),
        PlatformTarget::current()?,
    ))
}

const CORE_INDEX_URL: &str = "https://qol-tools.github.io/qol/plugins/index.signed.json";
const CORE_INDEX_PUBLIC_KEY_FILE: &str = include_str!("plugin-index.pub");
const CORE_INDEX_REGISTRY_URL: &str = "https://ghcr.io";
const CORE_INDEX_REPOSITORY: &str = "qol-tools/plugins";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IndexLocation {
    pub(crate) url: String,
    pub(crate) public_key: String,
    pub(crate) registry: Option<qol_plugin_index::RegistryLocation>,
}

pub(crate) fn core_index() -> IndexLocation {
    IndexLocation {
        url: CORE_INDEX_URL.to_string(),
        public_key: qol_plugin_index::public_key_line(CORE_INDEX_PUBLIC_KEY_FILE).to_string(),
        registry: Some(qol_plugin_index::RegistryLocation {
            url: CORE_INDEX_REGISTRY_URL.to_string(),
            repository: CORE_INDEX_REPOSITORY.to_string(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::plugin_store::source::PluginSource;

    #[test]
    fn core_index_key_is_the_committed_minisign_public_key() {
        let key = core_index().public_key;
        assert!(
            minisign_verify::PublicKey::from_base64(&key).is_ok(),
            "{key}"
        );
        assert!(CORE_INDEX_PUBLIC_KEY_FILE.starts_with("untrusted comment:"));
    }

    #[tokio::test]
    async fn an_indexed_source_never_reads_github_releases() {
        let indexed =
            PluginSource::new("core", "qol-tools/qol", "main").with_signed_index(core_index());
        let github_only = PluginSource::new("user", "someone/plugins", "main");
        let cases: Vec<(&PluginSource, anyhow::Result<&str>, Result<&str, &str>)> = vec![
            (&indexed, Ok("index"), Ok("index")),
            (
                &indexed,
                Err(anyhow::anyhow!("index.json answered 404")),
                Err("answered 404"),
            ),
            (
                &indexed,
                Err(anyhow::anyhow!("the plugin index signature does not match")),
                Err("signature"),
            ),
            (&github_only, Ok("index"), Ok("github")),
        ];
        for (source, from_index, expected) in cases {
            let label = format!("{} {:?}", source.name, from_index);
            let result = source
                .read_catalog(|_| async move { from_index }, || async { Ok("github") })
                .await;
            match (result, expected) {
                (Ok(got), Ok(want)) => assert_eq!(got, want, "{label}"),
                (Err(error), Err(want)) => assert!(format!("{error:#}").contains(want), "{label}"),
                (got, want) => panic!("{label}: got {got:?}, want {want:?}"),
            }
        }
    }
}
