<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# Livspeil: vision, decisions and the plan (hub)

Status: living doc. Rev 22 (2026-12-12). This file is the source of truth
for where Livspeil is going (the thesis), what was decided (the decisions)
and how we get there (the plan: two tracks, their areas and deliverables,
and the order). Open work against the plan, with its evidence, is on the
[board](board.md).

## Where things are

One home for each kind of information. Extend it; do not start another
document (`CLAUDE.md`, "Working together").

| Kind | Where |
|---|---|
| Vision, decisions, the plan, risks, open questions | this hub |
| Open work by plan area, evidence, seat checks waiting, done log | [`docs/board.md`](board.md) |
| How each component is built | `specs/` (index in [`specs/README.md`](../specs/README.md)) |
| Test ids and what each test proves | [`docs/desk-test-plan.md`](desk-test-plan.md) (the desktop); `*.node.toml` (nodes) |
| References | `README.md` (commands), `docs/nodes.md`, `docs/widgets.md`, `docs/ui-host.md`, `docs/ui-config.md`, `docs/accessibility.md`, `docs/script-protocol.md`, `docs/wasm-nodes.md`, `docs/benchmarks.md`, `docs/known-issues.md` (upstream bugs), `docs/api/` (generated) |
| Decision records with their evidence | `docs/decisions/` |
| How we work | `CLAUDE.md`, `CONTRIBUTING.md`, `docs/claude-code-playbook.md`, `DESIGN.md`, `docs/licensing.md`, `docs/free-software-pledge.md` |

## Thesis
Livspeil is an Arch-based OS with a creative platform built in. The desktop is whatever the user authors: from a plain, polished, macOS-like setup out of the box up to a procedural 2D/3D world. Two modes: **Live** (use) and **Dream** (edit, in place).
The product is the substrate (kernel), the editor (Dream Mode) and the UI system (Livspeil UI). Scenes are demos built with them, and scenes can be published together with their own Charms and widgets (D33).

Two tracks follow from it. A desktop people live in must first do
everything they take for granted from macOS, Windows, KDE and GNOME: run
their apps, show every frame on time, use their GPU, monitors and devices,
survive what goes wrong, and be configured and updated. That is **the
Foundation**: no invention, held to the best of those systems. On top of it
is what only Livspeil does: a desktop the person authors, Dream and Live
Mode, Charms, Rooms and the world. That is **the Livspeil track**, where
the vision grows. Where the two compete for the same hour the Foundation
comes first: nobody authors a desktop they cannot use.

## Where we are (2026-12-12)

- Built: the kernel; the UI kit; Dream Mode as a 2D editor of a room's
  graph (DM1 to DM4); the desktop model (Desk); and Live Mode, nested and as
  the owner's session from a text console, with the Floor serving Wayland
  and X11 apps on the owner's seat (NVIDIA RTX 5070 Ti, one 2560 by 1440
  monitor at 165 Hz with variable refresh).
- Accepted on the seat: Firefox in daily use, menus and popups, X11 apps
  opening focused and fullscreen, the Debug mode's speed (board, done log).
- Not good enough: fullscreen games (Minecraft updates only on input, A40),
  a still picture changing in fullscreen (feh, A38), browser video and
  frame rate (V05). Rendering and frame pacing (F2) is the first area to
  bring to the Foundation's bar.
- Since 2026-12-04 the work has been the Foundation for the owner's daily
  use; Dream Mode (L3) is paused.

## The plan

### How work moves

1. **Experience.** The area's deliverables: what users of the reference
   desktops take for granted, state by state, each with a check that says
   it is met.
2. **Architecture.** Does the design deliver each deliverable by
   construction? Where it does not, the design that does, written into the
   component's spec and reviewed by the owner.
3. **Slices.** Planned with the `livspeil:plan` skill, failing test first,
   tracked as board rows under the area.
4. **Seat.** The owner runs the checks; a deliverable is met when its
   check passes on the seat, and the result is recorded at once.

Work that does not trace to a deliverable waits, unless it is a crash or
loses data. When an area starts, step 1 is redone for it: its deliverables
are checked against the reference desktops (their behaviour, and their
source where it is open) and refined here.

### The states a Foundation deliverable must hold in

- **Placement**: floating; tiled; filling the work area; borderless (the
  app sized itself to the screen without asking for fullscreen, as many
  games do); fullscreen; hidden (another workspace).
- **What is over it**: nothing; its own menu or popup; another window's
  popup; a notification or the launcher; the pointer only (on its plane,
  or drawn); the Debug mode.
