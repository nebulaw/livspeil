<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# Using Livspeil

Commands and how-tos: the `livspeil` command line, scripting, Dream Mode, releases, Live Mode (in a window, nested and on the seat) and the gallery. What Livspeil is and where it is going: [`README.md`](../README.md) and [`plan.md`](plan.md).

## Everyday commands

`make` lists shortcuts for the commands used day to day: `make check` (the
full local gate), `make api`, `make build`, `make try SPAWN="alacritty"`,
`make wake`, `make session`, `make test-gpu`, `make probe`,
`make goldens CRATE=...`, and others. `SPAWN` is one command with its
arguments (`SPAWN="a b"` runs `a` with the argument `b`, not two
applications; for several applications use the CLI with repeated `--spawn`). Targets marked (owner) open windows;
agents use only the headless
ones.

## Command line

`livspeil` works on room packages (`Name.room/` or its `room.kdl`):

```sh
cargo run -p livspeil-cli -- validate examples/sun-and-lamp.room
cargo run -p livspeil-cli -- fmt --check examples/sun-and-lamp.room
cargo run -p livspeil-cli -- cook examples/sun-and-lamp.room --frames 600 --every 50
```

`fmt` rewrites `room.kdl` in canonical form (sorted nodes, inputs and
links, two-space indent). It keeps the leading comment block and the `//`
comments attached to items: lines directly above a node, input, link,
network, `charm` or `meta` entry, and a comment at the end of its line;
they move with their item. Other comments (block comments, comments inside
`anim`/`table`/`curve` blocks or behind slashdashed items, comments not
directly above an item) are dropped; see `crates/livspeil-room/src/comments.rs`.

`cook` drives the graph with a deterministic frame clock (frame `i` at
`start + i/fps` seconds, `--fps 60` by default) and prints the outputs of
the sinks: the root network's `core.output` nodes, or when it has none its
nodes with no outgoing links (or the nodes named with `--node`). [`examples/sun-and-lamp.room`](../examples/sun-and-lamp.room/room.kdl)
is the Phase 0 acceptance scene: 600 frames cover one day starting at 06:00;
the hour drives the sun (the window light) and a daylight factor that picks
the lamp's color (night blue, warm, daylight) and intensity:

```text
frame=0 time=0.000000 lamp_color.out=oklch(0.628704 0.065007 51.483430 1.000000)
frame=0 time=0.000000 lamp_intensity.out=0.792593
frame=0 time=0.000000 sun.direction=vec3(0.917409 0.264725 -0.297121) sun.elevation=15.350625 sun.azimuth=72.054432
...
frame=300 time=5.000000 lamp_color.out=oklch(0.876543 0.075088 67.477719 1.000000)
frame=300 time=5.000000 lamp_intensity.out=0.407407
frame=300 time=5.000000 sun.direction=vec3(-0.917409 0.264725 -0.297121) sun.elevation=15.350625 sun.azimuth=287.945568
```

[`examples/charm-demo.room`](../examples/charm-demo.room/room.kdl) shows
Charms (M0.7, M0.16): a shared "Daylight" Charm definition (hour in, lamp
color and intensity out, two promoted parameters) used by two instances
with different parameters, printed through four `core.output` nodes.

[`examples/lit-room.room`](../examples/lit-room.room/room.kdl) describes a room
to look at: shapes, a sun that crosses the sky, a lamp, a camera and the
surroundings, merged into a `Scene` output (`core.scene.*`), which `cook`
prints item by item (`specs/viewport.md`).

File-system nodes (`core.fs.list_dir`) see the room package (or
`--fs-root DIR`) and nothing outside it. A run lists each folder once (a
snapshot); with `--watch-fs` the listed folders are checked every frame and
re-listed when files were created, deleted or renamed, re-cooking only what
reads them.

Floats are printed with six decimals so the output (and its golden files in
`crates/livspeil-cli/tests/golden/`) is identical on macOS and Linux;
`--precision N` picks another number of decimals and `--precision full`
the exact shortest round-trip form (both text and JSONL).
`--format jsonl` prints one JSON object per frame, `--stats` adds the
scheduler's cooked/reused counts, and `livspeil --help` documents every
option and exit code (0 ok, 1 load error, 2 usage error, 3 node error).

### Events

