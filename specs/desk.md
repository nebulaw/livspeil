<!--
SPDX-FileCopyrightText: 2026 Livspeil contributors
SPDX-License-Identifier: CC-BY-4.0
-->

# Livspeil desktop (v0)

Status: **accepted** (2026-12-02, D79 to D83). Nothing here is built beyond
the black window of D78. Roadmap P2, ahead of the Floor (P3).

## 1. What it is for

Live Mode is the desktop people use. It is built now, as an app
(`livspeil-live`), so that it can be designed and lived with before the
Floor exists. It is not a mock: the model, the policy, the layouts and the
Shell built here are the ones the Floor will run. Only the backend changes.

Done (for this spec) when, in the app, several windows can be opened,
arranged by mouse and by keys, floated or tiled Hyprland-style with smooth
motion, and placed by rules, all through one command bus that a client
cannot misuse.

## 2. Principles

1. **Adversarial by default.** Every client is treated as hostile. It owns
   its content and nothing else. It asks; the desktop's policy decides.
2. **One model, many backends.** The desktop is a headless model with no
   platform code. The app shows it in a winit window; the Floor will show it
   on outputs with Wayland clients.
3. **Every change is a command.** From the keys, the pointer, the Shell,
   a client's request, a rule or (later) Dream Mode alike: one bus, with
   the origin on each command, checked by policy, journaled.
4. **Keyboard first.** Every action is a named command with a binding. The
   pointer calls the same commands.
5. **Fixed defaults, fluid everything.** Out of the box it behaves like
   macOS. Layers, their order, grids, layouts and the Shell's placement and
   style can all be authored. The one exception is the trusted band
   (section 4).
6. **Motion is part of the function.** Window moves are springs from
   `motion.toml`, interruptible and retargetable, and they never re-render
   a client.

## 3. Where the code lives

```
livspeil-desk     headless model, commands, policy, layouts, rules.
(GPL)             No UI, no platform. Tested like the kernel.
      |
Shell and chrome  the menubar and the launcher (livspeil-shell, over the
(Livspeil UI)     messages of section 5a); window frames and the arrange
                  menu, in Live.
      |
backend           livspeil-live, started with `livspeil wake`, in one of
                  three ways (below). livspeil-floor is the Wayland side:
                  Smithay, real clients (D89).
```

How Live runs (D86, D87, D89). One desktop, one model, one Shell and
frame, one renderer (Livspeil UI); only where clients come from and
where pixels go differ:

The complete protocol and platform mapping is in
[`specs/floor.md` (part 1)](floor.md). The session runs
on the seat today (`make session`, now routed through `livspeil wake`); plain
`livspeil wake` starts the session when run from a local console, while a live
desktop or remote SSH shell is rejected unless the operator opts in explicitly
(board A43).

| Way | Command | Platform | Clients | Draws to |
|---|---|---|---|---|
| Augmented | `livspeil try --demo` | macOS, Linux | Sample clients in process (`Blank`), with Live's layers | A window |
| Nested | `livspeil try [APP...]` | Linux | Real Wayland clients on Live's own socket, served by the Floor | A window inside another compositor (Hyprland) |
| Session | `livspeil wake` | Linux | Real Wayland clients | The screen: DRM/KMS on a TTY or from a login manager, like Hyprland |

A Wayland client is one more `Client` behind Live's message boundary: it
only asks, through the same requests and policy as the sample clients.
Its pictures reach the UI through `SurfaceSource`, on the UI's own GPU
device. Shared-memory buffers (`wl_shm`) are uploaded in safe code;
zero-copy GPU buffers (DMA-BUF) and drawing to the screen in a session
need `unsafe`, kept to one small crate (D88).

- `livspeil-desk` depends on no UI, windowing or GPU crate, like the
  kernel crates. Live depends on it; the Floor does not: it knows windows only
  by Live's messages.
- The Shell is a crate of its own, `livspeil-shell`, which knows the desktop
  by the messages of section 5a only, and the menus of apps by the service of
  section 5b. The window frames stay in Live (D112).

## 4. The model

**Surfaces.** Anything the desktop shows: a window, a Shell panel, a popup.
A surface has an id, an owner (a client), a role, the layer it is in, a
rectangle, a state (floating, tiled, filled, fullscreen) and, for windows,
a title and an app id.

- Ids are unforgeable: generation-counted handles that the desktop hands
  out. A stale or foreign id is refused, never reused silently.
- A client can name only its own surfaces.
- Titles and app ids are cleaned where they enter, by one function
  (`clean_text`) on every path that carries them (opening a window, setting
  its title or app id): text longer than 256 bytes as sent is refused;
  then the characters that reorder text (bidi embeddings, overrides and
  isolates, U+202A to U+202E and U+2066 to U+2069) are dropped, each run of
  control characters (C0 and C1, tabs and line breaks among them, delete,
  and the line and paragraph separators U+2028 and U+2029) becomes one
  space, and spaces at either end are trimmed. The desktop keeps, shows and
  matches rules against the cleaned text only, so a client cannot break
  the title bar into lines or make it read backwards.

**Layers.** An ordered stack of named layers, back to front. Each layer
has a kind that says who may put surfaces in it and how they are placed:

| Kind | Holds | Placed by |
|---|---|---|
| background | the desktop's backdrop (black now; the World later) | the desktop |
| windows | application windows | the workspace's layout |
| shell | menubar, launcher, panels | the Shell, anchored to edges |
| overlay | notifications, transient system UI | the desktop |
| user | anything an author adds | the author's grid or free placement |

- The default stack is background, windows, shell, overlay.
- Authors can add layers, reorder them, restyle them and put Shell pieces
  in any of them. Several window layers are allowed (for example a pinned
  layer above the normal one).
- **The trusted band** sits above every layer and is not part of the
  stack: lock screen, permission prompts, the indicator that an app is
  recording. No author, scene or client can place anything above it,
  restyle it or remove it. This is what makes the rest safe to open up.
- On Linux the Floor maps these to wlr-layer-shell's background, bottom,
  top and overlay for third-party Shell clients, and keeps its own layers
  around them.

**Workspaces.** Each has its own windows and its own layout. There is one
by default, as on macOS; more are added and removed by the person (a
command, a key, later the Shell). Removing one moves its windows to its
neighbour. One output for now (the app window); several outputs come with
the Floor.

**Minimized windows** (F14.2). A minimized window stays on its workspace and
is not shown: it is in no stack and has no tile, so its neighbours take the
room, and keys do not find it. It keeps how it was placed, follows its
workspace's layout, and is shown again only by being given the focus: as a tile
if it was one, or floating when no tile has room. A fullscreen one leaves
fullscreen first. An app may minimize its own window, but not while it is
fullscreen (games do that by themselves when they lose the keyboard), and when
it wants to be back that is a wish for attention, never the focus. An X11 app is
told (`_NET_WM_STATE_HIDDEN`). It goes 48 px down, toward the dock, and fades,
as a window sent to another workspace goes toward that (`[overrides.send]`).

**Focus.** At most one window has the keyboard. Focus changes only by a
user action, a rule, or the desktop closing the focused window. A client
asking for focus gets an attention marker instead, never the focus. The
one exception is a launch: a client the person started may focus its
first window. A client may host several apps (XWayland hosts every X11
app); the backend, never a client, tells the desktop each time a new one
starts behind it (`Desktop::launched`), and that app's first window may
take the focus too. A client holds at most 8 such grants, each spent by a
window that opens. Only a focused window may become fullscreen, so a
window that opens behind the person and asks for it is refused.

## 5. Commands and policy

Every change is a command with an origin: `user`, `shell`, `client(id)`,
`rule`, `author`.

- Window commands: open, close, focus, raise, move, resize (by the
  pointer, or by the keys one edge at a time: `Resize`), fill, restore,
  set state (float, tile), minimize, move to workspace, move to layer.
- Layer and workspace commands: add, remove, reorder, switch.
- **Client requests** are the only commands a client can send: set its
  title and app id, ask for a size, ask for attention, ask to be
  fullscreen or not (slice N3), minimize one of its windows, close itself, open a popup inside its own
  window. Everything else from a client is refused.
- Policy runs before a command applies. Refusals are values (typed errors),
  logged, and never crash the desktop.
- Commands are journaled. Arrangement edits made in Dream Mode will be
  undoable; focus changes in daily use are not undo steps.
- A client that fails (panics, stops answering) is contained: its window
  shows that it failed and can be closed. In the app, clients are our own
  code in process; their boundary is message-shaped so they can move out of
  process unchanged.

## 5a. The messages between core and shell

Built 2026-12-26 (D121): `livspeil-shell-messages`, and the core's side in
`livspeil-live/src/live/shell.rs`. The menubar and the launcher are on them. The core owns the desktop; the shell
(menubar, dock, launcher) keeps a copy it can always rebuild. A part of the
shell uses these messages only and never sees `Live`.

