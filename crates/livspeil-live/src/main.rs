// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `livspeil-live`: Live Mode in a window (`specs/desk.md`).
//! Augmented (the default): one empty window to begin with; mod+Enter opens
//! more. Nested (`--nested`, Linux): real Wayland clients on Live's own
//! socket, served by the Floor; the launcher (mod+Space) starts apps there.
//! Augmented, the launcher lists apps and starts none.

use std::cell::RefCell;
use std::process::ExitCode;
use std::rc::Rc;

use livspeil_apps::{Catalog, Installed};
use livspeil_desk::{Launch, Rect};
use livspeil_live::config::{ConfigFiles, settings_changed};
use livspeil_live::releases::{Offers, ReleaseMonitor, Restart};
use livspeil_live::{Blank, HostMode, Live, load_rules, mount_for_mode, rules_path};
use livspeil_shell::{Kept, Recents, kept_path, recents_path};
use livspeil_ui_core::App;
use livspeil_ui_host_winit::frame_stats::default_log_path;
use livspeil_ui_host_winit::{
    HostOptions, HudOptions, PaintRenderer, SurfaceOptions, Titlebar, run,
};
use livspeil_ui_paint::{FontSystem, PaintBridge};

use livspeil_ui_widgets::Env;

const SIZE: (f32, f32) = (1280.0, 800.0);

const HELP: &str = "\
livspeil-live: Live Mode, the desktop, in a window

USAGE:
    livspeil-live [INTERNAL OPTIONS]

OPTIONS:
    --nested        Serve real Wayland clients on a socket of Live's own
                    (Linux); prints WAYLAND_DISPLAY=wayland-N
    --session       Be the desktop: take the Linux seat, its screen and
                    input devices (from a text console); Super+Shift+Q
                    leaves
    --scale S       With --session: draw at scale S (0.5 to 4) or
                    \"auto\" (from the monitor's size, the default); wins
                    over scale in ~/.config/livspeil/desk/seat.toml
    --spawn CMD     With --nested or --session: start CMD (through sh
                    -c) as a client; may be given more than once
    --app-menus     With --nested: show the menus of apps in the menubar.
                    Apps then give them to this desktop and not to the one
                    around it, so use a bus of its own (dbus-run-session)
    -h, --help      Print this and exit

EXAMPLES:
    livspeil try --demo
    livspeil try alacritty
    livspeil wake --scale 1.5 --spawn alacritty

ENVIRONMENT:
    LIVSPEIL_HUD=1  Start with the frame HUD shown (F3 toggles, F4 logs)
";

/// What the command line asks for.
#[derive(Debug, Default, PartialEq)]
struct Args {
    nested: bool,
    session: bool,
    /// Whether a nested desktop shows the menus of its apps.
    app_menus: bool,
    /// `--scale`: set (`Some(Some(s))`), automatic (`Some(None)`), or
    /// not given.
    scale: Option<Option<f32>>,
    spawn: Vec<String>,
}

/// Read the options; `Err` is the message for a mistake.
fn parse(args: impl IntoIterator<Item = String>) -> Result<Option<Args>, String> {
    let mut out = Args::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "--nested" => out.nested = true,
            "--session" => out.session = true,
            "--app-menus" => out.app_menus = true,
            "--scale" => match args.next() {
                Some(value) => out.scale = Some(livspeil_live::seat::parse_scale(&value)?),
                None => return Err("--scale needs a value".to_owned()),
            },
            "--spawn" => match args.next() {
                Some(cmd) if !cmd.trim().is_empty() => out.spawn.push(cmd),
                _ => return Err("--spawn needs a command".to_owned()),
            },
            _ => return Err(format!("unknown option '{arg}'")),
        }
    }
    if !out.spawn.is_empty() && !out.nested && !out.session {
        return Err("--spawn needs --nested or --session".to_owned());
    }
    if out.scale.is_some() && !out.session {
        return Err("--scale needs --session (a window follows its desktop's scale)".to_owned());
    }
    if out.app_menus && !out.nested {
        return Err("--app-menus needs --nested (a session always shows them)".to_owned());
    }
    if out.nested && out.session {
        return Err("--nested and --session are mutually exclusive".to_owned());
    }
    Ok(Some(out))
}

