//! Git status, gutter marks, staging, and commits via the `git` CLI.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// How a path differs from HEAD / the index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    Untracked,
    Added,
    Modified,
    Deleted,
    Renamed,
    Staged,
    Conflict,
}

impl FileStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Untracked => "U",
            Self::Added => "A",
            Self::Modified => "M",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Staged => "S",
            Self::Conflict => "!",
        }
    }
}

/// A line-level gutter mark for the open buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GutterMark {
    Added,
    Modified,
    Deleted,
}

/// Snapshot of a folder's git state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepoState {
    GitMissing,
    NotARepo,
    Ready {
        root: PathBuf,
        branch: String,
        files: HashMap<String, FileStatus>,
        staged: Vec<String>,
        unstaged: Vec<String>,
    },
}

impl RepoState {
    pub fn branch_label(&self) -> String {
        match self {
            Self::GitMissing => "Git not found".into(),
            Self::NotARepo => "Not a git repository".into(),
            Self::Ready { branch, .. } => branch.clone(),
        }
    }

    pub fn status_for(&self, root: &Path, path: &Path) -> Option<FileStatus> {
        let Self::Ready {
            files, root: repo, ..
        } = self
        else {
            return None;
        };
        let key = relative_key(repo, path).or_else(|| relative_key(root, path))?;
        files.get(&key).copied()
    }
}

/// Inspect `folder`. Missing git and non-repos are reported, never panicked.
pub fn inspect(folder: &Path) -> RepoState {
    if !git_available() {
        return RepoState::GitMissing;
    }
    let inside = git_output(folder, &["rev-parse", "--is-inside-work-tree"]);
    match inside {
        Ok(text) if text.trim() == "true" => {}
        _ => return RepoState::NotARepo,
    }
    let root = git_output(folder, &["rev-parse", "--show-toplevel"])
        .ok()
        .map(|s| PathBuf::from(s.trim()))
        .unwrap_or_else(|| folder.to_path_buf());
    let branch = git_output(&root, &["rev-parse", "--abbrev-ref", "HEAD"])
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "HEAD".into());
    let porcelain = git_output(&root, &["status", "--porcelain=v1", "-uall"]).unwrap_or_default();
    let (files, staged, unstaged) = parse_porcelain(&porcelain);
    RepoState::Ready {
        root,
        branch,
        files,
        staged,
        unstaged,
    }
}

pub fn git_available() -> bool {
    static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        git_command()
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

/// Stage one path relative to the repo root.
pub fn stage(repo: &Path, rel: &str) -> Result<(), String> {
    git_ok(repo, &["add", "--", rel])
}

pub fn unstage(repo: &Path, rel: &str) -> Result<(), String> {
    git_ok(repo, &["restore", "--staged", "--", rel])
}

pub fn stage_all(repo: &Path) -> Result<(), String> {
    git_ok(repo, &["add", "-A"])
}

pub fn commit(repo: &Path, message: &str) -> Result<String, String> {
    let message = message.trim();
    if message.is_empty() {
        return Err("Commit message is empty".into());
    }
    git_ok(repo, &["commit", "-m", message])?;
    git_output(repo, &["rev-parse", "--short", "HEAD"]).map(|s| s.trim().to_string())
}

/// Gutter marks for `current` compared with the last committed (or indexed) text.
pub fn gutter_marks_for_file(repo: &Path, rel: &str, current: &str) -> Vec<(usize, GutterMark)> {
    let old = head_or_index_text(repo, rel).unwrap_or_default();
    gutter_marks(&old, current)
}

pub fn gutter_marks(old: &str, new: &str) -> Vec<(usize, GutterMark)> {
    let old_lines: Vec<&str> = split_lines(old);
    let new_lines: Vec<&str> = split_lines(new);
    if old_lines == new_lines {
        return Vec::new();
    }
    if old_lines.is_empty() {
        return (0..new_lines.len())
            .map(|i| (i, GutterMark::Added))
            .collect();
    }

    let lcs = lcs_table(&old_lines, &new_lines);
    let mut marks = Vec::new();
    let mut i = old_lines.len();
    let mut j = new_lines.len();
    let mut pending_deleted = false;
    while i > 0 || j > 0 {
        if i > 0 && j > 0 && old_lines[i - 1] == new_lines[j - 1] {
            if pending_deleted {
                marks.push((j, GutterMark::Deleted));
                pending_deleted = false;
            }
            i -= 1;
            j -= 1;
        } else if j > 0 && (i == 0 || lcs[i][j - 1] >= lcs[i - 1][j]) {
            let kind = if i > 0 && lcs[i - 1][j] == lcs[i][j - 1] {
                i -= 1;
                GutterMark::Modified
            } else {
                GutterMark::Added
            };
            marks.push((j - 1, kind));
            j -= 1;
            pending_deleted = false;
        } else if i > 0 {
            pending_deleted = true;
            i -= 1;
        }
    }
    if pending_deleted {
        marks.push((0, GutterMark::Deleted));
    }
    marks.sort_by_key(|(row, _)| *row);
    marks.dedup_by_key(|(row, _)| *row);
    marks
}

fn split_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        Vec::new()
    } else {
        text.lines().collect()
    }
}

