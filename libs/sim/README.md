<div align="center">

# QoL Sim

Simulation test primitives: a clock that is a counter, and every order of steps.

</div>

## Quick start

```toml
[dependencies]
qol-sim.workspace = true
```

## About

Code that waits takes a `Clock` instead of reading the time or sleeping itself. Production passes `SystemClock`; a test passes `SimClock`, where a sleep only adds to a counter, so a wait of minutes runs in microseconds at the production constants and the test can assert the exact timeline. A simulation that passes its limit of simulated time fails instead of hanging. `explore` runs an `Explorable` scenario under every order of its actors and names the order that reached each end. [QoL Desktop Sim](../desktop-sim) builds the simulated desktop on these.

## License

PolyForm Noncommercial 1.0.0
