//! Markdown and HTML preview helpers. Rendering stays in the GPUI text view.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Resolve a Markdown image or link against the file that contains it.
pub fn resolve_relative(document: &Path, uri: &str) -> PathBuf {
    let trimmed = uri.trim();
    if trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("data:")
        || trimmed.starts_with("file:")
    {
        return PathBuf::from(trimmed);
    }
    let base = document.parent().unwrap_or_else(|| Path::new("."));
    base.join(trimmed)
}

/// Open a local file in the desktop browser. Scripts in the in-editor preview do not run.
pub fn open_in_browser(path: &Path) -> Result<(), String> {
    let path = path.to_string_lossy();
    let mut command = if cfg!(target_os = "windows") {
        let mut command = Command::new("cmd");
        command.args(["/C", "start", "", path.as_ref()]);
        command
    } else if cfg!(target_os = "macos") {
        let mut command = Command::new("open");
        command.arg(path.as_ref());
        command
    } else {
        let mut command = Command::new("xdg-open");
        command.arg(path.as_ref());
        command
    };
    command
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("Could not open the browser: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_images_resolve_beside_the_markdown_file() {
        let doc = Path::new("/proj/docs/guide.md");
        assert_eq!(
            resolve_relative(doc, "img/logo.png"),
            PathBuf::from("/proj/docs/img/logo.png")
        );
        assert_eq!(
            resolve_relative(doc, "https://example.com/a.png"),
            PathBuf::from("https://example.com/a.png")
        );
    }
}
