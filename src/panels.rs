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
}
