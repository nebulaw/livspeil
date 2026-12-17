<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# Board

Open work, by area of the plan in the hub ([`plan.md`](plan.md), "The plan"). The hub says where Livspeil is going and what each area must deliver; this board says what is open against it and holds the evidence.

How it is kept:

- One row per finding, with an id that is never reused. New rows take the next A number; the R, S, T and V rows come from the December 5 audit and keep their ids; U rows are the UI kit's design critique. The hub's "Ids" table says how these differ from test-plan rows and spec slices. The row says what is wrong, the cause where known, the evidence, and what comes next.
- A row's evidence (the failing test, what it showed, what passes) goes in with the commit that changes it. No commit only refreshes a count or a hash.
- A row that is done leaves the open tables for the done log, one line with where to find it. When the owner reports on the seat that something works, its rows go there in the next commit, marked seat-verified; what still fails becomes its own row.
- Plans that are being carried out are kept below the tables until they are done; finished plans live in git.
- History: before December 12 this file was `docs/stabilization-board.md`, with the December 5 audit, the hand-offs, work orders and the full evidence of closed rows. Read it with `git show aa993b4:docs/stabilization-board.md`.

Priorities: P0 crash, ownership violation or unusable path; P1 visible correctness, responsiveness or missing coverage; P2 compatibility or production readiness; P3 cosmetic.

## Open work by area

### F1 Apps

| ID | Priority · state | Finding | Next / evidence |
|---|---|---|---|
| S02 | P1 · Open / investigate | The supplied Minecraft log has OpenGL initialization failure after XWayland selection; Iris subsequently calls GL without a context. Notification/Discord errors are separate. That log was produced on 2026-12-06, before managed FIFO support landed in `51e41af` (2026-12-07), so its SDL3 fallback is not evidence about the current server. A fresh SDL 3.4.20 OpenGL probe against the current nested server selects `video=wayland` and creates an OpenGL context, confirming that the runtime `wp_fifo_manager_v1` global is visible. A bounded replay of the exact recorded Fabric/LWJGL 3.4.3/Minecraft 26.3 client, using a temporary game directory, now selects native Wayland, initializes NVIDIA OpenGL 3.3, creates the window, reaches the integrated server/world and renders before the probe stops cleanly. A forced `SDL_VIDEO_DRIVER=x11` replay reaches private XWayland and creates an X11 window, but Minecraft's bundled OpenGL backend fails to retrieve functions; it falls back to Vulkan and later times out acquiring a frame. A minimal system SDL 3.4.20 X11/OpenGL probe succeeds on the same private XWayland server, so this remaining forced-X11 failure is client-stack-specific rather than a generic compositor GL-context failure. The headless X01 acceptance test passes X11 windows, override-redirect menus and size requests. Isolated native Wayland and XWayland Alacritty OpenGL probes now pass on the NVIDIA RTX 5070 Ti: native reaches 122 direct GPU frames with three DMA-BUFs, XWayland reaches 119 with two, both have zero import refusals/protocol errors and return every buffer cleanly. A fresh post-policy native Alacritty probe reaches 120 host frames from two GPU buffers with no import refusals/protocol errors and clean release. Current bounded Firefox probes at `2fd5b22` also pass both generic routes: native Wayland opens a 1132×744 logical window, makes 373 surface commits and reaches 188 host frames with 179 GPU compositions; private XWayland opens a 1090×730 logical window, reaches 192 direct host frames from 192 imported commits and six GPU buffers. Both have no import refusals/protocol errors and clean teardown. Firefox's Wayland wire log correctly has no surface commits in the XWayland case because it is an X11 client; that is not a failure. | Keep the default SDL3/native Wayland path as the supported Minecraft path and validate it on the physical session. Separately investigate the bundled SDL/LWJGL X11 GL loader and Vulkan frame-acquire timeout if forced-X11 Minecraft remains a requirement; record DISPLAY, backend, renderer and driver. |
| S03 | P1 · Gap found (December 18, audit): A78 | XWayland readiness gating, stale display-lock recovery and child environment setup changed recently. Real-client probes now snapshot the parent socket before startup, tolerate stale `WAYLAND_DISPLAY` names, and set the isolated Wayland session identity variables. A unit regression verifies that outer `DISPLAY`/`WAYLAND_SOCKET` are removed and only the owned X display is restored after readiness. Display recovery now treats any live lock PID as occupied, preserves an active socket with a stale lock, and reclaims lockless dead sockets only after a connection probe; the exact X11 protocol suite still passes. The private display-path helper now has an adversarial matrix covering live PID locks, active listeners, stale locks, lockless dead sockets and malformed locks without touching `/tmp`. Server shutdown now clears focus/grabs, disconnects protocol clients, drops retained X11 surfaces, and validates the display lock plus `/proc` command line before terminating only its own private XWayland process; isolated Alacritty, Firefox and vkcube XWayland probes leave no private process behind. Generic client shutdown now excludes the owned XWayland client so Smithay receives one child-process disconnect boundary; the full 26-case nested suite passes without the prior teardown panic. Fresh native Alacritty and private-XWayland Firefox probes after the shared environment refactor also pass with clean teardown. Floor startup/runtime and private-XWayland failure diagnostics now use one bounded UTF-8-safe error boundary, and the protocol module no longer claims popup placement is unimplemented. | Audit failed startup and restart, inherited environment and display isolation. Verify terminals and desktop-entry launches use Livspeil's own Wayland/X display; keep Firefox's successful XWayland compositor acceptance separate from the untested Minecraft GL path. The combined real-client harness still has a repeated GPU-setup stall after one XWayland case and is tracked as a validation limitation, not an acceptance pass. |
| S04 | P2 · In progress | `livspeil_floor::common::configure_client_environment` owns the nested Floor/Live identity policy used by shell and argv launchers: `WAYLAND_DISPLAY`, `XDG_SESSION_TYPE`, `XDG_CURRENT_DESKTOP` and `XDG_SESSION_DESKTOP` are set, inherited `WAYLAND_SOCKET` and `DISPLAY` are removed, and only the private XWayland display is restored after readiness. Focused regressions cover both native Wayland and XWayland launch environments. Physical `--session` now has a Linux-only activation synchronizer that waits until the first DRM/KMS screen is accepted before publishing the owned Wayland/XWayland identity to the user D-Bus/systemd environment, updates `DISPLAY` only after XWayland readiness, and clears/restores the owned keys on exit. A failed output startup therefore never advertises a dead socket; nested mode never invokes it. | Add a real portal/service capability boundary without overwriting an outer nested session. Verify file pickers, notifications, screen sharing and service exit behavior; the synchronizer has unit coverage but needs a real user-bus acceptance run. |
| S09 | P2 · In progress | Launcher desktop-file parsing, subprocess ownership, defaults, release notifications and desk placement/fullscreen rules changed. Shell-backed spawns now pass an explicit `$0` (`sh -c -- <command>`), so a desktop entry or user command beginning with `-` cannot be parsed as a shell option; both Floor and nested Live paths have adversarial argument coverage. Recents now use a same-directory `create_new` staging file with bounded collision retries, `sync_all`, atomic rename and Unix parent-directory synchronization, so concurrent launchers and stale/symlinked staging names cannot share the old fixed `.toml.tmp` path and a successful rename is crash-durable; oversized recents files are rejected instead of being parsed from a truncated prefix, while public in-memory recents normalize empty and duplicate IDs. Desktop-file scanning follows valid file links but does not recurse through linked directories, keeping the bounded XDG scan inside its configured roots; the regression covers an attempted directory escape. Both shell and argv launch paths reap exited children before retaining new processes, preventing repeated `--spawn` or launcher use from accumulating zombies. Launch failures and queued-client startup failures now use one bounded command formatter, so hostile desktop entries cannot create unbounded diagnostic records. Regressions cover the legacy temp-file collision, oversized input, symlinked-directory escape, shell-child cleanup and UTF-8/argument-count command-log bounds. | Continue auditing malformed desktop entries/arguments, failed spawns, modal focus, fullscreen policy and user configuration. Preserve no implicit terminal startup and Alacritty preference. |

### F2 Rendering and frame pacing

| ID | Priority · state | Finding | Next / evidence |
|---|---|---|---|
| A41 | P2 · Open (December 12) | Games cannot ask for tearing (`wp_tearing_control_v1`), which KDE and Windows offer for the lowest latency. | Plan with F2's architecture; not served yet. |
| V05 | P1 · Open / investigate | Browser scaling/video/FPS are still failing in the owner's report. The isolated Firefox native-Wayland probe at `2fd5b22` loads a deterministic local animated page at 1132×744 logical content, makes 373 surface commits and reaches 188 host frames (179 GPU compositions; 589,672,384 GPU snapshot bytes; 10,486,848-byte peak retained texture storage) on the NVIDIA RTX 5070 Ti with no protocol errors or import refusals; this driver/device exposed no timestamp-query support. The isolated Firefox XWayland probe loads the same page at 1090×730 logical content and reaches 192 direct host frames from 192 imported commits and six GPU buffers, with no import refusals/protocol errors and clean teardown. The current fractional Firefox probe at `a0f8239` configures output scale 1.50, binds `wp_fractional_scale_manager_v1`, asserts the expected 1132×744 logical picture, reaches 184 host frames and 170 GPU compositions, and uses physical DMA-BUFs at least 1698×1116; it also has no protocol/import errors or retained buffers. The current fractional `ffplay` probe reports configured output scale 1.50, covers a real fractional scale and software-decoded RGB frame progress, but not hardware video decode or physical output presentation. A read-only `floor-tty --list` probe confirms `/dev/dri/card1` with `nvidia-drm`, DP-1 at 2560×1440/164.999 Hz, atomic/modifier support and compatible tiled scanout layouts; the current outer Wayland/Display environment correctly prevents taking DRM master. The exact Minecraft client now passes the nested native-Wayland OpenGL path; forced X11 reaches private XWayland but exposes a bundled client-stack OpenGL failure and later Vulkan frame-acquire timeout, while a minimal system SDL3 X11/GL probe passes. | Record revision, driver, mode, output scale, client backend and scenario. Validate browser scrolling, 30/60-fps local video, hardware-decoded video, fullscreen, popup menus and VT resume on the physical session; validate Minecraft's native path on the physical session and investigate the forced-X11 client-stack path separately. Repeat on NVIDIA and eventually Intel/AMD. |
| R09 | P1 · Holds by reading, unguarded in part (December 18, audit): an import test with ABGR and XBGR | GPU layers always used premultiplied alpha, but per-part opacity was not passed to the shader. XRGB's unused byte could be treated as alpha during composition. The layer uniform now carries opacity and forces alpha to 1 for opaque formats; fragment visibility is part of the pipeline contract. | CPU pixel coverage proves an opaque zero-alpha byte becomes alpha 255, and `n38_a_gpu_root_kept_with_a_gpu_child_is_snapshotted_before_release` now reads back a premultiplied half-alpha ARGB child over an opaque root (`[0, 128, 127, 255]` in BGRA order). RGBA/BGRA import and broader mixed-format coverage remain. |
| R11 | P1 · Gap found (December 18, audit): A77; the depth and tree limits are guarded (`n02b_t`, `n02b_u`) | Offset accumulation used plain `i32` addition; the explicit traversal stack prevented recursion overflow but did not bound node count or total work. Tree and popup snapshots now have a 4096-node budget and saturating coordinate accumulation, with structured truncation warnings. Smithay's remaining recursive effective-sync and callback/release paths are now guarded by an explicit 256-level commit ceiling and bounded iterative teardown walks; root, popup, grab and activation ownership lookups now have a finite 4096-node parent-chain budget. Floor now also accounts imported DMA-BUF objects with explicit 1 GiB global and 512 MiB per-client byte budgets, releases that accounting on buffer destruction or client disconnect, and emits `Forget` for dead-client imports. Detached frame validation now rejects malformed picture lengths/damage and zero or out-of-bounds DMA-BUF metadata before Live composition. | The Floor crate compiles with bounded traversal and resource work. `n02b_t_over_deep_surface_trees_are_rejected_before_recursive_traversal` builds a 300-level adversarial chain and verifies a fail-closed `wl_surface` protocol error before recursive sync lookup; `n02b_u_over_deep_tree_keeps_a_bounded_root_snapshot` verifies that a deep topology attached by a root-only commit keeps the client connected and emits only the valid root. Focused `GpuBudget` and detached-frame validation coverage prove fair resource admission and fail-closed metadata handling, and the 108-case server suite passes. Per-tree/render stress and real-seat recovery acceptance remain before verification. |
| A62 | Decided (December 17, D107) | A render failure in `draw_damage` (`session frame failed`) ends the session. The owner chose this: no drop-and-retry, no renderer rebuild (D107). | None. Revisit only if the seat shows failed frames that a retry would have survived. |
| A67 | P2 · Open (December 17) | The Floor offers `wl_compositor` version 5, so `wl_surface.preferred_buffer_scale` is never sent. A client without `wp_fractional_scale_v1` learns its scale from `wl_surface.enter`, which comes with its first content (A44): a window of smithay-client-toolkit's or GLFW's draws its first picture at scale 1 on a scaled output, then again at the right one. Found in A44's review, from the code; not seen on the seat. | Offer version 6 with the preferred scale. It obliges the Floor to tell every surface (popups, subsurfaces, layer surfaces, input-method popups, drag icons) when it is made and when the output changes, and to keep XWayland's at 1. Recheck N34, N39, N45 and N46. |
| A68 | P3 · Open (December 17) | mpv fullscreen on Wayland (T72) is always composed, also with `scanout = "on"`: 322 frames of Live's and no buffer of mpv's shown directly, where the same video on X11 (T70, T71) is shown directly for 278 and 279. F2.4. | Not looked into. |
| A71 | P3 · Open (December 17), after A64 | Each time a composed fullscreen app changes its picture (feh, T82), Live first shows the old picture once more, one refresh before the new one: the same image, so nothing is seen, but one full-screen GPU pass and one flip too many. Not with `scanout = "on"`. The window's title change is ruled out; whether it is new since December 14 is not known. | Log what asked for that draw (the UI, a picture or damage), then remove the cause. |

### F3 GPUs and drivers

| ID | Priority · state | Finding | Next / evidence |
|---|---|---|---|
| T04 | P1 · In progress | The session render-target path records explicit `VK_QUEUE_FAMILY_FOREIGN_EXT` acquire/release barriers in the isolated GPU-interop crate. The session submits acquire before rendering, release before `Present`, and keeps the wgpu resource tracker aligned across target reuse. Sampled client DMA-BUFs now use the same explicit lifecycle: transfer acquire/release surrounds compositor-owned snapshots, fragment acquire/release surrounds direct composition, and a failed handoff quarantines the buffer until device rebuild instead of risking reuse. The RTX 5070 Ti host integration suites pass for imported client buffers and linear/tiled scanout targets; unit coverage checks the exact stage/access/layout contract. Nested Live GPU fixtures now open the Vulkan-reported render node rather than assuming `renderD128`, so test coverage follows dynamically assigned DRM minors. Shared `dev_major`/`dev_minor` helpers now keep render-node and `floor-tty` device decoding on one audited `dev_t` implementation. Direct scanout remains a DRM-owned path and is not acquired for GPU sampling. `17adfa1` now carries each Vulkan layout's maximum dimensions through the Floor↔Live capability messages, filters session candidates against the selected mode, and rejects oversized client imports before ownership admission. | Validate external layout/ownership behavior with Vulkan validation where available, add AMD/Intel coverage and physical-seat acceptance, and keep unsupported multi-plane/auxiliary layouts fail-closed. |
| T05 | P2 · In progress | DMA-BUF feedback now advertises single-plane RGB plus feature-gated linear, non-disjoint two-plane NV12. Floor carries the complete plane vector through the protocol boundary; Live validates the shared DMA-BUF identity, imports NV12 through an isolated Vulkan path, samples luma/chroma through explicit plane views, and converts it into compositor-owned RGBA snapshots when retention or cropping requires a copy. Tiled, disjoint, higher-bit-depth, auxiliary and transformed layouts remain fail-closed. The NV12 integration probe is conditional: the current sandbox adapter is llvmpipe without the required external-memory/NV12 feature, and the NVIDIA host currently cannot allocate a linear NV12 GBM buffer, so no hardware NV12 acceptance is claimed. The current ignored `ffplay` Wayland probe verifies software-decoded RGB video through SDL at output scale 1.50 with 119 surface commits, 230 completed callbacks, 117 imported-buffer commits and 227 direct host frames; its XWayland counterpart reaches 225 direct host frames from 117 imported-buffer commits. | Validate an actual NV12 producer on NVIDIA, then add AMD/Intel coverage, color metadata, rotation and hardware-decoded video. Keep capability-derived feedback, fallback, plane-shape and ownership tests; do not advertise a format until its importer and compositor path are both available. |

### F5 Input and devices

| ID | Priority · state | Finding | Next / evidence |
|---|---|---|---|
| T01 | P1 · Holds by reading, unguarded (December 18, audit): a test that input is handled while a submission still runs | `session_host::run` called `device.poll(wait_indefinitely())` on the UI/input thread after each submitted frame. A slow GPU could stall input and serialize CPU/GPU progress. Completion callbacks now use a submission-triggered dedicated poller with bounded shutdown waits. Floor frame reports now expose p50/p95/p99 and max tail statistics. The session host now joins monotonic libinput event timestamps to later DRM vblank timestamps through a bounded pending ledger and percentile ring; pauses and output replacement clear events that cannot be presented, and future-dated events remain queued for the next vblank. Vblank sequence diagnostics now count forward DRM sequence gaps per screen epoch, handle counter wrap, ignore stale/out-of-order events, and report sequence-less synthetic events separately. The poller now retries bounded wait timeouts, but latches fatal poll failures and wgpu device-loss callbacks, wakes the host, and terminates the session with the first structured GPU failure. | The Live crate compiles with the non-blocking host path and bounded input-to-present telemetry. p50/p95/p99 input/frame latency and missed-vblank counts are measured and logged; GPU-loss propagation and fatal poll handling are covered by deterministic unit seams. VT epoch fault injection and real device-loss acceptance remain before verification. |
| S06 | P1 · In progress | Seat scaling, cursor-plane positioning, relative motion, keyboard layouts, shortcuts, wheel normalization and repeat changed. Live's pause boundary now mirrors a window-host focus loss: it ends active grabs, clears pointer hover, emits bounded newest-first releases for keys still held by the UI, and resets repeat/modifier state without duplicate notifications; focused adapter coverage passes for locked/confined pointer state, neutral synthetic-release modifiers and idempotent repeated pauses. | Input matrix across scales, non-US layouts, HiDPI, pointer lock, acceleration, VT changes and popup grabs. Compare rendered landmarks with client-reported pointer coordinates on a physical seat. |
| A47 | P1 · Fixed in code (December 18); seat check open | Owner, on the seat: the mouse wheel does nothing in Spotify; Firefox and the other apps the owner uses scroll. | Reproduced with Spotify itself (its login page, sealed off in a probe) and by T76, T77 and T83 once their client read the wheel as Chromium does. XWayland moves the pointer with one X11 device and turns the wheel with another; Chromium forgets the wheel's position at each change of device, so a click right after a motion scrolls nothing. The Floor caused a change before every click, in two ways: it passed on Live's repeated place of a still pointer as a motion, and it sent a move's place and its relative motion as two pointer frames. Now a still pointer sends no motion (N157), a move is one frame (N158; a confined pointer's too, N71), and a place kept from a window by a menu's grab or a drag is told again (N159). Not one of December 12's commits: both ways are in the code since December 3 and 5, so why the wheel once worked is not known. Spotify's page then got nine clicks of ten while the mouse moved. Seat check: the wheel in Spotify, with the pointer still and while moving; a game's mouse look. |
| A50 | P2 · Open (December 14) | With `scanout = "on"` (or a game, under `auto`), fullscreen XWayland apps shown as they are on the NVIDIA seat show other apps' content and empty areas (A48). Everything on Livspeil's side checked so far is right (board A48). Next, when games need it: a frame trace on the seat (F12.1) of which buffer each flip shows and whether XWayland wrote into it after its acquire point, and a check against Hyprland with `render:direct_scanout = 1` on the same machine. |

