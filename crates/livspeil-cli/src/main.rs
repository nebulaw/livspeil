// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Headless command line for Livspeil documents.
//!
//! Exit codes: 0 success, 1 the document is invalid (or not canonical for
//! `fmt --check`) or could not be read or written, 2 usage error, 3 `cook`
//! printed at least one node error, 4 `run`: the script failed. `diff`
//! follows `git diff --exit-code` instead: 0 equal, 1 different, 2 usage
//! error, 3 load error.
//!
//! See the `cook` module for the cook clock, sinks and output formats, the
//! `diff` module for the JSONL schema, `assets` for `assets.lock`, `run`
//! for scripts and `releases` for the local releases (D93).

mod assets;
mod cook;
mod diff;
mod display;
mod doctor;
mod logs;
mod release_dev;
mod releases;
mod run;
mod terminal_text;

use std::fs;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use livspeil_nodes_core::core_registry;
use livspeil_room::assets::ASSETS_LOCK_FILE;
use livspeil_room::{
    DocError, canonicalize, canonicalize_assets_lock, package_dir, parse, room_file,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const FORCE_WAKE_ENV: &str = "LIVSPEIL_WAKE_FORCE";
const ALLOW_REMOTE_WAKE_ENV: &str = "LIVSPEIL_WAKE_ALLOW_REMOTE";

const WAKE_HELP: &str = "livspeil wake: start the Livspeil desktop on this machine from a console

USAGE:
    livspeil wake [--scale S] [--spawn APP]...

The command takes the Linux seat. From another desktop, use `livspeil try`.
";

const TRY_HELP: &str = "livspeil try: run Livspeil inside the current desktop

USAGE:
    livspeil try [APP]...
    livspeil try --spawn COMMAND [--spawn COMMAND]...
    livspeil try --app-menus APP...
    livspeil try -- COMMAND [ARG...]
    livspeil try --demo

APP arguments are commands started as nested Wayland clients on Linux.
`--demo` opens the sample-client window and works on macOS.
`--app-menus` shows the menus of the APPs in the menubar. They then give them
to Livspeil and not to the desktop around it, so use a bus of its own:
`dbus-run-session livspeil try --app-menus code`.
";

const HELP: &str = "\
livspeil: headless tools for Livspeil documents

USAGE:
    livspeil <COMMAND> [ARGS]

COMMANDS:
    validate <path>         Check a document against the core nodes, and
                            its assets.lock and assets/ when present
    fmt <path> [--check]    Rewrite a document (and the package's
                            assets.lock, if any) in canonical form; with
                            --check, write nothing and fail if either is not
    cook <path> [OPTIONS]   Cook a document over a frame clock and print
                            the outputs of its sinks (nodes with no
                            outgoing links)
    diff <a> <b> [OPTIONS]  Semantic diff of two documents (nodes matched
                            by id, also inside subnets)
    assets add <room> <file> --license SPDX [--source URL] [--author NAME]
               [--replace]  Copy a file into <room>/assets/<sha256>.<ext>
                            and record it in assets.lock (source defaults
                            to \"original\"); an entry already listed with
                            other data is refused unless --replace, which
                            updates it
    assets check <room> [--strict]
                            Verify assets.lock against assets/ (hashes,
                            sizes, unlisted files, licenses); --strict
                            also fails on warnings
    run <room> <script.py> [OPTIONS]
                            Run a Python script against a room through the
                            script worker protocol and print its logs and
                            the commands it applied (journaled with origin
                            \"script\"); nothing is written without --save
    wake [OPTIONS]          Start the desktop on this machine from a console
                            (`--spawn CMD` and `--scale S` are accepted)
    try [APP...]             Run in the current desktop; APPs are nested
                            clients, or use --demo for sample clients
    logs [-f] [N]            Show the newest session log, or session N
    doctor                   Read-only checks of GPU, display and seat access
    version                  Show the release in use and its changes
    releases                List the installed releases (D93), oldest
                            first: name, id, when built, changes, which is
                            current, which a running Live is from, and
                            which are approved, or rejected and why
    release [ID]            Show the release this program is from (or
                            release ID) with its changes
    update                  Make the newest release that was not rejected
                            current; Live starts it at its next start
    rollback                Go back to the nearest earlier release that a
                            session has started from (else the one before);
                            the ones left are not offered again

DEVELOPER COMMANDS (in Livspeil's source repository):
    release bump patch|minor|major [--name NAME]
                            Raise the version in Cargo.toml and Cargo.lock
                            and commit those two files; no tag. patch:
                            fixes within the stage; minor: the next stage
                            of the plan; major: needs a new name
    release approve [ID] --notes NOTES
                            The release in use (or ID) is good: tag the
                            commit it was built from, with NOTES, and
                            record it. Only after a session has started
                            from it; nothing is built or pushed. NOTES are
                            headings of Keep a Changelog (Added, Changed,
                            Deprecated, Removed, Fixed, Security), each
                            with lines that start with \"- \"
    release reject [ID] \"reason\"
                            It is not: record why, go back to the release
                            before if it is in use, never offer it again.
                            The next build is the next candidate

    Releases are installed by `make release` (cargo xtask release) into
    $XDG_DATA_HOME/livspeil/releases (default ~/.local/share), and
    ~/.local/bin/livspeil runs the current one.

<path> is a room package directory (Name.room/) or its room.kdl file.

COOK OPTIONS:
    --frames N              Frames to cook (default 1)
    --fps F                 Frames per second (default 60); frame i cooks
                            at time = S + i/F seconds with dt = 1/F
    --start S               Time of frame 0 in seconds (default 0)
    --every K               Print only frames i with i % K == 0 (default 1);
                            every frame is still cooked
    --node NAME             Print this node instead of the sinks
                            (repeatable)
    --format text|jsonl     One line per frame and node (default), or one
                            JSON object per frame
    --stats                 Also print cooked/reused node counts per frame
    --precision N|full      Decimals of printed floats (0 to 17, default
                            6), or full: the shortest exact form
    --event NODE.PORT@FRAME[=VALUE]
                            Inject an event in frame FRAME into the Event
                            input PORT of NODE, or from its Event output
                            PORT (repeatable); VALUE is an optional payload
                            in room.kdl value syntax (1.0, 3, #true,
                            \"text\", (vec3)\"1 2 3\"); Event outputs
                            print the events fired in the frame (none,
                            event, event(<payload>))
    --fs-root DIR           File root of file-system nodes such as
                            core.fs.list_dir (default: the room package
                            directory); paths outside it are refused
    --wasm FILE             Register the node types of a sandboxed wasm
                            package (.wasm or .wat) before loading the
                            document (repeatable; docs/wasm-nodes.md)
    --watch-fs              Re-list folders whose files were created,
                            deleted or renamed during the run (checked
                            every frame); default: one snapshot per run

    Floats are printed with 6 decimals unless --precision. Example:
        livspeil cook examples/sun-and-lamp.room --frames 600 --every 50

DIFF OPTIONS:
    --format text|jsonl     One line per change (default) or one JSON
                            object per change (schema in docs/usage.md)
    --meta                  Also report editor positions (meta), which are
                            hidden by default

    Text lines start with + (added), - (removed) or ~ (changed). Nodes
    inside subnets are named by path; tables are summarized (with rows
    and columns when at most 20 cells changed); curves are diffed per key:
        ~ node \"lamp\" input \"a\": 0.2 -> 0.3
        ~ node \"desk/x\" moved: \"/\" -> \"/desk\"
        + node \"desk\" charm capability: \"net\"
        ~ node \"t\" input \"rows\" table: 2 cols x 3 rows -> 2 cols x 4 rows (2 cells changed)
        + link \"in.value\" -> \"x.a\" in \"/desk\"

RUN OPTIONS:
    --grant CAP             Grant a capability (repeatable, or comma
                            separated): graph.read, graph.write,
                            graph.cook, fs.read:<dir>. Default: none
    --save                  Write the edited room back in canonical form
                            (not done when the script fails)
    --journal FILE          Append the applied commands to FILE as
                            journal lines
    --ticks N               If the script listens (on_tick/on_event), drive
                            it for N frames (default 0), then shut it down
    --fps F                 Frame rate of those ticks (default 60)
    --python CMD            Interpreter (default $LIVSPEIL_PYTHON or
                            python3); the SDK is put on PYTHONPATH
    --timeout SECS          Total run time limit (default 60)
    --request-timeout SECS  Limit per tick/event handler (default 5)

    The script runs in the room package directory, out of process; it can
    change the room only through commands, so each is validated and
    undoable. Example:
        livspeil run examples/sun-and-lamp.room examples/scripts/dim_lamps.py \\
            --grant graph.read,graph.write

ASSET LICENSES:
    license= is an SPDX expression. Allowed: CC0-1.0, CC-BY-4.0,
    CC-BY-SA-4.0, OFL-1.1, MIT, Apache-2.0, MPL-2.0, GPL-3.0-or-later,
    LGPL-3.0-or-later. Other valid ids are warnings; a malformed
    expression, NONE or NOASSERTION is an error.

OPTIONS:
    -h, --help       Print this help
    -V, --version    Print version

EXIT CODES:
    0 success
    1 invalid or non-canonical document, asset errors, or an I/O error
    2 usage error (including an unknown --node name)
    3 cook: at least one printed value is a node error
    4 run: the script failed (crash, timeout, protocol error)

    diff (like git diff --exit-code): 0 no differences, 1 differences,
    2 usage error, 3 a document cannot be read or parsed
";

fn main() -> ExitCode {
    run(std::env::args().skip(1).collect())
}

#[cfg(test)]
mod launch_tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key| {
            pairs
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    #[test]
    fn wake_uses_the_console_only_when_no_display_is_published() {
        assert_eq!(wake_decision(env(&[])), WakeDecision::Session);
        assert_eq!(
            wake_decision(env(&[("WAYLAND_DISPLAY", "wayland-1")])),
            WakeDecision::Session
        );
        assert_eq!(
            wake_decision(env(&[("DISPLAY", ":0")])),
            WakeDecision::Session
        );
        assert_eq!(
            wake_decision(env(&[("DISPLAY", "")])),
            WakeDecision::Session
        );
        assert_eq!(
            wake_decision(env(&[("SSH_CONNECTION", "host 1 2 3")])),
            WakeDecision::Remote
        );
        assert_eq!(
            wake_decision(env(&[
                ("SSH_CONNECTION", "host 1 2 3"),
                (ALLOW_REMOTE_WAKE_ENV, "1"),
            ])),
            WakeDecision::Session
        );
    }

    #[test]
    fn wake_respects_a_live_display_probe() {
        assert_eq!(
            wake_decision_with_live_display(env(&[("WAYLAND_DISPLAY", "wayland-1")]), true),
            WakeDecision::InsideDesktop
        );
    }

    #[test]
    fn wake_and_try_build_only_the_internal_live_arguments() {
        assert_eq!(
            session_args(vec!["--spawn".into(), "alacritty".into()]).unwrap(),
            vec![
                "--session".to_owned(),
                "--spawn".to_owned(),
                "alacritty".to_owned()
            ]
        );
        assert_eq!(
            try_args(vec!["alacritty".into(), "gtk4-demo".into()]).unwrap(),
            (
                false,
                vec![
                    "--nested".to_owned(),
                    "--spawn".to_owned(),
                    "alacritty".to_owned(),
                    "--spawn".to_owned(),
                    "gtk4-demo".to_owned(),
                ]
            )
        );
        assert_eq!(try_args(vec!["--demo".into()]).unwrap(), (true, Vec::new()));
        assert!(try_args(vec!["--demo".into(), "foot".into()]).is_err());
        assert!(try_args(vec!["--demo".into(), "--app-menus".into()]).is_err());
        assert_eq!(
            try_args(vec!["--app-menus".into(), "code".into()])
                .unwrap()
                .1,
            ["--nested", "--app-menus", "--spawn", "code"]
        );
        assert_eq!(
            try_args(vec!["--spawn".into(), "vkcube --wsi wayland".into()])
                .unwrap()
                .1,
            vec![
                "--nested".to_owned(),
                "--spawn".to_owned(),
                "vkcube --wsi wayland".to_owned(),
            ]
        );
        assert_eq!(
            try_args(vec![
                "--".into(),
                "vkcube".into(),
                "--wsi".into(),
                "wayland".into(),
            ])
            .unwrap()
            .1,
            vec![
                "--nested".to_owned(),
                "--spawn".to_owned(),
                "vkcube --wsi wayland".to_owned(),
            ]
        );
    }
}

fn run(args: Vec<String>) -> ExitCode {
    let mut args = args.into_iter();
    match args.next().as_deref() {
        None => status(),
        Some("-h" | "--help") => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        Some("-V" | "--version") => {
            println!("livspeil {VERSION}");
            ExitCode::SUCCESS
        }
        Some("validate") => match args.collect::<Vec<_>>().as_slice() {
            [path] if !path.starts_with('-') => validate(Path::new(path)),
            _ => usage("validate takes exactly one <path>"),
        },
        Some("fmt") => {
            let mut check = false;
            let mut paths = Vec::new();
            for arg in args {
                match arg.as_str() {
                    "--check" => check = true,
                    flag if flag.starts_with('-') => {
                        return usage(&format!("fmt: unknown option '{flag}'"));
                    }
                    _ => paths.push(arg),
                }
            }
            match paths.as_slice() {
                [path] => fmt(Path::new(path), check),
                _ => usage("fmt takes exactly one <path>"),
            }
        }
        Some("cook") => cook::run(args),
        Some("diff") => diff::run(args),
        Some("assets") => assets::run(args),
        Some("run") => run::run(args),
        Some("wake") => wake(args.collect()),
        Some("try") => try_live(args.collect()),
        Some("logs") => logs::run(args),
        Some("doctor") => doctor::run(args),
        Some("version") => releases::version(args),
        Some("releases") => releases::list(args),
        Some("release") => release_dev::release(args),
        Some("update") => releases::update(args),
        Some("rollback") => releases::rollback(args),
        Some(other) => usage(&format!("unknown command or option '{other}'")),
    }
}

/// The short output of a bare command invocation.
fn status() -> ExitCode {
    releases::status()
}

/// Whether starting the real seat would conflict with a desktop already
/// published by this process's environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WakeDecision {
    Session,
    InsideDesktop,
    Remote,
}

fn wake_decision(env: impl Fn(&str) -> Option<String>) -> WakeDecision {
    let live_display = display::has_live_display(&env);
    wake_decision_with_live_display(env, live_display)
}

fn wake_decision_with_live_display(
    env: impl Fn(&str) -> Option<String>,
    live_display: bool,
) -> WakeDecision {
    let remote = ["SSH_CONNECTION", "SSH_TTY"]
        .into_iter()
        .any(|key| is_enabled(env(key)));
    if remote && !is_enabled(env(ALLOW_REMOTE_WAKE_ENV)) {
        return WakeDecision::Remote;
    }
    if !is_enabled(env(FORCE_WAKE_ENV)) && live_display {
        WakeDecision::InsideDesktop
    } else {
        WakeDecision::Session
    }
}

fn is_enabled(value: Option<String>) -> bool {
    value.is_some_and(|value| {
        !value.trim().is_empty()
            && !matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "no"
            )
    })
}

/// The desktop is its own program (it draws, so this headless tool does
/// not link it): `wake` and `try` run `livspeil-live`, the one beside this
/// executable when there is one (a cargo build, or a release: links such as
/// `~/.local/bin/livspeil` are followed first, so a release runs its own
/// Live), else the one on PATH, and return its exit code.
fn wake(args: Vec<String>) -> ExitCode {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        if args.len() == 1 {
            print!("{WAKE_HELP}");
            return ExitCode::SUCCESS;
        }
        return usage("wake: --help cannot be combined with other arguments");
    }
    let args = match session_args(args) {
        Ok(args) => args,
        Err(error) => return usage(&format!("wake: {error}")),
    };
    match wake_decision(|key| std::env::var(key).ok()) {
        WakeDecision::InsideDesktop => {
            eprintln!("livspeil: wake: a desktop is already running; use `livspeil try [APP...]`");
            return ExitCode::from(2);
        }
        WakeDecision::Remote => {
            eprintln!(
                "livspeil: wake: refusing to take the local seat over SSH; run it from a local TTY or set LIVSPEIL_WAKE_ALLOW_REMOTE=1 explicitly"
            );
            return ExitCode::from(2);
        }
        WakeDecision::Session => {}
    }
    run_live(args)
}

fn session_args(args: Vec<String>) -> Result<Vec<String>, String> {
    let mut out = vec!["--session".to_owned()];
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--scale" => {
                let value = args.next().ok_or("--scale needs a value")?;
                out.extend([arg, value]);
            }
            "--spawn" => {
                let command = args.next().ok_or("--spawn needs a command")?;
                if command.trim().is_empty() {
                    return Err("--spawn needs a command".to_owned());
                }
                out.extend([arg, command]);
            }
            "--nested" | "--session" => {
                return Err(format!("{arg} is selected by the command"));
            }
            _ if arg.starts_with('-') => return Err(format!("unknown option '{arg}'")),
            _ => return Err(format!("unexpected argument '{arg}'")),
        }
    }
    Ok(out)
}

