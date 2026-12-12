<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# December 5–6 stabilization board

Assessment baseline: `930fa91` on `main`, compared with `f1965f6` (before
December 5's work). This range contains 156 commits and changes 156 files,
with approximately 26,700 added lines. There is one worktree. This is a
cross-component triage of that work, with deeper source inspection of the
surface pipeline; it is not a claim that every changed line has been audited.

The owner reports undersized client content, low frame rate, missing video,
and earlier session termination. These are desktop compatibility failures,
not Firefox-specific requirements. The available session log records a
2560×1440 output at scale 1.0: fractional output scaling alone does not
explain the symptoms. No frame-time measurement or video trace is available
yet. A code defect below is not automatically the cause of every symptom.

## December 12: the flow changed

The owner stopped the patching on December 12: fixes landed one symptom
at a time while Minecraft in fullscreen became unplayable. From now on the
work follows [`desktop-experience.md`](desktop-experience.md): the
experience and its deliverables first (written), then an architecture
document judged against them, then the plan, then seat checks. No fix
lands before the architecture is reviewed, except one the owner asks for.
This board stays the ledger of findings and evidence; its open rows are
listed by deliverable in that document's section 4.

## December 10 handoff: goal, audit and next slices

This section is read first. Everything below it is the history of the
December 5 to 9 work and stays as the evidence record.

How to record evidence (A11): a slice's evidence (the failing test, what
it showed, the suites that pass) goes into the board in that slice's own
commit. No separate commit only refreshes a hash or a test count; a commit
hash is written only where a later reader needs it to find the change.

