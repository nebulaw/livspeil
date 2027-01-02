<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# Design rules

The owner's taste, as rules with their reasons. Read this before building or
changing UI. Numbered decisions (D...) are in
`docs/decisions/README.md`; this file holds what applies across
components.

## Color

- **Neutral UI has chroma 0: surfaces, windows, frames, the desktop, the
  accent, the focus ring, edges and highlighted rows. Never lighten the dark
  ramp toward grey, never give neutral UI a hue.** Colour is only for danger,
  warning and success, port types in the node canvas, and what authors
  choose (D84). Marks drawn on the accent use `on_color`, never a fixed
  white.
  Why: defaults are black or near black, not tinted.
  <!-- 2026-12-03: "colors by default should be black or near black colors, not tinted colors at all"; "accent color should move to that neutral colors" -->
  <!-- 2026-12-24, on whether the owner's own purple accent becomes the default: "lets keep my accent my one, default one for them is okay" -->

- **A highlighted row in a menu, select, picker or list uses the
  `row_highlight` colour role (`highlight.row` in `theme.toml`), never the
  accent. The row's text keeps its colour.**
  Why: the accent is near white in dark mode, so an accent row reads as a
  white bar that does not sit in the scheme.
  The launcher is the exception: its selected row is filled with the accent
  and its text uses `on_color`. Its rows do not react to the pointer passing
  over them.
  <!-- 2026-12-03: "that context menu has also whitish highlighting on hovering item that does not really sits in this dark mode" -->
  <!-- 2026-12-24: "accent color on the selected item in the launcher / no hover bg change or other events / double click opens, a single click selects" -->
  <!-- 2026-12-28: the owner took back the double click; an app opens with one click wherever it is shown -->

- **A sidebar's rows do not react to the pointer passing over it: no hover
  background. The selected row is lit with `row_highlight`.**
  Why: a sidebar is always there, beside the work; lighting rows as the
  pointer crosses it on its way to the content is noise (owner,
  2027-01-01).
  <!-- 2027-01-01: the owner wants no hover background on the Settings sidebar rows -->

- **A menubar behaves as the Mac's. Its titles do not react to the pointer
  passing over them; one is lit while its menu is open. The menu is there with
  the press, not faded in; moving to another title changes it; an item can be
  chosen by a click or by dragging to it and letting go; and it blinks once.
  A title takes a press up to the edge of the screen.**
  What the item does is done at once: the blink holds nothing up, and there is
  none under Reduce Motion.
  Why: the bar is always there, and passing over it on the way to a window
  should not make it flicker.
  <!-- 2026-12-26: "I would remove hover effects on the menubar items, so explore how macos menubar behaves and have actions on it" -->

- **The desktop's keys work wherever the keyboard is.** In a menu, the
  launcher or a toast they do what they do in a window: what
  is open closes, and the key acts. The key that closes a window closes only
  the launcher while that is open.
  A game lets go of the mouse while the launcher is open.
  And the keyboard is always somewhere: what closes gives it back, and what
  comes up by itself (a toast, the menu under a resting pointer) does not
  take it from the app being typed in.
  Why: a shortcut that works only sometimes cannot be relied on.
  The one exception is a field that records a shortcut (the key recorder):
  while it records, it claims every key (`Element::claims_keys`) and the
  desktop lets them through, so the keys that open the launcher or show a
  workspace are what it records.
  Why: a shortcut field must be able to take any shortcut, the desktop's
  own too; it lets go with the next key, or Escape.
  <!-- 2026-12-26: "when I focused on the context menu of the menubar, I could not use keybindings as it made its own focus" -->

## Icons

- **No dot stands for a status or a kind of notification, and no other
  minimal shape made up to look like an icon. First ask whether the place
  needs an icon at all: when the words already say it, there is none. When
  it does, take one from the Boxicons set that says what it is about.**
  Colour alone never carries the meaning. Controls whose shape is a dot (a
  radio button, a port of the node canvas) are not status and stay.
  Livspeil's own marks, the manta and the dock's clover and Pad, are its
  and in no set (owner, 2026-12-28).
  The workspace dots of the menubar say where you are, not a status, and
  stay too (owner, 2026-12-24).
  Why: a dot says that there is something and not what; the owner wants
  real icons or none.
  <!-- 2026-12-24: "drop the rule of having a single dot like thing for notifications or indicating status ... instead of creating that kind of minimal 'pseudo' icons, assess if we really need an icon there and then select from the boxicon set" -->
- **An app is a raised tile with its picture on it. The shell draws the tile,
  in code, under every app icon; the picture is only the object.** The tile is
  the owner's raised tile (D124: its colours, superellipse corners, top
  highlight, edge and shadow are the theme's `[components.tile]` and `tile.*`
  colours; the kit's `app_tile` draws it). Livspeil's
  styles are drawn for it, on the icon's whole canvas, with their own shadows;
  an app's own logo is laid on it at 60 % of the icon's side, two thirds of
  the tile, so the tile shows around it, with a small drop shadow (owner,
  December 29: at the review's 80 %, logos that fill their own canvas
  covered the tile). No picture carries a tile of its own, so
  none is drawn twice. Each size is drawn for its size, never shrunk.
  Why: every app looks sharp and of a piece, whoever drew its picture.
  <!-- 2026-12-28: "that is the style exactly what I want for icons, so they look sharp and the application icons will be placed on those tiles"; "those tiles will be our code right and those tiles won't be just a image part right? ... applications are those tiles basically and their icon images put on that tile" -->

## Sizes