Values are pulled and cached; events are pushed, once per tick, in the
phase order **input -> events -> cook -> publish** (M0.10). `Event` ports
carry triggers with an optional payload; event links are written like any
other link and may form loops (each tick is cut at an event limit, 10,000
queue items by default, and the overflow is reported). Event nodes
(`core.event.every`, `on_change`, `counter`, `toggle`, `latch`, `gate`,
`select`) keep runtime state per cooker, never saved in `room.kdl`; a state
change invalidates the node's value outputs and their downstream, so a
counter's `count` or a latch's `out` can drive any parameter. Design:
`crates/livspeil-graph/src/cook/events.rs`.

[`examples/blink.room`](../examples/blink.room/room.kdl) blinks a lamp every
0.5 s and counts the blinks. `--event NODE.PORT@FRAME[=VALUE]` injects an
event (into an `Event` input, or out of an `Event` output) for testing,
with an optional payload in the `room.kdl` value syntax (`=1.0`, `=3`,
`=#true`, `='"text"'`, `='(vec3)"1 2 3"'`), and `Event` outputs print what
fired in the frame:

```sh
cargo run -p livspeil-cli -- cook examples/blink.room --frames 40 --fps 20 --every 10 \
    --event blinks.reset@30
```

```text
frame=10 time=0.500000 changed.value=event(0.200000)
frame=10 time=0.500000 count.value=2
frame=10 time=0.500000 light.value=0.200000
frame=10 time=0.500000 ticks.value=event(1)
```

Event overflows and handler errors are reported for every frame: printed
frames list them, and frames skipped by `--every` are summarized before the
next printed frame (`frames 3..49: 2 event errors (last: timer: ...)`). A
handler error in any frame makes the exit code 3.

### `diff`