Seat results (December 12, the owner's rule): when the owner reports on
the seat that something works, the rows it covers are marked done and
seat-verified in the next commit, without asking again. What the owner
reports as still wrong becomes its own row with its own plan.

### Goal

Finish stabilization: every P0 and P1 item on this board is either
verified locally with a focused regression test or explicitly deferred with
a reason, and the owner has accepted the browser cluster (V06) on the real
seat. New protocols and features wait until then. "Finished" means:

- one content path from Floor to Live (complete `SurfaceFrame`s only), one
  acknowledgement path, and no legacy message kept for compatibility;
- no full-window CPU work per frame on the UI thread when a GPU is present;
- no file in the Floor or Live server code above about 1,500 lines, with
  geometry, leases, frame delivery and presentation in their own modules;
- the audit items below closed;
- `make check` passes and `reuse lint` is installed and passes;
- the owner's seat run of Firefox, a GTK app and a video client shows no
  pointer offset, no flicker on focus or resize, working context menus and
  correct fullscreen transitions.

### State at handoff

Codex (Luna 5.6) worked on `main` from December 6 to 9 (464 commits after
`e1d4b98`, about 22,000 added lines in 79 files) and stopped at `ddf2e68`
with a clean tree. Its own summary, kept here in short:

- Stabilized: nonzero `set_window_geometry` for pointer input, child and
  popup offsets; complete surface-tree frames with generation-aware
  acknowledgements, exact buffer leases, bounded GPU hold budgets,
  disconnect reclamation and direct-scanout admission; stale textures and
  stale crops are withheld during geometry changes (`4ea6c27`, `2c08a13`)
  and retained GPU crops are reprojected (`9b099e9`); structured tracing,
  composition counters and presentation-identity tracing; pause and resume,
  cursor-plane retirement, private XWayland sequencing; durable release
  installation and rollback.
- Implemented and locally covered: nonzero `set_window_geometry` pointer and
  popup translation, retained-tree recovery across focus and resize changes,
  stale logical-size/source-crop rejection, retained GPU crop reprojection,
  and fullscreen scene/layout transitions.
- Still not proven on the physical seat: Firefox/GTK/Qt context-menu
  visibility and activation, the complete browser acceptance run, VT
  recovery, AMD and Intel GPUs, and hardware-decoded video.
- The remaining SHM-specific design question is narrower than the original
  browser symptom: a bounded Floor-owned full-source SHM cache is still
  needed if a geometry-only commit must derive a *different* crop from a
  buffer whose last picture was already cropped. Existing SHM retention does
  cover callback-only and same-source `Keep` frames.

The local gate passed at `0bbcab4` (1,737 tests, 11 ignored real-app
probes; `cargo deny` clean; `reuse` not installed, so not run).

### Audit of the December 6 to 9 work

An independent read of the range found the architecture and the
adversarial thinking sound (the surface-tree contract, the fail-closed
frame validator, the release store's crash safety, the GPU interop SAFETY
comments), and the execution too wide: features were added while P0 items
stayed open, the legacy paths were never retired, and about 110 commits
only re-recorded counts, hashes or evidence in docs.

| ID | Priority / state | Finding | Fix |
|---|---|---|---|
| A01 | P0 · Done (December 12), seat-verified | Three content messages (`Picture`, `Buffer`, `Frame`) and three acknowledgements (`FrameDone`, `Release`, `SurfaceFrameDone`) coexist. Live's `Store::set_frame` turns a root-only frame back into the legacy path. R02, R03 and R06 were caused by the paths drifting apart. | Floor emits only `Frame`; Live handles only `Frame` and returns only `SurfaceFrameDone`; delete the legacy variants and their state. Done in slices (December 10): the Floor sends content only as `Frame` (`FromFloor::Picture` and `FromFloor::Buffer` deleted, A01a); content always comes back in its frame (`SurfaceFrameDone`), a repaint with no new content is `Repainted(window)` (`FrameDone` deleted, A01b), and GPU commits Live lets go of are `Release { id, upto }`, the lease return of the revised plan; Live keeps one pending frame per window of any shape (the `fresh` and `gpu` maps deleted, A01c). Seat-verified December 12 at `23bbced`: the owner uses Firefox daily with no blank, cropped or flickering frames, no pointer offset and working menus. |
| A02 | P2 · Open (SHM source-retention gap; no plain-resize withhold observed) | `Pictures::picture` retains the last SHM picture and its GPU-uploaded texture for callback-only and same-source `Keep` frames, so those frames no longer blank the window. But Floor's `Picture` is allocated at `view.crop` and its `SurfaceLayout` records that SHM pictures are already cropped. A geometry/viewport-only commit that changes the required crop without a new buffer therefore cannot derive pixels outside the last cropped picture. | Decided December 10 (work order item 5): one crop rule, not a Floor-side full-source cache. The Floor sends SHM pictures uncropped with their crop in `SurfaceLayout`, as it does for DMA-BUFs, and Live applies the crop for both; a state-only crop change becomes a `Keep` with a new layout. (The December 11 hand-off reopened the cache option; that reversed an owner decision and is withdrawn.) Keep the last good texture during the transition. N90 covers callback-only SHM control frames; the missing regression is a geometry-only SHM crop change with no new buffer. Seat evidence (December 10, `c69141d`): no withhold came from a plain resize. |
| A03 | P1 · Verified locally | A tree of only SHM parts is composed on the CPU on the UI thread: every cached part's pixels are cloned each frame, a root-sized buffer is allocated and every part is blended, whatever changed. Likely contributes to the reported low frame rate. | With a GPU present, compose every multi-part tree on the GPU (per-part textures with damaged uploads already exist); keep the CPU path only for hosts without a GPU. Done: `Pictures::picture` sends every tree to `compose_gpu_frame` when a GPU is attached; changed areas of SHM parts are uploaded into retained per-part textures, SHM-only frames go back to the Floor as soon as they are uploaded, and the GPU path no longer clones the CPU part copies or the whole part cache each frame. N89 fails on the old routing. Frame time on the seat is not measured yet. |
| A04 | Done | `state.rs` is about 6,800 lines with one 3,500-line `impl ServerState`; `pictures.rs` is about 3,200. Functions of 170 to 300 lines: `emit_surface_frame`, `session_host::run`, `nested::handle`. | Mechanical moves into modules (geometry and snapshots, leases, frame delivery, presentation, popups, layers), kept separate from behaviour changes. Done for the files on December 10: `pictures/` (largest file 1,158 lines) and `state/` (largest 1,119), pure moves checked line by line. The long functions (`emit_surface_frame`, `session_host::run`, `nested::handle`) are split with the behaviour changes that touch them. December 10: Live's `Pictures::picture` (223 lines) is a pipeline of named phases, and the Floor's `emit_surface_frame` (209) is 76 lines over `child_part` and `lend_part_content`, which lends a root's and a child's content by one rule (before, two copies differed in order). The Floor's `commit` (164) is a dispatcher over `commit_refused`, `commit_root`, `commit_without_window`, `layer_ready`, `commit_child` and `commit_window_root`. Live's `nested` `handle` (252) is 118 lines of dispatch over 15 messages: the four overlay maps (X11 overlays, layer surfaces, input-method popups, drag icons) kept by the same rules are one map shown through `show_overlay`, and frames and closes are their own methods. `session_host` `handle` (230) is 33 lines of dispatch: presentation feedback, the GPU offered, a screen connected (and its cursor plane), input, a pause and the screen's other messages are methods, and the catch-all's `unreachable!` is gone. `session_host` `run` (313) is 95 lines of setup and a loop over a `Host` (wait, session_message, pump, draw with scan_out_directly and draw_damage); `State::new` builds the starting state. The Floor's `tty` `run` (268, the TTY spike) is 122 lines: `open_gpu`, `output_on` (renderer and swapchain), `insert_session_events`, `insert_page_flips` and `draw` are functions. Live's `view` `render` (209) is 42 lines over `sync`, `drop_finished_copies`, `stage_element`, `desktop_root` and `workspace_dots`. `nested` `run` was listed by mistake: `nested.rs` has no long `run`. The A04 list of long functions in the Floor and Live is done; `livspeil-cmd` `apply_into` (452) is a 257-line dispatch over 29 commands, each arm one graph call, its change and its inverse; the arms that build plans (moves, promotions, attaching, making a definition, rewired moves, transactions) are functions. What remains past 200 lines is outside them (`ui-render` `gpu` `render_direct` is 176 lines, the op loop (its upload, blur uniforms, damage clips and a backdrop's Kawase passes are functions, and one `texture_bind_group` serves surfaces and the first blur level) (`Renderer::new` is 160 lines listing its seven pipelines: its layouts, pipeline builder, sampler and blur probe are functions, and two identical texture layouts are one), `graph` `sync_into`, widget `render`s). Closed (December 10): what is still past 200 lines has its reason: `graph` `sync_into` is a numbered nine-step algorithm over one shared state (marked `too_many_lines` on purpose), `params` `vm::exec` is the interpreter's loop and `compile::call_typed` its one table of typed calls, and the widget `render`s (`tabs`, `node_canvas`, `number_field`, `toast`) are element trees. |
| A05 | P1 · Verified locally | In `emit_surface_frame` a root GPU commit that cannot be described (`gpu_buffer` fails) releases the buffer but leaves it as dirty content, so the next flush releases it again or sends a buffer the client may already be drawing into. The child path does the same case differently (`release_gpu` on a commit never held, which does nothing). | One helper drops undeliverable GPU content: signal its release point, release the buffer once, clear the content. Done: `PartState` tracks `gpu_unsent` explicitly (set by `set_gpu`, cleared by `gpu_sent`), and every replace, fail and unmap path gives the commit back through `ServerState::drop_unsent_gpu`. The audit also found that a child commit superseded while its tree frame was deferred was never released (implicit or explicit sync); `n02b_e_a_superseded_unsent_child_dmabuf_is_released` fails without the fix. |
| A06 | P2 · Verified locally | The "keep the root" rule is written twice (`emit_surface_frame`, `surface_frame_has_capacity`). `tree_presented` is written for children but never read, through a `skip(1)` that is wrong once a child sorts below the root. | One method on the part state; remove the dead write. |
| A07 | P2 · Verified locally | `fs2` (last release 2018) was added for the release store's lock; the standard library has `File::lock` since Rust 1.89. | Use `std::fs::File::lock`, drop the dependency. |
| A08 | P2 · Verified locally | Private XWayland teardown kills an `Xwayland :N` that holds the lock or is its child, but does not check that the lock's owner is this process. | Act only when the lock names this process. |
| A09 | P2 · Verified locally | `surface_compose.wgsl` and `surface_compose_nv12.wgsl` have no SPDX header and no `REUSE.toml` entry; the gate cannot catch it without `reuse`. | Add the headers. |
| A10 | P2 · Verified locally | `session_host.rs` has a production `expect` (it cannot fire, but the rule bans it). | Bind the window in the match instead. |
| A11 | P2 · Done (rule at the top of the handoff) | This board records 26 commit hashes and many test counts; each refresh was its own commit. | Record evidence once per slice, in the slice's own commit; no count-only or hash-only commits. |
| A12 | P0 · Verified locally | Regression from `2c08a13`: an SHM root-only window never records a rendered layout (its texture comes through the legacy `upload` path), so the root-only `Keep` control frame that every frame-callback-only commit produces makes `Pictures::picture` withhold the texture and the host draw the placeholder for that frame. GTK and Firefox commit callback-only frames constantly: SHM windows blink. | The layout check applies only to sources whose crop Live applies (GPU sources); for SHM the Floor already cropped, and the logical size check covers resizes. Regression test through a real SHM client on the GPU host. Done: `rendered_layouts` now records only a crop Live applied (GPU imports and trees with a GPU root); an SHM upload removes it and no entry means current. N90 fails without the fix. |
| A13 | Done (seat-verified December 11: the owner approved it) | Owner's earlier seat run on December 10 at `9c8cc1a` showed the original failure: Firefox flickered during resize and became blank after a focus switch, with repeated `MissingPart` composition failures. The source cause was confirmed: Live dropped retained child parts when a tree became root-only, while Floor later sent `Keep` for those parts. | Implemented in `53fed6c`, `146d374` and `e2d4ce2`: Live retains the shared part cache across tree/root-only transitions, unresolved `Keep` content requests a bounded Floor resend, failed composition keeps the last good texture, and Floor no longer misclassifies a tree-root return as a standalone frame. N91 and N92 cover popup/subsurface shrink-regrow and repeated resize without composition failures or withheld pictures. A fresh physical-seat run is still required; the old failure log remains historical evidence, not current status. |
| A14 | P0 · Done (December 12), seat-verified | A nonzero root or popup `set_window_geometry` previously made drawing and hit-testing use different coordinate origins, producing the reported pointer shift and missed menu clicks. | `popup_surface_origin` and `root_surface_origin` now provide the single visible-coordinate convention used by frame construction, hit-testing, pointer coordinates and IME placement. `n02b_m_a_window_geometry_translates_pointer_and_popup_coordinates` and `n02b_m_a_popup_with_its_own_shadow...` cover the previously failing cases. Physical Firefox/GTK/Qt confirmation remains pending. Seat-verified December 12 at `23bbced`: the owner uses Firefox daily with no blank, cropped or flickering frames, no pointer offset and working menus. |
| A15 | P1 · Decided (D95: popups are a Stage layer, constrained to the Stage) | A menu can extend past its window, but Live composes a window's surface tree into a texture of the window's size and sends pointer input only while the pointer is over the window's content. The part of a menu outside the window is neither drawn nor clickable. The Floor constrains popups to the output (`popup_constraint_target`), so a context menu opened near a window's bottom or right edge can legitimately land partly outside it. | Options: (a) constrain popups to the window's visible rectangle (clipped to the output): clients flip or slide menus to fit, everything drawn is clickable, one small Floor change; a menu larger than its window is still cut. (b) Give popups their own scene element and input region outside the window: menus behave as on other desktops, but the Desk must draw and route input to an element that is not the window. Recommendation: (a) now, (b) when the Desk grows popup elements. |
| A16 | P2 · Verified locally | Every root commit (`commit_window_root`) finds its synchronized children by scanning every surface the Floor knows, of every client, and walking each one's parent chain (`root_of`): work proportional to all surfaces times their depth, per commit, on the compositor thread. With a few busy windows (a browser at 60 commits a second, terminals, popups) the cost grows with the whole desktop, not with the window. | Walk the root's own subsurface tree (Smithay's `with_surface_tree_downward`, bounded like `collect_surface_tree`) instead: the same set (popups are not subsurfaces in either), cost proportional to the window. Test first: a counting test that a root commit visits only its own tree, and the existing synchronized-subsurface tests unchanged. Done: `commit_window_root` walks the root's subtree with `walk_surface_tree_bounded` (deterministic order, bounded, warns when truncated). No counting test: it would need a visit counter in the server only for the test, and the change is structural (the same set, found from the root down); the synchronized-subsurface tests and the Floor and Live suites pass unchanged, with no lock re-entry in the commit callback. |
| A17 | P1 · Done (December 12), seat-verified | Seat log, December 10: twice in Firefox's first 21 seconds a GPU composition failed with `ImportUnavailable` and the next host frame showed the placeholder (`window shown without a picture ... reason=Size`). Neither "cannot acquire" (fence) nor "import refused" was logged, so `ensure_imported` found no planes for the buffer: it released the commit and asked the Floor to resend, which recovered. Each failure came a millisecond after the Floor reopened the render node (`reopen_if_due`, logged by Smithay as "Unable to become drm master"; 70 reopens in 44 minutes). Known ways planes go missing: `discard_pending` during a session pause drops them while the Floor still counts them as sent (`gpu_sent`); a buffer forgotten (`Forget`) while a frame names it. The reopen link is unexplained. | Reproduce in the nested suite: a client that commits new DMA-BUFs with explicit sync until `REOPEN_IMPORTS` triggers a reopen, asserting no composition failure; then a pause and resume with a held buffer. If planes dropped on pause are the cause, the Floor should forget `gpu_sent` for buffers Live discards (one plane ledger), so the next frame carries them. Also count the reopens: 70 in 44 minutes means Firefox imports a timeline about every 40 seconds or disconnects clients. Found (December 10): a client may destroy a GPU buffer it committed (a swapchain made again, as at Firefox's first resize), and the Floor tells Live at once (`Forget`); Live's `Store::forget` dropped the buffer's planes and `tidy` its import while a waiting frame still named it, so that frame could not be imported: a placeholder (a tree) or an older picture (a root shown alone), then a resend. The render-node reopen was a companion of the swapchain rebuild (new timelines), not the cause. Fixed: a destroyed buffer stays usable while a waiting frame names it (`names_buffer`): its planes stay until `prune_forgotten_planes` finds no frame naming it, and `tidy`, the post-composition prune and `release_after_gpu` keep its import meanwhile. Test: `n93_a_buffer_destroyed_after_its_commit_is_still_shown` failed before (the window kept an older picture). The reopens are by design and harmless: the session log to 11:40 (74 minutes) has 127, each logged by Smithay's `DrmDeviceFd::new` as "Unable to become drm master" (a render node has no master; the warning is noise there, and is kept because the TTY backend's primary card uses the same call). They come in bursts of up to 14 a minute while windows resize (every 32 timeline imports, at most once a second, plus one per client disconnect), and no composition failed after the first 21 seconds. Seat-verified December 12 at `23bbced`: the owner uses Firefox daily with no blank, cropped or flickering frames, no pointer offset and working menus. No placeholder frame was seen on start. |
| A18 | P1 · Done (seat-verified) | Owner's seat run on December 10 at `c69141d`: A13, A14 and A17 checks passed (Firefox resize, switching, menus near edges, smoothness, a VT switch). Then a Firefox window opened from Hyprland on another console showed up in Livspeil (Firefox hands a new window to its running instance) and was blank after coming back until it was moved: the log has 9 `MissingPart` composition failures and 512 frames without a picture for window 3 over 12 seconds after the resume. Cause: a pause gave back every frame Live received (`discard_pending`), so the window's new GPU subsurface reached Live only as a lease it returned; resume's `resend_all` could not resend a GPU commit already given back, and Firefox's next frames kept that part. | Pause stops drawing, not accepting: Live holds the latest frame of each window while paused, as when the host is busy, so every part a later frame keeps is one it holds, and clients get no frame callbacks until it draws (before, they were answered and clients drew into the void). `discard_pending`, `discard_all_pending` and resume's resend are deleted. Test: `n94_a_part_first_shown_during_a_pause_is_drawn_after_resume` failed before (2 missing-part failures). Not verified: a seat run with a VT switch while a window opens or grows a subsurface. Seat run 2 (December 10, session 1 of build 21a3a05): a VT switch away and back (paused 16:42:03, resumed 16:42:12) with clients open; the log has no MissingPart failures and no withheld frames, and the owner reports it worked. |
| A19 | P1 · Done (seat-verified) | Owner's seat run on December 10: with Livspeil on tty1, Hyprland started on tty2 and Firefox opened there; Livspeil exited and Hyprland's portal (`xdg-desktop-portal-hyprland`) crashed in libwayland-client at 20:18:17 as the Hyprland session ended. Livspeil left no core dump (it exited, not a signal); its log was overwritten by the next `make session`, so why it exited is unknown. Found meanwhile: Livspeil published its display to the user manager's activation environment only at start and restored the start values at exit, even after another session published its own: a resumed Livspeil left D-Bus-activated apps on the other session's display, and an exiting one clobbered the other's. | `SessionEnvironment::resumed` publishes again on every resume; the restore at exit happens only while `systemctl --user show-environment` still names this session's display (`names_display`, unit-tested). The exit itself needs its log: reproduce, then read it (A20). Seat run 2 (December 10, build 21a3a05): the owner opened Firefox in Hyprland on tty2 while Livspeil ran on tty1; Livspeil kept running and resumed cleanly, and the log has no errors. |
| A20 | P1 · Done (seat-verified) | A crash on December 10 lost its evidence: `make session` piped the session through `tee` into one `session.log`, which the next session truncated (a first stopgap kept one previous log, 63c7157). | A session writes its own log (`session_log`): `~/.local/state/livspeil/logs/session-<number>-<start, UTC>.log`, the next number, created new and never overwritten; `latest.log` links to the newest; the newest 50 are kept. The session's stderr is the file (rustix's safe `dup2_stderr`), so the apps it starts write there too, as they did through `tee`; the log starts with the session's number, version, build commit (`LIVSPEIL_BUILD_COMMIT`, from a build script), pid and arguments, records how it ended, and every panic is logged with its place, thread and backtrace. The console prints where the log is at start and end. `make session` no longer pipes. Unit tests: names, numbers, retention, a second session's new file and the link. Not verified on the seat. Seat run 2 (December 10): session 1 wrote `logs/session-0001-2026-12-10T16-40-43Z.log` with the header (commit 21a3a05, pid, arguments), `latest.log` linked to it, and Firefox's own stderr lines landed in it. |
| A21 | P3 · Done | Owner's rule (December 10): generated IDs are UUIDv7 (time-ordered). Checked: the one generator, the graph's `NodeId::new`, is `Uuid::now_v7()` (the kernel spec requires it); the other UUIDs are fixed (nil, max) or derived from a seed, and no v4 or other generator exists in the repo. | New IDs use `Uuid::now_v7()`; derived IDs stay derived (they must be stable). |
| A22 | P1 · Done (seat-verified December 12: the owner opened Firefox's menus) | Firefox's menus (context, app menu, drop downs) were clickable but never drawn. GTK and Firefox draw a menu's content in a subsurface of the popup surface; the Floor took a popup for one surface, so a commit to that subsurface found no window and its buffer went back unshown, and the window's frame carried only the popup's own, transparent, surface. Found from the owner's Debug save: every menu picture Live got had no visible pixel, and the tree had nothing under the popup. Earlier hypotheses (GPU menus, opaque pages, frame callbacks, lost damage, redraw) were wrong; the synthetic menus built for them draw into the popup surface itself, so they passed. | A popup is a surface tree, like a window (`60124a1`): `commit_root` gives a tree topped by a popup to its toplevel, `commit_child` applies a surface's synchronized subsurfaces with it, `collect_popups` collects each popup's whole tree. Test N111. Cleanup after it: the menu cases are recorded in the test plan (N95 to N111) and live in `tests/nested/menus.rs`; N101 and N104 are gone (N105 covers both); the GPU tests share one `Rig`; a duplicate debug log of a window's parts is gone, and the per-part picture trace forgets closed menus. |
| A23 | Done (seat-verified December 11: the owner approved it) | Owner's seat run 2: a new window often opens very small (an app such as Firefox reuses the last size it saved, which can be a small tile's); and a window opened as a tile keeps its tile's place when the workspace switches to floating (or it is floated), because a window that never floated floated where its tile was. The owner asked for an optional memory of each app's size, and opening centred or where it was. | One rule in the desk: every window has a floating place from the moment it opens (where it would have opened floating), so ending its tile puts it there; the "lifted off at 80%" and "where its tile was" fallbacks are gone. A window opens at a rule's size, else its app's last floating size (`remember_size`, default on), else its own size unless it is under a sixteenth of the area, a quarter of its width by a quarter of its height (then 60% each way); centred with the cascade, or with `open_position = "remembered"` where its app last floated. The desk keeps each app's last floating place (`Places`, at most 256 apps); Live keeps them in `~/.local/state/livspeil/places.toml`, written atomically when a window closes, through one state-file helper shared with the launcher's recents. Tests: g07, g12, h12 changed to the new rule; p01 to p05, the places unit tests and a Live test that places survive a session. Not verified on the seat. |
| A24 | Done (seat-verified December 11: the owner approved it) | Owner's seat run 3: spotify-launcher installed with yay during a session was not in the launcher. Live read the installed apps once, at start. | `apps::Installed` keeps the `applications` folders' modification times (and of up to 64 subfolders each); when the launcher opens and one changed, the apps are read again (a few `stat` calls otherwise). `Launcher::watch_installed` replaces the one-time `set_apps(apps::installed())` in `main`. Test: an app whose `.desktop` file appears later is offered. Not verified on the seat. |
| A25 | Superseded by A26 | The Firefox popup can be interactive while its pixels are invisible; logs alone do not identify the first lost stage. | The forensic debugger is mounted as a topmost, pointer-transparent Live layer with bounded scene/layer snapshots, a 256-event causal ring, selection, freeze, spatial geometry and a structured, read-only `ui-core::App::ui_inspection` adapter. The `Floor/Pictures` adapter now adds per-surface source kind, generation, pending/showing state, logical/rendered geometry, crop, normalized source UV, per-part opacity/alpha evidence, composition/import/refusal/withheld counters and resident storage; `--session` adds output submission/presentation/vblank, final scene transform/clip/opacity, conservative opaque coverage/covered-by command, explicit unknown occlusion attribution for non-rectangular/transformed/translucent/text/icon/wire/unknown overlaps, logical per-layer damage attribution, exact submitted physical-damage rectangle indices and bounded physical-damage evidence. JSON and line-oriented text exports are available from the debugger header under the versioned `livspeil.debug.v1` schema, with bounded records and malformed-float sanitization. Checked-in fixtures assert the invisible-popup, focus/resize-flicker and fullscreen-crop evidence paths. Scene tracing, UI traversal and pixel probes are enabled only while the forensic trace is open; the normal render path performs neither. Remaining discriminator: physical-seat correlation and shape-aware coverage where a renderer-proven contract exists. See `docs/livspeil-debugger.md`. |
| A26 | Done (December 11) | The forensic debugger added after the December 10 hand-off (`de73197` to `579c4b2`, about 5,200 lines: `debug.rs` 2,276, `debug_view.rs` 1,490, hooks in `pictures`, `session_host`, `live`, `view`, `keys`, and `ui-core::App::ui_inspection`) did not fit Livspeil's vision (owner, December 11). It was a second evidence model beside the session log and `Counts`; it did per-frame work while closed (`note_part_evidence` built a `Vec` per window per frame, `publish_scene_evidence` a `HashMap` per draw) although its entry said it did none; `debug.rs` was past the 1,500-line limit; and it did not find A22's cause. | Removed in one commit (all eleven debugger commits reverted; the board kept its current text). Kept: the composition tests N95 to N108 and the debug-level part and picture trace in the session log. The replacement is A27. |
| A27 | P1 · Prototype (seat look and feel pending) | Owner's direction (December 11): the debugger is a mode, like Live, not a layer drawn over it. Entering it does not stack a second surface: the desktop itself shrinks (like an overview opening) and the debugger's panels take the space freed on the top and right. The same mode transition is the one Dream Mode will use later. | Plan first (`livspeil:plan`): the mode model shared by Live, Debug and later Dream (who owns the desktop's scene, how the shrunken desktop keeps live input and pictures), the transition, what the panels show (only facts Live already owns: `Counts`, window and part state, the session log's events), its cost when closed (none) and when open, then a prototype. Prototype (December 11): `mode.rs` (`Mode`, `stage`, `ModeView`, `HostFacts`), mod+Shift+D, the top panel (output, workspace, window count) and the side panel (windows; the picture store's counters in nested and session Live), `Transition::Settled` in ui-core. Found and fixed on the way: title-bar and resize drags used screen distances, so a window under any desktop transform did not follow the pointer; they now map through the desktop element (`DesktopDrag`). Tests: j54, j55, `stage` unit tests, the settled-spring test. |
| A28 | P0 · Built (slices a to j); seat verification and the follow-ups below | Owner's rule: build Livspeil's debugging tool completely now, a full suite, so every part of the codebase can be investigated with it step by step as work continues, instead of adding ad hoc traces per bug. | The Debug mode (A27) is its home. Plan it (`livspeil:plan`, research how existing inspectors and compositor debug tools do it, judge, fit) as one evidence model with an inspector per subsystem: Floor protocol objects (clients, surfaces, roles, buffers, popups, grabs, sync points), Live's pictures (each window's parts, sources, crops, textures, what was composed and why), the scene and damage (what is drawn where, what changed), input (where the pointer and keys went and who took them), Desk policy (layout, rules, places), output and timing (frames, presentation, scanout), the session log (structured events, filterable), and later the kernel graph and Dream. Rules: zero cost while closed; bounded memory; facts are read from their owners on demand, never kept as a second copy; selecting a window highlights it on the shrunk desktop; snapshots can be frozen and saved for a bug report. Slices a and b (December 11): the `livspeil-inspect` crate (headless, no dependencies: `Inspection`, `Row`, `Subject`, `Inspect`, `Inspector`; bounded rows, depth and text, client text escaped), Desk's inspector (output, area, focus, places, each workspace and its windows), and the Debug panel drawing any inspection (Desk's and the host's picture counters). Slice c: the renderer answers the Debug mode's ask at its next frame (`PicturesReport`, one flag read per frame): each window's desktop surface, generation, size, tree or single surface, waiting frame and each composed part's place, crop, logical size and source; `Pictures` keeps each window's last composed parts (allocation reused), which replaces the debug-only part trace's state. Test N109. Slice d: `ToFloor::Inspect` / `FromFloor::Inspection`; the Floor answers on its thread with the output, seat (focus, pointer, popup grab, constraint, drag), memory held per client, buffers in flight, XWayland, and each window's shell, client, configure handshake, content ledger per part and popups. Live's `FloorReport` keeps one ask in flight and shows the latest answer; `Modes::add` takes titled sources (Pictures, Floor). Subjects split into `Surface` (Desk) and `Window` (the Floor's id). Test N110. The rest of slice a: the side panel is tabbed (Desktop, then each host source; `Tabs` bound to a model) and scrolls; only the visible tab is asked, and the panels re-render only when its answer changed; a row about a subject is selected by a click and the selection goes when the tab changes or the subject leaves the answer; a silent Floor is marked "no answer" after a second; pressing the panels leaves keyboard focus with the desktop (it had stranded focus on the widget root, cutting off every desktop key, shift-d included); the shrunk desktop has rounded corners and a hairline edge. Tests j56, `floor_report` and `mode::debug` units, golden `debug-mode`. Not yet: rows are not virtualized (up to 2,048 elements, rebuilt only on change), no keyboard navigation in the panels. Slice e, first part: the selected subject is outlined on the shrunk desktop in the focus-ring colour, under the desktop's transform and out of the pointer's way: a desk surface by its frame (its corners from `frame::frame_radius`), a Floor window or part through the host's `Locate` (the pictures know each window's desk surface and each part's place in its content, from `live::content_rect`, the rule configures already used). The composed-parts record moved from the renderer to the store and is written for the CPU path too (it was GPU only), which removed the inspector's fallback to `frame_layouts`. Tests j57, N109 (the menu part located), golden `debug-mode-selected`. Slice h: `log_ring`, a tracing layer beside the session log's writer (each with its own filter now) keeps the last 512 events from every thread, the Floor's included: INFO and above always, DEBUG from Livspeil's crates only while the Debug mode is open (`Modes::on_debug`; its filter is asked per event, never cached), each line cut to 400 characters; the Log tab shows them newest first with UTC time, level and module. With it A22's part and picture trace reads on the seat without restarting at debug level. Tests: `log_ring` units, j54 (the hook). Next: the damage overlay and the switches together (j: the host draws the overlay after damage is computed and adds the last overlay to the next damage), input (f), timing (g). Slice i: Freeze (top panel) stops the refresh of the visible report until Resume or the mode closes; Save writes every report (the visible one as shown when frozen) and the recent log in full to `$XDG_STATE_HOME/livspeil/debug/<UUIDv7>.toml`, whole or not at all (`state_file::write_atomically`), off the UI thread, keeping the newest 50 saves and leaving other files alone; `mode::save::load` reads one back with a typed error. Tests: `mode::save` units (round trip, pruning, a non-save refused), j58 (freeze), goldens `debug-mode*` (the buttons). Not yet: a viewer for saves in the panel. Slice f: a built-in Input tab after Desktop: the pointer and its hold, the element keys go to, the focus ring, Desk's focused window, and the last 32 key, button and scroll events seen by the mode's root on their way down while the panels are up (moves counted; forgotten when the mode closes). Typing stays private: a character or Space without a modifier other than Shift is recorded as "a character". The refresh and Save share one rule for a tab's report (`debug::ask`). Tests: `mode::input` unit, j59 (a click and a hidden character), goldens `debug-mode*` (the tab). Slice g: on the seat a Timing tab reads the frame and presentation facts the session host keeps (and logs at exit): frames drawn, refresh interval, direct scanout, variable refresh, the frame in flight, vblanks shown and missed, the presentation ledger, input-to-present percentiles; answered at the host's next frame through `mode::HostReport`, the one asked-and-answered slot, which the Pictures report now uses too (the store's two ad hoc fields went). `session_host.rs` (1,742 lines) became `session_host/` with `timing.rs` beside it. Tests: `HostReport` and `session_host::timing` units. Slice j: `mode::Switches`: a host offers the switches it implements and the panel shows those as toggles; each change is logged and every switch turns off when the mode closes. Live offers Slow motion (the app's motion speed at a fifth, given back unless the motion configuration changed meanwhile); the seat offers No scanout (always compose; variable refresh still follows what covers the screen) and Show damage (each frame's damage tinted neutral on top, from the desktop's own scene so it never feeds itself; last frame's tint is in the next damage, which also erases it when off; the quads are appended and truncated like the HUD's, nothing copied; `session_host/overlay.rs`). Tests: `switches` and `overlay` units, j60, goldens `debug-mode*`. Follow-ups: opaque-region overlay, a viewer for saves, keyboard navigation and virtualized rows in the panels, Debug's extents (D95 question 2). Not verified on the seat: every tab's content, the switches' effect on a real screen, legibility. |
| A29 | P1 · In progress (slices 1 to 3 and 7a to 7c built, 1 seen on the seat; overlays and grids next) | Owner (December 12): in the Debug mode the uniform shrink of the stage left a band at the top as tall as the screen's shape made it, wasted space; the owner wants the desktop on a canvas instead, zoomed and panned freely, an emulated screen of any resolution, resizable panels, and a bottom panel for the tools that show time. | The design and slices are in "A29 plan" below; D95 question 2 is answered by it (`specs/livspeil-desktop-layers-spec-v0.md`, section 3a). Slice 1: `mode/canvas.rs` (`Framing::{Fit, Free}` on `livspeil-ui-layout::Canvas`, the pan limit, 100%, the element transform; units), the side panel in a `DockView` under a 56 px header, the stage clipped to the canvas through a wrapper that keeps screen coordinates, mod+scroll, scroll and drag outside the frame, mod+0, mod+equal and mod+minus (now desktop keys, never passed to a client), Fit and 100% in the header; the canvas zoom rule shared with the node canvas (`livspeil_ui_widgets::scroll_zoom`). Deleted: `mode::stage`, `Stage`, `DEBUG_SIDE`, `MIN_SCALE` and the bottom-left anchoring. Tests: j54, j55 and j61 (zoom about the pointer, plain scroll left to the desktop, pans, Fit, a splitter drag refits, reopening fits), goldens `debug-mode*`. Slice 2: `mode/timeline.rs`: `Timeline`, a bounded record (600 frames) filled only while the mode is open and held still by Freeze; the seat's session host claims it and marks each frame (interval from the frame scheduler, work on the UI thread, composed, scanned out or kept, damaged share, vblanks missed), elsewhere the mode's tick marks the interval. The bottom panel (`DockView`, 160 px, resizable) shows a summary line and the last 300 frames as bars against the budget line. Cost: open, about 300 elements rebuilt four times a second (about 2 ms each in a debug build); a plot primitive in ui-core (many quads from one element) is the better shape and the event lanes (slice 5) will want it. Tests: timeline units, j62, j54 against the bottom panel, goldens. Slice 3: `screen.rs`, the one rule for the desktop's screen (`screen(emulated, viewport, scale)`: logical size and scale, the real screen's unless emulated; bounded: 320 to 7680 px a side, scale 0.5 to 4), held by `Live` (`set_emulated`); Desk's output (`DesktopView`), the scale the Floor gives its clients (`nested::pump`) and the frame on the canvas read it. The header has Resolution (presets) and Scale selects; closing the mode gives the real screen back. The custom size and the monitor's own modes (slice 4) are next to it in the toolbar. Tests: `screen` units, j63 (portrait 1080 x 1920, then 2x: Desk's output 540 x 960, the frame's shape, the header, closing restores). Slice 7a: `mode/viewport.rs`, the viewport bar (36 px, above the canvas) with Pick, Lock input and Lock view, the Resolution and Scale selects and the zoom, Fit and 100% (moved from the header, now 40 px). The options act in the canvas's input filter (`gestures`, `locked_keys`) and turn off on close. ui-core: a press stopped in the capture phase is claimed by the element that stopped it, so nothing below it is pressed, dragged or clicked by it (before, the drag and click targets were chosen regardless); nothing else stopped presses in capture. The options are icon toggles (the owner's rule: the outline `basic/` icon off; the filled one on a lighter pill on; `IconButton::toggled_icon`), with their labels as tooltips: Pick `bx-cursor-click`, Lock input `bx-lock`, Lock view `bx-pin`. The whole Boxicons core set (npm `@boxicons/core` 3.0.0, MIT, 4,063 SVGs in `basic`, `filled`, `brands`) is vendored byte-for-byte in `assets/icons/boxicons-core` with its license, so no icon needs vendoring again; only registered names are embedded. The icon parser now reads that package's forms (a 24 by 24 size instead of a viewBox, header attributes, `class` without a stylesheet); every file parses but `brands/bx-github` and `brands/bx-whatsapp` (even-odd fills), which a test lists. Then the single source (the owner's call): the 49 icons of the website's 3.0.8 set (CC BY 4.0, `assets/icons/boxicons/`) were deleted and every use renamed to the core set's `filled/bx-...`; one naming scheme, style in the name (`basic/`, `filled/`, `brands/`). 34 of the 49 have different path text in the core set; every golden that draws them (gallery, menus, popovers, Live's frames, launcher, notices) stayed within tolerance, so they draw the same; only the icon contact sheets changed (their labels). Slice 7b: Lock layout and Lock desktop keys, Live's locks, enforced where the rules live. Desk owns the layout lock: `Desktop::set_layout_locked`, and `command` refuses every person's command that `Command::changes_layout` names (an exhaustive match, no wildcard: a new command must say) with `Refused::LayoutLocked`; clients' own requests still apply. Frames do not start a drag or resize while locked (`frame::movable`). The key lock is a Live flag read by the desktop's key routing: `keys::is_live_key` takes Live's keys only if unlocked or the Debug mode's own (`keys::is_debug_action`, also used by Lock input), and a locked desktop key is stopped even when no client takes it, so its action never runs. Closing the mode unlocks both. Icons `bx-layout` and `bx-keyboard`. Tests: desk d10 (refused, nothing moved, focus and a client's size request still apply), j65 (drag and mod+F held by the layout lock; mod+F passed on, Debug zoom and leaving still work under the key lock; unlocked after leaving; it fails with the key lock broken). Slice 7c: window drawing. `drawing.rs`: one `Drawing` model (windows in full, content only, outlines, or hidden; labels on or off), created with the desktop and read by every window view, which draws itself as it says on the frame's layer (so moves and fades still animate); clients are never told, Desk is unchanged. The viewport bar's four radio toggles (`bx-window`, `bx-image`, `bx-border-outer`, `bx-eye-slash`) and a labels toggle (`bx-tag`) keep the choice between openings and apply it only while the mode is open; closing draws everything in full. Outlines draw the window, its title bar and its picture as hairline rectangles with a label (name and surface id); popups are not drawn yet as their own rectangles. Not built: the Scene and per-layer toggles, which wait for the D95 split (Live draws no Scene yet and the layers are not separate). Tests: j66 (each drawing, labels, the desktop unchanged, full again on close, remembered on reopening), goldens `debug-outlines` and `debug-content-labelled`. Tests: ui-core `a_press_stopped_in_capture_neither_clicks_nor_drags_below`, j64 (Pick selects without closing or moving, Lock input holds a drag and mod+F, Lock view holds mod+scroll, closing clears), j54 against the bar, goldens. |
| A30 | P1 · Planned (approved December 12) | Owner: the logs should be a standard structured format (JSON, as Loki takes it), and the logging one system-wide, reusable tool, simple and clean. Today the session file mixes Live's text lines, the Floor's and whatever apps and libraries print to the inherited stderr. | D96; the plan is "A30 plan" below. |
| A31 | P0 · Done (December 12), seat-verified | Owner, on the seat with A29 slices 1 to 7b: the Debug mode was slow and laggy, a CPU core stressed and the GPU busier. Cause (`session_host/mod.rs`): a frame that presents nothing (it changed nothing, or direct scanout already shows it) gets no vblank back, and `Pacing::may_draw` only waited for a presented frame's vblank, so while any animation asked for frames `wait()` returned zero and the loop built frames back to back as fast as a core goes. The Debug mode's tick is an animation that never ends (it refreshes the panels every 0.25 s), so it always spun; any idle animation would. A headless probe confirmed the mode asks for a frame every refresh (240 of 240) where Live asks for none, each about 0.05 ms, so the cost was the spin, not the frames. Fix (the rule, in one place): `Pacing::drew` after every frame; one that presented nothing rests one refresh interval (`Pacing::rest`, obeyed by `may_draw` and `wait`); a presented frame, a new screen, a pause or a resume ends a rest. Test `a_frame_that_presents_nothing_rests_a_refresh`. Next: a timer in ui-core (`after(duration)`, hosts sleeping until the next deadline), so the Debug mode's refresh and delays such as the tooltip's stop asking for frames at all. Not verified: the seat (CPU use with the mode open). Seat-verified December 12 at `23bbced`: the owner reports the Debug mode smooth. |
| A32 | P0 · Done (December 12), seat-verified | Owner, on the seat after A31: the Debug mode still lags and skips frames, without the CPU load; Live mode does not. Known: (1) not new with the canvas: every session that ended in the Debug mode logged slow input to screen (p95 0.3 to 8 s in sessions 11, 12 and 14, the A28 mode, and 0.4 to 0.6 s in 16 and 17); sessions that ended in Live were 3 to 5 ms at p50. The latency ring holds the last 1,024 inputs, and an input that changes nothing waits for whatever frame comes next, so the tail is part bookkeeping. (2) Building the UI is not it: a headless probe (release, 2560x1440, four windows, the pointer moving, both tabs) found no Debug frame over 0.8 ms to build or paint, against a 6 ms budget at 165 Hz. (3) The owner's last report: every frame composed (no zero-copy), about 33 presented a second while typing. (4) Saves lost the evidence: the Timing, Pictures and Floor reports are answered at the host's next frame or over the Floor's channel, and Save wrote at once, so they were empty. Done: Save asks every report, then writes 0.3 s later from the mode's tick (`Saving`, `SAVE_WAIT`; the button shows Saving... meanwhile); the frame timeline goes in as a Frames report (every frame: interval, work, compose, how it was drawn, damage share, missed vblanks); `FrameMark::compose` splits each frame's work into building and composing. Found by the owner's save (commit 6a2d7da): about every 32nd frame, at the mode's 0.25 s refresh, spent 35 to 165 ms building (compose under 0.5 ms; every other frame about 1 ms), damaging the timeline plot (2% of the screen). Cause: ui-core's damage `simplify` searched every pair of rectangles for each merge, cubic in their count; the timeline's 300 bars all move each refresh, so about 1,000 rectangles. The headless test host does not run the session's damage, which is why the probe missed it. Fix (the rule, in ui-core, for every host): past `PAIRWISE` (32) rectangles, `coarsen` first merges neighbours in reading order (64 px bands), O(n log n), then the exact pairwise merge runs on at most 32. Test `many_changes_at_once_cost_about_their_count` (600 changing bars: 7.9 s before, under 200 ms bound after, every change covered). Left: the timeline plot draws a fixed 300 bars (about half a wide pane) and the owner saw it overlap the pane's top; the next slice. Not tested end to end: Save itself (a test would write into the real state directory; the directory is not injectable yet). Seat-verified December 12 at `23bbced`: the owner reports the Debug mode smooth, without lag or skipped frames. |
| A33 | P1 · In progress (December 11) | The Debug mode's layout as cards on a ground (owner, December 11, after Affinity's layout): a Shell mode bar across the top (the D95 top slot, claimed by Debug now and Dream later: a segmented Live · Debug · Dream switch, Dream disabled; the context; Slow motion, Freeze, Save), fixed height, not resizable; under it the stage and the right and bottom panes as rounded cards on black, 8 px apart, each on the new `Material::Pane` (opaque, no backdrop, the menus' rim; owner chose the rim). The gaps are the splitters: a hovered gap fills faintly, a dragged one shows a grip; whether a side resizes is the mode's (`DockSide::resizable`, `DockView::fixed`; Debug: right and bottom). The stage card holds the viewport bar on top and a status strip at the bottom (zoom, the pointer in desk coordinates, the window under it); one geometry function places the shell, cards, bar, canvas and strip for both drawing and input (today three copies: the header, `canvas::area` and the dock). The timeline becomes a `FrameGraph` widget drawn from one element (not 900), filling the pane's width and height (owner: bars took half the width and overlapped the pane's top). Components for later: a vertical tool rail, collapsible property sections, a navigator, steppers. Slices: (1) dock gaps, cards, fixed sides [done]; (2, 3) the Shell mode bar (`mode/shell.rs`, `SegmentedControl::segment_disabled` for Dream), the stage card, one geometry (`mode/frame.rs`: shell, body, stage, bar, canvas, status; `canvas::area` reads it, `DEBUG_TOP` deleted), the status strip (`mode/status.rs`: the pointer in desk pixels and the window under it, redrawn only when that changes), the canvas a darker well in the card [done, j67]; (4) the timeline fills its panel [done, j68]: one slot a frame across the plot's width (the whole record, newest at the right), heights as shares of the plot, which grows with the panel (least 24 px) instead of a fixed 96 px; two elements a bar at most (was three); without gaps, bars read as an area chart; a ui-core primitive that draws many quads from one element (for this plot, sparklines, histograms) is the follow-up; (4b) the mode change as one motion (owner: the panels close toward their sides while the stage grows, in step) [done, j69]: built into the kit, not the mode (owner: Livspeil builds a full GUI kit, Debug is one user): `DockView` presence (`set_present`, `absent`, `presence`, `shown_dock`, `shown_margin`, `margin`, `center_card`) closes every panel toward its edge, the gaps, the margin and the center card's corners on one spring (large, without overshoot; instant under Reduce Motion), stepped at the frame's start so every view in a frame reads the same value; the layout model's gap never exceeds its panel (`gap.min(size)`, the widget's rule). The Debug mode reads it: `frame` places the mode bar, the margins, the viewport bar and the status strip by presence, and the desktop's frame moves between the screen and its settled place by the same presence, so it never leaves the canvas; a key mid-way turns it around from where it is. (5) docs (the D95 spec, `docs/widgets.md`). Not verified on the seat: the feel of the gaps, the material on the real screen. |
| A34 | P0 · Done (December 12), seat-verified | Owner, on the seat: feh started fullscreen (its own fullscreen, not Fill) was drawn glitching, with frames of the windows below over its picture. Found with real XWayland (a probe, since replaced by tests): an X11 app's fullscreen never reaches the Desk. (1) `feh -F`, mpv, SDL and Wine games set `_NET_WM_STATE_FULLSCREEN` before mapping, the EWMH initial state; Smithay leaves that property to the window manager, and the Floor never read it. (2) XWayland is one Floor client, so one Desk client, and a client may focus only its first window: after the session's first X11 window, every X11 app opens unfocused and asks for attention. The Desk refuses fullscreen to a window without the focus, so even the client message (feh's `f` key) is refused until the person clicks the window. feh's window was a framed floating window clamped to the output, under the focus of another window, while feh drew for the whole screen. Ruled out on reading: draw order (the stage draws the Desk's stack, fullscreen last; `render_damaged` keeps that order inside its scissors) and XRGB alpha (opaque in the Floor and the shader). The damage history returns Full for a buffer older than it keeps. | Experience: an app that starts fullscreen (feh -F, mpv --fs, games: X11 and Wayland) opens fullscreen and focused; one toggled by the person (F11, feh's `f`, Escape: add, remove, toggle) follows at once; every X11 app the person starts gets the focus, as a Wayland app does; a window an app opens behind the person (a second window of an app already running) asks for attention and does not cover the screen. Built as planned, in one commit, since neither slice gives the experience alone. Slice 1 (Floor) reads a mapping X11 window's `_NET_WM_STATE` (bounded, typed, through a Floor-owned connection to its own XWayland display, never `DISPLAY`) and replays a fullscreen wish after `Opened`, the rule an xdg window's pre-map wish already follows (`wants_fullscreen`); it counts mapped windows per X11 client (the resource base of its window ids) and marks an app's first shown window `new_app` in `Opened`. Slice 2 (Desk, Live): a client's right to focus becomes a count of grants: one at connect (a person's launch), one more for each `new_app` (`Desktop::launched`, backend only, so no client can grant itself the focus), each spent by a window that opens. Tests through real XWayland: a second X11 app opens focused; `-F` opens fullscreen; the client message adds, removes and toggles; a second window of the same app opens unfocused and is refused fullscreen; a Wayland app asking fullscreen before its first commit opens fullscreen. Not covered, noted: legacy fullscreen without EWMH (a borderless screen-sized window), the initial maximized state (the Desk has no maximize yet), `_NET_WM_FULLSCREEN_MONITORS` (one output), and the one-frame scanout drops seen in the December 11 23:15 save (a fullscreen 2560x1440 client composed once every 60 to 70 frames), which need their own trace; and XWayland's 64-window limit, which all X11 apps share (one Desk client). Evidence: X02, X03 and X04 through real XWayland, N116 and the Desk's B15. Without the initial-state read X03 fails; without `new_app`, or without Live's grant, X02 and X03 fail. N116 and X04 passed before: they guard the Wayland and message paths. Not verified: feh itself on the seat, and whether the glitch the owner saw is gone with it. Seat-verified December 12 at `23bbced`: feh opens fullscreen and focused; the frames of the windows below no longer show. A flicker while feh switches images remains and is its own row, A38. |
| A35 | P1 · Done (December 12), seat-verified | Owner, on the seat: after dragging a Debug panel's gap, Super+Shift+D did nothing until something else was clicked. Cause, a kit rule: a press focuses the nearest focusable element or clears focus (`app.rs`, pointer down), and with nothing focused keys went to the window root alone, past every app handler; the Debug mode patched it with `keep_desktop_focus` on four regions, and the gaps (the dock's own) had none, so any non-focusable chrome could cut an app's shortcuts off. Fix: ui-core `Element::focus_home`, the window's home for keys: with nothing focused, keys (with the home's contexts), text and actions go there as if it were focused; Live's desktop is the home. The Debug mode's chrome is one region with one `keep_desktop_focus` (for controls that take focus), not four. Tests: ui-core `with_nothing_focused_keys_go_home` (mutation-checked), Live j70 (drag a gap, then the mode key; a press on the status strip, then the key). Seat-verified December 12 at `23bbced`: after a gap drag the mode key works at once. |
| A36 | P1 · Done (December 12), seat-verified | Owner, on the seat: Firefox's submenus (a menu item that opens another menu) were never drawn. The owner's save logged `popup parent is not a managed window` at each one: a submenu is a popup whose parent is a popup, and `new_popup` found a popup's window only through the parent's subsurface chain, which a popup is not part of. Four more places asked the same question the same way: `commit_root` (fixed for A22 with its own copy), the popup grab's focus (so no popup ever got a grab: the save showed `popup grab = none`), `request_activation` and `surface_output_origin` (a surface inside a popup had no origin). | One rule: `index_of_tree` (the window whose tree a surface tops: its root or one of its popups, which a window keeps in one flat list at any depth) and `window_of` (through the subsurface chain first). All five callers use it; `surface_output_origin` places the tree's top, then the subsurfaces below it. Depth: admission needs a tracked parent (any depth), at most `MAX_SURFACE_TREE_NODES` popups a window; offsets resolve through the parent graph, bounded and cycle-free; a child is created after its parent, so drawn above it. Test N112 (three submenus, each opened from the last, each drawn where the next does not cover it, none dismissed); it fails without the fix exactly as on the seat. The test client's submenus are a chain (`create_submenu`, `submenu_colour`). |
| A37 | P1 · Done (December 12), seat-verified | Popup grabs work since A36, and with them the menu experience: keys go to the open menu, and a press outside closes it. Two faults stood in the way. The Floor ended a grab whenever the pointer left a window (`pointer_leave`), which no desktop does: moving off Firefox, or along a submenu hanging past its edge, would have closed every menu. And a press closed only a grabbed chain, while Firefox never asks for a grab, so a press on another window or on Live's own UI left its menus open. The grab test had passed vacuously: it asked for its grab after the popup's first commit, which the Floor refused (sending `popup_done`), so "leaving closes the menu" held without a grab. | One rule in the Floor, `press_closes_menus`: a press closes every menu except those of the window it lands in, at every level, deepest first and once, with or without a grab (the popup manager's `dismiss_popup`, then the grab's end if its window was not pressed). The press then goes on as it would. A press in the menu's own window is the client's to handle. Live reports a press on no client window (`Client::pointer_pressed`, from the stage after the content under it; one `tell_clients` broadcast replaces three copies) as `ToFloor::PressedOutside`. Debug-panel presses sit outside the stage and close nothing. Pointer leave no longer ends a grab. A popup now records `committed` (in its window's tree: callbacks answered, subsurfaces collected) apart from `mapped` (it has a buffer: drawn, takes the pointer). A grab after the first commit is refused with `popup_done` before Smithay sees it, which would end the client with a protocol error. Tests: the grab test now grabs in GTK's order and checks that keys go to the menu, that leaving keeps it open and that a press outside closes it; the late grab is refused without a disconnect; N113 to N115. Each fails without the fix. Out of scope: the menus of a window hidden by a workspace switch (A15). Escape closes one level in the client, with nothing for the Floor to do. |
| A38 | P1 · Fixed (December 12, slices 2a and 2b), seat check pending | Owner, on the seat after A34: feh fullscreen flickers while it switches images. The Floor to Live path is clean (one buffer per switch, probe with the real feh). Seat checks at `860ce2a`: with the Debug mode's No scanout switch on, the flicker stays; with `vrr = "off"` in `seat.toml`, it is gone. The cause is variable refresh, which D94 turns on for any app that covers the screen: a still picture lets the panel idle at its lowest rate and each switch is a burst of flips. Separately, a covering window drops out of direct scanout on every redraw it did not cause (proven headless, not the flicker). | Plan: "A38 plan" above. Slice 2 (variable refresh only for content that needs it) is the fix and waits for the owner's choice of policy; slice 1 stays as an efficiency fix (no composition or flip for redraws the covering window did not cause). Slice 2a done: the owner chose "steady frames"; `vrr = "auto"` (the default) turns variable refresh on only while the covering window has sent frames no more than 70 ms apart for a second, and off after 500 ms without one or when nothing covers the screen (`session_host::refresh`, T69: nine cases, six fail under the old rule). The loop wakes for the idle switch-off, and the Floor applies a change at once: its cursor-only commit became a state commit (`Step::State`) that carries the cursor plane and the CRTC's variable refresh, and one with no cursor plane is dropped instead of staying in flight. D94 amended. Slice 2b done: the Floor serves `wp_content_type_v1` and tells Live what an open window says it shows (`FromFloor::Content`, after `Opened` and on each change; N118, both call sites mutation-checked); Live's pictures keep it until the window closes (N119, mutation-checked) and the rule takes it at its word: a game or a video turns variable refresh on with its first frame, a photo never (T69, twelve cases). Left: slice 1. Not verified: the seat (feh with `vrr = "auto"`, a game, a video), the state commit on real DRM, and the host's wiring (no harness runs the session loop). |
| A39 | P2 · Planned (December 12) | Owner: `seat.toml` is read only when a session starts, while `rules.toml` is applied as it is edited (ui-core's config watch, with the last good rules kept and a notice on a mistake). No reason for the difference is recorded: `seat.toml` was built with the session host (spec slice T3) and read once in `main`. There is also no configuration reference; the keys are spread over the README, `seat.rs` and the spec. | Decide (a numbered decision) how Livspeil is configured: XDG locations, TOML, strict keys, every file applied live through the one config watch, the last good version kept with a notice on a mistake, and a setting that cannot change live (if any) says so in the notice. Then write `docs/configuration.md`: every file, key, default, range and when it applies, with a test that fails when a key the parser accepts is missing from the page, so the page cannot drift. `seat.toml` then joins the live path (scale, pointer settings and variable refresh applied on change). |
| A40 | P0 · Open (December 12), cause not known | Owner, on the seat (session 30, after `e471426`, with `vrr = "off"`): Minecraft (X11) in fullscreen or borderless is unplayable; its picture updates only after a mouse click or similar input. The log shows direct scanout switching on and off every frame (34 changes in about a minute, often a millisecond apart). Variable refresh was off, so it is not the cause. | Not to be patched: the experience document's D1 (every frame shown by itself) and question 1 (who owns the frame clock for app content) come first, then a failing test of an X11 game drawing with no input. |

### Work order

1. Small audit fixes: A05 to A10. Done.
2. A03: GPU composition for every tree when a GPU is present. Done.
3. A12: stop withholding SHM windows on control frames. Done.
4. A01: retire the legacy messages, in three slices.
   - **Invariant:** one content message (`FromFloor::Frame`) and one
     return path; ownership is reclaimed by lease identity (picture lend
     number, GPU buffer id and commit), which the Floor already does.
   - **A01a:** the Floor sends every content update as a `Frame` (a
     single surface is a root-only frame); `FromFloor::Picture` and
     `FromFloor::Buffer` are deleted, with their arms in Live. Live's
     `Store::set_frame` already routes a root-only frame into the same
     storage, after validating it. Done: the Floor builds every content
     message through `send_root_frame` or `emit_surface_frame`; the server
     tests read root-only frames through `root_picture`/`root_buffer`, and
     `take_frame` skips frames already acknowledged with `show`.
   - **A01b:** one return message replaces `ToFloor::FrameDone`,
     `ToFloor::Release` and `ToFloor::SurfaceFrameDone`: the returned
     leases of one window, whatever their kind.
   - **A01c:** Live stores root-only frames as frames, so the separate
     `fresh`/`gpu` maps and their acknowledgement code go.
     Plan (December 10):
     - Invariant: `Store` holds at most one pending frame per window, of
       any shape, and every lease in it is returned exactly once: when
       Live consumes it (upload, show, compose), or when a newer frame
       makes it obsolete, or on discard.
     - Design: `set_frame` validates, then one function decides what a
       newer frame does to the pending one (`coalesce`): a root picture
       over a root picture carries the older damage forward (union of
       `changed`); a GPU root over a GPU root gives the older commit back
       unless it is the same buffer (then the showing holds the later
       commit); a picture over a buffer gives the buffer back, a buffer
       over a picture returns the picture; trees keep
       `preserve_frame_dependencies`. `set`, `set_gpu`, `take_gpu` and the
       `fresh`/`gpu` maps are deleted; `take` stays as "the pending root
       picture" for the host stand-in in tests.
     - Hostile cases: a burst of root commits holds one pending frame; a
       buffer committed again is never released while shown; a mixed
       burst (picture, buffer, picture) returns every lease once.
     - Tests: N35 (a replaced GPU buffer goes back at once), N33 and the
       coalescing unit tests run unchanged in meaning; a new unit test
       covers the mixed burst.
     - Blocked on A01b (found while planning): the Floor answers a
       frame's callbacks by its generation when `SurfaceFrameDone` brings
       it back, while root content is acknowledged with `FrameDone` and
       `Release`. Folding a keep-only frame into a pending root frame,
       as one store would, leaves that generation's callbacks unanswered
       and the client stalls. So A01b comes first, redesigned: not one
       message but Wayland's two events, `Presented { window, generation }`
       (answers callbacks and presentation feedback) and
       `Returned(lease)` (a picture lend or a GPU commit, whenever Live
       lets go). Then A01c is a storage change only.
   - **A01b plan (December 10, revised again):** the blocker is the
     callback rule, not the message count, so the rule goes first.
     - Invariant: every content frame the Floor sends captures the frame
       callbacks committed with it, in one ledger keyed by (window,
       generation); acknowledging generation G answers every batch of
       that window at or below G, exactly once. A window repainted with
       no new content (Live's idle `FrameDone(None)`) still answers the
       callbacks no frame captured yet, as Wayland's repaint does.
     - Design: `take_callbacks_through(window, generation)` on a
       `BTreeMap` ledger replaces the exact-match `remove`. A return of a
       generation already answered (an older GPU frame returned after a
       newer CPU one) answers nothing and no longer warns. Root-only
       content frames keep the callback walk on `FrameDone` until A01c
       stores them as frames; A01c makes `send_root_frame` capture into
       the same ledger.
     - Done (s1): `n02b_q_a_newer_generation_answers_older_callbacks`
       failed before (only the newer callback was answered); the Floor's
       212 tests pass, `n02b_t` (a stale return answers no newer callback)
       unchanged.
     - Hostile cases: generations arrive out of order (GPU frames return
       after submitted work); a duplicate return answers nothing twice; a
       frame for a closed window answers nothing.
     - Tests: a newer generation acknowledged first answers the older
       one's callbacks (fails now), and the older frame's late return
       still returns its leases.
     - s2, after A01c: the messages become `Shown { window, generation }`
       and lease returns, once the store no longer needs `FrameDone`.
   - **A01b s2 (December 10, after A01c):** `ToFloor::FrameDone` is
     replaced by `ToFloor::Repainted(window)`: content always comes back
     in its frame (`SurfaceFrameDone`), and a repaint answers only the
     callbacks no frame captured, then signals FIFO. The Floor's callback
     walk lives only in `repainted`; `frame_done_with_callbacks` answers
     the callbacks a return covers. Live's `Store::shown` becomes
     `repainted`, and the nested tests' `take`+`shown` stand-in becomes
     `show_pending`. Floor tests give frames back as Live does
     (`return_picture`, `return_gpu_root`).
     - Observed once in six runs of the Floor suite (December 10, under
       build load): `n02b_c_child_buffer_type_transition_preserves_tree_ownership`
       took a second tree frame whose child was not the new DMA-BUF. It
       passed alone 5/5 and in three more suite runs. To investigate: the
       client's DMA-BUF commit and the return of the previous tree reach
       the Floor on different threads, and `take_frame` takes the next
       frame, whichever commit it carries.
       Not reproduced in 30 more runs of the `n02b` tests with 32
       threads; its assertion now prints the frame's part kinds
       (`content_kinds`) so a recurrence says what the frame carried.
   - **A01c plan, revised after s1 (December 10):**
     - Invariant: Live's `Store` holds at most one pending frame per
       window, root-only or tree; every generation is acknowledged by a
       returned frame (or a newer one, s1), and every lease goes back
       exactly once: a picture with the frame, a GPU root shown alone
       through `showing` and `Release`, never with the frame.
     - Floor: `send_root_frame` captures the root's callbacks into the
       ledger (extending the batch when a resend reuses a generation);
       `FrameDone(Some(picture))` answers through the lent picture's
       generation; the walk stays only for the idle `FrameDone(None)`.
     - Live: `set_frame` stores root-only frames like trees; a frame it
       supersedes goes back at once with its leases, except a GPU root's
       buffer, which `let_go` settles and the returned copy carries as
       `Keep`. `picture()` shows a root-only content frame alone (upload,
       or zero-copy GPU) and returns it; `fresh`, `gpu`, `set`, `set_gpu`,
       `take_gpu` go. `take`/`waiting`/`gpu_waiting` stay for the nested
       tests' host stand-in, reading the pending frame.
     - Behaviour change to watch: a root-only client's callback for a
       commit held while the previous picture was lent is answered when
       that commit's frame comes back, not when the previous one does
       (tree windows already work so).
     - Tests: the Floor and nested suites; N35 (a replaced GPU buffer goes
       back at once); a new store test for a picture, buffer, picture burst
       returning every lease once; a Floor test that a root picture's
       callbacks are answered by its frame's return, not by the walk.
     - Done (Floor half, SHM roots): `send_root_frame` captures a root
       picture's callbacks; `FrameDone(Some)` answers through the lent
       picture's generation, `FrameDone(None)` (Live let it go, or an idle
       repaint) answers the lent generation and then walks.
       `n02b_p_root_picture_callbacks_follow_their_generation` failed
       before (the walk answered the held commit's callback with the older
       picture). GPU roots join the ledger with the Live half.
     - Done (Live half): `Store` keeps one pending frame per window;
       `fresh`, `gpu`, `set`, `set_gpu` and `take_gpu` are deleted.
       `set_frame` supersedes through `preserve_frame_dependencies` (a
       kept root inherits the content and takes its own newer layout) and
       `give_back`, which sends a GPU root, or any buffer the window shows,
       through `let_go` and returns `Keep` in its place. `picture()` shows
       a root-only content frame alone and gives the frame back (a GPU
       root as `Keep`, after `show_gpu`); scanout gives its frame back the
       same way, and one it cannot show goes back with its buffer instead
       of being dropped. The Floor captures GPU root callbacks too.
       `SurfaceFrame::alone` names the shown-alone rule once. The mixed
       burst test was dropped: the Floor holds a root commit while its
       picture is lent, so a burst cannot reach the store; N35 covers a GPU
       root replaced before it was drawn. Floor and Live: 414 tests pass.
   - Tests: the server and nested suites run unchanged in meaning; their
     helpers read frames. Hostile cases: a malformed root-only frame is
     returned whole (validation), a stale return cannot release another
     window's lease (existing window-scoped release).
5. A02 on top of A01, by one crop rule instead of a Floor source cache
   (decided December 10). A Floor-side full-buffer copy would double SHM
   memory per window and add a second crop implementation. Instead the
   Floor sends SHM pictures uncropped with their crop in `SurfaceLayout`,
   exactly as it already does for DMA-BUFs, and Live applies the crop for
   both when uploading or composing. A state-only crop change is then a
   `Keep` with a new layout, re-rendered from the retained texture: no
   copy, no placeholder, one rule. Today the Floor still allocates the
   picture at `view.crop`, so a geometry-only commit that needs a wider
   crop cannot be served until this lands. Tests: crop change without a
   buffer (the missing regression), buffer replacement, damage inside and
   outside the crop, teardown, budget exhaustion.
6. A04: split the large files.
7. After the December 12 seat run (A01, A14, A17, A31, A32, A34, A35, R07,
   R10 and V06 accepted): A38 (below), then R04's delayed GPU completion,
   then T07's seat evidence, then the P1 rows.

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
  screen let it go. Like a composed frame, it answers the window's
  callbacks (`Repainted`), so a client waiting on a callback-only commit
  is paced as before.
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
   `Transition::Settled(class)` in ui-core (the profile's spring without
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

### A13 plan (seat run, December 10)

**Cause, from the source** (a failing test comes first in slice 1):
- Live clears every retained part of a window on any root-only frame
  (`should_clear_surface_cache`, `pictures.rs:2359`). When a tree frame
  arrives it also retires the standalone GPU source the root-only window
  was shown from (`retire_standalone`).
- The Floor sets `PartState::tree_presented` when it sends a tree frame and
  resets it only on unmap. After tree, then root-only (a popup or tooltip
  closes, as focus loss does), then tree again, the root goes out as
  `Keep`.
- `compose_gpu_frame` then fails with `MissingPart` on every tree frame
  until the client sends new root content. Nothing is left to show, so
  the host draws the placeholder: the empty window from the seat run.
- The same rule breaks after GPU device recreation (the cache is gone
  while the Floor still sends `Keep`) and would break under any future
  cache eviction.

1. **Invariant.** A `Keep` always resolves: either Live retains a source
   for that window part for as long as the Floor may keep it, or Live
   says it does not and the Floor sends content. Live never replaces a
   window's last good picture with the placeholder because a composition
   failed or is pending; the placeholder only appears before first
   content.
2. **Design.**
   - One retained-part cache per window, used by root-only and tree
     frames alike (a root-only frame is a one-part tree; this pulls A01c
     forward). Entries leave only when the Floor's latest frame no longer
     lists the part, or the window closes; never on a change of shape.
   - Recovery: a `Keep` Live cannot resolve sends `ToFloor::Resend(window)`.
     The Floor then clears `presented` and `tree_presented` for the
     window's parts, and the next frame carries content for every part:
     SHM from its retained picture, GPU from the last commit, or else a
     frame callback so the client redraws. At most one resend is in
     flight per window.
   - Last good picture: `Pictures::picture` returns the last composed
     texture while a frame is pending or failed. During a resize the old
     content is drawn at its own size, anchored top-left and clipped to
     the new rectangle, until the client's new size arrives (what
     Hyprland does).
   - The Floor also resets `tree_presented` whenever it sends a root-only
     frame (defence in depth).
3. **Adversarial cases.**
   - A client toggling a popup every frame cannot cause a resend storm
     (one in flight per window).
   - A `Keep` for a part never seen asks for a resend instead of
     panicking.
   - Device loss in the middle of a tree recovers through a resend.
   - A disconnect while a resend is pending drops it with the window.
   - Cache entries are bounded by the parts of the latest frame (tree
     node limit 4096) and by the existing GPU hold budget.
4. **Cost.** No new pixel copies. Retained textures survive changes of
   shape; a closed popup's texture is freed when its part leaves the
   frame. A resend costs one full upload, and only on recovery.
5. **Future.** The same cache serves layer surfaces, IME popups and drag
   icons, which are frames too; A02 (crop applied in Live) plugs into
   the same per-part source.
6. **Removal.** `should_clear_surface_cache`, the tree special case in
   `retire_standalone`, Live's root-only `fresh` and `gpu` maps (A01c),
   and the split between `textures` and `part_textures` where it no
   longer earns its place.
7. **Tests**, failing first, with a GPU root:
   - (a) Floor: tree, root-only, tree again: the second tree frame
     resolves.
   - (b) nested: popup open, close, open: `picture` never `None` and no
     `MissingPart`.
   - (c) subsurface unmap and remap.
   - (d) a failed composition keeps the last texture.
   - (e) `Resend` after device recreation resolves.
   - (f) between a configure and the new buffer, `picture` is never
     `None`.
8. **Slices.**
   - s1: the Floor reset, Live's resend on an unresolved `Keep`, tests
     (a) to (c). This is the quick fix for the seat symptom. Done, and
     the cause above was corrected by its tests: a root-only frame that
     keeps the root is right, so the Floor's `tree_presented` now resets
     only when root content goes out alone (`n02b_w`). Live's real fault
     was dropping the retained parts on every root-only frame and not
     composing the shrunk window at all (the closed child stayed drawn
     until the regrown tree failed); it now keeps them, composes a kept
     root from them, and clears them only when new root content is
     shown alone (N91). The Floor's `Resend` of a tree lends every part
     it still can; a GPU commit Live gave back heals with the client's
     next commit (`n02b_r`). `should_clear_surface_cache` and
     `surface_tree_active` are deleted.
   - s2: the last-good-picture rule and the resize anchor, tests (d) and
     (f). Revised: the anchor already exists (the Desk lays a picture out
     at its own size during a resize, N33), so a resize alone cannot
     stretch or blank a window. A placeholder appears only when Live
     withholds a picture: a crop it has not applied, a size it has no
     picture of (after a failed composition, which s1 makes heal), or a
     GPU import not ready. Without seat evidence of which one Firefox
     hits, s2 counts each in `Counts::withheld` and logs it to the
     session log at a bounded rate; the next seat run names the cause
     before any behaviour changes. Done (N91 asserts none withheld).
   - Resize flicker, found locally (N92, about one run in two failed):
     a root redraw that arrives while Live still holds the tree's root
     picture is held by the Floor, and when the picture comes back the
     held buffer went out through `show()` as a root-only frame although
     the window still had a child. Live took that as "one surface now",
     dropped the child, and the next tree frame kept a child Live no
     longer had: `MissingPart`, nothing at the new size, the placeholder
     for a frame. The GPU root path already checked for a tree
     (`tree_frame`); the SHM path did not. `show()` now sends a tree's
     root only in a tree frame (`n02b_t`). The test client can now also
     redraw at once on a configure when no frame of its own is waiting,
     as toolkits do (`redraw_on_configure`, used by N92); its default
     still waits for the next callback, which N43 relies on.
   - s3: the unified cache (A01c) with its removals, test (e).
   - Each slice passes `make check` on its own.
9. **Not verified** without the seat: Firefox, GTK and Qt behaviour, the
   missed clicks (no evidence yet), AMD and Intel GPUs, resize timing.
   The owner's checklist is in A13.
6. Then the remaining P0 items (R02 to R06, T07) toward "verified locally",
   and the owner's seat run (V06).

## Status and priorities

- **Open / confirmed**: the source establishes a defect or missing capability.
- **Open / investigate**: plausible risk or missing evidence, not a proven bug.
- **In progress**: implementation or a reproducer is being worked on.
- **Verified locally**: a fix has focused regression coverage; seat acceptance
  can still be outstanding.
- **Accepted on seat**: the specified application/device matrix was tested
  with the exact revision recorded. A general "it launches" does not qualify.

P0 means crash, ownership violation, or an unusable render path. P1 means
visible correctness, responsiveness, or missing regression coverage. P2
means broader compatibility or production readiness. No item is closed solely
because it compiles or because another application starts successfully.

## Rendering and surface ownership

Source anchors: [Live pictures](../crates/livspeil-live/src/pictures/mod.rs),
[Floor state](../crates/livspeil-floor/src/server/state/mod.rs),
[frame contract](../crates/livspeil-floor/src/server/surface_frame.rs),
[composition shader](../crates/livspeil-live/src/pictures/surface_compose.wgsl).

| ID | Priority / state | Evidence and impact | Deliverable / acceptance |
|---|---|---|---|
| R01 | P1 · Verified locally | At the baseline, `Store::set_frame` returned false for every multi-part frame and never updated `sizes`; `nested::content` used that stale size to lay out the texture. Root logical size now triggers the same invalidation as a single-buffer update. | Real Wayland regression N34b failed before the fix, then passed; integer and fractional-viewport resize cases are included. GPU-root/Keep lifecycle acceptance remains under R02–R05; owner browser retest is still required. |
| R02 | P0 · In progress | `ServerState::apply` removed pending tree work for a GPU root and sent a standalone buffer. `emit_surface_frame` only obtained new root content from a SHM picture, so GPU-root trees could not reliably include children. Root DMA-BUF commits now enter the complete-frame ledger and root GPU parts are emitted with their release point; standalone GPU state is finalized so release retries cannot re-emit the current commit. | External Floor and nested Live suites pass standalone GPU replacement/close and Vulkan import/composition cases (`n35`–`n37`). Floor regressions cover GPU-root + SHM-child, GPU-root + GPU-child, child-only animation with a retained root, and SHM↔DMA-BUF child transitions with complete-frame lifetime and release. Disconnect is covered by `n05_c`/`n05_d`. N107 (December 11) covers Live drawing late: three child DMA-BUF commits made while Live does not draw show the newest over the kept root, and every superseded buffer is released. Render-node reopen on the seat remains. |
| R03 | P0 · In progress | `Pictures::picture` previously chose GPU composition only when the current message had a `Buffer`. A `Keep` referring to a cached DMA-BUF, or an SHM-only update to a previously mixed tree, entered `compose_shm_frame` and lacked its cached sources. Failed composition was silently ignored. | Renderer selection now resolves retained DMA-BUF dependencies, GPU composition updates retained SHM state, and a complete frame receives one acknowledgement. `n38_a_gpu_root_kept_with_a_gpu_child_is_snapshotted_before_release` exercises the retained root plus new child path on Vulkan and reads back red-root/green-child pixels at the expected offset. N107 (December 11) covers Live drawing late: three child DMA-BUF commits made while Live does not draw show the newest over the kept root, and every superseded buffer is released. |
| R04 | P0 · In progress | `cached_parts` retained imported DMA-BUF textures after `shown_frame_after_gpu` returned the frame and released its buffers. Later `Keep` frames could sample storage the client was allowed to reuse. Complete-frame DMA-BUF parts now snapshot into compositor-owned textures before the release callback. | The Live crate compiles with retained `Keep` frames sourcing snapshots. `n38` proves a retained 480×300 GPU root and 120×80 GPU child contribute both snapshot byte ranges before both client buffers are released, and its readback verifies the composition rather than only its counters; N106 (December 11) proves the snapshot holds when the client rewrites its released root buffer and then commits only a child. Disconnect is covered by `n05_c`/`n05_d`. Delayed GPU completion (a composition still running when the release is due) remains. |
| R05 | P0 · In progress | `Store::set_frame` replaced an unconsumed frame and returned it. The newer frame could say `Keep` for content that Live never cached. Coalescing now transfers matching SHM/DMA-BUF content from the replaced frame into the newer frame and returns the old slot with `Keep` markers. | `pending_frame_replacement_transfers_shm_and_gpu_dependencies_once` proves the pure transfer boundary for both a lent SHM picture and a DMA-BUF commit: the newer frame owns each content and the returned frame contains only `Keep`. `n02b_e_multiple_child_recommits_coalesce_behind_one_held_frame` now covers three child commits behind one held tree frame, verifies newest-content selection, and proves no extra SHM picture allocation. `n02b_c_root_only_and_tree_frames_transfer_the_root_once` covers root-only → complete-tree → root-only transitions, including the retained root picture and the final Keep control frame. `n02b_t_stale_surface_frame_return_cannot_complete_a_newer_callback` now proves an old generation cannot drain callbacks captured by a newer generation. N107 (December 11) covers Live drawing late: three child DMA-BUF commits made while Live does not draw show the newest over the kept root, and every superseded buffer is released. Malformed ownership remains before verification. |
| R06 | P0 · In progress | `Pictures::scanout` checked standalone SHM/GPU state but did not reject a pending/retained multi-part tree. `showing` could also retain the old standalone root after GPU tree composition. Scanout now rejects active tree state, and rejects a wrong-sized, cropped or non-opaque GPU frame before taking ownership, so an ineligible frame remains available to the normal compositor path. Tree consumption retires standalone presentation, and root-only transitions clear retained part state. The scanout boundary now also reconciles any renderer-side part cache after the Floor has left tree state, avoiding a stale child cache blocking the first eligible root-only direct-scanout frame. Root-only frame delivery now prunes retained child textures immediately, before the compatibility frame is composed. Fresh direct-scanout candidates are imported before plane admission, so the first eligible DMA-BUF is not lost merely because it has no prior retained import. | The Live crate compiles with scene-aware scanout transitions, and the n36 regression proves a fresh opaque XRGB DMA-BUF enters direct scanout, answers its frame callback at the Floor→Live consumption boundary and is released after the plane lets it go; the cropped-buffer portion proves an ineligible frame remains pending while the normal copy path handles it. The n38 retained GPU-root/child regression asserts that an active tree cannot enter direct scanout before composition and that tree composition clears the standalone scanout source before source release. N108 (December 11) covers a menu opening over a directly shown window: once the menu's frame arrives the window is composed with it, and after the menu closes the next buffer is shown directly again. A video child, alpha or crop appearing while scanout is active remains for session verification. |
| R07 | P1 · Done (December 12), seat-verified | `view_at` once emitted child offsets in unnormalized root-surface coordinates, which caused the nonzero-geometry pointer and popup shift. Floor now records each part's geometry origin and emits offsets relative to the visible root geometry; the input boundary uses the same rebase. | The geometry, fractional-scale, metadata-only commit, negative-origin, popup-constraint and pointer/popup translation tests pass, including `n02b_m_a_window_geometry_translates_pointer_and_popup_coordinates`. Physical multi-toolkit seat acceptance remains pending. Seat-verified December 12 at `23bbced`: the owner uses Firefox daily with no blank, cropped or flickering frames, no pointer offset and working menus. |
| R08 | P1 · In progress | `collect_surface_tree` used `get_children`, which filters Smithay's parent sentinel and forced root-first ordering. The collector now uses Smithay's ordered traversal, preserves below-parent placement, sorts emitted parts by actual painter order, and validates the root by stable ID rather than position. | Floor and Live compile with the revised frame contract. The external protocol suite now covers both `place_above` and `place_below`, remapping and popup interaction; overlapping opaque/translucent visual acceptance remains before verification. |
| R09 | P1 · In progress | GPU layers always used premultiplied alpha, but per-part opacity was not passed to the shader. XRGB's unused byte could be treated as alpha during composition. The layer uniform now carries opacity and forces alpha to 1 for opaque formats; fragment visibility is part of the pipeline contract. | CPU pixel coverage proves an opaque zero-alpha byte becomes alpha 255, and `n38_a_gpu_root_kept_with_a_gpu_child_is_snapshotted_before_release` now reads back a premultiplied half-alpha ARGB child over an opaque root (`[0, 128, 127, 255]` in BGRA order). RGBA/BGRA import and broader mixed-format coverage remain. |
| R10 | P1 · Done (December 12), seat-verified | SHM tree composition retains per-part textures, while GPU composition uploads only changed SHM regions and reuses imported/snapshotted GPU sources. Root-only transitions prune obsolete child textures. Live tracks the renderer source's logical size and crop separately from Floor's newest layout, withholds stale sources instead of stretching them, and reprojects a valid retained GPU crop. This is the implementation that removes the blurry and old-sized/cropped intermediate frames reported during resize and fullscreen transitions. | Focused composition coverage, the nested suite and native/fractional Firefox probes pass without composition failures. The remaining technical gap is only SHM state-only crop refresh (A02); frame-time/upload/storage measurements and full physical-seat acceptance remain under V06. Seat-verified December 12 at `23bbced`: the owner uses Firefox daily with no blank, cropped or flickering frames, no pointer offset and working menus. Composition retention is accepted; the measurements stay optional. |
| R11 | P1 · In progress | Offset accumulation used plain `i32` addition; the explicit traversal stack prevented recursion overflow but did not bound node count or total work. Tree and popup snapshots now have a 4096-node budget and saturating coordinate accumulation, with structured truncation warnings. Smithay's remaining recursive effective-sync and callback/release paths are now guarded by an explicit 256-level commit ceiling and bounded iterative teardown walks; root, popup, grab and activation ownership lookups now have a finite 4096-node parent-chain budget. Floor now also accounts imported DMA-BUF objects with explicit 1 GiB global and 512 MiB per-client byte budgets, releases that accounting on buffer destruction or client disconnect, and emits `Forget` for dead-client imports. Detached frame validation now rejects malformed picture lengths/damage and zero or out-of-bounds DMA-BUF metadata before Live composition. | The Floor crate compiles with bounded traversal and resource work. `n02b_t_over_deep_surface_trees_are_rejected_before_recursive_traversal` builds a 300-level adversarial chain and verifies a fail-closed `wl_surface` protocol error before recursive sync lookup; `n02b_u_over_deep_tree_keeps_a_bounded_root_snapshot` verifies that a deep topology attached by a root-only commit keeps the client connected and emits only the valid root. Focused `GpuBudget` and detached-frame validation coverage prove fair resource admission and fail-closed metadata handling, and the 108-case server suite passes. Per-tree/render stress and real-seat recovery acceptance remain before verification. |
| R12 | P1 · Verified locally for GPU/metadata paths (SHM source gap A02; seat pending) | Geometry/viewport/scale-only commits now refresh persistent root/child origins without taking or releasing content. Surface frames carry source crop/logical/opacity metadata independently of content; retained GPU parts use full-source compositor snapshots so crop-only `Keep` updates remain safe. Unsupported non-normal transforms fail closed with `wl_surface.invalid_transform`. | Floor regressions cover no-buffer root viewport, child buffer-scale changes with root/child `Keep` parts, and transform rejection. Nested Live coverage verifies retained GPU crop/logical metadata updates. A02 remains specifically for a different crop from a previously cropped SHM picture; external/seat acceptance remains open. |
| R13 | P1 · Verified locally | `emit_surface_frame` took a child's returned SHM picture before checking `presented && !dirty`. The Keep branch dropped that picture without releasing its budget charge, preventing reuse and accumulating phantom reservations. Keep is now decided before taking ownership. | The source-level ownership transition is corrected, and adversarial protocol coverage now repeats 32 move-only snapshots while asserting no additional SHM pictures are allocated or transferred. Seat acceptance remains open. |

Dependencies: R02–R05 form one ownership boundary and should be designed
together, then landed in reviewable slices. R06 depends on that boundary.
R07–R09 need shared geometry/pixel fixtures. R10 must preserve R04's lease
rules; an optimization must not reintroduce early release.

## Frame timing, GPU portability and diagnostics

| ID | Priority / state | Evidence and impact | Deliverable / acceptance |
|---|---|---|---|
| T01 | P1 · In progress | `session_host::run` called `device.poll(wait_indefinitely())` on the UI/input thread after each submitted frame. A slow GPU could stall input and serialize CPU/GPU progress. Completion callbacks now use a submission-triggered dedicated poller with bounded shutdown waits. Floor frame reports now expose p50/p95/p99 and max tail statistics. The session host now joins monotonic libinput event timestamps to later DRM vblank timestamps through a bounded pending ledger and percentile ring; pauses and output replacement clear events that cannot be presented, and future-dated events remain queued for the next vblank. Vblank sequence diagnostics now count forward DRM sequence gaps per screen epoch, handle counter wrap, ignore stale/out-of-order events, and report sequence-less synthetic events separately. The poller now retries bounded wait timeouts, but latches fatal poll failures and wgpu device-loss callbacks, wakes the host, and terminates the session with the first structured GPU failure. | The Live crate compiles with the non-blocking host path and bounded input-to-present telemetry. p50/p95/p99 input/frame latency and missed-vblank counts are measured and logged; GPU-loss propagation and fatal poll handling are covered by deterministic unit seams. VT epoch fault injection and real device-loss acceptance remain before verification. |
| T02 | P1 · In progress | `Pictures::picture` acknowledges frames while resolving textures, before host presentation; mixed frames may additionally send `FrameDone`. The Floor callback path now captures callbacks into a bounded (256-entry) ledger keyed by the emitted surface-tree generation, and returns exactly that generation's callbacks when Live returns the frame; window teardown prunes abandoned ledger entries. Legacy root-only commits remain compatible, including callback-only commits: they are emitted as keep-only control frames without relending content. Real Wayland regressions prove callbacks queued while an older root or popup tree frame is held are not completed by that older generation, callback-only commits are returned as keep-only control frames, a hidden root callback is not completed while the root is unmapped, and a callback attached to a GPU-backed root waits for `FrameDone` rather than buffer emission. The n36 GPU regression now covers the direct-scanout path as well: it imports a fresh opaque DMA-BUF, answers the same-generation frame callback at Floor→Live consumption, then releases the source after scanout ends. | Separate content consumption, GPU completion and display presentation; associate callbacks with submitted generations and complete each once. Superseded-frame coverage, popup/scanout session behavior and the later-generation path across all content modes remain for validation. |
| T03 | P1 · In progress | Managed `wp_fifo_manager_v1` is advertised and Floor releases its barriers after the corresponding tree frame crosses the Floor→Live consumption boundary. `commit-timing-v1` remains unadvertised. Session presentation feedback was found to misattribute callbacks when frame A is shown after frame B is queued for the same window. Commit `d867543` disables `wp_presentation` advertisement and removes Live's incomplete feedback report. Nested mode also keeps it disabled. The callback drain panic in `~/.local/state/livspeil/session.log` (`range end index 256 out of range for slice of length 0`) was fixed by `ccb94d9` with empty and short vector tests. Stale complete-frame returns now use an explicit empty callback list and do not signal FIFO barriers, so an old acknowledgement cannot advance a newer protocol boundary. The generation chain is now explicit: Floor assigns a monotonic generation to legacy pictures, DMA-BUF commits and complete surface frames; Live carries it through retained content, rendered/direct output submissions and the driver's `Shown`; Floor keeps callback batches in a bounded generation map and only supersedes generations at or below the reported one. Same-generation callback batches now merge instead of overwriting callbacks when a retained GPU generation is resent, while the 64-generation ledger remains bounded and zero-budget insertion fails closed. The session presentation ledger now assigns a bounded submission identity, traces `frame → submission_id → window/generation → shown/discarded`, samples per window at first-four/power-of-two intervals, and reports exact queued/submitted/shown/discarded/replaced totals at teardown. Its host-unit coverage now also proves duplicate window identities merge once per frame, exact-frame removal leaves other submissions intact, and teardown clearing is idempotent. The host-permission Floor protocol suite passes all 108 cases after the sandbox-only socket stall is isolated. | Complete adversarial coverage for delayed A/B submissions, root-only `Keep`, failed output render, direct scanout, pause/resume, stale screen events, bounded bookkeeping and teardown; then enable only after real-client acceptance. FIFO remains an earlier consumption boundary. |
| T04 | P1 · In progress | The session render-target path records explicit `VK_QUEUE_FAMILY_FOREIGN_EXT` acquire/release barriers in the isolated GPU-interop crate. The session submits acquire before rendering, release before `Present`, and keeps the wgpu resource tracker aligned across target reuse. Sampled client DMA-BUFs now use the same explicit lifecycle: transfer acquire/release surrounds compositor-owned snapshots, fragment acquire/release surrounds direct composition, and a failed handoff quarantines the buffer until device rebuild instead of risking reuse. The RTX 5070 Ti host integration suites pass for imported client buffers and linear/tiled scanout targets; unit coverage checks the exact stage/access/layout contract. Nested Live GPU fixtures now open the Vulkan-reported render node rather than assuming `renderD128`, so test coverage follows dynamically assigned DRM minors. Shared `dev_major`/`dev_minor` helpers now keep render-node and `floor-tty` device decoding on one audited `dev_t` implementation. Direct scanout remains a DRM-owned path and is not acquired for GPU sampling. `17adfa1` now carries each Vulkan layout's maximum dimensions through the Floor↔Live capability messages, filters session candidates against the selected mode, and rejects oversized client imports before ownership admission. | Validate external layout/ownership behavior with Vulkan validation where available, add AMD/Intel coverage and physical-seat acceptance, and keep unsupported multi-plane/auxiliary layouts fail-closed. |
| T05 | P2 · In progress | DMA-BUF feedback now advertises single-plane RGB plus feature-gated linear, non-disjoint two-plane NV12. Floor carries the complete plane vector through the protocol boundary; Live validates the shared DMA-BUF identity, imports NV12 through an isolated Vulkan path, samples luma/chroma through explicit plane views, and converts it into compositor-owned RGBA snapshots when retention or cropping requires a copy. Tiled, disjoint, higher-bit-depth, auxiliary and transformed layouts remain fail-closed. The NV12 integration probe is conditional: the current sandbox adapter is llvmpipe without the required external-memory/NV12 feature, and the NVIDIA host currently cannot allocate a linear NV12 GBM buffer, so no hardware NV12 acceptance is claimed. The current ignored `ffplay` Wayland probe verifies software-decoded RGB video through SDL at output scale 1.50 with 119 surface commits, 230 completed callbacks, 117 imported-buffer commits and 227 direct host frames; its XWayland counterpart reaches 225 direct host frames from 117 imported-buffer commits. | Validate an actual NV12 producer on NVIDIA, then add AMD/Intel coverage, color metadata, rotation and hardware-decoded video. Keep capability-derived feedback, fallback, plane-shape and ownership tests; do not advertise a format until its importer and compositor path are both available. |
| T06 | P1 · In progress | Multi-part composition failures returned `None` without a useful diagnostic; counters mostly covered the legacy standalone path. Composition now reports typed reasons for missing parts, import/snapshot/upload/target failures, invalid dimensions and wrong-path content, with window/generation context in logs. Repeated failures are sampled per window (first four, then powers of two) so a broken client cannot flood logs, while the exact failure counter remains intact and teardown clears the limiter; a million-failure regression bounds that sample at 24 warnings. `Counts` now exposes saturating CPU nanoseconds for SHM composition and GPU submission, optional non-blocking GPU execution nanoseconds from timestamp queries, transfer-byte totals for SHM uploads and DMA-BUF snapshots, current/peak retained texture storage, and changed-frame/changed-part counts that distinguish actual content work from retained control frames. The real-client report prints them and explicitly labels timestamp timing unavailable. The UI host's frame HUD now sends summaries and log paths through the configured `log` backend instead of writing directly to stderr. Floor's long-running `floor-tty` and `floor-nested` paths now route post-startup failures and log-file fallback errors through structured tracing; only pre-startup usage errors remain direct stderr. The current native Firefox probe at `2fd5b22` measured 179 GPU compositions, 589,672,384 GPU snapshot bytes, 6,864,448 SHM upload bytes and no protocol/import errors; the paired XWayland probe presented 192 direct GPU-buffer frames with no import refusals or protocol errors. This driver/device exposed no timestamp-query support. | The Live crate compiles with structured diagnostics and composition timing counters. Changed-frame counters and bounded diagnostic-volume coverage are implemented; timestamp-query coverage remains hardware-dependent and must report unavailable support explicitly. |
| T07 | P0 · In progress | `ServerState::hold` previously signaled the oldest explicit release point when `MAX_HELD` was exceeded, before Live acknowledged GPU completion. Admission now stops new root/tree GPU frames at the bound, preserves deferred content, retries after matching releases, and never releases an older hold to make room. Adversarial regressions now hold 17 same-buffer commits, prove the seventeenth is deferred, cover explicit-sync acquire/release timeline ordering beyond the bound, and keep two windows' GPU ownership independent. | The Floor crate compiles with bounded backpressure. `n05_b_disconnect_reclaims_a_held_subsurface_frame`, `n05_c_disconnect_reclaims_a_held_dmabuf_subsurface_frame`, and `n54_after_lives_device_is_made_again_planes_are_sent_again` pass locally; disconnect and render-node reopen acceptance on the real session remain before verification. |

### Observability plan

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

## Session, applications, releases and broader audit

These areas were included in the change inventory and representative source
review. Items marked investigate require further audit; their presence here
does not assert a newly discovered defect.

| ID | Priority / state | Evidence / scope | Deliverable / acceptance |
|---|---|---|---|
| S01 | P1 · In progress | Recent scanout ownership, retired screen generations, pause epochs, FB_DAMAGE_CLIPS and pacing fixes span Floor and Live. Fatal DRM events, failed VT reactivation and fatal event-loop dispatch errors now use one terminal recovery path: pause the current flip ledger, return waiting/shown frames, and emit one structured `Stopped` reason before ending the session loop. Terminal cleanup also pauses retired screen generations and returns their held scanout/client frames with the retired serial; ordinary shutdown and a closed message channel use the same ownership drain without inventing a fatal error. Retired-generation admission is bounded at four generations and fails closed through the same recovery path. The backend ignores duplicate terminal callbacks after stopping and deduplicates repeated libseat pause/activate callbacks with a bounded seat epoch and duplicate count; flip-ledger regressions cover shown, in-flight, queued and client-scanout frames plus late vblank/failure events. A rejected page flip returns only its failed frame, retries the newest queued frame, ignores duplicate late failure and preserves the modeset requirement after a failed modeset. A deterministic terminal-recovery regression now drives current and retired flip ledgers through fatal-output cleanup, verifies every held screen/client frame returns exactly once under its own serial, and proves late vblank/failure callbacks cannot revive ownership. The tty-feature session tests, 74 Floor library tests and clippy pass. The Alacritty panic in `~/.local/state/livspeil/session.log` is `range end index 256 out of range for slice of length 0`; the confirmed cause was an unbounded end index in Floor's presentation-callback vector drain. Fix `ccb94d9` drains only up to the number of callbacks available and adds empty/short-vector regressions. A cursor-plane `EPERM` is logged after libseat revocation; `d3baf14` (`fix(floor): handle cursor plane across seat handoff`) now makes seat activity authoritative and skips post-revocation DRM writes while retaining logical cursor state. Live now re-arms its hardware-cursor state on `Resumed`, causing the current pointer position to be sent again after Floor resets the kernel cursor plane; a focused regression covers hardware and software cursor paths. Runtime cursor/page-flip rejection now clears and retires the hardware plane before sending `CursorDisabled`, and Live switches to software cursor rendering instead of leaving a frozen hardware cursor or racing two pointers. On `Paused`, Live now ends an active pointer grab, sends protocol-side pointer leave to nested clients and clears pointer hover state exactly once before resume; it also synthesizes bounded newest-first key releases with a neutral modifier mask so nested clients cannot retain stale keyboard state. Focused session-input coverage verifies that boundary, host tests cover the surrounding pause/resume state machine and the serialized 26-case nested suite remains green. The latest full host-permission gate also passes the DMA-BUF admission and popup-lifecycle regressions. Physical cursor/VT visibility and the physical Hyprland handoff remain unverified. | Add backend-level fault injection for fatal DRM/session callbacks and hotplug/modeset transitions; the pure ownership seam now covers terminal cleanup, but production callback injection and physical verification are still required. Confirm Alacritty startup no longer triggers the callback-drain panic. On a physical VT, launch Alacritty, switch away and back repeatedly, and verify the session resumes with the cursor visible and positioned correctly, no stale/duplicate cursor, and rendering/input restored; record hardware, mode, revision and observed result. Exercise handoff to and from Hyprland on the physical seat. Physical cursor/VT and Hyprland handoff acceptance remain open. |
| S02 | P1 · Open / investigate | The supplied Minecraft log has OpenGL initialization failure after XWayland selection; Iris subsequently calls GL without a context. Notification/Discord errors are separate. That log was produced on 2026-12-06, before managed FIFO support landed in `51e41af` (2026-12-07), so its SDL3 fallback is not evidence about the current server. A fresh SDL 3.4.20 OpenGL probe against the current nested server selects `video=wayland` and creates an OpenGL context, confirming that the runtime `wp_fifo_manager_v1` global is visible. A bounded replay of the exact recorded Fabric/LWJGL 3.4.3/Minecraft 26.3 client, using a temporary game directory, now selects native Wayland, initializes NVIDIA OpenGL 3.3, creates the window, reaches the integrated server/world and renders before the probe stops cleanly. A forced `SDL_VIDEO_DRIVER=x11` replay reaches private XWayland and creates an X11 window, but Minecraft's bundled OpenGL backend fails to retrieve functions; it falls back to Vulkan and later times out acquiring a frame. A minimal system SDL 3.4.20 X11/OpenGL probe succeeds on the same private XWayland server, so this remaining forced-X11 failure is client-stack-specific rather than a generic compositor GL-context failure. The headless X01 acceptance test passes X11 windows, override-redirect menus and size requests. Isolated native Wayland and XWayland Alacritty OpenGL probes now pass on the NVIDIA RTX 5070 Ti: native reaches 122 direct GPU frames with three DMA-BUFs, XWayland reaches 119 with two, both have zero import refusals/protocol errors and return every buffer cleanly. A fresh post-policy native Alacritty probe reaches 120 host frames from two GPU buffers with no import refusals/protocol errors and clean release. Current bounded Firefox probes at `2fd5b22` also pass both generic routes: native Wayland opens a 1132×744 logical window, makes 373 surface commits and reaches 188 host frames with 179 GPU compositions; private XWayland opens a 1090×730 logical window, reaches 192 direct host frames from 192 imported commits and six GPU buffers. Both have no import refusals/protocol errors and clean teardown. Firefox's Wayland wire log correctly has no surface commits in the XWayland case because it is an X11 client; that is not a failure. | Keep the default SDL3/native Wayland path as the supported Minecraft path and validate it on the physical session. Separately investigate the bundled SDL/LWJGL X11 GL loader and Vulkan frame-acquire timeout if forced-X11 Minecraft remains a requirement; record DISPLAY, backend, renderer and driver. |
| S03 | P1 · In progress | XWayland readiness gating, stale display-lock recovery and child environment setup changed recently. Real-client probes now snapshot the parent socket before startup, tolerate stale `WAYLAND_DISPLAY` names, and set the isolated Wayland session identity variables. A unit regression verifies that outer `DISPLAY`/`WAYLAND_SOCKET` are removed and only the owned X display is restored after readiness. Display recovery now treats any live lock PID as occupied, preserves an active socket with a stale lock, and reclaims lockless dead sockets only after a connection probe; the exact X11 protocol suite still passes. The private display-path helper now has an adversarial matrix covering live PID locks, active listeners, stale locks, lockless dead sockets and malformed locks without touching `/tmp`. Server shutdown now clears focus/grabs, disconnects protocol clients, drops retained X11 surfaces, and validates the display lock plus `/proc` command line before terminating only its own private XWayland process; isolated Alacritty, Firefox and vkcube XWayland probes leave no private process behind. Generic client shutdown now excludes the owned XWayland client so Smithay receives one child-process disconnect boundary; the full 26-case nested suite passes without the prior teardown panic. Fresh native Alacritty and private-XWayland Firefox probes after the shared environment refactor also pass with clean teardown. Floor startup/runtime and private-XWayland failure diagnostics now use one bounded UTF-8-safe error boundary, and the protocol module no longer claims popup placement is unimplemented. | Audit failed startup and restart, inherited environment and display isolation. Verify terminals and desktop-entry launches use Livspeil's own Wayland/X display; keep Firefox's successful XWayland compositor acceptance separate from the untested Minecraft GL path. The combined real-client harness still has a repeated GPU-setup stall after one XWayland case and is tracked as a validation limitation, not an acceptance pass. |
| S04 | P2 · In progress | `livspeil_floor::common::configure_client_environment` owns the nested Floor/Live identity policy used by shell and argv launchers: `WAYLAND_DISPLAY`, `XDG_SESSION_TYPE`, `XDG_CURRENT_DESKTOP` and `XDG_SESSION_DESKTOP` are set, inherited `WAYLAND_SOCKET` and `DISPLAY` are removed, and only the private XWayland display is restored after readiness. Focused regressions cover both native Wayland and XWayland launch environments. Physical `--session` now has a Linux-only activation synchronizer that waits until the first DRM/KMS screen is accepted before publishing the owned Wayland/XWayland identity to the user D-Bus/systemd environment, updates `DISPLAY` only after XWayland readiness, and clears/restores the owned keys on exit. A failed output startup therefore never advertises a dead socket; nested mode never invokes it. | Add a real portal/service capability boundary without overwriting an outer nested session. Verify file pickers, notifications, screen sharing and service exit behavior; the synchronizer has unit coverage but needs a real user-bus acceptance run. |
| S05 | P1 · In progress | Popup tracking/grabs are part of the Floor protocol boundary and popups are emitted in painter order with the same complete frame as their toplevel. Popup origins now retain positioner-relative coordinates and are recomputed through bounded parent resolution, so moving an ancestor also moves nested descendants; malformed/cyclic parent graphs fail closed, popup admission is capped at the scene snapshot budget, and destroying a popup removes its tracked descendant subtree rather than leaving stale popup geometry. Live now sends each window's logical content origin to Floor; Floor applies Smithay's protocol-defined flip/slide/resize adjustments against the logical output before configuring a popup, and reconstrains nested descendants after parent movement. Pointer hit-testing now rebases popup offsets against the root window geometry, covering the previously observed browser menu/input failure in the protocol fixture. The adversarial server suite now also proves a mapped reactive popup is reconstrained when the output shrinks, preserving edge placement and keeping rendered and hit-tested geometry inside the new logical output. End-to-end clipping, popup subsurfaces, toolkit menus and physical edge constraints remain unverified. | Test GTK/Qt/browser menus extending beyond the parent, nested menus, grabs, keyboard dismissal and edge constraints. Verify popup rendering bounds and input remain aligned after nonzero CSD geometry, focus changes, resize, fullscreen and fractional-scale transitions. Coordinate with R07/T02/V06. |
| S06 | P1 · In progress | Seat scaling, cursor-plane positioning, relative motion, keyboard layouts, shortcuts, wheel normalization and repeat changed. Live's pause boundary now mirrors a window-host focus loss: it ends active grabs, clears pointer hover, emits bounded newest-first releases for keys still held by the UI, and resets repeat/modifier state without duplicate notifications; focused adapter coverage passes for locked/confined pointer state, neutral synthetic-release modifiers and idempotent repeated pauses. | Input matrix across scales, non-US layouts, HiDPI, pointer lock, acceleration, VT changes and popup grabs. Compare rendered landmarks with client-reported pointer coordinates on a physical seat. |
| S07 | P2 · In progress | IME/text input, layer popups and several desktop services remain incomplete. The advertised data-device path delegates cross-client DnD negotiation to Smithay; structured lifecycle diagnostics cover start, target MIME/action, drop/cancel, transfer and finish without logging payloads. Client drag icons now cross the Floor/Live boundary as a distinct detached `DndIcon`/`DragIcon` surface: Floor retains the source/icon lifecycle, applies checked pointer-plus-`wl_surface.offset` placement, and reuses the normal content generation/release ledger; Live renders it above all client surfaces without hit-testing or focus. N86–N88 cover placement, drop, source destruction and pause teardown. The role-neutral surface boundary, ownership rules, and acceptance gates are recorded in [`floor-protocol-extensions.md`](decisions/floor-protocol-extensions.md). The layer-shell slice now has checked output arrangement, opposite-edge sizing, anchor/margin placement, ordered exclusive-zone work-area updates, an opt-in Floor handler, configure/ack/commit mapping, shared content ownership, ordered Live overlays, focus policy, layer-parented XDG popup admission/configure/frame ownership, and a pause-aware session boundary: mapped exclusive top/overlay layers preempt normal focus, on-demand layers can be selected through `ToFloor::KeyboardFocus`, unmapping restores the saved desktop target, layer popups use the bounded popup ledger and frame path, and `ToFloor::Pause`/`Resume` withdraws the seat, drains waiting content leases, and requests fresh content without disconnecting clients. The text-input/IME slice now has an explicitly opt-in paired `zwp_text_input_v3`/`zwp_input_method_v2` bridge: Smithay owns focus and serial state, Floor computes checked caret-relative popup placement, and Live renders detached candidate content in a dedicated topmost layer with idempotent teardown. The global remains disabled in production nested/session hosts; real protocol fixtures also cover paired text-input enter/leave and IME activate/deactivate/done across focus, pause/resume and duplicate-pause paths, stale-serial discard, and IME disconnect/replacement without disconnecting the application. | Run a real GTK/Qt/Firefox IME/DnD fixture and physical VT acceptance. Keep opt-in globals disabled in production until their complete nested, teardown, pause/resume, and adversarial acceptance paths are present; DnD visual plumbing is implemented but real toolkit and physical-seat acceptance remain open. |
| S08 | P1 · In progress | Release code now requires clean tagged HEAD, validates manifests and durably publishes artifacts/current links. Per-operation staging/metadata names are isolated by process and nonce; same-ID install races are reported as `Exists` without leaving staging state; an advisory store lock serializes cross-process publication of `current`, `newest` and `skipped`; concurrent install/switch coverage is in the release suite. Atomic metadata writes now refuse pre-existing directories/symlinks before release publication, preserve parent-path errors, and have adversarial substitution coverage. `livspeil release` now prints the exact commit for each running Live manifest, or reports a missing manifest explicitly. Command-link decisions are serialized under the store lock, and dead-PID staging directories are reclaimed conservatively while live-PID staging is retained. An exact newest release with incomplete `newest`, `current` or command-link publication can now be resumed safely on retry; rollback records a durable `from → to` intent before switching `current`, and reconciles an already-committed switch before allowing another rollback. The `r08d` regression covers the post-rename retry state. A permission-injected command-link failure after the release directory rename now has a regression proving the exact install can resume after recovery. The `r08e` regression injects a directory-sync failure after the `current` rename and proves the next invocation reconciles the durable intent without a second rollback. | Retain those guarantees. The release suite now covers directory-sync failure recovery; no automatic tagging/publishing as part of this audit. |
| S09 | P2 · In progress | Launcher desktop-file parsing, subprocess ownership, defaults, release notifications and desk placement/fullscreen rules changed. Shell-backed spawns now pass an explicit `$0` (`sh -c -- <command>`), so a desktop entry or user command beginning with `-` cannot be parsed as a shell option; both Floor and nested Live paths have adversarial argument coverage. Recents now use a same-directory `create_new` staging file with bounded collision retries, `sync_all`, atomic rename and Unix parent-directory synchronization, so concurrent launchers and stale/symlinked staging names cannot share the old fixed `.toml.tmp` path and a successful rename is crash-durable; oversized recents files are rejected instead of being parsed from a truncated prefix, while public in-memory recents normalize empty and duplicate IDs. Desktop-file scanning follows valid file links but does not recurse through linked directories, keeping the bounded XDG scan inside its configured roots; the regression covers an attempted directory escape. Both shell and argv launch paths reap exited children before retaining new processes, preventing repeated `--spawn` or launcher use from accumulating zombies. Launch failures and queued-client startup failures now use one bounded command formatter, so hostile desktop entries cannot create unbounded diagnostic records. Regressions cover the legacy temp-file collision, oversized input, symlinked-directory escape, shell-child cleanup and UTF-8/argument-count command-log bounds. | Continue auditing malformed desktop entries/arguments, failed spawns, modal focus, fullscreen policy and user configuration. Preserve no implicit terminal startup and Alacritty preference. |
| S10 | P2 · Verified locally | Rounded rendering/clips, paint/damage code, picker/dialog/toast behavior, icons and wasmtime also changed. The complete offline gate passes the CPU/GPU image comparisons, fractional-scale clipping and geometry suites, widget interaction/keyboard/a11y suites, Wasmtime/script tests, and cargo-deny policy checks; no regression or new failure was found. | Keep the existing CPU/GPU comparisons, clipping-at-scale coverage, keyboard/a11y checks and dependency-policy gate in the release validation path. Physical compositor/driver acceptance remains covered by V02/V05 rather than being implied by these host-side tests. |

## Validation and documentation

Latest S01 cursor-handoff update: Floor clears an active DRM cursor plane
before releasing the seat on a VT pause when libseat still grants DRM access.
If revocation already happened, it keeps the cursor logically hidden and
defers kernel reset to the next DRM owner. This closes the software-side
handoff gap that could leave a stale hardware cursor visible; physical
Hyprland/VT acceptance remains open.

Current Firefox probes at `2fd5b22`: the native Wayland run opened a 1132×744
logical content area, made 373 surface commits, completed 185 frame callbacks,
reached 179 GPU compositions and 188 host frames, with 589,672,384 bytes of
GPU snapshots and a 10,486,848-byte retained-texture peak. The private XWayland
run opened a 1090×730 logical window, reached 192 direct host frames from 192
imported commits and six GPU buffers. Both had no protocol errors or import
refusals and cleaned up all client buffers. The new fractional Firefox probe at
`a0f8239` configured output scale 1.50, bound
`wp_fractional_scale_manager_v1`, reached 184 host frames and 170 GPU
compositions, and used 1698×1116-or-larger physical DMA-BUFs for the same
1132×744 logical content. The probe now asserts that logical picture size and
completed without protocol/import errors or retained buffers.
These remain isolated compositor probes, not physical-seat scaling/video/FPS
acceptance.

The current fractional-scale `ffplay` probe, after enabling
`zxdg_output_manager_v1`, sustained 119 surface commits, 230 completed frame
callbacks, 117 imported-buffer commits and 227 direct host frames at a
640×360 logical picture. Its XWayland counterpart reached 225 direct host
frames from 117 imported-buffer commits. Both emitted no protocol or import
errors and left no retained buffers after teardown.

| ID | Priority / state | Evidence / scope | Deliverable / acceptance |
|---|---|---|---|
| V01 | P1 · Verified locally | A sandbox-only registry-handshake stall previously obscured the socket tests. The host-permission gate at `e38519a` now completes the public Floor protocol, server and session startup handshakes, including the real socket-pair fixtures; the earlier stale-size regression still passes within its five-second fixture bound. The public Floor server and session startup handshakes retain a 10-second readiness deadline and return an explicit timeout instead of blocking forever. | Keep running socket tests in an environment that supports their event delivery, preserve explicit environment diagnostics, and never count a stalled test as a pass. Physical session acceptance remains separate. |
| V02 | P1 · In progress | Bounded real-client probes pass independently on the NVIDIA RTX 5070 Ti: Foot (SHM, 119 textured frames), Alacritty native Wayland (DMA-BUF, 119 direct frames), Alacritty through XWayland (DMA-BUF, 119 direct frames), Firefox native Wayland using a deterministic local animated page (373 surface commits, 188 host frames, 179 GPU compositions) and through XWayland (192 imported commits, 192 direct host frames across six GPU buffers), plus Firefox at output scale 1.50 (184 host frames, 170 GPU compositions with `wp_fractional_scale_manager_v1` bound and an asserted 1132×744 logical picture), vkcube native Wayland and XWayland, and software-decoded `ffplay` video have no protocol errors, import refusals or closed-window GPU retention. The current fractional-scale video probe reports output scale 1.50, binds `wp_fractional_scale_manager_v1`, makes 119 surface commits, completes 230 frame callbacks, reaches 227 direct host frames from four GPU buffers, and leaves no retained buffers; its window is 427×240 logical. The current XWayland video probe reaches 225 direct host frames from 117 imported-buffer commits and six shown GPU buffers. Native-only probe startup disables private XWayland explicitly, while production defaults retain it. The combined native Alacritty+vkcube run also passes, while a combined Alacritty→vkcube/Firefox run can stall during repeated GPU/nested setup and is not counted as acceptance. GTK/Qt fixtures are not installed on this host. The packaged mpv build independently hits its known pre-toplevel-size Wayland viewport bug before playback, so it is not counted as Livspeil evidence. | Add GTK/Qt cases with temporary profiles and deterministic local content. Keep pixel readback for scaled multi-part trees and video callback-progress evidence. Validate X11 GL/Vulkan clients such as Minecraft separately from compositor XWayland acceptance. Report hardware skips explicitly; do not count skipped GPU tests as acceptance. |
| V03 | P1 · Verified locally | At the baseline, `desktop-protocols.md` called headless lifecycle coverage complete and `app-pictures.md` said no real display had been tested. Both now distinguish partial implementation, automated coverage and the owner's remaining failures; vision and surface-tree docs link this board. | Keep as-built status and acceptance evidence updated as each item lands. Do not restore broad completion claims based only on startup/cleanup probes. |
| V04 | P1 · Verified locally | Local checks are the stated gate while CI is disabled by project policy. The workflow YAML exists; that alone does not establish its remote enabled state. The host-permission `cargo xtask check --offline` at `f6d3938` passed formatting, API-index validation, workspace Clippy with `-D warnings`, serialized workspace tests (including all 108 Floor server cases, 99 Floor unit tests, 77 Live unit tests, the 26-case nested Live suite, Live nested/GPU, UI CPU/GPU golden, release and doctest coverage), and cargo-deny. The new DnD icon protocol cases are included in that Floor suite. The nested GPU suite resolves the Vulkan-reported render node instead of assuming `renderD128`, and the shared DRM device helpers compile through the GPU interop, Live integration-test and `floor-tty` paths. Pause-aware protocol focus/lease handling, direct-scanout ownership/callback regressions, structured nested-Floor runtime logging, launcher recents durability, shared Floor child reaping and fractional GPU-tree readback pass. The 11 real-client probes remain intentionally ignored by the normal workspace gate, including the new Firefox fractional-scale probe. Cargo-deny reported the repository's existing duplicate-package and advisory-ignore warnings but no failure; `reuse` was skipped because it is not installed. An earlier sandbox-only X11 `EPERM` result was reproduced as a host-permission pass and is not counted as a product failure. Generated `target/` output is removed after the gate. | Retain the passing gate; preserve bounded logs and failure evidence. Re-enable CI only under the agreed project policy. |
| V05 | P1 · Open / investigate | Browser scaling/video/FPS are still failing in the owner's report. The isolated Firefox native-Wayland probe at `2fd5b22` loads a deterministic local animated page at 1132×744 logical content, makes 373 surface commits and reaches 188 host frames (179 GPU compositions; 589,672,384 GPU snapshot bytes; 10,486,848-byte peak retained texture storage) on the NVIDIA RTX 5070 Ti with no protocol errors or import refusals; this driver/device exposed no timestamp-query support. The isolated Firefox XWayland probe loads the same page at 1090×730 logical content and reaches 192 direct host frames from 192 imported commits and six GPU buffers, with no import refusals/protocol errors and clean teardown. The current fractional Firefox probe at `a0f8239` configures output scale 1.50, binds `wp_fractional_scale_manager_v1`, asserts the expected 1132×744 logical picture, reaches 184 host frames and 170 GPU compositions, and uses physical DMA-BUFs at least 1698×1116; it also has no protocol/import errors or retained buffers. The current fractional `ffplay` probe reports configured output scale 1.50, covers a real fractional scale and software-decoded RGB frame progress, but not hardware video decode or physical output presentation. A read-only `floor-tty --list` probe confirms `/dev/dri/card1` with `nvidia-drm`, DP-1 at 2560×1440/164.999 Hz, atomic/modifier support and compatible tiled scanout layouts; the current outer Wayland/Display environment correctly prevents taking DRM master. The exact Minecraft client now passes the nested native-Wayland OpenGL path; forced X11 reaches private XWayland but exposes a bundled client-stack OpenGL failure and later Vulkan frame-acquire timeout, while a minimal system SDL3 X11/GL probe passes. | Record revision, driver, mode, output scale, client backend and scenario. Validate browser scrolling, 30/60-fps local video, hardware-decoded video, fullscreen, popup menus and VT resume on the physical session; validate Minecraft's native path on the physical session and investigate the forced-X11 client-stack path separately. Repeat on NVIDIA and eventually Intel/AMD. |
| V06 | P0 · Done (December 12), seat-verified | The original Firefox cluster has now been split by ownership boundary. Nonzero root/popup geometry is normalized in Floor and covered by input/frame tests (A14/R07). The focus-switch blanking and resize flicker had a confirmed retained-tree/`Keep` lifecycle cause and are addressed by A13, with N91/N92 regression coverage. Live rejects stale logical-size/source-crop layouts instead of stretching an older source, and retained GPU crops are reprojected, removing the blurry and old-sized/cropped intermediate-frame paths covered by R10/R12. Fullscreen scene/layout transitions are covered by N74/N75 and the scanout admission guards in R06. The remaining observed product gap is Firefox context-menu visibility/activation in the real session (A22), plus the still-open SHM different-crop case in A02. | Re-run Firefox native Wayland, GTK/Qt and another browser-like GPU client on the physical seat with nonzero window geometry. Assert pointer landmarks, context-menu placement/activation, focus-out/in, rapid resize, tiled/floating/fullscreen transitions, repeated fractional-scale changes, no blank/cropped/intermediate frames, stable frame pacing and sharp logical pixels. Capture client wire logs, Floor generations, Live frame submissions, output scale and GPU/import counters. The code paths above are locally covered; this run is required to confirm the original user-visible reports and close V06. Accepted on the seat December 12 at `23bbced`: the owner reports Firefox smooth in daily use, and none of the described bugs (offsets, menus, blank or intermediate frames, flicker on focus or resize) visible. GTK menus were accepted with A37. Hardware-decoded video, AMD and Intel stay unverified and are not part of this acceptance. |

## Next seat run (folded in from the December 11 hand-off)

The first physical session after the debugger work failed before clients
started: the NVIDIA DRM node was present but Vulkan chose llvmpipe, which has
no importable DMA-BUF layouts (`cannot find Vulkan device for render node
57984`). The owner updated the NVIDIA drivers and rebooted, and the session
now starts. No fallback to a mismatched GPU is added: `SessionGpu` fails
closed on a render-node mismatch, by design.

The run that closes V02, V05 and V06 records, from the session log:

1. The Vulkan adapter, render node, driver, mode, scale and the import and
   composition counters.
2. Firefox: pointer landmarks, context-menu visibility and activation (A22),
   focus out and in, rapid resize, tiled to floating to fullscreen, and
   repeated fractional-scale changes, with
   `RUST_LOG=info,livspeil_floor=debug,livspeil_live=debug` so the part and
   picture trace shows what each menu held.
3. VT handoff to and from Hyprland: cursor visible, input restored, no
   duplicate or frozen cursor, clean teardown.
4. Separate evidence for nested probes, the physical session and forced-X11
   Minecraft (S02).

The hand-off also reported that the serialized workspace test phase of the
gate stalled once in Codex's environment (Clippy had passed). Re-run on
December 11 at `22b8a13` (code as of `ca0f431`): `make check` passed, 1,797
tests, no stall.

## Architecture direction and implementation order

Keep Floor as the owner of Wayland state and protocol lifetimes, Live as the
owner of scene policy and retained rendering, and GPU interop as the only
unsafe platform boundary. Consolidate the existing parallel paths behind a
small set of explicit invariants rather than introducing client-name fixes.

Use separate modules for surface geometry/snapshot construction, buffer lease
accounting, generation delivery and presentation scheduling. Their transitions
should be testable without a display; protocol objects stay inside Floor.
Extract these boundaries as the relevant fixes land, keeping behavior changes
and mechanical moves distinguishable in review. Coordinate-space types and
lease/generation identities should make invalid combinations difficult to
represent. Add abstractions to enforce those invariants, not merely to wrap
existing branching.

1. Establish bounded reproducible tests (V01), fix stale layout metadata
   (R01), and remove inaccurate completion claims (V03).
2. Design and repair the complete-tree ownership boundary (R02–R06, T07), with
   generation-aware acknowledgement and exact buffer leases. Pixel tests
   must include retained content, not just the first frame.
3. Unify logical geometry, stacking and opacity (R07–R09, R12, S05), then
   validate input against the same coordinates (S06).
4. Bound storage/work, correct SHM accounting and remove full-image CPU
   composition (R10–R11, R13).
   Instrument the pipeline before attributing performance to a driver (T06).
5. Repair event-driven completion and frame timing (T01–T03), then measure
   GPU portability and format support (T04–T05).
6. Complete session/XWayland/service/release audits (S01–S04, S08–S10),
   toolkit acceptance (V02/V05), and the remaining desktop features (S07).

Each slice gets a Conventional Commit, focused negative tests, the required
local gates, and updated evidence here. Tests should target ownership and
observable pixels/events, not merely reproduce the implementation's helper
formulas. Do not mark the browser/video issues fixed until their acceptance
cases pass.

## Architecture audit

- Keep Floor as owner of protocol, DRM and buffer lifetimes; Live owns scene
  composition; Desk owns typed desktop policy. Keep VT restoration explicit
  and validate against the connector actually reacquired, following the
  lifecycle illustrated by [Aquamarine's `DRM.cpp`](https://github.com/hyprwm/aquamarine/blob/main/src/backend/drm/DRM.cpp).
- If hardware cursor setup fails, safely disable or retire that cursor plane
  before software composition uses the cursor image; never let hardware and
  software cursors race. Presentation feedback must identify the exact
  submitted surface commit: the current `Shown` path identifies a window only,
  so output generation alone is insufficient. The event/message
  separation in [bspwm `events.c`](https://github.com/baskerville/bspwm/blob/master/src/events.c)
  and [`messages.c`](https://github.com/baskerville/bspwm/blob/master/src/messages.c)
  is a useful reference for keeping event handling and typed commands distinct.
- Baseline the current command × unique-window scan before optimizing it.
  Record p95/p99 latency and workload/hardware context; no hardware performance
  claim is supported until comparable measurements exist.

## Validation recorded during this review

- N34b reproduced the stale layout size before the change. The regression
  now covers a 640×400 buffer at scale 2 (320×200 logical), and a 1000×625
  buffer with an 800×500 viewport (1.25 buffer pixels per logical pixel).
  Fix: `f6d1827` (`fix(live): update layout size for surface tree frames`).
- `cargo xtask check --offline` passed after `1d0f6b7`: formatting, API-index
  validation, workspace clippy, serialized tests and cargo-deny. The serialized
  suite included all 90 Floor server cases and the 25-case nested Live suite.
  Cargo-deny reported warnings,
  including advisory exceptions that no longer match; review those during S10.
  REUSE was skipped because its executable is not installed.
- Floor clippy with `--features tty --all-targets -- -D warnings` and the
  host check with `--no-default-features --features widgets` both passed.
- Socket tests were run outside the sandbox after a sandbox-only handshake
  stall. No product handshake fix was inferred from that stall (V01).
- The current isolated Firefox probes at `2fd5b22` opened native Wayland content at
  1132×744 logical pixels, made 373 surface commits and reached 188 host frames
  (179 GPU surface compositions; 589,672,384 GPU snapshot bytes; 6,864,448 SHM
  upload bytes; 10,486,848-byte peak retained texture storage) on the RTX 5070 Ti.
  The private XWayland probe opened a 1090×730 logical window, reached 192 direct
  GPU frames from 192 imported commits and used six GPU buffers. Both had no
  protocol errors or import refusals and clean buffer teardown. The XWayland
  wire log has zero surface commits as expected for an X11 client; two GTK
  module-load warnings are incidental.
- The combined native Alacritty/vkcube probe passed after the explicit
  XWayland capability boundary: Alacritty produced 119 direct frames and
  vkcube produced 230 GPU commits with 228 direct host frames, zero import
  refusals, no protocol errors and no closed-window GPU retention. Release
  counts are release operations, not one count per client commit.
- The dedicated Alacritty-through-XWayland probe also passed with 119 direct
  frames, two imported buffers, no import refusals, no protocol errors and
  clean window/buffer teardown. Firefox through the same path also passed with
  190 direct frames from 189 imported commits and clean teardown.
- The dedicated vkcube XCB-through-XWayland probe selected the RTX 5070 Ti,
  made 231 GPU commits and reached 232 direct host frames, with no import
  refusals, protocol errors or closed-window GPU retention.
- No real-seat visual check, multi-driver run or release installation was
  performed. The isolated `ffplay` video probe passed with 120 Wayland surface
  commits, 229 direct host frames at scale 1.0 and the current fractional run
  reached 119 surface commits, 227 direct host frames and 117 GPU-buffer
  commits across four buffers at output scale 1.5; both retained the expected 640×360 logical
  picture and had no protocol/import errors. Its current XWayland variant passed with
  117 imported-buffer commits and 225 host frames. These are software RGB
  paths only and do not establish that the owner's browser/video issues are
  resolved.
- `r08e_directory_sync_failure_after_switch_is_recovered` injects a failure
  in the `current` parent-directory sync after its atomic rename, then proves
  the durable rollback intent is reconciled on retry. The test-only fault seam
  is thread-local so parallel release tests cannot consume one another's
  injected failure.
- `display_recovery_preserves_active_state_and_reclaims_only_dead_artifacts`
  exercises XWayland display recovery against an isolated filesystem root:
  live lock owners and active sockets stay occupied, stale artifacts are
  removed only after both checks are dead, and malformed lock contents remain
  conservatively occupied.
- `session_host::tests::vblank_stats_count_forward_gaps_and_ignore_old_events`
  and `vblank_stats_handle_counter_wrap_and_screen_epochs` cover forward
  sequence gaps, stale events, wrapping counters and output-epoch resets.
- `n38_a_gpu_root_kept_with_a_gpu_child_is_snapshotted_before_release` covers
  the retained-root/new-child GPU tree: deterministic red-root/green-child
  GBM content is read back at the expected child offset, both source sizes are
  counted in compositor-owned snapshot storage before both client buffers are
  released, and the complete nested suite plus strict nested clippy pass.
- `n02b_c_gpu_tree_recommit_keeps_each_commit_held_until_consumed` covers two
  complete GPU-tree generations using the same root and child buffers: both
  generations are pipelined, returning the first does not release buffers
  still owned by the second, and final release occurs once after both returns.
- `n02b_c_gpu_tree_hold_budget_defers_the_seventeenth_generation` extends that
  coverage to the 16-generation GPU hold budget: the seventeenth complete
  tree remains deferred as one unit, and releasing the oldest generation
  resumes it without an early client-buffer release.
- `n05_d_disconnect_reclaims_a_held_gpu_tree_and_keeps_server_alive` closes a
  client while a complete root+child GPU frame is held, then opens a second
  client to prove both leases were reclaimed without poisoning the server's
  global hold ledger.
- `n46_b_fractional_output_scale_preserves_tree_geometry_in_logical_pixels`
  proves a two-part tree keeps its logical offsets and part sizes at output
  scale 1.5; strict Floor server-test clippy passes.
- `n46_c_tree_geometry_stays_logical_at_scale_1_25_and_2` extends that tree
  contract to output scales 1.25 and 2.0; the focused test passes.
- The n38 readback also exercises the GPU layer alpha contract with a
  premultiplied half-alpha child over an opaque root; the observed BGRA pixel
  is `[0, 128, 127, 255]`.
- The n38 fixture also rejects direct scanout while its GPU root/child tree is
  active, before either client buffer is returned, and asserts that composing
  the tree retires the previous standalone GPU presentation state.
- Direct-scanout admission now also preflights the imported image and its
  display plane before taking a pending GPU buffer; missing or incompatible
  import state therefore remains available to normal composition. The focused
  Live unit test covers exact-size, whole, opaque geometry admission.
- `terminal_pause_releases_every_held_frame_once_and_ignores_late_events`
  covers the session's terminal flip-ledger transition: shown, in-flight,
  queued and client-scanout frames are returned once; late vblank/failure
  callbacks are ignored; a resumed session requires a fresh modeset.
- `terminal_recovery_returns_current_and_retired_frames_once` combines a
  current output failure with a retired generation and verifies that every
  frame is returned under its owning serial exactly once, including after
  late callbacks from both dead generations.
- The full 26-case nested suite now passes without the earlier Smithay
  XWayland teardown panic after the owned client was removed from generic
  shutdown; the malformed-buffer case still reports its intentional protocol
  diagnostic.
- `pending_frame_replacement_transfers_shm_and_gpu_dependencies_once` proves
  pending-frame coalescing transfers both content kinds exactly once; strict
  Live library clippy and the focused unit test pass.
- A read-only `floor-tty --list` probe sees NVIDIA `nvidia-drm` on `/dev/dri/card1`
  and DP-1 at 2560×1440/164.999 Hz with atomic/modifier support and compatible
  tiled scanout layouts. No DRM master was taken because the active outer
  Wayland/Display environment was present, so real-seat acceptance remains open.

## Hyprland comparison used in this assessment

Source inspected at `v0.57.2` for a stable reference:

- [SurfacePassElement.cpp](https://github.com/hyprwm/Hyprland/blob/v0.57.2/src/render/pass/SurfacePassElement.cpp)
  derives destination boxes from logical surface/window state and applies
  monitor scale at the rendering boundary. It does not equate a child's
  source texture dimensions with its destination rectangle.
- [SurfaceState.cpp](https://github.com/hyprwm/Hyprland/blob/v0.57.2/src/protocols/types/SurfaceState.cpp)
  keeps buffer size, scale, transform and viewport separate, maps damage
  between coordinate spaces, and distinguishes synchronous texture updates
  from retained GPU buffers.
- [Renderer.cpp](https://github.com/hyprwm/Hyprland/blob/v0.57.2/src/render/Renderer.cpp)
  gates drawing on output commit readiness/damage, schedules frames and
  delivers surface feedback through its rendering/output lifecycle.

The useful patterns are explicit coordinate spaces, retained per-surface
state, buffer lifetime tied to actual consumers, and event-driven output
scheduling. Hyprland's GL/Aquamarine implementation cannot simply be pasted
into Livspeil's wgpu/Smithay architecture.

- The host-permission `cargo xtask check --offline` gate passed after
  `ca2c7cf`: workspace formatting and strict clippy, the serialized workspace
  tests, Floor/Live protocol and nested suites, GPU/UI goldens, doctests, and
  cargo-deny all completed successfully. Real-client tests remain explicitly
  ignored unless run against an available seat and installed client stack.
- The authoritative case counts from the latest gate are 96 Floor server tests
  and 69 Live unit tests; older table entries mentioning 90, 93, 65 and 66 are historical
  counts and must not be used as current validation evidence.
- `8edc829` closes the startup-timeout lifecycle gap: a worker that has not
  completed seat/DRM startup is sent `Shutdown` and reaped by a named helper
  instead of having its `JoinHandle` silently detached. The caller still gets
  the bounded startup error, while eventual cleanup and worker panics remain
  visible through structured logging.
- `startup_reaper_joins_the_worker_without_blocking_the_caller` exercises that
  helper directly; the focused Floor test and strict clippy pass.
- The complete host-permission `cargo xtask check --offline` gate passed after
  `97d19b8`: formatting, strict workspace clippy, serialized workspace tests,
  96 Floor server tests, 69 Live unit tests, the 25-case nested suite, GPU/UI
  goldens, doctests, and cargo-deny all passed. The 10 real-client probes remain
  intentionally ignored without a physical seat and installed client stack.
- `17adfa1` preserves per-layout DMA-BUF maximum dimensions in both nested and
  session capability messages. The focused session and admission regressions,
  strict Floor/Live clippy, the 93-case Floor server suite, and the 25-case
  nested suite pass; layouts that fit the format/modifier but exceed the
  importing device's reported dimensions are now rejected before ownership.
- The complete host-permission `cargo xtask check --offline` gate passed after
  `2eb09b9`, including the regenerated API index, workspace clippy, all
  serialized workspace tests, 93 Floor server cases, 66 Live unit cases, the
  25-case nested suite, GPU/UI goldens, doctests, and cargo-deny. The normal
  gate still intentionally skips the 10 physical real-client probes.
