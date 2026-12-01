<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# Livspeil 3D viewport (v0)

Status: **set aside** (D78, 2026-12-01). Accepted 2026-11-29 (D71–D76); the
spike (V0) passed (section 7.1) and V1 to V4 were built (section 7.2). D78
removed `livspeil-world` and Dream's scene view; they are in git history up
to commit `9cbd384`. The `Surface` primitive (V2) and the scene nodes (V3)
remain. Roadmap P2.

## 1. What it is for

Dream Mode edits a graph; it does not yet show the room the graph describes.
The viewport shows it: a 3D picture beside the node canvas that changes as
nodes are edited and as the clock runs.

Done when a room built in the app shows objects lit by a sun that moves
through the day and a lamp whose colour and strength its nodes drive.

## 2. What exists and what is missing

- The kernel reserves the port types `Geometry`, `Material` and `Scene`
  (kernel spec, section 4), but no value carries them. Nothing can say what
  is in a room.
- The kernel spec reserves "a Bevy adapter mapping cooked `Scene` outputs to
  ECS" (section 11). D11: Bevy, pinned, behind our interface.
- The UI spec names a `Surface` primitive and a `Viewport` widget; neither
  is built. Its Bevy host (the UI drawn as a node of Bevy's render graph) is
  meant for the World of the OS and is not built.
- `core.sky.sun_direction` already gives a unit vector with +y up, +x east
  and +z south, which is a right-handed, y-up frame, as Bevy's is.
- Bevy 0.20.1 (2026-10-28) uses wgpu 30, as Livspeil UI does. It needs Rust
  1.97.1; the workspace's minimum is 1.95, and CI checks the whole workspace
  with it.

## 3. How Bevy and the UI meet

**The app keeps its window and loop. Bevy renders off screen into a
texture on the UI's GPU device, and the UI draws that texture.**

- Bevy is given the host's instance, adapter, device and queue
  (`RenderCreation::manual`), so nothing is copied between devices.
- It runs without its window, input, UI and audio plugins and without
  pipelined rendering. The app calls it only when the picture must change.
- Livspeil UI gets a `Surface`: an element showing an external texture,
  clipped and composited like any other. It knows nothing about Bevy.

Why not the UI spec's way (the UI inside Bevy's frame): the editor would
then run on Bevy's loop and schedule, every UI frame would cost a Bevy
frame, and an app with no 3D view would still need Bevy. The UI's retained
frame pipeline (D65) stays as it is this way. The World, where a scene fills
the screen behind windows, is a different program and can still use the
other way.

**A frame is rendered** when the cooked scene changed, the view camera
moved, the viewport changed size, or the clock is playing. Otherwise the
last texture is shown and nothing is drawn.

## 4. How a room says what is in it

**Scenes are values, made by nodes.** A `Scene` value is an immutable,
cheap-to-clone description in plain data: no Bevy types, so the kernel stays
headless and a scene can be checked in a test or printed by the CLI.

A scene is a list of items:

| Item | Fields |
|---|---|
| object | shape (box, sphere, plane, cylinder) with its size; transform; material (base colour, roughness, metallic, emissive colour and strength) |
| sun | direction towards the sun, colour, illuminance in lux |
| point light | position, colour, power in lumens, range |
| camera | position, target, vertical field of view |
| environment | background colour, ambient colour and strength |

New nodes (each with its spec file and golden cases, as any node):

| Node | In | Out |
|---|---|---|
| `core.scene.shape` | kind, size, position, rotation, scale, colour, roughness, metallic, emissive, emissive strength | scene |
| `core.scene.sun` | direction, colour, illuminance | scene |
| `core.scene.point_light` | position, colour, power, range | scene |
| `core.scene.camera` | position, target, fov | scene |
| `core.scene.environment` | background, ambient colour, ambient strength | scene |
| `core.scene.merge` | four scenes, each optional | scene |

- Units: metres, degrees, lux, lumens, and cd/m² for the ambient light.
  Colours are OKLCH like every Livspeil colour; the adapter converts them.
- A shape's `size` is read by kind: a box's edges; a sphere's diameter `x`; a
  plane's width `x` and depth `z`; a cylinder's diameter `x` and height `y`.
- A root `core.output` of type `Scene` is what the viewport shows. With
  several, they are merged in node order. With none, the viewport says so.
  The app's node list offers it as `output.scene`.
- `merge` takes a fixed number of inputs because a node's ports are fixed
  and an input takes one link. Larger scenes chain merges. A variable number
  of inputs is a kernel change of its own and is not part of this.
- `Scene` values are only computed. They are never static values in a
  document, so the room format does not change. Scripts and WASM packages
  cannot read or make them yet.