`livspeil diff <a> <b> [--format text|jsonl] [--meta]` compares two
documents semantically: nodes are matched by id across the whole tree (the
root network and every subnet), so a rename is one change and does not show
its links as changed, and a node moved into or out of a subnet is one
`moved` change. It reports header changes (name, min-tier), added and
removed nodes, renames, type changes, moves between networks, `port-type`
changes, Charm metadata (name, version, icon, min-tier, capabilities added
or removed), input values, expressions, animations and `Curve` values
(settings and keys, matched by time), `Table` values (a size summary with
the number of changed cells, plus changed columns and rows when at most 20
cells changed), and links (with their network); editor positions (`meta`)
only with `--meta`. Nodes are named by path (`lamp`, `desk_lamp/sunrise`).
Values are shown in their canonical `room.kdl` text. The order is
deterministic: header, nodes by id (each node's ports by name), links by
network, meta.

```text
~ room min-tier: "T0" -> "T1"
~ node "lamp" renamed: "light" -> "lamp"
~ node "lamp" input "a": 0.2 -> 0.3
~ node "lamp" input "t" anim key 1.0: 0.8 interp="bezier" tangent="flat" -> 0.9 interp="step"
+ node "glow" type="core.math.add@1" id="01920000-0000-7000-8000-000000000005"
- link "light.out" -> "old_add.b"
~ node "lamp/bias" moved: "/" -> "/lamp"
~ node "lamp" charm version: "1.0.0" -> "1.1.0"
+ node "lamp" charm capability: "net"
~ node "lamp/hour" port-type: "Float" -> "Int"
~ node "palette" input "table" table: 2 cols x 3 rows -> 2 cols x 4 rows (3 cells changed)
~ node "palette" input "table" table row 1: "b" 2.0 -> "b" 2.5
+ node "ramp" input "curve" curve key 0.75: 0.5
+ link "dawn.out" -> "bias.a" in "/lamp"
```

`--format jsonl` prints one object per change, keys in a fixed order and
left out when they do not apply:

```json
{"op":"changed","kind":"input","node":"lamp","id":"01920000-0000-7000-8000-000000000002","port":"a","old":"0.2","new":"0.3"}
{"op":"changed","kind":"node-move","node":"bias","id":"01930000-0000-7000-8000-000000000002","path":"lamp/bias","old":"\"/\"","new":"\"/lamp\""}
```

- `op`: `added`, `removed`, `changed`.
- `kind`: `room-name`, `format`, `min-tier`, `node`, `node-name`,
  `node-type`, `node-move`, `port-type`, `charm` (a whole block),
  `charm-field`, `charm-capability`, `input`, `expr`, `anim` (a whole
  channel), `anim-setting`, `anim-key`, `table`, `table-column`,
  `table-row`, `curve-setting`, `curve-key`, `link`, `position`.
- `node`, `id`: the node (its new name if renamed); `path`: its path, only
  for nodes inside a subnet; `port`: the input; `setting`: `pre`, `post` or
  `offset`; `time`: the key time (curve key position); `field`: the Charm
  field (`name`, `version`, `icon`, `min-tier`); `cells` (number): changed
  table cells; `column`: table column name; `row` (number): table row
  index; `from`, `to`: link endpoints as `node.port`; `network`: the
  link's network path, only inside a subnet.
- `old`, `new`: canonical KDL text of the value (`"0.2"`, `"\"text\""`,
  `"(color)\"oklch(...)\""`), left out for additions and removals
  respectively; for `node` the quoted type id, for `anim` a summary such as
  `"3 keys 0.0..2.0 pre=\"loop\""`, for `charm` a summary, for `table`
  the size (`"2 cols x 3 rows"`), for `table-row` the row's cells, for
  Table/Curve `input` values `"table 2 cols x 3 rows"` or
  `"curve 2 keys 0.0..1.0"`, for `node-move` the quoted network path, for
  `position` `"x y"`.

New kinds and keys may be added; existing ones keep their meaning.

Exit codes follow `git diff --exit-code`: 0 no differences, 1 differences,
2 usage error, 3 a document cannot be read or parsed. The diff is the
library function `livspeil_room::diff`, so Dream Mode shows the same changes.

### `assets`

A room package may ship files in `assets/`, named by content
(`assets/<sha256>.<ext>`), each recorded in `assets.lock`:

```kdl
assets-lock format=1 {
  asset "assets/3239c1cf...ac00.png" sha256="3239c1cf...ac00" size=78 license="CC0-1.0" source="original" author="Livspeil contributors"
}
```

`sha256`, `size`, `license` (an SPDX expression) and `source` (`"original"`
or a URL) are required, `author` is optional. The file is strict (unknown
keys are errors, with line and column) and written canonically (entries
sorted by path; leading `//` comment lines are kept).

```sh
livspeil assets add examples/sun-and-lamp.room picture.png --license CC-BY-4.0 \
    --source https://example.org/picture.png --author "Jane Doe"
livspeil assets check examples/sun-and-lamp.room [--strict]
```

`assets add` copies the file to `assets/<sha256>.<ext>` and updates
`assets.lock`. If the path is already listed with other data (license,
source, author, or a stale hash or size) it refuses, unless `--replace`,
which rewrites that entry canonically. `livspeil fmt` also rewrites the
package's `assets.lock` canonically, and `fmt --check` fails if it is not. `assets check` (and `validate`, whenever the package has an
`assets.lock` or `assets/`) reports, as errors, hash or size mismatches,
missing files, files in `assets/` that are not listed, and malformed license
expressions (or `NONE`/`NOASSERTION`). Licenses outside the allow-list
(CC0-1.0, CC-BY-4.0, CC-BY-SA-4.0, OFL-1.1, MIT, Apache-2.0, MPL-2.0,
GPL-3.0-or-later, LGPL-3.0-or-later) and a missing `author` for licenses
that require attribution are warnings; `--strict` fails on warnings too.

## Scripting

Scripts run **out of process** and talk to the kernel over the script
worker protocol ([`docs/script-protocol.md`](script-protocol.md)): one
JSON object per line on the script's stdin and stdout. A script reads the
graph with queries, cooks nodes, and changes the room only by sending
commands to the command bus, so its edits are validated, undoable and
journaled with origin `script`. It can do only what its **capabilities**
allow: `graph.read`, `graph.write`, `graph.cook`, `fs.read:<dir>` (none by
default). Python comes first, with the SDK in [`sdk/python`](../sdk/python)
(Python 3.10+, no dependencies):

```python
import livspeil
from livspeil import SetInput

session = livspeil.connect()
with session.graph.transaction():          # one undo step
    for node in session.graph.nodes(type="core.math.remap"):
        session.graph.apply(SetInput(node, "out_max", node.input("out_max") * 0.8))
```

```sh
livspeil run examples/sun-and-lamp.room examples/scripts/dim_lamps.py \
    --grant graph.read,graph.write [--save] [--journal edits.jsonl]
livspeil run examples/sun-and-lamp.room examples/scripts/sun_elevation.py --grant graph.cook
livspeil run examples/blink.room examples/scripts/blink_watcher.py \
    --grant graph.read,graph.write --ticks 40 --fps 20
```