- **What it shows**: still; interactive (typing, scrolling); animation;
  video (24, 30, 60 fps); a game (its own rate, up to the monitor's).
- **Where its pixels come from**: Wayland shared memory; a Wayland GPU
  buffer; X11 through XWayland (GPU or memory); several surfaces (a video
  in a subsurface, a menu).
- **How the screen shows it**: composed by Live, or directly (direct
  scanout); at fixed or variable refresh.
- **The session**: running; another console and back; the GPU slow or
  reset; the app hung or crashed; Live restarted.

### Track F: the Foundation

The reference: macOS, Windows 11, KDE Plasma 6, GNOME 47 and 48, and
SteamOS's gamescope for games. Ideas, never templates. What all of them
share: an app's new frame is on the screen at the next refresh without
anything else happening; the screen does no work for content that does not
change; switching between apps and modes never shows a wrong frame; the
pointer and the keyboard always respond.

Each area has its experience, its deliverables (each with a check), and
where it stands. "Later" marks what the owner's daily-use scope of
2026-12-04 left out (screenshots, screen sharing, notifications, bars,
screen lock, app cursors, edge placement); it stays on the list so the
Foundation is whole.

**F1 Apps.** Every app family runs as it does on the reference desktops.
- F1.1 Every family works: GTK, Qt, Firefox, Chromium and Electron
  natively; X11 apps and games through XWayland (Steam, Wine and Proton,
  Minecraft); video players; with shared memory and GPU buffers. Check: the
  real-app probes in `real_clients` for each family, plus the seat matrix.
- F1.2 Clipboard, primary selection and drag and drop between any two
  apps, Wayland and X11.
- F1.3 Text input methods in apps.
- F1.4 Portals: file chooser, opening links, screenshots, screen sharing
  (Later).
- F1.5 Layer-shell clients (bars, launchers, wallpapers) and apps' own
  cursors (Later).
- Today: Firefox, GTK menus and X11 apps accepted on the seat. Open: S02
  (Minecraft's OpenGL start), S03 (XWayland start and recovery), S04 (the
  environment of launched apps), S07 (IME, layer popups, drag and drop),
  S09, V02; the clipboard between X11 and Wayland apps; X11 at scales
  above 1.

**F2 Rendering and frame pacing.** On macOS every app's frames go through
WindowServer at the display's rate, and a fullscreen app with nothing over
it goes to the display directly. On Windows a borderless game gets the
latency of exclusive fullscreen (independent flip), variable refresh works
for windowed and borderless games, and video uses overlay planes. KDE and
GNOME scan fullscreen windows out directly, add a third buffer when the GPU
falls behind, and KDE turns adaptive sync on for fullscreen apps and lets
games ask for tearing. gamescope gives games direct scanout, variable
refresh and an overlay that never disturbs their frames.
- F2.1 Every frame an app makes is shown, by itself, at the next refresh:
  in every state above, with no mouse move, click or other window needed;
  never shown twice when a new one is ready, never skipped while the app is
  under the monitor's rate. Check: a test client drawing at 30, 60 and 144
  fps in each placement and display path has every frame presented at the
  refresh after it, with no input; seat: Minecraft, vkcube and a video in
  fullscreen, borderless and windowed.
- F2.2 Fullscreen and borderless games play as on Windows and macOS:
  smooth at the monitor's or the game's rate, 99 % of frame intervals within
  half a refresh, no latency over direct scanout when nothing is over the
  game, smooth mouse look, variable refresh where the monitor has it, no
  tearing unless the game asks; borderless behaves as fullscreen; switching
  out and back is instant and leaves the game as it was. Check: the frame
  trace (F12.1) of a fullscreen and a borderless game holds direct scanout
  for the whole run with intervals in the bound; seat: Minecraft for five
  minutes in each mode.
- F2.3 Video plays without judder at 24, 30 and 60 fps, in a window and
  fullscreen, from the browser and from mpv; the window around it stays
  still. Check: the frame trace of a 24 and a 60 fps video; seat: the same.
- F2.4 Still content costs nothing and never flickers: when nothing
  changes Live draws nothing; a still picture changing (a slideshow, a page)
  shows the new picture once, with no flash, at fixed or variable refresh.
  Check: an idle desktop and a fullscreen still picture use no GPU work per
  refresh; seat: a feh slideshow in fullscreen, variable refresh on and off.
- F2.5 Budgets: an idle desktop draws no frames and uses almost no CPU; a
  fullscreen app shown directly costs Live no composition; no full-window
  CPU work per frame when a GPU is present; input reaches the screen within
  two refreshes when composed, one when direct. Check: the trace's counters
  in the tests above.
- Today: Open; the first area. A40 (Minecraft frames only on input), A38
  (feh; variable refresh "auto" not yet tried on the seat), V05, and the
  ownership and timing rows R02, R03, R05, R06, R08, R09, R11, T02 and T03 on the
  board. Not
  served yet: `wp_presentation`, `commit-timing-v1`, tearing control
  (A41), Live's GPU fence exported into release points; `fifo-v1` is answered when Live takes a frame, not when it is
  shown.
- The architecture review (step 2, next) must answer:
  1. Who owns the frame clock for app content? Today Live draws when its
     UI wants a frame and a screen buffer is free; does an app's new frame
     always make it want one, on every path (direct, composed, X11)?
     Minecraft says no.
  2. One presentation decision per refresh: which windows are composed,
     which go to a plane, whether refresh is variable, decided once from
     the whole screen's state, instead of rules reached from several places.
  3. One meaning of "shown": the vblank that put a frame on the screen,
     from which frame callbacks, FIFO, presentation feedback and buffer
     release all follow.
  4. One state machine per window's content: no picture yet, live, held
     during a change (F6.1), hidden, closing; where it lives and who
     changes it.
  5. Threads: what runs on the UI thread and what on a render or output
     thread, so that F5.1 holds when the GPU or an app is slow.
  6. Measurement built in: each frame carries its identity from commit to
     vblank, so the trace (F12.1) is a by-product.
  7. What the design deletes: today's parallel paths, flags and fallbacks.

**F3 GPUs and drivers.** It works at first boot on NVIDIA, AMD and Intel;
a driver update or GPU reset does not lose the session.
- F3.1 Live and apps give the same results on NVIDIA (proprietary and
  open), AMD and Intel (Mesa). Check: the seat checks of F2 on each vendor;
  format and modifier tests.
- F3.2 Hardware-decoded video is shown with no copy (NV12; 10-bit later).
- F3.3 A GPU reset or device loss is survived (with F7.1).
- F3.4 Hybrid laptops render on the right GPU (Later).
- Today: NVIDIA only; AMD and Intel untested (risk 7); T04, T05; tiled,
  disjoint and higher-bit-depth multi-plane layouts unsupported.

**F4 Displays.** Each monitor at its best mode, scaled for its density,
arranged by the person, plugged and unplugged at will.
- F4.1 The native mode at its highest refresh, the scale from the
  monitor's density (D94). Met on one monitor.
- F4.2 Several monitors: layout, hotplug, a window moving between monitors
  of different scales.
- F4.3 Variable refresh as F2 needs it, per monitor.
- F4.4 Rotation, mirroring, colour management, HDR, night light (Later).
- Today: one monitor; F4.2 waits for a second monitor.

**F5 Input and devices.** The pointer always moves and every key reaches
the right place.
- F5.1 The pointer moves at the monitor's rate whatever the apps do; a
  click lands where the pointer is drawn; keys go to the focused window;
  shortcuts work in fullscreen; no key stays stuck across a focus change;
  games get pointer lock and relative motion. Check: input tests through
  real keys and the pointer with a hung client and a slow GPU; seat: the
  same.
- F5.2 Keyboard layouts and switching, repeat, pointer speed and
  acceleration, touchpad tap and natural scrolling, set and applied live
  (with F9).
- F5.3 Touchpad gestures; tablets and touch screens (Later); gamepads
  reach apps.
- Today: layouts from `XKB_DEFAULT_*`, repeat, pointer lock and relative
  motion built. Open: T01 (the UI thread waits on the GPU after each
  frame), S06; the lock's cursor position hint, relative motion without a
  constraint, confinement to the client's region.

**F6 Windows, focus and menus.**
- F6.1 Changes of state never show a wrong frame: opening, closing,
  focusing, resizing, tiling, fullscreen and back, switching workspaces, a
  menu over a fullscreen app; the old picture is held at most until the
  new one is ready, then replaced in one step. Check: the transition tests,
  each also with a GPU and an X11 client; seat: Firefox, a GTK app and
  Minecraft through each change.
- F6.2 A new window opens focused where it belongs without stealing focus;
  attention is asked, not taken; menus open where they should, take the
  keyboard and close on a click outside, in every placement. Check: the
  focus and menu suites (menus accepted on the seat).
- Today: menus accepted. Open: A15 (menus past their window, D95), S05,
  A02 and R12 (a crop change without a new buffer); the owner's question on
  size animations (open questions).

**F7 Session and resilience.**
- F7.1 Nothing takes the desktop down: a hung or crashed app affects only
  itself; a slow or reset GPU does not freeze input; a console switch and
  back restores the screen, the pointer and the apps. Check: the
  disconnect, hang and device-loss tests; seat: a console switch to another
  desktop and back, a killed app.
- F7.2 Suspend and resume restore everything.
- F7.3 Live restarting keeps the session's apps (Later).
- F7.4 Lock screen; starting from a login manager; log out and power off
  (Later; today Live starts from a text console).
- Today: start from a console, console switching, the way back
  (Super+Shift+Q) accepted. Open: S01, T07, R04.

**F8 System services.** Audio (PipeWire: volume, devices, per app),
network, power and battery, Bluetooth, notifications, removable drives and
printing, visible and controlled from the Shell.
- F8.1 Notifications shown by the Shell.
- F8.2 Audio, network, power and Bluetooth status and controls in the
  Shell.
- Today: none in Live; the owner uses existing tools (Later).

**F9 Settings.** Every setting is discoverable, documented and applied as
it changes; a mistake is shown and the last good settings are kept.
- F9.1 Every setting has a documented file, key, default and range;
  changes apply on save. Check: a reference page kept true by a test;
  seat: change `vrr`, the scale and the pointer speed while running.
- F9.2 A Settings app (D27, D28; Later).
- Today: `rules.toml` and the UI kit's files apply live; `seat.toml` only
  at start, and there is no reference page (A39).

**F10 Updates and releases.** Updates as on macOS: offered, confirmed,
atomic, reversible.
- F10.1 Live runs from local releases and updates on confirmation (D93).
  Built; open: the owner's first real release (R20), S08.
- F10.2 System updates, the installer and the ISO (Later; P5).

**F11 Accessibility.** A screen reader, keyboard-only use, contrast,
zoom and reduced motion.
- F11.1 Livspeil's own UI is heard by Orca (the AccessKit tree is built
  and has never been heard; open question 2).