- A scene is bounded (a fixed maximum number of items) so that a graph
  cannot ask for unlimited memory; past it, the node reports an error.

Rejected: nodes that name an engine object and set its properties (nodes
must be pure), and a fixed scene whose lamp is driven by an output of a
certain name (it would show only what the code already knows).

## 5. The adapter

New crate `crates/livspeil-world` (GPL-3.0-or-later): cooked scene in,
picture out. It depends on Bevy and the scene data; the kernel and the UI
crates depend on neither it nor Bevy.

- It keeps one engine entity per scene item and updates what differs, so a
  moving sun changes one transform and does not rebuild the scene. Items are
  matched by their place in the list and their kind.
- Meshes and materials are shared between equal items.
- Its interface is ours (D11): set the scene, set the view camera, set the
  size, render into this texture. Bevy types do not leave the crate.

## 6. In Dream Mode

### 6.1 Panes

The window is laid out like Houdini's build desktop: the picture is the
large pane, the parameters and the network are stacked on the right, and the
transport runs along the bottom.

```
┌ toolbar: room, edit and file buttons ───────────────────┐
│ Scene view                    │ Parameters              │
│                               │ (the inspector)         │
│                               ├─────────────────────────┤
│                               │ Network                 │
│                               │ (the node canvas)       │
├───────────────────────────────┴─────────────────────────┤
│ Playbar: rewind, play/pause, step · frame · time        │
└─────────────────────────────────────────────────────────┘
```

- Every pane has a header with its name and its own buttons.
- Splitters resize the panes; a double press restores a splitter. Focused,
  the arrow keys move it and Enter restores it. Panes keep their proportions
  when the window is resized.
- **Maximize**: Ctrl+B, or the button in a pane's header, gives the pane
  (with Ctrl+B, the one under the pointer) the whole window between toolbar
  and playbar, and back.
- The transport moves from the toolbar to the playbar, and what last went
  wrong is shown there, so a maximized pane does not hide it.
- Shortcuts act in the pane they belong to: Shift+A and Delete in the
  network, view controls in the scene view.
- Not yet: dragging panes elsewhere, tabs of several panes in one place,
  saved desktops. Pane sizes are not remembered between runs.

### 6.2 The scene view

- Orbit with a drag, pan with Shift+drag, zoom by scrolling; **Frame all**.
  This view camera is the app's, not the room's, and is not saved. **Room
  camera** looks through the room's camera node instead.
- Selecting and moving objects in the view is not part of this.
- If the GPU cannot run Bevy, the app says so where the picture would be
  and everything else works.

## 7. Slices

One pull request each.

- **V0: spike.** Throwaway code, kept on its branch: a lit cube rendered by
  Bevy on the host's device and shown in the Dream window. Measured on the
  owner's machine: frame time at 1280×720 and 2560×1440, start-up time,
  release binary size, clean build time and disk. The device features and
  limits Bevy needs are written down: the host now asks for WebGL-level
  limits, which will not be enough.

  **Pass mark**: Bevy runs on the shared device without workarounds that
  fight its design; the simple scene holds 144 fps at 2560×1440; the owner
  accepts start-up time, size and build time. If it fails, the viewport is
  drawn by a small renderer of our own on wgpu, behind the interface of
  section 5.
- **V1: panes** (section 6.1) in Dream Mode, with an empty scene view.
  Built.
- **V2: Surface** in `livspeil-ui-*`, with a host option for the device
  features and limits an app needs. The CPU reference renderer draws a
  placeholder, so goldens stay deterministic. Built (`docs/ui-host.md`,
  "Surfaces").
- **V3: scene values and nodes** in the kernel, headless. `livspeil cook`
  prints a scene. A new example room. Built: `examples/lit-room.room`.
- **V4: the viewport** in Dream Mode with `livspeil-world`. Built.

V1 and V3 do not depend on the others.

### 7.1 V0 result: passed (2026-11-29)

Branch `spike/bevy-viewport` (throwaway, not merged). Bevy 0.20.1 on the
owner's machine (RTX 5070 Ti, Vulkan). The scene: a ground plane, a spinning
cube, a sun and a point light, both with shadows.

| Measure | Result |
|---|---|
| Frame, off screen, waited for, 1280×720 | median 2.5 ms, p99 4.5 ms |
| Frame, off screen, waited for, 2560×1440 | median 2.7 ms, p99 3.4–3.9 ms (144 fps allows 6.9 ms) |
| Resize and the next frame | 2.5–3.5 ms |
| Start to first frame | 0.2 s; 0.6 s on the first run |
| Memory added | about 250 MB |
| Dream binary, unstripped | 31 MB to 134 MB (82 MB stripped) |
| Clean release build of the spike, 12 threads | 156 s |
| Packages in `Cargo.lock` | 542 to 709 |

