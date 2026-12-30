//! Integrated terminal backed by a platform PTY (ConPTY on Windows).

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Debug, Clone)]
pub enum TermEvent {
    Output(String),
    Finished { code: Option<i32> },
}

pub struct TerminalSession {
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
    child: Arc<Mutex<Box<dyn Child + Send + Sync>>>,
    killer: Arc<Mutex<Box<dyn portable_pty::ChildKiller + Send + Sync>>>,
    pub events: Receiver<TermEvent>,
}

impl TerminalSession {
    /// Start the platform shell in `cwd`.
    pub fn spawn_shell(cwd: Option<&Path>) -> Result<Self, String> {
        let mut cmd = if cfg!(windows) {
            let mut c = CommandBuilder::new("powershell.exe");
            c.arg("-NoLogo");
            c
        } else {
            let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into());
            CommandBuilder::new(shell)
        };
        if let Some(cwd) = cwd {
            cmd.cwd(cwd);
        }
        spawn(cmd)
    }

    /// Run `program` with `args` attached to a PTY so stdin works.
    pub fn spawn_program(
        program: &Path,
        args: &[&str],
        cwd: Option<&Path>,
    ) -> Result<Self, String> {
        let mut cmd = CommandBuilder::new(program);
        for arg in args {
            cmd.arg(arg);
        }
        if let Some(cwd) = cwd {
            cmd.cwd(cwd);
        }
        spawn(cmd)
    }

    pub fn write_all(&self, bytes: &[u8]) -> Result<(), String> {
        let mut writer = self
            .writer
            .lock()
            .map_err(|_| "terminal writer poisoned".to_string())?;
        writer
            .write_all(bytes)
            .and_then(|_| writer.flush())
            .map_err(|err| format!("terminal write failed: {err}"))
    }

    pub fn write_line(&self, line: &str) -> Result<(), String> {
        let mut payload = line.as_bytes().to_vec();
        if cfg!(windows) {
            payload.extend_from_slice(b"\r\n");
        } else {
            payload.push(b'\r');
        }
        self.write_all(&payload)
    }

    pub fn resize(&self, rows: u16, cols: u16) {
        if let Ok(master) = self.master.lock() {
            let _ = master.resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            });
        }
    }

    pub fn stop(&self) {
        if let Ok(mut killer) = self.killer.lock() {
            let _ = killer.kill();
        }
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
        }
    }
}

fn spawn(cmd: CommandBuilder) -> Result<TerminalSession, String> {
    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows: 24,
            cols: 100,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|err| format!("failed to open terminal: {err}"))?;
    let child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|err| format!("failed to start program: {err}"))?;
    let killer = child.clone_killer();
    let reader = pair
        .master
        .try_clone_reader()
        .map_err(|err| format!("failed to read terminal: {err}"))?;
    let writer = pair
        .master
        .take_writer()
        .map_err(|err| format!("failed to write terminal: {err}"))?;
    let writer = Arc::new(Mutex::new(writer));

    let (tx, rx) = mpsc::channel();
    // Start reading before dropping the slave so early ConPTY output is not lost.
    spawn_reader(reader, writer.clone(), tx.clone());
    // Drop the slave after spawn so the master can observe EOF, matching
    // portable-pty's examples. Leaving it open can stall ConPTY on Windows.
    drop(pair.slave);

    let child = Arc::new(Mutex::new(child));
    let waiter = child.clone();
    thread::spawn(move || {
        let code = loop {
            let status = {
                let Ok(mut child) = waiter.lock() else {
                    break None;
                };
                match child.try_wait() {
                    Ok(Some(status)) => Some(status.exit_code() as i32),
                    Ok(None) => None,
                    Err(_) => break None,
                }
            };
            if let Some(code) = status {
                break Some(code);
            }
            thread::sleep(std::time::Duration::from_millis(30));
        };
        let _ = tx.send(TermEvent::Finished { code });
    });

    Ok(TerminalSession {
        writer,
        master: Arc::new(Mutex::new(pair.master)),
        child,
        killer: Arc::new(Mutex::new(killer)),
        events: rx,
    })
}

