<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# Livspeil UI widgets

`crates/livspeil-ui-widgets` (MPL-2.0) is the widget set of
Livspeil UI (UI spec §9). Every widget is headless and tested with the core's
`TestHost`: behavior tests, scene snapshots (text dumps of paint commands) in
`tests/golden/`, and a property test for text editing.

## Common behavior

- **Density.** Sizes follow the theme density: Simple uses 32 px rows and
  13 px body text, Pro uses 24 px rows and 12 px text, with smaller
  indicators (16 → 14 px), switches (36×20 → 28×16) and paddings.
- **Scheme.** Colors come from the theme's color roles (`surface.0..3`,
  `text.*`, `accent`, `danger`, `focus-ring`), so dark and light both work;
  the accent is the contrast-clamped adaptive accent. The highlighted row of
  a menu, menu bar, select list, picker and the gallery's lists is the
  neutral `highlight.row` role (a light overlay on dark, a dark one on
  light), and its text keeps its color. A floating picker (the launcher)
  fills it with the accent instead.
- **Depth.** Shadows come from the scheme's elevations: the dark scheme has
  its own, stronger stack (`Tokens::elevations_dark`), since black on
  near black needs more weight. On black, depth mostly comes from light:
  `highlight.top` (white at 0.08) for a faint top inner highlight, and
  `edge.focused` / `edge.unfocused` (white at 0.14 / 0.06) for window edges.
  All are neutral (D84).
- **States.** Hover, press and keyboard focus change visuals through element
  refinements animated with the motion profile's springs (micro for
  controls, standard for the segmented pill and the select popup). Disabled
  widgets render at 40% opacity, are not focusable, have no handlers and are
  reported disabled.
- **Focus.** Tab / Shift+Tab move through focusable widgets; the core draws
  the focus ring when focus came from the keyboard. Text and number fields
  also show an accent border and caret whenever they are focused.
  Removing the focused element focuses its nearest focusable ancestor, so
  keys keep reaching the handlers around it. A key press that moves focus
  takes the text it produces with it: a shortcut that opens a field does not
  type its letter there.
- **Semantics.** Each widget has `semantics()` returning a
  `livspeil_ui_widgets::Semantics` (role, label, value, numeric range,
  toggled/selected/expanded state, placeholder, text selection, disabled,
  focusable, supported actions, and parts as children). The same description
  is declared on the widget's element with the core accessibility builders
  (`Semantics::apply`), so `livspeil-ui-a11y` exposes it. Each widget role
  has the core (and AccessKit) role of the same name, except the
  segmented control, exposed as a tab list of tabs (see the table).
- **Keymap.** Widget keys are keymap actions in key contexts, installed by
  `Env::new` (`livspeil_ui_widgets::WIDGET_KEYMAP`) and rebindable in
  `keymap.toml`.

## Setup

```rust
let mut app = App::new();
let env = Env::new(&mut app, FontSystem::new()); // or Env::headless(&mut app)
let content = app.new_view(MyView { env: env.clone(), /* … */ });
let root = env.root(&mut app, content); // overlay layer + focus tracking
app.set_root(root);
```

`Env` holds the font system (text layout for fields and tooltips), the
clipboard (`Clipboard` trait; hosts install the platform clipboard,
`MemoryClipboard` is the default) and focus tracking. `WidgetRoot` puts the
content first and the overlay layer, an absolutely positioned box the size
of the viewport, after it, so popups and tooltips paint and hit-test above
everything.

## Text layout

A text element sizes as in CSS (D125). Its max-content width is its natural
(unwrapped) width; its min-content width, what a flex item holding it can
shrink to, is the width of its widest unbreakable piece, broken where the
wrap breaks (`TextMeasurer::min_content_width`; the painter's measurer asks
its own line breaker, the default breaks after spaces and hyphens). When
layout gives it less width than its natural one (a stretched child of a
narrow column, a flex item squeezed by its row), it is as tall as its
wrapped lines, from `TextMeasurer::wrapped_height`. The widest piece is
found only when layout asks for a min-content width, and kept with the
element's layout node, so a layout that never asks pays nothing. So a
paragraph beside an icon wraps instead of pushing the row past its parent,
and needs no `min_size.width = 0` of its own.

`text(..).nowrap()` keeps a label on one line: its min-content width is its
natural width, so a flex item holding it never shrinks below it. It is for
labels that a wrap would break and that are not cut: a select's value, a
terminal line. Most labels need nothing: a row has room for them, and when
it has not, wrapping is the better fallback.

A box that clips (`Element::clip()`) has hidden overflow in layout too: as
a CSS scroll container it has no automatic minimum size, so a flex item that
clips shrinks to the room there is instead of growing to its content and
overflowing its parent. A scroll view's root clips. A box that must not
shrink says so (`flex_shrink = 0`, a `min_size`); one that must shrink and
does not clip still needs `min_size = 0` (a page column of the gallery).

`text(..).truncate()` keeps a text on one line instead: its min-content
width is zero, so it shrinks in a flex row (give it `.grow()` or a width),
and when its box is narrower than the text the painter cuts it at a
grapheme boundary and ends it with an ellipsis (`…`). The cut is logical,
so right-to-left text loses its visual end and the ellipsis lands on the
left; in mixed-direction text the logical end may sit inside the line. The
full text stays the element's accessible label.

Text is set with tracking: unless `Element::tracking(em)` sets it, a text
element gets its type-scale step's value (`TypeScale::tracking`, Inter's
dynamic metrics `-0.0223 + 0.185 * e^(-0.1745 * size)`, about +0.005 em at
11 px and -0.021 em at 28 px; sizes off the scale use the formula). Widgets
that measure text themselves use the same tracking.

