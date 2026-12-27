//! Zero-dependency WhatsApp text formatting (`*bold*`, `_italic_`, `~strike~`, `` `code` ``)
//! and clickable `http://` / `https://` URL span parser with exact UTF-16 ranges for DirectWrite.

use crate::safety::validate_external_url;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpanKind {
    Bold,
    Italic,
    Strike,
    Code,
    Link(String),
    Mention,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextSpan {
    /// Start index in UTF-16 code units of `RichText::plain` (matches `DWRITE_TEXT_RANGE`).
    pub utf16_start: u32,
    /// Length in UTF-16 code units of `RichText::plain`.
    pub utf16_len: u32,
    pub kind: SpanKind,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RichText {
    pub plain: String,
    pub spans: Vec<TextSpan>,
}

impl RichText {
    pub fn has_links(&self) -> bool {
        self.spans.iter().any(|s| matches!(s.kind, SpanKind::Link(_)))
    }
}

/// Parses WhatsApp inline formatting and clickable HTTP(S) URLs into display text + UTF-16 spans.
pub fn parse_whatsapp_text(raw: &str) -> RichText {
    if raw.is_empty() {
        return RichText::default();
    }
    let mut plain = String::with_capacity(raw.len());
    let mut spans = Vec::new();
    let mut utf16_pos: u32 = 0;

    parse_segment(raw, &mut plain, &mut spans, &mut utf16_pos, true);
    RichText { plain, spans }
}

fn push_str(out: &mut String, utf16_pos: &mut u32, s: &str) {
    out.push_str(s);
    *utf16_pos += s.encode_utf16().count() as u32;
}

fn push_char(out: &mut String, utf16_pos: &mut u32, c: char) {
    out.push(c);
    *utf16_pos += c.len_utf16() as u32;
}

fn parse_segment(
    src: &str,
    out: &mut String,
    spans: &mut Vec<TextSpan>,
    utf16_pos: &mut u32,
    allow_styles: bool,
) {
    let bytes = src.as_bytes();
    let mut i = 0usize;

    while i < src.len() {
        // 1. Fenced code block ```...```
        if allow_styles
            && src[i..].starts_with("```")
            && let Some(rel_end) = src[i + 3..].find("```")
            && rel_end > 0
        {
            let inner = &src[i + 3..i + 3 + rel_end];
            let start = *utf16_pos;
            push_str(out, utf16_pos, inner);
            let len = *utf16_pos - start;
            if len > 0 {
                spans.push(TextSpan {
                    utf16_start: start,
                    utf16_len: len,
                    kind: SpanKind::Code,
                });
            }
            i += 6 + rel_end;
            continue;
        }

        // 2. Inline code `...` (single line)
        if allow_styles
            && bytes[i] == b'`'
            && let Some(rel_end) = find_inline_code_end(&src[i + 1..])
        {
            let inner = &src[i + 1..i + 1 + rel_end];
            let start = *utf16_pos;
            push_str(out, utf16_pos, inner);
            let len = *utf16_pos - start;
            if len > 0 {
                spans.push(TextSpan {
                    utf16_start: start,
                    utf16_len: len,
                    kind: SpanKind::Code,
                });
            }
            i += 2 + rel_end;
            continue;
        }

        // 3. Clickable HTTP/HTTPS URL (keep underscores/asterisks inside URLs untouched!)
        if (src[i..].starts_with("https://")
            || src[i..].starts_with("http://")
            || src[i..].starts_with("HTTPS://")
            || src[i..].starts_with("HTTP://"))
            && is_url_start_boundary(src, i)
        {
            let raw_end = find_url_end(src, i);
            let candidate = trim_url_trailing_punct(&src[i..raw_end]);
            if let Some(valid) = validate_external_url(candidate) {
                let start = *utf16_pos;
                push_str(out, utf16_pos, valid);
                let len = *utf16_pos - start;
                spans.push(TextSpan {
                    utf16_start: start,
                    utf16_len: len,
                    kind: SpanKind::Link(valid.to_owned()),
                });
                i += valid.len();
                continue;
            }
        }

        // 3b. Group @mention token (`@Nama`, `@628...`) preceded by start or whitespace (never matches email addresses)
        if bytes[i] == b'@' && is_mention_start_boundary(src, i) {
            let end = find_mention_end(src, i + 1);
            if end > i + 1 {
                let token = &src[i..end];
                let start = *utf16_pos;
                push_str(out, utf16_pos, token);
                let len = *utf16_pos - start;
                spans.push(TextSpan {
                    utf16_start: start,
                    utf16_len: len,
                    kind: SpanKind::Mention,
                });
                i = end;
                continue;
            }
        }

        // 4. WhatsApp inline styles: *bold*, _italic_, ~strike~
        if allow_styles && matches!(bytes[i], b'*' | b'_' | b'~') {
            let marker = bytes[i];
            if is_delim_open_boundary(src, i)
                && let Some(rel_end) = find_closing_marker(&src[i + 1..], marker)
            {
                let inner = &src[i + 1..i + 1 + rel_end];
                let start = *utf16_pos;
                parse_segment(inner, out, spans, utf16_pos, true);
                let len = *utf16_pos - start;
                if len > 0 {
                    let kind = match marker {
                        b'*' => SpanKind::Bold,
                        b'_' => SpanKind::Italic,
                        _ => SpanKind::Strike,
                    };
                    spans.push(TextSpan {
                        utf16_start: start,
                        utf16_len: len,
                        kind,
                    });
                }
                i += 2 + rel_end;
                continue;
            }
        }

        let ch = src[i..].chars().next().unwrap();
        push_char(out, utf16_pos, ch);
        i += ch.len_utf8();
    }
}

fn find_inline_code_end(rest: &str) -> Option<usize> {
    for (idx, ch) in rest.char_indices() {
        if ch == '\n' {
            return None;
        }
        if ch == '`' {
            return (idx > 0).then_some(idx);
        }
    }
    None
}

fn is_mention_start_boundary(src: &str, idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let Some(prev) = src[..idx].chars().next_back() else {
        return true;
    };
    prev.is_whitespace() || matches!(prev, '(' | '[' | '{' | ',' | ':' | ';')
}

fn find_mention_end(src: &str, start: usize) -> usize {
    let mut end = start;
    for (rel, ch) in src[start..].char_indices() {
        if ch.is_alphanumeric() || matches!(ch, '_' | '.' | '-' | '+') {
            end = start + rel + ch.len_utf8();
        } else {
            break;
        }
    }
    // Strip trailing sentence punctuation (e.g. `@Budi.`)
    while end > start {
        let Some(last) = src[start..end].chars().next_back() else {
            break;
        };
        if matches!(last, '.' | '-' | '+') {
            end -= last.len_utf8();
        } else {
            break;
        }
    }
    end
}

fn is_url_start_boundary(src: &str, idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let Some(prev) = src[..idx].chars().next_back() else {
        return true;
    };
    !prev.is_alphanumeric()
}

fn find_url_end(src: &str, start: usize) -> usize {
    let mut end = start;
    for (rel, ch) in src[start..].char_indices() {
        if ch.is_whitespace() || ch.is_control() || matches!(ch, '<' | '>' | '"' | '\'' | '`') {
            return start + rel;
        }
        end = start + rel + ch.len_utf8();
    }
    end
}

fn trim_url_trailing_punct(mut s: &str) -> &str {
    loop {
        let Some(last) = s.chars().next_back() else {
            break;
        };
        let should_trim = match last {
            '.' | ',' | ';' | ':' | '!' | '?' => true,
            ')' => {
                let open = s.bytes().filter(|&b| b == b'(').count();
                let close = s.bytes().filter(|&b| b == b')').count();
                close > open
            }
            ']' => {
                let open = s.bytes().filter(|&b| b == b'[').count();
                let close = s.bytes().filter(|&b| b == b']').count();
                close > open
            }
            '*' | '_' | '~' => true,
            _ => false,
        };
        if should_trim {
            s = &s[..s.len() - last.len_utf8()];
        } else {
            break;
        }
    }
    s
}

fn is_delim_open_boundary(src: &str, idx: usize) -> bool {
    let prev_ok = if idx == 0 {
        true
    } else {
        src[..idx]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric())
    };
    if !prev_ok {
        return false;
    }
    src[idx + 1..]
        .chars()
        .next()
        .is_some_and(|c| !c.is_whitespace() && c != '\n' && c as u32 != src.as_bytes()[idx] as u32)
}

fn find_closing_marker(rest: &str, marker: u8) -> Option<usize> {
    let marker_ch = marker as char;
    for (idx, ch) in rest.char_indices() {
        if ch == '\n' {
            return None;
        }
        if ch == marker_ch && idx > 0 {
            let prev = rest[..idx].chars().next_back()?;
            if prev.is_whitespace() {
                continue;
            }
            let after = &rest[idx + 1..];
            let next_ok = after.chars().next().is_none_or(|c| !c.is_alphanumeric());
            if next_ok {
                return Some(idx);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_whatsapp_styles_nested_and_preserves_snake_case() {
        let rt = parse_whatsapp_text(
            "Halo *tebal*, _miring_, ~coret~, `kode_1`, *_keduanya_* dan nama_var_biasa",
        );
        assert_eq!(
            rt.plain,
            "Halo tebal, miring, coret, kode_1, keduanya dan nama_var_biasa"
        );
        assert!(rt.spans.iter().any(|s| s.kind == SpanKind::Bold));
        assert!(rt.spans.iter().any(|s| s.kind == SpanKind::Italic));
        assert!(rt.spans.iter().any(|s| s.kind == SpanKind::Strike));
        assert!(rt.spans.iter().any(|s| s.kind == SpanKind::Code));
        // `nama_var_biasa` must NOT produce an italic span.
        let italic_count = rt
            .spans
            .iter()
            .filter(|s| s.kind == SpanKind::Italic)
            .count();
        assert_eq!(italic_count, 2); // `miring` + `keduanya`
    }

    #[test]
    fn parses_urls_with_underscores_and_trims_sentence_punctuation() {
        let rt = parse_whatsapp_text(
            "Lihat (https://example.com/a_b_c?x=1), lalu buka https://rust-lang.org.",
        );
        assert_eq!(
            rt.plain,
            "Lihat (https://example.com/a_b_c?x=1), lalu buka https://rust-lang.org."
        );
        let links: Vec<&str> = rt
            .spans
            .iter()
            .filter_map(|s| match &s.kind {
                SpanKind::Link(u) => Some(u.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            links,
            vec!["https://example.com/a_b_c?x=1", "https://rust-lang.org"]
        );
    }

    #[test]
    fn utf16_offsets_handle_surrogate_pair_emojis() {
        // 🔥 is 2 UTF-16 code units.
        let rt = parse_whatsapp_text("🔥 *wow*");
        assert_eq!(rt.plain, "🔥 wow");
        let bold = rt.spans.iter().find(|s| s.kind == SpanKind::Bold).unwrap();
        assert_eq!(bold.utf16_start, 3); // 2 (🔥) + 1 (space)
        assert_eq!(bold.utf16_len, 3); // "wow"
    }
}
