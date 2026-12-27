// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The service's thread and its place on the session bus. What is to be done
//! is decided in `service.rs`; here it is done.

use std::io;
use std::thread;
use std::time::Duration;

use async_channel::Sender;
use async_io::Timer;
use futures_lite::{StreamExt, future};
use zbus::fdo::{DBusProxy, RequestNameFlags};
use zbus::message::Header;
use zbus::names::BusName;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, Value};
use zbus::{Connection, Proxy, Task, connection};

use crate::address::Address;
use crate::ends::{AppMenus, Server, pair};
use crate::layout::{self, Node, PROPERTIES};
use crate::menu::{ItemId, Row};
use crate::service::{Done, Effect, Happened, NoAnswer, Service};

/// The registrar's name on the bus, its object and its interface.
const REGISTRAR: &str = "com.canonical.AppMenu.Registrar";
const REGISTRAR_PATH: &str = "/com/canonical/AppMenu/Registrar";
/// The interface of an app's menus.
const MENUS: &str = "com.canonical.dbusmenu";

/// How long an app has to answer.
const ANSWERS: Duration = Duration::from_secs(2);
/// How many things that happened may wait; who has more is held up.
const WAITING: usize = 64;

/// Which bus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bus {
    /// The one of the person's session.
    Session,
    /// The one at this address.
    At(String),
}

/// Start the service, on a thread that ends with the [`AppMenus`]. `wake` is
/// called there when there is something to [`AppMenus::hear`]. Without a bus
/// it says so in the log, and there are no menus.
///
/// # Errors
/// If there can be no thread.
pub fn start(bus: Bus, wake: impl Fn() + Send + Sync + 'static) -> io::Result<AppMenus> {
    let (menus, server) = pair(wake);
    thread::Builder::new()
        .name("app-menus".to_owned())
        .spawn(move || {
            if let Err(error) = async_io::block_on(connect(bus, server)) {
                tracing::warn!(%error, "apps' menus are not shown");
            }
        })?;
    Ok(menus)
}

/// Serve on `bus` until nobody asks any more.
async fn connect(bus: Bus, server: Server) -> zbus::Result<()> {
    let builder = match &bus {
        Bus::Session => connection::Builder::session()?,
        Bus::At(address) => connection::Builder::address(address.as_str())?,
    };
    // This thread does all the work of the connection.
    let connection = builder
        .method_timeout(ANSWERS)
        .internal_executor(false)
        .build()
        .await?;
    let work = async {
        loop {
            connection.executor().tick().await;
        }
    };
    future::or(serve(&connection, &server), work).await
}

async fn serve(connection: &Connection, server: &Server) -> zbus::Result<()> {
    let (happened, happens) = async_channel::bounded(WAITING);
    let bus = DBusProxy::new(connection).await?;
    // First who leaves, and then who comes.
    let _leaving = hear_leaving(connection, &bus, happened.clone()).await?;
    let registrar = RegistrarObject {
        happened: happened.clone(),
    };
    let objects = connection.object_server();
    objects.at(REGISTRAR_PATH, registrar).await?;
    let flags = RequestNameFlags::DoNotQueue.into();
    match connection.request_name_with_flags(REGISTRAR, flags).await {
        Ok(_) => tracing::info!("apps can register their menus"),
        Err(zbus::Error::NameTaken) => {
            tracing::warn!("another program is the registrar of menus: some apps show none");
        }
        Err(error) => return Err(error),
    }

    let mut hands = Hands {
        connection,
        bus,
        happened,
        listening: None,
        reading: None,
    };
    let mut service = Service::default();
    loop {
        let asked = async { server.commands.recv().await.ok().map(Happened::Asked) };
        let Some(what) = future::or(asked, async { happens.recv().await.ok() }).await else {
            return Ok(());
        };
        tracing::trace!(?what, "app menus");
        for effect in service.step(what) {
            hands.carry_out(effect, server).await;
        }
    }
}

/// Say when a program leaves the bus.
async fn hear_leaving(
    connection: &Connection,
    bus: &DBusProxy<'_>,
    happened: Sender<Happened>,
) -> zbus::Result<Task<()>> {
    // The third argument is the new owner of the name: nobody.
    let mut left = bus.receive_name_owner_changed_with_args(&[(2, "")]).await?;
    let hear = async move {
        while let Some(signal) = left.next().await {
            let Ok(args) = signal.args() else {
                continue;
            };
            if let BusName::Unique(name) = args.name() {
                let _ = happened.send(Happened::Left(name.to_string())).await;
            }
        }
    };
    Ok(connection.executor().spawn(hear, "leaving"))
}

/// What carries out the service's effects. A task that is dropped is given up.
struct Hands<'a> {
    connection: &'a Connection,
    bus: DBusProxy<'a>,
    happened: Sender<Happened>,
    listening: Option<Task<()>>,
    reading: Option<Task<()>>,
}

