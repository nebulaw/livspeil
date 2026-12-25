// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Films: a motion frame by frame, to judge it before it reaches a seat.
//!
//! A film runs a few actions on the desktop with an app that draws as a
//! terminal does, and keeps every frame. It ends as two goldens:
//!
//! - `goldens/film-<name>.png`, a sheet of pictures for the eye: the first
//!   frames one by one, then the rest evenly;
//! - `goldens/film-<name>.txt`, a table for reading and comparing: for each
//!   frame how large the window's content is seen, the size the app drew, the
//!   size that is seen at, how far it is scaled, and how much of the content it
//!   leaves bare or has cut off.
//!
//! A change of a motion shows as a diff of the table. `FILM_FRAMES=1` also
//! writes every frame as a picture of its own beside the sheet
//! (`target/shots/film-<name>-<frame>.png`).

use std::cell::Cell;
use std::fmt::Write as _;
use std::rc::Rc;

use livspeil_live::AppPicture;
use livspeil_testkit::assert_golden;
use livspeil_ui_render::RgbaImage;

use super::*;

/// The screen of a film: small, so that a sheet of them can be looked at.
const SCREEN: (f32, f32) = (480.0, 330.0);
/// The pictures on a sheet, and how many are in a row.
const CELLS: usize = 12;
const COLUMNS: usize = 4;
/// Frames come 60 a second.
const FRAME_MS: f32 = 1000.0 / 60.0;

/// When the app of a film draws, and for which size.
#[derive(Clone, Copy, Debug)]
enum Draws {
    /// For the size it was told last, this many frames after it was told.
    Told { after: usize },
    /// For the size its window was seen at this many frames before: an app
    /// that is asked for each size on the way (a proposal, A107).
    Seen { behind: usize },
}

/// How its picture is shown in a window of another size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    /// Scaled to the window (D116).
    Scaled,
    /// At its own size, from the top left; `filled`: what it leaves bare has
    /// the colour of its edge.
    OwnSize { filled: bool },
}

/// A program that draws as a terminal does: rows of text at one size, on a
/// picture as large as it was told when it last drew.
struct Terminal {
    told: Rc<Cell<Size>>,
    drawn: Rc<Cell<Size>>,
    shown: Shown,
}

fn grey(lightness: f32) -> livspeil_ui_theme::Color {
    livspeil_ui_theme::Color::oklch(lightness, 0.0, 0.0, 1.0)
}

impl Client for Terminal {
    fn start(&mut self, out: &mut Outbox) {
        out.send(Request::OpenWindow {
            title: "Terminal".into(),
            app_id: "test.terminal".into(),
            size: Size::new(240.0, 176.0),
        });
    }

    fn event(&mut self, event: ClientEvent, _: &mut Outbox) {
        if let ClientEvent::Configure(_, configure) = event {
            self.told.set(configure.size);
        }
    }

    fn content(&mut self, _: SurfaceId, _: &Theme) -> Element {
        let size = self.drawn.get();
        let picture = livspeil_ui_layout::Rect::new(0.0, 0.0, size.width, size.height);
        let mut rows = div().key("picture").absolute(picture).bg(grey(0.28)).clip();
        #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
        for row in 0..(size.height / 20.0) as u8 {
            let columns = (size.width / 9.0) as usize;
            let words = "ls -la crates/livspeil-live/src/stage show.rs strip.rs changes.rs "
                .repeat(1 + columns / 60);
            let line = livspeil_ui_layout::Rect::new(
                8.0,
                4.0 + 20.0 * f32::from(row),
                size.width - 16.0,
                20.0,
            );
            rows = rows.child(
                div().key(format!("row-{row}")).absolute(line).clip().child(
                    livspeil_ui_core::text(words)
                        .font_size(13.0)
                        .text_color(grey(0.9)),
                ),
            );
        }
        let mut app = div().key("app").w_full().h_full().clip();
        if self.shown == (Shown::OwnSize { filled: true }) {
            app = app.bg(grey(0.28));
        }
        app.child(rows)
    }