fn try_live(args: Vec<String>) -> ExitCode {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        if args.len() == 1 {
            print!("{TRY_HELP}");
            return ExitCode::SUCCESS;
        }
        return usage("try: --help cannot be combined with other arguments");
    }
    let (demo, live_args) = match try_args(args) {
        Ok(plan) => plan,
        Err(error) => return usage(&format!("try: {error}")),
    };
    if !demo && !cfg!(target_os = "linux") {
        return usage("try: app commands need Linux; use `livspeil try --demo` on macOS");
    }
    run_live(live_args)
}

fn try_args(args: Vec<String>) -> Result<(bool, Vec<String>), String> {
    let mut demo = false;
    let mut app_menus = false;
    let mut apps = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--demo" => demo = true,
            "--app-menus" => app_menus = true,
            "--spawn" => {
                let command = args.next().ok_or("--spawn needs a command")?;
                if command.trim().is_empty() {
                    return Err("--spawn needs a command".to_owned());
                }
                apps.push(command);
            }
            "--" => {
                let command = args.collect::<Vec<_>>().join(" ");
                if command.trim().is_empty() {
                    return Err("-- needs an app command".to_owned());
                }
                apps.push(command);
                break;
            }
            value if value.starts_with('-') => return Err(format!("unknown option '{value}'")),
            value if value.trim().is_empty() => {
                return Err("an app command cannot be empty".to_owned());
            }
            value => apps.push(value.to_owned()),
        }
    }
    if demo && !apps.is_empty() {
        return Err("--demo cannot be combined with app commands".to_owned());
    }
    if demo && app_menus {
        return Err("--app-menus is for app commands (the sample has its own)".to_owned());
    }
    let mut live_args = Vec::new();
    if !demo {
        live_args.push("--nested".to_owned());
        if app_menus {
            live_args.push("--app-menus".to_owned());
        }
        for app in apps {
            live_args.extend(["--spawn".to_owned(), app]);
        }
    }
    Ok((demo, live_args))
}

