<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# Subnets and Charms in Dream Mode (v0)

Status: **proposed**. Nothing here is built yet. Roadmap P2.

## 1. What it is for

A room like `examples/lit-room.room` is 24 nodes in one network. Dream Mode
should let a person put nodes together, go inside, and make the result a
Charm they can use again.

Done when the lamp of `lit-room.room` (its color, power, light and bulb)
can be grouped in the app, made a Charm, used twice with different colors,
then edited once so that both lamps change.

## 2. What exists

The kernel has all of this as data (kernel spec, section 3), and every edit
below is a command with an exact inverse unless noted:

- subnets, with an interface of one boundary node per port;
- promotion of an inner input to the subnet (`Promote`, `Unpromote`);
- moving a node between networks, rewiring links that would cross;
- Charm definitions in the room, instances with per-instance values on their
  interface inputs, `MakeDefinition`, `Instantiate`, `Detach`, `Attach`,
  `UpdateDefinition`.

Dream shows the root network only. A subnet or instance is one card.

Missing in the kernel:

1. **Grouping several nodes at once.** `MoveNodeRewired` moves one node;
   used one at a time it leaves ports that nothing needs.
2. **Ungrouping.**
3. **Saving an edited copy back to its definition.** A detached instance's
   nodes have ids derived from the instance, so capturing it again would
   match no node of the definition, and every instance would lose its own
   values.
4. **Positions in definitions.** Definitions carry none, so an arrangement
   inside a Charm is lost.

## 3. Moving through networks

- The network pane shows one network. Its header has the path
  (`room / lamp / rig`); each part is a button to go there.
- **Enter** a subnet or instance: double press its card, or Enter with it
  selected. **Up**: U, or the path.
- Each network keeps its own pan and zoom while the app runs. Entering for
  the first time frames it.
- Inside, nodes are added, deleted, linked, moved and edited as at the root.
  The interface's boundary nodes are cards like any other; the node list
  offers `subnet.input` and `output` of the common types there.
- An instance can be entered too, **read-only**: the path says which Charm
  and version it is, and values can be read but not changed.
- Parameters shows the selected node of the shown network. A selected subnet
  or instance shows its interface inputs, editable.
- The scene view and the playbar do not change with the shown network: the
  room is what the root outputs say.

## 4. Grouping

- **Group** (Ctrl+G): the selected nodes become a subnet in their place, and
  nothing computes differently. Each outside source that fed them becomes one
  interface input; each output read outside becomes one interface output.
  Ports are named after what they carry. `ch()` paths are rewritten.
- **Ungroup** (Ctrl+Shift+G): the subnet's nodes return to the network
  around it and the boundary nodes go; a value set on an interface input
  stays with the ports it fed.
- Both are one undo step. Both are new kernel commands, tested to preserve
  every cooked value.
- Any selection can be grouped, also one with a node left outside between
  two of its own: the data then goes out of the subnet and back in. (A
  subnet does not cook, so this is no cycle.)

## 5. A subnet's interface

- In Parameters, inside a subnet, each unlinked input has **Promote**: it
  becomes an input of the subnet, keeping its value. A promoted input has
  **Unpromote**.
- Renaming a boundary node renames the port. Deleting it removes the port.
- Ports are listed in the order of their creation. Reordering them waits.

## 6. Charms

- **Make Charm**: on a selected subnet, asks for a name. The subnet becomes
  an instance of a new definition, version 1.0.0, kept in the room.
- The node list offers the room's Charms as `charm.<name>`.
- **Edit Charm** on an instance: it is detached into an editable subnet,
  marked in the path as being edited.
  - **Save Charm** writes it back as the next minor version; every instance
    follows, each keeping its own values, and the edited one is an instance
    again.
  - **Discard** brings the instance back as it was.
  - One Charm is edited at a time. Saving the room mid-edit saves an
    ordinary subnet, and the app says so first.
- **Detach** stays available on its own: an ordinary subnet, no link back.
- Links that a new version can no longer hold are dropped, and the app lists
  them.

Rejected for now: editing a definition in place, with every instance
changing as you type. It needs the kernel to edit definitions node by node,
which is a design of its own; detach and save back reuses what exists and is
easy to cancel.

## 7. Kernel changes

| Change | Why |
|---|---|
| `Group { nodes, id, name, seed }` | section 4 |
| `Ungroup { subnet }` | section 4 |
| capture an edited subnet **for** a definition, mapping ids back | section 6, instances keep their values |
| definitions keep node positions, and documents write them | so a Charm opens as it was arranged |

The last one changes the room format: definition nodes may carry positions
in `meta`. Rooms without them read as before. Older builds would refuse a
room that has them.

## 8. Not in this

Charms shared between rooms (files, a library, the store); Charm icons,
capabilities and tier editing; Charms inside Charms (the kernel does not
allow it yet); reordering ports; per-network scene views.

## 9. Slices

One piece of work each, on `main` when its checks pass.

- **S1: moving through networks** (section 3).
- **S2: grouping** (section 4), kernel and app.
- **S3: interface** (section 5).
- **S4: Charms** (section 6), with the two kernel changes it needs.

## 10. Testing

- Group and ungroup: random graphs; every cooked value before equals the one
  after; undo restores the exact graph.
- Save Charm: two instances with different values keep them; a failed save
  changes nothing.
- App: the whole of section 1 driven through the window, headless.

## 11. To decide

1. Charms are edited by detaching and saving back (section 6), not in place.
2. Keys: double press or Enter to enter, U to go up, Ctrl+G to group,
   Ctrl+Shift+G to ungroup.
3. Definitions keep node positions, with the format change of section 7.
4. A saved Charm takes the next minor version by itself.
