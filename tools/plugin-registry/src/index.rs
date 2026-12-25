use crate::asset_resolver::{declared_platforms, own_machine_assets, FONT_LICENSE_SOURCE};
use crate::git;
use crate::host::HostConfig;
use crate::oci::{
    is_lower_hex, is_sha256_digest, sha256_digest, Descriptor, Manifest, ASSET_MEDIA_TYPE,
    CONFIG_MEDIA_TYPE, DIR_ANNOTATION, HOST_CONFIG_MEDIA_TYPE, REVISION_ANNOTATION,
    TREE_MEDIA_TYPE,
};
use crate::parallel::parallel_map;
use crate::provenance::{verify_assets, Provenance, Provenances, Source, MAIN_REF};
use crate::registry::Registry;
use crate::release::{declared_id, declared_version};
use crate::release::{newest_per_plugin, ReleaseTag};
use crate::version_resolver::{version_tags, walk, Releases, Upload, VersionTags};
use anyhow::{Context, Result};
use flate2::read::GzDecoder;
use qol_platform::Os;
use qol_plugin_index::{
    Blob, IndexDocument, IndexedHost, IndexedHostVersion, IndexedPlugin, IndexedVersion,
    RegistryLocation, HOST_KEEP, SCHEMA,
};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

const FETCH_WORKERS: usize = 8;

pub struct Built {
    pub document: IndexDocument,
    pub reused: usize,
    pub fetched: usize,
    pub warnings: Vec<String>,
}

struct Gathered<T> {
    versions: Vec<(ReleaseTag, T)>,
    reused: usize,
    fetched: usize,
}

type Outcome<T> = std::result::Result<T, String>;
type HostOutcome = Outcome<IndexedHostVersion>;

pub fn build(
    registry: &Registry,
    previous: Option<&IndexDocument>,
    keep: usize,
    now: u64,
    provenance: Option<&Provenances<'_>>,
) -> Result<Built> {
    let tags = registry.tags()?;
    let (plugin_tags, host_tags) = split_tags(&tags);
    let reusable = previous.filter(|previous| previous.registry == *registry.location());
    let published = Published {
        registry,
        provenance: provenance.map(|p| p.plugin),
    };
    let walked = parallel_map(&plugin_tags, FETCH_WORKERS, |versions| {
        Ok(walk(versions, keep, reusable, &published))
    })?;
    let hosts = gather(
        host_tags,
        |release| {
            let entry = reusable?
                .host
                .get(release.host_system()?)?
                .versions
                .get(&release.version)?;
            Some(Ok(entry.clone()))
        },
        |release| {
            Ok(
                fetch_host_version(registry, release, provenance.map(|p| p.host))
                    .map_err(|error| left_out(release, &error)),
            )
        },
    )?;
    let mut plugin_versions = Vec::new();
    let mut partial_versions = Vec::new();
    let mut warnings = Vec::new();
    let mut reused = hosts.reused;
    let mut fetched = hosts.fetched;
    for plugin in walked {
        plugin_versions.extend(plugin.complete);
        partial_versions.extend(plugin.partial);
        warnings.extend(plugin.warnings);
        reused += plugin.reused;
        fetched += plugin.fetched;
    }
    let (host, host_warnings) = assemble_host(hosts.versions);
    warnings.extend(host_warnings);
    let document = IndexDocument {
        host,
        partial: assemble_partial(partial_versions),
        ..assemble(
            plugin_versions.into_iter(),
            registry.location().clone(),
            next_serial(previous, now),
        )
    };
    Ok(Built {
        document,
        reused,
        fetched,
        warnings,
    })
}

pub fn changes(previous: Option<&IndexDocument>, index: &IndexDocument) -> Vec<String> {
    let listed = |document: &IndexDocument| -> BTreeSet<(String, String)> {
        let plugins = document.plugins.iter().flat_map(|(plugin_id, plugin)| {
            plugin
                .versions
                .keys()
                .map(|version| (plugin_id.clone(), version.clone()))
        });
        let partial = document.partial.iter().flat_map(|(plugin_id, systems)| {
            systems.iter().flat_map(move |(os, plugin)| {
                plugin
                    .versions
                    .keys()
                    .map(move |version| (format!("{plugin_id} for {os}"), version.clone()))
            })
        });
        let hosts = document.host.iter().flat_map(|(os, host)| {
            host.versions
                .keys()
                .map(move |version| (format!("host {os}"), version.clone()))
        });
        plugins.chain(partial).chain(hosts).collect()
    };
    let before = previous.map(listed).unwrap_or_default();
    let after = listed(index);
    let added = after
        .difference(&before)
        .map(|(plugin_id, version)| format!("+ {plugin_id} {version}"));
    let removed = before
        .difference(&after)
        .map(|(plugin_id, version)| format!("- {plugin_id} {version}"));
    added.chain(removed).collect()
}

fn split_tags(tags: &[String]) -> (Vec<Vec<VersionTags>>, Vec<ReleaseTag>) {
    let (host_tags, plugin_tags): (Vec<&str>, Vec<&str>) = tags
        .iter()
        .map(String::as_str)
        .partition(|tag| ReleaseTag::parse(tag).is_some_and(|release| release.is_host()));
    let hosts = newest_per_plugin(host_tags, HOST_KEEP)
        .into_iter()
        .filter(|release| release.host_system().is_some())
        .collect();
    let plugins = version_tags(plugin_tags.into_iter().filter_map(ReleaseTag::parse));
    (plugins, hosts)
}

fn gather<T: Send>(
    retained: Vec<ReleaseTag>,
    listed: impl Fn(&ReleaseTag) -> Option<T>,
    fetch: impl Fn(&ReleaseTag) -> Result<T> + Sync,
) -> Result<Gathered<T>> {
    let (reused, missing): (Vec<_>, Vec<_>) = retained
        .into_iter()
        .map(|release| {
            let entry = listed(&release);
            (release, entry)
        })
        .partition(|(_, entry)| entry.is_some());
    let missing: Vec<ReleaseTag> = missing.into_iter().map(|(release, _)| release).collect();
    let fetched = parallel_map(&missing, FETCH_WORKERS, fetch)?;
    Ok(Gathered {
        reused: reused.len(),
        fetched: fetched.len(),
        versions: reused
            .into_iter()
            .filter_map(|(release, entry)| Some((release, entry?)))
            .chain(missing.into_iter().zip(fetched))
            .collect(),
    })
}

fn next_serial(previous: Option<&IndexDocument>, now: u64) -> u64 {
    now.max(previous.map_or(0, |previous| previous.serial + 1))
}

