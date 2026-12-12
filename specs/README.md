# Specs

Design specs for Livspeil:

- [`livspeil-kernel-spec-v0.md`](livspeil-kernel-spec-v0.md) (Phase 0 kernel; this repo implements it)
- [`livspeil-ui-spec-v0.md`](livspeil-ui-spec-v0.md) (Livspeil UI toolkit and design system, Phase 1; formerly Livkit)
- [`livspeil-ui-frame-pipeline.md`](livspeil-ui-frame-pipeline.md) (retained frame pipeline, D65)
- [`livspeil-dream-spec-v0.md`](livspeil-dream-spec-v0.md) (Dream Mode app, first slice)
- [`livspeil-viewport-spec-v0.md`](livspeil-viewport-spec-v0.md) (3D viewport in Dream Mode; set aside by D78)
- [`livspeil-subnets-spec-v0.md`](livspeil-subnets-spec-v0.md) (subnets and Charms in Dream Mode; proposed)
- [`livspeil-desk-spec-v0.md`](livspeil-desk-spec-v0.md) (the desktop: Live Mode's model, layers, layouts, rules, window frame; accepted)
- [`livspeil-desktop-layers-spec-v0.md`](livspeil-desktop-layers-spec-v0.md) (the desktop's structure: Shell, slots, the Stage's layers, modes, scale or resize; accepted, D95)
- [`livspeil-floor-spec-v0.md`](livspeil-floor-spec-v0.md) (the Floor: protocols and modes, surface trees, app pictures, the session screen, the owner's hardware checklist)

Where everything else lives (one home per kind) is listed in the hub, [`livspeil-vision-and-decisions.md`](../docs/livspeil-vision-and-decisions.md) ("Where things are"); open work is on the [board](../docs/board.md).

Each spec is the source of truth for how its component is built; update it in the same commit as the code that changes the design.
