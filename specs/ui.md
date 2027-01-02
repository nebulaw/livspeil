<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# Livspeil UI Spec v0

Livspeil UI (formerly "Livkit", renamed in D34) is the UI toolkit and design system for Livspeil (decision D23). Own renderer, own widgets, own motion. No Qt/QML, no Bevy UI. Dark-first, macOS-grade craft, but faster. Numeric values are starting points to be tuned in the gallery. Rev 3 (2026-11-26): section 15 records what is built; section 16 the resolved decisions.

Naming: Rust crates `livspeil-ui-*`; npm scope `@livspeil/ui` reserved for the TypeScript bindings and Charm UI helpers; config under `~/.config/livspeil/ui/`. Published Rooms and Charms can use the toolkit, which is why it is MPL-2.0 (D33).

## 1. Principles
1. Response before beauty: visible feedback in the same frame as input, then settle.
2. Nothing blocks input. Every animation is interruptible and retargetable; styles keep velocity.
3. Few materials, used consistently. Restraint over decoration.
4. Everything is a token and everything is configurable by plain files (system-wide settings UI is a later project, not in this plan).
5. Accessible from the first widget (AccessKit), not retrofitted.
6. Cheap by default: render on demand, damage-tracked, blur cached, tiers degrade gracefully.
7. Agents can see it: every component renders headlessly to PNG.

## 2. Crates
| Crate | Purpose |
|---|---|
| `livspeil-ui-core` | entities/models, view tree, diffing, focus, input routing, animation driver, frame loop |
| `livspeil-ui-render` | wgpu renderer: display list, batching, effects (shadow, blur, grain); CPU reference renderer |
| `livspeil-ui-text` | shaping, layout, glyph atlas, editing primitives (on Parley) |
| `livspeil-ui-icons` | the embedded Boxicons set and its coverage rasterizer |
| `livspeil-ui-layout` | Taffy integration plus custom layouts (dock, infinite canvas) |
| `livspeil-ui-theme` | tokens, materials, motion profiles, config loading and hot reload |
| `livspeil-ui-paint` | paint bridge: view scene to display list, cached shaping, atlas uploads |
| `livspeil-ui-widgets` | the widget set (section 9) |
| `livspeil-ui-a11y` | AccessKit tree building and actions |
| `livspeil-ui-host-winit` | desktop host, first-class on Linux (Wayland, X11) and macOS (D51), used by the gallery and Dream Mode app |
| `livspeil-ui-host-bevy` | render-graph node and input bridge for embedding in the World (not built) |
| `livspeil-ui-host-wayland` | layer-shell host (smithay-client-toolkit) for the Shell; Linux only (not built) |
| `livspeil-ui-gallery` | component gallery app |
| `livspeil-ui-shot` | headless screenshot renderer and golden diff tool |

License: **MPL-2.0** (D33, "choose the loose option, relicense later if needed"). File-level copyleft keeps improvements to the toolkit open while letting published scenes, Charms and third-party apps use it under any license. The CLA's open-source lock keeps later relicensing possible within free licenses.

## 3. Rendering
- **Display list** of primitives produced from the view tree each dirty frame:
  - `Quad`: rect with continuous-corner (superellipse) radii, fill (solid or gradient), inner hairline border, shadow stack, clip, opacity, transform.
  - `Glyphs`: text runs from the glyph atlas.
  - `Icon`: atlas-backed, tinted. `Image`: pixels the UI holds, in their own colors; drawn as a `Surface` is, from a texture kept while frames show it.
  - `Backdrop`: a region that samples and blurs what is behind it.
  - `Surface`: an external texture (the 3D viewport, a world preview).
  - `Curve`: a stroked cubic Bézier (node canvas wires), one instance each; there is no general path primitive. Data formats: `ui-frame-pipeline.md`, section 4.5.
