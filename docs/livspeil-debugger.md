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
- a value-only `Floor/Pictures` host adapter with bounded window evidence:
  source kind, generation, pending/showing state, logical and rendered sizes,
  crop, opacity, per-part alpha/content samples, composition path,
  import/refusal state, withheld reasons, resident texture storage and scanout
  holds;
- session output evidence for submitted, shown, pending and discarded frames,
  direct scanout count, missed vblank observations and the last physical
  damage set (bounded to 64 rectangles).

The system trace reports missing host data as `waiting` rather than inventing
healthy values. Floor source, bounded pixel-alpha samples, composition and
session damage evidence are now connected through the adapter. Pixel probes
are enabled only while the forensic trace is open; the normal render path
retains source metadata without sampling pixels. DMA-BUF alpha is reported
from its protocol opacity metadata; the debugger never performs unsafe
readback of foreign GPU memory.

## Architecture

```text
Floor / Live / Pictures / session host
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

The connected adapter now populates source selection, generation, crop,
logical/rendered geometry, per-part opacity/alpha evidence, composition
counters, physical damage and session output identity. A popup that accepts
hover and clicks but has no visible pixels can therefore distinguish a pending
frame, stale geometry, transparent source, refused import, composition
failure, withheld source, absent damage or missing physical presentation.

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

1. Add effective scene opacity/UV and per-layer damage attribution to the
   selected-surface evidence; source alpha and physical damage are now present,
   but their exact merge into a final layer still needs explicit attribution.
2. Replace the textual UI tab with a structured `ui-core` inspection snapshot:
   element IDs, tree parentage, bounds, layer properties, semantics,
   hit-test path, focus and paint statistics.
3. Add exportable JSON/text snapshots and regression fixtures for the
   invisible Firefox popup, focus/resize flicker and fullscreen crop cases.

