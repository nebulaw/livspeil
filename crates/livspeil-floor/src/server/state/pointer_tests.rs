// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A model test of the rule that a place the pointer is already at is not
//! told again ([`ServerState::place_pointer`]): short, seeded sequences of
//! what a person and two apps do, each run with every place told and with
//! the rule. The apps must be sent the same but for the repeated motions.

use wayland_client::EventQueue;

use super::output_tests::{Floor, until};
use super::*;
use crate::testclient::{Heard, TestClient};

const LEFT: u32 = 0x110;
const ESCAPE: u32 = 1;
/// A fixture window's size.
const SIZE: (f64, f64) = (480.0, 300.0);
/// Where the windows are on the screen: they overlap.
const ORIGINS: [(f64, f64); 2] = [(0.0, 0.0), (200.0, 100.0)];
/// Where the pointer goes: the first window, its menu, both windows, the
/// second window's menu, the second window, the empty desktop.
const SPOTS: [(f64, f64); 6] = [
    (10.0, 10.0),
    (40.0, 30.0),
    (400.0, 250.0),
    (250.0, 140.0),
    (600.0, 350.0),
    (1000.0, 900.0),
];

/// One thing the person, an app or the session does. The number names an
/// app.
#[derive(Clone, Copy, Debug)]
enum Step {
    Move((f64, f64)),
    Press,
    Release,
    Wheel,
    /// The app opens its menu, which takes the grab with the app's last
    /// press or asks for none.
    OpenMenu(usize, bool),
    CloseMenu(usize),
    /// The key; the app that hears it closes its menu.
    Escape,
    StartDrag(usize),
    DropSource(usize),
    Leave,
    Return,
    Pause,
    Resume,
    CloseWindow(usize),
    MoveWindow(usize, (f64, f64)),
}

/// What every sequence ends with: each is of use only if nothing is left
/// over from before.
const ENDING: [Step; 8] = [
    Step::Resume,
    Step::Return,
    Step::Wheel,
    Step::Press,
    Step::StartDrag(0),
    Step::StartDrag(1),
    Step::Wheel,
    Step::Release,
];

/// Numbers that are the same at each run (SplitMix64).
struct Seeded(u64);

impl Seeded {
    fn below(&mut self, end: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % end as u64) as usize
    }

    /// Weighed to what most often comes between two places.
    fn step(&mut self) -> Step {
        let app = self.below(2);
        match self.below(27) {
            0..=3 => Step::Move(SPOTS[self.below(SPOTS.len())]),
            4..=6 => Step::Press,
            7..=9 => Step::Release,
            10..=11 => Step::Wheel,
            12..=14 => Step::OpenMenu(app, self.below(4) > 0),
            15 => Step::CloseMenu(app),
            16 => Step::Escape,
            17..=18 => Step::StartDrag(app),
            19 => Step::DropSource(app),
            20..=21 => Step::Leave,
            22 => Step::Return,
            23 => Step::Pause,
            24 => Step::Resume,
            25 => Step::CloseWindow(app),
            _ => Step::MoveWindow(app, [(0.0, 0.0), (5.0, 5.0), (700.0, 0.0)][self.below(3)]),
        }
    }
}

struct App {
    client: TestClient,
    queue: EventQueue<TestClient>,
    window: WindowId,
    origin: (f64, f64),
    open: bool,
}

/// Two apps and the person's pointer, told to the Floor as Live does it:
/// the place under the pointer goes before every press, release and turn.
struct Desk {
    floor: Floor,
    apps: [App; 2],
    pointer: (f64, f64),
    /// The pointer is off the screen.
    away: bool,
    /// The window the Floor was last told the pointer is in.
    inside: bool,
}

