//! File text loading that remembers the original line endings.

use std::fs;
use std::io;
use std::path::Path;

/// Line ending style of a file on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    Crlf,
}

impl LineEnding {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::Crlf => "\r\n",
        }
    }
}

/// Detect CRLF when the file contains any `\r\n` sequence.
pub fn detect_line_ending(text: &str) -> LineEnding {
    if text.contains("\r\n") {
        LineEnding::Crlf
    } else {
        LineEnding::Lf
    }
}

/// Convert CRLF and lone CR to LF for the editor buffer.
pub fn normalize_to_lf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Re-apply a file's original line endings to LF-normalized text.
pub fn apply_line_ending(text: &str, ending: LineEnding) -> String {
    let lf = normalize_to_lf(text);
    match ending {
        LineEnding::Lf => lf,
        LineEnding::Crlf => lf.replace('\n', "\r\n"),
    }
}

/// Read a UTF-8 file and return LF-normalized text plus the original endings.
pub fn read_normalized(path: &Path) -> io::Result<(String, LineEnding)> {
    let raw = fs::read_to_string(path)?;
    let ending = detect_line_ending(&raw);
    Ok((normalize_to_lf(&raw), ending))
}

/// Write LF-normalized text using the original line endings.
pub fn write_with_ending(path: &Path, text: &str, ending: LineEnding) -> io::Result<()> {
    fs::write(path, apply_line_ending(text, ending))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_file(name: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("rgide-text-{nanos}-{name}"))
    }

    #[test]
    fn detects_and_normalizes_crlf() {
        let raw = "mod main;\r\n\r\nimport util;\r\n";
        assert_eq!(detect_line_ending(raw), LineEnding::Crlf);
        assert_eq!(normalize_to_lf(raw), "mod main;\n\nimport util;\n");
        assert_eq!(
            apply_line_ending("mod main;\n\nimport util;\n", LineEnding::Crlf),
            raw
        );
    }

    #[test]
    fn lf_round_trip_is_unchanged() {
        let raw = "mod main;\n";
        assert_eq!(detect_line_ending(raw), LineEnding::Lf);
        assert_eq!(apply_line_ending(raw, LineEnding::Lf), raw);
    }

    #[test]
    fn save_preserves_crlf_endings() {
        let path = temp_file("main.rg");
        fs::write(&path, "fn main(): Int {\r\n    return 0;\r\n}\r\n").unwrap();
        let (text, ending) = read_normalized(&path).unwrap();
        assert_eq!(ending, LineEnding::Crlf);
        assert_eq!(text, "fn main(): Int {\n    return 0;\n}\n");
        write_with_ending(&path, &text, ending).unwrap();
        let saved = fs::read(&path).unwrap();
        assert_eq!(saved, b"fn main(): Int {\r\n    return 0;\r\n}\r\n");
        let _ = fs::remove_file(path);
    }

    #[test]
    fn save_preserves_lf_endings() {
        let path = temp_file("util.rg");
        fs::write(&path, "mod util;\n").unwrap();
        let (_text, ending) = read_normalized(&path).unwrap();
        assert_eq!(ending, LineEnding::Lf);
        write_with_ending(&path, "mod util;\nfn greet() {}\n", ending).unwrap();
        let saved = fs::read(&path).unwrap();
        assert_eq!(saved, b"mod util;\nfn greet() {}\n");
        let _ = fs::remove_file(path);
    }
}
