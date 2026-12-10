<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# Livspeil debugger

The debugger is a first-class Livspeil subsystem for investigating the
boundary between protocol state, scene composition, UI layers and output
presentation. It is not a second compositor and it is not a prettified log
viewer.

## Current slice

The forensic trace is mounted with every Live desktop, but remains closed and
cheap when unused. It is appended after client-owned overlays, so its visual
surface is the topmost Livspeil layer when open. Its transparent root does not
take pointer input outside its controls.

Open it with:

| Mode | Toggle | System trace | UI inspector |
| --- | --- | --- | --- |
| augmented / nested | `Alt+Shift+D` | `Alt+Shift+S` | `Alt+Shift+I` |
| session | `Super+Shift+D` | `Super+Shift+S` | `Super+Shift+I` |

The bindings are ordinary Live actions (`debug.toggle`, `debug.system` and
`debug.ui`), so the configured modifier remains the only mode-specific policy.

The first production surface provides:

- an immutable snapshot of the Live desktop's output, workspaces, windows,
  overlays, z-order, geometry, opacity, visibility and hit-test status;
- a spatial scene map whose rectangles use the same logical output geometry
  as Live's compositor model;
- selected-layer details and a causal trace for scene placement and input
  eligibility;
- a bounded, 256-entry event ring with monotonic sequence and elapsed time;
- an explicit freeze action that copies only diagnostic data and never retains
  a client, GPU resource or model borrow;
- a read-only UI tab backed by `App::dump_tree`, clearly marked as a textual
  first adapter while structured UI inspection is being added.

The system trace reports missing host data as `waiting` rather than inventing
healthy values. In particular, Floor source pixels, GPU import, composition,
damage and presentation are not considered observed until their adapters are
connected.

## Architecture

```text
Floor / Live / Pictures / host
        │  typed, bounded facts
        ▼
  immutable DebugSnapshot + EventLog
        │
        ├── forensic trace view
        ├── control-room view
        └── UI inspector view
```

The current contracts live in:

- `crates/livspeil-live/src/debug.rs`: targets, layer records, health,
  snapshots and the bounded event log;
- `crates/livspeil-live/src/debug_view.rs`: the forensic visual surface and
  its controls;
- `crates/livspeil-live/src/view.rs`: stable mounting and topmost ordering;
- `crates/livspeil-live/src/keys.rs`: mode-aware actions and bindings.

The event log is deliberately bounded and sampled at the producer boundary.
Messages contain categories, severity, target identity and short diagnostic
text; they do not contain client pixels or unbounded protocol payloads.

## Firefox invisible-popup investigation

The forensic view is designed around the observed failure:

```text
popup lifecycle / input region
        → Live scene placement
        → source pixels and alpha sample
        → surface composition / crop / opacity
        → host render / damage
        → presented output
```

The next adapter must populate the last four stages from `Pictures`, Floor
generation/part state and the host presentation ledger. A popup that accepts
hover and clicks but has no visible pixels should then identify the first
stage where facts stop matching, instead of requiring inference from a log
interleaving.

## Invariants

The debugger must preserve these properties as it grows:

1. Disabled mode has no per-frame pixel sampling and no unbounded allocation.
2. A snapshot is immutable after publication and is safe to freeze or export.
3. Debug UI cannot mutate client protocol state by selecting or inspecting it.
4. The debugger's own nodes are marked and excluded from scene accounting.
5. Cross-thread Floor state enters through typed messages or copied adapters;
   the UI never borrows compositor-thread or GPU state.
6. Full-frame pixel dumps are opt-in, bounded and sampled; normal operation
   retains only dimensions, alpha/content probes, generations and counters.
7. Every new field has a focused unit test for bounds, stale identity,
   missing data and teardown behavior.

## Next implementation slices

1. Add a shared `HostSnapshot` adapter from `Pictures` and the session host:
   frame pacing, damage, import/refusal counts, withheld reasons, resident
   texture bytes and presentation identity.
2. Add a selected-surface probe for source dimensions, alpha/content samples,
   crop/UV, effective opacity and output damage—the discriminator needed for
   A22.
3. Replace the textual UI tab with a structured `ui-core` inspection snapshot:
   element IDs, tree parentage, bounds, layer properties, semantics,
   hit-test path, focus and paint statistics.
4. Add exportable JSON/text snapshots and regression fixtures for the
   invisible Firefox popup, focus/resize flicker and fullscreen crop cases.

