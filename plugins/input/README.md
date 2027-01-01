<div align="center">

# Input

Set how the mouse, touchpad and keyboard respond.

</div>

## Quick start

```sh
qol-input status
qol-input set pointer-speed 60
qol-input set acceleration off
qol-input set tap-to-click on
qol-input set repeat-delay 300
qol-input toggle-touchpad
qol-input doctor
```

Input works from a terminal on its own. qol-tray is one way to use it, not a requirement.

It changes the desktop's own settings, so the desktop's settings app shows the same values. On Linux it works on Cinnamon and GNOME.

When qol is not set to stay on this computer, Input saves each setting before its first change and puts it back when qol-tray exits, or when qol next starts if it did not exit cleanly.

On Windows:

- The touchpad rows need Windows 11 24H2 or later and a Precision Touchpad.
- Turning the touchpad on or off presses Windows' own touchpad shortcut, Ctrl + Win + F24.
- A mouse has no natural scrolling setting.
- Pointer and touchpad speed move in steps of 5%, the repeat delay is 250, 500, 750 or 1000 ms, and keys repeat 3 to 30 times a second. In the settings panel, a value in between snaps to the nearest one.

On macOS:

- Changes apply at once, through the same preferences System Settings writes.
- The touchpad cannot be turned off, and a mouse has no button swap setting.
- Natural scrolling is one setting for the mouse and the touchpad, so changing either row changes both.
- The repeat delay moves in steps of 50 ms, and keys repeat 2, 3, 4, 5, 6, 10, 12, 15, 20 or 30 times a second. In the settings panel, a value in between snaps to the nearest one.

## Multiple cursors on Linux

Open Input in the qol settings, choose Mouse and turn on "A cursor for each mouse". A mouse gets its cursor once it moves, and gets it back when you plug it in again. Open the row for its options, which you can set before you turn it on too. Your mice lists which mouse moves which cursor; a mouse is listed once it has moved. Choose the mouse you use on the desktop there to give it the main cursor, the one your typing follows, so a game can have the other. A click with an added cursor moves your typing to the window under it, except to a fullscreen one, so a game never takes it. Turn off "Clicks take the keyboard" to keep your typing where it is on every click. Choose a mouse in the list to set the colour and size of the dot beside its cursor; the mouse keeps them. The choice is kept until you turn it off. `qol-input cursors on`, `qol-input main-mouse "<name>"`, `qol-input cursor-dot-color "<name>" "#ffffff"`, `qol-input cursor-dot-size "<name>" 16` and `qol-input cursor-focus off` do the same from a terminal.

While you drag or resize a window with one mouse, the other cursors keep their look and their moves do not reach that window. When an added mouse drags, the primary cursor waits where it was until you let go.

To pick the mice by hand, or without qol-tray, use a session in a terminal. On a native X11 desktop with XInput 2.1, Shape 1.1, X-Resource 1.2, XFixes 2 and RandR 1.5, run `qol-input pointers` to see the current device IDs. Use `--json` for the same inventory with the backend name. IDs can change when devices reconnect.

With two mice on the primary pointer, if the second mouse has device ID 8, run:

```sh
qol-input multi-cursor 8
```

Both cursors keep their normal look, including over text and links. Each one changes only when its own mouse moves, also when both are over the same window. Every cursor carries a small colored dot beside it, blue for the primary mouse and red for device 8. A dot never covers the cursor and stays on the screen: it moves to the other side at the right edge and up at the bottom edge. Pass more IDs separated by spaces for more cursors, each with a dot in its own color; colors repeat after six cursors. Leave at least one mouse or touchpad on the primary pointer. Each cursor can move across all monitors. Shaking a mouse with the OS Themes cursor effect enlarges only its own cursor. The mouse you used last is the cursor in use: screenshot previews, the launcher, Alt Tab, notifications and window actions open where it is. A mouse in a fullscreen game counts only while the game has the keyboard. Screenshots leave out every cursor and dot. Applications differ in how they handle simultaneous clicks, hover and drag. Keyboard assignments stay as they were, and held Ctrl, Shift, Alt and Super keys count for a click with any mouse.

A click with an added mouse raises the window under it and gives it the keyboard, like a click with the primary mouse. A fullscreen window is left out, so you can click in a game while you type elsewhere; click it with the primary mouse to type there. Add `:no-focus` to a device ID to click with that mouse while you keep typing in another window:

```sh
qol-input multi-cursor 8 9:no-focus
```

Apps built on Chromium before version 160, such as Discord and VS Code, stop hearing the keyboard once a cursor is added. While the session runs, Input repeats each key to the focused one, so typing and shortcuts work there too. Added cursors take the keyboard layout as it is when the session starts.

While you hold a button on an added mouse, the application under it follows that mouse, so a game that turns its camera on a held button keeps the cursor where the drag began. The application goes back to the primary mouse a moment after the release.

Press Ctrl+C in the terminal to restore the assignments. Unplugging or reassigning a selected device ends the session. If the process crashes, the extra mouse has no visible cursor until recovery: run `qol-input recover-pointers` on the same display; without a native X11 display it exits with an error. The next multi-cursor session and Input daemon startup also attempt recovery. Recovery skips live sessions and refuses to remove a cursor that has acquired unrelated devices.

Wayland (including Xwayland), macOS and Windows do not have a multi-cursor backend yet.

### Future work

Explore multiseat separately. A seat could group a monitor, mouse, keyboard and audio devices. That design needs decisions about focus, application audio routing, window placement, clipboard sharing, shortcuts and session isolation. Multiple cursors share one desktop and do not assign monitors to devices.

## Settings

- Mouse sets pointer speed, acceleration, swapped buttons, double-click time and natural scrolling.
- On Linux, Mouse also gives each mouse its own cursor, with a dot in the colour and size you choose.
- Touchpad turns the touchpad on or off and sets tap to click, natural scrolling and pointer speed. Its rows read unavailable when no touchpad is connected.
- Keyboard sets how long a held key waits before it repeats, and how fast it repeats.

A setting this computer cannot change reads unavailable, and its row says why in place of its description: on macOS, the touchpad switch and swapped mouse buttons; on Windows, natural scrolling for a mouse; with no touchpad, every touchpad row.

## Hotkeys

- Toggle touchpad turns the touchpad off when it is on, and on when it is off.
- Turn touchpad on and Turn touchpad off set it either way.
- On Linux with X11, Toggle cursor per mouse gives each mouse its own cursor, or puts all mice back on one.
- Toggle typing at added cursor clicks sets whether a click with an added cursor also moves your typing there.
- Both have a Turn on and a Turn off action that set them either way.

## License

[PolyForm Noncommercial 1.0.0](LICENSE)