- **Batching**: sort by layer; one instanced pipeline for quads (SDFs in the fragment shader), shadows, sprites and curves, so painter order costs no state changes; batches break at backdrops, glyph atlas changes and runs of curves.
- **Icons are not drawn with Vello.** Boxicons are simple filled paths, so they are rasterized once per needed physical size into an alpha atlas (zeno, the glyph rasterizer; the atlas is the glyph atlas), cached, and tinted at draw time. Vello is reserved for the Design Studio canvas (vector content), not for UI chrome.
- **Blur**: dual-Kawase at half or quarter resolution, per-region, cached while the backdrop region and the content under it are unchanged (caching not built yet). Quality by tier: T2 radius ~24 px at half res; T1 ~12 px at quarter res; T0 none (opaque tint).
- **Grain/dither**: tiled noise overlay on large gradients and blur surfaces to prevent banding.
- **Color**: UI chrome composited in gamma-encoded sRGB; 3D scene in linear; conversion at the `Surface` boundary. HDR/wide gamut later.
- **Frame loop**: render on demand. Nothing dirty and nothing animating means no frame. The animation driver requests the next frame only while something is moving. Present mode and frame latency configurable (target latency = 1 frame). Damage rectangles limit redraw where the host supports it (not built yet).
- **Determinism for tests**: golden screenshots are rendered by the CPU reference renderer, so they are identical on every machine; the wgpu renderer is compared against it within tolerance (lavapipe in Linux CI, GPU tests serialized).

## 4. Text
- Shaping/layout on Parley 0.13 with skrifa/zeno rasterization; variable fonts.
- Families (D99, D127, D131): Inter 4 (the variable file's family is `Inter Variable`, weight 100 to 900 and optical size 14 to 32, with its drawn italic) for interface and body text, with `tnum` for parameter fields, and for headings and display (`Element::heading`, the display role `FontRole::Display`, keeps its role and draws in the same face); Geist Mono, Fraunces and Caveat are the monospace, serif and cursive generics where present. Inter covers Latin, Cyrillic, Greek and the key symbols, and draws what the other bundled faces lack of them (the mono's Greek); Noto Sans Georgian and Arabic cover those scripts. A face with an optical size axis (Inter, Fraunces) follows the text size: Inter draws its Text cut at 14 px and below, its Display cut at 32 px and above, and blends between. The type is the person's (D128): `theme.toml` names the family of each role (sans, display, mono; `[fonts.<role>]`), Livspeil's when left out. What Livspeil knows about a family (its tracking, a constant or a rule of the size, the weights its named weights draw at, the axes and features it is set with) is data, a font profile in the theme (`livspeil_ui_theme::Typography`, `FaceProfile`); the text engine reads profiles and no family's behaviour is code. A family that is missing or unreadable draws in Livspeil's default for the role, with a notice; a named weight draws at the nearest face by CSS font matching and nothing is synthesized, so a family without an italic draws upright. The installed families are listed once, on the first ask (Settings, Appearance, Font), never at start.
- Compiled in (`bundled-fonts`): the two defaults and the fallbacks, so the default type needs no files and renders the same everywhere. Every family ships as files with a release, each with its `OFL.txt`.
- Glyph atlas with grayscale antialiasing (no LCD subpixel), gamma-correct blending, subpixel positioning on HiDPI.
- No frame is lost to its text (A139): the atlas (1024 texels square at first) holds every glyph of a frame; a frame that does not fit empties it, then doubles it up to the device's largest texture (`TextContext::set_max_atlas_size`, at most 8192), and a frame that fits not even that draws what fits and leaves the rest out, logged once. Growing is chosen over drawing part of a frame because the pixels stay right: a larger atlas costs memory (4 MB at 2048) only while content needs it, while dropping glyphs would lose text the person is reading. The painter shapes and rasterizes no text or icon wholly outside its clip, so a long list costs its visible rows.
- Text input: caret, selection, IME (winit IME events; Wayland text-input v3 in the layer-shell host later), bidi, clipboard.
- Never hand-roll shaping or bidi.

## 5. State and views
- GPUI-style: state lives in `Model<T>` entities; views are cheap functions that build an element tree; `notify` re-renders only views that observed the model; the element tree is diffed into a retained layout/render tree so layout and GPU buffers persist.
- Why not immediate mode: complex panels (inspector, node canvas, timeline) need persistent state, virtualization, accessibility identity.
- Stable `ElementId`s everywhere (needed for AccessKit, animations, focus).
- Xilem-style diffing was considered; models + views is built and kept.
- Positions that change every frame (pan, zoom, scroll) are layers: compositor properties that change without rendering a view or running layout (`ui-frame-pipeline.md`, 4.1).