- **Core to shell** (`Told`): a snapshot at the start, then numbered changes,
  and an answer to each request. A change carries a whole value ("this window
  is now like this"), never a difference. What the shell knows already is not
  sent: a window's place on the screen is not part of the messages, so a drag
  sends nothing.
- **Shell to core** (`Ask`): each is a command of section 5 with the origin
  `shell`. It says what is wanted (`Fill(true)`), never "the other way round",
  and names windows and workspaces by handle, never by position: the shell's
  copy may be a moment old. What is gone is refused (`Gone`), and so is
  removing or laying out a workspace that is no longer the shown one
  (`NotShown`).
- **Whether the launcher is open** is the core's to say, as part of the state:
  the desktop's keys open and close it, and what they do depends on it
  (section 8). A message "open it" could be lost with the ones a snapshot
  replaces; a state cannot. The shell closes it at once when the person does
  (Escape, a press outside, a choice) and asks the core to agree
  (`ShowLauncher(false)`); until that is answered, what the core said before
  does not open it again. The core reads what was asked before it acts on the
  launcher's key, and the shell hears of it at once, not with the next
  picture, so that the next key goes to the right place.
- **Starting an app** is asked for by its desktop file id (`Start`), never as a
  command: the core has its own reading of the installed apps, looks again
  before it starts one, and refuses what is not installed (`NotInstalled`),
  what the system refuses, with its words (`NotStarted`), and everything where
  no app can be started (`NotHere`; the state says so before, `starts_apps`).
- **Order:** an answer comes after the changes it caused, so a shell that
  reads "done" sees the result.
- **Falling behind:** both queues are bounded (256 and 64). A full one towards
  the shell is replaced by a snapshot, and no answer is lost; a shell that
  misses a number asks for a snapshot, and hears no answer before it.
- **Not in them:** pictures, the pointer, anything per frame. How the shell's
  picture and input travel is designed with the split into processes (D112),
  which replaces the queues and keeps the messages: each survives as bytes.
- Window frames, keys, drags and motion stay in the core.

## 5b. The menus of apps

Built 2026-12-27 (D122): the menubar shows the menus of the app with the
keyboard between its name and the Window menu. Who does what:

| Part | Its share |
|---|---|
| Floor | Takes an app's word for where a window's menus are (`org_kde_kwin_appmenu_manager`), or says whose window it is. It never looks there. |
| Core | Keeps that place with the window (`Request::SetMenu`, `MenuPlace`) and tells the shell (`Window::menu`), as it does the title. |
| `livspeil-app-menus` | The only part on the session bus, on a thread of its own: the registrar apps look for, the menus themselves, and what is done in them. |
| `livspeil-shell` | Asks for the menus of the window with the keyboard, shows them, and says which was opened, closed and chosen. |
| `livspeil-ui-widgets` | A menu that is filled or changes while it is open. |

- **The bus.** Apps give their menus as `com.canonical.dbusmenu`, and only
  while somebody has the name `com.canonical.AppMenu.Registrar`; all of
  Firefox, Electron and Qt look for it as they start. A session has it before
  its first app starts. If another program has it, that one keeps it.
- **Finding a window's menus.** Firefox and Qt say where they are. Electron
  registers them under a number of its own that says nothing about a window,
  so they are found by the process: the newest it registered, which all of its
  windows share. An X11 window's are the ones registered for its number, by
  its own process.
- **The service** is a state machine without the bus (`service.rs`: something
  happened, so this is to be done) and a thin layer that does it (`bus.rs`).
  Its two ends are channels: whole values out, of which only the last is kept,
  and commands in. A demo and the tests have the other end (`pair`).
- **Its connection may end**: any program on the bus can cut this one off
  (A125). It connects again (`connection.rs`), after 0.1 s and then less and
  less often, 30 s at most, until one lasts for a minute. Apps are on the bus
  all the while under the same names, so what they registered still holds and
  the menus stay; who left meanwhile is found out, and what was on its way is
  asked for again. An item chosen in that moment is not.
- **Opening.** Many apps fill a menu only when it is opened, and Electron says
  that nothing changed when it has filled one. So on opening, the app is told
  and its menus are read again, whatever it answers. Until there is something
  in it the menu is open and not drawn: no empty box, no jump.
- **Changes.** Changes that an app tells of one by one are read together,
  30 ms later; an app that says it changed whenever it is read is read less and
  less often, every 2 s at most (`service/pace.rs`: a wait grows only by reads
  that were for nothing). The open menu keeps the highlight and its submenus by
  their words, and what comes in under the pointer between a press and its
  release is not chosen.
- **An app that hangs** has 2 s to answer. Its menus stay as they were, one it
  has not filled says that the app is not answering, and it is asked again
  after 1 s, then less often, up to every 30 s, or as soon as it says that
  something changed. Nothing else waits for it.
- **What is not trusted.** An app's menus are cut at 32 titles, 2000 items,
  8 levels and 256 letters, and its words are cleaned as titles are. Only the program that
  registered menus can take them back, and it is known by its process, which
  the bus says. At most 64 windows are registered by one connection and 1024 in
  all; a program that makes many connections can use these up, and then only
  apps that register are without menus until it ends.
- **The app keeps the keyboard** while a menu of Livspeil's is open, as on
  macOS: the menu hears the keys, and the app is not told that it lost them
  (`Env::keys_return_to`). Told so, it would hear what is chosen, on the bus,
  before it hears on its Wayland connection that it has the keyboard again, and
  Electron does nothing for a window without it (measured: 0.3 ms apart). The
  launcher does take the keyboard from the app.
- **The bar.** Menus known from before are there at once when a window has the
  keyboard again. An open menu closes when another window gets the keyboard.
  Menus that would reach the workspaces are in one menu under a "…".
- **In a window** (`livspeil try`) the session bus belongs to the desktop
  around it, and its apps would be taken away from it, so menus are shown only
  with `--app-menus`, meant for a bus of its own (`dbus-run-session`). The
  sample windows of `--demo` have menus of their own.
- **What an app needs:** Firefox and Zen `widget.gtk.global-menu.enabled` and
  `widget.gtk.global-menu.wayland.enabled` in `about:config`; VS Code
  `"window.titleBarStyle": "native"`. Qt apps nothing. VS Code carries out an
  item that has a shortcut as if its keys were pressed where the cursor is, on
  any desktop: New Text File (Ctrl+N) opens a new chat when the cursor is in
  its chat.
- **Not there:** GTK's own way (`gtk_shell1`), as no app here offers a menu bar
  by it, and Electron apps in a sandbox with processes of its own (Flatpak),
  whose process the bus and the Floor see differently.

## 5c. The dock and the board

Built 2026-12-28 (F14.2, D123), after the owner's prototype
(`prototype-dock.html`, kept outside git). `livspeil-shell/src/board` is the board, `dock` the row
it stands on, `launcher` its other setup.

- **The row** has the icon that expands it and the search, then the apps that
  are kept, then the others that are open in the order of their windows, with a
  light line between the three. That icon is Livspeil's mark, a clover of four
  leaves (`lv-clover`) on a disc of the accent: it turns by an eighth while the
  board is open, with the rest of the dock's motion. It never wraps: its icons get smaller before it
  is wider than the screen. An app is its desktop file; one without is what its
  windows say, and a window that says nothing is by itself.
- **A press** on an app starts it, or shows its window used last (one that is
  minimized only if all are); with that one in use already, its next one in the
  order they were opened. It counts down to the edge of the screen. The
  keyboard stays with the app that has it. Under the icon is the mark of an
  open app: 6 px, 16 px for the one in use, faint when all of its windows are
  minimized. A line, as no dot stands for a status (`DESIGN.md`); an app that
  wants attention has the bell. An app that was started fades in and out until
  its window is there, 10 s at most.
- **Its menu**: its windows, "New window", "Keep in dock" or "Remove from dock",
  "Quit". What does not apply is not there.
- **Expanded**, the board stands on the row, with a light line between, and is
  over the windows, which do not make room for it. It is 8 by 6 icons, less on
  a small screen, whatever is in the row; more apps scroll. A row that is
  longer than the board wraps on the same columns, with the two icons at the
  start of the lowest row, where the closed dock has them, and the last apps
  after them; one that fits stays where it is. All apps are icons,
  whose name is seen under the pointer; typing goes on in the search, the
  arrows and Enter choose. A press on an app here does what it does in the row;
  in the search it starts the app, as in the launcher.
- **One view in two places.** Closed it is drawn in the desktop, under the menus
  of apps, and does not take the keyboard. Expanded, the kit's dialog without a
  look of its own (`Dialog::set_bare`) draws the same view over everything: it
  has the keyboard, takes the press beside it, and the desktop's keys close it
  as they close the launcher. It is in one of the two at a time (`Slot`).
- **Dragging.** An app is moved within the row, kept by dragging it in from the
  open ones or the board, and taken off by letting it go elsewhere ("Remove").
  Escape puts it back. The row makes room where the app would be: of all the
  places, the one nearest the pointer.
- **Kept apps** are in `~/.local/state/livspeil/dock.toml` until the settings
  store (D113). One that is not installed stays in the list and is not shown.
- **Its room** is asked for as the menubar's (`Ask::Reserve`), and is the closed
  dock's; notices stand on it. Over a fullscreen window it is out and nothing of
  it is drawn; the pointer at the bottom edge calls it out
  (`Screen::revealed`), but not while an app holds the pointer.
- **Left out:** a key that goes to the dock (the launcher has all apps by keys);
  dragging out of the launcher; badges with a count (F14.4); several screens. In
  the Debug mode the expanded board is not in the emulated screen.

## 5d. Settings

F14.5, the Settings app of D27. Its experience is the owner's approved
prototype (`prototype-settings.html`, kept outside git, December 31); this
section is what is built from it. To build in this order (board A128 to
A134); the cases are section S of `docs/test-plan.md`.

**What a person meets.**

- One window, `Settings`, opened from the launcher, the dock or the
  manta's menu; opening it again brings the open one forward. It opens on the
  pane seen last.
- One bar (D126, Unified): the window has no title bar of Live's. A band
  at its top, as high as `[components.settings] toolbar_height` (44 px, the
  height Live centres its buttons in), holds over the sidebar the search
  field and over the pane back and forward, the pane's name (once its
  heading has scrolled away), the Demo or Seat badge, and the room Live's
  arrange and close keep free, at the end `window.buttons` names (at the
  start the search field begins after them). The band's empty space, in
  both columns, moves the window, swaps tiles and double-clicks to fill;
  its controls keep their presses. The sidebar runs the window's full
  height. The window's name is still the pane's.
- The sidebar: search at its top (the kit's text field with a search icon
  and a button that empties it, lit while it has the keyboard), the
  account (F14.6), then the panes in
  groups: the devices (Displays, Mouse & Trackpad, Keyboard), look and feel
  (Appearance, Motion, Accessibility), the desktop (Desktop & Windows,
  Dock & Launcher, Notifications), the services (Sound, Wi-Fi & Network,
  Bluetooth, Battery & Power, Users & Accounts), and About. The search
  stays at the top; the account and the panes scroll below it, so every
  pane can be reached in a short window. The selected row is lit with
  `highlight.row`, and no row reacts to the pointer passing over it; a
  pane's icon lies on a small app tile (D124).
- A pane: its icon, name and one line of what it is for; the toolbar's
  back and forward, and its name once that heading has scrolled away. Its
  settings stand in groups, each row its label and a line of what it does
  (what "on" does), the control at the trailing side, and a reset button when
  it is not the default. A change applies as it is made; there is no Apply.
- Holding Option shows each row's key, default and plan id, for
  `livspeil settings` (D113).
- Search starts as you type, over every setting's label, description, key
  and the other words people use for it, and opens the pane with the row lit.
- What the running host cannot apply is shown, dimmed, with a note that says
  why, and does not change: in the demo (`try --demo`, a window on macOS) the
  screen, the pointer and the machine's services are the host system's; what
  is not built yet says which part brings it (F14.3, F14.4, F14.6).
- Lists: window rules with + and - and a sheet to add or change one (a size
  only for a floating window); the desktop's shortcuts, each changed by
  pressing the new keys, a taken combination saying which action has it.
  Previews show what a setting changes as it changes: the screen's size, the
  motion of windows and workspaces, the dock, the launcher, a notification.
- About: the release, where settings live, export, import, and resetting
  everything after a confirmation.

**How it is built.**

1. **One schema** (crate `livspeil-settings`, headless, depending on no UI
   crate, like Desk). Every setting is a constant entry: its dotted key
   (`display.vrr`), its file and path in it, its kind (switch, choice,
   number with range, step and linear or logarithmic scale, colour, list),
   default, label, description, other words, the hosts that apply it, and a
   plan id while it is not built; and the panes and groups in order. The app,
   its search, the configuration page's test and later `livspeil settings`
   read this one list. It is D113's schema; until D113's store exists, its
   store is today's files (D100).
2. **Where a setting applies** is data, not code in a pane: `Hosts`, a set
   of the host modes (`HostMode::Augmented`, `Nested`, `Session`). `seat.toml`
   is the session's only. Live keeps the mode it runs in, so a client can ask
   (`Live::host`).
