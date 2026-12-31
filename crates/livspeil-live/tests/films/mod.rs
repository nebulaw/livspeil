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
//!   frame how large the window's content is seen, the size the app drew for,
//!   the size that is seen at, whether it is scaled (it never is, D119), and
//!   how much of the content it leaves bare or has cut off.
//!
//! A change of a motion shows as a diff of the table. `FILM_FRAMES=1` also
//! writes every frame as a picture of its own beside the sheet
//! (`target/shots/film-<name>-<frame>.png`).

use std::cell::Cell;
use std::fmt::Write as _;
use std::rc::Rc;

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

/// A program that draws as a terminal does: rows of text at one size, on a
/// picture as large as it was told when it last drew.
struct Terminal {
    told: Rc<Cell<Size>>,
    drawn: Rc<Cell<Size>>,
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
            style: livspeil_desk::WindowStyle::Framed,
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
                        .nowrap()
                        .font_size(13.0)
                        .text_color(grey(0.9)),
                ),
            );
        }
        div().key("app").w_full().h_full().clip().child(rows)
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
    /// How many frames the app takes to draw.
    takes: usize,
    /// The size the app is drawing for, and the frame it heard of it in.
    waits: Option<(usize, Size)>,
    frames: Vec<Frame>,
    note: String,
}

impl Film {
    fn new(takes: usize) -> Film {
        let (told, drawn) = (Rc::new(Cell::default()), Rc::new(Cell::default()));
        let app = Terminal {
            told: told.clone(),
            drawn: drawn.clone(),
        };
        let f = fx(SCREEN.0, SCREEN.1, 0.0, |live| {
            live.launch(Launch::User, Box::new(app)).unwrap();
        });
        let mut film = Film {
            f,
            told,
            drawn,
            takes,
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
        // The app's picture for the size it heard of is there once it has had
        // its frames to draw it.
        if let Some((heard, size)) = self.waits
            && n >= heard + self.takes
        {
            self.waits = None;
            self.draw(size);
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
        // It hears the size it was asked for in this frame, unless it is still
        // drawing for another: an app is asked for the next size when it has
        // answered the last.
        let told = self.told.get();
        if self.waits.is_none() && told != self.drawn.get() {
            self.waits = Some((n, told));
        }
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
    fn name(self) -> &'static str {
        match self {
            Story::Grow => "grow",
            Story::Shrink => "shrink",
            Story::Turn => "turn",
            Story::Halve => "halve",
        }
    }

    fn film(self, takes: usize) -> Film {
        let mut film = Film::new(takes);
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

/// The film of `story`, with an app that takes `takes` frames to draw.
fn film(story: Story, speed: &str, takes: usize) {
    let what =
        format!("{story:?}: the app takes {takes} frame(s) to draw for a size it is asked for.");
    let film = story.film(takes);
    film.finish(&format!("{}-{speed}", story.name()), &what, true);
}

/// A window changes size, and its app draws once for it (A112, D119): one
/// that draws in a frame, and one that takes four. A test each, so that they
/// run side by side: drawing the frames is what takes long.
macro_rules! films {
    ($($quick:ident $slow:ident $story:ident)*) => {$(
        #[test]
        fn $quick() {
            film(Story::$story, "quick", 1);
        }

        #[test]
        fn $slow() {
            film(Story::$story, "slow", 4);
        }
    )*};
}

films! {
    j77_grow_quick j77_grow_slow Grow
    j77_shrink_quick j77_shrink_slow Shrink
    j77_turn_quick j77_turn_slow Turn
    j77_halve_quick j77_halve_slow Halve
}