- F11.2 Zoom, high contrast and reduced motion (Later).

**F12 Observability.** A problem can be shown, not described.
- F12.1 One action saves the last seconds: per window, each frame from the
  app's commit through the Floor and Live to the screen, with the path it
  took and why; no private content unless asked. Check: the save holds the
  frames of a test run, each with its path and timings.
- F12.2 Structured logs (D96).
- F12.3 The Debug mode: inspect any part of the desktop live.
- Today: logs and the Debug mode in progress (A27 to A30, A33, T06); the
  frame trace does not exist (A42).

### Track L: Livspeil

The vision's own part. Each area grows with the vision; its deliverables
are written when it starts, the same way as the Foundation's.

- **L1 The UI kit** (Livspeil UI): built and in daily use. Open: the
  screen-reader pass (F11.1), a real-window check on macOS, the Intel iGPU
  measurement, the frame pipeline's P3 and P5 (D67), design polish late
  (D66; board C01 to C15).
- **L2 The desktop**: Live Mode's Desk and Shell (desk spec, desktop
  layers spec, D79 to D85, D95): floating and tiling, frames, workspaces,
  the launcher, the menubar (D20), modes (A27). Open: the launcher's look
  (behind Spotlight; to redo), its icons, localised names, desktop actions,
  and apps installed while Live runs; Motion Jump, workspace wrap, and the
  desk spec's L5 and L6; a snapshot for closing windows.
- **L3 Dream Mode**: built DM1 to DM4 (node editor and inspector on the
  real graph, building, saving and opening rooms); paused since
  2026-12-04. Next: entering subnets and making Charms, dashed `ch()` and
  `out()` wires, a timeline; then the Black Room (D10).
- **L4 The kernel, Charms and scripts**: the kernel is complete (P0).
  Next: the Charm SDK in use, third-party Charm trust (risk 12).
- **L5 Scenes and the world**: the authored desktop itself: a back layer
  under the windows and a front layer over them with input holes, window
  tokens (D14), 2D first and 3D later (Bevy set aside by D78;
  `specs/livspeil-viewport-spec-v0.md` is the design record); tiers T0 to
  T2 with fallbacks; a crashed world falls back to a static backdrop and
  the Safe scene; the calm governor.
- **L6 Publishing**: Room packages with their Charms and `assets.lock`,
  license checks, the store (free licenses only), and the owner's own room,
  The Room (D24).

### Order

Now:
1. F2: the architecture review against F2.1 to F2.5 (the questions
   above), written into the specs and reviewed by the owner; then its
   slices. A40 and A38 are its first seat checks.
2. F12.1, the frame trace, designed with F2, so every later problem is
   shown with evidence.

Next, for daily use: the open rows of F6, F5 and F7, then F1, F9 (A39) and
F10 (R20).

Later: F3 on AMD and Intel (with the iGPU laptop, open question 1), F4.2,
F8, F11 and the Later items; then the Livspeil track, starting with L3
once F2 and F6 meet their checks.