`Element::gradient_x(from, to, start, end)` fills an element with a
left-to-right gradient (used by the tab fades).

## Layers: moving without rendering

Positions that change every frame (pan, zoom, scroll) are compositor
properties, not element attributes (`specs/ui-frame-pipeline.md`,
4.1). A view owns a `Layer` and attaches it to an element:

```rust
// In `render`:
let layer = cx.layer("content");     // the same handle every render
div().layer(layer).children(rows)    // content, in its own coordinates
// At any time, without rendering the view:
layer.set_transform(app, Transform2D::translate(-offset));
```

- `set_transform` (about the element's layout origin) and `set_opacity`
  apply to the element and its subtree. `set_frame` replaces the box of a
  childless element (a scrollbar thumb, the minimap's viewport frame).
- Setting a property draws a frame; no view renders, nothing is diffed and
  no layout runs. A handle whose view was released is inert.
- `App::animate(owner, key, step)` runs `step(app, dt)` at the start of
  each frame, before views render, until it returns `false`: springs,
  momentum and zoom drive layers this way. Notify the view only when its
  content must change.
- `Element::cull_offscreen` skips children (and own wires) outside the
  visible area, for large content under a clip. Children must not draw far
  outside their own box.

Positions are read from the same properties everywhere:

| Need | Call |
|---|---|
| Where an element is on screen (popup anchors, IME, accessibility) | `App::visual_bounds` |
| A pointer position in an element's own layout space | `EventCx::layout_position`, `App::to_layout` |
| An element's box inside an ancestor (scroll into view) | `App::bounds_within` |
| The untransformed layout box | `App::bounds` |

**Layout boundaries.** An absolutely positioned box with a definite size
lays out only its own subtree when something inside changes. One placed by
`left` and `top` alone moves without any layout.

## Widgets

| Widget | Kind | Semantics (core role) | Keyboard |
|---|---|---|---|
| `Button` (primary, secondary, ghost, destructive) | builder | Button (Button) | Space/Enter activate |
| `IconButton` | builder | Button, named by its label; toggle style reports toggled | Space/Enter activate |
| `Tabs` | view, `Model<usize>` | TabList with Tab parts (TabList / Tab) | one tab stop; Left/Right (no wrap), Home/End; Delete/Backspace close |
| `Popover` | view | Popover group named by its label (Group); trigger reports expanded | Escape closes; Tab stays inside |
| `Dialog` (also sheet) | view | Dialog named by the title, described by the message (Dialog) | Tab trapped; Enter default, Escape cancel |
| `Picker` | handle to a model and views | Dialog with a TextInput and a ListBox of ListBoxOptions | Up/Down, Page Up/Down move the highlight; Enter chooses; Escape closes |
| `Toasts` | view, `Toast` values | each toast a live region: Status (polite) or Alert (danger) (Status / Alert) | Escape in a toast dismisses |
| `Toggle` | builder | Switch, toggled (Switch) | Space/Enter flip |
| `Checkbox` | builder | CheckBox, toggled incl. mixed (CheckBox) | Space/Enter: mixed/unchecked → checked → unchecked |
| `Radio` | builder | RadioButton, selected (RadioButton, checked = selected) | Space/Enter select |
| `RadioGroup` | builder | RadioGroup with RadioButton parts (RadioGroup) | one tab stop; arrows next/previous enabled option, wrapping; Home/End; Space/Enter select the first if none |
| `SegmentedControl` | builder | SegmentedControl with Segment parts (TabList / Tab) | one tab stop; Left/Right (no wrap); Home/End |
| `Slider` | view, `Model<f32>` | Slider, numeric (Slider + SetValue) | arrows ±step; Shift or Page Up/Down ×10; Home/End |
| `Stepper` | view, `Model<f64>` | SpinButton, numeric, with Decrease / Increase Button parts (SpinButton + SetValue) | context `Stepper`: Up/Right +step, Down/Left −step, Shift or Page Up/Down ×10, Home/End |
| `Swatches` | builder | RadioGroup with RadioButton parts; the custom swatch a Button | one tab stop; arrows next/previous, wrapping; Home/End; the custom swatch its own stop, Space/Enter press it |
| `KeyRecorder` | view, `Model<Option<Keystroke>>` | Button named by its label, its value what it shows | Space/Enter start recording; then every key is its own (see below) |
| `NavList` | builder | ListBox with ListBoxOption parts | context `NavList`: Up/Down (no wrap), Home/End |
| `NumberField` | view, `Model<f64>` | SpinButton, numeric (SpinButton + SetValue) | Up/Right +step, Down/Left −step, Shift ×10, Alt ×0.1, Page Up/Down ×10, Home/End; Enter/Space or a digit start typing |
| `TextField` | view | TextInput with value, placeholder, selection (TextInput + SetValue) | see below |
| `Select` | view, `Model<Option<usize>>` | ComboBox, value, expanded; ListBoxOption parts in a ListBox popup (ComboBox; ListBox; ListBoxOption) | see below |
| `Tooltip` | attached to an element | Tooltip (bubble: Tooltip; anchor gets the text as its description) | — |
| `Label` | builder | Label | — |
| `ScrollView`, `VirtualList` | view | ScrollView (ScrollView); virtual rows in a List | context `ScrollView`: arrows a line, Page Up/Down a page, Home/End |
| `Panel` | builder | Panel (Group, named by the title) | — |
| `DockView` | view | splitters: Splitter (Separator, numeric size) | — |
| `PaneView` | view over a `SplitTree` of `Pane`s | panes: Panel; splitters: Splitter (Separator, numeric share) | Ctrl/Cmd+B maximize; context `Splitter`: arrows move, Enter restores |
| `Menu` / `ContextMenu` | data + `MenuPopup` view | Menu with MenuItem / MenuItemCheckBox / Separator parts | context `Menu`, see below; Shift+F10 opens a context menu |
| `MenuBar` | view | MenuBar with MenuItem titles (MenuBar; MenuItem, expanded) | F10 focuses, Left/Right, Down/Enter open; Alt+letter |
| `Titlebar` | builder | Titlebar (Toolbar) | — |
| `NodeCanvas` | view over a `NodeGraphModel` | NodeCanvas (Group); cards Node (Group, selected) | context `NodeCanvas`: Ctrl/Cmd+A, Escape, Delete/Backspace, Space (pan) |

Builders render with `render(&theme)` and report changes through callbacks
(`on_click`, `on_change`, `on_select`); the caller owns the state. Views own
editing or popup state and write to their model.

### Button and IconButton

Rest, hover (+lightness), pressed (`press_look`: 95%, or only
its content, as `[components.button]` says) and keyboard focus (focus-ring
border) animate with the micro spring. Primary uses the accent, destructive
the danger color, secondary a raised surface with a hairline, ghost has no
surface until hovered.

`IconButton` icons are Boxicons names (`filled/bx-copy`, `basic/bx-lock`) from the embedded set (see
[Icons](#icons)), drawn in the button's foreground color; the icon element is
named `icon:<name>`. Sizes are `IconSize`
14/16/20/24 (the button is the icon plus 5 px each side; without `size` the
icon and button follow the density). Styles (`IconButtonStyle`): plain,
`filled()` (accent, or the `ButtonVariant` color) and `toggle(on)`, which
sits on the same raised pill as the selected segment while on and is
exposed as a toggle button; `toggled_icon(name)` shows another icon while
on (the rule: the outline `basic/` icon off, the `filled/` one on).
`tooltip(&env)` shows the label as a tooltip.

### Icons

`livspeil_ui_core::icon(name)` is a 16x16 element (set another size with
`size`, a color with `text_color`; default: primary text color). Names are
Boxicons by style (`basic/bx-lock`, `filled/bx-lock`, `brands/bx-...`) and
Livspeil's own (`lv-pointer`). The whole Boxicons core set (4,063 SVGs, MIT)
is vendored in [`assets/icons/boxicons-core/`](../assets/icons/boxicons-core/README.md);
only the names listed in `livspeil-ui-icons`' registry are embedded, so to use
another icon add its name there. `livspeil_ui_icons::IconId::all` lists the
embedded names, and the `icons-*` screenshot scenes show them.

Pictures in their own colors are `livspeil_ui_core::image(data)`:
`ImageData::new(width, height, rgba)` holds decoded, premultiplied pixels and
can be made on any thread; `Element::size` and `rounded` shape it.

An app is shown as `app_tile(picture, side, theme)` (D124): the raised tile,
drawn in code from the theme's `[components.tile]` and `tile.*` colours
(its face lit from above, the light along its top, a hairline inside its
edge, its own shadow, superellipse corners), with the app's picture over the
whole icon, or `NO_PICTURE` (a window) when there is none. A picture is only
what lies on the tile, drawn for it on the icon's whole canvas: Livspeil's
own are, and the shell fits an app's own logo onto such a canvas, with its
shadow, as it reads it. `flat_tile(glyph, side, color, theme)` is a flat tile
of its shape, for a button among apps (the dock's Find). The
`app-tiles-*` screenshot scenes show them.

A name outside the set is not an error: it draws an outlined, rounded box of
the icon's size in the icon's color, so the mistake is visible. Icons are
decorative and absent from the accessibility tree; whatever shows one needs
its own label (`IconButton` requires one). Toast close buttons use the "×"
character, as tab close buttons do, because the set has no cross.

### Toggle, Checkbox, Radio, RadioGroup

The switch thumb and the check mark / radio dot spring between states and
keep their velocity when retargeted mid-flight. The whole row (indicator and
label) is the click and focus target.

### SegmentedControl

Equal-width segments on a track; the selected segment sits on a pill that
slides with the standard spring (no visible overshoot in the snappy profile,
settles in well under a second, keeps velocity when retargeted).

### Tabs

`Tabs::new(&env, selected, ["Scene", ...])` (`TabItem` for per-tab
`closable`/`disabled`). The selected tab sits on a raised pill (D60): dark,
a lighter pill on a darker track; light, a bright pill on a slightly darker
track, with only the faint `e1` contact shadow. The pill's position and
width spring with the Standard class of the `tabs` motion scope (velocity
kept when retargeted; instant under Reduce Motion). Tabs are as wide as
their title (56 to 220 px) and the bar is never wider than its container;
when tabs do not fit it scrolls horizontally (wheel, trackpad; a vertical
wheel also works; the content moves with the delta, as in `ScrollView`) and
choosing a tab by click or keys, the selected one included, scrolls it fully
into view. An end that hides tabs fades into the track color (also on Frost,
as the track is opaque) and shows a chevron (`tabs-more-left`,
`tabs-more-right`) that scrolls 60% of the width without changing the
selection; with no hidden tabs there is neither, and a bar that fits leaves
wheel events to its ancestors. Scrolling is a simple spring, without the
momentum of `ScrollView`. Close buttons
(`close:<title>`) remove the tab, choose the tab that took its place and
call `on_close(index)`; `Tabs::push` and `Tabs::close` do the same from
code. Keys (context `Tabs`): Left/Right, Home/End, Delete/Backspace
(`tabs.close`).

### Popover

`Popover::new(&env, |app| content).trigger(|theme| element).placement(..)
.size(w, h)`; or `Popover::open_at(view, app, anchor, restore)`. An
arrow-less Glass panel placed top, bottom, left or right of the anchor by
`place_popover`: the preferred side if it fits, else the opposite side if
that fits, else the roomier one, always clamped to an 8 px margin. It fades
in and slides 4 px away from the anchor (no scale, D61) and fades out when
closed; under Reduce Motion the slide is instant. Escape and a click
outside (consumed by a scrim) close it; focus moves into the panel (Tab
stays in it) and returns to the trigger. Overlay layers (`OverlayKind::Layer`)
know when they are leaving, so closing animates and removal happens after
0.2 s (at once when motion is instant).

### Dialog and sheet

`Dialog::new(&env, title).message(..).button(DialogButton::new("Delete")
.destructive().default_button().on_press(..))`, `.sheet()` for a sheet
attached to the window's top edge. A scrim (the `scrim` color role: black at 45% dark, 25% light)
takes every press (`dismiss_on_scrim` makes it cancel). Focus goes to the
default button and Tab cycles inside the scrim and panel (a focus scope);
Enter presses the default button unless a button has focus (then that
one), Escape presses the cancel button (or just closes). Any button closes
and then runs its callback; focus returns to the opener. Dialogs fade in and
slide 8 px; sheets slide down from above the window with the Large class;
neither scales; both fade out. A floating dialog (the launcher,
`Picker::float`) is the exception: it fades and scales in from 94%
(124 ms in, 111 ms out), with corner radii of its own, a dimmed scrim and
the Frost material, so its surface follows the theme's tier (opaque at T0,
half the blur at T1, the full blur at T2). Height is measured from the wrapped title and
message plus `content(height, ..)`; `set_content` gives it to a dialog
whose content needs its handle. `Dialog::focus_content(view, app, name)`
after `open` moves the keyboard to an element of the content once it is on
screen.

### Picker

`Picker::new(app, env, name, title, source, on_pick)` is a modal list of
`PickerItem`s (label and one line of detail) narrowed by typing; `open`
shows it with an empty query and the keyboard in the query field. The
source is asked what to show at every change of the query and at every
opening. `searching(items)` is the source of a fixed list: every word of
the query must be in the label or the detail, whatever the case, and labels
rank before details (`search_items`). Enter or a click closes the picker,
returns focus and calls `on_pick` with the item. `set_hints` sets what the
empty field and the empty list say, and `on_close` is called each time it
closes, whatever closed it (before `on_pick`). The query field is named
`<name>-query`, rows `<name>:<label>`. Releasing its dialog releases the
whole picker. A picker is a `SearchList` in a dialog: the query field over
what the source offers, a part without a box of its own that goes anywhere
(`element`, `height`; `set_height` gives it one, whatever it shows;
`ListLook` says what it is part of). `float(app)` floats it near the top of the
window, as Live's launcher does: no title, corner radii of its own, a
dimmed scrim, a Frost panel, and the panel fades and scales in; its rows have no hover look. A search
mark (`basic/bx-search`) stands before the query, at the panel's padding. A
row's icon is optional: `PickerItem::icon(name)` for a glyph of the set,
`PickerItem::app(picture)` for an app, on its tile. The
rounded rows and the separator stand clear of the panel's edges. The sizes are the
theme's component styles, `[components.picker]` for the rows and
`[components.launcher]` for the floating panel (`docs/configuration.md`).
Only the rows in view (and a margin) are built, through the scroll view's
virtualized content, the path `VirtualList` takes too, so a list of
hundreds (every installed font family) costs the rows shown. A row's label
and detail stay on one line and are cut with an ellipsis when longer than
the row; the whole label is the row's accessible name (A139).
The query is drawn at the
type scale's largest size and the list's height animates as the results
change, so the panel grows and shrinks with what matches.

### Toasts

`Toasts::new(&env, app)` once per app, then `Toasts::show(view, app,
Toast::new("Saved").title(..).tone(..).action("Undo", f).duration(..)
.icon(..).sticky())`. An icon says what a toast is about: its tone's (info,
check, triangle, octagon), or one given with `icon(name)`, in the tone's
color. The icon and the close button stand beside the first line; the close
button is a quiet `IconButton`: no surface under the pointer. Sizes are
`[components.toast]`. Toasts stack at the bottom right (newest lowest, at most
four); older ones move up with the Standard spring. They slide in from the
right while fading (the slide is instant under Reduce Motion) and fade out
after `TOAST_DURATION` (4 s) counted with the frame clock; the countdown
pauses while the pointer is over a toast or focus is on its buttons. The
action button runs and dismisses; the close button and Escape dismiss.
One `about(subject)` takes the place of the one shown about the same, and
does nothing while that says the same; `Toasts::dismiss_about` ends it.
Each toast is a live region: `Status` (AccessKit Status, polite) or `Alert`
(assertive) for the danger tone. A stack with a timed toast renders every
frame; with none it is idle.

### Slider

Press jumps to the pointer; dragging follows the pointer 1:1 (no spring);
release snaps to the step and the thumb springs there with the release
velocity. The thumb grows on hover (×1.15) and press (×1.25). Optional value
label (`show_value`), right-aligned in a width kept for it, so the track does
not move as the value changes; `format_with` writes it (`1.50×`) for the
label and for assistive technology. `ticks` marks values with 1 px ticks
under the track, where the thumb's centre is at each; `ends("Slow", "Fast")`
labels the two ends under it. `logarithmic` lays the values out by ratio (it
needs `min > 0`, else the slider stays linear): a key then moves the thumb by
a hundredth of the track (Shift a tenth) and at least one step. Sizes are
`[components.slider]`.

### Stepper

A count between a minus and a plus button (Boxicons `basic/bx-minus`,
`basic/bx-plus`), bound to a `Model<f64>` and kept on the step grid within
its range. The buttons have every button's press look (`press_look`); the
one at its end is dimmed and does nothing. A held key repeats, read from the
model at each press, so no step is lost between two frames. Sizes are
`[components.stepper]`.

### Swatches

Colour circles (`Swatch::new(color, label)`) with a hairline edge; the
chosen one has a ring of the primary text colour around it, at a gap. The
group leaves room for the ring and draws its focus ring there. An optional
last swatch, `custom(label, on_press)`, is a wheel of hues and a button of its
own: it only reports the press, and the app opens what it chooses a colour
with. Sizes are `[components.swatches]`.

### KeyRecorder

A keycap that shows a shortcut with the platform's labels
(`format_keystroke_as` with `app.key_labels()`), or "Not set". Pressed, it
records: it says "Press keys…", its edge is the focus ring, and it claims
every key (`Element::claims_keys`), so a desktop's own shortcuts reach it
(Live's root lets them through; DESIGN.md). The next key with at least one
modifier (Ctrl, Alt, Shift or Super) becomes the value; Escape, or the focus
going elsewhere, stops and keeps the value; a key without a modifier, Tab
too, makes it say "Add a modifier" and wait. A modifier alone waits.
`Heard::of` is that decision for one key. Sizes are
`[components.key_recorder]`.

### NavList

The sidebar of an app's panes: `NavGroup`s of `NavItem::new(id, label,
icon)`, each row a small app tile (`glyph_tile`, D124) with the pane's
Boxicons glyph, its name, and optionally a glyph at its end (`trailing`, a
lock) and dimmed (`dimmed`). Groups are set apart by space. The selected
row (`selected(Some(id))`) is lit with `highlight.row`; others are lit
faintly under the pointer. While the app searches it keeps the rows that
match (`retain`) and selects none; Down then chooses the first.
`on_select` reports the id chosen by a click or a key. Sizes are
`[components.nav_list]`.

### NumberField

- **Scrub:** press and drag horizontally. After the 3 px drag threshold the
  raw value changes by `dx × sensitivity × precision`, where `sensitivity`
  defaults to `step` (one pixel = one step) and precision is Shift ×10,
  Alt ×0.1 (both or neither ×1). Modifiers are read on every move. The raw
  value is clamped to `min..=max` (so reversing responds at once at a
  bound) and shown rounded to multiples of `step` (of `step × 0.1` while
  Alt is held), clamped, without float noise. Vertical movement is ignored.
- **Type:** a click without dragging, Enter/Space, or typing a digit, sign
  or decimal point starts editing (the text is selected; a typed character
  replaces it). Enter commits, Escape reverts, Tab/Shift+Tab commit and move
  focus, losing focus commits. Typed values are clamped but not snapped;
  `,` is accepted as the decimal point; invalid text reverts.
- **Display:** the step's decimals (or `decimals(n)`), plus up to three more
  when the value is finer (Alt scrubbing). The editor lays out digits with
  tabular figures (`tnum`). A fill bar shows the position in a finite range.
- **Name:** `label(...)` shows an inline label and names the field;
  `accessible_label(...)` only names it (for fields labelled by a separate
  text, as in node cards).

### TextField

200 px wide unless `width` says otherwise; `fill` makes it as wide as what
it is in. Single line, backed by `livspeil_ui_text::Editor` and laid out with
`livspeil-ui-text` for caret and hit testing.

| Keys (context `TextField`) | Action |
|---|---|
| Left / Right | caret by grapheme (visual, bidi-aware); Shift extends |
| Ctrl or Alt + Left / Right | by word; Shift extends |
| Home / End, Cmd+Left / Right, Up / Down | to the start / end; Shift extends |
| Backspace / Delete | delete the selection or a grapheme; Ctrl or Alt: a word |
| Ctrl/Cmd+A | select all |
| Ctrl/Cmd+C, X, V | copy, cut, paste (`edit.*` actions, through `Env`'s clipboard; pasted line breaks become spaces) |
| Ctrl/Cmd+Z, Ctrl/Cmd+Shift+Z, Ctrl+Y | undo, redo (typing is grouped, broken at spaces and moves) |
| Enter | submit (`on_submit`) |
| Escape | cancel an IME composition; otherwise it goes on to what surrounds the field (a dialog closes) |

Mouse: click places the caret, Shift+click and drag extend the selection,
double-click selects a word, triple-click selects all. The field scrolls
horizontally to keep the caret visible. **IME:** the preedit is shown at the
caret with a 1 px underline, and the input method's target range with a
2 px underline; caret moves are ignored while composing; commit inserts the
text as one undo step. A placeholder is shown while empty.

### Select

Click, Space, Enter, Alt+Down, Up or Down open the popup with the chosen
option highlighted. While open: Up/Down move over enabled options (no wrap),
Home/End go to the ends, Enter/Space choose, Escape closes, Tab closes and
moves focus; hovering highlights, clicking an option chooses it, clicking
outside closes. Typing a letter highlights (open) or chooses (closed) the
next option starting with it. While closed, Home/End choose the first/last
option. The popup is a Glass list in the overlay layer, below the trigger
(above when there is no room), fading and scaling in with the standard
spring; focus returns to the trigger after choosing.

### Tooltip

`Tooltip::new(text).attach(&env, element)`. After the pointer rests on the
element for the delay (500 ms by default), a Glass bubble appears centered
below it (above when there is no room, clamped to the window) and fades in.
It slides 2 px out of the anchor as it fades in: down when placed below,
up when placed above. It hides when the pointer leaves the element or a
button is pressed. Within 300 ms (`TOOLTIP_SKIP`) of a shown tooltip hiding
because the pointer left its anchor, the next tooltip opens at once without
its fade, so moving along a toolbar reads one tooltip after another. While a
tooltip is pending the overlay renders once per frame; once shown the app is
idle again.

### ScrollView and VirtualList

`ScrollView::new(&env, |app, info| content)` is a view (vertical by
default; `axis(Horizontal | Both)`). The content and the thumbs are layers:
scrolling renders nothing and lays nothing out. A builder that mounts only
part of its content asks for `info.region()` (the view and a margin of a
quarter of it, at least `overscan` px, in content coordinates); only then
does the view render again, and only when scrolling leaves that region (or
the view's size changes). `info.viewport()` is the viewport size. The
builder is not told the offset. The content element's layer belongs to the
scroll view; content that is a view moves inside a box of the scroll view's
own. `ScrollView::jump_to(view, app, offset)` and `scroll_to`
(animated) scroll from code; both clamp to the measured content.
`jump_into_view(view, app, rect)` scrolls just far enough to show `rect`
(content coordinates). Physics
live in `Scroller` (pure, testable):

- Trackpad pixel deltas move the content 1:1. Past an end they are resisted
  like UIKit's rubber band (`x → (1 − 1/(x·0.55/d + 1))·d`, `d` the viewport
  extent). Each delta carries its `ScrollGesture`, what the host knows of
  the gesture, and the physics follow one rule per kind:
  - `Finger`: the fingers are down. They may pause (no release while
    down) and hold a stretch at the overscroll limit (0.6 of the extent,
    unresisted). A lift that never comes releases after 1 s, still.
  - `Lifted`: released at once: the content glides with the tracked
    release velocity, decaying as `v·e^(−t/0.325 s)` until below 20 px/s,
    bounces at the ends, or springs back from overscroll. Fingers that
    had not moved for 60 ms release where they are. With
    `system_momentum` (macOS) Livspeil starts no glide of its own.
  - `Momentum`: the platform's glide (macOS), followed delta by delta
    inside the ends. At an end its velocity becomes the same bounce as
    Livspeil's own glide and the rest of the stream is dropped; past an
    end (the fingers lifted there) only deltas back inward move. It never
    pulls the rubber band.
  - `Unknown` (a source with no phases): without a delta for 60 ms the
    gesture counts as released, as above; an outward pull past the limit
    springs back and drops the rest of that stream until it pauses or
    reverses.

  host-winit learns the gesture from winit's `TouchPhase`: Started and
  Moved are the fingers', Ended their lift, and on macOS a Started within
  50 ms of the lift (`MOMENTUM_FOLLOWS`) and what follows it until its
  Ended is the system's momentum (winit folds AppKit's `momentumPhase`
  into the same phases). Live's seat maps libinput's touchpad source and
  axis stop to `Finger` and `Lifted` with no system momentum.
- Wheel lines (40 px each), keys and scroll-into-view spring to a target
  (Standard spring of the `scroll` motion scope, never overshooting).
- Reduce Motion: no overscroll and no bounce; targets jump. Speed 0 also
  turns momentum off. `ScrollPhysics::from_motion` derives this every frame;
  `physics(...)` fixes it.
- Overlay scrollbars (6 px thumbs) fade in while scrolling or hovered and
  out 0.9 s later; thumbs drag. Overscroll shrinks the thumb.
- Ctrl/Cmd+scroll is not consumed (zoom gestures of ancestors).
- `ui.scroll_into_view` (assistive technology's ScrollIntoView, and every
  Tab focus move through `WidgetRoot`) scrolls the least distance that
  shows the element with an 8 px margin.

`VirtualList::build(&env, count, row_height, |app, i| row)` is a
`ScrollView` over a spacer of the full height that mounts only the rows of
the built region (at least `OVERSCAN` = 4 rows past each end of the view),
keyed `row-<i>`; rows outside the view are not painted. With 100 000 rows a
400 px view holds about 30 rows.

### Panel, DockView

`Panel::new(title)` (Solid, or `frost()`) has a header (title, trailing
actions), a hairline and a clipping body. `DockView::new(center)
.panel(edge, size, min, content)` lays panels out like
`livspeil_ui_layout::Dock` (left/right full height, top/bottom between)
with flexbox, and uses `Dock` for the splitter math: a 1 px hairline on the
inner edge with a 4 px grab area each side, ew/ns-resize cursors, sizes
following the pointer's total travel clamped to the panel minimum and to
what leaves the center its minimum; a double press resets the initial size.
`DockView::toggle` / `set_collapsed` animate the panel width to zero with
the Large spring (scope `panels`; instant under Reduce Motion) while the
content keeps its size and slides out.

### PaneView

`PaneView::new(env, tree)` divides an area into titled panes. The tree is a
`livspeil_ui_layout::SplitTree`: `SplitNode::row` / `column` (the first
part's share) over `SplitNode::leaf(pane, min_size)`. Flexbox lays it out,
so there is no frame of lag, shares survive resizing and minimums hold.

- `Pane::new(id, title, content)`; `.actions(..)` adds header buttons and
  `.focus_target(name)` names what takes the keyboard when the pane is
  maximized. Ids are unique in the window (`pane:<id>`).
- A splitter follows the pointer within the minimums; a double press
  restores it. Focused, arrows move it by 2% and Enter restores it.
- Maximizing (header button, or `panes.maximize` on the pane under the
  pointer; `PaneView::set_maximized` / `toggle_maximize`) builds only that
  pane, under the same element keys, so it and its views keep their state.
  An app that takes the shortcut from outside the view handles
  `panes.maximize` itself.

Not yet: dragging panes elsewhere, tabs, saved layouts.

### Menus

`Menu::new().item(MenuItem::new("Save").action("app.save"))
.separator().submenu("Arrange", sub)`. Items have a label, an optional icon
(`icon("filled/bx-copy")`, 14 px in the check-mark column; check-mark items show only
the check mark, and submenu entries have no icon), shortcut text
(`shortcut(...)`, or the action's last global binding in the keymap,
written in the app's `KeyLabels`: `Ctrl+Alt+Shift+Super+Z` in words, or on
macOS `⌃⌥⇧⌘Z` with key symbols such as `↩ ⇥ ⎋ ⌫ ⌦ ← → ↑ ↓ ⇞ ⇟`; see
`format_keystroke_as`), a check mark (`checked`), `disabled`, and
`on_select`; choosing closes the menu, returns focus, runs `on_select` and
dispatches the action from the focused element.

One menu system is open at a time (`Env` owns the `MenuPopup` view): Glass
levels in the overlay layer that take focus (key context `Menu`): Up/Down
over enabled items, wrapping; Home/End; Right opens a submenu with its
first item highlighted (or the next menu bar menu); Left closes it (or the
previous menu bar menu); Enter/Space choose; Escape closes one level; Tab
closes all; a typed letter highlights the next item starting with it.
Hovering an item with a submenu opens it after 200 ms (`SUBMENU_DELAY`);
hovering another item closes it after the same delay, so the pointer can
cross items on the way into a submenu. Submenus open to the right of their
item (left at the window edge); pressing outside closes.

`open_menu(env, app, menu, anchor)` opens a menu that fades in;
`open_menu_by_keyboard` highlights the first item and shows the menu at
once (menu bar keys, Shift+F10 and keyboard-opened submenus do the same).
`open_menu_on_rest` is for a menu the pointer opened by resting: the keyboard
stays where it is, the next key closes the menu and goes on (Escape only
closes it), and a press in the menu gives it the keyboard. However a menu
closes, the keyboard goes back to where it was. `Env::dismiss_popups` closes
whatever a press beside it closes (menus, lists, popovers, dialogs with
`dismiss_on_scrim`), for an app's keys that act wherever the keyboard is.
Closing fades the levels out with the Standard spring; while they fade they
take no input and have no names or semantics. Anchors: `Point` (context
menus), `Below(rect)` (leading edges aligned, or trailing edges when the
menu would run past the right edge of the window) and
`BelowTrailing(rect)` (trailing edges aligned, for a button at the end of a
toolbar). A menu or submenu taller than the window minus 4 px margins is
capped to it and its rows scroll in a `ScrollView`; keyboard navigation
scrolls the highlighted row into view.

`MenuBar` (Frost) opens its menus on press below their titles; while open,
hovering another title switches. Register it with `Env::set_menubar` for
F10 (focus the bar) and Alt+letter (open the menu starting with the
letter); `Env::focus_root` makes these work before anything has focus.
A registered bar that is not in the tree (another page is shown) ignores
both. `MenuBar::replace_menu` swaps a menu, for example to update check
marks after a choice.
`ContextMenu::new(menu).attach(&env, el)` opens on secondary press at the
pointer (Shift+F10 at the element's center), flipped left/up and clamped so
it stays on screen (`place_menu`).

### Titlebar

`Titlebar::new(title)` for windows with a hidden or full-size-content
native titlebar: 28 px tall (the host's macOS inset; 38 px with
`leading`/`trailing` toolbar items), 78 px kept free for the traffic
lights, the title centered in the window, optional Frost surface. The bar
is a window handle (`Element::window_handle` in the core): a
press on empty space or the title asks the window it is in for `WindowRequest::Drag` (the host's, or a desktop frame around it, D126), a double
press `WindowRequest::Zoom`; buttons keep their clicks. Hosts read the
requests with `App::take_window_requests`; `livspeil-ui-host-winit` applies
them (`docs/ui-host.md`, "Window chrome and window requests").

### NodeCanvas

`NodeCanvas::new(&env, model)` shows any `NodeGraphModel` (no kernel
dependency): node ids in paint order, titles, positions, typed input and
output ports, parameter rows, links, `can_connect` (the type check; default
equal type names on different nodes), `type_color`, and edit requests
(`set_position`, `connect`, `disconnect`, `set_param`), and optionally
`problem(node)`: the card gets a danger-colored ring and the text is its
accessible value. `DemoGraph` is an
in-memory model (`sample()`, and `grid(nodes, links)` for benchmarks).

The canvas keeps a copy of what it reads and updates it when `revision()`
changes and the model notifies. A model should also implement
`changes_since(revision)`, which says what changed: nodes `Moved` or
`Edited`, or `None` when it cannot tell (always `None` after nodes or links
were added, removed or reordered). `ChangeLog` keeps the revision and answers
it. Without it every change reads the whole graph again.

- Pan: Space+drag, middle drag, two-finger scroll. Zoom about the pointer:
  Ctrl/Cmd+scroll (pinch arrives as Ctrl+pixel scroll) and the wheel, on
  the Standard spring of scope `canvas` (instant under Reduce Motion); the
  canvas point under the pointer stays fixed during the animation.
- Selection: click selects only that node, Shift+click toggles, a click on
  empty space clears, dragging on empty space draws a rubber band (Shift
  adds), Ctrl/Cmd+A, Escape. Dragging a node moves the whole selection.
- Wires: links are cubic Béziers with horizontal tangents (`Wire::link`).
  Dragging from a port draws a pending wire that snaps to the nearest
  compatible port within 24 view px; incompatible ports dim; release on a
  snapped port connects (from inputs too, backward). Dragging from a linked
  input takes its link off and carries it: drop it on another input to move
  it, or on nothing to remove it. `end_gesture` tells the model a move or a
  wire drag ended.
- Deleting: Delete or Backspace asks the model to `remove` the selected
  nodes (`NodeCanvas::delete_selection`); nodes that are gone leave the
  selection. `NodeCanvas::view_center` is the canvas point in the middle of
  the view, where something new is seen.
- Cards: header, port rows with colored dots, `NumberField` and `Toggle`
  parameter rows (named by the parameter for assistive technology). The
  selection ring is drawn above the header and rows, below the port dots. Level of detail: full from zoom 0.6, header and dots from
  0.3, plain blocks below.
- The canvas learns its size from layout (`ViewContext::layout_bounds`
  in the core: a view that reads it renders again when its bounds
  change), so culling and the minimap are right before any pointer event.
- Pan and zoom: the wires and cards are one layer, and the minimap's
  viewport frame another. `NodeCanvas::set_canvas`, `pan_by`, `zoom_about`
  and `fit` render the canvas only if what is built no longer serves.
- Virtualization: only nodes and wires intersecting the built region are
  built, from a uniform-grid `CanvasIndex`. The region is the view plus a
  quarter of it on each side (at least 96 px). It is built again when the
  view leaves it, the level of detail or the view size changes, zooming in
  leaves it more than twice as wide as needed, a node enters or leaves it,
  or the graph's structure changes. Cards outside the view are not painted.
- The Glass minimap (bottom right, click or drag to move the view) is shown
  in views at least three times its width and height. It draws its
  nodes in a child view with one layer frame per node: it renders only when
  nodes are added or removed or the selection changes.
- Changes: each card is a view on a layer of its own, and the wires are a
  view too. Model changes are applied at the start of the next frame, so
  several moves cost one update. A moved node sets its card's layer and
  renders the wires; neither the canvas nor any card renders. An edited
  parameter renders that card. A card outside the built region is released
  with its fields.
- The canvas owns the views it creates (`ViewContext::own`): releasing it
  releases the cards, their fields, the wires and the minimap.
- A card's layout box is at the origin: where it is on screen is
  `App::visual_bounds`, not `App::bounds`.

Benchmark (`cargo bench -p livspeil-ui-gallery --bench frame_phases`, 2000
nodes, 3000 links, 1600×1000, release, i5-12500T): CPU of one frame (build,
scene conversion and encoding) after moving one node is 0.59 ms at zoom 1,
0.86 ms at zoom 0.4 and 1.5 ms fit to all (`docs/benchmarks.md`).

### Wires (core paint primitive)

`Element::wires(vec![Wire::link(a, b, width, color)])` paints cubic Béziers
in the element's local coordinates (above its background, below its
children) as `PaintCmd::Wire`. The paint bridge turns each into one
`render::Curve` with the current transform, clip and opacity; nothing is
flattened on the CPU (`Wire::flatten` serves hit testing).

The renderer draws a curve as one instance (64 bytes):

- The encoder picks a segment count (up to 64) that keeps the polyline
  within 0.2 physical px of the curve, so it follows the size on screen.
- The vertex shader draws one box per segment. Each pixel is drawn by the
  box of its nearest segment, so a translucent wire is blended once, without
  gaps, also where it bends sharply, crosses itself or (a level link running
  backward) lies on itself. Caps and joints are round.
- Antialiasing is analytic, from the distance to the polyline. A stroke
  thinner than a physical pixel is drawn one pixel wide and fades in
  proportion.
- Wires of one element are one draw call; a run of wires starts and ends a
  draw call.

## Known gaps

- Clips are rectangular: square children paint over rounded corners.
- `ScrollView` measures its content at scrolls: after content grows or
  shrinks, thumbs and clamping follow at the next one.
- Open popups and shown tooltips do not follow their anchor if it scrolls.
- `DockView` does not shrink panels below their minimums in a narrow
  container.
- Builders capture state when rendered; several key presses between two
  frames act on the same state (hosts draw a frame between events).
- Focus changes made directly with `App::focus` are noticed by text and
  number fields only at the next `Env::sync_focus` (pointer press, Tab,
  key event). Use `Env::focus` in code.
- Caret blink, cursor shapes, IME placement, the system clipboard and
  window requests come from `livspeil-ui-host-winit` (`docs/ui-host.md`);
  headless hosts have none of them.
- Select popups and tooltips are removed without an exit animation (menus, popovers, dialogs and toasts fade out). Closing a submenu (Left, Escape) removes it at once.
- Dialogs do not yet mark the content behind them inert for assistive technology (the scrim only blocks pointer input and Tab), and AccessKit's modal flag is not set.
- Scrim colors are black with an alpha, not a theme token.
- Scroll release is inferred from a 60 ms pause in pixel deltas (no touch
  phases from hosts yet); Alt alone does not focus the menu bar (no
  modifier-only key events), use F10.
- NodeCanvas: no keyboard navigation between nodes.
- Overlapping wire segments double up under partial opacity (wires are
  drawn opaque).
