# SPDX-FileCopyrightText: 2026 Livspeil contributors
# SPDX-License-Identifier: GPL-3.0-or-later

# Shortcuts for the commands used day to day. `make` lists them.
# Targets marked (owner) open windows on the desktop: agents never run
# them (CLAUDE.md); they use the headless targets.

.DEFAULT_GOAL := help
.PHONY: help check api build release wake nested session dream gallery test-gpu probe goldens

# Apps for `make nested`, one word each (alacritty, foot). For a command
# with arguments use ARGS: make nested ARGS='--spawn "vkcube --wsi wayland"'
# No application is started implicitly; choose one explicitly with SPAWN.
SPAWN ?=
ARGS ?=
ROOM ?= examples/sun-and-lamp.room
CRATE ?=
# Where `make session` keeps the session's output (Live and the Floor).
# Match the runtime's XDG rule: a relative XDG_STATE_HOME is invalid.
SESSION_STATE_HOME ?= $(if $(filter /%,$(XDG_STATE_HOME)),$(XDG_STATE_HOME),$(if $(HOME),$(HOME)/.local/state,))
SESSION_LOG ?= $(if $(SESSION_STATE_HOME),$(SESSION_STATE_HOME)/livspeil/session.log,)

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

release: ## (owner) Build and install the clean Git-tagged commit
	cargo xtask release

wake: build ## (owner) Live with sample windows
	target/release/livspeil wake

nested: build ## (owner) Nested Live with real apps: SPAWN="alacritty", ARGS=...
	target/release/livspeil wake --nested $(foreach app,$(SPAWN),--spawn $(app)) $(ARGS)

# pipefail: the session's exit status, not tee's.
session: SHELL := bash
session: ## (owner, from a console) Live on the seat with real apps: SPAWN=..., Super+Shift+Q leaves; log in ~/.local/state/livspeil
	@test -n "$(SESSION_LOG)" || { echo "session: set HOME, absolute XDG_STATE_HOME, or SESSION_LOG" >&2; exit 2; }
	$(MAKE) build
	@mkdir -p $(dir $(SESSION_LOG))
	@# The last session's log is kept: a crash's evidence survives a restart.
	@if [ -f "$(SESSION_LOG)" ]; then mv -f "$(SESSION_LOG)" "$(SESSION_LOG:.log=.previous.log)"; fi
	@echo "session log: $(SESSION_LOG) (the last one: $(SESSION_LOG:.log=.previous.log))"
	set -o pipefail; target/release/livspeil wake --session $(foreach app,$(SPAWN),--spawn $(app)) $(ARGS) 2>&1 | tee $(SESSION_LOG)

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
