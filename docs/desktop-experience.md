<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# The desktop experience: what Livspeil must deliver

Written December 12, after the owner stopped the patching: Minecraft in
fullscreen or borderless updates its picture only after a click, feh still
misbehaves, and fixes kept landing one symptom at a time. This document
comes first. It says what the experience must be, state by state, as the
best desktops deliver it, and lists everything that is wrong today against
it. The architecture is judged against this document next, and only then
are fixes planned. Nothing here proposes a solution.

The flow from now on:

1. **Experience** (this document): every state a user can be in, what they
   see and feel there, and a deliverable that can be checked.
2. **Architecture**: does the current design deliver each deliverable by
   construction? Where it does not, what design does. Written as its own
   document, reviewed by the owner.
3. **Plan**: slices from the architecture, each closing named
   deliverables, with tests first (the `livspeil:plan` skill).
4. **Seat acceptance**: the owner runs the checks below; a deliverable is
   met when its check passes on the seat.

The stabilization board stays the ledger of findings and evidence; this
document is the target it is measured against.

## 1. Where we are (December 12)

Accepted on the seat (at `23bbced`): Firefox in daily use (no offset, menus
work, no blank or flickering frames on focus or resize), GTK and Firefox
menus with submenus, the Debug mode's speed, X11 apps opening focused and
fullscreen.

Not working, as the owner reports it:

- **Minecraft (X11) in fullscreen or borderless is unplayable**: the
  picture updates only after a mouse click or similar input. New, cause not
  known. The session log of that run (session 30) shows direct scanout
  switching on and off every frame, often within a millisecond, about 34
  times in a minute. Variable refresh was off in that run (`seat.toml`
  still says `vrr = "off"`), so it is not the cause.
- **feh in fullscreen still misbehaves when it switches images.** With
  `vrr = "off"` the flicker went (an earlier session). The "automatic"
  variable refresh shipped since has not been tried on the seat yet,
  because `seat.toml` still turns it off.
- Video and frame rate in the browser (V05) are still open from the
  owner's first reports.

What is known about the code, beyond the symptoms:

- A covering window drops out of direct scanout on every redraw it did not
  cause, and comes back with its next buffer: the screen alternates between
  the app's buffer and a composed copy (proven headless with the real feh,
  A38). That matches the log above.
