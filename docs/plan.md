<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# Livspeil: vision and plan (the hub)

Status: living doc. Rev 25 (2026-12-25). This file is the source of truth
for where Livspeil is going (the thesis) and how we get there (the plan:
two tracks, their areas and deliverables, and the order). The numbered
decisions are in [`decisions/README.md`](decisions/README.md); open work
against the plan, with its evidence, is on the [board](board.md).

## Where things are

One home for each kind of information. Extend it; do not start another
document (`CLAUDE.md`, "Working together").

| Kind                                                            | Where                                                                                                                                                                                                                                                                                                |
| --------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Vision, the plan, architecture, risks, open questions           | this hub                                                                                                                                                                                                                                                                                             |
| Numbered decisions (D1 onwards) and their records               | [`docs/decisions/`](decisions/README.md)                                                                                                                                                                                                                                                             |
| Open work by plan area, evidence, seat checks waiting, done log | [`docs/board.md`](board.md)                                                                                                                                                                                                                                                                          |
| How each component is built                                     | `specs/` (index in [`specs/README.md`](../specs/README.md))                                                                                                                                                                                                                                          |
| Test ids and what each test proves                              | [`docs/test-plan.md`](test-plan.md) (the desktop); `*.node.toml` (nodes)                                                                                                                                                                                                                             |
| References                                                      | `README.md` (start here), `docs/usage.md` (commands and how-tos), `docs/nodes.md`, `docs/widgets.md`, `docs/ui-host.md`, `docs/configuration.md`, `docs/accessibility.md`, `docs/script-protocol.md`, `docs/wasm-nodes.md`, `docs/benchmarks.md`, `docs/upstream-issues.md`, `docs/api/` (generated) |
| How we work                                                     | `CLAUDE.md` (the owner and the agents), `CONTRIBUTING.md` (setup, checks, contributing), `DESIGN.md` (design rules), `docs/licensing.md` (licenses and the pledge)                                                                                                                                   |

### Ids

Each kind of id has its own shape, so an id names one thing:

| Shape          | Kind                                                                                                                                                          | Where                      |
| -------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------- |
| D96            | A decision                                                                                                                                                    | `docs/decisions/README.md` |
| F2, L3         | An area of the plan (Foundation, Livspeil)                                                                                                                    | this hub                   |
| F2.1           | A deliverable of an area, with its check                                                                                                                      | this hub                   |
| A38            | A board row (open work; the done log keeps closed ones). New rows take the next A number; R, S, T and V rows are from the December 5 audit and keep their ids | `docs/board.md`            |
| U01            | A design-critique row for the UI kit                                                                                                                          | `docs/board.md`            |
| N118, T65, M42 | A test-plan row; test functions carry it (`n118_...`)                                                                                                         | `docs/test-plan.md`        |
| T1, N2, S1     | A slice of the desk spec                                                                                                                                      | `specs/desk.md`            |
| M1.13, DM4     | A milestone of the UI kit or Dream                                                                                                                            | the specs                  |

Write the kind with a bare id where two could be read: "row T07", "test
T07", "slice T1".

### Words

- **Live** (Live Mode): using the desktop; also the `livspeil-live`
  program that draws it. `livspeil try --demo` runs it in a window with
  sample clients (augmented, D87), `livspeil try [APP...]` runs real clients
  nested inside another desktop, and `livspeil wake` runs the session on the
  machine.
- **Dream** (Dream Mode): editing the desktop in place (D8); today the
  `livspeil-dream` app, a 2D editor of a room's graph.
- **Floor**: the Wayland server, XWayland and, in a session, the owner of
  the seat (`livspeil-floor`, D89).
- **Seat**: the screen, input devices and GPU a session owns; "on the
  seat" means on the owner's real machine.
- **Desk**: the desktop's headless model: commands, policy, layers,
  layouts (`livspeil-desk`, D79).
