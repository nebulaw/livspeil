# Contributing to Livspeil

Thank you for helping. Every commit carries a sign-off, and once the **CLA** is in force every contributor signs it once.

## 1. Contributor License Agreement (CLA)

The CLA ([CLA.md](CLA.md)) lets the project keep its licensing flexible (for example loosening the UI or SDK licenses later) while you keep the copyright to your work. The current text is a **draft pending legal review**; the CLA check is switched off until it is final. Until then, outside contributions are accepted only on the understanding that you will sign the final CLA before merge.

### Sign-off

Every commit ends with a line by which its author certifies the [Developer Certificate of Origin 1.1](https://developercertificate.org/): that you wrote the change, or have the right to submit it under the project's licenses.

```
Signed-off-by: Your Name <you@example.com>
```

`git commit -s` adds it, and `git rebase --signoff main` adds it to a whole branch. The name and address are those of the commit's author. Only the author can give it: never add one for somebody else. A check on every pull request refuses a commit without it; run it yourself with `.github/scripts/check-signoff.sh main HEAD`.

## 2. Licensing of your contribution

Your contribution is licensed under the license of the part you modify: GPL-3.0-or-later by default, MPL-2.0 for `crates/livspeil-node-api`, every `crates/livspeil-ui-*` crate and `sdk/python`, CC BY 4.0 for docs and specs. Every file needs SPDX headers (`SPDX-FileCopyrightText` and `SPDX-License-Identifier`) or an entry in `REUSE.toml`. Dependencies must pass `cargo deny check`. Details: [docs/licensing.md](docs/licensing.md).

## 3. AI-assisted contributions

Using AI tools is welcome. You remain responsible: you must understand and have reviewed what you submit, and by submitting you confirm you have the right to submit it under the project's licenses. Say so in the pull request when a substantial part was generated. Apart from your sign-off, commits carry no trailers such as `Co-Authored-By`; turn off the ones your tools add. The project itself is written by its owner with Claude Code, whose setup the repository ships; the owner's agents sign off under the owner's standing authority (D110, and the README's "How it is made"):

| Path | What |
|---|---|
| `CLAUDE.md` | The rules every session and agent reads first, and how the owner and the agents work together |
| `.claude/settings.json` | Shared permissions: cargo, read-only git and `gh`, and file edits run without asking; pushing, `gh api` writes, deleting files and destructive git always ask. Personal extras go in `.claude/settings.local.json` (ignored by git) |
| `.claude/agents/implementer.md` | A subagent that builds one scoped change in its own worktree and commits, never pushes |
| `.claude/agents/reviewer.md` | A read-only subagent that reviews a finished branch against its spec |
| `.claude/skills/` | `/start-round`, `/land-branch`, `/fix-ci` |

The roles: the **owner** decides product direction, open questions, licenses and what lands. The **lead session** (the Claude the owner talks to) places work in the plan, writes briefs, reviews, looks at real output, keeps the documents true and lands the work. **Implementer agents** each own one scoped change in one worktree. The **reviewer** reads high-stakes work cold, so the work does not grade itself. Start the lead from the main checkout (`cd livspeil && claude`) so it reads `.claude/settings.json`, `CLAUDE.md` and the skills.

## 4. Development setup

On Arch Linux:

```sh
sudo pacman -S --needed base-devel git github-cli rustup python \
    fontconfig vulkan-icd-loader vulkan-tools reuse libxkbcommon
# plus the Vulkan driver for your GPU: vulkan-radeon, vulkan-intel or nvidia-utils
rustup default stable            # rust-toolchain.toml pins the channel
cargo install cargo-deny --locked
make check                       # the gate (section 7)
```

Disk: every git worktree has its own `target/` (several GB for the UI
crates); keep about 30 GB free when three agents run at once. Exporting
`CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0` roughly halves it. Cargo
never removes a compiled unit whose hash went stale, so `cargo xtask check`
first sweeps units no build has written for 3 days (`cargo xtask sweep
[--days N]` by hand).

## 5. Workflow

