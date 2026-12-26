// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Menus: [`Menu`] (items, separators, submenus), the open-menu view
//! [`MenuPopup`] (Glass levels in the overlay layer, keyboard navigation,
//! submenu hover intent), [`MenuBar`] and [`ContextMenu`].

use std::fmt;
use std::rc::Rc;

use livspeil_ui_core::{
    App, Element, ElementId, EventCx, Key, KeyEvent, KeyLabels, Keymap, Keystroke, MouseButton,
    NamedKey, Phase, PointerFilter, PointerKind, Render, Role as CoreRole, SharedString, View,
    ViewContext, actions as core, div, icon, text,
};
use livspeil_ui_layout::{Point, Rect, Vec2};
use livspeil_ui_text::{LayoutOptions, TextLayout};
use livspeil_ui_theme::{Material, MotionClass, Theme};

use crate::env::{Dismiss, Env, OverlayKey, OverlayKind, PopupBuilder};
use crate::keymap::actions;
use crate::scroll::ScrollView;
use crate::semantics::{Role, SemanticAction, Semantics};
use crate::style::{self, metrics};

/// The space between two titles of a bar, which is the first one's.
const GAP: f32 = 2.0;

/// How long a chosen item of a menu bar's menu is unlit, and then lit again,
/// before the menu fades: it blinks once. What it does is done at once.
const BLINK: f32 = 0.05;

/// Delay before hovering an item opens its submenu (or closes another).
pub const SUBMENU_DELAY: f32 = 0.2;
/// Padding inside a menu.
const PAD: f32 = 4.0;
/// Height of a separator row.
const SEPARATOR: f32 = 9.0;
/// Margin kept from the window edges.
const MARGIN: f32 = 4.0;
/// Width of the mark (check or icon) and submenu-arrow columns.
const MARK: f32 = 14.0;
/// Gap between label and shortcut.
const SHORTCUT_GAP: f32 = 24.0;

/// Called when an item is chosen (after the menu closed).
pub type MenuCallback = Rc<dyn Fn(&mut App)>;

/// A menu item.
#[derive(Clone)]
pub struct MenuItem {
    label: SharedString,
    shortcut: Option<SharedString>,
    action: Option<SharedString>,
    checked: Option<bool>,
    icon: Option<SharedString>,
    disabled: bool,
    on_select: Option<MenuCallback>,
}

impl fmt::Debug for MenuItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuItem")
            .field("label", &self.label)
            .field("action", &self.action)
            .field("checked", &self.checked)
            .field("icon", &self.icon)
            .field("disabled", &self.disabled)
            .finish_non_exhaustive()
    }
}

impl MenuItem {
    /// An item.
    #[must_use]
    pub fn new(label: impl Into<SharedString>) -> Self {
        MenuItem {
            label: label.into(),
            shortcut: None,
            action: None,
            checked: None,
            icon: None,
            disabled: false,
            on_select: None,
        }
    }

    /// Dispatch this keymap action when chosen; its global binding is
    /// shown as the shortcut (unless [`MenuItem::shortcut`] is set).
    #[must_use]
    pub fn action(mut self, action: impl Into<SharedString>) -> Self {
        self.action = Some(action.into());
        self
    }

    /// Shortcut text shown on the right.
    #[must_use]
    pub fn shortcut(mut self, s: impl Into<SharedString>) -> Self {
        self.shortcut = Some(s.into());
        self
    }

    /// Show the icon `name` (a Boxicons name) before the label, in the
    /// check-mark column. Check-mark items ([`MenuItem::checked`]) show
    /// only their check mark.
    #[must_use]
    pub fn icon(mut self, name: impl Into<SharedString>) -> Self {
        self.icon = Some(name.into());
        self
    }

    /// A check-mark item in state `on`.
    #[must_use]
    pub fn checked(mut self, on: bool) -> Self {
        self.checked = Some(on);
        self
    }

    /// Disable.
    #[must_use]
    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }

    /// Run `f` when chosen.
    #[must_use]
    pub fn on_select(mut self, f: impl Fn(&mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(f));
        self
    }

    /// The label.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }
}

/// One row of a menu.
#[derive(Clone, Debug)]
pub enum MenuEntry {
    /// An item.
    Item(MenuItem),
    /// A separator line.
    Separator,
    /// An item opening a submenu.
    Submenu {
        /// Label.
        label: SharedString,
        /// The submenu.
        menu: Rc<Menu>,
        /// Disabled.
        disabled: bool,
    },
}

impl MenuEntry {
    fn label(&self) -> &str {
        match self {
            MenuEntry::Item(i) => &i.label,
            MenuEntry::Submenu { label, .. } => label,
            MenuEntry::Separator => "",
        }
    }

    fn enabled(&self) -> bool {
        match self {
            MenuEntry::Item(i) => !i.disabled,
            MenuEntry::Submenu { disabled, .. } => !disabled,
            MenuEntry::Separator => false,
        }
    }
}

/// A menu: items, separators and submenus.
#[derive(Clone, Debug, Default)]
pub struct Menu {
    /// The rows.
    pub entries: Vec<MenuEntry>,
}

impl Menu {
    /// An empty menu.
    #[must_use]
    pub fn new() -> Self {
        Menu::default()
    }

    /// Add an item.
    #[must_use]
    pub fn item(mut self, item: MenuItem) -> Self {
        self.entries.push(MenuEntry::Item(item));
        self
    }

    /// Add a separator.
    #[must_use]
    pub fn separator(mut self) -> Self {
        self.entries.push(MenuEntry::Separator);
        self
    }

    /// Add a submenu.
    #[must_use]
    pub fn submenu(mut self, label: impl Into<SharedString>, menu: Menu) -> Self {
        self.entries.push(MenuEntry::Submenu {
            label: label.into(),
            menu: Rc::new(menu),
            disabled: false,
        });
        self
    }

    fn enabled(&self) -> Vec<bool> {
        self.entries.iter().map(MenuEntry::enabled).collect()
    }
}

/// Shortcut text of a keystroke in words (`Ctrl+Shift+Z`, `F10`, `Del`);
/// see [`format_keystroke_as`].
#[must_use]
pub fn format_keystroke(k: &Keystroke) -> String {
    format_keystroke_as(k, KeyLabels::Words)
}

/// Shortcut text of a keystroke in the convention `labels`:
///
/// - [`KeyLabels::Words`]: `Ctrl+Alt+Shift+Super+Z`, `Enter`, `Esc`,
///   `Del`, `PgUp`, `F10`.
/// - [`KeyLabels::Mac`]: modifier symbols in the order Control, Option,
///   Shift, Command and no separators (`⌃⌥⇧⌘Z`), keys as macOS menus show
///   them: Return `↩`, Tab `⇥`, Escape `⎋`, Delete (backspace) `⌫`,
///   forward delete `⌦`, arrows `←→↑↓`, Home `↖`, End `↘`, Page Up `⇞`,
///   Page Down `⇟`, `Space`, `F10`. Inter has every one of these glyphs.
#[must_use]
pub fn format_keystroke_as(k: &Keystroke, labels: KeyLabels) -> String {
    let mac = labels == KeyLabels::Mac;
    let mut s = String::new();
    for (on, word, symbol) in [
        (k.modifiers.ctrl, "Ctrl+", "\u{2303}"),
        (k.modifiers.alt, "Alt+", "\u{2325}"),
        (k.modifiers.shift, "Shift+", "\u{21E7}"),
        (k.modifiers.cmd, "Super+", "\u{2318}"),
    ] {
        if on {
            s.push_str(if mac { symbol } else { word });
        }
    }
    match k.key {
        Key::Char(c) => s.extend(c.to_uppercase()),
        Key::Named(NamedKey::F(n)) => s.push_str(&format!("F{n}")),
        Key::Named(n) => s.push_str(if mac { mac_key(n) } else { word_key(n) }),
        // Never bound, so never shown.
        Key::Unnamed => {}
    }
    s
}

