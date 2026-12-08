<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# Live on bare metal: the session's screen

Step 2.3 of the hub's desktop plan, desk spec slice T1, test plan section
T. Live runs from a text console (`livspeil wake --session`): the
Floor drives the monitor, Live draws every frame into the Floor's scanout
buffers with wgpu. This replaces the older plan, where the Floor drew with
Smithay's GLES renderer (`floor-tty` without options still runs that
skeleton; it has never run and stays as research, D89).

Status (2026-12-06): the session output, session host and `livspeil
wake --session` command path are implemented and tested headless. The owner
validated seat acquisition, modesetting, vblank behavior and the basic
application path on the NVIDIA RTX 5070 Ti / DP-1 setup. Broader application,
driver and monitor coverage remains. The low-level validation command is
`floor-tty --try-screen` (below).

## Who does what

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

## What this machine said (read only)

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

## The owner's first run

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

## The way back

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

## Not done

- Hotplug, a second monitor, a mode chosen by the person.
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
- After a pause the screen keeps its buffers and mode; a monitor changed
  while away is not noticed.