- The rules for when Live draws a frame, when an app's frame counts as
  shown, and when the app may draw again live in several places (the UI's
  frame scheduler, the session host's pacing, the picture store, the
  Floor's callbacks and leases). Each was fixed locally, not designed as
  one clock.
- Many board rows from the December 6 to 9 work are "In progress" with
  local evidence only (section 4).

## 2. The reference: how the best desktops behave

Ideas, not templates; what users of these systems take for granted.

- **macOS.** Every app's frames go through WindowServer at the display's
  rate; a fullscreen app gets its own Space and, when nothing is drawn over
  it, goes to the display directly. ProMotion displays change refresh
  smoothly for all content (fast while scrolling, low when still) because
  the panels are made for it; external adaptive-sync displays are used for
  fullscreen games. Game Mode gives a fullscreen game priority on CPU and
  GPU and halves Bluetooth input latency. The pointer never stutters, even
  when an app hangs.
- **Windows 11.** A borderless fullscreen game gets the same latency as
  exclusive fullscreen ("independent flip": the game's buffer goes to the
  screen with no copy), and variable refresh works for windowed and
  borderless games ("optimizations for windowed games"). Alt-Tab out of a
  fullscreen game is instant and comes back to the same state. Video uses
  overlay planes. Dynamic refresh raises the rate while scrolling or inking
  and lowers it when still, on panels that support it.
- **KDE Plasma 6.** Direct scanout of fullscreen windows, adaptive sync
  set to "automatic" (fullscreen apps), tearing allowed for games that ask
  for it (`wp_tearing_control`), triple buffering when the GPU falls
  behind. Settings apply as they are changed.
- **GNOME 47/48.** Direct scanout of fullscreen windows, dynamic triple
  buffering, variable refresh as an experimental setting, settings that
  apply at once.
- **SteamOS (gamescope).** Games run in a compositor built for them:
  direct scanout, variable refresh, frame limiting, an overlay that does not
  disturb the game's frames.

What all of them share: an app's new frame is on the screen at the next
refresh without anything else happening; the screen does no work for
content that does not change; switching between apps and modes never shows
a wrong frame; the pointer and the keyboard always respond.

## 3. States and deliverables

### 3.1 The states a window can be in

Every deliverable must hold in every combination that applies:

- **Placement**: floating; tiled; filling the work area; borderless
  (the app sized itself to the screen without asking for fullscreen, as
  Minecraft's "borderless" and many games do); fullscreen (asked for, or
  started so); hidden (another workspace).
- **What is over it**: nothing; its own menu or popup; another window's
  popup; a notification or the launcher; the pointer only (on its plane, or
  drawn); the Debug mode.
- **What it shows**: still; interactive (typing, scrolling); animation;
  video (24, 30, 60 fps); a game (its own rate, up to the monitor's).
- **Where its pixels come from**: Wayland shared memory; Wayland GPU
  buffer; X11 through XWayland (GPU or memory); several surfaces (a video
  in a subsurface, a menu).
- **How the screen shows it**: composed by Live; directly (direct
  scanout); with fixed or variable refresh.
- **The session**: running; another console (VT switch) and back; the GPU
  slow or reset; the app hung or crashed; Live restarted.

### 3.2 Deliverables

Each deliverable has the experience, how it must behave, and the check
that says it is met (automated where it can be, and on the seat).

**D1. Every frame an app makes is shown, by itself, at the next refresh.**
An app that draws a new frame sees it on the screen at the next refresh
of the monitor, in every state above, with nothing else happening: no
mouse move, click, or other window needed. Frames are never shown twice
when a new one is ready, and never skipped while the app is under the
monitor's rate.
Check: a test client drawing at 30, 60 and 144 fps in each placement and
each display path has every frame presented, the next one after the
monitor's refresh, with no input at all; on the seat, Minecraft, vkcube and
a video in fullscreen, borderless and windowed.

**D2. Fullscreen and borderless games play like on Windows and macOS.**
Smooth at the monitor's rate (or the game's), frame pacing even (99 % of
frame intervals within half a refresh of the game's rate), no added
latency over direct scanout when nothing is over the game, mouse look
smooth with relative motion, variable refresh when the monitor has it (no
tearing unless the game asks for it). Borderless behaves like fullscreen.
Alt-Tab (or the desktop key) out and back is instant and leaves the game
as it was.
Check: the frame trace (D11) of a fullscreen and a borderless game shows
direct scanout held for the whole run, intervals within the bound and no
frame waiting for input; seat: Minecraft for five minutes in each mode.

**D3. Video plays without judder.** 24, 30 and 60 fps play at their rate
with even pacing, in a window and fullscreen, from the browser and from
a player (mpv); the window around it stays still; variable refresh helps
fullscreen video when the monitor has it.
Check: frame trace of a 24 fps and a 60 fps video; seat: a browser video
and mpv in a window and fullscreen.

**D4. Still content costs nothing and never flickers.** When nothing
changes, Live draws nothing and the screen keeps its picture; the GPU and
CPU idle. A still picture changing (a slideshow, a page) shows the new
picture once, with no flash of brightness, black or an older picture, at
fixed or variable refresh.
Check: idle desktop and a fullscreen still picture use no GPU work per
refresh in the trace; seat: feh slideshow in fullscreen with variable
refresh on and off.

**D5. Changes of state never show a wrong frame.** Opening, closing,
focusing, resizing, tiling, going fullscreen and back, switching
workspaces, a menu opening over a fullscreen app: no blank, black,
stretched, cropped, old-sized or stale frame; the old picture is held at
most until the new one is ready (one or two refreshes), then replaced in
one step. Fullscreen and borderless switch without a flash.
Check: the existing transition tests plus each one with a GPU client and an
X11 client; seat: Firefox, a GTK app and Minecraft through each change.

**D6. The pointer and keys always respond.** The pointer moves at the
monitor's rate whatever the apps do (hung, slow, fullscreen); a click lands
where the pointer is drawn; keys go to the focused window, shortcuts work
in fullscreen, no key stays stuck across a focus change; games get pointer
lock and relative motion.
Check: input tests through real keys and the pointer, with a hung client
and a slow GPU; seat: the same.

**D7. Windows and focus behave as expected.** A new window opens focused
where it belongs, without stealing focus from what the user is doing;
attention is asked, not taken; menus open where they should, take the
keyboard and close on a click outside; a window's own popups work in every
placement.
Check: the existing focus and menu suites (seat-accepted for menus).

**D8. Every app family works.** GTK, Qt, Firefox, Chromium and Electron
natively; X11 apps and games through XWayland (Steam, Wine and Proton,
Minecraft); video players; with shared memory and GPU buffers.
Check: the real-app probes in `real_clients` for each family, plus the
seat matrix.

**D9. Nothing takes the desktop down.** An app that hangs or crashes
affects only itself; a slow or reset GPU does not freeze input; a console
switch and back restores the screen, the pointer and the apps; Live
restarting does not lose the session's apps (later).
Check: the disconnect, hang and device-loss tests; seat: VT switch to
another desktop and back, a killed app.

**D10. Settings are discoverable, documented and live.** Every setting has
a documented file, key, default and range; changes apply when the file is
saved; a mistake is shown and the last good settings are kept (A39).
Check: the reference page test; seat: change `vrr`, the scale and the
pointer speed while running.

**D11. A problem can be shown, not described.** When something stutters
or flickers, one action saves the last seconds: per window, each frame from
the app's commit through the Floor and Live to the screen, with the path it
took (composed or direct, fixed or variable refresh) and why. The owner
sends that file instead of a description.
Check: the save holds the frames of a test run, each with its path and
timings; it holds no private content (no titles or URLs unless asked).

**D12. Budgets.** Idle desktop: no frames drawn, CPU near zero. A
fullscreen app shown directly: Live does no composition. No full-window
CPU work per frame when a GPU is present. Input to screen within two
refreshes when composed, one when direct.
Check: the trace's counters in the tests above.

## 4. The to-do list, by deliverable

Every open item, in plain words, mapped to what it blocks. Board ids in
brackets.

**D1 Every frame shown by itself**

- Minecraft fullscreen and borderless update only after input. Cause not
  known. (new; P0)
- A covering window drops out of direct scanout on every redraw it did not
  cause; the screen alternates between direct and composed. (A38 slice 1)
- When an app's frame counts as shown, when it may draw again (frame
  callbacks, FIFO barriers, presentation feedback): answered at different
  points today, before the screen showed anything. (T02, T03)
- Browser video and frame rate. (V05)

**D2 Games**

- Minecraft's earlier OpenGL start failure under XWayland. (S02)
- Variable refresh "automatic" not yet seen on the seat. (A38)
- No tearing control for games that ask for it. (not on the board)

**D3 Video**

- Video in a subsurface over its window (alpha, crop, scanout while it
  changes) is not verified. (R06 remainder)
- Hardware-decoded video (NV12) only on drivers that expose it. (T05)

**D4 Still content**

- feh's flicker on image switches: fixed by "automatic" variable refresh,
  not yet seen on the seat. (A38)
- Composition of unchanged frames after a redraw elsewhere. (A38 slice 1)

**D5 Changes of state**

- Shared-memory windows whose crop changes without a new buffer. (A02,
  R12)
- Menus that reach past their window, and the menus of a hidden window.
  (A15, D95)

**D6 Pointer and keys**

- The UI thread waits on the GPU after each frame; a slow GPU stalls
  input. (T01)
- Seat input changes since December 5 (scale, cursor plane, keyboard
  layouts, repeat) without a full seat pass. (S06)

**D8 App families**

- XWayland start and recovery. (S03)
- Child environment of launched apps. (S04)
- IME, layer popups, drag and drop between apps. (S07)

**D9 Nothing takes the desktop down**

- A buffer released while a composition may still read it. (R04)
- Bounded holding of GPU buffers; disconnect and device recreation on the
  seat. (T07)
- Root GPU content and tree frames, `Keep` of content Live never had,
  coalescing frames. (R02, R03, R05)
- Surface tree ordering, opacity, and the size of hostile trees. (R08, R09,
  R11)
- Scanout ownership across VT switches and screen changes. (S01)
- Release staging of builds. (S08)

**D10 Settings**

- `seat.toml` applies only at session start; no reference page. (A39)

**D11 Showing a problem**

- The debugging suite and its canvas. (A28, A29, A33)
- Structured logs. (A30)
- Composition failure diagnostics. (T06)
- The frame trace per window from commit to screen, as D11 describes, does
  not exist yet as one record.

**D12 Budgets**

- Measured only for the Debug mode and composition; not as a check.

## 5. Questions the architecture must answer

Not answers: what the next document must decide, for each deliverable.

1. **Who owns the frame clock for app content?** D1 says an app's frame is
   shown at the next refresh by itself. Today Live draws when its UI wants
   a frame and a screen buffer is free; does an app's new frame always make
   it want one, in every path (direct, composed, X11)? Minecraft says no.
2. **One presentation decision per refresh.** Which windows are composed,
   which go to a plane directly, whether refresh is variable: one decision
   from the whole screen's state each refresh, or several rules reached
   from different places, as now?
3. **What "shown" means.** One definition of when an app's frame was shown
   (the vblank that put it on the screen), from which frame callbacks,
   FIFO, presentation feedback and buffer release all follow.
4. **One state machine per window's content.** No picture yet, live,
   held during a change (D5), hidden, closing: where it lives and who
   changes it.
5. **Threads.** What runs on the UI thread, what on a render or output
   thread, so that D6 holds when the GPU or an app is slow.
6. **Measurement built in.** The D11 trace as a by-product of the design
   (each frame carries its identity from commit to vblank), not a log
   added later.
7. **What is deleted.** Which of today's paths, flags and fallbacks the
   design makes unnecessary.

## 6. Seat checks the owner runs

When a slice says it closes a deliverable, these are the checks, in a
few minutes each:

1. Minecraft fullscreen, then borderless, then windowed: does the picture
   move on its own, smoothly, with mouse look? (D1, D2)
2. A video in Firefox and in mpv, windowed and fullscreen. (D1, D3)
3. feh slideshow fullscreen, `vrr` on "auto": any flicker? (D4)
4. Firefox and a GTK app: open, resize, tile, fullscreen and back, menus.
   (D5, D7)
5. A VT switch away and back with a game running. (D9)
6. Change `seat.toml` while running. (D10)