fn grouped<T>(
    versions: impl Iterator<Item = (ReleaseTag, T)>,
    key: impl Fn(&ReleaseTag) -> String,
) -> BTreeMap<String, (String, BTreeMap<String, T>)> {
    let mut groups: BTreeMap<String, (ReleaseTag, BTreeMap<String, T>)> = BTreeMap::new();
    for (release, entry) in versions {
        let (newest, group) = groups
            .entry(key(&release))
            .or_insert_with(|| (release.clone(), BTreeMap::new()));
        if release.number > newest.number {
            *newest = release.clone();
        }
        group.insert(release.version, entry);
    }
    groups
        .into_iter()
        .map(|(key, (newest, versions))| (key, (newest.version, versions)))
        .collect()
}

fn assemble(
    versions: impl Iterator<Item = (ReleaseTag, IndexedVersion)>,
    registry: RegistryLocation,
    serial: u64,
) -> IndexDocument {
    IndexDocument {
        schema: SCHEMA,
        serial,
        registry,
        plugins: grouped(versions, |release| release.plugin_id.clone())
            .into_iter()
            .map(|(plugin_id, (latest, versions))| (plugin_id, IndexedPlugin { latest, versions }))
            .collect(),
        host: BTreeMap::new(),
        partial: BTreeMap::new(),
    }
}

fn assemble_partial(
    versions: Vec<(Os, ReleaseTag, IndexedVersion)>,
) -> BTreeMap<String, BTreeMap<String, IndexedPlugin>> {
    let mut partial: BTreeMap<String, BTreeMap<String, IndexedPlugin>> = BTreeMap::new();
    for os in Os::ALL {
        let listed = versions
            .iter()
            .filter(|(system, _, _)| *system == os)
            .map(|(_, release, entry)| (release.clone(), entry.clone()));
        for (plugin_id, (latest, versions)) in grouped(listed, |release| release.plugin_id.clone())
        {
            partial
                .entry(plugin_id)
                .or_default()
                .insert(os.name().to_string(), IndexedPlugin { latest, versions });
        }
    }
    partial
}

pub(crate) fn left_out(release: &ReleaseTag, error: &anyhow::Error) -> String {
    format!("{} is left out of the index: {error:#}", release.tag)
}

fn split_outcomes<T>(
    outcomes: Vec<(ReleaseTag, Outcome<T>)>,
) -> (Vec<(ReleaseTag, T)>, Vec<String>) {
    let mut versions = Vec::new();
    let mut warnings = Vec::new();
    for (release, outcome) in outcomes {
        match outcome {
            Ok(entry) => versions.push((release, entry)),
            Err(warning) => warnings.push(warning),
        }
    }
    (versions, warnings)
}

fn assemble_host(
    outcomes: Vec<(ReleaseTag, HostOutcome)>,
) -> (BTreeMap<String, IndexedHost>, Vec<String>) {
    let (versions, warnings) = split_outcomes(outcomes);
    let host = grouped(versions.into_iter(), |release| {
        release.host_system().unwrap_or_default().to_string()
    })
    .into_iter()
    .map(|(os, (latest, versions))| (os, IndexedHost { latest, versions }))
    .collect();
    (host, warnings)
}

fn fetch_manifest(
    registry: &Registry,
    release: &ReleaseTag,
    config_media_type: &str,
) -> Result<(String, Manifest, Vec<u8>)> {
    let fetched = registry
        .manifest(&release.tag)?
        .with_context(|| format!("{} is tagged but its manifest is missing", release.tag))?;
    let manifest: Manifest = serde_json::from_slice(&fetched.bytes)
        .with_context(|| format!("{} has an unreadable manifest", release.tag))?;
    if manifest.config.media_type != config_media_type {
        anyhow::bail!(
            "{}: config media type is {:?}",
            release.tag,
            manifest.config.media_type
        );
    }
    let config = registry.blob(&manifest.config.digest, manifest.config.size)?;
    Ok((fetched.digest, manifest, config))
}

struct Published<'a> {
    registry: &'a Registry,
    provenance: Option<&'a dyn Provenance>,
}

impl Releases for Published<'_> {
    fn whole(&self, release: &ReleaseTag) -> Result<IndexedVersion> {
        fetch_version(self.registry, release, self.provenance).map(|(_, entry, _)| entry)
    }

    fn upload(&self, release: &ReleaseTag) -> Result<Upload> {
        let (manifest, entry, tree) = fetch_version(self.registry, release, self.provenance)?;
        let revision = source_revision(release, &manifest)?.to_string();
        Ok(Upload {
            entry,
            revision,
            tree,
        })
    }

    fn declared(&self, release: &ReleaseTag) -> Result<BTreeSet<Os>> {
        let (_, _, config) = fetch_manifest(self.registry, release, CONFIG_MEDIA_TYPE)?;
        Ok(declared_platforms(&String::from_utf8_lossy(&config)))
    }
}

fn fetch_version(
    registry: &Registry,
    release: &ReleaseTag,
    provenance: Option<&dyn Provenance>,
) -> Result<(Manifest, IndexedVersion, String)> {
    let (manifest_digest, manifest, config) = fetch_manifest(registry, release, CONFIG_MEDIA_TYPE)?;
    let plugin_toml = String::from_utf8(config)
        .with_context(|| format!("{}: plugin.toml is not UTF-8", release.tag))?;
    if declared_id(&plugin_toml).as_deref() != Some(release.plugin_id.as_str())
        || declared_version(&plugin_toml).as_deref() != Some(release.version.as_str())
    {
        anyhow::bail!("{}: plugin.toml names another release", release.tag);
    }
    let entry = version_entry(&manifest_digest, &manifest, plugin_toml)?;
    let mut tree = entry.tree.digest.clone();
    if let Some(provenance) = provenance {
        let revision = source_revision(release, &manifest)?;
        tree = verify_source(registry, release, revision, &entry)?;
        let source_license = git::file_at(revision, FONT_LICENSE_SOURCE).ok();
        verify_release(
            release,
            revision,
            &entry,
            source_license.as_deref(),
            |blob| registry.blob(&blob.digest, blob.size),
            provenance,
        )?;
    }
    Ok((manifest, entry, tree))
}

fn verify_release(
    release: &ReleaseTag,
    revision: &str,
    entry: &IndexedVersion,
    source_license: Option<&[u8]>,
    download: impl Fn(&Blob) -> Result<Vec<u8>>,
    provenance: &dyn Provenance,
) -> Result<()> {
    let own_machine = own_machine_assets(&entry.plugin_toml, &entry.assets, source_license);
    let tag_ref = format!("refs/tags/{}", release.git_tag());
    verify_assets(&entry.assets, download, provenance, |name| Source {
        reference: &tag_ref,
        digest: Some(revision),
        github_hosted: !own_machine.contains(name),
    })
}

fn host_source(release: &ReleaseTag) -> Source<'static> {
    Source {
        reference: MAIN_REF,
        digest: None,
        github_hosted: release.host_system() != Some(Os::Linux.name()),
    }
}

fn source_revision<'a>(release: &ReleaseTag, manifest: &'a Manifest) -> Result<&'a str> {
    manifest
        .annotations
        .get(REVISION_ANNOTATION)
        .map(String::as_str)
        .filter(|revision| is_lower_hex(revision, 40))
        .with_context(|| format!("{}: no source revision", release.tag))
}

