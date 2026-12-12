<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# Livspeil: Vision, Decisions, Roadmap (hub)

Status: living doc. Rev 21 (2026-12-04). This repository copy is the source of truth. Details live in the specs:
- `livspeil-kernel-spec-v0.md` (kernel as built, v0.3)
- `livspeil-dream-spec-v0.md` (Dream Mode app, first slice)
- `livspeil-viewport-spec-v0.md` (3D viewport; accepted)
- `livspeil-ui-spec-v0.md` (UI toolkit and design system; formerly `livkit-spec-v0.md`; section 12 option (b), scripted Charm views, is deferred by D38)
- `repo-conventions-and-licensing.md` (repo layout, CI, agent workflow)
- `licensing-and-contributions.md` (complete license and CLA summary, Rev 2; DCO dropped by D42; not in this repository, see `docs/licensing.md`)
- `claude-code-playbook.md` (how the project is built with Claude Code: roles, rounds, briefs, skills; mirrors `docs/claude-code-playbook.md` in the repo)
- In the repo: `docs/benchmarks.md`, `docs/nodes.md` (generated node reference), `docs/widgets.md`, `docs/ui-host.md`, `docs/ui-config.md`, `docs/accessibility.md`, `docs/known-issues.md` (upstream bugs and workarounds), `README.md` (CLI and gallery), `CONTRIBUTING.md`, `.claude/` (shared Claude Code setup).

Current stabilization work and acceptance gaps from the December 5–6 changes
are tracked in the [stabilization board](stabilization-board.md). Basic seat
validation does not close the reported browser scaling, video and frame-rate
failures or the confirmed surface ownership defects.