## 6. Animation and motion
- One `Animatable<T>` abstraction (floats, vectors, colors in OKLab, transforms). A change moves with a **style**, given as data: a **spring** (`response` seconds, `damping` ratio) or a timed **curve** (`duration`, easing).
- One evaluator (`livspeil-ui-theme`, `motion/eval.rs`) runs both, for `Animated` and for scrolling: value and velocity are pure functions of the time passed in.
- Livspeil's built-in profiles (`snappy`, `fluid`, `calm`) are bounded timed curves. Springs remain available as an explicit custom-profile style; the settled theme/core boundary clamps those springs for ordinary key, button, menu and workspace changes, while pointer-release paths can retain their damping.
- Retargeting preserves value and velocity, for curves too. A curve from rest follows its easing. `Settle`, the curve of windows, continues a motion in its own shape with the speed added, so it is as quick from any speed as from rest (what a critically damped spring does, but bounded and never past the target from ordinary speeds). Any other curve that continues a motion is a cubic Hermite from the current value and velocity to the target at rest: moving fast for the distance left, it shortens to `3 * distance / speed` (never below a quarter of its duration), which keeps it from overshooting toward the target and keeps the excursion short away from it; with no distance left it bumps out and back. A value's components share one duration, set by the one that travels most, so a retarget along a line stays on it; a slower component that is fast for its own distance may pass it and come back. A settling scroll never passes its target and never goes past the overscroll limit, in any style.
- Interrupting (D106): `interrupt` is a property of each kind of change (open, close, send, move, resize, workspace, nudge, fade): `continue` starts the new motion from what is seen, at its speed; `finish` lands the running one at its end at once and starts the new one there. Built in: `continue`, except `finish` for workspace. `motion.toml` sets it with `interrupt` (all kinds) and `[changes.<kind>] interrupt`; a person's kind setting beats their all setting, which beats the built-ins (`MotionConfig::resolve_interrupt`). A grab by finger or pointer (`How::Grab`) always continues and keeps the running velocity. The tree applies it in `apply`; no caller does, but for the crossfade of workspaces, which always goes on (`specs/desk.md`).
- Every motion ends within 60 s; a number that is not finite ends it at its target.
- Gestures hand their release velocity to the motion.
- Layout animations (shared-element, FLIP-style) provided by the framework, not hand-coded per widget (not built yet).
- **Config**: plain TOML, hot-reloaded, exact values, because the owner wants exact configuration:
```toml
# ~/.config/livspeil/ui/motion.toml
profile = "snappy"          # snappy | fluid | calm | off
speed = 1.0                 # global multiplier; 0 = instant
reduce_motion = false       # replaces movement with fades
interrupt = "continue"      # continue | finish, for every kind of change

[changes.workspace]
interrupt = "finish"         # open close send move resize workspace nudge fade

[changes.move]
speed = 1.0                  # on top of the global speed; close and send are 1.18

# Built-in profiles resolve to bounded curves. Existing spring syntax remains
# valid for an explicit custom style; for example:
# profile = "springy"
# [profiles.springy]
# micro    = { response = 0.10, damping = 0.90 }   # hover, press, toggle
# standard = { response = 0.16, damping = 0.86 }   # menus, popovers, selection
# large    = { response = 0.26, damping = 0.82 }   # panels, window tokens, camera moves

[overrides.windows]
speed = 1.2
```
- Budgets: at most two large animations at once; micro animations never allocate; Calm profile and Reduce Motion share one code path.

## 7. Tokens (starting values)
- **Spacing**: 2, 4, 8, 12, 16, 24, 32 (4 px base).
- **Radii**: xs 4, sm 6, md 10, lg 14, window 12 (continuous corners).
- **Type** (Inter, headings too, by default; the person's family per role, D128): 11, 12, 13, 15, 17, 22, 28; weights 400, 500, 600 (what each draws at is the family's profile); body text is 13, emphasized body and control labels 15. One set of sizes (D130).
- **Row height** (lists, tables and controls): 32.
- **Icon sizes**: 14, 16, 20, 24.
- **Color roles (dark-first, OKLCH)**: `surface.0..3` neutral (chroma 0): dark L ~0.10, 0.15, 0.19, 0.23; light #FAFAFA then L ~0.95, 0.92, 0.89 (D59, D62). `text.primary/secondary/tertiary` (high, 62%, 42% alpha), `accent` (neutral by D84: near white in dark, near black in light; clamped for contrast), `danger`, `warning`, `success`, `focus-ring`.
- **Elevation** (shadow stacks): e1 `0 1 2` + low alpha; e2 `0 4 12` + `0 1 2`; e3 `0 12 32` + `0 2 6`; e4 `0 24 64` + `0 4 12`. Always two layers: ambient plus contact. The dark scheme has its own, stronger stack; on black, depth also comes from neutral light: `highlight.top` (white 0.08), `edge.focused` / `edge.unfocused` (white 0.14 / 0.06), and list highlights use `highlight.row`.
- **Tracking**: the family's profile's, `em + scale * e^(-decay * size)` em (a constant when `scale` is 0). Inter takes none at any size (D131): its optical size axis draws the Display cut's tighter spacing, which is what Inter 3's dynamic metrics (`-0.0223 + 0.185 * e^(-0.1745 * size)`) added by hand; both together would tighten display sizes twice.