fn run_live(args: Vec<String>) -> ExitCode {
    const PROGRAM: &str = "livspeil-live";
    let beside = std::env::current_exe().ok().and_then(|exe| {
        let exe = fs::canonicalize(&exe).unwrap_or(exe);
        let p = exe.with_file_name(format!("{PROGRAM}{}", std::env::consts::EXE_SUFFIX));
        p.is_file().then_some(p)
    });
    let program = beside.unwrap_or_else(|| PROGRAM.into());
    match std::process::Command::new(&program).args(&args).status() {
        Ok(status) => status
            .code()
            .and_then(|c| u8::try_from(c).ok())
            .map_or(ExitCode::FAILURE, ExitCode::from),
        Err(e) => {
            eprintln!(
                "livspeil: cannot start {}: {e} (build it with `cargo build -p livspeil-live`)",
                program.display()
            );
            ExitCode::FAILURE
        }
    }
}

fn usage(message: &str) -> ExitCode {
    eprintln!("livspeil: {message}\n");
    eprint!("{HELP}");
    ExitCode::from(2)
}

fn read(path: &Path) -> Result<(std::path::PathBuf, String), ExitCode> {
    let file = room_file(path);
    match fs::read_to_string(&file) {
        Ok(text) => Ok((file, text)),
        Err(err) => {
            eprintln!("{}: cannot read: {err}", file.display());
            Err(ExitCode::FAILURE)
        }
    }
}

