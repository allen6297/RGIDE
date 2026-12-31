//! Discover and run RoseGold `@test` functions through `rosegold test --json`.

use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredTest {
    pub name: String,
    pub file: PathBuf,
    /// 1-based line of the `fn` declaration.
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TestCase {
    pub name: String,
    pub file: String,
    pub line: usize,
    pub ok: bool,
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TestReport {
    pub ok: bool,
    pub passed: usize,
    pub failed: usize,
    #[serde(default)]
    pub tests: Vec<TestCase>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestMark {
    Passed,
    Failed,
}

/// True when the compiler help lists `test --json`.
pub fn json_supported(compiler: &Path) -> bool {
    let output = Command::new(compiler)
        .arg("help")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output();
    let Ok(output) = output else {
        return false;
    };
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    text.lines()
        .any(|line| line.contains("test") && line.contains("--json"))
}

/// Find `@test` functions under `root`.
pub fn discover(root: &Path) -> Vec<DiscoveredTest> {
    let mut files = Vec::new();
    collect_rg(root, &mut files);
    files.sort();
    let mut tests = Vec::new();
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        tests.extend(discover_in_source(&file, &text));
    }
    tests
}

pub fn discover_in_source(file: &Path, text: &str) -> Vec<DiscoveredTest> {
    let lines: Vec<&str> = text.lines().collect();
    let mut tests = Vec::new();
    let mut pending = false;
    for (ix, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed == "@test" {
            pending = true;
            continue;
        }
        if pending {
            if trimmed.is_empty() || trimmed.starts_with("//") {
                continue;
            }
            if let Some(name) = function_name(trimmed) {
                tests.push(DiscoveredTest {
                    name,
                    file: file.to_path_buf(),
                    line: ix + 1,
                });
            }
            pending = false;
        }
    }
    tests
}

fn function_name(line: &str) -> Option<String> {
    let rest = line.strip_prefix("fn ")?;
    let name: String = rest
        .chars()
        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
        .collect();
    if name.is_empty() { None } else { Some(name) }
}

fn collect_rg(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if path.is_dir() {
            if name == ".git" || name == "target" || name == "node_modules" || name == ".rgide" {
                continue;
            }
            collect_rg(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rg") {
            out.push(path);
        }
    }
}

/// Run `compiler test --json` for a file, a directory, or one test name.
pub fn run(
    compiler: &Path,
    cwd: &Path,
    target: Option<&Path>,
    filter: Option<&str>,
) -> Result<TestReport, String> {
    let mut command = Command::new(compiler);
    command.arg("test").arg("--json");
    if let Some(filter) = filter.filter(|value| !value.is_empty()) {
        command.arg("--filter").arg(filter);
    }
    if let Some(target) = target {
        command.arg(target);
    }
    command.current_dir(cwd);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let output = command
        .output()
        .map_err(|err| format!("failed to start test runner: {err}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if stdout.trim().is_empty() {
        let detail = if stderr.trim().is_empty() {
            "compiler does not support `test --json`".to_string()
        } else {
            stderr.trim().to_string()
        };
        return Err(detail);
    }
    serde_json::from_str(stdout.trim())
        .map_err(|err| format!("could not parse test JSON: {err}. {}", stderr.trim()))
}

fn same_file(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    left.file_name() == right.file_name()
        && left.to_string_lossy().replace('\\', "/").ends_with(
            &right
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string(),
        )
}

pub fn marks_for_file(report: &TestReport, path: &Path) -> Vec<(usize, TestMark)> {
    report
        .tests
        .iter()
        .filter(|case| same_file(Path::new(&case.file), path))
        .map(|case| {
            (
                case.line.saturating_sub(1),
                if case.ok {
                    TestMark::Passed
                } else {
                    TestMark::Failed
                },
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_at_test_functions() {
        let source = "@test\nfn keeps() {\n    assert(1 == 1);\n}\n\n@test\nfn drops() {\n    assert(1 == 2);\n}\n";
        let found = discover_in_source(Path::new("suite.rg"), source);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].name, "keeps");
        assert_eq!(found[0].line, 2);
        assert_eq!(found[1].name, "drops");
        assert_eq!(found[1].line, 7);
    }

    #[test]
    fn parses_test_json_report() {
        let json = r#"{
          "ok": false,
          "passed": 1,
          "failed": 1,
          "tests": [
            {"name":"add","file":"/proj/tests.rg","line":2,"ok":true,"message":""},
            {"name":"broken","file":"/proj/tests.rg","line":6,"ok":false,"message":"assertion failed"}
          ]
        }"#;
        let report: TestReport = serde_json::from_str(json).unwrap();
        assert!(!report.ok);
        assert_eq!(report.failed, 1);
        assert_eq!(report.tests[1].message, "assertion failed");
        let marks = marks_for_file(&report, Path::new("/proj/tests.rg"));
        assert_eq!(marks, vec![(1, TestMark::Passed), (5, TestMark::Failed)]);
    }
}
