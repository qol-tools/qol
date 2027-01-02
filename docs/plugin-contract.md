# qol-tray Plugin Contract

The single hub for how a plugin talks to qol-tray: what it declares, how config
reaches it, how actions are dispatched, how its process is spawned and guaranteed
to die, and every other channel between a plugin and the host.

This is a reference, not a tutorial. It cites the source of truth so the facts
stay checkable; line numbers are hints (paths and symbol names are durable). When
in doubt, the code wins - if you find this doc wrong, fix it in the same change.

Related skills (load these for surrounding context): `qol-tray:qol-tray-core`
(plugin contract overview), `qol-project:qol-arch-channels` (which channel to use
when adding a new one), `qol-tray:qol-tray-rust` (host backend), `qol-langs:gpui-conventions`
(gpui), `qol-tray:qol-tray-dev-recompile` (the reload-everything button).
Source ownership and the `ui/` versus `src/ui/` distinction are defined in
[`plugin-layout.md`](plugin-layout.md).

## Contents

1. Mental model and channel inventory
2. Declaration files (`plugin.toml`, `qol-config.toml`, `qol-runtime.toml`)
3. Config delivery at runtime
4. Action dispatch (hotkey / dashboard / launcher to effect)
5. Process lifecycle and ownership (daemon protocol + the host-death watchdog)
6. The platform-state socket
7. The `gpui` capability
8. Other channels (config reload, logging, notifications)
9. Environment variables qol-tray injects
10. Footgun index
11. Recipe: add a hotkey-triggered action

---

## 1. Mental model and channel inventory

A plugin is **a binary plus up to three declaration files** at its repo root.
qol-tray does four things with it:

- **Discovers** it from `plugin.toml` (menu, shortcuts, runtime command, daemon, deps).
- **Configures** it: writes `config.json`, which the plugin reads on startup; renders an editor form from `qol-config.toml`.
- **Dispatches actions** to it: a hotkey, a dashboard click, or a launcher entry all funnel to one executor that either talks to the plugin's daemon socket or spawns `the-binary <argv>`.
- **Owns its lifetime**: spawns, tracks the PID, kills it on reload/exit, and arms a host-death watchdog so the process cannot outlive qol-tray.

Source-of-truth crates: `libs/plugin-api` (manifest schema + validation),
`libs/config` (config + runtime schema, config loader), `libs/plugin-daemon`
(the daemon helper a plugin links), `libs/runtime` (state socket client +
watchdog + wire protocol), `libs/gpui` (gpui plugin building blocks), and
`apps/tray/src/{plugins,hotkeys,runtime,logging}` (the host side).

### Channel inventory

| Channel | Direction | Transport | Source of truth |
|---|---|---|---|
| Config delivery | host to plugin | `config.json` on disk + `QOL_TRAY_PLUGIN_ID` env | `qol-config/src/lib.rs` (`load_plugin_config_from_env`) |
| Config form / query / action | host UI to plugin daemon | HTTP to daemon socket | `plugin_config_handlers/`, `qol-config/src/contract/runtime.rs` |
| Config reload | host to plugin | `reload` daemon action (else daemon restart) | `.../plugin_config_handlers/notify.rs` |
| Action dispatch | host to plugin | daemon socket OR runtime spawn | `apps/tray/src/plugins/action_executor/` |
| Platform state | host to plugin | `QOL_TRAY_STATE_SOCKET` UDS, `get_state` / `subscribe` | `libs/runtime/src/client.rs`, `.../protocol.rs` |
| `set_focus` | plugin to host | state socket, fire-and-forget | `runtime/server/socket/requests.rs` |
| Notification / status push | plugin to host | state socket, `push_notification` / `push_status`; the notification may carry a duration, a replace key and an image | `libs/runtime/src/protocol.rs`, `runtime/server/socket/requests.rs` |
| Lifeline (watchdog) | plugin and host | state socket, held open until EOF | `libs/runtime/src/watchdog.rs` + `requests.rs` |
| Logging | plugin to host | piped stderr/stdout relay | `apps/tray/src/logging/relay.rs` |
| OS notification (fallback) | plugin to OS | `osascript` / `notify-send` / a Windows toast, used by `qol_plugin_daemon::notification::send` when no tray takes the push, unless notifications are switched off | `libs/plugin-daemon/src/notification/` |

---

## 2. Declaration files

Three independent files, three independent validators, plus one cross-validator
(`qol-config` to `qol-runtime`). Source: `libs/plugin-api/src/manifest/`
(`plugin.toml`) and `libs/config/src/contract/` (`qol-config.toml`,
`qol-runtime.toml`).

### 2.1 `plugin.toml` (required) - discovery, menu, shortcuts, runtime, daemon

Schema structs in `libs/plugin-api/src/manifest/schema.rs`
(`PluginManifest`, `PluginInfo`, `ActionDeclaration`, `MenuConfig`, `MenuItem`,
`ActionType`, `RuntimeConfig`, `DaemonConfig`, `Capabilities`, `Dependencies`,
`ShortcutDeclaration`, `DefaultFor`, `ConfigDeclarations`). Current manifest version is 3
(`mod.rs`); the accepted range 1..=3 is enforced in `validation/manifest_rules.rs`.

Sections:

- `[plugin]` (`PluginInfo`): `name`, `description`, `version` (free string, not
  semver-checked), optional `id`, `author`, `platforms`, `uid`, `icon`. `id` charset is
  `[A-Za-z0-9_-]`, max 64, no leading `-`. `id` is parse-optional but **required
  at the install boundary** (`require_declared_id`), so a manifest can validate yet
  fail on install. `uid` is an opaque frozen identity (authored once, never changed)
  used as the key for durable plugin state (lock, hotkeys, config files); parse-optional,
  and when absent the host warns and uses a transitional uid equal to `id`. `platforms`
  matching is **exact string** against `std::env::consts::OS` ("linux"/"macos"/"windows");
  `"LINUX"`, `" linux"`, `"linux "` silently match nothing, and `[]` means supported nowhere.
  Each first-party plugin names a unique `qol_theme::Mark` in `icon`. Replace
  the template mark when creating a plugin. The tray uses the icon from
  its build for first-party plugins whose installed manifest omits the icon
  or still names the shared mark `qol` or `updates`. This also covers
  `qol pr try`, which keeps existing plugin manifests. The launcher looks for a
  `<mark>-settings` variant for settings and a `<mark>-<shortcut id>`
  variant for each declared shortcut. The plugin mark is the default when
  no variant exists. Keep each exported launcher entry visually distinct.
- `[runtime]` (`RuntimeConfig`): `command` (binary basename, same charset as id -
  **no paths, no `.sh`**) and legacy optional
  `actions: { <action-id> = [argv...] }`. The host also exposes runtime queries
  over HTTP as `POST /api/plugins/{id}/queries/{query}` with a JSON body.
