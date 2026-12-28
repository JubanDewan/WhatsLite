//! Security validation at the boundary between untrusted WhatsApp messages and Windows shell handlers.

use std::path::Path;

use crate::model::normalize_phone_digits;

/// Parsed target from a `whatsapp://`, `wa.me/`, `api.whatsapp.com/send`, or bare CLI phone argument.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeepLinkTarget {
    /// International phone digits without `+` (e.g. `6281234567890`).
    pub phone: String,
    /// Optional decoded draft text to pre-fill in the composer (never auto-sent).
    pub text: Option<String>,
}

/// Decodes `%XX` and `+` query-string escapes safely into UTF-8 (strips control chars except newline/tab).
pub fn percent_decode_utf8(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    let decoded = String::from_utf8_lossy(&out);
    decoded
        .chars()
        .filter(|&c| c == '\n' || c == '\t' || !c.is_control())
        .take(4096)
        .collect()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn parse_query_params(query: &str) -> (Option<String>, Option<String>) {
    let mut phone = None;
    let mut text = None;
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k.eq_ignore_ascii_case("phone") {
            let decoded = percent_decode_utf8(v);
            if let Some(d) = normalize_phone_digits(&decoded) {
                phone = Some(d);
            }
        } else if k.eq_ignore_ascii_case("text") {
            let decoded = percent_decode_utf8(v).trim().to_owned();
            if !decoded.is_empty() {
                text = Some(decoded);
            }
        }
    }
    (phone, text)
}

/// Parses a `whatsapp://send?...`, `https://wa.me/<phone>?text=...`, `https://api.whatsapp.com/send?...`,
/// or bare CLI phone argument (`0812...` / `+62812...`) into a safe local chat open target.
pub fn parse_whatsapp_target(raw: &str) -> Option<DeepLinkTarget> {
    let s = raw.trim().trim_matches('"').trim();
    if s.is_empty() || s.len() > 4096 {
        return None;
    }
    let lower = s.to_ascii_lowercase();

    // 1. whatsapp://send?phone=...&text=... or whatsapp://send/628...
    if lower.starts_with("whatsapp://") {
        let rest = &s["whatsapp://".len()..];
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let (q_phone, q_text) = parse_query_params(query);
        let path_phone = path
            .trim_matches('/')
            .strip_prefix("send/")
            .or_else(|| path.trim_matches('/').strip_prefix("chat/"))
            .and_then(normalize_phone_digits);
        let phone = q_phone.or(path_phone)?;
        return Some(DeepLinkTarget { phone, text: q_text });
    }

    // 2. https://wa.me/<phone>?text=... or wa.me/<phone>
    let after_scheme = if lower.starts_with("https://") {
        Some(&s["https://".len()..])
    } else if lower.starts_with("http://") {
        Some(&s["http://".len()..])
    } else if lower.starts_with("wa.me/") {
        Some(s)
    } else {
        None
    };

    if let Some(host_rest) = after_scheme {
        let (no_frag, _) = host_rest.split_once('#').unwrap_or((host_rest, ""));
        let (host_path, query) = no_frag.split_once('?').unwrap_or((no_frag, ""));
        let (host, path) = host_path.split_once('/').unwrap_or((host_path, ""));
        let host_l = host.to_ascii_lowercase();
        let (q_phone, q_text) = parse_query_params(query);

        if host_l == "wa.me" || host_l == "www.wa.me" {
            let seg = path.trim_matches('/').split('/').next().unwrap_or("");
            let phone = normalize_phone_digits(seg).or(q_phone)?;
            return Some(DeepLinkTarget { phone, text: q_text });
        }
        if matches!(
            host_l.as_str(),
            "api.whatsapp.com" | "web.whatsapp.com" | "whatsapp.com" | "www.whatsapp.com"
        ) {
            let first = path.trim_matches('/').split('/').next().unwrap_or("");
            if first.eq_ignore_ascii_case("send") {
                let phone = q_phone?;
                return Some(DeepLinkTarget { phone, text: q_text });
            }
        }
        return None;
    }

    // 3. Bare phone number passed directly on CLI (`whatslite 08123456789` or `+62812...`)
    if !s.contains("://") && !s.starts_with('-') {
        let valid_chars = s
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | ' ' | '(' | ')'));
        if valid_chars && let Some(phone) = normalize_phone_digits(s) {
            return Some(DeepLinkTarget { phone, text: None });
        }
    }
    None
}

