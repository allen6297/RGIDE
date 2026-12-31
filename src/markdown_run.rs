//! RoseGold blocks inside Markdown, listed by `rosegold md-blocks`.

use crate::runconfig::Backend;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// One `rg` or `rosegold` fence. Indexes are 0-based; lines are 1-based.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct MarkdownBlock {
    pub index: usize,
    pub tag: String,
    pub start_line: usize,
    pub end_line: usize,
    pub code_start_line: usize,
    pub code_end_line: usize,
}

/// True for the fence tags the compiler treats as RoseGold.
pub fn is_rosegold_tag(tag: &str) -> bool {
    matches!(tag.trim().to_ascii_lowercase().as_str(), "rg" | "rosegold")
}

/// 1-based line of a byte offset in `text`.
pub fn line_of_byte(text: &str, byte: usize) -> usize {
    let end = byte.min(text.len());
    text[..end].bytes().filter(|b| *b == b'\n').count() + 1
}

/// Find the compiler block that covers a preview fence.
pub fn block_for_line(blocks: &[MarkdownBlock], line: usize) -> Option<&MarkdownBlock> {
    blocks
        .iter()
        .find(|block| line >= block.start_line && line <= block.end_line)
}

/// List `rg` and `rosegold` fences in document order.
///
/// Used to place Run buttons while the buffer is dirty. A run still asks
/// `md-blocks` so the index matches the compiler.
pub fn local_blocks(text: &str) -> Vec<MarkdownBlock> {
    let mut blocks = Vec::new();
    let mut lines = text.lines().enumerate();
    while let Some((ix, line)) = lines.next() {
        let trimmed = line.trim_start();
        let Some(info) = trimmed.strip_prefix("```") else {
            continue;
        };
        let tag = info
            .split(|ch: char| ch.is_whitespace())
            .next()
            .unwrap_or("")
            .to_string();
        let start_line = ix + 1;
        let code_start_line = start_line + 1;
        let mut end_line = start_line;
        let mut code_end_line = start_line;
        for (end_ix, end) in lines.by_ref() {
            end_line = end_ix + 1;
            if end.trim_start().starts_with("```") {
                break;
            }
            code_end_line = end_line;
        }
        if !is_rosegold_tag(&tag) {
            continue;
        }
        blocks.push(MarkdownBlock {
            index: blocks.len(),
            tag,
            start_line,
            end_line,
            code_start_line,
            code_end_line: code_end_line.max(code_start_line),
        });
    }
    blocks
}

/// True when `rosegold help` lists `md-blocks`.
pub fn compiler_supports_markdown(compiler: &Path) -> bool {
    let output = Command::new(compiler)
        .arg("help")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output();
    match output {
        Ok(output) => {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            text.lines()
                .any(|line| line.trim_start().starts_with("md-blocks"))
        }
        Err(_) => false,
    }
}

/// Ask the compiler for the RoseGold blocks in a Markdown file.
pub fn list_blocks(compiler: &Path, file: &Path) -> Result<Vec<MarkdownBlock>, String> {
    let output = Command::new(compiler)
        .arg("md-blocks")
        .arg("--json")
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| format!("Could not list Markdown blocks: {err}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        let detail = stderr.trim();
        if detail.is_empty() {
            return Err("This compiler does not list Markdown blocks. Install a RoseGold build with `md-blocks`.".into());
        }
        return Err(detail.to_string());
    }
    parse_blocks(stdout.trim())
}

pub fn parse_blocks(json: &str) -> Result<Vec<MarkdownBlock>, String> {
    serde_json::from_str(json)
        .map_err(|err| format!("Markdown block list was not valid JSON: {err}"))
}

/// Arguments after the compiler binary for a Markdown run.
///
/// `block` is `None` for Run all. Wasm has no Markdown runner, so it uses the interpreter.
pub fn markdown_run_args(backend: Backend, file: &Path, block: Option<usize>) -> Vec<String> {
    let file = file.to_string_lossy().into_owned();
    let backend = if backend == Backend::Wasm {
        Backend::Interpreter
    } else {
        backend
    };
    let mut args = match backend {
        Backend::Interpreter | Backend::Wasm => vec!["run".into()],
        Backend::Llvm => vec!["llvm".into(), "--run".into()],
    };
    if let Some(index) = block {
        args.push("--block".into());
        args.push(index.to_string());
    }
    args.push(file);
    args
}

pub fn missing_markdown_message() -> String {
    "This RoseGold compiler cannot run Markdown blocks. Install a build that provides `rosegold md-blocks`.".into()
}

/// Working directory for a Markdown run: the file's folder, or the project root.
pub fn markdown_cwd(file: &Path, folder: Option<&PathBuf>) -> PathBuf {
    crate::run::run_cwd(file, folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_compiler_block_json() {
        let blocks = parse_blocks(
            r#"[{"index":0,"tag":"rg","start_line":3,"end_line":8,"code_start_line":4,"code_end_line":7},{"index":1,"tag":"rosegold","start_line":14,"end_line":18,"code_start_line":15,"code_end_line":17}]"#,
        )
        .unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].index, 0);
        assert_eq!(blocks[1].tag, "rosegold");
        assert_eq!(block_for_line(&blocks, 7).unwrap().index, 0);
        assert_eq!(block_for_line(&blocks, 15).unwrap().index, 1);
        assert!(block_for_line(&blocks, 10).is_none());
    }

    #[test]
    fn only_rg_and_rosegold_tags_are_runnable() {
        assert!(is_rosegold_tag("rg"));
        assert!(is_rosegold_tag("RoseGold"));
        assert!(!is_rosegold_tag("python"));
        assert!(!is_rosegold_tag(""));
    }

    #[test]
    fn markdown_run_args_select_one_block_or_the_whole_file() {
        let file = Path::new("guide.md");
        assert_eq!(
            markdown_run_args(Backend::Interpreter, file, Some(1)),
            vec!["run", "--block", "1", "guide.md"]
        );
        assert_eq!(
            markdown_run_args(Backend::Interpreter, file, None),
            vec!["run", "guide.md"]
        );
        assert_eq!(
            markdown_run_args(Backend::Llvm, file, Some(0)),
            vec!["llvm", "--run", "--block", "0", "guide.md"]
        );
        assert_eq!(
            markdown_run_args(Backend::Wasm, file, None),
            vec!["run", "guide.md"]
        );
    }

    #[test]
    fn local_blocks_skip_other_languages_and_keep_compiler_indexes() {
        let text = "# Demo\n\n```python\nprint(1)\n```\n\n```rg\nfn main() {}\n```\n\n```rosegold\nfn helper() {}\n```\n";
        let blocks = local_blocks(text);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].index, 0);
        assert_eq!(blocks[0].tag, "rg");
        assert_eq!(blocks[0].start_line, 7);
        assert_eq!(blocks[1].index, 1);
        assert_eq!(blocks[1].tag, "rosegold");
    }

    #[test]
    fn byte_offsets_map_to_one_based_lines() {
        let text = "a\n```rg\nfn main() {}\n```\n";
        let fence = text.find("```rg").unwrap();
        assert_eq!(line_of_byte(text, fence), 2);
    }
}