fn main() -> ExitCode {
    // Options are checked before anything opens: an unknown one stops
    // here rather than starting a desktop the caller did not ask for.
    let args = match parse(std::env::args().skip(1)) {
        Ok(Some(args)) => args,
        Ok(None) => {
            print!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("livspeil-live: {e}\n");
            eprint!("{HELP}");
            return ExitCode::from(2);
        }
    };
    let session_log = log(args.session);
    // The session holds descriptors for every app it serves (A75); the
    // programs it starts get the old limit back.
    #[cfg(target_os = "linux")]
    livspeil_floor::open_files::raise_limit();
    if args.nested && !cfg!(target_os = "linux") {
        tracing::error!("--nested needs Linux (it serves Wayland clients)");
        return ExitCode::from(2);
    }
    if args.session && !cfg!(target_os = "linux") {
        tracing::error!("--session needs Linux (it takes the seat and DRM output)");
        return ExitCode::from(2);
    }
    let mut app = App::new();
    let renderer = PaintRenderer::for_theme(PaintBridge::new(FontSystem::new()), app.theme());
    renderer.install_measurer(&mut app);
    let env = Env::new(&mut app, livspeil_ui_text::FontSystem::new());

    // On macOS the content goes under the native titlebar, whose buttons
    // stay at the top left: the desktop keeps that strip free.
    let inset = if cfg!(target_os = "macos") {
        Titlebar::MACOS_INSET
    } else {
        0.0
    };
    let mut live = Live::new(Rect::new(0.0, inset, SIZE.0, SIZE.1 - inset));
    // The rules apply from the first window on; later edits are watched.
    if let Some(path) = rules_path() {
        load_rules(&mut live, &path);
    }
    // Each app's windows open where they last floated (as the rules say).
    if let Some(path) = livspeil_live::live::places_path(|k| std::env::var(k).ok()) {
        live.keep_places(path);
    }
    // Settings is built in, in every host; it opens on the pane seen last.
    let settings_state = livspeil_state_file::state_path(
        |k| std::env::var(k).ok(),
        livspeil_live::settings::STATE_FILE,
    );
    live.add_builtin(livspeil_live::settings::builtin(
        livspeil_live::settings_store::SettingsStore::new(ConfigFiles::from_env()),
        settings_state,
    ));
    // Nested, the desktop starts empty: its windows are the clients'.
    if !args.nested
        && !args.session
        && let Err(e) = live.launch(Launch::User, Box::new(Blank::new("Window 1")))
    {
        tracing::error!(error = %e, "could not launch initial window");
    }
    let mode = if args.session {
        HostMode::Session
    } else if args.nested {
        HostMode::Nested
    } else {
        HostMode::Augmented
    };
    let mounted = mount_for_mode(&mut app, &env, live, inset, mode);
    // The installed apps, and the ones opened last (a missing or bad recents
    // file is no recents).
    mounted.set_apps(&mut app, Catalog::read(Installed::from_env()));
    if let Some(path) = recents_path(|k| std::env::var(k).ok()) {
        mounted.shell.set_recents(&app, Recents::load(path));
    }
    if let Some(path) = kept_path(|k| std::env::var(k).ok()) {
        mounted.shell.set_kept(&mut app, Kept::load(path));
    }

    // Run from an installed release, Live offers newer ones (D93); from
    // the development tree it is no release and offers nothing.
    let monitor = std::env::current_exe()
        .ok()
        .and_then(|exe| ReleaseMonitor::for_executable(&exe));
    match &monitor {
        Some(m) => tracing::info!(release = %m.running().id, "running release"),
        None => tracing::info!("running development tree (not a release)"),
    }

    #[cfg(target_os = "linux")]
    if args.session {
        let (releases, restart) = monitor
            .map(|m| Offers::for_session(m, mounted.toasts, mounted.live))
            .unzip();
        if let Some(releases) = &releases {
            releases.check(&mut app);
        }
        // `seat.toml` is read by the session as it runs (D100): a mistake
        // in it shows a notice over the defaults, never a refused session.
        let settings = livspeil_live::session_host::Settings {
            files: ConfigFiles::from_env(),
            scale: args.scale,
            releases,
        };
        // The loop looks at it at least twice a second.
        livspeil_live::stop::listen(|| {});
        let ended = livspeil_live::session_host::run(
            app,
            renderer,
            SIZE,
            mounted,
            &args.spawn,
            settings,
            livspeil_live::session_host::Output::Seat,
        );
        // The seat is free and the apps are gone: the new release may start.
        if ended.is_ok() && restart.is_some_and(|wanted| wanted.get()) {
            tracing::info!("session ended to start the current release");
            restart_into_current();
            return ExitCode::FAILURE;
        }
        let code = match &ended {
            Ok(()) => {
                tracing::info!("session ended");
                ExitCode::SUCCESS
            }
            Err(e) => {
                tracing::error!(error = %e, "session ended with an error");
                ExitCode::FAILURE
            }
        };
        // The console saw nothing since the start: it hears how it ended
        // and where the log is.
        if let Some(path) = &session_log {
            match &ended {
                Ok(()) => println!("livspeil: session ended; log: {}", path.display()),
                Err(e) => println!("livspeil: session ended: {e}; log: {}", path.display()),
            }
        }
        return code;
    }
    // Only a session has a log of its own, and only Linux runs one.
    #[cfg(not(target_os = "linux"))]
    let _ = session_log;

    // Frame times on the real GPU: F3 shows them, F4 writes the log;
    // `LIVSPEIL_HUD=1` starts with them shown.
    let hud_visible =
        std::env::var("LIVSPEIL_HUD").is_ok_and(|v| !matches!(v.as_str(), "" | "0" | "false"));
    let log_path = default_log_path("live-frames.log");
    if let Some(p) = &log_path {
        tracing::info!(path = %p.display(), "frame log enabled (F3 HUD, F4 dump)");
    }
    let mut options = HostOptions::default()
        .title("Livspeil")
        .size(f64::from(SIZE.0), f64::from(SIZE.1))
        .titlebar(Titlebar::Hidden)
        .frame_hud(HudOptions {
            visible: hud_visible,
            log_path,
            ..HudOptions::default()
        });
    options.surface = SurfaceOptions::default().with_env(|k| std::env::var(k).ok());
    let programs: Rc<EndPrograms> = Rc::default();
    let releases = monitor.map(|m| {
        let programs = programs.clone();
        // This process becomes the new Live: nothing of this one is dropped.
        let restart: Restart = Rc::new(move |_app| {
            programs.borrow().iter().for_each(|end| end());
            restart_into_current();
        });
        Offers::new(m, mounted.toasts, args.nested, restart)
    });
    if let Some(releases) = &releases {
        releases.check(&mut app);
    }
    // Every settings file applies as it is saved (D100), and releases
    // installed meanwhile are noticed.
    let mut watcher = ConfigFiles::from_env().watcher();
    if let Some(releases) = &releases {
        releases.watch(&mut watcher);
    }
    let live = mounted.live;
    options = options.config(watcher).on_config(move |app, event| {
        settings_changed(app, live, event);
        if let Some(releases) = &releases {
            releases.file_changed(app, event);
        }
    });
    #[cfg(target_os = "linux")]
    if args.nested {
        return match nested(&mut app, mounted, &args, options, &programs) {
            Ok(options) => finish(run(app, renderer, options)),
            Err(e) => {
                tracing::error!(error = %e, "nested mode ended with an error");
                ExitCode::FAILURE
            }
        };
    }
    let options = with_sample_menus(&mut app, &mounted, options);
    finish(run(app, renderer, options))
}

