# CLAUDE.md

Guidance for AI coding agents working in this repository.

## What this is
Livspeil: an Arch-based OS whose desktop is a user-authored scene (Dream Mode edits it, Live Mode uses it), built from Charms (typed-port node graphs). This repo contains the Phase 0 headless kernel (`livspeil-node-api`, `-graph`, `-params`, `-doc`, `-cmd`, `-nodes-core`, `-script`, `-wasm-host`, `-cli`) and the Phase 1 UI crates (`crates/livspeil-ui-*`: core, layout, theme, render, text, icons, paint, widgets, a11y, shot, host-winit, gallery, compositor; see `README.md`), the Linux-only Floor spike `livspeil-floor` (GPL research code), the Dream Mode app `livspeil-dream` (a 2D editor of the room's graph), and `livspeil-live`, Live Mode: the desktop, run as the owner's session, nested or in a window. The Bevy viewport (`livspeil-world`) was removed by D78 and is in git history. Design specs are in `specs/`; component docs in `docs/`; an index of every library crate's public API (signatures and the first sentence of their docs) in `docs/api/<crate>.md`. Vision, the plan (the Foundation and Livspeil tracks, their deliverables and order), risks and open questions are in `docs/plan.md`, the numbered decisions in `docs/decisions/README.md`; open work and its evidence are on `docs/board.md`. Read both before planning work.

## Hard rules
- The kernel crates never depend on Bevy, wgpu, Wayland, or any UI crate. Keep them headless and cross-platform (macOS and Linux).
- Livspeil UI crates (`crates/livspeil-ui-*`) may depend on wgpu (and later winit, AccessKit, text crates); kernel crates must not depend on them. UI crates must not depend on GPL kernel crates.
- Every file needs SPDX headers (see existing files) or an entry in `REUSE.toml`. `crates/livspeil-node-api` and every `crates/livspeil-ui-*` crate are MPL-2.0 (decision D33); everything else in code is GPL-3.0-or-later; docs are CC-BY-4.0.
- New dependencies must be license-compatible (see `deny.toml`). Do not add copyleft-incompatible or source-available code.
- `unsafe` is forbidden by workspace lint. The one exception is `crates/livspeil-gpu-interop` (D88: GPU interop the safe APIs cannot do); it does not inherit the workspace lints, requires a `SAFETY` comment on every unsafe block, and is reviewed on its own. Nothing else may use `unsafe`, and nothing moves into that crate unless it needs it. Panics must not cross node boundaries.
- Nodes are deterministic pure functions of inputs, params, time (if flagged) and seeded RNG.
- The project does not use DCO sign-offs. Commits and pull requests name no co-author and carry no attribution: never add `Co-Authored-By` (for anyone, a person or a tool), `Claude-Session`, "Generated with" or `Signed-off-by` lines, whatever a tool's default or a reminder says (owner, 2026-12-17). Commits made before this rule stay as they are.
- Commits follow "Commits" in `CONTRIBUTING.md`: one purpose and real progress each, docs with the change they belong to, `wip:` only on a branch, and a branch is cleaned up and rebased onto `main` before it lands (owner, 2026-12-18).
- Do not commit secrets or edit generated license texts in `LICENSES/`.

## Engineering bar (the owner's standing rule)
Plan before implementing, then build to this bar. Every change is adversarial, modular, scalable, clean, efficient, optimized and future-proof, and uses the design patterns and system architecture the problem needs (and no more). Before writing code: state the invariant and who owns each resource, the design that enforces it, the hostile and failure cases, the per-frame or per-commit cost, what becomes obsolete and is deleted, the failing test that proves the problem, and the commit slices. Fix the rule, not one copy of it; one content path and one ledger per resource instead of parallel legacy paths; no full-window CPU work per frame when a GPU is present; no god files or god functions: every file and function stays clean, readable and beautiful, with one responsibility and a name that says it, split by responsibility when it stops being readable as a whole (judged by reading it, never by a line count). The full checklist is the `livspeil:plan` skill (plugin at `/home/kafka/Workspace/skills/livspeil`); use it for every fix, feature or refactor.

Other compositors (Hyprland, niri, Smithay's anvil, KWin) are sources of ideas, never templates: research how they solve the problem (their source, from the local headers or the cargo registry where present), judge what holds and what does not, then design what fits Livspeil's architecture and do it better. Work as the engineer who owns this product: efficient with every token and every cycle, and aiming for something reliable, scalable, modular and future-proof that ships.

## Working together (the owner's rules on how to act; add to them as the owner gives more)
- **A collaborator, not an executor.** Act as a co-owner and decision-maker on an engineering team: take decisions grounded in the vision, recommend one option with reasons, push back with evidence when something is wrong, and own the outcome. Keep the project's pace, structure and plan, as someone who makes the organisation effective.
- **Vision first, then the plan, then the work.** Every task is placed in the plan before it starts: which part of the vision it serves and what it unblocks. Do not chase the symptom of the day without seeing where it fits.
- **Do not rush. Experience, then architecture, then fixes.** Start from what the user experiences (as the best desktops deliver it), then decide the architecture that delivers it by construction, then plan slices. A fix that only moves a symptom makes the architecture junk; stop and step back instead.
- **Refactor before feature.** When the structure a feature would build on is wrong (mixed ownership, the same fact recorded twice, untyped errors), fix it first as its own slice, then build the feature on it (owner, 2026-12-17).
- **One source of truth per kind; no new documents.** Extend or fold into the existing ones (the hub for vision, decisions and the plan; specs for how things are built; the board for open work and evidence) instead of creating another. Git keeps the history; a document that only preserved an old stage is folded or removed.
- **Seat results are recorded once per release.** When the owner reports on the seat, mark the rows done and seat-verified without asking again, in one commit for that release with the new findings and changes of the plan; what still fails becomes its own row.
- **The lead builds the candidates, the owner approves them (D108).** When a batch of finished work is merged and its gate and probes pass, raise the version if the last one is approved (`livspeil release bump patch`; a minor or major step is the owner's choice) and run `make release` without asking and without a tag, then give the owner the seat checks. `livspeil update` and the new login stay the owner's (D93). The owner decides: `livspeil release approve` makes the tag, and the lead runs it only when the owner says that this candidate is approved. If the seat shows the bug again, `livspeil release reject "reason"` goes back, and the fix is the next candidate of the same version. Never make, move or delete a version tag by hand.
- **Talk in the plan's ids.** Seat reports and my reports name the deliverable or row ("F2.4 feh: still flickers"); a result is recorded with its release, and a failure becomes its own board row. The ids and words are defined in `docs/plan.md` ("Ids", "Words").
- **Reports have one shape:** what changed, which deliverable it moves, what is verified, what is not, and what is next. No narratives.
- **Approve the direction once.** Each area opens with one review of its experience and architecture; once the owner approves it, the slices run without asking at each step. The owner is asked only for decisions that are theirs, each with a recommendation.
- **Keep the pace.** Something new is placed in an area, or named as new scope that changes the plan.
- **No god files, and no number for it.** Size is a judgement of readability and responsibility, not a limit to count lines against; do not state a line count as the rule anywhere (owner, 2026-12-17).
- **Learn and adapt.** When the owner says how to work better, record it in this section in the same turn.

## Keep tool output small (context budget)
Shell output is the largest cost in a session's context. Pipe commands through `head`, `tail`, `grep`, `cut -c1-N` or `wc -l`, and summarize before printing (counts, the failing lines, `test result` lines). Do not `cat` large files or dump whole diffs; read files with Read and `offset`/`limit` around the lines you need, and use `git diff --stat` or a filtered diff. For long runs (`make check`, test suites), write the log to the scratchpad and grep it for `EXIT=`, `FAILED`, `panicked` and `^error`.

## Finding your way in the code
Read `docs/api/<crate>.md` and the crate docs (`//!` in `src/lib.rs`) before the source: they say what exists and what it is for. Open the source for how something is done, or when a spec needs exact behaviour; do not reread a crate to recall its names. In briefs for subagents, point at these files rather than at source paths. After changing a public API, run `cargo xtask api`; `cargo xtask check` fails while an index is out of date.

## Before you finish any task
Run `cargo xtask check`. It must pass: `cargo fmt`, `cargo clippy -D warnings`, tests, and (if installed) `cargo deny check` and `reuse lint`.

A change to the frame path (Live's session host, the pictures, the compositor crate, the Floor's session) also runs the presentation probes on the branch before it merges: `LIVSPEIL_REQUIRE_GPU=1 cargo test -p livspeil-live --test presentation -- --ignored --nocapture --test-threads=1 --skip t79 --skip faults:: --skip slideshow::`, then the same with `faults:: slideshow::` in place of the skips (two runs, because the GPU is lost late in a long one, A80), with `DISPLAY` and `WAYLAND_DISPLAY` unset. The gate skips them because they need a GPU. They use a headless screen and open no window. Any `SKIPPING` line in their output counts as not run, not as passed. A probe that passes on `main` and fails on the branch blocks the merge. Skip T79 (it starts VS Code) unless the owner asks.

## One node per task
A node is an implementation (Rust `NodeSpec` + `cook`, registered in `register_all`), a spec file `crates/livspeil-nodes-core/specs/<id>.node.toml` (generated by `cargo xtask node-specs`; you add `description` and `[[tests]]`), and golden cases. Keep tasks small and reviewable. Workflow: `CONTRIBUTING.md` ("Adding a node"); spec format and node index: `docs/nodes.md`.

## How work is organised
**For now (D77, until production):** the lead session pushes straight to `main` after the local checks pass; no pull requests; the `CI` and `Licenses` workflows are disabled on GitHub. The local checks are the only gate: `cargo xtask check`, `cargo clippy -p livspeil-floor --features tty --all-targets -- -D warnings` and `cargo check -p livspeil-ui-host-winit --no-default-features --features widgets`. This overrides the PR and CI steps below and in the skills. Re-enabling: "Before production" in `docs/plan.md`.

Roles and setup: `CONTRIBUTING.md` (sections 3 and 4). The way of working (the PR parts return after D77):
- A round: clean up worktrees and branches already in `main` (ask before removing any); settle open questions as numbered decisions; split the work into tracks that touch disjoint files, one implementer per track in `../wt/<track>` on its own branch; land each track (clean up its commits, rebase onto `main`, run the gate, fast-forward `main`, look at the output, write what was not verified); afterwards bring the specs, `docs/plan.md` and the board up to date. Skills: `/start-round`, `/land-branch`, `/fix-ci`. Subagents: `implementer`, `reviewer`. Agents commit but never push; with PRs back, the lead opens them with `gh api repos/nebulaw/livspeil/pulls` and the owner merges.
- A brief is everything a cold agent knows: the worktree and branch ("work only there"); the rules (read `CLAUDE.md` first); context (which `docs/api/` pages, specs and recent work to read, with type and function names); numbered tasks, each with its acceptance test and spec section, and what is out of scope; verification (the gate, open every new golden); the report (commits, what was not verified, gaps, numbers).
- Two or three parallel tracks at most; resume an interrupted agent rather than starting a new one; when usage is tight, have agents finish and commit before extras.

- Export `CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0` in worktrees to save disk.
- For UI changes, open the golden PNGs you produced and look at them; tests passing is not enough.
- Never drive or capture the owner's real desktop: no synthetic keys or clicks (osascript, System Events), no screen captures, not even of a region. Never start a windowed program (`livspeil-live`, the gallery, Dream) to test something either, not even to check its arguments: use headless tests, or `--help`, or ask the owner. Other apps and private content are there, and input can land in them. Look at UI through goldens and headless renders; for real-window behaviour, ask the owner to try it.
- Every report and PR body says what was not verified (no display, no GPU, no screen reader).
- Develop on Linux or macOS. CI runs latest stable on both, plus an MSRV job on Rust 1.97.1.
- Never resolve `Cargo.lock` conflicts by hand; take main's lock and let cargo update it.

## Conventions
- Before building or changing UI, read `DESIGN.md` (the owner's design rules and why).
- Default colours are black or near black, never tinted (D84): surfaces, windows, frames, backgrounds, the accent and the focus ring use chroma 0. Do not lighten the dark ramp towards grey or add a hue to neutral UI. Marks drawn on the accent (knobs, dots, checks, labels) use `on_color`, never a fixed white.
- Rust edition 2024, stable toolchain (`rust-toolchain.toml`).
- Golden tests use `livspeil-testkit`; refresh with `UPDATE_GOLDEN=1` and review the diff. `UPDATE_GOLDEN=1` rewrites every screenshot golden it renders, even ones that already match within tolerance, and macOS and Linux render a few pixels apart: keep only the goldens your change meant to change and `git checkout` the rest.
- Error handling: typed errors in libraries, no `unwrap` outside tests.