The phases of earlier roadmaps, for old references: P0 is L4 (done), P1 is
L1, P2 is L3, P3 is the Foundation with L2, P4 is L5, L6 and the tiers, P5
is The Room, the ISO, the installer and the store.

## Decisions log
Round 1
- D1 Audience: everyone; simple UI and presets for newcomers, graphs/scripts/full control for power users (Houdini-grade, approachable).
- D2 2D and 3D scenes; defaults look like a normal polished desktop.
- D3 Rust + Smithay core.
- D4 App windows stay flat; they interact with the world and vice versa.
- D5 Scripting: Python first, then TypeScript/JS, Lua.
- D6 No hardware floor imposed.
- D7 Solo dev with parallel Claude Code agents: thin kernel, small isolated tasks, strong tests, written specs.
- D8 Dream Mode edits in place.
- D9 Vocabulary: Charms, Dream Mode, Live Mode.
- D10 First demo: "Black Room" (minimal black setup, Dream Mode, Affinity-like feel).
Round 2
- D11 World runtime base: Bevy (pinned, behind our interface).
- D12 Own UI toolkit (no Qt/QML, no Bevy UI).
- D13 Scripts out-of-process (Python/TS/Lua); WASM and native nodes in-process.
- D14 Dream Mode windows: dim, or collapse to scalable icon rectangles ("window tokens").
- D15 Visual first; audio deferred (third clock reserved).
- D16 ~~Dev on macOS~~ superseded by D51; Intel iGPU Linux laptops are the baseline; NVIDIA later.
- D17 Open source, GNU license.
Round 3
- D18 Dream Mode first as a cross-platform app; OS pieces after.
- D19 Broad hardware compatibility, graceful degradation by tiers.
- D20 Dark-first; macOS-style titlebar; app menu actions in the system menubar; macOS feel but faster; configurable speeds.
- D21 GPL-3.0-or-later (DCO part superseded by D42).
- D22 Inter font; Boxicons (free licensed set) icons.
- D23 UI toolkit + design system (originally named Livkit; renamed in D34).
- D24 Flagship showcase: the owner's own room ("The Room").
Round 4
- D25 ~~Charm SDK under LGPL~~ superseded by D33.
- D26 Contributions require a CLA (DCO part superseded by D42).
- D27 First-party apps in v1: Dream Mode, Settings, Launcher. Everything else reuses existing apps, themed.
- D28 Motion is configured with exact numeric config files plus profiles. A system-wide settings UI is a future project.
- D29 CSD (GTK/libadwaita) apps accepted as they are; Floor applies uniform rounded masks, shadows, blur.
- D30 The Room's contents are deferred; simple placeholder builds are fine for now.
Round 5
- D31 Document format: KDL v2 (adopted).
- D32 Repo is `nebulaw/livspeil` (public) and Claude may modify it.
Round 6
- D33 MPL-2.0 for the SDK (`livspeil-node-api`, Python module, interface files) and Livspeil UI; core GPL-3.0-or-later.
- D34 "Livkit" renamed **Livspeil UI** (crates `livspeil-ui-*`, npm scope `@livspeil/ui`). "Charms" stays.
- D35 Open source is the key value: Stallman tradition with modern improvements.
- D36 CLA with an open-source lock; GPLv3 section 7 Charm exception approved in principle.
Round 7
- D37 Official store accepts free licenses only.
- D38 Charm UI in v1 is node graphs only.
- D39 The owner archives `nebulaw/livtk` personally.
- D40 M0.2 graph model built next (done).
Round 8
- D41 Work is parallelized: agents in separate git worktrees per track; the orchestrating session reviews, test-merges all open branches together, and opens one PR per track.
- D42 DCO sign-off dropped; the CLA remains the contribution agreement once its text is final.
Round 9
- D43 `core.sky.sun_direction` rejects `day_of_year` outside 1..=366.
- D44 Room files stay `format=1` when syntax is purely additive.
- D45 `ch()` reads another node's resolved *inputs* (parameters), Houdini-style.
- D46 Sinks for `livspeil cook`: root `core.output` nodes if any, else nodes without outgoing links.
Round 10
- D47 Finish Phase 0 before starting Phase 1 (done, including the deferred items).
- D48 `out("node/port")` reads computed outputs in expressions (built, PR #19); references are hidden edges; the editor will draw them as dashed wires (`Graph::expression_refs()`).
Round 11
- D49 Events use stateful nodes: events change per-cooker runtime state, exposed as value outputs; deterministic tick order; per-tick cap with overflow reporting; state is never saved in room files.
- D50 Node specs: Rust `NodeSpec` is the source of truth, mirrored by `specs/<id>.node.toml` (generated header + hand-written description and `[[tests]]`), verified by a test, refreshed with `cargo xtask node-specs`.
Round 12
- D51 The owner now develops on Linux (moved back from macOS). macOS stays a supported, CI-tested platform; the desktop host must be first-class on Linux (Wayland and X11) as well as macOS.
- D52 MSRV is Rust 1.95 (raised to 1.97.1 by D73); CI runs latest stable plus an exact-MSRV job. wasmtime stays on the 48.x LTS line.
- D53 BSL-1.0 is an allowed dependency license in `deny.toml` (needed by arboard's platform crates). Accepted by default; revisit if a policy reason appears.
- D54 Text stack: Parley 0.13 with skrifa/zeno rasterization; layout on Taffy 0.16 with our own workarounds for two upstream bugs (`docs/known-issues.md`); accessibility via AccessKit 0.25; desktop host on winit 0.30.
- D55 The repo ships a shared Claude Code setup (`.claude/`: permissions, `implementer` and `reviewer` agents, `/start-round`, `/land-branch`, `/fix-ci`) and `docs/claude-code-playbook.md`, so any Claude Code session reproduces the workflow.
D56–D64 were recorded outside this repository and still need to be copied
here. As cited by merged code and docs: D58 Floor window chrome and DMA-BUF,
and (with D64) the Floor spike; D59 neutral colours; D60 softer shadows and a
raised selection pill; D61 popups fade without scaling; D62 #FAFAFA light
surface; D63 blur fallback is never silent; D64 Floor spike.

Answers given in a local session (2026-11-26), numbers not yet assigned:
- Finish P1 polish before starting P2: the visual design is not there yet.
- The Floor spike is part of this round, as D64 records (confirmed
  2026-11-26). This replaces the earlier "not yet" answer from the same day.
- From 2026-11-26 the project is run from local Claude Code sessions and this
  document is the only decision log. New decisions start at D65.
- The hub doc, kernel spec and repository conventions are published in the
  repository (`docs/`, `specs/`).

Frame pipeline (2026-11-27)
- D65 Retained frame pipeline (`specs/livspeil-ui-frame-pipeline.md`): frame cost is proportional to what changed. Stages P0–P5, one PR each; damage tracking and blur caching (P5) wait for the Intel iGPU laptop.
Round 15 (2026-11-28)
- D66 Experience and features come first. Visual design polish is one of the last stages, after what is needed for the OS's features exists. The colours (D59) stay as they are. This replaces "finish P1 polish before starting P2" from 2026-11-26.
- D67 Frame pipeline P3 is recorded and postponed; it is looked at again with P5, once the Intel iGPU laptop is measured. Next is the Dream Mode app (`specs/livspeil-dream-spec-v0.md`).
- D68 When the Floor is built, it has to be good enough to replace Hyprland: the owner will run it instead and keep working from it.
- D69 The Dream Mode first slice is accepted. Node positions are kernel data edited by commands (undo, journal), not app state. Live values appear in the inspector only; the app is `livspeil-dream`.
- D70 Rooms are kept in `~/Livspeil` by default (`LIVSPEIL_ROOMS` moves it).
- D71 The 3D viewport is Bevy (D11) rendering off screen on the UI's GPU device; the app keeps its window and loop (`specs/livspeil-viewport-spec-v0.md`). A spike with a pass mark comes first; the fallback is a renderer of our own on wgpu.
- D72 Rooms describe their 3D scene with `Scene` values made by nodes.
- D73 The workspace minimum Rust version rises to 1.97.1 when Bevy comes in.
- D74 The viewport starts with simple shapes; glTF import comes later.
- D75 Dream Mode is laid out in panes after Houdini: scene view large, parameters and network stacked on the right, playbar below.
- D76 The viewport spike passed (viewport spec, section 7.1): the viewport is Bevy. MIT-0 is allowed for dependencies.
- D77 While the product is in development, work goes straight to `main`: no pull requests, and the `CI` and `Licenses` workflows are disabled on GitHub (they delayed every change). The local checks are the gate. Only the waiting is dropped: the quality bar is unchanged. REUSE is not checked meanwhile (new files still get SPDX headers). This lasts until the owner says to bring it back; see "Before production".
- D78 Bevy is set aside for now: the work is a 2D editor of the workspace, not 3D rendering. `livspeil-world` and Dream's scene view are removed (last in commit `9cbd384`); Dream keeps the network, parameters and playbar. The `Scene` values and `core.scene.*` nodes stay in the kernel. Live Mode starts as its own app, `livspeil-live`, whose desktop is a black window and nothing else; what comes next is decided step by step by the owner.
- D79 The desktop (`specs/livspeil-desk-spec-v0.md`) is system code, not a mock: a headless model (`livspeil-desk`) with commands, policy, layers and layouts, shown by `livspeil-live` now and by the Floor later. Clients are adversarial: they own their content and only ask.
- D80 Floating (macOS-like) by default, Dwindle tiling (Hyprland) as an option, keyboard first. Layers, their order, grids and the Shell's placement and style are authorable; only the trusted band (lock screen, permission prompts, recording indicators) is fixed above everything.
- D81 Window frames are drawn by the desktop, macOS-like, with two buttons on the right: arrange (click fills or restores, resting the pointer on it opens the arrange menu after 0.7 s; moving restarts the wait and a press cancels it, set by `arrange_menu_delay`) and close.
- D82 The desktop modifier is Alt (Option on a Mac keyboard) in the app, on macOS and Linux alike, and Super on the Floor. The app runs inside another desktop, which keeps Cmd (macOS) and Super (Linux compositors such as Hyprland) for itself.
- D83 One workspace by default, as on macOS; the person adds and removes more.
- D84 Default colours are black or near black and never tinted: surfaces, windows, frames and the desktop use chroma 0 (D59), from pure black up only a few small steps. This rejects the lighter grey ramp proposed in `docs/design-critique.md`, item 1. The accent and the focus ring are neutral too: near white in dark, near black in light. Colour stays only for danger, warning and success, for port types in the node canvas, and for what authors choose.
- D85 A tile split keeps the direction it was made with (across the longer side of the box it split); closing tiles or resizing the area never turns it. This is Hyprland's `preserve_split` behaviour, not its default. It keeps tiles from being pushed below the smallest window when a neighbour closes. A new tile splits the largest tile with room; when none has room for two tiles of at least 200 by 120, the window is refused and the person is told (spec section on tiling).
- D86 Live Mode is started with `livspeil wake [OPTIONS]`. The names stay Live (Live Mode, the `livspeil-live` crate and program); only the command says wake. The headless `livspeil` tool hands off to the `livspeil-live` program, so it never links the UI. The modes to come are options of that command: a window (macOS and Linux), `--nested` (a compositor in a window, Linux) and `--session` (the real session, Linux).
- D87 Augmented is Live as it runs today: a window on macOS or Linux with sample clients in process and Live's own layers. It stays the quick way to design and test the desktop, beside nested and session.
- D88 One small, isolated crate may use `unsafe`, only for GPU interop the safe APIs cannot do: importing client DMA-BUFs into wgpu and presenting to DRM/KMS. Everything else keeps `unsafe` forbidden. The crate is made when the first of these is built, reviewed on its own, and named in CLAUDE.md's hard rules then.
- D89 The Floor (`livspeil-floor`, GPL, Linux only) becomes Live's Wayland backend for `--nested` and `--session`: it serves the protocol and hands Live windows, buffers and input; Live stays the desktop (model, Shell, frames, motion) in all three ways. The Floor's own GLES renderer stays as research until Live draws everything.
- D90 App pictures from shared memory travel as one whole picture per window, lent between the Floor and Live: the Floor reads only the damaged rows with `pread` (never maps a client's memory), Live uploads only that part into a BGRA texture (XRGB drawn opaque) and gives the picture back with "frame done". New sizes are paced by the client's answers (ack and commit, 100 ms at most); focus and states go at once. Clients are told Live's scale (`preferred_buffer_scale`, `wp_fractional_scale_v1` with `wp_viewporter`). GPU clients get DMA-BUF next, through D88's crate. Why and how it compares with Hyprland: `specs/livspeil-floor-spec-v0.md` (part 3).
- D91 GPU buffers (DMA-BUF) are shown with no copy. `livspeil-gpu-interop` is D88's crate: it lists the Vulkan device's supported RGB layouts and, when the native feature is present, linear non-disjoint NV12 with each format/modifier's maximum dimensions and explicit plane counts. RGB imports use wgpu-hal; NV12 uses the crate's isolated explicit Vulkan multi-plane binding and is sampled through luma/chroma views, while retained or cropped NV12 content is converted into compositor-owned RGBA storage. The Floor offers `linux-dmabuf-v1` with exactly those layouts and Live's render node once Live's device exists, and `--spawn` clients start after that. The internal capability carries the per-layout plane count and limits into both nested admission and session target selection, so a layout that fits by name but not by size or plane shape is rejected before ownership. Tiled, disjoint, higher-bit-depth, auxiliary and transformed layouts remain fail-closed until they have equivalent import paths. A commit waits for the client's GPU (implicit sync); a buffer goes back to its client only when nothing shows it and the GPU work that read it is done. Explicit sync (`linux-drm-syncobj-v1`) comes next if implicit sync proves unreliable on NVIDIA.
- D92 Explicit sync (`linux-drm-syncobj-v1`) is offered by the Floor once Live has said what its GPU imports, if Live's render node supports syncobj eventfd (otherwise clients keep implicit sync). A commit with an acquire point waits until that point is signalled, instead of waiting on the buffer's implicit fence. Release points are kept with the buffer and signalled by the Floor from the CPU when Live gives the buffer back, which Live does only after its GPU work that read the buffer is done; they are also signalled when the client destroys the buffer, on purpose: once it is destroyed no commit can name it, and storage the client changes after an early destroy shows contents the protocol leaves undefined anyway. Exporting Live's own GPU fence into the release point, so the client can queue work without that wait, is later.
- D93 Live runs from local releases, never from the development tree, and updates only when the owner confirms, like macOS. `make release` builds a release and installs it into `~/.local/share/livspeil/releases/<id>/` (id: date and short commit) with a manifest (commit, date, and the changes since the previous release, from git); `~/.local/bin/livspeil` runs the current release. A running Live notices a newer installed release and offers it, with its changes: restart now (open apps close, so it says so) or at the next start. The previous releases stay, so going back is one command. Nothing leaves the machine.
- D94 The seat's screen (2026-12-05): the scale is automatic, from the monitor's density (pixels per inch over 110, to the nearest quarter, from 1 to 3; 1 when the monitor does not say its size), overridable with `scale` in `~/.config/livspeil/desk/seat.toml` or `--scale`. Variable refresh is on only while a fullscreen window is shown (games), off on the desktop. `vrr = "off"` in `seat.toml` turns it off altogether (2026-12-05, with the pointing devices' settings: natural scrolling, acceleration, speed, scroll speed, tapping). Several monitors wait until a second one can be plugged in here, so they are tried for real. In order: scale, a hardware cursor plane (direct scanout needs it), damage (redraw only what changed), direct scanout of a fullscreen app's buffer, VRR. Amended 2026-12-12 (A38, the owner's choice): variable refresh on for any fullscreen window made still content flicker (feh switching images; the panel idles at its lowest rate, then jumps). It is now on only while the fullscreen window draws steadily (no gap over 70 ms for a second: games and video, X11 games included) and off again after half a second without a frame; `vrr = "auto"` is this and the default, `"fullscreen"` keeps the first rule, `"off"` stays. A Wayland app that says it is a game or a video (`wp_content_type_v1`) turns it on with its first fullscreen frame, one that says photo never does (A38 slice 2b; X11 apps cannot say, and are judged by their frames).
- D95 The desktop's structure (2026-12-11, `specs/livspeil-desktop-layers-spec-v0.md`): the Shell (the screen) holds the Desktop and the System layer (Livspeil's own UI: launcher, toasts, its menus, the cursor; never scaled or moved by a mode). The Desktop splits the screen into four slots (top, right, bottom, left; each an edge, an animated extent and content from a claimant) and the Stage, the window-manager layer stack, which gets what the slots leave. The Stage holds the Scene (by default the Desktop's one Scene, kept across workspaces; a workspace may have its own, shown in its place while that workspace is) and shows one workspace at a time over it; a workspace is a whole layer stack (Below, Windows, Fullscreen, Above, Popups, Overlay) in the Stage's one coordinate space and size, and switching workspaces swaps the stack; surfaces that must not change with the workspace (layer-shell bars, client notifications) are pinned in every stack and stay still during the slide. Client popups are a Stage layer, constrained to the Stage, not clipped to their window (settles A15). A mode (Live, Debug, later Dream) is a configuration, not a layer: the slots it claims and how the Stage fits. The Stage fits by scale for transient claims (modes: no client is reconfigured) and by resize for persistent ones (docked bars: windows re-tile), both through the one Stage rectangle. The Debug mode is a canvas (December 12): its panels dock around it, sized by the person, and the Stage is a frame on it, zoomed and panned freely, whose size may be an emulated screen while the mode is open (board, A29). Open in the spec: where the workspace strip is drawn, docked bars in v0.
- D96 Logs are JSON lines (2026-12-12, owner): every line of a session's log is one JSON object of one schema (`ts` RFC 3339 UTC, `level` lowercase, `source` one of live, floor, app, stderr, `target`, `msg`, the event's own `fields`), written by one writer that owns the file; nothing writes raw bytes into it. Apps' output and stray stderr reach it through pipes and are wrapped as records. One crate, `livspeil-log`, gives every binary the same setup (the file, a readable console view, the Debug mode's ring, panics as records) and a viewer; the files read directly in Loki (`| json`) and jq. Plan: the stabilization board, A30.

## Architecture as built

Who owns what (the `livspeil:plan` skill's ownership rule follows it):

- **Kernel** (headless, macOS and Linux, GPL except the MPL-2.0
  `livspeil-node-api`): the graph, parameters, documents, commands, core
  nodes, out-of-process scripts, WASM nodes, the CLI and the test kit.
- **Livspeil UI** (`crates/livspeil-ui-*`, MPL-2.0): the toolkit and design
  system; never depends on a GPL crate.
- **Desk** (`livspeil-desk`): the desktop's headless model: commands,
  policy, layers, layouts, rules (D79). Owns policy.
- **Live** (`livspeil-live`): Live Mode. Draws the desktop and the app
  windows with the UI kit; augmented, nested and session (D86, D87); in a
  session its host paces frames by the Floor's vblanks. Owns the scene,
  textures and what is shown.
- **Floor** (`livspeil-floor`, GPL, Linux): the Wayland server and
  XWayland, and in a session the seat (libseat, libinput, DRM). Owns
  protocol objects and client buffers; lends app buffers and scanout
  buffers to Live (D89 to D92, D94).
- **GPU interop** (`livspeil-gpu-interop`): the one crate allowed `unsafe`
  (D88): DMA-BUF import, render targets, explicit sync.
- **Dream** (`livspeil-dream`): the 2D editor of a room's graph.
- **Release** (`livspeil-release`): local releases and updates (D93).
- **Inspect** (`livspeil-inspect`): what each owner reports to the Debug
  mode (A28).
- Not built yet: the Shell's services (menubar, settings, notifications),
  the world's layers (L5), a data bus and package manager, hardware tiers.

## Kernel as built (P0, complete)
Crates: `livspeil-node-api` (MPL-2.0), `livspeil-graph`, `livspeil-params`, `livspeil-cmd`, `livspeil-room`, `livspeil-nodes-core` (nodes with `*.node.toml` specs), `livspeil-script` (out-of-process script workers + Python SDK), `livspeil-wasm-host` (sandboxed WASM node packages, wasmtime 48 LTS), `livspeil-cli` (`validate`, `fmt`, `cook`, `diff`, `assets`, `run`), `livspeil-testkit`.
- Values: Float, Int, Bool, Vec2/3/4, Color (OKLCH), String, Table, Curve (typed: float, colour, vector), Scene (D72); polymorphic ports; Event ports with payloads.
- Inputs: link > expression (`ch()` inputs, `out()` outputs, `$F/$T/$DT`) > animation > static > default.
- Structure: subnets, Charm interfaces, promotion, metadata, `core.output`; shared Charm definitions with per-instance parameters (M0.16).
- Scheduler: push-based dirty marking with edit epochs, per-cooker validation, cached evaluation order, dense slots, early cutoff, contained failures; event ticks with per-cooker state.
- System access: read-only, rooted file-system snapshots, optional folder watching.
- Documents: KDL rooms; comment-preserving canonical `fmt`; `assets.lock`; semantic diff covering subnets, Charms, tables, curves.
- Performance (10k nodes, shared VM): mark dirty 0.7–112 µs (target < 0.2 ms), cold cook 1.7–2.6 ms (target < 5 ms); 1,000 timers per tick 0.34 ms.
- PRs #1–#26 merged (incl. MSRV raise, #26).

## Livspeil UI as built (P1, in progress)
All `crates/livspeil-ui-*` are MPL-2.0 and testable headlessly (CPU reference rasterizer, `TestHost`, golden screenshots via `cargo xtask shot`).
- M1.1 renderer (#27): wgpu SDF quads, analytic shadows, dual-Kawase backdrop blur (Frost/Glass), CPU reference renderer; screenshot harness.
- M1.2 text (#29): Parley shaping, editor with IME, glyph atlas; Inter, Noto Georgian/Arabic vendored.
- M1.3 core, layout, theme, motion (#28): models/views, input and focus, springs, Taffy layout (bug workarounds in #34), tokens, `motion.toml`/`theme.toml`/`keymap.toml` with hot reload.
- M1.4 paint bridge (#32), M1.5 winit host (#31), M1.6 widgets (#33), M1.7 AccessKit tree (#30).
- M1.9 gallery and fully wired host (#35): `cargo run -p livspeil-ui-gallery`; PaintRenderer, AccessKit adapter, IME, cursors, clipboard, caret blink.
- M1.10 containers (#36): ScrollView (momentum, rubber band), VirtualList (100k rows), Panel, DockView, Menu/MenuBar/ContextMenu, Titlebar with window requests, Bézier wire primitive, NodeCanvas over a `NodeGraphModel` trait with culling, LOD and minimap.
- M1.11 (#38): gallery pages for containers and the node canvas, host applies window requests, Linux (Wayland/X11) run docs.
- Round 14 (#39–#43, #45): optional Linux AT-SPI feature, neutral colours and softer shadows, popups without scaling, bounded trackpad overscroll, macOS blur path with fallback, IconButton styles, Tabs, Popover, Dialog/Sheet, Toast.
- Round 14 (#47, merged locally): frame HUD (F3) and frame log (F4), present-mode overrides, NodeCanvas CPU trims. The stutter cause is not yet identified and the 1 ms target is not met.
- Floor spike (#46, merged locally): `crates/livspeil-floor` (GPL, Linux only), nested compositor and untested TTY skeleton; renderer recommendation in `docs/decisions/floor-renderer.md`.
- M1.12: Boxicons free set in `livspeil-ui-icons`, icons in `IconButton` and menus. Since A29 slice 7 the single source is the whole Boxicons core set (npm `@boxicons/core` 3.0.0, MIT) in `assets/icons/boxicons-core/`; the 49 icons of the website's 3.0.8 set (CC BY 4.0) were replaced.
- M1.13: tab overflow affordance, wrapped text measured at its real height, narrow and short gallery windows; ranked critique on the board (C01 to C15).
- M1.14: text no longer trails the box it moves with (layout rounds each out-of-flow box in its own frame; text runs snap once).
- First real-window check by the owner (2026-11-26, Hyprland on Wayland, NVIDIA RTX 5070 Ti): everything works; the design needs more work.
- The stutter seen in that round came from the setup (a software adapter after a driver upgrade without a reboot; a debug build with Vulkan validation), and the real cost was rebuilding and re-uploading everything visible. Retained frame pipeline (D65):
  - P0 (#49): scripted scenarios, work budgets in CI, GPU timing, a warning for software rendering.
  - P1 (#50): compact instance records per primitive family; a wire is one curve primitive.
  - P2 (#51): property tree (layers) and layout boundaries; pan, zoom and scroll render no view and run no layout.
  - P4 (#53), before P3: the node canvas applies model changes per node; cards are views on layers; views can own what they create.
  - On the owner's machine (500 nodes, release, 144 Hz): pan went from 108 to 144 fps and dragging a node from 99 to 144 fps (`docs/benchmarks.md`).
  - Postponed (D67): P3 (paint fragments, retained GPU buffers) and P5 (damage, blur caching).

## Before production
What D77 switched off, to be turned on again before going to production:

1. `gh workflow enable CI -R nebulaw/livspeil` and `gh workflow enable Licenses -R nebulaw/livspeil`, then push and fix what they find. Until then nothing checks macOS, the minimum Rust version (1.97.1), the latest stable Rust, REUSE headers (`reuse` is not installed on the owner's machine) or `cargo deny` on a clean machine.
2. Return to one pull request per change, merged by the owner (`docs/claude-code-playbook.md`).
3. Consider branch protection on `main` requiring those checks.

The `CLA` workflow stayed on.

## Risks
1. Own UI toolkit (text/IME/scroll/a11y) is the largest solo risk — now mostly built and working in a real window on the owner's Linux machine; screen readers, macOS and weaker GPUs are untested.
2. Blur/effects cost on Intel iGPU.
3. ~~Floor needs Linux while dev is on macOS~~ resolved by D51; the new risk is keeping macOS green without daily use (CI covers it).
4. ~~Bevy churn~~ gone with Bevy (D78).
5. ~~Floor renderer choice~~ decided: Live draws the session through wgpu and the Floor's GLES renderer stays research (D89, `docs/decisions/floor-renderer.md`).
6. Third-party app menus/titlebars inconsistent.
7. DMA-BUF window textures in wgpu: built (D91) and checked headless on the RTX 5070 Ti; queue family ownership and image layouts are not followed (fine on NVIDIA, a risk on AMD and Intel). Explicit sync is offered (D92); neither it nor implicit sync has run with a real GPU app.
8. Scope and asset art cost.
9. License hygiene (CLA friction; MPL/GPL boundary for published Charms).
10. Golden-image nondeterminism across GPUs (CI uses lavapipe; GPU tests are serialized after a parallel-device crash).
11. Name checks pending for "Livspeil UI", `@livspeil/ui`, "Charms".
12. Third-party Charm trust: sandboxing and capability tokens before a store exists.
13. UI frame times are measured on the owner's desktop (RTX 5070 Ti) and headless only; the Intel iGPU laptop is not measured. Kernel benchmarks still come from a shared 2-vCPU VM.
14. Accept outside PRs only after the CLA is enabled.
15. Some nodes use platform libm; cook goldens rely on 6-decimal rounding with guard tests.
16. Hidden data flow through expressions; mitigated by drawing references in the editor.
17. Kernel complexity is substantial; keep the randomized differential tests as the safety net for every scheduler change.
18. Upstream Taffy 0.16 bugs worked around locally; re-check on each Taffy upgrade and report upstream.
19. Usage limits interrupt parallel agents; mitigated by small tracks, resuming agents, and committing early.
20. Synchronisation with real GPU apps still needs broader validation. Explicit sync (N2b, D92) is offered when the render node supports syncobj eventfd (it does here: Linux 7.3, NVIDIA 620.73), and automated real-client acceptance now exercises Alacritty and vkcube on that NVIDIA driver without protocol errors or unreclaimed GPU buffers. Visual tearing, flicker, and half-drawn frames remain owner-observed acceptance criteria, as do other drivers and applications. Apps that do not use explicit sync (or a kernel without syncobj eventfd) fall back to implicit sync, which needs the driver to attach its fence to the DMA-BUF. Smithay 0.7 never frees the handle of an imported timeline, which happens in normal use (GPU apps import timelines as they go, a swapchain made again on each resize); the Floor works around it by opening the render node again (Smithay's `update_device`) when a client disconnects or after 32 imports, at most once a second, closing the old file and every handle on it once no commit made under it waits or is held. Also in Smithay 0.7: after a client destroys a surface's `wp_linux_drm_syncobj_surface_v1` and asks for another, the new one is not stored, so the protocol checks stop for that surface (the Floor still waits on its acquire points and signals its release points). Both want fixing upstream.
21. Session scanout targets now acquire from and release to `VK_QUEUE_FAMILY_FOREIGN_EXT` around Live rendering, with the release ordered before the display can read the buffer. Sampled client DMA-BUFs now use the same explicit foreign-family lifecycle: transfer barriers surround compositor-owned snapshots, fragment barriers surround direct composition, and failed handoffs quarantine the buffer rather than reusing it. Direct scanout remains a DRM-owned path and is not sampled by Live. RGB remains single-plane; feature-gated linear NV12 is sampled through its two plane views. Tiled/disjoint and other multi-plane layouts remain unsupported; AMD and Intel remain untested.
22. One whole picture per shared-memory window stays in memory (up to 256 MB for an 8192 by 8192 window). The Floor now enforces a 1 GiB server-wide and 512 MiB per-client SHM picture budget, releasing the charge only when retained or lent ownership ends; a commit that cannot fit is rejected. The limits are intentionally fixed safety ceilings until real-client memory measurements justify configurability.

## Open questions (round 16, 2026-12-12)
1. When is the Intel iGPU laptop measured? F3.1, the UI kit's P3 and P5 and the iGPU budget wait for it.
2. When is the screen-reader pass (Orca, VoiceOver)? Accessibility is built and has never been heard (F11.1).
3. During size animations, stretch an app's picture to the animated size (as Hyprland does) or keep it at its own size with an empty strip until the app redraws (now)? (F6.1)

Round 15's first question (what the Floor must do before it can replace Hyprland, D68) is answered by Track F.

Deferred by D66: the design critique (board, C01 to C15), the dark surface ramp, and the missing cross, trash, plus and lock icons.
