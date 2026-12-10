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
- JSON and line-oriented text clipboard exports from the debugger header,
  both using the versioned `livspeil.debug.v1` schema and the same frozen
  system/UI snapshot;
- a read-only UI tab backed by the bounded `ui-core::App::ui_inspection`
  contract: retained element IDs and parentage, layout/visual bounds,
  transforms, opacity, compositor layers, handler presence, semantics,
  focus/hover/press state, hit-test path and frame paint counters;
- a value-only `Floor/Pictures` host adapter with bounded window evidence:
  source kind, generation, pending/showing state, logical and rendered sizes,
  crop, normalized source UV, opacity, per-part alpha/content samples,
  composition path,
  import/refusal state, withheld reasons, resident texture storage and scanout
  holds;
- session output evidence for submitted, shown, pending and discarded frames,
  direct scanout count, missed vblank observations and the last physical
  damage set (bounded to 64 rectangles), plus each external picture's
  effective scene transform, opacity, clip, bounds, logical and physical
  damage attribution (including submitted physical-rectangle indices), and
  conservative stacked-layer coverage state, including an explicit
  `unknown` result when overlapping content cannot be proven opaque.

The system trace reports missing host data as `waiting` rather than inventing
healthy values. Floor source/UV, bounded pixel-alpha samples, composition,
final scene state and session damage evidence are now connected through the
adapter. Scene tracing and pixel probes are enabled only while the forensic
trace is open; the normal render path retains source metadata without scene
analysis or pixel sampling. DMA-BUF alpha is reported from its protocol
opacity metadata; the debugger never performs unsafe readback of foreign GPU
memory.

### Current validation boundary

On 2026-12-11 the bounded native Firefox probe completed in the current outer
Wayland session with no protocol errors, using the SHM path. The default
process namespace exposed only llvmpipe, so the DMA-BUF probe correctly
skipped; with host access, `floor-tty --list` read the NVIDIA DRM connector,
mode and planes but reported no matching Vulkan DMA-BUF importer for that
current environment. This validates the capability gate and fallback
diagnostics, not physical-seat acceptance. NVIDIA DMA-BUF presentation,
cursor/VT handoff, popup interaction and the final physical output correlation
still require a run from a real text console with the session owning the seat.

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
- `crates/livspeil-ui-core/src/app.rs`: the bounded, value-only retained-tree
  inspection contract consumed by the UI panel;
- `crates/livspeil-live/src/view.rs`: stable mounting and topmost ordering;
- `crates/livspeil-live/src/keys.rs`: mode-aware actions and bindings.

The event log is deliberately bounded and sampled at the producer boundary.
Messages contain categories, severity, target identity and short diagnostic
text; they do not contain client pixels or unbounded protocol payloads.
Exports apply a second item/text cap and encode non-finite floating-point
values as `null`, so issue attachments remain valid and bounded even when a
producer reports malformed geometry.

## Firefox invisible-popup investigation

The forensic view is designed around the observed failure:

```text
popup lifecycle / input region
        → Live scene placement
        → ui-core tree bounds / semantics / hit path
        → source pixels, alpha sample and normalized UV
        → surface composition / crop
        → final scene transform / clip / opacity / coverage
        → host render / logical + physical damage
        → presented output
```

The connected adapter now populates source selection, generation, crop and
normalized UV, logical/rendered geometry, per-part opacity/alpha evidence,
composition counters, final scene transform/clip/opacity, logical damage
attribution, conservative coverage/occlusion attribution (including unknown
shape/source uncertainty), physical damage and session output identity. A
popup that accepts hover and clicks but has no visible pixels can therefore
distinguish a pending frame, stale geometry, transparent source, wrong UV,
refused import, composition failure, withheld source, absent damage, later
opaque coverage, uncertain overlap or missing physical presentation.

## Invariants

The debugger must preserve these properties as it grows:

1. Disabled mode has no per-frame scene tracing or pixel sampling and no
   unbounded allocation.
2. A snapshot is immutable after publication and is safe to freeze or export.
3. Debug UI cannot mutate client protocol state by selecting or inspecting it.
4. The debugger's own nodes are marked and excluded from scene accounting.
5. Cross-thread Floor state enters through typed messages or copied adapters;
   the UI never borrows compositor-thread or GPU state.
6. UI inspection is value-only and bounded by node, child and string limits;
   it never exposes handlers, models, views or renderer resources.
7. Full-frame pixel dumps are opt-in, bounded and sampled; normal operation
   retains only dimensions, alpha/content probes, generations and counters.
8. Every new field has a focused unit test for bounds, stale identity,
   missing data and teardown behavior.

## Next implementation slices

1. Correlate `unknown` occlusion commands with physical-seat captures and add
   shape-aware coverage where a renderer-proven contract exists. The current
   slice reports opaque coverage/covered-by command, explicit uncertainty for
   rounded/transformed/translucent/text/icon/wire/unknown overlaps, preserves
   both logical and physical damage spaces, and maps each traced layer to the
   submitted physical-damage rectangle indices.
2. Extend the checked-in fixtures with physical-seat correlation and
   non-rectangular/per-rectangle attribution once those producer facts exist.