fn word_key(n: NamedKey) -> &'static str {
    match n {
        NamedKey::Enter => "Enter",
        NamedKey::Tab => "Tab",
        NamedKey::Space => "Space",
        NamedKey::Escape => "Esc",
        NamedKey::Backspace => "Backspace",
        NamedKey::Delete => "Del",
        NamedKey::Left => "Left",
        NamedKey::Right => "Right",
        NamedKey::Up => "Up",
        NamedKey::Down => "Down",
        NamedKey::Home => "Home",
        NamedKey::End => "End",
        NamedKey::PageUp => "PgUp",
        NamedKey::PageDown => "PgDn",
        NamedKey::F(_) => "F",
    }
}

fn mac_key(n: NamedKey) -> &'static str {
    match n {
        NamedKey::Enter => "\u{21A9}",
        NamedKey::Tab => "\u{21E5}",
        NamedKey::Space => "Space",
        NamedKey::Escape => "\u{238B}",
        NamedKey::Backspace => "\u{232B}",
        NamedKey::Delete => "\u{2326}",
        NamedKey::Left => "\u{2190}",
        NamedKey::Right => "\u{2192}",
        NamedKey::Up => "\u{2191}",
        NamedKey::Down => "\u{2193}",
        NamedKey::Home => "\u{2196}",
        NamedKey::End => "\u{2198}",
        NamedKey::PageUp => "\u{21DE}",
        NamedKey::PageDown => "\u{21DF}",
        NamedKey::F(_) => "F",
    }
}

/// The shortcut text of `action` in words: its last global binding in
/// `keymap` (see [`shortcut_for_as`]).
#[must_use]
pub fn shortcut_for(keymap: &Keymap, action: &str) -> Option<String> {
    shortcut_for_as(keymap, action, KeyLabels::Words)
}

/// The shortcut text of `action` in the convention `labels` (menus use
/// [`App::key_labels`]).
#[must_use]
pub fn shortcut_for_as(keymap: &Keymap, action: &str, labels: KeyLabels) -> Option<String> {
    keymap
        .bindings()
        .iter()
        .rev()
        .find(|b| b.context.is_none() && &*b.action == action)
        .map(|b| format_keystroke_as(&b.keystroke, labels))
}

/// Where a menu of `size` opens at the pointer `at`: to the right and
/// below, flipped left / up when it would leave the viewport, then clamped
/// into it.
#[must_use]
pub fn place_menu(at: Point, size: Vec2, viewport: Vec2) -> Rect {
    let mut x = at.x;
    if x + size.x > viewport.x - MARGIN && at.x - size.x >= MARGIN {
        x = at.x - size.x;
    }
    let mut y = at.y;
    if y + size.y > viewport.y - MARGIN && at.y - size.y >= MARGIN {
        y = at.y - size.y;
    }
    clamp_rect(Rect::new(x, y, size.x, size.y), viewport)
}

/// Where a menu opens below an anchor (a menu bar title or button): its
/// leading edge on the anchor's, or, when that would run past the right
/// edge of the viewport, its trailing edge on the anchor's (a button near
/// the right edge); above the anchor if there is no room below; clamped.
#[must_use]
pub fn place_below(anchor: Rect, size: Vec2, viewport: Vec2) -> Rect {
    let x = if anchor.x + size.x > viewport.x - MARGIN && anchor.right() - size.x >= MARGIN {
        anchor.right() - size.x
    } else {
        anchor.x
    };
    below_at(anchor, x, size, viewport)
}

/// Where a menu opens below an anchor with its trailing edge on the
/// anchor's ([`MenuAnchor::BelowTrailing`]); above if there is no room
/// below; clamped.
#[must_use]
pub fn place_below_trailing(anchor: Rect, size: Vec2, viewport: Vec2) -> Rect {
    below_at(anchor, anchor.right() - size.x, size, viewport)
}

fn below_at(anchor: Rect, x: f32, size: Vec2, viewport: Vec2) -> Rect {
    let mut y = anchor.bottom();
    if y + size.y > viewport.y - MARGIN && anchor.y - size.y >= MARGIN {
        y = anchor.y - size.y;
    }
    clamp_rect(Rect::new(x, y, size.x, size.y), viewport)
}

/// Where a submenu opens next to its item: to the right (overlapping the
/// parent's padding), else to the left; top item aligned with the parent
/// item; clamped.
#[must_use]
pub fn place_submenu(item: Rect, size: Vec2, viewport: Vec2) -> Rect {
    let mut x = item.right() + PAD;
    if x + size.x > viewport.x - MARGIN && item.x - PAD - size.x >= MARGIN {
        x = item.x - PAD - size.x;
    }
    clamp_rect(Rect::new(x, item.y - PAD, size.x, size.y), viewport)
}

fn clamp_rect(r: Rect, viewport: Vec2) -> Rect {
    let x = r.x.min(viewport.x - MARGIN - r.width).max(MARGIN);
    let y = r.y.min(viewport.y - MARGIN - r.height).max(MARGIN);
    Rect::new(x, y, r.width, r.height)
}

fn item_height(theme: &Theme) -> f32 {
    (metrics(theme).height - 4.0).max(22.0)
}

fn row_height(e: &MenuEntry, theme: &Theme) -> f32 {
    match e {
        MenuEntry::Separator => SEPARATOR,
        _ => item_height(theme),
    }
}

/// Size of a menu (text measured with `env`'s fonts).
fn menu_size(env: &Env, app: &App, menu: &Menu) -> Vec2 {
    let theme = app.theme();
    let m = metrics(theme);
    let mut fonts = env.fonts();
    let style = style::ui_text_style(m.font, 400.0);
    let measure = |s: &str, fonts: &mut livspeil_ui_text::FontSystem| {
        TextLayout::new(fonts, s, &style, LayoutOptions::default())
            .width()
            .ceil()
    };
    let mut label_w = 0.0_f32;
    let mut short_w = 0.0_f32;
    let mut h = 2.0 * PAD;
    for e in &menu.entries {
        h += row_height(e, theme);
        label_w = label_w.max(measure(e.label(), &mut fonts));
        if let MenuEntry::Item(i) = e
            && let Some(s) = shortcut_text(app, i)
        {
            short_w = short_w.max(measure(&s, &mut fonts));
        }
    }
    let shortcut = if short_w > 0.0 {
        SHORTCUT_GAP + short_w
    } else {
        0.0
    };
    let w = 2.0 * PAD + 2.0 * (m.pad_x - PAD).max(4.0) + 2.0 * (MARK + 4.0) + label_w + shortcut;
    Vec2::new(w.max(140.0).ceil(), h)
}

fn shortcut_text(app: &App, i: &MenuItem) -> Option<String> {
    i.shortcut.as_deref().map(str::to_owned).or_else(|| {
        i.action
            .as_deref()
            .and_then(|a| shortcut_for_as(app.keymap(), a, app.key_labels()))
    })
}