```text
run dim_lamps.py on "Sun and Lamp" (granted: graph.read, graph.write)
log info: dimming 2 lamp nodes by 20%
applied 1 command (1 undo step):
  transaction (5 steps)
    set_input lamp_color.c0 = oklch(0.28 0.08 260 1)
    ...
    set_input lamp_intensity.out_max = 0.16
script dim_lamps.py exited with status 0
```

Scripts that call `session.listen()` react to the scene through
`@session.on_tick` and `@session.on_event` hooks. The host enforces a
handshake timeout, per-handler timeouts (cancel, then kill), a total run
time and a message size limit. Capabilities scope the kernel API; they are
not an OS sandbox yet. Exit code 4 means the script failed; the room is
then not saved.

## Try Dream Mode

```sh
cargo run --release -p livspeil-dream -- examples/sun-and-lamp.room
cargo run --release -p livspeil-dream          # a new, empty room
```

Rooms are kept in `~/Livspeil` (set `LIVSPEIL_ROOMS` to move it): **Open**
(Ctrl+O) lists them and also takes a typed path, and "save as" puts a name
given alone there.

The window has the node network on the left, the selected node's
parameters on the right, and the transport along the bottom. Drag the line
between the panes to resize them; Ctrl+B maximizes the pane under the
pointer. (The 3D scene view is set aside for now, D78.)

Press **Play**, select a node (`lamp_color` shows its color change through a
simulated day), pan with middle drag or two fingers and zoom with Ctrl+scroll.
`--select=NAME` and `--play` start that way.

**Add** (or Shift+A on the canvas) opens a searchable list of node types;
Delete removes the selected nodes. Edit by dragging nodes and wires (drag off
a linked input to remove its link), and in the parameters: type a value,
`=expression`, or nothing for the default, then Enter. Ctrl+Z and
Ctrl+Shift+Z undo and redo. Ctrl+S saves into the room file, Ctrl+Shift+S
saves as a new room folder, Ctrl+N starts a new room
(`specs/dream.md`). Work on a copy of an example, or save it
under another name first (Ctrl+Shift+S).

## Releases and updates

Your desktop runs an installed release of Livspeil, never this tree, and
moves to a newer one only when you say so (D93):

```sh
make release                 # build and install the next candidate
~/.local/bin/livspeil wake   # run the current release from a console
livspeil try --demo          # try it in a window with sample clients
livspeil releases            # list them: which is current, runs, is approved
livspeil release [ID]        # one of them, with its changes
livspeil version             # say which release this command is
livspeil update              # make the newest current (next start)
livspeil rollback            # back to the last one that ran before it
```

Releases live in `~/.local/share/livspeil/releases/<id>/` (the id
is the date, time and commit), each with the changes since the one before. The
first becomes current; later ones do not. A running Live from a release
offers a newer one as it is installed: "Restart now" starts Live again
into it (nested and in the session, the apps close), "Later" makes it current for the next
start. Old releases stay.

### Versions, candidates and approval

The version is `version` in `Cargo.toml`, and the name of its stage stands
beside it: Eden is every 0.x version (D108). Each build is a numbered
candidate of the version, "Eden 0.1.2, candidate 1", until you decide about
it. A Git tag, `v0.1.2`, means a version that was tried and approved.

```sh
cargo run -p livspeil-cli -- release bump patch   # 0.1.1 to 0.1.2: fixes
make release                      # Eden 0.1.2, candidate 1
livspeil update                   # then leave, and `livspeil wake`
livspeil release approve --notes "$(cat notes.txt)"   # it is good: tag it
livspeil release reject "reason"  # or it is not: go back
```

The first line runs from the tree because v0.1.0 and v0.1.1 were made before
these commands: while one of them is current, also after a rejection that
goes back to it, the installed `livspeil` has no `bump`, `approve` or
`reject`. Run any of them in the source repository as `cargo run -p
livspeil-cli -- release ...`; it works on the same installed releases. Once
Eden 0.1.2 is current, `livspeil release bump patch` is enough.

- `bump` takes `patch`, `minor` (the next stage of the plan, one people can
  feel) or `major --name NAME` (the next generation, with a name of its
  own). It commits `Cargo.toml` and `Cargo.lock` and nothing else, and needs
  a clean tree and a branch. If it was interrupted, it says how to undo the
  half that was done.
- `make release` needs a clean tree and no tag. It refuses a version that is
  approved or tagged already: raise it first.
- `approve` decides about the release in use, or the one whose id you give.
  It makes the annotated tag on the exact commit the release was built from,
  without building or pushing anything. A session must have started from the
  release (`livspeil wake`; a window of `livspeil try` does not count). It
  can be run again at any time.