1. Open an issue or discussion for anything non-trivial.
2. Branch from `main`; keep pull requests small and focused (one node, one feature).
3. Run `make check` locally.
4. New nodes need a spec file, an implementation and a golden test (see [Adding a node](#adding-a-node)).
5. Golden file changes are reviewed by hand; never accept them blindly.

### Commits

A stranger should be able to read only the subjects and understand how the
project moved.

**What a commit is**

- One purpose. A message that needs "and" is usually two commits.
- Real progress: it changes behaviour, proves something with a test, improves
  the structure, or records a decision. If nobody would ever look for it, it
  is not a commit.
- Complete: it builds and passes its tests alone, so that it can be reverted
  or bisected.
- A fix, its test (which failed before) and its docs go together.
- Moving code and changing behaviour are separate commits, the move first.

**Documentation**

- No commit only for status: a row of `docs/board.md` changes in the commit
  that does the work.
- A commit of only docs stands on its own: a decision, a new spec, or a real
  correction.
- Seat results, new findings and changes of the plan go into one commit for
  each release.

**The message**

- Subject: `type(scope): what is now true (A73)`, on one short line. Types:
  `feat`, `fix`, `refactor`, `perf`, `test`, `docs`, `build`, `chore`. It makes
  sense without the id.
- Body: the cause, why this solution, and what it does not cover. The diff
  already says what changed.
- The author's sign-off is the only trailer: no co-author, tool or session
  lines.

```
fix(floor): a click on a still pointer sends no motion (A47)

XWayland reads a motion as a change of device, and Chromium then forgets
its wheel position, so the first notch was lost. The place is now sent only
when the app has not been told it yet.

Signed-off-by: Your Name <you@example.com>
```

**Unfinished work**

- `wip: ...` is for work that has to stop halfway, only on a branch. Its body
  says what works, what is broken and what comes next.
- It never reaches `main`: it is folded into proper commits first.

**Before a branch reaches `main`**

- Fold review fixes and corrections into the commits they correct.
- Rebase onto `main`; do not merge `main` into the branch. `main` is a
  straight line.
- Never rewrite what is pushed, tagged or released; a fix after that is a new
  commit.

### Release notes

Every version tag carries its notes, in the headings of [Keep a
Changelog](https://keepachangelog.com/en/1.1.0/) and in plain text (a tag's
message is not Markdown):

```
Eden 0.1.11

Added
- Apps get time to save when you leave the desktop.

Fixed
- Menus opened with a key stay open.
```

- The headings, in this order, and only those with something to say: Added,
  Changed, Deprecated, Removed, Fixed, Security.
- Written for the people who use Livspeil: what they notice, in one short
  sentence each (at most 200 characters). Not a list of commits; no ids, crate
  names or file names.
- What changed since the last approved version. Work that nobody notices is left
  out, or is one line under Changed when the version is mostly that.
- `livspeil release approve --notes` writes the first line, checks the form and
  makes the tag.

## 6. Repository layout

```
crates/        kernel (livspeil-*), SDK (livspeil-node-api), UI kit (livspeil-ui-*),
               Floor (livspeil-floor), Desk, Live, Dream, GPU interop, gallery
sdk/python/    Python SDK for scripts
wit/           WASM node interface
examples/      *.room packages
assets/        fonts, icons, cursors (with their licenses)
specs/         how each component is built (one spec per component)
docs/          the hub (vision, decisions, plan), the board (open work),
               the test plan, component references, decision records
xtask/         cargo xtask check | api | node-specs | shot
.claude/       Claude Code setup: permissions, agents, skills
```

The crates (each one's public API is indexed in [`docs/api/`](docs/api/README.md)):

| Path | What |
|---|---|
| `crates/livspeil-node-api` | Public node/Charm API surface (MPL-2.0) |
| `crates/livspeil-graph` | Networks, type checking, cook scheduler (M0.2) |
| `crates/livspeil-params` | Parameters, animation, expressions (expression language done; parameters next, M0.5) |
| `crates/livspeil-room` | The room document: KDL v2 `room.kdl` format, canonical form, migrations, `assets.lock` (M0.4) |
| `crates/livspeil-cmd` | Command bus, undo/redo, journal (M0.3) |
| `crates/livspeil-nodes-core` | Core nodes: math, logic, vector, time, sky, color, text (M0.6), subnet and output nodes (M0.7), tables, ramps and fs (M0.8), events (M0.10) |
| `crates/livspeil-testkit` | Golden-file harness |
| `crates/livspeil-script` | Script worker host: out-of-process scripts, capabilities, limits (M0.14) |
| `crates/livspeil-wasm-host` | Sandboxed WebAssembly node packages (third-party Charms in process) |
| `crates/livspeil-cli` | `livspeil` headless command line (`validate`, `fmt`, `cook`, `diff`, `assets`, `run`) |
| `crates/livspeil-floor` | The Floor, Livspeil's Wayland compositor (Smithay), Linux only: the protocol-only server behind `livspeil try` (`server`), and the spike with a nested build and a bare-metal skeleton; see `docs/decisions/floor-renderer.md` (GPL-3.0-or-later) |
| `crates/livspeil-ui-core` | UI core: models, views, element diffing, input and focus, animation driver, frame loop, paint list (MPL-2.0, like every UI crate) |
| `crates/livspeil-ui-layout` | Geometry, Taffy flex/grid/block layout over a retained tree, dock and infinite-canvas layouts |
| `crates/livspeil-ui-theme` | Design tokens, materials, motion profiles, theme/motion config loading and hot reload |
| `crates/livspeil-ui-render` | Display list, wgpu renderer (quads, materials with backdrop blur, glyphs) and CPU reference rasterizer |
| `crates/livspeil-ui-text` | Text shaping, layout, editing model and glyph atlas (on Parley) |
| `crates/livspeil-ui-icons` | The embedded Boxicons set and its coverage rasterizer (MPL-2.0 code; the icons are CC BY 4.0) |
| `crates/livspeil-ui-paint` | Paint bridge: core scenes to display lists, cached text shaping and glyph atlas uploads |
| `crates/livspeil-ui-widgets` | Widgets: buttons, toggles, check boxes, radios, segmented control, slider, number and text fields, select, tooltip |
| `crates/livspeil-ui-a11y` | Accessibility: incremental AccessKit trees from the UI core and action routing |
| `crates/livspeil-ui-shot` | Headless screenshots of UI scenes and the golden-image diff harness |
| `crates/livspeil-ui-host-winit` | Desktop host: winit window, wgpu surface and `PaintRenderer`, frame pacing, input, IME, cursors, clipboard and AccessKit (macOS first) |
| `crates/livspeil-dream` | Dream Mode app, first slice: build or open a room, edit its graph and watch it run |
| `crates/livspeil-desk` | The desktop as a headless model: layers, clients, surfaces, focus, commands and policy (`specs/desk.md`) |
| `crates/livspeil-shell` | The shell: the menubar, the launcher and the dock, over the messages with the core (F14) |
| `crates/livspeil-shell-messages` | What the core and the shell tell each other: typed messages, the shell's copy of the desktop, bounded queues (D121) |
| `crates/livspeil-apps` | Installed apps read from their desktop entries: names, icons, commands |
| `crates/livspeil-state-file` | Small state files of the core and the shell: where they live, read with a bound, written whole or not at all |
| `crates/livspeil-live` | Live Mode: the desktop, in a window, nested or as the session (D86) |
| `crates/livspeil-log` | Shared numbered session-log paths, retention and stderr capture |
| `crates/livspeil-gpu-interop` | GPU interop the safe APIs cannot do: DMA-BUF import, render targets, explicit sync; the one crate allowed `unsafe` (D88) |
| `crates/livspeil-inspect` | What a part of Livspeil reports about itself on request: the Floor's report (D129) |
| `crates/livspeil-release` | Local releases and updates (D93) |
| `crates/livspeil-ui-gallery` | Component gallery: every widget, material, the type scale and motion settings, live (app and headless pages) |
| `sdk/python` | Python SDK for scripts (MPL-2.0, standard library only) |

## 7. Checks

Until production (D77) the local checks are the gate: `make check` runs
`cargo xtask check` (fmt, clippy, tests, and `cargo deny` and `reuse lint`
when installed), the Floor's `tty` clippy and the headless widgets build.
The GitHub `CI` and `Licenses` workflows (Linux and macOS, latest stable and
the minimum Rust version, lavapipe for GPU tests) are switched off until
then; the hub's "Before production" says how they come back. Golden images
render on the CPU reference rasterizer, so they match across machines; GPU
and CPU renders are compared within a tolerance, serialized.

## 8. Development machines

The owner develops on Arch Linux (D51) with an NVIDIA RTX 5070 Ti; an
Intel-iGPU laptop is the low-end baseline and a VM the install target.
macOS stays supported for the UI kit and the kernel through CI.

## Adding a node

A node is a spec file, a Rust implementation and tests. Keep it to one node per pull request. For a core node:

1. **Implement** the node in `crates/livspeil-nodes-core/src/` (`NodeSpec` built in `new()`, a pure, deterministic `cook`; typed `NodeError`s, no panics) and **register** it in `register_all` in `src/lib.rs`.
2. **Generate its spec file** with `cargo xtask node-specs`. This writes `crates/livspeil-nodes-core/specs/<id>.node.toml` from the Rust `NodeSpec` (id, version, summary, flags, ports, defaults) and refreshes `docs/nodes.md`.
3. **Document and test it in the spec file**: add a `description` and `[[tests]]` cases (inputs, expected outputs or `expect_error`; see [docs/nodes.md](docs/nodes.md#spec-file-format) for the format). Cover the defaults, typical values and every error and edge case (`NaN`, infinities, empty tables). Run `cargo xtask node-specs` again so `docs/nodes.md` picks up the description.
4. **Add golden cases** for the node in `crates/livspeil-nodes-core/tests/golden*.rs`, refresh them with `UPDATE_GOLDEN=1` and review the diff.
5. Run `cargo xtask check`.

`crates/livspeil-nodes-core/tests/node_specs.rs` fails when a registered node has no spec file (or a file has no node), when a spec file's generated part differs from the Rust `NodeSpec`, when a `[[tests]]` case fails or when `docs/nodes.md` is stale; its message says which file and how to fix it. Changing ports or behavior incompatibly means bumping the node's `version`.
