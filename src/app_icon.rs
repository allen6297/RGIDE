//! Application icon used for the window and the packaged executable.

use std::sync::Arc;

/// PNG window icon. GPUI applies this on X11; Windows uses the executable resource.
pub const PNG: &[u8] = include_bytes!("../assets/rgide.png");

/// Decode the window icon. Returns `None` if the embedded PNG cannot be read.
pub fn window_icon() -> Option<Arc<image::RgbaImage>> {
    let image = image::load_from_memory(PNG).ok()?.into_rgba8();
    Some(Arc::new(image))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_icon_png_decodes_to_a_square() {
        let icon = window_icon().expect("embedded app icon");
        assert_eq!(icon.width(), 256);
        assert_eq!(icon.height(), 256);
        assert!(icon.pixels().any(|pixel| pixel.0[3] > 0));
    }
}