/// Where a menu is opened.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MenuAnchor {
    /// At a point (context menus).
    Point(Point),
    /// Below a rect (menu bar titles, buttons), leading edges aligned, or
    /// trailing edges when the menu would run past the right edge of the
    /// window ([`place_below`]).
    Below(Rect),
    /// Below a rect with trailing edges aligned (a button at the trailing
    /// end of a toolbar; [`place_below_trailing`]).
    BelowTrailing(Rect),
}

impl MenuAnchor {
    fn place(self, size: Vec2, viewport: Vec2) -> Rect {
        match self {
            MenuAnchor::Point(p) => place_menu(p, size, viewport),
            MenuAnchor::Below(r) => place_below(r, size, viewport),
            MenuAnchor::BelowTrailing(r) => place_below_trailing(r, size, viewport),
        }
    }
}

#[derive(Clone, Debug)]
struct Level {
    menu: Rc<Menu>,
    rect: Rect,
    highlighted: Option<usize>,
    /// The item of the parent level that opened it.
    parent: Option<usize>,
    appearing: bool,
    /// Taller than the window allows: capped, its rows scroll.
    scrolls: bool,
}

/// The top of row `i` below the first row.
fn row_top(menu: &Menu, i: usize, theme: &Theme) -> f32 {
    menu.entries
        .iter()
        .take(i)
        .map(|e| row_height(e, theme))
        .sum()
}

/// A level for `menu` at its natural size placed by `place`, or, when it
/// is taller than the window minus its margins, capped to that and
/// scrolling.
fn new_level(
    env: &Env,
    app: &App,
    menu: Rc<Menu>,
    place: impl FnOnce(Vec2, Vec2) -> Rect,
    parent: Option<usize>,
    keyboard: bool,
) -> Level {
    let vp = app.viewport();
    let natural = menu_size(env, app, &menu);
    let max_h = (vp.height - 2.0 * MARGIN).max(item_height(app.theme()) + 2.0 * PAD);
    let scrolls = natural.y > max_h;
    let rect = place(
        Vec2::new(natural.x, natural.y.min(max_h)),
        Vec2::new(vp.width, vp.height),
    );
    let highlighted = if keyboard {
        style::edge_enabled(&menu.enabled(), 1)
    } else {
        None
    };
    Level {
        menu,
        rect,
        highlighted,
        parent,
        // Opened from the keyboard: shown at once, without the fade.
        appearing: !keyboard,
        scrolls,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Intent {
    level: usize,
    index: usize,
    elapsed: f32,
}

/// The open menus (one menu system is open at a time; [`Env`] owns the
/// popup). A full-window element in the overlay layer: Glass levels for
/// the menu and its open submenus; pressing outside closes.
///
/// Keyboard (context `Menu`): Up/Down move over enabled items (wrapping),
/// Home/End, Right opens a submenu (or the next menu bar menu), Left
/// closes one (or the previous menu bar menu), Enter/Space choose, Escape
/// closes one level, Tab closes all, typing a letter highlights the next
/// item starting with it.
pub struct MenuPopup {
    env: Env,
    levels: Vec<Level>,
    /// The levels of a menu that closed, shown inert while they fade out.
    closing: Vec<Level>,
    /// The chosen item of `closing` blinks: they do not fade yet.
    blinks: bool,
    /// The scroll view of each level depth (made when a level first needs
    /// one, then reused).
    scrolls: Vec<View<ScrollView>>,
    intent: Option<Intent>,
    /// Whether it has the keyboard: one that opened by itself, under a resting
    /// pointer, has it only once it is pressed.
    keyboard: bool,
    restore: Option<ElementId>,
    bar: Option<(View<MenuBar>, usize)>,
}

impl fmt::Debug for MenuPopup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuPopup")
            .field("levels", &self.levels.len())
            .field("intent", &self.intent)
            .finish_non_exhaustive()
    }
}

/// Key of the popup in the overlay layer.
const POPUP_KEY: &str = "menu-popup";

impl MenuPopup {
    /// Whether a menu is open.
    #[must_use]
    pub fn is_open(&self) -> bool {
        !self.levels.is_empty()
    }

    /// Number of open levels (menu plus submenus).
    #[must_use]
    pub fn depth(&self) -> usize {
        self.levels.len()
    }

    /// The highlighted item of each open level.
    #[must_use]
    pub fn highlighted(&self) -> Vec<Option<usize>> {
        self.levels.iter().map(|l| l.highlighted).collect()
    }

    /// The rect of each open level, in window coordinates.
    #[must_use]
    pub fn rects(&self) -> Vec<Rect> {
        self.levels.iter().map(|l| l.rect).collect()
    }

    /// Semantics of the deepest level: `Menu` with item parts.
    #[must_use]
    pub fn semantics(&self) -> Option<Semantics> {
        let l = self.levels.last()?;
        Some(level_semantics(l))
    }
}

fn level_semantics(l: &Level) -> Semantics {
    let mut s = Semantics::new(Role::Menu);
    for (i, e) in l.menu.entries.iter().enumerate() {
        let part = match e {
            MenuEntry::Separator => Semantics::new(Role::Separator),
            MenuEntry::Item(it) => {
                let mut p = Semantics::new(if it.checked.is_some() {
                    Role::MenuItemCheckBox
                } else {
                    Role::MenuItem
                })
                .label(&*it.label)
                .interactive(it.disabled, &[SemanticAction::Click])
                .selected(l.highlighted == Some(i));
                p.focusable = false;
                if let Some(c) = it.checked {
                    p = p.toggled(if c {
                        crate::semantics::Toggled::True
                    } else {
                        crate::semantics::Toggled::False
                    });
                }
                p
            }
            MenuEntry::Submenu {
                label, disabled, ..
            } => {
                let mut p = Semantics::new(Role::MenuItem)
                    .label(&**label)
                    .expanded(false)
                    .interactive(*disabled, &[SemanticAction::Expand]);
                p.focusable = false;
                p
            }
        };
        s = s.child(part);
    }
    s
}

/// The popup of `env` (created on first use).
fn popup_view(env: &Env, app: &mut App) -> View<MenuPopup> {
    if let Some(v) = env.menu_popup() {
        return v;
    }
    let v = app.new_view(MenuPopup {
        env: env.clone(),
        levels: Vec::new(),
        closing: Vec::new(),
        blinks: false,
        scrolls: Vec::new(),
        intent: None,
        keyboard: false,
        restore: None,
        bar: None,
    });
    env.set_menu_popup(v);
    v
}

/// Open `menu` at `anchor`; it takes keyboard focus (returned on close)
/// and fades in. Replaces any open menu.
pub fn open_menu(env: &Env, app: &mut App, menu: Menu, anchor: MenuAnchor) -> View<MenuPopup> {
    open_with(env, app, Rc::new(menu), anchor, None, Take::Focus)
}

/// Open `menu` at `anchor` for a pointer that rests there. Nobody asked for
/// it, so the keyboard stays where it is: typing goes on there and closes the
/// menu, and Escape only closes it. A press in it gives it the keyboard.
pub fn open_menu_on_rest(
    env: &Env,
    app: &mut App,
    menu: Menu,
    anchor: MenuAnchor,
) -> View<MenuPopup> {
    open_with(env, app, Rc::new(menu), anchor, None, Take::Nothing)
}

/// What of the keyboard a menu takes as it opens.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Take {
    /// Nothing: the pointer opened it by resting.
    Nothing,
    /// The focus.
    Focus,
    /// The focus, with the first item highlighted.
    FirstItem,
}

