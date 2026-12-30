# Livspeil's own look: the direction from the board

From the owner's board of 754 pins, read in eight parts by eight analysts, then checked by the reviewer against 79 pins opened at full size, Livspeil's eight golden renders, the status, dock and launcher prototypes, DESIGN.md and decisions D84, D95, D99, D112, D123 and D124.

Two kinds of count back the claims below:

- **Direction counts** merge the pins that the analysts put in each direction across all eight parts, with duplicates removed.
- **Line counts** say how many of the 754 inventory lines mention a trait.

Both are approximate. They show which way the board leans, not exact numbers.

---

## 1. The taste in one page

The board does not ask for a different desktop. It asks for the same black, quiet desktop, made to feel like **a precise instrument that is lit from inside where something is alive, standing on a world its owner made**. Three things make it Livspeil's and not macOS's: what lights up, how it labels itself, and where things open. Glossy white vibrancy, traffic lights and a row of coloured accents are almost absent from the board.

Eight traits define it.

1. **Black is the ground, and colour is light, not paint.**
   - Surfaces are near-black and neutral. When anything glows, it is light: a rim, a lamp inside a panel, light leaking from one edge. It is not a tinted fill.
   - About 67 pins sit in the lit-black directions. Black or dark is the ground in about 270 inventory lines, and glow or emitted light in about 93.
   - Strongest pins: #288 (a white light running round one card's edge), #298 (a warm lamp inside a confirm dialog), #603 (a panel lit along its left edge), #590 (white glowing bars on pure black), #36, #43, #131, #283.

2. **It reads like an instrument.**
   - Hairline frames, labels set small, values set large, readouts you could read aloud.
   - The instrument directions hold about 156 pins, the largest UI family. Mono appears in about 88 lines, hairlines and rims in about 78.
   - Strongest pins: #740, #718, #660, #280, #562, #654, #134.

