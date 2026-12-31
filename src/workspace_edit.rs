//! Apply LSP workspace edits to disk and to in-memory buffers.

use crate::pos::position_to_offset;
use crate::uri::uri_to_path;
use lsp_types::{TextEdit, WorkspaceEdit};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEdit {
    pub path: PathBuf,
    pub edits: Vec<TextEdit>,
}

/// Flatten a workspace edit into per-file text edits.
pub fn file_edits(edit: &WorkspaceEdit) -> Vec<FileEdit> {
    let mut out = Vec::new();
    if let Some(changes) = &edit.changes {
        for (uri, edits) in changes {
            if let Some(path) = uri_to_path(uri.as_str()) {
                out.push(FileEdit {
                    path,
                    edits: edits.clone(),
                });
            }
        }
    }
    if let Some(document_changes) = &edit.document_changes {
        match document_changes {
            lsp_types::DocumentChanges::Edits(edits) => {
                for edit in edits {
                    if let Some(path) = uri_to_path(edit.text_document.uri.as_str()) {
                        let text_edits = edit
                            .edits
                            .iter()
                            .map(|item| match item {
                                lsp_types::OneOf::Left(edit) => edit.clone(),
                                lsp_types::OneOf::Right(edit) => edit.text_edit.clone(),
                            })
                            .collect();
                        out.push(FileEdit {
                            path,
                            edits: text_edits,
                        });
                    }
                }
            }
            lsp_types::DocumentChanges::Operations(_) => {}
        }
    }
    out
}

/// Apply text edits to `text`. Edits are applied from the end so offsets stay valid.
pub fn apply_text_edits(text: &str, edits: &[TextEdit]) -> String {
    let mut ordered = edits.to_vec();
    ordered.sort_by(|a, b| {
        b.range
            .start
            .line
            .cmp(&a.range.start.line)
            .then(b.range.start.character.cmp(&a.range.start.character))
    });
    let mut next = text.to_string();
    for edit in ordered {
        let start = position_to_offset(&next, edit.range.start.line, edit.range.start.character);
        let end = position_to_offset(&next, edit.range.end.line, edit.range.end.character);
        let start = start.min(next.len());
        let end = end.min(next.len()).max(start);
        next.replace_range(start..end, &edit.new_text);
    }
    next
}

/// Apply edits to files on disk. `open` supplies current buffer text for open paths.
pub fn apply_to_files(
    edits: &[FileEdit],
    open: &HashMap<PathBuf, String>,
) -> Result<HashMap<PathBuf, String>, String> {
    let mut updated = HashMap::new();
    for file in edits {
        let current = if let Some(text) = open.get(&file.path) {
            text.clone()
        } else {
            std::fs::read_to_string(&file.path)
                .map_err(|err| format!("Could not read {}: {err}", file.path.display()))?
        };
        let next = apply_text_edits(&normalize(&current), &file.edits);
        updated.insert(file.path.clone(), next);
    }
    Ok(updated)
}

fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

pub fn same_file(a: &Path, b: &Path) -> bool {
    a == b
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp_types::{Position, Range};

    fn edit(line: u32, start: u32, end: u32, text: &str) -> TextEdit {
        TextEdit {
            range: Range {
                start: Position {
                    line,
                    character: start,
                },
                end: Position {
                    line,
                    character: end,
                },
            },
            new_text: text.into(),
        }
    }

    #[test]
    fn applies_later_edits_first() {
        let text = "fn greet() {\n    greet();\n}\n";
        let next = apply_text_edits(text, &[edit(0, 3, 8, "hello"), edit(1, 4, 9, "hello")]);
        assert_eq!(next, "fn hello() {\n    hello();\n}\n");
    }
}