/// Give the sample windows menus, from a thread as a service would.
fn with_sample_menus(
    app: &mut App,
    mounted: &livspeil_live::Mounted,
    options: HostOptions,
) -> HostOptions {
    let waker = livspeil_ui_host_winit::Waker::new();
    let wake = waker.clone();
    let (menus, server) = livspeil_app_menus::pair(move || wake.wake());
    let serve = move || livspeil_live::sample_menus::Sample::default().serve(&server);
    let thread = std::thread::Builder::new().name("sample-menus".to_owned());
    if let Err(error) = thread.spawn(serve) {
        tracing::warn!(%error, "the sample windows have no menus");
        return options;
    }
    let shell = mounted.shell;
    shell.set_app_menus(app, menus);
    options.on_wake(&waker, move |app| shell.hear_app_menus(app))
}

/// How the programs of a nested desktop are ended, once it has any.
type EndPrograms = RefCell<Option<Box<dyn Fn()>>>;

/// Restart Live into the current release with the same arguments: the
/// process becomes the current release's `livspeil-live` (exec). It returns
/// only when that failed, which the log says.
fn restart_into_current() {
    let Some(live) = std::env::current_exe()
        .ok()
        .and_then(|exe| ReleaseMonitor::for_executable(&exe))
        .map(|m| m.current_live())
    else {
        tracing::error!("cannot restart: this program's release is not installed any more");
        return;
    };
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // The new Live raises the open-files limit again; it starts
        // from the one this process was given.
        #[cfg(target_os = "linux")]
        let command = livspeil_floor::open_files::program_command(&live);
        #[cfg(not(target_os = "linux"))]
        let command = Ok::<_, std::io::Error>(std::process::Command::new(&live));
        let err = match command {
            Ok(mut command) => command.args(std::env::args_os().skip(1)).exec(),
            Err(e) => e,
        };
        tracing::error!(path = %live.display(), error = %err, "cannot restart into release");
    }
    #[cfg(not(unix))]
    tracing::warn!(path = %live.display(), "restart into release by hand");
}

