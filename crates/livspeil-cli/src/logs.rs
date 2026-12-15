// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `livspeil logs`: read the numbered session logs without starting Live.

use std::fs::File;
use std::io::{self, IsTerminal, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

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
    if args.len() == 1 && matches!(args[0].as_str(), "-h" | "--help") {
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
    let sanitize = output.is_terminal();
    let mut buffer = [0_u8; 16 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count != 0 {
            if sanitize {
                output.write_all(&sanitize_terminal(&buffer[..count]))?;
            } else {
                output.write_all(&buffer[..count])?;
            }
            output.flush()?;
            continue;
        }
        return Ok(());
    }
}

fn follow_latest(dir: &Path) -> io::Result<()> {
    let stdout = io::stdout();
    let mut output = stdout.lock();
    let sanitize = output.is_terminal();
    let mut current = None;
    let mut offset = 0_u64;
    loop {
        let next = match livspeil_log::latest(dir) {
            Ok(path) => path,
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        if next != current {
            current = next;
            offset = 0;
        }
        if let Some(path) = current.as_deref() {
            match copy_available(path, &mut offset, &mut output, sanitize) {
                Ok(true) => output.flush()?,
                Ok(false) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn follow_path(path: &Path) -> io::Result<()> {
    let stdout = io::stdout();
    let mut output = stdout.lock();
    let sanitize = output.is_terminal();
    let mut offset = 0_u64;
    loop {
        match copy_available(path, &mut offset, &mut output, sanitize) {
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
    sanitize: bool,
) -> io::Result<bool> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    if *offset > length {
        *offset = 0;
    }
    file.seek(SeekFrom::Start(*offset))?;
    let mut buffer = [0_u8; 16 * 1024];
    let mut wrote = false;
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        if sanitize {
            output.write_all(&sanitize_terminal(&buffer[..count]))?;
        } else {
            output.write_all(&buffer[..count])?;
        }
        *offset += count as u64;
        wrote = true;
    }
    Ok(wrote)
}

/// Keep normal UTF-8 bytes unchanged while making terminal control bytes
/// visible. This prevents app stderr from emitting OSC title/clipboard
/// sequences when a user views logs directly in a terminal.
fn sanitize_terminal(bytes: &[u8]) -> Vec<u8> {
    let mut sanitized = Vec::with_capacity(bytes.len());
    for &byte in bytes {
        match byte {
            b'\n' | b'\t' | 0x20..=0x7e | 0x80..=0xff => sanitized.push(byte),
            0x00..=0x1f if byte == 0x1b => sanitized.extend_from_slice(b"^["),
            0x00..=0x1f => {
                sanitized.push(b'^');
                sanitized.push(byte.saturating_add(b'@'));
            }
            0x7f => sanitized.extend_from_slice(b"^?"),
        }
    }
    sanitized
}

#[cfg(test)]
mod tests {
    use super::sanitize_terminal;

    #[test]
    fn terminal_controls_are_visible_without_changing_text() {
        assert_eq!(
            sanitize_terminal(b"title\x1b]0;clipboard\x07\n\ttext\x7f"),
            b"title^[]0;clipboard^G\n\ttext^?"
        );
    }
}
