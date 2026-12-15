<div align="center">

# QoL Profile Sync

The engine that syncs a qol profile through GitHub, shared by [QoL Tray](../../apps/tray) and the [QoL CLI](../../tools/cli).

</div>

## Quick start

```toml
[dependencies]
qol-profile-sync.workspace = true
```

## About

qol-tray and `qol sync` both run this engine, so they agree on which profile files sync, how two edits to one settings file merge field by field, and where a conflict's backup goes. A lock lets only one of them sync at a time.

## License

PolyForm Noncommercial 1.0.0
