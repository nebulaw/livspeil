<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# Desktop test plan

Every case of the desktop (`specs/desk.md`): what a person
or a program does, and what must happen. Each case has an id. Cases A to K,
N, T01 to T23 and Z are automated; the test of a case starts with its id
(`a03_…`, `j12_…`). Section M is for the owner, in a real window, because
it is about how it feels.

Run all automated cases:

```sh
cargo test -p livspeil-desk -p livspeil-live
cargo test -p livspeil-floor --test server     # N, Linux only
cargo test -p livspeil-gpu-interop --test target -p livspeil-live --test session   # T, Linux
cargo test -p livspeil-floor --lib session      # T10 to T18
PROPTEST_CASES=20000 cargo test -p livspeil-desk --test invariants   # a deeper random search
```

| Where                                      | What                     |
| ------------------------------------------ | ------------------------ |
| `crates/livspeil-desk/tests/clients.rs`    | A, B, C                  |
| `crates/livspeil-desk/tests/placing.rs`    | D, E, F                  |
| `crates/livspeil-desk/tests/tiling.rs`     | G, H                     |
| `crates/livspeil-desk/tests/minimizing.rs` | Y                        |
| `crates/livspeil-desk/tests/rules.rs`      | I                        |
| `crates/livspeil-desk/tests/invariants.rs` | Z                        |
| `crates/livspeil-shell-messages`, `crates/livspeil-live/src/live/shell` | Q |
| `crates/livspeil-live/tests/app.rs`        | J (the window, headless) |
| `crates/livspeil-live/tests/goldens.rs`    | J50, K10 (pictures)      |
| `crates/livspeil-live/tests/launcher.rs`   | K01 to K09, K27 to K33 (the launcher, and who has the keyboard) |
| `crates/livspeil-apps`, `crates/livspeil-shell/src/launcher`, `board`, `dock`, `crates/livspeil-state-file` (unit tests) | K20 to K26 (desktop entries, matching, recents), K34 to K49, K51 to K54 |
| `crates/livspeil-floor/tests/server.rs`    | N01 to N16, N40 to N47, N50 to N73, N189, N191, N194 to N196, N203, N204, N209, N210, N214, N220, N221, N223, N224, N227 (the Floor; N56 to N62, N64, N189, N191, N195, N196, N203 and N204 skipped without render node 226:128 or syncobj eventfd) |
| `crates/livspeil-floor/tests/app_menu.rs`  | N256, N257 (where a window's menus are) |
| `crates/livspeil-floor/tests/pointer_surfaces.rs` | N258 to N264 (which surface of a window has the pointer) |
| `crates/livspeil-live/tests/app_menus.rs`  | J97 to J100 (the menus of apps in the menubar) |
| `crates/livspeil-app-menus`                | V (the service of the menus of apps, on a bus of its own) |
| `crates/livspeil-ui-widgets/tests/menu_changes.rs` | V20 to V24, V29 to V32 (menus that change while they are open) |
| `crates/livspeil-floor/tests/pictures.rs`  | N140 to N149, N151, N153 to N155 (what clients are charged for shared-memory pictures) |
| `crates/livspeil-live/tests/nested.rs`     | N20 to N39, N74 to N77, N232, N252 to N255 (nested Live; N36, N37 and N39 on this machine's GPU) |
| `crates/livspeil-live/tests/nested.rs` (`x01_`) | X01 (XWayland; skipped without the Xwayland binary) |
| `crates/livspeil-ui-host-winit/src/input.rs`, `platform.rs`, `crates/livspeil-ui-core/src/grab.rs` (unit tests) | The pointer grab of N3: raw motion only while held, the end on focus loss, the grab modes |
| `crates/livspeil-gpu-interop/tests/target.rs` | T01 to T04 (render targets, on this machine's GPU) |
| `crates/livspeil-floor/src/session/`       | T10 to T18 (the session's choices and flips; T18 reads this machine's GPUs) |
| `crates/livspeil-live/tests/session.rs`    | T20 to T23 (Live draws into scanout buffers, on this machine's GPU) |
| `crates/livspeil-live/tests/stop.rs`       | N231 (told to stop by a signal) |

The area in the tests is 1200 by 800, so tiles lie inside
(8, 8, 1184, 784) with 8 px gaps.

## A. Starting and the screen

| Id  | Situation                                                     | Expected                                                                            |
| --- | ------------------------------------------------------------- | ----------------------------------------------------------------------------------- |
| A01 | The desktop starts                                            | One floating workspace; layers background, windows, shell, overlay; nothing focused |
| A02 | The first app opens a 600×400 window                          | Centred, focused, floating                                                          |
| A03 | The screen gets smaller (a window resized, a monitor changed) | Floating windows stay reachable, filled ones fill the new area, tiles lay out again |
| A04 | The backend reports a screen of no size, NaN or infinity      | Refused; the area stays                                                             |
| A05 | An app asks for 10×10 or 9000×9000                            | 200×120 (the smallest), or the whole area                                           |

## B. Opening windows

| Id  | Situation                                                     | Expected                                                                       |
| --- | ------------------------------------------------------------- | ------------------------------------------------------------------------------ |
| B01 | You open a terminal, then an editor                           | Each takes the focus as it opens                                               |
| B02 | A chat app opens a window by itself while you type            | It asks for attention and does not take the focus; with nothing focused it may |
| B03 | Two windows of the same size open                             | The second is 28 px down and right of the first                                |
| B04 | An app you started opens a second window later                | It asks for attention, never takes the focus                                   |
| B05 | An app asks for a window of NaN, 0, negative or infinite size | Refused, nothing is made, nothing journaled                                    |
| B06 | A title or app id of 257 bytes                                | Refused; 256 is fine                                                           |
| B07 | An app opens a 65th window                                    | Refused                                                                        |
| B08 | A 257th app connects                                          | Refused                                                                        |
| B09 | A window opens on a tiled workspace                           | It is a tile                                                                   |
| B10 | A title or app id with line breaks, tabs, escape and other control characters | Each run of them is one space: "Bank\r\nlogin" reads "Bank login" |
| B11 | A title with bidi overrides or isolates (U+202A to U+202E, U+2066 to U+2069), to read backwards | They are dropped; other text (Georgian too) is kept as it is |
| B12 | 256 bytes of line breaks; 257 bytes that would clean to less   | An empty title; refused (the limit counts the text as sent)                    |
| B13 | Spaces or controls at either end                              | Trimmed                                                                        |
| B14 | A window opens on a tiled workspace whose tiles have no room  | Refused (`TilesFull`), nothing is made, nothing journaled, no events            |
| B15 | A client that hosts several apps (XWayland): the backend says two apps started behind it, then 100 more | Each of the first two apps' windows takes the focus, the next asks for attention; at most 8 grants pile up; an unknown client is refused |

## C. Apps that misbehave

| Id  | Situation                                                                                                      | Expected                                                                                                      |
| --- | -------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------- |
| C01 | An app tries to retitle, resize, mark or close another app's window (for example to make it read "Bank login") | Refused (`NotOwner`); the window is unchanged                                                                 |
| C02 | An app uses the handle of a window that closed after a new window took its slot                                | Refused; the new window has a different handle                                                                |
| C03 | An app quits or crashes                                                                                        | Its windows go, the focus moves to the front window, its handle is refused after                              |
| C04 | An app asks for attention again and again                                                                      | Its window is marked; the focus never moves                                                                   |
| C05 | An app retitles its window 10,000 times at once                                                                | At most one change event per window per batch                                                                 |
| C06 | 3,000 changes in a session                                                                                     | The journal keeps the last 1,024                                                                              |
| C07 | You close a window                                                                                             | Only its app is asked; the window stays, marked closing, until the app answers                                |
| C08 | You force a window closed                                                                                      | It goes without asking                                                                                        |
| C09 | An app asks for a size: floating, filled, tiled                                                                | Floating: fitted and kept reachable. Filled: kept for when it is restored. Tiled: ignored, the layout decides |
| C10 | A command that is refused                                                                                      | Nothing changes, nothing is journaled, no events                                                              |
| C11 | An app retitles its window, or changes its app id, to text with line breaks and a bidi override               | Cleaned as when it opened (B10, B11, B13)                                                                      |

## D. Focus and the stack

| Id  | Situation                                                            | Expected                                                                  |
| --- | -------------------------------------------------------------------- | ------------------------------------------------------------------------- |
| D01 | You focus a window behind another                                    | It comes to the front                                                     |
| D02 | You close the focused window, then the others                        | The front window takes the focus each time; at the end nothing is focused |
| D03 | mod+arrow with one window straight ahead and a nearer one at a slant | The one straight ahead                                                    |
| D04 | mod+arrow towards nothing                                            | The focus stays                                                           |
| D05 | Apps open windows by themselves and you close the focused one        | The front window takes the focus; shown windows are never left without it |
| D06 | mod+Tab three times with three windows                               | Each comes forward in turn                                                |
| D07 | mod+Shift+Tab                                                        | The focused window goes to the back; the new front one takes the focus    |
| D08 | mod+Tab with one window                                              | Nothing changes                                                           |
| D09 | You focus a window that asked for attention                          | The mark goes                                                             |

## E. Moving floating windows

| Id  | Situation                                                   | Expected                                                     |
| --- | ----------------------------------------------------------- | ------------------------------------------------------------ |
| E01 | You drag a window far off any edge                          | 64 px stay on the screen sideways; the title bar stays on it |
| E02 | Moving a filled or a tiled window; moving to NaN            | Refused (`Filled`, `Tiled`, invalid)                         |
| E03 | The preview of a move                                       | Is exactly where the move ends                               |
| E04 | Resized smaller than the smallest or larger than the screen | 200×120 at least, the area at most                           |
| E05 | mod+Shift+arrows                                            | 64 px each, stopping at the edge                             |
| E06 | You resize a filled window                                  | It floats at the new size                                    |
| E07 | The resize keys on a floating window, each edge, grow and shrink | That edge moves; the other stays, also when the smallest size or the area stops it; the title bar stays reachable |
| E08 | The resize keys on a filled window; by NaN                  | Refused (`Filled`, invalid)                                  |

## F. Filling and arrangements

| Id  | Situation                                | Expected                                     |
| --- | ---------------------------------------- | -------------------------------------------- |
| F01 | Fill, then restore                       | The area; then back where it was             |
| F02 | Arrange clicked twice                    | Where it was                                 |
| F03 | Filling a window behind another          | It comes to the front                        |
| F04 | Left and right halves, the four quarters | Exact rectangles with 8 px gaps              |
| F05 | Centre                                   | Its size, in the middle                      |
| F06 | Centre on a filled window                | Its size before filling, floating            |
| F07 | Arranging a tile                         | It floats there and the other tiles close up |
| F08 | Fill a tile, then restore                | It returns to its tile                       |
| F09 | The focused window's app asks for fullscreen, asks again, then leaves (output with a 20 px bar) | It covers the output, bar included, in front, focused, and takes the pointer there; asking again changes nothing; it returns where it floated |
| F10 | A window without the focus asks for fullscreen; one not fullscreen asks to leave | Refused (`NotFocused`), nothing changes; leaving changes nothing and says nothing |
| F11 | A tile goes fullscreen, then back                 | Its tile stays (empty), the other tile stays put; it returns to its tile |
| F12 | A filled window goes fullscreen (mod+Shift+F), back, then restored | Back to filling the area; restore returns it where it floated |
| F13 | One fullscreen; a background app opens a window; the person focuses another; one the person starts; cycling back | The background window opens behind it without the focus; each of the others ends fullscreen |
| F14 | Two windows fullscreen in turn; a third on another workspace; back to the first workspace | Only the second stays fullscreen; one per workspace; back, the fullscreen one has the focus |
| F15 | Move, place, arrange, resize, nudge, fill, toggle fill and float a fullscreen window; restore it; send one to another workspace | Each refused (`Fullscreen`) and nothing moves; restore ends fullscreen; sent away it floats |
| F16 | The area shrinks, then the output grows; an output that is not valid | It stays over the output, then covers the new one; refused (invalid) |

## G. Tiling

| Id  | Situation                                                         | Expected                                                    |
| --- | ----------------------------------------------------------------- | ----------------------------------------------------------- |
| G01 | One window, mod+L                                                 | It fills the area inside the gaps                           |
| G02 | Two windows on a wide screen                                      | Side by side, 588 px each                                   |
| G03 | A third window with the right one focused                         | Both tiles are as large; the right one, focused last, splits top and bottom |
| G04 | You close a tile                                                  | Its neighbour takes the space back                          |
| G05 | Swap                                                              | Two tiles trade places                                      |
| G06 | mod+Shift+arrow on a tile                                         | It trades with the tile that way; towards nothing, nothing  |
| G07 | A tile that never floated: mod+V, then again | It floats at 80% where it was, in front; then it tiles back |
| G08 | You drag a tile's inner edge                                      | The split moves, the neighbour resizes                      |
| G09 | You drag a split nearly to the edge, either way                   | Each side keeps at least the smallest window (200 wide) and a tenth |
| G10 | You drag a tile's outer edge                                      | Nothing: no split is there                                  |
| G11 | The preview while resizing a tile                                 | Is exactly what the resize does                             |
| G12 | mod+L back to floating | Windows return where they floated; windows born as tiles stay where their tiles were |
| G13 | A filled window when tiling starts, then restored                 | It goes to its own tile                                     |
| G14 | mod+V on a floating workspace                                     | Nothing changes                                             |
| G15 | A floating window focused on a tiled workspace, then a new window | The new one splits the largest tile                         |
| G16 | Swapping a tile with a floating window                            | Refused                                                     |
| G17 | You place a window, tile the workspace, then float it with mod+V | It floats exactly where you had placed it |
| G18 | A fourth window with a small tile focused                         | It splits the largest tile, not the focused one             |
| G19 | Two tiles as large, one focused last                              | That one splits                                             |
| G20 | Tiles as large that were never focused (sent by a rule to a hidden workspace) | The newest splits                                |
| G21 | Windows open on a tiled 1200×800 workspace until no tile has room | 16 tiles of 290×190; the 17th is refused (`TilesFull`), nothing journaled, no events (Live is to show "maximum number of windows in tiling mode reached") |
| G22 | mod+V to tile a floating window when the tiles are full           | Refused; it floats where it was                             |
| G23 | mod+L on a workspace of 17 floating windows                       | Refused whole: still floating, nothing moves; with 16 it tiles |
| G24 | You drag a tile's edge towards tiles that are split further       | It stops where the nearest of those tiles is at the smallest size |
| G25 | The resize keys on a tile                                         | The split on that side moves, clamped as G09; on the workspace's edge nothing |
| G26 | The area shrinks under 16 full tiles, then grows back             | Every tile is kept, smaller; a new window and a split that cannot keep its sides are refused or stay; back at the old size, every tile is where it was |
| G27 | You close the left tile of left \| (top / bottom)                  | Top and bottom stay one above the other, full width: a split keeps its direction |

## H. Workspaces

| Id  | Situation                                                               | Expected                                                                           |
| --- | ----------------------------------------------------------------------- | ---------------------------------------------------------------------------------- |
| H01 | mod+N                                                                   | A new empty workspace is shown; nothing is focused                                 |
| H02 | mod+Shift+N on the second; on the first                                 | Its windows go to the neighbour before it (or after it, for the first)             |
| H03 | Removing the only workspace                                             | Refused                                                                            |
| H04 | You leave a workspace and come back                                     | The window you had focused has it again                                            |
| H05 | mod+] on the last, mod+[ on the first                                   | It wraps around                                                                    |
| H06 | mod+Shift+2                                                             | The window goes to workspace 2, you stay, the focus moves to the front window here |
| H07 | Sending a window to a tiled workspace                                   | It becomes a tile there; the tiles it left close up                                |
| H08 | A workspace that does not exist                                         | Refused                                                                            |
| H09 | A 33rd workspace                                                        | Refused                                                                            |
| H10 | Which window is under the pointer                                       | Only shown windows, the front one first                                            |
| H11 | A window opens while workspace 2 is shown                               | On workspace 2                                                                     |
| H12 | A tiled workspace removed into a floating one | Its windows go back where they floated; windows born as tiles keep their tiles' places, none closing up as the others leave |
| H13 | Focusing a window on another workspace (a window list, an app switcher) | That workspace is shown                                                            |
| H14 | A window from a hidden workspace sent to the shown, empty one           | It takes the focus                                                                 |
| H15 | mod+Shift+1 to a tiled workspace whose tiles are full                   | Refused (`TilesFull`); the window stays                                            |
| H16 | mod+Shift+N where the neighbour's tiles are full and windows would join | Refused; both workspaces stay                                                      |

## I. Window rules

| Id  | Situation                                                              | Expected                                                                                                         |
| --- | ---------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------- |
| I01 | The documented `rules.toml`; an empty file                             | Read exactly; empty is no rules                                                                                  |
| I02 | A misspelt key (`colour`, `app`)                                       | An error at its line, naming it                                                                                  |
| I03 | `state = "sideways"`                                                   | An error at line and column, listing floating, tiled, filled                                                     |
| I04 | Sizes of 0, negative, 20000, NaN, three numbers                        | Errors at their line                                                                                             |
| I05 | Workspace 0, 33, -1; 32                                                | Errors; 32 is fine                                                                                               |
| I06 | A rule matching nothing, or with no `match`                            | An error                                                                                                         |
| I07 | 256 rules; 257                                                         | Fine; an error                                                                                                   |
| I08 | Menu delay -1, 11, NaN; 0                                              | Errors; 0 opens it at once                                                                                       |
| I09 | Patterns: `*`, `?`, empty, case, Georgian text, a pathological pattern | As documented, fast                                                                                              |
| I10 | A rule for "browser" windows titled `*Meet*`                           | Only browser windows with Meet in the title                                                                      |
| I11 | Two rules for one window                                               | Both apply; the later one wins where they differ                                                                 |
| I12 | A calculator that must float on a tiled workspace                      | It floats, centred at its size; the tiles ignore it                                                              |
| I13 | A chat app sent to workspace 3 that does not exist                     | Workspaces 2 and 3 are made, not shown; the chat waits there asking for attention; your focus stays              |
| I14 | A video player that must fill                                          | It fills                                                                                                         |
| I15 | A browser tab whose title becomes "Docs - …"                           | The rule applies once; while it keeps matching it does not move the window again; matching anew applies it again |
| I16 | A rule for a layer that does not exist                                 | Reported when the file is read; the rest of the rule applies                                                     |
| I17 | A new rule for a window already open                                   | It does not move                                                                                                 |
| I18 | What rules did                                                         | Journaled with origin `rule`, after the request that caused it, with the rules' positions                        |
| I19 | `state = "tiled"` on a floating workspace                              | It floats                                                                                                        |
| I20 | `size = [600, 500]`                                                    | Centred at that size                                                                                             |
| I21 | `workspace = 32`                                                       | Made up to 32                                                                                                    |
| I22 | A rule for workspace 2 that you tiled by hand                          | The window is a tile there                                                                                       |
| I23 | A rule for the title "Bank login", a window titled "Bank\r\nlogin "   | It matches: rules see the cleaned text                                                                           |
| I24 | A rule sends a terminal to workspace 2 whose tiles are full; another floats a calculator there | The terminal is refused (`TilesFull`); the calculator opens there floating                   |
| I25 | A retitle makes a rule match that would send the window to full tiles  | The title changes; the window stays where it was                                                                 |
| I26 | `[window] buttons = "leading"`, a wrong value, a wrong key; the same rules set twice | Read, refused with their line; every window is told it changed once, and not again |
| I27 | A window opened Unified beside one opened Framed | Each keeps the style it opened with |

## J. The window, driven headless

| Id  | Situation                                                  | Expected                                                            |
| --- | ---------------------------------------------------------- | ------------------------------------------------------------------- |
| J01 | Live Mode starts                                           | One window, focused; the desktop has the keyboard                   |
| J02 | Drag the title bar                                         | It moves by exactly the drag, drawn where the desktop has it        |
| J03 | Drag far off the screen                                    | Reachable                                                           |
| J04 | Press arrange twice                                        | Fills, then restores                                                |
| J05 | Press close                                                | The app is asked, it closes, fades and is gone                       |
| J06 | Rest on arrange 0.6 s, drift 1 px, then 0.15 s more        | The default is 0.7 s; no menu, then the menu, under the button with trailing edges aligned |
| J07 | Choose "Left half"                                         | The left half                                                       |
| J08 | The menu on a tiled workspace with two workspaces          | Offers Float and Move to workspace                                  |
| J09 | mod+Enter, mod+Tab, mod+Ctrl+Left, mod+F twice, mod+Q      | Opens, cycles, takes the left half, fills and restores, closes      |
| J10 | mod+L, mod+Shift+Left, mod+N, mod+1, mod+Shift+2, mod+V    | Tiles, trades, adds, shows, sends, floats                           |
| J11 | Drag the right edge out 100 px, then far in                | 100 px wider; then the smallest width                               |
| J12 | Drop a tile on another                                     | They trade places                                                   |
| J13 | Drag a tile's edge without releasing                       | The neighbour follows; release changes nothing                      |
| J14 | Fill                                                       | It moves there and ends exactly in place                            |
| J15 | Open, then close                                           | It grows in; it fades out and goes                                  |
| J16 | mod+N, then mod+[                                          | Workspace 1 slides in from the left and ends in place               |
| J17 | Reduce Motion: fill, open, close, switch, send; then motion off | Placed at once; opening and closing fade in place; a switch crossfades; a sent window fades where it is; with motion off nothing fades |
| J18 | Press a window behind another                              | It comes forward and takes the focus                                |
| J19 | An app that crashes while drawing, or while asked to close | Its window says it stopped responding; one press of close closes it |
| J20 | `rules.toml` changes, breaks, is removed                   | Applied; the last good rules stay; no rules                         |
| J21 | Fill a window, and tile a filled one | Mid-motion the title bar is 36 px high and as wide as the window: nothing squashes or balloons |
| J22 | Resize the Live window, with no click or key after | The desktop takes the new size and the tiles lay out again in the same frame |
| J23 | Fill, focus, open, close with 3 windows and with 12 | The same views are drawn either way: the desktop and only the windows whose look changed |
| J24 | mod+N, then mod+1 | The windows stay mounted: hidden group (no opacity, no pointer, hidden from semantics); a switch draws only the desktop and the windows whose focus changed |
| J25 | Drag a tile's edge, then release | No view is drawn while it moves; the neighbour and the resize handles follow; one command at the end |
| J26 | Drag a tile's edge, then Escape | It moves back, nothing changed |
| J27 | Catch a window moving, by its title bar or an edge | The drag or resize starts where it is seen: no jump |
| J28 | Move a window still fading in; close one opening or moving | It keeps its opacity; it leaves from where it was seen, at its opacity |
| J29 | Drop a tile on another fast, and after resting | The fast one carries the pointer's speed |
| J30 | Fill by key, trade tiles by key, switch workspace; drop a dragged tile, also with a spring of one's own | Only the dropped tile with the person's spring overshoots |
| J31 | Resize a window while it opens | It ends whole: in place, fully opaque, unscaled |
| J32 | Retile a hidden workspace, then show it | Its windows arrive in place and move only with the slide |
| J33 | Open, then close, slowly | Closing takes 0.85 of the frames |
| J34 | Send a window to a workspace after, then before | It slides toward that side and fades, without scaling |
| J35 | `[overrides.workspaces] speed = 0`, then `[overrides.windows] speed = 0` | The slide is off and windows move; then windows are instant and the slide runs |
| J36 | mod+] twice quickly, with three workspaces | The second slide starts from the start: the first's arriving group is hidden at once |
| J37 | A title of about 250 bytes; then the window at 200 by 120 | The title is cut inside the title bar; both buttons are 24 by 24 and inside the window; hovering the cut title shows it whole in a tooltip, a title that fits has none |
| J38 | A window with an empty title | Named by its app id for assistive technology |
| J39 | Hit testing every corner and the centre of Arrange and Close, at the default size and at 200 by 120; then press Close's top right corner | The button is hit at each point (the top-right resize corner no longer covers Close); each of the 8 handles is still hit at its edge; the press closes |
| J40 | Move over arrange for 1.5 s without resting; press and hold it 1 s; leave and come back; `arrange_menu_delay = 0.2` | No menu while moving or pressed; the menu after resting again; shortcuts in the platform's labels; the rules' delay applies |
| J41 | Hold mod+F, mod+Q, mod+V, mod+Enter (repeats); hold mod+Shift+Right, mod+Ctrl+Shift+Down, mod+] | Fill, close, float and open happen once; moves, resizes and workspace steps repeat |
| J42 | Open windows on a tiled 640 by 420 workspace until it is full, three more times; a program asking for three more | One notice "Maximum number of windows in tiling mode reached", not stacked, no bump; it goes by itself; the program's refused request is told the same |
| J43 | `rules.toml` with an error, another error, then fixed; an error read before the first window | A notice with the line and column that stays; replaced by the new error (one notice); gone with the fix; shown as soon as the desktop is |
| J44 | mod+Shift+Left on a filled window; mod+7 with no workspace 7; a repeat; mod+Shift+Right on the right tile; again under Reduce Motion | The whole shown workspace (every window on it) bumps left, 24 px for the filled window and 8 for tiles, and comes back exactly, no overshoot; sideways for mod+7; nothing on a repeat; a tile with nothing that way bumps, the other tile with it; nothing under Reduce Motion |
| J45 | Three workspaces, mod+L; 32 workspaces; then 480 px wide; with the macOS inset | The dots are centred and do not move when the label changes; the label sits beside them; dots stay 6 by 6; "32 / 32" when they do not fit; clear of the traffic lights |
| J46 | A program's second window (not focused); then focusing it; a rule sends a window to workspace 2 | A 6 px dot before its title, fading in; gone at once when it takes the focus; the focused window has none; dot 2 of the strip is a ring until workspace 2 is shown |
| J47 | Drag a tile over its neighbour, then drop it | The neighbour's overlay fades in, and only when the target changes (no view drawn while it moves); the dragged tile at 0.9 opacity; fades out after the drop, tiles traded, opacity 1 |
| J48 | mod+Ctrl+Shift+Right, Left, Down, Up; then on a left tile | 64 px wider, back, 64 px taller, back; the tile's split moves and its neighbour follows |
| J49 | Press and hold Close, release elsewhere | Close at 95% scale while pressed, back to 100%; no click |
| J50 | Goldens (`tests/goldens.rs`, `goldens/*.png`): focused and unfocused frames, a cut title, the attention dot; the arrange menu; the menubar with 3 and 32 workspaces (dots and count); a notice | The pictures match |
| J51 | Drag a floating window by its title bar and let go; then drag its right edge and let go | On every frame after letting go it is exactly where it was let go: it does not dip back toward where it was before |
| J53 | mod+Shift+F on a floating window, mod+F, mod+Shift+F again | It covers the whole window, menubar included, in front, with no title bar or frame, growing there without passing the edges (no overshoot); mod+F is refused; it returns where it was, framed |
| J52 | Two workspaces, the second shown with a window; remove it (mod+Shift+N) | The first slides back in from the left; the removed one's window stays where it was seen and then glides to its place in the first |
| J71 | Close a window and press where it still fades, over another | The window under it has the press (A58) |
| J72 | Send a window to another workspace, and back at once | It leaves as itself and turns round, nothing jumps (A58) |
| J73 | Fill, with the built-in settings and with `[changes.resize] speed = 0.5` | It takes the time the settings say (A58) |
| J74 | Resize a tile while its app goes; drag a tile and press mod+F | Every window goes to its place, fully opaque (A58) |
| J75 | Send a window away; its app closes before it is gone | It goes on fading where it is seen (A58) |
| J76 | Switch workspace and back half way, as built in and with `[changes.workspace] interrupt = "continue"` | The way back starts over; with `continue` it turns round where it is seen (A58) |
| J77 | Films (`tests/films`, goldens `film-<story>-<quick or slow>.png` and `.txt`, a test each: `j77_<story>_<quick or slow>`): a window grows to fill, shrinks back, is turned round after 8 frames, and a tile is halved, with an app that draws in one frame and one that takes four (A112) | Every frame as a sheet of pictures and a table: content, what the app drew for, how it is seen, scale, bare and cut. No frame is scaled; the app draws two pictures in a film (three where it is turned round); nothing is bare but the first three frames of the slow app's window that grows. A change of the motion is a diff of the table |
| J78 | Remove the shown workspace, at scale 1 and 1.5, as built in and with `interrupt = "continue"`; again, and take its window by the title bar half way (A58) | Its window stands still to the pixel while the neighbour slides in; taken, it stays under the pointer, and goes where it is let go |
| J79 | Switch to a workspace and drag an edge of its window while it slides in: floating, then a tile with two others (A58) | Only the dragged side moves; the others are where they were |
| J80 | Press the title bar of a window whose workspace slides in, floating and tiled; wait some frames, then move a pixel a frame (A114) | It is under the pointer from the press on, and goes to its place or stays where it is let go |
| J81 | The same with an edge between two tiles (A114) | The edge stays under the pointer and the tiles beside each other; let go, the slide goes on, and only that side has changed |
| J82 | Press a tile that moves, by its title bar and by an edge, and let go without moving (A114) | It goes on to its place; nothing trades places or changes size |
| J83 | Catch a tile while its workspace slides in, where the desktop already has another tile, and drop it 6 px further (A114) | It goes to its own place |
| J84 | Throw a tile and take its right edge on its way home (A113) | Only that split moves; its left side, top and height are as they were |
| J85 | Press a window as the first pixels of it slide into the screen (A114) | It stays under the pointer |
| J86 | The menubar's Window menu: fill, restore, left half, close; then open it and press Escape (A115) | The window does so; the keyboard is back with it |
| J87 | The app's menu with three windows: choose one, then quit; then Log out with no window | It has the keyboard; all three close; the session is asked to end, and a window to close |
| J88 | Press the first dot from workspace 3 | Workspace 1 is shown |
| J89 | Fullscreen; the pointer 5 px from the top; at the edge, free, confined and locked, and taken while the bar is out; out of the window; on the bar; away with a menu open, Escape; straight back to the edge; leave fullscreen | No bar, and the window is under the pointer; it comes out only for a free pointer, and goes when that is taken or leaves; it stays under the pointer and while a menu is open; it comes back each time |
| J90 | Turn the bar round on its way out, with and without Reduce Motion | It goes on from where it is seen; with it, it fades in its place |
| J91 | Golden: the menubar with its Window menu open | The picture matches |
| J92 | With a client's menu open, press a title of the menubar, its empty part, and a dot | The client hears of each press once, and closes its menu |
| J93 | The clock looks again within the same minute, then in the next | Nothing is drawn; the new minute is |
| J94 | Pass over a title; press the corner of the screen; press a title at the top edge, drag to Fill, let go | Nothing lights up; the app's menu opens; the window fills when the button is let go, not before |
| J95 | With a menu of the menubar open (once pressed and dragged to an item): the keys to fill, open a window, show a workspace, open the launcher, open the Debug mode; mod+0 in the launcher (A116) | Each acts; the menu is gone and chooses nothing; the desktop has the keyboard, and has it again after the launcher; mod+0 is no key of the desktop's outside the Debug mode |
| J96 | In the Debug mode, a control's list open: the key to show a workspace; then with Lock input on | The workspace is shown and the desktop has the keyboard; locked, nothing happens |
| J97 | An app with six menus: open one with a submenu that it fills as it is opened; choose a switch, and open its menu again; golden, also where they do not fit | Its titles are between the app's name and Window; the submenu is seen once there is something in it; the switch is ticked |
| J98 | Another app gets the keyboard, and the first one again, before anything is told; with a menu open, a third; something is told late of the second | Each has its own menus, the first at once; the open menu closes; what came late is not shown |
| J99 | Open a menu, choose an item; then an app that does not answer | The app hears opened, closed and chosen, in this order; the menu says that the app is not answering |
| J100 | The same menus on screens of 1280 to 420 px, with four workspaces | No title reaches the dots; what does not fit is under "…", with its submenus |
| J101 | mod+M on the window in use; it is given the focus | It fades and is not drawn; the one behind it has the keyboard; it is there again |
| J102 | The dock with five kept apps and an open one; expanded; its search with "te" (goldens `dock`, `dock-board`, `dock-search`) | As they are |
| J103 | A window whose app's toolbar is the bar (Unified, D126, `tests/window_styles.rs` J103 to J109) | Its content is the whole window and it is told so; no title bar is drawn; the title is still its name for assistive technology |
| J104 | The same window; then its Close button | Arrange and close sit at the trailing end inside the place its app is told, close at the corner; the press over the toolbar closes it |
| J105 | `window.buttons = "leading"`, then `"trailing"` again | The buttons move to the start in it and in a framed window, whose title follows them; the app is told; then back |
| J106 | A drag on the toolbar's empty space; on the button in it; on the content below | The window moves by the drag; on the button nothing moves and a click is a click; the content's drag moves nothing |
| J107 | The same as a tile, dragged by its toolbar onto the other tile | They trade places |
| J108 | A double-click on the toolbar's empty space, twice | It fills, then is restored |
| J109 | A framed window beside it | Its title bar and content are as before; it is told of no buttons |

A window on its way out is named `leaving:<title>`, so tests
can tell it from the window; workspace groups are `workspace:<n>`. J17 was
rewritten with the owner's change to Reduce Motion (2026-12-03): before, it
expected no fading at all.

## K. The launcher

The launcher of slice S1 (`specs/desk.md`), headless.
The tests' desktop has two windows ("Keys", focused, which records the
keys it gets, and "Other") and four apps from desktop entries: Alacritty
and Foot (generic name Terminal), Firefox (`Exec=firefox --new-window %u`)
and htop (`Terminal=true`).

| Id  | Situation | Expected |
| --- | --------- | -------- |
| K01 | mod+Space, with htop and Foot launched last | Open, the keyboard in its query field; htop, Foot, then the others by name; centred, a fifth of the way down; no title, no note; the desktop's focus unchanged |
| K02 | Type "term", then "inal", erase it, type "fx", then "zz", then Enter | Alacritty and Foot at once; still; all four; Firefox; "No app matches", and Enter keeps it open and starts nothing |
| K03 | Down, Down, Up, Enter; then mod+Space, type "htop", Enter | The hook is given `firefox --new-window` (field code gone) and it closes; Firefox is first next time; htop is given as `alacritty -e htop`; the recents are htop, Firefox |
| K04 | Type, Down, Escape; then a key | It closes, nothing starts, the keyboard is back where it was, the same window focused; the window got none of the launcher's keys and gets the next one; opening again starts with an empty query |
| K05 | mod+Space twice; then open and press on another window | Toggles closed; the press closes it and does not reach the window (the focus stays); desktop keys work again |
| K06 | No hook (augmented Live): open, Enter | Lists the apps with the note "Installed apps start only in nested Live"; Enter closes, starts nothing, remembers nothing, and a notice says "Installed apps start only in nested Live (make nested)" |
| K07 | The hook fails | A notice "App not started", "Foot: <the error>"; nothing remembered |
| K08 | Open, then Escape, frame by frame | Grows from 97% and fades in over about 150 ms, never above 100%; fades out (to 97%) in about 100 ms, faster than it came; gone after the leave time |
| K09 | Type and Enter two frames after mod+Space, while it still fades in; Reduce Motion on | The app starts with the next picture; under Reduce Motion it is seen only at its full size, fading |
| K10 | Goldens (`tests/goldens.rs`): open with nothing typed and two recent apps; open in augmented Live with "te" typed and the second row selected | The pictures (`goldens/launcher-recent.png`, `goldens/launcher-query.png`) match |
| K11 | The pointer over a row; a click (`in_a_launcher_the_pointer_changes_nothing_and_a_click_chooses`, the picker's tests) | Nothing changes; it is chosen, the launcher closes and the keyboard is where it was |
| K20 | Desktop entries: names, generic names, keywords, `Terminal`, escapes, spaces around `=`, localised keys and other groups | Read as written; `Name[de]` and `[Desktop Action]` keys ignored |
| K21 | Entries not offered: no group, not `Type=Application`, `Hidden`, `NoDisplay`, `OnlyShowIn` without Livspeil, `NotShowIn=Livspeil`, no name, no `Exec`, an `Exec` of only field codes, a bad `Exec` | Each skipped with its reason; broken lines and garbage never panic |
| K22 | `Exec` field codes and quoting | `%f %F %u %U %i %c %k` (and the deprecated ones) go, an argument of only codes goes, `%%` is `%`; quoted arguments with `\"`, `` \` ``, `\$`, `\\` read as the spec says; an unclosed quote or unknown code is an error |
| K23 | Folders: the same id in the person's and the system's folder, a hidden entry hiding a system one, a subfolder, a binary file, a 70 KB file, files that are not `.desktop`, `TryExec` of a missing and of an installed program | The earlier folder wins (even hidden); `kde/konsole.desktop` is `kde-konsole.desktop`; the broken ones are skipped; only the installed `TryExec` shows; sorted by name |
| K24 | `XDG_DATA_HOME`, `XDG_DATA_DIRS`, `XDG_STATE_HOME`: unset, set, relative | Defaults `~/.local/share`, `/usr/local/share:/usr/share`, `~/.local/state`; relative paths ignored; folders listed once |
| K25 | Matching: an exact name, a name's start, a word's start, a generic name or keyword, letters in order; recency | In that order; ties by recency, then name; a recent app never jumps over a better match; case ignored |
| K26 | Recents file: none, written, read back, odd characters, more than 32, broken files, a folder that cannot be made | Empty; most recent first without repeats; kept; at most 32; a broken file is no recents and is replaced; writing fails quietly |
| K27 | Rest on a window's arrange button until its menu opens; type; again, and Escape (A116) | The app gets the letter and the menu goes; Escape only closes the menu |
| K28 | With the launcher open: the key that closes a window; fill; focus left (a key the query field has too); a key before the launcher was drawn | Only the launcher closes; the window fills; the focus moves; the key is not lost |
| K29 | Close a toast by its button; type at once, and after it is gone; fill | The app gets both letters; the window fills |
| K30 | Press beside an open menu, and on the words of a toast; type after each | The app gets the letters |
| K31 | Escape, then mod+Space before anything is drawn; then mod+Space twice | Open again with an empty query; closed and opened |
| K32 | Two letters typed before the launcher was first drawn; then more | The app gets none of them; the later ones filter (the first are lost, A117) |
| K33 | The app is removed while the launcher shows it; Enter | "App not started", "Foot: it is not installed"; nothing is started or remembered |
| K34 | The core opens and closes the launcher; the person closes it, and the core says something else before it heard | It follows the core, and does not open again until the core opens it anew, also when all of that is read at once or the shell fell behind |
| K39 | Escape while the core takes no more requests; the core closes and opens it unseen by a shell that fell behind | It stays closed and asks again; it is open |
| K40 | An app fails twice, then one starts | One notice; none |
| K41 | The dock with kept apps, one of them not installed; apps open, one without a desktop file, one that says nothing | The two icons, the kept ones, then each open app once; what is not installed is not shown and stays kept |
| K42 | Press an app: closed, again at once, with windows, in use, with minimized ones | It starts, once; its window used last; the next one; minimized ones last; the keyboard stays with the desktop |
| K43 | A press on the last line of the screen, under an icon and beside the dock | The app; the desktop |
| K44 | Expand; again; Escape; a press beside; choose an app; open more than fit | The icon stays under the pointer; all of them close it and give the keyboard back; the board is as large and the row wraps under it; the room does not change |
| K45 | The search in the dock; type among all apps; the arrows and Enter there | It starts what is found; the first letter counts; the app the keys went to |
| K46 | Drag an app within the dock, out of it, out and Escape, an open one in, one from the board | In its new place; taken off; back; kept; kept, and the board stays open |
| K47 | The menu of an app that is closed, and of one that is open and not kept; "Quit" with two windows, the board open | Only what applies; the app is not pressed by it; both are asked to close, and the board closes |
| K48 | A window goes fullscreen; the pointer at the top edge, at the bottom; expanded, and the pointer leaves | Nothing of the dock is drawn; still; it comes; it stays while it is in use, a menu of its own too, one of the menubar not |
| K49 | An app is started and opens a window; another one never does | It is in the dock at once and stays; it goes after 10 s |
| K50 | The dock is expanded over a window; the key that closes windows; the launcher's key | Only the board closes; the launcher opens |
| K51 | The theme has other sizes for the dock | They are there at once, and the icons are read at the new size |
| K52 | A press that begins while the board closes and ends when it is gone, or before | It counts, once |
| K53 | The board closes without motion, and with something else drawn anew in any of its frames | The dock is drawn in every frame |
| K54 | A press on the closing board, let go when it is gone; then assistive technology presses the same app | The app is shown |
| K55 | A built-in app chosen in the launcher of the demo, where no program starts; chosen again from another window; its window closed, then chosen again | It starts in process and its window has the keyboard; the one that runs is focused, no second; it ends and what it made is released, and it starts anew |
| K56 | The demo with only the apps built in: the launcher, "settings", Enter; then an installed app among them (`tests/settings_app.rs`) | No note, and Settings starts; with the installed app the note says "Installed apps start only in nested Live" |
| K35 | Enter on an app | The core is asked to close the launcher and to start `two.desktop`; it is remembered once it started |
| K36 | The start is refused in each way; the core takes no more requests | A toast with the app and the reason; nothing remembered |
| K37 | Another app is installed, and read, while the list is up; Enter | The app of the row that is lit starts |
| K38 | A state file: no home, a relative `XDG_STATE_HOME`, too large, not text | None; ignored; not read; nothing is left beside it |

## N. Nested: real Wayland clients (Linux)

Real clients (the Floor's test client, `floor-test-client`) over socket
pairs, with the Floor's server on its own thread; for N20 to N36 Live's
desktop and views run in a test host too. No display, GPU or compositor.

| Id  | Situation                                                         | Expected                                                                                  |
| --- | ----------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| N01 | A client maps a toplevel                                          | Opened with its title, app id and size, then its picture (B, G, R, A as the client wrote it); decorations are server side |
| N02 | The client retitles its window                                    | Retitled                                                                                  |
| N03 | Live configures it (size, activated, tiled), then filled          | The client is asked that size with those states, draws at it when its frame is done; then maximized, not activated |
| N04 | Live closes it                                                    | `xdg_toplevel.close` reaches the client                                                   |
| N05 | The client disconnects                                            | Its window is closed, then the client is reported gone                                   |
| N06 | A frame showed the window, including a GPU-backed root             | Its frame callback is answered only when Live returns that frame (`SurfaceFrameDone`; a GPU root as `Keep`), not when the buffer is merely emitted |
| N07 | A buffer whose stride is shorter than its width                   | The client is cut off; the server takes the next client                                  |
| N08 | A buffer wider than 8192                                          | The same                                                                                  |
| N09 | A pool larger than its file                                       | The same                                                                                  |
| N10 | The file shrinks under a buffer, then the buffer is committed     | The read fails; the same, and nothing panics                                             |
| N11 | Keyboard focus to the window, keys with Shift, a stray release, focus taken | Enter, the keys with Shift held, the stray release dropped, leave; unfocusing an unknown window changes nothing |
| N12 | Pointer motion, a click, a wheel step, leave                      | Enter at the content position, both button events, a scroll down, leave                  |
| N13 | The server is dropped                                             | It says it stopped                                                                        |
| N14 | Two commits before Live showed the first picture                  | Only the first is sent; after the frame, only the newest of the two                      |
| N15 | Ctrl then B, let go, C; then B with Ctrl the client never saw pressed, let go, C | Each B arrives with Ctrl held, each C without (the modifiers reach the client before the key) |
| N16 | Modifiers with Ctrl, a press; modifiers with none, a release | The press arrives with Ctrl held, the release without                                     |
| N40 | A commit damaging 30 by 5 pixels of a buffer that is 7 everywhere else | Only that area is read: the picture is new there, as before elsewhere; `changed` is that area |
| N41 | Three commits while Live has the picture (not given back), the client keeping what it drew | Nothing is sent; given back, the newest buffer is read and both damages are joined |
| N42 | An XRGB client, an ARGB one                                       | The first picture is opaque, the second not                                              |
| N43 | Configure 600, then 700 and 710 before the client drew at 600     | 700 and 710 wait; once it commits at 600, 710 goes and 700 never does                    |
| N44 | Configure 600, then 700 to a client that never draws              | 700 goes after 100 ms                                                                     |
| N45 | Output at scale 2; the client draws 960 by 600 at buffer scale 2  | It is told 2 and 240/120; the picture is 960 by 600 pixels, 480 by 300 logical            |
| N46a | The client commits nonzero window geometry (20,12,440×276) without a new buffer, while a child remains at (32,20) | The root crop/logical layout becomes (20,12,440×276), the retained child stays owned by Live, and its emitted offset becomes (4,6) |
| N46 | Output at 1.5; the client draws 720 by 450 through a viewport to 480 by 300 | It is told 180/120 and 2; the picture is 720 by 450 pixels, 480 by 300 logical      |
| N46b | A 1×1 logical root with a 640×400 child at (8,6) | The complete frame keeps both logical parts, preserves the child offset, and does not underflow or clip the child |
| N47 | Frame done without the picture, and an older picture given back   | Neither ends the lending: the next commit waits until the lent picture comes back        |
| N50 | Live has not said what its GPU imports                           | No `linux-dmabuf-v1`                                                                      |
| N51 | Offered (ARGB linear); a DMA-BUF committed, then committed again  | Sent with its plane (format, modifier, offset, stride), size, whole crop, commit 1; again by number only, commit 2; released only when Live gives back up to commit 2 |
| N52 | A layout Live did not offer                                       | Refused: the client is cut off, nothing sent                                              |
| N53 | The client destroys a DMA-BUF it committed                        | Live is told to forget its number                                                         |
| N54 | Live offers again (its device was made again) and asks for the window | The buffer is sent again with its plane; the next commit without                     |
| N55 | Live has not said what its GPU imports                           | No `linux-drm-syncobj-v1`                                                                 |
| N56 | Live offered its GPU (render node 226:128, syncobj eventfd)       | `linux-drm-syncobj-v1` is offered                                                         |
| N57 | A DMA-BUF committed with acquire point 1, release point 2 of a timeline, point 1 not signalled | Nothing is sent; once the test signals 1, the buffer is sent; 2 is not signalled |
| N58 | The same, then Live releases the buffer                           | Before: the timeline stays at 1 and no `wl_buffer.release`; after: it reaches 2 and the client gets `wl_buffer.release` |
| N59 | Explicit sync on: points with a `wl_shm` buffer; a DMA-BUF with no points | `unsupported_buffer` (Smithay's check), then `no_acquire_point` (the Floor's): each client is cut off, nothing of the second is sent |
| N60 | Explicit sync on: 64 commits wait on acquire points never signalled, then a 65th | The 64 wait; at the 65th the client is disconnected (no protocol error fits) and nothing is sent |
| N61 | A role-less surface commits a DMA-BUF with points 1 and 2, point 1 never signalled; the surface is destroyed | The commit waits; once the surface is gone the timeline reaches 2 (the waiting commit's release point) |
| N62 | One DMA-BUF committed twice (release points 1 and 2 on a timeline of their own); Live gives back up to commit 1, then up to 2 | Commits 1 and 2 are sent; the first release reaches 1 only and no `wl_buffer.release`; the second reaches 2 and the client gets `wl_buffer.release` |
| N63 | A DMA-BUF sent and given back by Live, then Live asks for the window again; then the client commits it again | Not sent again (the client may be drawing into it); its next commit is sent, commit 2 |
| N64 | A commit held with its release point, its timeline object destroyed; another client imports a timeline and disconnects (the render node is opened again); then Live gives the commit back | The release point is still signalled (the old file stays open while the commit is held) and the client gets `wl_buffer.release` |
| N65 | Two clients; the focused one offers `text/plain;charset=utf-8` on the clipboard; the keyboard goes to the other | The other is offered nothing until it has the keyboard; then it is offered that type and reads the bytes through a pipe |
| N66 | The same with the primary selection                               | The same                                                                                  |
| N67 | A client without the keyboard sets the clipboard and the primary selection | The focused client is offered neither                                             |
| N68 | A client locks the pointer; the pointer is on its window, then it gets the keyboard | Not locked with the pointer alone; locked once it has both, and Live is told (locked) |
| N69 | Locked: absolute motion, then relative motion with and without unaccelerated values | The client gets no absolute motion and stays at its position; it gets both relative motions, the unaccelerated values the same as the others when not given |
| N70 | Locked; the keyboard goes; comes back; the pointer leaves every window; comes back; the client destroys the lock | Unlocked and released, locked again, released, locked again, released: Live is told each |
| N71 | A client confines the pointer and has the keyboard and the pointer | Confined (Live is told); a move reaches it as one pointer frame, its place and its relative motion |
| N72 | The client asks for fullscreen; Live configures it fullscreen at the output's size; it leaves; it asks again and Live answers with the state it has | Each request is told; the client gets the fullscreen state and the size, then a configure without it; a configure that changes nothing is still sent |
| N73 | The client asks for fullscreen before its window maps             | Told just after the window opens                                                          |
| N20 | A toplevel maps                                                   | A Live window with its title and app id, its size plus the 36 px title bar, focused       |
| N21 | It retitles                                                       | The Live window's title changes                                                           |
| N22 | Opened, filled, restored, tiled                                   | Configured to the content (rect without title bar) each time; activated; maximized when filled; tiled on a tiling workspace |
| N23 | Close from Live                                                   | The client is asked; it does not agree, the window stays                                 |
| N24 | One of two clients disconnects                                    | Its window closes; the other keeps the focus                                             |
| N25 | A client commits a bad buffer                                     | It is cut off and its window closes; the other stays; new clients and sample windows still open |
| N26 | Two windows; focus the first                                      | The keyboard and `activated` follow the desk's focus                                     |
| N27 | A, Alt+B, Alt+F, Alt+Q on a Wayland window                        | A and Alt+B reach the client (with Alt); Alt+F fills and Alt+Q asks it to close, neither reaches it |
| N28 | Click in the content, then move onto the title bar                | The client gets the click at content coordinates; leaving to the title bar is a pointer leave |
| N29 | The host's picture source shows the window                        | The picture waits in the store at its size; showing it answers the frame callback        |
| N30 | Ctrl and B held, then the releases the host makes when Live's window loses focus | The client hears B and Ctrl let go and holds no modifiers                                 |
| N31 | A click on the content with Ctrl held but no Ctrl key seen, then a plain click | The first click's press and release arrive with Ctrl, the second's without               |
| N32 | Drag a Wayland window's right edge 80 px in four steps, let go | Each step tells the client the size the pointer gives, resizing; the window is placed only on letting go, and the client is told that size without resizing |
| N33 | Drag its right edge 100 px; Live draws before the app does; then the app draws | The content grows, the old picture stays at its size (not stretched); the new picture is laid out at the new size |
| N34 | Live's scale becomes 2; the client draws 960 by 600 at buffer scale 2 | It is told 2 and 240/120; the window and its picture stay 480 by 300 logical (960 by 600 pixels) |
| N35 | Two DMA-BUFs committed before any frame drew the first            | The first goes back to the client at once, the second waits; the window has the buffer's size |
| N36 | On this machine's GPU: an opaque XRGB GBM DMA-BUF with a frame callback enters direct scanout, then a second buffer; finally a window geometry that cuts the third | The first is imported before plane admission, shown directly, answers its frame callback at the Floor→Live consumption boundary and goes back after scanout ends; the second replaces it; the third's part is drawn from it, so the second goes back and the third is held until a fourth shows; the window is the geometry's size (skipped without a Vulkan device that imports DMA-BUFs) |
| N37 | On this machine's GPU: a window shows a GBM DMA-BUF as it is, then closes (unmapped), the only window; the host asks for it during its close animation | Its buffer goes back to the client once the GPU is done (skipped as N36) |
| N39 | Output at scale 1.5; a GPU root is 720 by 450 through a viewport to 480 by 300, with a 120 by 80 GPU child at (24,18) | The client is told 180/120 and 2; GPU readback finds the root and child colors at their logical coordinates, and both buffers are released after the tree is consumed (skipped as N36) |
| N74 | A Wayland window's app asks for fullscreen, then leaves           | The window covers the whole output, menubar included; the client is told the full size and the state; no title bar or frame is drawn and its content fills it; leaving, it is back where it was with its frame and size |
| N75 | mod+Shift+F twice on a Wayland window                             | Fullscreen, then not; the client gets neither key                                         |
| N76 | A window without the focus asks for fullscreen                    | Refused; the client is still answered with a configure, not fullscreen                    |
| N77 | A client locks the pointer and the pointer is on its content; raw motion from the host; Alt+F; the host lets the pointer go; locked again, then another window takes the focus | Live asks its host to hold the pointer (locked); the client gets the motion as relative motion; Alt+F fills and the client gets no F; letting go frees the grab and unlocks the client; a focus change releases both |
| N78 | The globals a client sees (`n78_the_globals_are_the_documented_ones`) against the `globals` block of `specs/floor.md` (part 1) ("What apps need") | The same interfaces and versions; those marked `gpu` or `xwayland` are not given to a plain client without a GPU |
| N79 | Set a FIFO barrier on one content commit, submit a later commit with `wait_barrier`, and return the first frame only after the wait is observed | The later commit remains blocked while the first frame is held by Live, then is emitted after the exact first frame is consumed and Smithay's transaction queue is awakened |
| N80 | An exclusive layer maps, then the physical session pauses and resumes | The layer loses keyboard focus, queued keys are rejected without disconnecting it, and focus plus key delivery return after resume |
| N81 | An on-demand layer maps, then Live explicitly focuses it | It remains unfocused until selected, then receives the keyboard and its keys |
| N82 | A layer creates a popup through `zwlr_layer_surface_v1.get_popup` | The popup is configured, told over its layer surface with a picture of its own, and closes cleanly |
| N83 | A physical-session pause withdraws an exclusive layer's keyboard | Repeated pause is idempotent; input is isolated while paused and effective focus is restored on resume |
| N84 | Opt-in text input is enabled, then the seat pauses, resumes and loses focus | `zwp_text_input_v3` leave and `zwp_input_method_v2` deactivate/done are paired exactly once per transition; clients stay connected and re-enable successfully after resume |
| N85 | An IME commits with a stale serial, then disconnects and is replaced | The text client receives a discard serial for stale state, remains connected, receives the valid serial, and reactivates with the replacement IME |
| N86 | A client starts a drag with a committed icon offset, then drops it | The icon is emitted above client surfaces at pointer plus `wl_surface.offset`, remains pointer-transparent, and closes exactly once on drop |
| N87 | A client destroys its drag source while the pointer button remains held | The icon is removed through the same idempotent teardown path without a stale detached surface |
| N88 | A physical-session pause occurs during a client drag | The DnD grab is withdrawn and the icon is removed without retaining content across the pause boundary |
| N89 | On this machine's GPU: an SHM root with an SHM child at (24,18), then a child-only update (`n89_with_a_gpu_a_shared_memory_tree_is_composed_on_the_gpu`) | Both trees are composed on the GPU and none on the CPU; readback finds the child's new grey and the root pixel unchanged |
| N90 | On this machine's GPU: a shared-memory window commits only frame callbacks, ten times (`n90_callback_only_commits_never_blank_a_shared_memory_window`) | Every host frame still gets the window's texture: the root-only control frames never bring up the placeholder |
| N91 | On this machine's GPU: a window's child surface draws, unmaps and draws again, the pattern of a popup or tooltip closing on focus loss (`n91_a_tree_that_shrinks_and_grows_again_keeps_its_picture`) | Every host frame has a picture; the root alone is composed from Live's retained part, without the child; the regrown tree composes with the new child; no composition fails |
| N92 | On this machine's GPU: a window with a child surface is resized by hand in six steps, the client redrawing its root at each size (`n92_a_tree_resized_by_hand_never_shows_the_placeholder`) | Every host frame has a picture; each step is laid out at its new width; no composition fails and nothing is withheld |
| N93 | A client destroys a GPU buffer it committed before Live's next host frame (a swapchain made again on resize) (`n93_a_buffer_destroyed_after_its_commit_is_still_shown`) | The waiting frame is still imported and shown; its planes are never found gone |
| N94 | On this machine's GPU: a window grows a GPU subsurface while the seat is on another console, then commits its root alone after the seat is back (`n94_a_part_first_shown_during_a_pause_is_drawn_after_resume`) | Live holds the part and the window is drawn whole without the client drawing it again |
| N95 | On this machine's GPU: a shared-memory menu (an XDG popup) opens over a window (`menus::n95_a_menu_is_drawn_over_its_window`) | The menu is shown over the window where the Floor placed it |
| N96 | On this machine's GPU: a DMA-BUF menu over a DMA-BUF window (`menus::n96_a_gpu_menu_is_drawn_over_a_gpu_window`) | The menu is drawn where the Floor placed it, and not dismissed |
| N97 | On this machine's GPU: a menu opens after a VT switch away and back (`menus::n97_a_menu_opened_after_a_pause_is_drawn`) | It is drawn: the pause leaves nothing that stops a new part |
| N98 | On this machine's GPU: a menu with its own shadow over a window whose shadow is outside its geometry (`menus::n98_a_menu_with_its_own_shadow_over_a_window_with_a_shadow_is_drawn`) | The menu's geometry, not its shadow, lands where the Floor placed it |
| N99 | On this machine's GPU: a menu commits empty with a frame callback and draws only when it is answered (`menus::n99_a_menu_that_waits_for_a_frame_callback_is_drawn`) | The callback of a menu with no picture yet is answered, and the menu is drawn |
| N100 | On this machine's GPU: a DMA-BUF menu over a window whose page is a subsurface covering it (`menus::n100_a_gpu_menu_is_drawn_over_a_window_whose_page_is_a_subsurface`) | The menu is drawn above the page |
| N102 | On this machine's GPU: a DMA-BUF menu over an opaque (XRGB) window and page (`menus::n102_a_gpu_menu_is_drawn_over_an_opaque_page`) | The menu is drawn above the page |
| N103 | On this machine's GPU: a menu draws its popup surface again after its first frame (`menus::n103_a_menu_drawn_again_shows_its_new_content`) | The picture shows the new content |
| N105 | On this machine's GPU: a shared-memory menu over a GPU page inside a shared-memory root with its shadow outside its geometry, the page committing every frame (`menus::n105_a_menu_stays_over_a_page_inside_a_shadowed_shared_memory_root`) | The menu stays drawn over the page in every frame |
| N106 | R04: a client rewrites a GPU root buffer after it was released, and the root is kept (`n106_a_released_gpu_root_rewritten_by_its_client_stays_as_it_was_shown`) | The kept root shows Live's snapshot, not the new pixels |
| N107 | R02, R03, R05: child commits made while Live does not draw (`n107_child_commits_made_while_live_does_not_draw_show_the_newest_and_release_the_rest`) | They coalesce: the newest is shown over the kept root and every superseded buffer is released |
| N108 | R06: a menu opens over a window shown by direct scanout, then closes (`menus::n108_a_menu_over_a_directly_shown_window_ends_direct_scanout_until_it_closes`) | Scanout ends while the menu is open, the window is composed with it, and scanout may return once it is gone |
| N109 | A28c: the picture store's inspection of a window with a menu (`menus::n109_the_picture_store_reports_a_windows_parts_with_its_menu`) | It lists the window's desktop surface and both parts, the menu where it is |
| N110 | A28d: the Debug mode's Floor report (`n110_the_floor_reports_its_windows_over_the_message_boundary`) | It asks the Floor over the message boundary and shows the open window, its shell, its client and its configure handshake |
| N111 | On this machine's GPU: a menu draws its content in a subsurface of the popup surface, as GTK and Firefox do: a desynchronized one, then a synchronized one (`menus::n111_a_menu_drawn_in_a_subsurface_of_its_popup_is_drawn`) | The content is drawn over the popup on its own commit, the popup beside it; the synchronized one with the popup's commit (A22) |
| N112 | On this machine's GPU: a menu, then three submenus, each a popup of the one before (`menus::n112_submenus_opened_from_a_menu_at_any_depth_are_drawn`) | Every level is drawn where it was placed, above its parent, none dismissed (A36) |
| N113 | The Floor: a menu and its submenu, opened without a grab as Firefox opens them; a press in their window, then one on another client's window (`n113_a_press_closes_every_menu_but_those_of_the_window_it_lands_in`) | The press in their own window leaves both open (the client's to handle); the press on the other window closes both, and that window still gets the press (A37) |
| N114 | The Floor: the pointer leaves the menu's window, then Live reports a press on no client window (`n114_a_press_outside_every_window_closes_every_menu`) | Leaving closes nothing; the press closes every level (A37) |
| N115 | Live: a menu and its submenu, then a press on the window's content, then one on its resize edge (`menus::n115_a_press_on_lives_own_interface_closes_the_clients_menus`) | The content press reaches the client and closes nothing; the edge press (Live's own interface) closes every level (A37) |
| N116 | A Wayland app asks to be fullscreen before its first commit, over a window already open (`fullscreen::n116_a_wayland_app_asking_fullscreen_from_the_start_opens_fullscreen`) | It opens fullscreen and focused, told the whole output (A34) |
| N118 | A window says it is a game before it opens (`wp_content_type_v1`), then video, commits that change nothing, then nothing again; and a window that never says (N118b) | `FromFloor::Content { Game }` right after `Opened`, not before; video with its commit, not before; nothing; `None`; never announced |
| N119 | Through nested Live: an app that says game opens, then disconnects | Live's pictures know it as a game; forgotten once it closed |
| N120 | Through nested Live with `wp_presentation` on: two commits with feedback, each shown by a refresh built from Live's own store (`presentation::n120_feedback_follows_the_generation_the_floor_queued_at_commit`) | Each refresh completes its own commit's feedback with the time and sequence given: the generation Live reports is the one the Floor queued at commit (A56). The vblank time is supplied by the test; a real vblank needs the GPU session probes. |
| N121 | The same, on a window with a subsurface (whole-tree frames): two commits with feedback and no refresh between them (`presentation::n121_a_frame_replaced_before_a_draw_ends_its_feedback_at_once`) | The first commit's feedback ends discarded at once, from the store's report of the replaced frame; the refresh then presents the second (A56) |
| N122 | The Floor at scale 1.5: a window of a client with fractional scale, and one asking to be fullscreen, from its first commit to its second picture (A44; `tests/outputs.rs`) | Told its scale before it draws; one `wl_surface.enter`, after its first content |
| N123 | The output changes twice while a window has nothing drawn | The window learns the last scale and enters once, after its content; a surface with no role never does |
| N124 | A window takes its content away, twice; one does with its menu open; another's role is destroyed under its surface | One `leave` each, the menu's too |
| N125 | A menu whose role is destroyed and surface kept; a layer surface mapped, unmapped, mapped again, then its role destroyed | Each enters with its content and leaves once each time it loses it |
| N126 | Eight menus opened and closed, by: role then surface, the role alone, the surface first, disconnecting; a menu closed before its open submenu; a layer surface's menus, closed by themselves and with the layer surface's role (`server/state/output_tests.rs`, on the Floor's own state) | The output's set of surfaces does not grow: the menu, and any opened from it, is gone from it at once, and nothing is left once the client is |
| N127 | Two X11 windows (XWayland on its own display): another surface takes the place of an open window's, then the window is unmapped | The replaced surface leaves the output, then the window's own |
| N128 | A client binds an output again once its window has content, and again once it has none | Told at once that the window is on it, and that it left; nothing for the empty window |
| N129 | A menu's role is destroyed, and its surface made a menu again elsewhere (`tests/server.rs`) | The window is drawn without the first menu; the second is drawn and takes the pointer where it is |
| N140 | A69, read from the Debug mode's Floor report (`tests/pictures.rs`, as are the rows to N155 but where said): a menu closed while Live holds the frame that shows it, by role then surface, and by the role alone; the frame comes back, then the window is unmapped | Nothing is lent once the frame is back, and nothing charged once the window is unmapped |
| N141 | A window unmapped while its picture is out | Charged until the frame comes back, then nothing is |
| N142 | A subsurface unmapped, or destroyed, while its picture is out | As N140 |
| N143 | A toplevel's or a layer surface's role destroyed and its surface kept: with the picture back at the Floor, and with it out | Nothing charged once the window is gone and the picture is back |
| N144 | A frame returned twice, with another picture out; a frame returned for another window; a frame with wrong part ids | The second return, and the wrong window's, settle nothing; a lending is settled by its number, whatever the part ids say |
| N145 | A client disconnects with the pictures of its six subsurfaces out | They stay charged until the frame comes back, then only the other client is |
| N146 | A window unmapped, then mapped again at another size, its old picture still out | The late return settles the old picture alone: the new one stays out, the next commit waits for it and is read into it |
| N147 | Menus of 16 MB opened and closed with their frame out, more than the client's 512 MiB in all | The client goes on, and nothing is left charged |
| N148 | A window resized, twice, while its picture is out | Each picture is charged its own size until it is settled |
| N149 | A drag icon dismissed while its picture is out | Charged until the frame comes back |
| N150 | The lending ledger alone (`server/state/pictures.rs`): numbers made up, used before and for another window; one picture lent again and again | A number settles its own lending, once, and is never given again; the picture is charged once |
| N151 | A window's content becomes a GPU buffer while its picture is out | The picture is not kept when it comes back, nor charged |
| N152 | A toplevel's role destroyed while Live has its frame, its callback unanswered and its presentation feedback waiting; a layer surface's role destroyed (`server/state/removal_tests.rs`, on the Floor's own state) | The feedback is discarded, and no record is left under the window's number |
| N153 | While a window's picture is out: a GPU buffer, then a shared-memory one that changes a corner; and a shared-memory buffer, then a GPU one | The next picture is read whole, not into the older one; the buffer that waited is released and never shown over the GPU one |
| N154 | A toplevel's role destroyed while a buffer waits for the picture that is out | The client has the buffer back |
| N155 | An input method's popup dismissed, its parent having lost the keyboard, while its picture is out | Charged until the frame comes back |
| N156 | With a menu open and nothing else due (`tests/server.rs`): the window commits a GPU buffer, with and without a frame callback; the menu does, the window idle; a GPU buffer comes while the window's picture is out and a shared-memory buffer waits for it | One frame for each commit, with that buffer and the other part kept; the late picture's return sends nothing |
| N157 | Live says the pointer's place again before each turn of the wheel and each press and release, the pointer standing still; then a real move, a leave and the same place again, and a menu opened under the still pointer; a leave with a button held and the old place again, before or after the release (A47) | The wheel with no motion, after a click and with a button held too; one motion for the move; an enter after the leave; the menu takes the next turn; the client is told the place it left, so a click lands there |
| N158 | A move of the mouse with its relative motion; then one against the screen's edge, which moves no pointer (A47) | One pointer frame each: the place and the relative motion together, then the relative motion alone |
| N159 | A menu's grab or a drag keeps the pointer from the window under it; the menu's client closes it by itself, the pointer leaves and returns to the same place, or the seat pauses and resumes; then the wheel or a right click at that place (A47) | The window under the pointer gets it, and the menu a right click opens stays open |
| N160 | Through real XWayland (`server/state/removal_tests.rs`, on the Floor's own state): an X11 window destroyed while open, unmapped or withdrawn first, a new one made at once with its X11 id; one hidden, shown and hidden again, then destroyed; one with the keyboard destroyed while Live has its picture (A46) | Closed once for each time it was open, and gone; the new one is a window of its own; the keyboard is nobody's, and nothing is kept or charged once the picture is back |
| N161 | A menu that takes the grab and is not under the pointer is closed by its client (Escape); then a press and a drag on the same window, the pointer not moved; the same after a key went to the menu (A47) | The drag starts; the keyboard is back in the window with no further input |
| N162 | A model (`server/state/pointer_tests.rs`): 400 seeded sequences of ten steps with two apps (move, press, release, wheel, menus opened and closed by their app, a press outside or Escape, drags, leave and return, pause and resume, a window closed or moved, a page in a surface of its own shown above or below, taking the pointer or not, and closed), each run with every place told and with only the new ones; `POINTER_SEQUENCES` runs more (A47) | Each app is sent the same buttons, wheel, keys, enters, leaves and drags, at the same places: all but the repeated motions. A difference is printed with the fewest steps that show it |
| N170 | On this machine's GPU, no video memory for one window's content (`MemoryFault`: the window's work replaced by a texture over the device's limits inside Live's error scopes, taken for no memory, D109): its first picture, then a picture while it shows one, then a picture that changes only a corner once memory is back (A76) | No picture at first and the host goes on; its next picture once memory is free; while refused it keeps the picture it had; the corner-only picture shows whole, since the refused upload left the rest behind |
| N171 | The same fault while a window adds a child surface, drawn once and never again (A76) | While refused the window keeps its picture without the child; once memory is free the child shows with no further commit (Live asks the Floor for the window's content again) |
| N172 | The same fault while a window's child surface grows (its larger texture refused), then the window commits only its root (A76) | The child shows at its new size with its new picture: never its old texture stretched, never blank |
| N173 | The same fault while a window shows GPU buffers (DMA-BUF): one buffer committed during it (A76) | The window keeps the buffer it showed, the refused one goes back to its client, and once memory is free the client's next commit of the same wl_buffer shows (Live kept its planes, which the Floor sends with the first commit only). Without kept planes: it never shows |
| N174 | The same fault while a window adds a child surface; after 0.15 s without commits the window is asked for again and that resend is refused too; then its root commits every frame, and memory comes back (A76) | The child shows though a frame of the window always waits. With the ask only on a frame-less picture: it never shows |
| N175 | Every descriptor of the process in use (its soft limit lowered to 128), an app connects; 0.8 s later descriptors are freed (A75, `tests/descriptors.rs`) | The server goes on and spends under 0.2 s of CPU meanwhile; the app gets in and its round trip is answered. Before A75: the session ended (`Too many open files`) |
| N176 | A process whose soft limit is 200 raises it, then starts `cat /proc/self/limits` directly and through `sh -c`; it raises it again (A75, `tests/descriptors.rs`) | Its soft limit is the hard one, and both programs read 200; the second raise changes nothing |
| N177 | With a soft limit of 256 (a cap of 64), one client makes 64 `wl_shm` pools, then a 65th; another client then makes a pool and a buffer (A75, `tests/descriptors.rs`) | The 64 are kept (the server holds their files); the 65th is `wl_shm.invalid_fd` and its client is cut off; the other's round trip is answered and the files of the first are given back |
| N178 | R04: a window's GPU root and GPU child composed as a tree, the device not polled afterwards so the GPU's completion is held back, then polled (`gpu_tree::n178_gpu_tree_buffers_go_back_only_once_the_gpu_is_done_with_them`, on this machine's GPU) | Neither buffer goes back to its client while the completion is held, though the Floor and the client talk; both do once the device is polled. With the frame returned at once: both go back before the GPU is done |
| N179 | R09: ABGR and XBGR DMA-BUFs in one tree: an XBGR root (red, spare byte 0), an ABGR child (blue, half alpha, premultiplied) and an XBGR child (green, spare byte 0x40) (`gpu_tree::n179_abgr_and_xbgr_buffers_are_read_in_their_order_and_xbgr_is_opaque`, on this machine's GPU) | Each is read in its own channel order; the XBGR parts are opaque (their spare byte is never alpha) and only the ABGR child is blended. Without alpha forced for opaque formats: the root reads with alpha 0 |
| N180 | A clipboard tool with no window copies, clipboard and primary selection (A85, `tests/clipboard.rs`) | The app with the keyboard is offered it and reads its bytes; no window opens |
| N181 | An app copies; a tool that never has the keyboard pastes, both selections (A85, `tests/clipboard.rs`) | The tool reads the app's bytes; no window opens |
| N182 | The real `wl-copy` and `wl-paste` on the test's own socket (A85, `tests/clipboard.rs`, ignored: needs wl-clipboard) | The text comes back and neither opens a window |
| N183 | Live's GPU says 256 MiB, then says nothing; each time a window commits a 4096x4096 GPU buffer (64 MiB), then a second (A77, `tests/dmabuf_budget.rs`) | With 256 MiB an app's share is 64 MiB and the second is not shown; with nothing said (2 GiB assumed, 512 MiB a share) both are |
| N184 | Two X11 apps (two X11 connections whose process is not known) each map a window on the test's own Xwayland; one app is then charged its whole share of the GPU buffer budget (A77, `state/x11_budget_tests.rs`) | Each window's GPU buffers are charged to its own app, past its share the one is refused and the other still gets a whole share; so are its pictures (A93) |
| N185 | On a 256 MiB GPU an app holds its whole share and commits 30 GPU buffers more; on another, two apps hold the whole budget and a third and a fourth commit 30 each (A77, `tests/dmabuf_budget.rs`) | Live is told once each time: that the first app's own share is full, and that the total is, with the title and app id of the first refused; none of the 90 is sent |
| N186 | A refused buffer waits, then room comes free: the app destroys an older buffer; another app leaves while the window had not opened yet; the same for a child surface; Live's GPU is offered again with more memory. Then a refused buffer is followed by another, by a shared-memory picture, by unmapping, or is destroyed; and one waits on two surfaces (A77, `tests/dmabuf_budget.rs`) | Each waiting buffer shows without another commit, and the unopened window opens; a buffer out of date goes back to its app, once, when no surface waits for it, and a destroyed one is never sent |
| N187 | An app refused every 5 s for 500 s, one that waits idle for 1000 s, then one quiet for longer than 10 s; a new app refused each second for a minute; and a new app refused at the total every 5 s (A77, unit tests in `state/room/tests.rs`) | One episode while it is refused or waits, a new one after the quiet time, each app its own; quiet apps are forgotten; two messages are never closer than 10 s, and what came too soon is told later if it goes on; the total is one episode for every app |
| N188 | On a 256 MiB GPU an app past its share commits 30 buffers more through Live; its notice is dismissed and it commits 30 again; and notices for names that are empty, long, on many lines or hold bidirectional and zero-width characters (A77, `tests/nested/room.rs` and unit tests in `no_room.rs`) | One notice with the first refusal, none after; it names the app on one short line and says whose window to close |
| N189 | As N64, for a commit Live was not sent yet: its buffer is already held 16 times, by commits made before explicit sync (A77, `tests/server.rs`) | The commit shows once Live gives an older one back, and its release point is signalled when Live gives it back |
| N190 | On a 256 MiB GPU a client connects, fills its share, is refused and leaves, ten times (A77, `tests/dmabuf_budget.rs`) | Live is told once |
| N191 | As N64, for a commit that waits for room in the GPU buffer budget (A77, `tests/server.rs`) | It shows when room comes free after the render node was opened again, and its release point is signalled when Live gives it back |
| N192 | On the test's own Xwayland an X11 app's window has one GPU buffer charged and one waiting for room (made by the test, as XWayland's driver would); Xwayland is killed (A77, `state/x11_budget_tests.rs`) | Nothing stays charged, waits or is known of either |
| N193 | The total is full and an app waits for it, told; an open window of another is refused, then a third app's window cannot open. And an app whose window cannot open, its own share being full, is refused right after another app's message (A77, `state/room/tests.rs`; the time between messages is made to pass) | Live is told of each closed window once, at the refresh tick, when 10 s have passed since the last message and not before; not of the open one |
| N194 | A buffer is held by Live 16 times and committed once more, which is not sent; Live gives all 16 back (A77, `tests/server.rs`) | The last commit shows, and the client gets `wl_buffer.release` only once Live gave that one back, once |
| N195 | As N64, for a commit of a synchronized subsurface whose acquire point has come and whose parent commits only after the render node was opened again (A95, `tests/server.rs`) | Its buffer shows, and its release point is signalled when Live gives it back |
| N196 | As N61, for such a commit whose surface is destroyed before its parent commits (A95, `tests/server.rs`) | Its release point is signalled |
| N197 | One old opening of the render node is kept over five reopenings; then 64 are kept, one of each (A96, `state/explicit_sync/tests.rs`) | Two are open, then one; never more than 32, and the next comes once they close |
| N198 | A client that may hold 64 files makes and destroys 64 DMA-BUFs three times, then adds 65 planes to parameters no buffer is made of (A94, `tests/descriptors.rs`) | The buffers are fine; at the 65th plane it is cut off and its files go back; another client goes on |
| N199 | As N198 with timelines of explicit sync (A94, `tests/descriptors.rs`) | The same |
| N200 | The shared-memory share holds one picture and an app draws its window larger, then with one that fits; a child surface has no room; the waiting buffer is destroyed (A93, `state/room/tests.rs`) | The client is not ended: the window keeps its picture, Live is told, frame callbacks go on, and the newest buffer shows once there is room and goes back |
| N201 | On the test's own Xwayland an X11 app at its share of the shared memory maps another window (A93, `state/x11_budget_tests.rs`; skipped without Xwayland) | The window waits, every other X11 window stays open, and it opens once the limits are raised |
| N202 | One process opens two windows over two X11 connections and two over two Wayland connections (A94, `state/x11_budget_tests.rs`; skipped without Xwayland) | One payer is charged for all four: the process |
| N203 | Live holds a commit while the render node is opened again; the client destroys the timeline; the node is opened once more (A95, A96, `tests/server.rs`; skipped as N56) | The release point is signalled when Live gives the buffer back |
| N204 | On a synchronized subsurface a commit with points, then one without; the parent commits (A95, `tests/server.rs`; skipped as N56) | The first one's release point is signalled then, though the second's buffer is shown on |
| N205 | A surface is given a second explicit sync object and commits five buffers, each with a timeline destroyed at once, before its parent commits (A94, `state/explicit_sync/tests.rs`) | The timelines' files are counted while the commits are kept, and all but the last are signalled once the parent commits |
| N206 | Such a surface is destroyed while something keeps a handle of it (A95, `state/explicit_sync/tests.rs`) | No release point is kept, and one opening stays |
| N207 | A GPU buffer is refused, then a shared-memory one of the size shown before comes with a pixel of damage (A93, `state/room/tests.rs`) | The picture is read whole: no old pixels |
| N208 | One shared-memory buffer waits for room on a child and shows on its window (A93, `state/room/tests.rs`) | It goes back once, after both |
| N209 | A menu holds the grab; a right click in another client's window closes it and that client opens its menu with that press; then the same back in the first window (A79) | Each menu opened by the press that closed the other takes the grab and stays |
| N210 | As N209, the window pressed having a menu of its own without a grab (A79) | That menu stays: only the other client's closes |
| N212 | On this machine's GPU: a shared-memory window commits a new window geometry without a buffer (its right half), then all of it again; alone and with a child surface (A02, `nested/crop.rs`) | The right part's pixels each time, nothing uploaded, no failed composition |
| N213 | As N212: a window with a shadow outside its geometry changes 4 by 4 pixels (A02) | They show in their place, and only they are uploaded |
| N214 | A shared-memory window sets a geometry inside its buffer, then commits others without a buffer, one past it (A02, `tests/server.rs`) | The picture is lent whole with the crop in its layout; then only the layout changes; the last leaves what is shown |
| N215 | On this machine's GPU: a child's larger GPU buffer is destroyed before the Floor sent it, and the window draws on (A02, `nested/crop.rs`) | The window shows what is drawn; the child stays as it was |
| N216 | As N170: a lone window's next picture, of the same logical size at another scale, is refused (A02, A76) | Every host frame shows the picture before, none the placeholder |
| N217 | A lone window shows a GPU buffer, sets its geometry to the right half without a new one, then to all of it (A02) | The right part each time; scanout only while it is whole |
| N218 | A child whose buffer cannot be imported comes in the frame that changes its window; the child's next buffer is good (A02) | The change is shown |
| N220 | A menu with a submenu, both past their window's frame; the menu is closed, the window unmapped, or its role destroyed (A15, `tests/server.rs`) | Live is told that the submenu closed, then the menu |
| N221 | A menu mostly past its window's corner; the window moves inside the output, then to its edge (A15) | Its place in the window is told once while it stays, and again when the output's edge moves it |
| N222 | Through Live: a menu at its window's corner, over the window beside it; a press on the part outside (A15, `nested/menus.rs`) | It is drawn whole and above every window; the press is the menu's, and the other window hears nothing |
| N223 | A client opens 40 submenus in a chain, then unmaps its window (A15, `tests/server.rs`) | The chain ends at a limit; all are told that they are done, at once |
| N224 | One client opens 300 menus; another opens one (A15) | The first meets its limit; the other's opens |
| N225 | Through Live: a press opens a menu that takes the grab; the pointer is dragged into it and let go (A15, `nested/menus.rs`) | The menu hears the pointer and the release |
| N226 | A menu is closed by its client while it is pressed (A15, `nested/menus.rs`, `nested.rs`) | The Floor hears the release once; the window has the pointer at once and the next click |
| N227 | A menu asks for the grab with the press of a key; another client asks with the same press; then a click, a key and the click's menu; then an old key after the person turned to another app (A98, `tests/server.rs`) | The first and the click's take the grab and stay; the other client's and the old key's are dismissed |
| N228 | A desktop ends while a program runs behind a shell that ends first; others whose launcher has ended, one of them stopped; another ignores the ask (A100, `nested.rs`) | The first is waited for and saves while its display's socket is still there; the launchers' apps are asked and save; the last is killed after the wait |
| N229 | Two frames without an answer, one overdue, as the output starts afresh; their answers come later (A64, `session_host/state/tests/submit.rs`; the record alone: `livspeil-ui-compositor/src/flight.rs`) | The Floor hears once of each window's content, also what both carried; the late answers tell it nothing |
| N230 | An app's buffer given to the screen as it is; its answer comes after the deadline and says that it was never shown (A64, `session_host/state/tests/unshown.rs`) | Live composes a frame; a buffer that was shown draws nothing |
| N231 | A process that listens is sent `SIGINT`, `SIGTERM` or `SIGHUP`, `SIGHUP` right after it, and the signal again later (A100, `crates/livspeil-live/tests/stop.rs`) | It is told and goes on, both together being one request; the later one ends it at once with code 130 |
| N232 | A press in the window without the keyboard, plainly and with another app's menu open (A99, `crates/livspeil-live/tests/nested`) | Its app has the keyboard before it hears the press; the menu closed |
| N233 | A surface that is a part of its texture, at its size, larger and smaller, with another colour all around the part (A97, `livspeil-ui-render/tests/gpu_vs_cpu.rs`) | Only the part is seen, to its edges |
| N234 | A lone window whose GPU buffer is cut from the start sets another geometry of the same size, twice, without a buffer (A97, `crates/livspeil-live/tests/nested/crop.rs`) | The other part is shown each time; Live has no texture for it; no scanout |
| N235 | New pictures, whole and in part, set on a lost device (A97, D107, `livspeil-ui-render/tests/gpu_vs_cpu.rs`) | No panic: the host ends the session in order |
| N236 | One GPU buffer committed 40 times without waiting for it back, in a cut window and in a whole one (A97, `nested/crop.rs`) | Each commit shows; the buffer is never given back while shown |
| N237 | A cut shared-memory window draws anew with another geometry, in one commit with a child whose GPU buffer cannot be imported (A97, `nested/crop.rs`) | The new picture is never shown cut as the old one was |
| N238 | Fill a floating window and restore it, its app answering each size (A112, `nested/motion.rs`) | Growing: the app is asked once, for its place, its picture is there from the next frame and covers the window while the frame comes to it. Shrinking: it keeps its picture, cut off at the frame, and is asked for its place when the window is there. Never scaled, never by hand |
| N239 | Fill a window and restore it after 8 frames (A112, `nested/motion.rs`) | It keeps the picture it drew for the screen, which covers it all the way back, and is asked for its place when it is there |
| N240 | Make a window smaller than its app draws (A107, `nested/motion.rs`) | The picture is at its own size all the way, cut off at the frame |
| N241 | Fill a window whose app does not draw again (A112, `nested/motion.rs`) | The window goes its way with the old picture at its own size, the frames end when it is there, the app hears where it is, and when it draws its picture is there |
| N243 | Point into a window that grows (A107, `nested/motion.rs`) | The app hears the point of its own surface that is seen under the pointer |
| N244 | Resize a window by its edge with an app that does not draw, let go; again, and give up with Escape (A112, `nested/motion.rs`) | Asked for the sizes the pointer gives with `resizing`, then for where it is; the picture stays at its own size; given up, it keeps the picture it has on the way back and is asked for its place when it is there |
| N245 | Catch a window by its title bar on its way to another size, drag it, let it go (A112, `nested/motion.rs`) | In the hand it keeps the size it has, and its app is asked for that; let go, for its place |
| N246 | Send a window to a workspace where it has another size (A107, `nested/motion.rs`) | It leaves at its size with its picture, and its app is asked for the new size only then |
| N248 | Hold a tile by its title bar while another window opens beside it (A107, `nested/motion.rs`) | Its app is asked for nothing while it is held, and for the smaller place when it is let go |
| N249 | A tile whose width is no whole number, at scale 1.5, back to floating (A112, `nested/motion.rs`) | Its picture covers it all the way, and its app is asked for one size other than the one it has |
| N250 | A tile shrinks beside a new window that has the keyboard; press into it while it is on its way, and draw no frame (A107, A99, `nested/motion.rs`) | Its app has the keyboard before it hears the press |
| N251 | A client answered its size; it is told it lost the keyboard and draws nothing; then a new size, and another (A107, `state/configure_tests.rs`) | The first new size goes at once; the next waits for the answer to that one, also when the keyboard changes again meanwhile |
| N252 | A key held in an app while a menu of Live's opens, let go there or after it, another pressed there; the same with the launcher, and the modifier of its key, let go in it (A116, D122) | The app keeps the keyboard while the menu is open and hears only what was pressed in it to begin with; the launcher takes it and gives it back; a key let go meanwhile is not down then, one still held is; its window stays the one in use and is configured no more |
| N253 | The launcher over an app that has locked the pointer, the mouse moving on before the launcher is drawn and while it is open, also with a button held; Escape | The pointer is free and the app is told, for as long as the launcher is open; the app has it locked again at once |
| N254 | An app's menu open: a key of the app's, then the launcher's | The menu stays; it closes |
| N256 | An app says where its window's menus are before the window opens, then says the same, another place, hides the window and shows it again, and takes it back (`crates/livspeil-floor/tests/app_menu.rs`) | Live hears it once the window is open, each change once, and again for the window shown again |
| N257 | A second object for the same window, the first one speaking again and going; an empty or over-long address | The last one made speaks for the window; the menus are nowhere |
| N258 | A page in a surface below the window's own, which leaves the page's place out of its input region (Ardia, A120); a drag out of the page; the wheel; the same in a window with a shadow around it | The sidebar's places are the window's, the page's the page's, each in its own coordinates; the drag stays the page's until the button is let go |
| N259 | A surface above the window's own takes the pointer everywhere, then nowhere (a video, Firefox); then the window's takes it in one corner only | The surface above has it up to its last pixel; then the one below; then nobody, and nobody hears the press |
| N260 | The page appears, moves and goes under a pointer that stays | At the next place Live says, whoever is on top there has it |
| N261 | The page locks the pointer, the pointer beside it, on it, and the keyboard gone | Locked only while the pointer is on the page and its window has the keyboard |
| N262 | A menu is dismissed by a press in its window, and the press goes on as a drag past the window's edge | The surface that heard the press has the pointer until the button is let go, and hears that |
| N263 | A press opens a menu; the pointer goes into the menu, back, and past the edge of both, where the button is let go | The menu has it, then the window, which hears the button |
| N264 | The pointer a fraction of a pixel past the window's edge; then on a part of a page that sticks out of the window | The last pixel has it; nobody does |
| N265 | An X11 overlay whose input shape is empty (`server/state/output_tests.rs`) | It still has the pointer for the Floor: XWayland finds the X11 window that takes the click |
| N266 | A page (a GPU surface of its own) is taken off its window and put back without being drawn again: at once, with the window drawn anew or on the screen as it is meanwhile, and before Live drew the page's last picture (A123) | The page is as it was, and no composition fails |
| N267 | A page draws while it is off its window; then it shows nothing, and is put back | Its new picture; then no page |
| N268 | Live's pictures are lost, and the page's buffer went back to its client long ago | The window goes on without the page, and has it again once the page is drawn |
| N269 | 18 surfaces drawn and taken off, one after another; the oldest and the newest put back, taken off again, put back, then destroyed | A frame names the 16 that were on the window last; the oldest is lent again, whole, the newest kept; one destroyed is not named |
| N270 | Live lost one of a window's two pages and says which parts it has | Only what it does not have is lent again |
| N271 | The GPU has no memory for another surface of a window with a page, then has it | The page is seen all along; then the other surface too |
| N272 | A page is refused memory when it is off its window already | The window is shown without it |
| N273 | Live lost the picture of a window whose page is off it | It is lent again, whole |
| N274 | 18 surfaces drawn and taken off while Live returns nothing; the oldest put back before its picture is returned | Never more than 16 are named; the oldest comes whole once its picture is back |
| N275 | Live asks 20 times for a buffer that it shows | It comes each time, and one release gives it back |
| N276 | An imported buffer is committed once more and destroyed before it is drawn, by Live or on the screen as it is | The last commit is shown |
| N277 | An app asks to be minimized before it is mapped, then after | Only the second is told |
| N278 | A real app minimizes itself; the person shows it; it is fullscreen and minimizes itself again | It is put away without the keyboard; it has it again; it stays: a game does that when it loses the keyboard |
| N255 | The last app leaves with Alt and D held, which are let go before the next app opens (A116) | No key is down for the next app |

Not automated: `xdg_activation` (attention), app id changes, unmapping and
mapping again, the GPU upload itself (`Pictures` needs a device), and the
cases of M28 to M44 with real apps.


## X. XWayland (Linux)

`crates/livspeil-live/tests/nested.rs`: the fixture's Floor starts a real
Xwayland and an `x11rb` client connects to that display only. Skipped
without the Xwayland binary.

| Id | Case | Expected |
| --- | --- | --- |
| X01 | An X11 toplevel with a title; it asks for 420 by 260; an override-redirect window at (50, 60), 120 by 40, mapped then unmapped | A Live window with the title and its size plus the title bar; floating, it takes the asked size; the menu is a Live overlay at (50, 60), 120 by 40, drawn in the view, gone when unmapped, the window stays |
| X02 | Two X11 apps (two X11 clients behind the one XWayland), then a second window of the second (`fullscreen::x02_every_x11_app_takes_the_focus_as_it_opens`) | Each app's window takes the focus as it opens; the second window asks for attention (A34) |
| X03 | An X11 app with `_NET_WM_STATE_FULLSCREEN` set before it maps (`feh -F`), over another app's window; then a second window of it set the same (`fullscreen::x03_an_x11_app_that_starts_fullscreen_opens_fullscreen`) | It opens fullscreen, focused, sized to the output, in front, drawn without a frame; the second is refused and its state no longer says fullscreen (A34) |
| X04 | An X11 window sends the fullscreen message: add, remove, toggle, toggle (`fullscreen::x04_an_x11_window_follows_the_fullscreen_message`) | The desktop and the window's state follow each (A34) |
| X05 | An X11 app makes a window it never shows, then destroys it (`floor_report::x05_windows_an_x11_app_never_shows_are_reported_apart`) | The Floor report lists it under "X11 windows not shown", one row with its class, size and place; the windows count only what is open; destroyed, it is gone (A46) |
| X06 | An X11 app opens and destroys 20 windows (`floor_report::x06_destroyed_x11_windows_leave_the_floor`) | The report is as long as before the first. Before: all 20 stayed until the session ended |
| X07 | The X11 window with the keyboard is destroyed, another X11 app's window being open (`floor_report::x07_after_the_focused_x11_window_is_destroyed_the_next_has_the_keyboard`) | The next window has the focus on the desktop and the X server's input focus (A46) |
| X08 | The Floor's own XWayland is killed (SIGKILL) while an X11 window is open with the keyboard and pointer on it, then an X11 app opens a window (`crates/livspeil-floor/src/server/state/xwayland_tests.rs`, `x08_a_killed_xwayland_starts_again_and_x11_apps_open_on_it`) | Live is told it is down and starts again after 50 ms; by then the keyboard and pointer have no focus; the window closes; a new XWayland is ready and no dead server's serial names a surface; the new window opens. Before: no X11 app started until the next login (A78) |
| X09 | The same XWayland killed each time it is ready, with a give-up after 3 quick deaths (`x09_an_xwayland_that_keeps_dying_is_given_up_and_the_session_goes_on`) | Waits of 50 then 100 ms, then `GaveUp { deaths: 3 }`; a later start request starts nothing; a Wayland client is served (A78) |
| X10 | XWayland is stopped (SIGSTOP) at once after it is announced, then again after a new one has been watched for 0.9 s; each time the Floor asks it something through Smithay's window manager, reply limit 0.3 s (`x10_a_stopped_xwayland_holds_the_floor_no_longer_than_the_limit`) | The Floor is held less than 1.5 s (measured 0.45 and 0.6 s); the request fails; Live is told `Unresponsive` and a new XWayland starts; the stopped process is gone; a Wayland client is served. Before: every app froze for good (A78) |
| X11 | An X11 app grabs the X server and opens a window; while it holds the grab, the Floor asks the server through its window manager four times over four reply limits (`x11_a_held_server_grab_neither_holds_the_floor_nor_stops_xwayland`) | The window opens; each question is answered and holds the Floor less than the limit; XWayland is not stopped (XWayland 24.1 answers its window manager during a grab) (A78) |
| X12 | XWayland is stopped, then the Floor reads a mapping window's initial state (`x12_the_floors_own_question_to_a_stopped_xwayland_ends_within_the_limit`) | The read ends within the 0.3 s limit (measured 0.3 s); the server is cut off and started again (A78) |
| X13 | XWayland is stopped while the Floor does not wait on it, for four reply limits, then continued (`x13_a_stopped_xwayland_the_floor_does_not_wait_on_is_left_alone`) | Nothing is said and the Floor is not held; continued, an X11 window opens on it (A78) |
| X14 | An X11 app opens 200 windows, and XWayland is ended while their events are queued, three times (`x14_events_a_window_manager_left_queued_never_stop_the_floor`) | The Floor goes on answering. Before: its thread panicked asking for a window manager that was gone (A78) |
| X15 | The Floor's XWayland is killed and the restart's first start is refused; separately, the session's first start is refused (`x15_a_restart_that_cannot_start_is_tried_again`) | `Restarting { Exited, 50 ms }`, then `Restarting { Failed, 100 ms }`, then a new display where an X11 window opens; the first start's refusal is `CannotStart`. Before: the refused restart gave X11 up for the session (A78) |


## Q. Core and shell messages (D121)

`livspeil-shell-messages/src/channel/tests.rs` (Q1 to Q6) and
`livspeil-live/src/live/shell/tests.rs` (Q7 to Q18).

| # | Do | Expect |
| - | -- | ------ |
| Q1 | Connect, then change a title, the focus, close | The shell starts from everything and follows |
| Q2 | Tell what the shell knows | Nothing is sent |
| Q3 | A shell that does not read, 768 changes | The queue stays bounded; it reads one snapshot, and every answer after it |
| Q4 | A message is lost, then an answer comes | It keeps what it had, asks for everything, and hears the answer after it |
| Q20 | A request while 256 changes wait to be read | It is heard, and answered |
| Q5 | 64 requests, one more; a shell that asks and never reads | `Busy`; the core stops hearing it until it reads; no answer is lost |
| Q6 | Every message to bytes and back | The same |
| Q7 | Send a window away through the shell | "Done" is read after the change; the journal names the shell |
| Q8 | Ask about a closed window, a removed workspace, one no longer shown | `Gone`, `NotShown`; nothing changes |
| Q9 | Each request twice | As it was asked, not the other way round |
| Q10 | 100 steps of a drag | Nothing is told |
| Q11 | The area changes with no window open | It is told |
| Q12 | 60 random sessions of the person, apps and shell, with stale handles, read seldom | The shell's copy is the desktop |
| Q13 | Quit an app with windows on two workspaces | All of them close, no other |
| Q14 | Ask for 28 px, 65535 px and none at the top | 28, a quarter of the screen, none |
| Q15 | The pointer at the top edge with and without a fullscreen window, along the bar, off it, gone | The bar is called out over a fullscreen window only, and until the pointer leaves it; not still out the next time |
| Q16 | Every key named in the Window menu, for a window floating, filled and fullscreen | The desktop has it |
| Q17 | The launcher is opened and closed by the core and by the shell, twice each; the shell connects again | One state, the same for both; closed after connecting |
| Q19 | An app says where a window's menus are, then that it has none | The shell hears both, for that window only |
| Q21 | A window is put away and shown again through the messages | It is told of all the time, with whether it is shown and who had the keyboard last |
| Q22 | Windows are raised, put away and moved between workspaces | They are told in the order they were opened |
| Q18 | An app is asked for before Live can start any, before it is installed, then so that it starts, so that it fails, and as a command line | `NotHere`, `NotInstalled`, done, `NotStarted` with the reason, `NotInstalled`; the shell knows whether apps can be started |

## V. The menus of apps (D122)

`crates/livspeil-app-menus`: `src/service/tests.rs` and `src/layout/tests.rs`
(V1 to V14, V25 to V28, V33), `src/connection.rs` (V36), `tests/bus.rs` on a
`dbus-daemon` of its own (V15 to V19, V34, V35, skipped without one); `crates/livspeil-ui-widgets/tests/menu_changes.rs` (V20 to V24, V29 to
V32).

| # | Do | Expect |
| - | -- | ------ |
| V1 | A window with menus is shown | They are heard of first and then read; nothing is told before they are known |
| V2 | Open a menu that is empty until then, choose, close | The app is told, the menus are read again, and it hears each |
| V3 | A menu is empty, by a read from before and from after it was opened | Only the second says that there is nothing in it |
| V4 | The app does not answer when a menu is opened, ten times, then does | The menu says so, its menus stay, it is asked less often, and hears what it missed |
| V5 | An app says that it changed each time it is read, 1000 times | It is read together and less and less often; opening a menu does not wait |
| V6 | An app that registers its menus by its process: a second window, that one closed, another program's | The newest of its own; nobody else can take them back; none when it leaves |
| V7 | Two programs register menus for one X11 window | Its own process's, and none before that is known |
| V8 | 100 programs register 100 windows each, and a path that is none; a window registered again at the same place and at another | 64 of each and 1024 in all; there at once, since its process is known |
| V9 | Two windows with the same menus, another, and the first again | Told without reading, and as they were; the same items; an item of the first can still be chosen |
| V10 | The object is gone, another takes its place, an address that is none | No menus, asked again later; the new ones; none |
| V11 | Menus as VS Code and Qt send them | Their rows, with shortcuts, ticks and what is off |
| V12 | Words with marks, control characters, characters that turn text round, too many letters | Clean and cut |
| V13 | Lines at the ends, beside each other, beside rows that are hidden | One between two rows |
| V14 | 5000 titles, 5000 items, 20 levels, values of the wrong kind | Cut at 32, 2000 and 8; the nonsense is left out |
| V15 | An app on the bus registers, is opened, an item is chosen, it quits | As V2, through the bus; none when it is gone |
| V16 | The app signals a change | It is read again |
| V17 | An app that hangs has the keyboard, then another | The other's menus come at once |
| V18 | Another program is the registrar already | It keeps the name; apps with an address have their menus |
| V19 | The shell ends | The service's thread ends |
| V20 | A menu is open with nothing in it, and is filled; opened by the pointer and by a key | Not seen until then; with the key, its first item is highlighted |
| V21 | Items come and go above the highlight and in an open submenu; its item goes | The highlight and the submenu stay with their rows; the submenu closes |
| V22 | Another menu takes the place of the open one | The one is closed and the other opened |
| V23 | The titles change places, then the open one goes | The menu follows its title, and closes |
| V24 | Leave menus by resting on another item, Escape, Left, another title, a press outside | Each closed menu says so once |
| V25 | Back to an app that hangs by now, one of its menus is opened; an app that hangs before it was ever read | The menu says that it does not answer; there are none |
| V26 | Menus opened and closed ten times, then the app changes | The change is read as soon as ever |
| V27 | An app refuses ten times, then says that it changed, or registers again; one that says so and refuses for ever | It is read at once; less and less often |
| V28 | An app calls its items something else each time it is read, with one open | It is read with a pause that grows |
| V29 | An item with a submenu waits for the pointer to rest, Escape, the menu changes | Nothing opens, nothing breaks |
| V30 | A row comes in above the pointer between press and release: a click, and a press on the title let go on an item | Neither what was pressed nor what is there now is chosen; the menu stays |
| V31 | Another menu opens over the bar's, then the bar's menus change | It is left alone |
| V32 | A menu opened by a press and one that opened under a resting pointer, pressed (`Env::keys_return_to`) | Who watches the focus is never told that the keyboard is gone |
| V33 | The bus is there again, with a menu open that is filled, one that is not, and an app registered | The menus are told as they were; all of it is asked for again; an answer from before is none; who left is forgotten |
| V34 | Another program sends the service a message with a flag nobody knows, twice; a menu is opened; the app quits | It is the registrar again, the app need not register again, the menu is filled, and none when it is gone |
| V35 | The bus is gone, then the shell ends | The service waits quietly, and its thread ends |
| V36 | 40 connections that end at once, then one that lasts | The waits grow to 30 s, and begin anew |

## R. Local releases (D93)

`crates/livspeil-release` (unit tests: ids, manifests, installing,
switching, rollback, the command link) and its `tests/` (R30 to R69, on
temporary Git repositories that read nobody's configuration),
`crates/livspeil-cli/tests/release.rs` (R70 to R80, R82, the commands as typed),
`crates/livspeil-live/src/releases.rs`
(unit tests: the monitor), `crates/livspeil-live/tests/releases.rs` (R01 to
R05) and `tests/goldens.rs` (R10). Stores are temporary folders, never the
owner's.

| Id | Case | Expected |
| --- | --- | --- |
| R01 | Live run from release A; B installed after it; check twice | B offered once in a sticky toast with "Restart now" and "Later"; Later makes B current, no restart, not offered again |
| R02 | The same, nested; Restart now | B current, the restart hook runs once, into `current/bin/livspeil-live` |
| R03 | Live run from a cargo build | Not a release: nothing offered |
| R04 | The offered release is rejected while the toast shows; Restart now | Not made current, no restart, a notice says why |
| R05 | A rejected newer release is installed | Not offered |
| R06 | A release is installed while a session runs (`session_host::settings`, a unit test) | Offered in the session; Restart now asks the session to end and tells the program to start the release after it |
| R10 | The offer over a window (golden `release-offer`) | "Update ready", "Eden 0.1.2, candidate 2" and the date, 3 changes and the newest, the two actions in a row under the text, neutral |
| R20 | Owner: in the tree, `cargo run -p livspeil-cli -- release bump patch` (the installed v0.1.1 has no `bump`; the same for `approve` and `reject` after a rejection goes back to it), `make release`, `livspeil update`, then `livspeil wake` from a console; then `livspeil release approve`, or `livspeil release reject "reason"`, fix, `make release` again | `livspeil releases` shows "Eden 0.1.2, candidate 1"; approving makes the tag `v0.1.2` on its commit; rejecting goes back, and the next build is candidate 2 |
| R30 to R37 | Releases without a version next to new ones; candidate numbers, also two installs at once; rejected and unreadable verdicts; the start record | The old ones list, update and roll back, and their reader takes the new manifests; numbers are unique; nothing leads to a rejected release; going back leads to the nearest release that was used; an unreadable verdict is neither offered nor lost |
| R40 to R49 | `bump`: the commit, a dirty tree, a detached HEAD, a refused commit, several at once, finding the source, no Git, a hostile folder name, a hook that adds files | Only the two files are committed, signed off by their author (D110), without a tag; a refusal leaves files, commits and tags as they were; a half-done bump, a failed restore and a commit a hook added to are each named, with the way out |
| R50 to R56 | What `make release` checks before and after the build | A numbered candidate of the commit; a dirty, moved, tagged or approved one is refused |
| R60 to R69 | `approve` and `reject`: cut short half way, run again, both at once, a tag elsewhere, Git failing, nothing before to go back to | One verdict, the tag on the built commit or none, the manifest unchanged |
| R70 to R80 | The commands as typed: without an id while another release runs, a mistyped id as the only word, a tag in another clone, names and standings, control characters | Nothing is guessed: a verdict needs a clear release and a reason; the output says which release is current and whether it is untried |
| R81 | A candidate approved without notes, then with them, then again without (`crates/livspeil-release/tests/approval.rs`; the format alone: `src/notes.rs`) | No tag and no verdict; then the tag carries the notes; a tag that is there needs none |
| R82 | `release approve` as typed: no notes, `--notes` with nothing after it, notes that are not in the format, a mistyped option | It says why; no tag, still a candidate |

## T. The session's screen (Linux)

Slice T1: the Floor drives the monitor and Live draws into its scanout
buffers (`specs/floor.md` (part 4)). T01 to T23 run headless: GPU cases
use GBM buffers made on the render node as the Floor makes scanout
buffers and skip (said) without a Vulkan device that imports DMA-BUFs;
nothing takes the seat or sets a mode. T30 to T34 are the owner's, from a
text console.

| Id  | Case | Expected |
| --- | --- | --- |
| T01 | The device's render-target layouts | Listed (24 on the RTX 5070 Ti: the four 8888 formats in six block-linear modifiers); XRGB8888 among them; each fits 2560 by 1440 |
| T02 | A linear XRGB8888 GBM buffer (`SCANOUT`) imported as a target, cleared and patched with `COPY_DST`, drawn twice | Read back through a sampled import and a CPU map: the clear and the patch, then the second frame. Skipped on NVIDIA: linear is not a target there (no `COLOR_ATTACHMENT` feature) |
| T03 | The same with a block-linear layout GBM picks among the target layouts | The sampled import reads the clear and the patch |
| T04 | A plane shorter than its layout, as a target | Refused before Vulkan sees it (`Short`) |
| T10 | Refresh from clock and totals (interlaced, doublescan, vscan); the time between vblanks | As the kernel computes it, in millihertz; 165 Hz is 6.06 ms |
| T11 | Modes: preferred 2560x1440 at 60 with 144 and 165 offered; none preferred; interlaced only | 2560x1440 at 165; the largest, then fastest; never an interlaced mode |
| T12 | Plane and Live layouts | Only pairs both take, XRGB first, then ARGB, XBGR, ABGR; implicit modifiers never |
| T13 | `IN_FORMATS` blobs: good, cut short, a bit past the formats, another version, offsets far past the end | Read; then refused each time, without overflow |
| T14 | Present, vblank, present, vblank | The first present sets the mode; later ones flip; each vblank shows its buffer and frees the one before; a buffer presented twice or not one is refused |
| T15 | Two presents during a flip | The second waits; a third replaces it and frees it unshown; the vblank shows the first and flips the waiting one |
| T16 | A refused modeset with a buffer waiting | The refused buffer is freed, the waiting one flips with the modeset |
| T17 | Pause with buffers shown and waiting; present while paused; resume | Every buffer is freed; a present goes straight back; after resume the next present sets the mode |
| T18 | The probe on this machine, without master | Every GPU reads; a connected monitor has modes and a primary plane with XRGB8888 |
| T20 | Live's targets message | Live's render node and the layout GBM made |
| T21 | Live draws a frame into a lent buffer, then two more, then a fourth with none free; the Floor shows 0 and frees it | No present before the GPU is done, then present 0 with the screen's serial; the buffer holds the frame; 1 and 2 next, then nothing drawn; a free of another screen is ignored, the right one makes 0 drawable |
| T22 | A draw that fails; a pause; a resume | The buffer stays Live's and nothing is presented; nothing is drawn while paused; after resume buffer 0 is free |
| T23 | Live's own renderer (`PaintRenderer`) draws a frame into a lent buffer | Presented once the GPU is done; the buffer holds its clear colour |
| T40 | The pointer on the seat over a window (golden `seat-pointer`); a nested mount | The arrow with its tip at the pointer, light with a dark edge, above the window; none drawn in nested Live |
| T41 | Super+Shift+Q on the seat; Alt+Shift+Q and Super+Shift+Q in nested Live | The seat asks Live to leave; nested Live does not |
| T42 | Presenter: nothing to draw, no buffer, a present, its vblank, a pause | Draws only with a frame needed, a buffer and none on its way; the vblank or a pause acknowledges the Presenter and lets the next go |
| T43 | Seat keys: a letter, the same with Ctrl, held 600 ms and longer, a stall, a release, a pause | Text with the press but not with Ctrl; the first repeat at 600 ms, then every 40 ms, one after a stall; none after the release or the pause |
| T44 | The bindings on the seat and in nested Live | Super on the seat with the launcher and Super+Shift+Q, no sample windows; Alt in nested Live with sample windows and no quit |
| T45 | The automatic scale: 27-inch 1440p, 27-inch 4K, 24-inch 4K, 13-inch laptop, 15.6-inch 1080p, a 65-inch TV, no size, an aspect ratio | 1, 1.5, 1.75, 2, 1.25, 1, 1, 1 |
| T46 | `seat.toml`: empty, `scale = 1.5`, `2`, `"auto"`, `9`, a typo; `--scale 1.5`, `auto`, `9`, without `--session` | Automatic, 1.5, 2, automatic; 9 and the typo refused; the flag over the file; refused without `--session` |
| T65 | `seat.toml`'s pointers and VRR (`pointers_and_vrr_from_the_file`): `vrr`, `[mouse]` and `[touchpad]` set; left out; typos, wrong types, values out of range, `tap_to_click` under `[mouse]` | As written; the defaults (no natural scrolling, adaptive, speed 0, scroll speed 1, tapping on touchpads, VRR `auto`); `auto` and `fullscreen` read; each refused, saying which setting |
| T66 | Scroll distance (`scrolls_go_as_far_as_the_settings_say_and_fingers_go_by_the_touchpads`): a wheel step at mouse scroll speed 0.5, two fingers at touchpad speed 2, a speed out of range, a click | Half the pixels and 60 of 120 steps; twice the pixels; as it was; the click as it was |
| T67 | Live's defaults are the Floor's (`the_seats_pointer_defaults_are_the_floors`), and a setting reaches it | Equal; flat acceleration and natural scrolling on the touchpad only, as set |
| T47 | The cursor plane's picture at scale 2 on a 64-pixel plane (golden `seat-cursor`); at 1; at 3 | The arrow at the top left, light with a dark edge, premultiplied, clear elsewhere; the tip at 6, 3 (3, 2 at 1); at 3 it does not fit: none |
| T48 | Damage on real desktop changes, drawn on the CPU (`t48_damage_covers_every_change`): nothing, a move, a raise, the launcher opening and closing, a toast, a close | Nothing: no rectangles; each other change: at most 4 rectangles, and the frame before with only them taken from the frame after is the frame after, pixel for pixel |
| T24 | The damage tracker (`livspeil-ui-core` `damage` tests): the first frame and a new size; a move and a raise; transforms, clips, opacity, a new app picture; many changes and the history | Full, then only what changed; both places, the raised window alone; the bounds after transform and clip, nothing at opacity 0, the picture's place; merged into 4 rectangles; a buffer two frames old gets both frames, one with no age or older than the history gets Full |
| T25 | A damaged frame on the GPU (`a_damaged_frame_over_the_last_is_the_whole_frame`): a change far from backdrops with tight scissors, one under a blurred backdrop with the scissor grown to its zone | Drawn over the frame before, the same as the frame drawn whole (no pixel over 4 apart) |
| T28 | The seat's pointer while held (`a_held_pointer_sends_raw_motion_and_a_locked_one_stays`): free, locked, confined; a wheel step up and a touchpad swipe (`wheel_steps_and_buttons_use_core_vocabulary`) | A move only; raw motion (before acceleration) only, the pointer stays; both; one line up (positive), the swipe's pixels the other way round from libinput's |
| T62 | Relative motion on the seat (`every_free_motion_is_relative_motion_too`): a free motion, a held one, a button | Relative motion (accelerated and not) for the app under the pointer; none (the raw motion carries it); none |
| T63 | A window whose content is opaque, as an app's picture (golden `window-border-over-content`) | The border goes all round, over the content's outermost pixel, not only along the title bar; the content's bottom corners are rounded as the window's (rounded clips) |
| T29 | Shortcuts with Shift (`shortcuts_with_shift_match_the_key_not_its_shifted_character`, and the winit host's `shortcuts_use_physical_keys_and_suppress_text`): Super+Shift+2 (types `@`), Super+Shift+0, Super+Shift+Q; Shift+2 alone; Ctrl on a Cyrillic layout | The keys 2, 0 and q (so `super-shift-2` matches); `@` and its text; the key's US letter |
| T64 | Every seat binding from real keys (`every_binding_works_from_real_keys_on_real_layouts`): each binding of Super's keymap pressed on US, German, French and Russian layouts through real xkb, the key a person presses (the one printed with that letter or digit, else its US place), modifiers first | Each reaches its action: German `y` and `z` as printed, French digits under `&` and `é`, the French dead `^` as `[`, Russian letters at their US places |
| T61 | A client's buffer on the screen (`Flips`): presented while a screen buffer is shown, the newest of three while one flips, the same one again, refused with a screen buffer waiting, a pause | Flips and is shown, the screen's buffer freed; the middle one freed unshown; freed at once; Live told it was refused, the screen's buffer flips after, the shown one stays; everything freed, the client's too |
| T26 | A buffer the screen holds (`ScreenHolds`): replaced in its window three times while shown, then let go; let go while its window still shows it, refused | Nothing given back until the screen lets go, then its last commit; nothing to give back, and never offered again |
| T27 | The covering picture (`covering_surface`): over a quad; under one; with a quad off the screen after it; one pixel short; rounded; at half opacity; scaled; clipped; moved into place | Covers; no; covers; no; no; no; no; no; covers |
| T49 | A fullscreen window on real desktop scenes (`t49_a_fullscreen_window_covers_the_screen_alone`): placed; fullscreen with the pointer on its plane; the pointer drawn; a toast and after; the launcher and after; fullscreen no more | Not covering; its picture covers; no; no, then it covers; no, then it covers; no |
| T19 | State commits (the cursor, variable refresh; `Step::State`): a change before the mode is set, during a flip, during a cursor commit with a present waiting, with a frame waiting, idle, refused, after a pause | Carried by the modeset; sent when the flip ends; the present flips after it; carried by the waiting frame, no cursor commit; sent at once; dropped; carried by the modeset after the pause |
| T30 | (owner) `floor-tty --list` on this machine | DP-1, 2560x1440 at 165 Hz picked; plane and Live both take XRGB8888 block-linear |
| T31 | (owner) `floor-tty --try-screen 10` from a text console | The mode is set on DP-1 at 165 Hz; a dark screen with a light bar moving left to right |
| T32 | (owner) Watch the bar | Smooth, no tearing, flicker, garbage or black frames |
| T33 | (owner) The report | About 1650 frames in 10 s, mean near 6.06 ms, few or no vblanks missed |
| T34 | (owner) When it ends | The text console comes back |
| T50 | (owner) `make session SPAWN=alacritty` from a text console (tmux is fine) | Live on the screen at the monitor's refresh, Alacritty open; the session's own log at `~/.local/state/livspeil/logs/latest.log` (numbered, dated, never overwritten) |
| T51 | (owner) Move the pointer, click and type in Alacritty; hold a key; Super+Space and type an app's name | The arrow follows with no lag; Alacritty types and repeats; the launcher types, repeats Backspace and starts the app |
| T52 | (owner) An X11 app, a GPU app (vkcube), a game | They open and draw smoothly; a game locking the pointer hides the arrow |
| T53 | (owner) Ctrl+Alt+F2 and back | The console shows; coming back, Live draws again and no key is stuck |
| T54 | (owner) Super+Shift+Q | The apps close, the text console returns, `make session` ends |
| T55 | (owner) `make session` on this monitor; again with `ARGS="--scale 1.5"` | The log says DP-1, 2560x1440, its size and scale 1; at 1.5 everything is larger and sharp, Alacritty too |
| T56 | (owner) Move the pointer fast over Alacritty and the desktop; over a game that locks it | The log says "cursor plane"; the arrow is smooth with no lag or tearing and is the same arrow as before; hidden in the game |
| T58 | (owner) On the seat, a game or video player fullscreen (Vulkan or GL, Wayland); then a toast (plug a USB stick, or wait for an update offer), the launcher, leave fullscreen | The log says "direct scanout: a window is the whole screen" (and the Floor's log "direct scanout: client buffer"), or that it was refused and why; no tearing or stutter; the toast and launcher show over it at once, and "drawing frames again" in the log; the desktop right after |
| T59 | (owner) `make session` on the 165 Hz monitor (VRR capable): the log at start; a fullscreen game with a frame rate under 165; leave fullscreen | "VRR: supported, on for fullscreen apps" (or why it is not used); "VRR on: an app is the whole screen", the monitor's own refresh readout (OSD) follows the game's frame rate, no flicker when it switches; "VRR off", the desktop at 165 Hz again |
| T60 | (owner) After the first seat run's fixes: Super+Space; the wheel in Alacritty and a browser; Minecraft in a world, the mouse turning the camera, then Escape; Super+Shift+2 on a window | The launcher lists the apps, recent first; one notch scrolls about 3 lines, up is up; the camera turns smoothly with the mouse and the arrow is hidden; at Escape the arrow is back where it was; the window moves to workspace 2 |
| T68 | (owner) `seat.toml` with `[mouse] natural_scroll = true` and `scroll_speed = 2`, `[touchpad] tap_to_click = false`, then without; `make session` each time | Natural: the wheel moves the content the other way, twice as far; a tap on the touchpad does nothing; without the file, as before. The log says "input: settings" with them |
| T69 | Variable refresh (`session_host::refresh`): a 60 fps game, a 24 fps video, a slideshow, a short scroll and another after a pause, a 200 ms hitch then idling, redraws of something else, another window or none, `fullscreen` and `off`; a window that says game or video, says photo while drawing steadily, starts saying game mid-run | On after a second of steady frames and from then; on; never, no deadline; never (the run starts again); on through the hitch, off exactly at the idle deadline; never; off at once; on while covered and off, never; on with the first frame, off when idle, on again with the next; never; on at its next frame and kept |
| T57 | (owner) On the seat: open and close the launcher, move and raise windows, type in Alacritty, leave to another console and come back | Nothing left behind anywhere (no trails, stale corners, half-drawn windows or shadows); after coming back the whole screen is right |

T70 to T90 and T95 to T97 are the presentation and input probes of F2 and F5 (`crates/livspeil-live/tests/presentation.rs`,
`--ignored`): Live's real session host, Floor and XWayland on a headless
screen (`session_host::Output::Headless`: GBM buffers on the render node,
flips completed by a timer at the mode's refresh, 60 Hz except for T82's
case at 165, a cursor plane, no input, nothing published outside the
process; pointer input from a script, as the seat sends it). T70 to T73 play a generated 60 fps video of 300 frames in mpv
fullscreen; T75 to T77, T83 and T84 run an X11 client and T78 and T95 to T97 Wayland clients that
are the test binary itself; T79 runs VS Code (or `LIVSPEIL_PROBE_APP`).
Every app starts on a D-Bus session bus of its own (`dbus-run-session`):
on the owner's bus Spotify handed its arguments to the owner's running
Spotify and exited (December 13), and an app could reach the owner's
keyring. Each skips (said) without a GPU, XWayland, its app or
`dbus-run-session`; with `LIVSPEIL_REQUIRE_GPU=1` a skip fails, so a run that
tested nothing cannot pass. With `DISPLAY` and `WAYLAND_DISPLAY` unset:

```sh
LIVSPEIL_REQUIRE_GPU=1 cargo test -p livspeil-live --test presentation -- \
  --ignored --nocapture --test-threads=1 --skip t79 \
  --skip faults:: --skip slideshow::
LIVSPEIL_REQUIRE_GPU=1 cargo test -p livspeil-live --test presentation -- \
  --ignored --nocapture --test-threads=1 faults:: slideshow::
```

Two runs, as one process cannot hold them all: each session of a run leaves
about 14 files open, and after some 18 sessions the GPU's Vulkan device is no
longer found (seen twice; that the one causes the other is a suspicion). The
desktop runs one session in a process.

| Id  | Case | Expected |
| --- | --- | --- |
| T70 | mpv fullscreen on X11 with GLX (as Minecraft draws), no input (A40) | The 300 frames play in about 5 s with almost none dropped. Before the fix: two of mpv's buffers shown, then nothing for the rest of the run |
| T71 | The same with Vulkan on X11 (A40) | As T70 |
| T72 | The same with Vulkan on Wayland | As T70. Before A44's fix mpv ended with a protocol error at its start |
| T73 | T71's video once mpv's buffer is shown as it is (A38, F2.4) | Live composes no frame of its own between mpv's first and last buffer shown directly |
| T75 | Five wheel clicks down over a fullscreen X11 window (A47) | Five core presses of button 5 |
| T76 | The same read through XInput 2 as Chromium, Electron and CEF apps (Spotify) read it (A47): by the difference from the axis' last position, which a change of the pointer's X11 device makes the app forget | The first click gives the position, the other four scroll a click each. Scrolled nothing before A47's fix: a motion to the same place before each click changed the device |
| T77 | Sixteen eighths of a click (a high-resolution wheel) over an X11 window of 800 by 600, read as T76 (A47) | Two clicks' scroll less the first eighth. Nothing before A47's fix |
| T83 | Ten clicks, the mouse moving one pixel before each, read as T76 (A47) | Nine clicks' scroll: only the first is lost. Nothing while the place and the relative motion were two pointer frames |
| T84 | Ten clicks of the wheel, the left button pressed and let go before each, the pointer standing still, read as T76 (A47) | Nine clicks' scroll: only the first is lost. XWayland changes no device for a button, so nothing is lost to it |
| T78 | A Wayland window drawn once, then commits of a frame callback alone, each after the last answer (F2 slice 2) | About one answer a refresh: 50 to 62 a second on the 60 Hz screen (59.7 as built), not the hidden windows' one a second |
| T79 | VS Code fullscreen on X11 with a fresh profile, telemetry and updates off (A48; Electron as Spotify is CEF) | Once the app's buffer is shown as it is, every flip is the app's: no frame of Live's between them |
| T80 | `seat.toml` (a file of the probe's) saved while feh is fullscreen: `vrr = "off"`, at 6 s `"fullscreen"`, at 10 s a mistake (A39, D100) | Off before the save, on for every vblank after it, and the mistake's notice drawn over feh (Live composes again, so variable refresh ends) |
| T81 | feh's fullscreen slideshow on XWayland with the default `seat.toml` (D105): no buffer of feh's shown as it is (0 direct flips), the slideshow composed (56 flips); the other probes set `scanout = "on"` to test that path |
| T74 | feh fullscreen through 12 images of the screen's size, 0.4 s each, no input (A38) | Each image reaches the screen as one flip of feh's buffer, with no frame of Live's between two images. Before the fix: a frame of Live's after every image |
| T82 | The pixels of every frame that reaches the screen while feh's fullscreen slideshow plays eight images, each one flat colour, read back at its vblank (A65): composed by default (D105), images of the screen's size and smaller ones of different sizes, at 1280x720 and 60 Hz and at 2560x1440 and 165 Hz; and feh's own buffers with `scanout = "on"` | Each frame shows one image whole and in the middle, with black around a smaller one, and each image follows the one before it: nothing between them. The composed runs show only Live's buffers, the direct one only feh's. Every flip the screen recorded was read; one that could not be fails. What counts as a fault (black, one row of another image, an earlier image again, a wrong size or place, the other route, an unread frame) has tests that need no GPU and run with the gate |
| T85 | The desktop at rest with the pointer on it, and no input (A73, A64): a console switch with the next two commits refused, two quick switches, and access denied just before the seat goes | The session goes on, the picture is back within a second of each, and the pointer is on the cursor plane or in the frame, never both or neither |
| T86 | A driver that refuses every commit after a console switch (A73) | The session ends once, after about four seconds, and says that seven frames in a row were refused and why |
| T87 | feh's slideshow with `scanout = "on"`: one of its buffers refused right after a console switch, another in the middle (A73) | The refused image is composed, later ones are shown as they are again, and the session goes on |
| T88 | Commits whose vblank never comes (A74): the first frame after a console switch, then a move of the pointer on its cursor plane, the desktop at rest | No frame in the first 0.8 s after the switch, then the picture is back within 2 s with no input; the pointer moves on its plane again after the lost one, and the session goes on |
| T89 | The monitor switched off for three seconds and on, the pointer moving meanwhile; then off and on within a tenth of a second (A74), the desktop at rest | Nothing is committed without the monitor; the picture is back within a second of each, with no input; one screen throughout, and the session goes on |
| T90 | The monitor unplugged, and one with another mode (1024x768) plugged a second later (A74) | A new screen of that size is lent, Live draws on it within two seconds and stays on it, and the session goes on |
| T95 | Two Wayland windows, and no video memory for the second one's content from 5.5 to 10.5 seconds (`MemoryFault` through `Output::Headless`: its work replaced by a texture over the device's limits inside Live's error scopes, D109); in the middle of that it adds a child surface; every flip read back (A76) | The session runs its time; the second window keeps its last picture without the child while memory is short, the first keeps changing, and the child shows once memory is back. Without the error scopes: wgpu's handler panics and the session ends |
| T96 | One Wayland window that draws only when configured; no video memory for its content from 5.5 to 10.5 seconds, and in the middle of that it adds a child surface and then draws nothing; nothing else on the screen changes (A76) | The child shows after 10.5 seconds: the session wakes by itself and asks for the window again (`Pictures::next_retry`). With the ask only in a picture of the window: the child never shows |
| T97 | The GPU's completions held back from 5 to 5.8 seconds (`CompletionHold` through `Output::Headless`: the poller does not poll), one window repainting five times a second and the pointer moving meanwhile (T01 of the board; `faults::t97_input_is_handled_while_the_gpu_is_still_busy`) | The pointer moves on its plane and no frame is shown while they are held; frames come again after. With the session's thread waiting for the GPU itself: frames are shown meanwhile. The hold is shorter than the second after which Live draws an unshown frame again |
| T98 | A `theme.toml` that cannot apply is saved while the session is at rest, with no input (A90) | The notice is drawn: no frame before the save, its frames after it |
| T100 | In a session, with keys pressed as on the seat: fill a window, then Super+Shift+Left (`presentation/keys.rs`, A114) | On the screen the window goes about 24 px to the left, for more than 80 ms, and back |
| T101 | In a session under Reduce Motion: a new workspace, and back (`presentation/keys.rs`, A114) | Frame by frame the picture gets only darker, then only brighter; each takes less than 0.4 s |
| T102 | A touchpad's two fingers and their lift (libinput's axis stop) through the seat: the Floor's `axis` (`t45_wheels_scroll_in_steps_and_fingers_in_pixels`) and Live's `wheel_steps_and_buttons_use_core_vocabulary` (A137) | Moving fingers are `Finger` pixels, the stop a zero `Lifted` with no system momentum; a wheel's and a trackball's scrolls carry no fingers |

Not automated: the seat, the modeset, flips and vblanks themselves
(`SessionOutput` needs the screen), pause and resume by a VT switch.

## Y. Minimized windows

| Id | Do | Expect |
|---|---|---|
| Y01 | A floating window; again; the focus | It is in no stack, the one behind has the keyboard; nothing; where it was |
| Y02 | One of three tiles | The others take its room; three tiles again |
| Y03 | A filled tile; a fullscreen window | Filled again; it leaves fullscreen first and is a tile again |
| Y04 | The layout changes meanwhile, both ways | It is as that layout has windows, and takes no room before it is shown |
| Y05 | No tile has room when it is shown | It floats |
| Y06 | Shown from another workspace; its workspace is removed | That workspace is shown; it goes to the neighbour and stays away |
| Y07 | Cycling; fill, float, fullscreen and raise it; close it | It is not found; `Minimized`; it closes |
| Y08 | An app minimizes another's window, its own, asks for it back, and is fullscreen | `NotOwner`; done; attention, never the focus; `Fullscreen` |
| Y09 | The layout is locked | Neither away nor back |
| Y10 | A rule makes a minimized window float, fill or tile, also on another workspace; it is shown again | No tile while it is away, and none is left empty; then it is as the rule says |

The stage: down toward the dock with a fade, back from there, turned round
halfway, with its workspace, and under Reduce Motion only the fade
(`stage/tests.rs`); Z01 and the stage's hostile orders have it too.

## Z. Guarantees under random use

`z01`: random sequences (400 per run, 1 to 80 steps) of connecting,
disconnecting, opening, requests from any client about any window, every
command (keyboard resizes too) with random values (including NaN and infinity), stale and foreign
handles, workspace changes and screen sizes. After every step:

- the focus is on a shown window, and shown windows always have one;
- every window is in exactly one layer, a window layer;
- filled windows fill the area, tiles lie inside it and only on tiling
  workspaces, floating windows are reachable and no larger than the area;
- fullscreen windows cover the output; a workspace has at most one, in
  front of its stack, and on the shown workspace it has the focus;
- a request from one app never changes another app's title or app id,
  and a retitle, attention or fullscreen request never moves another
  app's window;
- a request about a window that is not the app's is refused; a command
  naming a closed window is refused;
- no title or app id has a control character, a line or paragraph
  separator, a bidi embedding, override or isolate, or spaces at either
  end (titles and app ids are random text full of them);
- every tile is where its workspace's tiles say (`Desktop::tiles_on`);
- no step other than a change of area makes a tile (a filled window's
  too) smaller than the smallest window, and while the area is the largest
  it has been, no tile is (a smaller area keeps its tiles; the one
  exception, documented in the spec, section 6);
- at most 32 workspaces, the journal within its limit, no duplicate change
  events in a batch.

What it found, now fixed (2026-12-03): focusing a window on a hidden
workspace left the keyboard there (H13); a window sent to the shown empty
workspace was left without focus (H14). Writing the cases found three
more: removing a tiled workspace dropped the last window full size (H12),
a size of three numbers was read as two (I04), and rules were journaled
before the request that caused them (I18).

After the owner's notes (M01, M11, M12), with G17 and J21 written for them,
the random test found two more: a tile that never floated, lifted off on
a very small screen, and a tile turned floating at its tile's place could
end up out of reach. The rule is now kept where every placement passes:
whatever puts a window there, a floating window fits the area and is
reachable.

With the tile minimum and cleaned titles (2026-12-03), the deeper run
found a filled tile restored after the area shrank: the tile was already
small, hidden under the filled window, so the check now counts filled
windows' tiles too. The desktop needed no change for it.

## S. Settings (F14.5)

The schema (`crates/livspeil-settings`: `tests/schema.rs` S01 to S07, the
edit's unit tests S08 and S38) and the checked writer with the files' real
parsers (`crates/livspeil-live/tests/settings_store.rs` S10 to S20, S39 and
S40, S18 a unit test in `src/settings_store.rs`); `specs/desk.md` 5d, 1 to
3. The app (`tests/settings_app.rs` S21 to S29, S33 to S36, S41, S44,
S45, S65, S66, S68 to S71, S73, `tests/goldens.rs` S30 to S32, S37, S42, S46,
S67, S72 and S74; the key
recorder's S43 in `crates/livspeil-ui-widgets/tests/settings_controls.rs`),
`specs/desk.md` 5d, 4. Exports, import and resetting everything
(`tests/settings_exports.rs` S60 to S64). Files are in
temporary folders, never the owner's.

| Id | Case | Expected |
| --- | --- | --- |
| S01 | Every setting's key, and every place in a file | Each is one setting's |
| S02 | Every row that links to a setting kept in another pane | The setting is there, in the pane the link names |
| S03 | The panes | Unique ids, in the sidebar's order and groups; every plan id has its note; a pane not built holds nothing built |
| S04 | Every key a file stores | Named in its file's section of `docs/configuration.md` |
| S05 | Every choice and number | The default is offered and inside the range; options are unique; the range is whole steps; ticks are inside it |
| S06 | Where each setting applies (`Setting::applies_in`) | `seat.toml`'s only in the session; what is not built in no host and in no file; the rest in every host |
| S07 | Every setting; every pane of the seat or the services | In exactly one pane; the pane says why a window cannot apply it |
| S08 | Editing one key in a text: a new key, a replaced value with a comment, an inline table, a value in the way, a commented table emptied, a value of another kind, a key reset under a comment of its own line | Its tables are made and removed with it; the comment stays; edited in place; refused, naming what is in the way; the table stays; refused; the comment stays, above what follows |
| S10 | Every stored setting written with its default, the ends of its range and every option, through the writer | The file's own parser accepts it, it reads back as written, and reset leaves an empty file |
| S11 | Every default written out by hand | Its file does the same as with no key (motion's `interrupt` aside, see S17) |
| S12 | A change to a file the person wrote, then reset | Their other keys, order and comments stay; reset removes only its key |
| S13 | A change to a file with a mistake (`theme.toml`, `seat.toml`) | Refused with the mistake's words, the file named once, as its notice says it; the file is not touched |
| S14 | A value inside the slider's range, then one outside the file's, then one the setting does not hold | The first is written; the second refused with the parser's words, the file as it was and no staging file left; the third never reaches a file |
| S15 | An accent colour, then neutral | Written to both schemes and read back; neutral removes both |
| S16 | A setting not built, and a list given one value | Refused; no file is made |
| S17 | "Most changes" set to finish, then to its default continue | The key is removed, not written, so switching workspaces still reads and does finish |
| S18 | The schema's file names | The parsers' own |
| S19 | Live mounted for each host | `Live::host` is that host; a seat setting applies only in the session |
| S20 | No files | Every setting reads as its default |
| S21 | Settings on the seat; every pane chosen from the sidebar | The window says the pane's name; every setting of the schema has its row, every list its group, every link its row, and every built setting its control |
| S22 | Light chosen in Appearance; the watcher's change applied; then `theme.toml` replaced by hand | The file says `scheme = "light"` and the app's theme is light; then the rows follow the file (dark again, density changed with its reset button) |
| S23 | Reset on a row the person changed in a file of their own | Only its key is removed; their other keys stay; the reset button is gone |
| S24 | A change while `theme.toml` has a mistake | The file is as it was; the row shows the file's words |
| S25 | The natural scroll switch in the demo, then on the seat; the Sound pane in the demo | In the demo nothing is written and the pane says why (on Sound too); on the seat `seat.toml` has it |
| S26 | Option held, then let go | Each row shows its key and default (and plan id); then they are gone |
| S27 | `/`, "hidpi" (another word for the scale), the result; then a search and Escape | Search's results; the Displays pane with the scale's row in view; Escape clears the search |
| S28 | Settings from the launcher in the demo; Cmd+F and a word; minimized, then asked for again | It opens focused and has the keyboard; the same window comes back focused, no second |
| S29 | Motion chosen; Settings started again over the same state folder | It opens on Motion |
| S30 | Golden: Appearance, dark and light | As the owner's reference renders (`settings-appearance-{dark,light}.png`) |
| S31 | Golden: Displays in the demo | Locked with its note, the rows dimmed; no preview yet (A134) (`settings-displays-demo.png`) |
| S32 | Golden: the results of "scale" | Grouped by pane, the seat's marked (`settings-search.png`) |
| S33 | "Settings…" in the manta's menu | Settings opens |
| S34 | The board on the seat and in the demo; Blank started twice from the launcher in the demo | On the seat it lists Settings and no Blank; in the demo it lists Blank, and each start opens a new window, "Window 2", then "Window 3" |
| S35 | Settings placed in a window far smaller than it wants (520 x 240) | The body is the whole window (its toolbar is the bar, D126), the band at its top keeps its 44 px, and the app's content and sidebar are laid out inside the body (D125) |
| S36 | Settings in a short window (620 x 360); the sidebar scrolled over its list | The search stays at the top, the list is under it inside the window, and About scrolls into view and opens |
| S37 | Golden: Keyboard on the seat in a narrow window (620 x 520) | The head's description wraps beside its tile, the title bar is whole, the sidebar is cut by the window (`settings-keyboard-narrow.png`) |
| S38 | A list of tables (rules) with comments: a rule added, one changed, one removed, then the last; a table of keys (bindings) with one key changed; a list of another shape | Only the entry that differs changes: the others and the changed entry's kept keys keep their comments; the last removed takes the key; the other shape is refused |
| S39 | `rules.toml` with comments and a setting: a rule added, then changed, then removed, through the writer | Each is written, read back as written and accepted by `Rules::parse`; the comments and the setting stay |
| S40 | A rule `rules.toml` refuses (workspace 40) | Refused with the parser's words; the file is as it was |
| S41 | In Desktop & Windows: +, a pattern, Tiled, Return; a double-click on the rule, Floating at 0 by 0, Return; then 480 by 270 and Done; then - | The rule is written and the sheet closes; the refused size keeps the sheet open with the parser's words and the file as it was; the size is written; - removes the rule and the list says there are none |
| S42 | Golden: the window rules, the second selected; its sheet open, dark and light | The list's columns, the selected row lit, + - and Edit…; the sheet over the window, dimmed behind it, its size fields enabled for a floating rule (`settings-rules.png`, `settings-rule-sheet-{dark,light}.png`) |
| S43 | A key recorder recording; Backspace, then Delete; then Ctrl+Backspace | Each of the first two stops it with no shortcut ("Not set"); with a modifier it is a shortcut |
| S44 | Keyboard in the demo: Fill or restore's keys clicked and Option-G pressed; the watcher's change applied; then Option-Q pressed for it | Listed by its words; `keymap.toml` binds `alt-g` to `desk.fill` and `alt-f` to `none`, and the app's keymap does too; Option-Q is refused, the row saying Close has these keys, the file as it was and the keycap back at Option-G |
| S45 | Close's keys removed with Backspace; its reset; then a file of the person's with a changed Fill, and Restore Defaults | `alt-q = "none"` and "Not set"; reset leaves nothing; Restore Defaults removes the change and keeps the person's own binding and its comment |
| S46 | Golden: Keyboard with Fill changed and Minimise recording, dark and light | The groups, each action by its words, Fill's reset button, Minimise's keycap asking for keys (`settings-shortcuts-{dark,light}.png`) |
| S60 | An export of the person's files (comments, keys Settings does not own, a file not there); another in the same second | Every file's text as it is, keyed by its place in the settings folder, a missing file empty; named by the time, the second one `-2` |
| S61 | That export imported over other files; then the backup it made imported | Every file as exported; a backup named `-backup` was made first, and importing it gives the files back as they were |
| S62 | An export whose `motion.toml` its parser refuses; a file that is no export | Refused in the parser's words, naming `motion.toml`; no file written, no backup made; the other names the place that is not a settings file |
| S63 | Reset everything over the person's files; then over a file with a mistake | Every key the schema owns gone, rules and shortcuts too; their comment on its own line and a key Settings does not own stay; a backup first, which undoes it; a file with a mistake refuses it and nothing is written |
| S64 | Exports and backups in the folder | Listed newest first, each with its time and whether it is a backup |
| S65 | About | It shows the release as the release commands name it (`Eden 0.1.20`, from the workspace's `Cargo.toml`) |
| S66 | Export, Import… and a choice, Reset All Settings… and its confirmation; then an export with a refused file | A toast names the export; the import writes the file and its toast says which backup undoes it; the reset keeps the comment and makes another backup; the refused one opens a dialog naming `motion.toml` and writes nothing |
| S67 | Golden: About, dark and light; the import popover; the reset's confirmation | `settings-about-{dark,light}.png`, `settings-about-import.png`, `settings-about-reset.png` |
| S68 | Settings opened in the demo, whose catalog reads nothing from the disk | Its window's button in the dock draws Settings' picture, not the window's glyph (and in the shell, `apps::tests`: a built-in app has its picture at once from any catalog) |
| S69 | Cmd+F in Settings; "scale" typed, then the field's clear button | The search field's frame is lit with the accent though the focus came from code, not Tab; the button empties it and the panes are back (and in the kit, `tests/text_field.rs`: a field with an icon and a clear button) |
| S70 | Settings opened; a drag on the toolbar's empty space, then on the search band's; a drag from the search field | It is Unified: one band at its top over both columns, the sidebar its full height, Live's buttons kept free after the badge; both drags move it; the field's does not |
| S71 | `window.buttons = "leading"` while Settings is open; a click just after Live's buttons | The buttons sit at the start; the search field begins after them and takes the click; the toolbar reaches the window's end |
| S72 | Settings on Desktop & Windows with the buttons at the start (golden `settings-leading`; Unified in dark and light is `settings-appearance-dark` and `-light`) | As it is |
| S73 | Keyboard with the app's labels set to macOS's, then to words | The desktop key says "⌥ Option" and the keycaps "⌥F"; then "Alt" and "Alt+F": both follow the labels the host set, not the platform the program was built for |
| S74 | Keyboard with Fill on Option-G and the labels of macOS (golden `settings-shortcuts-mac`) | As it is |
| S75 | Appearance opened; the Monospaced menu opened, a family chosen; then opened again and "Livspeil default" chosen (D128) | The installed families are not looked for until the menu opens; it offers "Livspeil default" and only fixed-pitch families, each drawn in itself; choosing writes `[fonts.mono] family` and Live applies it; "Livspeil default" removes the key; the Interface menu names Livspeil's family "IBM Plex Sans" (not its file's "IBM Plex Sans Var") and opens where a select's list opens for its control (`place_list`, A139) |
| S76 | `theme.toml` names a sans family that is not installed; then one that is | Text draws in Livspeil's default; a notice "Font not available" names `fonts.sans.family` and why; a family that draws clears it |
| S77 | Golden: Appearance's Font group with the monospaced role chosen, dark and light | `settings-fonts-{dark,light}.png`: each control shows its family's name drawn in it, the chosen one with its reset |
| S78 | Golden: the Interface font menu open | `settings-fonts-menu.png`: a search field set as a menu's text, "Livspeil default" first with its family's name under it, then the families, each drawn in itself |
| S79 | Golden: the Interface font menu over 469 families, as many as the owner's Mac has (A139) | `settings-fonts-many.png`: the whole frame is drawn (the screen went black), only the rows in view are built, long names end with an ellipsis |
| S50 | A field that records a shortcut has the keyboard: the keys to show a workspace and to open the launcher; then the desktop has it | The field hears both and neither acts; then the key acts |

## M. For the owner, in a real window

These are about feel and look, which tests cannot judge. Run the release
build: `cargo run --release -p livspeil-live` (M28 to M44:
`cargo run --release -p livspeil-live -- --nested --spawn alacritty`, on Linux).

| Id  | Try                                                                                              | Look for                                                                                | My tests                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| --- | ------------------------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| M01 | mod+F on a window, again, several times quickly                                                  | The spring: speed, a little overshoot, no jump when pressed mid-motion                  | on this thing, I think at the beginning of animation the titlebar has very little scale and then scales up thats makes buttons and title small at the start and then scales up, so it does scale from its own place to the sides                                                                                                                                                                                                                                                                                                                              |
| M02 | mod+Enter, mod+Q                                                                                 | Growing in and fading out read as one gesture, no flash                                 | everything works                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| M03 | Three workspaces, mod+] and mod+[ quickly                                                        | The slide direction matches the dots; no window shows on the wrong side                 | everything works, and I would later add an option to looping on/off                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| M04 | Drag a window; hover each of the 8 edges and corners                                             | Smooth drag; the right resize cursor on each                                            | everything works                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| M05 | Tile three windows, drag an inner edge slowly and fast                                           | Neighbours follow the pointer without lag                                               | everything works                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| M06 | Rest on arrange                                                                                  | 0.7 s feels right (was 0.4 s); the menu sits under the button; the keys read correctly              | everything works and feels fine                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| M07 | Every key of `docs/usage.md` on your keyboard layout: Option+N, Option+[, Option+], Option+Shift+1..9 | Each works (Option makes dead keys and special characters on macOS)                     | everything works                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| M08 | The menubar                                                                                       | The traffic lights never overlap a window title; the dots and layout label are readable | works as expected                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| M09 | Several windows                                                                                  | Frames are black or near black (D84); the focused one is clearly distinct               | works as expected                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| M10 | Edit `rules.toml` while it runs, with a mistake, then fixed                                      | The error appears in the terminal with its line; the fix applies without a restart      | works and later we can change system notification style                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| M11 | 20 windows, tiled, then floating, then switching workspaces                                      | Still smooth (release build)                                                            | as I had many windows opened their titles and etc were shown during the workspace transition but they disappeared as I moved which is expected behavior but I think in general we can unlimitely allow applications on a single workspace but very later I will add layers to it, so applications won't be that small in scales, just plan this somewhere. also the when I opened many windows in floating mode, and then I made the workspace tiled, the animation made some titlebars very large like they flickered or something and then they scaled down |
| M12 | Resize the Live window itself                                                                    | Windows refit, tiles relayout, nothing is lost off screen                               | in floating I had position of windows in a way then I tiled them, but when I switched back to floating it did not save floating positions                                                                                                                                                                                                                                                                                                                                                                                                                     |
| M13 | After any motion ends                                                                            | Text is sharp: nothing stays scaled                                                     | yuppie                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| M14 | Trackpad and mouse                                                                               | Drags and clicks behave the same                                                        | workss                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| M15 | Catch a window while it moves (mod+Ctrl+Left, then grab it); close one while it opens            | It stays under the pointer; the close starts where it is, no flash                      |                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| M16 | Throw a tile onto another, quickly and slowly                                                    | The thrown one carries the speed; key moves never overshoot                             |                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| M17 | mod+Shift+2 on a window; Reduce Motion on, then open, close and switch                           | The window slides a little toward workspace 2 and fades; with Reduce Motion, fades only |                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| M18 | 64 windows: resize a tile's edge, switch workspaces, open and close                              | Smooth, no hitch on the first frame (release build)                                     |                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| M19 | Move the pointer across arrange on the way to close, and along the title bar; then rest on it      | Passing never opens the menu; resting opens it after 0.7 s, under the button; Mac symbols for the keys |  |
| M20 | Hold Option+F, Option+Q, Option+V; hold Option+Shift+Right and Option+Ctrl+Shift+Right            | The first three act once; moving and resizing keep going while held                     |  |
| M21 | Option+Shift+Left on a filled window; Option+Shift+Right on the rightmost tile                    | A small bump that reads as "no"; not annoying when pressed several times                 |  |
| M22 | Option+Ctrl+Shift+arrows on a floating window and on tiles                                        | Resizes by 64 px per press; the chord does not clash with anything on your Mac (Mission Control uses Ctrl+arrows) |  |
| M23 | Tile until full; break `rules.toml`, then fix it                                                  | One neutral notice at the bottom right, readable; the rules notice stays until the fix  |  |
| M24 | A window with a very long title; hover the title; grab the top-right corner near Close          | Ellipsis, both buttons visible; the full title in a tooltip; the corner resizes outside Close, Close closes |  |
| M25 | Several windows: focus one, then another                                                          | The edge and title brighten smoothly (Micro); no reflow of the title; buttons give a little when pressed |  |
| M26 | Drag a tile over the others slowly                                                                | The target tile lights faintly and only that one; the dragged tile slightly see-through  |  |
| M27 | Add workspaces up to 32; switch layouts                                                           | The dots stay centred and still; the label beside them; never under the traffic lights; "n / 32" when narrow |  |
| M28 | Linux: `livspeil try alacritty`                                                                    | `WAYLAND_DISPLAY=wayland-N` printed; Alacritty opens in a Live frame, its own title in the bar, no second title bar |  |
| M29 | Type in Alacritty: letters, Shift, Ctrl+C, arrows, Alt+B; hold a key                               | Everything arrives as typed; held keys repeat at Alacritty's rate; Alt+F and Alt+Q still fill and close |  |
| M30 | Click and select text in Alacritty, scroll with wheel and trackpad, move the pointer onto the title bar | Selection follows the pointer, scrolling goes the right way, the title bar is Live's (drag moves the window) |  |
| M31 | Resize Alacritty by Live's edges and corners, slowly and fast; fill it with Alt+F                  | The app redraws at the new size while dragging; its picture is never stretched (at worst a strip of empty content or a cut-off edge for a moment) |  |
| M32 | `--spawn alacritty --spawn alacritty --spawn alacritty`, then Alt+L to tile                      | Three tiles, each terminal sized to its tile; focus moves with Alt+arrows and the keyboard follows |  |
| M33 | Close Alacritty from Live's close button, and by typing `exit` in it                               | Both close the window; the next one takes the focus                                       |  |
| M34 | A GTK app: `--spawn gtk4-demo` or `--spawn gnome-text-editor`, if installed                       | It opens and takes input; its own header bar shows under Live's (GTK draws its own); menus render in the parent frame and dismiss correctly | Edge-of-output placement and real GTK/Qt/browser popup acceptance remain separate cases |
| M35 | Kill a client (`pkill alacritty`) while Live runs                                                  | Its window closes; Live goes on                                                           |  |
| M36 | In Alacritty run `tmux`, press Ctrl+B once, then `%` or `c`; type a capital letter right after pressing Shift | The first Ctrl+B is the prefix (no second press needed); the capital comes out capital |  |
| M37 | In Alacritty hold Shift (or a letter), switch to another window with the outer desktop, let go there, come back | Nothing stays held: no capitals, no repeating letter                                      |  |
| M38 | Hold Ctrl in another window, come back to Live still holding it, then Ctrl+click a link or Ctrl+scroll in Alacritty (or Ctrl+B in tmux) | Alacritty reads Ctrl at once: the link opens or the font size changes; tmux takes the prefix |  |
| M39 | Type fast and scroll a long file in Alacritty; watch `top` for `livspeil-live` and the app       | Smooth; Live's CPU stays low while typing (only changed rows are copied). Alacritty itself may use a lot of CPU: it draws on the CPU until DMA-BUF (N2) |  |
| M40 | Resize alacritty quickly by its corner; then slowly                                            | It follows as fast as it can draw, never lags behind after you stop, never stretched     |  |
| M41 | Optional, on a scaled monitor (Hyprland `monitor=...,1.5`): run nested Alacritty and a GTK app   | Text is sharp, not blurry; windows have the same size as at scale 1                     |  |
| M42 | `--spawn alacritty`; type, scroll a long file; watch `top`                                    | Alacritty draws on the GPU now: its CPU use is a fraction of before; no flicker, no torn or half-drawn frames |  |
| M43 | `--spawn "vkcube --wsi wayland"` (vulkan-tools)                                                 | A spinning cube, smooth; the terminal it was started from names the NVIDIA GPU, not llvmpipe |  |
| M44 | A GTK 4 app (`gtk4-demo`) and resize it                                                        | It draws on the GPU; its own shadows are cut off (only the window is shown); resizing as in M40 |  |
| M45 | `make nested SPAWN=`: Alt+Space, type "alacritty", Enter; again for "firefox"                   | The launcher opens at once near the top over the windows; your apps are listed; Alacritty and Firefox open in Live on the shown workspace, focused |  |
| M46 | Alt+Space: type fast and press Enter at once; Escape; Alt+Space twice; a click outside; arrows through the list | Nothing typed is lost; the fade and growth feel short, the close quicker, never a bounce; the keyboard goes back to the window you were in, which does not think Alt is still held |  |
| M47 | A terminal app (htop) from the launcher; reopen the launcher; quit and start Live again           | htop opens inside Alacritty; the apps you opened last are first, also after a restart (`~/.local/state/livspeil/launcher.toml`) |  |
| M48 | Copy text in Alacritty (select, Ctrl+Shift+C), paste in another app (Ctrl+V or Ctrl+Shift+V); select text and middle-click in another Alacritty | Pasted in both ways; copying into Live from the outer desktop is not expected to work (nested Live keeps its own clipboard) |
| M49 | Minecraft (or another game with mouse look) in nested Live: click into the game | The real pointer is hidden and held in Live's window; looking around is smooth and does not stop at the window's edge; mod keys still work |
| M50 | While the game holds the pointer, switch to another window of the outer desktop (its own keys), come back | The pointer is free as soon as Live loses the focus; clicking back in, the game takes it again |
| M51 | A game or video player goes fullscreen (F11 or its own button), then leaves; then mod+Shift+F on any window | Edge to edge over the whole Live window, menubar and frame gone, no bounce; it comes back where it was; the key does the same |
| M52 | `make nested SPAWN=xterm` (or `xeyes`, any X11 app; Minecraft's launcher later) | It opens as a Live window with its title, takes typing and the pointer, resizes and closes from Live's frame; its menus and tooltips open at their place |  |
| M53 | Firefox/GTK/Qt browser-like client: tiled and floating pointer landmarks, context menu, focus switch to Alacritty and back, rapid resize, fullscreen and repeated fractional-scale changes | Pointer coordinates and popup menus stay aligned; no focus/resize flicker, blank or cropped intermediate content; after scaling the picture remains sharp and frame pacing stays stable | Requires a client with nonzero `xdg_surface.set_window_geometry`; record wire log, output scale, backend, GPU/import counters and exact revision. A temporary flicker reduction with blurry output is a failure |
| M54 | `livspeil try --demo`: Settings from the launcher, the dock (keep it) and the manta's menu; ask again while it is open | One window, at about the prototype's size; asked again it comes forward |
| M55 | In Settings: change the scheme, the accent (and a colour of your own), density, a slider while dragging | Each applies as it is made, with no Apply; a refused colour says why under the field |
| M56 | Type in search, choose a result; Cmd+[ and Cmd+]; up and down in the sidebar; Tab through a pane; hold Option | The row is lit briefly; back and forward; the focus ring is always visible; keys, defaults and plan ids show while Option is held |
| M57 | Displays and Mouse & Trackpad in the demo; Sound | Dimmed, locked in the sidebar, and the note says why; nothing changes |
| M58 | On macOS with the trackpad, Settings: flick a long pane into its top, then its bottom; scroll slowly with pauses; rest the fingers past the top, then lift (A137) | A short bounce at the end that settles at once, never a slow stretch; no glide while the fingers rest; the stretch holds under the fingers and springs back at the lift |

Follow-up to the notes above (2026-12-03):

- M01, M11 (title bars small at the start, or very large, during motion):
  fixed. Moves and resizes no longer stretch the window's picture; the
  window is laid out at each step at the size it has then, so the title
  bar and buttons keep their size (J21). Opening and closing still zoom
  evenly, which keeps proportions.
- M12 (floating places lost after tiling): fixed. A window remembers where
  it last floated and returns there (G12, G17, H12).
- M12, second note (resizing the Live window changed nothing until a
  click inside): fixed in the UI core, not in Live. A view that reads the
  window size while rendering is now subscribed to it and renders again
  when the window is resized. Menus, toasts and the widget overlay read it
  the same way and had the same gap (J22).
- M03 (wrap on or off), M10 (errors as system notifications), M11 (any
  number of windows per workspace, kept at a usable size with layers):
  planned in the spec, section 10, "Later".

Frame round (2026-12-03): the owner's M06 and M10 notes and the measured
problems (a 256-byte title put Close about 930 px outside its window; the
top-right resize corner covered Close's top right 8 by 8) are J37 to J50.
M10's notice is now in Live (J43); M19 to M27 are the frame round's feel.

After the owner tried the frame round (2026-12-03):

- The top of each frame was a different colour (a 1 px highlight line):
  removed, the edge is one colour all round again.
- A floating window let go after a drag sprang back about 18 px and
  returned: the drop started a spring toward the old place before the
  move was made. Now the move is made first and the window settles where
  it lands; tile drops and resize ends take the same path (J51).
- Removing the shown workspace did not slide: the neighbour now slides
  back in, carrying the removed one's windows from where they were seen
  (J52).
- A refused key bumps the whole shown workspace, not only the focused
  window (J44).
- Live now has the frame HUD (F3) and frame log (F4) for frame times on
  the real GPU.

Not covered by anything yet: the GPU's pixels (the J50 goldens are the CPU
reference renderer), keys on Linux (Alt, under Hyprland), screen readers on the frame
(the semantics are checked, not a reader), real key repeat timing, and
many windows' cost on a weak GPU.