- **Shell, Desktop, Stage** (D95): the Shell is the screen and holds the
  Desktop and the System layer (Livspeil's own UI); the Desktop splits the
  screen into edge slots and the Stage; the Stage holds the Scene and one
  workspace's layers.
- **Room**: a document package `Name.room/` (`room.kdl`, assets,
  `assets.lock`), kept in `~/Livspeil` (D70); the `livspeil-room` crate.
- **Scene**: what a room shows, made by nodes (D72); the authored desktop.
- **Node, Charm**: a node is a typed function in a graph. A Charm is what
  a person places and uses on the scene: a widget or a mini app such as an
  applet. Its backend is a typed graph of nodes and scripts, which carries
  its UI and its logic; it has zero or more typed inputs and outputs, through
  which Charms connect to each other. Shareable and publishable (D9, D33,
  D111).
- **World**: the runtime that shows a scene behind and in front of the
  windows (L5; not built).
- **Debugging**: done from outside the desktop, through the session's
  logs and the command line (F12, D129); Live has no Debug mode.

## Thesis

Livspeil is an Arch-based OS with a creative platform built in. The desktop is
whatever the user authors: from a plain, polished, macOS-like setup out of the
box up to a procedural 2D/3D world. Two modes: **Live** (use) and **Dream**
(edit, in place). The product is the substrate (kernel), the editor (Dream
Mode) and the UI system (Livspeil UI). Scenes are demos built with them, and
scenes can be published together with their own Charms and widgets (D33).

Two tracks follow from it. A desktop people live in must first do
everything they take for granted from macOS, Windows, KDE and GNOME: run
their apps, show every frame on time, use their GPU, monitors and devices,
survive what goes wrong, and be configured and updated. That is **the
Foundation**: no invention, held to the best of those systems. On top of it
is what only Livspeil does: a desktop the person authors, Dream and Live
Mode, Charms, Rooms and the world. That is **the Livspeil track**, where
the vision grows. Where the two compete for the same hour the Foundation
comes first: nobody authors a desktop they cannot use.

## Where we are (2026-12-25)

- Built: the kernel; the UI kit; Dream Mode as a 2D editor of a room's
  graph (DM1 to DM4); the desktop model (Desk); and Live Mode, nested and as
  the owner's session from a text console, with the Floor serving Wayland
  and X11 apps on the owner's seat (NVIDIA RTX 5070 Ti, one 2560 by 1440
  monitor at 165 Hz with variable refresh).
- Accepted on the seat: Firefox in daily use, menus and popups, X11 apps
  opening focused and fullscreen, the Debug mode's speed (board, done log).
- Fixed on the seat: Minecraft frames only on input (A40) and feh's
  flicker (A38), and fullscreen apps showing other apps' content (A48, by
  composing them; the driver's cause is A50). Not good enough: browser video
  and frame rate (V05). Since 2026-12-18 the stability of the compositor
  and the window manager comes first ("The order"); the rows that end
  it are closed, A77 and A02 last (Eden 0.1.9 and 0.1.10).
- Done in Eden 0.1.4 to 0.1.6 (December 18 and 19): the audit's rows A73
  to A75 and A78, seat-verified, and A76, accepted without a seat test.
- Completed in the current worktree cycle: A43's command boundary, shared
  session logs, diagnostics and safe wake/try behavior; A45's bundled font
  families and release propagation. Both branches are rebased onto and
  merged into `main`; their focused tests, API checks and strict clippy pass.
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
  or drawn).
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
- F1.4 Portals and appearance: file chooser, opening links, screenshots,
  screen sharing, dark mode and accent in third-party apps, from Livspeil's
  own backend (D104). Needs F1.6.
- F1.6 Each app has one identity (D102): its windows, processes, icon,
  permissions and limits are known as one. Check: a launched app's windows
  and child processes resolve to it; quitting it ends them all.
- F1.5 Layer-shell clients (bars, launchers, wallpapers) and apps' own
  cursors (Later).
- Today: Firefox, GTK menus and X11 apps accepted on the seat. Open: S02
  (Minecraft's OpenGL start), S03 (XWayland start and recovery), S04 (the
  environment of launched apps), S09; IME, layer popups and drag and drop
  (F1.4, F5; S07 closed into them); the clipboard between X11 and Wayland
  apps; X11 at scales above 1.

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
- F2.6 An animation keeps its rate while the shell or an app is busy: the
  compositor's retained scene runs it (D104). Check: an animation with the
  shell's thread stalled has a frame at every refresh.
- Today: Open. Slices 1 and 2 built; A40 and A38 done and seat-verified;
  the audit's ownership and timing rows are closed but R11. Open: V05 and
  R11 on the board. Not
  served yet: `commit-timing-v1` (`wp_presentation` is built and unadvertised until accepted, A56), tearing control
  (A41), Live's GPU fence exported into release points; `fifo-v1` is answered when Live takes a frame, not when it is
  shown.
- The architecture review (step 2): proposed 2026-12-12 in `specs/floor.md`,
  part 6, with slices on the board's F2 plan; waiting for the owner. It
  answers:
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
- Today: NVIDIA only; AMD and Intel untested (risk 7) and skipped for now
  (owner, December 13); T04, T05; tiled,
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
  The compositor is scheduled ahead of apps, so a busy machine does not
  stall it (D104).
- F5.2 Keyboard layouts and switching, repeat, pointer speed and
  acceleration, touchpad tap and natural scrolling, set and applied live
  (with F9).