- The notes of `approve` say what the version changes. They are the body of the
  tag, which GitHub shows on the tag's page; no file of them is kept in the
  repository. A version is not tagged without them, because a tag that is
  pushed is not changed. Their form and how to write them: "Release notes" in
  `CONTRIBUTING.md`.
- `reject` records why and, if the release is in use, goes back. Like
  `rollback`, it goes to the nearest earlier release that is approved or that
  a session has started from, past candidates nobody tried; if there is none,
  to the one before, and it says that one is untried. Neither `update`, `rollback` nor a running Live leads to a
  rejected release again. The version stays as it is: fix the bug, and the
  next `make release` is candidate 2. An approved release is not rejected;
  its fix is the next version.

Without an id, `approve` and `reject` mean the current release. If the
session running now is of another one (you ran `livspeil update` and have not
started again), they ask which you mean. `reject` refuses a candidate whose
version tag is on its commit already: `livspeil release approve` finishes
that approval.

`bump` and `approve` work on Livspeil's source repository: the one you are
in, else the one the release was built from.

Releases made before this (v0.1.0 and v0.1.1) have a tag and no number, and
count as approved. Their own `livspeil` knows nothing of verdicts: after a
rejection that goes back to one of them, do not run `livspeil update` before
the next candidate is installed, or it returns to the rejected one (`cargo
run -p livspeil-cli -- update` does not).

### Fonts

A release also carries the type families (D99) in `share/fonts/`, and
`~/.local/share/fonts/livspeil` is a link to the current release's, so every
program can use them: IBM Plex Sans (as `IBM Plex Sans Var`), Geist Mono,
SUSE Mono, Space Mono, PT Mono, Fraunces, Caveat and the fallbacks. Anything else at that
path is left alone and the release is refused. If a program does not see a
change after an update, run `fc-cache`.

## Try Live Mode

```sh
livspeil try --demo
```

This opens Live in a window with sample clients. The short command
`livspeil` lists the commands. `livspeil version` identifies the installed
release and prints the changes recorded in its manifest.

The desktop (`specs/desk.md`) on a black backdrop, with
one empty window. Drag its title bar to move it; a press anywhere on it
focuses and raises it. On the right of the title bar, **arrange** fills the
desktop with the window and restores it, and **close** closes it. Resting
the pointer on arrange for 0.7 s opens the arrange menu (halves, quarters,
centre); passing over it or pressing it does not. Edges and corners
resize. A title too long for its bar is cut with an ellipsis and shown
whole when hovered; a dot before the title marks a window asking for
attention.

Keys use Alt, Option on a Mac keyboard (`mod`), on macOS and Linux alike;
Super stays with the desktop Live runs in. mod+Space opens the launcher
(below), mod+Enter opens another window, mod+F fills or restores, mod+Q closes, mod+arrows move the
focus to the nearest window that way, mod+Shift+arrows move the window,
mod+Tab and mod+Shift+Tab cycle, mod+Ctrl+Left/Right take a half,
mod+Ctrl+U/I/J/K a quarter and mod+Ctrl+C the centre. mod+Ctrl+Shift+Right
and Left widen and narrow the focused window by 64 px, mod+Ctrl+Shift+Down
and Up make it taller and shorter (they move its right or bottom edge; on
a tile, that split). Holding a key repeats only moves, focus moves,
resizes and mod+[ / mod+]; the rest happens once per press. A key that
cannot do anything bumps the workspace a little.

