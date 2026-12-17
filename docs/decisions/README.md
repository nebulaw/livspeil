<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# Decisions

Every numbered decision, in the order it was made. A decision is not
rewritten: one that changes an earlier one says so ("superseded by D51",
"amended"), and the earlier line is struck through. The plan that follows
from them is in [`plan.md`](../plan.md).

Records with the evidence behind a decision sit next to this file:
[`floor-renderer.md`](floor-renderer.md) (D89),
[`floor-protocol-extensions.md`](floor-protocol-extensions.md) and
[`ui-text-stack.md`](ui-text-stack.md) (M1.2).

## Log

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
- D22 Inter font (amended by D99: Cal Sans); Boxicons (free licensed set) icons.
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
- D54 Text stack: Parley 0.13 with skrifa/zeno rasterization; layout on Taffy 0.16 with our own workarounds for two upstream bugs (`docs/upstream-issues.md`); accessibility via AccessKit 0.25; desktop host on winit 0.30.
- D55 The repo ships a shared Claude Code setup (`.claude/`: permissions, `implementer` and `reviewer` agents, `/start-round`, `/land-branch`, `/fix-ci`) and `docs/claude-code-playbook.md` (folded into `CONTRIBUTING.md` and `CLAUDE.md` on 2026-12-12), so any Claude Code session reproduces the workflow.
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
- D65 Retained frame pipeline (`specs/ui-frame-pipeline.md`): frame cost is proportional to what changed. Stages P0–P5, one PR each; damage tracking and blur caching (P5) wait for the Intel iGPU laptop.
Round 15 (2026-11-28)
- D66 Experience and features come first. Visual design polish is one of the last stages, after what is needed for the OS's features exists. The colours (D59) stay as they are. This replaces "finish P1 polish before starting P2" from 2026-11-26.
- D67 Frame pipeline P3 is recorded and postponed; it is looked at again with P5, once the Intel iGPU laptop is measured. Next is the Dream Mode app (`specs/dream.md`).
- D68 When the Floor is built, it has to be good enough to replace Hyprland: the owner will run it instead and keep working from it.
- D69 The Dream Mode first slice is accepted. Node positions are kernel data edited by commands (undo, journal), not app state. Live values appear in the inspector only; the app is `livspeil-dream`.
- D70 Rooms are kept in `~/Livspeil` by default (`LIVSPEIL_ROOMS` moves it).
- D71 The 3D viewport is Bevy (D11) rendering off screen on the UI's GPU device; the app keeps its window and loop (`specs/viewport.md`). A spike with a pass mark comes first; the fallback is a renderer of our own on wgpu.
- D72 Rooms describe their 3D scene with `Scene` values made by nodes.
- D73 The workspace minimum Rust version rises to 1.97.1 when Bevy comes in.
- D74 The viewport starts with simple shapes; glTF import comes later.
- D75 Dream Mode is laid out in panes after Houdini: scene view large, parameters and network stacked on the right, playbar below.
- D76 The viewport spike passed (viewport spec, section 7.1): the viewport is Bevy. MIT-0 is allowed for dependencies.
- D77 While the product is in development, work goes straight to `main`: no pull requests, and the `CI` and `Licenses` workflows are disabled on GitHub (they delayed every change). The local checks are the gate. Only the waiting is dropped: the quality bar is unchanged. REUSE is not checked meanwhile (new files still get SPDX headers). This lasts until the owner says to bring it back; see "Before production".
- D78 Bevy is set aside for now: the work is a 2D editor of the workspace, not 3D rendering. `livspeil-world` and Dream's scene view are removed (last in commit `9cbd384`); Dream keeps the network, parameters and playbar. The `Scene` values and `core.scene.*` nodes stay in the kernel. Live Mode starts as its own app, `livspeil-live`, whose desktop is a black window and nothing else; what comes next is decided step by step by the owner.
- D79 The desktop (`specs/desk.md`) is system code, not a mock: a headless model (`livspeil-desk`) with commands, policy, layers and layouts, shown by `livspeil-live` now and by the Floor later. Clients are adversarial: they own their content and only ask.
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
- D90 App pictures from shared memory travel as one whole picture per window, lent between the Floor and Live: the Floor reads only the damaged rows with `pread` (never maps a client's memory), Live uploads only that part into a BGRA texture (XRGB drawn opaque) and gives the picture back with "frame done". New sizes are paced by the client's answers (ack and commit, 100 ms at most); focus and states go at once. Clients are told Live's scale (`preferred_buffer_scale`, `wp_fractional_scale_v1` with `wp_viewporter`; the first is not sent yet, board A67). GPU clients get DMA-BUF next, through D88's crate. Why and how it compares with Hyprland: `specs/floor.md` (part 3).
- D91 GPU buffers (DMA-BUF) are shown with no copy. `livspeil-gpu-interop` is D88's crate: it lists the Vulkan device's supported RGB layouts and, when the native feature is present, linear non-disjoint NV12 with each format/modifier's maximum dimensions and explicit plane counts. RGB imports use wgpu-hal; NV12 uses the crate's isolated explicit Vulkan multi-plane binding and is sampled through luma/chroma views, while retained or cropped NV12 content is converted into compositor-owned RGBA storage. The Floor offers `linux-dmabuf-v1` with exactly those layouts and Live's render node once Live's device exists, and `--spawn` clients start after that. The internal capability carries the per-layout plane count and limits into both nested admission and session target selection, so a layout that fits by name but not by size or plane shape is rejected before ownership. Tiled, disjoint, higher-bit-depth, auxiliary and transformed layouts remain fail-closed until they have equivalent import paths. A commit waits for the client's GPU (implicit sync); a buffer goes back to its client only when nothing shows it and the GPU work that read it is done. Explicit sync (`linux-drm-syncobj-v1`) comes next if implicit sync proves unreliable on NVIDIA.
- D92 Explicit sync (`linux-drm-syncobj-v1`) is offered by the Floor once Live has said what its GPU imports, if Live's render node supports syncobj eventfd (otherwise clients keep implicit sync). A commit with an acquire point waits until that point is signalled, instead of waiting on the buffer's implicit fence. Release points are kept with the buffer and signalled by the Floor from the CPU when Live gives the buffer back, which Live does only after its GPU work that read the buffer is done; they are also signalled when the client destroys the buffer, on purpose: once it is destroyed no commit can name it, and storage the client changes after an early destroy shows contents the protocol leaves undefined anyway. Exporting Live's own GPU fence into the release point, so the client can queue work without that wait, is later.
- D93 Live runs from local releases, never from the development tree, and updates only when the owner confirms, like macOS. `make release` builds a release and installs it into `~/.local/share/livspeil/releases/<id>/` (id: date and short commit) with a manifest (commit, date, and the changes since the previous release, from git); `~/.local/bin/livspeil` runs the current release. A running Live notices a newer installed release and offers it, with its changes: restart now (open apps close, so it says so) or at the next start. The previous releases stay, so going back is one command. Nothing leaves the machine.
- D94 The seat's screen (2026-12-05): the scale is automatic, from the monitor's density (pixels per inch over 110, to the nearest quarter, from 1 to 3; 1 when the monitor does not say its size), overridable with `scale` in `~/.config/livspeil/desk/seat.toml` or `--scale`. Variable refresh is on only while a fullscreen window is shown (games), off on the desktop. `vrr = "off"` in `seat.toml` turns it off altogether (2026-12-05, with the pointing devices' settings: natural scrolling, acceleration, speed, scroll speed, tapping). Several monitors wait until a second one can be plugged in here, so they are tried for real. In order: scale, a hardware cursor plane (direct scanout needs it), damage (redraw only what changed), direct scanout of a fullscreen app's buffer, VRR. Amended 2026-12-12 (A38, the owner's choice): variable refresh on for any fullscreen window made still content flicker (feh switching images; the panel idles at its lowest rate, then jumps). It is now on only while the fullscreen window draws steadily (no gap over 70 ms for a second: games and video, X11 games included) and off again after half a second without a frame; `vrr = "auto"` is this and the default, `"fullscreen"` keeps the first rule, `"off"` stays. A Wayland app that says it is a game or a video (`wp_content_type_v1`) turns it on with its first fullscreen frame, one that says photo never does (A38 slice 2b; X11 apps cannot say, and are judged by their frames).
- D95 The desktop's structure (2026-12-11, `specs/desktop-layers.md`): the Shell (the screen) holds the Desktop and the System layer (Livspeil's own UI: launcher, toasts, its menus, the cursor; never scaled or moved by a mode). The Desktop splits the screen into four slots (top, right, bottom, left; each an edge, an animated extent and content from a claimant) and the Stage, the window-manager layer stack, which gets what the slots leave. The Stage holds the Scene (by default the Desktop's one Scene, kept across workspaces; a workspace may have its own, shown in its place while that workspace is) and shows one workspace at a time over it; a workspace is a whole layer stack (Below, Windows, Fullscreen, Above, Popups, Overlay) in the Stage's one coordinate space and size, and switching workspaces swaps the stack; surfaces that must not change with the workspace (layer-shell bars, client notifications) are pinned in every stack and stay still during the slide. Client popups are a Stage layer, constrained to the Stage, not clipped to their window (settles A15). A mode (Live, Debug, later Dream) is a configuration, not a layer: the slots it claims and how the Stage fits. The Stage fits by scale for transient claims (modes: no client is reconfigured) and by resize for persistent ones (docked bars: windows re-tile), both through the one Stage rectangle. The Debug mode is a canvas (December 12): its panels dock around it, sized by the person, and the Stage is a frame on it, zoomed and panned freely, whose size may be an emulated screen while the mode is open (board, A29). Open in the spec: where the workspace strip is drawn, docked bars in v0.
- D96 Logs are JSON lines (2026-12-12, owner): every line of a session's log is one JSON object of one schema (`ts` RFC 3339 UTC, `level` lowercase, `source` one of live, floor, app, stderr, `target`, `msg`, the event's own `fields`), written by one writer that owns the file; nothing writes raw bytes into it. Apps' output and stray stderr reach it through pipes and are wrapped as records. One crate, `livspeil-log`, gives every binary the same setup (the file, a readable console view, the Debug mode's ring, panics as records) and a viewer; the files read directly in Loki (`| json`) and jq. Plan: the stabilization board, A30.
Round 16 (2026-12-13)
- D97 The compositor and the shell are separate, in macOS's direction (owner): a small **compositor core**, as WindowServer is (the Floor, the seat, presentation, composition of app windows, input routing, and default window behaviour: windows open, focus, move and close, with basic frames and a way out), holds no user-authored content and must never fail; **one Livspeil shell process**, in place of macOS's Dock, Finder and SystemUIServer (Live's UI: the desktop, the launcher, menus, the Debug mode, and later the scene, the world and Charms), is a privileged client of the core. When the shell fails, the core keeps the apps on screen with its default behaviour and restarts the shell. F2 builds the core's presentation; the split itself is F7.5. Amends D89: Live becomes the shell, and showing app windows moves into the core.
- D98 The `livspeil` command's layout (owner): `livspeil wake` starts the desktop session on this machine from a console, with its logs written as `make session` writes them today; run inside another desktop it stops and points to `try`. `livspeil try [APP...]` runs Livspeil in a window inside the current desktop with those apps (`--demo`: sample clients, also on macOS). `livspeil logs [-f] [N]` shows the newest session's log or session N's; `livspeil doctor` checks the machine (GPU, driver, monitor, modes, variable refresh, seat access) without taking it over; `livspeil version` says which release this is and what changed; `update`, `rollback` and `releases` stay; `livspeil` alone shows a short status and the commands. Amends D86 (`wake` was Live in a window; its options become `try`). Not decided: where Dream Mode and the room tools (`validate`, `fmt`, `cook`, `diff`, `assets`, `run`) go; they keep their current commands until a better layout is found (open question 4).
- D99 The type families (owner): **Cal Sans** is the sans: Cal Sans UI (`calcom/sans-ui`, variable in weight, optical size and geometric form) for interface and body text, Cal Sans (`calcom/sans`) for headings and display. It replaces Inter as the UI's family (amends D22). The mono families are **Geist Mono** (the default: terminal, code, figures in the Debug modes; recommended for its weight range and no reserved name, the owner may pick another), **SUSE Mono**, **Space Mono** and **PT Mono**. The serif is **Fraunces**. The informal handwriting face is **Caveat**. Every one is under the SIL Open Font License 1.1 (each upstream says so; Cal Sans UI's to be confirmed from its `OFL.txt` when vendored): free to use, bundle and redistribute with software, never sold by itself, its copyright and licence shipped with it. They ship as Inter and Noto do: the upstream release files unmodified (never subset or renamed: a modified OFL font must drop its reserved names, such as PT Mono's) in `assets/fonts/<family>/` with their `OFL.txt`, a line each in `assets/fonts/assets.lock` (SHA-256, size, source) and a REUSE annotation. The UI's defaults (Cal Sans UI, Cal Sans, Geist Mono) are compiled into `livspeil-ui-text` (`bundled-fonts`), so Live, Dream and the goldens render the same on every machine; the others ship as files in the release and the OS image (`/usr/share/fonts/livspeil/`) and come from the system collection. Scripts Cal Sans UI does not cover fall back to fonts that do (Inter for Cyrillic and Greek, Noto for Georgian and Arabic), measured from its character map when vendored. Implementation: board A45, after F2. As vendored: the current `calcom/sans-ui` cut (Cal Sans Text UI 2.010) is variable in weight and geometric form and pins optical size at 10; Cal Sans carries the optical size axis.
- D100 Settings are one system, applied live everywhere (owner, A39): Livspeil's settings are TOML files under `$XDG_CONFIG_HOME/livspeil/` (`ui/` for the UI kit's theme, motion and keymap; `desk/` for `rules.toml` and `seat.toml`). Keys are strict: an unknown key, a wrong type or a value out of range is a mistake. Every file is applied as it is saved, in every host (on the seat, nested and in a window), through one watch and one apply path in Live (`livspeil_live::config`); a mistake keeps the last good settings and shows a notice naming the file and the mistake, cleared when the file is right again; a broken file at start means the defaults, with the notice, never a refused session. A setting that cannot change while running says so in its notice (none today: the scale, variable refresh and the pointer all apply live). A command-line flag (`--scale`) wins over its file. One reference page lists every file, key, default and range, kept true by a test.
Round 17 (2026-12-14)
- D101 The system base (owner; new scope, plan area F13): Livspeil is a distribution on Arch with its own choices by default, still the user's to change. Three tiers: **Fixed** (what the desktop depends on: systemd, Wayland, PipeWire), **Default** (Livspeil's choice, tested by us, alternatives only where named and tested), **Yours** (anything else Arch allows: possible, not promised). systemd stays (Arch ships no other; an init change would mean another base). The kernel is Arch's now; later our own configuration and scheduling settings, never a fork. btrfs by default, ext4 allowed. A release is a tested, dated set of Arch packages plus ours, with a snapshot before each update and rollback that leaves personal data alone; not A/B system images, which would take away installing with `pacman`. A default changes only when it improves a measure (boot to desktop, idle memory, idle wake-ups, input latency under load) or something users can feel. Not built: a kernel fork, an init system, a package or bundle format, a separate window manager, a macOS-style filesystem layout, running other distributions' packages. FreeBSD and Darwin were considered and set aside (hardware, games and apps).
- D102 Apps (owner): third-party apps come as Flatpaks, the system from `pacman`, with no format of Livspeil's own. A Livspeil app service owns each app's **identity**, joining its desktop entry, package, processes, windows, permissions and resource limits; every launch goes into its own systemd scope, a window finds its app from its process, and X11 apps and apps started from a terminal need fallbacks. Messages between Livspeil's own parts are typed; no new system-wide bus.
- D103 Springs (owner): spring motion stays available as a style, like any other; Livspeil's own UI and core do not use it. Interrupted motion still continues from its current speed (`DESIGN.md`). The built-in motion profiles resolve to bounded timed curves; explicit spring styles remain available for configured release motion (A49).
- D104 The desktop's scene (owner): the compositor keeps a retained scene and runs animations apart from whoever starts them, so a busy shell or app cannot make them stutter. An app's window is a finished picture the compositor moves and shapes; apps do not hand it layer trees. The animation core is customizable: each kind of change has a style the person sets, a timed curve or a spring, given as data. A change to several windows appears at once, with a timeout for an app that does not answer. The window manager stays in process, behind D97's boundary. Portals and third-party app appearance are Livspeil's own backend (F1.4). The compositor is scheduled ahead of apps under load.
- D105 Direct scanout (owner, A48): by default an app that is the whole screen goes to the screen as it is only when its content type says game or video; any other is composed. `seat.toml`'s `scanout` sets it: `auto` (the default), `on` (any app), `off` (never). This is Hyprland's choice (its `render:direct_scanout` is off by default; its `auto` takes games). Why: on the owner's seat (NVIDIA, XWayland with explicit sync, a displayable layout) fullscreen X11 apps shown as they are showed other apps' content and empty areas, while composing them is clean; the cause on the driver's side stays open (board A50). Composing costs one full-screen GPU pass per frame, nothing on the CPU.
- D106 Interrupting motion (owner; replaces the "Motion Jump" setting): `interrupt` is a property of each kind of motion (open, close, send, move, resize, workspace, fade). `continue` starts the new motion from what is seen, at its speed; `finish` lands the running one at its end at once and starts the new one from there. The built-in default is `continue`, and `finish` for workspace switching. In `motion.toml` a person's setting for one kind wins over their setting for all, which wins over the built-in defaults. A grab by finger or pointer always continues. The kind of the new change decides; the animation core applies it, never each caller.
- D107 A failed GPU frame ends the session (owner, A62): when the renderer fails to draw a frame, the session ends cleanly with the reason in the log; Live does not drop the frame and carry on, and does not rebuild the renderer. Why: a desktop that keeps running on a failing GPU hides the fault and risks a frozen or wrong picture; ending is simple, honest and returns the person to login. It applies to the GPU, not to bookkeeping (D97 stands: bookkeeping errors never end the session).
