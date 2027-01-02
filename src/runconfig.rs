//! Saved run configurations and the RoseGold commands that start each backend.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    #[default]
    Interpreter,
    Llvm,
    Wasm,
}

impl Backend {
    pub fn label(self) -> &'static str {
        match self {
            Self::Interpreter => "Interpreter",
            Self::Llvm => "LLVM",
            Self::Wasm => "Wasm",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Interpreter => Self::Llvm,
            Self::Llvm => Self::Wasm,
            Self::Wasm => Self::Interpreter,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunConfig {
    pub name: String,
    /// Path relative to the project, or absolute.
    pub file: String,
    pub backend: Backend,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RunConfigs {
    #[serde(default)]
    pub active: usize,
    #[serde(default)]
    pub configs: Vec<RunConfig>,
}

impl RunConfigs {
    pub fn load(project: &Path) -> Self {
        let path = config_path(project);
        fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, project: &Path) -> std::io::Result<()> {
        let path = config_path(project);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, serde_json::to_string_pretty(self).unwrap_or_default())
    }

    pub fn active_config(&self) -> Option<&RunConfig> {
        self.configs.get(self.active)
    }

    pub fn ensure_default(&mut self, file: &Path) {
        if self.configs.is_empty() {
            self.configs.push(RunConfig {
                name: "Current file".into(),
                file: file.to_string_lossy().into_owned(),
                backend: Backend::Interpreter,
                args: Vec::new(),
            });
            self.active = 0;
        }
    }
}

pub fn config_path(project: &Path) -> PathBuf {
    project.join(".rgide").join("run.json")
}

/// Arguments after the compiler binary for one backend.
///
/// Interpreter: `run [--] file args`
/// LLVM: `llvm --run file args`
/// Wasm: `web file -o out.html --serve`
pub fn backend_args(
    backend: Backend,
    file: &Path,
    args: &[String],
    wasm_out: &Path,
) -> Vec<String> {
    backend_args_for(backend, file, args, wasm_out, None)
}

/// Same as [`backend_args`], but `fn_name` runs one function with `rosegold run --fn`.
/// Function runs always use the interpreter. LLVM and Wasm keep their usual commands
/// when no function is selected.
pub fn backend_args_for(
    backend: Backend,
    file: &Path,
    args: &[String],
    wasm_out: &Path,
    fn_name: Option<&str>,
) -> Vec<String> {
    let file = file.to_string_lossy().into_owned();
    if let Some(name) = fn_name {
        let mut out = vec!["run".into(), "--fn".into(), name.into(), file];
        out.extend(args.iter().cloned());
        return out;
    }
    match backend {
        Backend::Interpreter => {
            let mut out = vec!["run".into(), file];
            out.extend(args.iter().cloned());
            out
        }
        Backend::Llvm => {
            let mut out = vec!["llvm".into(), "--run".into(), file];
            out.extend(args.iter().cloned());
            out
        }
        Backend::Wasm => vec![
            "web".into(),
            file,
            "-o".into(),
            wasm_out.to_string_lossy().into_owned(),
            "--serve".into(),
        ],
    }
}

pub fn wasm_output_path(file: &Path) -> PathBuf {
    let stem = file
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("program");
    std::env::temp_dir()
        .join("rgide-wasm")
        .join(format!("{stem}.html"))
}

/// Split a user argument string on spaces, keeping quoted pieces together.
pub fn split_args(text: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    for ch in text.chars() {
        match quote {
            Some(mark) if ch == mark => quote = None,
            Some(_) => current.push(ch),
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            None => current.push(ch),
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backends_match_the_rosegold_cli() {
        let file = Path::new("main.rg");
        let args = vec!["--fast".into()];
        assert_eq!(
            backend_args(Backend::Interpreter, file, &args, Path::new("out.html")),
            vec!["run", "main.rg", "--fast"]
        );
        assert_eq!(
            backend_args_for(
                Backend::Llvm,
                file,
                &[],
                Path::new("out.html"),
                Some("util.ping")
            ),
            vec!["run", "--fn", "util.ping", "main.rg"]
        );
        assert_eq!(
            backend_args(Backend::Llvm, file, &args, Path::new("out.html")),
            vec!["llvm", "--run", "main.rg", "--fast"]
        );
        assert_eq!(
            backend_args(Backend::Wasm, file, &args, Path::new("out.html")),
            vec!["web", "main.rg", "-o", "out.html", "--serve"]
        );
    }

    #[test]
    fn configs_round_trip_in_the_project() {
        let dir = std::env::temp_dir().join(format!("rgide-run-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut configs = RunConfigs::default();
        configs.ensure_default(Path::new("main.rg"));
        configs.configs[0].backend = Backend::Llvm;
        configs.configs[0].args = split_args("--name \"Ada Lovelace\"");
        configs.save(&dir).unwrap();
        let loaded = RunConfigs::load(&dir);
        assert_eq!(loaded.configs[0].backend, Backend::Llvm);
        assert_eq!(loaded.configs[0].args, vec!["--name", "Ada Lovelace"]);
        let _ = fs::remove_dir_all(dir);
    }
}