fn verify_source(
    registry: &Registry,
    release: &ReleaseTag,
    revision: &str,
    entry: &IndexedVersion,
) -> Result<String> {
    if !git::is_ancestor_of_head(revision)? {
        anyhow::bail!("{}: revision {revision} is not on main", release.tag);
    }
    let source = git::plugin_at(revision, &release.plugin_id)?;
    let expected = git::tree_tar(&source.commit, &source.dir)?;
    let compressed = registry.blob(&entry.tree.digest, entry.tree.size)?;
    let tree_tar = gunzip_up_to(&compressed, expected.len())
        .with_context(|| format!("{}: the tree layer is not a gzip file", release.tag))?;
    let expected = without_mtimes(&expected);
    check_source(
        release,
        entry,
        &source,
        &expected,
        &without_mtimes(&tree_tar),
    )?;
    Ok(sha256_digest(&expected))
}

fn without_mtimes(tar: &[u8]) -> Vec<u8> {
    let mut out = tar.to_vec();
    let mut offset = 0;
    while offset + 512 <= out.len() {
        if out[offset..offset + 512].iter().all(|byte| *byte == 0) {
            break;
        }
        let size = octal_field(&out[offset + 124..offset + 136]);
        for byte in &mut out[offset + 136..offset + 156] {
            *byte = 0;
        }
        offset += 512 + size.div_ceil(512) * 512;
    }
    out
}

fn octal_field(field: &[u8]) -> usize {
    field
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .fold(0, |acc, byte| acc * 8 + usize::from(byte - b'0'))
}