/// Returns true when a clicked URL inside a message is a WhatsApp chat deep link (`wa.me` / `whatsapp://`).
pub fn is_whatsapp_chat_url(url: &str) -> bool {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    (lower.starts_with("whatsapp://")
        || lower.starts_with("https://wa.me/")
        || lower.starts_with("http://wa.me/")
        || lower.starts_with("https://api.whatsapp.com/send")
        || lower.starts_with("https://web.whatsapp.com/send"))
        && parse_whatsapp_target(trimmed).is_some()
}

/// Unicode bidirectional/zero-width characters that can disguise malicious filenames
/// (e.g. `invoice\u{202E}fdp.exe`).
pub fn is_disguising_char(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
    )
}

/// Produces a safe single-segment filename with path traversal, Windows reserved characters,
/// control characters, and BiDi overrides removed.
pub fn sanitize_filename(raw: &str, fallback_stem: &str, fallback_ext: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();
    let mut cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_control()
                || is_disguising_char(c)
                || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            {
                '_'
            } else {
                c
            }
        })
        .collect();
    // Prevent Windows trailing dots/spaces or traversal markers.
    while cleaned.starts_with('.') {
        cleaned.remove(0);
    }
    while cleaned.ends_with(['.', ' ']) {
        cleaned.pop();
    }
    if cleaned.is_empty() || is_windows_reserved_stem(&cleaned) {
        if fallback_ext.is_empty() {
            return fallback_stem.to_owned();
        }
        return format!("{fallback_stem}.{fallback_ext}");
    }
    if cleaned.len() > 120 {
        cleaned.truncate(120);
        while !cleaned.is_char_boundary(cleaned.len()) {
            cleaned.pop();
        }
    }
    cleaned
}

fn is_windows_reserved_stem(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Allowlist of safe document/media extensions that may be launched directly in their default viewer.
/// Executables, scripts, installers, shortcuts, and macro-enabled files must be revealed in Explorer instead.
pub fn can_open_attachment(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "jpg"
            | "jpeg"
            | "png"
            | "gif"
            | "webp"
            | "bmp"
            | "tif"
            | "tiff"
            | "mp4"
            | "m4v"
            | "mov"
            | "webm"
            | "mkv"
            | "mp3"
            | "m4a"
            | "aac"
            | "ogg"
            | "opus"
            | "wav"
            | "flac"
            | "pdf"
            | "txt"
            | "csv"
            | "docx"
            | "xlsx"
            | "pptx"
            | "odt"
            | "ods"
            | "odp"
            | "rtf"
    )
}