fn lcs_table(a: &[&str], b: &[&str]) -> Vec<Vec<usize>> {
    let mut table = vec![vec![0; b.len() + 1]; a.len() + 1];
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            table[i][j] = if a[i - 1] == b[j - 1] {
                table[i - 1][j - 1] + 1
            } else {
                table[i - 1][j].max(table[i][j - 1])
            };
        }
    }
    table
}

fn head_or_index_text(repo: &Path, rel: &str) -> Option<String> {
    git_output(repo, &["show", &format!("HEAD:{rel}")])
        .ok()
        .or_else(|| git_output(repo, &["show", &format!(":{rel}")]).ok())
}

pub fn parse_porcelain(text: &str) -> (HashMap<String, FileStatus>, Vec<String>, Vec<String>) {
    let mut files = HashMap::new();
    let mut staged = Vec::new();
    let mut unstaged = Vec::new();
    for line in text.lines() {
        if line.len() < 3 {
            continue;
        }
        let x = line.as_bytes()[0] as char;
        let y = line.as_bytes()[1] as char;
        let mut path = line[3..].to_string();
        if let Some((_, new)) = path.split_once(" -> ") {
            path = new.to_string();
        }
        path = path.replace('\\', "/");
        let status = classify(x, y);
        if x != ' ' && x != '?' {
            staged.push(path.clone());
        }
        if y != ' ' || x == '?' {
            unstaged.push(path.clone());
        }
        files.insert(path, status);
    }
    (files, staged, unstaged)
}

fn classify(x: char, y: char) -> FileStatus {
    if x == '?' && y == '?' {
        FileStatus::Untracked
    } else if x == 'U' || y == 'U' || (x == 'A' && y == 'A') || (x == 'D' && y == 'D') {
        FileStatus::Conflict
    } else if y == 'M' || y == 'T' {
        FileStatus::Modified
    } else if y == 'D' {
        FileStatus::Deleted
    } else if x == 'R' || y == 'R' {
        FileStatus::Renamed
    } else if x == 'A' {
        FileStatus::Added
    } else if x == 'D' {
        FileStatus::Deleted
    } else if x == 'M' || x == 'T' {
        FileStatus::Staged
    } else {
        FileStatus::Modified
    }
}

pub fn relative_key(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    Some(rel.to_string_lossy().replace('\\', "/"))
}

fn git_ok(cwd: &Path, args: &[&str]) -> Result<(), String> {
    git_output(cwd, args).map(|_| ())
}