- `[action.<id>]` (`ActionDeclaration`): canonical activation-surface action
  catalog. Every action except `kind = "settings"` is named by `verb`, one entry of
  the closed `Verb` list in `libs/plugin-api/src/manifest/action_name.rs`, and
  `thing`, what the verb acts on: `verb = "clear"`, `thing = "clipboard history"`
  reads "Clear clipboard history" in the hotkey list and the launcher alike.
  `Verb::name` holds the whole phrase of each verb. A switch gives `toggle` or
  `toggle-mute` and its thing, and its two sides give neither: "Toggle night mode"
  also names "Turn night mode on" and "Turn night mode off". `label` stays
  required and repeats the built name, because a host shows it when it does not
  know the verb; `check_action_names` refuses a shipped manifest whose label
  differs, whose verb is not listed, or whose on or off action has no switch.
  `kind` defaults to `run` and may be `run`,
  `settings`, or `toggle-config`. `args` supplies runtime argv for `run` and
  `settings` actions; omit it to use `[id]`. `toggle-config` entries require
  `config_key` and are not executable/hotkey-bindable. `hotkey = false` keeps an
  action out of the hotkey list; every action that takes input needs it, since a
  key press carries none. `platforms = ["linux", "windows"]` names the systems an
  action runs on; left out, it runs wherever the plugin does. On any other system
  the action is offered nowhere: not in the hotkey list, the launcher, the tray's
  tools or to a linked computer, and a saved key for it stays saved but is not
  grabbed. A switch and its two sides name the same systems. The code that has no
  such action returns a `qol_runtime::NotHere` constant that names the actions
  and the reason, and `qac lint` refuses a manifest that still offers them there. Every `run` action a key can run is also listed in the
  launcher under its `label` and the plugin's name, with no entry of its own to
  write. `continuous = true` marks one step up or down, such as "Turn volume up":
  the tray runs the action once per press and again for as long as the key stays
  down (`apps/tray/src/hotkeys/held_steps.rs`), so the plugin takes one step per
  request and never counts or times a held key. It waits for each step to answer
  before the next, so a slow step never piles up and nothing runs after the key
  is let go. `while_held = true` marks a `continuous` action that only makes sense
  while its key is down, such as a window glide, and keeps it out of the
  launcher; it needs `continuous = true`. Only such an action gets every
  `phase` of the key in its input: `start`, `heartbeat` and `stop`. The verb
  decides both keys: `STEPS` and `GLIDES` in
  `libs/plugin-api/src/manifest/action_name.rs` list the verbs that step and
  glide, and `check_action_names` and `qac lint` refuse a mismatch. The verb also says
  whether the result shows by itself (`Verb::seen`, same file): a window that opens
  or moves does, a copy or a device setting does not, and then qol shows a card
  once the command has worked. A verb that acts on something that may not be there
  (`restore`, `jump-to`) is `if-found`: what it found shows by itself, and the
  command answers `Told::nothing` when it found nothing, which always shows a
  card. `result = { seen = "hidden" | "on-screen" | "if-found", why =
  "<reason>" }` corrects the verb for one action, and is refused when it repeats
  the verb or gives no reason. `switch = { on = "<action-id>", off = "<action-id>" }` marks
  the action whose two sides are other `run` actions; the hotkey
  list folds the three into one card with Toggle, On and Off. Every switch
  also gives `query` and `value` (a dotted path to a boolean in the query's
  answer) and leaves `args` out: the tray reads the state and runs the other
  side, so the plugin never receives the toggle's own id. After a press of any
  of the three the tray shows the new state, named from the thing: "Night mode
  on", or "Microphone mute off" for `toggle-mute`. The plugin shows no such
  message itself; it only tells what no press made, such as a schedule. When the
  answer holds no boolean, nothing runs and the tray says that the plugin does
  not know its state. `picture` optionally
  names a picture spec (section 2.2) drawn on the action's card and its
  launcher row; an on or off side without one takes its toggle's. Dashboard
  actions, hotkey choices, shortcut validation, and runtime argv resolution
  use this catalog first.
- `[menu]` (`MenuConfig`): `label`, optional `icon`, and `items` (may be `[]`).
  `MenuItem` is tagged on `type`: `action {id,label,action,config_key?}`,
  `checkbox {id,label,checked?,action,config_key?}`, `separator`,
  `submenu {id,label,items}` (recurses). `action`/`checkbox` carry both an `id`
  AND an `action` of type `ActionType` (`run` | `settings` | `toggle-config`,
  TOML spelling `"toggle-config"`).
- `[[shortcuts]]` (`ShortcutDeclaration`): `id`, `name`, `enabled` (default true),
  `export_to_launcher` (default true), `action` (default `"open"`). Only the
  `open` action keeps an exported shortcut, because it is the app itself in the
  launcher and the system's app menu; every other action reaches the launcher from
  its `[action.<id>]` entry. `action` must
  reference an existing executable `[action.<id>]` entry when the catalog is
  present, otherwise an existing executable menu action id.
  `app_window` (default false) marks the one shortcut that opens the plugin's own
  app window. On Linux its launcher entry gets `StartupWMClass=<plugin id>`, so the
  Cinnamon panel links the window to it and offers "Pin to panel". When the plugin's
  mark has app art (`qol_theme::Mark::app_svg`), that entry's
  `Icon=` is the art file `<mark>.app.svg` beside the line marks, so the panel shows
  the same full-colour icon as the window. The launcher still draws the line mark. The window must
  set `.app_id(PLUGIN_ID)` with `PLUGIN_ID = env!("QOL_PLUGIN_ID")`; the
  `plugin_identity_ssot` workspace test fails when it does not. At most one
  shortcut per manifest may set it.
- `[[default_for]]` (`DefaultFor`): `role` and `action`. Declares a host job the plugin
  can take over (for example `slot.screenshot`); the tray claims it on the plugin's
  behalf and runs `action` when the host job fires. `action` must reference an
  executable action like `shortcut.action`; `role` must be non-empty and unique within
  the manifest. Role names are checked by the tray, not by manifest validation.
  Slot roles (freed host keys such as `slot.window_switcher`) are always a
  portable session: the system binding comes back when qol stops, or on the next
  start after a crash, because a freed key only works while qol runs. Turning the
  row off also disables, on this OS only, the plugin's own enabled bindings on
  every key the system tool answers (Alt+Tab and Alt+Shift+Tab for the window
  switcher), so the next start does not free the key again; turning it back on
  turns the extra keys' bindings on again. Handler roles
  follow the host's residency. The first entry names the plugin's settings
  row; every later entry is a companion that follows it: turning the row on
  also takes each companion the host allows silently, turning it off gives
  them back, the row lists their keys, and each start takes them again while
  the first role is chosen. Explorer declares `folder.open` and then
  `slot.file_manager`, so its row also takes Super+E (Cinnamon's and GNOME's
  Home folder key); the separate XF86Explorer key stays with the desktop,
  which opens the home folder through `folder.open`.
- `[launcher]` (`LauncherSpec`): optional launcher integration. `kind` is `app`
  (the default host behavior is unchanged) or `flow` (the launcher keeps focus
  and runs a runtime query while the user types). `title` is required and names
  the flow in the list. `prompt` is optional placeholder text shown while the
  flow query is empty, falling back to `title`. `query` names the runtime query
  and is required for `kind = "flow"` (and invalid for `kind = "app"`), as are
  `[[launcher.row_actions]]`. Row actions use the same shape as config row
  actions (`action`, optional `label` and `input`); each `action` must reference
  an executable action, and `input` values may use `{field}` templates over the
  returned row object. The flow query contract: the query must declare a `query`
  input in `qol-runtime.toml`; it receives `{ "query": "<typed text>" }` and
  returns an object with a `rows` array whose items carry `title` (required)
  plus optional strings `subtitle` and `copy`, and any other fields the row
  action templates use.
