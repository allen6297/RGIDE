//! Image file detection and metadata for the read-only viewer.

use std::fs;
use std::path::Path;
use std::time::SystemTime;

/// Raster and vector extensions the viewer opens instead of the text editor.
pub fn is_image_path(path: &Path) -> bool {
    matches!(
        extension(path).as_deref(),
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico")
    )
}

pub fn is_svg_path(path: &Path) -> bool {
    extension(path).as_deref() == Some("svg")
}

fn extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageMeta {
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    pub modified: Option<SystemTime>,
}

/// Read dimensions and size. Call this off the UI thread.
pub fn probe(path: &Path) -> Result<ImageMeta, String> {
    let metadata = fs::metadata(path).map_err(|err| format!("Could not read image: {err}"))?;
    if !metadata.is_file() {
        return Err("Image path is not a file.".into());
    }
    if metadata.len() > 128 * 1024 * 1024 {
        return Err("Image is larger than 128 MB.".into());
    }
    let bytes = fs::read(path).map_err(|err| format!("Could not read image: {err}"))?;
    let (width, height) = if is_svg_path(path) {
        svg_size(&bytes)?
    } else {
        raster_size(&bytes)?
    };
    if width == 0 || height == 0 {
        return Err("Image has no pixel size.".into());
    }
    Ok(ImageMeta {
        width,
        height,
        bytes: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

fn raster_size(bytes: &[u8]) -> Result<(u32, u32), String> {
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|err| format!("Unsupported or corrupt image: {err}"))?
        .into_dimensions()
        .map_err(|err| format!("Unsupported or corrupt image: {err}"))
}

fn svg_size(bytes: &[u8]) -> Result<(u32, u32), String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "SVG is not valid UTF-8.".to_string())?;
    let lower = text.to_ascii_lowercase();
    if !lower.contains("<svg") {
        return Err("SVG is missing an <svg> root.".into());
    }
    if let (Some(width), Some(height)) = (svg_length(text, "width"), svg_length(text, "height")) {
        return Ok((width, height));
    }
    if let Some(view) = svg_view_box(text) {
        return Ok(view);
    }
    Ok((300, 150))
}

fn svg_length(text: &str, name: &str) -> Option<u32> {
    let key = format!("{name}=");
    let start = text.to_ascii_lowercase().find(&key)? + key.len();
    let rest = text.get(start..)?.trim_start();
    let quote = rest.chars().next()?;
    let value = if quote == '"' || quote == '\'' {
        rest.get(1..)?.split(quote).next()?
    } else {
        rest.split(|ch: char| ch.is_whitespace() || ch == '>' || ch == '/')
            .next()?
    };
    let number: String = value
        .chars()
        .take_while(|ch| ch.is_ascii_digit() || *ch == '.')
        .collect();
    let parsed: f32 = number.parse().ok()?;
    (parsed > 0.0).then_some(parsed.round() as u32)
}

fn svg_view_box(text: &str) -> Option<(u32, u32)> {
    let lower = text.to_ascii_lowercase();
    let start = lower.find("viewbox=")? + "viewbox=".len();
    let rest = text.get(start..)?.trim_start();
    let quote = rest.chars().next()?;
    let value = if quote == '"' || quote == '\'' {
        rest.get(1..)?.split(quote).next()?
    } else {
        return None;
    };
    let parts: Vec<f32> = value
        .split(|ch: char| ch.is_whitespace() || ch == ',')
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse().ok())
        .collect();
    if parts.len() == 4 && parts[2] > 0.0 && parts[3] > 0.0 {
        Some((parts[2].round() as u32, parts[3].round() as u32))
    } else {
        None
    }
}

pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// Next zoom step. `None` means fit-to-window.
pub fn zoom_in(current: Option<f32>, fit_scale: f32) -> Option<f32> {
    let scale = current.unwrap_or(fit_scale.max(0.05));
    Some((scale * 1.25).min(32.0))
}

pub fn zoom_out(current: Option<f32>, fit_scale: f32) -> Option<f32> {
    let scale = current.unwrap_or(fit_scale.max(0.05));
    Some((scale / 1.25).max(0.05))
}

pub fn fit_scale(image_w: u32, image_h: u32, view_w: f32, view_h: f32) -> f32 {
    if image_w == 0 || image_h == 0 || view_w <= 1.0 || view_h <= 1.0 {
        return 1.0;
    }
    (view_w / image_w as f32)
        .min(view_h / image_h as f32)
        .max(0.01)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn recognizes_viewer_extensions() {
        assert!(is_image_path(Path::new("mark.PNG")));
        assert!(is_image_path(Path::new("photo.jpeg")));
        assert!(is_image_path(Path::new("icon.ico")));
        assert!(is_svg_path(Path::new("mark.svg")));
        assert!(!is_image_path(Path::new("main.rg")));
    }

    #[test]
    fn probes_the_sample_png_and_rejects_corrupt_bytes() {
        let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/sample/mark.png");
        let meta = probe(&sample).expect("sample png");
        assert_eq!((meta.width, meta.height), (48, 48));
        assert!(meta.bytes > 0);

        let dir = std::env::temp_dir().join("rgide-image-probe");
        let _ = fs::create_dir_all(&dir);
        let bad = dir.join("bad.png");
        let mut file = fs::File::create(&bad).unwrap();
        file.write_all(b"not an image").unwrap();
        let err = probe(&bad).unwrap_err();
        assert!(err.contains("corrupt") || err.contains("Unsupported"));
    }

    #[test]
    fn reads_svg_width_height_and_view_box() {
        assert_eq!(
            svg_size(br#"<svg width="64" height="32"></svg>"#).unwrap(),
            (64, 32)
        );
        assert_eq!(
            svg_size(br#"<svg viewBox="0 0 20 10"></svg>"#).unwrap(),
            (20, 10)
        );
        assert!(svg_size(b"<html></html>").is_err());
    }

    #[test]
    fn zoom_steps_leave_fit_mode() {
        assert_eq!(zoom_in(None, 0.5), Some(0.625));
        assert_eq!(zoom_out(Some(1.0), 1.0), Some(0.8));
        assert_eq!(fit_scale(200, 100, 100.0, 100.0), 0.5);
        assert_eq!(fit_scale(48, 48, 480.0, 480.0), 10.0);
    }
}