3. **Writing.** A change edits one key in its file's text with `toml_edit`,
   keeping the person's other keys and comments; the file's own parser checks
   the new text (`Theme::parse`, `MotionConfig::parse`, `Keymap::parse`,
   `Rules::parse`, `parse_seat`, given to the writer by Live), and only text
   it accepts is written, atomically (`livspeil_state_file::write_atomically`).
   Reset removes the key. Applying stays where it is: the watcher sees the
   file and applies it through the one path of D100. The app never applies a
   value itself, so a change from the app, a text editor or the command is
   the same change. A file with a mistake refuses edits with the notice's
   words until it is right. A list (the window rules, an array of tables;
   the keymap's bindings, the keys of a table) is written as a whole value,
   and only the entries that differ change in the text: one rule added,
   changed or removed touches that rule, so the others keep their
   comments, and a changed rule keeps its kept keys' comments. Choosing a setting's default removes its key,
   as reset does: a default is never written, so a default that depends
   on another key stays right (a top-level `interrupt` in `motion.toml`
   also sets the kinds whose built-in default differs, `workspace`). The
   schema refuses a value of the wrong kind or a choice it does not offer;
   a number's range is its file's, checked by the parser (the control's
   range may be narrower).
4. **The app** is an in-process client (`livspeil_live::settings`, app id
   `livspeil.settings`) in every host, and a built-in entry of the catalog:
   the launcher and the dock start it without a program. Built-in apps are
   one mechanism (`livspeil_live::builtin`): Live keeps each as a `Builtin`
   (its catalog entry and how it starts) and starts one when it is asked
   for, in the app the desktop is drawn in, giving it a `Home` to make its
   views and models under one owner, released when its last window closes.
   It stays a `Client` behind the same messages; its window's content is a
   view (`Client::content_view`), which gets the keyboard when the desktop
   focuses the window. Asking for one that runs focuses its window. Each
   built-in app is one entry of one list: its id, name and picture, the
   hosts it exists in, and how it starts. Its picture is Livspeil's own,
   drawn at once wherever it runs (no folder holds it, so it waits for no
   reading of the disk and an icon theme does not replace it): the
   launcher, the board and its window's button in the dock show it. Settings is in every host; the
   sample window (`Blank`, `livspeil.blank.desktop`) only where sample
   clients exist (not on the seat), and each start opens a new one, titled
   with the launch key's count ("Window 3"). Its views send
   requests (the window's title) as any client does, from `Client::poll`,
   after they `Poke` it.

   What the app decided where the prototype left it open: the window opens
   at 940 by 680, on Appearance the first time and then on the pane seen
   last (`settings.toml` in the state folder). A pane with a host note
   (the seat's and the services') is locked in every host but the session:
   a lock in the sidebar, its note at its top, its rows dimmed; a row that
   cannot apply in a pane that is not locked says why under its words
   (what is not built names its part). The rows read the files again when
   the watcher reports a change, and after each change of their own; a
   control that is a view (a slider, a stepper, a pop-up menu) is made
   once when the app starts and follows the files, writing only what the
   file does not hold yet, so a refused value springs back. The accent's
   own colour is typed in a popover and checked by the theme's colour
   parser before it is written; "Your colour" is shown while one is set.
   Appearance's Font group (D128) sets the family of the interface
   (Interface), of headings (Headings) and of monospaced text
   (Monospaced): each control is a pop-up menu's closed look showing the
   family's name drawn in it, or "Livspeil default"; it opens a menu with a
   search field over the families installed, "Livspeil default" first and
   each drawn in itself (Monospaced lists only fixed-pitch families). The
   list is found when a menu first opens, never before. Choosing writes
   `fonts.<role>.family` to `theme.toml`; "Livspeil default" removes it.
   The window's keys: Cmd or Ctrl+F and `/` search, Escape clears it, Cmd
   or Ctrl+[ and ] go back and forward, Option held shows keys (none while a
   sheet is open). The window rules' list has a column each for what a rule
   matches, how the window opens, its workspace and its layer; a press
   selects a row, a double-click, Return or Edit… opens the rule's sheet,
   + an empty one and - removes the selected rule. The sheet is drawn over
   the Settings window, which it dims and holds inert, not over the
   desktop; Escape cancels and Return is Done. It keeps a rule's keys it
   does not show (a second pattern), offers "Not set" for how a window
   opens only when the rule does not say, and writes a size only for a
   floating window. A rule the parser refuses keeps the sheet open with its
   words; an empty pattern, or a size that is not two numbers, is refused
   before. The shortcuts list each of the desktop's actions this host
   binds by its words (named once, beside its keys, in Live's table of
   actions), in groups: windows, arrange, workspaces, the launcher and the
   session. A click on its keys records new ones; Delete or Backspace
   while it records removes them; reset puts the default back and Restore
   Defaults every one, keeping the person's other bindings. The file
   changes a shortcut by binding the new keys to the action and its
   default keys to `none`, which takes them from it. Keys another action
   has are refused, and the row says which action has them. The
   manta's menu has "Settings…" above Log out.

   About (A132, `livspeil_live::settings_exports`): the release with its
   stage's name ("Eden 0.1.21"), read from the workspace's `Cargo.toml`
   as the release commands read it; the host; the settings folder; and the
   person's settings as files. There is no file chooser in Live, so
   exports are kept in one folder, `exports` next to the app's state
   (`~/.local/state/livspeil/exports`), which About names with a button
   that copies its path.
   - **Export** writes one TOML file holding every settings file's text
     as it is, comments and all: one table for each, keyed by its path in
     the settings folder (`["ui/theme.toml"]`, its `text`), named by the
     local time (`settings-2027-01-01-103012.toml`).
   - **Import** opens a popover listing the exports and backups there,
     the newest first (the eight newest). Choosing one gives every file in
     it to its own parser (the store's) before anything is written: one
     refused file refuses it all, and a dialog names it in the parser's
     words. Then each is written atomically through the store, and the
     watcher applies them as any change.
   - **Reset everything** asks first (a dialog that says what changes),
     then removes every key the schema owns through each setting's reset,
     lists among them (no window rules, no shortcuts of the person's).
     Keys the schema does not own stay, and so do comments on lines of
     their own (above what follows, or at the end of the file); a file
     with a mistake refuses it, and nothing is written.
   - **Undo is an import.** Before an import or a reset writes anything,
     the files as they are are exported as a backup (its name ends in
     `-backup`); the toast after says which, and importing it undoes it.
     There is no second undo path.
5. **New widgets in the kit**, each with its sizes as a component style:
   a slider's tick marks and end labels, a stepper, colour swatches, a key
   recorder, and the sidebar's list of panes with search.

Per change: one small file written; nothing runs per frame. When D113's
store is built, the writer targets it and the TOML files become export and
import.

## 6. Layouts

A layout is a policy over one workspace: given its area, its windows and
the focused one, it says where each window goes. Layouts are swappable
behind one trait; adding one does not touch the core.

- **Floating** (default): macOS behaviour. New windows open centred or
  cascaded, keep their size, move and resize freely.
- **Dwindle** (Hyprland's default): a new window splits the largest tile
  of its workspace (of tiles of one size, the one focused last, then the
  newest), across that tile's longer side; a split keeps its direction
  when its box later changes shape, so a tile only grows when its box
  does. Resizing moves the split. A window can be floated inside a tiled
  workspace and tiled back.
- **Tiles have a minimum size**: no split may leave either half smaller
  than the smallest window (200 by 120) after the gap, and no resize
  (by the pointer or `Resize`) moves a split past that, for every tile on
  either side. When no tile has room, a window that would become a tile
  is not placed and the change is refused (`TilesFull`); Live tells the
  person that the maximum number of windows in tiling mode is reached.
  This holds for every way a tile is added: a window opening, a rule that
  tiles it or sends it to a tiled workspace (at opening the window is
  refused; on a retitle the rule's tiling or move is left out), tiling a
  floating window, sending a window to a tiled workspace, switching a
  workspace to dwindle (refused whole when not all its windows fit) and
  removing a workspace whose windows would join a full tiled neighbour.
  A refusal changes nothing and journals nothing.
- **A smaller area is not refused.** When the area shrinks (the output
  or the app window gets smaller), every tile is kept with its splits and
  laid out in the new area, even where some become smaller than the
  minimum; nothing is untiled or moved away. They grow back with the
  area, no tile is added until one has room again, and a split that
  cannot keep both sides large enough does not move.
- **Grid** (authored, later slice): named cells an author defines; windows
  snap to cells, and rules assign them. Grids are data, not code.

Changing layout or state animates every affected window with the style of
that kind of change (`open`, `close`, `send`, `move`, `resize`) in the
`windows` motion scope (`[changes.<kind>]` and `[overrides.windows]` in
`motion.toml`). Where a window should be and where it is seen are one
record on the retained scene (`livspeil-live/src/stage`, board A58), and
only the stage writes the windows' layers (frame pipeline 4.1): a window
that only moves is moved by whole device pixels, and one whose size changes
is laid out at each step at the size it has then (its own subtree only, through the layer's frame), so its title
bar and buttons keep their size; opening and closing zoom it evenly. A
step of a motion renders no view, and a window whose size changes has its
app draw once (D119, below). (First
built with a stretched picture; the owner saw title bars squash and
balloon, 2026-12-03.)

How motion behaves (owner's decisions, 2026-12-03):

- **Nothing jumps.** A change during a motion starts from where the window
  is seen, at its opacity and with its speed. A window caught by the
  pointer while it moves is dragged or resized from where it is seen; one
  caught while it opens goes on growing to its full size in the hand. A
  window closed or sent away while it opens or moves leaves from where it is
  seen, and does not go on to its place.
- **Overshoot only from the pointer.** Whatever a key, a button, a menu or
  a program starts (fill, restore, arrange, nudge, tiling changes, the
  workspace slide, single presses and held repeats alike) settles without
  overshoot. A window let go after a pointer drag (a tile dropped on
  another, or going back to its place) carries the pointer's speed and
  settles; it bounces only where the person set a spring (owner,
  2026-12-25).
- **What leaves is a little faster**: closing, and sending to another
  workspace, take 0.85 of the time (`[changes.close]` and `[changes.send]`
  `speed`).
- **A change is as quick whenever it comes** (owner, 2026-12-26): one that
  takes over a running motion, or a window that is thrown, needs no longer
  than one from rest.
- **Sent windows leave sideways**: a window sent to another workspace (key,
  menu or rule) slides about 48 px toward that workspace's side (the side
  the workspace slide would bring it from) and fades, without scaling. It is
  the window itself, with its content; sent back before it is gone, it turns
  round.
- **What leaves takes no input.** The pointer goes through a window that is
  closing or sent away and meets what is under it.
- **A change of size is one redraw** (owner, 2026-12-26, D119). A picture
  is never scaled: it is shown at its own size from the top left, cut off at
  the frame. While the desktop takes a window from one size to another, the
  frame goes by the clock alone and the window's app draws once
  (`Stage::ask`, `Show::telling`, `Live::ask`):
  - On the way the app is asked for the larger, each way, of what it was
    asked last and where its window goes. A window that *grows* has its app
    draw for its place at once, and the frame comes to that picture. One that
    *shrinks* keeps its picture, cut off at the frame, and its app draws for
    its place when the window is there. One that grows one way and shrinks
    the other is asked for a size that covers both ends, then for its place.
  - So a picture covers its window all the way and no part of a window is
    bare, but for the frames the app of a window that grows takes to draw
    (the window's background shows there, A108).
  - A window is there within a pixel of its size: the last pixel of a way is
    taken at once, and the picture drawn for the place fills it from then on.
    Its edge that is nearer to where it goes stays where the clock has it, so
    no edge moves by a pixel for it and a window that only moves is as the
    clock has it. Everything that asks where a window is seen asks the same
    (`changes::frame_seen`): what is drawn, the pointer taking a window, and
    a window that leaves.
  - Turned round on its way, a window keeps the picture it has, which covers
    it, and its app draws again when it is where it goes now.
  - By hand an app is asked for each size the pointer gives, with
    `resizing`, as before; a window held by its title bar keeps the size it
    is seen at, and its app is asked for that; one that leaves or closes
    keeps the picture it has. Placed at once (Reduce Motion), an app is asked
    for its place.
  - In the frame the desktop gives a window another size its app is told
    once, after the stage has followed (`Live::settle_sizes`); what else
    changed of it (that it is tiled, where it is) it hears at once, at the
    size it has. A change of the keyboard focus reaches a window on its way
    at once (A99).
- **Reduce Motion keeps fades**: windows are placed at once, but opening,
  closing and sending fade; a workspace switch is a crossfade.
- **Workspaces are groups**, one per workspace, always mounted and placed
  by their layers: the shown one in place, the others hidden (no opacity,
  no pointer, hidden from assistive technology). A switch moves the two
  groups side by side on the `workspaces` motion scope, so
  `[overrides.workspaces]` tunes or turns off the slide without touching
  window motion. Windows of a workspace that changed while hidden arrive
  where they belong; they move only with their group. A second switch
  during a slide lands it and starts from there, or with
  `[changes.workspace] interrupt = "continue"` goes on from what is seen.
- **What moves is caught by the press** (owner, 2026-12-26, Eden 0.1.15
  candidate 1; A114). A drag begins once the pointer has gone 3 px, and by
  then a window that moves is gone from under it. So a press on the title bar
  or an edge of a window that is seen moving, by itself or with its
  workspace, takes it at once (`Element::drag_at_press`,
  `Show::is_window_moving`). Let go without a drag it goes on to its place,
  and the press was a click. While an edge is held a slide waits
  (`Strip::wait`): the edge stays under the pointer, the tiles stay beside
  each other, and only the side that is dragged changes; let go, the slide
  goes on. It does not wait while windows of a removed workspace stand still
  (below): it is what brings the others beside them. Of a tile that is still
  on its way only the split under the pointer is dragged, and tiles trade
  places only once they are where they are seen.
- **A crossfade does not go dark.** Under Reduce Motion the workspace that
  leaves stays until the one that comes covers most of it, and then fades: two
  that are half there would let the black behind them through, a flicker. It
  goes on from what is seen, whatever `interrupt` says. After a removal there
  is nothing left to fade, and the other workspace is there at once.
- **What stands still is not on the strip.** Workspaces slide together, on
  one strip of the scene (`stage/strip.rs`). A window that has to stand still
  meanwhile is taken off it, into the root of the scene, where nothing moves
  it (`Book::lift`): the windows of a workspace that was removed while it was
  shown, as the one they go to slides in under them, and a window the
  pointer takes by its title bar during a slide, which stays under the
  pointer. When the
  switch is over they join their workspace, which is where they are then
  (`Book::join`); a second switch takes them along with it. So no motion runs
  against the slide to hold them in place. One that is closing fades where
  it stands. With `continue` a workspace comes in beyond every one that is
  still seen on its side, so none is replaced where it is.
- **Drawing only what changed.** Each window is a view of its own, drawn
  again only when its place, state, title, marks or focus change (known
  from the desktop's change events); opening, closing and focus changes
  draw the desktop's list of windows and the windows concerned, not every
  window. An edge resize draws nothing while it moves: the window and the
  tiles that follow it move through their layers, its resize handles are
  anchored to its sides, and one command places them at the end. A
  cancelled resize springs back.

Every window has a floating place from the moment it opens, a tile or
not: where it would have opened floating, and later where it last
floated. When it stops being a tile (its workspace goes back to floating,
it is floated, a rule floats it, it moves to a floating workspace), it
goes there, never where its tile was (owner, December 10). Wherever a
window ends up floating, its size fits the area and it stays within
reach.

A window opens (floating, or as its floating place) at, in order: the
size a rule gives; its app's last floating size, when `remember_size` is
on (the default); the size its app asks for, unless that is smaller than a
sixteenth of the area (a quarter of its width by a quarter of its height), when it opens at 60% of the area's width and height.
It is centred, each next window a step down and right, or, with
`open_position = "remembered"`, where its app's last window floated. Each
app's last floating place (by app id, at most 256 apps) is kept in
`~/.local/state/livspeil/places.toml`, written when a window closes.

## 7. Window rules

`~/.config/livspeil/desk/rules.toml` (`$XDG_CONFIG_HOME/livspeil/desk/`
if set), strict like the other config files (an error names line and
column; the last good rules stay), hot-reloaded:

```toml
arrange_menu_delay = 0.7    # seconds resting on arrange before its menu
remember_size = true        # open at the app's last floating size
open_position = "centre"    # or "remembered": where the app's last floated

[[rule]]
match = { app_id = "terminal" }
state = "tiled"             # floating | tiled | filled
workspace = 2               # 1 to 32; missing ones are made, not shown

[[rule]]
match = { title = "Picture in picture*" }
state = "floating"
size = [480, 270]           # frame included
layer = "pinned"            # a window layer by name (L5 makes more)
```

- `match` takes `app_id`, `title` or both; every key given must match.
  Patterns are exact text where `*` is any run of characters and `?` one
  character.
- Every matching rule applies, in file order; a later one wins where it
  says something else. At most 256 rules.
- Rules run when a window opens and when its title or app id changes; a
  change applies only the rules that did not match before, so a title that
  keeps changing does not keep moving its window. They do not run on
  windows already open when the file changes.
- What a rule does is applied by the desktop as layer, workspace, size,
  then placement, and journaled with origin `rule` and the rules' positions.
  A window a rule sends to another workspace does not take the focus.
- The parser and the matching are in `livspeil-desk`, for the Floor too.

## 8. Keys

Every action is a keymap action in `keymap.toml`'s format, rebindable.
`mod` is the desktop's modifier: Super on the Floor, Alt (Option) in the
app on every system, since the desktop the app runs in keeps Cmd (macOS)
and Super (Linux compositors such as Hyprland) for itself.

| Action | Default |
|---|---|
| `desk.focus.left/right/up/down` | mod + arrows |
| `desk.move.left/right/up/down` | mod + shift + arrows |
| `desk.fill` (fill or restore) | mod + F |
| `desk.fullscreen` (fullscreen or back) | mod + shift + F |
| `desk.float` (float or tile) | mod + V |
| `desk.minimize` | mod + M |
| `desk.close` | mod + Q |
| `desk.workspace.1..9` | mod + 1..9 (the first nine, if they exist) |
| `desk.to_workspace.1..9` | mod + shift + 1..9 |
| `desk.workspace.add` / `desk.workspace.remove` | mod + N / mod + shift + N |
| `desk.workspace.next` / `desk.workspace.prev` | mod + ] / mod + [ |
| `desk.layout.next` | mod + L |
| `desk.cycle` / `desk.cycle_back` | mod + Tab / mod + shift + Tab |
| `desk.resize.wider` / `desk.resize.narrower` | mod + ctrl + shift + Right / Left (the right edge, 64 px) |
| `desk.resize.taller` / `desk.resize.shorter` | mod + ctrl + shift + Down / Up (the bottom edge, 64 px) |
| `desk.launcher` (open or close the launcher, slice S1) | mod + Space |
| `desk.launch` (a blank test window) | mod + Enter |

These keys act wherever the keyboard is. Live's root view (`root.rs`), above
the desktop and the layer menus and the launcher open in, takes them on their
way down, before a menu or a text field with a key of its own sees them. What
is open closes, as for a press beside it (`Env::dismiss_popups`, and the apps'
own menus: `Client::close_menus`), the desktop has the keyboard again, and the
key acts. With the launcher open, its own key and `desk.close` close only the
launcher. While the Debug mode locks the keys or the input, only its own are
taken, wherever the keyboard is.
What has the keyboard can claim every key (`Element::claims_keys`, asked
with `App::keys_claimed`): the root then takes none, and the key goes where
the keyboard is. Only a field recording a shortcut does (the kit's
`KeyRecorder`, while it records), since it must be able to take any shortcut,
the desktop's own too.

The Debug mode's tools (mod+0, mod+equal, mod+minus) are its keys only while
it is shown.

Every other key goes where the keyboard is, and in the desktop to the focused
window's client. A client has the keyboard while keys reach the
desktop (`App::keys_reach`, followed with `App::observe_focus`), or do so
again once the open menu closes (`Env::keys_return_to`, section 5b): when the
launcher or a Debug control takes it, the client is told that it lost it
(`Configure::keyboard`) and lets go of a pointer it holds; its window stays the
one in use. A key let go is told to the clients' side
whoever has the keyboard then (`Client::key_released`), so it is not down
when the client has the keyboard again, and all are let go when the last
client leaves. Keys start at the desktop (`Element::focus_home`) when the
focus is on nothing, or on something around the desktop.

Holding a key repeats only focus moves, moves (`desk.move.*`), resizes
and `desk.workspace.next` / `prev`; every other action happens once per
press, so holding mod+F or mod+Q does not flip or close again and again.
A key whose action is refused, or that should move the focused window and
leaves it where it was (a tile with nothing that way, an edge at its
limit), nudges the whole shown workspace about 8 px toward the key's
direction (sideways when it has none), 24 px for a window that fills the
screen, which has no gaps around it to show it, and comes back without
overshoot, in the time of a move (`ChangeKind::Nudge`, `[changes.nudge]`), on the
`workspaces` scope: not on a repeat, not during a switch, not
under Reduce Motion, and not when the refusal is told in words.

## 9. The window frame

Drawn by the desktop, never by the client, so a client cannot imitate
another's frame and every window looks alike.

**Who draws the bar (D126).** A window has one of three styles:

- *Framed* (the default): Live's title bar and buttons, as below.
- *Unified*: the app's content fills the window and its own toolbar is the
  bar. Live draws its buttons over the toolbar's end, at the place the
  setting `window.buttons` names (trailing by default, or leading), and
  tells the app that rectangle so it keeps it free. What the app marks with
  `window_handle()` moves the window: a press-drag on its empty space
  (not on a control inside it) starts the title bar's own drag, with the
  same tile swap, drop target and look, and a double-click toggles fill as
  Arrange does. The edges and corners resize as on any frame; the title is
  not drawn but stays the window's name. Fullscreen hides the bar as
  before. Settings is the first: its search, back and forward and the
  pane's name share one band with Live's buttons.
- *Client*: an app that draws its own bar and buttons (Firefox, GTK and
  libadwaita apps) gets no title bar and no buttons from Live, only its
  corners, shadow and resize edges, so nothing is drawn twice. A Wayland
  client is *Client* when it asks for client-side decorations
  (xdg-decoration) or does not use the protocol; the Floor then honours
  `xdg_toplevel.move`, `resize` and `show_window_menu` through Live's own
  drag, resize and arrange menu, sends `wm_capabilities` (window menu,
  maximize as fill, fullscreen; no minimize while Live has none), and takes
  the window's size from `set_window_geometry`, so a client's own shadow
  is not part of it.

How it is built (Framed and Unified, A135; Client is A136): the style is
part of opening a window (`Request::OpenWindow { style }`), kept with the
surface (`Surface::style`), and every reader takes it from there.
`frame::window` draws each style from the one place, and the content size
is the window less a bar of `frame::title_bar`, which is 0 for Unified (and
when fullscreen); the configure sent to the app, `Request::AskSize` from the
Floor, the Debug mode's drawings and outlines all go through it.

- *Handles* are a mark of the UI core, not of Live: `Element::window_handle()`
  on any element (Live's own title bar is one too). A primary press on a
  handle, or on something inside it that takes no pointer input itself (no
  click, drag or press handler, not focusable), asks the window it is in for
  a move; a double press (400 ms, 4 px) for a zoom. The window it is in is
  the nearest element around it that is a window
  (`Element::on_window_request`): Live's frame. Without one the host's own
  window hears, which is how a custom title bar moves a winit window.
- The frame answers a move by taking the press as its one drag
  (`EventCx::drag_press`): the drag the title bar had (`drag_window`: tile
  swap, drop target, the 90% look, catching a window in motion by the
  press). A press on the content never starts that drag: the core skips a
  window's own drag when it looks for what a press drags. A zoom is arrange's
  click (fill or restore). The decision is made once, on the press.
- Live tells the app where its buttons are in its configure
  (`Configure::buttons`, a `ButtonsPlace`: the end and the size of the box in
  the top corner, none while Live draws the bar or the window is
  fullscreen), again whenever the setting or the window's style or state
  changes it. An app in process is drawn again then (Live notifies its
  content view), so it reads the place in its view; an app out of process
  will get the same two facts through a small protocol.
- In a Unified window the buttons are centred in its top 44 px
  (`UNIFIED_BAR`, against the title bar's 36): a toolbar holds controls, so
  it is taller than a title bar, as on macOS, and an app's toolbar of that
  height lines up with them.
- The buttons are the frame's last children, above the content and the
  resize edges: they take the pointer first, and the app cannot move or
  restyle them. With `window.buttons = "leading"` they sit at the start,
  close at the corner, and the title follows them; the arrange menu then
  opens with its leading edge under the button.

- macOS-like: continuous rounded corners, shadow, a title bar with the
  title at the leading edge.
- **Two buttons, at the trailing end by default** (`window.buttons`,
  D126): arrange, then close (mirrored at the leading end).
  - **Arrange**: a click fills the window, a second click restores it.
    Resting on it for 0.7 s (configurable; 0.4 s until the owner found it
    too eager, 2026-12-03) opens the arrange menu under it, trailing edges
    aligned, as macOS does on its green button: fill, restore, left and
    right halves, quarters, centre, float or tile, move to workspace. Every
    entry is a command with its key shown the platform's way (symbols on
    macOS). The pointer must rest: the delay starts again whenever it moves
    more than 3 px, and a press (or a drag begun) on the button holds the
    menu off until the pointer leaves. Nobody asked for the menu, so it does
    not take the keyboard until it is pressed: typing goes on in the app and
    closes it, and Escape only closes it.
  - **Close** asks the client to close. A client that does not answer in
    time is offered to be closed by force.
- Dragging the title bar moves the window, and a double-click on it fills
  or restores it as arrange does; edges and corners resize it.
  In a tiled workspace a drag swaps tiles, and a resize moves the split.
  The buttons are above the resize handles: where a corner meets a button,
  the button takes the pointer. While a tile is dragged, the tile it would
  trade places with shows a faint neutral overlay (fading in and out), and
  the dragged tile is at 90% opacity.
- The title is cut with an ellipsis when it does not fit; the buttons
  never shrink or leave the window. A cut title shows whole in a tooltip
  when hovered. An empty title is named by the app id for assistive
  technology, else "Untitled window".
- The focused window's frame is visibly distinct by colour only (its edge
  and title; the title keeps one weight, so nothing reflows), changing
  with a Micro transition. Frames are neutral (D84): dark elevation
  shadows and the `edge.focused` and `edge.unfocused` hairlines, one
  colour all round (a lighter top line was tried and dropped). The buttons light a step more and give to
  a little when pressed, as every button does (`[components.button]`).
- A window that asks for attention has a neutral bell (`bx-bell-ring`, 14 px) before its
  title, fading in, gone as soon as it takes the focus. A hidden
  workspace holding one has a bell in the place of its dot in the menubar.
- **The menubar** (F14.1, `livspeil-shell`, built 2026-12-26) is 28 px high,
  on the messages of section 5a only.
  - First, at the very left, Livspeil's mark, the manta (Glide, D124), 20 px,
    where macOS has its Apple: Livspeil's menu, the session's, with Log out
    (which in a window closes that); a press in the corner of the screen is
    on it. It is drawn in place of the menu's title (`MenuBar::mark`), which
    still names it, "Livspeil", for screen readers and its letter key.
  - Then the app with the keyboard, by its name (from its desktop
    entry, by its id before its window class, else the last part of its id),
    with a menu that lists its windows
    and quits it: each is asked to close. Then the Window menu, one list with
    the arrange button's (`window_entries`), with fullscreen and close; force
    close is left to its key. With no window there is none, only the mark. A press on the bar closes the apps'
    menus and leaves the keyboard where it is. Titles light up only with their
    menu, and take a click or a drag to an item (`MenuBar`, `DESIGN.md`). The apps' own menus come next (A115).
  - In the middle the workspace dots, centred on their own, never moved by the
    layout's name beside them; a press on one shows its workspace. When they
    take more than two fifths of the bar it says "3 / 32" instead.
  - On the right the date and the time in 24 hours, "Sat 26 Dec 14:05". It
    looks at the clock at each minute, and every ten seconds, for a computer
    that slept; only a new minute draws.
  - Over a fullscreen window it slides out, and nothing of it is drawn, so the
    window can go to the screen directly. It comes back when the pointer
    reaches the top edge, stays while the pointer is on it or a menu is open,
    and goes when the pointer leaves the screen or an app takes it
    (`App::observe_pointer`). Under Reduce Motion it
    fades.
  - Its room is what the shell asks for (`Ask::ReserveTop`), at most a quarter
    of the screen; without a shell the windows have all of it.
- **Notices**: Live tells the person, with the toast widget and an icon of
  what it is about (`Topic::icon`; grey, a warning's when an app did not
  start) at the bottom right, what they must know: no room for another
  tile (`TilesFull`, from the person or from a program's request:
  "Maximum number of windows in tiling mode reached"), 32 workspaces
  (`TooManyWorkspaces`), too many apps or windows of one app
  (`TooManyClients`, `TooManySurfaces`), and a `rules.toml` that does not
  parse or cannot apply (with its line and column; it stays until a later
  version parses, and is printed in the terminal too). Other refusals are
  for the terminal (a program's own mistakes) or a bump (a key with
  nothing to do). A notice about something already shown with the same
  words is not shown again, so refusals in quick succession do not stack.

## 10. Slices

One piece of work each, on `main` when the checks pass.

- **N1: nested, real clients.** `livspeil try [APP...]` on
  Linux: the Floor serves a Wayland socket (protocol only, no renderer of
  its own) on a thread of its own; each positional `APP` starts a client with
  `WAYLAND_DISPLAY` set. Each `xdg_toplevel` is a Live window: opened,
  titled, sized by its configure from the desk's rect, closed by
  `xdg_toplevel.close`, framed by Live (server-side decorations). Its
  `wl_shm` buffers are drawn through `SurfaceSource`. Pointer and
  keyboard go to the client under the pointer and to the focused one;
  Live's own keys (mod) stay Live's. Frame callbacks follow Live's frames.
  Not yet: DMA-BUF (needs D88's crate), popups and subsurfaces beyond the
  minimum a terminal needs, clipboard between clients, XWayland,
  layer-shell, output scaling beyond one scale.
  Built (2026-12-03): `livspeil_floor::server` speaks only messages with
  Live (`FromFloor`: opened with title, app id, size and size limits,
  retitled, app id, picture, attention, closed, disconnected, stopped;
  `ToFloor`: configure with size, activated, maximized and tiled edges,
  close, keyboard focus, pointer motion, leave, button and axis, keys
  with modifiers, frame done, output size). It serves its own `wl_shm`:
  pools must be regular files at least their size, buffers are checked
  when made (at most 8192 a side) and read with `pread` on commit, never
  mapped, cropped to the window geometry; a bad buffer disconnects the
  client. A window has at most one picture on its way to Live and the
  newest kept back until a frame shows it. In Live each Wayland client is
  a `Client` (`nested.rs`) sending the same requests as a sample client;
  clients now hear `Configure` (content size, focus, filled, tiled, and
  `resizing` with each size the pointer gives while a window is resized
  by hand, then the size it is placed at without it), may
  be polled for outside messages, see the answers to their requests, and
  may take keys and follow the pointer. The content is
  `Element::surface` at the picture's own size from the top left, clipped
  to the content, and never scaled (D119; a picture of a new size lays its
  window out again, `Live::redraw`), uploaded by a `SurfaceSource` with
  `queue.write_texture`; the host is woken by `Waker`. Keys go to the
  client unless they are one of Live's desktop bindings; key events carry
  the evdev scancode. Modifier keys and other keys with no name in the UI
  (Caps Lock, Insert) go as `Key::Unnamed` with their scancode, so the
  client's modifiers follow its keys; Live's modifiers also come with each
  key, and when they differ (a modifier pressed while Live was not
  focused) the client is told them before the key; before pointer
  input Live sends them alone (`ToFloor::Modifiers`), so a click or a
  scroll is read with them too. When Live's window loses focus the
  host lets go of every key it holds, so no key stays down in a
  client. Other keys held when it gets the focus back are not told
  (winit on Wayland does not report them, and a client must not type
  them); their releases are dropped. Also not yet: popups are dismissed at once
  (`popup_done`), the pictures of subsurfaces are not shown, the client's
  cursor is not drawn, size limits are not applied, interactive move and
  resize asked by the client (`xdg_toplevel.move`) are ignored, and a
  client cannot fill or fullscreen itself (it is sent its current state).
  Tested headless with real clients over socket pairs (plan, section N);
  not yet tried by the owner with real apps (M28 to M44).

- **N1b: pictures and scale (D90).** Built (2026-12-03), after a look at
  how Hyprland 0.57.2 does it (`specs/floor.md` (part 3)). Each window has
  one picture, whole, lent between the Floor and Live: a commit's damage
  (buffer damage, surface damage times the buffer scale, all of it when
  none is given) is read into it with `pread`, only those rows (one read
  when they lie together), and it goes to Live (a root-only `FromFloor::Frame`, its
  `changed` area and a lending number); Live uploads only `changed` into a
  `Bgra8Unorm` texture (the bytes as the client wrote them; XRGB is drawn
  with an opaque pipeline, `SurfaceTexture::opaque`) and gives it back
  in its frame with `ToFloor::SurfaceFrameDone`; the frame callbacks are
  answered by the refresh (`ToFloor::Presented`, `specs/floor.md` 6.3).
  Meanwhile the newest buffer is kept unread,
  older ones released, and their damage joined. `ToFloor::Resend` asks for
  a picture whole after the textures were made again. The damage list is
  emptied on every commit (it grew forever before). Configures are paced:
  a new size goes once the client answered the last configure (acked and
  committed) or after 100 ms; focus and states go at once. Scale: Live
  sends its scale with the output; clients are told it as
  `wp_fractional_scale_v1` and, rounded up, as their output's scale
  (`preferred_buffer_scale` is not sent: board A67), and
  `wp_viewporter` is served; a picture's logical size comes from its buffer
  scale and viewport and is the window's size, so a client drawing at
  Live's scale is shown one pixel for one. Next: DMA-BUF (N2).

- **N2: DMA-BUF (D91).** Built (2026-12-04). `livspeil-gpu-interop` (D88,
  the one crate allowed `unsafe`) asks the UI's Vulkan device which
  single-plane layouts of ARGB, XRGB, ABGR and XBGR 8888 it imports as
  sampled, copyable images, and its render node; and imports a DMA-BUF
  as a `wgpu::Texture` through wgpu-hal's `texture_from_dmabuf_fd`,
  refusing a plane shorter than its layout says. The host asks for
  `VULKAN_EXTERNAL_MEMORY_DMA_BUF` (`SurfaceSource::needs`); once the
  device exists, Live tells the Floor (`ToFloor::Dmabuf`), which offers
  `linux-dmabuf-v1` (version 5, with that feedback; clients bind 4 or 5),
  and only then are `--spawn`
  clients started. A commit of a DMA-BUF waits for the client's GPU
  (implicit sync, the file polls readable); Live gets it by number
  (in a root-only `FromFloor::Frame`, the plane the first time), imports it once, and
  draws it as it is, or copies the window's part on the GPU when the
  geometry cuts it. A buffer goes back (`ToFloor::Release`) once nothing
  shows it and the GPU work that read it is done (`on_submitted_work_done`);
  one replaced before any frame drew it goes back at once; a destroyed one
  is let go when no longer shown (`FromFloor::Forget`). Not done: queue
  family ownership and image layouts (crate docs), multi-plane (video)
  formats.
- **N2b: explicit sync (D92).** Built (2026-12-04). With Live's first
  `ToFloor::Dmabuf` the Floor opens Live's render node (the file in
  `/dev/dri` with that `dev_t`) and, if its kernel can wait on a syncobj
  point with an eventfd, offers `linux-drm-syncobj-v1` (Smithay's
  `drm_syncobj`); otherwise, or if opening fails, clients keep implicit
  sync. A commit with an acquire point waits on that point instead of the
  DMA-BUF's implicit fence; a client with 64 commits waiting is
  disconnected at the next (each costs an eventfd). Each GPU buffer sent
  carries its commit's number (`GpuBuffer::commit`), and Live gives back
  exactly what it is done with (`ToFloor::Release { id, upto }`: that
  commit and the window's earlier ones of the buffer). The commit's
  release point is signalled then; `wl_buffer.release` is sent once no
  commit holds the buffer. The release point is also signalled when the
  client destroys the buffer or disconnects, when a waiting commit's
  surface is destroyed, and at once when the commit's buffer is not sent
  to Live. Past 16 held commits of one buffer the oldest is let go (the
  newer still hold it). A buffer Live gave back is not sent again on
  `ToFloor::Resend`: the window waits for its next commit. Smithay 0.7
  never frees an imported timeline's handle, so the Floor opens the
  render node again (`update_device`) when a client disconnects or after
  32 imports, at most once a second; the old file closes when no commit
  made under it waits or is held. The protocol's
  errors: Smithay raises those for points without a buffer, one point
  without the other, conflicting points and points with a `wl_shm`
  buffer; the Floor adds `no_acquire_point` for a buffer committed with
  no points on a surface using explicit sync. Nothing of a commit that
  drew a protocol error is shown, and a commit waiting on a point goes
  with its client. Not done: Live's own GPU fence exported into the
  release point (the CPU signals it after Live's GPU work is done).
- **S1: the launcher.** Built (2026-12-05), step 2.2 of the hub's desktop
  plan. mod+Space (`desk.launcher`, once per press) opens a search over
  the installed apps, floating near the top of the desktop above the
  windows (centred, a fifth of the way down, 460 px wide, eight rows of
  40 px; more scroll). It is the widget `Picker` made to float
  (`Picker::float`, `Dialog::floating`): no title drawn, a clear
  scrim that still takes presses, opening in 150 ms (fade, and scale from
  97%), closing in 100 ms (fade), eased tweens that never overshoot;
  under Reduce Motion only the fades stay. Typing filters at once, Up and
  Down (Page Up and Down) move the selection, Enter launches it and so does
  a click on any row (owner, 2026-12-28), the pointer passing over a row does
  nothing, and the selected row has the accent. Escape,
  mod+Space again or a press outside close it (the press reaches nothing
  under it), and the keyboard goes back to where it was; the desktop's
  focus never moves. Keys and typing work from the first frame it is
  shown, while it fades in. Desktop keys act while it is open, and close it
  (section 8). The focused app does not have the keyboard while it is open,
  so one that holds the pointer (a game) lets it go, and has it again when
  the launcher closes.
  Apps (`livspeil-apps`): desktop entries (XDG Desktop Entry 1.5) under
  `$XDG_DATA_HOME/applications` (default `~/.local/share`) then each of
  `$XDG_DATA_DIRS` (default `/usr/local/share:/usr/share`), subfolders
  included (id `kde-foo.desktop` for `kde/foo.desktop`); the first folder
  with an id wins, even when its entry is hidden or broken. Offered:
  `Type=Application` with a `Name` and an `Exec`, not `Hidden` or
  `NoDisplay`, `TryExec` installed if given, and `OnlyShowIn` /
  `NotShowIn` respected for the desktop name `Livspeil`. Read: `Name`,
  `GenericName`, `Keywords`, `Exec` (string escapes, then the spec's
  quoting; field codes removed, an argument of only codes dropped, `%%`
  is `%`; an unknown code or an open quote skips the entry), `Terminal`.
  Files are untrusted: not UTF-8, over 64 KB, past 8192 files or four
  folders deep are skipped. Localised keys are not read yet. They are read
  again when the launcher opens and a folder changed; each app's icon is read
  on a thread (`livspeil-shell/src/icons`) and laid on its tile's canvas
  there, once (`IconLayout`: at the screen's scale, so that a pixel of the
  icon is a pixel of the screen; at the theme's `fit` of the side,
  `fit_small` for icons of `small` px or less, rounded so that as many pixels
  are left on each side of it; over a soft shadow), so that every app is
  drawn as its tile with its picture on it (`app_tile`, D124), in the dock,
  on the board and in the launcher's rows. An app whose picture is not
  found has Livspeil's picture of its kind (`PicturedApp::find`: its icon's
  freedesktop name, else its categories), for the scheme's tile; a change
  of the icon sizes, the tile, the scheme or the screen's scale reads them
  again (a change of scale renders every view again, as one of the theme
  does).
  Matching (`launcher/rank.rs`): an exact name, then a name starting with
  the query, a word of the name starting with it, the generic name or a
  keyword (or a word of them) starting with it, the query's letters in
  order in the name, then in the generic name; ties by recency, then by
  name. With nothing typed, the apps launched last come first, then all
  by name. Recents: `$XDG_STATE_HOME/livspeil/launcher.toml` (default
  `~/.local/state`), `recent = [ids]`, most recent first, at most 32,
  written through a file beside it; a missing or broken file is no
  recents. Launching: the launcher asks the core to start the app by its id
  (section 5a). Live gives the command (`Exec`, inside `alacritty -e` when
  `Terminal`) to a hook its runner sets (`Live::start_apps_with`). Nested Live starts
  it as a client of its socket (`Children::spawn_args`: no shell,
  `WAYLAND_DISPLAY` set, the parent's display removed, empty input,
  ended programs reaped); session Live will do the same. Augmented Live
  sets no hook: the launcher lists apps with the note "Apps start only in
  nested Live" and Enter starts nothing (a notice says so). A failed start
  is a notice. The app's window opens on the shown workspace, as every new
  window does. Rows show the name and the generic name (or the program).
  Not yet: localised names, desktop actions, and `DBusActivatable` apps
  without `Exec`.

- **N3: input between apps, pointer lock, fullscreen.** Built
  (2026-12-05), step 2.1 of the desktop plan.
  - *Clipboard and primary selection.* The Floor serves
    `wl_data_device_manager` and `zwp_primary_selection_device_manager_v1`
    (Smithay's `data_device` and `primary_selection`). Both follow the
    keyboard: whenever the keyboard focus moves, the client of the focused
    window becomes the one offered the clipboard and the primary selection
    (`set_data_device_focus`, `set_primary_focus`), and only that client
    may set them (Smithay drops the request of any other). Bytes go from
    client to client through the pipe the reader gives; the Floor never
    reads them. Clipboard tools (`wl-copy`, `wl-paste`, clipboard
    managers) have no window and so never the keyboard: the Floor serves
    them `ext_data_control_manager_v1`, which reads and sets both from any
    client of the socket. Without it they open a window for a moment to
    get the keyboard, and the desktop tiled it (A85). An app could always
    read the clipboard that way, so this gives it nothing new; an app that
    is ever run sandboxed must not be served it. Not done: drag and drop between clients, and a clipboard
    shared with the desktop Live runs inside (nested Live keeps its own).
  - *Pointer lock and relative motion.* The Floor serves
    `zwp_pointer_constraints_v1` and `zwp_relative_pointer_manager_v1`. A
    lock or a confinement is active while its window has both the pointer
    and the keyboard and its region (if it set one) holds the pointer; it
    ends when either goes, when the pointer leaves every window, or when
    the client destroys it (a persistent one comes back with the pointer
    and the focus, a one-shot one is gone). Each change is told to Live
    (`FromFloor::Pointer`: the window, locked, confined or released).
    While a lock is active the client gets no absolute motion, only
    relative motion (`ToFloor::RelativeMotion`, with the unaccelerated
    values when known); a confined pointer gets both. On the seat a
    move's place and its relative motion are one pointer frame
    (`ToFloor::PointerMotion` carries both, the pointer free or confined;
    nested Live's host reports them apart, so there they are two), and a
    still pointer sends no motion: XWayland changes its X11 device
    otherwise, and Chromium loses the next click of the wheel (A47). In
    Live the UI toolkit has a general grab: an app asks its host to hold the pointer
    (`App::grab_pointer`: locked or confined), the winit host locks or
    confines the real pointer (winit `CursorGrabMode`, the other mode
    where the platform lacks one) and hides it when locked, only while
    its window has the keyboard focus, and delivers the device's raw
    motion (`DeviceEvent::MouseMotion`) as `GrabEvent::Motion` to the
    focused element's `on_grab` handler. When its window loses the focus
    the host lets the pointer go, the request ends and the app hears
    `GrabEvent::Ended`. With no request the host does nothing new. Nested
    Live asks for the grab the Floor reports, sends the raw motion to the
    focused window's client as relative motion, and on `Ended` tells the
    Floor the pointer left, which ends the constraint. Live's own keys
    work meanwhile. Not done: the lock's cursor position hint (the pointer
    is not moved there when it ends), relative motion while no constraint
    is active in nested Live (on the seat every move is relative motion
    too, from the session host, since 2026-12-05: XWayland makes X11
    games' raw mouse input of it), confinement to the client's region
    (the host confines to Live's window).
  - *Fullscreen.* A window state of the model, `Fullscreen`, beside
    floating, tiled and filled. A client asks with
    `Request::SetFullscreen` (from `xdg_toplevel.set_fullscreen` and
    `unset_fullscreen`, told by the Floor as `FromFloor::Fullscreen`, also
    when asked before the window mapped); the person with
    `Command::ToggleFullscreen`, mod+Shift+F. Rules:
    - Only the window with the keyboard focus may go fullscreen
      (`Refused::NotFocused`): a client never takes the focus, so a window
      behind others cannot cover them. The person's command focuses the
      window first (showing its workspace). Leaving is always allowed;
      asking for the state a window has changes nothing.
    - A fullscreen window covers the whole output (`Desktop::output`, the
      area and the menubar above it; Live sets it to its whole window), has
      no frame, title bar, buttons, shadow or corners, and is in front of
      every other window of its workspace whatever their layers
      (`Desktop::stack_on` lists it last; it takes the pointer there).
    - One per workspace: another window going fullscreen there ends the
      first. On the shown workspace it has the focus: when the focus goes
      to another window of its workspace (a click, a focus key, cycling,
      a window the person starts), it leaves fullscreen, so what has the
      keyboard is always seen. A window that starts by itself opens behind
      it, without the focus. Showing its workspace again gives it the
      focus back.
    - It returns to the state it left: where it floated, its tile (kept
      meanwhile, empty under it, as a filled tile's is, so the other tiles
      stay put), or filling the workspace. A layout change meanwhile
      changes what it returns to, as for a filled window. Moving it,
      placing, arranging, resizing, nudging, filling and floating it are
      refused (`Refused::Fullscreen`); restoring it ends fullscreen; sent
      to another workspace (by a key, a rule or a removed workspace) it
      leaves fullscreen first. A size it asks for meanwhile is kept for
      when it floats again. Rules do not change its placement while it is
      fullscreen.
    - The client is configured with the `fullscreen` state and the
      output's size; Live always answers its request with a configure,
      even when refused or when nothing changed (the Floor sends it even
      if it equals the last). Entering and leaving move the window on the
      `windows` motion without overshoot (nothing was thrown).
  Tested headless (plan: N65 to N77, F09 to F16, J53, Z01); not yet tried
  by the owner with real apps (M48 to M51).

- **R1: local releases and updates (D93).** Built (2026-12-05).
  `livspeil-release` is the store, `$XDG_DATA_HOME/livspeil` (default
  `~/.local/share`): `releases/<id>/` with `bin/` and `manifest.toml` (id,
  version, stage name and candidate number, commit, the checkout it was
  built from, date, the previous release, the commit subjects since it),
  `started` (a session has started from it) and `verdict.toml` (D108,
  below), `current` (a link to the release in use), `newest` (the
  newest id, for Live to watch), `skipped` (ids a rollback left). The id is
  the local date and time and the short commit
  (`20261205-2140-6472ce2`). `cargo xtask release` (`make release`)
  builds `livspeil` and `livspeil-live` and installs them: copied into a
  hidden folder of the store, then renamed, so a release is whole or
  absent; a dirty tree is refused. The first
  release becomes current, later ones do not. `~/.local/bin/livspeil` is a
  link to `current/bin/livspeil`, made when missing and never put in
  place of a file that is not a link into the store. `current` switches
  atomically (a new link renamed over the old). The CLI: `livspeil
  releases`, `release [ID]`, `update` (the newest becomes current),
  `rollback` (an earlier one, below; the ones left are skipped by later
  offers). Nothing deletes a release. Live run from a release (its
  program is in the store) watches `newest` (the host's config watcher,
  `RELEASES_TAG`) and checks once at start; a newer release not offered
  yet is offered once (`releases::check`) in a sticky toast that never
  takes the keyboard: "Update ready", its name and date, the number of changes and
  the newest, and two actions. "Restart now" makes it current and
  restarts Live into the current release's `livspeil-live` with the same
  arguments (exec; nested, the apps close, and the toast says so);
  "Later" makes it current for the next start. Closing the toast decides
  nothing. Run from the development tree, Live is no release and offers
  nothing (it says so in its log). Toasts gained a second action for this
  (`Toast::action` twice; two actions go in a row under the text).
  **Versions and approval (D108, A70).** Built (2026-12-17). A release is a
  numbered candidate of the version in `Cargo.toml`; the store gives the
  number under its lock. Its standing is `Candidate`, then `Approved` or
  `Rejected`, both final; one file holds the verdict, replaced whole, and
  the manifest never changes. `livspeil release approve` makes the tag, then
  the record, so one cut short is finished by running it again; `reject`
  writes the record, then rolls back, the same way. A verdict that does not
  read is neither offered nor overwritten, but a rollback may still reach
  the release. Offers, `update` and `make_current` refuse a rejected
  release, so a toast shown before the rejection does nothing after it.
  Going back, by `rollback` or a rejection, is one rule: the nearest earlier
  release that was used (approved, or started) and not rejected, else the
  nearest not rejected; the ones passed over are skipped too. A command
  without an id means the current release, and asks when the running Live is
  of another.
  Approval needs evidence of use: the session host records the start in
  `started` once the seat's first screen is up, on a thread of its own,
  and a failure is only logged (D97). Session logs are not the evidence:
  old ones are removed, and they do not name the release.

- **X1: XWayland in nested Live.** Built (2026-12-05), tested headless
  with a real Xwayland (plan X01). Nested Live asks the Floor to start
  Xwayland (`ToFloor::StartXwayland`, after `ToFloor::Dmabuf`, so X11
  apps draw on the GPU) and gives its display (`FromFloor::Xwayland`) as
  `DISPLAY` to the programs it starts (`--spawn`, the launcher); `--spawn`
  waits for it. It never uses the outer desktop's X server. The Floor
  manages X11 windows (`server/state/x11.rs`): toplevels become Live
  windows through the same path as Wayland ones (title, class as app id,
  size limits, pictures, configure, close, focus, fullscreen), and Live
  tells X11 windows where their content is (`ToFloor::Position`), so
  their menus open in the right place. A size an X11 window asks for
  (`FromFloor::AskSize`, its content) goes to the desk as
  `Request::AskSize` with the title bar added: a floating window takes
  it, a tile keeps its own. Override-redirect windows (X11 menus,
  tooltips, dropdowns: `FromFloor::Overlay`) are Live overlays
  (`Live::set_overlay`, `Live::overlays`): outside the desk model, drawn
  by their client (`Client::overlay`) at their X11 position on the output,
  unframed, above everything, not focusable, taking the pointer, gone
  when unmapped or when their client goes. An X11 window's initial
  `_NET_WM_STATE` (fullscreen, set before it maps) is read by the
  Floor's own connection to its XWayland and asked of the desk once the
  window opens, as an xdg window's from before its first commit is; the
  first shown window of an X11 client (the resource base of its window
  ids) is marked `new_app` in `FromFloor::Opened`, and Live tells the desk
  it is a launch (A34). Not yet: the clipboard between X11 and Wayland
  apps, X11 apps at scales above 1, an X11 window's initial maximized
  state, legacy fullscreen without EWMH. When the clipboard bridge is
  built (`allow_selection_access` answering yes): Smithay's selection
  transfers add loop sources of their own that ask for their window
  manager by id, and an ended server's manager is kept only until its
  event source's last event (A78, specs/floor.md); a transfer still
  waiting after that would panic in `xwm_state`. The bridge must end its
  transfers when the server ends, or keep the manager until they end.

- **T3: the seat's screen (D94).** Built (2026-12-05), tested headless,
  not run on a real seat yet.
  - Scale: the Floor reports the monitor's size in millimetres
    (`Screen::size_mm`, from EDID). Live picks the scale
    (`seat::auto_scale`): pixels per inch over 110, to the nearest
    quarter, from 1 to 3; 1 when the monitor says no size or one under
    100 by 60 mm (an aspect ratio). A 27-inch 1440p monitor stays at 1, a
    27-inch 4K is 1.5. `scale` in `~/.config/livspeil/desk/seat.toml`
    (a number from 0.5 to 4, or `"auto"`; applied as it is saved, D100;
    an unknown key is a mistake that changes nothing and shows a notice) or `--scale` overrides it, the flag over
    the file. The same file sets the pointing devices, `[mouse]` (every
    pointing device but touchpads) and `[touchpad]` (devices that tap):
    `natural_scroll`, `acceleration` (`"adaptive"` or `"flat"`), `speed`
    (-1 to 1), `scroll_speed` (0.1 to 10) and, for touchpads,
    `tap_to_click`; and `vrr` (`"auto"`, the default, `"fullscreen"` or
    `"off"`).
    Live sends them to the Floor (`ToSession::Input`), which sets each
    pointing device through libinput as it is plugged in and scales
    scrolls (a wheel's steps too) by the device kind's `scroll_speed`. The desktop is laid out in logical pixels (the screen's over
    the scale), drawn at the scale, and the apps get it through the
    server (fractional scale and viewporter, as nested Live). The log
    says the screen, its size and the scale.
  - The cursor plane: on an atomic driver whose CRTC has a cursor plane
    taking linear ARGB8888, the Floor makes two cursor buffers of the
    driver's cursor size and tells Live (`Screen::cursor`). Live draws
    its arrow into a picture once (`pointer::cursor_image`: the two
    icons at the scale, the fill over the edge, premultiplied), sends it
    (`ToSession::CursorImage`, written into the buffer not shown) and then
    only where the pointer is in screen pixels (`ToSession::CursorAt`,
    `None` while an app locks the pointer); its pointer view then draws
    no arrow, so a move draws nothing. Every flip carries the cursor
    plane and the CRTC's state (variable refresh) as they are; a change
    of either with no flip coming goes in a state commit of its own, with
    an event (`Step::State`, the cursor plane and the CRTC); one commit
    is in flight at a time, a present waiting behind a state commit as
    behind a flip; a refused state commit is dropped until the next
    change, and one with no cursor plane to commit is dropped at once
    (the next flip carries the state); a pause drops it and the modeset
    after it carries the state. Without
    a cursor plane (legacy drivers, none, or an arrow larger than the
    plane, scale 3 on a 64-pixel plane) Live draws the arrow as before.
  - Damage: Live compares each frame's scene with the one before
    (`livspeil_ui_core::DamageTracker`). Items are matched by element,
    kind and order within it; one that is new, gone or changed (its
    drawing, transform, opacity or clip), or that moved in the paint
    order (a raise: the longest run kept in order stays), damages its
    old and new bounds, which are generous (shadows by their spread and
    twice their blur, text by half its size, one pixel more for
    antialiasing); an app picture that changed damages where it shows.
    A damaged place under a blurred backdrop grows to the backdrop's
    zone (its rect grown by 4 times the blur and 4), and that zone's
    damage reaches whatever it covers, until nothing grows. The
    rectangles are merged down to 4 (`MAX_DAMAGE_RECTS`). The screen's
    buffers keep what they show: a buffer is drawn only inside the
    damage of every frame since it was last drawn (`DamageHistory`, 8
    frames; older, or never drawn, is drawn whole), over what it holds,
    with scissors (`Renderer::render_damaged`; the frame begins with an
    opaque cover of the clear colour instead of a clear;
    `SceneRenderer::render_damaged`). No damage: nothing is drawn or
    flipped. A new screen, a new scale, or the seat coming back draws
    every buffer whole first. A frame whose backdrops would blur through
    an offscreen texture is drawn whole. The driver is not told the
    damage (`FB_DAMAGE_CLIPS`) yet.
  - Direct scanout: when one app picture is all the frame shows
    (`livspeil_ui_core::covering_surface`: drawn last of everything
    visible, exactly over the screen, with no rounded corners, no
    transform but a move, fully opaque, not clipped) and the pointer is
    on the cursor plane, Live shows that window's GPU buffer as it is
    instead of drawing a frame (`Pictures::scanout`): its newest buffer,
    shown whole (not cut by its window), opaque, the screen's size in
    pixels, not refused before. It goes to the Floor with a copy of its
    plane (`ToSession::Scanout`); the Floor makes a framebuffer of it
    the first time (the primary plane must take its format, an alpha
    format as its opaque twin, and modifier; kept until
    `ToSession::Forget`, at most 8, oldest first once unused) and flips
    it as one of its own buffers (`Frame::Client`, the same pacing,
    newest wins, the cursor carried). A buffer the screen holds goes
    back to its client only once the screen let go of it
    (`FromSession::Free` with `Frame::Client`; a pause frees all); one
    the Floor or the driver refuses (`FromSession::Refused`) is drawn
    from then on. The client's GPU work is done before Live gets the
    buffer (the server waits for it), so no fence goes with the flip. A
    toast, the launcher, the window leaving fullscreen or the pointer
    drawn into frames ends it; the screen's buffers are then drawn with
    the damage of every frame since they were last drawn. The log says
    when it starts and ends. Clients are not offered scanout layouts
    (dmabuf feedback's scanout tranche): a client whose buffers the
    plane does not take is refused and drawn.
  - VRR, for fullscreen apps that draw steadily: Live asks for it while
    an app is the whole screen (the same test as direct scanout, whether
    or not its buffer goes to the screen as it is) and, with `"auto"`,
    has sent frames no more than 70 ms apart for a second; it asks for
    it off after half a second without a frame (the session loop wakes
    for that) and as soon as no app covers the screen
    (`ToSession::Vrr`; the rule is `session_host::refresh`, A38). A
    still picture never turns it on: its panel would idle at the lowest
    rate and flicker at the next picture. An app that says what it shows
    (`wp_content_type_v1`, `FromFloor::Content`) is taken at its word: a
    game or a video turns it on with its first frame (it still goes off
    when idle), a photo never. The Floor uses it only where
    the connector can switch it without a modeset
    (`VrrSupport::Supported`; the screen never goes dark for it), turns
    it off when it starts, switches it at once (with the next flip, or
    in a state commit of its own, as for the cursor), and sets it again
    as Live wants after a console switch. The log says whether it is supported and each switch.
  - Several monitors wait for a second monitor (D94).

- **T2: the session host.** Built (2026-12-05), tested headless, not
  run on a real seat yet. The Floor reads input through the seat
  (`session/seat.rs`, `session/input.rs`): libinput's keyboard through xkb
  (layouts from `XKB_DEFAULT_*`, keys with their text), pointer motion,
  buttons and scrolling, and Ctrl+Alt+F1 to F12 kept for switching
  consoles. `livspeil wake` (`make session` compatibility alias) runs Live there
  with no window (`session_host.rs`):
  - GPU: the one of the screen's render node (`session_gpu.rs`, Vulkan
    with DMA-BUF import), told to the Floor with the layouts it draws.
  - Frames: drawn with the app's frame scheduler on the real clock at the
    screen's refresh. The headless `Presenter` is the single runtime policy
    owner: it waits when there is no work, no output buffer or an in-flight
    frame, rests after a kept frame, and acknowledges the output boundary
    before allowing another submission. Idle, the host sleeps until the Floor
    or an app speaks (or a held key repeats). A pause (another console) stops
    frames until the seat comes back.
  - Apps: the Floor's Wayland server runs as in nested Live, through the
    same `nested::serve`: `--spawn` programs start once the GPU is known,
    the launcher starts apps, XWayland when an X11 app asks; their
    pictures are drawn into each frame (GPU buffers, explicit sync).
  - Input (`session_input.rs`): keys with their text (printable, not with
    Ctrl or Super, as the winit host sends it); a held key that repeats
    repeats after 600 ms, 25 a second (what the Floor tells Wayland apps),
    one repeat after a stall, never a burst; repeats go to Live, not to
    apps, which repeat on their own; a pause drops the held key. Pointer
    events carry the modifiers held. Shortcuts (Ctrl, Alt or Super held;
    the winit host does the same): a named key (Tab, arrows) is that
    key; a character key is the Latin letter or digit printed on it in
    the layout in use (its first level, `KeyInput::plain`; Shift aside,
    so Super+Shift+2 is `super-shift-2`, and German `y` and `z` as
    printed), else its place on a US layout (French digits, a dead key,
    Cyrillic letters). Every binding is checked from real keys on US,
    German, French and Russian layouts. The wheel goes the host's way
    round (up positive) in lines; while an app holds the pointer its raw
    motion goes to it, a locked pointer stays, and every free move is
    relative motion too for the app under the pointer.
  - The pointer (`pointer.rs`): Live draws it above everything (the
    launcher, menus, toasts included), an arrow of two icons of the set
    (`lv-pointer-edge` dark, `lv-pointer` light), in a layer of its own
    that only moves; it never takes a hit and hides while an app locks
    the pointer. Apps' own cursors are not shown (not needed, hub).
  - Keys: Super is the desktop key (D82), the launcher is on, mod+Enter
    opens no sample window, Super+Shift+Q leaves: the host returns, the
    Floor gives the seat and the screen back, the apps stop, and the
    console returns (`HostMode`).
  - Log: the Floor's log (`tracing`, `info` on the seat unless
    `RUST_LOG` says otherwise) goes to stderr with Live's messages, and
    the session writes both to its own log file,
    `~/.local/state/livspeil/logs/session-<number>-<start, UTC>.log`, which
    starts with the session's number, build commit and arguments and keeps
    any panic with its backtrace (`latest.log` links to the newest; the
    newest 50 are kept).

  Not yet: output damage, direct scanout, VRR; a scale other than 1 on
  the seat; several screens; a confirmation before leaving.

- **T1: the session's screen (step 2.3 of the 2026-12-04 desktop plan).**
  Built (2026-12-05), tested headless; no modeset has been done yet
  (`specs/floor.md` (part 4), test plan section T). The Floor's
  `session` module: messages of their own (`FromSession`, `ToSession`;
  the protocol server is untouched), pure choices (`pick_mode`: the
  preferred mode's size at the highest refresh offered for it, never
  interlaced; `choose_layouts`: the format and modifier pairs both the
  primary plane's `IN_FORMATS` and Live take, XRGB, ARGB, XBGR, ABGR
  8888 in that order; `refresh_mhz`; `parse_in_formats`, every offset
  checked), the bookkeeping of the buffers (`Flips`) and a probe that
  needs no DRM master (`probe`). With the feature `session` (implied by
  `tty`), `SessionOutput` runs on a thread of its own: it takes the seat
  through libseat, opens the primary GPU (udev), picks the connector
  (first connected, or by name) and a CRTC, and tells Live the GPU's
  render node (`FromSession::Gpu`). Live answers with what it draws into
  (`ToSession::Targets`: its render node, which must be the same, and
  `dmabuf_support(..).targets`). The Floor allocates three GBM buffers
  (`SCANOUT` and `RENDERING`, one plane, the same modifier), adds a
  framebuffer for each, tests the first with the modeset (atomic only:
  the legacy API can test only by showing), and lends them
  (`FromSession::Screen`: a serial, connector, size, refresh, format,
  modifier and the planes, numbered by their place). Live presents a
  buffer it holds once its GPU is done (`ToSession::Present` with the
  serial); the first present sets the mode, later ones page-flip; a
  present during a flip waits and a newer one replaces it (the older is
  freed unshown). At each flip: `FromSession::Shown` (buffer, vblank
  number, monotonic time when the driver gives it) and
  `FromSession::Free` for the buffer replaced. A refused flip frees its
  buffer (and keeps the modeset pending if it was one). Pause frees
  every buffer and stops flips (`FromSession::Paused`); resume
  (`FromSession::Resumed`) lets the next present set the mode again. A
  present of another serial is ignored; a second `Targets` makes a new
  screen and keeps the old buffers until the new one is shown (removing
  a framebuffer on the screen turns the CRTC off). `livspeil-gpu-interop`
  gained `import_target` (`RENDER_ATTACHMENT` and `COPY_DST`, taken as
  holding nothing, the same plane checks) and `DmabufSupport::targets`
  (layouts with color attachment, blending and transfer-destination
  features that import for those usages). Live's `session::SessionScreen`
  imports the buffers, draws into one it holds through a closure given
  the same `RenderTarget` a window's surface gives, and sends "present"
  from `on_submitted_work_done`; it takes `Shown`, `Free`, `Paused` and
  `Resumed`. `floor-tty --list` prints GPUs, connectors, modes, planes,
  Live's targets and what both take, reading only; `floor-tty
  --try-screen SECS` (at most 120) is the owner's first run: the whole
  path with a moving bar and a frame report, no input, back after the
  time limit. Not done: input and the host that paces Live by the
  vblanks (Wave 2), `--session` (Wave 3), hotplug and more monitors,
  damage, direct scanout, VRR, an in-fence for the flip, queue family
  ownership.

- **L1: one window.** `livspeil-desk` with surfaces, the default layers,
  focus, the command bus and policy, tested headless. In the app, one
  window with the frame of section 9 around an empty client: focus, move
  by its title bar, raise, close, arrange click. Built: `livspeil-desk`,
  and `livspeil-live` with the `Blank` client; mod+F and mod+Q too.
  Not yet: resizing by edges (L2), the arrange menu (L2).
  Checked by the owner in a real window on macOS (M4) on 2026-12-02:
  moving, focus, arrange, close and the keys work.
- **L2: windows.** Several clients, stacking, keyboard focus and moving,
  resizing, the arrange hover menu, a launcher key to open a test client.
  Built: commands `Place`, `Arrange`, `Nudge`, `FocusToward`, `Cycle`;
  arrangements (halves, quarters, centre, 8 px gaps) and the nearest window
  in a direction are pure functions in `livspeil-desk`. A resize is drawn
  as it goes and is one command when it ends. Keys: mod+Enter opens a
  window; mod+arrows focus, mod+Shift+arrows move by 64 px, mod+Tab and
  mod+Shift+Tab cycle; mod+Ctrl+Left/Right halves, mod+Ctrl+U/I/J/K
  quarters, mod+Ctrl+C centre (as Rectangle on macOS). The hover delay is
  fixed at 0.4 s until the desktop has a config file (L4).
  Checked by the owner in a real window on macOS on 2026-12-02.
- **L3: dwindle and workspaces**, with the motion of section 6.
  Built: `Layout::Dwindle` per workspace (`dwindle.rs`: a tree of splits
  across each box's longer side, 8 px gaps, ratios kept between 0.1 and
  0.9; since 2026-12-03 a new window splits the largest tile, splits keep
  their direction, tiles keep the minimum size of section 6, `TilesFull`
  refuses a tile with no room, and `Resize` moves one edge by the keys);
  windows are `Floating`, `Tiled` or `Filled` (which remembers
  whether to go back to its tile). Commands `Swap`, `ToggleFloat`,
  `SetLayout`, `AddWorkspace`, `RemoveWorkspace` (its windows go to the
  neighbour), `ShowWorkspace`, `StepWorkspace`, `ToWorkspace` (the window
  goes, the focus stays). On a tiling workspace mod+Shift+arrows trade
  tiles, dragging a tile onto another swaps them, and resizing a tile moves
  the split that makes that side. Workspaces show as dots at the top with
  the shown one's layout. Windows move on the `large` spring of the
  `windows` motion scope: laid out at the new place at once, their layer
  scaled and translated from where they were seen, so no client draws and
  no layout runs while they move.
  Then: workspaces slide (the shown and the leaving one side by side,
  springing one width in the direction of their order); a window that
  opens grows from 92% and fades in, one that closes shrinks to 92% and
  fades out as a still copy; while a tile is resized every tile of its
  workspace is shown where the resize would put it
  (`Desktop::placed_tiles`). Since the motion round (2026-12-03): the
  rules of section 6 ("How motion behaves"): one view per window,
  workspaces kept mounted as groups, resizes through layers, no jumps,
  overshoot only from the pointer, sent windows leaving sideways, fades
  under Reduce Motion and the `workspaces` scope. The host gained a config hook
  (`HostOptions::on_config`) so an app can watch files of its own.
- **L4: window rules.** Built as section 7. The arrange menu's delay is
  read from the same file. The winit host's `on_config` hook delivers the
  file; the app reads it once before its first window and then watches
  it, with the UI's theme, motion and keymap files.
- **L5: authored layers and grids** (section 4 and 6): adding and ordering
  layers, defining grids, saved in a document Dream Mode will edit.
- **L6: the Shell**: menubar first, then the launcher.

The design system pass (board, rows U01 to U15) runs alongside, on what
these slices make visible.

### Later, from the owner's notes (2026-12-03)

- Stepping through workspaces wraps around; an option will turn the wrap
  off.
- `interrupt` (D106, replacing the "Motion Jump" setting): per kind of
  motion, what a new input does to a running one, `continue` or `finish`.
  Windows and workspaces follow it (board A58).
- Config errors (a broken `rules.toml`) are printed in the terminal and
  shown as a notice in Live (section 9); they will take the Shell's style
  when the Shell exists.
- A floating workspace holds any number of windows (only a client's own
  count is limited, at 64). A tiled one holds as many as fit at the
  smallest window size (16 in 1200 by 800); authored layers (L5) are to
  hold more at a usable size, for example by stacking or scrolling them
  on a layer.

## 11. Testing

Every case, automated and for the owner, is listed in
`docs/test-plan.md`; the tests carry its ids.

- Core, headless: every command with its policy refusals; random command
  sequences from random origins check the invariants: at most one focused
  window and it exists; nothing is above the trusted band; a client's
  command never changes another client's surface; stale ids are refused;
  no title or app id keeps a control or reordering character; no tile is
  smaller than the smallest window except after the area shrank.
- Layouts: dwindle and floating are pure functions, tested on their own.
- App: `TestHost` flows (open, move, fill, close by pointer and by keys)
  and goldens of the window, looked at.

## 12. Decided (2026-12-02)

1. The desktop model is system code reused by the Floor, not a mock (D79).
2. Floating by default, Dwindle tiling as an option, keyboard first; layers,
   their order, grids and the Shell are authorable, except the trusted band
   (D80).
3. The frame is drawn by the desktop, macOS-like, with two buttons on the
   right: arrange (click fills or restores; hover opens the menu after
   0.4 s, configurable; the default is 0.7 s since 2026-12-03) and close
   (D81).
4. `mod` is Alt (Option) in the app on every system and Super on the
   Floor (D82).
5. One workspace by default; the person adds and removes them (D83).