- **A widget's own look values are settings, not private constants: shared
  scales (spacing, radii, colours) are theme tokens, and what belongs to one
  widget is a component style (`livspeil_ui_theme::components`,
  `[components.<widget>]` in `theme.toml`) with a default, a range and a
  description.** The widget reads them at every render and keeps no copy.
  Expose only what someone would tune; facts of the drawing (a hairline is
  1 px) stay in the code. Older widgets move over when they are next changed.
  Why: the system is configurable by default, and the owner tunes a look
  without a rebuild.
  <!-- 2026-12-24: "organize them in a clean, configurable, scalable way so the system that we are creating are by default configurable" -->

## Type

- **Inter is Livspeil's sans, for interface and body text and for headings
  and display (D131, in place of IBM Plex Sans, D127). Geist Mono is the
  mono by default (SUSE Mono, Space Mono and PT Mono are the other choices),
  Fraunces the serif, Caveat the informal handwriting face.**
  Why: the owner's choice; Inter is the face of the whole system.
  <!-- 2027-01-02: the owner chose Inter in place of IBM Plex Sans -->
- **Inter's optical size follows the text size, and no tracking is added
  at any size.** Inter draws its Text cut at 14 px and below and its
  Display cut, tighter and finer, at 32 px and above. Why: that is how
  Inter 4 is meant to be set; the Display cut's spacing is what Inter 3's
  dynamic metrics added by hand, and adding both would tighten headings
  twice (D131).
- **The type is the person's: Livspeil's families are the default, and
  each role (interface, headings, mono) can be set to any installed family
  in Appearance or `theme.toml` (D128).** A family is set by its profile,
  data and not code; a family Livspeil does not know is set at its own
  spacing and weights, and one that is missing falls back to Livspeil's
  with a notice. Why: the desktop is the person's, as its colours are, and
  the default stays compiled in so it is always there.
  <!-- 2027-01-02: the owner asked that the desktop's type be the person's, with Livspeil's as the default -->

## Motion

- **A new input never waits for a running animation. It takes over at once
  and nothing is queued behind an animation in progress.** How it takes over
  is a property of each kind of motion, `interrupt` (D106): `continue`
  starts from what is seen, at its speed; `finish` lands the running motion
  at once and starts the new one from there. Motion continues by default;
  switching workspaces finishes. A finger or pointer grabbing something in
  motion always continues from what is seen.
  Status (2026-12-26): Live's windows and workspaces follow it, on the scene
  (board A58).
  Why: fast input is a power-user tool; animations must adapt to the keys,
  not hold them up.
  <!-- 2026-12-03: "the animations should jump back or adapt based on the key inputs, so they won't wait for the ongoing animation that is the power user tool for me" -->
  <!-- 2026-12-14: "by default ... interruptable and workspace switching is one of those kind of animation that could have motion jump ... by default workspace switching motion could jump" -->

- **Livspeil's own motion does not use springs. Springs stay available as a
  style people can choose. Interrupted motion still continues from its
  current position and speed.**
  Status (2026-12-26): true of the theme, the core and Live (A58).
  Why: the owner dislikes spring motion in the desktop's own UI (D103).
  Built-in profiles resolve to bounded timed curves; an explicit spring in
  `motion.toml` remains available for release-style motion.
  <!-- 2026-12-14: "spring are not banned at all, they will be available like any other animation styles ... we won't use them but they could be there" -->

- **Nothing started by a key, a button or a menu overshoots, for a single
  press or a held repeat: use the settled motion policy at the theme/core
  boundary. Only an element released after a pointer drag may keep the
  profile's damping, carried by the release velocity.**
  Why: nothing was thrown, so a bounce has no cause.
  <!-- 2026-12-03: "Keyboard moves or workspace slide should not overshoot ... not keybinding should work like that" -->

- **An element that moves somewhere else (another workspace, another
  container) leaves toward where it goes and fades. It never uses the exit
  of an element that is closed or deleted.**
  Why (inferred): the motion tells the person the thing still exists and
  where it went.
  <!-- 2026-12-03: "Yup sideways slide is the right" -->

- **Under Reduce Motion, movement stops and fades stay: elements appear and
  leave with an opacity fade, and a view swap crossfades. Resolve
  `PropertyKind::Appearance` separately from `PropertyKind::Movement`.**
  Why (inferred): Reduce Motion softens feedback, it does not remove it.
  <!-- 2026-12-03: "B6. Yup fix that" -->

- **Every button gets a little smaller while it is pressed, by the same
  amount (95%), so a press feels like touching something. All of the button
  shrinks, unless the theme says only its icon and words do. Only buttons:
  a check box, a radio button and a select do not.**
  It is one look, `press_look`, with its settings in `[components.button]`;
  a button drawn by hand uses it too, and no widget has an amount of its own.
  Under Reduce Motion the change is at once, not animated.
  <!-- 2026-12-24: "in the future we need to have the click scale down on the buttons by default as of our design system" -->
  <!-- 2026-12-24: "normalize those scaling down i'd start from 95% ... either we scale down the whole button or we scale down only the inside content ... these only applies on buttons, no checkbox, radio or select ... the default behavior is the button scaling down" -->

## Copy

- **Every keyboard shortcut shown to the person uses the platform's labels:
  `shortcut_for_as` or `format_keystroke_as` with `app.key_labels()`
  (symbols ⌃⌥⇧⌘ on macOS, words elsewhere). Never print fixed words such as
  "Ctrl+Alt" on every platform.**
  Why: the labels must match the system the person is on.
  <!-- 2026-12-03: "the keys printed in this context menu are not adjusted to the operating system - on macos it still shows the windows buttons ctrl + alt" -->
