use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

pub mod cloud;
mod device_fields;
mod fs_util;
pub mod hotkey_layers;
mod journal;
mod lock;
pub mod portability;
pub mod sentinel;
pub mod transforms;
mod v3_115_to_v3_116_device_plugin_fields;
mod v3_137_to_v3_138_keyremap_backend_device;
mod v3_138_to_v3_139_sync_code_channels;
mod v3_139_to_v3_140_shortcut_device_programs;
mod v3_140_to_v3_141_bluetooth_reconnect_per_device;
mod v3_151_to_v3_152_appearance_in_profile;
mod v3_15_to_v3_16;
mod v3_15_to_v3_16_gist_to_repo;
mod v3_16_to_v3_17_device_to_os;
mod v3_17_to_v3_18_plugin_configs_by_os;
mod v3_18_to_v3_19_declared_plugin_id;
mod v3_19_to_v3_20_plugin_uid;
mod v3_20_to_v3_21_keyremap_delete_alias;
mod v3_21_to_v3_22_plugin_id_rename;
mod v3_77_to_v3_78_shared_hotkeys;

pub use v3_15_to_v3_16_gist_to_repo::V3_15ToV3_16GistToRepo;
pub use v3_16_to_v3_17_device_to_os::V3_16ToV3_17DeviceToOs;
pub use v3_17_to_v3_18_plugin_configs_by_os::V3_17ToV3_18PluginConfigsByOs;
pub use v3_18_to_v3_19_declared_plugin_id::V3_18ToV3_19DeclaredPluginId;
pub use v3_19_to_v3_20_plugin_uid::V3_19ToV3_20PluginUid;
pub use v3_20_to_v3_21_keyremap_delete_alias::V3_20ToV3_21KeyremapDeleteAlias;
pub use v3_21_to_v3_22_plugin_id_rename::{renamed_plugin_id, V3_21ToV3_22PluginIdRename};

pub use fs_util::archive_path;

pub struct MigrationContext<'a> {
    pub config_dir: &'a Path,
    pub github_token: Option<&'a str>,
    pub http: Option<&'a reqwest::Client>,
}

pub trait FileMigration: Send + Sync {
    fn name(&self) -> &'static str;
    fn applies(&self, config_dir: &Path) -> Result<bool>;
    fn migrate(&self, config_dir: &Path, archive_dir: &Path) -> Result<MigrationReport>;
}

pub trait ProfileMutationBoundary: Send + Sync {
    fn run(&self, mutation: &mut dyn FnMut() -> Result<()>) -> Result<()>;
}

pub struct DirectProfileMutationBoundary;

impl ProfileMutationBoundary for DirectProfileMutationBoundary {
    fn run(&self, mutation: &mut dyn FnMut() -> Result<()>) -> Result<()> {
        mutation()
    }
}

