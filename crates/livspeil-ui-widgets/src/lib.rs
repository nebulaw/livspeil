// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Livspeil UI widgets (UI spec §9): the first real widget set, headless
//! and tested with the core's `TestHost`. Widget list, states and keyboard
//! behavior: `docs/widgets.md`.
//!
//! - Stateless builders (render with the theme, report changes through
//!   callbacks): [`Button`], [`IconButton`], [`Toggle`], [`Checkbox`],
//!   [`Radio`], [`RadioGroup`], [`SegmentedControl`], [`Label`],
//!   [`Tooltip`].
//! - Views with editing or popup state: [`Slider`], [`NumberField`],
//!   [`TextField`], [`Select`].
//! - Containers and chrome: [`ScrollView`] / [`VirtualList`], [`Panel`],
//!   [`DockView`], [`PaneView`], [`Menu`] / [`MenuBar`] / [`ContextMenu`], [`Titlebar`].
//! - [`NodeCanvas`]: the node editor over any [`NodeGraphModel`].
//! - [`Picker`]: a searchable list in a dialog.
//! - [`Env`] holds fonts, the clipboard and focus tracking, and installs the
//!   widget keymap; [`Env::root`] wraps the content in a [`WidgetRoot`]
//!   whose overlay layer hosts popups and tooltips.
//! - Every widget describes itself with [`Semantics`] (`semantics()`), and
//!   declares it on its element with the core's accessibility builders.
//!
//! ```
//! use livspeil_ui_core::{App, Element, Model, Render, TestHost, ViewContext, div};
//! use livspeil_ui_layout::Size;
//! use livspeil_ui_widgets::{Button, Env};
//!
//! struct Counter {
//!     count: Model<i32>,
//! }
//!
//! impl Render for Counter {
//!     fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
//!         let count = self.count;
//!         let theme = cx.theme().clone();
//!         div().p(16.0).child(
//!             Button::new("Increment")
//!                 .primary()
//!                 .on_click(move |_, cx| {
//!                     count.update(cx, |c, cx| {
//!                         *c += 1;
//!                         cx.notify();
//!                     });
//!                 })
//!                 .render(&theme),
//!         )
//!     }
//! }
//!
//! let mut app = App::new();
//! let env = Env::headless(&mut app);
//! let count = app.new_model(0);
//! let content = app.new_view(Counter { count });
//! let root = env.root(&mut app, content);
//! app.set_root(root);
//! let mut host = TestHost::new(app, Size::new(400.0, 300.0));
//! host.run_until_idle(100);
//! let b = host.app.bounds(host.app.find("button:Increment").unwrap()).unwrap().center();
//! host.click(b.x, b.y);
//! assert_eq!(*count.read(&host.app), 1);
//! ```

mod app_tile;
mod button;
mod dialog;
mod dock;
mod env;
mod icon_button;
mod key_recorder;
pub mod keymap;
mod label;
mod menu;
mod nav_list;
mod node_canvas;
mod number_field;
mod panes;
mod picker;
mod popover;
mod scroll;
mod search_list;
mod segmented;
mod select;
pub mod semantics;
mod slider;
mod stepper;
mod style;
mod swatches;
mod tabs;
mod text_box;
mod text_field;
mod titlebar;
mod toast;
mod toggle;
mod tooltip;

pub use app_tile::{NO_PICTURE, app_tile, flat_tile, glyph_tile};
pub use button::{Button, ButtonVariant, press_look};
pub use dialog::{DIALOG_WIDTH, Dialog, DialogButton, SHEET_WIDTH};
pub use dock::{DockView, PANEL_SCOPE, Panel, PanelMaterial, SlotFn};
pub use env::{Clipboard, Env, MemoryClipboard, WidgetRoot};
pub use icon_button::{IconButton, IconButtonStyle, IconSize};
pub use key_recorder::{
    Heard, KeyRecorder, MODIFIER_PROMPT, NO_SHORTCUT, RECORDING_PROMPT, Recording,
};
pub use keymap::{WIDGET_KEYMAP, keymap};
pub use label::{Label, Tone};
pub use menu::{
    ContextMenu, Menu, MenuAnchor, MenuBar, MenuCallback, MenuEntry, MenuItem, MenuPopup,
    SUBMENU_DELAY, close_menu, format_keystroke, format_keystroke_as, open_menu,
    open_menu_by_keyboard, open_menu_on_rest, place_below, place_below_trailing, place_menu,
    place_submenu, shortcut_for, shortcut_for_as,
};
pub use nav_list::{NavGroup, NavItem, NavList};
pub use node_canvas::{
    Applied, CANVAS_SCOPE, CanvasStats, CardMetrics, ChangeLog, DemoGraph, DemoNode, GraphCache,
    GraphChange, LOD_COMPACT, LOD_FULL, Link, Lod, MINIMAP, NODE_WIDTH, NodeCanvas, NodeGeom,
    NodeGraphModel, NodeId, PORT_DOT, ParamInfo, ParamValue, PortInfo, PortRef, PortSide,
    SNAP_RADIUS, WIRE_WIDTH, find_snap, graph_bounds, minimap_mapping, oriented, palette_color,
    rect_from, rubber_select, scroll_zoom,
};
pub use number_field::{NumberField, Scrub, scrub_precision};
pub use panes::{Pane, PaneView};
pub use picker::Picker;
pub use popover::{POPOVER_GAP, POPOVER_MARGIN, Placement, Popover, place_popover};
pub use scroll::{
    OVERSCAN, SCROLL_SCOPE, ScrollAxis, ScrollContent, ScrollInfo, ScrollPhysics, ScrollView,
    Scroller, VirtualList, rubber_band, scroll_actions, visible_range,
};
pub use search_list::{
    ListLook, PickerIcon, PickerItem, SearchList, search as search_items, searching,
};
pub use segmented::{SEGMENT_INSET, SegmentedControl};
pub use select::{Select, place_list};
pub use semantics::{NumericValue, Role, SemanticAction, Semantics, Toggled};
pub use slider::{SLIDER_THUMB, Slider, SliderScale};
pub use stepper::Stepper;
pub use style::{ClickFn, DISABLED_OPACITY};
pub use style::{on_color, step_decimals};
pub use swatches::{Swatch, Swatches};
pub use tabs::{
    CLOSE_SIZE, FADE_WIDTH, TAB_INSET, TAB_MAX_WIDTH, TAB_MIN_WIDTH, TABS_SCOPE, TabItem, Tabs,
};
pub use text_field::{TextField, TextFn};
pub use titlebar::{TITLEBAR_HEIGHT, TOOLBAR_HEIGHT, TRAFFIC_LIGHT_INSET, Titlebar};
pub use toast::{
    MAX_ACTIONS, MAX_TOASTS, TOAST_DURATION, Toast, ToastId, ToastTone, Toasts, toast_element,
};
pub use toggle::{CheckState, Checkbox, Radio, RadioGroup, Toggle};
pub use tooltip::{TOOLTIP_DELAY, TOOLTIP_SKIP, Tooltip, place as place_tooltip};
