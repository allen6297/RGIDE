//! Drive `rosegold repl` over a pipe.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;

pub struct ReplSession {
    child: Child,
    stdin: ChildStdin,
    pub lines: Receiver<String>,
}

impl ReplSession {
    pub fn start(compiler: &Path, cwd: Option<&Path>) -> Result<Self, String> {
        let mut command = Command::new(compiler);
        command
            .arg("repl")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(cwd) = cwd {
            command.current_dir(cwd);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command
            .spawn()
            .map_err(|err| format!("failed to start repl: {err}"))?;
        let stdin = child.stdin.take().ok_or("repl stdin missing")?;
        let stdout = child.stdout.take().ok_or("repl stdout missing")?;
        let stderr = child.stderr.take().ok_or("repl stderr missing")?;
        let (tx, rx) = mpsc::channel();
        let tx_err = tx.clone();
        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        thread::spawn(move || {
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(Result::ok) {
                if tx_err.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            stdin,
            lines: rx,
        })
    }

    pub fn send(&mut self, source: &str) -> Result<(), String> {
        let mut text = source.replace("\r\n", "\n");
        if !text.ends_with('\n') {
            text.push('\n');
        }
        self.stdin
            .write_all(text.as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|err| format!("repl write failed: {err}"))
    }

    pub fn stop(&mut self) {
        let _ = self.send(":quit");
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ReplSession {
    fn drop(&mut self) {
        self.stop();
    }
}

/// True when brackets and braces are balanced enough to submit.
pub fn input_complete(source: &str) -> bool {
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escape = false;
    for ch in source.chars() {
        if in_str {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' | '(' | '[' => depth += 1,
            '}' | ')' | ']' => depth -= 1,
            _ => {}
        }
    }
    depth <= 0 && !in_str
}

pub fn repl_supported(compiler: &Path) -> bool {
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
        .any(|line| line.trim_start().starts_with("repl"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiline_input_waits_for_closing_brace() {
        assert!(!input_complete("fn add(a: Int, b: Int): Int {"));
        assert!(input_complete(
            "fn add(a: Int, b: Int): Int {\n    return a + b;\n}"
        ));
        assert!(input_complete("1 + 2"));
    }
}