fn gunzip_up_to(compressed: &[u8], len: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    GzDecoder::new(compressed)
        .take(len as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn check_source(
    release: &ReleaseTag,
    entry: &IndexedVersion,
    source: &git::PluginAtRevision,
    expected_tar: &[u8],
    tree_tar: &[u8],
) -> Result<()> {
    if source.dir != entry.dir {
        anyhow::bail!(
            "{}: the manifest names directory {} but the source revision has {}",
            release.tag,
            entry.dir,
            source.dir
        );
    }
    if source.plugin_toml != entry.plugin_toml {
        anyhow::bail!(
            "{}: plugin.toml differs from the source revision {}",
            release.tag,
            source.commit
        );
    }
    if tree_tar != expected_tar {
        anyhow::bail!(
            "{}: the tree layer differs from the source revision {}",
            release.tag,
            source.commit
        );
    }
    Ok(())
}

fn fetch_host_version(
    registry: &Registry,
    release: &ReleaseTag,
    provenance: Option<&dyn Provenance>,
) -> Result<IndexedHostVersion> {
    let (manifest_digest, manifest, config) =
        fetch_manifest(registry, release, HOST_CONFIG_MEDIA_TYPE)?;
    let entry = host_version_entry(release, &manifest_digest, &manifest, &config)?;
    if let Some(provenance) = provenance {
        verify_assets(
            &entry.assets,
            |blob| registry.blob(&blob.digest, blob.size),
            provenance,
            |_| host_source(release),
        )?;
    }
    Ok(entry)
}

fn version_entry(
    manifest_digest: &str,
    manifest: &Manifest,
    plugin_toml: String,
) -> Result<IndexedVersion> {
    let (trees, assets): (Vec<&Descriptor>, Vec<&Descriptor>) = manifest
        .layers
        .iter()
        .partition(|layer| layer.media_type == TREE_MEDIA_TYPE);
    let trees = trees
        .into_iter()
        .map(|layer| layer_blob(manifest_digest, layer))
        .collect::<Result<Vec<_>>>()?;
    let assets = titled_assets(manifest_digest, assets)?;
    let [tree] = <[Blob; 1]>::try_from(trees).map_err(|trees| {
        anyhow::anyhow!(
            "{manifest_digest}: expected one tree layer, found {}",
            trees.len()
        )
    })?;
    let dir = manifest
        .annotations
        .get(DIR_ANNOTATION)
        .filter(|dir| !dir.is_empty() && !dir.contains('/') && !dir.starts_with('.'))
        .with_context(|| format!("{manifest_digest}: invalid {DIR_ANNOTATION} annotation"))?;
    Ok(IndexedVersion {
        manifest_digest: manifest_digest.to_string(),
        dir: dir.clone(),
        plugin_toml,
        tree,
        assets,
    })
}

fn host_version_entry(
    release: &ReleaseTag,
    manifest_digest: &str,
    manifest: &Manifest,
    config: &[u8],
) -> Result<IndexedHostVersion> {
    let config: HostConfig = serde_json::from_slice(config)
        .with_context(|| format!("{}: the host config is unreadable", release.tag))?;
    let tag = config
        .tag()
        .with_context(|| format!("{}: the host config is invalid", release.tag))?;
    if tag != release.tag {
        anyhow::bail!("{}: the host config names {tag}", release.tag);
    }
    if let Some(layer) = manifest
        .layers
        .iter()
        .find(|layer| layer.media_type != ASSET_MEDIA_TYPE)
    {
        anyhow::bail!(
            "{manifest_digest}: unexpected layer media type {:?}",
            layer.media_type
        );
    }
    let assets = titled_assets(manifest_digest, &manifest.layers)?;
    if assets.is_empty() {
        anyhow::bail!("{manifest_digest}: a host build has no files");
    }
    Ok(IndexedHostVersion {
        manifest_digest: manifest_digest.to_string(),
        revision: config.revision,
        assets,
    })
}

fn layer_blob(manifest_digest: &str, layer: &Descriptor) -> Result<Blob> {
    if !is_sha256_digest(&layer.digest) {
        anyhow::bail!("{manifest_digest}: invalid layer digest {:?}", layer.digest);
    }
    Ok(Blob {
        digest: layer.digest.clone(),
        size: layer.size,
    })
}

fn titled_assets<'a>(
    manifest_digest: &str,
    layers: impl IntoIterator<Item = &'a Descriptor>,
) -> Result<BTreeMap<String, Blob>> {
    let mut assets = BTreeMap::new();
    for layer in layers {
        let blob = layer_blob(manifest_digest, layer)?;
        let title = layer
            .title()
            .filter(|title| !title.is_empty())
            .with_context(|| format!("{manifest_digest}: an asset layer has no title"))?;
        if assets.insert(title.to_string(), blob).is_some() {
            anyhow::bail!("{manifest_digest}: asset {title:?} appears twice");
        }
    }
    Ok(assets)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifact;
    use crate::registry::Access;
    use qol_sync::Mutex;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;

    fn sha(label: &str) -> String {
        sha256_digest(label.as_bytes())
    }

    fn layer(media_type: &str, digest: &str, title: Option<&str>) -> Descriptor {
        let descriptor = Descriptor {
            media_type: media_type.to_string(),
            digest: digest.to_string(),
            size: 10,
            annotations: BTreeMap::new(),
        };
        match title {
            Some(title) => descriptor.titled(title),
            None => descriptor,
        }
    }

    fn manifest(layers: Vec<Descriptor>, dir: &str) -> Manifest {
        Manifest {
            schema_version: 2,
            media_type: String::new(),
            artifact_type: String::new(),
            config: layer(CONFIG_MEDIA_TYPE, &sha("config"), None),
            layers,
            annotations: BTreeMap::from([(DIR_ANNOTATION.to_string(), dir.to_string())]),
        }
    }

    fn entry(label: &str) -> IndexedVersion {
        version_entry(
            &sha(label),
            &manifest(vec![layer(TREE_MEDIA_TYPE, &sha("t"), None)], "shot"),
            String::new(),
        )
        .unwrap()
    }

    #[test]
    fn splits_the_tree_from_titled_assets() {
        let entry = version_entry(
            &sha("m"),
            &manifest(
                vec![
                    layer(TREE_MEDIA_TYPE, &sha("t"), None),
                    layer(
                        ASSET_MEDIA_TYPE,
                        &sha("a"),
                        Some("qol-alt-tab-linux-x86_64"),
                    ),
                    layer(ASSET_MEDIA_TYPE, &sha("o"), Some("IBM-Plex-OFL.txt")),
                ],
                "alt-tab",
            ),
            "toml".to_string(),
        )
        .unwrap();
        assert_eq!(entry.manifest_digest, sha("m"));
        assert_eq!(entry.dir, "alt-tab");
        assert_eq!(entry.tree.digest, sha("t"));
        assert_eq!(
            entry.assets.keys().collect::<Vec<_>>(),
            ["IBM-Plex-OFL.txt", "qol-alt-tab-linux-x86_64"]
        );
    }

    #[test]
    fn refuses_malformed_manifests() {
        let tree = || layer(TREE_MEDIA_TYPE, &sha("t"), None);
        let cases: Vec<(&str, Manifest)> = vec![
            (
                "no tree",
                manifest(vec![layer(ASSET_MEDIA_TYPE, &sha("a"), Some("a"))], "shot"),
            ),
            (
                "two trees",
                manifest(
                    vec![tree(), layer(TREE_MEDIA_TYPE, &sha("t2"), None)],
                    "shot",
                ),
            ),
            (
                "short digest",
                manifest(vec![layer(TREE_MEDIA_TYPE, "sha256:t", None)], "shot"),
            ),
            (
                "untitled asset",
                manifest(
                    vec![tree(), layer(ASSET_MEDIA_TYPE, &sha("a"), None)],
                    "shot",
                ),
            ),
            (
                "repeated title",
                manifest(
                    vec![
                        tree(),
                        layer(ASSET_MEDIA_TYPE, &sha("a"), Some("bin")),
                        layer(ASSET_MEDIA_TYPE, &sha("b"), Some("bin")),
                    ],
                    "shot",
                ),
            ),
            ("empty dir", manifest(vec![tree()], "")),
            ("nested dir", manifest(vec![tree()], "plugins/shot")),
            ("parent dir", manifest(vec![tree()], "..")),
            ("hidden dir", manifest(vec![tree()], ".hidden")),
        ];
        for (case, manifest) in cases {
            assert!(
                version_entry(&sha("m"), &manifest, String::new()).is_err(),
                "{case}"
            );
        }
    }

    #[test]
    fn assembles_newest_by_number_as_latest() {
        let versions = [
            "qol-alt-tab-v0.9.0",
            "qol-alt-tab-v0.10.0",
            "qol-shot-v1.0.0",
        ]
        .into_iter()
        .map(|tag| (ReleaseTag::parse(tag).unwrap(), entry(tag)));
        let location = RegistryLocation {
            url: "https://ghcr.io".to_string(),
            repository: "qol-tools/plugins".to_string(),
        };
        let index = assemble(versions, location.clone(), 7);
        assert_eq!(index.schema, SCHEMA);
        assert_eq!(index.serial, 7);
        assert_eq!(index.registry, location);
        assert_eq!(index.plugins["qol-alt-tab"].latest, "0.10.0");
        assert_eq!(index.plugins["qol-alt-tab"].versions.len(), 2);
        assert_eq!(index.plugins["qol-shot"].latest, "1.0.0");
        assert!(assemble(std::iter::empty(), location, 1).plugins.is_empty());
    }

    #[test]
    fn serial_always_moves_forward() {
        let location = RegistryLocation {
            url: "u".to_string(),
            repository: "r".to_string(),
        };
        let previous = assemble(std::iter::empty(), location, 500);
        let cases: &[(Option<&IndexDocument>, u64, u64)] = &[
            (None, 100, 100),
            (Some(&previous), 100, 501),
            (Some(&previous), 900, 900),
        ];
        for (previous, now, expected) in cases {
            assert_eq!(next_serial(*previous, *now), *expected);
        }
    }

    #[test]
    fn changes_list_added_then_removed_versions() {
        let location = RegistryLocation {
            url: "u".to_string(),
            repository: "r".to_string(),
        };
        let build = |tags: &[&str]| {
            assemble(
                tags.iter()
                    .map(|tag| (ReleaseTag::parse(tag).unwrap(), entry(tag))),
                location.clone(),
                1,
            )
        };
        let previous = build(&["qol-shot-v0.9.0", "qol-shot-v1.0.0"]);
        let index = build(&["qol-shot-v1.0.0", "qol-launcher-v2.0.0"]);
        assert_eq!(
            changes(Some(&previous), &index),
            ["+ qol-launcher 2.0.0", "- qol-shot 0.9.0"]
        );
    }

    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

    fn host_entry(label: &str) -> IndexedHostVersion {
        IndexedHostVersion {
            manifest_digest: sha(label),
            revision: COMMIT.to_string(),
            assets: BTreeMap::new(),
        }
    }

    fn host_config(os: &str, version: &str, revision: &str) -> Vec<u8> {
        serde_json::to_vec(&HostConfig {
            os: os.to_string(),
            version: version.to_string(),
            revision: revision.to_string(),
        })
        .unwrap()
    }

    fn host_manifest(layers: Vec<Descriptor>) -> Manifest {
        Manifest {
            config: layer(HOST_CONFIG_MEDIA_TYPE, &sha("config"), None),
            annotations: BTreeMap::new(),
            ..manifest(layers, "")
        }
    }

    #[test]
    fn only_linux_qol_tray_files_may_come_from_the_own_machine() {
        for os in Os::ALL {
            let tag = qol_plugin_index::host_tag(os.name(), "1.2.3");
            let source = host_source(&ReleaseTag::parse(&tag).unwrap());
            assert_eq!(source.github_hosted, os != Os::Linux, "{tag}");
            assert_eq!(source.reference, MAIN_REF, "{tag}");
        }
    }

    struct BuiltOnOwnMachine(&'static str);

    impl Provenance for BuiltOnOwnMachine {
        fn verify(&self, bytes: &[u8], source: &Source<'_>) -> Result<()> {
            if source.reference.starts_with("refs/tags/") {
                assert_eq!(source.reference, "refs/tags/qol-shot-v1.0.0");
            }
            if source.github_hosted && bytes == self.0.as_bytes() {
                anyhow::bail!("built on a self-hosted runner");
            }
            Ok(())
        }
    }

    #[test]
    fn a_plugins_linux_file_may_come_from_the_own_machine_and_no_other_file() {
        let files = [
            ("qol-shot-linux-x86_64", true),
            ("qol-shot-macos-aarch64", false),
            ("qol-shot-macos-x86_64", false),
            ("qol-shot-windows-x86_64.exe", false),
            ("notes-linux", false),
        ];
        let plugin_toml = r#"
            [plugin]
            platforms = ["linux", "macos", "windows"]

            [[dependencies.binaries]]
            name = "qol-shot"
            pattern = "qol-shot-{os}-{arch}"
        "#;
        let plugin = IndexedVersion {
            plugin_toml: plugin_toml.to_string(),
            assets: files
                .iter()
                .map(|(name, _)| {
                    let blob = Blob {
                        digest: name.to_string(),
                        size: 1,
                    };
                    (name.to_string(), blob)
                })
                .collect(),
            ..entry("shot")
        };
        let tags = [
            "qol-shot-v1.0.0",
            "qol-shot-v1.0.0-linux",
            "qol-shot-v1.0.0-macos",
            "qol-shot-v1.0.0-windows",
        ];
        for tag in tags {
            for (file, accepted) in files {
                let result = verify_release(
                    &ReleaseTag::parse(tag).unwrap(),
                    "0123456789abcdef0123456789abcdef01234567",
                    &plugin,
                    None,
                    |blob| Ok(blob.digest.clone().into_bytes()),
                    &BuiltOnOwnMachine(file),
                );
                assert_eq!(result.is_ok(), accepted, "{tag} {file}: {result:?}");
            }
        }
    }

    #[test]
    fn split_tags_routes_host_tags_and_ignores_the_index_tag() {
        let tags: Vec<String> = [
            "qol-shot-v1.0.0",
            "qol-shot-v0.9.0",
            "qol-tray-linux-v3.101.4",
            "qol-tray-linux-v3.100.0",
            "qol-tray-linux-v3.101.3",
            "qol-tray-macos-v3.101.4",
            "qol-tray-freebsd-v1.0.0",
            "index",
            "sha256-abc.sig",
        ]
        .map(str::to_string)
        .into();
        let (plugins, hosts) = split_tags(&tags);
        let tags_of = |releases: Vec<ReleaseTag>| -> Vec<String> {
            releases.into_iter().map(|release| release.tag).collect()
        };
        let plugins: Vec<ReleaseTag> = plugins
            .into_iter()
            .flatten()
            .map(|version| version.release)
            .collect();
        assert_eq!(tags_of(plugins), ["qol-shot-v1.0.0", "qol-shot-v0.9.0"]);
        assert_eq!(
            tags_of(hosts),
            [
                "qol-tray-linux-v3.101.4",
                "qol-tray-linux-v3.101.3",
                "qol-tray-macos-v3.101.4"
            ]
        );
    }

    #[test]
    fn host_version_entry_matches_the_config_to_the_tag() {
        let release = ReleaseTag::parse("qol-tray-linux-v3.101.4").unwrap();
        let asset = || {
            layer(
                ASSET_MEDIA_TYPE,
                &sha("a"),
                Some("qol-tray-linux-x86_64.tar.gz"),
            )
        };
        let good = host_config(Os::Linux.name(), "3.101.4", COMMIT);
        let entry =
            host_version_entry(&release, &sha("m"), &host_manifest(vec![asset()]), &good).unwrap();
        assert_eq!(entry.manifest_digest, sha("m"));
        assert_eq!(entry.revision, COMMIT);
        assert_eq!(
            entry.assets["qol-tray-linux-x86_64.tar.gz"].digest,
            sha("a")
        );

        let refused: Vec<(&str, Vec<u8>, Vec<Descriptor>)> = vec![
            ("unreadable config", b"not json".to_vec(), vec![asset()]),
            (
                "other os",
                host_config(Os::Macos.name(), "3.101.4", COMMIT),
                vec![asset()],
            ),
            (
                "other version",
                host_config(Os::Linux.name(), "3.101.3", COMMIT),
                vec![asset()],
            ),
            (
                "short revision",
                host_config(Os::Linux.name(), "3.101.4", "abc"),
                vec![asset()],
            ),
            (
                "tree layer",
                good.clone(),
                vec![layer(TREE_MEDIA_TYPE, &sha("t"), None), asset()],
            ),
            ("no files", good.clone(), Vec::new()),
            (
                "untitled file",
                good.clone(),
                vec![layer(ASSET_MEDIA_TYPE, &sha("a"), None)],
            ),
        ];
        for (case, config, layers) in refused {
            assert!(
                host_version_entry(&release, &sha("m"), &host_manifest(layers), &config).is_err(),
                "{case}"
            );
        }
    }

    #[test]
    fn assemble_host_leaves_failed_versions_out_with_a_warning() {
        let outcomes = |cases: &[(&str, bool)]| -> Vec<(ReleaseTag, HostOutcome)> {
            cases
                .iter()
                .map(|(tag, verified)| {
                    let outcome = if *verified {
                        Ok(host_entry(tag))
                    } else {
                        Err(format!("{tag} is left out"))
                    };
                    (ReleaseTag::parse(tag).unwrap(), outcome)
                })
                .collect()
        };
        let (host, warnings) = assemble_host(outcomes(&[
            ("qol-tray-linux-v3.101.4", false),
            ("qol-tray-linux-v3.101.3", true),
            ("qol-tray-macos-v3.101.9", true),
            ("qol-tray-macos-v3.101.10", true),
            ("qol-tray-windows-v3.101.10", false),
        ]));
        let latest: Vec<(&str, &str, usize)> = host
            .iter()
            .map(|(os, host)| (os.as_str(), host.latest.as_str(), host.versions.len()))
            .collect();
        assert_eq!(
            latest,
            [
                (Os::Linux.name(), "3.101.3", 1),
                (Os::Macos.name(), "3.101.10", 2)
            ]
        );
        assert_eq!(
            warnings,
            [
                "qol-tray-linux-v3.101.4 is left out",
                "qol-tray-windows-v3.101.10 is left out"
            ]
        );
        assert!(assemble_host(Vec::new()).0.is_empty());
    }

    #[test]
    fn gather_fetches_only_versions_the_previous_index_lacks() {
        let retained: Vec<ReleaseTag> = ["qol-shot-v2.0.0", "qol-shot-v1.0.0"]
            .map(|tag| ReleaseTag::parse(tag).unwrap())
            .into();
        let gathered = gather(
            retained.clone(),
            |release| (release.version == "1.0.0").then_some("listed"),
            |release| {
                assert_ne!(release.version, "1.0.0", "a listed version was fetched");
                Ok("fetched")
            },
        )
        .unwrap();
        assert_eq!((gathered.reused, gathered.fetched), (1, 1));
        let versions: Vec<(&str, &str)> = gathered
            .versions
            .iter()
            .map(|(release, entry)| (release.version.as_str(), *entry))
            .collect();
        assert_eq!(versions, [("1.0.0", "listed"), ("2.0.0", "fetched")]);
        assert!(gather(retained, |_| None::<&str>, |_| anyhow::bail!("down")).is_err());
    }

    #[test]
    fn changes_cover_host_versions() {
        let location = RegistryLocation {
            url: "u".to_string(),
            repository: "r".to_string(),
        };
        let build = |tags: &[&str]| IndexDocument {
            host: assemble_host(
                tags.iter()
                    .map(|tag| (ReleaseTag::parse(tag).unwrap(), Ok(host_entry(tag))))
                    .collect(),
            )
            .0,
            ..assemble(std::iter::empty(), location.clone(), 1)
        };
        let previous = build(&["qol-tray-linux-v3.101.3", "qol-tray-linux-v3.101.4"]);
        let index = build(&[
            "qol-tray-linux-v3.101.4",
            "qol-tray-linux-v3.101.5",
            "qol-tray-windows-v3.101.5",
        ]);
        assert_eq!(
            changes(Some(&previous), &index),
            [
                "+ host linux 3.101.5",
                "+ host windows 3.101.5",
                "- host linux 3.101.3"
            ]
        );
    }

    #[test]
    fn failed_plugin_versions_are_left_out_with_a_warning() {
        let location = RegistryLocation {
            url: "u".to_string(),
            repository: "r".to_string(),
        };
        let outcomes: Vec<(ReleaseTag, Outcome<IndexedVersion>)> = [
            ("qol-shot-v1.1.0", false),
            ("qol-shot-v1.0.0", true),
            ("qol-launcher-v2.0.0", false),
        ]
        .iter()
        .map(|(tag, verified)| {
            let release = ReleaseTag::parse(tag).unwrap();
            let outcome = if *verified {
                Ok(entry(tag))
            } else {
                Err(left_out(
                    &release,
                    &anyhow::anyhow!("no valid build provenance"),
                ))
            };
            (release, outcome)
        })
        .collect();
        let (versions, warnings) = split_outcomes(outcomes);
        let index = assemble(versions.into_iter(), location, 1);
        assert_eq!(index.plugins.keys().collect::<Vec<_>>(), ["qol-shot"]);
        assert_eq!(index.plugins["qol-shot"].latest, "1.0.0");
        assert_eq!(index.plugins["qol-shot"].versions.len(), 1);
        assert_eq!(
            warnings,
            [
                "qol-shot-v1.1.0 is left out of the index: no valid build provenance",
                "qol-launcher-v2.0.0 is left out of the index: no valid build provenance"
            ]
        );
    }

    fn source_fixture(dir: &str, plugin_toml: &str) -> git::PluginAtRevision {
        git::PluginAtRevision {
            commit: COMMIT.to_string(),
            dir: dir.to_string(),
            plugin_toml: plugin_toml.to_string(),
        }
    }

    fn tar_with(mtime: &[u8], content: &[u8]) -> Vec<u8> {
        let mut header = [0u8; 512];
        header[..1].copy_from_slice(b"a");
        header[100..108].copy_from_slice(b"0000644\0");
        header[124..136].copy_from_slice(format!("{:011o}\0", content.len()).as_bytes());
        header[136..136 + mtime.len()].copy_from_slice(mtime);
        header[148..156].copy_from_slice(b"        ");
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let checksum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
        header[148..156].copy_from_slice(format!("{checksum:06o}\0 ").as_bytes());
        let mut tar = header.to_vec();
        tar.extend_from_slice(content);
        tar.resize(512 + content.len().div_ceil(512) * 512 + 1024, 0);
        tar
    }

    #[test]
    fn tree_tars_match_when_only_mtimes_differ() {
        let early = tar_with(b"00000000000\0", b"same");
        let late = tar_with(b"17777777777\0", b"same");
        let other = tar_with(b"00000000000\0", b"diff");

        assert_ne!(early, late);
        assert_eq!(without_mtimes(&early), without_mtimes(&late));
        assert_ne!(without_mtimes(&early), without_mtimes(&other));
    }

    #[test]
    fn check_source_accepts_a_matching_source_and_refuses_each_mismatch() {
        let release = ReleaseTag::parse("qol-shot-v1.0.0").unwrap();
        let indexed = IndexedVersion {
            plugin_toml: "toml".to_string(),
            ..entry("m")
        };
        let cases: &[(&str, git::PluginAtRevision, &[u8], Option<&str>)] = &[
            ("matching", source_fixture("shot", "toml"), b"tar", None),
            (
                "other directory",
                source_fixture("alt-tab", "toml"),
                b"tar",
                Some("the manifest names directory shot but the source revision has alt-tab"),
            ),
            (
                "other plugin.toml",
                source_fixture("shot", "other"),
                b"tar",
                Some("plugin.toml differs from the source revision"),
            ),
            (
                "other tree",
                source_fixture("shot", "toml"),
                b"other tar",
                Some("the tree layer differs from the source revision"),
            ),
            (
                "empty tree",
                source_fixture("shot", "toml"),
                b"",
                Some("the tree layer differs from the source revision"),
            ),
        ];
        for (case, source, tree_tar, failure) in cases {
            let result = check_source(&release, &indexed, source, b"tar", tree_tar);
            match failure {
                None => assert!(result.is_ok(), "{case}: {result:?}"),
                Some(failure) => {
                    let error = format!("{:#}", result.unwrap_err());
                    assert!(error.contains(failure), "{case}: {error}");
                    assert!(error.starts_with("qol-shot-v1.0.0: "), "{case}: {error}");
                }
            }
        }
    }

    #[test]
    fn a_source_revision_is_exactly_forty_lowercase_hex_characters() {
        let release = ReleaseTag::parse("qol-shot-v1.0.0").unwrap();
        let with = |revision: Option<&str>| {
            let mut manifest = manifest(vec![layer(TREE_MEDIA_TYPE, &sha("t"), None)], "shot");
            if let Some(revision) = revision {
                manifest
                    .annotations
                    .insert(REVISION_ANNOTATION.to_string(), revision.to_string());
            }
            manifest
        };
        let upper = COMMIT.to_uppercase();
        let long = format!("{COMMIT}0");
        let cases: &[(&str, Option<&str>, bool)] = &[
            ("exact", Some(COMMIT), true),
            ("missing", None, false),
            ("empty", Some(""), false),
            ("short", Some("0123abc"), false),
            ("long", Some(&long), false),
            ("uppercase", Some(&upper), false),
            ("option", Some("--output=/tmp/x"), false),
            ("name", Some("main"), false),
        ];
        for (case, revision, valid) in cases {
            let manifest = with(*revision);
            let result = source_revision(&release, &manifest);
            assert_eq!(result.is_ok(), *valid, "{case}");
            if !*valid {
                assert_eq!(
                    result.unwrap_err().to_string(),
                    "qol-shot-v1.0.0: no source revision",
                    "{case}"
                );
            }
        }
    }

    #[test]
    fn gunzip_up_to_reads_one_byte_past_the_limit() {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use std::io::Write;

        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&[7u8; 100]).unwrap();
        let compressed = encoder.finish().unwrap();
        let cases: &[(usize, usize)] = &[(10, 11), (99, 100), (100, 100), (500, 100)];
        for (limit, read) in cases {
            let bytes = gunzip_up_to(&compressed, *limit).unwrap();
            assert_eq!(bytes.len(), *read, "limit {limit}");
        }
        assert!(gunzip_up_to(b"not gzip", 10).is_err());
    }

    #[derive(Default)]
    struct Contents {
        manifests: BTreeMap<String, Vec<u8>>,
        blobs: BTreeMap<String, Vec<u8>>,
        unreadable: BTreeSet<String>,
    }

    struct FakeRegistry {
        published: Arc<Mutex<Contents>>,
        registry: Registry,
    }

    struct Push<'a> {
        tag: &'a str,
        platforms: &'a [Os],
        revision: &'a str,
        tree: &'a str,
        license: &'a str,
    }

    const EVERY: &[Os] = &Os::ALL;

    fn push(tag: &str) -> Push<'_> {
        Push {
            tag,
            platforms: EVERY,
            revision: COMMIT,
            tree: "tree",
            license: "license",
        }
    }

    impl FakeRegistry {
        fn start() -> Self {
            let published: Arc<Mutex<Contents>> = Arc::default();
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let served = published.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    answer(stream.unwrap(), &served);
                }
            });
            let reference = format!("http://127.0.0.1:{port}/qol-tools/plugins");
            let registry = Registry::new(&reference, Access::Pull, None).unwrap();
            Self {
                published,
                registry,
            }
        }

        fn publish(&self, item: Push<'_>) {
            let release = ReleaseTag::parse(item.tag).unwrap();
            let platforms: Vec<String> = item
                .platforms
                .iter()
                .map(|os| format!("\"{os}\""))
                .collect();
            let plugin_toml = format!(
                "[plugin]\nid = \"{}\"\nversion = \"{}\"\nplatforms = [{}]\n",
                release.plugin_id,
                release.version,
                platforms.join(", ")
            );
            let systems = release
                .system
                .map_or_else(|| item.platforms.to_vec(), |system| vec![system]);
            let mut assets: BTreeMap<String, Vec<u8>> = systems
                .iter()
                .map(|os| {
                    (
                        format!("qol-shot-{os}"),
                        format!("{os} binary").into_bytes(),
                    )
                })
                .collect();
            assets.insert("LICENSE".to_string(), item.license.as_bytes().to_vec());
            let built = artifact::Release {
                tag: item.tag.to_string(),
                dir: "shot".to_string(),
                commit: item.revision.to_string(),
                config: plugin_toml.into_bytes(),
                tree: item.tree.as_bytes().to_vec(),
                assets,
            };
            let manifest = serde_json::to_vec(&artifact::manifest(&built, "source")).unwrap();
            let mut published = self.published.lock();
            for blob in [&built.config, &built.tree]
                .into_iter()
                .chain(built.assets.values())
            {
                published.blobs.insert(sha256_digest(blob), blob.clone());
            }
            published.manifests.insert(built.tag, manifest);
        }

        fn set_readable(&self, tag: &str, readable: bool) {
            let mut published = self.published.lock();
            if readable {
                published.unreadable.remove(tag);
            } else {
                published.unreadable.insert(tag.to_string());
            }
        }

        fn index(&self, previous: Option<&IndexDocument>, keep: usize) -> Built {
            build(&self.registry, previous, keep, 1, None).unwrap()
        }
    }

    fn answer(mut stream: TcpStream, published: &Mutex<Contents>) {
        let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
        let request = lines.next().unwrap().unwrap();
        while !lines.next().unwrap().unwrap().is_empty() {}
        let path = request.split(' ').nth(1).unwrap();
        let path = path.trim_start_matches("/v2/qol-tools/plugins/");
        let published = published.lock();
        let body = if path.starts_with("tags/list") {
            let tags: Vec<&String> = published.manifests.keys().collect();
            Some(serde_json::to_vec(&serde_json::json!({ "tags": tags })).unwrap())
        } else if let Some(tag) = path.strip_prefix("manifests/") {
            let readable = !published.unreadable.contains(tag);
            published.manifests.get(tag).filter(|_| readable).cloned()
        } else {
            let digest = path.trim_start_matches("blobs/");
            published.blobs.get(digest).cloned()
        };
        let status = if body.is_some() {
            "200 OK"
        } else {
            "404 Not Found"
        };
        let body = body.unwrap_or_default();
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .unwrap();
        stream.write_all(&body).unwrap();
    }

    fn complete(document: &IndexDocument) -> Vec<&str> {
        let plugin = document.plugins.get("qol-shot");
        plugin
            .into_iter()
            .flat_map(|plugin| plugin.versions.keys().map(String::as_str))
            .collect()
    }

    fn only_for(document: &IndexDocument, os: Os) -> Vec<&str> {
        let systems = document.partial.get("qol-shot");
        systems
            .and_then(|systems| systems.get(os.name()))
            .into_iter()
            .flat_map(|plugin| plugin.versions.keys().map(String::as_str))
            .collect()
    }

    fn latest_on(document: &IndexDocument, os: Os) -> String {
        document.clone().for_os(os.name()).plugins["qol-shot"]
            .latest
            .clone()
    }

    #[test]
    fn a_platform_is_listed_when_it_is_done_and_the_version_completes_later() {
        let fake = FakeRegistry::start();
        fake.publish(push("qol-shot-v1.0.0"));
        fake.publish(push("qol-shot-v1.1.0-linux"));
        let first = fake.index(None, 3).document;
        assert_eq!(complete(&first), ["1.0.0"]);
        assert_eq!(only_for(&first, Os::Linux), ["1.1.0"]);
        assert!(only_for(&first, Os::Macos).is_empty());
        assert_eq!(latest_on(&first, Os::Linux), "1.1.0");
        assert_eq!(latest_on(&first, Os::Macos), "1.0.0");

        fake.publish(push("qol-shot-v1.1.0-windows"));
        let second = fake.index(Some(&first), 3).document;
        assert_eq!(only_for(&second, Os::Linux), ["1.1.0"]);
        assert_eq!(only_for(&second, Os::Windows), ["1.1.0"]);
        assert_eq!(complete(&second), ["1.0.0"]);

        let unchanged = fake.index(Some(&second), 3);
        assert_eq!((unchanged.reused, unchanged.fetched), (2, 0));
        assert_eq!(unchanged.document.partial, second.partial);

        fake.publish(push("qol-shot-v1.1.0-macos"));
        for previous in [None, Some(&first), Some(&second)] {
            let full = fake.index(previous, 3).document;
            assert_eq!(complete(&full), ["1.0.0", "1.1.0"]);
            assert!(full.partial.is_empty());
            let assets = &full.plugins["qol-shot"].versions["1.1.0"].assets;
            assert_eq!(
                assets.keys().collect::<Vec<_>>(),
                [
                    "LICENSE",
                    "qol-shot-linux",
                    "qol-shot-macos",
                    "qol-shot-windows"
                ]
            );
        }
        let full = fake.index(Some(&second), 3).document;
        assert_eq!(
            changes(Some(&second), &full),
            [
                "+ qol-shot 1.1.0",
                "- qol-shot for linux 1.1.0",
                "- qol-shot for windows 1.1.0"
            ]
        );
        let again = fake.index(Some(&full), 3);
        assert_eq!((again.reused, again.fetched), (2, 0));
    }

    #[test]
    fn one_platforms_releases_do_not_push_anothers_last_version_out() {
        let fake = FakeRegistry::start();
        for tag in [
            "qol-shot-v0.8.0",
            "qol-shot-v0.9.0",
            "qol-shot-v1.0.0-macos",
            "qol-shot-v1.1.0-linux",
            "qol-shot-v1.2.0-linux",
            "qol-shot-v1.3.0-linux",
        ] {
            fake.publish(push(tag));
        }
        let index = fake.index(None, 2).document;
        assert_eq!(complete(&index), ["0.8.0", "0.9.0"]);
        assert_eq!(only_for(&index, Os::Linux), ["1.2.0", "1.3.0"]);
        assert_eq!(only_for(&index, Os::Macos), ["1.0.0"]);
        assert!(only_for(&index, Os::Windows).is_empty());
        assert_eq!(latest_on(&index, Os::Windows), "0.9.0");
    }

    #[test]
    fn an_older_complete_version_stays_listed_behind_newer_platform_releases() {
        let fake = FakeRegistry::start();
        let both = [Os::Linux, Os::Macos];
        for tag in [
            "qol-shot-v1.0.0-linux",
            "qol-shot-v1.0.0-macos",
            "qol-shot-v1.1.0-linux",
            "qol-shot-v1.1.0-macos",
            "qol-shot-v1.2.0-linux",
            "qol-shot-v1.3.0-macos",
        ] {
            fake.publish(Push {
                platforms: &both,
                ..push(tag)
            });
        }
        let index = fake.index(None, 1).document;
        assert_eq!(complete(&index), ["1.1.0"]);
        assert_eq!(only_for(&index, Os::Linux), ["1.2.0"]);
        assert_eq!(only_for(&index, Os::Macos), ["1.3.0"]);
    }

    #[test]
    fn a_plugin_for_one_platform_is_complete_with_that_platforms_upload() {
        let fake = FakeRegistry::start();
        for tag in [
            "qol-shot-v1.0.0-linux",
            "qol-shot-v1.1.0-linux",
            "qol-shot-v1.2.0-linux",
        ] {
            fake.publish(Push {
                platforms: &[Os::Linux],
                ..push(tag)
            });
        }
        let built = fake.index(None, 2);
        assert_eq!(complete(&built.document), ["1.1.0", "1.2.0"]);
        assert!(built.document.partial.is_empty());
        assert_eq!(built.fetched, 2);
    }

    #[test]
    fn uploads_of_one_version_must_come_from_the_same_source() {
        let other_commit = "f".repeat(40);
        let mac = || push("qol-shot-v1.0.0-macos");
        let cases: Vec<(Push<'_>, &str)> = vec![
            (
                Push {
                    revision: &other_commit,
                    ..mac()
                },
                "were built from a different source revision",
            ),
            (
                Push {
                    platforms: &[Os::Linux, Os::Macos],
                    ..mac()
                },
                "were built from a different plugin.toml",
            ),
            (
                Push {
                    tree: "other tree",
                    ..mac()
                },
                "were built from a different plugin tree",
            ),
            (
                Push {
                    license: "other license",
                    ..mac()
                },
                "hold different files named LICENSE",
            ),
        ];
        for (second, cause) in cases {
            let fake = FakeRegistry::start();
            fake.publish(push("qol-shot-v1.0.0-linux"));
            fake.publish(second);
            let built = fake.index(None, 3);
            assert!(built.document.plugins.is_empty(), "{cause}");
            assert!(built.document.partial.is_empty(), "{cause}");
            assert_eq!(
                built.warnings,
                [format!(
                    "qol-shot 1.0.0 is left out of the index: linux and macos {cause}"
                )]
            );
        }
    }

    #[test]
    fn an_upload_that_fails_leaves_the_other_platforms_listed() {
        let fake = FakeRegistry::start();
        fake.publish(push("qol-shot-v1.0.0-linux"));
        let first = fake.index(None, 1).document;

        fake.publish(push("qol-shot-v1.0.0-macos"));
        fake.set_readable("qol-shot-v1.0.0-linux", false);
        let second = fake.index(Some(&first), 1);
        assert_eq!(only_for(&second.document, Os::Linux), ["1.0.0"]);
        assert_eq!(only_for(&second.document, Os::Macos), ["1.0.0"]);
        assert_eq!(second.warnings.len(), 1, "{:?}", second.warnings);
        assert!(second.warnings[0].starts_with("qol-shot-v1.0.0-linux keeps its earlier"));

        fake.set_readable("qol-shot-v1.0.0-linux", true);
        let third = fake.index(Some(&second.document), 1).document;
        let joined = &third.partial["qol-shot"][Os::Linux.name()].versions["1.0.0"];
        assert!(joined.assets.contains_key("qol-shot-macos"));

        fake.publish(push("qol-shot-v1.1.0-linux"));
        fake.set_readable("qol-shot-v1.1.0-linux", false);
        let fourth = fake.index(Some(&third), 1).document;
        assert_eq!(only_for(&fourth, Os::Linux), ["1.0.0"]);
        assert_eq!(only_for(&fourth, Os::Macos), ["1.0.0"]);
    }

    #[test]
    fn a_platform_the_plugin_does_not_declare_is_refused() {
        let fake = FakeRegistry::start();
        for tag in ["qol-shot-v1.0.0-linux", "qol-shot-v1.0.0-macos"] {
            fake.publish(Push {
                platforms: &[Os::Linux],
                ..push(tag)
            });
        }
        let built = fake.index(None, 3);
        assert_eq!(complete(&built.document), ["1.0.0"]);
        assert!(built.document.partial.is_empty());
        assert_eq!(
            built.warnings,
            ["qol-shot-v1.0.0-macos is left out of the index: qol-shot-v1.0.0-macos: plugin.toml does not declare macos"]
        );
    }
}