/// Open `menu` at `anchor` for the keyboard: its first enabled item is
/// highlighted and it appears at once, without the fade.
pub fn open_menu_by_keyboard(
    env: &Env,
    app: &mut App,
    menu: Menu,
    anchor: MenuAnchor,
) -> View<MenuPopup> {
    open_with(env, app, Rc::new(menu), anchor, None, Take::FirstItem)
}

fn open_with(
    env: &Env,
    app: &mut App,
    menu: Rc<Menu>,
    anchor: MenuAnchor,
    bar: Option<(View<MenuBar>, usize)>,
    take: Take,
) -> View<MenuPopup> {
    let view = popup_view(env, app);
    let mut level = new_level(
        env,
        app,
        menu,
        |size, vp| anchor.place(size, vp),
        None,
        take == Take::FirstItem,
    );
    // A bar's menu is there with the press, and changes with the title.
    level.appearing &= bar.is_none();
    app.stop_animation(view.id(), "blink");
    let was_open = view.read(app).is_open();
    let focused = app.focused();
    let restore_prev = view.read(app).restore;
    view.update(app, |p, cx| {
        p.levels = vec![level];
        p.closing.clear();
        p.blinks = false;
        p.intent = None;
        p.bar = bar;
        // Keep the original focus when switching between open menus.
        p.restore = if was_open { restore_prev } else { focused };
        p.keyboard = take != Take::Nothing || (was_open && p.keyboard);
        ensure_scroll(p, cx, view, 0);
        cx.notify();
    });
    reset_scroll(view, app, 0);
    let build: PopupBuilder = Rc::new(move |_, _| vec![Element::view(&view).key(POPUP_KEY)]);
    let dismiss: Dismiss = {
        let env = env.clone();
        Rc::new(move |app| close_menu(&env, app))
    };
    let kind = OverlayKind::Popup(build, dismiss);
    env.show_overlay(app, OverlayKey::Popup(view.id()), kind);
    if take != Take::Nothing
        && let Some(id) = env.overlay_child(app, POPUP_KEY)
    {
        env.focus(app, id);
    }
    view
}

/// A key on its way down to something else than the open menu: the menu is in
/// nobody's way and closes, which is all Escape does. A modifier says nothing
/// yet (the menu may be showing the keys to press with it).
pub(crate) fn key_elsewhere(env: &Env, cx: &mut EventCx<'_>, ev: &KeyEvent) {
    let elsewhere = env.menu_popup().is_some_and(|view| {
        let menu = view.read(cx);
        menu.is_open() && !menu.keyboard
    });
    if !elsewhere || !ev.pressed || ev.key == Key::Unnamed {
        return;
    }
    close_menu(env, cx);
    if ev.key == Key::Named(NamedKey::Escape) {
        cx.stop_propagation();
    }
}

/// Close every level; the keyboard goes back to where it was.
pub fn close_menu(env: &Env, app: &mut App) {
    close(env, app, None);
}

/// Close every level, for the choice of item `chosen` (its level and index)
/// if it is for one.
fn close(env: &Env, app: &mut App, chosen: Option<(usize, usize)>) {
    let Some(view) = env.menu_popup() else {
        return;
    };
    if !view.read(app).is_open() {
        return;
    }
    let (had_keyboard, restore, bar) = view.update(app, |p, cx| {
        // The levels stay, inert, while they fade out.
        p.closing = std::mem::take(&mut p.levels);
        for l in &mut p.closing {
            l.appearing = false;
        }
        p.intent = None;
        cx.notify();
        let had_keyboard = std::mem::take(&mut p.keyboard);
        (had_keyboard, p.restore.take(), p.bar.take())
    });
    match chosen {
        Some(item) if bar.is_some() && !app.motion().reduce_motion(None) => {
            blink(env, app, view, item);
        }
        _ => env.leave_overlay(app, OverlayKey::Popup(view.id())),
    }
    if let Some((bar, _)) = bar {
        bar.update(app, |b, cx| {
            b.open = None;
            cx.notify();
        });
    }
    if had_keyboard {
        env.give_back(app, restore);
    }
}

/// Blink the chosen item of the closed menu once, and then let it fade.
fn blink(env: &Env, app: &mut App, view: View<MenuPopup>, (level, index): (usize, usize)) {
    let show = move |app: &mut App, lit: bool| {
        view.update(app, |p, cx| {
            let new = lit.then_some(index);
            if let Some(l) = p.closing.get_mut(level)
                && l.highlighted != new
            {
                l.highlighted = new;
                cx.notify();
            }
        });
    };
    view.update(app, |p, _| p.blinks = true);
    show(app, false);
    let (env, mut time) = (env.clone(), 0.0);
    app.animate(view.id(), "blink", move |app, dt| {
        time += dt.max(0.0);
        if time < 2.0 * BLINK {
            show(app, time >= BLINK);
            return true;
        }
        view.update(app, |p, cx| {
            p.blinks = false;
            cx.notify();
        });
        env.leave_overlay(app, OverlayKey::Popup(view.id()));
        false
    });
}

fn choose(view: View<MenuPopup>, app: &mut App, level: usize, index: usize) {
    let (env, entry, item_rect) = {
        let p = view.read(app);
        let Some(l) = p.levels.get(level) else {
            return;
        };
        let Some(e) = l.menu.entries.get(index) else {
            return;
        };
        let Some(r) = p.item_rect(app, level, index) else {
            return;
        };
        (p.env.clone(), e.clone(), r)
    };
    match entry {
        MenuEntry::Separator => {}
        MenuEntry::Submenu { disabled: true, .. } => {}
        MenuEntry::Item(MenuItem { disabled: true, .. }) => {}
        MenuEntry::Submenu { menu, .. } => {
            open_submenu(view, app, level, index, item_rect, menu, true);
        }
        MenuEntry::Item(item) => {
            close(&env, app, Some((level, index)));
            if let Some(f) = &item.on_select {
                f(app);
            }
            if let Some(a) = &item.action {
                app.dispatch_action(a);
            }
        }
    }
}

fn open_submenu(
    view: View<MenuPopup>,
    app: &mut App,
    level: usize,
    index: usize,
    item: Rect,
    menu: Rc<Menu>,
    keyboard: bool,
) {
    let env = view.read(app).env.clone();
    let mut sub = new_level(
        &env,
        app,
        menu,
        |size, vp| place_submenu(item, size, vp),
        Some(index),
        keyboard,
    );
    view.update(app, |p, cx| {
        sub.appearing &= p.bar.is_none();
        p.levels.truncate(level + 1);
        if let Some(l) = p.levels.get_mut(level) {
            l.highlighted = Some(index);
        }
        p.levels.push(sub);
        p.intent = None;
        ensure_scroll(p, cx, view, level + 1);
        cx.notify();
    });
    reset_scroll(view, app, level + 1);
}

/// Make sure level `li` has its scroll view.
fn ensure_scroll(p: &mut MenuPopup, app: &mut App, view: View<MenuPopup>, li: usize) {
    while p.scrolls.len() <= li {
        let at = p.scrolls.len();
        let sv = ScrollView::new(&p.env, move |app, _| level_content(view, app, at))
            .focusable(false)
            .name(format!("menu-scroll-{at}"));
        let sv = app.new_view(sv);
        p.scrolls.push(sv);
    }
}

/// Scroll a newly opened level `li` back to its top.
fn reset_scroll(view: View<MenuPopup>, app: &mut App, li: usize) {
    let sv = {
        let p = view.read(app);
        match (p.levels.get(li), p.scrolls.get(li)) {
            (Some(l), Some(sv)) if l.scrolls => *sv,
            _ => return,
        }
    };
    ScrollView::jump_to(sv, app, Vec2::ZERO);
}

