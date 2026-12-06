<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# Wayland surface trees

Implementation status (December 6): this is a design contract, not an
acceptance report. The [stabilization board](stabilization-board.md) records
where the implementation diverges, particularly retained DMA-BUF lifetime,
unconsumed snapshot replacement, GPU-root trees and scanout eligibility.
Stacking order for subsurfaces placed below their parent is now preserved
through the ordered Smithay traversal (R08), and protocol tests cover both
sibling placement directions; focused visual acceptance still remains. A
state-only geometry, viewport or buffer-scale commit now refreshes normalized
part origins and explicit source/destination layout metadata without changing
content ownership (R12). Retained DMA-BUF snapshots keep the full imported
source so a later crop-only `Keep` frame does not re-import or release the
client buffer. Popup support has since been partially implemented and shares
this composition path; its remaining gaps are S05.

This is the design for rendering a mapped Wayland toplevel and its
`wl_subsurface` tree in Live. It covers the boundary between the Floor's
protocol thread and Live's UI thread. Popups are a separate problem: they
have their own placement, grab and dismissal rules and are not part of this
tree.

## The invariant

The Floor owns Wayland objects, commit ordering, client buffers and release
notifications. Live owns only immutable frame snapshots and the textures or
DMA-BUF imports made from them. No `WlSurface`, `WlBuffer` or Smithay state
crosses the message boundary.

One `WindowId` identifies the xdg toplevel. A frame for that window contains
an ordered list of surface parts:

```text
WindowFrame {
    window,
    generation,
    parts: [
        SurfacePart { surface, offset, layout, content, lifetime },
        ...
    ]
}
```

The list is in painter order required by the Wayland surface tree; the root
may appear between subsurfaces when a child is placed below it. `offset` is the part's
top-left relative to the visible root geometry, in logical pixels. The root
part has offset `(0, 0)`; Floor folds each part's own geometry origin into
this normalized coordinate. A part may contain either a shared-memory picture or a DMA-BUF
commit; the frame must not assume that all parts use the same buffer path.
`layout` is the current source crop, logical destination size and opacity. It
is present even for `Keep`: Wayland allows viewport and scale state to change
without attaching a new buffer, and Live must update retained composition
metadata without taking a second ownership lease.

The existing single-picture message is the compatibility form of a frame
with one root part. It remains valid for clients that do not use
subsurfaces.

## Commit and synchronization rules

- A synchronized subsurface commit is cached by Smithay and becomes visible
  only when the relevant ancestor commits.
- A desynchronized subsurface can publish its own new content immediately,
  but the Floor still emits a complete immutable frame snapshot to Live.
- A null buffer unmaps that part. Its children remain in the tree and are
  still considered when the next snapshot is built, subject to their own
  mapping state.
- `set_position`, sibling reordering and mapping changes belong to the
  snapshot generation that makes them visible. Live never reconstructs tree
  state from a stream of partial mutations.
- A child commit must not cause an unrelated root commit to be sent twice.
  The Floor coalesces dirty parts until it can produce the next frame.
- A mapped root may commit only a `wl_surface.frame` request and no buffer.
  The Floor emits a root-only `Keep` control frame for that callback rather
  than relending unchanged pixels. Live returns the control frame through the
  same generation ledger, so callback completion remains tied to a render
  turn without changing content ownership.

The Floor uses Smithay's current surface-tree state only after Smithay has
applied the commit. It reads each part's current buffer assignment,
viewport, scale, geometry and `SubsurfaceCachedState::location` into the
snapshot. Pending state and protocol objects never leave the Floor.
For a state-only commit, Floor recomputes the view from the last attached
buffer dimensions and emits a complete snapshot whose parts remain `Keep`.

## Buffer lifetime

Every content item in a frame carries the commit identity needed to release
it. Live returns the complete frame snapshot after the frame that consumed
it has been submitted to the GPU. The Floor may then:

1. release the shared-memory lending and answer frame callbacks;
2. signal a DMA-BUF release point and release the client buffer when no
   earlier commit still holds it; or
3. keep a newer commit pending if the client committed while Live held the
   previous snapshot.

Live may replace an unrendered snapshot with a newer one, but it must return
every content item belonging only to the discarded snapshot. A buffer is
never released merely because its surface disappeared from a later snapshot:
the old snapshot may still be in a submitted GPU frame.

The Floor treats the returned part ids and frame shape as untrusted. It
validates them for diagnostics, but reclaims SHM ownership by the server-issued
picture lending number and DMA-BUF ownership by the window-scoped commit
number. A malformed return therefore cannot strand a buffer or release a
different window's buffer.

For direct scanout, a window is eligible only when its complete visible
surface tree is exactly one opaque root part covering the output. Any child,
alpha, transform, crop or rounded clip forces normal composition.

The Floor currently accepts only the normal `wl_surface` buffer transform.
Clients that commit a rotated or flipped buffer receive the standard
`wl_surface.invalid_transform` protocol error; the buffer is never published
to Live. This fail-closed boundary remains until transform-aware crop,
geometry, input and GPU composition support is implemented together.

## Rendering contract

Live creates one texture/import per active surface part, keyed by the stable
server-assigned surface identity and buffer identity. It composes parts in
the order supplied by the Floor, applying each normalized logical offset before the
window's existing frame transform. Damage is the union of changed content
and the old and new bounds of parts whose offset, size, opacity or mapping
changed.
For a retained part, `layout` updates the cached logical size and crop. A
DMA-BUF that has already crossed the boundary is represented by compositor-owned
full-source snapshot storage before the client's release is acknowledged, so
crop changes remain safe after the client reuses its buffer.

The renderer remains unaware of Wayland synchronization. It receives normal
surface records and a frame lifetime token; the `Pictures` source owns the
token and sends the acknowledgement only from the existing GPU-completion
path.

## Adversarial cases required before enabling the feature

- parent and child commit in either order;
- several synchronized children followed by one parent commit;
- a desynchronized child committing repeatedly while the parent is idle;
- child movement and sibling reordering without a new buffer;
- null-buffer unmapping and remapping;
- a child destroyed while its previous buffer is still shown;
- a client disconnect with held SHM and DMA-BUF parts;
- mixed SHM and DMA-BUF parts in one tree;
- a buffer committed again before the previous frame is returned;
- a child larger than the root, negative positions and deeply nested trees;
- direct-scanout refusal whenever the tree is not exactly one opaque root;
- GPU device recreation while a multi-part frame is in flight.

Firefox and a GTK application are acceptance clients, but the pure state
tests must establish the lifetime and ordering rules before real-client tests
are used as evidence.