- F5.3 Touchpad gestures; tablets and touch screens (Later); gamepads
  reach apps.
- Today: layouts from `XKB_DEFAULT_*`, repeat, pointer lock and relative
  motion built; the UI thread no longer waits on the GPU (T01). Open: S06;
  the lock's cursor position hint, relative motion without a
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
- F6.3 A change to several windows (a tiling divider, a layout) appears at
  once: no gap or overlap while one app is slower, and a hung app holds it
  no longer than a timeout (D104). For tiles that share an edge; a window's
  own change of size waits for nothing (D119, D120). Check: a two-window
  resize with one slow client never shows a mixed state.
- Today: menus accepted. Open: S05 and the seat check of R12 (a crop change without a new buffer); the
  owner's question on size animations (open questions).

**F7 Session and resilience.**

- F7.1 Nothing takes the desktop down: a hung or crashed app affects only
  itself; a slow or reset GPU does not freeze input; a console switch and
  back restores the screen, the pointer and the apps. Check: the
  disconnect, hang and device-loss tests; seat: a console switch to another
  desktop and back, a killed app.
- F7.2 Suspend and resume restore everything.
- F7.3 Live restarting keeps the session's apps (Later).
- F7.4 Lock screen, login manager, log out and power off: now F14.6.
- F7.5 The shell failing never takes the desktop down (D97): the
  compositor core keeps every app on screen with its default behaviour and
  restarts the shell, as macOS relaunches the Dock. Check: a test that
  kills the shell process while apps draw; seat: the same. Today the core
  and the shell are one process, and any failure in Live ends the session
  and every app's connection.
- Today: start from a console, console switching, the way back
  (Super+Shift+Q) accepted; T07 and R04 closed. Open: S01, F7.5 (its
  architecture review comes right after F2).

**F8 System services.** Audio (PipeWire: volume, devices, per app),
network, power and battery, Bluetooth, notifications, removable drives and
printing, visible and controlled from the Shell.

- F8.1 Notifications shown by the Shell: now F14.4.
- F8.2 Audio, network, power and Bluetooth status and controls in the
  Shell: now F14.3.
- Removable drives and printing stay here (Later).

**F9 Settings.** Every setting is discoverable, documented and applied as
it changes; a mistake is shown and the last good settings are kept.

- F9.1 Every setting has a documented file, key, default and range;
  changes apply on save. Check: a reference page kept true by a test;
  seat: change `vrr`, the scale and the pointer speed while running.
- F9.2 A Settings app (D27, D28): now F14.5. How settings are stored and
  changed: D113, F14.7.
- Today: every file applies on save in every host, on the seat too
  (D100; A39, T80): before, the seat watched none of them. The reference
  is `docs/configuration.md`, kept true by `tests/configuration_page.rs`.
  Seat-verified (December 14).

**F10 Updates and releases.** Updates as on macOS: offered, confirmed,
atomic, reversible.

- F10.1 Live runs from local releases and updates on confirmation (D93);
  releases are numbered candidates of a version until the owner approves one
  (D108). Built; Eden 0.1.2 was the first (December 17). Open: S08.
- F10.2 System updates, the installer and the ISO (Later; P5), on F13.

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
- F12.3 The live state from the command line: a running session's
  windows, outputs and frame counters, as text or JSON (A141). Debugging
  is done from outside the desktop (D129).
- Today: structured logs planned (A30, T06); the frame trace in progress
  (A42); the command-line view not built (A141).

**F13 System base.** A distribution on Arch with Livspeil's defaults,
still the user's to change (D101: the Fixed, Default and Yours tiers).

- F13.1 A release is a tested, dated set of packages, applied with a
  snapshot first; rollback restores the system and leaves personal data
  alone, and `pacman` keeps working.
- F13.2 Defaults (kernel configuration and scheduling, btrfs, services)
  are chosen by measure: boot to desktop, idle memory, idle wake-ups, input
  latency under load.
- Today: new scope (2026-12-14); direction only, built with F10.2.

**F14 The everyday desktop.** What a person meets first and uses every
day, as on macOS and GNOME: the menubar, the dock, status and controls for
the machine, notifications, Settings, accounts and logging in (owner,
2026-12-18). Its parts run in the shell and services of D112; settings are
D113. Each part opens with the experience on macOS, GNOME and KDE, then its
design in `specs/desk.md`, reviewed by the owner once.

- F14.1 The menubar: the app's menus (D20), the clock and date, and the
  status items of F14.3.
- F14.2 The dock: running and kept apps, opening, switching, and what a
  window minimised to it looks like.