- `[daemon]` (`DaemonConfig`): `enabled`, `command`, optional `socket` (must be an
  **absolute** path, no `..`). Presence with `enabled=true` flips the plugin to the
  host-owned daemon model (section 5).
- `[capabilities]` (`Capabilities`): `serial`, `gpui` bools; any unknown key is
  captured into `extras` and never rejected (forward-compat).
- `[[dependencies.binaries]]`: `name` (basename charset), `repo`, `pattern` (e.g.
  `"plugin-x-{os}-{arch}"`). One binary keeps store release discovery simple.
- `[[dependencies.system]]` (`SystemDependency`): `name`, `platforms` (subset of
  `linux`, `macos`, `windows`), `min_version` (`MAJOR.MINOR.PATCH`), `license`,
  `url`. Declares software the user installs outside qol, such as a driver. The
  host does not install it; the plugin's `doctor` reports whether it is present.
- `[config]` (`ConfigDeclarations`): per-field sync **scope** (`core` | `os` |
  `device`), separate from `qol-config.toml`. `"any"` is a legacy alias for `core`.

#### Validation invariants (the part that bites)

`PluginManifest::validate()` (`validation/manifest_rules.rs`) runs in order:
version, identity, menu, runtime, shortcuts, default_for, launcher, daemon, dependencies.

- **Prefer `[action.<id>]` for every new plugin.** It is the one-stop declaration
  for plugin actions exposed to the dashboard, hotkeys, shortcuts, and runtime
  spawning. `[menu].items` is legacy action metadata plus config-toggle layout;
  `[runtime.actions]` is legacy argv mapping.
- **Menu action id vs `ActionType` are different things.** The `runtime.actions`
  keys, `shortcut.action`, and runtime coverage all key off the menu item `id`,
  never off the `ActionType`. Dozens of items can all have `action = "run"`; that
  does not mean you write `actions = { run = [...] }`. This rule only matters for
  legacy menu-derived actions.
- **`runtime.actions` coverage is all-or-nothing for legacy menu actions.** Declaring the table at all
  means every `type="action"` menu item id must have a mapping, or validation
  fails. Checkbox ids are exempt (checkboxes are not "executable"). Omit the table
  entirely and the default argv for an action becomes `[action_id]`.
- **Catalog actions replace `[runtime.actions]`.** If any `[action.<id>]` entry
  exists, `[runtime.actions]` must be absent. Put every executable action's argv
  in `[action.<id>].args`; non-catalog runtime mappings are rejected so they
  cannot become hidden direct-execution actions.
- **An empty `[runtime.actions]` table is an error** (omit it instead).
- **Duplicate menu action/checkbox ids are rejected** across the whole tree
  (submenus recurse). Submenu container ids are not tracked, so they are not
  deduplicated.
- **`shortcut.action` must reference an executable action id** from the catalog
  when present, otherwise an executable menu action id. Unknown references fail;
  duplicate shortcut ids fail.
- **`default_for.action` must reference an executable action id**, and `default_for.role`
  must be non-empty and unique within the manifest.

Minimal `plugin.toml`:

```toml
[plugin]
id = "qol-template"
name = "My Plugin"
description = "A qol-tray plugin"
version = "0.1.0"
platforms = ["linux", "macos"]

[runtime]
command = "qol-template"

[action.run]
label = "Run My Plugin"
verb = "run"
thing = "My Plugin"
args = ["run"]

[action.settings]
label = "Settings"
kind = "settings"
args = ["settings"]

[menu]
label = "My Plugin"
items = []

[[dependencies.binaries]]
name = "qol-template"
repo = "qol-tools/plugin-template"
pattern = "qol-template-{os}-{arch}"
```

### 2.2 `qol-config.toml` (optional) - the settings UI schema

Schema in `libs/config/src/contract/v1.rs` (`ConfigSpecV1`, `SectionSpec`,
`FieldSpec`, `FieldKind`); validation in `.../validation.rs`; normalization
(defaults + override merge) in `.../normalized.rs`. Authoritative prose doc:
`libs/config/docs/v1.md` - but note it is **stale** (missing `color`, `action`,
`list`, `status`, `qr_code` and several attributes); trust the structs.

- Top level: `schema_version` (must be `1`), optional `title`, `description`.
- `[section.<id>]`: `label`, `description`, optional `actions` (section-level
  buttons referencing runtime action names), optional `page` (see "Pages"
  below). Order preserved.
- `[devices]`: `query` (a declared runtime query) and `kinds`, an ordered table
  of kind id to group label (`kinds = { mouse = "Mouse", keyboard = "Keyboard" }`).
  The panel draws a device list beside the body, grouped under those labels, and
  shows only the sections whose `device_kind` names the chosen device's kind
  (sections without one show for every device). The query answers
  `{ "items": [...] }` or a bare array; each item carries `kind` and `name`, plus
  optional `id`, `picture` (a picture spec), `status` (the line under the name)
  and `state` (`live` draws a green dot, `away` a grey one and dims the entry).
  Before the first answer the list holds one entry per kind. A section's
  `device_kind` must name a declared kind, and `[devices]` cannot sit beside
  `[pages]`.
- `[field.<id>]`: required `type` (`FieldKind`, snake_case: `boolean`, `string`,
  `number`, `select`, `string_array`, `object_array`, `object_map`, `color`,
  `placement`, `action`, `list`, `status`, `qr_code`, `display_layout`, `page`), plus
  `config_key`, `label`,
  `description`, `placeholder`, `section`, `default`, `lookup_label`,
  `lookup_picture`, `show_when`, `align`,
  `span`.

Per-kind rules (validated, not ignored):

- `number`: `min`/`max`/`step` (`step>0`, `min<=max`); rejected on other kinds. `min`
  defaults to 0 and `max` to 2147483647.
- `select`: `options` (non-empty) + optional `option_labels`; default/override must
  be a declared option. Static select overrides are canonicalized before validation
  only when trimming surrounding whitespace, collapsing internal whitespace runs,
  ASCII-lowercasing, and replacing `_` with `-` produces one unique declared option.
  Canonical values are preserved;
  unknown and ambiguous values remain invalid. Query-backed selects are not
  canonicalized.
- `object_array`: `[field.<id>.item.fields]`; `object_map`: `key_label` +
  `[field.<id>.entry_fields]`.
- `color`: hex string, optional `alpha`; streamable.
- `placement`: a string naming one of nine screen spots (`top-left` through
  `bottom-right`, `center` in the middle) or free `x,y` fractions in 0..1; the
  default must be one of those forms.
- **`action` / `list` / `status` / `qr_code` / `display_layout` hold no stored value**: they must NOT
  have a `default`, and they require a matching `qol-runtime.toml` declaration. Every
  other kind **must** have a `default`.
- `config_key` (dotted, e.g. `"audio.enabled"`) routes the value into a nested JSON
  path in `config.json`; defaults to the field id (so renaming a field id silently
  moves storage unless you pin `config_key`).