fn spawn_reader(
    mut reader: Box<dyn Read + Send>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    tx: Sender<TermEvent>,
) {
    thread::spawn(move || {
        let mut buf = [0u8; 4096];
        let mut pending = Vec::new();
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    pending.extend_from_slice(&buf[..n]);
                    // ConPTY asks for the cursor position with CSI 6 n and
                    // stalls until the terminal answers.
                    let mut search_from = 0;
                    while let Some(rel) = pending[search_from..]
                        .windows(4)
                        .position(|window| window == b"\x1b[6n")
                    {
                        if let Ok(mut writer) = writer.lock() {
                            let _ = writer.write_all(b"\x1b[1;1R");
                            let _ = writer.flush();
                        }
                        search_from += rel + 4;
                    }
                    let keep_from = pending
                        .iter()
                        .rposition(|byte| *byte == 0x1b)
                        .filter(|ix| pending.len() - ix < 4)
                        .unwrap_or(pending.len());
                    let raw = String::from_utf8_lossy(&pending[..keep_from]);
                    let text = strip_ansi(&raw);
                    pending.drain(..keep_from);
                    if !text.is_empty() && tx.send(TermEvent::Output(text)).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
}

/// Drop CSI / OSC sequences so the panel stays readable.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    let mut body = String::new();
                    let mut complete = false;
                    for c in chars.by_ref() {
                        if c.is_ascii_alphabetic() {
                            complete = true;
                            break;
                        }
                        body.push(c);
                    }
                    if !complete {
                        // Incomplete CSI: keep the bytes so a split read cannot
                        // swallow the rest of the chunk.
                        out.push('\u{1b}');
                        out.push('[');
                        out.push_str(&body);
                    }
                }
                Some(']') => {
                    chars.next();
                    let mut body = String::new();
                    let mut complete = false;
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' {
                            complete = true;
                            break;
                        }
                        if c == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            complete = true;
                            break;
                        }
                        body.push(c);
                    }
                    if !complete {
                        out.push('\u{1b}');
                        out.push(']');
                        out.push_str(&body);
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        if ch == '\r' {
            continue;
        }
        out.push(ch);
    }
    out
}

pub fn default_shell_label() -> &'static str {
    if cfg!(windows) { "powershell" } else { "shell" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn strips_csi_and_osc() {
        let raw = "\u{1b}[31mred\u{1b}[0m \u{1b}]0;title\u{7}ok\r\n";
        assert_eq!(strip_ansi(raw), "red ok\n");
    }

    #[test]
    fn incomplete_osc_does_not_swallow_following_text() {
        let raw = "\u{1b}]0;title-without-bel hello-rgide-pty";
        assert!(strip_ansi(raw).contains("hello-rgide-pty"));
    }

    #[test]
    fn strips_cursor_position_query() {
        assert_eq!(strip_ansi("\u{1b}[6nhello-rgide-pty"), "hello-rgide-pty");
    }

    #[test]
    fn pty_echo_round_trip() {
        let _guard = pty_test_lock();
        let session = if cfg!(windows) {
            TerminalSession::spawn_program(
                Path::new("cmd.exe"),
                &["/C", "echo hello-rgide-pty"],
                None,
            )
        } else {
            TerminalSession::spawn_program(Path::new("echo"), &["hello-rgide-pty"], None)
        }
        .expect("pty should start");

        let output = collect_output(&session, "hello-rgide-pty", Duration::from_secs(15));
        session.stop();
        assert!(
            output.contains("hello-rgide-pty"),
            "expected PTY output to contain hello-rgide-pty, got {output:?}"
        );
    }

    #[test]
    fn a_finished_program_reports_exit_while_the_reader_may_stay_open() {
        let _guard = pty_test_lock();
        let session = if cfg!(windows) {
            TerminalSession::spawn_program(Path::new("cmd.exe"), &["/C", "exit", "0"], None)
        } else {
            TerminalSession::spawn_program(Path::new("true"), &[], None)
        }
        .expect("pty should start");

        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        let mut finished = false;
        while std::time::Instant::now() < deadline {
            match session.events.recv_timeout(Duration::from_millis(200)) {
                Ok(TermEvent::Finished { code }) => {
                    assert_eq!(code, Some(0));
                    finished = true;
                    break;
                }
                Ok(TermEvent::Output(_)) => {}
                Err(_) => {}
            }
        }
        session.stop();
        assert!(
            finished,
            "the waiter must report Finished after the process exits"
        );
    }

    #[test]
    fn pty_accepts_stdin() {
        let _guard = pty_test_lock();
        let session = if cfg!(windows) {
            TerminalSession::spawn_program(
                Path::new("powershell.exe"),
                &[
                    "-NoLogo",
                    "-Command",
                    "$n = Read-Host; Write-Output \"got:$n\"",
                ],
                None,
            )
        } else {
            TerminalSession::spawn_program(Path::new("cat"), &[], None)
        }
        .expect("pty should start");

        session.write_line("typed-input").unwrap();
        if !cfg!(windows) {
            session.write_all(&[4]).ok(); // EOF for cat
        }

        let output = collect_output(&session, "typed-input", Duration::from_secs(15));
        session.stop();
        assert!(
            output.contains("typed-input"),
            "expected the PTY program to receive typed-input, got {output:?}"
        );
    }

    fn pty_test_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    fn collect_output(session: &TerminalSession, needle: &str, timeout: Duration) -> String {
        let mut output = String::new();
        let deadline = std::time::Instant::now() + timeout;
        let mut finished = false;
        while std::time::Instant::now() < deadline {
            match session.events.recv_timeout(Duration::from_millis(200)) {
                Ok(TermEvent::Output(text)) => {
                    output.push_str(&text);
                    if output.contains(needle) {
                        return output;
                    }
                }
                Ok(TermEvent::Finished { .. }) => {
                    finished = true;
                }
                Err(_) if finished => break,
                Err(_) => {}
            }
        }
        output
    }
}
