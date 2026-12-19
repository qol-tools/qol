<div align="center">

# Explorer

A keyboard-first file explorer, for [QoL Tray](../../apps/tray).

</div>

## Quick start

Install from the [QoL Tray](../../apps/tray) plugin store.

## About

`qol-explorer open` opens the window in the folder it was last closed in, on the same file. It opens on the home folder when no window was closed before, when that folder is gone, or when the setting "Open where it was last closed", which is on by default, is off. `qol-explorer open <path>` opens it on that folder whatever the setting says. Each window is titled by the folder it shows, as `<folder> - Explorer`.

Explorer's settings row "Use instead of" (the system's file manager) makes Explorer open folders for the whole system and also takes Super+E from the desktop, so Super+E runs `qol-explorer open`. On Cinnamon and GNOME under X11 the desktop gets Super+E back when qol stops; the XF86Explorer key stays with the desktop, which opens the home folder in Explorer while the row is on.

The list follows the folder on disk, so files that appear, change or vanish show up while the window is open, and a folder that is renamed or removed, or sits under one that is, says it no longer exists. Folders on proc, sys and the other kernel filesystems send no change events, so they are read again every two seconds. Folder rows count their items, leaving out hidden ones until Ctrl+H shows them, and the counts of the rows around the screen follow changes inside those folders. A link shows the size of what it points to and follows changes to it.

The Kind column reads Folder, File, Link, Pipe, Socket, Device or Broken link, the last for a link whose target is gone or loops. Pipes, sockets, devices, broken links and files on the kernel filesystems show no size, since the size they report is not their content.

Pictures and videos show a preview instead of their icon: a frame as wide as the icon cell, with a play mark on videos, and a small square in the list rows. Explorer reuses the previews other file managers already made, and makes missing ones with the thumbnailers installed on the system (ffmpegthumbnailer for videos, for example), keeping those in qol's cache folder. Each thumbnailer runs in a bubblewrap sandbox with no network, no home folder and only its own file to read, so a crafted file cannot reach the rest of the system; without bwrap installed, only previews other file managers already made show. A thumbnailer installed outside /usr (in /opt or the home folder, for example) is skipped, since the sandbox cannot see it. A file with no thumbnailer for its type keeps its icon. `qol-explorer thumbnail <file>` prints the path of a file's preview, 256 px with `--large`. Linux only for now.

Explorer remembers the row or icon size, whether hidden entries show and how the folder is sorted, and opens with them next time on every machine your profile syncs to. All of them are also on Explorer's settings page; a change there applies the next time Explorer opens. Drag any edge or corner to resize the window, down to 640 by 400, and it reopens where you left it at the size you left it. If Explorer is open when the tray restarts, it opens again afterwards. A wider window gives the sidebar and the Name column more room, up to a limit, so Kind and Size stay close to the names.

## Keep Explorer ready

The setting "Keep Explorer ready" (on by default, kept per machine) makes new windows open at once.
qol-tray always runs a small Explorer daemon that takes every request to open a window and holds no window itself.
With the setting on, the daemon keeps one Explorer loaded in the background from the moment qol-tray starts, and that Explorer opens every window, which saves the time a new process takes to start its graphics; it holds about 160 MB of memory while no window is open.
With it off, the daemon starts a separate Explorer process for each window, as Explorer does on its own, which frees that memory and takes about half a second for each window.
Closing a window never ends that Explorer, and turning the setting off lets it end once its last window is closed, while new windows start their own process meanwhile.
If the kept loaded Explorer ends unexpectedly, the daemon starts it again; until it is ready, windows open in their own process.
`qol-explorer open` run from a terminal or by another program asks the daemon first when the setting is on, and opens the window itself when no daemon answers.
When qol-tray stops, every Explorer window closes with it, kept ready or not.
`qol-explorer doctor` says whether the daemon answers while the setting is on.

Picks stay picked when you move to another folder, and the note beside the crumbs says how many sit in other folders. Enter opens a file in its default app, or tells you in a notification that no app could open it.