- F14.3 Status and controls: network and Wi-Fi, Bluetooth, battery and
  power, sound and its devices, brightness. Each comes from a system
  service through an adapter in `livspeil-services` (D112), with a fake for
  headless tests.
- F14.4 Notifications: shown, grouped, kept in a list, and do not disturb.
- F14.5 Settings, an app (D27): displays (scale, mode, refresh, variable
  refresh), pointer and keyboard, appearance and motion, sound, network,
  Bluetooth, power, users and accounts. Built: the schema and checked writer (A128),
  the kit's controls (A129), and the app in every host, started from the
  launcher, the dock and the manta's menu (A130); next the lists (A131),
  About's export, import and reset (A132) and the previews (A134).
- F14.6 Accounts and logging in: a login manager, the lock screen (it
  stays locked when the shell fails), log out, restart and power off;
  users added and removed, each with a password and a picture. A
  hand-drawn signature is an optional personal touch of an account (shown,
  for example, on the login screen); it never unlocks anything.
- F14.7 Settings are changed with `livspeil settings` and by the Settings
  app, through one typed store, a `postcard` file with TOML export and
  import (D113); no file is edited by hand.
- Today: none of it, apart from the launcher (L2) and settings as files
  (D100, which D113 replaces). Next, after S6 (December 26). The messages
  between core and shell (D121) are built (December 26, `specs/desk.md` 5a),
  and the menubar and the launcher are on them; the apps' own menus are in the
  bar (D122, `specs/desk.md` 5b); all seat-verified in Eden 0.1.16. The dock
  (F14.2, D123, `specs/desk.md` 5c), with minimized windows, is seat-verified
  in Eden 0.1.17 candidate 2, and gets more rounds later; next: Settings
  (F14.5), then status and controls (F14.3). While the owner works on macOS,
  F14 shapes what is seen first and leaves the system services for Linux
  (owner, December 31): Settings opens with its experience as a prototype,
  and in the demo (`livspeil try --demo`) it shows every pane but changes
  only what a window on macOS can apply; what the seat or Linux's services
  own is shown and not changed there. Livspeil's own icons have their foundation (D124,
  December 28: the tile's values, Smoked Glass's first six apps, the manta
  and the Pad, A126); the shell draws the tile in the dock, the board and the
  launcher, and the manta opens Livspeil's menu at the left of the menubar
  (both seat-verified in Eden 0.1.19).

### Track L: Livspeil

The vision's own part. Each area grows with the vision; its deliverables
are written when it starts, the same way as the Foundation's.

- **L1 The UI kit** (Livspeil UI): built and in daily use. Open: the
  screen-reader pass (F11.1), a real-window check on macOS, the Intel iGPU
  measurement, the frame pipeline's P3 and P5 (D67), design polish late
  (D66; board U01 to U15).
- **L2 The desktop**: Live Mode's Desk and Shell (desk spec, desktop
  layers spec, D79 to D85, D95): floating and tiling, frames, workspaces,
  the launcher, modes (A27); the menubar and the dock are F14. The
  launcher's look is redone (2026-12-24): the Picker floats as the
  launcher — search mark, large query, each app's own logo, animated result list, a Frost
  panel that follows the tier, neutral grey scale (D84), its twin `prototype-launcher.html` (kept outside git) — pending the owner's seat check.
  Open: localised names, desktop actions,
  and apps installed while Live runs; workspace wrap, and the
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
  `specs/viewport.md` is the design record); tiers T0 to
  T2 with fallbacks; a crashed world falls back to a static backdrop and
  the Safe scene; the calm governor.
- **L6 Publishing**: Room packages with their Charms and `assets.lock`,
  license checks, the store (free licenses only), and the owner's own room,
  The Room (D24).

### Order

Done: A39 (D100) and A48 (D105, December 14); the desktop architecture is
approved (D97, D104); A43, A45 and A49 are merged; stage 1's scene (S2) is
built headless, and stage 2 (presenter, content ledger, frame trace,
content-only presentation, the bounded output boundary) is built and
integrated in the session host. The first seat run of December 17 ended in
A61 and A63; both are fixed and seat-verified (v0.1.1, the same day), with
Minecraft, Firefox, Spotify and feh fullscreen. A cold review of December 17 found what is below.

**Current goal (owner, 2026-12-17): finish the cleaning, fixes and refactors
of the cold review (board A52 to A61), then go on with this Order.** Each
track is built by an agent, read cold by another, and merged by a third.
Waves, so that tracks do not edit the same files: (1) A61 (the session
ended on the trace comparison), A52 and A53 (the scene), A59 (commands and
fonts); (2) A54 and A55 (the output boundary, ledger and trace), A63 (a
console switch ended the session: DRM permission errors that come from
losing the seat are a pause, not a failure; F7.1), then A58's `interrupt`
(S3); (3) A56 and A60 (presentation feedback, stale screen);
(4) A57 (splitting the session host, pure moves), then the seat checks on a
release from `main`; (5) A64 (one record of a frame's life, the host's state
split by owner, typed errors): refactor before feature; (6) Desk to scene
changes, then windows and workspaces on the scene (S4, S5, S6), which
retires Live's spring adapter. Waves 1 to 3 are merged (December 17).

