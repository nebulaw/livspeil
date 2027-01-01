<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# Livspeil configuration

Every setting of Livspeil is a key in one of these TOML files, under
`~/.config/livspeil/` (`$XDG_CONFIG_HOME/livspeil/` if that variable is
set). This page lists every file, key, default and range; a test
(`crates/livspeil-live/tests/configuration_page.rs`) fails when a parser
accepts a key this page does not name (D100).

| File          | Folder  | What it sets                                                           |
| ------------- | ------- | ---------------------------------------------------------------------- |
| `seat.toml`   | `desk/` | The screen's scale, variable refresh, mice and touchpads (on the seat) |
| `rules.toml`  | `desk/` | Window rules: where and how apps' windows open                         |
| `theme.toml`  | `ui/`   | Colors, sizes, radii, shadows and material quality                     |
| `motion.toml` | `ui/`   | How things move                                                        |
| `keymap.toml` | `ui/`   | Keys bound to actions, over the built-in keymap                        |

Each file is optional. A missing key keeps its built-in default, so an
empty file is the same as no file.

**Applied as saved.** Saving a file applies it within half a second, in
every host: on the seat, nested and in a window. Nothing needs a restart.

**Strict.** An unknown key, a wrong type, an unknown name or a number out
of range is a mistake. A mistake changes nothing: the last good settings
stay, and a notice at the bottom right names the file and says what is
wrong, with its line and column, for example:

```
motion.toml:2:11: unknown profile `bouncy` (known: calm, fluid, off, snappy)
```

The notice goes when the file is right again. A file with a mistake when
the session starts means that file's defaults, with the notice; it never
stops the session.

**Flags win.** `livspeil-live --scale 1.5` wins over `scale` in
`seat.toml`.