/// Scroll the deepest level so its highlighted row is in view.
fn reveal(view: View<MenuPopup>, app: &mut App) {
    let (sv, rect) = {
        let p = view.read(app);
        let Some(li) = p.levels.len().checked_sub(1) else {
            return;
        };
        let l = &p.levels[li];
        let (Some(i), Some(sv), true) = (l.highlighted, p.scrolls.get(li), l.scrolls) else {
            return;
        };
        let theme = app.theme();
        let h = l.menu.entries.get(i).map_or(0.0, |e| row_height(e, theme));
        (
            *sv,
            Rect::new(0.0, row_top(&l.menu, i, theme), l.rect.width, h),
        )
    };
    ScrollView::jump_into_view(sv, app, rect);
}

/// The pointer is over item `index` of `level`.
fn hover(view: View<MenuPopup>, app: &mut App, level: usize, index: usize) {
    view.update(app, |p, cx| {
        // Moving into a submenu keeps its parent item highlighted.
        if level > 0
            && let Some(parent) = p.levels.get(level).and_then(|l| l.parent)
            && let Some(up) = p.levels.get_mut(level - 1)
        {
            up.highlighted = Some(parent);
        }
        let Some(l) = p.levels.get_mut(level) else {
            return;
        };
        let enabled = l.menu.entries.get(index).is_some_and(MenuEntry::enabled);
        let new = enabled.then_some(index);
        let changed = l.highlighted != new;
        l.highlighted = new;
        let is_sub = matches!(l.menu.entries.get(index), Some(MenuEntry::Submenu { .. }));
        let open_child = p.levels.get(level + 1).and_then(|c| c.parent);
        let intent_here = p
            .intent
            .is_some_and(|i| i.level == level && i.index == index);
        if open_child == Some(index) {
            p.intent = None;
        } else if (is_sub && enabled || open_child.is_some()) && !intent_here {
            // Open (or switch away from) a submenu after the hover delay.
            p.intent = Some(Intent {
                level,
                index,
                elapsed: 0.0,
            });
        } else if !is_sub && open_child.is_none() {
            p.intent = None;
        }
        if changed || p.intent.is_some() {
            cx.notify();
        }
    });
}

/// The pointer is at `at`, on a menu or off them all.
fn point(view: View<MenuPopup>, app: &mut App, at: Point) {
    match view.read(app).under(app, at) {
        Some((level, Some(index))) => hover(view, app, level, index),
        Some((_, None)) => {}
        None => point_off(view, app, at),
    }
}

/// The pointer is at `at`, off the menus: over another title of the bar it
/// opens that menu, and elsewhere nothing is highlighted in the deepest one.
fn point_off(view: View<MenuPopup>, app: &mut App, at: Point) {
    if let Some((bar, open)) = view.read(app).bar
        && let Some(i) = bar.read(app).title_at(app, at)
        && i != open
    {
        MenuBar::open_index(bar, app, i, false);
        return;
    }
    view.update(app, |p, cx| {
        if let Some(l) = p.levels.last_mut()
            && l.highlighted.take().is_some()
        {
            p.intent = None;
            cx.notify();
        }
    });
}

/// The press that opened a bar's menu ended at `at`. On an item it chooses
/// that; on the title the menu stays, for a click; elsewhere it closes and
/// nothing is done.
fn let_go(view: View<MenuPopup>, app: &mut App, at: Point) {
    let (env, bar) = {
        let p = view.read(app);
        (p.env.clone(), p.bar)
    };
    match view.read(app).under(app, at) {
        Some((level, Some(index))) => choose(view, app, level, index),
        Some((_, None)) => {}
        None if bar.is_some_and(|(bar, _)| bar.read(app).title_at(app, at).is_some()) => {}
        None => close_menu(&env, app),
    }
}

fn step(
    view: View<MenuPopup>,
    app: &mut App,
    f: impl FnOnce(&[bool], Option<usize>) -> Option<usize>,
) {
    view.update(app, |p, cx| {
        p.intent = None;
        if let Some(l) = p.levels.last_mut() {
            let enabled = l.menu.enabled();
            if let Some(i) = f(&enabled, l.highlighted) {
                l.highlighted = Some(i);
                cx.notify();
            }
        }
    });
    reveal(view, app);
}

fn key_right(view: View<MenuPopup>, app: &mut App) {
    let (level, hl, entry, bar) = {
        let p = view.read(app);
        let Some(l) = p.levels.last() else { return };
        let hl = l.highlighted;
        (
            p.levels.len() - 1,
            hl,
            hl.and_then(|i| l.menu.entries.get(i).cloned()),
            p.bar,
        )
    };
    if let (
        Some(i),
        Some(MenuEntry::Submenu {
            disabled: false, ..
        }),
    ) = (hl, &entry)
    {
        choose(view, app, level, i);
    } else if let Some((bar, at)) = bar {
        MenuBar::open_index(bar, app, at + 1, true);
    }
}

fn key_left(view: View<MenuPopup>, app: &mut App) {
    let (depth, bar) = {
        let p = view.read(app);
        (p.levels.len(), p.bar)
    };
    if depth > 1 {
        view.update(app, |p, cx| {
            p.levels.pop();
            p.intent = None;
            cx.notify();
        });
    } else if let Some((bar, at)) = bar {
        let n = bar.read(app).menus.len();
        MenuBar::open_index(bar, app, (at + n - 1) % n.max(1), true);
    }
}

fn key_escape(view: View<MenuPopup>, app: &mut App) {
    let (depth, env) = {
        let p = view.read(app);
        (p.levels.len(), p.env.clone())
    };
    if depth > 1 {
        view.update(app, |p, cx| {
            p.levels.pop();
            cx.notify();
        });
    } else {
        close_menu(&env, app);
    }
}

fn type_ahead(view: View<MenuPopup>, app: &mut App, t: &str) {
    let Some(c) = t.chars().next() else { return };
    step(view, app, |_, _| None); // clears a pending intent
    view.update(app, |p, cx| {
        let Some(l) = p.levels.last_mut() else { return };
        let n = l.menu.entries.len();
        let start = l.highlighted.map_or(0, |h| h + 1);
        let hit = (0..n).map(|k| (start + k) % n.max(1)).find(|&i| {
            let e = &l.menu.entries[i];
            e.enabled()
                && e.label()
                    .chars()
                    .next()
                    .is_some_and(|f| f.to_lowercase().eq(c.to_lowercase()))
        });
        if let Some(i) = hit {
            l.highlighted = Some(i);
            cx.notify();
        }
    });
    reveal(view, app);
}