    fn picture(&self, _: SurfaceId) -> Option<AppPicture> {
        let size = self.drawn.get();
        (self.shown == Shown::Scaled).then_some(AppPicture {
            size,
            drawn_for: size,
        })
    }
}

/// One frame of a film.
struct Frame {
    image: RgbaImage,
    /// The window's content and the app's picture, as they are seen.
    content: livspeil_ui_layout::Rect,
    picture: livspeil_ui_layout::Rect,
    /// The size the app drew.
    drawn: Size,
    /// What happened before it.
    note: String,
}

/// A film being made.
struct Film {
    f: Fx,
    told: Rc<Cell<Size>>,
    drawn: Rc<Cell<Size>>,
    draws: Draws,
    /// The size the app is about to draw for, and the frame it was told in.
    waits: Option<(usize, Size)>,
    frames: Vec<Frame>,
    note: String,
}

impl Film {
    fn new(draws: Draws, shown: Shown) -> Film {
        let (told, drawn) = (Rc::new(Cell::default()), Rc::new(Cell::default()));
        let app = Terminal {
            told: told.clone(),
            drawn: drawn.clone(),
            shown,
        };
        let f = fx(SCREEN.0, SCREEN.1, 0.0, |live| {
            live.launch(Launch::User, Box::new(app)).unwrap();
        });
        let mut film = Film {
            f,
            told,
            drawn,
            draws,
            waits: None,
            frames: Vec::new(),
            note: String::new(),
        };
        film.rest();
        film
    }

    /// Do `command` before the next frame.
    fn act(&mut self, what: &str, command: Command) {
        let live = self.f.m.live;
        live.update(&mut self.f.h.app, |l, cx| {
            l.command(command).unwrap();
            cx.notify();
        });
        self.say(what);
    }

    /// Another app opens a window before the next frame.
    fn open_another(&mut self) {
        let live = self.f.m.live;
        live.update(&mut self.f.h.app, |l, cx| {
            l.launch(Launch::User, Box::new(Blank::new("Other")))
                .unwrap();
            cx.notify();
        });
        self.say("another window opens");
    }

    fn say(&mut self, what: &str) {
        if !self.note.is_empty() {
            self.note.push_str("; ");
        }
        self.note.push_str(what);
    }

    /// The app draws for `size`.
    fn draw(&mut self, size: Size) {
        self.drawn.set(size);
        let live = self.f.m.live;
        let id = self.f.id("Terminal");
        live.update(&mut self.f.h.app, |l, cx| {
            l.redraw(id);
            cx.notify();
        });
    }

    /// Everything comes to rest, and the app has drawn for the size it has.
    /// Nothing of it is kept.
    fn rest(&mut self) {
        self.f.h.run_until_idle(2000);
        self.draw(self.told.get());
        self.f.h.run_until_idle(2000);
        self.waits = None;
    }

    /// Keep the next `count` frames.
    fn frames(&mut self, count: usize) {
        for _ in 0..count {
            self.frame();
        }
    }

    fn frame(&mut self) {
        let n = self.frames.len();
        let told = self.told.get();
        match self.draws {
            Draws::Told { after } => {
                if told != self.drawn.get() && self.waits.map(|w| w.1) != Some(told) {
                    self.waits = Some((n, told));
                }
                if let Some((at, size)) = self.waits
                    && n >= at + after
                {
                    self.waits = None;
                    self.draw(size);
                    self.say(&format!("the app draws {}x{}", size.width, size.height));
                }
            }
            Draws::Seen { behind } => {
                let seen = n.checked_sub(behind).and_then(|at| self.frames.get(at));
                let size =
                    seen.map(|f| Size::new(f.content.width.round(), f.content.height.round()));
                if let Some(size) = size.filter(|size| *size != self.drawn.get()) {
                    self.draw(size);
                }
            }
        }
        let (_, image) = self.f.shot();
        let app = &self.f.h.app;
        let window = ["window:Terminal", "leaving:Terminal"]
            .into_iter()
            .find_map(|name| app.find(name))
            .expect("the window");
        let content = window.child("content");
        let bounds = |id| app.visual_bounds(id).expect("laid out");
        self.frames.push(Frame {
            image,
            content: bounds(content),
            picture: bounds(content.child("app").child("picture")),
            drawn: self.drawn.get(),
            note: std::mem::take(&mut self.note),
        });
    }

