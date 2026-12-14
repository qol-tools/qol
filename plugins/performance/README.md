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

- On X11, qol is meant to serve the ScreenCast portal itself and hand apps a monitor's or a single window's frames over PipeWire without copying them into memory. A shared window sends only its own pixels, so windows over it never show. Apps qol has seen run that keep those frames on the graphics card start on that path through a start shim in `~/.local/bin`; every other start, and every start while the path is off, is left as it is.
- On Wayland the desktop provides screen frames, so qol only reports.
- qol finds the apps that can run faster by looking at what runs, never from a list. A running app qualifies when its program sits in an Electron or Chromium app folder, recognised from the files in it: `resources/app.asar` or a `resources/app/` folder together with `chrome_100_percent.pak` or `resources.pak`. Its name comes from the desktop entry that starts it, found in `~/.local/share/applications`, `/usr/local/share/applications` and `/usr/share/applications`: the entry whose `Exec` program resolves to the same folder, or else whose `StartupWMClass` or file name matches the program's file name, ignoring case. That is how Discord, whose `/usr/bin/discord` is a script that starts `~/.config/discord/<version>/Discord`, is found. An app with no desktop entry is not listed.
- qol remembers every app it has seen, in a small file in its data folder, so the row stays after the app quits. An app whose desktop entry is gone drops out, unless its faster path is still on, so it can be turned off.
- Open **Performance → Screen sharing → Detected apps** to see the apps. Press Enter, Return or Space on an app, or click its row, to review the change. Escape cancels it. Turning GPU screen capture on or off asks for your password. QoL restarts the app if it has a window open with the previous capture setting, which ends any active call. An app running only in the tray is left alone and switches the next time it starts. On Linux the change moves the app's system launcher aside with `dpkg-divert` and puts a small launcher in its place, so every start takes the faster path, and it refuses, with its reason on the row, when the app is not a package install, another diversion exists, or the system folder is read-only. If qol is uninstalled the launcher starts the real app unchanged. Turning it off gives the app back its usual start and never removes a launcher someone else changed.
- On Linux, Performance checks that its executable belongs to you, is runnable and cannot be written by other users. If the launcher would skip it, the app row explains the problem and Performance will not prompt for a password or restart the app to enable capture.
- When an app starts without GPU capture, the suggestion opens Performance settings. If capture is already enabled, the notice says the app started without GPU capture and suggests reopening it from the usual launcher. Turn off **Suggest GPU screen capture** to stop these notices.
- The plugin ships on Linux only.
- `doctor` is read-only. It checks the operating system, the session type, the xdg-desktop-portal version, whether another ScreenCast backend is installed, whether the proof of concept's files are still installed, who provides screen frames and how they arrive, and whether a system launcher qol changed was changed again or cannot be changed (`system_launchers`).
- `start <command> --real <path> -- <args>` runs the renamed launcher and sets `QOL_PERFORMANCE_PATHS` when GPU capture is available. Some apps clear their environment during startup. To recognize those launches, qol also keeps the command name and capture paths in the session runtime folder, keyed by process ID and start time. It discards stale records on the next captured launch.
- The daemon serves the ScreenCast portal and uses `pick` to show the picker on the active monitor. It offers screens, open windows or both, as the app asks: Discord's **Share a screen** shows screens and **Share a window** shows open windows.
- While the daemon holds the GPU capture path, it creates a launcher in `~/.local/bin` for each enabled app. Turning an app off removes its QoL launcher. Each launch checks that the app is still enabled and the daemon still holds the path before adding the capture environment. A file there that qol did not write is left alone and named in a notification.
- An app that was already running when the path was claimed gets one notification per running copy, never in the first two minutes after login. Two failed shares in a row switch the path off until the next login, with one notification.

## License

PolyForm Noncommercial 1.0.0
