// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The service on a bus of its own, with an app that behaves as the test
//! says. Skipped where there is no `dbus-daemon`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command as Program, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use livspeil_app_menus::{AppMenus, Bus, Command, Item, ItemId, Row, Rows, WindowMenus, start};
use livspeil_desk::MenuPlace;
use zbus::blocking::{Connection, connection};
use zbus::zvariant::{ObjectPath, OwnedValue, StructureBuilder, Value};

const REGISTRAR: &str = "com.canonical.AppMenu.Registrar";
const PATH: &str = "/com/canonical/menu/1";
/// How long something may take on a busy machine.
const SOON: Duration = Duration::from_secs(10);

/// A bus of the test's own.
struct Daemon {
    program: Child,
    address: String,
}

impl Daemon {
    fn new() -> Option<Daemon> {
        let program = Program::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .stdout(Stdio::piped())
            .spawn();
        let Ok(mut program) = program else {
            eprintln!("SKIPPING: there is no dbus-daemon");
            return None;
        };
        let mut address = String::new();
        let out = program.stdout.take().unwrap();
        BufReader::new(out).read_line(&mut address).unwrap();
        let address = address.trim().to_owned();
        Some(Daemon { program, address })
    }

    fn connect(&self) -> Connection {
        let bus = connection::Builder::address(self.address.as_str()).unwrap();
        bus.build().unwrap()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.program.kill();
        let _ = self.program.wait();
    }
}

/// The shell's side.
struct Shell {
    menus: AppMenus,
    woken: Receiver<()>,
}

impl Shell {
    fn new(daemon: &Daemon) -> Shell {
        let (wake, woken) = channel();
        let bus = Bus::At(daemon.address.clone());
        let menus = start(bus, move || {
            let _ = wake.send(());
        });
        let shell = Shell {
            menus: menus.unwrap(),
            woken,
        };
        // It is there once its name is.
        let bus = daemon.connect();
        let has = || {
            let answer = bus.call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "NameHasOwner",
                &REGISTRAR,
            );
            answer.unwrap().body().deserialize::<bool>().unwrap()
        };
        let since = Instant::now();
        while !has() {
            assert!(since.elapsed() < SOON, "no registrar");
            std::thread::sleep(Duration::from_millis(5));
        }
        shell
    }

    fn show(&self, window: u64, place: MenuPlace) {
        self.menus.ask(Command::Show(Some((window, place))));
    }

    /// The menus as soon as they are `wanted`.
    fn hears(&self, wanted: impl Fn(&[Row]) -> bool) -> WindowMenus {
        let since = Instant::now();
        let mut last = None;
        loop {
            match self
                .woken
                .recv_timeout(SOON.saturating_sub(since.elapsed()))
            {
                Ok(()) => {}
                Err(RecvTimeoutError::Timeout) => panic!("only heard {last:?}"),
                Err(RecvTimeoutError::Disconnected) => panic!("the service is gone"),
            }
            if let Some(menus) = self.menus.hear() {
                if wanted(&menus.menus) {
                    return menus;
                }
                last = Some(menus);
            }
        }
    }
}

/// An app with a File menu that it fills as it is opened, as Electron does.
#[derive(Clone, Default)]
struct App {
    heard: Arc<Mutex<Vec<String>>>,
    /// It takes this long for everything.
    slow: Duration,
}

type Node = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);

fn node(item: i32, label: &str, submenu: bool, children: Vec<Value<'_>>) -> OwnedValue {
    let mut properties = HashMap::from([("label", Value::from(label))]);
    if submenu {
        properties.insert("children-display", "submenu".into());
    }
    let node = StructureBuilder::new()
        .add_field(item)
        .add_field(properties)
        .add_field(children)
        .build()
        .unwrap();
    Value::Structure(node).try_into().unwrap()
}

impl App {
    fn hears(&self, what: String) {
        std::thread::sleep(self.slow);
        self.heard.lock().unwrap().push(what);
    }