/// The exit code for how the host ended.
fn finish(result: Result<(), livspeil_ui_host_winit::HostError>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = %e, "Live host ended with an error");
            ExitCode::FAILURE
        }
    }
}

/// The session log's filter when `RUST_LOG` says none. Smithay says every
/// udev event at `info`, and the seat's udev source (the monitor, A74) hears
/// every connector change: those lines go only at `warn`.
const SESSION_LOG: &str = "info,smithay::backend::udev=warn";

/// Configure the process log on stderr, as `RUST_LOG` says, else warnings
/// (and, on the session, what the seat, screen and devices are doing).
/// A session writes a numbered, dated log file of its own (see
/// [`livspeil_log`]): its stderr goes there, with the output
/// of the apps it starts, and the log starts with what ran. Panics are
/// logged too, so a crash's place and backtrace are in the log. Returns the
/// session log's path.
fn log(session: bool) -> Option<std::path::PathBuf> {
    use tracing_subscriber::layer::SubscriberExt as _;
    use tracing_subscriber::util::SubscriberInitExt as _;
    use tracing_subscriber::{EnvFilter, Layer as _};
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(if session { SESSION_LOG } else { "warn" }));
    let captured = session.then(capture_session_log);
    // The log goes to stderr as `RUST_LOG` says, and its recent lines to
    // the ring the Debug mode's Log tab shows (with its own filter).
    let ring = livspeil_live::log_ring::LogRing::new();
    let _ = tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_ansi(false)
                .with_filter(filter),
        )
        .with(ring.layer())
        .try_init();
    livspeil_log::log_panics();
    match captured? {
        Ok((path, number)) => {
            tracing::info!(
                session = number,
                path = %path.display(),
                version = env!("CARGO_PKG_VERSION"),
                commit = env!("LIVSPEIL_BUILD_COMMIT"),
                pid = std::process::id(),
                args = ?std::env::args().skip(1).collect::<Vec<_>>(),
                "session log started"
            );
            Some(path)
        }
        Err(e) => {
            tracing::warn!(error = %e, "no session log file; logging to the console only");
            None
        }
    }
}