/// `file:line:col: message` (the compiler convention) or `file: message`.
fn report(file: &Path, err: &DocError) {
    if err.location().is_some() {
        eprintln!("{}:{err}", file.display());
    } else {
        eprintln!("{}: {err}", file.display());
    }
}

fn validate(path: &Path) -> ExitCode {
    let (file, text) = match read(path) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let result = parse(&text).and_then(|doc| {
        let graph = doc.to_graph(Arc::new(core_registry()))?;
        Ok((graph.node_count(), graph.link_count()))
    });
    match result {
        Ok((nodes, links)) => {
            println!("{}: ok ({nodes} nodes, {links} links)", file.display());
            if assets::validate(path) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(err) => {
            report(&file, &err);
            ExitCode::FAILURE
        }
    }
}

fn fmt(path: &Path, check: bool) -> ExitCode {
    let (file, text) = match read(path) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let room = fmt_file(&file, &text, check, canonicalize);
    // The package's assets.lock, when present, is checked and written too.
    let lock_file = package_dir(&file).join(ASSETS_LOCK_FILE);
    let lock = match fs::read_to_string(&lock_file) {
        Ok(text) => fmt_file(&lock_file, &text, check, canonicalize_assets_lock),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
        Err(err) => {
            eprintln!("{}: cannot read: {err}", lock_file.display());
            false
        }
    };
    if room && lock {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Check or rewrite one file in canonical form; false on failure.
fn fmt_file(
    file: &Path,
    text: &str,
    check: bool,
    canonical: fn(&str) -> Result<String, DocError>,
) -> bool {
    let canonical = match canonical(text) {
        Ok(c) => c,
        Err(err) => {
            report(file, &err);
            return false;
        }
    };
    if canonical == text {
        return true;
    }
    if check {
        eprintln!(
            "{}: not in canonical form (run `livspeil fmt` to fix)",
            file.display()
        );
        return false;
    }
    match fs::write(file, canonical) {
        Ok(()) => {
            println!("{}: formatted", file.display());
            true
        }
        Err(err) => {
            eprintln!("{}: cannot write: {err}", file.display());
            false
        }
    }
}
