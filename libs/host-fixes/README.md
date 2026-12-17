<div align="center">

# QoL Host Fixes

Host fixes that qol detects, applies when asked and can undo.

</div>

## Quick start

```toml
[dependencies]
qol-host-fixes.workspace = true
```

## About

Each fix first reports what it found and whether it can fix it, and changes nothing until asked. A fix that needs root asks through the system's password prompt, and each records what it changed so it can be undone. The crate also keeps each computer's choice between Portable and Resident mode.

## License

PolyForm Noncommercial 1.0.0
