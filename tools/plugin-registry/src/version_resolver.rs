use crate::asset_resolver::declared_platforms;
use crate::index::left_out;
use crate::release::ReleaseTag;
use anyhow::{Context, Result};
use qol_platform::Os;
use qol_plugin_index::{IndexDocument, IndexedVersion};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone)]
pub struct VersionTags {
    pub release: ReleaseTag,
    pub systems: BTreeMap<Os, ReleaseTag>,
}

impl VersionTags {
    fn whole(&self) -> Option<&ReleaseTag> {
        self.release.system.is_none().then_some(&self.release)
    }
}

pub struct Upload {
    pub entry: IndexedVersion,
    pub revision: String,
    pub tree: String,
}

pub trait Releases: Sync {
    fn whole(&self, release: &ReleaseTag) -> Result<IndexedVersion>;
    fn upload(&self, release: &ReleaseTag) -> Result<Upload>;
    fn declared(&self, release: &ReleaseTag) -> Result<BTreeSet<Os>>;
}

#[derive(Default)]
pub struct Walked {
    pub complete: Vec<(ReleaseTag, IndexedVersion)>,
    pub partial: Vec<(Os, ReleaseTag, IndexedVersion)>,
    pub reused: usize,
    pub fetched: usize,
    pub warnings: Vec<String>,
}

enum Listing {
    Complete(IndexedVersion),
    Partial(BTreeMap<Os, IndexedVersion>),
}

struct Known<'a> {
    complete: Option<&'a IndexedVersion>,
    partial: BTreeMap<Os, &'a IndexedVersion>,
}

impl<'a> Known<'a> {
    fn of(previous: Option<&'a IndexDocument>, release: &ReleaseTag) -> Self {
        let complete = previous
            .and_then(|previous| previous.plugins.get(&release.plugin_id))
            .and_then(|plugin| plugin.versions.get(&release.version));
        let partial = previous
            .and_then(|previous| previous.partial.get(&release.plugin_id))
            .into_iter()
            .flatten()
            .filter_map(|(os, plugin)| {
                Some((Os::from_name(os)?, plugin.versions.get(&release.version)?))
            })
            .collect();
        Self { complete, partial }
    }

    fn lists_exactly(&self, systems: &BTreeMap<Os, ReleaseTag>) -> bool {
        let first = self.partial.values().next();
        self.partial.keys().eq(systems.keys())
            && self.partial.values().all(|entry| Some(entry) == first)
    }
}

pub fn version_tags(tags: impl IntoIterator<Item = ReleaseTag>) -> Vec<Vec<VersionTags>> {
    let mut plugins: BTreeMap<String, BTreeMap<(u64, u64, u64), VersionTags>> = BTreeMap::new();
    for release in tags {
        let version = plugins
            .entry(release.plugin_id.clone())
            .or_default()
            .entry(release.number)
            .or_insert_with(|| VersionTags {
                release: release.clone(),
                systems: BTreeMap::new(),
            });
        match release.system {
            Some(os) => {
                version.systems.insert(os, release);
            }
            None => version.release = release,
        }
    }
    plugins
        .into_values()
        .map(|versions| versions.into_values().rev().collect())
        .collect()
}

pub fn walk(
    versions: &[VersionTags],
    keep: usize,
    previous: Option<&IndexDocument>,
    releases: &dyn Releases,
) -> Walked {
    let mut walked = Walked::default();
    let mut complete_left = keep;
    let mut system_left = BTreeMap::from(Os::ALL.map(|os| (os, keep)));
    for version in versions {
        if complete_left == 0 {
            break;
        }
        let known = Known::of(previous, &version.release);
        let wanted = version.whole().is_some()
            || known.complete.is_some()
            || version.systems.keys().any(|os| system_left[os] > 0)
            || may_be_complete(version, releases, &mut walked.warnings);
        if !wanted {
            continue;
        }
        match resolve(version, &known, releases, &mut walked) {
            Some(Listing::Complete(entry)) => {
                complete_left -= 1;
                for left in system_left.values_mut() {
                    *left = left.saturating_sub(1);
                }
                walked.complete.push((version.release.clone(), entry));
            }
            Some(Listing::Partial(entries)) => {
                if entries.keys().all(|os| system_left[os] == 0) {
                    continue;
                }
                for (os, entry) in entries {
                    let left = system_left.entry(os).or_default();
                    *left = left.saturating_sub(1);
                    walked.partial.push((os, version.release.clone(), entry));
                }
            }
            None => {}
        }
    }
    walked
}