/// The rows of level `l` (number `li`). Inert rows (a closing menu
/// fading out) have no names, handlers or semantics.
fn level_rows(view: View<MenuPopup>, app: &App, l: &Level, li: usize, inert: bool) -> Vec<Element> {
    let theme = app.theme();
    let m = metrics(theme);
    let c = theme.colors();
    let item_h = item_height(theme);
    let sem = level_semantics(l);
    let mut rows = Vec::with_capacity(l.menu.entries.len());
    for (i, e) in l.menu.entries.iter().enumerate() {
        let row = match e {
            MenuEntry::Separator => {
                let row = div()
                    .key(format!("item-{i}"))
                    .h(SEPARATOR)
                    .flex_col()
                    .justify_center()
                    .hit_test(!inert)
                    .child(
                        div()
                            .h(1.0)
                            .bg(style::hairline(theme).with_alpha(0.12))
                            .hit_test(!inert),
                    );
                if inert {
                    row
                } else {
                    row.semantics(|s| s.role(CoreRole::Separator))
                }
            }
            MenuEntry::Item(_) | MenuEntry::Submenu { .. } => {
                let hl = l.highlighted == Some(i);
                let enabled = e.enabled();
                let fg = if enabled {
                    c.text_primary
                } else {
                    c.text_tertiary
                };
                let (check, shortcut, arrow) = match e {
                    MenuEntry::Item(it) => {
                        (it.checked == Some(true), shortcut_text(app, it), false)
                    }
                    _ => (false, None, true),
                };
                let mark = match e {
                    MenuEntry::Item(it) if it.checked.is_none() => it.icon.clone(),
                    _ => None,
                };
                let mark = match mark {
                    Some(name) => icon(name.clone())
                        .name(format!("icon:{name}"))
                        .size(MARK, MARK)
                        .text_color(fg)
                        .hit_test(false),
                    None => text(if check { "✓" } else { "" })
                        .font_size(m.font)
                        .text_color(fg),
                };
                let mut row = div()
                    .key(format!("item-{i}"))
                    .h(item_h)
                    .px((m.pad_x - PAD).max(4.0))
                    .flex_row()
                    .items_center()
                    .gap(4.0)
                    .rounded(theme.tokens.radii.xs)
                    .bg(if hl {
                        style::row_highlight(theme)
                    } else {
                        style::row_highlight(theme).with_alpha(0.0)
                    })
                    .child(div().key("mark").w(MARK).hit_test(false).child(mark))
                    .child(
                        text(SharedString::from(e.label()))
                            .key("label")
                            .font_size(m.font)
                            .text_color(fg)
                            .hit_test(false)
                            .grow(),
                    );
                if let Some(s) = shortcut {
                    row = row.child(
                        text(s)
                            .key("shortcut")
                            .font_size(m.font)
                            .text_color(if hl && enabled {
                                c.text_secondary
                            } else {
                                c.text_tertiary
                            })
                            .hit_test(false),
                    );
                }
                row = row.child(
                    div().key("arrow").w(MARK).hit_test(false).child(
                        text(if arrow { "›" } else { "" })
                            .font_size(m.font)
                            .text_color(fg),
                    ),
                );
                if inert {
                    row.hit_test(false)
                } else {
                    row = row
                        .name(format!("menuitem:{}", e.label()))
                        .on_pointer_move(move |_, cx| hover(view, cx, li, i));
                    if enabled {
                        row = row.on_click(move |_, cx| choose(view, cx, li, i));
                    }
                    row
                }
            }
        };
        let row = match sem.children.get(i) {
            Some(part) if !inert => part.apply(row),
            _ => row,
        };
        rows.push(row);
    }
    rows
}

/// The scrolled content of level `li` (the scroll view's builder).
fn level_content(view: View<MenuPopup>, app: &App, li: usize) -> Element {
    let p = view.read(app);
    let (levels, inert) = p.shown();
    let rows = levels
        .get(li)
        .map(|l| level_rows(view, app, l, li, inert))
        .unwrap_or_default();
    div().flex_col().w_full().children(rows)
}

impl MenuPopup {
    /// The levels on screen: the open ones, or a closed menu's while it
    /// fades out (then inert).
    fn shown(&self) -> (&[Level], bool) {
        if self.levels.is_empty() {
            (&self.closing, true)
        } else {
            (&self.levels, false)
        }
    }

    /// The deepest level at `at`, and its item there.
    fn under(&self, app: &App, at: Point) -> Option<(usize, Option<usize>)> {
        let li = self.levels.iter().rposition(|l| l.rect.contains(at))?;
        let on = |i: &usize| self.item_rect(app, li, *i).is_some_and(|r| r.contains(at));
        Some((li, (0..self.levels[li].menu.entries.len()).find(on)))
    }

    /// Item `i` of level `li` in window coordinates, after scrolling.
    fn item_rect(&self, app: &App, li: usize, i: usize) -> Option<Rect> {
        let l = self.levels.get(li)?;
        let theme = app.theme();
        let offset = match (l.scrolls, self.scrolls.get(li)) {
            (true, Some(sv)) => sv.read(app).offset().y,
            _ => 0.0,
        };
        let h = l.menu.entries.get(i).map_or(0.0, |e| row_height(e, theme));
        Some(Rect::new(
            l.rect.x + PAD,
            l.rect.y + PAD + row_top(&l.menu, i, theme) - offset,
            l.rect.width - 2.0 * PAD,
            h,
        ))
    }
}

impl Render for MenuPopup {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let view = cx.view();
        let theme = cx.theme().clone();
        let vp = cx.viewport();

        // Hover intent: open or switch submenus after the delay.
        if let Some(mut it) = self.intent {
            it.elapsed += cx.frame_delta();
            if it.elapsed >= SUBMENU_DELAY {
                self.intent = None;
                let level = self.levels.get(it.level).cloned();
                let item = self.item_rect(cx, it.level, it.index);
                if let (Some(l), Some(item)) =
                    (level.filter(|l| l.highlighted == Some(it.index)), item)
                {
                    self.levels.truncate(it.level + 1);
                    if let Some(MenuEntry::Submenu {
                        menu,
                        disabled: false,
                        ..
                    }) = l.menu.entries.get(it.index)
                    {
                        let mut sub = new_level(
                            &self.env,
                            cx,
                            menu.clone(),
                            |size, vp| place_submenu(item, size, vp),
                            Some(it.index),
                            false,
                        );
                        sub.appearing &= self.bar.is_none();
                        let scrolls = sub.scrolls;
                        self.levels.push(sub);
                        let li = self.levels.len() - 1;
                        ensure_scroll(self, cx, view, li);
                        if scrolls && let Some(sv) = self.scrolls.get(li).copied() {
                            ScrollView::jump_to(sv, cx, Vec2::ZERO);
                        }
                    }
                }
                cx.notify();
            } else {
                self.intent = Some(it);
                cx.notify();
            }
        }

