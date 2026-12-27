// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Text of an app's (a command, a MIME type) as the log may have it: no
//! longer than it needs to be.

/// Keep client-controlled command diagnostics useful without allowing a
/// malformed desktop entry to create an unbounded log record.
const MAX_COMMAND_LOG_BYTES: usize = 512;
const MAX_COMMAND_LOG_ARGS: usize = 64;

/// Bound arbitrary command text before it crosses the logging boundary.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn bounded_log_text(text: &str) -> String {
    let mut result = String::new();
    let _ = append_log_text(&mut result, text, MAX_COMMAND_LOG_BYTES);
    result
}

/// Format an argv for diagnostics with both a byte and argument bound.
pub(crate) fn command_for_log(argv: &[String]) -> String {
    if argv.is_empty() {
        return "<empty>".to_owned();
    }
    let mut result = String::new();
    let mut truncated = false;
    for (index, argument) in argv.iter().enumerate().take(MAX_COMMAND_LOG_ARGS) {
        if index != 0 && append_log_text(&mut result, " ", MAX_COMMAND_LOG_BYTES) {
            truncated = true;
            break;
        }
        if append_log_text(&mut result, argument, MAX_COMMAND_LOG_BYTES) {
            truncated = true;
            break;
        }
    }
    if argv.len() > MAX_COMMAND_LOG_ARGS {
        truncated = true;
    }
    if truncated {
        mark_log_truncated(&mut result);
    }
    result
}

/// Append text without exceeding `limit`; return whether it was truncated.
fn append_log_text(output: &mut String, text: &str, limit: usize) -> bool {
    let remaining = limit.saturating_sub(output.len());
    if text.len() <= remaining {
        output.push_str(text);
        return false;
    }
    if remaining >= '…'.len_utf8() {
        let mut end = remaining - '…'.len_utf8();
        while !text.is_char_boundary(end) {
            end = end.saturating_sub(1);
        }
        output.push_str(&text[..end]);
        output.push('…');
    }
    true
}

fn mark_log_truncated(output: &mut String) {
    if output.ends_with('…') {
        return;
    }
    while output.len() + '…'.len_utf8() > MAX_COMMAND_LOG_BYTES {
        if output.pop().is_none() {
            return;
        }
    }
    output.push('…');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_diagnostics_are_bounded_by_bytes_and_arguments() {
        let argv = (0..128)
            .map(|i| format!("{i}-{}", "界".repeat(64)))
            .collect::<Vec<_>>();
        let log = command_for_log(&argv);

        assert!(log.len() <= MAX_COMMAND_LOG_BYTES);
        assert!(log.ends_with('…'));
        assert!(log.is_char_boundary(log.len()));
    }

    #[test]
    fn short_command_diagnostics_are_preserved() {
        let argv = vec!["alacritty".to_owned(), "-e".to_owned(), "sh".to_owned()];
        assert_eq!(command_for_log(&argv), "alacritty -e sh");
        assert_eq!(bounded_log_text("text/plain"), "text/plain");
    }
}
