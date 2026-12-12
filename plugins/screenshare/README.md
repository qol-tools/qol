<div align="center">

# Screen Share

Share your screen from frames that stay on the graphics card.

</div>

## Quick start

```sh
qol-screenshare doctor
qol-screenshare version
qol-screenshare help
```

## About

- On X11, qol is meant to serve the ScreenCast portal itself and hand apps a monitor's frames over PipeWire without copying them into memory. Apps known to keep those frames on the graphics card start on that path through a start shim in `~/.local/bin`; every other start, and every start while the path is off, is left as it is.
- On Wayland the desktop provides screen frames, so qol only reports.
- The plugin ships on Linux only.
- `doctor` is read-only. It checks the operating system, the session type, the xdg-desktop-portal version, whether another ScreenCast backend is installed, whether the proof of concept's files are still installed, and who provides screen frames and how they arrive.
- `capture`, `pick` and `start` are the commands the daemon, the portal and the start shims run. They are not built yet and exit 1.

## License

PolyForm Noncommercial 1.0.0