        let inert = self.levels.is_empty();
        let blinks = self.blinks;
        let mut root = div()
            .name("menu-popup")
            .absolute(Rect::new(0.0, 0.0, vp.width, vp.height));
        root = if inert {
            // Fading out: nothing here takes input.
            root.hit_test(false)
        } else {
            root.tab_index(-1).focus_scope().key_context("Menu")
        };
        let scrolls = self.scrolls.clone();
        let levels = if inert {
            &mut self.closing
        } else {
            &mut self.levels
        };
        for (li, l) in levels.iter_mut().enumerate() {
            let appearing = std::mem::replace(&mut l.appearing, false);
            if appearing {
                cx.notify();
            }
            let mut level = div()
                .key(format!("level-{li}"))
                .absolute(l.rect)
                .flex_col()
                .p(PAD)
                .rounded(theme.tokens.radii.sm + 2.0)
                .material(Material::Glass)
                .opacity(if appearing || (inert && !blinks) {
                    0.0
                } else {
                    1.0
                })
                .transition(MotionClass::Standard);
            level = if inert {
                level.hit_test(false)
            } else {
                level
                    .name(format!("menu-level-{li}"))
                    .on_pointer_down(|_, cx| cx.stop_propagation())
                    .semantics(|s| s.role(CoreRole::Menu))
            };
            level = match scrolls.get(li).filter(|_| l.scrolls) {
                Some(sv) => level.child(Element::view(sv).key("scroll")),
                None => level.children(level_rows(view, cx, l, li, inert)),
            };
            root = root.child(level);
        }
        if inert {
            return root;
        }
        let env = self.env.clone();
        let env2 = env.clone();
        root.on_pointer_down(move |ev, cx| {
            // A press outside every level.
            let (bar, pos) = (view.read(cx).bar, ev.position);
            if let Some((bar, at)) = bar
                && let Some(i) = bar.read(cx).title_at(cx, pos)
            {
                if i == at {
                    close_menu(&env, cx);
                } else {
                    MenuBar::open_index(bar, cx, i, false);
                }
            } else {
                close_menu(&env, cx);
            }
            cx.stop_propagation();
        })
        // A press in it, wherever: it is used now, and the press focused it.
        .on_pointer(PointerFilter::Down, Phase::Capture, move |_, cx| {
            view.update(cx, |p, _| p.keyboard = true);
        })
        .on_pointer_move(move |ev, cx| {
            if cx.target() != cx.element_id() {
                return;
            }
            point_off(view, cx, ev.position);
        })
        .on_action(actions::NEXT, move |cx| {
            step(view, cx, |e, h| style::step_enabled(e, h, 1, true));
        })
        .on_action(actions::PREV, move |cx| {
            step(view, cx, |e, h| style::step_enabled(e, h, -1, true));
        })
        .on_action(actions::FIRST, move |cx| {
            step(view, cx, |e, _| style::edge_enabled(e, 1));
        })
        .on_action(actions::LAST, move |cx| {
            step(view, cx, |e, _| style::edge_enabled(e, -1));
        })
        .on_action(actions::MENU_RIGHT, move |cx| key_right(view, cx))
        .on_action(actions::MENU_LEFT, move |cx| key_left(view, cx))
        .on_action(core::ACTIVATE, move |cx| {
            let (level, hl) = {
                let p = view.read(cx);
                (
                    p.levels.len().saturating_sub(1),
                    p.levels.last().and_then(|l| l.highlighted),
                )
            };
            if let Some(i) = hl {
                choose(view, cx, level, i);
            }
        })
        .on_action(core::CANCEL, move |cx| key_escape(view, cx))
        .on_action(core::FOCUS_NEXT, move |cx| close_menu(&env2, cx))
        .on_action(core::FOCUS_PREV, move |cx| {
            let env = view.read(cx).env.clone();
            close_menu(&env, cx);
        })
        .on_text_input(move |t, cx| type_ahead(view, cx, t))
    }
}

/// A horizontal menu bar (Frost) with one title per menu.
///
/// - Titles do not react to the pointer passing over them. Press one to
///   open its menu; while one is open, moving over another title switches
///   to it; pressing the open title closes it.
/// - Or press a title, drag to an item and let go there to choose it; let
///   go off the menu and nothing is done.
/// - A title takes a press over the whole height of the bar.
/// - A menu is there at once. The chosen item blinks once as it closes,
///   while what it does is done already.
/// - F10 (`menu.focus_bar`, via [`crate::WidgetRoot`]) focuses the bar:
///   Left/Right move between titles, Down/Enter/Space open the menu with
///   its first item highlighted, Escape returns focus. Alt+letter opens
///   the menu whose title starts with the letter.
/// - In an open menu, Left/Right at the top level switch to the
///   neighbouring menu.
pub struct MenuBar {
    env: Env,
    menus: Vec<(SharedString, Rc<Menu>)>,
    open: Option<usize>,
    highlighted: Option<usize>,
    name: Option<SharedString>,
    /// Inside another bar, this high and with this space before the first
    /// title ([`MenuBar::plain`]).
    plain: Option<(f32, f32)>,
    restore: Option<ElementId>,
}

impl fmt::Debug for MenuBar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MenuBar")
            .field("open", &self.open)
            .field("highlighted", &self.highlighted)
            .finish_non_exhaustive()
    }
}

impl MenuBar {
    /// A menu bar; register it with [`Env::set_menubar`] for F10 and
    /// Alt+letter.
    #[must_use]
    pub fn new(env: &Env) -> Self {
        MenuBar {
            env: env.clone(),
            menus: Vec::new(),
            open: None,
            highlighted: None,
            name: None,
            plain: None,
            restore: None,
        }
    }

    /// Add a menu.
    #[must_use]
    pub fn menu(mut self, title: impl Into<SharedString>, menu: Menu) -> Self {
        self.menus.push((title.into(), Rc::new(menu)));
        self
    }

    /// Element name (default `menubar`).
    #[must_use]
    pub fn name(mut self, n: impl Into<SharedString>) -> Self {
        self.name = Some(n.into());
        self
    }

    /// Part of a bar that is `height` high: no surface of its own, and as
    /// wide as its titles. The `space` before the first one is that title's,
    /// so a press in the corner of the screen is on it.
    #[must_use]
    pub fn plain(mut self, height: f32, space: f32) -> Self {
        self.plain = Some((height, space));
        self
    }

    /// Have these menus from now on. An open popup keeps showing the menu it
    /// was opened with until it is reopened.
    pub fn set_menus(&mut self, menus: Vec<(SharedString, Menu)>) {
        self.menus = (menus.into_iter())
            .map(|(title, menu)| (title, Rc::new(menu)))
            .collect();
        let there = |i: &usize| *i < self.menus.len();
        self.open = self.open.filter(there);
        self.highlighted = self.highlighted.filter(there);
    }

    /// Replace menu `index` (for example to update check marks after a
    /// choice); an open popup keeps showing the old menu until reopened.
    /// Returns whether `index` exists.
    pub fn replace_menu(&mut self, index: usize, menu: Menu) -> bool {
        match self.menus.get_mut(index) {
            Some(slot) => {
                slot.1 = Rc::new(menu);
                true
            }
            None => false,
        }
    }

    /// The open menu's index.
    #[must_use]
    pub fn open_menu(&self) -> Option<usize> {
        self.open
    }

    /// The keyboard-highlighted title.
    #[must_use]
    pub fn highlighted(&self) -> Option<usize> {
        self.highlighted
    }

    /// The popup, while it shows a menu of this bar.
    fn popup(&self, app: &App) -> Option<View<MenuPopup>> {
        let popup = self.env.menu_popup()?;
        (self.open.is_some() && popup.read(app).is_open()).then_some(popup)
    }

    fn element_name(&self) -> &str {
        self.name.as_deref().unwrap_or("menubar")
    }

    /// Where the menu of title `i` hangs from: as wide as what lights up,
    /// and as high as the bar.
    fn title_rect(&self, app: &App, i: usize) -> Option<Rect> {
        let title = app.find(self.element_name())?.child(&format!("title-{i}"));
        let (all, lit) = (
            app.visual_bounds(title)?,
            app.visual_bounds(title.child("lit"))?,
        );
        Some(Rect::new(lit.x, all.y, lit.width, all.height))
    }

    fn title_at(&self, app: &App, p: Point) -> Option<usize> {
        let bar = app.find(self.element_name())?;
        let title = |i: &usize| app.visual_bounds(bar.child(&format!("title-{i}")));
        (0..self.menus.len()).find(|i| title(i).is_some_and(|r| r.contains(p)))
    }

