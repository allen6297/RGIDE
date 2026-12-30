//! Non-blocking `rosegold run` with streamed output.

use crate::compiler::run_command;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Debug, Clone)]
pub enum RunEvent {
    Line(String),
    Finished { code: Option<i32> },
}

pub struct RunSession {
    child: Arc<Mutex<Child>>,
    pub events: Receiver<RunEvent>,
}

impl RunSession {
    pub fn start(compiler: &Path, file: &Path, cwd: Option<&Path>) -> Result<Self, String> {
        let mut cmd = run_command(compiler, file, None);
        if let Some(cwd) = cwd {
            cmd.current_dir(cwd);
        }
        spawn_session(cmd)
    }

    pub fn stop(&self) {
        if let Ok(mut child) = self.child.lock() {
            kill_tree(&mut child);
        }
    }
}

fn spawn_session(mut cmd: Command) -> Result<RunSession, String> {
    let mut child = cmd
        .spawn()
        .map_err(|err| format!("failed to start program: {err}"))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let child = Arc::new(Mutex::new(child));
    let (tx, rx) = mpsc::channel();

    if let Some(stdout) = stdout {
        spawn_reader(stdout, tx.clone(), "");
    }
    if let Some(stderr) = stderr {
        spawn_reader(stderr, tx.clone(), "");
    }

    let waiter = child.clone();
    thread::spawn(move || {
        let code = loop {
            let status = {
                let Ok(mut child) = waiter.lock() else {
                    break None;
                };
                match child.try_wait() {
                    Ok(Some(status)) => Some(status),
                    Ok(None) => None,
                    Err(_) => break None,
                }
            };
            if let Some(status) = status {
                break status.code();
            }
            thread::sleep(std::time::Duration::from_millis(30));
        };
        let _ = tx.send(RunEvent::Finished { code });
    });

    Ok(RunSession { child, events: rx })
}

fn spawn_reader<R: std::io::Read + Send + 'static>(stream: R, tx: Sender<RunEvent>, prefix: &str) {
    let prefix = prefix.to_string();
    thread::spawn(move || {
        let reader = BufReader::new(stream);
        for line in reader.lines() {
            match line {
                Ok(line) => {
                    let text = if prefix.is_empty() {
                        line
                    } else {
                        format!("{prefix}{line}")
                    };
                    if tx.send(RunEvent::Line(text)).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
}

fn kill_tree(child: &mut Child) {
    #[cfg(windows)]
    {
        let pid = child.id();
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    let _ = child.kill();
}

pub fn run_cwd(file: &Path, folder: Option<&PathBuf>) -> PathBuf {
    folder
        .cloned()
        .or_else(|| file.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn missing_compiler_fails_cleanly() {
        let err = match RunSession::start(
            Path::new("/definitely/missing/rosegold"),
            Path::new("main.rg"),
            None,
        ) {
            Ok(_) => panic!("expected missing compiler to fail"),
            Err(err) => err,
        };
        assert!(err.contains("failed to start"));
    }

    #[test]
    fn streams_stdout_from_a_helper() {
        // Use the platform echo so this test does not need the compiler.
        let mut cmd = if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.args(["/C", "echo hello-rgide"]);
            c
        } else {
            let mut c = Command::new("echo");
            c.arg("hello-rgide");
            c
        };
        cmd.stdout(std::process::Stdio::piped());
        cmd.stderr(std::process::Stdio::piped());
        let session = spawn_session(cmd).unwrap();
        let mut saw = false;
        let mut finished = false;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            match session
                .events
                .recv_timeout(std::time::Duration::from_millis(200))
            {
                Ok(RunEvent::Line(line)) if line.contains("hello-rgide") => saw = true,
                Ok(RunEvent::Finished { .. }) => finished = true,
                Ok(_) => {}
                Err(_) if finished => break,
                Err(_) => {}
            }
            if saw && finished {
                break;
            }
        }
        assert!(saw);
        let _ = fs::metadata(".");
        let _ = SystemTime::now().duration_since(UNIX_EPOCH);
    }
}