Stability of the compositor and the window manager comes before anything
new (owner, 2026-12-18).

The stability work ends when the audit's rows (A74 to A78), the rules
without a test (R04, T01, R09) and A02 are closed; no trial period follows
(owner, 2026-12-18). All of these are closed (December 25). The
desktop then comes before rooms and Charms: Charms
and the world are shelved until the everyday desktop is ready (owner,
2026-12-18).

Now, in this order (2026-12-18):
1. Done: the wheel (A47) and the X11 windows that never left the Floor
   (A46), seat-verified in Eden 0.1.3.
2. What the audit of December 18 found, by how likely and how bad: a refused
   or lost frame never ends the session or stays unshown (A73, with A64's
   slices 3b and 6), a monitor switched off and on (A74), file descriptors
   (A75), GPU memory (A76, A77), XWayland starting again (A78). Then the
   rules that hold but have no test (R04, T01, R09) and A02.
3. Done: the rest of A64, one record of a frame's flight, and the host's
   state split by owner, seat-verified in Eden 0.1.11.
4. Done: A58, Desk, windows and workspaces on the scene (S4, S5, S6), which
   also retired Live's spring adapter: windows in Eden 0.1.13 and 0.1.14,
   and workspaces in 0.1.15 (seat-verified).
5. Under way: the messages between core and shell (D121) and the menubar are
   done (Eden 0.1.16), and the dock (0.1.17); next the rest of the everyday
   desktop (F14): Settings and the settings store, status and controls, notifications, accounts and logging in,
   built against the core and shell messages of D112 in one process.
6. Then the output thread (stage 3: F2.6, F5.1), transactions (stage 4:
   F6.3) and the core, shell and services as processes (stage 5: F7.5,
   D112), so that a crash of the shell does not take the apps.

After: app identity (F1.6, D102), then portals and appearance (F1.4).

Where Charms and the world run is decided when they are taken up again
(D112).

Later: F13 with the installer and the ISO (F10.2, D101); F3 on AMD and
Intel (with the iGPU laptop, open question 1), F4.2, F8, F11 and the Later
items; then the Livspeil track, starting with L3 once F2 and F6 meet their
checks.

The phases of earlier roadmaps, for old references: P0 is L4 (done), P1 is
L1, P2 is L3, P3 is the Foundation with L2, P4 is L5, L6 and the tiers, P5
is The Room, the ISO, the installer and the store.

## Desktop architecture (approved 2026-12-14, D97, D104 and D112; stages 1 and 2 built)

The whole desktop as it should be built (D97, D104; F2's invariants in
[`specs/floor.md`](../specs/floor.md), part 6). Desktop only: the system
base (F13) is not part of it.

### Where it is today

One Live process. The Floor has a protocol thread and the session backend
its own; one main thread does policy, the UI frame, composition and window
motion. Windows and workspaces move on the retained scene (stage 1, done
December 26: `stage/`), but that thread still runs the scene and draws from
the UI's layers, which follow it. So the compositor _is_ the shell's
UI: a slow or failed UI stops frames, animations and input together.

### F7.5/S2 architecture review (2026-12-15)

The audit confirms the target and the stage order above. The headless Desk
is already the right policy owner: it has typed commands, client requests,
events and generation-counted surface handles, and it has no UI, platform or
GPU dependency. The Floor also has a useful ownership seam: its protocol
thread owns Wayland objects, client buffers, callbacks and input focus, while
`FromFloor`/`ToFloor` carry immutable frame snapshots and explicit return
messages. The session output has a separate, similarly shaped
`FromSession`/`ToSession` thread boundary.

The seam is not yet a process protocol. `FloorSender` is a calloop channel,
and the message values include `OwnedFd`, `UnixStream` and other in-process
handles; they have no versioned envelope, reconnect epoch or snapshot
handshake. `Nested` is still the adapter that turns Floor messages into
`Live`'s in-process `Client` objects, owns the content store and routes, and
mutates the UI `Model<Live>`. `session_host::Host` then runs Floor pumping,
input dispatch, `app.draw_frame`, composition and presentation bookkeeping in
one UI thread. These are concrete blockers for a safe Core/Shell split, not
reasons to replace the existing Floor ledger.