### F6 Windows, focus and menus

| ID | Priority · state | Finding | Next / evidence |
|---|---|---|---|
| A15 | P1 · Decided (D95: popups are a Stage layer, constrained to the Stage) | A menu can extend past its window, but Live composes a window's surface tree into a texture of the window's size and sends pointer input only while the pointer is over the window's content. The part of a menu outside the window is neither drawn nor clickable. The Floor constrains popups to the output (`popup_constraint_target`), so a context menu opened near a window's bottom or right edge can legitimately land partly outside it. | Options: (a) constrain popups to the window's visible rectangle (clipped to the output): clients flip or slide menus to fit, everything drawn is clickable, one small Floor change; a menu larger than its window is still cut. (b) Give popups their own scene element and input region outside the window: menus behave as on other desktops, but the Desk must draw and route input to an element that is not the window. Recommendation: (a) now, (b) when the Desk grows popup elements. |
| S05 | P1 · In progress | Popup tracking/grabs are part of the Floor protocol boundary and popups are emitted in painter order with the same complete frame as their toplevel. Popup origins now retain positioner-relative coordinates and are recomputed through bounded parent resolution, so moving an ancestor also moves nested descendants; malformed/cyclic parent graphs fail closed, popup admission is capped at the scene snapshot budget, and destroying a popup removes its tracked descendant subtree rather than leaving stale popup geometry. Live now sends each window's logical content origin to Floor; Floor applies Smithay's protocol-defined flip/slide/resize adjustments against the logical output before configuring a popup, and reconstrains nested descendants after parent movement. Pointer hit-testing now rebases popup offsets against the root window geometry, covering the previously observed browser menu/input failure in the protocol fixture. The adversarial server suite now also proves a mapped reactive popup is reconstrained when the output shrinks, preserving edge placement and keeping rendered and hit-tested geometry inside the new logical output. End-to-end clipping, popup subsurfaces, toolkit menus and physical edge constraints remain unverified. | Test GTK/Qt/browser menus extending beyond the parent, nested menus, grabs, keyboard dismissal and edge constraints. Verify popup rendering bounds and input remain aligned after nonzero CSD geometry, focus changes, resize, fullscreen and fractional-scale transitions. Coordinate with R07/T02/V06. |
| A02 | P2 · Open (SHM source-retention gap; no plain-resize withhold observed) | `Pictures::picture` retains the last SHM picture and its GPU-uploaded texture for callback-only and same-source `Keep` frames, so those frames no longer blank the window. But Floor's `Picture` is allocated at `view.crop` and its `SurfaceLayout` records that SHM pictures are already cropped. A geometry/viewport-only commit that changes the required crop without a new buffer therefore cannot derive pixels outside the last cropped picture. | Decided December 10 (work order item 5): one crop rule, not a Floor-side full-source cache. The Floor sends SHM pictures uncropped with their crop in `SurfaceLayout`, as it does for DMA-BUFs, and Live applies the crop for both; a state-only crop change becomes a `Keep` with a new layout. (The December 11 hand-off reopened the cache option; that reversed an owner decision and is withdrawn.) Keep the last good texture during the transition. N90 covers callback-only SHM control frames; the missing regression is a geometry-only SHM crop change with no new buffer. Seat evidence (December 10, `c69141d`): no withhold came from a plain resize. |
| R12 | P1 · Verified locally for GPU/metadata paths (SHM source gap A02; seat pending) | Geometry/viewport/scale-only commits now refresh persistent root/child origins without taking or releasing content. Surface frames carry source crop/logical/opacity metadata independently of content; retained GPU parts use full-source compositor snapshots so crop-only `Keep` updates remain safe. Unsupported non-normal transforms fail closed with `wl_surface.invalid_transform`. | Floor regressions cover no-buffer root viewport, child buffer-scale changes with root/child `Keep` parts, and transform rejection. Nested Live coverage verifies retained GPU crop/logical metadata updates. A02 remains specifically for a different crop from a previously cropped SHM picture; external/seat acceptance remains open. |

### F7 Session and resilience

