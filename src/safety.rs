//! Security validation at the boundary between untrusted WhatsApp messages and Windows shell handlers.

use std::path::Path;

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
}
