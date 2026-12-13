<div align="center">

# Performance

Share your screen from frames that stay on the graphics card.

</div>

## Quick start

```sh
qol-performance doctor
qol-performance settings
qol-performance version
qol-performance help
```

## About

- On X11, qol is meant to serve the ScreenCast portal itself and hand apps a monitor's frames over PipeWire without copying them into memory. Apps known to keep those frames on the graphics card start on that path through a start shim in `~/.local/bin`; every other start, and every start while the path is off, is left as it is.
- On Wayland the desktop provides screen frames, so qol only reports.
- Performance settings lists the apps that can run faster, today Discord, Slack, Google Chrome and Chromium, each with a Turn on or Turn off button. Discord is the one qol has tested; the others are listed but never raise a notice.
- Turning an app on first shows a notice that lists exactly what changes, says that qol asks for your password once and that a running copy of the app restarts, so a call in it ends. Nothing is touched until you click it; dismissing it leaves the app as it is. On Linux the change moves the app's system launcher aside with `dpkg-divert` and puts a small launcher in its place, so every start takes the faster path, and it refuses when the app is not a package install, another diversion exists, or the system folder is read-only. If qol is uninstalled the launcher starts the real app unchanged. Turn off gives the app back its usual start and never removes a launcher someone else changed.
- When a tested app starts without the faster path while qol holds the capture path, one notice per copy says "<App> can run much faster" and clicking it opens Performance settings. If the path is already on and the copy started before it, the notice says to restart the app. A copy that quits swaps its notice for a short one. The "Tell me when an app can run faster" switch turns these notices off, and takes effect at once.
- The plugin ships on Linux only.
- `doctor` is read-only. It checks the operating system, the session type, the xdg-desktop-portal version, whether another ScreenCast backend is installed, whether the proof of concept's files are still installed, who provides screen frames and how they arrive, and whether a system launcher qol changed was changed again or cannot be changed (`system_launchers`).
- `capture`, `pick` and `start` are the commands the daemon, the portal, the start shims and the system launchers run. `start <command> --real <path> -- <args>` runs the program at `<path>` instead of searching PATH, which is how the system launcher reaches the renamed real launcher, and marks the copy it starts with `QOL_PERFORMANCE_PATHS`. The daemon serves the ScreenCast portal itself and asks with `pick` which monitor to share, so every share shows the picker on the active monitor.
- While the daemon holds the path it writes one start shim per known app, today `~/.local/bin/discord`, and only where no file is. `start` adds the app's start environment only while the daemon holds its lock and the path is claimed; otherwise, and when the plugin is gone, the shim starts the real program unchanged. A file there that qol did not write is left alone and named in a notification.
- An app that was already running when the path was claimed gets one notification per running copy, never in the first two minutes after login. Two failed shares in a row switch the path off until the next login, with one notification.

## License

PolyForm Noncommercial 1.0.0
