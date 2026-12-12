<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# Decision: Floor protocol extensions

Status: **implementation boundary; layer-shell, opt-in IME bridge, and DnD
icon bridge in progress**.

This decision describes how Livspeil should add layer-shell, text-input/IME,
and drag-icon support without weakening the existing Floor/Live ownership
model. The layer-shell path is now implemented behind
`ServerOptions::layer_shell`; exclusive top/overlay focus, typed on-demand
focus, layer-parented XDG popups, and the protocol pause/resume boundary are
covered by the Floor fixture, while physical-session and toolkit acceptance
remain open. Text-input/IME now has an opt-in Smithay state-machine and
detached-popup bridge, but remains disabled by default until protocol and
real-IME acceptance. DnD icons now have a detached Floor/Live bridge with
real protocol lifecycle fixtures; toolkit and physical acceptance remain open.
The current advertised-global matrix remains the source of truth in
[`specs/livspeil-floor-spec-v0.md` (part 1)](../../specs/livspeil-floor-spec-v0.md).

## Invariants

Floor remains the sole owner of Wayland protocol objects, role assignment,
serial validation, buffer leases, and client disconnect cleanup. Live owns
placement policy, focus policy, and rendering policy, but receives only
detached values. A protocol extension must therefore satisfy all of these
rules:

1. No `WlSurface`, Smithay shell object, client id, or callback crosses the
   Floor/Live thread boundary.
2. Every emitted surface is represented by a stable server identity and a
   complete `SurfaceFrame`; retained content uses the same generation and
   release ledger as an XDG surface.
3. Geometry is explicit about its coordinate space. Protocol-local surface
   coordinates are converted to output logical coordinates in Floor, while
   Live never infers a destination rectangle from a buffer's pixel size.
4. A surface class has an explicit stacking and input policy. It is not
   represented as a framed desktop window merely because that is the current
   adapter's convenient type.
5. A global is advertised only when its complete request, focus, teardown,
   rendering, and adversarial-test path is present. Partial advertisement is
   worse than a documented absence because clients will select the path and
   fail later during normal use.

## Surface classes

The next protocol slice should introduce a role-neutral internal surface
record, backed by the existing `SurfaceFrame` builder and lease ledger:

| Class | Placement owner | Input | Stacking |
| --- | --- | --- | --- |
| XDG toplevel | Live desktop | keyboard/pointer by focus policy | framed window layer |
| XDG popup | Floor positioner + Live output origin | active popup grab | above its parent |
| Layer surface | Live output policy | only when keyboard-interactive | background, bottom, top, or overlay |
| IME popup | Floor caret geometry + focused client | input-method grab only | above the focused client |
| DnD icon | pointer position + committed `wl_surface.offset` | never a target | above all client surfaces |
| X11 override-redirect | XWayland geometry | pointer, never keyboard | client overlay layer |

The record should carry `SurfaceClass`, client identity, output identity,
logical origin, input eligibility, and the stable surface-part root. Content
and frame generation stay in the existing per-window ownership structures;
the class must not create a second buffer or release protocol.

## Layer-shell

Use Smithay's `WlrLayerShellState` and `WlrLayerShellHandler` for protocol
validation, then adapt the resulting surface into the role-neutral record.
Livspeil now has a basic layer bridge: Floor owns the protocol object and
shared content ledger, sends detached placement through `FromFloor::Layer`,
and Live renders it through an ordered overlay layer. Layer-parented XDG
popups use the same bounded popup manager, geometry, frame generation, and
ownership ledger as ordinary desktop menus. The capability remains opt-in
because physical-session and toolkit acceptance are not yet complete.
Layer arrangement is an output transaction, not a side effect of a client
commit:

- recompute background/bottom/top/overlay order whenever a layer maps,
  unmaps, changes anchors/margins/exclusive zone, or the output changes;
- calculate the usable work area from exclusive zones before asking Live to
  place XDG windows;
- send configure sizes from the committed output transaction and accept a
  layer only after the client acknowledges and commits it;
- keep layer popups in the same bounded popup-tree traversal and frame
  generation as their parent layer;
- reject malformed output references, impossible anchors, non-finite
  geometry, and over-budget surface trees without entering the rendering
  ledger.

The session host sends `ToFloor::Pause` before a VT handoff and
`ToFloor::Resume` after activation. Pause withdraws effective keyboard focus,
pointer focus, constraints, and popup grabs without disconnecting clients.
Content keeps coming: `Pictures` holds the latest frame of each window, as
when the host is busy, so every part a later frame keeps is one Live holds,
and clients get no frame callbacks until the host draws again. Resume draws
what waited. (Until December 10 a pause returned waiting leases at once and
resume asked for content again; a GPU part first shown during the pause was
then never resent, and its window stayed blank until the client redrew it.)
Physical VT handoff and real-toolkit acceptance remain separate gates.

