// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `livspeil logs`: read the numbered session logs without starting Live.

use std::fs::File;
use std::io::{self, IsTerminal, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use crate::terminal_text::TerminalFilter;
use crate::usage;

const HELP: &str = "livspeil logs: read a Livspeil session log

USAGE:
    livspeil logs [-f|--follow] [SESSION]

Without SESSION, the newest log is shown. With --follow and no existing
session, wait for the next session; when a new session starts, follow it.
";

/// Show a session log, optionally continuing as it grows.
pub fn run(args: impl Iterator<Item = String>) -> ExitCode {
    let args = args.collect::<Vec<_>>();
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "-h" | "--help"))
    {
        print!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let (follow, number) = match parse(args.into_iter()) {
        Ok(value) => value,
        Err(error) => return usage(&format!("logs: {error}")),
    };
    let Some(dir) = livspeil_log::default_logs_dir() else {
        eprintln!("livspeil: logs: no state directory; set HOME or an absolute XDG_STATE_HOME");
        return ExitCode::FAILURE;
    };
    if follow && number.is_none() {
        return match follow_latest(&dir) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("livspeil: logs: {}: {error}", dir.display());
                ExitCode::FAILURE
            }
        };
    }
    let path = match selected(&dir, number) {
        Ok(Some(path)) => path,
        Ok(None) => {
            match number {
                Some(number) => {
                    eprintln!("livspeil: logs: no session {number} in {}", dir.display())
                }
                None => println!("No session logs in {}.", dir.display()),
            }
            return if number.is_some() {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            };
        }
        Err(error) => {
            eprintln!("livspeil: logs: {}: {error}", dir.display());
            return ExitCode::FAILURE;
        }
    };
    if follow {
        return match follow_path(&path) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("livspeil: logs: {}: {error}", path.display());
                ExitCode::FAILURE
            }
        };
    }
    if let Err(error) = print_file(&path) {
        if error.kind() == io::ErrorKind::BrokenPipe {
            return ExitCode::SUCCESS;
        }
        eprintln!("livspeil: logs: {}: {error}", path.display());
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn parse(args: impl Iterator<Item = String>) -> Result<(bool, Option<u64>), String> {
    let mut follow = false;
    let mut number = None;
    for arg in args {
        match arg.as_str() {
            "-f" | "--follow" if !follow => follow = true,
            "-f" | "--follow" => return Err("follow was given more than once".to_owned()),
            value if value.starts_with('-') => return Err(format!("unknown option '{value}'")),
            value if number.is_some() => return Err(format!("unexpected argument '{value}'")),
            value => {
                let parsed = value.parse::<u64>().map_err(|_| {
                    format!("session number '{value}' is not a non-negative integer")
                })?;
                if parsed == 0 {
                    return Err("session number must be greater than zero".to_owned());
                }
                number = Some(parsed);
            }
        }
    }
    Ok((follow, number))
}

fn selected(dir: &Path, number: Option<u64>) -> io::Result<Option<PathBuf>> {
    let selected = match number {
        Some(number) => livspeil_log::for_number(dir, number),
        None => livspeil_log::latest(dir),
    };
    match selected {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        result => result,
    }
}

fn print_file(path: &Path) -> io::Result<()> {
    let mut file = File::open(path)?;
    let stdout = io::stdout();
    let mut output = stdout.lock();
    let mut filter = TerminalFilter::new(output.is_terminal());
    let mut buffer = [0_u8; 16 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            output.write_all(&filter.finish())?;
            return output.flush();
        }
        output.write_all(&filter.apply(&buffer[..count]))?;
    }
}

fn follow_latest(dir: &Path) -> io::Result<()> {
    let stdout = io::stdout();
    let mut output = stdout.lock();
    let mut filter = TerminalFilter::new(output.is_terminal());
    let mut current: Option<PathBuf> = None;
    let mut offset = 0_u64;
    loop {
        let next = match livspeil_log::latest(dir) {
            Ok(path) => path,
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        if next != current {
            if current.is_some()
                && let Some(path) = next.as_deref()
            {
                output.write_all(&filter.finish())?;
                writeln!(output, "\n--- new session: {} ---", session_name(path))?;
                output.flush()?;
            }
            filter.reset();
            current = next;
            offset = 0;
        }
        if let Some(path) = current.as_deref() {
            match copy_available(path, &mut offset, &mut output, &mut filter) {
                Ok(true) => output.flush()?,
                Ok(false) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// The session's file name, passed through the same filter as log text.
fn session_name(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    String::from_utf8_lossy(&TerminalFilter::new(true).apply(name.as_bytes())).into_owned()
}

fn follow_path(path: &Path) -> io::Result<()> {
    let stdout = io::stdout();
    let mut output = stdout.lock();
    let mut filter = TerminalFilter::new(output.is_terminal());
    let mut offset = 0_u64;
    loop {
        match copy_available(path, &mut offset, &mut output, &mut filter) {
            Ok(true) => output.flush()?,
            Ok(false) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn copy_available<W: Write>(
    path: &Path,
    offset: &mut u64,
    output: &mut W,
    filter: &mut TerminalFilter,
) -> io::Result<bool> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    if *offset > length {
        *offset = 0;
        filter.reset();
    }
    file.seek(SeekFrom::Start(*offset))?;
    let mut buffer = [0_u8; 16 * 1024];
    let mut wrote = false;
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        output.write_all(&filter.apply(&buffer[..count]))?;
        *offset += count as u64;
        wrote = true;
    }
    Ok(wrote)
}
