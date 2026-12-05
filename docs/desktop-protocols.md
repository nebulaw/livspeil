# Livspeil desktop protocols

This document describes which platform and client protocols are involved in
each Live Mode. It distinguishes protocols that are already wired from the
session path that is still being assembled.

## Mode matrix

| Mode | Command | Outer display protocol | Client protocol | Pixel destination |
| --- | --- | --- | --- | --- |
| Augmented | `livspeil wake` | winit over the host's Wayland/X11/native window system | In-process `Blank` clients; no external client protocol | A winit window |
| Nested | `livspeil wake --nested` | winit over the existing compositor | Livspeil's Wayland server socket | A winit window |
| Session | `livspeil wake --session` | None; direct Linux seat and display | Wayland clients through the Floor | DRM/KMS scanout buffers |

`livspeil-live --session` (`make session`) runs Live on the seat (spec slice T2): the same Wayland server as nested Live serves apps there, on the screen's GPU.
The session message layer, scanout backend, input mapping and headless tests
exist, but real seat acquisition and modesetting remain owner-run steps.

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
- Selection: `wl_data_device_manager` and the primary-selection protocol.
- Pointer constraints: `zwp_pointer_constraints_v1` and
  `zwp_relative_pointer_manager_v1`.
- GPU buffers: `zwp_linux_dmabuf_v1`, with compatible single-plane formats
  and modifiers, and `linux-drm-syncobj-v1` when the render node supports
  the required synchronization path.

The Floor validates client-owned buffers, reads shared-memory damage safely,
and sends windows, pictures, input and lifecycle events to Live through the
internal `FromFloor`/`ToFloor` message boundary. Live applies desktop policy,
layout, focus and rendering. DMA-BUF clients can be imported without a CPU
copy; shared-memory clients are uploaded by Live.

XWayland (spec slice X1): nested Live starts its own Xwayland through
the Floor and gives its display to the programs it starts; X11 toplevels
become Live windows, their menus and tooltips (override-redirect windows)
are Live overlays at their place, and their size requests go to the desk.
It never uses the outer desktop's X server.

Not yet served are full popup/subsurface rendering, layer-shell,
drag-and-drop, multi-plane buffers and buffer transforms.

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

The Floor and Live do not share DRM objects or UI state directly. They use
the internal `FromSession`/`ToSession` messages:

```text
Floor:  Gpu -> Screen -> Shown/Free, input, pause/resume
Live:   Targets -> Present -> Shutdown
```

`Targets` tells the Floor which render-target layouts Live can import.
`Screen` lends GBM/DMA-BUF buffers. Live renders into one held buffer and
sends `Present` only after its GPU work completes. DRM reports the vblank as
`Shown`, and the replaced buffer returns as `Free`. While the seat is paused,
all buffers return to Live and no modeset or flip is attempted.

Apps on the seat go through the same Floor Wayland server as nested Live
(`nested::serve`): their buffers are imported on the screen's GPU and drawn
into each frame Live presents.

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
