<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# Livspeil desktop layers (v0)

Status: **accepted** (2026-12-11, D95), with the questions of section 7
still open. Not built yet. It outlines the
desktop's layers, what each is for, what it can do and how they fit, so
that modes (Debug now, Dream later), docked bars, popups and the
debugging suite (A28) are built on one structure instead of each adding
its own.

## 1. Why

Today `DesktopView` draws the menubar (which took the strip's place), the workspaces, the
windows and the client overlays in one view; the Debug mode (A27) wraps
it in a transform of its own; client popups are drawn inside their
window's picture, which clips them at the window's edge (A15). Each new
need (a mode, a bar, a popup layer, inspector outlines) would add one
more special case. One structure with named layers and slots removes
them.

## 2. The structure

```text
Shell                      the screen; never scaled or moved by a mode
├── Desktop                splits the screen into slots and the Stage
│   ├── Slot: top          each: an edge, an animated extent, content
│   ├── Slot: right
│   ├── Slot: bottom
│   ├── Slot: left
│   └── Stage              the scene and one workspace; a switch swaps it
│       ├── Scene          the authored room (Charms): the Desktop's,
│       │                  or the shown workspace's own when it has one
│       └── Workspace      a whole window-manager layer stack, one space
│           ├── Below      layer-shell background and bottom
│           ├── Windows    tiled and floating
│           ├── Fullscreen a fullscreen window
│           ├── Above      layer-shell top (client bars and docks)
│           ├── Popups     client menus and popups
│           └── Overlay    layer-shell overlay, X11 menus
└── System                 Livspeil's own UI: launcher, toasts, its
                           menus, the cursor, later the lock screen
```

### Shell

The root, in screen space. It owns the output size and scale and holds
the Desktop and the System layer. Nothing a mode does reaches it.

### Desktop

Owns the screen rectangle and divides it: four slots claim space from
the edges, and the Stage gets the rest. It is the one place that
computes "the slots grew, so the Stage is smaller". It knows nothing of
what the slots show.

### Slots

A slot has an edge (top, right, bottom, left), an extent (animated, zero
when empty) and content: a view contributed by its claimant. Claimants
are modes (their panels) and, later, docked bars the person adds. An
empty slot draws nothing and costs nothing. Slots at the corners: top and
bottom span the full width; left and right fill between them.

### Stage and workspaces

The Stage is the middle ground: the Scene, then one workspace at a time,
and a workspace is a whole window-manager layer stack (owner, December
11). The Scene is part of the Stage. By default it is the Desktop's one
Scene, shared by every workspace, and it stays while workspaces change:
switching swaps the stack in the Stage (the slide moves whole stacks over
the Scene) and nothing outside the Stage moves. A workspace may have a
Scene of its own instead; while that workspace is shown, its Scene
replaces the Desktop's, and a switch to or from it changes the Scene with
the stack. Every workspace's layers share
one coordinate space, the Stage's logical space, so hit-testing, popup
placement, constraints and drags have one source of truth. Hit-testing
runs from the top layer down; each layer says whether it takes the
pointer.

Surfaces that must not change with the workspace (a layer-shell bar,
a client's notification) are pinned: present at their layer in every
workspace's stack, and they stay still while the stacks slide.

| Layer | Purpose | Capabilities and rules |
| --- | --- | --- |
| Scene | The authored room (Charms), Live Mode's identity | Drawn by Live; takes the pointer only where the scene has interactive nodes |
| Below | Layer-shell `background` and `bottom` surfaces | Client pictures; ordered by the layer-shell contract |
| Windows | Windows, tiled and floating | Desk owns layout and policy; Live draws frames, motion and focus |
| Fullscreen | A fullscreen window | Eligible for direct scanout only when nothing is drawn above it and the Stage is unscaled |
| Above | Layer-shell `top` surfaces (client bars, docks) | Exclusive zones shrink the Workspaces area, as today |
| Popups | Client menus and popups (xdg-popup) | Positioned in Stage space from their parent's place; constrained to the Stage, not clipped to the parent window (A15, built: in their window's workspace stack, above its windows); hit-tested on their own |
| Overlay | Layer-shell `overlay`, X11 override-redirect menus | Above all client content |

### System

Livspeil's own interface: the launcher, toasts, its own menus and
tooltips, the cursor, later the lock screen and the session's notices.
Screen space, always on top of the Desktop, never scaled by a mode.

## 3. Modes

A mode is a configuration, not a layer: which slots it claims, with what
extents, and how the Stage fits the rectangle left. Live claims nothing.
Debug claims top and right. Dream claims what its editor needs. Entering
or leaving a mode animates the slot extents; the Stage follows. A mode
draws only inside its slots and, for inspector outlines and overlays, in
an annotation layer the Desktop places over the Stage in Stage space.

### 3a. The Debug mode is a canvas (December 12)

Debug claims a fixed header across the top and docks its panels around a
canvas: the inspector on the right and the timeline at the bottom, each
resizable and collapsible. The Stage is a frame on the canvas, zoomed and
panned freely (fit by default) and outlined; the frame shows the Scene
and every layer as the screen would. The Stage's size may differ from
the output's while the mode is open (an emulated screen: a preset, a
scale, the monitor's own modes or a custom size), given to the Desk and
the clients as a pretend output and undone when the mode closes. The
view never reaches a client. This answers question 2: the panels are
sized by the person, not by the Stage's shape. Plan and slices: the
board, A29.

## 4. How the Stage fits: scale or resize

When slots take space, the Stage can fit the smaller rectangle in two
ways, chosen per claim:

- **Scale.** The Stage keeps its logical size and is drawn smaller. No
  client is told anything: no reflow, no reconfigure, instant to undo.
  For transient claims: modes (Debug, Dream).
- **Resize.** The Stage's logical area shrinks: tiled windows re-tile,
  clients are configured to new sizes. For persistent claims: a bar the
  person docks and keeps.

Debug uses both: its canvas zoom is the scale path, and its emulated
screen (section 3a) is the resize path, transient because the mode undoes
it on close. Both go through the one Stage rectangle, so there is one path. When both
kinds are present, resize claims shape the Stage's area and scale claims
then fit that Stage into what is left.

## 5. Input, damage and scanout

- **Input.** The pointer reaches a layer through the same transform the
  layer is drawn with; drags are measured in Stage space (A27 fixed this
  for title-bar and edge drags).
- **Damage.** A change in a slot damages that slot only; a change in a
  Stage layer damages its rectangle in screen space through the Stage's
  transform; a slot's extent changing damages both.
- **Scanout.** Direct scanout needs a fullscreen window whose picture
  covers the screen exactly: an unscaled Stage with no slots claimed and
  nothing in the layers above.

## 6. What moves where (from today's code)

- `mount` builds Shell, Desktop and System; `env.root` becomes part of
  System (the overlay layer for Livspeil's own menus).
- `DesktopView` draws the slots and the Stage with its layers (built as one
  view, `stage_element`; a view of the Stage's own was not needed); the
  menubar lies over the Stage and keeps its room free (`Ask::ReserveTop`).
- `ModeView` (A27) becomes "a mode claims slots"; the panel size problem
  (the owner, December 11: Debug takes too much) is solved by the canvas
  (section 3a; A27's fixed `stage()` is gone).
- Client popups leave their window's picture for the Popups layer
  (A15, and it removes one cause candidate for A22).

## 7. Open questions for the owner

1. Answered (December 11): a workspace is a whole layer stack and the
   Stage switches between them. The dots are part of the menubar (December
   26, F14.1), which is the shell's and lies over the Stage.
2. Answered (December 12): Debug's panels are docked around a canvas
   and sized by the person (section 3a).
3. Do docked bars arrive in v0, or only modes?
