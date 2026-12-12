# Livspeil desktop protocols

This document describes which platform and client protocols are involved in
each Live Mode. It distinguishes implemented protocol paths from behavior
that has been validated on this machine and coverage that still needs broader
real-client or cross-driver testing.

The [December 5–6 stabilization board](stabilization-board.md) tracks
confirmed rendering/ownership defects and the remaining validation work.
Browser scaling, video and frame-rate failures are still open; basic seat
startup and lifecycle tests do not establish general application correctness.

## Mode matrix

| Mode | Command | Outer display protocol | Client protocol | Pixel destination |
| --- | --- | --- | --- | --- |
| Augmented | `livspeil wake` | winit over the host's Wayland/X11/native window system | In-process `Blank` clients; no external client protocol | A winit window |
| Nested | `livspeil wake --nested` | winit over the existing compositor | Livspeil's Wayland server socket | A winit window |
| Session | `livspeil wake --session` | None; direct Linux seat and display | Wayland clients through the Floor | DRM/KMS scanout buffers |

`livspeil-live --session` (`make session`) runs Live on the seat (spec slice
T2): the same Wayland server as nested Live serves apps there, on the
screen's GPU. The session message layer, scanout backend, input mapping,
session host and headless tests are implemented. The owner has validated
real-seat modesetting, vblank behavior and the basic session path on the
NVIDIA RTX 5070 Ti / DP-1 setup; broader application and driver coverage
remains.

## Augmented mode

The default mode is an ordinary application window. `winit` owns the host
window and translates its keyboard, pointer, clipboard and window events into
the UI toolkit. `wgpu` renders the Live desktop into that window using the
platform GPU backend. Sample clients are in-process, so they do not connect
to a Wayland socket and do not cross a client protocol boundary.

On Linux, the host window is placed through the existing Wayland or X11
desktop. On macOS, it uses the native winit backend. The existing compositor
owns the outer window; Live does not own a seat or a display mode.

## Nested mode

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
  retain a bounded, sampled identity trace and exact ledger totals for
  queued, submitted, shown, discarded and replaced output records.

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
[`docs/wayland-surface-tree.md`](wayland-surface-tree.md).

## What apps need

The globals a client sees, by interface and version. The Floor's test
`n78_the_globals_are_the_documented_ones` reads this block and fails when
the server advertises something else, so the list cannot drift. `gpu`:
only with a render node (not in the headless test); `xwayland`: only to
Live's own Xwayland.

```globals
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
xwayland_shell_v1 xwayland
```

`wp_presentation` v2 is implemented behind `ServerOptions::presentation`,
which the current session and nested hosts leave disabled. Content generations
are now explicit in the Floor/Live boundary and output reports, but the global
is absent from this nested/headless block and from the current session globals
until the physical acceptance gate is complete.

What remains missing or partial, and what it breaks
(Seen: observed on the owner's seat; Expected: from how the toolkit
draws, not seen here yet):

| Feature | State | What breaks | Apps |
| --- | --- | --- | --- |
| Subsurface pictures (`wl_subsurface`) | Partial: Floor/Live surface frames exist with headless lifecycle tests; GPU-root, retained-buffer and composition defects remain (board R01–R12) | Foot, Alacritty and vkcube startup/cleanup probes pass; they do not establish correct browser pixels, video or frame rate | Firefox, video players' hardware paths, GTK 4 graphics offload |
| Popups (`xdg_popup`) | Configured, tracked under the parent toplevel, emitted in surface frames, and given serial/client-validated compositor grabs; output-aware flip/slide/resize placement is applied from the client's constraint adjustment; pointer hit-testing rebases popup offsets against nonzero root `set_window_geometry`; local N95–N105 coverage exercises SHM/GPU, mixed-tree, shadowed and callback-delayed menus | The geometry and composition paths are implemented and locally covered. Firefox context-menu visibility/activation, nested toolkit menus, clipping at output edges, and physical-seat browser acceptance remain open (A15, A22, V06) | GTK/Qt/browser menus, nested menus, grabs, keyboard dismissal and edge constraints. X11 menus use override-redirect overlays |
| Layer-shell (`zwlr_layer_shell_v1`) | Opt-in path: checked output arrangement, exclusive-zone work area, configure/ack/commit mapping, detached Floor/Live ownership, ordered rendering, keyboard focus, layer-parented XDG popups, and pause-aware lease draining; default hosts do not advertise it | Physical VT/session and toolkit acceptance remain open | Panels, wallpapers, docks, notifications and desktop shells |
| Input methods (`zwp_text_input_v3` + `zwp_input_method_v2`) | Opt-in paired bridge behind `ServerOptions::text_input`: Smithay focus/serial state, checked caret placement, detached topmost IME popup content and idempotent teardown; protocol fixtures cover paired focus and pause/resume lifecycle, duplicate-pause isolation, stale-serial discard and IME replacement; default hosts do not advertise either global | Physical/real-IME fixture and toolkit acceptance remain open | GTK, Qt, Firefox |
| Drag and drop between apps | Smithay owns negotiation and transfer; Floor emits client drag icons through a detached, topmost pointer-transparent surface using pointer-plus-`wl_surface.offset` placement; N86–N88 cover drop, source destruction and pause teardown | Dropping files or text from one app on another still needs real toolkit and physical-seat acceptance | All |
| Presentation timing (`wp_presentation`) | Not advertised in either mode; internal content-generation attribution is implemented and gated on adversarial/physical acceptance | Clients use their own frame timing; session DRM vblank statistics remain available to Livspeil | Video players, games |
| FIFO scheduling (`wp_fifo_v1`) | Served through the managed `wp_fifo_manager_v1`; barriers release after Floor/Live frame consumption, before physical presentation | Clients can order commits without assuming display timing; physical presentation feedback is still separate | Video players, games, GTK/Qt render loops |
| Idle inhibit (`zwp_idle_inhibit_manager_v1`) | Not advertised | Nothing yet (Live never blanks the screen) | Video players |
| Cursor shapes, apps' own cursors | Not shown (hub: not needed) | Apps cannot change the pointer's shape | All |
| Multi-plane buffers, buffer transforms | Linear non-disjoint NV12 is sampled and converted in Live when advertised; tiled/disjoint/other multi-plane layouts and transforms are not served | Hardware video formats, camera buffers, rotated buffers and physical output acceptance remain open | Video players |
| Pointer lock and relative motion | Served; relative motion with every move | Seen: Minecraft's mouse look (through XWayland) failed before 3a24f5e; retest pending | Games |

## Session mode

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

Live also epochs GPU completion callbacks. Entering a paused state invalidates
callbacks submitted before the VT switch before their targets become reusable;
an old callback therefore cannot present a buffer that Live has already drawn
into after resume. This is part of the target-ownership contract, not merely a
backend timing assumption.

Apps on the seat go through the same Floor Wayland server as nested Live
(`nested::serve`): their buffers are imported on the screen's GPU and drawn
into each frame Live presents. Session mode tracks DRM `Shown` events and
vblank statistics, but does not expose presentation feedback to clients yet.
The Floor-to-Live consumption barrier used by FIFO is earlier than physical
display and cannot substitute for exact presentation attribution.

## Protocol boundaries

The architectural rule is:

```text
external client protocol -> Floor -> internal message boundary -> Live
platform display/seat     -> Floor -> internal message boundary -> Live
```

Live owns the desktop model, window policy, Shell, focus and rendering in
all modes. The Floor owns untrusted client input, Linux seat/display access
and protocol lifecycle. The only `unsafe` code is isolated in the GPU
interop crate for DMA-BUF import and DRM presentation.