3. **The keys are printed where you act.**
   - Tooltips, menu rows, tool rings and panel headers carry their key.
   - About 18 pins, few but strong: three analysts put one or more in their ten strongest (#5, #60, #40, #282, #256, #346).
   - Strongest pins: #60, #282, #346, #40, #256, #5, #522, #624.

4. **State is said with a word and a living mark, never a bare dot or spinner.**
   - "Thinking" next to a small LED matrix, "SAFE" turning to "COMPROMISED", a list of named states.
   - About 35 pins. About 10 pins do use a dot for status (#5, #34, #104, #301, #622), but each was pinned for something else.
   - Strongest pins: #42, #305, #602, #280, #745, #54.

5. **A world lives behind the chrome.**
   - Landscapes, paintings, point-cloud places, collage and archives.
   - This is the board's largest share by far, about 180 pins, yet almost none of it is chrome.
   - What it tells the system: stay quiet and neutral, so that any picture can sit behind it.
   - Strongest pins: #385, #705, #610, #124, #381, #518.

6. **Things are objects with material.**
   - Icons are objects on dark tiles. Files are objects with no tile. A group is a stack that shows what it holds.
   - About 46 pins in the object directions, and about 42 lines with stacks.
   - Strongest pins: #36, #285, #61, #322, #515, #236, #444.

7. **Things grow from where you are.**
   - A drawer grows out of the bar, joined to it by concave fillets. A toolbar sits at the selection. A ring opens at the pointer.
   - About 35 pins.
   - Strongest pins: #401, #620, #289, #34, #346, #334, #527, #417.

8. **Motion is quiet.**
   - 65 pins are tagged motion, and not one shows a bounce. They sweep, fade, decay and drift.
   - The only two that mention springs (#137, #186) show them as a setting.
   - Strongest pins: #42 (a shimmer across a word), #305, #626 (a trace that fades), #482 (a view that folds into its cards), #708 (a slow LED drift).

What the board leaves out matters as much:

- Bright frosted white chrome appears only in a few app screens over photos (#439, #447), never in the board's dark UI.
- Traffic lights appear only in pins kept for something else (#183, #315, #463, #525).
- Multicoloured accent swatches appear once, in #33, and that pin was kept for its colourless toggles.

---

## 2. Directions

### A. Lit Black

Pins: #36, #43, #67, #288, #298, #299, #300, #603, #590, #285, #56, #71, #84, #131, #283, #492. About 67 in all.

- **Palette and colour roles:** surfaces from #000 to about #1c1c1c at chroma 0. Text white, with grey for secondary. Colour only as emitted light.
- **Light and material:**
  - Opaque matte slabs.
  - A 1 to 1.5 px rim, brighter along the top (#300, #299).
  - Light inside the panel near one edge (#298, #603), or along a border (#288).
  - Glows built from stacked blurs (#492, #101).
- **Edges and shadows:** depth comes from the rim and inner light. Shadows are faint or absent on black.
- **Corners:** large, 14 to 40 px on panels and dialogs. Pills for every button. Superellipse tiles.
- **Type:** a neutral grotesk in regular weight, large for the message, grey for help.
- **Density:** low. One message, two actions.
- **Iconography:** a 1.5 px line set, and dark tiles holding one light object (#285, #7, #31).
- **Motion character:** light arrives, then fades once it has been seen (#288). A shimmer passes across a word.

### B. Instrument

Pins: #740, #718, #660, #658, #280, #562, #560, #654, #752, #717, #745, #715, #134, #186, #149, #54, #256. About 156 in all.

- **Palette and colour roles:** pure black or studio grey. White ink in two or three steps. At most one emitted data hue.
- **Light and material:** flat, with no glass. Light lives only in the data.
- **Edges and shadows:**
  - 1 px hairline frames.
  - Corner brackets and ruler ticks on data views (#726, #749).
  - Dotted leaders between a label and its value (#660).
  - No shadows.
- **Corners:** square, 2 to 6 px, or chamfered.
- **Type:**
  - Mono uppercase labels at 9 to 11 px with wide tracking.
  - Big light tabular numerals for the key value (#740 "35.51m", #714).
  - The value bright, the label grey (#718).
- **Density:** high, in clear zones: rails and a stage (#715, #746).
- **Iconography:** line glyphs, often in a 1 px circle (#488), and a vocabulary of technical marks (#278, #554).
- **Motion character:** values change in place. Ambient data drifts slowly (#647). Traces decay (#626).

### C. Smoked Glass over a Scene

Pins: #192, #395, #666, #596, #463, #381, #439, #516, #525, #517, #441, #385. About 28 in all, plus the wallpaper families' 59.

- **Palette and colour roles:** the picture behind carries all the colour. The glass is dark and nearly opaque: #192 is about 85 % black, and #395 and #666 are smoked.
- **Light and material:**
  - Heavy backdrop blur.
  - A refracted rim that shows the glass's thickness (#596).
  - Content on an opaque sheet inside a glass frame (#463, #395).
- **Corners:** 16 to 24 px on windows, pills inside.
- **Type:** a serif for personal titles (#439, #463, #525), with a small grotesk for chrome.
- **Density:** low.
- **Motion character:** unhurried. Lift and blur to focus (#448, #337).

### D. Archive and Bitmap

Pins: #17, #49, #125, #244, #259, #503, #537, #549, #598, #623, #722, #308, #305, #42, #716. About 43 pins of texture as status, plus the 127 of collage and archive.

- **Palette and colour roles:** one bit, or two tones. Dithering stands in for grey.
- **Edges and shadows:** square windows with 1 px frames (#259), and hard offset shadows (#549).
- **Type:** mono and pixel faces. Inverted words are what you can act on (#503).
- **Iconography:** dot-matrix and pixel marks (#716, #722, #207).
- **Motion character:** LED cells that fade with a glow (#276), and characters as frames (#306).
- **Mood:** a computer that admits it is a computer. It is warm, personal and a little rebellious (#257).

### Recommendation: "Lit Instrument", a blend of A and B, with C and D held to exact places

- **A is the chrome:** every surface, control, panel, menu, toast and window frame. Opaque near-black, a hairline, light from one edge on what is focused or live, and generous rounded corners.
- **B is the voice:** how system data is labelled and shown. That covers section labels, values, keys, word tags, meters, logs, the Debug mode and the details pages. B lends its type and its readout grammar to A's surfaces. Its square corners and brackets stay in data views and tools: Debug, Dream's inspector, Settings details. They never reach the shell.
- **C is the scene and one material:**
  - The wallpaper is a place.
  - Only shell surfaces that float straight on the scene use smoked glass: the dock and board, the launcher, the status drawer, toasts.
  - Windows, menus, dialogs and tools stay opaque.
  - The serif is kept for the few personal moments: the lock greeting and the person's name at login.
- **D is texture, never chrome:**
  - The working mark (the Pad's keys lighting in turn, already the cursor's progress state).
  - Release-notice art (#308).
  - Empty and error states.
  - Wallpapers.
  - Dream Mode content.

Why A and B:

- They are the board's two largest UI families. Together, A and B make up about 220 pins.
- They are where every analyst found the strongest UI pins.
- Their recipes agree: near-black, hairline, one source of light, labels small and values large.
- Both are already Livspeil's register (D84), so the change is one of finish, voice and behaviour, not a restart.

C is the board's warmth, but as chrome it is the most macOS-like family on it. Kept to the scene and to smoked material, it gives the warmth without the vibrancy.

**What it keeps and what it changes:**

- **D84** is kept whole for surfaces, windows, frames, the accent and the focus ring. It is extended in three ways, each a decision for the owner (section 8):
  - light is a material: white, chroma 0;
  - an optional `signal` role for what is live;
  - smoked panels let the scene's colour show through without the panel having any.
- **D99** is kept: Cal Sans UI for interface, Cal Sans for display. Geist Mono gets a system role, which it has today only in Debug. Fraunces gets two moments.
- **D124** is kept: the shell draws the tile under every app icon. The tile is for apps only: files and documents are objects with no tile (#515, #513, #317). A running app shows as light on its tile's lower edge (#41, #43), not as a mark under it.

---

## 3. The rules it implies

Marked **[new]** when DESIGN.md has nothing on it, **[changes]** when it alters an existing rule or value, and **[kept]** when the board confirms what exists.

### Colour roles

- **[kept]** Neutral UI has chroma 0: surfaces, windows, frames, the accent, the focus ring, edges and highlighted rows. Colour is for danger, warning, success, port types and what authors choose (D84).
- **[new] Light is the one ornament.**
  - It is white light (chroma 0) added to a chroma-0 surface: a lit edge, an inner glow, a shimmer.
  - It marks one thing per view: what is focused, live or new.
  - It is drawn by the material in the renderer and cached with the surface. Only small elements animate it (a shimmer, a fade), so no full-window work is added per frame.
- **[new] A `signal` colour role, separate from the accent.**
  - Its only uses: what is live now (the working mark, recording, the "now" line, the head of a progress fill) and data marks (meters, dot strips, charts).
  - Never on surfaces, text, rows or the focus ring.
  - Default: white light, chroma 0. A theme may give it a hue; the owner's own theme would use their purple.
  - The board shows one signal hue per view in at least 80 pins, but it does not agree on which hue (green and teal, blue, and amber each recur), so no hue is "the board's" (#500, #42, #745, #718, #599).
- **[new] Data is brightness steps of one ink.** A meter or history strip uses three or four steps of white, or of the signal hue when the theme sets one (#718, #681).
- **[changes] The floating material: the Frost recipe changes, which the D84 rule implies.**
  - Today `Material::Frost` multiplies the backdrop's saturation by 1.3. That is a macOS vibrancy trait, and it lifts the wallpaper's colour into the panel.
  - Make it smoked: saturation 1.0; tint `surface.1` at 0.84 to 0.88 alpha, up from 0.72; blur 32 to 40 px; top rim 0.10, up from 0.
  - Glass, for menus and tooltips: tint from 0.5 to about 0.92, so menus read as solid.
  - Evidence: #192, #395, #666.

### Glow and lit edges [new]

- **Lit edge.**
  - A 1 px line along the top edge, white at 14 to 18 %, fading into the 6 to 8 % hairline by a third of the way down the sides.
  - On: the focused window, an open drawer or panel, a chosen tile.
  - Never on more than one window.
  - Evidence: #300, #299, #36, #125 (focus shown by the border).
- **Inner glow.**
  - A radial white of at most 10 % alpha, rising from the edge it belongs to.
  - Uses:
    - a dialog's question (top, #298);
    - the live module in a panel;
    - the working panel (left edge, #603);
    - a new notice, where it fades over 600 ms once the notice has been in view for 2 s or under the pointer (#288).
- **Wires and joins** (Dream Mode only). The brightest pixels are where an active wire meets its node: a flare 6 to 10 px wide (#599, #601).
- **Never:**
  - glow on text, except the shimmer;
  - two glows in one view;
  - hue in a glow, unless it is the signal role.
- Under Reduce Transparency and at tier T0, a glow becomes the lit edge alone.

### Type roles [changes DESIGN.md "Type", which lists families but no roles]

- **Cal Sans UI:** names, prose, controls, menu items, window titles. Sentence case, weights 400, 500 and 600.
- **Cal Sans:** display at 22 px and above: Settings page titles, About, the lock's greeting line, the login name.
- **Geist Mono, as a new system role:**
  - values that change: time, percent, durations, sizes, counts, versions;
  - keys inside keycaps;
  - section labels, word tags, metadata, logs and Debug.
  - Evidence: #280, #297, #718, #740, #54.
- **Section labels:** Geist Mono, 10 to 11 px, uppercase, tracking +6 to +8 %, `text.tertiary` (#280 "CONTROL", #408, #418).
- **Numerals:**
  - Tabular wherever a value changes.
  - Units set one step smaller and dimmer after the value: "76 %", "3 h 56 min", "1200 W" (#193, #224, #740).
  - Hero numerals (the lock's clock, a panel's big value) in Geist Mono at weight 300, 48 to 120 px (#385, #96, #562, #622). This needs a 300 weight, which the type scale does not have (400 to 600).
- **Caps:** only in mono labels and tags. Cal Sans is never set in capitals.
- **Fraunces:** only the lock greeting and the login name, if the owner agrees (section 8). Never in chrome (#463, #525, #518).
- **Caveat:** handwriting in Dream's annotations and the signature of F14.6.

### Corner families [new; extends the radii tokens]

- **Round, the shell's default.**
  - Panels and drawers `lg` (14). Menus `md` (10). Windows `window` (17).
  - Cards inside a panel are concentric: the outer radius minus the padding (#621, #596).
  - Pills for buttons, fields, segmented controls, tags and toasts. Circles for icon buttons. Keycaps `xs` (4).
- **Precise, for tools and data:**
  - 4 to 6 px with hairline frames.
  - Corner brackets only on data views: system details, Debug's readouts, Dream's inspector (#654, #740, #726).
- **Concave fillets, a new shape.**
  - Where a surface grows out of another, they meet with concave corners of radius `md`: the status drawer out of the bar, the board out of the dock row, a tab into its panel.
  - This is the board's most distinctive shape idea, and nothing on macOS has it (#401, #620, #289, #34 v2).
- **Superellipse:** app tiles only (D124).

### Hairlines and shadows [changes values]

- **Hairlines:**
  - 1 px white at 6 % on surfaces, as today.
  - 8 to 10 % on anything floating over the scene or over windows (#283, #227, #282).
  - A dashed hairline means "drop or draw here" (#64, #291).
  - Dotted leaders only in details readouts (#660).
- **Shadows on black.**
  - Use #134's recipe as the dark elevations: a 1 px ring at 4 %, then layers that double in offset and blur, from 4 % up to about 48 %.
  - Cap it at three layers per elevation to keep the cost of the blur, cached per size.
  - Windows on the desktop get no shadow, only the hairline and the lit edge for focus. Today's soft single shadow does nothing on near-black.

### Selection and focus

- **[kept] A highlighted row** uses `row_highlight`, and the text keeps its colour.
- **[new] The current item in a list of states or modes** (Wi-Fi networks, sound devices, a setting's choices) adds a 2 px lit bar at the leading edge (#280, #5).
- **[kept] The launcher's selected row stays filled with the accent.** The board has the inverted bar as an instrument pattern (#654, #632, #752, #149's white primary), so the owner's exception already matches the board.
- **[new] A chosen card, thumbnail or swatch** gets a 1.5 px ring at a 3 px offset (#297, #33).
- **[kept, specified] The focus ring:** 2 px, neutral, with a 2 px gap.
- **[new] Hover plates** only on icon buttons and tool pills, as a circle the size of the hit area (#301). The menubar stays without hover (DESIGN.md).

### State marks

- **[kept] No dot stands for a status.** The board's counter-examples are few and were pinned for something else.
- **[new] Word tag.**
  - Geist Mono caps, 10 px, in a 1 px hairline pill.
  - Filled with the danger, warning or success tone only when it is the alarm.
  - Examples: CHARGING, OFF, CONNECTED, QUIET, TILED, NEW (#745, #283, #288, #716).
- **[new] Working mark.**
  - The Pad: 2 × 2 keys lighting in turn, as the Pad cursor's progress state already does. It is set beside the word, with a slow shimmer across the word, about 1.4 s per sweep (#42, #305, #603).
  - Under Reduce Motion, the Pad stands with one key lit and there is no shimmer.
  - This replaces spinners everywhere.
- **[new] "New" is light, not a badge.**
  - The lit edge fades once seen (#288).
  - A count is a number in a mono capsule ("3"), never a red disc (#379, #445).
- **[new] Progress.**
  - A fill whose head is lit (#131).
  - A task with steps shows them on a path: solid for what is done, the current step lit, dashed for what comes (#501, #600).
- **[changes] A running app in the dock:** its tile's lower edge is lit (#41, #43), in place of the dash under it, which DESIGN.md's own rule counts as a pseudo-icon.

### Keyboard affordances [new]

- **Keycap:**
  - Each key of `format_keystroke_as`'s output (platform words, as DESIGN.md requires) sits in its own cap.
  - 1 px hairline, radius 4, Geist Mono 11 px, `text.tertiary`.
  - On the hovered or selected row the caps light to `text.primary` (#60, #282).
- **Menus:** keycaps at the right of each row, replacing "Ctrl+Alt+Left" printed as text (#60).
- **Tooltips:** name, then keycaps ("Files F") (#282, #5).
- **Panels and modes print their own key in their header.** The status drawer shows its key, Debug shows its key (#624, #40).
- **Transient surfaces** (launcher, board, status drawer, the notice log) end with one line of mono hints: "↵ open · Tab next · Esc close" (#256, #257, #54).
- **Sections and tabs show their number key:** 1 to 5 in the status drawer, the launcher's kinds (#522, #228).

### Density [kept, specified]

- Shell surfaces use the simple density (32 px rows, 13 px body).
- Instruments use the pro density (24 px rows, 12 px body): status details, Settings details, Debug, Dream's inspector.
- Spacing stays on 4, 8, 16 and 24. Bars and footers are 40 px high (#313).

---

## 4. What we have built, reviewed against it

### Menubar and the manta (menubar.png, app-menus.png, strip-3.png)

The most macOS-like piece. The strip itself is not the problem: real Linux bars are full-width strips of mono readouts (#562, #657), and so are instrument bars (#715, #693). The Mac part is what sits in it and how it opens.

- **Keep:**
  - The black full-width strip, and its press reaching the screen's edge.
  - No hover (DESIGN.md).
  - The manta at the left. It is a mark of Livspeil's own, as #56's orca disc and #722's pixel mark are of theirs.
  - The front app's name in bold, the app's menus, the centred workspace dots.
- **Adjust (small):**
  - The time becomes a mono tabular readout: "14:05" at full ink, with the date before it in dim Cal Sans UI ("Sat 26 Dec") (#622).
  - "Tiled" becomes a word tag, TILED (#745, #716).
  - Shortcuts in every menu become keycaps (#60).
  - Menus get the lit top edge, a 0.92 tint and #134's shadow.
- **Redesign (large):**
  - What opens from a status item grows out of the bar as a drawer joined by concave fillets, in place of a detached dropdown (#401, #620, #289).
  - Recommendation: app menus follow the same rule ("what opens from the bar grows from the bar"). Prototype it once with the status drawer before deciding.

### Dock and board (dock.png, dock-board.png)

- **Keep:**
  - One component set up twice (D123).
  - The clover on its white disc. It is the only light thing in the row, as a primary should be (#149, #296).
  - The raised tiles, the separator between kept and open apps, and the one row.
- **Adjust (small):**
  - The dash under a running app becomes light on the tile's lower edge (#41, #43).
  - Where the board meets the dock row, concave fillets (#289, #34 v2).
  - The board's grid sits in a slightly recessed well, with the tiles raised in it (#36's well, scaled up).
  - A mono caps label at the top: "ALL APPS · 10".
  - A hint line at the foot.
  - The board's large empty area under two rows of apps (dock-board.png) is where those labels and hints belong.
  - The dock's material moves from Frost to smoked (section 3).
- **Redesign (large, a later F14.2 round, outside D123's first deliverable):**
  - An app's open windows and recent files as a peek stack that rises from its tile on a press-and-hold or a key (#304, #236, #444).
  - This is the board's own answer to the dock menu, and it is a way out of the Mac dock that Apple does not have.

### Launcher (launcher-recent.png, prototype-launcher.html)

Its prototype says it was built from an extraction of Apple's Human Interface Guidelines and from "observed macOS" measures. The design sits close to Spotlight because it was built from Spotlight.

- **Keep:**
  - The large query, one click to open, typing to filter.
  - The selected row filled with the accent, the owner's exception, which the board supports (#654, #632).
  - Rows that do not react to hover.
- **Adjust (small):**
  - Each row says what the thing does: the app's description from its desktop file in place of a bare kind (#398).
  - The selected row shows "Open" with a ↵ keycap at its right.
  - A footer of mono hints.
  - Results grouped by kind under mono caps labels, with number keys for the kinds (#522, #379).
  - The panel narrower and its height fitted to its results.
- **Redesign (large):**
  - Verbs as results ("Lock", "Restart", "Dark mode", "Move window to 2"), so that the launcher is the system's keyboard front door, not only an app list (#103, #503, #54 "/ for commands").
  - Prototype this before building.

### App icons and tiles (D124)

- **Keep:**
  - The shell-drawn raised tile under every app, and logos at 60 %.
  - The Smoked Glass style. It is exactly #285, #7 and #31: a dark tile with one translucent object on it.
  - #322's documented keylines (a 1024 canvas, an 824 safe area, a 720 keyline square) agree with the 60 % rule's intent.
  - The tile is already on the direction. #36 is almost exactly it, with a recessed well added.
- **Adjust (small):**
  - The running state as a lit lower edge.
  - For Livspeil's own system apps (Terminal, Settings, Files), consider #36's recessed well, cut into the tile, as their sign.
- **Redesign:** none. One boundary, which belongs to D124's wording: files, folders and documents are drawn as objects with no tile (#515, #513, #317). The tile marks something you run.

### Windows and frames (frames.png, notice.png)

- **Keep:**
  - Chroma-0 frames, the title at the left, □ and × as plain glyphs and no traffic lights (#654 does exactly this).
  - The grey title when unfocused (#218).
  - The Boxicons bell for attention.
- **Adjust (small):**
  - Focus is shown by light, not by title weight alone. The focused frame gets the lit top edge and a 12 % hairline. Unfocused frames get a 6 % hairline, no lit edge and no shadow (#125: Plan 9 shows focus by the border alone; #300).
  - Content inset with concentric radii (#621).
- **Redesign (as a theme, not the default):**
  - The instrument frame: a ruler-tick title strip and corner brackets, with mono metadata in the frame (#726, #646).
  - Right for Debug's frames and a "studio" theme. Too loud for everyday windows.

### Menus (app-menus.png)

- **Keep:** the Mac behaviour rule entire, the separators, `row_highlight`.
- **Adjust (small):**
  - Keycaps.
  - The hovered row lights its caps (#60).
  - Tint 0.92 with the lit top edge.
  - In long menus such as Window, optional mono caps group labels.
- **Redesign:** only the opening shape, if the drawer rule extends to app menus (see Menubar).

### Toasts and notices (notice.png)

- **Keep:** the dark card, the Boxicons icon in a tile, two lines, the ×, and not taking the keyboard.
- **Adjust (small):**
  - Arrival lights its edge, and the light fades once seen (#288).
  - Its action shows its key.
  - Smoked material.
- **Redesign (large, F14.4):**
  - A notice about a thing appears at that thing first.
  - "Maximum number of windows in tiling mode reached" belongs at the TILED tag: the tag flashes, and a small drawer grows from it with the sentence (#745: state changes in place).
  - Device notices change the status item's own tag (CHARGING becomes LOW, with the warning tone).
  - Long tasks become a working pill: the mark, the word and progress (#42, #305, #131).
  - Toasts in the corner remain for what has no place: messages and app notifications.

### Workspaces strip (strip-3.png)

- **Keep:** the dots, which are position and not status (DESIGN.md), and the bell for attention.
- **Adjust (small):** TILED as a word tag. The current workspace's number in mono beside the dots when there are more than five (#560 "01 / 02").
- **Redesign (later, L2):** the overview, as a view that folds into its windows' cards and opens back (#482). See section 6.

### Cursors (assets/cursors: Pad and Smoked Glass, ink and chalk)

- **Pad** has a soft arrow with no tail. Each state is a mark on a small raised tile beside the arrow (copy is "+" on a dark tile). Waiting is the Pad, its four keys lighting in turn.
- **Smoked Glass** has the classic tailed arrow in smoked glass, with each state set in a glass disc.
- **Keep both editions** (ink and chalk), named for the cursor and not for the scheme. They answer the board's two polarities: #453 is a dark arrow with a white edge, and #401 and #620 are a white arrow with a dark edge.
- **Recommendation: Pad is the default.** It is the closest thing to the board that Livspeil has drawn:
  - a tailless arrow (#132, #406, #360);
  - a state mark beside the arrow rather than replacing it (#278's arrow with a small satellite circle);
  - a working state that is an LED-like grid lighting in turn (#42, #305);
  - its own mark, the Pad.

  Smoked Glass is the alternative style. Its tailed silhouette is the macOS and Windows arrow, in a beautiful material.

- **Adjust (small):** Pad's pointing hand is the classic cartoon hand, the one place where Pad looks like everyone else. Redraw it in Pad's soft, tailless language, with rounder fingers and no inner lines.
- **Later:**
  - A drag cursor that says what it carries, "+3" or the kind's icon, on Pad's tile (#311).
  - A ring-shaped precision cursor for Dream's canvas and colour picking (#637, #642).
  - Name flags for other people's cursors, if Dream becomes shared (#406, #390).

---

## 5. What comes next, shaped by it

### Status and controls (F14.3)

**The open choice.** The prototype offers "one panel" and "a menu each". Recommendation: **one drawer, entered by item**.

- The status glyphs stay separate targets in the bar.
- Pressing one opens the same drawer at that item's module or page. Pressing the cluster's empty space, or the key, opens it at the top.
- This keeps "a menu each"'s precision (the press lands where you meant) and "one panel"'s single surface: one keyboard model, keys 1 to 5 for the modules, and room for readouts.
- Evidence: #450 and #560 are one surface; #381 and #401 open from the item.

**The experience.**

- A press on the Wi-Fi glyph grows the drawer out of the bar under it, with concave fillets, already at the Wi-Fi page.
- Esc goes back to the top, and Esc again closes.
- The volume and brightness keys show the level as a small drawer under their own item: one fill bar with the value inside. That is the "near the item" choice, which the board supports (#401) over a centred bubble.

**The components and their look.**

- **The drawer:** smoked material, `lg` corners below, concave fillets into the bar, the lit top edge, and a header with the mono caps label STATUS and its keycap.
- **Wi-Fi and Bluetooth tiles:** the round glyph, the name in Cal Sans UI, and the state as a word tag (CONNECTED, OFF, "2 DEVICES"). They are round-family cards, concentric with the drawer (today's prototype, with tags in place of grey sublines).
- **Sound and Display:** a fill bar 32 px high with the glyph at its start and the value in mono inside the fill, "72 %" (#33). There is no knob: the fill's edge is the knob (#450, #132's gap knob).
- **Battery:**
  - A readout row: a tick meter of 20 ticks (#5), then "76 %" and "3 h 56 min" in mono, and a word tag CHARGING or ON BATTERY.
  - In its page, the last 24 hours as a dot strip in steps of white (#718).
- **Pages:**
  - Network lists use the 2 px lit bar for the joined network (#280), with a lock glyph and Boxicons strength glyphs (#281).
  - A "Details" section shows readouts with dotted leaders: "IP .... 192.168.1.4" and "Band .... 5 GHz" (#660).
  - The pages end with the hint line.
- **Bar glyphs:** Boxicons, and the battery drawn to show its level, as in the prototype. Its percentage, when shown, is a mono readout.

### Notifications (F14.4)

**The experience.**

- A notice comes as a toast at the top right, under the bar, with its edge lit; the light fades once seen.
- Notices from one app stack as a fanned pile with a count capsule (#444, #236). They do not pile into a column.
- Everything kept goes to **the log**: a drawer grown from the time readout. It lists notices on a time axis with mono timestamps under each line (#717), a NOW line at the top (#500) and groups by app. The keyboard walks it.
- Do Not Disturb is a mode shown as the word tag QUIET beside the time (#622's "Rest" pill), set from the log's header or by its key.
- Device and system notices go to their place first (section 4, Toasts).

**The components.**

- The toast: an icon tile, a title, a body, one action with its keycap and an ×.
- The stack.
- The log row: a time line in mono under the text.
- The QUIET tag.
- The working pill.
- Release-candidate notices (D108) get a generated texture band per version, as #308 does. The release's version string can seed it, so every candidate looks its own.

### Settings (F14.5)

**The experience.**

- A window with a left list of sections, each with its number and key (#560's big index numerals, #522).
- A search field with a keycap.
- Pages of rows with the label at the left and the control at the right (#186, #192). Help under the label in mono, `text.tertiary` (#297).
- Settings that are not set fade to "Add…" or "Default" (#186).
- A live preview where it helps (#57, #297 theme cards).

**The components.**

- Theme cards as mini mockups, the chosen one with a ring at a 3 px offset (#297, #33).
- Segmented controls, and a stepper pill: − value + (#149).
- Fill sliders with the value inside.
- Motion as three named kinds, Instant, Ease and Spring, with a curve preview (#137). This matches D103 and D106: Instant is Reduce Motion's look, and Spring is there for those who choose it.

Settings uses the precise corner family and the pro density.

### Lock and login (F14.6)

**The experience.**

- **Lock.** The scene stays behind, darkened.
  - A huge light clock in Geist Mono 300, possibly partly behind a layer of the scene when the scene has depth (#385).
  - The date small above it.
  - One underlined password line with an arrow (#292). Nothing else in the middle.
  - Typing goes straight into the line.
- **Unlock.** A lit opening widens from the password line into the desktop (#532's keyhole). Under Reduce Motion, a crossfade.
- **Login.**
  - The same layout, with the user's picture and name; the name in Fraunces if the owner agrees.
  - The optional hand-drawn signature the plan already describes is shown on a dark card with a light rim (#299, #300, #64). The owner pinned exactly this: three signature cards.
  - Users switch with ← and →.
- **Log out, restart and power off** from the manta's menu: a hold on the row or the key for 1 s does it, with a fill sweeping the row (#221 "Hold SPACEBAR"). This replaces the macOS 60-second dialog.

**The components.** The hero clock, the underline field, the signature card, the user card (a mark in a disc with a light primary pill, #56), and the hold-to-act row.

### Dream Mode's node canvas (L3)

**The experience.** It follows the canvas convention the board shows again and again (#390, #407, #680):

- tools in a floating pill at the bottom centre, the active tool filled;
- zoom at the bottom right;
- stats in tiny mono in the corners;
- a ring at the pointer for quick tools, each with its key, opened by a key (#346, #40).

**The look.**

- A black canvas with a 1 px dot grid at a 16 to 24 px pitch.
- Nodes are lit-black cards: a 1 px hairline and a tiny header (glyph, title, and the kind in grey at the right) (#390, #406).
- Ports are coloured by type, as D84 allows.
- Wires are thin grey. When a wire is selected or live, it is the brightest thing on screen and flares where it meets the node (#599, #601), with its payload as a small pill on the wire ("1 item").
- A straight patch-bay routing option for dense graphs (#749).
- History as a scrubbable timeline (#668).

### Wallpapers (the Scene, L5)

**Policy.**

- The default scene stays chroma 0 (D84 names the desktop), but it is alive: black, with white light rising from one edge and a film grain (#610 in white, #489, #495). Optionally, a slow white particle form (#698, #713, #708), still under Reduce Motion.
- Livspeil ships a set the owner can choose from, in three families:
  - point-cloud places in one hue (#705, #676, #707);
  - painted and photographed landscapes (#385, #428, #484);
  - dithered and two-tone (#548, #621).
- The chrome is tuned against all three. If it holds on the brightest landscape, it holds everywhere.

---

## 6. Experience and ergonomics

- **Keyboard first, shown on the surface.**
  - Keycaps in menus and tooltips, keys in panel headers, number keys on sections, a hint line at the foot of every transient surface (#60, #282, #5, #256, #522, #624).
  - Replaces: shortcuts printed as text in menus only, and tooltips without keys.
- **Things appear where you are.**
  - Drawers grow from the bar item (#401, #620).
  - Level feedback appears under the key's own item.
  - A small toolbar at the selection in Dream and in Livspeil's own apps (#527, #402, #454).
  - A ring at the pointer for tools (#346, #334).
  - Notices appear at the thing they concern (#745).
  - Replaces: detached dropdowns and corner toasts for everything.
- **Stacks.**
  - A group shows its top items fanned, so you see what is inside before you open it: an app's windows from the dock, a notice group, a folder (#236, #444, #304, #442).
  - Replaces: flat window lists in menus.
- **Overview motion.**
  - The live workspace folds into a row of its windows' cards, with the workspaces' names under them, and opens back in reverse. The cards arrive staggered, about 40 ms apart (#482).
  - Neighbouring workspaces stay visible at low contrast around the focused one (#740), which is spatial memory for free.
  - Replaces: an overview that would be a separate screen. It also fits D95's single Stage.
- **Working and progress.**
  - A word, the Pad mark and a shimmer, all in one pill (#42, #305, #603).
  - A fill with a lit head (#131).
  - Steps on a path (#501, #600).
  - The state changing in place, on the thing (#745).
  - Replaces: spinners and "please wait" toasts.
- **How things open and close.**
  - Grown from their trigger: about 180 ms, timed, no overshoot.
  - Dialogs lift while what is behind dims and blurs slightly (#448, #296, #337).
  - Closed things fade toward their trigger. What moves elsewhere still leaves toward where it goes (DESIGN.md).
  - Hold to act for ceremonial actions such as log out or restart (#221).
- **Motion timing character.**
  - Feedback: 100 to 180 ms. Reveals: 180 to 240 ms.
  - The new-notice light fades over 600 ms. Traces decay in about 500 ms (#626).
  - Shimmers sweep in about 1.4 s. Ambient loops take 10 to 30 s (#647, #661, #708).
  - Nothing bounces (D103), and every motion continues from where it is when interrupted (D106).
  - Under Reduce Motion, only fades remain, and ambient motion stops at its first frame.

---

## 7. Components catalogue

"Exists" means a type of that name is in `docs/api/livspeil-ui-widgets.md` today.

### Controls

- **Button** (exists): pill. The primary is the only light fill on a surface (#149, #296).
- **IconButton** (exists): a circle, with a hover plate the size of the hit area (#301). Its tooltip carries keycaps.
- **Toggle** (exists): a dark track, the knob grey when off and `on_color` when on (#33).
- **Slider** (exists): restyle as the fill bar, with the value inside the fill, the glyph at the start and no knob (#33, #450, #132).
- **SegmentedControl** (exists): an inset track with a raised chosen segment (#34 v1, #400, #137).
- **Stepper pill** (new): − value + in one pill, the value in mono (#149, #597). NumberField and Scrub exist, but not this shape.
- **Select, TextField, NumberField, Checkbox, Radio** (exist). Fields fill one step lighter, with no border (#186, #191).
- **Underline field** (new): one line with an arrow, for the lock (#292).
- **Hold-to-act row** (new): a fill sweeps the row while the key or press is held (#221).

### Labels and marks

- **Keycap** (new): a 1 px cap at radius 4, mono 11 px, platform words, lit with its row (#60, #282).
- **Hint line** (new): mono keys and words at the foot of a transient surface (#256, #54).
- **Section label** (new; Label exists): mono caps, tracked, tertiary (#280).
- **Word tag** (new): mono caps in a hairline pill, filled only for an alarm (#745, #283).
- **Count capsule** (new): a number in a mono capsule, never a red disc (#379, #445).
- **Working mark** (new): the Pad's keys lighting in turn, sharing frames with the Pad cursor's progress (#42, #305).
- **Shimmer text** (new): a light sweep across a word while work runs (#42, #603).

### Readouts and meters

- **Readout** (new): label and value, the value in mono and the unit dimmed, with an optional dotted leader (#660, #718, #193).
- **Hero numeral** (new): Geist Mono 300 at display size (#385, #622, #740).
- **Fill meter** (new; part of the Slider restyle): a fill with its value inside (#33).
- **Tick meter** (new): 10 to 20 discrete ticks (#5).
- **Dot strip** (new): history as cells in brightness steps (#718, #681).
- **Progress fill** (new): a fill with a lit head (#131).
- **Step path** (new): solid, lit and dashed steps (#501, #600).

### Surfaces

- **Panel** (exists, with Solid and Frost materials): Frost becomes smoked (section 3). Panel gains the lit-edge and inner-glow options.
- **Drawer** (new; Popover exists): grows from its anchor with concave fillets, keeps its anchor's colour and carries its own key in its header (#401, #620, #289).
- **Card** (new): a hairline card inside a panel, concentric radius, with an optional mono caps header tab breaking its top edge (#718).
- **Module** (new): a card with a section label, a big value, a control and a page behind it. This is the status drawer's unit (#560, #450).
- **Dialog** (exists): equal pills, and an inner glow above the question (#298).
- **Toast and Toasts** (exist): lit arrival edge, keycap on the action, stack grouping (#288, #444).
- **Log list** (new): rows with a mono time line under each and a NOW line (#717, #500).
- **Stack** (new): two or three fanned previews behind the top one, with a count (#444, #236).

### Lists and menus

- **Menu, MenuBar, ContextMenu** (exist): keycaps and the lit edge.
- **Row with a lit bar** (new state for list rows): a 2 px leading bar for the current state (#280).
- **SearchList, Picker, VirtualList** (exist): rows with a description line, grouped by kind with section labels (#398).
- **Theme card** (new): a mini mockup with a selection ring (#297, #33).

### Shell and tools

- **DockView** (exists), and **app_tile** and **flat_tile** (exist): the lit lower edge for running, concave joins to the board.
- **Titlebar** (exists): the lit edge on focus, hairline weights.
- **Tooltip** (exists): add keycaps. Today it takes only text.
- **NodeCanvas** (exists): lit wire joins, wire labels, corner stats.
- **Tool pill** (new): a floating bottom-centre bar with the active tool filled (#680, #407).
- **Radial ring** (new): tools around the pointer with key letters, opened by a key (#346, #40).
- **Context toolbar** (new): a small pill attached to the selection (#527, #454).

---

## 8. Decisions for the owner

1. **May anything in the chrome have a hue that is not danger, warning or success?**
   - Options:
     - (a) no; live state is white light only;
     - (b) a `signal` role used only for live state and data, white by default, a hue in the owner's theme;
     - (c) a default signal hue, such as amber.
   - Recommendation: **(b)**. The board rations colour strictly, one hue per view and only for what is live, but it does not agree on a hue. The owner's own rule (D84) made defaults colourless, while the owner's theme keeps their purple. (b) gives the board's "live = lit" without breaking D84, and their purple becomes their signal.

2. **Translucency over the scene.**
   - Options:
     - (a) everything opaque;
     - (b) smoked glass only for shell surfaces that float on the scene (dock and board, launcher, status drawer, toasts), with saturation at 1.0 and the tint near opaque, and windows, menus and tools opaque;
     - (c) frosted glass as today, with saturation boosted.
   - Recommendation: **(b)**. The board's glass is smoked and nearly opaque (#192, #395, #666). Its bright frosted glass belongs to a few app screens over photos (#439, #447). The 1.3 saturation boost is the most macOS-like value in the theme.

3. **The menubar's shape.**
   - Options:
     - (a) the full-width strip, made Livspeil's by drawers grown from it, mono readouts and word tags;
     - (b) a floating centred island with the manta in the middle (#517);
     - (c) status built into a frame (#622);
     - (d) no top bar, with a corner tray (#381).
   - Recommendation: **(a)**. A press reaching the screen's edge is the best target a desktop has. Drawers need a bar to grow from. Linux bars are strips already (#562, #657). (b) is pretty but costs the edge and the app menus.

4. **Status and controls: one panel, or a menu each?**
   - Options:
     - (a) one panel from one button;
     - (b) a menu each;
     - (c) one drawer, entered by item: each glyph opens the same drawer at its own module.
   - Recommendation: **(c)**. It keeps each target's precision and one keyboard model, and it leaves room for readouts and history.

5. **Should the app menus grow from the bar too?**
   - Options:
     - (a) only status drawers grow;
     - (b) every menu from the bar grows, with concave fillets.
   - Recommendation: **(b)**, after seeing it in the status prototype. One rule, "what opens from the bar grows from the bar", is what makes the bar Livspeil's, and it changes the look, not the Mac behaviour the owner asked for.

6. **Tiles under icons.**
   - Options:
     - (a) under every app icon, files and documents as objects with no tile;
     - (b) tiles under everything, files included;
     - (c) no tiles.
   - Recommendation: **(a)**. D124 as it stands, with its boundary written down. The board's file and folder pins are tileless objects (#515, #317, #513).

7. **Does Geist Mono get a system role?**
   - Options:
     - (a) yes, for values, keys, labels, tags, time and logs;
     - (b) values only;
     - (c) no.
   - Recommendation: **(a)**. It is the single change that most makes the shell read as Livspeil and not macOS (#280, #297, #740, #718). It costs nothing: the font is already compiled in (D99).

8. **Wallpaper policy.**
   - Options:
     - (a) the default scene chroma 0 but alive (black, white edge light, grain), and a shipped set of coloured places to choose from;
     - (b) a coloured picture by default;
     - (c) flat black.
   - Recommendation: **(a)**. It keeps D84, which names the desktop, and still makes the first boot look like a place (#610, #489).

9. **The default cursor.**
   - Options: (a) Pad; (b) Smoked Glass.
   - Recommendation: **(a) Pad**, with its pointing hand redrawn. It is the most Livspeil-only thing drawn so far, and it shares the working mark with the shell.

10. **Fraunces in the system.**
    - Options:
      - (a) only for the lock greeting and the login name;
      - (b) nowhere in the system.
    - Recommendation: **(a)**. The board puts its serifs in personal moments (#463, #525, #518). Two places are enough to make the lock feel personal, without a third voice in the chrome.

---

## 9. Order of work

Each step names its plan id. Step 1 is a refactor slice ("refactor before feature"), because F14.3 builds on it.

1. **Adjust first: cheap, with high effect (L1, F14.1, F14.2, L2; one candidate)**
   - Materials:
     - Frost becomes smoked: saturation 1.0, tint 0.84 to 0.88, blur 32 to 40, rim 0.10.
     - Glass for menus: tint about 0.92.
     - Floating hairlines: 8 to 10 %.
     - Dark elevations from #134's doubling, capped at three layers.
     - All theme values, so goldens and a look at them suffice.
   - The lit top edge on the focused window and on floating panels: a material option in the renderer, cached.
   - Mono readouts: the menubar's time, and TILED as a word tag (F14.1).
   - The **Keycap** component, used in menus and in **Tooltip** (L1, F14.1).
   - The dock's running mark becomes light on the tile's lower edge (F14.2).
   - Launcher rows: descriptions, the ↵ keycap on the selected row, the hint line, a fitted height (L2).

2. **Prototype before building, in the existing HTML prototypes, which the owner reviews once**
   - Status and controls (F14.3) in `prototype-status.html`:
     - the drawer grown from the bar with concave fillets;
     - entry by item;
     - modules with fill meters, readouts and word tags;
     - the battery tick meter and dot strip;
     - the working mark;
     - number keys and the hint line;
     - app menus growing from the bar, for decision 5.
   - Notifications (F14.4): the toast with its lit arrival, the stack, the log from the time readout, the QUIET mode, and a notice shown at its place. Possibly in the same prototype file, since they share the bar.
   - Lock and login (F14.6): the hero clock, the underline field, the keyhole unlock, the signature card, hold to act.

3. **Build, in the plan's order**
   - F14.3 Status and controls, with its kit components: Drawer, Module, Readout, Word tag, Fill meter, Tick meter, Dot strip, Working mark, Shimmer text, Hint line.
   - F14.4 Notifications: Log list, Stack, Count capsule, Progress fill, Step path.
   - F14.6 Lock and login: Hero numeral, Underline field, Hold-to-act row.
   - F14.5 Settings: Theme card, Stepper pill, the precise corner family, the motion kinds (#137).

4. **Redesign later, each in its own area**
   - F14.2's later round: stacks rising from dock tiles.
   - L2: launcher verbs, and the folding overview of workspaces (#482).
   - L3 Dream Mode: lit wire joins and wire labels on `NodeCanvas`, the tool pill, the radial ring, the history timeline.
   - L5 the Scene: the default living black scene and the shipped wallpaper set.
   - Cursors: Pad as default, its hand redrawn in the cursor project, then drag payloads and the precision ring.

5. **Record the direction once it is approved**
   - Fold the approved rules into DESIGN.md: colour roles, light, type roles, corner families, keyboard affordances and state marks.
   - The owner's choices become numbered decisions in `docs/decisions/README.md`.
   - No new document.

---

## 10. Reference pins

### Lit black: light as the ornament

- #36: a graphite tile with a bevel rim and a carved well; Livspeil's tile at its best.
- #298: a confirm dialog lit by a lamp inside, with two equal pills.
- #288: one card whose border glows white, the "new" that fades once seen.
- #603: a panel lit along one edge, and a shimmer across "Thinking…".
- #590: white glowing bars with ghost tracks on pure black, and one orange stop.
- #43: the recipe for light rising from a tile's edge, in four inner shadows.
- #134: the dark shadow recipe: a 1 px ring, then doubling layers.

### Instrument voice

- #740: a full chroma-0 white-line dashboard. No hue, and still rich.
- #718: a hairline card, a header tab, mono values and a dot-matrix history.
- #660: status as label, dotted leader and value; the details page.
- #280: a status panel with a mono caps header, named states and a lit bar on the current one.
- #562: a real monochrome Linux desktop of grey tiles and mono readouts.
- #654: precise flat tools, an inverted selection bar and thin "—" and "×".

### Keys shown

- #60: menu rows with key caps that light with the hovered row.
- #282: tooltips with keycaps.
- #346: a radial tool ring that labels every tool with its key.
- #256: a mono menu that prints its keys, and "Press space to close".
- #5: a rail that opens to a panel, "Files F" tooltips and a tick meter.

### State and working

- #42: "Thinking" with an LED matrix and a shimmer.
- #305: working pills, each a glyph and a word.
- #745: one screen in two states; status as a word tag, alerts in place.
- #501: steps on a path: done, here, to come.

### Growing from where you are

- #401: a status item grows a drawer out of the bar with concave fillets.
- #289: a bar fused into the page with inverse corners.
- #450: a control centre of round toggles, fill sliders and one tile to a deeper page.

### Objects, stacks and the board

- #285: a black tile holding a milky glass object; the Smoked Glass icon style.
- #61: a set made coherent by its tiles: dark glass tiles and saturated ones.
- #515: a widget of objects first and verbs second; files as objects with no tile.
- #444: collections as fanned stacks showing what is inside.
- #304: a dock split by meaning, with a stack of content rising above it.

### Windows and the scene

- #125: Plan 9: windows with no title bar, focus shown by the border.
- #192: a near-opaque dark inspector over a colourful field: smoked, not frosted.
- #482: a full view folds into its cards and opens back.
- #610: a black wallpaper with light rising from one edge.
- #705: a point-cloud place in one hue, with one meaningful second colour.

### Lock, login and Dream

- #385: a huge thin clock in the landscape, and personal counters set as type.
- #292: the whole login as one underlined line and an arrow.
- #532: a keyhole of light: the unlock.
- #299: a signature card, with a light pill and a dark pill; F14.6's signature.
- #599: wires that flare where they meet a node, with labels on the wires.
