<div align="center">

# QoL Tray

A system tray daemon for running desktop behavior plugins.

</div>

## Quick start

```bash
cargo setup
qol install
```

Run `qol-tray`, open Settings from its tray icon, and install plugins on the Plugins page.

## About

Plugins are standalone Rust binaries, one process each; qol-tray discovers, configures, and launches them. The dev CLI is documented in [docs/qol-commands.md](docs/qol-commands.md).

## License

PolyForm Noncommercial 1.0.0