Tiling and workspaces: mod+L switches the shown workspace between floating
and tiled (Hyprland's dwindle: each new window splits the focused one),
mod+V floats or tiles the focused window. On a tiled workspace,
mod+Shift+arrows and dragging a tile onto another trade places, and
resizing a tile moves its split. mod+N adds a workspace and shows it,
mod+Shift+N removes the shown one, mod+1..9 and mod+[ / mod+] show one,
mod+Shift+1..9 send the focused window there. The dots at the top are the
workspaces (a ring marks one where a window asks for attention; with too
many to fit, "3 / 32"). Windows move on the `windows` spring of
`motion.toml`. When something is refused for a reason you should know
(a full tiled workspace, 32 workspaces) or `rules.toml` has a mistake, a
notice says so at the bottom right.

Window rules live in `~/.config/livspeil/desk/rules.toml` and are reloaded
as you edit them (`specs/desk.md`, section 7):

```toml
arrange_menu_delay = 0.7

[[rule]]
match = { title = "Window 2" }      # the second window you open
state = "floating"
size = [480, 270]

[[rule]]
match = { title = "Window 3" }
workspace = 2                        # opens on workspace 2, made if needed
```

### Nested: real apps (Linux)

```sh
cargo build --release -p livspeil-cli -p livspeil-live
target/release/livspeil try alacritty
# commands with arguments: livspeil try --spawn "vkcube --wsi wayland"
# more than one: livspeil try --spawn alacritty --spawn gtk4-demo
```

Live serves a Wayland socket of its own (the Floor, on a thread of its
own) and prints `WAYLAND_DISPLAY=wayland-N`; `--spawn CMD` starts `CMD`
on it, with the parent's display taken out of its environment. Other apps
can join from any terminal with `WAYLAND_DISPLAY=wayland-N app`. Each app
window is a Live window: Live draws its frame (server-side decorations),
places it by the same rules, tiling and motion as the sample windows, and
tells the app its size. The pointer over a window's content goes to its
app (the title bar, buttons and edges stay Live's); keys go to the focused
window, except Live's own (mod, which is Alt here, as above). Closing from
Live asks the app, which may ask you first. Not yet: popups (menus of GTK
apps close at once), the pictures of subsurfaces, the app's own cursor,
clipboard, XWayland, scales other than 1, and GPU buffers (apps fall back
to shared memory).

### On the seat: Live as the desktop (Linux)

From a local text console (Ctrl+Alt+F3; a tmux started on that console is
fine):

```sh
livspeil wake                         # starts with no app
livspeil wake --spawn alacritty        # start one app
# make session remains an equivalent Make shortcut; SPAWN="alacritty" opens one
```

`wake` probes the display socket rather than trusting inherited display
variables. This allows a TTY shell left behind after a compositor restart to
start a new session. A live local display causes it to stop and suggest
`livspeil try`; a remote SSH invocation is refused because it cannot safely
own the local seat. For deliberate recovery only, `LIVSPEIL_WAKE_FORCE=1`
ignores stale display detection and `LIVSPEIL_WAKE_ALLOW_REMOTE=1` explicitly
allows a remote invocation.

Live takes the screen and the input devices; no other desktop runs. Super
is the desktop key: Super+Space opens the launcher, the window keys are
those above with Super instead of Alt. The pointer is on the screen's
cursor plane where there is one. The scale follows the monitor's density;
`scale = 1.5` in `~/.config/livspeil/desk/seat.toml` (or `--scale`) sets
it. The same file sets how mice and touchpads behave and whether variable
refresh is used (every key is optional). Saving it applies it at once,
while the session runs; a typo or a value out of range changes nothing
and shows a notice that says why (D100). The theme, motion, keymap and
`rules.toml` apply as they are saved on the seat too:

```toml
vrr = "off"                 # default "auto": fullscreen games and video; or "fullscreen"
[mouse]
natural_scroll = false      # content follows the fingers
acceleration = "flat"       # default "adaptive"
speed = 0.0                 # -1 to 1
scroll_speed = 1.0          # 0.1 to 10 times as far
[touchpad]
natural_scroll = true
tap_to_click = true
```

Only what changed is redrawn; a fullscreen app goes to the screen
as it is, with variable refresh while it draws steadily (a game, a
video; not a still picture) where the monitor can switch it without going
dark. Ctrl+Alt+F1 to F12 switch consoles and back. Super+Shift+Q
leaves: the apps close and the console returns. Everything Live and the Floor say is kept in
a numbered, dated log per session in `~/.local/state/livspeil/logs`
(`latest.log` is the newest). Read it without starting Live with
`livspeil logs`, follow it with `livspeil logs -f`, or use `livspeil logs N`
for session N (`-f` prints a separator line when a new session starts). Logs
are readable by you only (mode 0600, in a 0700 folder), and control
characters in them (escape sequences, C1 controls, bidi overrides) are shown as `^[`, `<U+009B>` and so on when
the output is a terminal. `RUST_LOG=debug livspeil wake` enables more detail.

### Check the machine

```sh
livspeil doctor
```

Doctor reports the GPU, driver, connected monitor and modes. Variable
refresh is listed as not probed (the kernel has no read-only file for it).
Whether a desktop is running is decided as `wake` does, by connecting to its
display socket, so a stale `WAYLAND_DISPLAY` does not count. It is read-only: it
does not open a DRM device, start libseat, change a mode or take the seat.
The seat line is deliberately marked unverified because no read-only probe
can prove that a later libseat acquisition will succeed. Run it from any
desktop for metadata; `wake` belongs on a local text console.

### The launcher

mod+Space opens a search over your apps (their `.desktop` files in
`~/.local/share/applications` and `/usr/share/applications`), floating near
the top. Type to filter, Up and Down to choose, Enter to launch; or
click an app. Escape (or
mod+Space, or a click outside) closes it. With nothing typed the apps you
opened last come first; they are kept in
`~/.local/state/livspeil/launcher.toml`. Installed apps start only in nested
Live (`make try`, Linux), on the shown workspace; terminal apps (htop) open in
Alacritty. In augmented Live the launcher lists your apps but starts none of
the installed ones (they would open on the desktop Live runs in), and says so;
the apps built into Livspeil (Settings, the sample window) start everywhere.

### The dock

At the bottom are, from the left, the icon that expands the dock, the search, the
apps you keep and the others that are open. A click on an app starts it, or shows its window
used last; clicked again, its next one. A line under the icon says that it is
open, a longer one that it is in use, a faint one that its windows are
minimised. Right-click for its windows, a new one, "Keep in dock" and "Quit".
Drag an app to move it, out of the dock to take it off.

Expanded, the dock shows all your apps on a board: click one, drag it into the
dock, or type to search. The same icon, Escape or a click outside close it. The
apps you keep are in `~/.local/state/livspeil/dock.toml`; the sizes are
`[components.dock]` in `theme.toml`. Over a fullscreen window the dock is gone,
and comes when the pointer reaches the bottom edge; not over a game that holds
the pointer.

mod+M minimises a window; its icon in the dock brings it back.

## Try the gallery

```sh
cargo run -p livspeil-ui-gallery            # opens on Buttons
cargo run -p livspeil-ui-gallery -- dock    # or any page by its slug (below)
```

`cargo run -p livspeil-ui-gallery -- --gpu-info` prints the GPU backend,
adapter, driver, surface formats and usages, and which backdrop-blur path
is chosen (see `docs/ui-host.md`, "Backdrop blur paths"); paste it into
bug reports.

A window with a Frost sidebar of pages and a toolbar opens (Metal on
macOS, Vulkan or OpenGL ES on Linux). The sidebar is grouped and scrolls
when the window is short:

| Group | Pages (slug) |
|---|---|
| Controls | `buttons`, `toggles`, `radios`, `sliders`, `text-fields`, `select` |
| Containers | `scroll`, `dock`, `menus`, `node-canvas` |
| System | `materials`, `typography`, `motion`, `theme` |

Things to look at:

- **Toolbar**: Dark/Light, Simple/Pro density, material tier T0/T1/T2,
  Reduce motion and Reduce transparency. Everything changes live.
- **Keyboard**: Tab and Shift+Tab reach every control (focus ring);
  Space/Enter press; arrows step sliders, radios and segments;
  Cmd+1..9 and Cmd+0 (Ctrl on Linux) switch to the first ten pages
  (Buttons to Node canvas).
- **Pointer**: a pointing hand over buttons and toggles, an I-beam over
  text fields, a resize cursor over sliders, number fields and dock
  splitters. Drag a number field sideways to scrub (Shift ×10, Alt ×0.1)
  and watch the preview box move.
- **Text fields**: the caret blinks only while a field is focused (and
  stops after 15 s without input); IME candidates appear at the caret;
  copy and paste use the system clipboard. Georgian and Arabic samples.
- **Scrolling**: a scroll view (trackpads move 1:1 with rubber banding and
  momentum, wheels and keys glide, overlay scrollbars) next to a virtual
  list of 100,000 rows that only builds the rows in view. Focus the list
  and press End.
- **Panels & dock**: a mini editor (layers, viewport, inspector,
  timeline). Drag the splitters, double-click one to reset it, and use the
  switches to collapse a side.
- **Menus**: a menu bar (shortcuts, check marks, a submenu, disabled
  items; F10 and Alt+F/E/V from the keyboard) and an area with a context
  menu (right-click, or focus it and press Shift+F10).
- **Node canvas**: the sample graph (pan with Space-drag or two fingers,
  Ctrl/Cmd+scroll to zoom, drag from a port to connect); switch the toolbar
  to "Stress · 500" for 500 nodes and 750 links, then Fit.
- **Materials**: Solid, Frost, Glass and Ink over stripes; switch tiers
  and Reduce transparency to compare.
- **Motion**: drag Response and Damping, press Animate; change the
  profile, the global speed and Reduce motion.
- **Screen readers**: VoiceOver on macOS (Cmd+F5); Orca on Linux (below).
  The window is named "Livspeil Gallery"; pages are tabs, every control
  has a name, value and state, and actions (press, increment, set value,
  focus) work.
- **Hot reload**: edit `~/.config/livspeil/ui/{theme,motion,keymap}.toml`
  (see `docs/configuration.md`) while it runs; the toolbar follows.
- **Idle**: when nothing moves the process draws no frames.
- **Frame HUD**: F3 shows or hides a frame-time overlay (bottom right),
  F4 writes a summary and the per-frame CSV of the last 10 s to the frame
  log (on macOS hold fn for F3 and F4). Start with it visible using
  `--hud` or `LIVSPEIL_HUD=1`. It shows FPS, interval avg/p95/max, late
  frames (interval over 1.5x the median), the CPU phases (build, paint,
  encode, submit, acquire, present), wgpu backend, adapter, driver,
  present mode, surface format, frame latency, scale factor and monitor
  refresh rate. The log is `$XDG_STATE_HOME/livspeil/gallery-frames.log`
  (`~/.local/state/livspeil/` by default; `~/Library/Logs/livspeil/` on
  macOS); the path is printed at startup. Send that file when reporting
  stutter. `LIVSPEIL_PRESENT_MODE=fifo|mailbox|immediate|auto` (or
  `--present-mode=`) and `LIVSPEIL_FRAME_LATENCY=1..3` change how frames
  are presented; the HUD shows what the surface actually uses. Details:
  `docs/ui-host.md`, "Frame HUD and frame log".
- **Window**: on macOS the gallery draws its own titlebar under the
  transparent native one (drag it to move the window, double-click to
  zoom). On Linux the window keeps the system's decorations.

### On Linux

The window works on Wayland and X11. Packages (plus a Rust toolchain and a
C toolchain with `pkg-config` for the build):

- **Arch**: `vulkan-icd-loader`, the Vulkan driver for your GPU
  (`vulkan-radeon` for AMD, `vulkan-intel` for Intel, `nvidia-utils` for
  NVIDIA), and `fontconfig`. `mesa` provides the OpenGL ES fallback.
- **Debian/Ubuntu**: `mesa-vulkan-drivers libfontconfig1-dev` (plus your
  vendor's driver on NVIDIA).

Building the whole workspace on Linux also compiles the Floor
(`livspeil-floor`), which needs the xkbcommon development files
(`libxkbcommon` on Arch, `libxkbcommon-dev` on Debian/Ubuntu). Its `tty`
feature additionally needs libseat, libinput, udev, GBM and DRM
(`seatd libinput systemd-libs libdrm mesa` on Arch;
`libseat-dev libinput-dev libudev-dev libgbm-dev libdrm-dev` on Debian).
macOS never builds the Floor.

winit 0.30 picks the backend itself: Wayland when `WAYLAND_DISPLAY` (or
`WAYLAND_SOCKET`) is set and not empty, otherwise X11 through `DISPLAY`.
There is no `WINIT_UNIX_BACKEND` any more. To use X11 (XWayland) from a
Wayland session, clear the Wayland variables for the run:

```sh
WAYLAND_DISPLAY= WAYLAND_SOCKET= cargo run -p livspeil-ui-gallery
```

In an X11-only session, or an `env -u WAYLAND_DISPLAY` shell, X11 is used
anyway. On compositors without server-side decorations (GNOME) winit draws
its own title bar (without a title text: no fonts are bundled for it).
`WINIT_X11_SCALE_FACTOR` overrides the scale factor on X11.

Accessibility uses AccessKit's AT-SPI support: start Orca (Super+Alt+S on
GNOME, or run `orca`; Arch package `orca`, which pulls in `at-spi2-core`)
before or after opening the gallery. The tree is sent once a screen reader
enables the accessibility bus.

Screenshots of every page (no window needed): `cargo xtask shot
gallery-buttons-1x` (or `--list`), written to `target/shots/`.

## Develop

```sh
cargo xtask check   # fmt, clippy -D warnings, tests, then cargo-deny and reuse lint if installed
```

Optional tools: `cargo install cargo-deny`, `pip install reuse`.

Debug builds optimize third-party dependencies (see `Cargo.toml`); judge
smoothness and measure only with `--release`.