    /// The frames on the sheet: the first ones, where most happens, then the
    /// rest evenly, the last among them.
    fn on_sheet(&self) -> Vec<usize> {
        let n = self.frames.len();
        if n <= CELLS {
            return (0..n).collect();
        }
        let first = CELLS / 2;
        let rest = CELLS - first;
        let evenly = (1..=rest).map(|k| first - 1 + k * (n - first) / rest);
        (0..first).chain(evenly).collect()
    }

    /// The table of the film's numbers.
    fn table(&self, what: &str) -> String {
        let mut out = format!("{what}\n");
        let sheet: Vec<String> = self.on_sheet().iter().map(usize::to_string).collect();
        let _ = writeln!(
            out,
            "On the sheet, in rows of {COLUMNS}: frames {}.\n",
            sheet.join(" ")
        );
        out.push_str("frame   ms  content    drawn      seen       scale        bare      cut\n");
        for (n, f) in self.frames.iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let ms = n as f32 * FRAME_MS;
            let size = |w: f32, h: f32| format!("{:.0}x{:.0}", w, h);
            let (c, p, d) = (f.content, f.picture, f.drawn);
            let pair = |x: f32, y: f32| format!("{:.0} {:.0}", x.max(0.0), y.max(0.0));
            let _ = writeln!(
                out,
                "{n:>5} {ms:>4.0}  {:<10} {:<10} {:<10} {:<12} {:<9} {:<9}{}",
                size(c.width, c.height),
                size(d.width, d.height),
                size(p.width, p.height),
                format!("{:.2} {:.2}", p.width / d.width, p.height / d.height),
                pair(c.width - p.width, c.height - p.height),
                pair(p.width - c.width, p.height - c.height),
                f.note,
            );
        }
        out
    }

    /// End the film `name`: write its sheet and its table, and compare them
    /// with their goldens if it has them.
    fn finish(self, name: &str, what: &str, golden: bool) {
        let name = format!("film-{name}");
        let table = self.table(what);
        let picked = self.on_sheet();
        if std::env::var_os("FILM_FRAMES").is_some() {
            for (n, frame) in self.frames.iter().enumerate() {
                let path = shots_dir().join(format!("{name}-{n:02}.png"));
                write_png(&path, &frame.image).unwrap();
            }
        }
        let cells: Vec<RgbaImage> = self
            .frames
            .into_iter()
            .enumerate()
            .filter(|(n, _)| picked.contains(n))
            .map(|(_, frame)| frame.image)
            .collect();
        let sheet = sheet(&cells, COLUMNS);
        std::fs::write(shots_dir().join(format!("{name}.txt")), &table).unwrap();
        if golden {
            check(&name, &sheet);
            let goldens = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("goldens");
            assert_golden(&goldens, &format!("{name}.txt"), &table);
        } else {
            write_png(&shots_dir().join(format!("{name}.png")), &sheet).unwrap();
        }
    }
}

