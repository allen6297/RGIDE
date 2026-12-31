//! Markdown and HTML preview helpers. Rendering stays in the GPUI text view.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Resolve a Markdown image or link against the file that contains it.
pub fn resolve_relative(document: &Path, uri: &str) -> PathBuf {
    let trimmed = uri.trim();
    if is_remote_or_data(trimmed) {
        return PathBuf::from(trimmed);
    }
    if let Some(path) = crate::uri::uri_to_path(trimmed) {
        return path;
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return path.to_path_buf();
    }
    let base = document.parent().unwrap_or_else(|| Path::new("."));
    base.join(trimmed)
}

pub fn is_remote_or_data(uri: &str) -> bool {
    let trimmed = uri.trim();
    trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("data:")
}

/// Image source for a Markdown or HTML preview.
///
/// `data:` and `http(s)` URLs are returned unchanged so the preview can decode
/// inline images and, when a fetch fails, show its broken-image placeholder.
/// Local paths, including `file:` URIs, resolve against the document.
pub fn preview_image_source(document: &Path, uri: &str) -> gpui::ImageSource {
    let trimmed = uri.trim();
    if is_remote_or_data(trimmed) {
        return gpui::ImageSource::from(trimmed.to_string());
    }
    resolve_relative(document, trimmed).into()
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
        let absolute = if cfg!(windows) {
            r"C:\proj\logo.png"
        } else {
            "/proj/logo.png"
        };
        assert_eq!(resolve_relative(doc, absolute), PathBuf::from(absolute));
    }

    #[test]
    fn file_uris_become_local_paths() {
        let doc = Path::new("/proj/docs/guide.md");
        #[cfg(windows)]
        {
            assert_eq!(
                resolve_relative(doc, "file:///C:/proj/mark.png"),
                PathBuf::from(r"C:\proj\mark.png")
            );
        }
        #[cfg(not(windows))]
        {
            assert_eq!(
                resolve_relative(doc, "file:///proj/mark.png"),
                PathBuf::from("/proj/mark.png")
            );
        }
    }

    #[test]
    fn preview_sources_keep_remote_urls_and_local_paths() {
        let doc = Path::new("/proj/docs/guide.md");
        let remote = preview_image_source(doc, "https://example.com/a.png");
        let local = preview_image_source(doc, "mark.png");
        assert!(matches!(remote, gpui::ImageSource::Resource(_)));
        assert!(matches!(local, gpui::ImageSource::Resource(_)));
    }
}
