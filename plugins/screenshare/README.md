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
- `capture`, `pick` and `start` are the commands the daemon, the portal and the start shims run. The daemon serves the ScreenCast portal itself and asks with `pick` which monitor to share, so every share shows the picker on the active monitor.
- While the daemon holds the path it writes one start shim per known app, today `~/.local/bin/discord`, and only where no file is. `start` adds the app's start environment only while the daemon holds its lock and the path is claimed; otherwise, and when the plugin is gone, the shim starts the real program unchanged. A file there that qol did not write is left alone and named in a notification.
- An app that was already running when the path was claimed gets one notification per running copy, never in the first two minutes after login. Two failed shares in a row switch the path off until the next login, with one notification.

## License

PolyForm Noncommercial 1.0.0
