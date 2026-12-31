//! Locate and invoke the RoseGold compiler (`rosegold`), never ripgrep.

use std::env;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// How the compiler path was chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompilerSource {
    Setting,
    Env,
    Path,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compiler {
    pub path: PathBuf,
    pub source: CompilerSource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompilerLookup {
    Found(Compiler),
    Missing { tried: Vec<String> },
}

/// Find `rosegold`. Order: settings path, `ROSEGOLD_RG`, then `rosegold` on PATH.
/// Never looks up a binary named `rg`.
pub fn find_compiler(setting: Option<&Path>) -> CompilerLookup {
    find_compiler_with(setting, env::var_os("ROSEGOLD_RG"), env::var_os("PATH"))
}

pub fn find_compiler_with(
    setting: Option<&Path>,
    env_rg: Option<std::ffi::OsString>,
    path_var: Option<std::ffi::OsString>,
) -> CompilerLookup {
    let mut tried = Vec::new();

    if let Some(path) = setting {
        tried.push(format!("setting {}", path.display()));
        if is_usable_compiler(path) {
            return CompilerLookup::Found(Compiler {
                path: path.to_path_buf(),
                source: CompilerSource::Setting,
            });
        }
    }

    if let Some(value) = env_rg {
        let path = PathBuf::from(&value);
        tried.push(format!("ROSEGOLD_RG {}", path.display()));
        if is_usable_compiler(&path) {
            return CompilerLookup::Found(Compiler {
                path,
                source: CompilerSource::Env,
            });
        }
    }

    tried.push("PATH rosegold".into());
    if let Some(path) = find_on_path("rosegold", path_var.as_deref()) {
        return CompilerLookup::Found(Compiler {
            path,
            source: CompilerSource::Path,
        });
    }

    CompilerLookup::Missing { tried }
}

fn is_usable_compiler(path: &Path) -> bool {
    if is_ripgrep_name(path) {
        return false;
    }
    path.is_file()
}

fn is_ripgrep_name(path: &Path) -> bool {
    path.file_stem()
        .and_then(OsStr::to_str)
        .map(|name| name.eq_ignore_ascii_case("rg"))
        .unwrap_or(false)
}

fn find_on_path(name: &str, path_var: Option<&OsStr>) -> Option<PathBuf> {
    let path_var = path_var?;
    for dir in env::split_paths(path_var) {
        for candidate in compiler_names(name) {
            let path = dir.join(candidate);
            if path.is_file() && !is_ripgrep_name(&path) {
                return Some(path);
            }
        }
    }
    None
}

fn compiler_names(name: &str) -> Vec<String> {
    if cfg!(windows) {
        vec![format!("{name}.exe"), name.to_string()]
    } else {
        vec![name.to_string()]
    }
}

/// Ask `rosegold version` and return the first non-empty output line.
pub fn compiler_version(path: &Path) -> Result<String, String> {
    let output = Command::new(path)
        .arg("version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| format!("Could not run {}: {err}", path.display()))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let line = stdout
        .lines()
        .chain(stderr.lines())
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    if output.status.success() && !line.is_empty() {
        Ok(line.to_string())
    } else if !line.is_empty() {
        Err(line.to_string())
    } else {
        Err(format!("{} did not print a version", path.display()))
    }
}

pub fn missing_compiler_message(lookup: &CompilerLookup) -> Option<String> {
    match lookup {
        CompilerLookup::Found(_) => None,
        CompilerLookup::Missing { .. } => Some(
            "RoseGold compiler not found. Set the compiler path in RGIDE, set ROSEGOLD_RG, or put `rosegold` on PATH.".into(),
        ),
    }
}

/// Build a `run` command. Optional `fn_name` becomes `--fn`.
pub fn run_command(compiler: &Path, file: &Path, fn_name: Option<&str>) -> Command {
    let mut cmd = Command::new(compiler);
    cmd.arg("run");
    if let Some(name) = fn_name {
        cmd.arg("--fn").arg(name);
    }
    cmd.arg(file);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd
}

pub fn fmt_command(compiler: &Path, file: &Path) -> Command {
    let mut cmd = Command::new(compiler);
    cmd.arg("fmt").arg(file);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd
}

pub fn lsp_command(compiler: &Path) -> Command {
    let mut cmd = Command::new(compiler);
    cmd.arg("lsp");
    cmd.stdin(Stdio::piped());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd
}

pub fn check_command(compiler: &Path, file: &Path) -> Command {
    let mut cmd = Command::new(compiler);
    cmd.arg("check").arg(file);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd
}

/// Link a native binary. Native `print` flushes stdout, unlike `rosegold run`.
pub fn link_command(compiler: &Path, file: &Path, output: &Path) -> Command {
    let mut cmd = Command::new(compiler);
    cmd.arg("llvm")
        .arg("--link")
        .arg(file)
        .arg("-o")
        .arg(output);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd
}

/// Temporary native binary path for an interactive Run.
pub fn native_run_path(file: &Path) -> PathBuf {
    let stem = file
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("program");
    let mut name = format!("rgide-{}-{stem}", std::process::id());
    if cfg!(windows) {
        name.push_str(".exe");
    }
    env::temp_dir().join("rgide-run").join(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("rgide-compiler-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn prefers_setting_over_env_and_path() {
        let dir = temp_dir();
        let setting = dir.join("from-setting");
        let env_bin = dir.join("from-env");
        fs::write(&setting, b"").unwrap();
        fs::write(&env_bin, b"").unwrap();
        let lookup = find_compiler_with(
            Some(&setting),
            Some(env_bin.into()),
            Some(dir.clone().into()),
        );
        match lookup {
            CompilerLookup::Found(c) => {
                assert_eq!(c.source, CompilerSource::Setting);
                assert_eq!(c.path, setting);
            }
            other => panic!("expected setting compiler, got {other:?}"),
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn uses_rosegold_rg_env() {
        let dir = temp_dir();
        let env_bin = dir.join("from-env");
        fs::write(&env_bin, b"").unwrap();
        let lookup = find_compiler_with(None, Some(env_bin.clone().into()), None);
        match lookup {
            CompilerLookup::Found(c) => {
                assert_eq!(c.source, CompilerSource::Env);
                assert_eq!(c.path, env_bin);
            }
            other => panic!("expected env compiler, got {other:?}"),
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn finds_rosegold_on_path_and_ignores_rg() {
        let dir = temp_dir();
        fs::write(dir.join("rg"), b"ripgrep").unwrap();
        let rose = if cfg!(windows) {
            dir.join("rosegold.exe")
        } else {
            dir.join("rosegold")
        };
        fs::write(&rose, b"").unwrap();
        let lookup = find_compiler_with(None, None, Some(dir.clone().into()));
        match lookup {
            CompilerLookup::Found(c) => {
                assert_eq!(c.source, CompilerSource::Path);
                assert_eq!(c.path, rose);
            }
            other => panic!("expected PATH compiler, got {other:?}"),
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn version_command_reads_rosegold_when_installed() {
        let CompilerLookup::Found(found) = find_compiler(None) else {
            return;
        };
        let version = compiler_version(&found.path).expect("rosegold version");
        assert!(version.contains("version"), "{version}");
    }

    #[test]
    fn refuses_a_setting_named_rg() {
        let dir = temp_dir();
        let rg = dir.join("rg");
        fs::write(&rg, b"").unwrap();
        let lookup = find_compiler_with(Some(&rg), None, None);
        assert!(matches!(lookup, CompilerLookup::Missing { .. }));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_compiler_is_reported() {
        let lookup = find_compiler_with(None, None, None);
        assert!(missing_compiler_message(&lookup).is_some());
    }

    #[test]
    fn run_command_uses_rosegold_run_not_rg() {
        let cmd = run_command(
            Path::new("/opt/rosegold"),
            Path::new("main.rg"),
            Some("main"),
        );
        let debug = format!("{cmd:?}");
        assert!(debug.contains("rosegold"));
        assert!(debug.contains("run"));
        assert!(debug.contains("--fn"));
        assert!(!debug.contains("\"rg\""));
    }

    #[test]
    fn link_command_uses_rosegold_llvm_not_rg() {
        let cmd = link_command(
            Path::new("/opt/rosegold"),
            Path::new("ask.rg"),
            Path::new("/tmp/ask"),
        );
        let debug = format!("{cmd:?}");
        assert!(debug.contains("rosegold"));
        assert!(debug.contains("llvm"));
        assert!(debug.contains("--link"));
        assert!(!debug.contains("\"rg\""));
    }
}