impl Desk {
    fn new(tells_every_place: bool) -> Self {
        let floor = Floor::start();
        floor.ask(move |state| state.tells_every_place = tells_every_place);
        let apps = ORIGINS.map(|origin| {
            let (mut client, mut queue) = floor.client();
            until(&mut client, &mut queue, |c| c.frames_drawn > 0);
            queue.roundtrip(&mut client).expect("roundtrip");
            let window = loop {
                let told = floor.told.recv_timeout(Duration::from_secs(5));
                if let FromFloor::Opened { window, .. } = told.expect("opened") {
                    break window;
                }
            };
            App {
                client,
                queue,
                window,
                origin,
                open: true,
            }
        });
        Desk {
            floor,
            apps,
            pointer: SPOTS[0],
            away: false,
            inside: false,
        }
    }

    fn send(&self, message: ToFloor) {
        self.floor.messages.send(message).expect("sent");
    }

    /// The app under the pointer and the place in its window; the second
    /// window is above the first.
    fn under(&self) -> Option<(usize, (f64, f64))> {
        (0..2).rev().find_map(|index| {
            let app = &self.apps[index];
            let at = (self.pointer.0 - app.origin.0, self.pointer.1 - app.origin.1);
            let inside = (0.0..SIZE.0).contains(&at.0) && (0.0..SIZE.1).contains(&at.1);
            (!self.away && app.open && inside).then_some((index, at))
        })
    }

    /// Tell the Floor where the pointer is; the app it is over.
    fn point(&mut self) -> Option<usize> {
        let under = self.under();
        if let Some((index, (x, y))) = under {
            self.send(ToFloor::PointerMotion {
                window: self.apps[index].window,
                x,
                y,
                relative: None,
            });
        } else if self.inside {
            self.send(ToFloor::PointerLeave);
        }
        self.inside = under.is_some();
        under.map(|(index, _)| index)
    }

    fn press(&mut self) {
        let Some(index) = self.point() else {
            self.send(ToFloor::PressedOutside);
            return;
        };
        self.send(ToFloor::KeyboardFocus {
            window: self.apps[index].window,
            focused: true,
        });
        self.send(ToFloor::PointerButton {
            button: LEFT,
            pressed: true,
        });
    }

    fn escape(&mut self) {
        let before = [0, 1].map(|index| self.apps[index].client.keys.len());
        for pressed in [true, false] {
            self.send(ToFloor::Key {
                code: ESCAPE,
                pressed,
                mods: Mods::default(),
            });
        }
        self.settle();
        for (app, before) in self.apps.iter_mut().zip(before) {
            if app.client.keys.len() > before {
                app.client.destroy_popup();
            }
        }
    }

    fn take(&mut self, step: Step) {
        match step {
            Step::Move(to) => {
                self.pointer = to;
                self.away = false;
                self.point();
            }
            Step::Press => self.press(),
            Step::Release => {
                self.point();
                self.send(ToFloor::PointerButton {
                    button: LEFT,
                    pressed: false,
                });
            }
            Step::Wheel => {
                if self.point().is_some() {
                    self.send(ToFloor::PointerAxis {
                        x: 0.0,
                        y: 15.0,
                        steps: Some((0, 120)),
                    });
                }
            }
            Step::OpenMenu(index, grabs) => self.apps[index].open_menu(grabs),
            Step::CloseMenu(index) => self.apps[index].client.destroy_popup(),
            Step::Escape => self.escape(),
            Step::StartDrag(index) => self.apps[index].start_drag(),
            Step::DropSource(index) => self.apps[index].client.destroy_drag_source(),
            Step::Leave | Step::Return => {
                self.away = matches!(step, Step::Leave);
                self.point();
            }
            Step::Pause => self.send(ToFloor::Pause),
            Step::Resume => self.send(ToFloor::Resume),
            Step::CloseWindow(index) => self.apps[index].close(),
            Step::MoveWindow(index, to) => self.apps[index].origin = to,
        }
        self.settle();
    }

