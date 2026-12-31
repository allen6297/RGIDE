//! Lucide icons for RGIDE, served beside the component icon bundle.

use std::borrow::Cow;
use std::path::Path;

use gpui::{AssetSource, Result, SharedString};
use gpui_component::Icon;
use gpui_icons::{LucideAssetSource, LucideIcon};
use gpui_kit_assets::Assets;

/// Component icons stay under `icons/`. Lucide icons from `gpui-icons` stay under
/// `icons/lucide/`, so the two bundles do not share asset paths.
pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = LucideAssetSource.load(path)? {
            return Ok(Some(bytes));
        }
        Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut names = LucideAssetSource.list(path)?;
        names.extend(Assets.list(path)?);
        names.sort();
        names.dedup();
        Ok(names)
    }
}

/// A component icon that draws one embedded Lucide SVG.
pub fn lucide(icon: LucideIcon) -> Icon {
    Icon::empty().path(icon.asset_path())
}

/// Folder and file-type icon for the explorer and editor tabs.
pub fn file_icon(path: &Path, folder: bool, expanded: bool) -> LucideIcon {
    if folder {
        return if expanded {
            LucideIcon::FolderOpen
        } else {
            LucideIcon::Folder
        };
    }
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "rg" | "rs" | "c" | "h" | "cpp" | "cc" | "hpp" | "lua" | "html" | "htm" => {
            LucideIcon::FileCode
        }
        "md" | "markdown" | "txt" => LucideIcon::FileText,
        "json" | "toml" => LucideIcon::FileCode,
        "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "bmp" | "ico" => LucideIcon::Image,
        _ => LucideIcon::File,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AssetSource;

    #[test]
    fn lucide_assets_stay_in_their_own_namespace() {
        assert_eq!(LucideIcon::Folder.asset_path(), "icons/lucide/folder.svg");
        assert!(
            LucideAssetSource
                .load("icons/folder.svg")
                .unwrap()
                .is_none()
        );
        assert!(
            LucideAssetSource
                .load("icons/lucide/folder.svg")
                .unwrap()
                .is_some()
        );
        assert!(Assets.load("icons/folder.svg").unwrap().is_some());
        let kit = Assets.load("icons/lucide/folder.svg");
        assert!(kit.is_err() || matches!(kit, Ok(None)));
        assert!(AppAssets.load("icons/lucide/folder.svg").unwrap().is_some());
        assert!(AppAssets.load("icons/folder.svg").unwrap().is_some());
    }

    #[test]
    fn file_icons_follow_folder_state_and_extension() {
        assert_eq!(file_icon(Path::new("src"), true, false), LucideIcon::Folder);
        assert_eq!(
            file_icon(Path::new("src"), true, true),
            LucideIcon::FolderOpen
        );
        assert_eq!(
            file_icon(Path::new("main.rg"), false, false),
            LucideIcon::FileCode
        );
        assert_eq!(
            file_icon(Path::new("README.md"), false, false),
            LucideIcon::FileText
        );
        assert_eq!(
            file_icon(Path::new("logo.png"), false, false),
            LucideIcon::Image
        );
        assert_eq!(
            file_icon(Path::new("notes"), false, false),
            LucideIcon::File
        );
    }
}
