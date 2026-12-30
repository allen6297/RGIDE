//! Register the RoseGold grammar with gpui-component.

use crate::grammar::{self, HIGHLIGHTS_QUERY, LANGUAGE_NAME};
use gpui_component::highlighter::{LanguageConfig, LanguageRegistry};

pub fn register_rosegold() {
    let config = LanguageConfig::new(
        LANGUAGE_NAME,
        grammar::language(),
        vec![],
        HIGHLIGHTS_QUERY,
        "",
        "",
    );
    LanguageRegistry::singleton().register(LANGUAGE_NAME, &config);
}