    fn heard(&self) -> Vec<String> {
        self.heard.lock().unwrap().clone()
    }
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl App {
    fn get_layout(&self, _parent: i32, _depth: i32, _names: Vec<String>) -> (u32, Node) {
        std::thread::sleep(self.slow);
        let filled = self.heard().iter().any(|h| h == "about 1");
        let new = node(2, "_New", false, vec![]);
        let rows = if filled { vec![new.into()] } else { vec![] };
        let file = node(1, "_File", true, rows);
        (1, (0, HashMap::new(), vec![file]))
    }

    fn about_to_show(&self, item: i32) -> bool {
        self.hears(format!("about {item}"));
        false
    }

    fn event(&self, item: i32, what: &str, _data: Value<'_>, _time: u32) {
        self.hears(format!("{what} {item}"));
    }
}

/// The app on the bus; it leaves with what is given.
fn offer(daemon: &Daemon, app: &App) -> Connection {
    let bus = daemon.connect();
    bus.object_server().at(PATH, app.clone()).unwrap();
    bus
}

fn register(app: &Connection, window: u32, path: &str) {
    let path = ObjectPath::try_from(path).unwrap();
    app.call_method(
        Some(REGISTRAR),
        "/com/canonical/AppMenu/Registrar",
        Some(REGISTRAR),
        "RegisterWindow",
        &(window, path),
    )
    .unwrap();
}

fn address_of(app: &Connection) -> MenuPlace {
    MenuPlace::Address {
        service: app.unique_name().unwrap().to_string(),
        path: PATH.to_owned(),
    }
}

/// The first menu, and what is in it.
fn first(menus: &[Row]) -> Option<(ItemId, &Rows)> {
    match menus.first()? {
        Row::Submenu { id, rows, .. } => Some((*id, rows)),
        _ => None,
    }
}

/// From the first look to the click, for an app that registers itself.
#[test]
fn an_item_is_chosen_in_an_app_that_registered() {
    let Some(daemon) = Daemon::new() else { return };
    let shell = Shell::new(&daemon);
    let app = App::default();
    let bus = offer(&daemon, &app);
    shell.show(1, MenuPlace::Process(std::process::id()));
    shell.hears(<[Row]>::is_empty);
    register(&bus, 1, PATH);
    let menus = shell.hears(|m| !m.is_empty());
    assert_eq!(menus.window, 1);
    let (file, rows) = first(&menus.menus).unwrap();
    assert_eq!(rows, &Rows::Waiting);

    shell.menus.ask(Command::Open(file));
    let full = |m: &[Row]| matches!(first(m), Some((_, Rows::Known(rows))) if rows.len() == 1);
    let menus = shell.hears(full);
    let Some((_, Rows::Known(rows))) = first(&menus.menus) else {
        unreachable!()
    };
    let Row::Item(Item { id, label, .. }) = &rows[0] else {
        panic!("{rows:?}");
    };
    assert_eq!(label, "New");
    shell.menus.ask(Command::Close(file));
    shell.menus.ask(Command::Choose(*id));
    let since = Instant::now();
    while app.heard().len() < 4 {
        assert!(since.elapsed() < SOON, "only {:?}", app.heard());
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut heard = app.heard();
    // The app's own library may take calls that come at once in any order.
    heard[2..].sort();
    assert_eq!(heard, ["about 1", "opened 1", "clicked 2", "closed 1"]);

    // It quits, and there are none.
    bus.close().unwrap();
    shell.hears(<[Row]>::is_empty);
}

/// A signal is enough to be read again, and an address needs no registrar.
#[test]
fn a_change_is_seen() {
    let Some(daemon) = Daemon::new() else { return };
    let shell = Shell::new(&daemon);
    let app = App::default();
    let bus = offer(&daemon, &app);
    shell.show(1, address_of(&bus));
    shell.hears(|m| matches!(first(m), Some((_, Rows::Waiting))));
    app.hears("about 1".to_owned());
    let to = None::<&str>;
    bus.emit_signal(
        to,
        PATH,
        "com.canonical.dbusmenu",
        "LayoutUpdated",
        &(2_u32, 0_i32),
    )
    .unwrap();
    shell.hears(|m| matches!(first(m), Some((_, Rows::Known(_)))));
}

/// An app that hangs has the menus it had, and others are not held up by it.
#[test]
fn an_app_that_hangs_holds_up_nobody() {
    let Some(daemon) = Daemon::new() else { return };
    let shell = Shell::new(&daemon);
    let hangs = App {
        slow: Duration::from_secs(60),
        ..App::default()
    };
    let (hung, app) = (offer(&daemon, &hangs), offer(&daemon, &App::default()));
    shell.show(1, address_of(&hung));
    std::thread::sleep(Duration::from_millis(100));
    let since = Instant::now();
    shell.show(2, address_of(&app));
    let menus = shell.hears(|m| !m.is_empty());
    assert_eq!(menus.window, 2);
    assert!(since.elapsed() < Duration::from_secs(1), "it waited");
    // Its process hangs with the test's; it is not waited for.
    std::mem::forget(hung);
}

/// Another desktop's registrar is left alone, and windows that say where their
/// menus are have them all the same.
#[test]
fn another_registrar_is_left_alone() {
    let Some(daemon) = Daemon::new() else { return };
    let other = daemon.connect();
    other.request_name(REGISTRAR).unwrap();
    let shell = Shell::new(&daemon);
    let bus = offer(&daemon, &App::default());
    shell.show(1, address_of(&bus));
    shell.hears(|m| !m.is_empty());
    assert!(other.release_name(REGISTRAR).unwrap(), "it was taken");
}

/// The desktop ends while the service runs.
#[test]
fn the_service_ends_with_the_shell() {
    let Some(daemon) = Daemon::new() else { return };
    let shell = Shell::new(&daemon);
    let Shell { menus, woken } = shell;
    drop(menus);
    assert_eq!(
        woken.recv_timeout(SOON),
        Err(RecvTimeoutError::Disconnected),
        "its thread is still there"
    );
}

/// Send the service a message with a flag that nobody knows, as any program
/// may. zbus 5 reads no more of a connection after that (RUSTSEC-2026-0724).
fn cut_off(daemon: &Daemon) {
    let before = owner(daemon);
    let path = daemon.address.strip_prefix("unix:path=").unwrap();
    let mut bus = UnixStream::connect(path.split(',').next().unwrap()).unwrap();
    let user = std::fs::metadata("/proc/self").unwrap().uid().to_string();
    let user: String = user.bytes().map(|b| format!("{b:02x}")).collect();
    write!(bus, "\0AUTH EXTERNAL {user}\r\n").unwrap();
    let mut said = String::new();
    BufReader::new(&bus).read_line(&mut said).unwrap();
    assert!(said.starts_with("OK"), "{said}");
    bus.write_all(b"BEGIN\r\n").unwrap();
    let call = |to: &str, path: &str, name: &str| {
        let call = zbus::Message::method_call(path, name).unwrap();
        let call = call.destination(to).unwrap().interface(to).unwrap();
        call.build(&()).unwrap().data().to_vec()
    };
    let hello = call("org.freedesktop.DBus", "/org/freedesktop/DBus", "Hello");
    bus.write_all(&hello).unwrap();
    let mut odd = call(REGISTRAR, "/com/canonical/AppMenu/Registrar", "Odd");
    odd[2] |= 0x40;
    bus.write_all(&odd).unwrap();
    let since = Instant::now();
    loop {
        let now = owner(daemon);
        if now.is_some() && now != before {
            return;
        }
        assert!(since.elapsed() < SOON, "it is not back");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Who is the registrar.
fn owner(daemon: &Daemon) -> Option<String> {
    let bus = daemon.connect();
    let answer = bus.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "GetNameOwner",
        &REGISTRAR,
    );
    answer.ok()?.body().deserialize().ok()
}

/// Another program can cut the service off the bus. It comes back, and knows
/// the apps that are there: they need not register again.
#[test]
fn cut_off_it_comes_back() {
    let Some(daemon) = Daemon::new() else { return };
    let shell = Shell::new(&daemon);
    let app = App::default();
    let bus = offer(&daemon, &app);
    register(&bus, 1, PATH);
    shell.show(1, MenuPlace::Process(std::process::id()));
    shell.hears(|m| matches!(first(m), Some((_, Rows::Waiting))));
    for _ in 0..2 {
        cut_off(&daemon);
    }
    let menus = shell.hears(|m| !m.is_empty());
    let (file, _) = first(&menus.menus).unwrap();
    shell.menus.ask(Command::Open(file));
    shell.hears(|m| matches!(first(m), Some((_, Rows::Known(rows))) if rows.len() == 1));
    // It quits, which is heard too.
    bus.close().unwrap();
    shell.hears(<[Row]>::is_empty);
}

/// The bus is gone: the service waits for another, and ends with the shell.
#[test]
fn it_ends_with_the_shell_without_a_bus_too() {
    let Some(daemon) = Daemon::new() else { return };
    let Shell { menus, woken } = Shell::new(&daemon);
    drop(daemon);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(woken.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty));
    drop(menus);
    assert_eq!(
        woken.recv_timeout(SOON),
        Err(RecvTimeoutError::Disconnected)
    );
}