Floor keeps the effective keyboard target separate from Live's desired desktop
focus: mapped exclusive top/overlay layers preempt it, an on-demand layer may
be selected through `ToFloor::KeyboardFocus`, and unmapping restores the saved
desktop target. Live should receive a detached layer descriptor and frame updates. It should
not expose layer surfaces as `livspeil_desk::Surface`: layer surfaces do not
participate in tiling, titlebars, fullscreen policy, or ordinary client
limits. Their exclusive zone is the only input to the desktop work-area
transaction.

## Text input and IME

Advertise `zwp_text_input_v3` and `zwp_input_method_v2` as one capability
pair. Smithay's `TextInputHandle` and `InputMethodHandle` are the protocol
state machine; Floor supplies the focus and popup geometry callbacks.

- Keyboard focus changes perform exactly one text-input leave/enter boundary
  for the focused client's instances.
- `commit_string`, preedit, and delete-surrounding-text are delivered by the
  input-method protocol to the focused text-input client. They must not be
  synthesized as ordinary key events or routed through Live's shortcut
  handling.
- Content type, surrounding text, cursor rectangle, and change cause are
  bounded at the protocol boundary and never written to logs. Diagnostics may
  identify the client and state transition, never text payloads.
- Input-method popup surfaces use the same detached frame path as XDG popups,
  with the focused surface's logical origin plus the committed caret
  rectangle as their parent geometry. They are dismissed on focus loss,
  disable, client disconnect, and VT pause.
- A pause/resume transition clears active text-input and IME state before
  synthesizing keyboard releases, so a resumed client cannot receive a
  preedit or commit for a stale surface.

Default hosts do not advertise the text-input global until the input-method
popup and pause boundaries are covered by protocol tests. An explicitly
opted-in fixture may exercise the bridge before that gate closes. Plain
key-to-text translation in Live remains a fallback for clients that do not
use an IME; it is not a substitute for this protocol.

The current implementation satisfies the ownership boundary behind
`ServerOptions::text_input`: Smithay owns the paired protocol state and
focus/serial transitions, Floor converts the focused surface and caret
rectangle into checked output coordinates, and Live receives a detached
`FromFloor::InputMethodPopup` surface rendered in a dedicated topmost layer.
The capability remains disabled in nested and session hosts until the
negative teardown/pause tests and a real GTK/Qt/Firefox IME fixture are
complete.

## Drag-and-drop icons

Smithay's data-device state continues to own DnD negotiation and transfer.
The core Wayland `start_drag` request has no explicit hotspot argument: the
icon's initial top-left is at the pointer, and later `wl_surface.offset`
commits provide the icon's displacement. The Floor handler retains the icon
surface, the committed offset, and the originating client for the duration of
the grab:

- icon content is emitted as a normal detached surface frame, charged to the
  originating client and released through the normal generation boundary;
- its output origin is `pointer + committed offset`, with checked logical
  arithmetic and the current output scale;
- the icon is a non-focusable topmost surface and never participates in hit
  testing or DnD target selection;
- drop, cancel, source destruction, icon destruction, disconnect, and pause
  all converge on one idempotent teardown path;
- MIME types and payloads are never logged; only bounded lifecycle metadata
  may be sampled.

This uses a distinct Floor `DndIcon` shell and Live `DragIcon` layer, not the
current X11 override-redirect `Overlay` path. The latter is owned by XWayland
geometry, so reusing it would make pointer and release ownership ambiguous.
The N86–N88 protocol fixtures cover pointer-plus-offset placement, drop,
source destruction, and pause teardown. Real toolkit and physical-seat
acceptance remain open.

## Acceptance gates

Each class lands independently behind its global and has negative coverage
before real-toolkit runs:

1. global/version and role admission, including duplicate-role and foreign
   output rejection;
2. configure/ack/commit mapping and unmapping;
3. state-only geometry, scale, viewport, and output-resize changes;
4. painter order, clipping, input coordinates, and focus/grab transitions;
5. retained SHM and DMA-BUF ownership, stale-generation returns, disconnect,
   pause/resume, and bounded resource exhaustion;
6. GTK/Qt/browser or IME/DnD fixture acceptance with structured diagnostics;
7. physical `--session` acceptance only after nested acceptance is clean.

The implementation order was layer-shell surface classification and output
work-area tests, then IME focus/popup state, then DnD icons. All three reuse
the existing surface-frame and generation-ledger machinery instead of adding
parallel rendering or release paths.

