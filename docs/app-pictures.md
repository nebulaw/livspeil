<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# App pictures in nested Live

How a Wayland app's picture gets from its memory to Live's screen
(`livspeil wake --nested`), what Hyprland does for the same, what we took
from it, and what comes next. Decisions D90 to D92; spec slices N1b, N2
and N2b.

This page describes the original single-surface path and its design history.
The [December 5–6 stabilization board](stabilization-board.md) records defects
in the newer multi-part path, including stale layout sizes, GPU root/child
composition, retained buffer ownership and frame timing. The comparisons
below do not establish correct rendering or performance for arbitrary apps.

`Store::counts()` exposes composition totals and saturating CPU-side elapsed
nanoseconds for SHM composition and GPU composition submission. These counters
are diagnostics, not GPU execution timings; the board tracks the remaining
resident-storage and end-to-end frame-timing measurements.

## The path

1. The app draws into shared memory (`wl_shm`) and commits, saying which
   part changed (damage).
2. The Floor (its own thread) reads only the damaged rows with `pread`, in
   one read when they lie together, straight into the window's picture: one
   whole picture per window, B, G, R, A as the app wrote it. Nothing is
   converted.
3. The picture is lent to Live (in a root-only `FromFloor::Frame`, with the `changed`
   area). Live uploads only `changed` into the window's `Bgra8Unorm`
   texture and gives the frame back, picture included, with
   `ToFloor::SurfaceFrameDone` when a frame showed the window. That
   return also answers the frame callbacks committed with the picture,
   so the app may draw again; a host frame that shows the window with no
   new frame sends `ToFloor::Repainted`.
4. While Live has the picture, the newest buffer waits unread (older ones
   are released) and the damage adds up. A window on a hidden workspace is
   never drawn, so its app gets no frame callbacks and stops drawing.

XRGB pictures are drawn by an opaque surface pipeline (their fourth byte
means nothing). A picture is shown at its own size from the top left,
never stretched.

Sizes: Live sends a configure for every size the pointer gives during a
resize; the Floor sends the newest only once the app answered the last
one (acked it and committed), or after 100 ms. Focus and state changes go
at once.

Scale: Live sends its scale with the output. Apps are told it as
`wl_surface.preferred_buffer_scale` (rounded up) and as
`wp_fractional_scale_v1`, with `wp_viewporter` served. A picture's
logical size comes from its buffer scale and viewport, so an app drawing at
Live's scale is shown one pixel for one.

## Measured before this

A 2560 by 1440 picture cost the Floor about 8 ms per frame (release build):
2.5 ms to read and 5.6 ms to turn B, G, R, A into R, G, B, A, plus a fresh
allocation. Then Live uploaded all of it again. At 144 Hz a frame is 6.9 ms.
Now a terminal that changes a few rows reads and uploads those rows only.
A whole-window change costs the read (about 2.5 ms on the Floor's thread)
and the upload, with no conversion.

Also found: Smithay adds every commit's damage to a list that the Floor
never emptied, so it grew for as long as a window lived. It is emptied
on every commit now.

## Hyprland 0.57.2, compared

Source read at tag `v0.57.2` (the version installed here).

| What | Hyprland | Live now |
|---|---|---|
| Resize updates | Throttled to the fastest monitor's refresh (`layout/supplementary/DragController.cpp`, around line 362) | Paced by the app's own answers, 100 ms at most: a slow app is never sent sizes faster than it draws, a fast one gets every frame, and the last size always goes |
| Same size twice | Not sent again (`desktop/view/window/WaylandBackend.cpp:311`); acked sizes tracked per serial | Not sent again (Smithay's pending state); acks tracked per window |
| A smaller picture during a resize | Drawn at its own size from the top left (`render/pass/SurfacePassElement.cpp`, around line 37); during animations stretched to the window | Always at its own size, during animations too. Stretching during animations is an open design question |
| Shared memory | Mapped (`protocols/core/Shm.cpp`), no `SIGBUS` guard: an app that shrinks its file can crash it | Never mapped: `pread` of the damaged rows; a bad file disconnects the app |
| Upload | Texture kept while the size stays, only damaged rectangles uploaded (`protocols/types/SurfaceState.cpp:59`, `render/gl/GLTexture.cpp:144`) | The same, with one bounding rectangle per frame |
| Byte order | GL formats take B, G, R, A as it is; XRGB marked opaque | `Bgra8Unorm`; XRGB through an opaque pipeline |
| Frame callbacks | Sent after a monitor's frame, to visible windows (`render/Renderer.cpp:2799`) | Sent when a frame showed the window; hidden windows get none |
| GPU apps | DMA-BUF imported with no copy (`protocols/LinuxDMABUF.cpp`), explicit sync (`protocols/DRMSyncobj.cpp`) | DMA-BUF imported with no copy into the UI's Vulkan device (D91), a cut window copied on the GPU; session scanout targets and sampled client buffers use explicit foreign-family acquire/release barriers, with transfer and fragment-read paths kept at a stable shader-read layout between frames |
| Scale | `wp_fractional_scale_v1` (`protocols/FractionalScale.cpp:80`), `preferred_buffer_scale` rounded up (`desktop/view/WLSurface.cpp:218`), viewporter | The same |
| Closing windows | Animated from a snapshot of the last frame | Wayland windows animate out empty |
| Screen | Output damage tracking, direct scanout, VRR, tearing control | Not relevant nested; they belong to `--session` |

## Next, in order

1. **A snapshot for closing**: keep a closing window's last texture for its
   close animation.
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
window is kept, at most 8192 by 8192 pixels, 256 MB), and whether size
animations stretch a picture as Hyprland does.

## GPU buffers (N2)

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
commit holds the buffer.

## Not verified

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
At revision `2fd5b22`, the isolated native probe reached 188 host frames
(179 GPU compositions) and the XWayland probe reached 192 direct GPU-buffer
frames on the RTX 5070 Ti, with no protocol errors or import refusals.
The current Firefox fractional-scale probe at `a0f8239` configured output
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