#[async_trait::async_trait]
pub trait CloudMigration: Send + Sync {
    fn name(&self) -> &'static str;
    async fn applies(&self, ctx: &MigrationContext<'_>) -> Result<bool>;
    async fn migrate(
        &self,
        ctx: &MigrationContext<'_>,
        archive_dir: &Path,
        profile_mutation: &dyn ProfileMutationBoundary,
    ) -> Result<MigrationReport>;
}

#[derive(Debug, Clone)]
pub struct MigrationReport {
    pub name: String,
    pub archived: Vec<PathBuf>,
}

pub struct PreFlightRegistry {
    entries: Vec<Box<dyn FileMigration>>,
}

impl PreFlightRegistry {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn current() -> Self {
        let mut registry = Self::new();
        registry.register(Box::new(v3_15_to_v3_16::V3_15ToV3_16));
        registry.register(Box::new(
            v3_16_to_v3_17_device_to_os::V3_16ToV3_17DeviceToOs::default_for_production(),
        ));
        registry.register(Box::new(
            v3_17_to_v3_18_plugin_configs_by_os::V3_17ToV3_18PluginConfigsByOs::default_for_production(),
        ));
        registry.register(Box::new(
            v3_18_to_v3_19_declared_plugin_id::V3_18ToV3_19DeclaredPluginId::default_for_production(
            ),
        ));
        registry.register(Box::new(
            v3_19_to_v3_20_plugin_uid::V3_19ToV3_20PluginUid::default_for_production(),
        ));
        registry.register(Box::new(
            v3_20_to_v3_21_keyremap_delete_alias::V3_20ToV3_21KeyremapDeleteAlias,
        ));
        registry.register(Box::new(
            v3_21_to_v3_22_plugin_id_rename::V3_21ToV3_22PluginIdRename::default_for_production(),
        ));
        registry.register(Box::new(
            v3_77_to_v3_78_shared_hotkeys::V3_77ToV3_78SharedHotkeys,
        ));
        registry.register(Box::new(
            v3_115_to_v3_116_device_plugin_fields::V3_115ToV3_116DevicePluginFields,
        ));
        registry.register(Box::new(
            v3_137_to_v3_138_keyremap_backend_device::V3_137ToV3_138KeyremapBackendDevice,
        ));
        registry.register(Box::new(
            v3_138_to_v3_139_sync_code_channels::V3_138ToV3_139SyncCodeChannels,
        ));
        registry.register(Box::new(
            v3_139_to_v3_140_shortcut_device_programs::V3_139ToV3_140ShortcutDevicePrograms,
        ));
        registry.register(Box::new(
            v3_140_to_v3_141_bluetooth_reconnect_per_device::V3_140ToV3_141BluetoothReconnectPerDevice,
        ));
        registry.register(Box::new(
            v3_151_to_v3_152_appearance_in_profile::V3_151ToV3_152AppearanceInProfile,
        ));
        registry
    }

    pub fn register(&mut self, migration: Box<dyn FileMigration>) {
        self.entries.push(migration);
    }

    pub fn names(&self) -> Vec<&'static str> {
        self.entries.iter().map(|m| m.name()).collect()
    }
}

impl Default for PreFlightRegistry {
    fn default() -> Self {
        Self::new()
    }
}

pub struct PostAuthRegistry {
    entries: Vec<Box<dyn CloudMigration>>,
}

impl PostAuthRegistry {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn current() -> Result<Self> {
        let mut registry = Self::new();
        registry.register(Box::new(
            v3_15_to_v3_16_gist_to_repo::V3_15ToV3_16GistToRepo::default_for_production()?,
        ));
        Ok(registry)
    }

    pub fn register(&mut self, migration: Box<dyn CloudMigration>) {
        self.entries.push(migration);
    }

    pub fn names(&self) -> Vec<&'static str> {
        self.entries.iter().map(|m| m.name()).collect()
    }
}

impl Default for PostAuthRegistry {
    fn default() -> Self {
        Self::new()
    }
}

pub fn run_pre_flight(config_dir: &Path) -> Result<Vec<MigrationReport>> {
    run_pre_flight_with(config_dir, &PreFlightRegistry::current())
}

pub fn run_pre_flight_with(
    config_dir: &Path,
    registry: &PreFlightRegistry,
) -> Result<Vec<MigrationReport>> {
    let _lock = lock::MigrationLock::acquire(config_dir)
        .context("acquiring migration lock for pre-flight")?;

    let mut reports = Vec::new();
    for migration in &registry.entries {
        let name = migration.name();
        if journal::is_done(config_dir, name) {
            log::info!("skipping {name}: already journaled");
            continue;
        }
        let applies = migration
            .applies(config_dir)
            .with_context(|| format!("checking applicability of {name}"))?;
        if !applies {
            continue;
        }
        let archive_dir = archive_path(config_dir, name)?;
        std::fs::create_dir_all(&archive_dir).context("creating archive dir")?;
        let report = migration
            .migrate(config_dir, &archive_dir)
            .with_context(|| format!("running migration {name}"))?;
        journal::write_done(config_dir, name)
            .with_context(|| format!("journaling completion of {name}"))?;
        log::info!(
            "applied {} (archived {} paths to {})",
            report.name,
            report.archived.len(),
            archive_dir.display()
        );
        reports.push(report);
    }

    Ok(reports)
}