    /// Until the Floor has taken every message and the apps have answered
    /// it: an app whose menu was dismissed lets go of it, as toolkits do.
    fn settle(&mut self) {
        for _ in 0..3 {
            for app in &mut self.apps {
                app.queue.roundtrip(&mut app.client).expect("roundtrip");
                if std::mem::take(&mut app.client.popup_done) {
                    app.client.destroy_popup();
                }
            }
            for told in self.floor.told.try_iter() {
                if let FromFloor::Frame { window, frame } = told {
                    self.send(ToFloor::SurfaceFrameDone { window, frame });
                }
            }
        }
    }
}

impl App {
    fn open_menu(&mut self, grabs: bool) {
        if !self.open {
            return;
        }
        self.client.destroy_popup();
        let qh = self.queue.handle();
        let (size, offset) = ((80, 40), (30, 20));
        let menu = if grabs {
            let press = self.client.pointer_serial;
            self.client.create_grabbing_popup(&qh, size, offset, press)
        } else {
            self.client.create_popup(&qh, size, offset)
        };
        menu.expect("a menu");
    }

    fn start_drag(&mut self) {
        if self.open {
            let press = self.client.pointer_serial;
            let qh = self.queue.handle();
            assert!(self.client.start_drag(&qh, press, (2, 3)));
        }
    }

    fn close(&mut self) {
        if std::mem::take(&mut self.open) {
            self.client.destroy_popup();
            self.client.drop_role();
        }
    }
}

/// What each app was sent in `steps` and the ending, but for repeated
/// motions.
fn sent(steps: &[Step], tells_every_place: bool) -> [Vec<Heard>; 2] {
    let mut desk = Desk::new(tells_every_place);
    for step in steps.iter().chain(&ENDING) {
        desk.take(*step);
    }
    desk.apps
        .each_ref()
        .map(|app| Heard::without_repeats(&app.client.heard))
}

fn differs(steps: &[Step]) -> bool {
    sent(steps, true) != sent(steps, false)
}

/// `steps` without those the difference does not need.
fn shortest(mut steps: Vec<Step>) -> Vec<Step> {
    let mut at = 0;
    while at < steps.len() {
        let mut fewer = steps.clone();
        fewer.remove(at);
        if differs(&fewer) {
            steps = fewer;
            at = 0;
        } else {
            at += 1;
        }
    }
    steps
}

/// The steps of `seed`, if they make a difference: the fewest that do, and
/// what the apps were sent each way.
fn difference(seed: u64) -> Option<String> {
    let mut seeded = Seeded(seed);
    let steps: Vec<Step> = (0..10).map(|_| seeded.step()).collect();
    differs(&steps).then(|| {
        let steps = shortest(steps);
        let (every, rule) = (sent(&steps, true), sent(&steps, false));
        format!("seed {seed}: {steps:?}\n  every place: {every:?}\n  the rule:    {rule:?}")
    })
}

/// N162 (A47): whatever the person and the apps do, an app gets the same
/// buttons, wheel, keys, enters, leaves and drags, at the same places,
/// whether every place is told or only those that are new.
/// `POINTER_SEQUENCES` asks for more sequences than the gate runs.
#[test]
fn n162_a_place_held_back_changes_nothing_but_the_repeated_motion() {
    const THREADS: u64 = 4;
    let sequences: u64 = std::env::var("POINTER_SEQUENCES")
        .ok()
        .and_then(|count| count.parse().ok())
        .unwrap_or(400);
    let found: Vec<String> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..THREADS)
            .map(|first| {
                let seeds = (first..sequences).step_by(THREADS as usize);
                scope.spawn(|| seeds.filter_map(difference).collect::<Vec<_>>())
            })
            .collect();
        threads
            .into_iter()
            .flat_map(|thread| thread.join().expect("the sequences ran"))
            .collect()
    });
    assert!(
        found.is_empty(),
        "{} of {sequences} sequences differ:\n{}",
        found.len(),
        found.join("\n")
    );
}
