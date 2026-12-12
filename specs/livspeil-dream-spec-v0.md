<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# Livspeil Dream Mode app, first slice (v0)

Status: **accepted** (2026-11-28, D69). The kernel's position commands
(section 3), DM1 to DM4 are built. Roadmap P2; D18
(Dream Mode first as an app), D66 (experience before polish).

## 1. What it is for

The first program that is Livspeil rather than a component gallery: open a
room, see its graph, change it and watch the values move. It connects the
kernel (graph, commands, documents, cooking) to Livspeil UI, which have never
met.

```sh
cargo run -p livspeil-dream -- examples/sun-and-lamp.room
```

## 2. Scope

Three slices, one pull request each.

### DM1: open and watch

- Open the room named on the command line.
- The node canvas shows the root network: real node names, ports, port types
  and links, at the positions of the document's `meta`; nodes without one are
  laid out automatically.
- A subnet or Charm instance is one node (not entered yet).
- An inspector beside the canvas shows the selected node: each input with its
  value and where it comes from (link, expression, animation, set value or
  default), each output with its current value (colors with a swatch).
- Transport: play, pause, one frame forward, back to start; the frame number
  and time. Cooking follows the frame clock of kernel spec section 5.
- A node that fails to cook is marked, with the error in the inspector.

Done when the lamp color and intensity of `sun-and-lamp.room` visibly change
through a simulated day.

Built, with one gap: an input driven by an expression or an animation shows
its source but not its current value, which the kernel has no query for yet.

### DM2: edit

- Move nodes. Connect and disconnect (dragging off an input); only links the
  kernel would accept are offered.
- Edit unconnected inputs in the inspector: numbers, booleans, strings,
  vectors and colors as number fields; expressions as text, with the kernel's
  error shown. Animation channels are shown, not edited.
- Rename a node (its position entry and `ch()` paths follow).
- Undo and redo. A drag or a scrub is one step.
- Save, keeping comments as `livspeil fmt` does. An unsaved marker in the
  title; closing with unsaved changes asks.

Done when a room edited and saved by the app passes `livspeil validate` and
`livspeil diff` reports exactly the edits made.

Built. One field per unlinked input takes a value, `=expression`, or nothing
for the default, applied with Enter. "Unsaved" is shown in the toolbar (the
window title does not change yet). Saving refuses to overwrite a file that
changed on disk.

### DM3: build

- Add a node from a searchable list of the registered node types.
- Delete the selection.
- New empty room; save as.

Done when `sun-and-lamp.room` can be rebuilt from an empty room in the app.

Built; a test rebuilds it through the window.

- **Add**: the network pane's button, or Shift+A on the canvas (Space, held,
  pans there). The latest version of every type that can be in the root
  network, except Charm instances and empty subnets. The node goes to the
  middle of the view, named after its type (`add`, `add2`), selected.
- **Delete**: Delete or Backspace on the canvas; one undo step. Nodes that
  read each other in expressions go together; a node that a remaining one
  reads is kept, and the app says by which.
- **New** (Ctrl+N), also by starting without a room. Unsaved changes are
  asked about first.
- **Save as** (Ctrl+Shift+S), and Save for a room without a file: a typed
  path, `.room` added. It always writes a new room package and never over
  anything. The whole package comes along (for a lone room file, only
  `assets/` and `assets.lock`). A room that had no file takes the folder's
  name.

### DM4: keep and open rooms

- Rooms are kept in `~/Livspeil` (`$LIVSPEIL_ROOMS` moves it; D70). The
  folder is made when a room is first saved into it.
- **Save as** suggests a free name there; a name alone, or a relative path,
  goes there too.
- **Open** (button, Ctrl+O): the rooms of that folder, narrowed by typing.
  A typed path (with `/`, or starting `~` or `.`) lists the rooms of that
  folder, or the room or room file it names. Unsaved changes are asked
  about first; a room that cannot be read leaves the open one as it is.
- The window is titled after the open room.

Built. Rooms named on the command line are still relative to where the app
was started.

### Layout

Since the viewport's V1 the window is a Houdini-like set of panes (scene
view, parameters, network) between a toolbar and a playbar
(`livspeil-viewport-spec-v0.md`, section 6.1). The inspector described above
is the Parameters pane, and the transport is in the playbar.

### Not in these slices

Entering subnets and making Charms; the 3D viewport (Bevy); timeline and
animation editing; assets; scripts and WASM packages; dashed `ch()`/`out()`
wires; a file chooser that browses folders, or a list of recent rooms; visual
polish (D66).

## 3. Design

New crate `crates/livspeil-dream` (GPL-3.0-or-later, library and binary). It
depends on kernel and UI crates; neither side learns about the other.

- **Session**: the one owner of the document. Holds the `Graph` (which holds
  the node positions), the history, the cooker and the clock. All changes go
  through it as commands, so the canvas, inspector and menus cannot disagree.
  It is plain Rust with no UI dependency, tested headlessly.
- **Editor**: implements `NodeGraphModel` and owns the session, so a canvas
  edit is a command on the graph at once. It keeps only how the graph looks
  and records what changed for `changes_since` (frame pipeline P4).
- **Inspector**: a view of the session's selected node, built from the node's
  spec.
- **Cooking**: on the UI thread, once per frame while playing, the nodes of
  the shown network (so that a failing one is marked); the kernel's caching
  does the rest. Moving it off the thread waits for a graph that needs it.
- **Errors** are shown where they happen. No `unwrap`; a bad file is a
  message, not a crash.

Needed in existing crates:

| Crate | Addition |
|---|---|
| `livspeil-graph`, `livspeil-cmd`, `livspeil-room` | node positions as graph data with a `SetPosition` command (built) |
| `livspeil-graph` | ask whether a link is allowed without making it (built) |
| `livspeil-room` | write a changed document keeping the comments of the old text (built) |
| `livspeil-ui-widgets` | NodeCanvas: marking a failed node, disconnect, gesture end, delete; a searchable Picker (built) |
| `livspeil-cmd` | delete several nodes as one edit (built) |
| `livspeil-room` | create a room package (built) |
| `livspeil-graph` | the current value of an input driven by an expression or animation |

## 4. Testing

- Session: unit tests for every edit with undo and redo, and a differential
  test that random edits then save and reload give the same graph.
- App: headless `TestHost` tests of the flows above, and golden screenshots
  of the window with each example room.
- The `DemoGraph` canvas tests stay; the adapter gets the same
  retained-against-fresh test over random commands.

## 5. Settled (2026-11-28)

1. **Node moves are commands.** Positions are graph data with a
   `SetPosition` command, so a move is undone and journaled like any edit.
   They take no part in evaluation (kernel spec, section 3).
2. **Live values** are shown in the inspector only in these slices.
3. The crate and binary are `livspeil-dream`.
