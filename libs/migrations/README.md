<div align="center">

# QoL Migrations

On-disk and cloud-stored data migrations between [QoL Tray](../../apps/tray) releases.

</div>

## Quick start

```toml
[dependencies]
qol-migrations.workspace = true
```

```rust
qol_migrations::run_pre_flight(&config_dir)?;

let ctx = qol_migrations::MigrationContext {
    config_dir: &config_dir,
    github_token: Some(&token),
    http: None,
};
qol_migrations::run_post_auth_guarded(&ctx, &boundary).await?;
```

`boundary` is the host's `ProfileMutationBoundary`; `run_post_auth` uses one that runs each mutation directly.

## About

Migration logic lives here and only here, so no feature module ever grows an "if old format do this" branch. The daemon calls one function per boot phase, and every migration stays registered, so an install from any release upgrades in one boot.

How to add a migration is in the `qol-tray:qol-tray-data-migrations` skill. The reasons behind the design and the pitfall guards are in [docs/design.md](./docs/design.md).

## License

PolyForm Noncommercial 1.0.0