- `show_when { field, equals }` conditionally renders a field.
- Card copy: `card_description` is the card sub header (a sentence in sentence
  case with a period, at most 36 characters) and is required on every field that
  opens a card: `select`, `object_array`, `object_map`, a `string_array` with no
  `options` and no `query`, `list`, `display_layout`, `gamepad`, `qr_code`,
  `placement`.
  `item_label` (at most 24 characters) is required on `object_array`,
  `object_map` and card-opening `string_array` fields. `lookup_label` (at most
  24 characters) is required on every `select` with a `query` and names what
  the lookup is still finding; until the query answers, its card shows a
  waiting tile named "Looking for {lookup_label}". `option_pictures` maps
  every `select` option (from `options` and `option_labels`) to a picture spec.
  `lookup_picture` is the picture spec for every found option that brings none
  of its own; it goes with a `query`. On a list with a `[field.<id>.lead]` it is
  the picture of a found item without a `picture`.
  A nested `string_array` under `item.fields` or `entry_fields` whose key does
  not end in `_mods` needs a `[field.<id>.lists.<key>]` entry carrying
  `item_label` and `card_description`; the description may use the literal
  placeholder `{entry}`.
- Entries cards: an `object_array`, or a `string_array` with no `options` and no `query`, may set `reorder = true` and `add_label`.
  `reorder = true` lets the user order the entries from the keyboard.
  In the card, Enter, Space or a click picks the entry up, Up and Down carry it, and Enter puts it down.
  Leaving the card or the window keeps the entry where it was carried; only Esc puts it back where it was.
  Ctrl+Up and Ctrl+Down carry it while Ctrl is held and put it down when Ctrl is released.
  The order saves when the entry is put down.
  Entries in a reorder card open no edit form.
  `add_label` names the add row as "+ {add_label}", and the row reads "+ Add" without one.
  An `object_array` may also set `row_label`, a template that names item fields in braces, like `"{name}"`, and fills each entry's row.
  Validation rejects a `row_label` that names no item field or names a field the item does not have.
  It also rejects `reorder` or `add_label` on any other kind, and an `add_label` that fails the `item_label` rules.