## 8. Materials
| Material | Use | Recipe (T2) |
|---|---|---|
| Solid | dense tools, inspectors | surface.1/2, 1 px hairline (white 6% alpha), e1 |
| Frost | menubar, docks, sidebars, the launcher | backdrop blur 24, tint surface.1 at ~0.72, saturate x1.3, inner highlight white 8%, e2 |
| Glass | transient overlays, tooltips, menus | backdrop blur 16, tint ~0.5, top rim highlight 12%, e3 |
| Ink | text/controls directly over the scene | no surface; subtle text shadow for legibility |
T1 reduces blur radius/resolution and drops saturate; T0 and "Reduce transparency" replace blur with an opaque tint.

## 9. Widget set v0
Button, IconButton, Toggle, Checkbox, Radio, Slider, **NumberField with drag-scrub** (Houdini-style), TextField, Select, SegmentedControl, Tabs, List and Tree (virtualized), Table, Panel/Dock/Splitter, ScrollView (momentum, rubber-band, configurable), Menu/MenuBar/ContextMenu, Tooltip, Popover, Dialog/Sheet, Toast, **Titlebar**, ColorPicker (OKLCH), CurveEditor, **NodeCanvas** (infinite canvas, virtualization, minimap), Timeline (later), Viewport (embeds a `Surface`).
Auto-generated inspector: kernel `ParamSpec` to widgets (slider, scrub field, color, curve, file, enum).
Built so far: see section 15.

## 10. Input and accessibility
- Pointer, touch, keyboard, gamepad later; configurable keymaps (`Action` system, TOML), visible focus ring, full keyboard navigation, drag and drop, cursor shapes.
- AccessKit tree built incrementally from the view tree with stable ids. Test with Orca on Linux (AT-SPI) and VoiceOver on macOS.
- Settings that map to the same config system: reduce motion, reduce transparency, high contrast, text scale.

## 11. Hosts
- **winit**: gallery and the Dream Mode app window, on Linux (Wayland and X11) and macOS. On Linux it keeps system decorations by default; on macOS it draws the Livspeil Titlebar in a transparent full-size titlebar.
- **Bevy**: Livspeil UI renders as a render-graph node into the World's frame (shares the wgpu device); input forwarded from Bevy; bevy_ui disabled. (bevy_egui demonstrates the pattern.)
- **Wayland layer-shell**: separate process for the Shell; Linux only; uses ext-background-effect-v1 so the Floor blurs behind panels.
- **Floor-embedded**: open decision (see hub doc, Floor renderer options A/B/C).

## 12. Charms that ship UI (from D33)
Published scenes can carry their own widgets. A Charm UI is either (a) a node graph that outputs `Window`/`Scene` content using core widgets, or (b) an out-of-process script using the TypeScript or Python binding (`@livspeil/ui`) to describe views, rendered by the host. Option (b) is deferred (D38: v1 is node graphs only). Charms never receive raw GPU access; they get tokens, widgets and the `Surface` handle through the SDK. This keeps third-party UI themed, accessible and sandboxable.

## 13. Performance targets (hypotheses)
- Typical Dream Mode layout: UI CPU time per dirty frame < 1 ms on a modern desktop CPU (originally stated for an M-series Mac); GPU time of the whole UI < 1.5 ms at 1080p on an Intel Xe-class iGPU with T1 settings.
- Idle: zero frames, zero GPU wakeups.
- 120 fps scroll and drag on capable displays.
- NodeCanvas with 2000 nodes / 3000 links (headless, release, i5-12500T): 0.6–0.9 ms of CPU for a frame that pans or moves a node, 1.5 ms with the whole graph in view (`docs/benchmarks.md`). The frame pipeline that gets there is `ui-frame-pipeline.md` (D65).

