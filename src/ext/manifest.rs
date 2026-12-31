//! Extension manifest: `rgide-extension.toml`.

use rgide_ext_api::{API_VERSION, Language};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};

pub const MANIFEST_NAME: &str = "rgide-extension.toml";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    /// Extension API version this package was built for.
    pub api: u32,
    /// Wasm file name, relative to the extension folder.
    pub wasm: String,
    #[serde(default)]
    pub description: String,
    /// Optional languages declared in the manifest. The wasm module can register more.
    #[serde(default)]
    pub language: Vec<Language>,
}

impl Manifest {
    pub fn load(dir: &Path) -> Result<Self, String> {
        let path = dir.join(MANIFEST_NAME);
        let text = fs::read_to_string(&path)
            .map_err(|err| format!("Could not read {}: {err}", path.display()))?;
        let manifest: Self =
            toml::from_str(&text).map_err(|err| format!("Invalid {}: {err}", path.display()))?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<(), String> {
        if !valid_id(&self.id) {
            return Err(format!(
                "Extension id {:?} must be letters, digits, dot, dash, or underscore",
                self.id
            ));
        }
        if self.name.trim().is_empty() {
            return Err("Extension name is empty".into());
        }
        if self.api != API_VERSION {
            return Err(format!(
                "Extension {} needs API {}, this editor supports {}",
                self.id, self.api, API_VERSION
            ));
        }
        if self.wasm.trim().is_empty()
            || self.wasm.contains('/')
            || self.wasm.contains('\\')
            || self.wasm.contains("..")
        {
            return Err(format!(
                "Extension {} has an invalid wasm file name",
                self.id
            ));
        }
        Ok(())
    }

    pub fn wasm_path(&self, dir: &Path) -> PathBuf {
        dir.join(&self.wasm)
    }
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_a_future_api_and_a_path_wasm_name() {
        let mut manifest = Manifest {
            id: "sample.hello".into(),
            name: "Sample".into(),
            version: "0.1.0".into(),
            api: API_VERSION + 1,
            wasm: "sample.wasm".into(),
            description: String::new(),
            language: Vec::new(),
        };
        assert!(manifest.validate().unwrap_err().contains("API"));
        manifest.api = API_VERSION;
        manifest.wasm = "../escape.wasm".into();
        assert!(manifest.validate().unwrap_err().contains("wasm"));
        manifest.wasm = "sample.wasm".into();
        assert!(manifest.validate().is_ok());
    }
}