What just happened shows as a qol notification card, or through the system's notifications when Explorer runs without qol: a copy or move that arrived or changed nothing, items moved to the trash or deleted for good, an undo or redo, and every failure. Messages of the same kind update one card, so ten Ctrl+Z presses do not stack ten, and a problem is never pushed off screen by a later success. Explorer shows a failure in its own window, beside the crumbs, only when nothing else could show it. What is still going on stays beside the crumbs: the progress of a running copy or move, the line for a running undo, the count of items and picks, and what you hold for a paste.

A move to another drive copies first and removes the original only once the copy is saved and checked; when the drive cannot confirm the copy, or the copy cannot be checked, the original stays and the notification says why. A half-finished copy that cannot be cleaned up after a failure is named in the notification.

Closing Explorer stops a copy or move that is still running.
The half-finished copy is removed, everything that did not arrive stays where it was, and a notification says that the copy or move stopped.
Copies and moves that were still waiting for their turn never start, and the notification counts them.
A copy that cannot stop within three seconds is cut off, and the notification then says that a hidden half-finished copy may be left in the folder it was going to.
An undo, a redo, a move to the trash or a delete that is still running gets the same three seconds, and one that is cut off is named in a notification that says it may be only partly done.
While the window is minimized or on another workspace, a running copy or move still finishes, the ones waiting still start, and each notification still comes.

Explorer never moves a folder to the trash, and never deletes one, while another drive is mounted inside it.
It never copies or moves such a folder either, since a move that has to copy would copy the mounted drive and then remove its files.
It never deletes the top folder of a drive either.
The notification names where the drive is mounted, and nothing on that drive is touched.
On Linux Explorer reads the system's list of mounted drives for this, which also covers a folder mounted a second time somewhere else.
On macOS and Windows, and on Linux when that list cannot be read, it compares the drive of every folder inside instead.
A folder it cannot check either way is left alone, and the notification says so.

## Activity

Explorer keeps a history of what its windows did, so a problem can be traced back after the window is gone.
An entry is added when a window enters a folder, saying how (opened, a key, a click, a menu, the path field, a pin, a drive, a crumb, back, forward or up), and when a copy, cut, paste, drop, duplicate, move to the trash, delete, rename, new folder, new file, undo or redo ends, with how it ended (done, partly done, failed, stopped or cancelled) and how many items it covered.
Each entry also holds the time, the window's process id, the window's number within that process and the full path of the folder; `qol-explorer activity` shows the two as `pid:window`, and entries saved before windows were numbered show the process id alone.
A window also adds an entry once it is shown, with the milliseconds from Explorer starting to the app being ready, the window being made, the folder being listed, the first draw and the window showing, so a slow open can be traced to its step.
A window that the kept ready Explorer opens counts from the moment it was asked for, has no app ready step, and its entry says kept ready.
The history is the file `activity.jsonl` in Explorer's data folder (`~/.local/share/qol-tray/qol-explorer/` on Linux), readable by your user only, one JSON object per line.
It keeps the newest 2000 entries and at most 512 KiB, dropping the oldest first.
`qol-explorer activity` prints the newest 50 entries, oldest first, and `qol-explorer activity <count>` prints that many; `--json` prints them as saved.

## Pinned folders

Pinned folders lead the sidebar. A new install pins Home, Desktop, Documents, Downloads, Music, Pictures and Videos, and any of them can be unpinned, renamed and reordered.

Ctrl+D pins the folder you are in, or unpins it. Drag a folder between two pins, or above or below them, to pin it there: the folder turns into a floating pin row, the pins below make room and a tag under the pointer says where it lands, such as "pin 5th". Dropping a folder onto a pin itself still moves it into that folder, and the tag says "move into Documents". Right-click a pin, or press the ⋯ on the pin you are in, to unpin, move or rename it, or to open the sidebar settings. The ⋯ at the end of the title band pins the folder you are in, edits the path, shows or hides hidden files and opens Explorer's settings. Right-clicking empty space in the sidebar or the title band opens the same menu.

A usual folder such as Desktop or Music that is missing is hidden until it exists. Any other pinned folder that is not there, such as one on a drive that is unplugged, shows "not connected" until it comes back.
The sidebar reads the drives and the pinned folders again every time you come back to the Explorer window, so a drive you plugged in or took out shows there.

In Explorer's settings, Sidebar > Pinned folders reorders the pins from the keyboard. Enter or a click picks a pin up, Up and Down carry it, Enter puts it down and Esc puts it back. Ctrl+Up and Ctrl+Down carry it while Ctrl is held and put it down when Ctrl is released.

