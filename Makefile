# SPDX-FileCopyrightText: 2026 Livspeil contributors
# SPDX-License-Identifier: GPL-3.0-or-later

# Shortcuts for the commands used day to day. `make` lists them.
# Targets marked (owner) open windows on the desktop: agents never run
# them (CLAUDE.md); they use the headless targets.

.DEFAULT_GOAL := help
.PHONY: help check api build release wake try nested session dream gallery test-gpu probe goldens

# `SPAWN` is one shell command, optionally with arguments: for example
# `make try SPAWN='vkcube --wsi wayland'`. `SPAWN="a b"` is ONE command `a`
# with argument `b`, never two applications. Use the CLI directly with
# repeated `--spawn` when more than one command is needed.
# No application is started implicitly; choose one explicitly with SPAWN.
SPAWN ?=
ARGS ?=
ROOM ?= examples/sun-and-lamp.room
CRATE ?=
# Checks and tests save disk: no debug info, no incremental cache.
check api test-gpu probe goldens: export CARGO_PROFILE_DEV_DEBUG := 0
check api test-gpu probe goldens: export CARGO_INCREMENTAL := 0

help: ## List the targets
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | sed -e 's/:.*## /\t/' | expand -t 12

check: ## The full gate: xtask check, Floor with tty, host without default features
	cargo xtask check
	cargo clippy -p livspeil-floor --features tty --all-targets -- -D warnings
	cargo check -p livspeil-ui-host-winit --no-default-features --features widgets

api: ## Write docs/api again after a public API change
	cargo xtask api

build: ## Release build of livspeil and livspeil-live
	cargo build --release -p livspeil-cli -p livspeil-live

release: ## (owner) Build and install the next candidate of the version in Cargo.toml (clean tree, no tag); raise it with `livspeil release bump patch|minor`
	cargo xtask release

wake: build ## (owner, from a console) Live on the seat; logs are created by Livspeil
	target/release/livspeil wake $(if $(strip $(SPAWN)),--spawn "$(SPAWN)") $(ARGS)

try: build ## (owner) Live in a window; SPAWN="cmd args" is ONE command (repeat --spawn in the CLI for more), or ARGS=--demo
	target/release/livspeil try $(if $(strip $(SPAWN)),--spawn "$(SPAWN)") $(ARGS)

nested: try ## (owner) Compatibility name for `make try`; SPAWN="a b" is one command, not two apps

session: wake ## (owner, from a console) Compatibility name for `make wake`; SPAWN="cmd args" is one command

dream: ## (owner) Dream Mode on ROOM=examples/sun-and-lamp.room
	cargo run --release -p livspeil-dream -- $(ROOM)

gallery: ## (owner) The UI gallery
	cargo run -p livspeil-ui-gallery

test-gpu: ## GPU tests on this machine: DMA-BUF import and render targets, nested Live's GPU path (N36), the session's frames (T20 to T23)
	cargo test -p livspeil-gpu-interop -- --nocapture
	cargo test -p livspeil-live --test nested n36 -- --nocapture
	cargo test -p livspeil-live --test session -- --nocapture

probe: ## Real apps (vkcube, alacritty, foot) against nested Live, headless (Linux)
	cargo test -p livspeil-live --test real_clients -- --ignored --nocapture --test-threads=1

goldens: ## Refresh CRATE=... goldens, then list them: keep only those meant to change
	@test -n "$(CRATE)" || { echo "usage: make goldens CRATE=livspeil-live"; exit 2; }
	UPDATE_GOLDEN=1 cargo test -p $(CRATE)
	@git status --short -- '*.png'