## 14. Screenshot harness (`livspeil-ui-shot`)
- `cargo xtask shot` renders every registered scene (widgets, gallery pages, containers) at 1x and 2x and diffs against goldens in `crates/livspeil-ui-shot/goldens/`.
- Agents read the PNGs to iterate on visuals; golden changes are reviewed by hand.

## 15. Status as built (2026-11-28)
The original M1.1–M1.6 plan was re-cut into smaller PRs:

| Milestone | PR | What |
|---|---|---|
| M1.1 | #27 | renderer: SDF quads, shadows, gradients, dual-Kawase Frost/Glass blur, CPU reference; screenshot harness |
| M1.2 | #29 | text on Parley, editor with IME, glyph atlas |
| M1.3 | #28, #34 | core, Taffy layout (with upstream bug workarounds), theme and motion config with hot reload |
| M1.4 | #32 | paint bridge |
| M1.5 | #31 | winit host: pacing, IME, cursors, clipboard |
| M1.6 | #33 | controls: Button, Toggle, Checkbox, Radio, SegmentedControl, Slider, NumberField scrub, TextField, Select, Tooltip |
| M1.7 | #30 | AccessKit incremental trees and actions |
| M1.9 | #35 | gallery app (`cargo run -p livspeil-ui-gallery`); host fully wired |
| M1.10 | #36 | ScrollView, VirtualList, Panel, DockView, Menu/MenuBar/ContextMenu, Titlebar with window requests, Bézier wires, NodeCanvas over `NodeGraphModel` |
| M1.11 | #38 | gallery pages for containers and NodeCanvas; host applies window requests; Linux run docs |
| Round 14 | #39–#43, #45 | optional Linux AT-SPI feature; neutral colours and softer shadows (D59, D60, D62); popups fade without scaling (D61); bounded trackpad overscroll; macOS blur path and fallback (D63); IconButton styles, Tabs, Popover, Dialog/Sheet, Toast |
| M1.12–M1.14 | round 14 polish | Boxicons icon atlas (`livspeil-ui-icons`); tab overflow affordance, wrapped-text height, narrow gallery layouts; text moves with its box |
| M1.15 (frame pipeline) | #49–#51, #53 | measurement and budgets; compact instances and a curve primitive; layers and layout boundaries; NodeCanvas changes per node (`ui-frame-pipeline.md`) |

Not built yet: Tree, Table, ColorPicker, CurveEditor, Viewport, auto-generated inspector; layout animations; adaptive accent from the scene (the accent is only contrast-clamped); drag and drop between elements; Bevy and layer-shell hosts; damage tracking and blur caching; high contrast and text scale; NodeCanvas node delete, unlink-by-drag and keyboard navigation.

Icons (M1.12): the Boxicons icons named in its registry, from the whole core set vendored in `assets/icons/boxicons-core/` (MIT; until the A29 slice 7 commits, 49 icons of the website's 3.0.8 set under CC BY 4.0), are embedded in `livspeil-ui-icons`, parsed by a strict SVG-subset parser and rasterized with zeno. `PaintCmd::Icon` becomes one sprite in the glyph atlas, so the CPU and wgpu renderers draw it with the glyph pipeline (including its coverage gamma), snapped to physical pixels under translation and uniform scale (sizes in quarter-pixel steps). `IconButton` and `MenuItem` use them.

Checked in a real window by the owner on 2026-11-26 (Hyprland, Wayland, NVIDIA RTX 5070 Ti): the gallery works. The visual design is not yet at the target; polish comes late (D66).

Measured on that machine at 144 Hz (2026-11-28): the gallery scenarios hold the refresh rate.

Acceptance still open: Intel iGPU budget under T1, screen-reader pass (Orca and VoiceOver), macOS real-window check.

## 16. Decisions (resolved)
1. Models + views (GPUI-style) kept; built.
2. Text stack: Parley (D54; `docs/decisions/ui-text-stack.md`).
3. Goldens: CPU reference renderer, identical everywhere; GPU compared within tolerance.
4. Charm UI binding: graph-only for v1 (D38).
(License: MPL-2.0, D33. Name: Livspeil UI, D34.)