| ID | Priority · state | Finding | Next / evidence |
|---|---|---|---|
| S01 | P0 · Gap found (December 18, audit): A73, and A64 slice 6 | Recent scanout ownership, retired screen generations, pause epochs, FB_DAMAGE_CLIPS and pacing fixes span Floor and Live. Fatal DRM events, failed VT reactivation and fatal event-loop dispatch errors now use one terminal recovery path: pause the current flip ledger, return waiting/shown frames, and emit one structured `Stopped` reason before ending the session loop. Terminal cleanup also pauses retired screen generations and returns their held scanout/client frames with the retired serial; ordinary shutdown and a closed message channel use the same ownership drain without inventing a fatal error. Retired-generation admission is bounded at four generations and fails closed through the same recovery path. The backend ignores duplicate terminal callbacks after stopping and deduplicates repeated libseat pause/activate callbacks with a bounded seat epoch and duplicate count; flip-ledger regressions cover shown, in-flight, queued and client-scanout frames plus late vblank/failure events. A rejected page flip returns only its failed frame, retries the newest queued frame, ignores duplicate late failure and preserves the modeset requirement after a failed modeset. A deterministic terminal-recovery regression now drives current and retired flip ledgers through fatal-output cleanup, verifies every held screen/client frame returns exactly once under its own serial, and proves late vblank/failure callbacks cannot revive ownership. The tty-feature session tests, 74 Floor library tests and clippy pass. The Alacritty panic in `~/.local/state/livspeil/session.log` is `range end index 256 out of range for slice of length 0`; the confirmed cause was an unbounded end index in Floor's presentation-callback vector drain. Fix `ccb94d9` drains only up to the number of callbacks available and adds empty/short-vector regressions. A cursor-plane `EPERM` is logged after libseat revocation; `d3baf14` (`fix(floor): handle cursor plane across seat handoff`) now makes seat activity authoritative and skips post-revocation DRM writes while retaining logical cursor state. Live now re-arms its hardware-cursor state on `Resumed`, causing the current pointer position to be sent again after Floor resets the kernel cursor plane; a focused regression covers hardware and software cursor paths. Runtime cursor/page-flip rejection now clears and retires the hardware plane before sending `CursorDisabled`, and Live switches to software cursor rendering instead of leaving a frozen hardware cursor or racing two pointers. On `Paused`, Live now ends an active pointer grab, sends protocol-side pointer leave to nested clients and clears pointer hover state exactly once before resume; it also synthesizes bounded newest-first key releases with a neutral modifier mask so nested clients cannot retain stale keyboard state. Focused session-input coverage verifies that boundary, host tests cover the surrounding pause/resume state machine and the serialized 26-case nested suite remains green. The latest full host-permission gate also passes the DMA-BUF admission and popup-lifecycle regressions. Physical cursor/VT visibility and the physical Hyprland handoff remain unverified. | Add backend-level fault injection for fatal DRM/session callbacks and hotplug/modeset transitions; the pure ownership seam now covers terminal cleanup, but production callback injection and physical verification are still required. Confirm Alacritty startup no longer triggers the callback-drain panic. On a physical VT, launch Alacritty, switch away and back repeatedly, and verify the session resumes with the cursor visible and positioned correctly, no stale/duplicate cursor, and rendering/input restored; record hardware, mode, revision and observed result. Exercise handoff to and from Hyprland on the physical seat. Physical cursor/VT and Hyprland handoff acceptance remain open. |
| R04 | P0 · Holds by reading, unguarded (December 18, audit): a test that holds the GPU completion back and sees no `SurfaceFrameDone` or `Release` before it | `cached_parts` retained imported DMA-BUF textures after `shown_frame_after_gpu` returned the frame and released its buffers. Later `Keep` frames could sample storage the client was allowed to reuse. Complete-frame DMA-BUF parts now snapshot into compositor-owned textures before the release callback. | The Live crate compiles with retained `Keep` frames sourcing snapshots. `n38` proves a retained 480×300 GPU root and 120×80 GPU child contribute both snapshot byte ranges before both client buffers are released, and its readback verifies the composition rather than only its counters; N106 (December 11) proves the snapshot holds when the client rewrites its released root buffer and then commits only a child. Disconnect is covered by `n05_c`/`n05_d`. Delayed GPU completion (a composition still running when the release is due) remains. |
| A51 | P0 · Architecture audited and S2 implemented (December 15), bounded output boundary integrated; worker split open | F7.5 cannot be satisfied by the current process layout: `Live`, `Nested`, the client routes/content store, Desk policy and the Shell views share `livspeil-live`; dropping the process drops the Floor server and app connections. The `FromFloor`/`ToFloor` boundary is reusable as an in-process ownership seam, but `FloorSender` is calloop-specific and the messages carry `OwnedFd`/`UnixStream`, so it is not a future wire protocol. `FromSession`/`ToSession` similarly isolate output-thread mechanics but do not isolate Core state. | The `livspeil-ui-compositor` crate provides the retained `Tree`, atomic `Change` batches, shared-theme motion, bounded departure/event state, `Presenter`, `ContentLedger`, `FrameTrace` and `OutputController`, a plain value with one owner, the session host today (A64). Composition, pointer and GPU resources remain on the host thread because `Pictures`/`Store` are not `Send`; the actual output-thread split, process split and seat acceptance remain open. |
| A57 | P2 · Fixed in code (December 17); no seat check needed (no behaviour change) | `session_host/mod.rs` was several owners in one file: input and vblank statistics, the GPU poller, state and its message handlers, the host loop with the draw, scanout and damage paths, the retained frame; `draw_damage` and `scan_out_directly` repeated begin, ready, submit and drop. | Done: pure moves, one commit each (`stats`, `gpu_poller`, `retained_frame`, `state/` with `messages` and `output`, `host/` with `presenter`, `messages`, `draw`, `scanout`, `damage`), then one `Host::submit_frame` (`host/submit.rs`) that `draw_damage` and `scan_out_directly` share; `scan_out_directly` is split into candidate, take, note and present steps. `session_host/mod.rs` is the entry (`run`, `Output`) and the module map. Evidence: the gate passes with an unchanged test count; the headless probes of `tests/presentation.rs` (ignored, so not in the gate) were run on the base and on the branch, one at a time, no display: T70, T71, T73, T74, T75, T76, T77, T78, T80, T81 pass on both; T72 fails on both the same way (mpv on Wayland, A44; 300 frames took -1 s); T79 (VS Code) not run. Part of F7.5's shell split. |
| A64 | P1 · In progress (December 17), before S4 | The session host's ownership, which A57's file split does not change. One frame's flight is recorded three times (presenter, `ContentLedger`, `FrameTrace`); A61 and much of A54 to A56 were these disagreeing. `State` mixes the output, input, cursor and diagnostics, so the output cannot move to its own thread (stage 3). Host errors are strings, so D97 and D107 cannot be told apart by type. Planning also found that a composed frame whose flip fails is lost until something else draws (by reading, not seen). | "A64 plan" below: seven slices. Slice 1 done: `State::submit_frame` (`state/submit.rs`), whose four exits are tested without a GPU (`state/tests/submit.rs`); finding (c) is pinned there as it is. Slice 2 done: the host ends only on a `SessionEnd` (`session_host/end.rs`); the books and the controller return no error, so `submit_frame` can only fail with a `GpuFailure` (D107, D97) and a dead Floor no longer replaces one (`a_dead_floor_does_not_hide_a_render_failure`); the pump also sees a Floor, and the loop a screen thread, that died without saying so (`OutputGone`, which nothing could reach before); a GPU poller whose thread died or whose lock is poisoned is a `GpuFailure`, and a failed frame ends on the device lost before it; the probes skip only on `NoGpu` (finding d). Slice 3 done: `OutputController` is a plain owned value (no lock, epochs or plans), `decide` cannot fail (time and refresh are bounded and counted), a scanout not taken composes under the same decision, and `State::restart_output` ends the flight and its books together on a pause, a resume and a new screen; this closes A54's follow-ups 1 and 4. Open, its own slice (3b): a frame the host sent before it read of a pause and the resume after it is flipped by the Floor, and its `Shown` ends the next flight on that target (`a_frame_the_floor_took_after_its_resume_still_ends_a_newer_flight` pins it; by a test, not seen on the seat). A flight number would not do: the Floor still holds the buffer when the new frame for it arrives and answers nothing (`NotLive` is only logged, `present_client` drops it), so the new flight would wait for the watchdog. The seat epoch does. |
| A73 | P0 · Open (December 18), with A64 slices 3b and 6 | Found by reading (audit, December 18), not reproduced. One refused modeset ends the session a second later, also when the next commit succeeds: `commit_failed` starts the one-second grace (`seat_loss.rs`), only a pause or an activation clears the suspicion, and `check_seat_loss` then gives up because the seat is active. Reached on the way back from a console switch, or when the first direct-scanout frame after it is refused. | A commit that succeeds clears the suspicion; a refusal on a seat that stays active is tried again a bounded number of times before the session ends. The failed flip no longer retires the hardware cursor for good, nor ends the session when clearing its plane fails. First test: a refused modeset, then a good one, then the grace ends: `Verdict::Wait`. |
| A74 | P1 · Open (December 18), after A73 (same files) | Found by reading (audit, December 18), not reproduced. The session never looks at the monitor again after it starts (`pick_output` runs once; the vblank is the only DRM event handled): a monitor switched off and on, or unplugged, can leave the screen dark until a console switch, and without a monitor at login no session starts. And a vblank that never comes freezes the screen, since `Flips.flipping` has no time limit. | A udev source that checks the connector and sets the mode again, with one monitor (several stay F4.2); a time limit for a flip. Seat check: switch the monitor off and on. |
| A75 | P1 · Open (December 18) | Found by reading (audit, December 18), not reproduced. Out of file descriptors, the next app to connect ends the session: `accept` fails, the error leaves calloop's loop, and Live ends on `SessionEnd::Floor`. The usual soft limit is 1024, nothing raises it, and `wl_shm` pools are not counted, so one client can reach it. | Raise the soft limit at start (children get the old one back); accept in a source that logs, backs off and goes on; bound the pools of a client. |
| A76 | P1 · Open (December 18); the owner decides whether D107 covers it | Found by reading (audit, December 18), not reproduced. Video memory full while the texture of one window is made ends the session by a panic: `pictures/compose.rs` calls `create_texture` with no error scope, and wgpu's default handler panics on the main thread. | Recommended: an out-of-memory scope around a client's textures; that window keeps its last picture and the session goes on. D107 stays for a frame of ours that the GPU fails to draw. |
| A77 | P1 · Open (December 18) | Found by reading (audit, December 18), not reproduced. The DMA-BUF budget (1 GiB in all, 512 MiB a client, all X11 apps being one client) fails silently: about 17 full-screen windows at 2560x1440, or 8 to 9 X11 ones, by arithmetic. A new app then has no window and a resized one keeps its old picture; only the log says so. | Limits from the GPU's memory, X11 charged per app, and the person is told when a window is refused. |
| A78 | P1 · Open (December 18) | Found by reading (audit, December 18), not reproduced. When XWayland dies, the session goes on but no X11 app starts until the next login: `xwayland_tried` stays true, Live is not told, and the launcher still hands out the dead display. Also, an X11 app that grabs the X server and keeps it, or a stopped XWayland, freezes every app: `state/x11/reader.rs` waits for replies on the Floor's thread without a time limit. | Tell Live, reset, start again with a bounded back-off; a time limit for the reader. Test: kill the private XWayland, then open an X11 window. |
| A43 | P2 · Implemented and merged (December 15, D98; seat pending) | The command layout had no safe boundary between a console session and a nested/window try, and Make duplicated the session-log path rule. | `wake` probes actual local display sockets instead of trusting stale variables, refuses SSH unless explicitly allowed, and exposes an explicit force escape hatch; `try` preserves command arguments and supports repeated `--spawn`; `logs`, `doctor`, `version` and bare status are headless. Session paths, numbering, retention and stderr ownership are shared by `livspeil-log`; log output makes terminal controls visible; Make routes through the CLI and keeps `session` and `nested` as compatibility aliases. Focused log/CLI/Live tests, API checks and strict clippy pass. `make check` reaches the existing Floor X11 tests but the sandbox denies Unix socket connect/bind with `EPERM`; no window, GPU, monitor, seat or physical-session verification was run. |
| A59 | P2 · Implemented (December 17); Inter subsetting still later | A43 and A45 leftovers: `doctor` reads a `vrr_capable` file kernels do not provide, so it always says "not reported" (its test writes the file itself), and it decides "a desktop is running" from the environment while `wake` probes the socket; `logs` passes bytes 0x80 to 0xff through, so a C1 control (U+009B, U+009D) reaches the terminal; the Noto Arabic and Georgian `OFL.txt` lost a trailing space in a commit about test artifacts, with the lock updated to match and no note, and `assets_lock.rs` only compares the files with the lock they were regenerated with; no test for a rollback to a release made before the fonts; logs are created 0644; `logs -f` prints no separator between sessions; `make nested SPAWN="a b"` now means one command. | An honest `doctor` (drop the line or read a real source; share the probe with `wake`); escape C1 and every control but newline and tab; restore the upstream bytes or note them, and check upstream hashes; the rollback test; mode 0600; subset Inter later. **Done:** `doctor` drops the invented `vrr_capable` line ("not probed"; this machine's `/sys/class/drm` has no such file) and shares one display probe with `wake` (`display.rs`: a socket the user owns, not a link, a relative name kept inside `XDG_RUNTIME_DIR`, a 200 ms deadline where a full backlog counts as live; tested with a real socket, a planted file, a link, a `..` name and a full backlog; a root-owned X socket counts as not live); `logs` decodes lossily and shows C0, DEL and C1 controls (`terminal_text.rs`, tests for C1, bidi overrides and isolates, split multi-byte and invalid UTF-8), prints a separator when `-f` meets a new session (also across a gap in `latest`), `logs -f --help` prints help; session logs are created 0600 in a 0700 directory, `latest.log` is replaced by a rename and stray staging links are removed; all nine licences changed by b64effb are back to the published bytes (checked against the release archives and the pinned raw files) and `assets.lock` now records `upstream-sha256`, which `assets_lock.rs` requires to equal the file hash; a test rolls back to a release without fonts (link dangles, nothing lost, coming forward restores it) and `rollback` prints a note; `SPAWN="a b"` is documented as one command. **Not verified:** on the seat. |

### F9 Settings

| ID | Priority · state | Finding | Next / evidence |
|---|---|---|---|

### F10 Updates and releases

| ID | Priority · state | Finding | Next / evidence |
|---|---|---|---|
| S08 | P1 · In progress | Release code now requires a clean HEAD (and until D108 a tag), validates manifests and durably publishes artifacts/current links. Per-operation staging/metadata names are isolated by process and nonce; same-ID install races are reported as `Exists` without leaving staging state; an advisory store lock serializes cross-process publication of `current`, `newest` and `skipped`; concurrent install/switch coverage is in the release suite. Atomic metadata writes now refuse pre-existing directories/symlinks before release publication, preserve parent-path errors, and have adversarial substitution coverage. `livspeil release` now prints the exact commit for each running Live manifest, or reports a missing manifest explicitly. Command-link decisions are serialized under the store lock, and dead-PID staging directories are reclaimed conservatively while live-PID staging is retained. An exact newest release with incomplete `newest`, `current` or command-link publication can now be resumed safely on retry; rollback records a durable `from → to` intent before switching `current`, and reconciles an already-committed switch before allowing another rollback. The `r08d` regression covers the post-rename retry state. A permission-injected command-link failure after the release directory rename now has a regression proving the exact install can resume after recovery. The `r08e` regression injects a directory-sync failure after the `current` rename and proves the next invocation reconciles the durable intent without a second rollback. | Retain those guarantees. The release suite now covers directory-sync failure recovery; no automatic tagging/publishing as part of this audit. |
| A72 | P3 · Open (December 17), after A70 | Three leftovers from A70's review, found by reading. (a) Going back can land on a candidate that the owner left with `rollback` instead of `reject`, since it was started. (b) The refusal to reject a release that has its tag does not say which repository holds the tag, and advises deleting it, against D108's rule. (c) `approve` looks for the tag in one repository only, so a second clone could make the same tag on another commit. | (a) Used means approved, or started and not passed over; never pass over an approved one. (b) Name the checkout; point to `approve` only. (c) Check every reachable repository (`Checkout::holding`). A failing test first for each. |

### F12 Observability

| ID | Priority · state | Finding | Next / evidence |
|---|---|---|---|
| A46 | P2 · Fixed in code (December 18); seat check open | The Debug mode's Floor report listed windows that were not open. Two kinds, both X11. **Stale in fact:** a destroyed X11 window never left the Floor. `x11_index` compared Smithay's `X11Surface`s, which are never equal once the window is destroyed, so the destroy event found nothing and the `Window` stayed until the session ended, for every X11 window, menu and tooltip of the session (X06: 20 opened and destroyed, 20 left). The earlier reading of this row, that they stay only until the app destroys them, was wrong. **Helpers:** windows an X11 app makes and never maps (the saves of December 11 to 13 have 1 to 11 X11 windows not mapped, beside 1 to 3 that are; which were helpers and which were stale cannot be told from them). | Fixed: the X11 id says which window it is; the report's windows are those that are open, and the X11 ones their app does not show follow in a section of their own, one row each with class, process, size, place and anything still held. X05, X06. Shown through real XWayland (N160): a window leaves once, destroyed while open, unmapped or withdrawn first, or hidden and shown again; a new window with the same X11 id at once is a window of its own; destroyed while Live has its picture, nothing is kept or charged once the picture is back. A destroyed window that had the keyboard also gives it up, as a Wayland one does. Seat: after X11 apps were used and closed, the section holds only what running apps keep. |
| A66 | P1 · Shelved (owner, December 18): stability of the compositor and the window manager first. Built on `track/a66-debug` (`275de0e`), not reviewed, full gate not finished | Owner, on the seat (v0.1.1): after the Debug mode has been open for a while the desktop performs very badly, frames dropped; the bottom line reads an interval of p50 12 ms, p99 50 ms against a budget of 6.1 ms, with the Floor report open. The mode draws at every refresh while open (`tick` in `mode/mod.rs` keeps its animation going), so there the interval does say frames are late. The owner's two saves of December 13, same screen: p50 6.8 and 6.1 ms, p99 11.9 and 7.5 ms, no missed vblank. A caution: agents' builds and GPU probes may have been running on the machine at the time. Suspects, from the code, none measured: `Rows` (`mode/debug.rs`) builds every row of the report on each change (132 and 138 Floor rows in those saves, 226 Log rows, 2048 at most) although the widgets have `VirtualList`; the timeline rebuilds up to two elements for each of 600 frames four times a second, and fills in the first seconds; stage 2 changed the frame path since. What grows later than that is not known. | First the numbers: a save from the Debug mode while it is slow (each frame's work and compose time), and a headless run of the open mode over minutes that records work per frame, here and at `6b62d28`. Then the cause. In any case: the rows on `VirtualList` (selection, roles and scroll place kept; a test that the rows built do not grow with the report), the timeline drawn without an element for each frame, and the line showing work against the budget beside the interval. |
| A42 | P1 · In progress (December 15) | There is no single trace of a window's frames from the app's commit through the Floor and Live to the vblank, with the path each took (composed or direct, fixed or variable refresh) and why. Without it a stutter or a flicker can only be described, not shown (F12 deliverable). | Headless `Presenter`, `ContentLedger` and `FrameTrace` define the deterministic decision, exact content identity and bounded commit-to-output lifecycle with hostile-input tests. The session host consumes the exact `FrameTrace` identity alongside `ContentLedger` for composed/direct readiness, submission, output `Shown`, replacement, release/refusal and reset; Presenter now owns runtime timing, route and VRR policy, and stale screen events cannot release a reused target. Deterministic real Wayland socket acceptance now covers valid timing/sequence/refresh with Vsync and ZeroCopy flags, exact-generation discard, future-generation plus duplicate/unknown ordering, and missing timing for the opt-in `wp_presentation` feedback path. The trace remains internal rather than a separate wire protocol; physical output/driver and real-client/seat acceptance remain open, production session/nested advertisement stays disabled, and `commit-timing-v1` is out of scope. |
| A27 | P1 · Prototype (seat look and feel pending) | Owner's direction (December 11): the debugger is a mode, like Live, not a layer drawn over it. Entering it does not stack a second surface: the desktop itself shrinks (like an overview opening) and the debugger's panels take the space freed on the top and right. The same mode transition is the one Dream Mode will use later. | Plan first (`livspeil:plan`): the mode model shared by Live, Debug and later Dream (who owns the desktop's scene, how the shrunken desktop keeps live input and pictures), the transition, what the panels show (only facts Live already owns: `Counts`, window and part state, the session log's events), its cost when closed (none) and when open, then a prototype. Prototype (December 11): `mode.rs` (`Mode`, `stage`, `ModeView`, `HostFacts`), mod+Shift+D, the top panel (output, workspace, window count) and the side panel (windows; the picture store's counters in nested and session Live), `Transition::Settled` in ui-core. Found and fixed on the way: title-bar and resize drags used screen distances, so a window under any desktop transform did not follow the pointer; they now map through the desktop element (`DesktopDrag`). Tests: j54, j55, `stage` unit tests, the settled-spring test. |
| A28 | P0 · Built (slices a to j); seat verification and the follow-ups below | Owner's rule: build Livspeil's debugging tool completely now, a full suite, so every part of the codebase can be investigated with it step by step as work continues, instead of adding ad hoc traces per bug. | The Debug mode (A27) is its home. Plan it (`livspeil:plan`, research how existing inspectors and compositor debug tools do it, judge, fit) as one evidence model with an inspector per subsystem: Floor protocol objects (clients, surfaces, roles, buffers, popups, grabs, sync points), Live's pictures (each window's parts, sources, crops, textures, what was composed and why), the scene and damage (what is drawn where, what changed), input (where the pointer and keys went and who took them), Desk policy (layout, rules, places), output and timing (frames, presentation, scanout), the session log (structured events, filterable), and later the kernel graph and Dream. Rules: zero cost while closed; bounded memory; facts are read from their owners on demand, never kept as a second copy; selecting a window highlights it on the shrunk desktop; snapshots can be frozen and saved for a bug report. Slices a and b (December 11): the `livspeil-inspect` crate (headless, no dependencies: `Inspection`, `Row`, `Subject`, `Inspect`, `Inspector`; bounded rows, depth and text, client text escaped), Desk's inspector (output, area, focus, places, each workspace and its windows), and the Debug panel drawing any inspection (Desk's and the host's picture counters). Slice c: the renderer answers the Debug mode's ask at its next frame (`PicturesReport`, one flag read per frame): each window's desktop surface, generation, size, tree or single surface, waiting frame and each composed part's place, crop, logical size and source; `Pictures` keeps each window's last composed parts (allocation reused), which replaces the debug-only part trace's state. Test N109. Slice d: `ToFloor::Inspect` / `FromFloor::Inspection`; the Floor answers on its thread with the output, seat (focus, pointer, popup grab, constraint, drag), memory held per client, buffers in flight, XWayland, and each window's shell, client, configure handshake, content ledger per part and popups. Live's `FloorReport` keeps one ask in flight and shows the latest answer; `Modes::add` takes titled sources (Pictures, Floor). Subjects split into `Surface` (Desk) and `Window` (the Floor's id). Test N110. The rest of slice a: the side panel is tabbed (Desktop, then each host source; `Tabs` bound to a model) and scrolls; only the visible tab is asked, and the panels re-render only when its answer changed; a row about a subject is selected by a click and the selection goes when the tab changes or the subject leaves the answer; a silent Floor is marked "no answer" after a second; pressing the panels leaves keyboard focus with the desktop (it had stranded focus on the widget root, cutting off every desktop key, shift-d included); the shrunk desktop has rounded corners and a hairline edge. Tests j56, `floor_report` and `mode::debug` units, golden `debug-mode`. Not yet: rows are not virtualized (up to 2,048 elements, rebuilt only on change), no keyboard navigation in the panels. Slice e, first part: the selected subject is outlined on the shrunk desktop in the focus-ring colour, under the desktop's transform and out of the pointer's way: a desk surface by its frame (its corners from `frame::frame_radius`), a Floor window or part through the host's `Locate` (the pictures know each window's desk surface and each part's place in its content, from `live::content_rect`, the rule configures already used). The composed-parts record moved from the renderer to the store and is written for the CPU path too (it was GPU only), which removed the inspector's fallback to `frame_layouts`. Tests j57, N109 (the menu part located), golden `debug-mode-selected`. Slice h: `log_ring`, a tracing layer beside the session log's writer (each with its own filter now) keeps the last 512 events from every thread, the Floor's included: INFO and above always, DEBUG from Livspeil's crates only while the Debug mode is open (`Modes::on_debug`; its filter is asked per event, never cached), each line cut to 400 characters; the Log tab shows them newest first with UTC time, level and module. With it A22's part and picture trace reads on the seat without restarting at debug level. Tests: `log_ring` units, j54 (the hook). Next: the damage overlay and the switches together (j: the host draws the overlay after damage is computed and adds the last overlay to the next damage), input (f), timing (g). Slice i: Freeze (top panel) stops the refresh of the visible report until Resume or the mode closes; Save writes every report (the visible one as shown when frozen) and the recent log in full to `$XDG_STATE_HOME/livspeil/debug/<UUIDv7>.toml`, whole or not at all (`state_file::write_atomically`), off the UI thread, keeping the newest 50 saves and leaving other files alone; `mode::save::load` reads one back with a typed error. Tests: `mode::save` units (round trip, pruning, a non-save refused), j58 (freeze), goldens `debug-mode*` (the buttons). Not yet: a viewer for saves in the panel. Slice f: a built-in Input tab after Desktop: the pointer and its hold, the element keys go to, the focus ring, Desk's focused window, and the last 32 key, button and scroll events seen by the mode's root on their way down while the panels are up (moves counted; forgotten when the mode closes). Typing stays private: a character or Space without a modifier other than Shift is recorded as "a character". The refresh and Save share one rule for a tab's report (`debug::ask`). Tests: `mode::input` unit, j59 (a click and a hidden character), goldens `debug-mode*` (the tab). Slice g: on the seat a Timing tab reads the frame and presentation facts the session host keeps (and logs at exit): frames drawn, refresh interval, direct scanout, variable refresh, the frame in flight, vblanks shown and missed, the presentation ledger, input-to-present percentiles; answered at the host's next frame through `mode::HostReport`, the one asked-and-answered slot, which the Pictures report now uses too (the store's two ad hoc fields went). `session_host.rs` (1,742 lines) became `session_host/` with `timing.rs` beside it. Tests: `HostReport` and `session_host::timing` units. Slice j: `mode::Switches`: a host offers the switches it implements and the panel shows those as toggles; each change is logged and every switch turns off when the mode closes. Live offers Slow motion (the app's motion speed at a fifth, given back unless the motion configuration changed meanwhile); the seat offers No scanout (always compose; variable refresh still follows what covers the screen) and Show damage (each frame's damage tinted neutral on top, from the desktop's own scene so it never feeds itself; last frame's tint is in the next damage, which also erases it when off; the quads are appended and truncated like the HUD's, nothing copied; `session_host/overlay.rs`). Tests: `switches` and `overlay` units, j60, goldens `debug-mode*`. Follow-ups: opaque-region overlay, a viewer for saves, keyboard navigation and virtualized rows in the panels, Debug's extents (D95 question 2). Not verified on the seat: every tab's content, the switches' effect on a real screen, legibility. |
| A29 | P1 · In progress (slices 1 to 3 and 7a to 7c built, 1 seen on the seat; overlays and grids next) | Owner (December 12): in the Debug mode the uniform shrink of the stage left a band at the top as tall as the screen's shape made it, wasted space; the owner wants the desktop on a canvas instead, zoomed and panned freely, an emulated screen of any resolution, resizable panels, and a bottom panel for the tools that show time. | The design and slices are in "A29 plan" below; D95 question 2 is answered by it (`specs/desktop-layers.md`, section 3a). Slice 1: `mode/canvas.rs` (`Framing::{Fit, Free}` on `livspeil-ui-layout::Canvas`, the pan limit, 100%, the element transform; units), the side panel in a `DockView` under a 56 px header, the stage clipped to the canvas through a wrapper that keeps screen coordinates, mod+scroll, scroll and drag outside the frame, mod+0, mod+equal and mod+minus (now desktop keys, never passed to a client), Fit and 100% in the header; the canvas zoom rule shared with the node canvas (`livspeil_ui_widgets::scroll_zoom`). Deleted: `mode::stage`, `Stage`, `DEBUG_SIDE`, `MIN_SCALE` and the bottom-left anchoring. Tests: j54, j55 and j61 (zoom about the pointer, plain scroll left to the desktop, pans, Fit, a splitter drag refits, reopening fits), goldens `debug-mode*`. Slice 2: `mode/timeline.rs`: `Timeline`, a bounded record (600 frames) filled only while the mode is open and held still by Freeze; the seat's session host claims it and marks each frame (interval from the frame scheduler, work on the UI thread, composed, scanned out or kept, damaged share, vblanks missed), elsewhere the mode's tick marks the interval. The bottom panel (`DockView`, 160 px, resizable) shows a summary line and the last 300 frames as bars against the budget line. Cost: open, about 300 elements rebuilt four times a second (about 2 ms each in a debug build); a plot primitive in ui-core (many quads from one element) is the better shape and the event lanes (slice 5) will want it. Tests: timeline units, j62, j54 against the bottom panel, goldens. Slice 3: `screen.rs`, the one rule for the desktop's screen (`screen(emulated, viewport, scale)`: logical size and scale, the real screen's unless emulated; bounded: 320 to 7680 px a side, scale 0.5 to 4), held by `Live` (`set_emulated`); Desk's output (`DesktopView`), the scale the Floor gives its clients (`nested::pump`) and the frame on the canvas read it. The header has Resolution (presets) and Scale selects; closing the mode gives the real screen back. The custom size and the monitor's own modes (slice 4) are next to it in the toolbar. Tests: `screen` units, j63 (portrait 1080 x 1920, then 2x: Desk's output 540 x 960, the frame's shape, the header, closing restores). Slice 7a: `mode/viewport.rs`, the viewport bar (36 px, above the canvas) with Pick, Lock input and Lock view, the Resolution and Scale selects and the zoom, Fit and 100% (moved from the header, now 40 px). The options act in the canvas's input filter (`gestures`, `locked_keys`) and turn off on close. ui-core: a press stopped in the capture phase is claimed by the element that stopped it, so nothing below it is pressed, dragged or clicked by it (before, the drag and click targets were chosen regardless); nothing else stopped presses in capture. The options are icon toggles (the owner's rule: the outline `basic/` icon off; the filled one on a lighter pill on; `IconButton::toggled_icon`), with their labels as tooltips: Pick `bx-cursor-click`, Lock input `bx-lock`, Lock view `bx-pin`. The whole Boxicons core set (npm `@boxicons/core` 3.0.0, MIT, 4,063 SVGs in `basic`, `filled`, `brands`) is vendored byte-for-byte in `assets/icons/boxicons-core` with its license, so no icon needs vendoring again; only registered names are embedded. The icon parser now reads that package's forms (a 24 by 24 size instead of a viewBox, header attributes, `class` without a stylesheet); every file parses but `brands/bx-github` and `brands/bx-whatsapp` (even-odd fills), which a test lists. Then the single source (the owner's call): the 49 icons of the website's 3.0.8 set (CC BY 4.0, `assets/icons/boxicons/`) were deleted and every use renamed to the core set's `filled/bx-...`; one naming scheme, style in the name (`basic/`, `filled/`, `brands/`). 34 of the 49 have different path text in the core set; every golden that draws them (gallery, menus, popovers, Live's frames, launcher, notices) stayed within tolerance, so they draw the same; only the icon contact sheets changed (their labels). Slice 7b: Lock layout and Lock desktop keys, Live's locks, enforced where the rules live. Desk owns the layout lock: `Desktop::set_layout_locked`, and `command` refuses every person's command that `Command::changes_layout` names (an exhaustive match, no wildcard: a new command must say) with `Refused::LayoutLocked`; clients' own requests still apply. Frames do not start a drag or resize while locked (`frame::movable`). The key lock is a Live flag read by the desktop's key routing: `keys::is_live_key` takes Live's keys only if unlocked or the Debug mode's own (`keys::is_debug_action`, also used by Lock input), and a locked desktop key is stopped even when no client takes it, so its action never runs. Closing the mode unlocks both. Icons `bx-layout` and `bx-keyboard`. Tests: desk d10 (refused, nothing moved, focus and a client's size request still apply), j65 (drag and mod+F held by the layout lock; mod+F passed on, Debug zoom and leaving still work under the key lock; unlocked after leaving; it fails with the key lock broken). Slice 7c: window drawing. `drawing.rs`: one `Drawing` model (windows in full, content only, outlines, or hidden; labels on or off), created with the desktop and read by every window view, which draws itself as it says on the frame's layer (so moves and fades still animate); clients are never told, Desk is unchanged. The viewport bar's four radio toggles (`bx-window`, `bx-image`, `bx-border-outer`, `bx-eye-slash`) and a labels toggle (`bx-tag`) keep the choice between openings and apply it only while the mode is open; closing draws everything in full. Outlines draw the window, its title bar and its picture as hairline rectangles with a label (name and surface id); popups are not drawn yet as their own rectangles. Not built: the Scene and per-layer toggles, which wait for the D95 split (Live draws no Scene yet and the layers are not separate). Tests: j66 (each drawing, labels, the desktop unchanged, full again on close, remembered on reopening), goldens `debug-outlines` and `debug-content-labelled`. Tests: ui-core `a_press_stopped_in_capture_neither_clicks_nor_drags_below`, j64 (Pick selects without closing or moving, Lock input holds a drag and mod+F, Lock view holds mod+scroll, closing clears), j54 against the bar, goldens. |
| A30 | P1 · Planned (approved December 12) | Owner: the logs should be a standard structured format (JSON, as Loki takes it), and the logging one system-wide, reusable tool, simple and clean. Today the session file mixes Live's text lines, the Floor's and whatever apps and libraries print to the inherited stderr. | D96; the plan is "A30 plan" below. |
| A33 | P1 · In progress (December 11) | The Debug mode's layout as cards on a ground (owner, December 11, after Affinity's layout): a Shell mode bar across the top (the D95 top slot, claimed by Debug now and Dream later: a segmented Live · Debug · Dream switch, Dream disabled; the context; Slow motion, Freeze, Save), fixed height, not resizable; under it the stage and the right and bottom panes as rounded cards on black, 8 px apart, each on the new `Material::Pane` (opaque, no backdrop, the menus' rim; owner chose the rim). The gaps are the splitters: a hovered gap fills faintly, a dragged one shows a grip; whether a side resizes is the mode's (`DockSide::resizable`, `DockView::fixed`; Debug: right and bottom). The stage card holds the viewport bar on top and a status strip at the bottom (zoom, the pointer in desk coordinates, the window under it); one geometry function places the shell, cards, bar, canvas and strip for both drawing and input (today three copies: the header, `canvas::area` and the dock). The timeline becomes a `FrameGraph` widget drawn from one element (not 900), filling the pane's width and height (owner: bars took half the width and overlapped the pane's top). Components for later: a vertical tool rail, collapsible property sections, a navigator, steppers. Slices: (1) dock gaps, cards, fixed sides [done]; (2, 3) the Shell mode bar (`mode/shell.rs`, `SegmentedControl::segment_disabled` for Dream), the stage card, one geometry (`mode/frame.rs`: shell, body, stage, bar, canvas, status; `canvas::area` reads it, `DEBUG_TOP` deleted), the status strip (`mode/status.rs`: the pointer in desk pixels and the window under it, redrawn only when that changes), the canvas a darker well in the card [done, j67]; (4) the timeline fills its panel [done, j68]: one slot a frame across the plot's width (the whole record, newest at the right), heights as shares of the plot, which grows with the panel (least 24 px) instead of a fixed 96 px; two elements a bar at most (was three); without gaps, bars read as an area chart; a ui-core primitive that draws many quads from one element (for this plot, sparklines, histograms) is the follow-up; (4b) the mode change as one motion (owner: the panels close toward their sides while the stage grows, in step) [done, j69]: built into the kit, not the mode (owner: Livspeil builds a full GUI kit, Debug is one user): `DockView` presence (`set_present`, `absent`, `presence`, `shown_dock`, `shown_margin`, `margin`, `center_card`) closes every panel toward its edge, the gaps, the margin and the center card's corners on one spring (large, without overshoot; instant under Reduce Motion), stepped at the frame's start so every view in a frame reads the same value; the layout model's gap never exceeds its panel (`gap.min(size)`, the widget's rule). The Debug mode reads it: `frame` places the mode bar, the margins, the viewport bar and the status strip by presence, and the desktop's frame moves between the screen and its settled place by the same presence, so it never leaves the canvas; a key mid-way turns it around from where it is. (5) docs (the D95 spec, `docs/widgets.md`). Not verified on the seat: the feel of the gaps, the material on the real screen. |

### L1 The UI kit: design critique (M1.13, deferred by D66)

Ranked findings from the gallery's goldens on December 3, before D84's neutral colours and the Boxicons set; re-check each before working on it. Effort: S up to half a day, M one or two days, L more. Details: `git show aa993b4:docs/design-critique.md`.

| ID | Effort | Finding |
|---|---|---|
| U01 | L to decide, S to change | The dark surface ladder is crushed into black; decide it before tuning spacing or contrast (U05, U07, U11). |
| U02 | S | The select's chevron is a missing glyph. |
| U03 | M | Rounded frames have square contents (node canvas, dock, menus). |
| U04 | S | The decorative backdrop looks like a rendering fault. |
| U05 | M | Everything is a card with a faint capital heading. |
| U06 | M | Grid and alignment: stretched, uneven, mostly empty pages. |
| U07 | M | Light theme contrast and depth. |
| U08 | M | The toolbar competes with the page. |
| U09 | M | Number fields read as broken selections. |
| U10 | S | Control spacing and widths have no system. |
| U11 | S | Field and track edges are nearly invisible. |
| U12 | S to M | Right-to-left text is left aligned. |
| U13 | L | Small windows (700 by 500, narrow tiles) are not designed for. |
| U14 | S | Ink has no legibility treatment. |
| U15 | S each | Smaller points: type-scale labels off the baseline, cramped rows, and others. |
| A45 | M · Built (December 15, D99), seat check open | The type families of D99 are vendored and the UI draws in them: Cal Sans UI (the file's family is `Cal Sans Text UI`) for interface and body, Cal Sans for headings (dialog and page titles), Geist Mono, Fraunces and Caveat as the monospace, serif and cursive generics; Inter draws Cyrillic, whole Greek runs and the key symbols, Noto Georgian and Arabic. A release carries `share/fonts/` and links `$XDG_DATA_HOME/fonts/livspeil` to the current one's. | Evidence: `livspeil-ui-text` `tests/families.rs` (face per script, optical size, generics, every family loads by name) and `tests/assets_lock.rs` (files match upstream hashes); `livspeil-release` `fonts.rs` tests; text, widget, Live and Dream goldens regenerated and looked at. Post-rebase validation passes the 27 release tests, text/font tests, UI-shot goldens, widget/gallery suites and strict clippy. Cal Sans UI and Cal Sans compiled in add 1.63 MB, Geist Mono 0.35 MB, to each UI program. Open: the owner looks at it on the seat (text sizes and the tighter line boxes, at their scale), and at `fc-list` after `make release`; the OS image's `/usr/share/fonts/livspeil/` comes with the image (F13), which does not exist yet; `monospace` for other apps still follows their own font settings. |
| A49 | M · Implemented and merged (December 15, D103), seat not verified | Built-in `livspeil-ui-theme` profiles are bounded timed curves held as `Style`; custom profile entries still produce analytic springs. `MotionConfig::resolve_settled` is the no-overshoot policy boundary, ordinary `Element::transition` uses it, and explicit `Transition::Motion` retains configured release damping. | Evidence: theme config tests prove every built-in class resolves to a bounded curve, custom springs remain supported, and settled resolution clamps only the settled path; core animation tests prove default bounds, explicit spring overshoot and release/settled separation; dock, scroll and theme suites pass on merged `main`. No live window, pointer device or physical-seat run was performed. |
| A58 | M · Open (December 17, cold review) | Motion: D106's `interrupt` is built in the theme and the scene tree (December 17, headless: `interrupt` and `[changes.<kind>]` in `motion.toml` with the stated precedence, `MotionConfig::resolve_interrupt`, `apply` asks it, `How::Grab` always continues; `ChangeKind` moved to the theme), but not wired to Live: Live finishes a switch by its own legacy path (`Switch::finish`, `view.rs` about 570) and ignores the setting, so `continue` there needs the workspaces on the tree (S6); Live's windows still run a spring adapter that turns every curve profile into a spring and uses the large class for every kind (`livspeil-live/src/motion.rs` about 145), so DESIGN.md's rule about springs holds in the theme and core but not yet in Live, and S7 is done only there; the scroller does not guard a NaN or negative `dt` in momentum (it can animate for ever) and integrates momentum with Euler steps. | S3 (`interrupt` per kind, its precedence, the grab), then S5 and S6 (windows and workspaces on the tree, delete the adapter and `Switch`); clamp `dt`; the exact momentum integral. Also (A53 review): residual scene costs: journal clones copy child lists, `remove_departed` builds a subtree Vec per departing root per tick, frozen nodes stay in `active`. REFACTOR: `How::Grab` duplicates the `Animate` fields (consider a `source` enum when stage 5 puts it on a protocol, which will also need a capability or gesture id so a client cannot Grab nodes it never grabbed); `ChangeKind` is not `#[non_exhaustive]`. |

## Seat checks waiting for the owner

Rows of [`test-plan.md`](test-plan.md) and board rows that only the seat can close:

- Stage 2 of the desktop architecture (F2, with A54 to A56 and A60; its first seat run ended in A61 and A63): done December 17 on v0.1.1 for Minecraft, Firefox and Spotify fullscreen, and feh once the monitor's FreeSync was on (A65); left: a video in mpv (A44). Also A43 (`wake` and `doctor` work, December 17; left: `try`, bare `livspeil`), A45 (the new type, line spacing, `fc-list` after `make release`) and A49 (how the default motion feels).
- M39 to M41, the picture path (D90): CPU use while typing in foot, resizing alacritty fast, a monitor at scale 1.5 (optional).
- M42 to M44, GPU apps (D91): alacritty's CPU use in `top`, `vkcube --wsi wayland` naming the NVIDIA GPU, `gtk4-demo` drawing on the GPU and resizing.
- M45 to M47, the launcher (S1): launching foot and alacritty, typing fast, recents after a restart.
- M48 to M51, input between apps (N3): copy and paste, and middle-click paste, between apps; Minecraft's mouse look; an app going fullscreen and back.
- The run that closes V02 and V05 records, from the session log: the Vulkan adapter, render node, driver, mode, scale and the import and composition counters; Firefox video and frame rate with `RUST_LOG=info,livspeil_floor=debug,livspeil_live=debug`; a VT handoff to and from another desktop; forced-X11 Minecraft (S02).

## Plans being carried out

### F2 plan: presentation (proposed December 12)

The design is `specs/floor.md`, part 6 (invariants 1 to 6). Each slice is
planned to the `livspeil:plan` bar: its failing test first, the gate, and
what it makes obsolete deleted in the same slice.

1. **The harness and the failing tests** (done December 13). A
   headless session host with a fake output (a vblank clock, flips,
   `Shown` and `Free`) runs the real host loop with the real Floor and
   pictures. Tests: (a) a fullscreen X11 Vulkan client (`vkcube --wsi
   xcb` under the private XWayland) and the Wayland test client draw N
   frames in N refreshes with no input (F2.1, A40); (b) callback-only
   commits keep direct scanout (F2.4, A38); (c) clients at 30, 60 and 144
   fps have every frame presented at the refresh after it (F2.1); (d) a
   superseded frame is reported discarded, not answered as shown. (a) is
   expected to fail, and how it fails names A40's cause.
   As built: the headless screen is `session_host::Output::Headless`
   (`livspeil_floor::session::HeadlessOptions`), the probes T70 to T73
   with mpv (vkcube has no fullscreen; the test client draws once). (a)
   failed as expected and named another cause, fixed in this slice
   (finding 8); T72, the Wayland case, passes since A44. (b) for a video is
   T73 and passes; feh's callback-only commits, (c) and (d) need the
   frame trace to measure and come with slice 2. Finding 9 goes to
   slice 3.
2. **Callbacks from the refresh** (invariant 1): Live sends `Presented`
   once per refresh; the Floor answers every visible window's callbacks
   from it and hidden ones at most once a second. `Repainted` and the
   answers on frame returns go. Nested hosts send it at their own frame.
   Built: `specs/floor.md` 6.3 "As built (slice 2)"; T78 and the
   rewritten Floor tests. (c) and (d) of slice 1 still wait on the frame
   trace (slice 6).
3. **The presenter** (invariant 3): one decision per refresh, folding
   pacing, refresh, covering, No scanout and scanout checks; a frame without
   a buffer no longer composes. `livspeil-ui-compositor::Presenter` is now
   wired into Live as the sole runtime timing, route and VRR authority. The
   old `Pacing` and `Refresh` policies are deleted; Pictures eligibility is
   probed before route selection and output ownership transfers only after
   successful submission.
4. **The content ledger** (invariant 4), deleting the maps it replaces. A
   headless `ContentLedger` now binds canonical surface generations to typed
   composed/direct output targets, preserves replacement identities, and
   releases only the exact target that reached a terminal boundary. Its
   bounds and hostile identity cases are tested. The session host now uses it
   for composed and direct submissions; the adapter translates `Frame` and
   `PresentedWindow` at the Floor boundary and keeps only bounded sampled
   diagnostics.
5. **App frames without the UI frame** (invariant 5; built December 15).
   `Nested::frame` now raises a bounded external-picture wake rather than a
   UI invalidation. The session host retains the last successfully drawn
   `App::Frame` and, when layout, focus, input, animation and configuration
   are idle, runs the existing damage/picture/direct-scanout/presentation
   path against that scene without calling `App::draw_frame`. Resize still
   requests a normal UI frame, and an empty retained-scene state falls back
   to the normal first frame. Unit coverage proves the app frame counter is
   unchanged for a retained content wake, changed picture identity still
   reaches damage, and a concurrent UI invalidation cannot use the retained
   path. Physical output and real-client timing acceptance remain separate.
6. **The frame trace and exact terminal boundary** (invariant 6; F12.1,
   A42). The headless `FrameTrace` and session adapter preserve exact
   identities through shown, replacement, release/refusal, reset and drops.
   Live now sends bounded exact-generation terminal discards to Floor, which
   removes only that callback generation. Deterministic ledger/Floor tests
   cover replacement, release/refusal, reset, pre-submit/render drops, and
   duplicate/unknown identity handling. Deterministic real Wayland socket
   acceptance now covers valid timing/sequence/refresh with Vsync and
   ZeroCopy flags, exact-generation discard, future-generation plus
   duplicate/unknown ordering, and missing timing for the opt-in
   `wp_presentation` feedback path. The headless `FrameTrace` retains bounded
   commit, ready, submission, shown, release and drop records with exact
   ledger identity and route; it is internal evidence, not a separate wire
   protocol. `wp_presentation` remains disabled in production session/nested
   hosts while physical output/driver and real-client/seat acceptance remain
   open. `commit-timing-v1` is out of scope and is not claimed. Stale screen
   events are rejected.

Seat checks after slice 3: Minecraft in fullscreen, borderless and a
window (F2.1, F2.2); feh's slideshow with `vrr = "auto"` (F2.4); a video
in Firefox and mpv (F2.3).

Not verified: Xwayland's fallback timer (to read in its source, or see in
slice 1); whether vkcube stands in for Minecraft. AMD and Intel are
skipped for now (owner, December 13; F3 later).

### A64 plan: one record of a frame's flight (December 17)

A61 and A63 passed on the seat (December 17), so it builds now. Read against the code at
`a850ac5`.

**Facts.** "The screen owes an answer about this target" is kept three times:
`Presenter.in_flight`, `ContentLedger.pending` and `FrameTrace.open`, each
with its own reset (`presenter_step` resets the first only,
`degrade_presentations` the other two, the watchdog the first only).
`ScreenHolds` and `TargetState` are not copies of it: they are leases, who
may reuse a buffer, and last past `Shown`; they stay. `drawn_at` is a
buffer's age and `direct` the last route; neither is a flight. At most one
flight is awaited; a few may be overdue. The controller's lock, epochs and
plans serve one thread and are why bookkeeping can fail at all.

**Found while planning.** (a) A composed frame whose flip fails is lost: the
Floor sends `Free`, and the host asks for no redraw and leaves the buffer's
age current, though `specs/floor.md` part 6 says it composes at the next
refresh. (b) The pictures act on `Free` and `Refused` from any screen, the
books only on the current one (latent: one screen is asked for). (c) A
transfer not taken discards a generation composed in the same turn (latent
while `wp_presentation` is off). (d) The probes skip on any session error
that names the GPU or Vulkan, which can hide a D107 failure.

**Invariants and owners.** A frame not yet answered is one `Flight` in
`Flights` (compositor crate), and "in flight" is derived from it; ending
removes it, so it ends once. Booking returns values, never an error. The
trace receives ended frames and returns nothing. One filter decides whether
an answer is for the current screen, for books and pictures alike. Only a
`SessionEnd` ends the session. Nothing in `Diagnostics` feeds a decision.

**Design.** A `Draft` (content, time begun) lives on the stack; `submit`
turns it into a `Flight` (target, content, times, deadline from the
submission, overdue), `abandon` drops it; `answer` and `reset` end flights
as shown, refused, released, replaced, reset or lost. At most 64; the oldest
overdue one gives way. The output controller becomes a plain owned value
that stage 3 moves to the output thread. `State` becomes `OutputState`,
`SeatInput` and `Diagnostics`; `submit_frame`'s closure gets the screen
buffers only. `SessionEnd` is `NoGpu`, `Start`, `Gpu` (D107), `Screen`, `Floor` or
`OutputGone`; a dead Floor never replaces a render failure.

**Hostile cases.** A duplicate or unknown `Shown` is counted. An expired
flight stops blocking but still ends by its own late answer, and the newer
one is untouched. A client that disconnects does not end a flight; the
screen's answer does. Pause and a new screen reset. `Free` while in flight
forgets the buffer's age and asks for a redraw after one refresh, so an
output that frees every frame (A63's grace) cannot spin.

**Slices**, each with its failing test first, `make check` and the probes:

1. The seam: `submit_frame` on `State`, no behaviour change; tests pin the
   no-buffer, render-failure and transfer-not-taken exits, which nothing
   covers today, and a late `Shown` after the watchdog.
2. Typed ends; the probes skip only on `NoGpu`.
   `a_dead_floor_does_not_hide_a_render_failure`.
3. The controller owned plainly: no lock, epochs or plans.
   3b. The seat epoch: the Floor, which counts it already, sends it in
   `Resumed`; the host puts it in `Present` and `Scanout`, captured as the
   frame is submitted; the Floor drops older ones. `SessionScreen.epoch`
   goes. `a_frame_the_floor_took_after_its_resume_still_ends_a_newer_flight`
   turns round. The Floor also answers a `Present` of a buffer it still
   holds, so no submission goes unanswered. With it: `SessionError` gets a
   typed "no render node", and `LIVSPEIL_REQUIRE_GPU=1` in the documented
   probe command turns a skip into a failure.
4. `flight.rs` with hostile tests, unused.
5. The switch to `Flights`; the three records and the adapter are deleted.
   `one_reset_ends_the_flight_and_its_books_together`.
6. Unshown frames are shown again (finding a), a behaviour change by itself.
   `a_frame_released_unshown_is_drawn_again_after_one_refresh`.
7. `State` split by owner, with a compile-time `Send` test for
   `OutputState` and `SeatInput`.

**If the seat fails.** A61 ends the session again: slices 1 and 2 first, with
that path as the failing test. Answers ignored without a pause or reset: a
flight number in `Present` and its answers, before slice 4. A63 comes back
frozen or stale: slice 6 right after slice 1.

**Not in A64:** `Pictures` and the renderer on another thread, the mailbox,
and advertising `wp_presentation` (stage 3).

### A38 plan: a fullscreen app changing its picture (December 12)

**Experience.** A fullscreen app that changes what it shows (an image
viewer going to the next picture, a slideshow, a browser, a video, a game)
shows each new picture whole, once, when it arrives. Nothing else blinks,
dims or shifts. While the picture does not change, the screen does no work
for it, whatever changes underneath (a window below, the status strip, a
title). A game gets variable refresh; a still picture does not make the
monitor jump between refresh rates.

**Facts (December 12, headless with the real feh through XWayland).**

1. The Floor to Live path is clean: each switch is exactly one new GPU
   buffer from a pool of three, with no state change, no size change and
   no withheld frame (`real_clients`, a probe run of `feh -F -D 0.6`).
2. `Pictures::scanout` (`pictures/mod.rs`, at
   `store.pending_root_buffer(window)?`) answers `None` whenever no new
   frame waits, so `Direct::Showing` is reached only for a buffer
   committed again. Every redraw the client did not cause (a window
   below, a title change, the status strip) composes the whole screen and
   flips away from the client's buffer; the next client buffer flips back.
   Driven as the session host drives it, the probe showed one direct frame
   per switch and composed frames after it. This fits the December 11
   save, where a fullscreen client was composed once every 60 to 70
   frames.
3. Variable refresh is on whenever an app covers the screen
   (`session_host/mod.rs`, `scan_out_directly`), and the seat log says the
   monitor supports it. A still picture flips nothing, so the panel idles
   at its lowest rate; each switch is then a burst of flips. Many panels
   flicker in brightness at such jumps.
4. The composed frames drew the right picture headless (no placeholder).
   Which of 2 and 3 the owner sees is not proven.

**Result (seat, December 12 at `860ce2a`):** with the No scanout switch
on the flicker stays; with `vrr = "off"` it is gone. Variable refresh is
the cause; slice 2 is the fix, slice 1 an efficiency fix only.

**Seat check that decides.** (a) The Debug mode's No scanout switch on
(variable refresh stays as it is): if the flicker goes, the switching
between direct and composed frames causes it. (b) `vrr = "off"` in
`~/.config/livspeil/desk/seat.toml` and a new session: if the flicker
goes, variable refresh causes it.

**Slice 1: a covering window stays on the screen while nothing new
arrives (proven defect, the R06 rule).**

- Invariant: while one window covers the screen and the buffer it shows
  is eligible, the screen shows that buffer, and a redraw the window did
  not cause composes nothing and flips nothing. Live owns the decision;
  the Floor still owns the buffer (the showing holds it).
- Design: one eligibility rule for scanout, used for the waiting
  candidate and for what the window already shows (size in pixels, the
  whole buffer, opaque, RGB, not refused by the screen, not blocked by a
  failed sync). With no frame waiting, `scanout` judges what the window
  shows: `Showing` when the screen holds it, `Present` again when the
  screen let it go. Like a composed frame, it is a refresh of the window
  (F2 slice 2), so a client waiting on a callback-only commit is paced as
  before.
- Hostile cases: a state-only commit that crops the buffer waits as a
  frame, so the frame is composed (fail closed); a size change of the
  output or the window fails the size check; a refused buffer is
  composed; a menu or subsurface brings tree state and is composed
  (N108); a destroyed shown buffer goes through the gone scanouts; a
  window that stops covering is not asked.
- Cost: removes a full-screen composition and a flip per redraw the
  covering window did not cause; adds a few map lookups per frame.
- Tests first: N117, through the GPU rig: a buffer shown directly, no new
  commit, `scanout` again gives `Showing` (fails today) and the frame
  callback is answered; then a state-only crop commit gives `None`. The
  feh probe is kept in `real_clients` and reports the path per frame.
- Removed: nothing; the duplicate eligibility checks in `scanout` become
  one function.

**Slice 2: variable refresh follows content that needs it.** The owner
chose (ii) on December 12; 2a (the steady-frames rule, `vrr = "auto"`)
and 2b (`wp_content_type_v1`) are done. Today's rule (D94: on while an app covers the screen, meant for
games) turns it on for still pictures too. Options for the owner: (i)
keep it; (ii) on only while the covering window presents frames at a
steady rate (a game or a video by behaviour, X11 games included), off
after a short idle, with `wp_content_type_v1` (game, video) turning it on
at once; (iii) only by content type, which X11 games cannot send. The
recommendation is (ii), configurable in `seat.toml`; D94 is amended once
the owner chooses.

**Not verified headless:** the flicker itself, the monitor's behaviour
under variable refresh, NVIDIA's flip timing.

### A27 plan: modes (December 11)

1. **Invariant.** The desktop is one tree drawn once. A mode never stacks
   a second full-screen surface over it: entering Debug (later Dream)
   transforms the desktop's subtree (scale, then a move that keeps its
   bottom-left corner in place) and fills the freed top and right edges
   with the mode's panels. Window layout, client sizes and configures do
   not change; input reaches the shrunk desktop through the same transform
   it is drawn with. Live owns the mode; the host only supplies facts.
2. **Design.** `mode.rs`: `enum Mode { Live, Debug }`, a pure
   `stage(mode, viewport) -> Stage { scale, translate, top, side }` that
   owns the geometry, and `ModeView`, the parent of `DesktopView`, which
   draws the stage element with an animated scale and translate and, when
   open, the panels beneath it (the desktop grows back over them on exit).
   `HostFacts` is a small trait the nested and session hosts implement
   over what they already own (`Counts`); augmented Live has none. One
   action, `mode.debug` on mod+Shift+D. Motion: a new
   `Transition::Settled(class)` in ui-core (the profile's style without
   overshoot), because a key starts it (DESIGN.md).
3. **Adversarial.** Toggling fast retargets, never queues; the panels are
   dropped only once the desktop has settled back. A viewport too small
   for the panels clamps the scale (never below 0.25, never zero). A
   full-screen window in Debug is composed, not scanned out
   (`covering_surface` sees the transform). Reduce Motion: the desktop
   jumps, the panels fade.
4. **Cost.** In Live mode, one wrapper element and nothing else: no
   per-frame callback, no facts gathered. Open: the desktop is drawn
   scaled on the GPU as before; the panels re-render four times a second
   from facts that already exist.
5. **Future.** Dream Mode is one more `Mode` case with its own `stage`
   edges; panels become the mode's views.
6. **Removal.** Nothing left from A26 (removed already).
7. **Tests.** Through real keys: Debug shrinks the desktop toward the
   bottom-left and shows both panels; leaving restores it and removes
   them; a click on the shrunk desktop lands where the shrunk window is
   drawn; `stage` math for wide, tall and too-small viewports.
8. **Slices.** (a) `Transition::Settled`; (b) the mode, the key and the
   panels with facts from Live and the host.
9. **Not verified.** Look and feel on the seat, a real client under the
   scaled desktop, the panels' legibility at fractional scales.

### A28 plan: the debugging suite (December 11)

Ideas taken, judged and fitted. GTK Inspector and browser developer tools:
a tree you select in, with the selection highlighted on the real thing, and
property panes read live; kept, as the core interaction. KWin's debug
console: one tab per subsystem (windows, input events, surface tree,
clipboard); kept as the panel structure. Hyprland's `hyprctl` and niri's
debug toggles (show damage, opaque regions, disable direct scanout): facts
on request and switches that change one behaviour at a time to bisect a
bug; kept, as inspectors and switches. Rejected: a second evidence store
that copies state every frame (the removed A26 did this), and a debug
protocol open to any client.

1. **Invariant.** Every fact shown is read from the owner of that state
   at the moment it is asked for: the Floor answers for protocol objects,
   Live for pictures, scene and input, Desk for policy, the session log
   for history. Nothing is copied per frame; closed, the suite costs
   nothing beyond the log lines Livspeil writes anyway.
2. **Design.** One model: an `Inspection` is a bounded tree of rows
   (label, value, optional subject: a window, a surface part, a client)
   built by the subsystem that owns it through one trait, `Inspect`.
   The Floor's inspection crosses the existing message boundary on
   request (`ToFloor::Inspect` answered by `FromFloor::Inspection`), so
   the Floor thread never shares memory with the panel. A bounded ring
   of recent log events (the INFO and above already written to the
   session log, plus DEBUG while the mode is open) is the history pane.
   The Debug mode (A27) shows one tab per subsystem: Overview, Windows,
   Floor, Pictures, Scene and damage, Input, Desk, Timing, Log. Selecting
   a subject outlines it on the shrunk desktop; overlays (damage flashes,
   opaque regions, part outlines, hit points) are drawn by the mode in
   the desktop's transformed space, never by the desktop itself.
   Switches (disable direct scanout, force CPU or GPU composition, slow
   motion) each change one behaviour, are logged, and reset when the mode
   closes. Freeze keeps the current inspection; Save writes it, with the
   log ring, to `~/.local/state/livspeil/debug/<UUIDv7>.toml` for a bug
   report.
3. **Adversarial.** Inspections are bounded (rows, depth, string
   length) and client strings are escaped; a Floor that does not answer
   in time shows "no answer" rather than blocking the UI thread; a
   window closing while selected drops the selection; switches cannot
   outlive the mode or a session restart.
4. **Cost.** Closed: nothing. Open: inspections at four per second at
   most for the visible tab only; overlays are a few rectangles.
5. **Future.** A new subsystem adds one `Inspect` implementation and one
   tab; Dream Mode's graph and the kernel join the same way.
6. **Removal.** The per-bug debug traces (A22's part and picture trace)
   move into the Pictures inspector once it shows the same facts.
7. **Tests.** Each inspector through its real owner (a protocol fixture
   for the Floor, the picture store for Pictures); bounds; the Floor's
   no-answer path; save and reload of a frozen inspection; switches reset
   when the mode closes; nothing runs while closed.
8. **Slices.** (a) `Inspection` model, `Inspect` trait, tabs and
   selection; (b) Windows and Desk; (c) Pictures; (d) Floor over the
   message boundary; (e) Scene, damage and overlays; (f) Input; (g)
   Timing; (h) Log ring; (i) freeze and save; (j) switches.
9. **Not verified.** Everything the seat shows: legibility, the overlays'
   alignment on a real output, and the cost on the real GPU.

### A29 plan: the Debug canvas (December 12)

The owner's direction: the Debug mode is a canvas. The window manager's
stack is a frame on it, zoomed and panned freely; the screen the desktop
lays out for can be any resolution; the panels are docked and resizable;
a bottom panel holds the tools that show time. Ideas taken: browser
developer tools' device mode (a screen of any size and scale, apart from
the real one), Figma's artboards (a frame on an infinite canvas, zoom
about the pointer, fit and 100%), Dream's own `Canvas` and `DockView`.
Rejected: scaling the stage by one factor fixed to the screen's shape
(A27's prototype: it frees height in proportion to width, which left a
band of about 213 px on 2560x1440 for a 56 px header), and resizing the
real windows to make room (a mode is transient; D95 keeps resize for
docked bars).

1. **Invariant.** Three things are independent and each has one owner:
   the *emulated screen* (size and scale the Desk lays out for and the
   apps are told; owned by the Stage, the real output until changed),
   the *view* (pan and zoom: how the frame is looked at; owned by the
   Debug mode, never told to an app, never makes an app redraw) and the
   *panels* (docked, sized by the person; owned by the dock). The frame
   shows the truth: the Scene and every layer as they would be on a
   screen of the emulated size. Outside the frame the Scene continues,
   dimmed, as context (slice 6). Leaving the mode undoes the emulated
   screen and the view; the panels keep their sizes.
2. **Design.** The panels are `livspeil-ui-widgets::DockView` (splitters,
   minimums, collapse, double-press reset) under a fixed header across
   the top: the inspector on the right, the timeline at the bottom
   (between the left and right panels, so under the canvas only). The
   dock's centre is the canvas. The view is `Framing::{Fit, Free(Canvas)}`
   with `livspeil-ui-layout::Canvas`: Fit follows the centre (splitter
   drags, screen changes) with a margin; any zoom or pan makes it Free.
   The stage element keeps its place in the tree (so the open and close
   animate) and gets the canvas's scale and translation; it is clipped to
   the canvas while the panels show, through a wrapper that keeps screen
   coordinates so the close never jumps. Input reaches the desktop
   through the same transform as today. The emulated screen (slice 3) is
   the Stage's own size apart from the output: a pretend output given to
   the Desk (the hotplug path: tiled windows re-tile, floating ones are
   kept inside) and to the Floor (`wl_output` mode and scale, fractional
   scale), never a second layout path.
3. **Controls.** Mod is the desktop's modifier (Alt in a window, Super on
   the seat). Mod+scroll anywhere on the canvas zooms about the pointer;
   scroll or drag on the canvas outside the frame pans; mod+0 fits,
   mod+minus and mod+equal zoom out and in; the header shows the zoom
   with Fit and 100% buttons. Inside the frame, without mod, the pointer
   and keys belong to the desktop and its apps. Above 100% window
   pictures are sampled by nearest pixel (slice 6) to inspect real pixels.
4. **Adversarial.** Zoom is clamped (10% to 800%); a pan keeps at least
   48 px of the frame in the canvas, so it cannot be lost; emulated sizes
   are clamped (320 to 7680 px a side) and the scale is one of the
   supported steps; a custom size applies when the drag ends, not per
   step (no resize storm). A slow app keeps its old size until it
   answers; the Floor tab shows windows owing a configure. Direct
   scanout stays off while the mode is open.
5. **Cost.** Closed: three wrapper elements and no handlers. Open: the
   stage is drawn through one transform as before; the view never makes
   an app redraw; an emulated 4K screen costs the apps' larger buffers
   (shown in the Pictures tab).
6. **Future.** Dream Mode is the second canvas mode on the same pieces;
   more screens (multi-output) become more frames on the canvas.
7. **Removal.** `stage()`'s fixed shrink, `DEBUG_SIDE`, `MIN_SCALE` and
   the bottom-left anchoring; the edge panels' own placement (`edge()`);
   D95 question 2.
8. **Tests.** The framing (fit in a centre, zoom about a point, the pan
   limit, 100%) as units; through the real tree: the frame fits the
   canvas, a splitter drag refits it, mod+scroll zooms, a drag outside
   the frame pans, clicks inside still reach the desktop, closing gives
   the screen back; goldens.
9. **Slices.** (1) the canvas view and the docked, resizable panels;
   (2) the bottom panel's frame timeline (per frame: time against the
   refresh budget, missed vblanks, scanout or composed, damaged share;
   a bounded record kept only while open); (3) the emulated screen
   (presets 1366x768, 1920x1080, 2560x1440, 3840x2160, 1080x1920,
   1280x800; scales 1, 1.25, 1.5, 1.75, 2; custom), undone on close;
   (4) the monitor's own modes, from the session; (5) event lanes in
   the timeline (input, commits, configures sent and acknowledged,
   frames shown, from the Floor's timestamps over the message channel;
   a tick selects its window); (6) nearest-pixel sampling above 100%,
   the Scene outside the frame and a log tail; the panels' sizes
   remembered between sessions.
10. **Not verified.** Everything on the seat: legibility, the feel of
    zoom and pan on a real touchpad, apps resizing to an emulated
    screen, the cost on the real GPU.

Seat run (owner, December 12, slice 1): the header, the inspector, the
splitter, every canvas key, the open and close animation, slow motion
and the switches work. The header looks taller than it needs (56
logical px, times the screen's scale): it becomes 40 px once the zoom
controls move to the viewport bar (slice 7).

**Slice 7: the viewport bar** (the owner's direction: a shelf on the
viewport, like Blender's and Houdini's viewport headers, so use and
movement are under control; named the viewport bar and its toggles
viewport options, because "tools" are kept for Livspeil's real tools
later). A strip at the top of the canvas, these groups, each option
owned in one place:

1. *Locks* (one input filter on the canvas, before the desktop sees an
   event; all turn off when the mode closes): **Pick** (a click selects
   the window or part under it in the inspector instead of reaching the
   app, like a browser inspector's element picker; first to build),
   **lock input** (nothing reaches the desktop or the apps), **lock
   layout** (no window moves or resizes by drag; apps still get clicks
   and keys), **lock desktop keys** (only the Debug mode's keys; the
   rest go to the app), **lock view** (no zoom or pan).
2. *Window drawing* (how Live draws the stage, never told to a client;
   remembered between openings): windows full, content only (the app's
   picture without Live's frame), outlines only (windows, parts and
   popups as labelled rectangles) or hidden; the Scene shown, hidden or
   alone; each D95 layer shown or hidden; title and id labels.
3. *Overlays* (drawn over the stage in its space): damage (moved from
   the header's switch), opaque and input regions, the hit point under
   the pointer and the element it reaches, a pixel grid above 400%.
4. *Navigation*: the zoom readout, Fit, 100%, zoom to the selection, and
   the Screen picker (slice 3), moved from the header.

5. *Grids* (the owner, December 12): off, lines or dots; a size of 8,
   16, 32 or 64 stage pixels, or adaptive (it subdivides as the zoom
   grows and merges as it shrinks, like Blender's); on the canvas behind
   the frame, and optionally over the frame to check alignment. A grid
   is one quad with a pattern fill drawn by the GPU (a new `Fill` case in
   ui-core and ui-render), never thousands of elements; the timeline's
   bars want the same kind of primitive.

Every option has a tooltip, and a key where it earns one; closed, the
bar costs nothing. Its icons are Boxicons (D22) from the whole core set
vendored in `assets/icons/boxicons-core/` (the outline `basic/` icon
off, the `filled/` one on); a new one only needs its name in
`livspeil-ui-icons`' registry.

### A30 plan: structured logs (December 12, D96)

Ideas taken: Loki's model (a line is a JSON object; a few low-cardinality
labels, here `source` and `level`, everything else parsed at query time
with `| json`), journald's per-process capture (each process's output
labelled by who wrote it), and tracing's layers. Rejected:
tracing-subscriber's JSON format (its keys differ from the schema, the
level is upper case, the message sits inside `fields`, and app lines are
not tracing events, so two schemas would result) and a log daemon.

1. **Invariant.** Every line of a session's log is one JSON object of
   one schema, written by one writer that owns the file. Nothing else
   writes into it: apps' stdout and stderr and Live's own stderr go
   through pipes and come out as records.
2. **Design.** A crate, `livspeil-log` (GPL-3.0, headless):
   `Record { ts, level, source, target, msg, fields }` with one
   serializer for tracing events and captured lines alike; `init`
   installs the subscriber once per binary (the file writer, a coloured
   text console when stderr is a terminal, the ring the Debug mode's
   Log tab reads, panics as records); the session files (numbering,
   `latest.jsonl`, the newest kept) move here from Live; `capture`
   gives a child its own pipe and labels its lines with the app and pid.
3. **Adversarial.** Lines cut at 4 KiB; invalid UTF-8 replaced; a
   flooding app is rate-limited with a "dropped N lines" record; a size
   cap per session file; a full disk or a closed file never blocks or
   panics the caller (the record is dropped and counted).
4. **Cost.** One serialization per enabled event; a reader thread for
   the pipes; nothing for disabled events.
5. **Future.** Dream and the CLI call the same `init`; a shipper
   (Alloy, Promtail) reads the files as they are.
6. **Removal.** The text file layer, Live's `session_log.rs`, the raw
   stderr redirect; `log_ring` moves into the crate.
7. **Tests.** The schema of a record; a real child's output becoming
   records with its label; the flood bound; long and invalid lines;
   the file numbering and pruning; the viewer's rendering.
8. **Slices.** (1) the crate, the schema and the writer, Live on it;
   (2) the pipes for stderr and each app; (3) the Floor's binaries;
   (4) the Log tab as structured rows (time, level, source, message,
   fields as child rows); (5) `livspeil-live log` (pretty, follow,
   filter by level, source, app, target and text, or raw JSON) and a
   short doc on shipping to Loki.
9. **Not verified.** The seat: real apps' output volume, the console
   view in a real terminal.

### Observability plan (S01, T03)

`f85f8a4` adds a per-run numeric `session_id` to the Live host startup,
screen replacement, pause/resume, direct-scanout transitions and final
input-latency/vblank summaries. `b07a214` adds seat-active state, output
serial and cursor-plane presence to Floor's pause/resume records. The
following IDs are the remaining review hooks. Each event must carry only
bounded identifiers and counters: `session_epoch`,
`output_serial`, `window_id`, `commit_id`, `generation`, `submission_id`,
`shown_sequence` and `reason`. Do not log pixels, buffer contents or unbounded
client strings.

- **OBS-S01-01 (seat handoff):** log libseat pause/resume, seat-active state,
  DRM operation and errno (including cursor-plane `EPERM`) once per
  `session_epoch`/`output_serial` transition; duplicate callbacks are counted,
  not emitted repeatedly.
- **OBS-T03-01 (presentation attribution):** log the bounded identity chain
  `commit_id → generation → submission_id → Shown(shown_sequence)` for each
  presented or discarded feedback record, with A/B arm and discard reason.
- **OBS-T03-02 (review blockers):** count pause/stale-callback, `Keep`
  identity, bounded-dedupe and render-failure outcomes by exact reason and
  generation; emit the first four per window, then powers of two, and retain
  the exact saturating counters in the summary.

These hooks are diagnostic evidence only; none is an acceptance claim until
the physical-seat and presentation tests in S01/T03 pass.

Session terminal recovery now preserves a bounded failure class (`drm`,
`event-loop`, `output` or `resource`) and UTF-8-safe detail in both structured
logs and the `Stopped` message. This keeps driver diagnostics actionable while
preventing a malformed backend error from creating an unbounded diagnostic.

### Stage 1 plan: the retained scene and animation core (December 14)

Architecture stage 1 (hub, "Desktop architecture"; D103, D104; includes
A49).

**Invariant.** Each window and workspace group has one record of where it
is meant to be (model value) and how it is seen (model plus running
motion). Drawing, hit testing and accessibility read only the seen value.
Every change starts from the seen value at its current speed. The scene
changes only by a batch of data (`Change`), applied all or nothing.

**Where.** New crate `livspeil-ui-compositor` (MPL-2.0; depends only on
`livspeil-ui-layout` and `livspeil-ui-theme`; headless, builds on macOS,
everything `Send`). Motion math (spring step, easing, styles) moves to
`livspeil-ui-theme` (`motion/{config,style,eval}.rs`) so ui-core's
`Animated` and the scene share one evaluator. Live maps Desk to changes in
`src/stage/changes.rs` (pure) and projects the tree onto ui-core layers in
`src/stage/mod.rs`, the only writer of window layers.

**Types.** `NodeId`, `ContentId`, `Tag` (chosen by the caller);
`Content { Group, Surface, Picture }`; `Prop { Frame, Translate, Scale,
Opacity, Dim, Radius, Clip }` (closed set, one table row each);
`Change { Create, Reparent, Set { how }, Freeze, Flags, Retire, Remove }`;
`How { Now, Animate { kind, velocity, delay, tag } }`; `ChangeKind {
Open, Close, Send, Move, Resize, Workspace, Fade }`; `Event { Finished,
Cancelled, Removed }` taken as data, no callbacks, bounded. `Tree`:
`apply`, `tick`, `model`, `shown`, `flatten`, `take_events`. Tree shape:
root, a workspace strip, one group per workspace, window nodes; overlays
under the root.

**Evaluator.** A motion stores from, start velocity, style, start time and
delay; the target is the model value. Curve from rest uses the person's
curve; a curve continuing a motion is a cubic Hermite from (from, v0) to
(to, 0), shortened toward the target so it does not overshoot (floor D/4);
spring uses the analytic step with a time cap. Time is passed in.

**Hostile cases** (each a test in S2): NaN or infinite values; unknown or
duplicate ids, reparent cycles, removing the root; time going backwards or
a huge gap; hostile `motion.toml`; an app opening and closing in a loop
(departing nodes capped at 64, events still emitted); close during an open
or a move; a workspace removed mid-switch; grab while fading; motion off
or Reduce Motion changed mid-run.

**Slices** (failing test first; the gate on each):

| Slice | Work | Failing test | After |
|---|---|---|---|
| S1 (done, not seat-verified) | One evaluator, `Style::{Curve, Spring}`, continuation; no default changes | ui-core `a_tween_retargeted_midway_keeps_its_speed` | |
| S2 (done, headless; not seat-verified; December 17: motion is a pure function of its origin, undo-journal batches, subtree-aware bounded departure, node cap, counted event overflow, grow-only ids, A52 and A53) | `livspeil-ui-compositor`: atomic scene batches, legal property clamping, delayed velocity, shared evaluator, bounded departures/events and hostile lifecycle/time tests | compositor unit tests for atomic rollback, retargeting, hostile values/ids/cycles, time and departure bounds | S1 |
| S3 (`interrupt` done December 17, headless: tests `every_kind_obeys_every_setting_and_the_builtin`, `a_grab_always_continues_even_where_the_rule_finishes`, `interrupt_precedence_person_kind_over_person_all_over_builtin`; per-change curves and springs still open) | Curves and per-change styles in `motion.toml`, `docs/configuration.md` | `motion_toml_takes_a_curve_or_a_spring_per_change` | S1 |
| S4 | Desk to changes, not wired | `a_window_sent_away_leaves_toward_its_workspace_and_waits_there` | S2 |
| S5 | Windows on the tree; departing nodes are inert (needs a subtree `inert` flag on layers) | `j67_a_press_during_a_close_fade_reaches_the_window_under_it` | S4 |
| S6 | Workspaces on the tree; `motion.rs` deleted | `j68_a_switch_reversed_mid_slide_follows_interrupt` | S5 |
| S7 (done for the theme and core; Live's windows keep a spring adapter until S6, A58; not seat-verified) | Built-in motion becomes curves (A49), `DESIGN.md` | `builtins_are_bounded_curves`; `builtins_are_bounded_but_explicit_release_springs_are_not` | S6 |

**Deleted in the future compositor stage.** All of `motion.rs`; in `view.rs` the window and group
bookkeeping and the leaving copies; the separate tween and spring math in
`Driver`; the built-in spring defaults. The per-window view stays as a
frame painter until stage 2.

**S1 evidence.** The test failed before the change (a tween read speed 0
mid-flight) and passes after. The evaluator is `Motion::sample` in
`livspeil-ui-theme` (`motion/eval.rs`): property tests in
`tests/evaluator.rs` cover continuity, arrival, overshoot and hostile
numbers. `Animated` and the scroller run through it; A49 now makes the
built-in profiles bounded curves while explicit springs remain supported.
`livspeil-live`'s `motion.rs` remains the legacy per-view driver until S6. A
bounded compatibility adapter maps finite built-in curves to a legacy spring
so current Live windows do not become instant after A49; command paths remove
overshoot and pointer release keeps its explicit release damping. The adapter
is intentionally not the compositor implementation and is deleted with the
legacy driver; A49 is still the UI/theme boundary and does not claim future
compositor integration.

**Decided by the lead** (change if wrong): an explicit spring style stays
available; scroll momentum stays friction physics, only the rubber-band
return and animated scrolls move to curves; default curves use
`cubic-bezier(0.2, 0.8, 0.2, 1)` with 0.10, 0.16 and 0.24 s for snappy,
tuned on the seat later. A49 does not claim a physical-seat tuning pass.

**Interrupting (D106, owner):** `interrupt = "continue" | "finish"` per
`ChangeKind`, built in as `continue` except `finish` for `Workspace`. The
tree applies it in `apply` (S2; test both values and that a grab always
continues), `motion.toml` sets it (S3: `interrupt` at the top and under
`[changes.<kind>]`; test the precedence), and S6's test covers both: by
default the second switch lands the first, with `continue` it starts where
seen.

**Not verified:** no build or test was run for this plan; the two "fails
today" claims come from reading; a touchpad swipe is not delivered here
(the Floor ignores gestures, F5.3).

## Done log

One line per closed row; the full row and its evidence are in git (`git show aa993b4:docs/stabilization-board.md`, then `git log -S<id>`).

| ID | State | What |
|---|---|---|
| A01 | P0 · Done (December 12), seat-verified | Three content messages (`Picture`, `Buffer`, `Frame`) and three acknowledgements (`FrameDone`, `Release`, `SurfaceFrameDone`) coexist. |
| A03 | Verified locally (closed December 12; no seat check needed) | A tree of only SHM parts is composed on the CPU on the UI thread: every cached part's pixels are cloned each frame, a root-sized buffer is allocated and every part is blended, whatever changed. |
| A04 | Done | `state.rs` is about 6,800 lines with one 3,500-line `impl ServerState`; `pictures.rs` is about 3,200. |
| A05 | Verified locally (closed December 12; no seat check needed) | In `emit_surface_frame` a root GPU commit that cannot be described (`gpu_buffer` fails) releases the buffer but leaves it as dirty content, so the next flush releases it again or ... |
| A06 | Verified locally (closed December 12; no seat check needed) | The "keep the root" rule is written twice (`emit_surface_frame`, `surface_frame_has_capacity`). |
| A07 | Verified locally (closed December 12; no seat check needed) | `fs2` (last release 2018) was added for the release store's lock; the standard library has `File::lock` since Rust 1.89. |
| A08 | Verified locally (closed December 12; no seat check needed) | Private XWayland teardown kills an `Xwayland :N` that holds the lock or is its child, but does not check that the lock's owner is this process. |
| A09 | Verified locally (closed December 12; no seat check needed) | `surface_compose.wgsl` and `surface_compose_nv12.wgsl` have no SPDX header and no `REUSE.toml` entry; the gate cannot catch it without `reuse`. |
| A10 | Verified locally (closed December 12; no seat check needed) | `session_host.rs` has a production `expect` (it cannot fire, but the rule bans it). |
| A11 | P2 · Done (rule at the top of the handoff) | This board records 26 commit hashes and many test counts; each refresh was its own commit. |
| A12 | Verified locally (closed December 12; no seat check needed) | Regression from `2c08a13`: an SHM root-only window never records a rendered layout (its texture comes through the legacy `upload` path), so the root-only `Keep` control frame that ... |
| A13 | Done (seat-verified December 11: the owner approved it) | Owner's earlier seat run on December 10 at `9c8cc1a` showed the original failure: Firefox flickered during resize and became blank after a focus switch, with repeated `MissingPart` composition failures. |
| A14 | P0 · Done (December 12), seat-verified | A nonzero root or popup `set_window_geometry` previously made drawing and hit-testing use different coordinate origins, producing the reported pointer shift and missed menu clicks. |
| A16 | Verified locally (closed December 12; no seat check needed) | Every root commit (`commit_window_root`) finds its synchronized children by scanning every surface the Floor knows, of every client, and walking each one's parent chain ... |
| A17 | P1 · Done (December 12), seat-verified | Seat log, December 10: twice in Firefox's first 21 seconds a GPU composition failed with `ImportUnavailable` and the next host frame showed the placeholder (`window shown without a picture ... |
| A18 | P1 · Done (seat-verified) | Owner's seat run on December 10 at `c69141d`: A13, A14 and A17 checks passed (Firefox resize, switching, menus near edges, smoothness, a VT switch). |
| A19 | P1 · Done (seat-verified) | Owner's seat run on December 10: with Livspeil on tty1, Hyprland started on tty2 and Firefox opened there; Livspeil exited and Hyprland's portal (`xdg-desktop-portal-hyprland`) ... |
| A20 | P1 · Done (seat-verified) | A crash on December 10 lost its evidence: `make session` piped the session through `tee` into one `session.log`, which the next session truncated (a first stopgap kept one previous log, 63c7157). |
| A21 | P3 · Done | Owner's rule (December 10): generated IDs are UUIDv7 (time-ordered). |
| A22 | P1 · Done (seat-verified December 12: the owner opened Firefox's menus) | Firefox's menus (context, app menu, drop downs) were clickable but never drawn. |
| A23 | Done (seat-verified December 11: the owner approved it) | Owner's seat run 2: a new window often opens very small (an app such as Firefox reuses the last size it saved, which can be a small tile's); and a window opened as a tile keeps ... |
| A24 | Done (seat-verified December 11: the owner approved it) | Owner's seat run 3: spotify-launcher installed with yay during a session was not in the launcher. |
| A25 | Superseded by A26 | The Firefox popup can be interactive while its pixels are invisible; logs alone do not identify the first lost stage. |
| A26 | Done (December 11) | The forensic debugger added after the December 10 hand-off (`de73197` to `579c4b2`, about 5,200 lines: `debug.rs` 2,276, `debug_view.rs` 1,490, hooks in `pictures`, ... |
| A31 | P0 · Done (December 12), seat-verified | Owner, on the seat with A29 slices 1 to 7b: the Debug mode was slow and laggy, a CPU core stressed and the GPU busier. |
| A32 | P0 · Done (December 12), seat-verified | Owner, on the seat after A31: the Debug mode still lags and skips frames, without the CPU load; Live mode does not. |
| A34 | P0 · Done (December 12), seat-verified | Owner, on the seat: feh started fullscreen (its own fullscreen, not Fill) was drawn glitching, with frames of the windows below over its picture. |
| A35 | P1 · Done (December 12), seat-verified | Owner, on the seat: after dragging a Debug panel's gap, Super+Shift+D did nothing until something else was clicked. |
| A36 | P1 · Done (December 12), seat-verified | Owner, on the seat: Firefox's submenus (a menu item that opens another menu) were never drawn. |
| A37 | P1 · Done (December 12), seat-verified | Popup grabs work since A36, and with them the menu experience: keys go to the open menu, and a press outside closes it. |
| R01 | Verified locally (closed December 12; no seat check needed) | At the baseline, `Store::set_frame` returned false for every multi-part frame and never updated `sizes`; `nested::content` used that stale size to lay out the texture. |
| R07 | P1 · Done (December 12), seat-verified | `view_at` once emitted child offsets in unnormalized root-surface coordinates, which caused the nonzero-geometry pointer and popup shift. |
| R10 | P1 · Done (December 12), seat-verified | SHM tree composition retains per-part textures, while GPU composition uploads only changed SHM regions and reuses imported/snapshotted GPU sources. |
| R13 | Verified locally (closed December 12; no seat check needed) | `emit_surface_frame` took a child's returned SHM picture before checking `presented && !dirty`. |
| S10 | Verified locally (closed December 12; no seat check needed) | Rounded rendering/clips, paint/damage code, picker/dialog/toast behavior, icons and wasmtime also changed. |
| V01 | Verified locally (closed December 12; no seat check needed) | A sandbox-only registry-handshake stall previously obscured the socket tests. |
| V03 | Verified locally (closed December 12; no seat check needed) | At the baseline, the protocols page (now part 1 of `specs/floor.md`) called headless lifecycle coverage complete and the app pictures page (now part 3) said no real display had been tested. |
| V04 | Verified locally (closed December 12; no seat check needed) | Local checks are the stated gate while CI is disabled by project policy. |
| V06 | P0 · Done (December 12), seat-verified | The original Firefox cluster has now been split by ownership boundary. |
| A61 | P0 · Done, seat-verified (December 17) | Owner: alacritty, firefox, a YouTube video, focus back to alacritty: the session ended. Log: `composed presentation identity rejected: frame trace TraceFrameId(1209) content changed before submission`. Cause: `FrameTrace::begin` stores a frame's content sorted by surface (`validate_content`), `PresentationLedger::submit` and `dropped` (`session_host/mod.rs` about 462 and 494) compare it with the list in stacking order, so any frame whose windows are not in ascending id order (a lower window raised above a higher one) fails the check; and the host treats the error as fatal (`?` out of `draw_damage`, ending the session), which D97 forbids for bookkeeping. 1208 frames before it were fine. | Normalize in one place (one function builds the content for begin, submit and dropped); a test with windows in descending order through begin, submit and shown, and through dropped; bookkeeping errors in the draw and scanout paths degrade (log, clear the presentation ledger as the pause path does, count, continue) and never end the session; a headless-session test with two clients and a raise. Review found the same class in A54 and A55. Evidence: `session_host` test `stacking_order_does_not_change_the_identity_of_a_frame` failed with `TraceContentChanged` before the fix. Fixed: `PresentationLedger::content` sorts by surface and is the only builder; every bookkeeping error in the composed, direct, drop, shown and release paths goes through `State::degrade_presentations`, and every presenter error through `State::presenter_step` (log sampled to the first few and powers of two, counted as `errors absorbed` in the Timing tab, books and presenter reset, drawing continues); a screen `Shown` or `Refused` acknowledges the output even when the books know no such frame (cold review: the presenter would have stayed in flight for ever) (tests: injected mismatch, unknown frame, lost trace, presenter error, a degraded frame acknowledged through the presenter, an error storm, `recover` when `clear` fails part way). Open: a headless-session test with two real clients and a raise (needs input, a GPU and XWayland; not written), and the seat check. Seat (December 17, v0.1.1): the owner repeated alacritty, firefox, a video and the focus back; it holds. |
| A63 | P0 · Done, seat-verified (December 17) | Owner: a console (tty) switch ended the session. Session 0051: the page flip failed with `Permission denied` (the kernel had already taken the DRM master from us), then disabling the cursor plane failed the same way, and the backend declared `session screen stopped ... failure_class=drm`, so the session ended with `session stopped: drm: disable cursor plane after scanout commit rejected`. The seat's own pause (`session paused (a VT switch away)`) arrived 0.3 ms later; at the failure `seat_active` was still true. Cause: a DRM permission error that comes from losing the seat is classified as a screen failure instead of a pause (`livspeil-floor/src/session/backend.rs`, the flip failure path and `disable_cursor`, about 1560). | Treat EACCES and EPERM from a flip, a modeset or a plane clear as "the seat may be going away": do not fail, wait a bounded grace for the seat's pause and only fail if the seat is still active after it; the pause path must not need DRM calls that require the master; tests with a fake DRM that returns EACCES at the flip and at `clear_plane` before the pause arrives (and a pause arriving first), and the same on the way back (resume). F7.1 (a console switch and back restores the screen, the pointer and the apps). | Evidence: the rule is `session/seat_loss.rs` (`classify`, `SeatLoss::commit_failed` and `check`, one second grace; a modeset `TestFailed` also starts the grace); `backend.rs` calls it for the flip, direct-scanout flip, state commit, DRM event, cursor-plane clear and the reset on resume. Tests cover the pure rule and the frame ledger without DRM: errno classification, real `DrmError` values (not `Access`, whose fields are private), the release-once sequences in both orders, a second switch during the grace, the grace at exactly its end, a stale suspicion on an inactive seat, and `a63_*` in `session/mod.rs`. They do not cover the backend wiring (the DRM calls, the loop timeout). Owner check: a real console switch, Ctrl+Alt+F2 and back three times with a frame in flight. Seat (December 17, v0.1.1): passes; the log of session 53 shows the case itself, a flip refused with the DRM permission error, then the seat's pause, then a resume. |
| A54 | P1 · Done, seat-verified (December 17) | `OutputController`: output-side calls lost events on lock contention, a lost `Shown` left the presenter in flight for ever, the mailbox had no caller, the host acknowledged whichever plan came last, and a late answer about an earlier frame could acknowledge the next. | (a) A flight is identified by its `OutputTarget`; `settle(target, Shown/Refused/Released)` ends only the matching flight, a late answer is `NotInFlight` and counted. (b) Output-side calls take a blocking lock, planning and queries `try_lock`; `PresenterConfig::in_flight_timeout` (default 1 s, `retry_at` names it) gives up a lost flight and counts it; `Free` of the in-flight target is `Released`. (c) The mailbox (`submit`, `try_plan`, `OutputSubmit`, `OutputEvent`, `last_plan`) is deleted; `submitted(plan, target)` checks epoch, route, a strictly increasing sequence and no flight; the host submits under the plan the route came from. (d) `State::screen_event` and `apply_screen_event` are the one path from a screen answer to the books and the controller; tests drive `State::handle` and `apply_screen_event`. Evidence: tests `a_late_event_for_an_earlier_frame_does_not_acknowledge_the_next` (controller), `a_late_answer_about_an_earlier_frame_does_not_acknowledge_the_next` (host), `an_unanswerable_in_flight_query_is_not_idle`, `only_a_composing_plan_is_used_for_a_composed_frame`, `a_frame_is_booked_and_then_submitted_and_a_missing_plan_degrades_once`, `keeping_waits_for_idle_and_pause_or_resume_restarts_the_output`, `output_events_wait_for_the_lock_and_are_not_lost`, `a_lost_answer_is_given_up_at_the_deadline_and_counted`, `plans_are_submitted_once_and_only_forwards`, `the_plan_a_route_came_from_is_acknowledged_whatever_was_planned_since`, `a_refusal_or_release_ends_the_flight_whatever_the_books_know`, `messages_without_a_current_screen_do_not_acknowledge_the_output`. Open: `Host::session_message` itself and a current-screen `Shown` through a real `SessionScreen` need a GPU (not driven); the seat check. Remaining gap: `Host` itself is not driven by any test; the pure pieces are extracted into `State::frame_submitted` (books then controller), `keep_if_idle`, `restart_output` (pause, resume, new screen) and `composed_plan`, and tested, but the choice of plan after a failed scanout (`scan_out_directly`, `select_composition`) and the call order in `draw_damage` need a GPU and XWayland. Follow-ups: (1) stage 3 must give a `Busy` from `decide` a retry (the host's synthetic Wait has `retry_at: None`); (2) after a degrade resets the epoch while client X is on screen, a rescan of X is ignored by the Floor (`uses_client`) and the flight lasts until the watchdog (the Floor could answer the duplicate with a `Free`); (3) the in-flight deadline is taken from the presenter's `last_now`, which can precede the real submit by the render time; (4) `docs/plan.md` (about line 630) still says the controller has a "one-slot latest-snapshot mailbox": the lead to fix. Seat (December 17, v0.1.1): Minecraft, Firefox and Spotify fullscreen work. |
| A55 | P1 · Done, seat-verified (December 17) | Ledger and trace were not tied: a ledger release did not close the trace record, open records filled `MAX_OPEN_FRAMES` and `begin` then refused for ever, each completed record kept its whole content (up to about 200 MB), the ledger cloned it per submission, and the host kept two mirror maps. | `Submission` carries its `TraceFrameId`; `FrameTrace::close_released` and `close_shown` derive the trace end from the ledger's own reason (a mismatching submission is refused). Content is built once (`shared_content`) into a `SharedContent` slice shared by trace, submission and reports (no per-submission clone; `submit` and `dropped` no longer take a second copy, so the content-changed check is gone by construction). `FrameTrace::begin` evicts the oldest never-submitted open record (`DropReason::Evicted`, `evicted_open`) and hands it back so the host reports its identities; completed records are also bounded by `MAX_COMPLETED_ENTRIES` (65,536). The host `PresentationLedger` moved to `session_host/presentation_ledger.rs` and lost `open_traces`, `trace_by_submission` and their hand repairs. Evidence: trace tests `open_records_that_never_reach_the_output_do_not_stop_the_trace`, `eviction_never_takes_a_submitted_record`, `a_ledger_release_closes_the_trace_with_the_ledgers_own_reason`, `a_ledger_end_for_another_submission_is_refused`, `retained_content_is_bounded_by_entries_not_only_by_records`; host tests `frames_that_never_reach_an_output_do_not_stop_the_books_and_are_reported`, `a_frame_committed_twice_to_the_ledger_is_one_shared_slice`, `a_submission_without_its_trace_is_an_error_and_recover_still_empties_the_books`. Seat (December 17, v0.1.1): as A54; no bookkeeping error in the log. |
| A40 | P0 · Done, seat-verified (December 13, with `vrr = "off"`) | Owner, on the seat (session 30, after `e471426`, with `vrr = "off"`): Minecraft (X11) in fullscreen or borderless is unplayable; its picture updates only after a mouse click or similar input. The log shows direct scanout switching on and off every frame (34 changes in about a minute, often a millisecond apart). Variable refresh was off, so it is not the cause. | The F2 review (`specs/floor.md`, part 6, findings 1 and 3) traces it to the design: an app's frame callbacks are answered only when Live takes or composes its frame, and Live takes one only when its loop draws; Xwayland waits for those callbacks as its vblank. Slice 1 reproduced it headless (T70: mpv fullscreen on X11 with GLX; T71: Vulkan) and proved another cause (`specs/floor.md`, part 6, finding 8): a buffer the screen let go of goes back to its client only when Live's GPU is polled, and in direct scanout nothing polled it. Xwayland had two of mpv's frames shown, then none for 13 s. Fixed at the rule: the Store asks the host's poll every time it waits for the GPU. T70 and T71 now play 300 frames in 5.0 s with none dropped. Seat (December 13, owner): Minecraft plays well with `vrr = "off"`. |
| A38 | P1 · Done, seat-verified (December 13, with `vrr = "off"` and `vrr = "auto"`) | Owner, on the seat after A34: feh fullscreen flickers while it switches images. The Floor to Live path is clean (one buffer per switch, probe with the real feh). Seat checks at `860ce2a`: with the Debug mode's No scanout switch on, the flicker stays; with `vrr = "off"` in `seat.toml`, it is gone. The cause is variable refresh, which D94 turns on for any app that covers the screen: a still picture lets the panel idle at its lowest rate and each switch is a burst of flips. Separately, a covering window drops out of direct scanout on every redraw it did not cause (proven headless, not the flicker). | Plan: "A38 plan" above. Slice 2 (variable refresh only for content that needs it) is the fix and waits for the owner's choice of policy; slice 1 stays as an efficiency fix (no composition or flip for redraws the covering window did not cause). Slice 2a done: the owner chose "steady frames"; `vrr = "auto"` (the default) turns variable refresh on only while the covering window has sent frames no more than 70 ms apart for a second, and off after 500 ms without one or when nothing covers the screen (`session_host::refresh`, T69: nine cases, six fail under the old rule). The loop wakes for the idle switch-off, and the Floor applies a change at once: its cursor-only commit became a state commit (`Step::State`) that carries the cursor plane and the CRTC's variable refresh, and one with no cursor plane is dropped instead of staying in flight. D94 amended. Slice 2b done: the Floor serves `wp_content_type_v1` and tells Live what an open window says it shows (`FromFloor::Content`, after `Opened` and on each change; N118, both call sites mutation-checked); Live's pictures keep it until the window closes (N119, mutation-checked) and the rule takes it at its word: a game or a video turns variable refresh on with its first frame, a photo never (T69, twelve cases). Left: slice 1. Not verified: the seat (feh with `vrr = "auto"`, a game, a video), the state commit on real DRM, and the host's wiring (no harness runs the session loop). Seat (December 13, owner, after `68c0017`): feh has problems with `vrr = "off"` as well, where on December 12 the flicker was gone with it off; what it shows is to be described, and the headless probe with the real feh comes next. T74 reproduced it headless with the real feh: after each image, one flip of feh's buffer and then a frame Live composed itself, because `Pictures::scanout` gave up whenever no new frame of the app waited and Live drew anyway (`specs/floor.md`, part 6, finding 3). Fixed at that rule: a covering window with no new frame keeps its buffer on the screen. T74 now shows 12 images in 12 flips and no frame of Live's; T70, T71 and T73 unchanged. Not verified on the seat; what feh showed there (flicker or another fault) is not described yet. Seat (December 13, owner, after `f0aec77`): feh's slideshow is clean with `vrr = "off"` and with `vrr = "auto"`. |
| A48 | P0 · Done, seat-verified (December 14, D105: feh and Spotify fullscreen clean, composed by default): showed other apps' content | Owner, on the seat: Spotify in fullscreen (an X11 window through XWayland) flickers, shows its buffers in the wrong shape, and shows buffers that are not its own, Firefox's, though Firefox is on another workspace. Same on `759b7eb` (before F2 slice 2) with `vrr = "off"`: not slice 2. Not in the Debug mode (which composes every frame). Firefox and Alacritty (Wayland) in fullscreen are clean. The owner's save (02:29): workspace 2 shows Spotify alone, fullscreen 2560x1440, window 6, X11, one surface, shown directly from Floor buffer 44 at its 27th commit (XWayland commits one buffer again and again); Firefox (window 2) and Alacritty (window 1) are tiled on the hidden workspace 1. (The Floor report printed the commit as "GPU buffer 27"; fixed to "a GPU buffer at commit 27".) | Leads, from the code: (1) the backend ignores `present_client` of a buffer already waiting, flipping or shown (`session/mod.rs` `Flips::present_client`), yet the session host records it as a frame on its way (`pending_presentations.submit`, `pacing.presented`): a flip whose `Shown` never comes (finding 9); a re-committed XWayland buffer is that case every time. (2) Another app's content can only come from a frame of Live's: a stale composed frame (workspace 1) shown, or drawn only where damaged over one. Not yet found how. Headless T79 (VS Code on X11) passes: Chromium with the GPU flips its own buffers (Present), while Spotify's commits are XWayland's own window buffer, re-committed. Next: a probe with an X11 client drawing into its window every frame (XWayland's window buffer, as Spotify), and a second window on a hidden workspace; the screen's pixels recorded per flip. References for the gap: how Smithay's DrmCompositor and KWin decide what the primary plane shows and when a client buffer is released. Taken after A39 (owner's order). Seat, December 14: feh and Spotify fullscreen show other apps' content or empty areas with `vrr` off, `fullscreen` and `auto` alike, so variable refresh is ruled out. The session log of that run: direct scanout turned on and off 8 times in the whole session, 20 client framebuffers (2560x1440), no refusal, so the broken frames come while the screen scans out the app's own buffer, not from switching paths. References read (Hyprland `Monitor.cpp`, `Buffer.cpp`, `SyncReleaser.cpp`; wlroots `wlr_scene.c`): ours already match on waiting for the client's GPU before a commit is current, on not flipping a buffer already shown, and on damage carried across scanned-out frames (wlroots' damage ring; Hyprland damages the whole screen on leaving scanout). The one difference: Hyprland releases per buffer (one lock count; every commit's release point waits for the last unlock, and the screen holds a lock until the flip that replaces the buffer), the Floor per commit (`release_gpu_for` signals a commit's point while a later commit of the same buffer is on screen). Ruled out by reading: release timing (the Floor gives a client buffer back at the vblank of the flip that replaced it, `FreeClient`, as Hyprland does; under explicit sync the client waits for the newest commit's point, which Live holds while shown) and the render node reopening (Smithay swaps a timeline's handle and device together). The seat is NVIDIA (RTX 5070 Ti, open driver 620.85, XWayland 24.1.15): its display does not wait on implicit fences, so explicit sync is the only guard; T74 headless on it shows XWayland uses explicit sync with the Floor (`xwayland=true`), so that guard is in place. Left: what only the display shows. The Floor now logs each client that uses explicit sync, and the format, modifier and stride of each client buffer it scans out. Seat run, December 14 (session 42): XWayland uses explicit sync (`xwayland=true`); every buffer it scanned out was XRGB8888 2560x1440, stride 10240, modifier `0x0300000000606014` (NVIDIA block-linear, 16-GOB blocks, kind 0x06, no compression: displayable, and listed by the plane); it rotates three buffers, so the per-commit release lead is out. Also ruled out by reading: the acquire wait (Smithay waits for the point signalled) and cursor-only commits (Smithay commits only the planes given, so the primary keeps the client's framebuffer). Composing is clean on the seat (Debug mode). The gap with Hyprland: its `render:direct_scanout` defaults to 0 (off), and its "auto" scans out only a fullscreen window whose content type is game; Livspeil scans out every opaque fullscreen window. Built (owner chose Hyprland's way, D105): by default only a game or a video that is the whole screen is shown as it is; feh, Spotify and any other app are composed. `seat.toml`'s `scanout` (`auto`, `on`, `off`) sets it, applied as saved. T81 (headless): feh by default, 0 direct flips and 56 composed; the probes of the scanout path set `on`. The driver-side cause moves to A50. |
| A39 | P1 · Done, seat-verified (December 14: scale, pointer and touchpad settings, vrr and a mistake's notice applied live on the seat; owner: one configuration system, no gaps) | Owner: `seat.toml` is read only when a session starts, while `rules.toml` is applied as it is edited. Found when building it: on the seat nothing was applied live, `rules.toml`, theme, motion and keymap included (the session host returned before the config watcher was made; only the window and nested hosts watched). There is also no configuration reference; the keys are spread over `docs/usage.md`, `seat.rs` and the spec. | D100 decided. Slice 1 built: `livspeil_live::config` (`ConfigFiles`, `settings_changed`) is the one watch and apply path; the session host polls it each wake (at most every 250 ms, the loop wakes every 500 ms at most) and applies `seat.toml` (scale re-laid out as at a screen's connect, `vrr` through the headless `Presenter`, pointing devices to the Floor); a mistake in any file shows a notice naming it and keeps the last good settings; a broken `seat.toml` at start is the defaults with the notice (it refused the session before); `--scale` wins. T80: `vrr` saved from `"off"` to `"fullscreen"` with feh fullscreen comes on at the save; a mistake shows its notice. Not verified: on the seat (scale, pointer speed and `vrr` changed while running); the last good settings kept after a mistake are seen only through the code (T80 sees the notice). Slice 2 built: `docs/ui-config.md` became `docs/configuration.md`, the one reference: every file, key, default and range, how settings apply (D100). `tests/configuration_page.rs` asks each parser (seat, rules, theme, motion, keymap) for the keys it accepts, from its own unknown-key mistake (serde's "expected one of", "known: …"; `seat.toml`'s parser now refuses any key outside its lists and names them, theme's elevations too), recursing through sections, arrays of tables and named maps (113 keys and 2 keymap sections), and fails on any the page does not name (checked by deleting a row). Not checked: keys the page names that a parser no longer takes. Also not settings but the same gap: release checks do not run on the seat (main's release watch is in the window host only). |
| A52 | Verified locally (closed December 17; not wired to Live, so nothing for the seat) | `tick` overwrote a motion's start velocity with the sampled one, a retarget dropped the running velocity, `Freeze` did not pause the clock. Fixed in `livspeil-ui-compositor` (`node.rs`): the origin `Motion` is immutable and the running velocity is separate (`Tree::velocity`); a retarget seeds from the running velocity (a non-zero caller velocity replaces it, zero continues it); thawing shifts each start by the frozen time, and a motion started while frozen begins at the freeze instant. Tests in `motion_tests.rs`: every 16 ms step equals one-shot `Motion::sample` for curve profiles and a spring, with and without a start velocity; retarget keeps value and speed at several moments; freeze then thaw continues. |
| A53 | Verified locally (closed December 17; not wired to Live) | Scene hygiene in `livspeil-ui-compositor`: lib.rs split into `ids`, `props`, `change`, `node`, `tree`, `apply`, `events`; a departing node stays until nothing in its subtree animates and the cap counts the whole subtree; `MAX_NODES`; `apply` runs under an undo journal (originals saved on first touch, removed nodes moved into it), so a commit costs the batch, not the scene, and a lazily consumed iterator is cut at `MAX_CHANGES`; `Tree::take_events` returns `Events { events, dropped }` and `needs_resync()`; `expect_used` and `unwrap_used` denied for non-test code; ids must grow (`ReusedNode`, `Tree::next_id`), the narrowest bounded design (one `u64` high-water mark, no tombstones); one `clamp_values` rule for input and samples; a leaving node takes no children or new parent; `Flags` cannot set the frozen or departing bits; `active` and `departing` indexes make an idle tick free. Tests in `hostile_tests.rs`: atomic restore, retire storm, subtree cap, node cap, overflow, deep chain, NaN and infinity, unknown ids, time. Follow-ups (cold review, same day): the batch is a drop guard (a panicking caller iterator also rolls back); a new id may exceed the highest id by at most `MAX_ID_JUMP`; `How::Animate.velocity` is `Option<Velocity>` (None continues the running velocity, `Some(ZERO)` starts from rest); a Workspace retarget lands the old motion as `Finished` (an inert node cancels instead); no velocity is reported during a delay; `PropertyMismatch` deleted; real `Display` for `ApplyError` and `TickError`. Stage 5 replaces producer-chosen ids with compositor-allocated ones (a producer cookie mapped to an internal monotonic id) so a restarted shell can recover its scene. |
| A44 | P1 · Done, seat-verified (December 17, Eden 0.1.2) | mpv fullscreen on Livspeil's Wayland never drew. Cause, from the wire (`WAYLAND_DEBUG` on T72's mpv) and mpv 0.42's source: the Floor sent `wl_surface.enter` when the `xdg_toplevel` was made, before the window had a buffer. The protocol says a surface enters an output when some part of it is in its scanout region; an empty one has none. mpv takes `enter` for a change of its output (`update_output_geometry`) and handles a resize before its first `vo_wayland_reconfig`, with a size of 0 by 0: `set_destination(0, 0)`, a protocol error, and the fullscreen request (sent by that reconfig) never came. The first configure of 0 by 0 and bounds of 0 by 0 are valid and were not the cause. | Done, for every client: a window, menu, layer surface, input-method popup or drag icon is on the output exactly while it has content (`map_window` and `set_popup_mapped` enter; losing the content, the role or the surface leaves, which a toplevel, menu or layer surface was never told before). A closed menu also goes from its window at once (`remove_popup`): its entry stayed until its surface died, so the output's set grew with every menu, and a surface made a menu again got no pointer. A client with `wp_fractional_scale_v1` still has its scale before it draws; one without learns it with its first picture (A67). N122 to N129 cover it, with fractional scale, output changes, late outputs, unmapping, menus in every order of destruction (submenus and layer surfaces' menus too), layer surfaces and X11 windows; T72 plays its 300 frames in 5.01 s with none dropped (before: an error at start, -1 s). Open beside it: subsurfaces are told no `enter` (as before), A67 and A68. |
| A65 | P3 · Done, seat-verified (December 17, Eden 0.1.2); the monitor's FreeSync was off | Owner, on the seat (v0.1.1, `a850ac5`): feh's fullscreen slideshow flickered as it switched images, with `vrr = "auto"` and `"off"` alike. The owner found the cause: FreeSync was off in the monitor's own menu (Lenovo Y27q-30), and with it on the flicker is gone. Livspeil did the same thing before and after: the log has one session, which read `VRR: not supported` at its start and never asks again, so variable refresh was not in use in either test. What the monitor does differently with FreeSync off is not known. The scare showed a gap: no probe covers an app composed by default (D105), they all set `scanout = "on"`. | The probe of the default path, reading the pixels across a switch, to show no wrong frame is ours. On the seat, after the next start (the log should say `VRR: supported`): feh once more with `vrr = "auto"`, clean on December 14. A monitor setting changed while a session runs is noticed only at the next start, part of F4.2 (hotplug). |
| A69 | P1 · Done, seat-verified (December 17, Eden 0.1.2) | A shared-memory picture whose menu closed or window unmapped while Live held it stayed charged to the client's budget, and to the total, for good. Reproduced over the protocol: `PartState::unmap` cleared `lent`, the only way `frame_done_surface` found the returned picture's owner, so nothing was released; 34 menus of 16 MB opened and closed ended the client with "shared-memory picture budget exhausted". The same for a subsurface unmapped or destroyed, and for a window unmapped and mapped again. A second way to the same loss, found with it: a toplevel or layer surface whose role was destroyed (how toolkits close a window) kept the charge of the picture the Floor had, until its client ended and for the total after that. A dismissed drag icon or input-method popup erred the other way: settled while Live still held its picture. | Done: the charge is a value (`Charge`, `state/budget.rs`) that a picture carries from its allocation, whether the Floor keeps it (`StoredPicture`) or Live has it (`Lendings`, `state/pictures.rs`), and dropping it is the only way to give the bytes back, so no path that closes something can forget to. A return is settled by its lend number and window, then goes to the surface it was lent for if that still waits for it. DMA-BUF objects use the same `Budget`. A return no longer searches every surface, nor every part of its window. A toplevel's or layer surface's role destroyed, a dismissed input-method popup or drag icon, and a drag icon whose surface is destroyed are one `remove_window`; an X11 window unmapped or destroyed shares its core, `close_window`. Before, a toplevel left its frame callbacks and tree record behind. Two ways stay by hand: a window that only loses its buffer (a layer surface's layers are arranged before Live is told), and one still there when its client is gone, where Live is told it closed even if it never opened, after the client's GPU buffers are forgotten; folding either would change the messages. From the review, older than A69 and fixed here: a GPU buffer committed while a picture is out did not end what came before it, so a shared-memory buffer that had waited was shown over it, and the next one's damage was read into the older picture. Older too, and fixed here: a GPU buffer committed on a window with a menu open scheduled no frame, so the window kept its old picture until something else did; root content of either kind now asks one function whether it goes in a tree frame, which schedules it (`root_waits_for_tree`), and a child's commit schedules its own. Evidence: N140 to N156. Of the 18 tests of N140 to N149 and N152, run on the code before, 12 failed; N143 with the picture out, N144 (three), N145 and N152's layer surface passed there and are guards. N153's two failed before their fix, and N156's two with a root commit before theirs (the menu's own commit is a guard). N150, N151, N154, N155 and N152's presentation feedback were not run on the old code. |
| A70 | P1 · Done, seat-verified (December 17): Eden 0.1.2 bumped, built, tested and approved with it; `reject` has not been used for real | Owner: releases named and numbered, with an approval gate (D108). Until now the tag came first and every version read 0.0.0. Built: one version source (0.1.1, Eden), numbered candidates without a tag, `livspeil release bump`, `approve` and `reject`, names and standings in every list, the status and Live's offer. v0.1.0 and v0.1.1 count as approved. | Seat check R20 with Eden 0.1.2. Known: the `livspeil` of v0.1.1 knows no verdicts, so after a rejection back to it `livspeil update` would return to the rejected candidate until the next one is installed. A session on the seat makes no offer (only Live in a window does, as before). |
| R02 | P0 · Done (closed December 18 by the audit), guarded by `n02b_c_*`, `n05_c`, `n05_d`, N107 | `ServerState::apply` removed pending tree work for a GPU root and sent a standalone buffer. `emit_surface_frame` only obtained new root content from a SHM picture, so GPU-root trees could not reliably include children. Root DMA-BUF commits now enter the complete-frame ledger and root GPU parts are emitted with their release point; standalone GPU state is finalized so release retries cannot re-emit the current commit. | External Floor and nested Live suites pass standalone GPU replacement/close and Vulkan import/composition cases (`n35`–`n37`). Floor regressions cover GPU-root + SHM-child, GPU-root + GPU-child, child-only animation with a retained root, and SHM↔DMA-BUF child transitions with complete-frame lifetime and release. Disconnect is covered by `n05_c`/`n05_d`. N107 (December 11) covers Live drawing late: three child DMA-BUF commits made while Live does not draw show the newest over the kept root, and every superseded buffer is released. Render-node reopen on the seat remains. |
| R03 | P0 · Done (closed December 18 by the audit), guarded by `n38`, N107 (need a GPU) | `Pictures::picture` previously chose GPU composition only when the current message had a `Buffer`. A `Keep` referring to a cached DMA-BUF, or an SHM-only update to a previously mixed tree, entered `compose_shm_frame` and lacked its cached sources. Failed composition was silently ignored. | Renderer selection now resolves retained DMA-BUF dependencies, GPU composition updates retained SHM state, and a complete frame receives one acknowledgement. `n38_a_gpu_root_kept_with_a_gpu_child_is_snapshotted_before_release` exercises the retained root plus new child path on Vulkan and reads back red-root/green-child pixels at the expected offset. N107 (December 11) covers Live drawing late: three child DMA-BUF commits made while Live does not draw show the newest over the kept root, and every superseded buffer is released. |
| R05 | P0 · Done (closed December 18 by the audit), guarded by `pending_frame_replacement_transfers_shm_and_gpu_dependencies_once`, `n02b_k`, `n144_*` | `Store::set_frame` replaced an unconsumed frame and returned it. The newer frame could say `Keep` for content that Live never cached. Coalescing now transfers matching SHM/DMA-BUF content from the replaced frame into the newer frame and returns the old slot with `Keep` markers. | `pending_frame_replacement_transfers_shm_and_gpu_dependencies_once` proves the pure transfer boundary for both a lent SHM picture and a DMA-BUF commit: the newer frame owns each content and the returned frame contains only `Keep`. `n02b_e_multiple_child_recommits_coalesce_behind_one_held_frame` now covers three child commits behind one held tree frame, verifies newest-content selection, and proves no extra SHM picture allocation. `n02b_c_root_only_and_tree_frames_transfer_the_root_once` covers root-only → complete-tree → root-only transitions, including the retained root picture and the final Keep control frame. `n02b_t_stale_surface_frame_return_cannot_complete_a_newer_callback` now proves an old generation cannot drain callbacks captured by a newer generation. N107 (December 11) covers Live drawing late: three child DMA-BUF commits made while Live does not draw show the newest over the kept root, and every superseded buffer is released. Malformed ownership remains before verification. |
| R06 | P0 · Done (closed December 18 by the audit), guarded by `n36`, N108; the crop case is A02 | `Pictures::scanout` checked standalone SHM/GPU state but did not reject a pending/retained multi-part tree. `showing` could also retain the old standalone root after GPU tree composition. Scanout now rejects active tree state, and rejects a wrong-sized, cropped or non-opaque GPU frame before taking ownership, so an ineligible frame remains available to the normal compositor path. Tree consumption retires standalone presentation, and root-only transitions clear retained part state. The scanout boundary now also reconciles any renderer-side part cache after the Floor has left tree state, avoiding a stale child cache blocking the first eligible root-only direct-scanout frame. Root-only frame delivery now prunes retained child textures immediately, before the compatibility frame is composed. Fresh direct-scanout candidates are imported before plane admission, so the first eligible DMA-BUF is not lost merely because it has no prior retained import. | The Live crate compiles with scene-aware scanout transitions, and the n36 regression proves a fresh opaque XRGB DMA-BUF enters direct scanout, answers its frame callback at the Floor→Live consumption boundary and is released after the plane lets it go; the cropped-buffer portion proves an ineligible frame remains pending while the normal copy path handles it. The n38 retained GPU-root/child regression asserts that an active tree cannot enter direct scanout before composition and that tree composition clears the standalone scanout source before source release. N108 (December 11) covers a menu opening over a directly shown window: once the menu's frame arrives the window is composed with it, and after the menu closes the next buffer is shown directly again. A video child, alpha or crop appearing while scanout is active remains for session verification. |
| R08 | P1 · Done (closed December 18 by the audit), guarded by `place_subsurface_below`, N95 to N105 | `collect_surface_tree` used `get_children`, which filters Smithay's parent sentinel and forced root-first ordering. The collector now uses Smithay's ordered traversal, preserves below-parent placement, sorts emitted parts by actual painter order, and validates the root by stable ID rather than position. | Floor and Live compile with the revised frame contract. The external protocol suite now covers both `place_above` and `place_below`, remapping and popup interaction; overlapping opaque/translucent visual acceptance remains before verification. |
| T02 | P1 · Done (closed December 18 by the audit), guarded by `n02b_p` to `s`, `n06_*`, N120, T78 | `Pictures::picture` acknowledges frames while resolving textures, before host presentation; mixed frames may additionally send `FrameDone`. The Floor callback path now captures callbacks into a bounded (256-entry) ledger keyed by the emitted surface-tree generation, and returns exactly that generation's callbacks when Live returns the frame; window teardown prunes abandoned ledger entries. Legacy root-only commits remain compatible, including callback-only commits: they are emitted as keep-only control frames without relending content. Real Wayland regressions prove callbacks queued while an older root or popup tree frame is held are not completed by that older generation, callback-only commits are returned as keep-only control frames, a hidden root callback is not completed while the root is unmapped, and a callback attached to a GPU-backed root waits for `FrameDone` rather than buffer emission. The n36 GPU regression now covers the direct-scanout path as well: it imports a fresh opaque DMA-BUF, answers the same-generation frame callback at Floor→Live consumption, then releases the source after scanout ends. The retained-scene Stage 2 path now lets changed content reach this existing consumption/composition boundary without rebuilding the UI display list. | Separate content consumption, GPU completion and display presentation; associate callbacks with submitted generations and complete each once. The output-thread split, superseded-frame coverage, popup/scanout session behavior and the later-generation path across all content modes remain for validation. |
| T03 | P1 · Done (closed December 18 by the audit), guarded by `n79_fifo_*` | Managed `wp_fifo_manager_v1` is advertised and Floor releases its barriers after the corresponding tree frame crosses the Floor→Live consumption boundary. `commit-timing-v1` remains unadvertised. Session presentation feedback was found to misattribute callbacks when frame A is shown after frame B is queued for the same window. Commit `d867543` disables `wp_presentation` advertisement and removes Live's incomplete feedback report. Nested mode also keeps it disabled. The callback drain panic in `~/.local/state/livspeil/session.log` (`range end index 256 out of range for slice of length 0`) was fixed by `ccb94d9` with empty and short vector tests. Stale complete-frame returns now use an explicit empty callback list and do not signal FIFO barriers, so an old acknowledgement cannot advance a newer protocol boundary. The generation chain is now explicit: Floor assigns a monotonic generation to legacy pictures, DMA-BUF commits and complete surface frames; Live carries it through retained content, rendered/direct output submissions and the driver's `Shown`; Floor keeps callback batches in a bounded generation map and only supersedes generations at or below the reported one. Same-generation callback batches now merge instead of overwriting callbacks when a retained GPU generation is resent, while the 64-generation ledger remains bounded and zero-budget insertion fails closed. The session presentation ledger now assigns a bounded submission identity, traces `frame → submission_id → window/generation → shown/discarded`, samples per window at first-four/power-of-two intervals, and reports exact queued/submitted/shown/discarded/replaced totals at teardown. Its host-unit coverage now also proves duplicate window identities merge once per frame, exact-frame removal leaves other submissions intact, and teardown clearing is idempotent. The host-permission Floor protocol suite passes all 108 cases after the sandbox-only socket stall is isolated. | Complete adversarial coverage for delayed A/B submissions, root-only `Keep`, failed output render, direct scanout, pause/resume, stale screen events, bounded bookkeeping and teardown; then enable only after real-client acceptance. FIFO remains an earlier consumption boundary. |
| T06 | P1 · Done (closed December 18 by the audit), guarded by `composition_warning_volume_stays_bounded_for_a_hostile_window` | Multi-part composition failures returned `None` without a useful diagnostic; counters mostly covered the legacy standalone path. Composition now reports typed reasons for missing parts, import/snapshot/upload/target failures, invalid dimensions and wrong-path content, with window/generation context in logs. Repeated failures are sampled per window (first four, then powers of two) so a broken client cannot flood logs, while the exact failure counter remains intact and teardown clears the limiter; a million-failure regression bounds that sample at 24 warnings. `Counts` now exposes saturating CPU nanoseconds for SHM composition and GPU submission, optional non-blocking GPU execution nanoseconds from timestamp queries, transfer-byte totals for SHM uploads and DMA-BUF snapshots, current/peak retained texture storage, and changed-frame/changed-part counts that distinguish actual content work from retained control frames. The real-client report prints them and explicitly labels timestamp timing unavailable. The UI host's frame HUD now sends summaries and log paths through the configured `log` backend instead of writing directly to stderr. Floor's long-running `floor-tty` and `floor-nested` paths now route post-startup failures and log-file fallback errors through structured tracing; only pre-startup usage errors remain direct stderr. The current native Firefox probe at `2fd5b22` measured 179 GPU compositions, 589,672,384 GPU snapshot bytes, 6,864,448 SHM upload bytes and no protocol/import errors; the paired XWayland probe presented 192 direct GPU-buffer frames with no import refusals or protocol errors. This driver/device exposed no timestamp-query support. | The Live crate compiles with structured diagnostics and composition timing counters. Changed-frame counters and bounded diagnostic-volume coverage are implemented; timestamp-query coverage remains hardware-dependent and must report unavailable support explicitly. |
| T07 | P0 · Done (closed December 18 by the audit), guarded by `n51b` to `d`, `n05_c`, `n64` | `ServerState::hold` previously signaled the oldest explicit release point when `MAX_HELD` was exceeded, before Live acknowledged GPU completion. Admission now stops new root/tree GPU frames at the bound, preserves deferred content, retries after matching releases, and never releases an older hold to make room. Adversarial regressions now hold 17 same-buffer commits, prove the seventeenth is deferred, cover explicit-sync acquire/release timeline ordering beyond the bound, and keep two windows' GPU ownership independent. | The Floor crate compiles with bounded backpressure. `n05_b_disconnect_reclaims_a_held_subsurface_frame`, `n05_c_disconnect_reclaims_a_held_dmabuf_subsurface_frame`, and `n54_after_lives_device_is_made_again_planes_are_sent_again` pass locally; disconnect and render-node reopen acceptance on the real session remain before verification. |
| A56 | P1 · Done (closed December 18 by the audit), guarded by N120, N121; the global is off in the session | Presentation feedback. Fixed: `refresh_now` sends `ToFloor::Refreshed` (frame callbacks and FIFO barriers only), so it can no longer discard the feedback of the frame in flight; `Store::set_frame` reports the generation it replaces before any draw (`PresentationDiscarded`, `Replaced`), so that feedback ends at once; the two `expect` in `ServerState::presented` are one `Option` of the timing; `specs/floor.md` part 6 states the three triggers; `tests/nested/presentation.rs` (N120) crosses the host boundary: the generation Live reads from its store is the one the Floor queued at commit, and each refresh completes its own commit's feedback on the wire. The `wp_presentation` advertisement stays off. | The seat check, and the gate for advertising `wp_presentation`: a real client's feedback on the headless session with a GPU (not run here). |
| A60 | P2 · Done (closed December 18 by the audit), guarded by `a_stale_or_repeated_screen_is_not_newer`; a screen is lent once per session, so it cannot happen until A74 | `session_message` released the screen's buffers on a `FromSession::Screen` that `screen_connected` ignores as stale. Fixed: one rule (`newer_screen`) gates both; the doc of `Pictures::scanout` and the stray comment above `RetainedFrame` are moved. | Seat check: a stale screen message while a buffer is scanned out. |
| S07 | Closed (December 18, audit): what is left is feature work (F1.4, F5), off in the session | IME/text input, layer popups and several desktop services remain incomplete. The advertised data-device path delegates cross-client DnD negotiation to Smithay; structured lifecycle diagnostics cover start, target MIME/action, drop/cancel, transfer and finish without logging payloads. Client drag icons now cross the Floor/Live boundary as a distinct detached `DndIcon`/`DragIcon` surface: Floor retains the source/icon lifecycle, applies checked pointer-plus-`wl_surface.offset` placement, and reuses the normal content generation/release ledger; Live renders it above all client surfaces without hit-testing or focus. N86–N88 cover placement, drop, source destruction and pause teardown. The role-neutral surface boundary, ownership rules, and acceptance gates are recorded in [`floor-protocol-extensions.md`](decisions/floor-protocol-extensions.md). The layer-shell slice now has checked output arrangement, opposite-edge sizing, anchor/margin placement, ordered exclusive-zone work-area updates, an opt-in Floor handler, configure/ack/commit mapping, shared content ownership, ordered Live overlays, focus policy, layer-parented XDG popup admission/configure/frame ownership, and a pause-aware session boundary: mapped exclusive top/overlay layers preempt normal focus, on-demand layers can be selected through `ToFloor::KeyboardFocus`, unmapping restores the saved desktop target, layer popups use the bounded popup ledger and frame path, and `ToFloor::Pause`/`Resume` withdraws the seat, drains waiting content leases, and requests fresh content without disconnecting clients. The text-input/IME slice now has an explicitly opt-in paired `zwp_text_input_v3`/`zwp_input_method_v2` bridge: Smithay owns focus and serial state, Floor computes checked caret-relative popup placement, and Live renders detached candidate content in a dedicated topmost layer with idempotent teardown. The global remains disabled in production nested/session hosts; real protocol fixtures also cover paired text-input enter/leave and IME activate/deactivate/done across focus, pause/resume and duplicate-pause paths, stale-serial discard, and IME disconnect/replacement without disconnecting the application. | Run a real GTK/Qt/Firefox IME/DnD fixture and physical VT acceptance. Keep opt-in globals disabled in production until their complete nested, teardown, pause/resume, and adversarial acceptance paths are present; DnD visual plumbing is implemented but real toolkit and physical-seat acceptance remain open. |
| V02 | Closed (December 18, audit): a list of probes, not a fault; the GTK and Qt menus go with S05 | Bounded real-client probes pass independently on the NVIDIA RTX 5070 Ti: Foot (SHM, 119 textured frames), Alacritty native Wayland (DMA-BUF, 119 direct frames), Alacritty through XWayland (DMA-BUF, 119 direct frames), Firefox native Wayland using a deterministic local animated page (373 surface commits, 188 host frames, 179 GPU compositions) and through XWayland (192 imported commits, 192 direct host frames across six GPU buffers), plus Firefox at output scale 1.50 (184 host frames, 170 GPU compositions with `wp_fractional_scale_manager_v1` bound and an asserted 1132×744 logical picture), vkcube native Wayland and XWayland, and software-decoded `ffplay` video have no protocol errors, import refusals or closed-window GPU retention. The current fractional-scale video probe reports output scale 1.50, binds `wp_fractional_scale_manager_v1`, makes 119 surface commits, completes 230 frame callbacks, reaches 227 direct host frames from four GPU buffers, and leaves no retained buffers; its window is 427×240 logical. The current XWayland video probe reaches 225 direct host frames from 117 imported-buffer commits and six shown GPU buffers. Native-only probe startup disables private XWayland explicitly, while production defaults retain it. The combined native Alacritty+vkcube run also passes, while a combined Alacritty→vkcube/Firefox run can stall during repeated GPU/nested setup and is not counted as acceptance. GTK/Qt fixtures are not installed on this host. The packaged mpv build independently hits its known pre-toplevel-size Wayland viewport bug before playback, so it is not counted as Livspeil evidence. | Add GTK/Qt cases with temporary profiles and deterministic local content. Keep pixel readback for scaled multi-part trees and video callback-progress evidence. Validate X11 GL/Vulkan clients such as Minecraft separately from compositor XWayland acceptance. Report hardware skips explicitly; do not count skipped GPU tests as acceptance. |
