<div align="center">

# QoL Host Session

Host state snapshots that let qol put a computer back exactly as it found it.

</div>

## Quick start

```toml
[dependencies]
qol-host-session.workspace = true
```

## About

Before qol changes a host setting for its own use, it saves what was there. Quitting puts the session's changes back, the next start does it after a crash, and leaving Resident mode puts back the rest. A restore that fails keeps its snapshot for the next try.

## License

PolyForm Noncommercial 1.0.0