fn git_output(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let output = git_command()
        .args(args)
        .current_dir(cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| format!("git failed to start: {err}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&output.stderr);
        Err(if err.trim().is_empty() {
            format!("git {} failed", args.join(" "))
        } else {
            err.trim().to_string()
        })
    }
}

fn git_command() -> Command {
    let mut cmd = Command::new("git");
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd.env("LC_ALL", "C");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rgide-git-{name}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(dir: &Path, args: &[&str]) {
        let status = git_command()
            .args(args)
            .current_dir(dir)
            .status()
            .expect("git should run in tests");
        assert!(status.success(), "git {args:?} failed");
    }

    fn init_repo(dir: &Path) {
        git(dir, &["init"]);
        git(dir, &["config", "user.email", "rgide@example.com"]);
        git(dir, &["config", "user.name", "RGIDE"]);
        git(dir, &["config", "commit.gpgsign", "false"]);
    }

    #[test]
    fn missing_folder_is_not_a_repo() {
        if !git_available() {
            return;
        }
        let dir = temp_dir("norepo");
        assert_eq!(inspect(&dir), RepoState::NotARepo);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn inspect_reports_branch_and_untracked_file() {
        if !git_available() {
            return;
        }
        let dir = temp_dir("status");
        init_repo(&dir);
        fs::write(dir.join("main.rg"), "fn main(): Int { return 0; }\n").unwrap();
        git(&dir, &["add", "main.rg"]);
        git(&dir, &["commit", "-m", "init"]);
        fs::write(dir.join("extra.rg"), "mod extra;\n").unwrap();
        fs::write(dir.join("main.rg"), "fn main(): Int { return 1; }\n").unwrap();

        match inspect(&dir) {
            RepoState::Ready {
                branch,
                files,
                unstaged,
                ..
            } => {
                assert!(!branch.is_empty());
                assert_eq!(files.get("extra.rg"), Some(&FileStatus::Untracked));
                assert_eq!(files.get("main.rg"), Some(&FileStatus::Modified));
                assert!(unstaged.iter().any(|p| p == "extra.rg"));
            }
            other => panic!("expected a repo, got {other:?}"),
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn stage_and_commit_round_trip() {
        if !git_available() {
            return;
        }
        let dir = temp_dir("commit");
        init_repo(&dir);
        fs::write(dir.join("a.rg"), "mod a;\n").unwrap();
        stage(&dir, "a.rg").unwrap();
        let sha = commit(&dir, "add a").unwrap();
        assert!(!sha.is_empty());
        match inspect(&dir) {
            RepoState::Ready { files, .. } => assert!(files.is_empty()),
            other => panic!("expected clean repo, got {other:?}"),
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn gutter_marks_added_modified_and_deleted_lines() {
        let old = "one\ntwo\nthree\n";
        let new = "one\nTWO\nthree\nfour\n";
        let marks = gutter_marks(old, new);
        assert!(marks.iter().any(|(_, k)| *k == GutterMark::Modified));
        assert!(marks.iter().any(|(_, k)| *k == GutterMark::Added));

        let deleted = gutter_marks("one\ntwo\nthree\n", "one\nthree\n");
        assert!(deleted.iter().any(|(_, k)| *k == GutterMark::Deleted));
        assert!(gutter_marks("same\n", "same\n").is_empty());
    }

    #[test]
    fn porcelain_parses_rename_and_untracked() {
        let (files, staged, unstaged) =
            parse_porcelain("R  old.rg -> new.rg\n?? scratch.rg\n M dirty.rg\n");
        assert_eq!(files.get("new.rg"), Some(&FileStatus::Renamed));
        assert_eq!(files.get("scratch.rg"), Some(&FileStatus::Untracked));
        assert_eq!(files.get("dirty.rg"), Some(&FileStatus::Modified));
        assert!(staged.iter().any(|p| p == "new.rg"));
        assert!(unstaged.iter().any(|p| p == "scratch.rg"));
    }
}
