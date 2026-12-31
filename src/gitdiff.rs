//! Working-tree diffs against HEAD, and one-line blame.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameLine {
    pub author: String,
    pub summary: String,
    pub relative: String,
    pub commit: String,
}

/// Unified diff of `rel` in `repo` against HEAD. Untracked files become an added file.
pub fn working_tree_patch(repo: &Path, rel: &str) -> Result<String, String> {
    let tracked = git_output(repo, &["ls-files", "--error-unmatch", "--", rel]).is_ok();
    if tracked {
        let patch = git_output(repo, &["diff", "HEAD", "--", rel])?;
        if patch.trim().is_empty() {
            return Ok(String::new());
        }
        return Ok(patch);
    }
    let path = repo.join(rel);
    let text = std::fs::read_to_string(&path).map_err(|err| err.to_string())?;
    Ok(untracked_patch(rel, &text))
}

pub fn head_text(repo: &Path, rel: &str) -> String {
    git_output(repo, &["show", &format!("HEAD:{rel}")]).unwrap_or_default()
}

/// Blame one 1-based line of `rel`.
pub fn blame_line(repo: &Path, rel: &str, line: usize) -> Result<BlameLine, String> {
    let spec = format!("{line},{line}");
    let text = git_output(repo, &["blame", "-L", &spec, "--line-porcelain", "--", rel])?;
    parse_blame(&text).ok_or_else(|| "no blame for this line".into())
}

pub fn parse_blame(text: &str) -> Option<BlameLine> {
    let mut commit = String::new();
    let mut author = String::new();
    let mut summary = String::new();
    let mut author_time = None;
    for (ix, line) in text.lines().enumerate() {
        if ix == 0 {
            commit = line.split_whitespace().next().unwrap_or("").to_string();
        } else if let Some(value) = line.strip_prefix("author ") {
            author = value.to_string();
        } else if let Some(value) = line.strip_prefix("author-time ") {
            author_time = value.parse::<u64>().ok();
        } else if let Some(value) = line.strip_prefix("summary ") {
            summary = value.to_string();
        }
    }
    if author.is_empty() && summary.is_empty() {
        return None;
    }
    Some(BlameLine {
        author,
        summary,
        relative: author_time
            .map(relative_time)
            .unwrap_or_else(|| "unknown time".into()),
        commit,
    })
}

pub fn relative_time(unix: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(unix);
    let delta = now.saturating_sub(unix);
    if delta < 60 {
        "just now".into()
    } else if delta < 3600 {
        format!("{} min ago", delta / 60)
    } else if delta < 86400 {
        format!("{} hr ago", delta / 3600)
    } else if delta < 86400 * 30 {
        format!("{} days ago", delta / 86400)
    } else if delta < 86400 * 365 {
        format!("{} mo ago", delta / (86400 * 30))
    } else {
        format!("{} yr ago", delta / (86400 * 365))
    }
}

fn untracked_patch(rel: &str, text: &str) -> String {
    let mut patch =
        format!("diff --git a/{rel} b/{rel}\nnew file mode 100644\n--- /dev/null\n+++ b/{rel}\n");
    let lines: Vec<&str> = text.lines().collect();
    patch.push_str(&format!("@@ -0,0 +1,{} @@\n", lines.len().max(1)));
    if lines.is_empty() {
        patch.push_str("+\n");
    } else {
        for line in lines {
            patch.push('+');
            patch.push_str(line);
            patch.push('\n');
        }
    }
    patch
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
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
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

pub fn repo_relative(repo: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(repo).ok()?;
    Some(rel.to_string_lossy().replace('\\', "/"))
}

pub fn absolutize(repo: &Path, rel: &str) -> PathBuf {
    repo.join(rel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rgide-diff-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(dir: &Path, args: &[&str]) {
        let status = git_command()
            .args(args)
            .current_dir(dir)
            .status()
            .expect("git");
        assert!(status.success(), "{args:?}");
    }

    #[test]
    fn parses_porcelain_blame() {
        let text = "\
abc123 1 1 1
author Ada
author-time 1700000000
summary Add greet
filename main.rg
\tfn greet() {}
";
        let blame = parse_blame(text).unwrap();
        assert_eq!(blame.author, "Ada");
        assert_eq!(blame.summary, "Add greet");
        assert_eq!(blame.commit, "abc123");
    }

    #[test]
    fn working_tree_diff_and_blame() {
        if git_command().arg("--version").status().is_err() {
            return;
        }
        let dir = temp();
        git(&dir, &["init"]);
        git(&dir, &["config", "user.email", "rgide@example.com"]);
        git(&dir, &["config", "user.name", "RGIDE"]);
        git(&dir, &["config", "commit.gpgsign", "false"]);
        fs::write(dir.join("main.rg"), "fn main() {\n    return 0;\n}\n").unwrap();
        git(&dir, &["add", "main.rg"]);
        git(&dir, &["commit", "-m", "start"]);
        fs::write(dir.join("main.rg"), "fn main() {\n    return 1;\n}\n").unwrap();
        let patch = working_tree_patch(&dir, "main.rg").unwrap();
        assert!(patch.contains("-    return 0;"), "{patch}");
        assert!(patch.contains("+    return 1;"), "{patch}");
        let blame = blame_line(&dir, "main.rg", 1).unwrap();
        assert_eq!(blame.author, "RGIDE");
        assert_eq!(blame.summary, "start");
        let _ = fs::remove_dir_all(dir);
    }
}
