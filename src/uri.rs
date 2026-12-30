//! `file:` URIs for the language server.

use std::path::{Path, PathBuf};

/// Convert a filesystem path to a `file:` URI.
pub fn path_to_uri(path: &Path) -> String {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let simplified = simplify_windows_path(&absolute);
    file_uri_from_path_str(&simplified.to_string_lossy(), cfg!(windows))
}

/// Convert a `file:` URI back to a filesystem path.
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let path = file_uri_to_path_str(uri, cfg!(windows))?;
    Some(PathBuf::from(path))
}

/// Strip Windows verbatim prefixes such as `\\?\C:\...` and `\\?\UNC\server\share`.
pub fn simplify_windows_path(path: &Path) -> PathBuf {
    simplify_windows_path_str(&path.to_string_lossy())
        .map(PathBuf::from)
        .unwrap_or_else(|| path.to_path_buf())
}

fn simplify_windows_path_str(path: &str) -> Option<String> {
    let normalized = path.replace('/', "\\");
    if let Some(rest) = normalized.strip_prefix(r"\\?\UNC\") {
        return Some(format!(r"\\{rest}"));
    }
    if let Some(rest) = normalized.strip_prefix(r"\\?\") {
        return Some(rest.to_string());
    }
    None
}

/// Convert a path string to a `file:` URI.
///
/// `windows` selects drive-letter handling so the conversion can be unit-tested
/// on every platform.
pub fn file_uri_from_path_str(path: &str, windows: bool) -> String {
    let simplified = simplify_windows_path_str(path).unwrap_or_else(|| path.to_string());
    let mut raw = simplified.replace('\\', "/");
    if windows && raw.starts_with("//") {
        // UNC path: file://server/share/...
        return format!("file:{}", encode_path(&raw));
    }
    if windows && is_windows_drive_path(&raw) {
        raw = format!("/{raw}");
    }
    format!("file://{}", encode_path(&raw))
}

/// Convert a `file:` URI to a path string.
pub fn file_uri_to_path_str(uri: &str, windows: bool) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let decoded = decode_path(rest);
    if windows {
        return Some(windows_uri_path_to_fs(&decoded));
    }
    Some(decoded)
}

fn windows_uri_path_to_fs(decoded: &str) -> String {
    let mut path = decoded.replace('\\', "/");
    if let Some(rest) = path.strip_prefix("//?/UNC/") {
        path = format!("//{rest}");
    } else if let Some(rest) = path.strip_prefix("//?/") {
        path = rest.to_string();
    } else if let Some(rest) = path.strip_prefix("/?/") {
        path = rest.to_string();
    } else if let Some(rest) = path.strip_prefix("?/") {
        path = rest.to_string();
    }
    if path.starts_with('/') && is_windows_drive_path(&path[1..]) {
        path = path[1..].to_string();
    }
    path.replace('/', "\\")
}

fn is_windows_drive_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn encode_path(path: &str) -> String {
    let mut out = String::new();
    for b in path.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b':' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn decode_path(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&path[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_spaces() {
        let uri = path_to_uri(Path::new("/tmp/my file.rg"));
        assert!(uri.starts_with("file://"));
        assert!(uri.contains("my%20file.rg"));
        let path = uri_to_path(&uri).unwrap();
        assert!(path.ends_with("my file.rg"));
    }

    #[test]
    fn windows_drive_path_becomes_file_uri() {
        let uri = file_uri_from_path_str(r"C:\Users\monki\hello\main.rg", true);
        assert_eq!(uri, "file:///C:/Users/monki/hello/main.rg");
        let path = file_uri_to_path_str(&uri, true).unwrap();
        assert_eq!(path, r"C:\Users\monki\hello\main.rg");
    }

    #[test]
    fn windows_verbatim_path_does_not_leak_into_uri() {
        let uri = file_uri_from_path_str(r"\\?\C:\Users\monki\hello\main.rg", true);
        assert_eq!(uri, "file:///C:/Users/monki/hello/main.rg");
        assert!(!uri.contains("%3F"));
        assert!(!uri.contains("//?/"));
        let path = file_uri_to_path_str(&uri, true).unwrap();
        assert_eq!(path, r"C:\Users\monki\hello\main.rg");
    }

    #[test]
    fn windows_verbatim_uri_round_trips_to_drive_path() {
        let path = file_uri_to_path_str("file:////%3F/C:/Users/monki/hello/main.rg", true).unwrap();
        assert_eq!(path, r"C:\Users\monki\hello\main.rg");
        let path = file_uri_to_path_str("file:////?/C:/Users/monki/hello/util.rg", true).unwrap();
        assert_eq!(path, r"C:\Users\monki\hello\util.rg");
    }

    #[test]
    fn windows_unc_verbatim_path_becomes_unc_uri() {
        let uri = file_uri_from_path_str(r"\\?\UNC\server\share\main.rg", true);
        assert_eq!(uri, "file://server/share/main.rg");
    }

    #[cfg(windows)]
    #[test]
    fn windows_canonicalize_uri_uses_drive_letter_not_verbatim_prefix() {
        let dir = std::env::temp_dir().join("rgide-uri-win");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("main.rg");
        std::fs::write(&file, "mod main;\n").unwrap();
        let canonical = std::fs::canonicalize(&file).unwrap();
        assert!(
            canonical.to_string_lossy().starts_with(r"\\?\"),
            "Windows canonicalize should produce a verbatim path, got {}",
            canonical.display()
        );
        let uri = path_to_uri(&canonical);
        assert!(
            uri.starts_with("file:///"),
            "expected a drive-letter file URI, got {uri}"
        );
        assert!(
            !uri.contains("%3F") && !uri.contains("//?/"),
            "URI must not keep the verbatim prefix, got {uri}"
        );
        let round_trip = uri_to_path(&uri).unwrap();
        assert!(
            round_trip.ends_with("main.rg"),
            "round trip path should keep the file name, got {}",
            round_trip.display()
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
