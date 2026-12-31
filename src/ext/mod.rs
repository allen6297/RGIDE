//! WebAssembly extensions: manifest, sandboxed host, and install state.

pub mod host;
pub mod install;
pub mod language;
pub mod manifest;

use self::host::Registrations;
use self::install::InstalledExtension;
use rgide_ext_api::{Language, MenuTarget};
use std::path::Path;

/// Commands, buttons, menus, and languages from every enabled extension that loaded.
#[derive(Debug, Clone, Default)]
pub struct ExtensionCatalog {
    pub extensions: Vec<InstalledExtension>,
}

impl ExtensionCatalog {
    pub fn reload() -> Self {
        Self {
            extensions: install::load_all(),
        }
    }

    pub fn toolbar_buttons(&self) -> Vec<(String, String, String)> {
        let mut buttons = Vec::new();
        for extension in &self.extensions {
            if !extension.enabled || extension.error.is_some() {
                continue;
            }
            for button in &extension.registrations.toolbar {
                buttons.push((
                    format!("{}:{}", extension.manifest.id, button.id),
                    button.label.clone(),
                    button.command.clone(),
                ));
            }
        }
        buttons
    }

    pub fn menu_items(&self, target: MenuTarget) -> Vec<(String, String)> {
        let mut items = Vec::new();
        for extension in &self.extensions {
            if !extension.enabled || extension.error.is_some() {
                continue;
            }
            for item in &extension.registrations.menus {
                if item.target == target {
                    items.push((item.label.clone(), item.command.clone()));
                }
            }
        }
        items
    }

    pub fn commands(&self) -> Vec<(String, String)> {
        let mut commands = Vec::new();
        for extension in &self.extensions {
            if !extension.enabled || extension.error.is_some() {
                continue;
            }
            for command in &extension.registrations.commands {
                commands.push((command.title.clone(), command.id.clone()));
            }
        }
        commands
    }

    pub fn languages(&self) -> Vec<Language> {
        let mut languages = Vec::new();
        for extension in &self.extensions {
            if !extension.enabled || extension.error.is_some() {
                continue;
            }
            languages.extend(extension.registrations.languages.iter().cloned());
        }
        languages
    }

    pub fn language_for_path(&self, path: &Path) -> Option<String> {
        let languages = self.languages();
        let ext = path.extension()?.to_str()?;
        languages.iter().find_map(|language| {
            language
                .extensions
                .iter()
                .any(|item| item.eq_ignore_ascii_case(ext))
                .then(|| language::editor_language_name(language))
        })
    }

    pub fn run_command(
        &self,
        command: &str,
        document: &str,
        path: &str,
    ) -> Result<(Option<String>, Option<String>), String> {
        for extension in &self.extensions {
            if !extension.enabled || extension.error.is_some() {
                continue;
            }
            let owns = extension
                .registrations
                .commands
                .iter()
                .any(|item| item.id == command)
                || extension
                    .registrations
                    .toolbar
                    .iter()
                    .any(|item| item.command == command)
                || extension
                    .registrations
                    .menus
                    .iter()
                    .any(|item| item.command == command);
            if !owns {
                continue;
            }
            let result =
                host::run_command(&extension.dir, &extension.manifest, command, document, path)?;
            return Ok((result.document, result.registrations.status));
        }
        Err(format!("No enabled extension provides command {command}"))
    }
}

pub fn registrations_summary(registrations: &Registrations) -> String {
    format!(
        "{} commands, {} languages",
        registrations.commands.len(),
        registrations.languages.len()
    )
}
