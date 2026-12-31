//! `.gitignore` and glob matching for project search.

use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
struct Rule {
    negated: bool,
    dir_only: bool,
    anchored: bool,
    pattern: String,
}

/// Ignore rules collected from `.gitignore` files under a project root.
#[derive(Debug, Clone, Default)]
pub struct Ignore {
    rules: Vec<(PathBuf, Rule)>,
}

impl Ignore {
    pub fn load(root: &Path) -> Self {
        let mut ignore = Self::default();
        ignore.collect(root, root);
        ignore
    }

    fn collect(&mut self, root: &Path, dir: &Path) {
        let file = dir.join(".gitignore");
        if let Ok(text) = fs::read_to_string(&file) {
            let base = dir.strip_prefix(root).unwrap_or(dir).to_path_buf();
            for line in text.lines() {
                if let Some(rule) = parse_rule(line) {
                    self.rules.push((base.clone(), rule));
                }
            }
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == ".git" || name == "target" || name == "node_modules" {
                continue;
            }
            self.collect(root, &path);
        }
    }

    /// Whether `rel` (relative to the project root, `/` separators) is ignored.
    pub fn ignored(&self, rel: &str, is_dir: bool) -> bool {
        let rel = rel.trim_start_matches("./").replace('\\', "/");
        if rel.is_empty() {
            return false;
        }
        let mut ignored = false;
        for (base, rule) in &self.rules {
            let base = base.to_string_lossy().replace('\\', "/");
            let local = if base.is_empty() {
                rel.clone()
            } else if let Some(rest) = rel.strip_prefix(&format!("{base}/")) {
                rest.to_string()
            } else {
                continue;
            };
            if rule.dir_only && !is_dir && !path_has_dir_prefix(&rel, &base, &rule.pattern) {
                // A directory rule still ignores files inside that directory.
                if !inside_ignored_dir(&local, rule) {
                    continue;
                }
            }
            if rule_matches(rule, &local) || (rule.dir_only && inside_ignored_dir(&local, rule)) {
                ignored = !rule.negated;
            }
        }
        ignored
    }
}

fn path_has_dir_prefix(rel: &str, base: &str, pattern: &str) -> bool {
    let _ = (rel, base, pattern);
    false
}

fn inside_ignored_dir(local: &str, rule: &Rule) -> bool {
    let pattern = rule.pattern.trim_end_matches('/');
    local
        .split('/')
        .scan(String::new(), |acc, part| {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(part);
            Some(acc.clone())
        })
        .any(|prefix| {
            let name = prefix.rsplit('/').next().unwrap_or(&prefix);
            glob_match(pattern, &prefix) || (!rule.anchored && glob_match(pattern, name))
        })
}

fn parse_rule(line: &str) -> Option<Rule> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (negated, rest) = if let Some(rest) = line.strip_prefix('!') {
        (true, rest)
    } else {
        (false, line)
    };
    let dir_only = rest.ends_with('/');
    let rest = rest.trim_end_matches('/');
    let anchored = rest.contains('/');
    let pattern = rest.trim_start_matches('/').to_string();
    if pattern.is_empty() {
        return None;
    }
    Some(Rule {
        negated,
        dir_only,
        anchored,
        pattern,
    })
}

fn rule_matches(rule: &Rule, local: &str) -> bool {
    if rule.anchored || rule.pattern.contains('/') {
        return glob_match(&rule.pattern, local)
            || local
                .match_indices('/')
                .any(|(ix, _)| glob_match(&rule.pattern, &local[ix + 1..]));
    }
    local.split('/').any(|part| glob_match(&rule.pattern, part)) || glob_match(&rule.pattern, local)
}

/// Match a glob against a `/`-separated path. `*` does not cross `/`; `**` does.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    glob_match_inner(pattern.as_bytes(), text.as_bytes())
}

fn glob_match_inner(pattern: &[u8], text: &[u8]) -> bool {
    if pattern.is_empty() {
        return text.is_empty();
    }
    if pattern.starts_with(b"**/") {
        if glob_match_inner(&pattern[3..], text) {
            return true;
        }
        for i in 0..text.len() {
            if text[i] == b'/' && glob_match_inner(pattern, &text[i + 1..]) {
                return true;
            }
        }
        return false;
    }
    if pattern == b"**" {
        return true;
    }
    match pattern[0] {
        b'*' => {
            if glob_match_inner(&pattern[1..], text) {
                return true;
            }
            if text.is_empty() || text[0] == b'/' {
                return false;
            }
            glob_match_inner(pattern, &text[1..])
        }
        b'?' => {
            if text.is_empty() || text[0] == b'/' {
                return false;
            }
            glob_match_inner(&pattern[1..], &text[1..])
        }
        ch => {
            if text.first() == Some(&ch) {
                glob_match_inner(&pattern[1..], &text[1..])
            } else {
                false
            }
        }
    }
}

/// Split a comma-separated glob list. Empty entries are dropped.
pub fn split_globs(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

/// True when `rel` matches any glob. An empty list matches everything.
pub fn matches_any(rel: &str, globs: &[String]) -> bool {
    if globs.is_empty() {
        return true;
    }
    let rel = rel.replace('\\', "/");
    let name = rel.rsplit('/').next().unwrap_or(&rel);
    globs
        .iter()
        .any(|glob| glob_match(glob, &rel) || (!glob.contains('/') && glob_match(glob, name)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn globs_match_star_and_double_star() {
        assert!(glob_match("*.rg", "main.rg"));
        assert!(!glob_match("*.rg", "src/main.rg"));
        assert!(glob_match("**/*.rg", "src/main.rg"));
        assert!(glob_match("src/**", "src/a/b.rg"));
        assert!(!glob_match("*.rg", "main.c"));
    }

    #[test]
    fn gitignore_hides_listed_paths_and_honors_negation() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rgide-ignore-{nanos}"));
        fs::create_dir_all(root.join("skip")).unwrap();
        fs::write(root.join(".gitignore"), "skip/\n*.log\n!keep.log\n").unwrap();
        let ignore = Ignore::load(&root);
        assert!(ignore.ignored("skip", true));
        assert!(ignore.ignored("skip/a.rg", false));
        assert!(ignore.ignored("notes.log", false));
        assert!(!ignore.ignored("keep.log", false));
        assert!(!ignore.ignored("main.rg", false));
        let _ = fs::remove_dir_all(root);
    }
}
