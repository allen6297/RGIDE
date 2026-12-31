//! Install, enable, disable, and remove extensions on disk.

use super::host::{self, Registrations};
use super::manifest::{MANIFEST_NAME, Manifest};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledExtension {
    pub manifest: Manifest,
    pub dir: PathBuf,
    pub enabled: bool,
    pub error: Option<String>,
    pub registrations: Registrations,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct ExtensionState {
    #[serde(default)]
    disabled: Vec<String>,
}

pub fn extensions_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("rgide")
        .join("extensions")
}

fn state_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("rgide")
        .join("extensions.json")
}

pub fn load_all() -> Vec<InstalledExtension> {
    load_all_from(&extensions_dir(), &state_path())
}

pub fn load_all_from(root: &Path, state_file: &Path) -> Vec<InstalledExtension> {
    let disabled = read_state(state_file).disabled;
    let mut installed = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return installed;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() || !dir.join(MANIFEST_NAME).is_file() {
            continue;
        }
        installed.push(load_one(&dir, &disabled));
    }
    installed.sort_by(|a, b| a.manifest.name.cmp(&b.manifest.name));
    installed
}

fn load_one(dir: &Path, disabled: &[String]) -> InstalledExtension {
    match Manifest::load(dir) {
        Ok(manifest) => {
            let enabled = !disabled.iter().any(|id| id == &manifest.id);
            let (registrations, error) = if enabled {
                match host::activate(dir, &manifest) {
                    Ok(registrations) => (registrations, None),
                    Err(err) => (Registrations::default(), Some(err)),
                }
            } else {
                (Registrations::default(), None)
            };
            InstalledExtension {
                manifest,
                dir: dir.to_path_buf(),
                enabled,
                error,
                registrations,
            }
        }
        Err(err) => InstalledExtension {
            manifest: Manifest {
                id: dir
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("broken")
                    .to_string(),
                name: dir
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("Broken extension")
                    .to_string(),
                version: String::new(),
                api: 0,
                wasm: String::new(),
                description: String::new(),
                language: Vec::new(),
            },
            dir: dir.to_path_buf(),
            enabled: false,
            error: Some(err),
            registrations: Registrations::default(),
        },
    }
}

/// Copy an extension folder into the install root. Replaces a previous install of the same id.
pub fn install_from(source: &Path) -> Result<Manifest, String> {
    install_from_into(source, &extensions_dir())
}

pub fn install_from_into(source: &Path, root: &Path) -> Result<Manifest, String> {
    let manifest = Manifest::load(source)?;
    let wasm = manifest.wasm_path(source);
    if !wasm.is_file() {
        return Err(format!("Missing wasm file {}", wasm.display()));
    }
    let dest = root.join(&manifest.id);
    if dest.exists() {
        fs::remove_dir_all(&dest)
            .map_err(|err| format!("Could not replace {}: {err}", dest.display()))?;
    }
    copy_dir(source, &dest)?;
    Ok(manifest)
}

pub fn set_enabled(id: &str, enabled: bool) -> Result<(), String> {
    set_enabled_in(id, enabled, &state_path())
}

pub fn set_enabled_in(id: &str, enabled: bool, state_file: &Path) -> Result<(), String> {
    let mut state = read_state(state_file);
    state.disabled.retain(|item| item != id);
    if !enabled {
        state.disabled.push(id.to_string());
        state.disabled.sort();
    }
    write_state(state_file, &state)
}

pub fn remove(id: &str) -> Result<(), String> {
    remove_from(id, &extensions_dir(), &state_path())
}

pub fn remove_from(id: &str, root: &Path, state_file: &Path) -> Result<(), String> {
    let dir = root.join(id);
    if dir.exists() {
        fs::remove_dir_all(&dir)
            .map_err(|err| format!("Could not remove {}: {err}", dir.display()))?;
    }
    set_enabled_in(id, true, state_file)
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|err| format!("Could not create {}: {err}", to.display()))?;
    let entries =
        fs::read_dir(from).map_err(|err| format!("Could not read {}: {err}", from.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let dest = to.join(entry.file_name());
        if path.is_dir() {
            copy_dir(&path, &dest)?;
        } else {
            fs::copy(&path, &dest)
                .map_err(|err| format!("Could not copy {}: {err}", path.display()))?;
        }
    }
    Ok(())
}

fn read_state(path: &Path) -> ExtensionState {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_state(path: &Path, state: &ExtensionState) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    fs::write(
        path,
        serde_json::to_string_pretty(state).unwrap_or_else(|_| "{}".into()),
    )
    .map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn install_disable_and_remove_round_trip() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rgide-ext-root-{nanos}"));
        let source = std::env::temp_dir().join(format!("rgide-ext-src-{nanos}"));
        let state = root.join("extensions.json");
        fs::create_dir_all(&source).unwrap();
        let wasm = wat::parse_str(
            r#"(module
                (func (export "rgide_api_version") (result i32) i32.const 1)
                (func (export "rgide_activate") (result i32) i32.const 0)
            )"#,
        )
        .unwrap();
        fs::write(source.join("ext.wasm"), wasm).unwrap();
        fs::write(
            source.join(MANIFEST_NAME),
            "id = \"demo\"\nname = \"Demo\"\nversion = \"0.1.0\"\napi = 1\nwasm = \"ext.wasm\"\n",
        )
        .unwrap();
        install_from_into(&source, &root).unwrap();
        let loaded = load_all_from(&root, &state);
        assert_eq!(loaded.len(), 1);
        assert!(loaded[0].enabled);
        assert!(loaded[0].error.is_none(), "{:?}", loaded[0].error);
        set_enabled_in("demo", false, &state).unwrap();
        let loaded = load_all_from(&root, &state);
        assert!(!loaded[0].enabled);
        remove_from("demo", &root, &state).unwrap();
        assert!(load_all_from(&root, &state).is_empty());
        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_dir_all(source);
    }
}