Shell restart is not survivable today: `Live` owns the Desk and client
routes, `Nested` owns the Floor server receiver and picture store, and
`Mounted` owns the shell, modes and toasts in the same
process. Dropping that process drops the server and its client connections;
only remembered floating places are persisted. The future private protocol
must therefore let a new Shell attach to a still-running Core, read a
bounded snapshot, and use ordered/idempotent requests without making window
buffers pass through the Shell. The existing Floor message semantics should
be adapted behind that protocol rather than exposed as its wire format.

**Decision (December 15; what is built since is under "Order of building
it").** Do not split processes yet. Stage 1/S2 is now implemented as the
headless retained-scene `Tree` and atomic `Change` boundary described below,
with hostile ownership and motion tests. Stage 2 has started: the headless
presenter, content ledger and frame trace exist, and the session host now uses
the ledger, exact frame-trace identity, and Presenter policy at its existing
output boundary. The next slice is to carry route and timing evidence through
the protocol boundary; Core/Shell process work remains later. This keeps the
current desktop working while the Core-owned scene and presentation contracts
are integrated incrementally.

### Target

| Part              | Holds                                                                                                                     | Must never                                          |
| ----------------- | ------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------- |
| **Core** process  | Floor, seat, Desk (policy, focus, workspaces, layout, shortcuts), the retained scene, animation, presenter, window frames | run user-authored content, wait for the shell       |
| **Shell** process | menubar, dock, launcher, notifications, control centre, menus (D112)                                                      | be needed for a window to be shown, moved or closed |
| **Services**      | `livspeil-services`: one adapter per system service (D112); portals                                                       | hold window state, or block the core or the shell   |

In the core, the protocol, output and frame-drawing work are separate
threads. The output thread does per refresh only: apply ready changes,
advance animations, present, move the pointer. It never lays out text,
reads files or waits for a client.

1. **One source of truth.** Desk in the core owns what exists and where.
   The shell holds no state that would be lost with it: after a restart it
   reads the core's state.
2. **Retained scene.** Output, then layers (D95), workspaces and nodes: an
   app window (its buffers, its frame, its shadow) or a shell surface. A
   node has a transform, opacity, clip and corner radius. The presenter
   turns the scene into the existing renderer's draw list, so there is one
   renderer and no UI frame for a moving window.
3. **The animation core.** Livspeil's counterpart to Core Animation. A
   node property carries its motion as data (from, to, style, start time,
   start velocity), evaluated by the output thread for the time of the next
   vblank; nothing calls back into the shell or an app while it runs.
   Customizable: each kind of change (open, close, move, resize, workspace)
   has a style the person sets in `motion.toml`, a timed curve or a spring
   (Livspeil's own defaults are curves, D103). The shell, and later authors,
   choose styles and targets; they never run code in the core.
4. **Changes are transactions.** A set of scene changes, applied at one
   refresh. For tiles that share an edge it may wait, with a timeout, until
   they have drawn their new size (F6.3); a window that moves or changes
   size by itself waits for nothing (D119, D120).
5. **One frame path.** App commit, Floor, content ledger, presenter,
   vblank, `Presented` (F2). A whole-screen app is composed unless it is a
   game or a video (D105).
6. **Input.** The core hit-tests the scene as it is seen, mid-animation
   too, and resolves shortcuts. Only the shell's own are forwarded to it.
7. **Shell protocol.** Its messages are defined before the first new part
   of the shell (D121). The shell is a privileged Wayland client: its
   surfaces are ordinary buffers, and a private protocol carries scene and
   window requests, so they are ordered with its commits. In augmented mode
   and tests the same messages go through an in-process channel.
8. **Frames.** The core draws basic window frames with the UI kit, again
   only when title, state or theme changes. They survive the shell.
9. **Apps.** The core holds app identity (D102) and starts each app in its
   scope; the shell asks it to launch. Portals are a separate process.
10. **Failure.** Shell hung or dead: the core keeps every window, frames
    and shortcuts, and restarts it. GPU reset: the output side rebuilds
    from the ledger. Core dead: the session ends (F7.3, later).

### Order of building it

Each stage leaves a working desktop and deletes what it replaces.

| Stage | Work                                                                               | Deletes                                                     | Delivers     |
| ----- | ---------------------------------------------------------------------------------- | ----------------------------------------------------------- | ------------ |
| 1     | The scene and animation as a headless model, driven by today's thread              | window views in `view.rs`, `motion.rs` and its spring adapter (deleted, December 26) | F2.6's model |
| 2     | Presenter over the scene, content ledger, frame trace (F2 slices 3, 4, 6)          | `Pacing`, `Refresh`'s decisions, the picture maps           | F2.1 to F2.5 |
| 3     | Output thread: presenter, composition and pointer leave the UI thread (F2 slice 5) | the UI frame in the app's path                              | F2.6, F5.1   |
| 4     | Transactions, for tiles that share an edge (D120)                                  | each tile showing its new size when its own app is ready    | F6.3         |
| 5     | Core and shell processes, the private protocol                                     | Live as one program                                         | F7.5         |
| 6     | App identity, then portals and appearance                                          |                                                             | F1.6, F1.4   |

Between stages 2 and 3 come the core and shell messages and the everyday
desktop on them (D121, F14), in one process.

Stage 1 status (done 2026-12-26, seat-verified):
`livspeil-ui-compositor`'s `Tree` is a headless, `Send + Sync` retained tree
with atomic changes, shared-theme motion, property clamping, bounded
departures and events, and adversarial tests. Live's windows and workspaces
move on it (`livspeil-live/src/stage`): `changes.rs` holds the rules, Desk in
and scene changes out; `strip.rs` the workspaces; `show.rs` alone writes the
interface's layers. Not yet, and stage 3's work: the renderer draws from the
layers, not from the tree, and both run on the interface's thread. The tree
holds no app content and no frames.

Stage 2/presenter status (2026-12-15): the same crate now contains a
headless `Presenter` policy. It makes one deterministic wait/compose/scanout
decision from one refresh's facts, refuses to compose without a screen or
buffer, gates direct scanout explicitly, and bounds the unknown-content VRR
heuristic. The session host now uses it as the only timing, routing and VRR
policy authority; `Pacing` and `Refresh` were removed. Host-relative time,
dynamic output intervals, `seat.toml` modes, and
screen/pause reset and acknowledgement boundaries are adapted at the host.
The Pictures adapter probes scanout eligibility before Presenter chooses a
route, while output ownership transfers only after successful scanout. In
`Fullscreen` mode VRR follows a covering surface even when it sends no new
frames. Focused tests cover in-flight frames, no-op rests, scanout fallback,
declared and steady content, covering-surface changes, fullscreen idle
behavior, clamped time and refresh, and invalid configuration.

The `OutputController` is the output boundary: a plain `Send` value with one
owner and no lock (A64), which owns the presenter and `Flights`, the one record
of the frames the screen has not answered about (it replaced `ContentLedger`,
`FrameTrace` and the host's adapter between them). A decision and the
bookkeeping cannot fail. It has no mailbox yet: Stage 3 adds one when an output
worker exists. The session host uses it at the existing output boundary;
composition, pointer movement and GPU resources remain on the host thread because
`Pictures`/`Store` are not `Send`. The host only translates words between it and
the Floor (`session_host/presentations.rs`) and keeps sampled logs. Presenter now owns
runtime policy, but `wp_presentation`/`commit-timing-v1` remain unadvertised,
so no protocol-level presentation claim is made yet. Live now sends a
bounded `PresentationDiscarded` message for each exact Floor-originated
`(window, generation)` identity terminated by replacement, release/refusal,
pause/reset, traced pre-submit/render drop or teardown. Floor removes
only that generation's callback batch; duplicates and unknown generations
are harmless and future generations remain queued. Session and nested hosts
keep `wp_presentation` disabled until the complete end-to-end contract is
accepted; this work does not implement or claim `commit-timing-v1`.

The change to the order so far: F2 slice 3 comes after stage 1, because
the presenter reads the scene. The bounded output controller is the safe
boundary for the next worker slice; the actual output-thread move remains
open until composition and pointer ownership can cross it without sharing
`Rc<RefCell>` state.

Cost: the shell's surfaces take one more buffer import; app pictures never
pass through the shell. Not measured or tried: wgpu drawing from two
threads on NVIDIA, the latency of the shell protocol.

## Architecture as built

Who owns what (the `livspeil:plan` skill's ownership rule follows it):

Direction (D97): a compositor core (the Floor, the seat, presentation and
default window behaviour) and one shell process (Live's UI) that can fail
and be restarted without the apps noticing. Today both run in Live's
process (F7.5).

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
- **Session log** (`livspeil-log`): shared numbered session-log paths,
  retention and stderr capture used by Live and the CLI.
- **Floor** (`livspeil-floor`, GPL, Linux): the Wayland server and
  XWayland, and in a session the seat (libseat, libinput, DRM). Owns
  protocol objects and client buffers; lends app buffers and scanout
  buffers to Live (D89 to D92, D94).
- **GPU interop** (`livspeil-gpu-interop`): the one crate allowed `unsafe`
  (D88): DMA-BUF import, render targets, explicit sync.
- **Dream** (`livspeil-dream`): the 2D editor of a room's graph.
- **Release** (`livspeil-release`): local releases and updates (D93).
- **Inspect** (`livspeil-inspect`): what a part reports about itself on
  request; today the Floor's report, read by its tests (D129).
- **Settings** (`livspeil-settings`): every setting as data, D113's
  schema: its key, file, kind, default, words, hosts and pane; editing one
  key in its file. Live's checked writer stores through it (F14.5).
- Not built yet: the Shell's services (menubar, settings, notifications),
  the world's layers (L5), a data bus and package manager, hardware tiers.

## Kernel as built (P0, complete)

Crates: `livspeil-node-api` (MPL-2.0), `livspeil-graph`, `livspeil-params`, `livspeil-cmd`, `livspeil-room`, `livspeil-nodes-core` (nodes with `*.node.toml` specs), `livspeil-script` (out-of-process script workers + Python SDK), `livspeil-wasm-host` (sandboxed WASM node packages, wasmtime 48 LTS), `livspeil-cli` (`validate`, `fmt`, `cook`, `diff`, `assets`, `run`), `livspeil-log` (shared session logs), `livspeil-testkit`.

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
- M1.3 core, layout, theme, motion (#28): models/views, input and focus, motion styles with bounded built-in curves and explicit spring support, Taffy layout (bug workarounds in #34), tokens, `motion.toml`/`theme.toml`/`keymap.toml` with hot reload.
- M1.4 paint bridge (#32), M1.5 winit host (#31), M1.6 widgets (#33), M1.7 AccessKit tree (#30).
- M1.9 gallery and fully wired host (#35): `cargo run -p livspeil-ui-gallery`; PaintRenderer, AccessKit adapter, IME, cursors, clipboard, caret blink.
- M1.10 containers (#36): ScrollView (momentum, rubber band), VirtualList (100k rows), Panel, DockView, Menu/MenuBar/ContextMenu, Titlebar with window requests, Bézier wire primitive, NodeCanvas over a `NodeGraphModel` trait with culling, LOD and minimap.
- M1.11 (#38): gallery pages for containers and the node canvas, host applies window requests, Linux (Wayland/X11) run docs.
- Round 14 (#39–#43, #45): optional Linux AT-SPI feature, neutral colours and softer shadows, popups without scaling, bounded trackpad overscroll, macOS blur path with fallback, IconButton styles, Tabs, Popover, Dialog/Sheet, Toast.
- Round 14 (#47, merged locally): frame HUD (F3) and frame log (F4), present-mode overrides, NodeCanvas CPU trims. The stutter cause is not yet identified and the 1 ms target is not met.
- Floor spike (#46, merged locally): `crates/livspeil-floor` (GPL, Linux only), nested compositor and untested TTY skeleton; renderer recommendation in `docs/decisions/floor-renderer.md`.
- M1.12: Boxicons free set in `livspeil-ui-icons`, icons in `IconButton` and menus. Since A29 slice 7 the single source is the whole Boxicons core set (npm `@boxicons/core` 3.0.0, MIT) in `assets/icons/boxicons-core/`; the 49 icons of the website's 3.0.8 set (CC BY 4.0) were replaced.
- M1.13: tab overflow affordance, wrapped text measured at its real height, narrow and short gallery windows; ranked critique on the board (U01 to U15).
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
2. Return to one pull request per change, merged by the owner (`CLAUDE.md`, "How work is organised").
3. Consider branch protection on `main` requiring those checks.

4. The CLA: settle the five points at the end of `CLA.md`, then set the
   repository variable `CLA_ENABLED` and the `PERSONAL_ACCESS_TOKEN` secret.

The `CLA` workflow stayed on, but does nothing until then. The sign-off check
(D110) is on for every pull request.

## Risks

1. Own UI toolkit (text/IME/scroll/a11y) is the largest solo risk — now mostly built and working in a real window on the owner's Linux machine; screen readers, macOS and weaker GPUs are untested.
2. Blur/effects cost on Intel iGPU.
3. ~~Floor needs Linux while dev is on macOS~~ resolved by D51; the new risk is keeping macOS green without daily use: CI would cover it, but it is off until production (D77), so only a gate run on a Mac does.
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
3. Answered (owner, December 26): a change of size is one redraw. The frame moves by itself, and the app draws once, for a size that covers its window all the way; its picture is never stretched (D119, after D116 to D118 were tried on the seat; F6.1).

Round 15's first question (what the Floor must do before it can replace Hyprland, D68) is answered by Track F.

Deferred by D66: the design critique (board, U01 to U15), the dark surface ramp, and the missing cross, trash, plus and lock icons.
