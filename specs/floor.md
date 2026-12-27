<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# Livspeil Floor spec (v0)

The Floor is Livspeil's Wayland server and seat owner (Smithay, GPL,
Linux only): it speaks to apps, owns their buffers, and in session mode
owns the monitor and input devices. This spec is how it is built: the
protocols and modes, how a window's surfaces become one frame, how app
pictures reach Live, and the session screen. The desk spec
([`desk.md`](desk.md)) is what Live and
the Desk do with them; open work is on the [board](../docs/board.md).

Parts 1 to 5 were merged on 2026-12-12 from five documents written between December 4 and 9
(`desktop-protocols`, `wayland-surface-tree`, `app-pictures`,
`floor-tty-plan`, `floor-spike-checklist`); each part keeps its text as
written then, and its status notes are as of that date.

Parts:

1. [Protocols and modes](#part-1-protocols-and-modes): The protocols each mode serves, what apps need, the session boundary. The `globals` block below is read by the Floor test N78: the server must advertise exactly these.
2. [Surface trees](#part-2-surface-trees): How a window's surface tree (subsurfaces, popups) becomes one frame for Live: invariants, commit rules, buffer lifetime.
3. [App pictures](#part-3-app-pictures): How an app's pixels travel from its memory to Live (D90 to D92), compared with Hyprland.
4. [The session screen](#part-4-the-session-screen): Live on bare metal: who owns the monitor, the first seat run, the way back to the console.
5. [Owner checklist: the Floor on real hardware](#part-5-owner-checklist-the-floor-on-real-hardware): The checklist the owner ran for the Floor spike (nested and TTY builds); kept for rerunning on a new machine or driver.
6. [Presentation, the frame clock (F2)](#part-6-presentation-the-frame-clock-f2): How an app's frame reaches the screen and when the app may draw again; the F2 architecture review and its design (proposed).

## Part 1: Protocols and modes

This document describes which platform and client protocols are involved in
each Live Mode. It distinguishes implemented protocol paths from behavior
that has been validated on this machine and coverage that still needs broader
real-client or cross-driver testing.

The [board](../docs/board.md) tracks
confirmed rendering/ownership defects and the remaining validation work.
Browser scaling, video and frame-rate failures are still open; basic seat
startup and lifecycle tests do not establish general application correctness.

### Mode matrix

| Mode | Command | Outer display protocol | Client protocol | Pixel destination |
| --- | --- | --- | --- | --- |
| Augmented | `livspeil try --demo` | winit over the host's Wayland/X11/native window system | In-process `Blank` clients; no external client protocol | A winit window |
| Nested | `livspeil try [APP...]` | winit over the existing compositor | Livspeil's Wayland server socket | A winit window |
| Session | `livspeil wake` | None; direct Linux seat and display | Wayland clients through the Floor | DRM/KMS scanout buffers |

`livspeil wake` (internally `livspeil-live --session`; `make session` remains
a compatibility alias) runs Live on the seat (spec slice T2): the same
Wayland server as nested Live serves apps there, on the screen's GPU. The
session message layer, scanout backend, input mapping, session host and
headless tests are implemented. The owner has validated real-seat
modesetting, vblank behavior and the basic session path on the NVIDIA RTX
5070 Ti / DP-1 setup; broader application and driver coverage remains.

### Augmented mode

The default mode is an ordinary application window. `winit` owns the host
window and translates its keyboard, pointer, clipboard and window events into
the UI toolkit. `wgpu` renders the Live desktop into that window using the
platform GPU backend. Sample clients are in-process, so they do not connect
to a Wayland socket and do not cross a client protocol boundary.

On Linux, the host window is placed through the existing Wayland or X11
desktop. On macOS, it uses the native winit backend. The existing compositor
owns the outer window; Live does not own a seat or a display mode.

### Nested mode

Nested mode has two protocol layers:

1. The outer layer is the same winit window described above.
2. The Floor runs a protocol-only Wayland server on its own socket. Clients
   receive its `WAYLAND_DISPLAY` and never connect to the user's outer
   compositor.

The Floor currently serves or uses these Wayland protocols:

- Core surfaces and buffers: `wl_compositor`, `wl_surface`, `wl_shm`,
  `wl_buffer`, `wl_callback`, `wl_region` and `wl_subcompositor`.
- Windows and output: `xdg_wm_base`, `xdg_surface`, `xdg_toplevel`,
  `wl_seat`, `wl_output`, server-side decorations and `xdg_activation_v1`.
- Scaling and damaged rendering: `wp_viewporter` and fractional-scale
  support.
- Output metadata: `zxdg_output_manager_v1` v3 reports the logical output
  position, size, name and description alongside `wl_output`.
- Selection: `wl_data_device_manager` and the primary-selection protocol.
- Pointer constraints: `zwp_pointer_constraints_v1` and
  `zwp_relative_pointer_manager_v1`.
- Content type: `wp_content_type_v1`; what a window says it shows (photo,
  video, game) reaches Live once it is open and on each change, and its
  variable refresh follows it (a game or a video turns it on with its
  first fullscreen frame, a photo never; A38).
- Frame scheduling: managed `wp_fifo_v1`; FIFO barriers are released after
  the corresponding surface frame has been consumed by Live. This is a
  client-commit ordering boundary, not a claim that the frame has reached
  the physical vblank yet.
- GPU buffers: `zwp_linux_dmabuf_v1`, with compatible formats, explicit plane
  counts and modifiers. Single-plane RGB is supported wherever the Vulkan
  external-memory path is available; linear, non-disjoint two-plane NV12 is
  supported when the device exposes wgpu's native NV12 feature. Tiled,
  disjoint, higher-bit-depth and auxiliary-plane layouts remain fail-closed.
  `linux-drm-syncobj-v1` is offered when the render node supports the
  required synchronization path.
- Presentation timing: neither nested nor session mode currently advertises
  `wp_presentation`. The internal path now carries one server-issued content
  generation from the Floor commit snapshot through Live's retained content
  and output submission to the session driver's `Shown` event. Advertisement
  remains gated until the delayed-submission, failure, pause/resume,
  direct-scanout and real-client acceptance matrix is complete. Session logs
  retain a bounded, sampled log of each window's content in frames and exact
  totals of what became of the frames (`session frames`).

The Floor validates client-owned buffers, reads shared-memory damage safely,
and sends windows, pictures, input and lifecycle events to Live through the
internal `FromFloor`/`ToFloor` message boundary. Live applies desktop policy,
layout, focus and rendering. DMA-BUF clients can be imported without a CPU
copy; shared-memory clients are uploaded by Live.

XWayland (spec slice X1): nested Live starts its own Xwayland through
the Floor and gives its display to the programs it starts; X11 toplevels
become Live windows, their menus and tooltips (override-redirect windows)
are Live overlays at their place, and their size requests go to the desk.
`ServerOptions::xwayland` is the explicit capability boundary: production
hosts leave it enabled, while native-only probe hosts disable it so their
launch and teardown lifecycle cannot depend on a private X server. Native
launches still wait for the picture source's GPU-ready boundary; they simply
receive no `DISPLAY`.
It never uses the outer desktop's X server.

Displays are reclaimed by one compositor at a time (A78). A display is
looked at without any lock; only when a stale lock or socket is found is
the reclaim right taken: an advisory lock on `/tmp/.X11-unix`, which
every user can open and the kernel releases if its holder dies; a
reclaim that waits more than 200 ms for it counts the display as taken.
Under it, only what was looked at is removed (the same lock file with
the same contents, the same socket file), so two compositors reclaiming
the same display never remove each other's lock; the connect that tells
a live socket from a dead one never runs under it.

XWayland's life (A78) is one state in the Floor, `x11::life::Keeper`:
off, starting, running, waiting to start again, or down for the session.
A server that dies (it exits, crashes, is killed, is not ready within
`XwaylandPolicy::start_limit`, or its window manager cannot start) is
buried at the end of the turn that saw it, outside Smithay's callbacks
and before the turn's flush, so what the burial's dispatch answers leaves
in the same turn:
its window manager and reader go, its process is stopped, its windows
close through the removal path of any gone client, the seat lets go of
them at once (popup grab, keyboard focus, pointer focus and grab), and its loop source
goes, which disconnects its Wayland client once and removes the display's
lock and sockets. Smithay's shell state, which pairs surface serials with
surfaces and never forgets them, is made anew with each server, as a new
server counts its serials from the start again. Live is told at once
(`FromFloor::Xwayland(Err(XwaylandDown::Restarting { .. }))`): the
launcher's launches wait for the new server, as at the session's start,
and start with its number; a launch waits at most `LAUNCH_WAIT` (3 s:
XWayland is ready in well under a second and its first restart waits
0.5 s), then it and those after it start without a `DISPLAY` (logged
once) until XWayland says again. The session's activation environment
keeps the old `DISPLAY` until a new number replaces it, so it is
published once per new display, by a `dbus-update-activation-environment`
that runs beside the session host's pump and is reaped by a later pump
(waited for at most 2 s before the next one and at the session's end,
then killed). This is a deliberate trade: a D-Bus-activated X11 app
started in the gap gets the dead display if the new server takes
another number (normally it takes the same); clearing it would cost two
publications per restart and still fail such an app.
The new number is the same one when the old server's files are gone
(normally), else the next free one. When X11 is given up or cannot start,
launches start without a `DISPLAY` and the activation environment
clears it. The restart
is eager, after a wait: programs started meanwhile, and D-Bus-activated
ones, find a display without a socket-activation path. Each quick death
(before ready, or within `healthy_after`) doubles the wait from
`first_restart` (500 ms) up to `max_restart` (5 s); `give_up_after` (6)
quick deaths in a row give up for the session, logged as an error and
told to Live (`XwaylandDown::GaveUp`). Wayland clients are not affected.
Nothing yet tells the person: the notice that X11 apps are gone for the
session comes with notifications (F14.4).
A restart that cannot start a server (no memory or descriptors just
after a crash) is one more quick death; only the session's first start
gives X11 up when it cannot start (`XwaylandDown::CannotStart`).
When the server shuts down, XWayland is stopped the same way and its
source goes at the loop's last settle, so a session (and each test's
Floor) leaves no display files behind. An ended server's window manager
is kept until its event source has
delivered its last event (its connection is shut down so that comes
soon), and only the running server's manager reaches the Floor's
handlers: late events of an ended server never touch the new one.

The Floor's thread never waits long on a stopped X server (A78). Its own
connections (the reader of initial window states, and the watchdog's)
wait at most `XwaylandPolicy::reply_limit` (1 s) for each answer.
Smithay's window manager asks and waits with no limit, so a watchdog
thread per server, started before the window manager is, looks at how
long the Floor's current turn has run (a loop source marks each turn's
start after the poll and its end before the next): past half the limit
it asks the server itself, and waits for that answer. While none comes
and the Floor is still in that same turn, one rule decides, from the
process state in `/proc/<pid>/stat` (`watchdog::cut_off`, also applied
when the reader's question goes unanswered):

- stopped (`T`, `t`): cut off after `reply_limit`;
- running or sleeping but not answering (`R`, `S`): cut off after
  `stuck_limit` (10 s, the kernel's GPU job timeout on amdgpu and i915,
  after which a hung GPU is reset). A GPU stall the session survives
  shows here, since fence and syncobj waits are interruptible, and must
  not kill every X11 app;
- in an uninterruptible kernel wait (`D`: disk or network I/O, a hung
  FUSE or NFS font mount, a wedged driver): cut off after three
  `stuck_limit` (30 s). Such a wait is usually brief, but it may never
  end, and the Floor must not be held for good.

Until the watchdog has its connection (the server answers it only once
its window manager runs), how long the Floor's turn has run stands for
how long the server has not answered, under the same rule. The cutoff
shuts down the window manager's socket, which ends every wait on it at
once (so it frees the Floor even when a kill cannot end a process in
`D`), and kills the process through a pidfd (a stopped one too); the death is then buried as any other, with
`XwaylandExit::Unresponsive`. A stopped server holds the Floor at most
about twice the reply limit (measured 0.45 to 0.6 s with a 0.3 s limit).
A server that does not answer while the Floor does not wait on it (a
debugger's stop) is left alone; only its X11 apps wait. XWayland 24.1
goes on answering its window manager during an app's server grab
(measured), so a held grab holds neither the Floor nor the watchdog's
question, and does not stop the server.

Layer-shell is available as an explicit, opt-in capability for protocol
fixtures and future hosts: the current bridge accepts
`zwlr_layer_surface_v1` surfaces and their layer-parented XDG popups, computes
checked output geometry and exclusive zones in Floor, and renders their
detached content in Live's ordered background/bottom/top/overlay layers.
Mapped exclusive top/overlay surfaces receive keyboard focus, on-demand surfaces can be selected through
the typed focus boundary, and the previous focus is restored on unmap. The
session host's pause boundary withdraws focus/grabs; content waits at Live
(one frame per window) and is drawn on resume. The default nested and session
hosts keep `ServerOptions::layer_shell` disabled until physical VT and toolkit
acceptance are complete. It is
therefore not listed in the default globals block below.

Unsupported multi-plane buffers and buffer transforms are not served; the
feature-gated linear NV12 path is limited to sampled composition and is not a
scanout target. Cross-client drag-and-drop is handled by Smithay's data-device state and pointer grab path, with structured
lifecycle diagnostics, but still needs toolkit and physical-seat acceptance;
see "What apps
need" for what each breaks.

The planned subsurface ownership and lifetime boundary is specified in
[part 2](#part-2-surface-trees).

### What apps need

The globals a client sees, by interface and version. The Floor's test
`n78_the_globals_are_the_documented_ones` reads this block and fails when
the server advertises something else, so the list cannot drift. `gpu`:
only with a render node (not in the headless test); `xwayland`: only to
Live's own Xwayland.

```globals
ext_data_control_manager_v1 1
wl_compositor 5
wl_data_device_manager 3
wl_output 4
wl_seat 9
wl_shm 1
wl_subcompositor 1
wp_fractional_scale_manager_v1 1
wp_viewporter 1
zxdg_output_manager_v1 3
xdg_activation_v1 1
xdg_wm_base 6
zwp_pointer_constraints_v1 1
zwp_primary_selection_device_manager_v1 1
zwp_relative_pointer_manager_v1 1
zxdg_decoration_manager_v1 1
zwp_linux_dmabuf_v1 gpu
wp_linux_drm_syncobj_manager_v1 gpu
wp_fifo_manager_v1 1
wp_content_type_manager_v1 1
org_kde_kwin_appmenu_manager 2
xwayland_shell_v1 xwayland
```

`wp_presentation` v2 is implemented behind `ServerOptions::presentation`,
which the current session and nested hosts leave disabled. Content generations
are explicit in the Floor/Live boundary and output reports. The internal
terminal-discard path now carries one exact `(WindowId, generation)` at a time;
Floor removes only that callback batch, preserving future generations and
ignoring duplicate or unknown identities. The global remains absent from this
nested/headless block and from current session globals until the complete
adversarial and physical acceptance gate is complete. This does not implement
or claim `commit-timing-v1`.

What remains missing or partial, and what it breaks
(Seen: observed on the owner's seat; Expected: from how the toolkit
draws, not seen here yet):

| Feature | State | What breaks | Apps |
| --- | --- | --- | --- |
| Subsurface pictures (`wl_subsurface`) | Partial: Floor/Live surface frames exist with headless lifecycle tests; GPU-root, retained-buffer and composition defects remain (board R01–R12) | Foot, Alacritty and vkcube startup/cleanup probes pass; they do not establish correct browser pixels, video or frame rate | Firefox, video players' hardware paths, GTK 4 graphics offload |
| Popups (`xdg_popup`) | Each is a window of the Floor's own, without a frame ([Popups](#popups-xdg_popup)): configured, given serial- and client-validated grabs, kept on the output as its client's constraint adjustment allows, drawn and hit-tested by Live wherever it is, also past its window's edge (A15); a press belongs to the window under the pointer also while another client's menu holds the grab, so the press that closes that menu can open the next one (N209) | Seat check of A15; menus opened by a key or touch (A98) | GTK/Qt/browser menus, nested menus, grabs, keyboard dismissal and edge constraints. X11 menus use override-redirect overlays |
| Layer-shell (`zwlr_layer_shell_v1`) | Opt-in path: checked output arrangement, exclusive-zone work area, configure/ack/commit mapping, detached Floor/Live ownership, ordered rendering, keyboard focus, layer-parented XDG popups, and pause-aware lease draining; default hosts do not advertise it | Physical VT/session and toolkit acceptance remain open | Panels, wallpapers, docks, notifications and desktop shells |
| Input methods (`zwp_text_input_v3` + `zwp_input_method_v2`) | Opt-in paired bridge behind `ServerOptions::text_input`: Smithay focus/serial state, checked caret placement, detached topmost IME popup content and idempotent teardown; protocol fixtures cover paired focus and pause/resume lifecycle, duplicate-pause isolation, stale-serial discard and IME replacement; default hosts do not advertise either global | Physical/real-IME fixture and toolkit acceptance remain open | GTK, Qt, Firefox |
| Drag and drop between apps | Smithay owns negotiation and transfer; Floor emits client drag icons through a detached, topmost pointer-transparent surface using pointer-plus-`wl_surface.offset` placement; N86–N88 cover drop, source destruction and pause teardown | Dropping files or text from one app on another still needs real toolkit and physical-seat acceptance | All |
| Presentation timing (`wp_presentation`) | Not advertised in either mode; deterministic real Wayland socket acceptance behind `ServerOptions::presentation` covers valid timing/sequence/refresh with Vsync and ZeroCopy flags, exact-generation discard, future-generation plus duplicate/unknown ordering, and missing timing. Production session/nested advertisement remains disabled while physical output/driver and real-client/seat acceptance are open; `commit-timing-v1` remains out of scope | Clients use their own frame timing; session DRM vblank statistics remain available to Livspeil | Video players, games |
| FIFO scheduling (`wp_fifo_v1`) | Served through the managed `wp_fifo_manager_v1`; barriers release after Floor/Live frame consumption, before physical presentation | Clients can order commits without assuming display timing; physical presentation feedback is still separate | Video players, games, GTK/Qt render loops |
| Menus shown by the desktop (`org_kde_kwin_appmenu_manager`, KDE's) | Served: the Floor passes on where a window's menus are, or whose window it is, and never looks there ([desk, section 5b](desk.md#5b-the-menus-of-apps)). It changes nothing by itself: apps give their menus away only when the session bus has a desktop for them | GTK's own way (`gtk_shell1`) is not served: such an app shows its menus itself | Firefox, Qt; Electron without it |
| Idle inhibit (`zwp_idle_inhibit_manager_v1`) | Not advertised | Nothing yet (Live never blanks the screen) | Video players |
| Cursor shapes, apps' own cursors | Not shown (hub: not needed) | Apps cannot change the pointer's shape | All |
| Multi-plane buffers, buffer transforms | Linear non-disjoint NV12 is sampled and converted in Live when advertised; tiled/disjoint/other multi-plane layouts and transforms are not served | Hardware video formats, camera buffers, rotated buffers and physical output acceptance remain open | Video players |
| Which surface has the pointer (`wl_surface.set_input_region`) | Served: the topmost surface of the window that takes the pointer at the place, in the order and at the places the window is drawn with (`server/state/pointer_target.rs`, N258 to N265); who heard a press hears its release; among X11 windows XWayland decides | Where no surface of a window takes it, nobody has it: it does not go to the window behind | Browsers, video players, GTK 4 graphics offload |
| Pointer lock and relative motion | Served; relative motion with every move | Seen: Minecraft's mouse look (through XWayland) failed before 2c4d22a; retest pending | Games |

### Session mode

Session mode removes the outer winit window and drives the display directly.
The platform boundary is Linux rather than a display-server protocol:

- `libseat` acquires the seat through seatd or logind and reports pause and
  resume when the VT changes.
- `udev` identifies the primary GPU.
- DRM/KMS selects the connector and mode, performs atomic modesetting and
  schedules page flips at vblank.
- GBM allocates the scanout buffers.
- DMA-BUF shares those buffers with Live's wgpu/Vulkan renderer.
- `libinput` reads keyboard and pointer devices.
- `xkbcommon` applies `XKB_DEFAULT_*` layouts, modifiers, text generation
  and Ctrl+Alt+F1 through F12 VT detection.

For `--session`, Live publishes its owned activation identity to the user
D-Bus/systemd environment only after the first physical screen has been
accepted: `WAYLAND_DISPLAY`, `DISPLAY` (empty until Livspeil's private
XWayland is ready), `XDG_SESSION_TYPE=wayland`,
`XDG_CURRENT_DESKTOP=Livspeil` and `XDG_SESSION_DESKTOP=livspeil`. The update
is best effort and the owned keys are cleared or restored on session exit;
the implementation deliberately does not claim ownership before DRM/KMS
startup succeeds. Nested mode does not perform this update, so it cannot
overwrite the outer compositor's service environment. This makes
D-Bus-activated applications discover a live physical session; it does not
implement an xdg-desktop-portal backend or screen-sharing protocol.

The Floor and Live do not share DRM objects or UI state directly. They use
the internal `FromSession`/`ToSession` messages:

```text
Floor:  Gpu -> Screen -> Shown/Free, input, pause/resume
Live:   Targets -> Present(damage) -> Shutdown
```

`Targets` tells the Floor which render-target layouts Live can import and the
maximum dimensions reported for each format/modifier pair. The Floor does not
choose a scanout mode whose dimensions exceed that capability.
`Screen` lends GBM/DMA-BUF buffers. Live renders into one held buffer and
sends `Present` only after its GPU work completes, including conservative
physical-pixel damage when only part of the desktop changed. The Floor turns
that damage into DRM `FB_DAMAGE_CLIPS` for normal Live flips; full damage is
used for first frames, scale changes and other invalidated targets. Direct
scanout and modeset commits remain full-frame. DRM reports the vblank as
`Shown`, and the replaced buffer returns as `Free`. While the seat is paused,
all buffers return to Live and no modeset or flip is attempted.

Every frame carries the seat's epoch (`session/seat_epoch.rs`), which grows at
each real pause and activation. The Floor says it in `Screen` and `Resumed`;
Live puts it in `Present` and `Scanout` as the frame is submitted, not when
its GPU work ends. A frame of an older epoch is dropped without an answer: the
pause gave its buffer back already, Live may be drawing into it again, and an
answer would be taken for the newer frame's. A frame of an epoch that never
was goes back and is logged. Every other present is answered: a buffer the
Floor still has is answered when its turn comes, one on the screen at once.

Apps on the seat go through the same Floor Wayland server as nested Live
(`nested::serve`): their buffers are imported on the screen's GPU and drawn
into each frame Live presents. Session mode tracks DRM `Shown` events and
vblank statistics, but does not expose presentation feedback to clients yet.
The Floor-to-Live consumption barrier used by FIFO is earlier than physical
display and cannot substitute for exact presentation attribution.

### Protocol boundaries

The architectural rule is:

```text
external client protocol -> Floor -> internal message boundary -> Live
platform display/seat     -> Floor -> internal message boundary -> Live
```

Live owns the desktop model, window policy, Shell, focus and rendering in
all modes. The Floor owns untrusted client input, Linux seat/display access
and protocol lifecycle. The only `unsafe` code is isolated in the GPU
interop crate for DMA-BUF import and DRM presentation.

### File descriptors (A75)

Every client costs the session's process descriptors: its connection,
and the files it hands over. Running out of them must cost one app, never
the session.

- **Accepting never ends the loop.** Apps connect through one source,
  `livspeil_floor::listener::Listener`, used by the server and by the
  spike backends (`common.rs`). Smithay's `ListeningSocketSource`
  returned `accept`'s error from `process_events`, and calloop's `run`
  ended with it, so with every descriptor in use the next app ended the
  session (`SessionEnd::Floor`). Now an error that is not one
  connection's own (`EMFILE`, `ENFILE`, `ENOBUFS`, `ENOMEM`) disables the
  source, and a one-shot timer enables it again after 50 ms, doubling to
  1 s while the error lasts; should the loop fail to take the socket
  back (`epoll` out of memory too), the timer tries again every second.
  The first failure is logged, then one line every 10 s, and one line
  once accepts have worked for 10 s: accepts that flap at the limit keep
  the long wait and the sampled log. The app waits in
  the socket's backlog meanwhile and gets in once descriptors are free.
  A timer rather than the reserve-descriptor trick: the process has
  several threads, so the freed slot can be taken before `accept` gets
  it, the trick does nothing for `ENFILE` or memory, and it turns away an
  app that a moment later could have come in. calloop's timers need no
  descriptor, so one can be armed when none are left.
- **The limit is raised; the programs started get the old one.** Live
  and the spike binaries raise the soft `RLIMIT_NOFILE` to the hard one
  when they start (`open_files::raise_limit`; usually 1024 to 524288).
  Every program the session starts gets the soft limit the session was
  given, because some break with a large one (`select` stops at 1023,
  some close every descriptor up to the limit). Setting it between `fork`
  and `exec` needs `pre_exec`, which is `unsafe`, so the one way to build
  a child's command (`open_files::program_command`, `shell_command`) runs
  `sh -c 'ulimit -S -n N; exec -- "$0" "$@"'` with the program as `$0`: one
  process, so stopping the child stops the program, and the arguments are
  never read as script. A program that is not found or not executable is
  an error before it starts, as with `Command::spawn`. It costs one `exec`
  of `sh` per launch, and nothing when the limit was not raised. Users:
  Live's `Children` (the launcher's programs), the spike's `Children`,
  and Live's restart into a new release (which raises again from the old
  limit). Xwayland keeps the raised limit: Smithay starts it with no hook,
  and an X server, built on `epoll`, takes it without harm; X11 apps are
  started by Live with the old one. Short helpers that start nothing
  (`systemctl`, `dbus-update-activation-environment`) are not wrapped.
- **The files a client makes the Floor hold are bounded (A94).** One ledger
  counts them all, `server/state/client_files.rs`, apart from the byte
  budgets. A place in it is a value (`HeldFile`), owned with whatever keeps
  the file open and given back when that is dropped, so nothing counts who
  still holds what:
  - a `wl_shm` pool, while the pool or one of its buffers lives;
  - each plane of a DMA-BUF (`dmabuf_planes.rs`), from the request that
    hands it over, before any buffer is made of it, until nothing has the
    buffer: a commit may keep it after the client destroyed it;
  - a timeline of explicit sync, until the client destroyed it and no point of
    it is set, waited on or still to be signalled; and each wait for an
    acquire point (an eventfd).

  A client (all connections of a process together) holds at most 2048,
  Xwayland 8192 (it is one client for every
  X11 app, and without glamor it makes one pool per pixmap), and neither
  more than a quarter of the process's soft limit when the server started
  (256 under an unraised 1024). Toolkits keep one pool for all their buffers
  (SCTK, Qt) or one per buffer (GTK 4, Firefox and Chromium without GPU),
  about three per window, menu and cursor; on the GPU a window has up to
  four buffers of one or two planes and a timeline. So a client with 50
  windows holds some 400. A client past its cap is disconnected, with a
  protocol error where one fits; its files go back with its objects. When
  Xwayland reaches its cap every X11 app closes at once. When the limit
  leaves Xwayland less than 8192 (a hard limit under 32768 that could not be
  raised further), the server says so once at start, at `error`, with the
  caps it gives.
- **Not bounded:** the number of clients (each costs its connection; the
  raised limit and the waiting listener cover it) and descriptors waiting in
  a connection's buffer before their request is read (`wayland-backend`'s,
  not counted here).

## Part 2: Surface trees

Implementation status (December 6): this is a design contract, not an
acceptance report. The [board](../docs/board.md) records
where the implementation diverges, particularly retained DMA-BUF lifetime,
unconsumed snapshot replacement, GPU-root trees and scanout eligibility.
Stacking order for subsurfaces placed below their parent is now preserved
through the ordered Smithay traversal (R08), and protocol tests cover both
sibling placement directions; focused visual acceptance still remains. A
state-only geometry, viewport or buffer-scale commit now refreshes normalized
part origins and explicit source/destination layout metadata without changing
content ownership (R12). Retained DMA-BUF snapshots keep the full imported
source so a later crop-only `Keep` frame does not re-import or release the
client buffer. Popups are not part
of this tree: each is a window of its own ([Popups](#popups-xdg_popup)).

This is the design for rendering a mapped Wayland toplevel and its
`wl_subsurface` tree in Live. It covers the boundary between the Floor's
protocol thread and Live's UI thread. Popups are a separate problem: they
have their own placement, grab and dismissal rules and are not part of this
tree.

### The invariant

The Floor owns Wayland objects, commit ordering, client buffers and release
notifications. Live owns only immutable frame snapshots and the textures or
DMA-BUF imports made from them. No `WlSurface`, `WlBuffer` or Smithay state
crosses the message boundary.

One `WindowId` identifies the xdg toplevel. A frame for that window contains
an ordered list of surface parts:

```text
WindowFrame {
    window,
    generation,
    parts: [
        SurfacePart { surface, offset, layout, content, lifetime },
        ...
    ]
}
```

The list is in painter order required by the Wayland surface tree; the root
may appear between subsurfaces when a child is placed below it. `offset` is the part's
top-left relative to the visible root geometry, in logical pixels. The root
part has offset `(0, 0)`; Floor folds each part's own geometry origin into
this normalized coordinate. A part may contain either a shared-memory picture or a DMA-BUF
commit; the frame must not assume that all parts use the same buffer path.
`layout` is the current source crop, logical destination size and opacity. It
is present even for `Keep`: Wayland allows viewport and scale state to change
without attaching a new buffer, and Live must update retained composition
metadata without taking a second ownership lease.

The existing single-picture message is the compatibility form of a frame
with one root part. It remains valid for clients that do not use
subsurfaces.

### Popups (`xdg_popup`)

A menu, tooltip or dropdown is a window of the Floor's (`Shell::Popup`,
`server/state/popups.rs`), shown without a frame, as X11 menus, input-method
popups and drag icons are: its frames, callbacks, buffers, budget and
releases are a window's, and nothing of it is in its window's frames.

- It names its parent (a window, a layer surface or a popup) once, when it is
  made. The parent exists by then, so a parent always comes before its popups
  in the list: no chain is cyclic or missing a link.
- It is told to Live by `FromFloor::Popup`: the window it belongs to, however
  many menus lead to it, and its place there, which is told again only when it
  changes. Live draws it where it draws that window, in its workspace's stack
  and above every window of it, whole; the pointer over it is the popup's own
  (`ToFloor::PointerMotion` names the popup).
- Its place is kept on the output, not in its window, as its client's
  constraint adjustment allows; it is placed again when its window or the
  output moves.
- It closes, or shows nothing, with its parent, the deepest first, and its
  client is told (`popup_done`).
- While a menu has the grab, a place Live says in its window or a menu of it is
  the topmost of them there (`place_in_menus`): Live names what was pressed
  until the button is let go, and a menu opened by that press is to hear the
  drag into it and the release.
- A client has at most 256 popups, 32 deep: past that a new one is dismissed.
- One that has no buffer yet may wait for a frame callback to draw (Firefox):
  the next refresh of its window answers it.
- Its picture is its window geometry, as a window's: a shadow the client draws
  outside that is not shown.
- Something drawn above a fullscreen app ends its direct scanout until it is
  gone; a menu is no exception.

### Commit and synchronization rules

- A synchronized subsurface commit is cached by Smithay and becomes visible
  only when the relevant ancestor commits.
- A desynchronized subsurface can publish its own new content immediately,
  but the Floor still emits a complete immutable frame snapshot to Live.
- A null buffer unmaps that part. Its children remain in the tree and are
  still considered when the next snapshot is built, subject to their own
  mapping state.
- `set_position`, sibling reordering and mapping changes belong to the
  snapshot generation that makes them visible. Live never reconstructs tree
  state from a stream of partial mutations.
- A child commit must not cause an unrelated root commit to be sent twice.
  The Floor coalesces dirty parts until it can produce the next frame.
- A mapped root may commit only a `wl_surface.frame` request and no buffer.
  The Floor emits a root-only `Keep` control frame for that callback rather
  than relending unchanged pixels. Live returns the control frame through the
  same generation ledger, so callback completion remains tied to a render
  turn without changing content ownership.

The Floor uses Smithay's current surface-tree state only after Smithay has
applied the commit. It reads each part's current buffer assignment,
viewport, scale, geometry and `SubsurfaceCachedState::location` into the
snapshot. Pending state and protocol objects never leave the Floor.
For a state-only commit, Floor recomputes the view from the last attached
buffer dimensions and emits a complete snapshot whose parts remain `Keep`.

### Buffer lifetime

Every content item in a frame carries the commit identity needed to release
it. Live returns the complete frame snapshot after the frame that consumed
it has been submitted to the GPU. The Floor may then:

1. release the shared-memory lending and answer frame callbacks;
2. signal a DMA-BUF release point and release the client buffer when no
   earlier commit still holds it; or
3. keep a newer commit pending if the client committed while Live held the
   previous snapshot.

Live may replace an unrendered snapshot with a newer one, but it must return
every content item belonging only to the discarded snapshot. A buffer is
never released merely because its surface disappeared from a later snapshot:
the old snapshot may still be in a submitted GPU frame.

The Floor treats the returned part ids and frame shape as untrusted. It
validates them for diagnostics, but reclaims SHM ownership by the server-issued
picture lending number and DMA-BUF ownership by the window-scoped commit
number. A malformed return therefore cannot strand a buffer or release a
different window's buffer.

For direct scanout, a window is eligible only when its complete visible
surface tree is exactly one opaque root part covering the output. Any child,
alpha, transform, crop or rounded clip forces normal composition. It is
then shown as it is only where the seat allows (D105, `seat.toml`'s
`scanout`): by default for a window whose content type is game or video,
as Hyprland's `auto`; any other is composed.

The Floor currently accepts only the normal `wl_surface` buffer transform.
Clients that commit a rotated or flipped buffer receive the standard
`wl_surface.invalid_transform` protocol error; the buffer is never published
to Live. This fail-closed boundary remains until transform-aware crop,
geometry, input and GPU composition support is implemented together.

### Rendering contract

Live creates one texture/import per active surface part, keyed by the stable
server-assigned surface identity and buffer identity. It composes parts in
the order supplied by the Floor, applying each normalized logical offset before the
window's existing frame transform. Damage is the union of changed content
and the old and new bounds of parts whose offset, size, opacity or mapping
changed.
For a retained part, `layout` updates the cached logical size and crop. A
DMA-BUF that has already crossed the boundary is represented by compositor-owned
full-source snapshot storage before the client's release is acknowledged, so
crop changes remain safe after the client reuses its buffer.

The renderer remains unaware of Wayland synchronization. It receives normal
surface records and a frame lifetime token; the `Pictures` source owns the
token and sends the acknowledgement only from the existing GPU-completion
path.

### Adversarial cases required before enabling the feature

- parent and child commit in either order;
- several synchronized children followed by one parent commit;
- a desynchronized child committing repeatedly while the parent is idle;
- child movement and sibling reordering without a new buffer;
- null-buffer unmapping and remapping;
- a child destroyed while its previous buffer is still shown;
- a client disconnect with held SHM and DMA-BUF parts;
- mixed SHM and DMA-BUF parts in one tree;
- a buffer committed again before the previous frame is returned;
- a child larger than the root, negative positions and deeply nested trees;
- direct-scanout refusal whenever the tree is not exactly one opaque root;
- GPU device recreation while a multi-part frame is in flight.

Firefox and a GTK application are acceptance clients, but the pure state
tests must establish the lifetime and ordering rules before real-client tests
are used as evidence.

## Part 3: App pictures

How a Wayland app's picture gets from its memory to Live's screen
(`livspeil try [APP...]`), what Hyprland does for the same, what we took
from it, and what comes next. Decisions D90 to D92; spec slices N1b, N2
and N2b.

This page describes the original single-surface path and its design history.
The [board](../docs/board.md) records defects
in the newer multi-part path, including stale layout sizes, GPU root/child
composition, retained buffer ownership and frame timing. The comparisons
below do not establish correct rendering or performance for arbitrary apps.

`Store::counts()` exposes composition totals and saturating CPU-side elapsed
nanoseconds for SHM composition and GPU composition submission. These counters
are diagnostics, not GPU execution timings; the board tracks the remaining
resident-storage and end-to-end frame-timing measurements.

### The path

1. The app draws into shared memory (`wl_shm`) and commits, saying which
   part changed (damage).
2. The Floor (its own thread) reads only the damaged rows with `pread`, in
   one read when they lie together, straight into the window's picture: one
   picture per surface, the app's whole buffer, B, G, R, A as the app wrote
   it. Nothing is converted, and nothing is cut off.
3. The picture is lent to Live (in a root-only `FromFloor::Frame`, with the `changed`
   area). Live uploads only `changed` into the surface's `Bgra8Unorm`
   texture and gives the frame back, picture included, with
   `ToFloor::SurfaceFrameDone` when a frame showed the window. The return
   answers nothing: the frame callbacks are answered by the refresh that
   shows the window (part 6, invariant 1), so the app may draw again.
   The client is charged for the picture (at most 512 MiB a client, 1 GiB
   in all) from its allocation until it is dropped, whoever has it: if what
   it showed is gone when it comes back (a closed menu, an unmapped window,
   a client that left), it is dropped then (A69).
4. While Live has the picture, the newest buffer waits unread (older ones
   are released) and the damage adds up. A window on a hidden workspace is
   never drawn; its callbacks are answered once a second, so its app
   draws slowly instead of stopping.

**One crop rule** (A02): content of either kind, a picture or a GPU buffer,
is the client's whole buffer, and `SurfacePart::layout` is the one place that
says which part of it is shown (window geometry, viewport), how large, and
whether it is opaque. The Floor makes it with one function (`view_of`) and Live
applies it in one (`Pictures::take_part`). So a commit that changes only the
layout is a `Keep` with a new one, and shows any part of what Live has without
a new buffer or upload; one that would show nothing of the buffer leaves what is
shown, and so does a commit that cannot be sent (`PartState::sent_view`). Live
keeps every part as one record (`KeptPart`): a texture of the part's own with
its whole content (a GPU buffer's is a copy), and how it is shown. Every part of
a frame is taken even if another fails, as the Floor does not send again what
it has back. A window that is
one surface is drawn from its texture; any other is composed from its parts into
the window's own texture. A window that is one GPU buffer is drawn from that
buffer, held from its client while it shows, cut or not (video in NV12 is
converted first, whole). What a window is drawn from is one record (`Drawn`,
`pictures/drawn.rs`): the source, the part of it that is the window's and the
layout it answers. The UI renderer draws that part (`SurfaceTexture::part`) and
samples nothing beside it, so a shadow outside the geometry costs no copy, no
second texture and no pass, and another crop is a change of the record (A97). An app that commits one buffer again
and again has each earlier commit given back as the next one shows, for the Floor
lets Live hold 16 of a buffer (N236).
Only a buffer shown whole can go to the screen as it is. The app pays for its whole
buffer, however little of it shows, on each surface that shows it.

**Who has a part's picture** (A123): the Floor's record is the only one. Once
Live copied a part's GPU buffer the client has the buffer back, so Live's
texture is the only picture there is, and an app need not draw a surface again
to show it again: Chromium takes a page's subsurface off its window when another
tab is shown and puts the same surface back. So a frame names every part whose
picture the Floor counts on: those shown (`SurfaceFrame::parts`) and those taken
off the window (`SurfaceFrame::aside`, the 16 that were on it last, as each is a
texture that no budget counts). Live keeps exactly these,
also when the window is drawn, or put on the screen, from its root's buffer
alone. A picture is gone once its surface shows nothing or is destroyed. If Live
does lose one (another GPU device, no memory), it says which parts it `has`
(`ToFloor::Resend`): the Floor lends the others again if it can, and forgets the
rest, so the window goes on without such a part until its app draws it. Only the
window's own surface cannot be left out: if that one is lost and cannot be lent
again, the window keeps its last picture until the app draws it. Left out: a
surface put on another window is seen there once it is drawn.

XRGB pictures are drawn by an opaque surface pipeline (their fourth byte
means nothing). A picture is shown at its own size from the top left and is
never scaled, also while its window changes size, by hand or by the desktop
(D119).

Sizes: Live sends a configure for every size the pointer gives while a
window is resized by hand, and one size for a change the desktop makes
(D119); the Floor sends the newest only once the app answered the last
one (acked it and committed), or after 100 ms. Focus and state changes go
at once and are not to be answered: many apps draw nothing for them, and a
size that follows (a window that gets the keyboard and more room at once)
does not wait for that (N251).

Scale: Live sends its scale with the output. Apps are told it as
`wp_fractional_scale_v1`, with `wp_viewporter` served, and rounded up as
their output's scale. `wl_surface.preferred_buffer_scale` is not sent: it
needs `wl_compositor` version 6 and the Floor offers 5 (A67). A picture's
logical size comes from its buffer scale and viewport, so an app drawing at
Live's scale is shown one pixel for one.

A surface is told it is on the output (`wl_surface.enter`) with its first
content and told it left (`leave`) when it has none or its role is
destroyed: it is on no output until there is something to show there (A44).
An app with `wp_fractional_scale_v1` has its scale before it draws; one that
takes its scale from the output it entered learns it with its first picture
(A67).

### Measured before this

A 2560 by 1440 picture cost the Floor about 8 ms per frame (release build):
2.5 ms to read and 5.6 ms to turn B, G, R, A into R, G, B, A, plus a fresh
allocation. Then Live uploaded all of it again. At 144 Hz a frame is 6.9 ms.
Now a terminal that changes a few rows reads and uploads those rows only.
A whole-window change costs the read (about 2.5 ms on the Floor's thread)
and the upload, with no conversion.

Also found: Smithay adds every commit's damage to a list that the Floor
never emptied, so it grew for as long as a window lived. It is emptied
on every commit now.

### Hyprland 0.57.2, compared

Source read at tag `v0.57.2` (the version installed here).

| What | Hyprland | Live now |
|---|---|---|
| Resize updates | Throttled to the fastest monitor's refresh (`layout/supplementary/DragController.cpp`, around line 362) | Paced by the app's own answers, 100 ms at most: a slow app is never sent sizes faster than it draws, a fast one gets every frame, and the last size always goes |
| Same size twice | Not sent again (`desktop/view/window/WaylandBackend.cpp:311`); acked sizes tracked per serial | Not sent again (Smithay's pending state); acks tracked per window |
| A smaller picture during a resize | Drawn at its own size from the top left (`render/pass/SurfacePassElement.cpp`, around line 37); a window whose size is animated is told the last size once, and its picture is cut off or its edge repeated (`ElementRenderer.cpp`, `calculateUVForSurface`) | At its own size, never scaled; for a change the desktop makes the app draws once, for a size that covers the window all the way: at once where it grows, at the end where it shrinks, so that nothing is bare (D119) |
| Shared memory | Mapped (`protocols/core/Shm.cpp`), no `SIGBUS` guard: an app that shrinks its file can crash it | Never mapped: `pread` of the damaged rows; a bad file disconnects the app |
| Upload | Texture kept while the size stays, only damaged rectangles uploaded (`protocols/types/SurfaceState.cpp:59`, `render/gl/GLTexture.cpp:144`) | The same, with one bounding rectangle per frame |
| Byte order | GL formats take B, G, R, A as it is; XRGB marked opaque | `Bgra8Unorm`; XRGB through an opaque pipeline |
| Frame callbacks | Sent after a monitor's frame, to visible windows (`render/Renderer.cpp:2799`) | Sent when a frame showed the window; hidden windows get none |
| GPU apps | DMA-BUF imported with no copy (`protocols/LinuxDMABUF.cpp`), explicit sync (`protocols/DRMSyncobj.cpp`) | DMA-BUF imported with no copy into the UI's Vulkan device (D91), a cut window too (A97); session scanout targets and sampled client buffers use explicit foreign-family acquire/release barriers, with transfer and fragment-read paths kept at a stable shader-read layout between frames |
| Scale | `wp_fractional_scale_v1` (`protocols/FractionalScale.cpp:80`), `preferred_buffer_scale` rounded up (`desktop/view/WLSurface.cpp:218`), viewporter | The same, without `preferred_buffer_scale` (A67) |
| Closing windows | Animated from a snapshot of the last frame | Wayland windows animate out empty |
| Screen | Output damage tracking, direct scanout, VRR, tearing control | Not relevant nested; they belong to `--session` |

### Next, in order

1. **A snapshot of a window's picture**, Live's own (A103): for its close
   animation, and to fade from the old picture to the new one when a window's
   size changes, so that its text does not change size in one step.
2. **`wp_presentation` and `commit-timing-v1`**, for physical presentation
   timestamps and deadline scheduling. Managed **`fifo-v1`** is now served for
   client commit ordering; it releases barriers after Floor/Live consumes the
   frame, before the physical output boundary.
3. **Live's GPU fence in the release point**: export the fence of the GPU
   work that read a buffer into its release point, instead of signalling
   it from the CPU once that work is done (D92).
4. In `--session`: tearing control and further output features. Output
   damage, direct scanout of a full-screen window and VRR are implemented;
   real-seat acceptance remains owner validation.

Done: **explicit sync (N2b, D92)**, `linux-drm-syncobj-v1` in the Floor
(Smithay's `drm_syncobj`): a commit waits on its acquire point, and its
release point is signalled when Live gives the buffer back.

Also to decide: a memory budget for pictures (one whole picture per
window is kept, at most 8192 by 8192 pixels, 256 MB).

### GPU buffers (N2)

GPU apps (alacritty, browsers, GTK 4, Vulkan apps) used to fall back to
drawing on the CPU (Mesa's llvmpipe), because no `linux-dmabuf-v1` was
offered. Now the Floor offers it with the layouts Live's Vulkan device
imports (28 recorded RGB layouts on the RTX 5070 Ti here: ARGB, XRGB, ABGR,
XBGR 8888 in NVIDIA's single-plane modifiers and linear; linear NV12 is an
additional feature-gated two-plane path when the adapter and producer expose
it), and its render node
(226:128). A buffer is imported once (`livspeil-gpu-interop`, D88) and
drawn as it is; when the window geometry cuts it (an app drawing its own
shadows), the window's part is copied on the GPU. It goes back to its
app once nothing shows it and the GPU work that read it is done.

Explicit sync (N2b, D92): when the render node's kernel can wait on a
syncobj point with an eventfd, the Floor offers `linux-drm-syncobj-v1`,
which NVIDIA's EGL libraries use when offered. A commit then waits on its
acquire point instead of the buffer's implicit fence, and its release
point is signalled by the Floor (from the CPU) when Live gives that
commit back. Live gives back each commit it is done with by number
(`ToFloor::Release { id, upto }`), so a buffer committed again, or shown
in two windows, is not let go early; `wl_buffer.release` follows once no
commit holds the buffer: none Live has, and none the Floor has still to
send or keeps waiting for room.

A release point is one value (`Release`, `server/state/explicit_sync.rs`)
from its commit until it is dropped, which signals it. It is kept with its
surface under the number of its commit, and that number is part of the
surface's double-buffered state. So it goes with its commit through every
wait (its acquire point, its parent's commit, a FIFO barrier), and is
signalled when a later commit with a buffer is applied, or the surface is
destroyed, whatever still has a handle of the surface (Smithay keeps
activation tokens, which name one). Smithay signals only the pending and the
applied one of a destroyed surface.

Smithay 0.7 never frees the handle of a timeline it imported, so the render
node is opened again when a client that imported one leaves or after 32
imports, at most once a second, and Smithay moves the timelines whose objects
are alive to the new opening. Each point, set, waited on or to be signalled,
owns its `Timeline`: the timeline's file, and the opening it is on now. An
opening so closes with the last timeline on it; nothing counts who still
needs one. At most 32 are open at once: past that the next waits until one
closes.

Smithay notes only the first explicit sync object of a surface, so the Floor
notes a later one itself, with its first point; its checks and Smithay's then
hold for it too.

### The memory budgets (A77, A93, D114)

What clients make the Floor and Live hold is bounded twice, by the same
rules: GPU buffers, in graphics memory, and the pictures the Floor reads
from shared-memory buffers, in system memory (1 GiB in all, 512 MiB an app:
`MAX_SHM_BYTES`, `MAX_SHM_BYTES_PER_APP`; a picture is charged from its
allocation until it is dropped, Live's turn with it included).

Each GPU buffer a client commits is charged to its app, by a
conservative estimate of its size (every plane's stride times the
buffer's height), from its first commit until the client destroys it or
leaves. The budget bounds what clients make Live hold and shares it
fairly; keeping the GPU from running out is D109's, per window.

**Limits** (`DmabufLimits::for_memory`, `server/dmabuf_limits.rs`): half of
the memory clients' buffers live in, for all of them, and a quarter of
that for one app, so no fewer than four apps at their limit fill it. On a
GPU under 4 GiB that quarter would be less than the 512 MiB an app always
had, so an app gets 512 MiB there too, but never more than half of the
total: `max(total / 4, min(512 MiB, total / 2))`, which is 256 MiB of 512
on a 1 GiB GPU, 512 MiB of 1 GiB on 2, and 2 GiB of 8 on 16. The rest
is Live's own textures (its copies of clients' buffers among them),
what apps allocate and never show, and the rest of the system. Live reads
the memory from its Vulkan device (`livspeil_gpu_interop::graphics_memory`)
and gives it with `ToFloor::Dmabuf`: a discrete GPU's largest
device-local heap (its video memory; NVIDIA has no sysfs file for it, and
Vulkan says it for every vendor), an integrated GPU's largest heap of any
kind (the system memory it shares; its device-local heap is a small
carve-out). When Live cannot say, 2 GiB is assumed
(`ASSUMED_GRAPHICS_MEMORY`), which keeps the limits of before. The
RTX 5070 Ti here says 16303 MiB: about 8 GiB for all apps and 2 GiB for
one, some 48 full-screen windows of an app at 2560x1440 with three
buffers each. Limits that change (Live's device made again) apply from
then on: what is charged stays, and an app over a lower limit is refused
until it is under it.

**Who pays** (`ServerState::payer`, D115): the process an app's connections
come from. However many it opens, Wayland or X11 (Wine opens an X11
connection for each thread), it is one payer. The kernel names the process,
not the app: for a Wayland client from its socket, as it connects; for an
X11 window from the X server, which has it of its own socket (the X-Resource
extension's `LocalClientPID`), asked once, when the window first has a
surface. An app sets `_NET_WM_PID` and `WM_CLASS` itself, so either would let
it charge another app or a new name per window.

An app that starts more processes still gets more shares; the total bounds
them. A systemd scope or cgroup was considered instead and is not used:
everything started from one terminal would share a budget, and a process can
ask systemd for a scope of its own.

When the process is not known (it is in another PID namespace) or is the
Floor's own (which made the socket), a Wayland client pays by its
connection, and an X11 app by its: the resource base of its window ids,
which the X server gives each connection. Until the Floor's own X11
connection is there, XWayland pays for every X11 window.

The files of a client (above, "File descriptors") are counted for the same
payer, but Xwayland's for Xwayland: they come over its one connection.

**No room** (`server/state/room.rs`): the window keeps the picture it had,
or is not open yet if it had none. The newest refused buffer of each
surface, a root's or a child's, waits with that surface's content; it is
charged to nobody and Live does not know it. It goes back to its client
(buffer and release point) when the surface commits another buffer or is
unmapped, and is forgotten when the client destroys it, so a client cannot
make the Floor keep memory it gave up. A shared-memory buffer waits the same
way, unread, and is read whole once its picture fits; the picture the
surface had counts as room for its next one, and goes only when that one is
made. After a refusal the next picture is read whole, as its damage is not to
the one kept. A client may destroy such a buffer once it is committed, so it waits on
(its pool's file is counted among the client's). Before A93 a picture there
was no room for was a protocol error, which on XWayland's connection ended
every X11 app. An open window's app is still told when to draw, with a frame
that keeps what Live shows: its next buffer may be one that fits. When room comes free (a buffer
destroyed, a picture dropped, a client gone, new limits), the server's turn ends by showing
what waits and fits: the oldest window first, its root before its
children, one that does not fit passed over. What was committed in that
same turn was charged before, so a new buffer takes freed room ahead of
one that waits, and small buffers ahead of a large one: nothing keeps room
for a buffer that waits, as that would stop apps that fit, and the person
is told what to close. A buffer waiting on two surfaces goes back once
neither wants it. The window then shows without
another commit. Waiting for the client's next commit was not enough: an
app that drew once sends none, and one refused before its window opened
waits for a frame callback that only an open window gets. Live's own
retry (`ToFloor::Resend`, D109) does not fit either: it asks for content
the Floor has taken, for a window Live knows. A turn costs one flag when
nothing came free.

**Telling the person:** the Floor sends `FromFloor::NoRoom` with the first
refusal of an episode, and says so once in the log. An episode is of one
limit of one memory: an app's share, or the total, which is one for every app. It goes
on while buffers are refused at that limit or one waits for it, and ends 10
seconds after the last of either, so it is told once whatever an app
commits. Two messages are at least 10 seconds apart, whoever is refused
(`BETWEEN_MESSAGES`): each connection is an app of its own, so a client
that connects, is refused and leaves in a loop would be told each time.

A window that cannot open for want of room is told even so, once each time
it closes: the total can stay full for hours while one app waits, and a
refusal can come too soon after another app's message. The refresh tick
(`ServerOptions::unrefreshed_answer`, a second) tells the one that has
waited longest without being told, once 10 seconds have passed since the
last message (`tell_of_closed_windows`). An open window shows its last
picture and is not told this way. A refusal not told when it comes is in
the log at `debug`.

An app whose number (its process's, or its X11 connection's) is that of one
that left less than 10 seconds ago inherits its episode, and is not told. A
window of it that cannot open is told all the same.

Live shows one notice, "Not enough graphics memory" or, for shared memory,
"Not enough memory", with the app's name
(its title, else its id: one line of at most 40 characters, without
bidirectional controls and zero-width characters) and what helps: closing
one of the app's own windows when its share is full, any window when the
total is. A second app refused while the first's notice shows replaces it,
so apps cannot stack notices.

### Video memory (D109, A76)

Every texture and upload for a window's content goes through one path,
`Pictures::client_gpu` (`pictures/memory.rs`): the window's own
texture, a surface part's texture and uploads, a GPU
buffer's snapshot, its conversion (video), and its import with its
views. The path runs the work inside wgpu error scopes (out of memory,
validation, internal), so the GPU's refusal becomes a typed `Refused`
instead of reaching wgpu's default handler, which panics on the UI thread.
A validation or internal error that a client's odd buffer causes is caught
the same way and touches only that window (F7.1). The driver refusing a
GPU buffer's import (`vkAllocateMemory`, `ImportError::Driver`) counts as
a refusal too. A scope is a push and a pop on that thread, paid only when
a client's content is made or uploaded, never per frame.

What survives on wgpu 30 (`wgpu-core` 30.0.2): out of memory for a
texture's own allocation (`device/resource.rs:1671`,
`handle_hal_error_with_nonfatal_oom`). Out of memory for an upload's
staging buffer (`resource.rs:1274` and `:1276`, from `device/queue.rs:998`
and `:1013`), a texture view (`device/resource.rs:2124`) or a render
target's clear views (`:1710`) goes through `handle_hal_error`, which loses
the device (`:701` to `:707`): the device-lost callback ends the session
cleanly with its reason (D107), and no scope can keep the window. Board
row A82 is the work to remove that gap.

When the GPU refuses, the window keeps what it had. A new texture enters
Live's books only once it has been drawn into, so a refusal on the way
leaves the window's texture as it was. A refused surface part (its texture
or an upload into it) drops what Live had of that part and of no other, so no
part is ever drawn from an older texture than the Floor gave, and the window
shows its last picture until that part comes again, whole, or is left out as it
cannot (A123). One that is off the window holds up nothing. A refused GPU buffer
goes back to its client and the window keeps the buffer it showed; none if
it had none yet. Nothing is latched: while one of a window's pictures was
refused, Live asks the Floor for its content again (`ToFloor::Resend`)
after 0.1, 0.2, 0.4 ... seconds, then every 2 seconds, until the window
shows its content. The ask is the pictures' upkeep
(`SurfaceSource::maintain`), not a frame of the window: the session host
wakes for it (`Pictures::next_retry`) when nothing else draws, and it is
asked whether or not a frame of the window waits, so a window that never
draws again, and one whose root commits every frame, show once memory is
free. The Floor does not send again a GPU buffer Live gave back and sends
a buffer's planes with its first commit only, so Live keeps the planes of
a refused buffer and it shows with its client's next commit of it. A window whose size changed while its new texture is refused shows
the placeholder, as during any resize, never its old picture stretched.
The log says why once when a window's episode begins and once when it
ends, for the first four episodes of a window and then every power of two;
import refusals are sampled the same way per window. `Counts::memory_refusals`
counts every refusal. The other windows and the session go on. A window's
frame is composed of at most 4096 layers (the Floor's bound on a surface
tree), so the layer parameters a client can make Live allocate stay below
1 MiB.

Live's own frame is not on this path: a frame of ours that the GPU fails
to draw ends the session (`GpuFailure::Frame`), as a lost device does
(`GpuFailure::Lost`, from the device-lost callback) (D107). Probes give
the fault where the GPU refuses (`MemoryFault`: a window, from and until;
`Pictures::fail_memory`, or `Output::Headless`'s `memory`): the window's
work is replaced by a texture over the device's limits inside the same
scopes, a validation error that loses nothing, taken for no memory (N170
to N174, T95, T96). Not covered: an uncaptured error from Live's own work,
which still panics. How much clients' GPU buffers may take is the budget's
(above).

### Not verified

The owner has run the basic session on the RTX 5070 Ti / DP-1, but reports
undersized browser content, low frame rate and missing video. These remain
open acceptance failures. The automated tests drive real Wayland clients
over socket pairs (plan, section N), and the opaque pipeline was checked on
a headless GPU. Scales other than 1 have not been validated on a real
monitor. The GPU path was checked headless on the RTX 5070 Ti: a
linear DMA-BUF imported reads back its pixels, a tiled one imports, and
GBM buffers go from a client through the Floor into Live's picture
source and back (N36). Explicit sync was checked with timelines made
on the render node by the tests (N55 to N59), not with a real driver's.
Real-client probes cover startup, commits and cleanup for Foot, Alacritty,
Alacritty through XWayland, vkcube through native Wayland and XWayland, and
native Firefox on the NVIDIA test device; Firefox uses a deterministic local
animated page rather than `about:blank`, so the browser path produces real
page-content updates without network access. Native probes can
explicitly disable the private XWayland capability so their teardown does
not share an unrelated X11 server lifetime; production startup keeps the
capability enabled. The dedicated Firefox XWayland probe opens and renders
through the X11 path; its Wayland wire log has no surface commits because it
is not a Wayland client, while Alacritty through the same path also passes.
At revision `99b4883`, the isolated native probe reached 188 host frames
(179 GPU compositions) and the XWayland probe reached 192 direct GPU-buffer
frames on the RTX 5070 Ti, with no protocol errors or import refusals.
The current Firefox fractional-scale probe at `0350184` configured output
scale 1.50, bound `wp_fractional_scale_manager_v1`, asserted the expected
1132×744 logical picture, and reached 184 host frames (170 GPU compositions)
with physical DMA-BUFs at least 1698×1116. This validates the compositor's
logical geometry/scale path, not visual acceptance on the owner's physical
monitor.
The current managed FIFO global is also visible to SDL 3.4.20 at runtime: a
small native Wayland OpenGL probe selects the Wayland backend and creates its
GL context. A bounded replay of the recorded Fabric/LWJGL/Minecraft client
now selects native Wayland, initializes NVIDIA OpenGL, creates its window and
reaches a rendered world. The owner's older log predates that protocol
support. A forced X11 replay is a separate client-stack issue: Minecraft's
bundled OpenGL loader fails there while a minimal system SDL3 X11/GL probe
passes through the same XWayland server.
An isolated `ffplay` probe now also runs with the test host configured at
output scale 1.5, binds `wp_fractional_scale_manager_v1`, makes 119 surface
commits, completes 230 frame callbacks and reaches 227 direct host frames from
four GPU buffers with clean teardown. Its XWayland counterpart reaches 225
direct host frames from 117 imported-buffer commits. This proves
software-decoded RGB frame progress through the fractional-scale path, not
hardware video decode, physical output smoothness or browser pixels. These
probes do not check cross-driver validation of the explicit foreign-family
synchronization path.

## Part 4: The session screen

Desk spec slice T1 (step 2.3 of the 2026-12-04 desktop plan), test plan section
T. Live runs from a text console (`livspeil wake`): the
Floor drives the monitor, Live draws every frame into the Floor's scanout
buffers with wgpu. This replaces the older plan, where the Floor drew with
Smithay's GLES renderer (`floor-tty` without options still runs that
skeleton; it has never run and stays as research, D89).

Status (2026-12-06): the session output, session host and `livspeil wake`
command path are implemented and tested headless. The owner
validated seat acquisition, modesetting, vblank behavior and the basic
application path on the NVIDIA RTX 5070 Ti / DP-1 setup. Broader application,
driver and monitor coverage remains. The low-level validation command is
`floor-tty --try-screen` (below).

### Who does what

| Part | Where | Does |
| --- | --- | --- |
| Seat and devices | Floor, `session::SessionOutput` (feature `session`) | Takes the seat through libseat (logind or seatd), on a thread of its own, and opens the primary GPU (udev) through it. Pause (a VT switch away) and resume arrive from it. |
| Output | Floor, same | Picks the connector (the first connected one, or `--connector NAME`) and its mode: the preferred mode's size at the highest refresh offered for that size (`session::pick_mode`; the owner's monitor prefers 2560x1440 at 144 Hz and is driven at 165 Hz). The CRTC driving it now, else a free one. |
| Buffers | Floor, same | Chooses a format and modifier both the primary plane (`IN_FORMATS`) and Live's render-target import take (`session::choose_layouts`, XRGB8888 first), allocates three scanout buffers with GBM (`SCANOUT` and `RENDERING`), adds a DRM framebuffer for each, checks the first with an atomic test that includes the modeset, and lends them to Live as DMA-BUF planes (`FromSession::Screen`, with the size and refresh). |
| Flips | Floor, same | On Live's "present buffer N" (`ToSession::Present`), the first present sets the mode (an atomic commit; legacy when the driver has no atomic), later ones page-flip at the next vblank. At the flip: `FromSession::Shown` (buffer, vblank number, monotonic time) and `FromSession::Free` for the buffer it replaced. A present during a flip waits; a newer one replaces it and the older goes back unshown. The bookkeeping is `session::Flips`, pure and tested. |
| Render targets | `livspeil-gpu-interop::import_target` | Imports a scanout buffer as a `wgpu::Texture` with `RENDER_ATTACHMENT` and `COPY_DST`; `dmabuf_support(..).targets` lists the layouts the device can draw into (with blending) and copy to. |
| Frames | Live, `session::SessionScreen` | Imports the buffers, draws a frame into one Live holds through a closure that gets the same `RenderTarget` a window's surface gives (so the UI's `SceneRenderer` is unchanged), and sends "present" from `on_submitted_work_done`, so the display never reads a buffer the GPU is still drawing. |

The messages between the Floor and Live are their own (`FromSession`,
`ToSession`), not the protocol server's, so the Wayland server boundary
remains independent. The session host drives `SessionScreen` from vblanks,
reads input through libinput on the same seat, draws Live's pointer and
serves real apps through the same Wayland server as nested Live.

### What this machine said (read only)

`floor-tty --list` needs no DRM master and no seat: it reads the driver,
the connectors (without probing them again), modes, planes and their
`IN_FORMATS`, and asks a Vulkan device on the same GPU what Live can draw
into. On 2026-12-05 (RTX 5070 Ti, NVIDIA open kernel module 620.73.04,
Linux 7.3.6):

- `/dev/dri/card1`: boot VGA, render node 226:128, atomic, modifiers.
- DP-1 connected (600 by 340 mm) on CRTC 200; 2560x1440 preferred at
  143.999 Hz, and the session would use 164.999 Hz.
- Primary plane 64 shows ARGB, XRGB, ABGR and XBGR 8888 in linear and in
  NVIDIA's six block-linear modifiers (`0x0300000000606010` to `...15`).
- Live's device draws into the six block-linear modifiers of each of the
  four formats, but **not into linear**: the driver lists linear with
  `COLOR_ATTACHMENT_BLEND` and without `COLOR_ATTACHMENT`, so linear is
  not offered as a target. The session will use XRGB8888 with a
  block-linear modifier GBM picks among the six (the tests got
  `0x0300000000606012` and `...13`).

### The owner's first run

From a text console (Ctrl+Alt+F3 and log in; not from inside Hyprland:
`floor-tty` refuses to take the screen when `WAYLAND_DISPLAY` or
`DISPLAY` is set):

```sh
cargo build -p livspeil-floor --features tty --bin floor-tty
target/debug/floor-tty --list            # safe anywhere
target/debug/floor-tty --try-screen 10   # takes the screen for 10 s
```

`--try-screen SECS` plays Live without its UI. The Floor takes the seat
and the screen; the program makes a Vulkan device on the same GPU,
imports the three buffers as render targets and draws a dark grey screen
with a light bar 16 px wide that moves 8 px each frame, one frame per
vblank. At the end it gives the screen back and prints the screen it got
(connector, mode, format, modifier) and the frames: how many were shown,
the expected and measured time between flips (mean, shortest, longest),
vblanks missed and pauses. The log is `/tmp/floor-tty.log` (`--log PATH`;
`RUST_LOG=debug` for more).

What it checks (rows T30 to T34 of the test plan):

1. The seat is taken and the mode set at 165 Hz on DP-1 (the log names
   the output and the screen's layout).
2. The bar moves smoothly from left to right and starts again: no
   tearing, flicker, garbage or black frames. Garbage would mean the
   display reads the block-linear layout differently from Vulkan, or
   reads before the GPU is done.
3. The report: about 1650 frames in 10 s, a mean near 6.06 ms, few or no
   vblanks missed (a debug build draws more slowly; build with
   `--release` if it misses many).
4. The text console comes back when it ends.

### The way back

`--try-screen` reads no input, so keys do nothing, not even Ctrl+Alt+F1
to F12 (logind turns the console's keyboard off while a program holds the
seat). The way back is the time limit (at most 120 s). If it hangs:

1. From another machine: `ssh` in, then `pkill floor-tty`, or
   `loginctl terminate-session <id>` (`loginctl list-sessions`).
2. Last resort, Magic SysRq if it is enabled: Alt+SysRq+R usually gives
   the keyboard back to the console, then Ctrl+Alt+F2 switches; Alt+SysRq+K
   kills the programs on the current console.

Ctrl+Alt+F1 to F12 switch consoles (the session pauses: the Floor drops
master, every buffer goes back to Live and nothing is drawn; on return the
next present sets the mode again) and a key returns to the text console.

The kernel takes the DRM master before libseat's pause callback reaches the
session thread, so the flip in flight can fail with `EACCES` or `EPERM`
while the seat still reads as active (A63). That is not a screen failure:
`session/seat_loss.rs` is the one rule. A permission error from a flip, a
state commit, a DRM event or the reset on the way back pauses the frame
ledger at once (every frame back to Live once, the next flip sets the mode)
and starts a grace of one second (`SEAT_LOSS_GRACE`) for the seat's pause.
Nothing is tried during the grace, so only the seat's pause clears the
suspicion, and its return lets frames go out again. A seat still active when
the grace ends gets one try (A74): frames go out again and the first sets the
mode, for a driver that denied a commit for a moment and took the master back.
Live is told `Paused` at the denial, as for a console switch, so it draws
nothing during the grace, and `Resumed` at the try, so it draws a whole frame
even on an idle desktop.
A commit taken ends the suspicion; access denied to the try, or nothing taken
within a second more, fails closed as `drm`, with what was denied first.
Without a monitor no frame can show, so the try waits until the screen is lit
again and is made then, even when one was made already: a monitor only
switched off never ends the session. Live stays paused meanwhile, so it draws
nothing while the try waits. The return done again after a denied reset needs
no monitor and is tried while dark too; its frame then waits for the monitor. A suspicion still pending when the seat
reads inactive is stale and is
dropped at the next check, so it cannot keep the loop awake. A `reset_state`
failure on the way back sends no `Resumed`, so Live can see `Paused` twice;
if that pause never comes, the try does the return again (the reset, then
`Resumed` with the new epoch, so Live presents again), and a second denial
ends the session.

Every other refusal is the picture's, not the seat's (A73,
`session/recovery.rs`). A client's buffer refused is `Refused` and only that
buffer's: it never counts against the screen. A frame of the screen's own
goes back to Live, which draws again, and the next frame waits out a pause
before it is tried: 20 ms, 200 ms, 500 ms, then a second three times, for a
monitor that wakes or a link that retrains; from the third try on it sets the
mode. A frame shown (its vblank came) ends the row; a commit of the state
alone does not, nor one the driver took whose vblank never came. The seventh
refusal in a row ends the session, once, with what was refused.

A commit whose vblank never comes would freeze the screen, since one commit is
in flight at a time (A74, `session/flight.rs`). One not over after a second
(`FLIGHT_LIMIT`, far beyond a refresh at the lowest variable rate) is taken as
refused, once, and logged: its frame goes back to Live (an app's as refused,
so Live composes it) and the next flip waits out the pause and sets the mode,
since what the screen shows is not known; a commit of the state alone is
dropped, and the next one carries the pointer. It counts in the same row, so a
screen that never ends a commit ends the session after the seventh. A vblank
of the lost commit that comes after all is read as the next commit's, which
is then reported shown one vblank early; its buffer, given back, may be drawn
into while still shown, for a frame. Smithay folds the errno of a refused modeset into `TestFailed`, so
one that lost the master is tried the same way until the seat's pause ends
that too.

The cursor plane is put aside, not retired, when a commit with the pointer on
it is refused (`session/cursor_plane.rs`). Every frame says who shows the
pointer with it (`PointerIn`: the plane, or the frame), and the commit that
shows the frame turns the plane on or off to match, so the plane needs no
commit of its own to go away and the pointer is seen exactly once. The Floor
says `CursorDisabled`; until the first frame with a drawn pointer is on the
screen the old one stays where it was, and a frame that still leaves the
pointer to the plane goes back unshown. The plane is tried again after 2 s,
then twice as long after each failure up to five minutes (from 2 s again once
it worked for a minute), and at once after a console switch
(`CursorRestored`).

The screen follows its monitor (A74, `session/monitor.rs`), one monitor (a
second is F4.2). udev says that the GPU changed, never what, often as a burst
of events; the first event of a burst looks at the connectors at once, and one
more look comes when the burst settles (300 ms after its last event, at most a
second after its first), so a storm of events costs at most two looks a second
and sets the mode at most as often. A look also comes when the seat returns,
since nothing can look without it. A look means one of three things:

- The monitor is gone: the screen goes dark and the session goes on. Nothing
  is committed; frames Live presents wait, the newest wins (Live's presenter
  gives a frame up after a second, so a session at rest draws nothing and an
  animated one about once a second), the frame shown stays, and apps are
  answered by the Floor's once-a-second answer. A commit in flight ends at its
  vblank or its time limit, which then does not count against the screen.
  Going dark ends the refusals' row and a pause running, and a screen lent
  while dark (a new layout from Live) is dark too.
- The monitor the screen was made for is back, or its link failed: the next
  flip sets the mode, with the newest frame waiting or else the one shown
  before, again, so the picture comes back with no frame of Live's (Live is
  not told of it). That commit is refused, retried and bounded as any other.
- Another monitor, or another mode: the screen is made anew for it, and Live
  takes it as any new screen (`FromSession::Screen`, a higher serial): the
  desktop is laid out at its size and scale and drawn whole. When the screen
  cannot be made for it, it stays dark and the next event looks again. It is
  taken only at the look of a settled burst: the look at once may come before
  the monitor's EDID is readable, and its modes would make a screen of the
  wrong size. A monitor gone or back is acted on at once. The loop drives the
  monitor before the driver makes and lends the screen, so the lend finds it
  lit; when the screen cannot be made, the monitor driven before is put back.

On the seat, udev's events of the screen's GPU ask for the look (Smithay's
`UdevBackend`, filtered by the device's number; the GPU removed ends the
session as `drm`; without udev the session runs and does not follow its
monitor). A look probes every connector as DRM master (`connectors.rs`,
`pick_output`, which also picks at the start): the connector asked for
(`--connector`), else the one the screen shows on, else the first connected;
the screen's CRTC when it can drive it. A probe reads each monitor's EDID and
can take some tens of milliseconds on the session thread, once or twice a
burst. A monitor back whose `link-status` reads BAD gets it set to GOOD before
the mode, which the kernel documents as the way to train the link again;
setting it is a blocking modeset on the session thread (a frame or two),
before the flip's own. A link that still reads BAD after that is not set again
until a look has read it good, so a link that never trains costs one modeset,
not two a second. Smithay logs each udev event at `info`; the session's
default log filter lowers its udev target to `warn`. Another monitor or mode
is set on the screen's surface (its connector, then its mode, or the other way
round, as Smithay tests each against the other), and the scanout buffers are
made anew from the layouts Live last sent; on failure the surface is put back
the same way (either order) and the screen stays dark; when it cannot be put
back, that is logged and said with the failure, and its next commit sets the
mode. A monitor that only another CRTC can drive is not shown on (F4.2).

The headless screen plays the monitor too (`Fault::Unplug`, `Fault::Plug`
with the same size or another, `Fault::CannotMake`), and a reset denied on the
seat's return (`Fault::DenyResets`), through the same loop; it lends the
screen for another monitor inside the driver's `new_output`, as the seat does,
and its owner makes the buffers for it.

`session/driver.rs` is the one loop that commits and reacts, for the
seat's screen and the headless one.

### Not done

- A second monitor (F4.2), a mode chosen by the person, a monitor that only
  another CRTC can drive, and no monitor at login (board A81).
- Broader driver and monitor acceptance of the output path, direct scanout,
  cursor plane and VRR behavior. The NVIDIA RTX 5070 Ti / DP-1 owner run is
  recorded as validated above.
- Overlay-plane assignment, tearing control and gamma (hub, "Later"). Output
  damage is now propagated from Live's damage history to the DRM
  `FB_DAMAGE_CLIPS` property; broader real-driver acceptance remains.
- Live's GPU completion callbacks are serviced by the session host's
  submission-triggered poller, so the UI/input thread does not wait
  indefinitely on the device. Passing an explicit DRM `IN_FENCE_FD` to the
  flip remains later work.
- Session render targets now acquire from and release to
  `VK_QUEUE_FAMILY_FOREIGN_EXT` around each Live render before the display
  reads them. Sampled client DMA-BUFs use the same explicit foreign-queue
  lifecycle around compositor snapshots and direct composition; direct
  scanout remains a DRM-owned path and is not acquired for GPU sampling.
  Single-plane layouts only; the owner's run is the first proof on NVIDIA.

## Part 5: Owner checklist: the Floor on real hardware

Goal: verify the nested build and the TTY build on real hardware and send
back the numbers the renderer decision needs
(`docs/decisions/floor-renderer.md`). Nothing here was run on a real GPU,
display, Hyprland or TTY by the agent that wrote it; expect surprises and
report them.

### 0. Prepare

```sh
sudo pacman -S --needed base-devel libxkbcommon seatd libinput libdrm mesa alacritty
# NVIDIA: nvidia-open or nvidia-dkms plus nvidia-utils, then check:
cat /sys/module/nvidia_drm/parameters/modeset      # want: Y
git checkout feat/floor-spike
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
# The protocol fixtures share a compositor socket; keep test execution serial.
cargo test -p livspeil-floor -- --test-threads=1
cargo build -p livspeil-floor --bins
cargo build -p livspeil-floor --features tty --bin floor-tty
```

For the TTY test, make sure you can `ssh` into the machine from another
device first, and note your Hyprland session's VT:
`loginctl show-session $XDG_SESSION_ID -p VTNr`.

### 1. Nested build (inside Hyprland)

```sh
RUST_LOG=info cargo run -p livspeil-floor --bin floor-nested -- --spawn alacritty 2>&1 | tee /tmp/floor-nested.log
```

Expect: a window "Livspeil Floor (nested)" (Hyprland may tile it; make it
floating with `hyprctl dispatch togglefloating`), and a line
`WAYLAND_DISPLAY=wayland-N` with N of 2 or more. Inside it: a dark grey
gradient, an Alacritty window with a neutral titlebar and three grey buttons,
rounded corners, a soft shadow, and a translucent panel at (120,150)
whose backdrop (Alacritty's text) is blurred.

Try: drag a titlebar; click the right-most button (closes the window);
hover buttons (they lighten); type in Alacritty; scroll; Ctrl+Alt+Q quits.
Other clients: `WAYLAND_DISPLAY=wayland-N kitty` or any app.

Send back: the log (look for `GL Renderer`, `linux-dmabuf: N formats`),
what looked wrong, and screenshots:

```sh
cargo run -p livspeil-floor --bin floor-nested -- --spawn alacritty --screenshot /tmp/floor-alacritty.png
```

#### Frame times

Release build, window left alone; run each and paste the output:

```sh
cargo build --release -p livspeil-floor --bins
F=target/release/floor-nested
$F --bench 600
$F --bench 600 --no-blur
$F --bench 600 --no-blur --no-shadow
$F --bench 600 --no-blur --no-shadow --no-round --no-panel
$F --bench 600 --size 3840x2160
```

While `--bench 3000` runs in another terminal: `nvidia-smi dmon -s u`
(GPU utilisation). Compare with software rendering:
`LIBGL_ALWAYS_SOFTWARE=1 $F --bench 200`. The sandbox numbers
(llvmpipe, 1280x800) are in the decision doc: 30.7 / 16.3 / 10.1 / 10.7 ms
mean CPU time for the four first variants; a real GPU should be far lower.
If bench shows a frame time near your refresh interval, that is vsync from
the host compositor, not the cost; say so.

If EGL fails to initialise, send the full `RUST_LOG=info` log and the
output of `echo $XDG_SESSION_TYPE; nvidia-smi; vulkaninfo --summary`.

### 2. TTY build (bare metal)

Do this only after section 1 works. Save your work first.

1. Switch to a free text VT (Ctrl+Alt+F3) and log in.
2. Safe probe, no modeset (since 2026-12-05 it reads only, needs no seat
   and runs anywhere):
   ```sh
   cd path/to/livspeil
   target/debug/floor-tty --list
   ```
   Expect: your GPUs, connectors, modes, primary planes and the layouts
   Live can draw into. Send this output. The session's screen with Live
   drawing (`--try-screen`) has its own first run:
   part 4 of this spec. The run below is the older GLES skeleton.
3. The real run, with a short safety timeout:
   ```sh
   target/debug/floor-tty --timeout 30 --spawn alacritty
   ```
   Expect: the screen goes dark grey, a white dot is the pointer (move
   the mouse), an Alacritty window appears with titlebar, shadow and the blurred
   panel; typing works. Try dragging, then Ctrl+Alt+F2 (or your Hyprland
   VT) to switch away and back: the picture should return. Exit with
   Ctrl+Alt+Q or wait 30 s; you land back on the text login.
4. NVIDIA black screen? Check `modeset` is `Y` (kernel parameter
   `nvidia_drm.modeset=1`), try again with `--no-blur`, and send the log.

Send back: `/tmp/floor-tty.log`, the `--list` output, `uname -r`,
`nvidia-smi --query-gpu=name,driver_version --format=csv`,
`lspci -k | grep -A3 -i vga`, and a description (or phone photo) of what
the screen did.

### 3. Recover from a stuck TTY

In this order:

1. Wait for `--timeout` (30 s above, 120 s by default).
2. Ctrl+Alt+Q. Then Ctrl+Alt+F<your Hyprland VT>.
3. From another device: `ssh you@host`, then `pkill floor-tty` (logind or
   seatd then release the devices and restore the console), or
   `loginctl terminate-session <id>`, or `sudo chvt <n>`.
4. Keyboard dead, no ssh: Magic SysRq. Needs `sysctl kernel.sysrq` to
   allow it (set `1` beforehand: `sudo sysctl kernel.sysrq=1`).
   Alt+SysRq+K kills everything on the current VT (the Floor), then switch
   VT. If the machine is wedged: Alt+SysRq then R, E, I, S, U, B one key at
   a time, a few seconds apart (unraw, terminate, kill, sync, remount
   read-only, reboot).
5. Power button, last.

A hung Floor can block VT switching, because the kernel waits for the
session holder to acknowledge the release; that is why steps 3 and 4
exist.

### What to expect to be missing

Title text and button glyphs, window resize/maximise, layer-shell,
XWayland, fractional scaling, hardware cursor, multi-monitor and hotplug,
damage tracking (every frame redraws everything). See "Known gaps" in the
decision doc.

## Part 6: Presentation, the frame clock (F2)

Status: **proposed 2026-12-12, for the owner's review.** The architecture
review of the plan's F2 (rendering and frame pacing): how an app's frame
reaches the screen and how the app learns it may draw the next, what that
design cannot deliver, and the design that delivers F2.1 to F2.5 by
construction. It is the contract the Floor and Live both follow, in the
nested and the session modes. Slices and tests: the board's F2 plan.

### 6.1 How a frame travels today

As built at `d2d7d98`:

1. **The app commits** a buffer, or only a frame callback request.
   `commit_window_root` (`server/state/compositor.rs:340`) marks the window
   pending in both cases; `emit_surface_frame`
   (`server/state/frames.rs:238`) sends `FromFloor::Frame` with a new
   generation and files the commit's frame callbacks under it
   (`frames.rs:300`). A callback-only commit sends a frame whose root is
   `Keep`. While Live holds 16 of a client's buffers the frame waits
   (`frames.rs:248`, `MAX_HELD`).
2. **Live stores it** (`Nested::frame`, `nested.rs:592`): one frame waits
   per window; a newer one sends the waiting one back at once
   (`Store::set_frame`, `pictures/store.rs:269`), which answers its
   callbacks although it was never shown. Then `app.request_frame()`.
3. **The session host asks the Presenter for one decision**
   (`livspeil_ui_compositor::Presenter`): the UI wants a frame, the output
   epoch is ready, a writable buffer exists, no flip is in flight and no rest
   is due. The same decision owns the compose-versus-scanout route and VRR
   request. A draw runs the whole UI frame (`app.draw_frame`) before the
   output adapter submits anything.
4. **Direct scanout** (`scan_out_directly`): the host supplies the covering
   surface, content kind, seat/debug policy and a read-only
   `Pictures::scanout_eligible` result to `Presenter`. Only its scanout
   decision lets `Pictures::scanout` take the window's newest buffer and
   return its frame to the Floor at once, before the flip. A buffer shown again
   stays on the screen; one the screen cannot take is composed.
5. **Composition** (`draw_damage`): a composed frame with GPU buffers goes back
   once Live's GPU work is done, any other at once. In both routes the callbacks
   are answered by the refresh that shows the window: `ToFloor::Presented` at the
   vblank, or `ToFloor::Refreshed` after a draw that flipped nothing (section
   6.3, as built).
6. **The Floor flips.** `Shown` ends the exact frame's flight; `Free` lets the replaced client
   buffer go back to its app (`pictures/mod.rs:694`) without releasing the
   presenter's in-flight state. A current-screen `Refused` is the other
   terminal acknowledgement; stale screen events are ignored.

### 6.2 What the review found

1. **An app's clock is Live's decision to draw, not the display.** Frame
   callbacks are answered when Live takes or composes a frame (steps 4
   and 5), and Live takes one only when its own loop draws (step 3). A
   visible app whose frame Live does not take gets no callback until
   something else makes Live draw. Xwayland uses frame callbacks as its
   vblank for Present, with only a slow fallback timer (to confirm in
   Xwayland's source): an X11 game then moves when input makes Live draw,
   which is what A40 reports. Which of the conditions holds on the seat
   is not proven (finding 7). F2.1 is not met by construction.
2. **"Shown" has three meanings.** Taken (direct scanout, before the
   flip), Live's GPU work done (composed), and the vblank (`Shown`, used
   only for pacing and the unadvertised `wp_presentation`). Callbacks and
   FIFO barriers follow the first two, buffer release the third; a
   superseded frame answers its callbacks without being shown (step 2).
3. **Anything but a new buffer leaves direct scanout.** A callback-only
   commit, a UI redraw (A38) or a pointer drawn without its plane
   composes a whole frame (step 4): the 34 switches a minute in session 30, a composition
   each time (F2.5) and a refresh of latency. T74 (feh's slideshow)
   showed it on every image: a direct flip, then a frame of Live's, as
   `Pictures::scanout` gave up when no new frame waited. Since December 13
   a covering window with no new frame keeps its buffer on the screen
   (`Showing`, or shown again if the screen let go of it); a waiting
   frame that is not one buffer and a pointer without its plane still
   compose, which the presenter (slice 3) settles.
4. **The old decision was spread over seven places**, reached in turn on
   each draw: the UI scheduler, `Pacing`, `covering_surface` with the
   hardware pointer, the Debug mode's No scanout switch,
   `Pictures::scanout`'s checks, `Refresh` (variable refresh) and
   `draw_damage`. Stage 2 replaces those duplicated policy decisions with
   one `Presenter`; the host remains responsible only for adapting facts and
   performing ownership-safe output operations.
5. **A window's content has no single state.** It is spread over
   `Store::frames`, `showing`, `ScreenHolds`, `refused`, `offered`,
   `sampled`, `sync_blocked`, `resend_pending`, the part caches (more than
   15 maps and sets in `Pictures` and `Store`) and, in the Floor, the callback
   batches and hold counts.
6. **One thread does everything**: input, the UI frame, composition and
   the Floor's messages. A slow UI frame delays every app's next frame
   (F2.1) and the pointer (F5.1, board T01).
7. **Nothing tests the host's decisions.** The nested tests hand frames
   back at once (`Store::show_pending`), so F2.1 had no test and A40
   could not be reproduced without the seat. Slice 1 added the headless
   screen (`session_host::Output::Headless`) and the probes T70 to T73.
8. **A release waiting for the GPU had no poll owner** (proven by T70
   and T71, fixed in slice 1). `Store::release` and
   `Store::shown_frame_after_gpu` wait with `on_submitted_work_done`,
   whose callback runs only when the device is polled; the session's
   poller ran only after Live submitted a frame. In direct scanout Live
   submits nothing, so a buffer the screen let go of never went back to
   its client: Xwayland ran out of buffers after two frames and drew
   again only when input made Live compose (A40). Now the Store asks the
   host's poll every time it waits (`Store::after_gpu`,
   `Pictures::poll_completions_with`). Finding 1 was the review's
   hypothesis for A40; the probes showed its callbacks answered in time.
9. **A commit of the buffer already on the screen is not flipped.**
   Xwayland, copying into the window's pixmap, commits the buffer the
   screen shows; `Pictures::scanout` answers `Showing` and nothing is
   presented, so the new content reaches the screen without a flip (it
   may tear) and its callbacks are answered at once (about 23 of T71's
   300 frames). The presenter (slice 3) flips it again.

### 6.3 The design

The reference: Smithay's `send_frames_surface_tree`, wlroots and KWin
answer frame callbacks per output refresh for every surface shown on that
output, whether or not its buffer was used, and throttle hidden surfaces;
KWin and gamescope decide each refresh's plan (planes or composition) in
one place.

**Invariants**

1. **The refresh is the clock.** At every refresh of the output, every
   visible window's pending frame callbacks are answered, whatever
   happened to its content (new, kept, composed, scanned out) and whether
   or not Live drew. Hidden windows get theirs at most once a second.
   Nothing else answers a frame callback. There are three triggers, all
   Floor messages or timers: `ToFloor::Presented` at the vblank that
   showed a frame (which also completes `wp_presentation` feedback);
   `ToFloor::Refreshed` after a draw that flipped nothing (callbacks and
   FIFO barriers only, never feedback, so the frame still in flight keeps
   its own); and the Floor's once-a-second answer for windows no refresh
   listed.
2. **"Shown" is the vblank that put the content on the screen.**
   Presentation feedback, FIFO barriers and buffer release all follow from
   that one event, keyed by window, generation and submission; a frame
   that was superseded is reported discarded, as `wp_presentation` says:
   by the vblank report of a later generation, or at once by
   `ToFloor::PresentationDiscarded` when Live's store replaces a frame
   before any draw took it.
3. **One decision per refresh.** A pure `Presenter` takes the screen's
   state (the UI's damage, each window's newest content and whether it
   can go to a plane, what covers the screen, the pointer plane, content
   kinds, the variable refresh policy, the Debug mode's switches) and
   returns the refresh's plan: direct (one window's buffer), compose (the
   damage), or nothing; variable refresh on or off; which windows' frames
   this refresh answers. `Pacing`, `Refresh`, the covering test and the No
   scanout switch are its inputs and rules.
4. **One state per window's content**, in one ledger: waiting, submitted,
   on screen, released, and held during a change of state (F6.1). The
   maps of finding 5 become its fields or go.
5. **An app's frame does not wait for the UI.** When only app content
   changed, the presenter plans without running the UI frame: direct, or
   composed from the last scene.
6. **A frame the screen has not answered about is one record** (A64): a
   `Flight` in `Flights` (`livspeil-ui-compositor/src/flight.rs`), which the
   output controller owns: what carries it (a screen buffer or an app's), the
   content it shows (windows and generations, by surface) and until when it is
   awaited. "In flight" is read from it and kept nowhere else.
   - At most one flight is awaited. One whose answer does not come within a
     second, or that another overtook, is overdue: it holds nothing up, and
     still ends by its own late answer, which says nothing about a newer one.
   - An answer (`Shown`, `Refused`, `Free`) ends the flight on its target and
     no other; a pause, a resume and a new screen end all. Ending removes it,
     so it ends once; an answer that finds none is counted.
   - A generation may be in several flights (a window that did not change). The
     Floor is told that it was not presented only when none carries it any more.
   - Booking cannot fail: a frame's content is put in order as it is made
     (`Draft`), and past 64 flights the oldest is given up. So nothing in it
     can end a session (D97, A61).
   - A window's buffer the screen does not take is composed in the same turn:
     one frame, not one lost and one shown.

**Owners.** The Floor owns callbacks, barriers and buffers, and answers
them from one message Live sends per refresh (`Presented`: the vblank and,
per window, the generation shown or kept); `Repainted` and callbacks
riding on returned frames go. The presenter and the plan belong to the
compositor core (D97), never to the shell's UI: until the shell becomes
its own process (F7.5) the core runs in Live's process on a path that
does not wait for the UI frame (invariant 5). The session backend owns
flips and vblanks; in nested mode the outer
compositor's frame callback is the refresh.

**Hostile and failure cases.** A client that commits callbacks in a loop
gets one answer per refresh. Hidden clients are throttled. While the seat
is paused there are no refreshes and no answers, as now. A refused or
failed flip is tried again a bounded number of times (part 4): the frame
comes back to Live unshown, and Live draws the next one whole, after one
refresh, unless a newer one is on its way (`State::frame_lost`); so nothing
stays unshown, and an output that frees every frame costs one draw a refresh.
An app's buffer that was refused or came back unshown is composed, and Live
composes until a frame is shown, whatever the app commits meanwhile. The `OutputController` is a
plain value with one owner, the host today and the output thread in stage 3
(it is `Send`): no lock, so no call waits or fails for another owner. A
decision cannot fail: a time before the last one counts as the last one,
a refresh interval under 0.5 ms as 0.5 ms, and one over 1 s leaves the
interval as it was; each is counted. A frame in flight is
identified by its output target and has a deadline (`in_flight_timeout`)
after which the presenter gives it up (counted). A decision is made and submitted
in one turn, and a scanout the screen does not take is composed in the same
turn under that same decision. A pause, a resume and a new screen end the
flights (`OutputState::restart`). An answer from
before a pause is read before the pause, and one of an old screen is filtered
by the screen's serial, so neither ends a newer flight. A frame the host
sent before it read of a pause and the resume after it has an older seat epoch,
and the Floor drops it (`state/tests/stale_answers.rs`).
The session ends only on a `SessionEnd`: there is no usable GPU, it could not
start, or its GPU (D107), its screen or the Floor failed; never on this
bookkeeping (D97).
The one-slot snapshot mailbox was deleted; Stage 3 adds it with the output
worker.
Composition, pointer and GPU resources remain on the host thread until
their `Rc<RefCell>` ownership is replaced; this slice does not claim the
future output-thread move.

**Cost.** Per refresh, work proportional to the visible windows with no
allocation. A covering app shown directly with a still UI costs no
composition. A callback-only commit costs nothing beyond its answer.

**As built (Stage 2/presenter).** `Nested::frame` raises an external-picture
wake distinct from `App::request_frame`. The session host retains the last
successfully drawn `App::Frame`; if a content wake arrives while the UI has no
invalidation and a retained frame exists, it consumes that frame's scene in
the normal damage, `Pictures`, direct-scanout and presentation-ledger path
without calling `App::draw_frame`. A first frame, resize, scale, layout,
focus, input, animation or configuration invalidation always takes the normal
UI path, so a retained scene cannot cross a viewport or policy change. The
headless tests cover unchanged app frame count, changed-picture damage and
normal-frame fallback under concurrent UI invalidation. The path remains in
the current host thread. The host's presenter calls now cross the
`OutputController` boundary, whose reset, exact acknowledgement,
clamping and watchdog behavior are covered by deterministic tests. This is not the future Core/Shell output-thread split, and
physical/real-client acceptance is still open.

`ToFloor::Presented` is the refresh: every
window the frame shows (`Pictures::visible`, the scene's surface runs,
once each) with its generation. The session host sends it at `Shown` for
a flip (drawn or direct) and at once for a draw that flipped nothing
(kept, or the screen already showing the window's buffer). `Presenter` keeps
both to one a refresh. The winit host sends it after each present
(`SurfaceSource::presented`). The Floor's `refreshed` answers every
callback of the window, filed with frames sent to Live or still on its
surfaces and popups, and signals its FIFO barriers. A mapped window that
no refresh showed since the last tick is answered by
`ServerOptions::unrefreshed_answer` (a second by default; an unmapped one
never). Frame returns answer nothing. The generation listed is the one
the Store last received, which is the one drawn except for a frame still
waiting on GPU work. Live sends `ToFloor::PresentationDiscarded` for exact
Floor-originated generations terminated by replacement, output release or
refusal, pause or screen reset, and traced pre-submit/render drops; teardown
also clears pending identities. Floor discards no later generation and never
routes a discard through `Presented`. Session and nested hosts keep
`wp_presentation` disabled while the remaining acceptance gate is open.
Deterministic real Wayland socket acceptance now covers valid
timing/sequence/refresh with Vsync and ZeroCopy flags, exact-generation
discard, future-generation plus duplicate/unknown ordering, and missing timing
for this opt-in feedback path. Physical output/driver and real-client/
seat acceptance remain open, and `commit-timing-v1` remains out of scope.
Tests: `n02b_p`, `n02b_q`, `n02b_r`, `n02b_s` (Floor), n36
(nested), T78 (a callback-only client is answered 59.7 times a second on
the 60 Hz screen).

**Deleted.** `ToFloor::Repainted`; callbacks answered by frame returns;
`Pacing` and `Refresh` as separate rules; composing because a frame had no
buffer; the loop's own scanout logic; `show_pending` as the test stand-in.

**Review of 2026-12-17 (board A54 to A56).** Invariant 1 is the target, not
yet the code: callbacks and FIFO barriers have three triggers today (the
refresh message at the vblank, `refresh_now` after a draw that flipped
nothing, the Floor's once-a-second answer for mapped windows no refresh
showed). `refresh_now` can discard the feedback of a frame in flight, and a
generation overwritten before Live draws it is never reported discarded;
both are latent while `wp_presentation` stays unadvertised.
