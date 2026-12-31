//! Built-in activity views. Part 2 can register more views and languages here.

/// One activity-bar destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityView {
    Explorer,
    SourceControl,
    Debug,
    Outline,
    Extensions,
    Settings,
}

impl ActivityView {
    pub fn id(self) -> &'static str {
        match self {
            Self::Explorer => "explorer",
            Self::SourceControl => "source-control",
            Self::Debug => "debug",
            Self::Outline => "outline",
            Self::Extensions => "extensions",
            Self::Settings => "settings",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Explorer => "Explorer",
            Self::SourceControl => "Source Control",
            Self::Debug => "Debug",
            Self::Outline => "Outline",
            Self::Extensions => "Extensions",
            Self::Settings => "Settings",
        }
    }
}

/// Views the activity bar shows. Extension views are appended later.
pub fn builtin_views() -> &'static [ActivityView] {
    &[
        ActivityView::Explorer,
        ActivityView::SourceControl,
        ActivityView::Debug,
        ActivityView::Outline,
        ActivityView::Extensions,
        ActivityView::Settings,
    ]
}

/// Placeholder registry for a later WebAssembly extension API.
#[derive(Debug, Default)]
pub struct ExtensionRegistry {
    pub buttons: Vec<ExtensionButton>,
    pub languages: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionButton {
    pub id: String,
    pub label: String,
}

impl ExtensionRegistry {
    pub fn register_button(&mut self, id: impl Into<String>, label: impl Into<String>) {
        self.buttons.push(ExtensionButton {
            id: id.into(),
            label: label.into(),
        });
    }

    pub fn register_language(&mut self, id: impl Into<String>) {
        self.languages.push(id.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_bar_lists_the_phase_three_views() {
        let labels: Vec<_> = builtin_views().iter().map(|view| view.label()).collect();
        assert_eq!(
            labels,
            [
                "Explorer",
                "Source Control",
                "Debug",
                "Outline",
                "Extensions",
                "Settings"
            ]
        );
    }

    #[test]
    fn registry_accepts_a_future_button_and_language() {
        let mut registry = ExtensionRegistry::default();
        registry.register_button("fmt", "Format");
        registry.register_language("rosegold");
        assert_eq!(registry.buttons[0].label, "Format");
        assert_eq!(registry.languages, ["rosegold"]);
    }
}