impl Hands<'_> {
    async fn carry_out(&mut self, effect: Effect, server: &Server) {
        let (connection, happened) = (self.connection.clone(), self.happened.clone());
        let executor = self.connection.executor();
        match effect {
            Effect::Tell(menus) => server.tell(menus),
            Effect::Say(id, address, done) => {
                // Sent in turn, and not waited for.
                if let Err(error) = say(&connection, id, &address, done).await {
                    tracing::debug!(%error, ?done, "an app was not told");
                }
            }
            Effect::FindProcess(owner) => {
                let bus = self.bus.inner().connection().clone();
                let find = async move {
                    let process = process_of(&bus, &owner).await;
                    let _ = happened.send(Happened::Process { owner, process }).await;
                };
                executor.spawn(find, "process").detach();
            }
            Effect::Listen(tree, address) => {
                (self.listening, self.reading) = (None, None);
                let listen = async move {
                    if let Err(error) = listen(&connection, tree, &address, &happened).await {
                        tracing::debug!(%error, "an app's menus are not heard");
                    }
                };
                self.listening = Some(executor.spawn(listen, "listen"));
            }
            Effect::Forget => (self.listening, self.reading) = (None, None),
            Effect::Read {
                read,
                tree,
                address,
                after,
            } => {
                let reads = async move {
                    if !after.is_zero() {
                        Timer::after(after).await;
                    }
                    let result = read_menus(&connection, tree, &address).await;
                    let result = result.map_err(|error| why(&error));
                    let _ = happened.send(Happened::Read { read, result }).await;
                };
                self.reading = Some(executor.spawn(reads, "read"));
            }
            Effect::Prepare(id, address) => {
                let prepare = async move {
                    let result = prepare(&connection, id, &address).await;
                    let result = result.map_err(|error| why(&error));
                    let _ = happened.send(Happened::Prepared { id, result }).await;
                };
                executor.spawn(prepare, "prepare").detach();
            }
        }
    }
}

async fn process_of(bus: &Connection, owner: &str) -> Option<u32> {
    let bus = DBusProxy::new(bus).await.ok()?;
    let owner = BusName::try_from(owner).ok()?;
    bus.get_connection_unix_process_id(owner).await.ok()
}

/// Hear of changes, for as long as this runs.
async fn listen(
    connection: &Connection,
    tree: u32,
    address: &Address,
    happened: &Sender<Happened>,
) -> zbus::Result<()> {
    let (service, path) = (address.service.clone(), address.path.clone());
    let menus = Proxy::new(connection, service, path, MENUS).await;
    let signals = match menus {
        Ok(menus) => menus.receive_all_signals().await,
        Err(error) => Err(error),
    };
    // Read also when they are not heard.
    let _ = happened.send(Happened::Listening(tree)).await;
    let mut signals = signals?;
    while let Some(signal) = signals.next().await {
        let header = signal.header();
        let name = header.member().map(|name| name.as_str());
        if let Some("LayoutUpdated" | "ItemsPropertiesUpdated") = name {
            let _ = happened.send(Happened::Changed(tree)).await;
        }
    }
    Ok(())
}

async fn read_menus(
    connection: &Connection,
    tree: u32,
    address: &Address,
) -> zbus::Result<Vec<Row>> {
    let (root, all) = (0_i32, -1_i32);
    let body = (root, all, PROPERTIES.as_slice());
    let to = Some(&address.service);
    let answer = connection
        .call_method(to, &address.path, Some(MENUS), "GetLayout", &body)
        .await?;
    let body = answer.body();
    let (_revision, root): (u32, Node<'_>) = body.deserialize()?;
    Ok(layout::read(tree, &root))
}

async fn prepare(connection: &Connection, id: ItemId, address: &Address) -> zbus::Result<()> {
    let to = Some(&address.service);
    connection
        .call_method(to, &address.path, Some(MENUS), "AboutToShow", &id.item)
        .await?;
    Ok(())
}

async fn say(
    connection: &Connection,
    id: ItemId,
    address: &Address,
    done: Done,
) -> zbus::Result<()> {
    let name = match done {
        Done::Opened => "opened",
        Done::Closed => "closed",
        Done::Clicked => "clicked",
    };
    // No data, and no time: the desktop's is not the app's.
    let body = (id.item, name, Value::I32(0), 0_u32);
    let message = zbus::Message::method_call(&address.path, "Event")?
        .with_flags(zbus::message::Flags::NoReplyExpected)?
        .destination(&address.service)?
        .interface(MENUS)?
        .build(&body)?;
    connection.send(&message).await
}

fn why(error: &zbus::Error) -> NoAnswer {
    match error {
        zbus::Error::InputOutput(e) if e.kind() == io::ErrorKind::TimedOut => NoAnswer::Silent,
        _ => NoAnswer::Refused,
    }
}

/// What apps talk to.
struct RegistrarObject {
    happened: Sender<Happened>,
}

// One call after the other, so that they are heard in turn.
#[zbus::interface(name = "com.canonical.AppMenu.Registrar", spawn = false)]
impl RegistrarObject {
    async fn register_window(
        &self,
        #[zbus(header)] header: Header<'_>,
        window_id: u32,
        menu_object_path: ObjectPath<'_>,
    ) {
        if let Some(owner) = header.sender() {
            let registered = Happened::Registered {
                owner: owner.to_string(),
                window: window_id,
                path: menu_object_path.to_string(),
            };
            let _ = self.happened.send(registered).await;
        }
    }

    async fn unregister_window(&self, #[zbus(header)] header: Header<'_>, window_id: u32) {
        if let Some(owner) = header.sender() {
            let unregistered = Happened::Unregistered {
                owner: owner.to_string(),
                window: window_id,
            };
            let _ = self.happened.send(unregistered).await;
        }
    }

    /// For another program that shows menus, which there is none of here.
    async fn get_menu_for_window(
        &self,
        window_id: u32,
    ) -> zbus::fdo::Result<(String, OwnedObjectPath)> {
        let _ = window_id;
        Err(zbus::fdo::Error::NotSupported(
            "menus are shown by the desktop".to_owned(),
        ))
    }
}
