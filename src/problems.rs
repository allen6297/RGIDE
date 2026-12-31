//! Project diagnostics grouped by file.

use crate::uri::uri_to_path;
use lsp_types::{Diagnostic, DiagnosticSeverity};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub path: PathBuf,
    pub line: u32,
    pub character: u32,
    pub severity: DiagnosticSeverity,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProblemCounts {
    pub errors: usize,
    pub warnings: usize,
}

/// Group diagnostics by file path. Non-file URIs are dropped.
pub fn group(diagnostics: &[(String, Vec<Diagnostic>)]) -> Vec<(PathBuf, Vec<Problem>)> {
    let mut map: BTreeMap<PathBuf, Vec<Problem>> = BTreeMap::new();
    for (uri, items) in diagnostics {
        let Some(path) = uri_to_path(uri) else {
            continue;
        };
        let entry = map.entry(path.clone()).or_default();
        for diag in items {
            entry.push(Problem {
                path: path.clone(),
                line: diag.range.start.line,
                character: diag.range.start.character,
                severity: diag.severity.unwrap_or(DiagnosticSeverity::ERROR),
                message: diag.message.clone(),
            });
        }
    }
    map.into_iter()
        .filter(|(_, items)| !items.is_empty())
        .collect()
}

pub fn counts(groups: &[(PathBuf, Vec<Problem>)]) -> ProblemCounts {
    let mut counts = ProblemCounts::default();
    for (_, items) in groups {
        for item in items {
            match item.severity {
                DiagnosticSeverity::WARNING => counts.warnings += 1,
                DiagnosticSeverity::ERROR => counts.errors += 1,
                _ => {}
            }
        }
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp_types::{Position, Range};

    fn diag(severity: DiagnosticSeverity, message: &str) -> Diagnostic {
        Diagnostic {
            range: Range {
                start: Position {
                    line: 1,
                    character: 0,
                },
                end: Position {
                    line: 1,
                    character: 1,
                },
            },
            severity: Some(severity),
            message: message.into(),
            ..Diagnostic::default()
        }
    }

    #[test]
    fn groups_by_file_and_counts_errors_and_warnings() {
        let groups = group(&[
            (
                "file:///proj/b.rg".into(),
                vec![diag(DiagnosticSeverity::WARNING, "unused")],
            ),
            (
                "file:///proj/a.rg".into(),
                vec![
                    diag(DiagnosticSeverity::ERROR, "missing"),
                    diag(DiagnosticSeverity::ERROR, "type"),
                ],
            ),
        ]);
        assert_eq!(groups.len(), 2);
        assert!(groups[0].0.ends_with("a.rg"));
        let counts = counts(&groups);
        assert_eq!(counts.errors, 2);
        assert_eq!(counts.warnings, 1);
    }
}