In the Dream window the owner saw a good frame rate (no figures recorded) and
accepted the cost. No workaround against Bevy's design was needed.

What the adapter and the host must do:

- Bevy features: `std`, `async_executor`, `multi_threaded`, `bevy_asset`,
  `bevy_log`, `3d_api`, `bevy_render`, `bevy_core_pipeline`, `bevy_pbr`.
- Plugins: no primary window and no exit when none; synchronous pipeline
  compilation; `PipelinedRenderingPlugin` and `LogPlugin` off.
- The host asks for at least wgpu's default limits. Its present
  `downlevel_defaults` gives validation errors. With the default limits some
  effects (SSAO) stay off. Experimental features are never requested.
- Bevy takes over the device's error and device-lost callbacks, and its
  default handler quits the app on any GPU error, the UI's included. The
  adapter installs its own `RenderErrorHandler`, and the host stays in charge
  of what an error means.
- The picture is a texture of ours (`ManualTextureViews`), `Rgba8UnormSrgb`
  with an `Rgba8Unorm` view.

Not verified: OpenGL and older GPUs (creating the device failed before Bevy
was involved), the Intel iGPU, and a scene of real size.

### 7.2 As built (V4)

- `livspeil-world` is a `Stage`: give it a scene, a viewpoint and a size,
  and take the picture. It draws only when one of them changed, and until
  shaders still being made are ready, then rests.
- Rooms are looked at with one fixed exposure (EV100 8). Light amounts are
  physical, so a lamp that reads well at night needs tens of thousands of
  lumens. Exposure is not yet part of a room.
- What glows (emissive strength above 0) casts no shadow, so a bulb does not
  shut in the lamp inside it. The first sun and the first four point lights
  cast shadows.
- The last camera item is the room camera; the last environment item is the
  surroundings. Without a camera the view starts at a default viewpoint.
- Scene view: drag orbits, Shift or middle drag pans, scrolling zooms, F or
  Home frames all; dragging takes over from the room camera, and the header
  button returns to it. Opening another room returns to its camera.
- The engine starts with the first picture, so a window without a scene
  does not pay for it.
- With the lit room playing on the owner's machine (RTX 5070 Ti, release
  build, waited for): a frame takes 1.9 ms median and 2.9 ms p99 at
  1408×1280, 2.1 and 2.7 ms at 2560×1440.
- Not verified: a GPU other than that one, device loss, macOS drawing.

## 8. Testing

- Scene nodes: golden cases; invalid inputs; the item limit.
- Adapter: tests of the engine's entities after setting and changing scenes,
  without a GPU, including that an unchanged item is not touched.
- Rendering: a test on a real GPU, run locally, checking coarse properties
  (the lamp's side is brighter, its colour dominates). CI has no GPU, so
  pixels are not goldens: those tests skip there.
  `cargo test -p livspeil-world --test render -- --ignored` writes pictures
  of the example room to `target/shots/`; Dream's `viewport` test writes
  the whole window's.
- UI: `Surface` goldens with the placeholder; headless app tests that the
  viewport asks for a frame only when it should.

## 9. Decided (2026-11-29)

1. Bevy renders off screen on the UI's device; the app owns the loop (D71).
2. Rooms describe scenes with `Scene` values made by nodes (D72).
3. The workspace minimum is raised to Rust 1.97.1 when Bevy comes in (D73).
4. Shapes first; importing glTF models comes later (D74).
5. Panes as in section 6.1 (D75). The spike comes first.
6. MIT-0, which Bevy's dependencies use, is allowed for dependencies (D76).

Alternatives to Bevy considered: a renderer of our own on wgpu (the
fallback, section 7), Fyrox (renders with OpenGL, so it cannot share the
device), rend3 (archived), Filament and Godot through bindings, and
three.js (needs a browser or JavaScript engine inside the app). Bevy is
chosen for what the World will need later: models, materials, shadows,
animation. Only `livspeil-world` knows it.

## 10. Risks

- Sharing a device is a path fewer Bevy users take, and Bevy sets its own
  device callbacks (section 7.1). Device loss with Bevy on the device is
  untested.
- Bevy's releases change its API often; one pinned version, one crate that
  touches it.
- Build time, binary size and disk grow a lot (section 7.1).
- Older GPUs (D19) may not run it, or only in reduced form. The Intel iGPU
  laptop is still unmeasured.
- Rendering on the UI thread can delay the editor in a heavy scene. Moving
  it off the thread waits for a scene that needs it.
