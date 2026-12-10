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

There are no settings, and the viewer has no tray entry or hotkey of its own.

## Keys

| Key | Does |
| --- | --- |
| Left, Page Up | Previous picture, stopping at the first |
| Right, Page Down | Next picture, stopping at the last |
| `+`, `=` | Zoom in |
| `-` | Zoom out |
| `0` | Switch between fit and 100% |
| Esc | Close the window |

Stepping returns to fit. Drag the picture to move it when it is larger than the window; zooming centers it again. The zoom reads `fit · 12%` while a large picture is shrunk to the window and `100%` or another percentage otherwise.

## Commands

```text
qol-image-viewer view <path>
qol-image-viewer doctor
qol-image-viewer help [command]
```

`doctor` checks that the platform is declared by the plugin and that qol-tray's access token is readable, which `view` needs. `help view` lists the exit codes.

## License

PolyForm Noncommercial 1.0.0