/// `shots` in rows of `columns`, a line between them.
fn sheet(shots: &[RgbaImage], columns: usize) -> RgbaImage {
    let (w, h) = (shots[0].width as usize + 2, shots[0].height as usize + 2);
    let (width, height) = (w * columns, h * shots.len().div_ceil(columns));
    let mut data = [120, 120, 120, 255].repeat(width * height);
    for (n, shot) in shots.iter().enumerate() {
        let (left, top) = ((n % columns) * w, (n / columns) * h);
        for (y, row) in shot.data.chunks(shot.width as usize * 4).enumerate() {
            let at = ((top + y) * width + left) * 4;
            data[at..at + row.len()].copy_from_slice(row);
        }
    }
    RgbaImage {
        width: u32::try_from(width).unwrap(),
        height: u32::try_from(height).unwrap(),
        data,
    }
}

/// What a film shows of the desktop.
#[derive(Clone, Copy, Debug)]
enum Story {
    /// A floating window fills the workspace.
    Grow,
    /// A window that fills the workspace goes back to floating.
    Shrink,
    /// It goes to fill and is sent back after 8 frames (the owner's report on
    /// Eden 0.1.13).
    Turn,
    /// A tile becomes half as wide: another window opens beside it.
    Halve,
}

impl Story {
    const ALL: [Story; 4] = [Story::Grow, Story::Shrink, Story::Turn, Story::Halve];

    fn name(self) -> &'static str {
        match self {
            Story::Grow => "grow",
            Story::Shrink => "shrink",
            Story::Turn => "turn",
            Story::Halve => "halve",
        }
    }

    fn film(self, draws: Draws, shown: Shown) -> Film {
        let mut film = Film::new(draws, shown);
        let id = film.f.id("Terminal");
        match self {
            Story::Grow => {
                film.act("fill", Command::Fill(id));
                film.frames(30);
            }
            Story::Shrink => {
                film.act("fill", Command::Fill(id));
                film.rest();
                film.note.clear();
                film.act("restore", Command::Restore(id));
                film.frames(30);
            }
            Story::Turn => {
                film.act("fill", Command::Fill(id));
                film.frames(8);
                film.act("restore", Command::Restore(id));
                film.frames(22);
            }
            Story::Halve => {
                film.act("tiled", Command::SetLayout(Layout::Dwindle));
                film.rest();
                film.note.clear();
                film.open_another();
                film.frames(30);
            }
        }
        film
    }
}

/// How an app's picture goes with its window today (A105, D116): the app is
/// told the last size at once and draws two frames later; its picture is
/// scaled to the window.
#[test]
fn j77_films_of_a_window_changing_size() {
    for story in Story::ALL {
        let what = format!(
            "{story:?}, as built: the app is told the last size at once and draws two frames \
             later; its picture is scaled to the window."
        );
        let film = story.film(Draws::Told { after: 2 }, Shown::Scaled);
        film.finish(&format!("built-{}", story.name()), &what, true);
    }
}

/// Other ways, for the owner's review (A107). They are played by the app of
/// the film, not built: sheets and tables go to `target/shots`.
#[test]
#[ignore = "films of proposals: cargo test -p livspeil-live --test goldens proposals -- --ignored"]
fn proposals_for_an_apps_picture_in_a_changing_window() {
    let own = Shown::OwnSize { filled: true };
    let ways = [
        (
            "once",
            "told the last size at once, drawn two frames later, shown at its own size \
             with its edge colour where it is bare (as Hyprland 0.57 does)",
            Draws::Told { after: 2 },
            own,
        ),
        (
            "live-1",
            "asked for each size on the way and one frame behind, shown at its own size",
            Draws::Seen { behind: 1 },
            own,
        ),
        (
            "live-3",
            "asked for each size on the way and three frames behind, shown at its own size",
            Draws::Seen { behind: 3 },
            own,
        ),
        (
            "live-3-bare",
            "the same, with nothing where it is bare",
            Draws::Seen { behind: 3 },
            Shown::OwnSize { filled: false },
        ),
    ];
    for story in Story::ALL {
        for (name, how, draws, shown) in ways {
            let what = format!("{story:?}, a proposal: the app is {how}.");
            let film = story.film(draws, shown);
            film.finish(&format!("{name}-{}", story.name()), &what, false);
        }
    }
}
