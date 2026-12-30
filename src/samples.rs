//! Sample programs shipped with RGIDE.

use crate::compiler::{self, CompilerLookup};
use std::path::{Path, PathBuf};
use std::process::Command;

/// RoseGold sources that should typecheck. Nested folders are directory modules.
pub fn sample_sources() -> Vec<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    vec![
        root.join("examples/hello/main.rg"),
        root.join("examples/hello/util.rg"),
        root.join("examples/sample/main.rg"),
        root.join("examples/sample/mods.rg"),
        root.join("examples/sample/ask.rg"),
        root.join("examples/sample/src/hello/lib.rg"),
        root.join("examples/sample/src/math/add/lib.rg"),
        root.join("examples/sample/src/util/greet/lib.rg"),
    ]
}

pub fn runnable_samples() -> Vec<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    vec![
        root.join("examples/hello/main.rg"),
        root.join("examples/sample/main.rg"),
        root.join("examples/sample/ask.rg"),
    ]
}

fn compiler_path() -> Option<PathBuf> {
    match compiler::find_compiler(None) {
        CompilerLookup::Found(found) => Some(found.path),
        CompilerLookup::Missing { .. } => None,
    }
}

/// Run `rosegold check` when the compiler is installed. CI may skip this.
pub fn check_samples_if_compiler_present() -> Result<(), String> {
    let Some(compiler) = compiler_path() else {
        return Ok(());
    };
    for path in sample_sources() {
        check_file(&compiler, &path)?;
    }
    Ok(())
}

fn check_file(compiler: &Path, path: &Path) -> Result<(), String> {
    let output = Command::new(compiler)
        .arg("check")
        .arg(path)
        .output()
        .map_err(|err| format!("failed to run rosegold check: {err}"))?;
    if output.status.success() {
        return Ok(());
    }
    let mut message = String::from_utf8_lossy(&output.stdout).into_owned();
    message.push_str(&String::from_utf8_lossy(&output.stderr));
    Err(format!("{} failed check:\n{message}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn sample_tree_keeps_nested_folders() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/sample");
        assert!(root.join("src/hello/lib.rg").is_file());
        assert!(root.join("src/math/add/lib.rg").is_file());
        assert!(root.join("src/util/greet/lib.rg").is_file());
        let main = fs::read_to_string(root.join("main.rg")).unwrap();
        assert!(main.contains("import src.hello;"));
        assert!(main.contains("import src.math.add;"));
        let mods = fs::read_to_string(root.join("mods.rg")).unwrap();
        assert!(mods.contains("mod util {"));
        assert!(mods.contains("mod math {"));
        assert!(mods.contains("mod inner {"));
    }

    #[test]
    fn samples_typecheck_when_rosegold_is_installed() {
        check_samples_if_compiler_present().unwrap();
    }

    #[test]
    fn runnable_samples_succeed_when_rosegold_is_installed() {
        let Some(compiler) = compiler_path() else {
            return;
        };
        for path in runnable_samples() {
            let mut cmd = Command::new(&compiler);
            cmd.arg("run").arg(&path);
            if path.ends_with("ask.rg") {
                cmd.stdin(std::process::Stdio::piped());
            }
            let mut child = cmd
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            if path.ends_with("ask.rg")
                && let Some(mut stdin) = child.stdin.take()
            {
                use std::io::Write;
                stdin.write_all(b"Ada\n").unwrap();
            }
            let output = child.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "{} failed:\n{}{}",
                path.display(),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}
