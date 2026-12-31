//! Project-wide text search and replace. Callers run this off the UI thread.

use crate::ignore::{self, Ignore};
use regex::{Regex, RegexBuilder};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct SearchOptions {
    pub query: String,
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchMatch {
    pub path: PathBuf,
    pub line: usize,
    pub column: usize,
    pub line_text: String,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMatches {
    pub path: PathBuf,
    pub matches: Vec<SearchMatch>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResults {
    pub files: Vec<FileMatches>,
    pub match_count: usize,
}

impl SearchResults {
    pub fn empty() -> Self {
        Self {
            files: Vec::new(),
            match_count: 0,
        }
    }
}

/// Search `root`, respecting `.gitignore` and the include/exclude globs.
pub fn search_project(root: &Path, options: &SearchOptions) -> Result<SearchResults, String> {
    if options.query.is_empty() {
        return Ok(SearchResults::empty());
    }
    let matcher = compile(options)?;
    let ignore = Ignore::load(root);
    let mut files = Vec::new();
    walk(root, root, &ignore, options, &matcher, &mut files)?;
    let match_count = files.iter().map(|file| file.matches.len()).sum();
    Ok(SearchResults { files, match_count })
}

fn compile(options: &SearchOptions) -> Result<Regex, String> {
    let mut pattern = if options.regex {
        options.query.clone()
    } else {
        regex::escape(&options.query)
    };
    if options.whole_word {
        pattern = format!(r"\b(?:{pattern})\b");
    }
    RegexBuilder::new(&pattern)
        .case_insensitive(!options.case_sensitive)
        .multi_line(true)
        .build()
        .map_err(|err| err.to_string())
}

fn walk(
    root: &Path,
    dir: &Path,
    ignore: &Ignore,
    options: &SearchOptions,
    matcher: &Regex,
    out: &mut Vec<FileMatches>,
) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|err| err.to_string())?;
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    for path in paths {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let is_dir = path.is_dir();
        if ignore.ignored(&rel, is_dir) {
            continue;
        }
        if is_dir {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name == ".git" || name == "target" || name == "node_modules" {
                continue;
            }
            walk(root, &path, ignore, options, matcher, out)?;
            continue;
        }
        if !ignore::matches_any(&rel, &options.include) {
            continue;
        }
        if !options.exclude.is_empty() && ignore::matches_any(&rel, &options.exclude) {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        if bytes.contains(&0) {
            continue;
        }
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        let matches = find_matches(&path, &text, matcher);
        if !matches.is_empty() {
            out.push(FileMatches { path, matches });
        }
    }
    Ok(())
}

pub fn find_matches(path: &Path, text: &str, matcher: &Regex) -> Vec<SearchMatch> {
    let mut matches = Vec::new();
    for found in matcher.find_iter(text) {
        let start = found.start();
        let end = found.end();
        let (line, column, line_text) = line_at(text, start);
        matches.push(SearchMatch {
            path: path.to_path_buf(),
            line,
            column,
            line_text,
            start,
            end,
        });
    }
    matches
}

fn line_at(text: &str, offset: usize) -> (usize, usize, String) {
    let mut line = 0usize;
    let mut line_start = 0usize;
    for (i, ch) in text.char_indices() {
        if i >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            line_start = i + 1;
        }
    }
    let line_end = text[line_start..]
        .find('\n')
        .map(|ix| line_start + ix)
        .unwrap_or(text.len());
    let column = text[line_start..offset.min(text.len())].chars().count();
    (
        line,
        column,
        text[line_start..line_end]
            .trim_end_matches('\r')
            .to_string(),
    )
}

/// Replace every match in `text`. Returns the new text and the replacement count.
pub fn replace_all_in_text(
    text: &str,
    options: &SearchOptions,
    replacement: &str,
) -> Result<(String, usize), String> {
    let matcher = compile(options)?;
    let count = matcher.find_iter(text).count();
    let next = if options.regex {
        matcher.replace_all(text, replacement).into_owned()
    } else {
        matcher
            .replace_all(text, regex::NoExpand(replacement))
            .into_owned()
    };
    Ok((next, count))
}

/// Replace one match identified by its byte range.
pub fn replace_one_in_text(text: &str, start: usize, end: usize, replacement: &str) -> String {
    let start = start.min(text.len());
    let end = end.min(text.len()).max(start);
    let mut next = String::with_capacity(text.len() + replacement.len());
    next.push_str(&text[..start]);
    next.push_str(replacement);
    next.push_str(&text[end..]);
    next
}

/// Preview lines for a replacement: the original line and the line after replace.
pub fn preview_replace(line: &str, start_col: usize, end_col: usize, replacement: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let start = start_col.min(chars.len());
    let end = end_col.min(chars.len()).max(start);
    let mut out: String = chars[..start].iter().collect();
    out.push_str(replacement);
    out.extend(chars[end..].iter());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_project() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rgide-search-{nanos}"));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("skip")).unwrap();
        fs::write(root.join(".gitignore"), "skip/\n").unwrap();
        fs::write(
            root.join("src/main.rg"),
            "fn main() {\n    print(greet);\n}\n",
        )
        .unwrap();
        fs::write(
            root.join("src/util.rg"),
            "fn greet() {}\nfn Greeting() {}\n",
        )
        .unwrap();
        fs::write(root.join("skip/hidden.rg"), "greet hidden\n").unwrap();
        fs::write(root.join("notes.txt"), "greet in notes\n").unwrap();
        root
    }

    fn opts(query: &str) -> SearchOptions {
        SearchOptions {
            query: query.into(),
            regex: false,
            case_sensitive: false,
            whole_word: false,
            include: Vec::new(),
            exclude: Vec::new(),
        }
    }

    #[test]
    fn search_respects_gitignore_and_groups_by_file() {
        let root = temp_project();
        let results = search_project(&root, &opts("greet")).unwrap();
        let paths: Vec<_> = results
            .files
            .iter()
            .map(|file| {
                file.path
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        assert!(paths.iter().any(|path| path == "src/main.rg"), "{paths:?}");
        assert!(paths.iter().any(|path| path == "src/util.rg"), "{paths:?}");
        assert!(paths.iter().any(|path| path == "notes.txt"), "{paths:?}");
        assert!(
            !paths.iter().any(|path| path.contains("hidden")),
            "{paths:?}"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn whole_word_case_regex_and_globs() {
        let root = temp_project();
        let mut options = opts("greet");
        options.whole_word = true;
        options.case_sensitive = true;
        options.include = vec!["*.rg".into()];
        let results = search_project(&root, &options).unwrap();
        assert_eq!(results.match_count, 2, "{results:?}");

        let mut options = opts("greet|Greeting");
        options.regex = true;
        options.include = vec!["src/**".into()];
        let results = search_project(&root, &options).unwrap();
        assert!(results.match_count >= 3, "{results:?}");

        let mut options = opts("greet");
        options.exclude = vec!["*.txt".into()];
        let results = search_project(&root, &options).unwrap();
        assert!(
            results
                .files
                .iter()
                .all(|file| file.path.extension().and_then(|e| e.to_str()) != Some("txt"))
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn replace_all_and_preview() {
        let options = opts("greet");
        let (next, count) = replace_all_in_text("greet and greet", &options, "hello").unwrap();
        assert_eq!(count, 2);
        assert_eq!(next, "hello and hello");
        assert_eq!(
            preview_replace("print(greet);", 6, 11, "hello"),
            "print(hello);"
        );
        assert_eq!(replace_one_in_text("abXYcd", 2, 4, "Z"), "abZcd");
    }
}