- A `list` with `[field.<id>.lead]` opens as a finder: one tall lead row
  (`label` names its group, `description`, `row_label` and `row_subtitle`
  interpolate the payload's `lead` object) above the items, which sit in a
  group named by `items_label`. `[[field.<id>.lead.actions]]` are row actions
  resolved against `lead`; the first whose `when` holds runs on enter. Payload
  keys: `lead.state` (`active` sweeps the searching mark, `off` fades it),
  `summary` (the items group value), `empty { title, detail }` (shown when no
  item is visible), and per item `group` (items with one start a subheader
  under it, so order them last) and `signal` (0 to 4 bars). A row action with
  `open = "<field id>"` and no `action` opens that field's card instead of
  dispatching.
- A picture spec is `name` or `name:argument`; `qol_config::contract::PICTURE_NAMES`
  lists every name. Arguments: `icon-corner` (`left`/`right`), `aa` (8..=48),
  `desktop-theme` (`bone`/`slate`), `web-theme` (`slate`/`midnight`), `swatch`
  (`amber`/`green`/`cyan`/`magenta`/`blue`/`violet`), `letters` (1 to 3 chars, no
  whitespace), `preset` (two integers 0..=100 joined by a comma), `format` (1 to
  5 chars, no whitespace), `terminal-session` (1 to 24 chars), `local-engine`
  (1 to 12 chars), `switch` (`toggle`/`on`/`off`), `mark` (the name of a
  `qol_theme::Mark`); every other name takes no argument.
  `qol_config::contract::PICTURE_FAMILIES` lists the families that take one of a
  fixed set of arguments, such as `light:brighter`. A looked-up option object
  may carry `"picture": "<spec>"` next to `value`, `label` and `accent`; without
  one the panel draws the field's `lookup_picture`. Two things of one
  kind show the same picture, and the name under it tells them apart.
  Only a choice with no picture at all, from a plugin outside qol, gets letters.

#### Pages

A section with `page = "<field id>"` is not drawn on the first page.
The named field's row opens a page that holds every section naming it.
The named field is a `page` field or a stored `boolean`.

- A `page` field holds no stored value and takes no `default`.
  Its row can state a status (`query`, `value_from`).
  It can also carry a switch that runs runtime actions (`action`, `active_action`, `active_query`, `active_value_from`).
  Every `page` field must be named by a section.
- A `boolean` makes a toggle page: one row with the switch and the open part.
  Left, Right or a click on the switch flip the stored value, and Enter, Space or a click on the row open the page.
  The field keeps its kind, `config_key` and default, so moving existing settings onto its page migrates nothing.
  Where no section on the page has a field for the current system, the row is a plain switch.
- A field that opens a page cannot be `hidden` and cannot sit in a section drawn on its own page.
  A field on a toggle page must not `show_when` the switch that opens the page, because the page stays reachable while the switch is off.
- The settings filter finds rows on a page and lands on them.

A qol-tray release older than the toggle page refuses a contract whose section names a boolean.

Two rules hold every contract in this repository (`libs/config/tests/contract_cards.rs`):

- A first page shows at most 8 rows at once, on every system and for every combination of `show_when` values.
  A `[devices]` page is counted per device kind.
  Rows that only show while something needs the user (a `status` with `hide_values`, a `list` with `hide_when_empty`), `detached` fields, `item_card` fields and `dev_only` sections do not count.
- A switch opens every option that depends on it as its page: no field shows or hides through a `show_when` whose `equals` is `true` or `false`, whether the switch is a toggle page or a `page` field with runtime actions.

```toml
schema_version = 1
title = "Window Actions"

[section.center]
label = "Center"

[field.center_mode]
type = "select"
section = "center"
default = "fixed"
options = ["fixed", "percent"]
[field.center_mode.option_labels]
fixed = "Fixed Size"
percent = "Relative Size"

[field.center_width_px]
type = "number"
section = "center"
default = 1152
min = 200
[field.center_width_px.show_when]
field = "center_mode"
equals = "fixed"
```

### 2.3 `qol-runtime.toml` (optional) - the runnable surface

Distinct from `plugin.toml`'s `[runtime]` block. Declares the actions/queries/streams
that `qol-config.toml` fields (and section `actions`) bind to. Schema in
`libs/config/src/contract/runtime.rs` (`RuntimeSpec`, `ActionSpec`, `QuerySpec`,
`StreamSpec`); cross-validation in `.../cross_validate.rs`.

- `[action.<name>]`: `description`, optional `confirm`, optional `input` map,
  optional `agent_tool` (bool), optional `tool_description`.
- `[query.<name>]`: `description`, `poll_interval_ms`, optional `agent_tool`
  (bool), optional `tool_description`, optional `input` map, optional
  `pushed_on` (list of `linux`, `macos`, `windows`). On an OS that `pushed_on`
  names, the settings panel does not poll the query. It asks once when the page
  opens, again whenever the plugin's daemon pushes the query's name with
  `PlatformStateClient::send_queries_changed`, and again after the tray's
  `/api/events` stream reconnects. On every other OS it polls every
  `poll_interval_ms`.
- `[stream.<name>]`: `description`, `throttle_ms` (clamped 16..=1000), optional
  `initial_query`. While a control streams, the settings panel sends at most one
  frame per `throttle_ms` on that stream; a frame inside the window is held, a
  newer one replaces it, and the held frame goes out when the window ends.
  Finishing the edit sends any held frame at once, so the final value arrives.
- Names must be `[a-z][a-z0-9_]*` (stricter than action ids: no dashes, no
  uppercase, no leading digit) and globally unique across actions/queries/streams.

An agent tool is any query or action with `agent_tool = true`; the host exposes
it on its MCP endpoint at `/api/mcp` as `<plugin_id>__<name>` with
`tool_description` (falling back to `description`) and a JSON schema built from
the `input` map, where every parameter is a required string. Flagged entries
must have a non-empty description and input names matching the runable name
charset.

MCP callers identify themselves with the `x-qol-agent-home` HTTP header, whose
value is the caller's agent home id (see `docs/agent-homes.md`). The runable
input `agent_home` is host reserved: the host never publishes it in a tool
schema, always supplies it from the header (overwriting a caller-supplied
value), and plugins must not declare `agent_home` for any other meaning. When
a tool accepts `agent_home`, the caller sends no header, and the registry is
partitioned, the host fails the call with "caller identity missing: no
x-qol-agent-home header; run qol mcp configure <harness>, restart the harness,
and update the qol CLI if qol mcp headers prints no x-qol-agent-home" instead
of dispatching; with a single home per harness the plugin resolves its default
as today. The plain routes
`/api/plugins/{id}/queries/{query}` and `/actions/{action}` copy the same
header into `input["agent_home"]` when the runable declares it.

Cross-file: an `action` field's `action` and a `list`/`status`/`qr_code` field's
`query` must reference a declared runtime entry; a `display_layout` field's
`query` and `active_query` must reference declared queries and its `action` and
`active_action` must reference declared actions; a `stream = "..."` attribute is
allowed only on `color`/`number` fields.

---

## 3. Config delivery at runtime

A plugin reads its config on startup:

```rust
let cfg: MyConfig = qol_config::load_plugin_config_from_env(PLUGIN_ID);
```

Source: `libs/config/src/lib.rs` (`load_plugin_config_from_env`,
`plugin_id_from_env`, `load_plugin_config`, `plugin_config_paths`, `config_roots`).

- Identity comes from the `QOL_TRAY_PLUGIN_ID` env var (injected by the host). If
  present-but-invalid the loader **panics** (host bug); if absent it uses the
  passed fallback id (standalone run).
- The file is `{config_root}/plugins/{id}/config.json` - **JSON**, searched across
  an ordered list of roots, first that parses wins.
- A missing or unparseable file **silently falls back to `T::default()`** (parse
  errors are logged, not raised), so a schema/struct mismatch degrades to defaults
  rather than erroring. Define `T: Deserialize + Default`.
- The host writes that file from the editor form (`PUT /api/plugins/{id}/config`),
  merging on write to preserve daemon-owned fields, then signals reload (section 8.1).
- `list`/`status`/`qr_code`/`action`/`display_layout` fields are never serialized into `config.json`;
  they are driven live over the daemon socket (sections 4 and 9.1).

---

## 4. Action dispatch (hotkey / dashboard / launcher to effect)

Three entry points converge on one executor:
`action_executor::try_execute_action(plugin_manager, plugin_id, action_id)`
(`apps/tray/src/plugins/action_executor/`).

### 4.1 What is bindable, and who owns the key

- The hotkey catalog (`apps/tray/src/hotkeys/catalog.rs`) collects bindable
  actions from `manifest.executable_action_ids()`: executable `[action.<id>]`
  entries when the catalog is present, otherwise legacy executable menu actions
  (recursing into submenus). Checkbox/toggle-config ids are config controls, not
  executable hotkey targets. On the fallback path an uncatalogued binding is
  dropped at plan time (logged); on the kernel-capture path it is installed and
  fails to resolve an action at dispatch.
- Bindings live in two `hotkeys.json` layers in the profile: `core/hotkeys.json`
  is shared by every OS, and `os/<platform>/hotkeys.json` holds bindings for
  that OS only. An OS binding hides a shared one with the same id or key.
  Key syntax `MOD+MOD+KEY`, case-insensitive; mods
  `ctrl`/`alt`/`shift`/`super` (+ aliases) plus a non-modifier key (zero keys is
  rejected; the parser does not error on extra keys, last one wins).
- A binding may carry `hold_ms` (50 to 3000), which turns it into a **hold
  binding**: it runs once the keys have been held that long, while they are still
  down, and the release afterwards does nothing. The hotkey editor sets it with
  the "Hold to run" row, the settings slider plugin numbers use (0 to 3000 ms in
  steps of 50); 0 runs on press and stores no `hold_ms`. A chord holds at most one tap
  binding (no `hold_ms`) and one hold binding, so one key combination can run a
  quick press and a long press. Saving refuses two taps or two holds on a chord,
  a `hold_ms` outside its range, and a `hold_ms` on a `continuous` action or on a
  chord a continuous action uses. A chord with a hold binding runs its tap
  binding on release (before `hold_ms`), not on press. The decision is one
  platform-neutral resolver (`apps/tray/src/hotkeys/hold_resolver.rs`) fed by the
  capture backends' press and release events; the `global_hotkey` fallback applies
  the same rule with its own held-key tracking and hands the keyboard back to the
  window manager before a hold action runs. The Windows one-shot backup never
  registers a hold chord.
- qol-tray **takes the key back from the desktop environment** via kernel-level
  capture (macOS `CGEventTap` at HID, dropping matched KeyDown; Linux evdev
  `EVIOCGRAB` + uinput re-emit). It uses kernel capture OR the `global_hotkey` crate,
  never both: kernel capture is tried first and `global_hotkey` is the fallback
  (Windows always falls back). The fallback co-registers with the OS and can collide;
  conflicts surface to the doctor (`hotkey_shadows`). Which path is active is logged
  at startup.

### 4.2 Resolution and the daemon-vs-runtime decision

`action_executor/resolution.rs` builds a `ResolvedAction`:

- `daemon_socket` is `Some` only if `[daemon].enabled` and `socket` are set.
- If an action catalog is present, `action_id` must be an executable catalog id
  and `args` come from `[action.<id>].args`, defaulting to `[id]`.
- Without an action catalog, legacy `args` come from
  `runtime.actions[action_id]`, or `[action_id]` if no `actions` table, or error
  (`MissingActionMapping`) if the table exists without this id.
- The runtime command must stay inside the plugin dir (no absolute path, no `..`).

`action_executor/execution.rs` then chooses:

- **daemon socket present** -> `dispatch_daemon_action(socket, action_id)`. On
  `Handled` it is done; on `Fallback`/`Unavailable` it falls back to a runtime spawn
  **if `runtime_fallback_allowed`**; an `Error(msg)` short-circuits to
  `ActionRejected` before any fallback check (it is never a runtime fallback).
- **no daemon socket** -> spawn `command <args>` (the runtime path). Spawns are
  single-flight deduped via `RUNNING_ACTIONS` except the no-daemon `open` action
  (treated as an activation request, so a second `open` can focus an existing window).

`DaemonActionDispatch` (`apps/tray/src/plugins/action_transport/`) is the
transport: a newline-terminated `DaemonRequest{action}` JSON over the Unix socket,
10s IO timeout, returning `Handled{payload?}` / `Fallback` / `Error` / `Unavailable`.
The same transport carries config **queries**.

### 4.3 Entry points and gotchas

- Hotkey (kernel capture closure or fallback listener), dashboard click
  (`POST /api/plugins/{id}/actions/{action}`), and launcher (`qol-tray exec shortcut
  <id>` to the daemon HTTP) all reach `try_execute_action`.
- The **native tray menu does NOT list plugin actions** - it shows "Open Dashboard",
  the Mode (dev/prod) toggle, an Update item when one is available, and Quit. Plugin
  actions live in the web dashboard.
- `ActionType::Run` and `ActionType::Settings` are executable. On Linux and macOS,
  a settings action with `capabilities.gpui = true` and `qol-config.toml` is routed
  to the host-owned native settings surface; other actions use the plugin's normal
  daemon/runtime target. `ActionType::ToggleConfig` is not executable or
  hotkey-bindable; checkbox `checked` is the manifest-declared initial value, not
  live config.
- The launcher reads the actions a key can run from `launcher-actions.json`, which
  the tray writes from `PluginManifest::launcher_actions` on every launcher sync.
  Enter closes the launcher and then sends `POST
  /api/plugins/{id}/actions/{action}/press`, which answers at once, runs the action
  as a key press would and shows the same pop-up when it fails.
- Launcher export (`export_to_launcher`) is a third concept, orthogonal to hotkeys
  and to shortcuts: it writes a macOS `.app` / Linux `.desktop` that runs
  `qol-tray exec shortcut <id>` (Windows no-op, honoring "leave host as found").

### 4.4 Worked trace: `qol-cli-sessions` `open`

`open` has no `[daemon]`, so it resolves to a runtime spawn of `qol-cli-sessions open`
with `args=["open"]`. `main.rs` first tries `send_action(&CONFIG, "open", false)` to
its own socket; if an instance is running, that instance receives `Command::Open`
and shows the panel and the second process exits; if not, this process binds the
socket and runs the gpui panel itself (self-daemonizing). The spawn carries
`QOL_TRAY_PLUGIN_ID` and `QOL_TRAY_STATE_SOCKET` (which arms the watchdog).

---

## 5. Process lifecycle and ownership

### 5.1 The daemon helper crate (`libs/plugin-daemon`)

A plugin links this to receive actions while running (`src/daemon.rs`):

- `DaemonConfig { default_socket_name, use_tmpdir_env, support_replace_existing }`.
- Socket path: `QOL_TRAY_DAEMON_SOCKET` env if set, else `$TMPDIR/<name>` when
  `use_tmpdir_env` and `TMPDIR` is set, otherwise `/tmp/<name>`.
- Wire protocol: one JSON line `{"action":"..."}` (bare `open` / `action:open` text
  also parse). Response `{"status":"handled"|"fallback"|"error",...}`.
- `start_listener(config, tx, parse_command)` binds the socket, **calls
  `qol_runtime::spawn_host_death_watchdog()`** (the single line that prevents
  orphans), and accepts connections, mapping each action via your `parse_command`
  into a `ReadResult` (`Command(C)` forwards to your mpsc channel; `Handled`,
  `HandledWithData`, `Told(Told)`, `ToldWithData`, `Fallback`, `Error`,
  `Ignore`).
- **What came of a command**: `Handled` means it is done. Work that goes on in the
  plugin's own loop is queued with `ReadResult::ask(|answer| Command::X(answer))`,
  and the loop ends it with `answer.tell(Told::..)`, `answer.failed(&could_not(..))`
  or `answer.end(result)`. An `Answer` dropped without a word counts as a failure.
  The caller waits a few seconds for it; an answer that comes later is shown on
  its own. `Told::done()` takes its words from the action's verb and thing,
  `Told::says` and `Told::shows` name what changed, and `Told::nothing` says why
  nothing did. `Command(C)` only says the command was passed on, so `qac lint`
  refuses it for an action whose result nobody sees.
- The plugin never shows a card for its own command. The tray does, for a key
  press and the launcher (`action_executor/press.rs`), and stays quiet where the
  result is already in view, such as a settings page. A failure always shows.
- `send_action` / `send_kill` / `send_ping` are the client helpers a plugin's CLI
  front-end uses to forward to an already-running instance of itself.
- Replace-existing: on `AddrInUse` it pings the owner; takes over only if
  `support_replace_existing` and `QOL_TRAY_DAEMON_REPLACE_EXISTING` is truthy.
- The crate is **Unix-only by `compile_error!`** because the watchdog is Unix-only;
  shipping a daemon plugin on another OS would silently leak.

### 5.2 Two ownership models

- **Host-owned daemon** (`[daemon] enabled=true`): qol-tray autostarts it
  (`plugins/daemon_lifecycle/`), supplies `QOL_TRAY_DAEMON_SOCKET`, and dispatches
  actions over the socket. Examples: qol-alt-tab, qol-lights, qol-launcher, qol-pointz.
- **Self-daemonizing** (no `[daemon]`, only `[runtime]`): spawned fresh per action;
  the plugin itself becomes a daemon on first invocation (via `send_action` to its
  own socket, binding if that fails). qol-tray never sets `QOL_TRAY_DAEMON_SOCKET`.
  Example: qol-cli-sessions.

### 5.3 Spawn, track, kill

- Daemon spawn (`daemon_lifecycle/spawn.rs`) sets env (below), `setsid()` so the
  daemon leads its own process group (teardown signals the negative PID to kill the
  whole group), and registers the PID in-memory as a `Child` and on-disk as an
  `<id>.pid` file.
- Stop paths: graceful `terminate_daemon` (SIGTERM to `-pid`, 2s, escalate to
  SIGKILL); `kill_all_plugin_processes` for short-lived action procs;
  `stop_all_plugins` on reload/exit (kill actions -> stop daemons -> clear map ->
  clear PID files -> `kill_orphan_daemons`); an orphan sweep that also scans live
  processes whose exe lives under a managed root (protecting the host binaries).
- The **Recompile** button (`features/plugin_store/server/dev_services/recompile/`)
  rebuilds qol-tray, runs `stop_all_plugins`, verifies no plugin leaks, then
  `exec`s the fresh binary in place (same PID). It does not rebuild plugin binaries
  or touch config/sync state. See `qol-tray:qol-tray-dev-recompile`.

### 5.4 The host-death watchdog (orphan prevention)

This is mission non-negotiable #3 (host left exactly as found, no orphaned daemons).
Source: `libs/runtime/src/watchdog.rs`; host side
`apps/tray/src/runtime/server/socket/requests.rs`.

- `spawn_host_death_watchdog()` **does nothing unless `QOL_TRAY_STATE_SOCKET` is in
  the environment.** When present, it spawns a thread that opens a `lifeline` to the
  state socket and holds it; no events flow - when qol-tray dies the socket EOFs and
  the plugin `exit`s. If the lifeline can't connect, it checks `getppid()==1`
  (reparented to init) and exits if orphaned, else retries.
- A plugin therefore **leaks if and only if the watchdog is not armed**: either
  `QOL_TRAY_STATE_SOCKET` was not injected (the action-spawn path used to omit it -
  this was a real leak) or the plugin hand-rolled a daemon without calling
  `spawn_host_death_watchdog`. Using `qol_plugin_daemon::start_listener` arms it for
  you.
- The host audits this at startup: any enabled declared daemon that never arms a
  lifeline gets a loud error (`plugins/manager/autostart.rs`).

---

## 6. The platform-state socket

A host-authoritative Unix socket (`QOL_TRAY_STATE_SOCKET`, default
`/tmp/qol-tray-state.sock`, const in `apps/tray/src/paths/mod.rs`). Client API in
`libs/runtime/src/client.rs` (`PlatformStateClient`, `Subscription`); protocol
in `libs/runtime/src/protocol.rs`; server in `apps/tray/src/runtime/server/`.

Requests (newline JSON, `cmd`-tagged): `get_state` (monitors etc.),
`set_focus {monitor_idx}` (fire-and-forget), `subscribe {plugin_id, events}` (held-open
stream of `RuntimeEvent`; kinds include `active_monitor_changed`, `cursor_moved`,
`focus_changed`, `monitors_changed`, `window_list_changed`, `launcher_apps_synced`,
`connection_health_changed`),
`lifeline {plugin_id}`
(the watchdog), `armed_lifelines` (host-internal audit),
`get_plugin_config`/`set_plugin_config {plugin_id, config}` (host-side config store),
and the push requests `push_notification` / `push_status` (section 8.3).

**Direction invariant**: the socket is host-authoritative for *state* - plugins
read state and consume events, and no plugin request mutates host state. The
plugin-to-host writes are `set_focus`, opening a `subscribe`/`lifeline` stream,
the `armed_lifelines` query, the config get/set requests, and the
`push_notification`/`push_status` display requests (section 8.3), which are
one-shot request/ack and change nothing on the host except what the user sees.
The event publisher is qol-tray-internal. Unknown verbs get no response and the
connection is dropped.

gpui plugins consume this via `qol_gpui::MonitorTracker` (placement) and
`qol_gpui::event_router` (reacting to monitor/focus changes).

---

## 7. The `gpui` capability

`capabilities.gpui = true` opts a plugin into GPUI lifecycle behavior. The host
broadcasts ghost-debug runtime-config reloads to these plugins and restarts their
running daemons after an accent change. When the requested action is a settings
action and the plugin has `qol-config.toml`, Linux and macOS route it to one
host-owned settings process. Reopening the same plugin focuses the retained window;
opening another plugin replaces the view in that window; closing it leaves the host
ready to create one fresh window on the next request. Custom pickers, overlays, and
toasts remain plugin-owned.

The retained settings window rereads the stored values of every source each time it is presented.
It updates the rows whose stored value changed, so a value saved elsewhere, such as Explorer's pinned folders, shows when the window is shown again.
It skips the update while a card or an edit is open, and when a save ran after the read started.

The rendering contract is the `libs/gpui` crate that such plugins depend on:

- `keepalive::open_keepalive` - a hidden 1x1 window so the app process stays alive
  with no visible windows.
- `popup_window` - `configure_popup_window` (on Linux, true only when the
  `_NET_WM_WINDOW_TYPE_DOCK` write was confirmed, so a failed X connection or atom
  intern, a window that did not resolve, and, in debug and sandbox builds,
  `QOL_DOCK_FORCE_FAIL=1` all return false; on macOS, whether the window resolved;
  the fallback platform returns false unconditionally),
  `set_window_type_dock_by_title` (Linux only, true only on the same write
  confirmation, false unconditionally on every other platform),
  `show_window_by_title`,
  `hide_window_by_title`, `reposition_window_by_title`, `reason_scope` (RAII guard
  recording why a show/hide happened, visible in probes), `set_ghost_debug`. Linux
  debug and sandbox builds accept `QOL_DOCK_FORCE_FAIL=1` and
  `QOL_SHOW_FORCE_FAIL=1` to force a reported dock failure and a failed show for
  guest verification.
- `monitor::MonitorTracker` - `snapshot_monitor`, `snapshot_monitor_focus_first`,
  `all_monitors`; wraps `PlatformStateClient`.
- `platform` - `set_accessory_policy` (macOS: no dock icon / no focus theft),
  `ghost_window_kind`, `ghost_window_decorations`, `should_poll_focus`.
- `command_loop::spawn_command_loop` + `LoopFlow {Continue, Stop}` - the standard
  daemon-to-UI command bridge (an action arrives over the socket, becomes a
  `Command`, runs on the app executor).
- `window::open_window_with_focus` - create + eager OS focus steal; `ghost.rs` -
  one warm ghost per monitor reconciliation; `event_router::spawn_runtime_event_router`.

Worked consumer: `plugins/cli-sessions/src/ui/run.rs` uses keepalive,
accessory policy, MonitorTracker placement, ghost decorations/kind,
`open_window_with_focus`, and `spawn_command_loop`. Platform divergence is sharp
(macOS `Normal` windows + opacity vs Linux/X11 `PopUp` + unmap; ghosts must be
`is_movable`; Muffin drops cross-monitor moves) - see `qol-langs:gpui-conventions`
and the `libs/gpui` rules, and verify Linux ghost behavior via `qol trace`, not
a live session.

---

## 8. Other channels

### 8.1 Config reload (host to plugin)

After the editor saves, the host dispatches a `reload` action over the daemon
socket (`.../plugin_config_handlers/notify.rs`). If the daemon does not return
`Handled` for `reload`, the host **restarts the daemon**. Contract: a daemon should
treat `reload` as "re-read `config.json`".

### 8.2 Logging (plugin to host)

The host pipes plugin stderr (and stdout in dev). In prod, lines matching `ERROR`,
`error`, `FATAL`, `panic`, or `PANIC` (so any line containing "error" is captured -
deliberately aggressive) are forwarded into the host's structured error capture
tagged `plugin.{id}.daemon_stderr` (`apps/tray/src/logging/relay.rs`), so plugin
errors surface in the host. `RUST_LOG` is injected per profile. `qol_runtime::probe!` is a
debug-only per-process trace to `qol-altmon.log` in the `probe` folder of the per-user qol-tray data dir (not collected by the host);
see `qol-project:qol-trace`.

### 8.3 Plugin-to-tray notification and status push (plugin to host)

A plugin that wants to notify the user pushes a display request to the tray
instead of shelling out, so the notification is tray-owned. This is an
**extension of the platform-state socket's plugin-to-host request envelope**
(section 6) - the same `RuntimeRequest` JSON-line framing, peer-credential
authorization, and worker pool. Per `qol-arch-channels` it is not a new
channel; the daemon socket stays host-to-plugin (Action) and the state socket
stays host-authoritative for state.

- `push_notification {plugin_id, title, body, level, action_label, action_payload}` -
  shows a toast through the tray's own notification surface
  (`apps/tray/src/surfaces/native_notifications/`): `notify-send` on Linux
  with urgency mapped from `level` (`info`=low, `warn`=normal, `error`=critical),
  `osascript display notification` on macOS. `body` and `level` default to `""`
  and `info`. `action_label` and `action_payload` are optional (default `null`):
  when **both** are present, the host renders the label as a clickable action
  button on the notification (notify-send `-A` on Linux) and, on invocation,
  opens the payload with the default app (V1 semantics: payload is a file path,
  e.g. a saved screenshot). macOS renders the plain notification and ignores
  the action. A half-specified action (one field missing) renders as plain.
  Old senders without the fields stay wire-compatible (`#[serde(default)]`),
  and old hosts ignore the extra fields.
- `push_notification` also takes three optional fields after `activate`, each
  omitted from the packet when unset:
  `duration_ms` is how long the card stays, in milliseconds, and at most a
  day. `0` keeps it until dismissed, and an absent value leaves it to the
  level (about 4 s for `info`, 8 s for `warn`, 10 s for `error`).
  `key` makes a later notification from the same plugin with the same key
  replace the card on screen instead of stacking a new one.
  `image` is the absolute path of a picture the card shows.
  The Rust client builds these with `qol_runtime::Notification`
  (`Notification::new(title, body)` then `.level()`, `.stay(duration)`,
  `.until_dismissed()`, `.key()`, `.image()`, `.action()`, `.artifact()`,
  `.layout()`, `.activate()`) and sends it with
  `PlatformStateClient::push(&notification)`.
- A plugin's notification goes through `qol_plugin_daemon::notification::send`,
  which returns `true` when something showed it. It shows nothing and returns
  `false` while notifications are switched off in the qol notification
  settings. Otherwise it pushes to the tray. When no tray takes the push, the
  OS notifier shows it, whatever the `qol`, `os` or `both` handler setting
  says, and only when that fails too is it written to the log.
  The OS notifier keeps what it can: on Linux, `notify-send` gets
  `-u low|normal|critical` for the level, `-t <ms>` for `duration_ms` (`0`
  never expires), `-i <path>` for `image`, and for `key` it asks for the new
  id with `-p` and replaces the earlier card with `-r <id>`; a `notify-send`
  that lacks `-p` or `-r` is run again without them. On Windows the image is
  the toast's `appLogoOverride` picture, and a `key` of at most 64 characters
  is the toast tag, with the plugin id (or `qol` when unset) as its group, so
  a later toast with the same key replaces it. macOS shows the title and body
  and ignores the three fields.
- `push_status {plugin_id, status}` - the tray logs the free-form `status` JSON
  and shows a low-urgency toast. There is no per-plugin status badge in the
  tray UI yet; V1 is log + toast.

Both are one-shot request/ack: the host replies one JSON line
`{"status":"handled"}` or `{"status":"error","message":...}`. The `plugin_id`
is validated against the manifest id rules **and** the installed plugin set;
an unknown id is rejected with `error` and nothing is displayed.

Plugin API - one call, no async setup; the id comes from `QOL_TRAY_PLUGIN_ID`
(`libs/runtime/src/client.rs`, protocol types in `libs/runtime/src/protocol.rs`):

```rust
let client = qol_runtime::PlatformStateClient::from_env();
client.send_notification(
    "Backup done",
    "3 files synced",
    qol_runtime::protocol::NotificationLevel::Info,
);
client.send_notification_with_action(
    "Recording saved",
    "video file",
    qol_runtime::protocol::NotificationLevel::Info,
    Some(("Open Folder", "/home/u/Videos/qol-shot.mp4")),
);
client.send_status(&serde_json::json!({ "state": "recording" }));
```

Both return `true` when the host accepted the push, so a plugin can fall back
to its own `notify-send`/`osascript` when the tray is unreachable (standalone
run, or host rejection). Host receiver:
`apps/tray/src/runtime/server/socket/platform/unix/requests.rs`.

### 8.4 Adding a new channel

`qol-project:qol-arch-channels` is the canonical decision guide for picking or
adding a host-plugin channel; reuse the infra in `libs/runtime` rather than
inventing a socket.

---

## 9. Environment variables qol-tray injects

Set when spawning daemon and/or runtime processes (`daemon_lifecycle/spawn.rs`,
`action_executor/execution.rs`):

| Var | When | Meaning |
|---|---|---|
| `QOL_TRAY_PLUGIN_ID` | every spawn | the plugin's id; config loader and watchdog read it |
| `QOL_TRAY_PLUGIN_DIR` | daemon spawn | the plugin's install dir |
| `QOL_TRAY_STATE_SOCKET` | every spawn | the platform-state socket path; **arms the host-death watchdog** |
| `QOL_TRAY_DAEMON_SOCKET` | declared-daemon spawn / fallback | the daemon socket the plugin should bind/use |
| `QOL_TRAY_DAEMON_REPLACE_EXISTING` | daemon spawn | `1` lets the plugin take over an existing socket |
| `RUST_LOG` | daemon spawn | `debug` in dev, `warn` in prod; runtime/action spawns inherit the host value |

---

## 10. Footgun index

- Config is JSON on disk (`config.json`); the editor schema is TOML
  (`qol-config.toml`). Two different files.
- A bad/missing `config.json` silently yields `T::default()`, not an error.
- New plugins should use `[action.<id>]` as the one-stop executable action
  catalog. Dashboard actions, hotkeys, shortcuts, and runtime argv resolution all
  use it.
- `[runtime.actions]` is legacy-only. If an action catalog exists, the table is an
  error even for non-catalog ids; put argv in `[action.<id>].args`.
- For legacy menu-derived actions, `runtime.actions`, `shortcut.action`, and
  runtime coverage key off the menu item `id`, not the `ActionType`. Coverage is
  all-or-nothing once the table exists.
- `[runtime.actions]` present but empty is an error; legacy plugins can omit it to
  get `[action_id]` default argv.
- `platforms` is exact-string matched; capitalization/whitespace makes a plugin
  unsupported everywhere.
- A plugin leaks unless the watchdog is armed, which requires `QOL_TRAY_STATE_SOCKET`
  in env AND `spawn_host_death_watchdog` being called (free if you use
  `qol_plugin_daemon::start_listener`).
- The state socket stays host-authoritative for state; plugins push display
  requests (`push_notification`/`push_status`) but cannot mutate host state.
  Prefer the push channel over shelling out to `notify-send`/`osascript`; keep
  the shell-out fallback for standalone runs when the tray is unreachable.
- `ActionType::Run`/`Settings` are executable; `ToggleConfig` is not a direct
  dispatch target.
- The native tray menu does not surface plugin actions; the dashboard does.
- `config_key` defaults to the field id - renaming an id moves storage silently.
- `action`/`list`/`status`/`qr_code`/`display_layout` config fields must omit `default` and need a
  `qol-runtime.toml` declaration.
- `qol-config/docs/v1.md` is stale; trust the structs.
- `qol-plugin-daemon` is Unix-only (`compile_error!`); do not add a non-Unix
  `platforms` entry to a daemon plugin.

---

## 11. Recipe: add a hotkey-triggered action to a plugin

The exact "basics" that get re-learned. To add an action `foo` that a user can bind
a global hotkey to:

1. **Manifest** (`plugin.toml`) - declare the executable action once:
   - `[action.foo]` with a listed `verb`, its `thing`, the `label` they build and `args = ["foo"]` (omit `args` only
     when the runtime argv should be `["foo"]`).
   - `[[shortcuts]]` add `{ id = "foo", name = "My Plugin: Foo", action = "foo" }`.
   - Keep `[runtime] command = "plugin-binary"`; do not add `[runtime.actions]`
     when the catalog exists.
2. **Receive it.** In your daemon's `parse_command`, map `"foo"` to a `Command`
   variant; handle that variant in your command loop.
3. **Forward it (self-daemonizing plugins).** In `main`, add a `Some("foo")` arm
   that calls `send_action(&CONFIG, "foo", false)` so a hotkey spawn reaches the
   running instance. (Host-owned daemons skip this - the action arrives over the
   socket directly.)
4. The user binds a key to the "My Plugin: Foo" shortcut in qol-tray; qol-tray owns
   the key. Worked example: the `next` action in `plugins/cli-sessions/`.
