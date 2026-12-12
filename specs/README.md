# Specs

Design specs for Livspeil:

- [`kernel.md`](kernel.md) (Phase 0 kernel; this repo implements it)
- [`ui.md`](ui.md) (Livspeil UI toolkit and design system, Phase 1; formerly Livkit)
- [`ui-frame-pipeline.md`](ui-frame-pipeline.md) (retained frame pipeline, D65)
- [`dream.md`](dream.md) (Dream Mode app, first slice)
- [`viewport.md`](viewport.md) (3D viewport in Dream Mode; set aside by D78)
- [`subnets.md`](subnets.md) (subnets and Charms in Dream Mode; proposed)
- [`desk.md`](desk.md) (the desktop: Live Mode's model, layers, layouts, rules, window frame; accepted)
- [`desktop-layers.md`](desktop-layers.md) (the desktop's structure: Shell, slots, the Stage's layers, modes, scale or resize; accepted, D95)
- [`floor.md`](floor.md) (the Floor: protocols and modes, surface trees, app pictures, the session screen, the owner's hardware checklist)

Where everything else lives (one home per kind) is listed in the hub, [`plan.md`](../docs/plan.md) ("Where things are"); open work is on the [board](../docs/board.md).

Each spec is the source of truth for how its component is built; update it in the same commit as the code that changes the design.
