# Livspeil

An Arch-based operating system whose desktop is a scene you author, 2D or 3D, edited in place in **Dream Mode** and used in **Live Mode**. The scene is built from **Charms**: widgets and mini apps, each with its own backend built as a typed graph of nodes and scripts, connected to each other through typed inputs and outputs. Think Houdini/Blender/Affinity-grade tools as the substrate, not a set of example scenes.

## Status

Early and moving fast; not ready for anyone's daily use but the owner's.

- **Built:** the headless kernel (node graphs, parameters, rooms, scripts, WASM nodes, the `livspeil` command line); Livspeil UI, the toolkit and design system; Dream Mode as a 2D editor of a room's graph; and Live Mode, which already runs as the owner's desktop session on Linux, with the Floor serving Wayland and X11 apps.
- **Now:** the Foundation, everything a desktop must do as well as macOS, Windows, KDE and GNOME before the authored desktop matters: the windows and their motion are built, and the everyday desktop (menubar, dock, controls, Settings) is next.
- The plan, its two tracks and the order of work: [`docs/plan.md`](docs/plan.md). Open work: [`docs/board.md`](docs/board.md).

## Quick start

Rust stable (pinned by `rust-toolchain.toml`); Linux or macOS. Setup for Arch Linux: [`CONTRIBUTING.md`](CONTRIBUTING.md#4-development-setup).

```sh
make check                                    # the full local gate: fmt, clippy, tests, licenses
cargo run -p livspeil-cli -- validate examples/sun-and-lamp.room
cargo run --release -p livspeil-dream         # Dream Mode
cargo run --release -p livspeil-ui-gallery    # every widget, live
make try SPAWN="alacritty"                   # Live Mode with real apps, in a window (Linux)
```

`make` lists the other shortcuts. Every command, option and how-to (the
command line, scripting, Dream Mode, releases, Live Mode with `try` and
`wake`, the gallery): [`docs/usage.md`](docs/usage.md).

## Where things are

| Path | What |
|---|---|
| [`docs/plan.md`](docs/plan.md) | Vision, the plan, architecture, risks, open questions; and a map of every other document |
| [`docs/board.md`](docs/board.md) | Open work by plan area, with evidence |
| [`docs/decisions/`](docs/decisions/README.md) | Every numbered decision |
| [`specs/`](specs/README.md) | How each component is built |
| [`docs/usage.md`](docs/usage.md) | Commands and how-tos |
| [`docs/api/`](docs/api/README.md) | Every library crate's public API |
| [`CONTRIBUTING.md`](CONTRIBUTING.md) | Setup, the repository's layout and crates, checks, the CLA, adding a node |
| [`DESIGN.md`](DESIGN.md) | The design rules |

## How it is made

Livspeil is written by its owner with AI coding agents (Claude Code; its setup is in [`.claude/`](.claude/) and [`CLAUDE.md`](CLAUDE.md)). The owner directs the work and answers for every change: each commit is authored and signed off as `nebulaw`, the agents' commits included, under the owner's standing authority (decision D110), and a release is used only after the owner has tried and approved it. Other contributors say in their pull request when a substantial part was generated ([CONTRIBUTING.md](CONTRIBUTING.md), section 3).

## License

Core: GPL-3.0-or-later. Node API, SDK and Livspeil UI: MPL-2.0. Docs and specs: CC BY 4.0. See [docs/licensing.md](docs/licensing.md) and [CONTRIBUTING.md](CONTRIBUTING.md).
