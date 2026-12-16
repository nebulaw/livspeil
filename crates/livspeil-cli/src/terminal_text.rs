// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Make untrusted log bytes safe to show in a terminal.
//!
//! App stderr ends up in session logs, so a log can carry escape sequences
//! (OSC title or clipboard writes, CSI). Text is decoded as UTF-8 (lossily),
//! and every control character except newline and tab is shown in a visible
//! form: C0 as `^X`, DEL as `^?`, C1 (U+0080..=U+009F, whose UTF-8 form many
//! terminals act on) and the bidi override and isolate controls (U+202A to
//! U+202E, U+2066 to U+2069, which can reorder what a reader sees) as
//! `<U+009B>`. Every other character passes, including the Unicode format
//! characters that only affect shaping (zero-width joiners, marks, U+200E and
//! U+200F) and line or paragraph separators (U+2028, U+2029). Multi-byte sequences split across reads
//! are carried over, not mangled.

/// A streaming filter: feed chunks in file order, call [`Self::finish`] at the
/// end of the stream.
#[derive(Debug, Default)]
pub struct TerminalFilter {
    sanitize: bool,
    /// An incomplete UTF-8 sequence at the end of the previous chunk (at most 3 bytes).
    pending: Vec<u8>,
}

impl TerminalFilter {
    /// `sanitize` false passes bytes through (output is not a terminal).
    pub fn new(sanitize: bool) -> Self {
        Self {
            sanitize,
            pending: Vec::new(),
        }
    }

    /// Forget a carried partial character (the stream restarted).
    pub fn reset(&mut self) {
        self.pending.clear();
    }

    /// Filter the next chunk.
    pub fn apply(&mut self, chunk: &[u8]) -> Vec<u8> {
        if !self.sanitize {
            return chunk.to_vec();
        }
        let mut input = std::mem::take(&mut self.pending);
        input.extend_from_slice(chunk);
        let mut out = Vec::with_capacity(input.len());
        let mut rest = input.as_slice();
        loop {
            match std::str::from_utf8(rest) {
                Ok(text) => {
                    show(text, &mut out);
                    return out;
                }
                Err(error) => {
                    let (good, bad) = rest.split_at(error.valid_up_to());
                    show(std::str::from_utf8(good).unwrap_or_default(), &mut out);
                    match error.error_len() {
                        Some(len) => {
                            out.extend_from_slice("\u{fffd}".as_bytes());
                            rest = &bad[len..];
                        }
                        None => {
                            self.pending = bad.to_vec();
                            return out;
                        }
                    }
                }
            }
        }
    }

    /// End of stream: a carried partial character becomes U+FFFD.
    pub fn finish(&mut self) -> Vec<u8> {
        if self.pending.is_empty() {
            return Vec::new();
        }
        self.pending.clear();
        "\u{fffd}".as_bytes().to_vec()
    }
}

fn show(text: &str, out: &mut Vec<u8>) {
    let mut utf8 = [0_u8; 4];
    for ch in text.chars() {
        match ch {
            '\n' | '\t' => out.push(ch as u8),
            '\u{1b}' => out.extend_from_slice(b"^["),
            '\u{7f}' => out.extend_from_slice(b"^?"),
            '\u{0}'..='\u{1f}' => {
                out.push(b'^');
                out.push(ch as u8 + b'@');
            }
            c if c.is_control()
                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') =>
            {
                out.extend_from_slice(format!("<U+{:04X}>", c as u32).as_bytes())
            }
            c => out.extend_from_slice(c.encode_utf8(&mut utf8).as_bytes()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::TerminalFilter;

    fn all(chunks: &[&[u8]]) -> String {
        let mut filter = TerminalFilter::new(true);
        let mut out = Vec::new();
        for chunk in chunks {
            out.extend(filter.apply(chunk));
        }
        out.extend(filter.finish());
        String::from_utf8(out).expect("output is valid UTF-8")
    }

    #[test]
    fn c0_and_del_are_visible_and_text_is_kept() {
        assert_eq!(
            all(&[b"title\x1b]0;clipboard\x07\n\ttext\x7f"]),
            "title^[]0;clipboard^G\n\ttext^?"
        );
        assert_eq!(all(&["naïve – 日本".as_bytes()]), "naïve – 日本");
    }

    #[test]
    fn utf8_c1_controls_are_visible() {
        assert_eq!(
            all(&["a\u{9b}31m\u{9d}0;x\u{9c}".as_bytes()]),
            "a<U+009B>31m<U+009D>0;x<U+009C>"
        );
    }

    #[test]
    fn bidi_overrides_and_isolates_are_visible_but_plain_rtl_text_is_not() {
        assert_eq!(
            all(&["a\u{202e}b\u{2066}c\u{2069}\u{202a}".as_bytes()]),
            "a<U+202E>b<U+2066>c<U+2069><U+202A>"
        );
        assert_eq!(all(&["שלום \u{200f}x".as_bytes()]), "שלום \u{200f}x");
    }

    #[test]
    fn a_multibyte_character_split_across_chunks_survives() {
        let bytes = "日\u{9b}".as_bytes();
        for cut in 1..bytes.len() {
            assert_eq!(
                all(&[&bytes[..cut], &bytes[cut..]]),
                "日<U+009B>",
                "cut {cut}"
            );
        }
    }

    #[test]
    fn invalid_utf8_becomes_replacement_characters() {
        assert_eq!(all(&[b"a\xffb\xc3"]), "a\u{fffd}b\u{fffd}");
        assert_eq!(
            all(&[b"\x9b31m"]),
            "\u{fffd}31m",
            "a raw 0x9b is not a C1 control in UTF-8"
        );
    }

    #[test]
    fn a_non_terminal_stream_is_untouched() {
        let mut filter = TerminalFilter::new(false);
        assert_eq!(filter.apply(b"\x1b[0m\xff"), b"\x1b[0m\xff");
    }
}