## Thesis
Livspeil is an Arch-based OS with a creative platform built in. The desktop is whatever the user authors: from a plain, polished, macOS-like setup out of the box up to a procedural 2D/3D world. Two modes: **Live** (use) and **Dream** (edit, in place).
The product is the substrate (kernel), the editor (Dream Mode) and the UI system (Livspeil UI). Scenes are demos built with them, and scenes can be published together with their own Charms and widgets (D33).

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
- D90 App pictures from shared memory travel as one whole picture per window, lent between the Floor and Live: the Floor reads only the damaged rows with `pread` (never maps a client's memory), Live uploads only that part into a BGRA texture (XRGB drawn opaque) and gives the picture back with "frame done". New sizes are paced by the client's answers (ack and commit, 100 ms at most); focus and states go at once. Clients are told Live's scale (`preferred_buffer_scale`, `wp_fractional_scale_v1` with `wp_viewporter`). GPU clients get DMA-BUF next, through D88's crate. Why and how it compares with Hyprland: `docs/app-pictures.md`.
- D91 GPU buffers (DMA-BUF) are shown with no copy. `livspeil-gpu-interop` is D88's crate: it lists the Vulkan device's supported RGB layouts and, when the native feature is present, linear non-disjoint NV12 with each format/modifier's maximum dimensions and explicit plane counts. RGB imports use wgpu-hal; NV12 uses the crate's isolated explicit Vulkan multi-plane binding and is sampled through luma/chroma views, while retained or cropped NV12 content is converted into compositor-owned RGBA storage. The Floor offers `linux-dmabuf-v1` with exactly those layouts and Live's render node once Live's device exists, and `--spawn` clients start after that. The internal capability carries the per-layout plane count and limits into both nested admission and session target selection, so a layout that fits by name but not by size or plane shape is rejected before ownership. Tiled, disjoint, higher-bit-depth, auxiliary and transformed layouts remain fail-closed until they have equivalent import paths. A commit waits for the client's GPU (implicit sync); a buffer goes back to its client only when nothing shows it and the GPU work that read it is done. Explicit sync (`linux-drm-syncobj-v1`) comes next if implicit sync proves unreliable on NVIDIA.
- D92 Explicit sync (`linux-drm-syncobj-v1`) is offered by the Floor once Live has said what its GPU imports, if Live's render node supports syncobj eventfd (otherwise clients keep implicit sync). A commit with an acquire point waits until that point is signalled, instead of waiting on the buffer's implicit fence. Release points are kept with the buffer and signalled by the Floor from the CPU when Live gives the buffer back, which Live does only after its GPU work that read the buffer is done; they are also signalled when the client destroys the buffer, on purpose: once it is destroyed no commit can name it, and storage the client changes after an early destroy shows contents the protocol leaves undefined anyway. Exporting Live's own GPU fence into the release point, so the client can queue work without that wait, is later.
- D93 Live runs from local releases, never from the development tree, and updates only when the owner confirms, like macOS. `make release` builds a release and installs it into `~/.local/share/livspeil/releases/<id>/` (id: date and short commit) with a manifest (commit, date, and the changes since the previous release, from git); `~/.local/bin/livspeil` runs the current release. A running Live notices a newer installed release and offers it, with its changes: restart now (open apps close, so it says so) or at the next start. The previous releases stay, so going back is one command. Nothing leaves the machine.
- D94 The seat's screen (2026-12-05): the scale is automatic, from the monitor's density (pixels per inch over 110, to the nearest quarter, from 1 to 3; 1 when the monitor does not say its size), overridable with `scale` in `~/.config/livspeil/desk/seat.toml` or `--scale`. Variable refresh is on only while a fullscreen window is shown (games), off on the desktop. `vrr = "off"` in `seat.toml` turns it off altogether (2026-12-05, with the pointing devices' settings: natural scrolling, acceleration, speed, scroll speed, tapping). Several monitors wait until a second one can be plugged in here, so they are tried for real. In order: scale, a hardware cursor plane (direct scanout needs it), damage (redraw only what changed), direct scanout of a fullscreen app's buffer, VRR. Amended 2026-12-12 (A38, the owner's choice): variable refresh on for any fullscreen window made still content flicker (feh switching images; the panel idles at its lowest rate, then jumps). It is now on only while the fullscreen window draws steadily (no gap over 70 ms for a second: games and video, X11 games included) and off again after half a second without a frame; `vrr = "auto"` is this and the default, `"fullscreen"` keeps the first rule, `"off"` stays. A Wayland app that says it is a game or a video (`wp_content_type_v1`) turns it on with its first fullscreen frame, one that says photo never does (A38 slice 2b; X11 apps cannot say, and are judged by their frames).
- D95 The desktop's structure (2026-12-11, `specs/livspeil-desktop-layers-spec-v0.md`): the Shell (the screen) holds the Desktop and the System layer (Livspeil's own UI: launcher, toasts, its menus, the cursor; never scaled or moved by a mode). The Desktop splits the screen into four slots (top, right, bottom, left; each an edge, an animated extent and content from a claimant) and the Stage, the window-manager layer stack, which gets what the slots leave. The Stage holds the Scene (by default the Desktop's one Scene, kept across workspaces; a workspace may have its own, shown in its place while that workspace is) and shows one workspace at a time over it; a workspace is a whole layer stack (Below, Windows, Fullscreen, Above, Popups, Overlay) in the Stage's one coordinate space and size, and switching workspaces swaps the stack; surfaces that must not change with the workspace (layer-shell bars, client notifications) are pinned in every stack and stay still during the slide. Client popups are a Stage layer, constrained to the Stage, not clipped to their window (settles A15). A mode (Live, Debug, later Dream) is a configuration, not a layer: the slots it claims and how the Stage fits. The Stage fits by scale for transient claims (modes: no client is reconfigured) and by resize for persistent ones (docked bars: windows re-tile), both through the one Stage rectangle. The Debug mode is a canvas (December 12): its panels dock around it, sized by the person, and the Stage is a frame on it, zoomed and panned freely, whose size may be an emulated screen while the mode is open (board, A29). Open in the spec: where the workspace strip is drawn, docked bars in v0.
- D96 Logs are JSON lines (2026-12-12, owner): every line of a session's log is one JSON object of one schema (`ts` RFC 3339 UTC, `level` lowercase, `source` one of live, floor, app, stderr, `target`, `msg`, the event's own `fields`), written by one writer that owns the file; nothing writes raw bytes into it. Apps' output and stray stderr reach it through pipes and are wrapped as records. One crate, `livspeil-log`, gives every binary the same setup (the file, a readable console view, the Debug mode's ring, panics as records) and a viewer; the files read directly in Loki (`| json`) and jq. Plan: the stabilization board, A30.

## Architecture overview
- **Floor**: Smithay compositor (windows, input, outputs, XWayland, layer-shell, titlebars, shadows, rounded masks, blur, window tokens).
- **Shell**: menubar, launcher, settings, Dream panels (Livspeil UI, layer-shell clients).
- **World**: Bevy scene runtime; back layer under windows, optional front layer over them with input holes.
- **Services**: data bus, script workers, package manager.
- Window <-> world channels: geometry/state, commands world->Floor, input holes, pixels via DMA-BUF (later).
- Fallbacks: World crash -> static backdrop + respawn -> Safe scene; Shell never depends on World.
- Floor renderer is an open P3 decision; decide by spike on the Intel laptop (now easier: development is on Linux, D51).
- Hardware tiers T0/T1/T2; scenes declare a minimum tier and may ship fallbacks.
- Published Rooms: `*.room` packages carry Charms, assets and `assets.lock`.

## Kernel as built (P0, complete)
Crates: `livspeil-node-api` (MPL-2.0), `livspeil-graph`, `livspeil-params`, `livspeil-cmd`, `livspeil-doc`, `livspeil-nodes-core` (nodes with `*.node.toml` specs), `livspeil-script` (out-of-process script workers + Python SDK), `livspeil-wasm-host` (sandboxed WASM node packages, wasmtime 48 LTS), `livspeil-cli` (`validate`, `fmt`, `cook`, `diff`, `assets`, `run`), `livspeil-testkit`.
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
- M1.13: tab overflow affordance, wrapped text measured at its real height, narrow and short gallery windows; ranked critique in `docs/design-critique.md`.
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

## Roadmap
- P0 Foundations: done.
- P1 Livspeil UI + gallery (Linux and macOS): frame pipeline P3 and P5 postponed (D67). At 2000 nodes a frame costs 0.6–0.9 ms of CPU except with the whole graph in view (1.5 ms). Then: damage tracking and blur caching (after the iGPU measurement), node delete/unlink/keyboard navigation, screen-reader verification on Linux (Orca) and macOS (VoiceOver), real-window check on macOS. Visual design polish comes late (D66).
- P2 Dream Mode app, **current focus**. Built (`specs/livspeil-dream-spec-v0.md`, DM1–DM4): node editor and inspector on the real kernel graph, building rooms, saving and opening them; and the 3D viewport (`specs/livspeil-viewport-spec-v0.md`, V0–V4: Bevy behind `livspeil-world`), set aside by D78. Next: entering subnets and making Charms, dashed `ch()`/`out()` wires, timeline, glTF import, lighting; Black Room.
- P3 Linux OS pieces: Floor spike and build (a daily replacement for Hyprland, D68), layer-shell host for Livspeil UI, world protocol, tokens, blur, titlebars, menubar.
- P4 Integration, tiers, calm governor, Safe scene; Room publishing and license checks.
- P5 The Room in Dream Mode; ISO, installer, updates; Charm/Room store (free licenses only).
- Later: audio, AI Charm, scripted Charm views, video, simulation, NVIDIA polish, system-wide settings UI.

## Risks
1. Own UI toolkit (text/IME/scroll/a11y) is the largest solo risk — now mostly built and working in a real window on the owner's Linux machine; screen readers, macOS and weaker GPUs are untested.
2. Blur/effects cost on Intel iGPU.
3. ~~Floor needs Linux while dev is on macOS~~ resolved by D51; the new risk is keeping macOS green without daily use (CI covers it).
4. Bevy churn.
5. Floor renderer choice.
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

## Live Mode: open items
Where nested Live (`livspeil wake --nested`, D86 to D92) stands, so that nothing found while building it is lost. Details: `docs/app-pictures.md` (how app pictures reach the screen, compared with Hyprland), `specs/livspeil-desk-spec-v0.md` (slices N1, N1b, N2, N2b, N3), `docs/desk-test-plan.md` (rows M and N).

The protocol and platform boundaries for augmented, nested and session Live
are recorded in `docs/desktop-protocols.md`. That document also records the
important current distinction: the session backend, its internal message
protocol and the `--session` command path are implemented and headless-tested;
the owner has validated the real seat/modeset path and basic application run;
broader application and cross-driver coverage remains.

**Waiting for the owner to try in a real window** (rows of `docs/desk-test-plan.md`):
- M39 to M41, the picture path (D90): CPU use while typing in foot, resizing alacritty fast, a monitor at scale 1.5 (optional).
- M42 to M44, GPU apps (D91): alacritty's CPU use in `top`, `vkcube --wsi wayland` naming the NVIDIA GPU, `gtk4-demo` drawing on the GPU and resizing.
- M45 to M47, the launcher (S1): Alt+Space in `make nested`, launching foot and alacritty, typing fast, recents after a restart.
- M48 to M51, input between apps (N3): copy and paste, and middle-click paste, between apps; Minecraft's mouse look with the pointer held in Live's window, and let go when Live loses the focus; an app going fullscreen and back, and mod+Shift+F.
- T30 to T34, the session's screen (step 2.3): completed by the owner on the NVIDIA RTX 5070 Ti / DP-1 setup; the moving screen, vblank pacing and console return were validated. Broader monitors and drivers remain.

**Risks**
1. Synchronisation with real GPU apps still needs broader validation. Explicit sync (N2b, D92) is offered when the render node supports syncobj eventfd (it does here: Linux 7.3, NVIDIA 620.73), and automated real-client acceptance now exercises Alacritty and vkcube on that NVIDIA driver without protocol errors or unreclaimed GPU buffers. Visual tearing, flicker, and half-drawn frames remain owner-observed acceptance criteria, as do other drivers and applications. Apps that do not use explicit sync (or a kernel without syncobj eventfd) fall back to implicit sync, which needs the driver to attach its fence to the DMA-BUF. Smithay 0.7 never frees the handle of an imported timeline, which happens in normal use (GPU apps import timelines as they go, a swapchain made again on each resize); the Floor works around it by opening the render node again (Smithay's `update_device`) when a client disconnects or after 32 imports, at most once a second, closing the old file and every handle on it once no commit made under it waits or is held. Also in Smithay 0.7: after a client destroys a surface's `wp_linux_drm_syncobj_surface_v1` and asks for another, the new one is not stored, so the protocol checks stop for that surface (the Floor still waits on its acquire points and signals its release points). Both want fixing upstream.
2. Session scanout targets now acquire from and release to `VK_QUEUE_FAMILY_FOREIGN_EXT` around Live rendering, with the release ordered before the display can read the buffer. Sampled client DMA-BUFs now use the same explicit foreign-family lifecycle: transfer barriers surround compositor-owned snapshots, fragment barriers surround direct composition, and failed handoffs quarantine the buffer rather than reusing it. Direct scanout remains a DRM-owned path and is not sampled by Live. RGB remains single-plane; feature-gated linear NV12 is sampled through its two plane views. Tiled/disjoint and other multi-plane layouts remain unsupported; AMD and Intel remain untested.
3. One whole picture per shared-memory window stays in memory (up to 256 MB for an 8192 by 8192 window). The Floor now enforces a 1 GiB server-wide and 512 MiB per-client SHM picture budget, releasing the charge only when retained or lent ownership ends; a commit that cannot fit is rejected. The limits are intentionally fixed safety ceilings until real-client memory measurements justify configurability.

**Desktop plan (owner, 2026-12-04)**
Goal: Live as the owner's daily desktop, started from a TTY (inside tmux is fine): a terminal, GPU apps, games (Minecraft), a launcher, and updates from local releases. Not needed by the owner, so left out: edge-placement policy, apps' own cursors, screenshots, screen sharing, notifications, bars, screen lock. At most three agents at a time.

1. Done: explicit sync (N2b, D92), exercised by automated real-client acceptance with vkcube and Alacritty on the NVIDIA driver; the owner also validated the real-seat path on that setup. Visual acceptance and broader drivers remain.
2. Wave 1, in parallel:
   1. Floor input: built (2026-12-05, slice N3), headless only (plan N65 to N77, F09 to F16, J53). Clipboard and primary selection follow the keyboard; pointer lock and confinement with relative motion, nested Live holding the outer desktop's pointer through a general grab in the UI toolkit (`App::grab_pointer`, raw motion as `GrabEvent`); fullscreen as a desk state (only the focused window, one per workspace, the focus moving away ends it), edge to edge without frame or strip, mod+Shift+F. Left: the owner's tries (M45 to M48); drag and drop between apps; a clipboard shared with the outer desktop in nested mode; the lock's cursor position hint; relative motion without a constraint; confinement to the client's region (the host confines to Live's window).
   2. Launcher: built (2026-12-05, slice S1 of the desk spec, plan section K). mod+Space opens a floating search over the desktop; apps from their `.desktop` files, matched as you type, recent ones first (`~/.local/state/livspeil/launcher.toml`); terminal apps open in `alacritty -e`; no app is started implicitly; Enter launches into the current workspace through a hook nested Live sets (session Live will set the same); augmented Live lists apps and launches none. Left: the owner's try in nested Live (M45 to M47); icons, localised names, desktop actions, reading new apps while Live runs; telling the focused app it lost the keyboard while the launcher is open.
   3. Session output: the Floor takes the GPU through libseat, picks the monitor's preferred mode, allocates scanout buffers and lends them to Live as DMA-BUFs; Live renders each frame into one (render targets in `livspeil-gpu-interop`); the Floor flips it at vblank and tells Live. Built (2026-12-05, slice T1, `docs/floor-tty-plan.md`), tested headless and owner-validated on the RTX 5070 Ti. The Floor's `session` module (messages of its own, so `server` is untouched; `SessionOutput` behind the feature `session`) picks the preferred size at its highest refresh (DP-1 at 165 Hz here), a layout both the primary plane and Live take (XRGB8888 block-linear on NVIDIA, which cannot draw into linear), three GBM buffers, and flips with newest-wins pacing; Live's `session::SessionScreen` draws into a held buffer and presents from `on_submitted_work_done`. `floor-tty --list` probes without DRM master; `floor-tty --try-screen` is the low-level owner validation. Broader drivers, monitors and applications remain.
3. Wave 2, in parallel:
   1. XWayland (after 2.1): X11 windows as Live windows, X11 menus and tooltips at their place, `DISPLAY` for apps. Milestone: Minecraft playable in nested Live. Built (2026-12-05, spec slice X1, plan X01; owner row M52): X11 windows, their menus and tooltips (overlays) and size requests; left: the clipboard between X11 and Wayland apps, X11 at scales above 1, Minecraft by the owner.
   2. Session input and host: the Floor reads libinput (keyboard layouts from `XKB_DEFAULT_*`); a Live host without winit feeds the UI, draws Live's own pointer, and paces frames by the Floor's vblanks. Built (2026-12-05, spec slice T2), headless-tested and owner-validated on the NVIDIA setup: libinput through the seat with xkb keys and text, key repeat, Live's own pointer, frames paced by the screen's vblanks, real apps through the same server as nested Live (DMA-BUF, explicit sync, XWayland, the launcher), Super+Shift+Q back to the console, `make session` with a log. Output damage, direct scanout and VRR are implemented; broader real-client and cross-driver acceptance remains.
   3. Local releases and updates (D93). Built (2026-12-05, spec slice R1, plan section R): `make release` installs a numbered release only from a clean commit at an exact Git tag, records that tag in the manifest, synchronizes staged binaries and metadata before atomic publication, and provides `livspeil releases`, `update`, `rollback`; a running release offers a newer one (Restart now, Later). Left: the owner's first real release (R20).
4. Owner validation: `livspeil wake --session` from a TTY, Ctrl+Alt+F1 to F12 switch consoles, a key returns to the TTY, a log in `~/.local/state/livspeil/`, `make session`; it runs the current release. Then the owner tries it on a spare TTY (alacritty, vkcube, Minecraft), and the fixes it needs.
   1. The seat's screen (D94, spec slice T3), in order: scale, a hardware cursor plane, damage, direct scanout of fullscreen apps and VRR for fullscreen apps (all built 2026-12-05, tested headless; the owner's first seat run on 2026-12-05 found the launcher empty on the seat, the wheel inverted and 120 times too far, and no mouse look in games: fixed the same day). Several monitors wait for a second monitor.
   2. The launcher's look, to redo (owner, 2026-12-05): its design is well behind what Spotlight looks like. Improve it later; no direction given yet.
5. Later: export Live's GPU fence into release points; a snapshot for closing windows; `wp_presentation`, `commit-timing-v1`; tiled/disjoint and higher-bit-depth multi-plane formats, color metadata and rotation; edge-placement policy, app cursors, layer-shell; in `--session` tearing control and further output features; Motion Jump, workspace wrap, L5, L6. Managed `fifo-v1` is now served at the Floor-to-Live consumption boundary, but is not physical presentation feedback.

**Decisions for the owner**
1. During size animations, stretch an app's picture to the animated size (as Hyprland does) or keep it at its own size with an empty strip until the app redraws (now)?

The SHM picture budget decision is resolved: the Floor enforces a 1 GiB
server-wide ceiling and a 512 MiB per-client ceiling, rejecting commits that
cannot fit while preserving all existing ownership and release rules.

## Open questions, round 15
1. What must the Floor do before it can replace Hyprland (D68)? To be specified when it starts. A first list: native and XWayland apps (terminal, browser, editor), keyboard layouts and shortcuts, multiple monitors at their refresh rate, NVIDIA, clipboard, screen lock, screenshots and screen sharing, notifications, and always a way back to Hyprland. Its TTY build has never set a display mode.
2. When is the Intel iGPU laptop measured? P3, P5 and the iGPU budget wait for it.
3. When is the screen-reader pass (Orca, VoiceOver)? Accessibility is built and has never been heard.

Deferred by D66: the design critique (`docs/design-critique.md`), the dark surface ramp, and the missing cross, trash, plus and lock icons.
