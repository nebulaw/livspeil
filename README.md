# Livspeil

An Arch-based operating system whose desktop is a scene you author: 2D or 3D, built from **Charms** (typed-port node-graph widgets), edited in place in **Dream Mode** and used in **Live Mode**. Think Houdini/Blender/Affinity-grade tools as the substrate, not a set of example scenes.

## Status

Early and moving fast; not ready for anyone's daily use but the owner's.

- **Built:** the headless kernel (node graphs, parameters, rooms, scripts, WASM nodes, the `livspeil` command line); Livspeil UI, the toolkit and design system; Dream Mode as a 2D editor of a room's graph; and Live Mode, which already runs as the owner's desktop session on Linux, with the Floor serving Wayland and X11 apps.
- **Now:** the Foundation, everything a desktop must do as well as macOS, Windows, KDE and GNOME before the authored desktop matters: rendering and frame pacing first.
- The plan, its two tracks and the order of work: [`docs/plan.md`](docs/plan.md). Open work: [`docs/board.md`](docs/board.md).

## Quick start

Rust stable (pinned by `rust-toolchain.toml`); Linux or macOS. Setup for Arch Linux: [`CONTRIBUTING.md`](CONTRIBUTING.md#4-development-setup).

```sh
make check                                    # the full local gate: fmt, clippy, tests, licenses
cargo run -p livspeil-cli -- validate examples/sun-and-lamp.room
cargo run --release -p livspeil-dream         # Dream Mode
cargo run --release -p livspeil-ui-gallery    # every widget, live
make nested SPAWN="alacritty"                 # Live Mode with real apps, in a window (Linux)
```

`make` lists the other shortcuts. Every command, option and how-to (the
command line, scripting, Dream Mode, releases, Live Mode nested and as the
session, the gallery): [`docs/usage.md`](docs/usage.md).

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

## License

Core: GPL-3.0-or-later. Node API, SDK and Livspeil UI: MPL-2.0. Docs and specs: CC BY 4.0. See [docs/licensing.md](docs/licensing.md) and [CONTRIBUTING.md](CONTRIBUTING.md).