/// Create this session's log file and send stderr to it, telling the
/// console where; its path and the session's number.
fn capture_session_log() -> Result<(std::path::PathBuf, u64), String> {
    let dir = livspeil_log::default_logs_dir()
        .ok_or("no state directory (set HOME or an absolute XDG_STATE_HOME)")?;
    let log = livspeil_log::create(&dir, std::time::SystemTime::now())
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    println!(
        "livspeil: session {} logs to {}",
        log.number,
        log.path.display()
    );
    #[cfg(target_os = "linux")]
    livspeil_log::capture_stderr(&log.file).map_err(|e| format!("{}: {e}", log.path.display()))?;
    Ok((log.path, log.number))
}

/// Start the Floor and the clients asked for, and hand the host what
/// draws their pictures and what reads the Floor's messages.
#[cfg(target_os = "linux")]
fn nested(
    app: &mut App,
    mounted: livspeil_live::Mounted,
    args: &Args,
    options: HostOptions,
    programs: &EndPrograms,
) -> Result<HostOptions, String> {
    use livspeil_live::nested::server::ServerOptions;
    use livspeil_ui_host_winit::Waker;

    let waker = Waker::new();
    let wake = waker.clone();
    #[allow(clippy::cast_possible_truncation)]
    let server = ServerOptions {
        output: (SIZE.0 as i32, SIZE.1 as i32),
        scale: f64::from(app.scale_factor()),
        listen: true,
        xwayland: true,
        presentation: false,
        layer_shell: false,
        text_input: false,
        ..ServerOptions::default()
    };
    if args.app_menus {
        let wake = waker.clone();
        mounted.show_app_menus(app, move || wake.wake());
    }
    let mut nested =
        livspeil_live::nested::serve(app, mounted, server, &args.spawn, move || wake.wake())?;
    let children = nested.children();
    *programs.borrow_mut() = Some(Box::new(move || children.end()));
    let told = waker.clone();
    livspeil_live::stop::listen(move || told.wake());
    let options = options
        .surfaces(nested.pictures())
        .on_wake(&waker, move |app| {
            if livspeil_live::stop::asked() {
                nested.children().end();
                std::process::exit(livspeil_live::stop::EXIT_CODE.into());
            }
            nested.pump(app);
        });
    Ok(options)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Option<Args>, String> {
        parse(list.iter().map(|s| (*s).to_owned()))
    }

    #[test]
    fn options_are_read_before_anything_starts() {
        assert_eq!(args(&[]), Ok(Some(Args::default())));
        assert_eq!(args(&["--help"]), Ok(None));
        assert_eq!(
            args(&["--nested", "--spawn", "foot", "--spawn", "gtk4-demo"]),
            Ok(Some(Args {
                nested: true,
                spawn: vec!["foot".to_owned(), "gtk4-demo".to_owned()],
                ..Args::default()
            }))
        );
        assert_eq!(
            args(&["--session"]),
            Ok(Some(Args {
                session: true,
                ..Args::default()
            }))
        );
        assert_eq!(
            args(&["--session", "--scale", "1.5"]).map(|a| a.and_then(|a| a.scale)),
            Ok(Some(Some(1.5)))
        );
        assert_eq!(
            args(&["--session", "--scale", "auto"]).map(|a| a.and_then(|a| a.scale)),
            Ok(Some(None))
        );
        assert!(args(&["--scale", "1.5"]).is_err(), "only on the seat");
        assert!(args(&["--session", "--scale", "9"]).is_err());
        assert!(args(&["--session", "--scale"]).is_err());
        assert!(args(&["--spawn", "foot"]).is_err());
        assert!(args(&["--nested", "--session"]).is_err());
        assert!(args(&["--nested", "--spawn"]).is_err());
        assert!(args(&["--app-menus"]).is_err());
        assert!(args(&["--app-menus", "--session"]).is_err());
        assert!(args(&["--frobnicate"]).is_err());
    }
}
