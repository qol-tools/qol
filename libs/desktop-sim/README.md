<div align="center">

# QoL Desktop Sim

A simulated desktop that tests focus code under every order of events.

</div>

## Quick start

```toml
[dev-dependencies]
qol-desktop-sim.workspace = true
```

## About

Focus code, such as the Alt-Tab pick, runs against a simulated desktop in a plain unit test: time is a counter, and `explore` tries every order in which the other programs' events could arrive. A failing order prints the actors in the order they ran. Each desktop's rules sit behind `DesktopRules`, such as `LinuxX11`.

## License

PolyForm Noncommercial 1.0.0