**Changed by Settings.** The Settings app changes these files through one
schema of every setting (`crates/livspeil-settings`: each key, its file,
kind, default, range and words; D113's schema, with these files as its
store until D113's store exists). A change edits one key and keeps your
other keys, order and comments; the file's own parser checks the new text,
and only text it accepts is written, in one step. Choosing a default
removes its key, as resetting does. A file with a mistake refuses changes,
with its notice's words, until it is right. What is written is applied as
any save is.

## How files are watched

`ConfigWatcher` (crate `livspeil-ui-theme`) polls the modification time of
each watched file, at most once per interval (default 250 ms). It reads a
file only when the time changes, and it reports a change only when the
contents change. Each change becomes a typed event:

| Event                   | When                                                                                            |
| ----------------------- | ----------------------------------------------------------------------------------------------- |
| `Motion(MotionConfig)`  | `motion.toml` changed; on removal it holds the defaults                                         |
| `Theme(Theme)`          | `theme.toml` changed; on removal it holds the defaults                                          |
| `Raw { tag, contents }` | another watched file changed (`keymap.toml` uses tag `keymap`); `contents` is `None` on removal |
| `Error { kind, error }` | the file could not be read or parsed                                                            |

Every host takes the events through one path, `livspeil_live::config`:
the desk's files are applied there, the UI kit's by `App::apply_config_event`,
`seat.toml` by the session host. A new motion config takes effect at the
next retarget, and animations that are already running finish with their
current spring. A new theme re-renders every view.

## `seat.toml`

On the seat only (`livspeil wake`, internally `livspeil-live --session`);
other hosts have no seat.

```toml
scale = 1.5              # or "auto"
vrr = "auto"             # or "fullscreen", or "off"
scanout = "auto"         # or "on", or "off"

[mouse]                  # mice, trackballs, trackpoints
natural_scroll = false
acceleration = "adaptive"
speed = 0.0
scroll_speed = 1.0

[touchpad]               # the same, and tapping
tap_to_click = true
```

| Key                       | Type                                | Default      | Meaning                                                                                                                                                                                                                                           |
| ------------------------- | ----------------------------------- | ------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `scale`                   | `"auto"` or a number, 0.5 to 4      | `"auto"`     | Physical pixels per logical one. Automatic: the monitor's pixels per inch over 110, to the nearest quarter, from 1 to 3 (1 when the monitor says no size). Changing it lays the desktop out again at once.                                        |
| `vrr`                     | `"auto"`, `"fullscreen"` or `"off"` | `"auto"`     | Variable refresh: `auto` while an app that is the whole screen draws steadily (a game, a video); `fullscreen` whenever an app is the whole screen; `off` never.                                                                                   |
| `scanout`                 | `"auto"`, `"on"` or `"off"`         | `"auto"`     | Direct scanout: an app that is the whole screen goes to the screen as it is, with nothing composed (less latency, less GPU work). `auto` for a game or a video (as the app says, through its content type), `on` for any app, `off` never (D105). |
| `mouse.natural_scroll`    | bool                                | `false`      | Content follows the fingers: scrolling down moves it up.                                                                                                                                                                                          |
| `mouse.acceleration`      | `"adaptive"` or `"flat"`            | `"adaptive"` | Faster moves go further, or as far as the hand at any speed.                                                                                                                                                                                      |
| `mouse.speed`             | number, -1 to 1                     | `0`          | Pointer speed; 0 is the device's own.                                                                                                                                                                                                             |
| `mouse.scroll_speed`      | number, 0.1 to 10                   | `1`          | Scrolls go this many times as far.                                                                                                                                                                                                                |
| `touchpad.natural_scroll` | bool                                | `false`      | As for the mouse.                                                                                                                                                                                                                                 |
| `touchpad.acceleration`   | `"adaptive"` or `"flat"`            | `"adaptive"` | As for the mouse.                                                                                                                                                                                                                                 |
| `touchpad.speed`          | number, -1 to 1                     | `0`          | As for the mouse.                                                                                                                                                                                                                                 |
| `touchpad.scroll_speed`   | number, 0.1 to 10                   | `1`          | As for the mouse.                                                                                                                                                                                                                                 |
| `touchpad.tap_to_click`   | bool                                | `true`       | A tap clicks.                                                                                                                                                                                                                                     |

## `rules.toml`

What the rules do, and in which order, is in `specs/desk.md`, section 7.

```toml
arrange_menu_delay = 0.7
remember_size = true
open_position = "centre"

[window]
buttons = "trailing"

[[rule]]
match = { app_id = "terminal" }
state = "tiled"
workspace = 2

[[rule]]
match = { title = "Picture in picture*" }
state = "floating"
size = [480, 270]
layer = "pinned"
```

| Key                  | Type                                         | Default    | Meaning                                                                                                                        |
| -------------------- | -------------------------------------------- | ---------- | ------------------------------------------------------------------------------------------------------------------------------ |
| `arrange_menu_delay` | seconds                                      | `0.7`      | How long the pointer rests on a window's arrange button before its menu opens.                                                 |
| `remember_size`      | bool                                         | `true`     | A window opens at its app's last floating size.                                                                                |
| `open_position`      | `"centre"` (or `"center"`) or `"remembered"` | `"centre"` | Where a floating window opens: centred, or where its app's window last floated.                                                |
| `window.buttons`     | `"trailing"` or `"leading"`                  | `"trailing"` | Which end of every window's bar has arrange and close: the end, or the start (D126). In a window whose app draws the bar (Settings), the app keeps that corner free. |
| `[[rule]]`           | table, at most 256                           | none       | One rule; every matching rule applies, in file order, a later one winning.                                                     |
| `rule.match`         | ``app_id`, `title``                          | none       | What a window must match: `app_id`, `title` or both, each exact text where `*` is any run of characters and `?` one character. |
| `rule.state`         | `"floating"`, `"tiled"` or `"filled"`        | none       | How the window opens.                                                                                                          |
| `rule.size`          | `[width, height]`                            | none       | Its floating size, frame included.                                                                                             |
| `rule.workspace`     | 1 to 32                                      | none       | The workspace it opens on (made if missing, not shown).                                                                        |
| `rule.layer`         | a layer's name, as `"pinned"`                | none       | The window layer it opens in.                                                                                                  |

## `motion.toml`

```toml
profile = "snappy"          # snappy | fluid | calm | off, or a custom profile
speed = 1.0                 # global multiplier; 0 = instant
reduce_motion = false       # replaces movement with fades
interrupt = "continue"      # continue | finish, for every kind of change

[changes.workspace]
interrupt = "finish"         # one kind: open close send move resize workspace nudge fade

[changes.move]
speed = 1.0                  # on top of the global speed; close and send are 1.18

# Built-in profiles use bounded curves. To opt into a spring, use a custom
# profile, for example:
# profile = "springy"
# [profiles.springy]
# micro    = { response = 0.10, damping = 0.90 }   # hover, press, toggle
# standard = { response = 0.16, damping = 0.86 }   # menus, popovers, selection
# large    = { response = 0.26, damping = 0.82 }   # panels, window tokens, camera moves

[overrides.windows]
speed = 1.2
```

| Key                   | Type                       | Default             | Meaning                                                                                                                                                                                     |
| --------------------- | -------------------------- | ------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `profile`             | string                     | `"snappy"`          | The active profile. It must name a built-in or defined profile.                                                                                                                             |
| `speed`               | number, 0 to 100           | `1.0`               | The active style's time is divided by `speed`. `0` makes every change instant.                                                                                                              |
| `reduce_motion`       | bool                       | `false`             | Movement (position, scale) changes instantly. Appearance (color, opacity) uses the Calm style and never overshoots; what would have moved fades in its `standard` length, not a window's.                                                                         |
| `interrupt`           | `"continue"` or `"finish"` | per kind, see below | What a new change does to a motion still running on the same property, for every kind of change that has no setting of its own.                                                             |
| `[changes.<kind>]`    | table                      | none                | `interrupt` and `speed` (0 to 100, times the global speed) for one kind of change: `open`, `close`, `send`, `move`, `resize`, `workspace`, `nudge` (a key that can do nothing) or `fade`. `close` and `send` have the speed 1.18 unless you set it, so what leaves takes 0.85 of the time. `workspace` and `nudge` also follow `[overrides.workspaces]`, the others `[overrides.windows]`. An unknown kind is an error with its line.                                            |
| `[profiles.<name>]`   | table                      | built-ins           | `micro`, `standard`, `large` and, if you want, `window`, each an explicit spring `{ response, damping }` today. For a built-in name, a missing class keeps the built-in style, but windows follow a `large` of yours. A custom profile must define the first three. |
| `[overrides.<scope>]` | table                      | none                | `profile`, `speed` (multiplies the global speed) and `reduce_motion` (replaces the global value) for elements in that motion scope.                                                         |

Interrupting (`interrupt`): `continue` starts the new motion from what is
seen, at its speed; `finish` lands the running motion at its end at once
(its `Finished` event, not a cancel) and starts the new one from there. The
kind of the new change decides. The first rule that has a value wins: your
`[changes.<kind>] interrupt`, your top-level `interrupt`, the built-in
default for the kind (`finish` for `workspace`), the built-in default for
all (`continue`). A finger or pointer grabbing something in motion always
continues, whatever is set. A node that takes no input while it leaves never
jumps. Live Mode's windows and workspaces follow this; a crossfade of
workspaces (Reduce Motion) always continues, as one that landed would flash.

Spring parameters:

- `response` (seconds, 0 to 10): the period of the undamped oscillation, so
  larger values are slower. `0` means instant.
- `damping` (ratio, above 0 and at most 10): `1` is critically damped, with
  no overshoot. Values below `1` bounce.

The built-in profiles are bounded timed curves:

| Profile | micro   | standard | large   | window  |
| ------- | ------- | -------- | ------- | ------- |
| snappy  | 0.10 s  | 0.16 s   | 0.24 s  | 0.44 s  |
| fluid   | 0.14 s  | 0.22 s   | 0.34 s  | 0.62 s  |
| calm    | 0.18 s  | 0.28 s   | 0.42 s  | 0.77 s  |
| off     | instant | instant  | instant | instant |

`micro`, `standard` and `large` use the bounded
`cubic-bezier(0.2, 0.8, 0.2, 1)` shape. `window`, for the desktop's windows,
gathers speed and eases gently into place: nine tenths of the way take a
third of its time. The
`response`/`damping` syntax remains for an explicit custom spring style, so a
person can choose spring motion without changing Livspeil's own defaults.

Scopes in use:

| Scope        | What it tunes                                                                                                                                              |
| ------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `windows`    | Live Mode's windows: moving, resizing, opening, closing, sending to another workspace.                                                                     |
| `workspaces` | Live Mode's workspace switch: the slide (a crossfade under Reduce Motion), and the nudge of a key that can do nothing (about 8 px, 24 for a window that fills the screen). `[overrides.workspaces] speed = 0` turns it off without touching window motion. |
| `picker`     | The launcher's opening and closing (124 and 111 ms at speed 1), its dimming, and every picker's height as the results change.                              |

A scope without an override uses the global values; `[overrides.windows]`
does not change the workspace switch. Windows and workspaces use the
`window` style. A profile
that names `large` and no `window` moves both as its `large` says. Changes
made by a key, a button or a menu settle without overshoot
whatever the damping; only a window let go after a pointer drag keeps the
profile's damping. Under Reduce Motion windows are placed at once, and
opening, closing and sending a window fade.

Styles are evaluated as pure functions of time, so frame rate does not change
the motion. When a running style gets a new target, it keeps its current value
and velocity; explicit springs are solved in closed form.
At most two `large` animations run at once. A third one finishes the oldest.
Tween transitions also follow `speed` and Reduce Motion. A tween given a new
target while it moves keeps its value and speed and eases into the new one.

## `theme.toml`

```toml
scheme = "dark"             # dark | light
density = "pro"             # simple | pro
tier = "t1"                 # t0 | t1 | t2 (material quality)
reduce_transparency = false # opaque material tints

spacing = [2, 4, 8, 12, 16, 24, 32]        # exactly 7 values
type_sizes = [11, 12, 13, 15, 17, 22, 28]  # exactly 7 values
icon_sizes = [14, 16, 20, 24]              # exactly 4 values

[radii]                     # any of xs, sm, md, lg, window
md = 9

[metrics.simple]            # any of body, body_large, row_height
row_height = 30
[metrics.pro]
row_height = 22

[elevation]                 # e1..e4: one or two layers "x y blur [spread] [/ alpha]"
e2 = ["0 4 12 / 0.24", "0 1 2 / 0.2"]
[elevation_dark]            # one scheme only (also elevation_light)
e3 = ["0 14 40 / 0.6", "0 2 6 / 0.5"]

[colors.dark]               # per-scheme color roles
accent = "oklch(0.70 0.15 300)"
"surface.0" = "#101014"

[components.launcher]      # one widget's sizes
radius = 26

[fonts.sans]                # a role's family and profile (D128)
family = "Inter"            # also [fonts.display] (headings), [fonts.mono]
```

| Key                                                            | Type                     | Default                           | Meaning                                                    |
| -------------------------------------------------------------- | ------------------------ | --------------------------------- | ---------------------------------------------------------- |
| `scheme`                                                       | `"dark"` or `"light"`    | `"dark"`                          | The color scheme.                                          |
| `density`                                                      | `"simple"` or `"pro"`    | `"simple"`                        | Text and row sizes (`metrics`).                            |
| `tier`                                                         | `"t0"`, `"t1"` or `"t2"` | `"t2"`                            | Material quality (below).                                  |
| `reduce_transparency`                                          | bool                     | `false`                           | Opaque material tints.                                     |
| `spacing`                                                      | 7 sizes                  | `[2, 4, 8, 12, 16, 24, 32]`       | The spacing scale.                                         |
| `type_sizes`                                                   | 7 sizes                  | `[11, 12, 13, 15, 17, 22, 28]`    | The type scale.                                            |
| `icon_sizes`                                                   | 4 sizes                  | `[14, 16, 20, 24]`                | Icon sizes.                                                |
| `radii.xs`, `radii.sm`, `radii.md`, `radii.lg`, `radii.window` | size                     | 4, 6, 10, 14, 17                  | Corner radii.                                              |
| `metrics.<density>.body`, `.body_large`, `.row_height`         | size                     | simple 13, 15, 32; pro 12, 13, 24 | Per density (`simple`, `pro`).                             |
| `elevation.e1` to `elevation.e4` (`e1`, `e2`, `e3`, `e4`)      | one or two shadows       | built-in                          | Shadows of both schemes.                                   |
| `elevation_dark`, `elevation_light`                            | as `elevation`           | built-in                          | Shadows of one scheme; they win over `elevation`.          |
| `colors.<scheme>.<role>`                                       | color                    | built-in                          | A color role of one scheme (`dark`, `light`); roles below. |
| `fonts.sans`, `fonts.display`, `fonts.mono`                    | table                    | Livspeil's type                   | A role's family and its profile (below): interface, headings, monospaced. |
| `fonts.<role>.family`                                          | family name              | `"IBM Plex Sans Var"`, mono `"Geist Mono"` | The family; left out, Livspeil's.                 |
| `fonts.<role>.tracking`                                        | em, -0.2 to 0.5          | the family's, 0                   | Letter spacing added at every size.                        |
| `fonts.<role>.optical_size`                                    | `"auto"` or `"off"`      | `"auto"`                          | Whether the optical size axis follows the text size.       |
| `fonts.<role>.weights`: `.regular`, `.medium`, `.semibold`, `.bold` | weight, 1 to 1000  | 400, 500, 600, 700                | What each named weight draws at.                           |
| `fonts.<role>.axes`                                            | table, tag = number      | none                              | Variation axes held at one value (`wdth = 90`).            |
| `fonts.<role>.features`                                        | list of `"tag"` or `"tag=value"` | none                      | OpenType features on in all its text, before the text's own. |

Sizes must be between 0 and 1000. Colors are `oklch(L C H)`,
`oklch(L C H / A)` (where `L` and `A` may be percentages), `#rrggbb` or
`#rrggbbaa`.

The color roles are `surface.0`, `surface.1`, `surface.2`, `surface.3`, `text.primary`,
`text.secondary`, `text.tertiary`, `accent`, `danger`, `warning`, `success`,
`focus-ring`, `highlight.row` (the highlighted row of menus and lists),
`highlight.top` (a faint top inner highlight on raised surfaces),
`edge.focused` and `edge.unfocused` (window edges), `scrim` (what dims
the screen behind a dialog; black at 0.45 in dark, 0.25 in light), and the
tile under an app's picture (D124): `tile.top`, `tile.face` and
`tile.bottom` (lit from above, so lighter at the top), `tile.edge` (the
hairline inside its edge) and `tile.shadow` (black at this color's opacity,
as every shadow); the light along its top is `highlight.top`. The
highlights and edges default
to white overlays in dark (0.10, 0.08, 0.14, 0.06) and to neutral overlays
in light.

Elevations: `[elevation]` sets a shadow for both schemes, and
`[elevation_dark]` / `[elevation_light]` for one (they win over
`[elevation]`). The dark scheme has its own, stronger defaults, since a
black shadow on a near-black surface needs more weight to be seen.

Fonts (D128): `[fonts.<role>]` names the family of a role and changes the
values of its profile, what Livspeil knows about how the family is set. A
key left out keeps the profile's value: Livspeil's for the families it
ships (IBM Plex Sans and the others are set at their own spacing, D127),
else no tracking, the family's own weights, the optical size following the
size and no axes or features. A named weight draws at the nearest weight
the family has (CSS font matching); nothing is synthesized, so a family
without a bold draws its heaviest face and one without an italic draws
upright. A family that is not installed, or whose file cannot be read,
draws in Livspeil's default for the role with its profile, and a notice
names the setting and why until the file names one that draws. Settings
sets the family in Appearance, Font. The accent is used with its lightness
clamped for contrast against `surface.1` (a lightness difference of at
least 0.30).

### Component styles

Sizes that belong to one widget, applied as the file is saved, also to one
that is open. `[components.button]` is every button: how much a press shrinks
it, and whether all of it or only its icon and words. `[components.picker]` is
the rows of every picker (the launcher's, and Dream's lists in a dialog);
`[components.launcher]` is the panel of the launcher (mod+Space);
`[components.dock]` is the dock at the bottom and the board it expands to;
`[components.tile]` is the tile every app's picture lies on, its sizes
fractions of the icon's side (its radius of the tile's), and `squareness`
is CSS's `superellipse()` (1 is a circle's corner);
`[components.toast]` is the notifications; `[components.slider]`,
`[components.stepper]`, `[components.swatches]` and
`[components.key_recorder]` are those controls wherever they are (the
Settings app's rows), `[components.nav_list]` is a sidebar of panes, and
`[components.settings]` is the Settings app's window, sidebar, toolbar and panes.
`components.launcher.dim` is how dark `scrim` gets behind the launcher. For corners that run parallel, `radius`
is `row_radius` plus the space around the rows.

| Key                                    | Range         | Default  | Meaning                                                                              |
|----------------------------------------|---------------|----------|--------------------------------------------------------------------------------------|
| `components.button.press_scale`        | 0.5 to 1      | 0.95     | How small a button gets while pressed; 1 does not change it.                         |
| `components.button.press_content`      | true or false | false    | Whether a press shrinks only the icon and the words in a button, not all of it.      |
| `components.picker.row_height`         | 16 to 200     | 44       | Height of a row.                                                                     |
| `components.picker.row_radius`         | 0 to 100      | 13       | Corner radius of a row's highlight.                                                  |
| `components.picker.row_gap`            | 0 to 100      | 4        | Space between two rows.                                                              |
| `components.picker.row_inset`          | 0 to 100      | 10       | Space between a row's sides and what it holds.                                       |
| `components.picker.icon_size`          | 8 to 128      | 24       | Side of a row's icon, never more than the row's height.                              |
| `components.picker.icon_gap`           | 0 to 100      | 12       | Space between a row's icon and its label.                                            |
| `components.picker.list_gap`           | 0 to 100      | 8        | Space between the separator and the rows in a dialog; the launcher has `pad_y`.      |
| `components.picker.note_gap`           | 0 to 100      | 8        | Space above and below the note under the rows.                                       |
| `components.picker.search.height`      | 16 to 200     | 56       | Height of the search row, never less than its text needs.                            |
| `components.picker.search.text_size`   | 8 to 100      | 28       | Size of the query's text.                                                            |
| `components.picker.search.icon_size`   | 8 to 128      | 32       | Size of the search icon, never more than the row's height.                           |
| `components.picker.search.pad_x`       | 0 to 200      | 0        | Space before the search icon, inside the panel's `pad_x`.                            |
| `components.picker.search.gap`         | 0 to 100      | 6        | Space between the search icon and the query.                                         |
| `components.picker.search.caret_width` | 1 to 10       | 2        | Width of the query's caret.                                                          |
| `components.launcher.width`            | 160 to 4000   | 680      | Width of the panel, kept inside the screen.                                          |
| `components.launcher.radius`           | 0 to 100      | 22       | Corner radius of the panel.                                                          |
| `components.launcher.pad_x`            | 0 to 200      | 15       | Space between the panel's sides and what it holds.                                   |
| `components.launcher.pad_y`            | 0 to 200      | 11       | Space above and below the rows.                                                      |
| `components.launcher.top`              | 0 to 1        | 0.24     | Where the panel starts, as a part of the screen's height.                            |
| `components.launcher.rows`             | 1 to 50       | 8        | Rows shown at once; more scroll.                                                     |
| `components.launcher.open_scale`       | 0.5 to 1      | 0.94     | The scale it opens from and closes to; 1 only fades.                                 |
| `components.launcher.dim`              | 0 to 1        | 0        | How dark the screen behind gets: 0 not at all, 1 black.                              |
| `components.dock.icon_size`            | 16 to 128     | 44       | Side of an app's icon, less when the row would be wider than the screen.             |
| `components.dock.gap`                  | 0 to 64       | 7        | Space between two icons.                                                             |
| `components.dock.pad`                  | 4 to 64       | 7        | Space between the icons and the dock's edges, where the mark of an open app is.      |
| `components.dock.radius`               | 0 to 100      | 17       | Corner radius of the dock.                                                           |
| `components.dock.margin`               | 0 to 100      | 6        | Space between the dock and the edge of the screen.                                   |
| `components.dock.columns`              | 3 to 24       | 8        | Icons in a row of the board; the dock's are in rows of as many while it is expanded. |
| `components.dock.rows`                 | 1 to 24       | 6        | Rows of the board; more apps scroll.                                                 |
| `components.tile.inset`                | 0 to 0.25     | 0.046875 | Space between the icon's edge and its tile, where the tile's shadow falls.           |
| `components.tile.radius`               | 0 to 0.5      | 0.31     | Corner radius of the tile.                                                           |
| `components.tile.squareness`           | 1 to 3        | 1.45     | How square its corners are: 1 is round, more is squarer.                             |
| `components.tile.face_stop`            | 0 to 1        | 0.6      | How far down the tile its face's color is, between the top's and the bottom's.       |
| `components.tile.highlight`            | 0 to 0.1      | 0.018    | Height of the light along the tile's top edge.                                       |
| `components.tile.shadow_y`             | 0 to 0.1      | 0.015    | How far below the tile its shadow lies.                                              |
| `components.tile.shadow_blur`          | 0 to 0.2      | 0.047    | Blur of the tile's shadow.                                                           |
| `components.tile.fit`                  | 0.25 to 1     | 0.6      | Side of an app's own picture on the tile.                                            |
| `components.tile.fit_small`            | 0.25 to 1     | 0.6      | Side of an app's own picture on a tile of `small` pixels or less.                    |
| `components.tile.small`                | 0 to 512      | 48       | The side in pixels at or below which a picture is `fit_small`.                       |
| `components.tile.picture_shadow_y`     | 0 to 0.1      | 0.016    | How far below an app's own picture its shadow lies.                                  |
| `components.tile.picture_shadow_blur`  | 0 to 0.1      | 0.013    | Blur of the shadow of an app's own picture.                                          |
| `components.tile.picture_shadow_alpha` | 0 to 1        | 0.16     | Opacity of the (black) shadow of an app's own picture.                               |
| `components.toast.width`               | 200 to 1000   | 340      | Width of a toast, less in a narrow window.                                           |
| `components.toast.radius`              | 0 to 100      | 12       | Corner radius of a toast.                                                            |
| `components.toast.pad_x`               | 0 to 100      | 12       | Space between a toast's sides and what it holds.                                     |
| `components.toast.pad_y`               | 0 to 100      | 12       | Space above and below what a toast holds.                                            |
| `components.toast.content_gap`         | 0 to 100      | 8        | Space between the icon, the words, a button beside them and the close button.        |
| `components.toast.icon`                | true or false | true     | Whether a toast shows the icon that says what it is about.                           |
| `components.toast.icon_size`           | 8 to 64       | 20       | Size of that icon.                                                                   |
| `components.toast.title_size`          | 8 to 40       | unset    | Size of the title; unset, the density's text size.                                   |
| `components.toast.title_weight`        | 100 to 900    | 600      | Weight of the title: 400 regular, 600 semibold.                                      |
| `components.toast.title_gap`           | 0 to 40       | 0        | Space between the title and the description.                                         |
| `components.toast.description_size`    | 8 to 40       | unset    | Size of the description; unset, the density's text size.                             |
| `components.toast.description_weight`  | 100 to 900    | 400      | Weight of the description.                                                           |
| `components.toast.actions_gap`         | 0 to 40       | 6        | Space above a row of buttons under the words.                                        |
| `components.toast.close_size`          | 8 to 40       | 16       | Size of the close button's icon.                                                     |
| `components.toast.gap`                 | 0 to 100      | 8        | Space between two toasts.                                                            |
| `components.toast.margin`              | 0 to 200      | 16       | Space between the toasts and the screen's right and bottom edges.                    |
| `components.slider.thumb`              | 8 to 48       | 16       | Side of the thumb.                                                                   |
| `components.slider.track`              | 1 to 16       | 4        | Height of the track.                                                                 |
| `components.slider.tick`               | 1 to 16       | 4        | Height of a tick mark under the track.                                               |
| `components.slider.tick_gap`           | 0 to 16       | 2        | Space between the track and its tick marks.                                          |
| `components.slider.ends_gap`           | 0 to 40       | 4        | Space between the track and the labels at its ends.                                  |
| `components.slider.ends_size`          | 6 to 40       | 10.5     | Size of the labels at the track's ends.                                              |
| `components.slider.readout_width`      | 0 to 200      | 42       | Width kept for the value beside the track, so the track does not move as it changes. |
| `components.stepper.button_width`      | 12 to 100     | 26       | Width of the minus and the plus button.                                              |
| `components.stepper.height`            | 12 to 100     | 24       | Height of the stepper.                                                               |
| `components.stepper.value_width`       | 0 to 200      | 34       | Width kept for the value between the buttons.                                        |
| `components.stepper.icon_size`         | 8 to 64       | 13       | Size of the minus and the plus.                                                      |
| `components.swatches.size`             | 8 to 64       | 22       | Side of a swatch.                                                                    |
| `components.swatches.gap`              | 0 to 64       | 8        | Space between two swatches.                                                          |
| `components.swatches.ring`             | 1 to 8        | 2        | Width of the ring around the chosen swatch.                                          |
| `components.swatches.ring_gap`         | 0 to 16       | 4        | Space between the chosen swatch and its ring.                                        |
| `components.key_recorder.height`       | 12 to 100     | 24       | Height of the keycap.                                                                |
| `components.key_recorder.pad_x`        | 0 to 100      | 8        | Space between the keycap's sides and its keys.                                       |
| `components.key_recorder.text_size`    | 6 to 40       | 12       | Size of the keys' labels.                                                            |
| `components.nav_list.row_height`       | 16 to 100     | 30       | Height of a row.                                                                     |
| `components.nav_list.row_inset`        | 0 to 100      | 8        | Space between a row's sides and what it holds.                                       |
| `components.nav_list.icon_size`        | 8 to 64       | 22       | Side of a row's tile.                                                                |
| `components.nav_list.icon_gap`         | 0 to 100      | 9        | Space between a row's tile and its label.                                            |
| `components.nav_list.group_gap`        | 0 to 100      | 10       | Space between two groups of rows.                                                    |
| `components.nav_list.trailing_size`    | 8 to 64       | 13       | Size of the icon at a row's end.                                                     |
| `components.settings.window_width`     | 400 to 4000   | 940      | Width the window opens at, frame included.                                           |
| `components.settings.window_height`    | 300 to 4000   | 680      | Height the window opens at, frame included.                                          |
| `components.settings.sidebar_width`    | 120 to 600    | 232      | Width of the sidebar.                                                                |
| `components.settings.toolbar_height`   | 24 to 120     | 44       | Height of the band at the window's top, where Live's buttons are (44 lines up with them). |
| `components.settings.column_width`     | 300 to 2000   | 660      | The widest a pane's column gets, padding included.                                   |
| `components.settings.head_tile`        | 16 to 200     | 56       | Side of a pane's heading tile.                                                       |
| `components.settings.result_tile`      | 8 to 64       | 18       | Side of a search result group's tile.                                                |
| `components.settings.titled_after`     | 0 to 400      | 56       | How far a pane scrolls before the toolbar says its name.                             |
| `components.settings.row_inset`        | 0 to 100      | 14       | How far a row's text starts in from its group's edge.                                |
| `components.settings.sheet_width`      | 200 to 1200   | 440      | Width of a sheet (a window rule's).                                                  |
| `components.settings.sheet_label_width` | 0 to 400      | 110      | Width of the labels before a sheet's fields.                                         |
| `components.settings.import_width`     | 160 to 1200   | 300      | Width of About's list of exports to import.                                          |

Material tiers work as follows: T2 uses the full recipe. T1 halves the blur
and drops the saturation boost. T0, and `reduce_transparency = true`, use an
opaque tint with no blur.

## `keymap.toml`

```toml
[bindings]                  # global
"ctrl-z" = "edit.undo"

[contexts.Slider]           # only when focus is inside an element with key_context("Slider")
"shift-right" = "ui.increment_large"
```

A keystroke is written as `mod-mod-key`. The modifiers are `ctrl`,
`alt`/`option`, `shift` and `cmd`/`super`/`meta`. Keys are single
characters, `enter`, `tab`, `space`, `escape`, `backspace`, `delete`,
arrows (`left`, `right`, `up`, `down`), `home`, `end`, `pageup`, `pagedown`
and `f1` to `f24`. A `-` key is written `ctrl--`.

Action names use lowercase letters, digits, `_`, `.` and `-`. The file
extends the built-in keymap, and its bindings win. Context bindings are
tried from the innermost focused context outwards, and global bindings
come last.

Binding a keystroke to `none` takes it from what the built-in keymap gave
it: the key then does nothing of the keymap's. Settings changes the
desktop's shortcuts this way (`alt-f = "none"`, `alt-g = "desk.fill"`), and
reset removes those lines again.

Holding a key repeats it. Every action fires again on each repeat unless
the app turned that off with `App::set_action_repeats(action, false)`, so
text editing, arrows and other navigation keep repeating by default. A
repeat whose action does not repeat is consumed: it fires nothing and goes
no further. The setting belongs to the action, not the binding, so it holds
whatever key is bound and survives keymap reloads. Key handlers on
elements still see every repeat (`KeyEvent::repeat`).

Escape during a pointer drag cancels the drag: the dragged element gets
`DragPhase::Cancel` (sliders, splitters, scroll thumbs and node moves go
back to where they started), and the key is consumed. Losing window focus
still ends a drag with `DragPhase::End`.

The built-in actions are:

| Action                                      | Default keys                                                        |
| ------------------------------------------- | ------------------------------------------------------------------- |
| `focus.next` / `focus.prev`                 | `tab` / `shift-tab`                                                 |
| `ui.activate`                               | `space`, `enter` (clicks the focused element if nothing handles it) |
| `ui.cancel`                                 | `escape`                                                            |
| `ui.increment` / `ui.decrement`             | Slider: `right`/`up` / `left`/`down`                                |
| `ui.increment_large` / `ui.decrement_large` | Slider: `shift-` arrows, `pageup` / `pagedown`                      |
| `ui.min` / `ui.max`                         | Slider: `home` / `end`                                              |