fn may_be_complete(
    version: &VersionTags,
    releases: &dyn Releases,
    warnings: &mut Vec<String>,
) -> bool {
    let Some(release) = version.systems.values().next() else {
        return false;
    };
    match releases.declared(release) {
        Ok(declared) => declared.iter().all(|os| version.systems.contains_key(os)),
        Err(error) => {
            warnings.push(left_out(release, &error));
            false
        }
    }
}

fn resolve(
    version: &VersionTags,
    known: &Known<'_>,
    releases: &dyn Releases,
    walked: &mut Walked,
) -> Option<Listing> {
    if let Some(entry) = known.complete {
        walked.reused += 1;
        return Some(Listing::Complete(entry.clone()));
    }
    if let Some(release) = version.whole() {
        walked.fetched += 1;
        return match releases.whole(release) {
            Ok(entry) => Some(Listing::Complete(entry)),
            Err(error) => {
                walked.warnings.push(left_out(release, &error));
                None
            }
        };
    }
    if known.lists_exactly(&version.systems) {
        walked.reused += 1;
        let entries = known.partial.iter();
        return Some(Listing::Partial(
            entries.map(|(os, entry)| (*os, (*entry).clone())).collect(),
        ));
    }
    walked.fetched += 1;
    let mut uploads = BTreeMap::new();
    let mut listed = BTreeMap::new();
    for (os, release) in &version.systems {
        match upload_for(releases, *os, release) {
            Ok(upload) => {
                uploads.insert(*os, upload);
            }
            Err(error) => match known.partial.get(os) {
                Some(entry) => {
                    walked.warnings.push(format!(
                        "{} keeps its earlier listing: {error:#}",
                        release.tag
                    ));
                    listed.insert(*os, (*entry).clone());
                }
                None => walked.warnings.push(left_out(release, &error)),
            },
        }
    }
    if let Some(first) = uploads.values().next() {
        let declared = declared_platforms(&first.entry.plugin_toml);
        let entry = match join(&uploads) {
            Ok(entry) => entry,
            Err(error) => {
                walked.warnings.push(format!(
                    "{} {} is left out of the index: {error:#}",
                    version.release.plugin_id, version.release.version
                ));
                return None;
            }
        };
        if declared.iter().all(|os| uploads.contains_key(os)) {
            return Some(Listing::Complete(entry));
        }
        listed.extend(uploads.keys().map(|os| (*os, entry.clone())));
    }
    (!listed.is_empty()).then_some(Listing::Partial(listed))
}

fn upload_for(releases: &dyn Releases, os: Os, release: &ReleaseTag) -> Result<Upload> {
    let upload = releases.upload(release)?;
    if !declared_platforms(&upload.entry.plugin_toml).contains(&os) {
        anyhow::bail!("{}: plugin.toml does not declare {os}", release.tag);
    }
    Ok(upload)
}

fn join(uploads: &BTreeMap<Os, Upload>) -> Result<IndexedVersion> {
    let mut uploads = uploads.iter();
    let (first_os, first) = uploads
        .next()
        .context("no platform uploaded this version")?;
    let mut joined = first.entry.clone();
    for (os, upload) in uploads {
        let differs = if upload.revision != first.revision {
            Some("source revision")
        } else if upload.entry.plugin_toml != first.entry.plugin_toml {
            Some("plugin.toml")
        } else if upload.entry.dir != first.entry.dir || upload.tree != first.tree {
            Some("plugin tree")
        } else {
            None
        };
        if let Some(what) = differs {
            anyhow::bail!("{first_os} and {os} were built from a different {what}");
        }
        for (name, blob) in &upload.entry.assets {
            let replaced = joined.assets.insert(name.clone(), blob.clone());
            if replaced.is_some_and(|other| other != *blob) {
                anyhow::bail!("{first_os} and {os} hold different files named {name}");
            }
        }
    }
    Ok(joined)
}
