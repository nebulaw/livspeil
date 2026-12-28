// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The service's thread and its connection to the session bus, which it makes
//! again when it ends. What is done on it is in `bus.rs`.

use std::io;
use std::thread;
use std::time::{Duration, Instant};

use async_io::Timer;
use futures_lite::future;
use zbus::fdo::DBusProxy;
use zbus::names::UniqueName;
use zbus::{Connection, connection};

use crate::bus::{ANSWERS, Ended, serve};
use crate::ends::{AppMenus, Server, pair};
use crate::service::{Effect, Happened, Service};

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

/// Serve on `bus` until nobody asks any more. The connection may end before
/// that: any program on the bus can cut this one off (RUSTSEC-2026-0724).
/// There is another then, and what is known of the apps still holds, as they
/// are on the bus all the while.
async fn connect(bus: Bus, server: Server) -> zbus::Result<()> {
    let mut service = Service::default();
    let mut tries = Tries::default();
    let mut connection = open(&bus).await?;
    loop {
        let since = Instant::now();
        // This thread does all the work of the connection.
        let served = serve(&connection, &server, &mut service);
        let ended = future::or(served, work(&connection)).await;
        match ended {
            Ok(Ended::NobodyAsks) => return Ok(()),
            Ok(Ended::CutOff) => tracing::warn!("apps' menus: cut off the bus, connecting again"),
            Err(error) => tracing::warn!(%error, "apps' menus: connecting to the bus again"),
        }
        tries.lasted(since.elapsed());
        let old = connection.unique_name().cloned();
        close(connection).await;
        connection = loop {
            if !wait(&server, &mut service, tries.next()).await {
                return Ok(());
            }
            match open(&bus).await {
                Ok(connection) => break connection,
                Err(error) => tracing::debug!(%error, "there is no bus"),
            }
        };
        if let Some(old) = old {
            future::or(gone(&connection, &old), work(&connection)).await;
        }
    }
}

/// How long to wait before the next try: longer each time, so that a program
/// that cuts the service off again and again does not keep it busy.
#[derive(Debug, Default)]
struct Tries(u32);

impl Tries {
    const FIRST: Duration = Duration::from_millis(100);
    const LONGEST: Duration = Duration::from_secs(30);
    /// A connection that lasted this long was a good one.
    const GOOD: Duration = Duration::from_secs(60);

    fn lasted(&mut self, time: Duration) {
        if time >= Self::GOOD {
            self.0 = 0;
        }
    }

    fn next(&mut self) -> Duration {
        let wait = Self::FIRST.saturating_mul(2_u32.saturating_pow(self.0));
        self.0 = self.0.saturating_add(1);
        wait.min(Self::LONGEST)
    }
}

async fn open(bus: &Bus) -> zbus::Result<Connection> {
    let builder = match bus {
        Bus::Session => connection::Builder::session()?,
        Bus::At(address) => connection::Builder::address(address.as_str())?,
    };
    let builder = builder.method_timeout(ANSWERS).internal_executor(false);
    let late = async {
        Timer::after(ANSWERS).await;
        Err(io::Error::from(io::ErrorKind::TimedOut).into())
    };
    future::or(builder.build(), late).await
}

/// Do the work of the connection, for as long as this runs.
async fn work<T>(connection: &Connection) -> T {
    loop {
        connection.executor().tick().await;
    }
}

/// End the connection and everything that waits for it: what waits has it too,
/// and would keep it.
async fn close(connection: Connection) {
    let executor = connection.executor().clone();
    let _ = connection.clone().close().await;
    let work = async {
        loop {
            executor.tick().await;
        }
    };
    let ended = async {
        connection.graceful_shutdown().await;
        true
    };
    let late = async {
        Timer::after(ANSWERS).await;
        false
    };
    if !future::or(future::or(ended, work), late).await {
        tracing::warn!("apps' menus: something holds the old connection");
    }
}

/// Wait for a while without a bus, and remember what is asked meanwhile.
/// Whether somebody still asks.
async fn wait(server: &Server, service: &mut Service, time: Duration) -> bool {
    let until = Instant::now() + time;
    loop {
        let asked = async { Some(server.commands.recv().await) };
        let over = async {
            Timer::at(until).await;
            None
        };
        match future::or(over, asked).await {
            None => return true,
            Some(Err(_)) => return false,
            Some(Ok(command)) => {
                for effect in service.step(Happened::Asked(command)) {
                    // The rest is done once there is a bus.
                    if let Effect::Tell(menus) = effect {
                        server.tell(menus);
                    }
                }
            }
        }
    }
}

/// Wait until the bus has noticed that `old` is gone: until then it has the
/// registrar's name.
async fn gone(connection: &Connection, old: &UniqueName<'_>) {
    const LOOK: Duration = Duration::from_millis(20);
    let until = Instant::now() + ANSWERS;
    let Ok(bus) = DBusProxy::new(connection).await else {
        return;
    };
    while Instant::now() < until && bus.name_has_owner(old.clone().into()).await == Ok(true) {
        Timer::after(LOOK).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tries_get_rarer_until_a_connection_lasts() {
        let mut tries = Tries::default();
        let waits: Vec<Duration> = (0..40).map(|_| tries.next()).collect();
        assert_eq!(waits[0], Tries::FIRST);
        assert!(waits.windows(2).all(|w| w[1] >= w[0]));
        assert_eq!(waits[39], Tries::LONGEST);
        tries.lasted(Duration::from_secs(1));
        assert_eq!(tries.next(), Tries::LONGEST);
        tries.lasted(Tries::GOOD);
        assert_eq!(tries.next(), Tries::FIRST);
    }
}
