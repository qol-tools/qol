<div align="center">

# Image Viewer

A resident picture viewer for [QoL Tray](../../apps/tray).

</div>

## Quick start

```bash
qol-image-viewer view ~/Pictures/cat.png
```

The first picture starts the viewer's resident process, so later pictures show up quickly in the same window.

## About

Image Viewer shows one picture at a time in a single window. The picture is fitted to the window, centered, and set on a ground a shade darker than the window; pictures with see-through parts show a checkerboard behind them. The title bar reads `<file name> - Image Viewer`, and the hint bar at the bottom lists the keys and shows the picture's place in its folder (`3 of 24`) and the zoom.

[Explorer](../explorer) opens a picture here with the picture's folder as the list to step through, on the monitor Explorer is on. `qol-image-viewer view <path>` does the same from a terminal: it sends the picture and the other pictures of its folder, sorted by file name, to the viewer through qol-tray, so qol-tray must be running. Opening another picture while the window is up reuses the window, which comes back where you left it at the size you left it.

The viewer opens PNG, JPEG, GIF, WebP, BMP, TIFF, ICO, TGA and QOI files, turns pictures to the orientation their file records, and shows pictures wider or taller than 8192 pixels at a reduced size while keeping their real size for the zoom. The picture next to the shown one, on each side, is decoded ahead of time so stepping is immediate. A picture that cannot be read shows a short message in the picture area, and stepping keeps working.

The viewer has no global hotkey of its own, because it always needs a picture to show; its keys and the mouse wheel are set on its settings page.

## Keys

These are the default keys. Each one can be changed on the settings page.

| Key | Does |
| --- | --- |
| Left, Page Up | Previous picture, stopping at the first |
| Right, Page Down | Next picture, stopping at the last |
| `+`, `=` | Zoom in on the middle of the window |
| `-` | Zoom out from the middle of the window |
| `0` | Switch between fit and 100% |
| Esc | Close the window |

Stepping returns to fit. The zoom reads `fit · 12%` while a large picture is shrunk to the window and `100%` or another percentage otherwise. The hint bar names the first key of each command, and the wheel that zooms or steps.

## Mouse

| Mouse | Does by default |
| --- | --- |
| Wheel | Scrolls a picture that is taller or wider than the window; over a picture that fits it does nothing |
| Ctrl+wheel (Cmd+wheel on macOS) | Zooms in and out, keeping the spot under the pointer in place |
| Shift+wheel | Scrolls sideways |
| Drag | Moves a picture that is larger than the window |

Each of the three wheels can instead scroll, scroll sideways, zoom at the pointer, step to the previous and next picture, or do nothing. The wheel with Alt held, or with Ctrl and Shift held together, does nothing.

## Settings

Open the page from qol-tray's settings, the launcher's `Image Viewer Settings` entry, or `qol-image-viewer settings`. A change reaches an open viewer window at once; a change to the system title bar shows the next time a picture opens.

| Setting | Default |
| --- | --- |
| Previous picture | `Left`, `PageUp` |
| Next picture | `Right`, `PageDown` |
| Zoom in | `Plus`, `=` |
| Zoom out | `-` |
| Fit or 100% | `0` |
| Close | `Escape` |
| Wheel | Scroll |
| Ctrl+wheel | Zoom at the pointer |
| Shift+wheel | Scroll sideways |
| System title bar | On |

A key is written as a name with its modifiers in front, such as `Left`, `PageDown`, `F5`, `a`, `0`, `Ctrl+Left` or `Ctrl+Shift+Right`; `+` is written `Plus`. A name the viewer cannot read does nothing, and `doctor` lists it.

## Commands

```text
qol-image-viewer view <path>
qol-image-viewer settings
qol-image-viewer doctor
qol-image-viewer help [command]
```

`doctor` checks that the platform is declared by the plugin, that the settings can be read and every key name in them means a key, and that qol-tray's access token is readable, which `view` needs. `help view` lists the exit codes.

## License

PolyForm Noncommercial 1.0.0