/// Validates an external URL extracted from an untrusted message before handing it to Windows shell.
/// Only `http://` and `https://` URLs with a non-empty host and no control/whitespace/quote characters are accepted.
pub fn validate_external_url(raw: &str) -> Option<&str> {
    let url = raw.trim();
    if url.len() < 10 || url.len() > 2048 {
        return None;
    }
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .or_else(|| url.strip_prefix("HTTPS://"))
        .or_else(|| url.strip_prefix("HTTP://"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() || host.starts_with('.') || host.ends_with('.') || !host.contains('.') {
        return None;
    }
    if url.chars().any(|c| {
        c.is_control()
            || c.is_whitespace()
            || is_disguising_char(c)
            || matches!(c, '"' | '\'' | '<' | '>' | '`')
    }) {
        return None;
    }
    Some(url)
}

/// Maps common MIME types to a safe default file extension.
pub fn ext_for_mime(mime: &str) -> &'static str {
    let base = mime.split(';').next().unwrap_or("").trim();
    match base {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "application/pdf" => "pdf",
        "text/plain" => "txt",
        "audio/ogg" | "audio/opus" => "ogg",
        "audio/mpeg" => "mp3",
        "audio/mp4" => "m4a",
        "video/mp4" => "mp4",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
        _ => "bin",
    }
}

/// Infers MIME type and whether to send a local file as an inline image or document.
pub fn classify_upload_file(path: &Path) -> (&'static str, bool) {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" => ("image/jpeg", true),
        "png" => ("image/png", true),
        "webp" => ("image/webp", true),
        "pdf" => ("application/pdf", false),
        "txt" | "log" | "md" => ("text/plain", false),
        "csv" => ("text/csv", false),
        "zip" => ("application/zip", false),
        "docx" => (
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            false,
        ),
        "xlsx" => (
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            false,
        ),
        "mp4" => ("video/mp4", false),
        "mp3" => ("audio/mpeg", false),
        "ogg" => ("audio/ogg", false),
        _ => ("application/octet-stream", false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filename_sanitizer_blocks_bidi_and_traversal() {
        assert_eq!(
            sanitize_filename("../../evil\u{202E}fdp.exe", "file", "bin"),
            "evil_fdp.exe"
        );
        assert_eq!(sanitize_filename("CON.txt", "file", "txt"), "file.txt");
        assert_eq!(sanitize_filename("report 2026.pdf", "f", "bin"), "report 2026.pdf");
    }

    #[test]
    fn extension_allowlist_blocks_executables() {
        assert!(can_open_attachment(Path::new("photo.jpg")));
        assert!(can_open_attachment(Path::new("invoice.PDF")));
        for dangerous in [
            "run.exe",
            "install.msi",
            "script.ps1",
            "run.bat",
            "link.lnk",
            "macro.docm",
            "screen.scr",
            "noext",
        ] {
            assert!(!can_open_attachment(Path::new(dangerous)), "{dangerous}");
        }
    }

    #[test]
    fn external_url_validator_allows_only_safe_http_https() {
        assert_eq!(
            validate_external_url("https://example.com/path?a=1&b=2#top"),
            Some("https://example.com/path?a=1&b=2#top")
        );
        assert_eq!(
            validate_external_url("http://sub.domain.co.id"),
            Some("http://sub.domain.co.id")
        );
        for bad in [
            "file:///C:/Windows/system32/cmd.exe",
            "javascript:alert(1)",
            "ms-msdt:/id",
            "https://localhost",
            "https://evil.com/\" --flag",
            "https://evil.com/a b",
            "ftp://files.example.com/a.zip",
        ] {
            assert!(validate_external_url(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn whatsapp_deep_links_and_cli_numbers_parse_safely() {
        assert_eq!(
            parse_whatsapp_target("https://wa.me/6281234567890?text=Halo%20dunia%21"),
            Some(DeepLinkTarget {
                phone: "6281234567890".into(),
                text: Some("Halo dunia!".into()),
            })
        );
        assert_eq!(
            parse_whatsapp_target("whatsapp://send?phone=%2B628111222333&text=Tes+spasi"),
            Some(DeepLinkTarget {
                phone: "628111222333".into(),
                text: Some("Tes spasi".into()),
            })
        );
        assert_eq!(
            parse_whatsapp_target("https://api.whatsapp.com/send?phone=081234567890&text=Pagi"),
            Some(DeepLinkTarget {
                phone: "6281234567890".into(),
                text: Some("Pagi".into()),
            })
        );
        assert_eq!(
            parse_whatsapp_target("0812-3456-7890"),
            Some(DeepLinkTarget {
                phone: "6281234567890".into(),
                text: None,
            })
        );
        assert!(parse_whatsapp_target("https://wa.me/message/ABC123").is_none());
        assert!(parse_whatsapp_target("https://example.com/6281234567890").is_none());
        assert!(parse_whatsapp_target("whatsapp://send?text=no_phone").is_none());
        assert!(is_whatsapp_chat_url("https://wa.me/6281234567890"));
        assert!(!is_whatsapp_chat_url("https://example.com"));
    }
}