    /// Open menu `i` (wrapping); `keyboard` highlights its first item.
    pub fn open_index(view: View<MenuBar>, app: &mut App, i: usize, keyboard: bool) {
        let (env, menu, rect) = {
            let b = view.read(app);
            let n = b.menus.len();
            if n == 0 {
                return;
            }
            let i = i % n;
            (
                b.env.clone(),
                b.menus[i].1.clone(),
                b.title_rect(app, i).unwrap_or(Rect::ZERO),
            )
        };
        let i = i % view.read(app).menus.len();
        view.update(app, |b, cx| {
            b.open = Some(i);
            b.highlighted = Some(i);
            cx.notify();
        });
        open_with(
            &env,
            app,
            menu,
            MenuAnchor::Below(rect),
            Some((view, i)),
            if keyboard {
                Take::FirstItem
            } else {
                Take::Focus
            },
        );
    }

    /// Focus the bar for keyboard navigation (F10).
    pub fn focus(view: View<MenuBar>, app: &mut App) {
        let (env, name) = {
            let b = view.read(app);
            (b.env.clone(), b.element_name().to_owned())
        };
        close_menu(&env, app);
        let prev = app.focused();
        if let Some(id) = app.find(&name) {
            view.update(app, |b, cx| {
                if prev != Some(id) {
                    b.restore = prev;
                }
                b.highlighted = Some(0);
                cx.notify();
            });
            env.focus(app, id);
        }
    }

    /// Open the menu whose title starts with `c` (Alt+letter); returns
    /// whether one matched. A bar that is not in the tree (registered but
    /// not shown) opens nothing.
    pub fn open_mnemonic(view: View<MenuBar>, app: &mut App, c: char) -> bool {
        if app.find(view.read(app).element_name()).is_none() {
            return false;
        }
        let hit = view.read(app).menus.iter().position(|(t, _)| {
            t.chars()
                .next()
                .is_some_and(|f| f.to_lowercase().eq(c.to_lowercase()))
        });
        if let Some(i) = hit {
            MenuBar::open_index(view, app, i, true);
        }
        hit.is_some()
    }

    /// Semantics: `MenuBar` with a `MenuItem` per title.
    #[must_use]
    pub fn semantics(&self) -> Semantics {
        let mut s = Semantics::new(Role::MenuBar);
        for (i, (t, _)) in self.menus.iter().enumerate() {
            let mut p = Semantics::new(Role::MenuItem)
                .label(&**t)
                .expanded(self.open == Some(i))
                .interactive(false, &[SemanticAction::Expand]);
            p.focusable = false;
            s = s.child(p);
        }
        s
    }
}

impl Render for MenuBar {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let view = cx.view();
        let theme = cx.theme().clone();
        let m = metrics(&theme);
        let c = theme.colors();
        let focused = self.env.is_focused(cx, self.element_name());
        let sem = self.semantics();
        let (height, space) = self.plain.unwrap_or((m.height, 0.0));
        let bar = div()
            .name(self.element_name().to_owned())
            .h(height)
            .flex_row();
        let bar = match self.plain {
            Some(_) => bar,
            None => bar.w_full().px(4.0).material(Material::Frost),
        };
        // Its menus act on what has the focus, which a press leaves there.
        let mut bar = bar.tab_index(-1).keeps_focus().key_context("MenuBar");
        for (i, (title, _)) in self.menus.iter().enumerate() {
            let on = self.open == Some(i) || (focused && self.highlighted == Some(i));
            let lit = div()
                .key("lit")
                .h(height - 6.0)
                .px(m.pad_x - 2.0)
                .items_center()
                .rounded(theme.tokens.radii.xs)
                .bg(if on {
                    style::row_highlight(&theme)
                } else {
                    style::row_highlight(&theme).with_alpha(0.0)
                })
                .hit_test(false)
                .child(
                    text(title.clone())
                        .font_size(m.font)
                        .font_weight(if i == 0 { 600.0 } else { 400.0 })
                        .text_color(c.text_primary),
                );
            // All of the bar's height is the title's, up to the next one.
            let el = div()
                .key(format!("title-{i}"))
                .name(format!("menubar:{title}"))
                .h_full()
                .flex_row()
                .items_center()
                .child(div().key("space").w(if i == 0 { space } else { 0.0 }))
                .child(lit)
                .child(div().key("gap").w(GAP))
                .on_pointer_down(move |ev, cx| {
                    if ev.kind != PointerKind::Down(MouseButton::Left) {
                        return;
                    }
                    let open = view.read(cx).open;
                    if open == Some(i) {
                        let env = view.read(cx).env.clone();
                        close_menu(&env, cx);
                    } else {
                        MenuBar::open_index(view, cx, i, false);
                    }
                    cx.stop_propagation();
                })
                // The press holds the pointer: it goes on to the menu here.
                .on_pointer_move(move |ev, cx| {
                    if let Some(popup) = view.read(cx).popup(cx) {
                        point(popup, cx, ev.position);
                    }
                })
                .on_pointer_up(move |ev, cx| {
                    if ev.kind == PointerKind::Up(MouseButton::Left)
                        && let Some(popup) = view.read(cx).popup(cx)
                    {
                        let_go(popup, cx, ev.position);
                    }
                });
            let el = match sem.children.get(i) {
                Some(p) => p.apply(el),
                None => el,
            };
            bar = bar.child(el);
        }
        let bar = sem.apply(bar);
        let nav = move |dir: isize| {
            move |cx: &mut EventCx<'_>| {
                view.update(cx, |b, vcx| {
                    let n = b.menus.len();
                    if n == 0 {
                        return;
                    }
                    let cur = b.highlighted.unwrap_or(0);
                    #[allow(clippy::cast_possible_wrap)]
                    let next = (cur.cast_signed() + dir).rem_euclid(n.cast_signed());
                    b.highlighted = Some(next.cast_unsigned());
                    vcx.notify();
                });
            }
        };
        let open = move |cx: &mut EventCx<'_>| {
            let i = view.read(cx).highlighted.unwrap_or(0);
            MenuBar::open_index(view, cx, i, true);
        };
        bar.on_action(actions::NEXT, nav(1))
            .on_action(actions::PREV, nav(-1))
            .on_action(actions::OPEN, open)
            .on_action(core::ACTIVATE, open)
            .on_action(core::CANCEL, move |cx| {
                let (env, restore) = view.update(cx, |b, vcx| {
                    b.highlighted = None;
                    vcx.notify();
                    (b.env.clone(), b.restore.take())
                });
                env.give_back(cx, restore);
            })
    }
}

/// Context menus: secondary click (or Shift+F10 / the `menu.context`
/// action while focused) opens a menu at the pointer (or the element's
/// center), kept on screen.
#[derive(Clone, Debug)]
pub struct ContextMenu {
    menu: Rc<Menu>,
}

impl ContextMenu {
    /// A context menu.
    #[must_use]
    pub fn new(menu: Menu) -> Self {
        ContextMenu {
            menu: Rc::new(menu),
        }
    }

    /// Attach to `el`.
    #[must_use]
    pub fn attach(self, env: &Env, el: Element) -> Element {
        let (env1, env2) = (env.clone(), env.clone());
        let (m1, m2) = (self.menu.clone(), self.menu);
        el.on_pointer_down(move |ev, cx| {
            if ev.kind == PointerKind::Down(MouseButton::Right) {
                open_with(
                    &env1,
                    cx,
                    m1.clone(),
                    MenuAnchor::Point(ev.position),
                    None,
                    Take::Focus,
                );
                cx.stop_propagation();
            }
        })
        .on_action(actions::CONTEXT_MENU, move |cx| {
            let id = cx.element_id();
            let at = cx.visual_bounds(id).unwrap_or_else(|| cx.bounds()).center();
            open_with(
                &env2,
                cx,
                m2.clone(),
                MenuAnchor::Point(at),
                None,
                Take::FirstItem,
            );
        })
    }
}