## Keys

| Key | Does |
| --- | --- |
| Up, Down | Move the cursor one row |
| Page Up, Page Down | Move the cursor one page |
| Home, End | Move the cursor to the first or last row |
| Shift with any of those | Pick the rows from where the range started to the cursor, so moving back shrinks it |
| Click | Move the cursor to the row; with Shift pick the rows from the cursor to it, with Ctrl add it to the picks; a double click opens it |
| Enter | Open the folder or file under the cursor |
| Shift+Enter | Choose the app to open the file under the cursor with, the default first; with picks of the same type it opens them all. Linux only for now |
| Backspace, Alt+Up | Go to the parent folder, cursor on the folder you left |
| Alt+Left, Alt+Right | Back and forward |
| Space | Pick or unpick the row under the cursor, or add a space to the letters typed when a name goes on with one |
| Ctrl+A | Pick every row |
| Esc | Drop the picks, a cut and a failure Explorer had to show in its own window; while dragging, cancel the drag; while drawing a selection box, put the picks back as they were |
| Ctrl+C, Ctrl+X | Copy or cut the picks, or the row under the cursor when nothing is picked; cut rows fade until they are pasted |
| Ctrl+V | Paste into the folder you clicked, reached with the keys or picked on its own; otherwise, as right after opening a folder or with several rows picked, into the folder you are in. A folder you cut or copied is never the target, and the note beside the crumbs names the folder when it is not the one you are in |
| Delete | Move the picks, or the row under the cursor, to the trash |
| Shift+Delete | Delete the picks, or the row under the cursor, for good once you type delete in the sheet that asks, since the trash cannot bring them back; Enter alone never confirms it |
| Ctrl+Alt+N | Make an empty file named New file, then rename it |
| Ctrl+Shift+D | Copy the picks, or the row under the cursor, beside themselves as `name copy.ext`, then `name copy 2.ext` |
| F2 | Rename the row under the cursor, with the name before its extension selected |
| Ctrl+Shift+N | Make a new folder and rename it |
| Ctrl+Shift+T | Open your terminal in the folder you are in |
| Ctrl+Shift+C | Copy the full path of each pick, or of the row under the cursor, one per line |
| Ctrl+Z | Undo your last step in this window, one step per press: a copy, duplicate, move, rename, move to trash, new file or new folder |
| Ctrl+Shift+Z, Ctrl+Y | Redo the step you last undid, one step per press; doing anything new clears what could be redone |
| Ctrl+J | Show or hide today's moves, with a row for every undo and redo |
| Menu key, Shift+F10 | Open the row menu at the cursor row; with other rows picked it acts on them all, otherwise it picks the cursor row first |
| Alt+Enter | Show or hide properties for the row under the cursor, or a count and total size for the picks: kind, path, size (a folder's total is counted in the background), dates (a time outside the years 1 to 9999 reads "Not a real date"), permissions and owner on Linux and macOS or attributes on Windows, the link target, and a preview of png, jpg, gif, webp and svg images; Escape also closes it |
| Ctrl+H | Show or hide hidden entries, also while editing the path; hiding them drops their picks |
| Ctrl+Alt+1 to Ctrl+Alt+4 | Sort by name, size, date modified or kind; pressing the one you are already sorted by flips ascending and descending. Folders stay first, and the folder's menu marks the active sort |
| Ctrl+F | Open a filter field beside the crumbs that narrows the list to names containing what you type, ignoring case and accents; Up, Down, Page Up, Page Down and Enter still work the list, Esc clears the filter and closes it, and the note says how many entries it hides. Moving to another folder closes it, and picks the filter hides are dropped |
| Ctrl+D | Pin the folder you are in, or unpin it |
| Ctrl+, | Open Explorer's settings |
| Ctrl+G | Edit the path, selected so typing replaces it; Up and Down cycle through the suggested folders, Tab completes one, Enter or a click goes there |
| Ctrl+C, Ctrl+X, Ctrl+V | In the path, filter and rename fields, copy, cut and paste text through the system clipboard |
| Ctrl+Z, Ctrl+Shift+Z, Ctrl+Y | In those fields, undo a typed word, paste or cut, and redo it |
| Ctrl+= or Ctrl++, Ctrl+- | Make the rows or icons one size bigger or smaller; the slider in the title bar does the same |
| Ctrl+1 to Ctrl+5 | Pick a size: compact, list, roomy, icons, big icons |
| Ctrl+wheel | Step the size up or down |
| Left, Right | In the icon sizes, move the cursor one icon; Up and Down move a whole row |
| Letters | Jump to the first name that starts with what you typed; a plain letter also matches its accented forms, an accented one only itself, and a letter that matches nothing is left out |

Holding a key down repeats moving, going up or back and typing, but a key that opens, launches, pastes, creates, renames, duplicates, trashes, deletes, undoes, redoes or toggles something runs once per press.

The rows drawn selected are always the rows an action acts on: the picks, or the cursor row when nothing is picked. A click on empty space clears both, so nothing looks selected and nothing is acted on until a click, an arrow key or a typed letter chooses a row again. While the window is not focused, or the folder or pin menu is open, they keep a faint wash instead.

Right-click a row or icon to pick it and open a menu with Open, Cut, Copy, Paste, Rename, Move to trash, New folder, Undo and Redo, each showing its key. Undo and Redo name the step they act on, as in Undo copy or Redo move, and are greyed when there is nothing to undo or redo. Right-clicking a row that is already picked keeps the picks, so the menu acts on all of them; Rename needs a single row and Paste needs something cut or copied. Paste on a folder pastes into it, unless other rows are picked with it. Right-click on empty space in the list, including the blank part of a row past its name and details, for Paste, which pastes into the folder you are in, New folder, Undo and Redo above the folder lines (pin, go to a path, hidden files, settings). Up and Down move through a menu, Enter runs the line and any other key closes it.

Press anywhere in the list and move at once to draw a selection box: every row or icon it touches is picked while you drag, Ctrl or Shift keeps the picks you had, Esc puts them back, and the list scrolls when you pull past its top or bottom edge. A click on empty space drops the picks. Press a row and hold still for half a second and a circle grows beside the pointer, then the files lift and you can drag them. Drag rows onto a folder, a place in the sidebar or a folder in the path to move them there; hold Ctrl to copy instead. Rows dragged to another drive, and files dropped in from another app, are copied. The target says "move here" or "copy here", or "no room" or "copy only" when the drive is too full or the files cannot be removed from where they are.

When a paste or a drop meets a name that is already there, file or folder, a sheet asks first and nothing moves until you apply it. Left and Right choose Keep this, Replace or Keep both for a file, or Keep this, Merge or Keep both for a folder, with Shift for every row; Up and Down move between rows; Enter applies and Esc cancels. A folder starts on Keep both, which puts it beside the one already there with (2) after its name, as in hello (2). Merge puts its contents into the folder that is there instead, and the files inside that differ get rows of their own, faded until you choose Merge. A replaced file goes to the trash.
When two of the items you paste or drop share a name, both arrive and the later one gets (2) after its name, so one never replaces or merges into the other.
Names that differ only by case, such as Report.txt and report.txt, count as one name on a drive that ignores case.
A name that gets taken after the paste or drop started is never replaced either, so the item stays where it was and a notification says that the name is already there. A file you chose to replace that changed after the sheet showed it is left alone too, and the notification says so.

Undo never replaces or deletes anything. What it takes away goes to the trash, and an empty new folder is removed. A copy goes only while it and its original are unchanged; anything that changed since stays where it is, and the notification says so. When the name an item goes back to is taken, the same sheet asks with only Keep this, which leaves the item where it is, and Keep both, which puts it back with (2) after its name; Keep both is chosen to start with, and Esc leaves the step for the next Ctrl+Z. A step that changed nothing, such as Keep this, and Delete permanently say so and touch nothing. While a copy, move, trash or delete runs in any Explorer window, Ctrl+Z says so and does nothing, and Esc stops an undo or redo that runs. Ctrl+Shift+Z or Ctrl+Y redoes the step you last undid: it puts back what the undo took away, asks the same sheet when a name is taken, and waits for a running copy, move, trash or delete in the same way. Undo and redo report in a notification and name the key that reverses them, and each adds a row to today's moves, so a notification that fades is never the only record.

## License

PolyForm Noncommercial 1.0.0