pub async fn run_post_auth(ctx: &MigrationContext<'_>) -> Result<Vec<MigrationReport>> {
    run_post_auth_guarded(ctx, &DirectProfileMutationBoundary).await
}

pub async fn run_post_auth_guarded(
    ctx: &MigrationContext<'_>,
    profile_mutation: &dyn ProfileMutationBoundary,
) -> Result<Vec<MigrationReport>> {
    run_post_auth_with_boundary(ctx, &PostAuthRegistry::current()?, profile_mutation).await
}

pub async fn run_post_auth_with(
    ctx: &MigrationContext<'_>,
    registry: &PostAuthRegistry,
) -> Result<Vec<MigrationReport>> {
    run_post_auth_with_boundary(ctx, registry, &DirectProfileMutationBoundary).await
}

pub async fn run_post_auth_with_boundary(
    ctx: &MigrationContext<'_>,
    registry: &PostAuthRegistry,
    profile_mutation: &dyn ProfileMutationBoundary,
) -> Result<Vec<MigrationReport>> {
    let _lock = lock::MigrationLock::acquire(ctx.config_dir)
        .context("acquiring migration lock for post-auth")?;

    let mut reports = Vec::new();
    for migration in &registry.entries {
        let name = migration.name();
        if journal::is_done(ctx.config_dir, name) {
            log::info!("skipping {name}: already journaled");
            continue;
        }
        let applies = migration
            .applies(ctx)
            .await
            .with_context(|| format!("checking applicability of {name}"))?;
        if !applies {
            continue;
        }
        let archive_dir = archive_path(ctx.config_dir, name)?;
        std::fs::create_dir_all(&archive_dir).context("creating archive dir")?;
        let report = migration
            .migrate(ctx, &archive_dir, profile_mutation)
            .await
            .with_context(|| format!("running migration {name}"))?;
        journal::write_done(ctx.config_dir, name)
            .with_context(|| format!("journaling completion of {name}"))?;
        log::info!(
            "applied {} (archived {} paths to {})",
            report.name,
            report.archived.len(),
            archive_dir.display()
        );
        reports.push(report);
    }

    Ok(reports)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct RecordingFileMigration {
        name: &'static str,
        applies_response: bool,
        calls: Mutex<Vec<PathBuf>>,
    }

    impl FileMigration for RecordingFileMigration {
        fn name(&self) -> &'static str {
            self.name
        }

        fn applies(&self, _config_dir: &Path) -> Result<bool> {
            Ok(self.applies_response)
        }

        fn migrate(&self, config_dir: &Path, _archive_dir: &Path) -> Result<MigrationReport> {
            self.calls.lock().unwrap().push(config_dir.to_path_buf());
            Ok(MigrationReport {
                name: self.name.to_string(),
                archived: vec![],
            })
        }
    }

    struct RecordingCloudMigration {
        name: &'static str,
        applies_response: bool,
        order_log: std::sync::Arc<Mutex<Vec<&'static str>>>,
    }

    #[async_trait::async_trait]
    impl CloudMigration for RecordingCloudMigration {
        fn name(&self) -> &'static str {
            self.name
        }

        async fn applies(&self, _ctx: &MigrationContext<'_>) -> Result<bool> {
            Ok(self.applies_response)
        }

        async fn migrate(
            &self,
            _ctx: &MigrationContext<'_>,
            _archive_dir: &Path,
            _profile_mutation: &dyn ProfileMutationBoundary,
        ) -> Result<MigrationReport> {
            self.order_log.lock().unwrap().push(self.name);
            Ok(MigrationReport {
                name: self.name.to_string(),
                archived: vec![],
            })
        }
    }

    fn ctx_for(dir: &Path) -> MigrationContext<'_> {
        MigrationContext {
            config_dir: dir,
            github_token: None,
            http: None,
        }
    }

    #[test]
    fn current_pre_flight_registry_includes_keyremap_delete_alias_migration() {
        assert!(PreFlightRegistry::current()
            .names()
            .contains(&"v3.20-to-v3.21-keyremap-delete-alias"));
    }

    #[test]
    fn pre_flight_runs_registered_migrations_in_order_and_journals_each() {
        let dir = tempfile::tempdir().unwrap();
        let order_log = std::sync::Arc::new(Mutex::new(Vec::<&'static str>::new()));

        struct OrderedFm {
            name: &'static str,
            log: std::sync::Arc<Mutex<Vec<&'static str>>>,
        }
        impl FileMigration for OrderedFm {
            fn name(&self) -> &'static str {
                self.name
            }
            fn applies(&self, _: &Path) -> Result<bool> {
                Ok(true)
            }
            fn migrate(&self, _: &Path, _: &Path) -> Result<MigrationReport> {
                self.log.lock().unwrap().push(self.name);
                Ok(MigrationReport {
                    name: self.name.to_string(),
                    archived: vec![],
                })
            }
        }

        let mut registry = PreFlightRegistry::new();
        registry.register(Box::new(OrderedFm {
            name: "first",
            log: order_log.clone(),
        }));
        registry.register(Box::new(OrderedFm {
            name: "second",
            log: order_log.clone(),
        }));

        let reports = run_pre_flight_with(dir.path(), &registry).unwrap();

        assert_eq!(reports.len(), 2);
        assert_eq!(*order_log.lock().unwrap(), vec!["first", "second"]);
        assert!(journal::is_done(dir.path(), "first"));
        assert!(journal::is_done(dir.path(), "second"));
    }

    #[test]
    fn pre_flight_skips_already_journaled_migration() {
        let dir = tempfile::tempdir().unwrap();
        let migration = RecordingFileMigration {
            name: "already-done",
            applies_response: true,
            calls: Mutex::new(vec![]),
        };

        journal::write_done(dir.path(), "already-done").unwrap();

        let mut registry = PreFlightRegistry::new();
        registry.register(Box::new(migration));

        let reports = run_pre_flight_with(dir.path(), &registry).unwrap();

        assert!(reports.is_empty(), "journaled migration must be skipped");
    }

    #[test]
    fn pre_flight_skips_migration_that_does_not_apply() {
        let dir = tempfile::tempdir().unwrap();
        let migration = RecordingFileMigration {
            name: "skip-me",
            applies_response: false,
            calls: Mutex::new(vec![]),
        };
        let mut registry = PreFlightRegistry::new();
        registry.register(Box::new(migration));

        let reports = run_pre_flight_with(dir.path(), &registry).unwrap();

        assert!(reports.is_empty());
        assert!(!journal::is_done(dir.path(), "skip-me"));
    }

    #[tokio::test]
    async fn post_auth_runs_registered_cloud_migrations_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let order_log = std::sync::Arc::new(Mutex::new(Vec::<&'static str>::new()));

        let mut registry = PostAuthRegistry::new();
        registry.register(Box::new(RecordingCloudMigration {
            name: "cloud-a",
            applies_response: true,
            order_log: order_log.clone(),
        }));
        registry.register(Box::new(RecordingCloudMigration {
            name: "cloud-b",
            applies_response: true,
            order_log: order_log.clone(),
        }));

        let ctx = ctx_for(dir.path());

        let reports = run_post_auth_with(&ctx, &registry).await.unwrap();

        assert_eq!(reports.len(), 2);
        assert_eq!(*order_log.lock().unwrap(), vec!["cloud-a", "cloud-b"]);
        assert!(journal::is_done(dir.path(), "cloud-a"));
        assert!(journal::is_done(dir.path(), "cloud-b"));
    }
}
