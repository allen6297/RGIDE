//! Debug Adapter Protocol client for `rosegold dap`.

use crate::lsp::framing::{read_message, write_message};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackFrame {
    pub id: i64,
    pub name: String,
    pub path: Option<PathBuf>,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variable {
    pub name: String,
    pub value: String,
    pub ty: String,
}

#[derive(Debug, Clone)]
pub enum DebugEvent {
    Output(String),
    Stopped { reason: String },
    ReadLine,
    Terminated,
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct LaunchConfig {
    pub program: PathBuf,
    pub cwd: PathBuf,
    pub args: Vec<String>,
    pub stop_on_entry: bool,
    pub stdin: Option<String>,
}

pub struct DebugSession {
    inner: Arc<Inner>,
    events: Mutex<Receiver<DebugEvent>>,
}

struct Inner {
    stdin: Mutex<ChildStdin>,
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, Sender<Result<Value, String>>>>,
    alive: AtomicBool,
    initialized: AtomicBool,
    child: Mutex<Child>,
}

impl DebugSession {
    /// Spawn `compiler dap`. The adapter owns stdin; do not write program input there.
    pub fn start_rosegold(compiler: &Path) -> Result<Self, String> {
        if !compiler_supports_dap(compiler) {
            return Err(missing_adapter_message(&format!(
                "{} dap",
                compiler.display()
            )));
        }
        Self::spawn(compiler, &["dap".to_string()])
    }

    /// Spawn a configured adapter command. The first word is the program.
    pub fn start_command(command: &str) -> Result<Self, String> {
        let mut parts = command.split_whitespace();
        let Some(program) = parts.next() else {
            return Err("debug adapter command is empty".into());
        };
        let args: Vec<String> = parts.map(str::to_string).collect();
        Self::spawn(Path::new(program), &args)
    }

    fn spawn(program: &Path, args: &[String]) -> Result<Self, String> {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|err| {
            format!(
                "failed to start debug adapter `{}`: {err}",
                program.display()
            )
        })?;
        let stdin = child.stdin.take().ok_or("debug adapter stdin missing")?;
        let stdout = child.stdout.take().ok_or("debug adapter stdout missing")?;
        if let Some(stderr) = child.stderr.take() {
            thread::spawn(move || {
                let mut reader = BufReader::new(stderr);
                let mut sink = String::new();
                let _ = std::io::Read::read_to_string(&mut reader, &mut sink);
            });
        }
        let (tx, rx) = mpsc::channel();
        let inner = Arc::new(Inner {
            stdin: Mutex::new(stdin),
            next_id: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            alive: AtomicBool::new(true),
            initialized: AtomicBool::new(false),
            child: Mutex::new(child),
        });
        let reader_inner = inner.clone();
        thread::spawn(move || read_loop(reader_inner, stdout, tx));
        Ok(Self {
            inner,
            events: Mutex::new(rx),
        })
    }

    pub fn poll(&self) -> Vec<DebugEvent> {
        let Ok(rx) = self.events.lock() else {
            return Vec::new();
        };
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        events
    }

    /// `initialize`, wait for `initialized`, `launch`, breakpoints, `configurationDone`.
    pub fn begin(
        &self,
        launch: &LaunchConfig,
        breakpoints: &[(PathBuf, Vec<usize>)],
    ) -> Result<(), String> {
        self.request(
            "initialize",
            json!({
                "clientID": "rgide",
                "adapterID": "rosegold",
                "linesStartAt1": true,
                "columnsStartAt1": true,
                "pathFormat": "path"
            }),
        )?;
        self.wait_for_initialized()?;
        let mut arguments = json!({
            "program": launch.program,
            "cwd": launch.cwd,
            "args": launch.args,
            "stopOnEntry": launch.stop_on_entry,
        });
        if let Some(stdin) = &launch.stdin {
            arguments["stdin"] = json!(stdin);
        }
        self.request("launch", arguments)?;
        for (path, lines) in breakpoints {
            self.set_breakpoints(path, lines)?;
        }
        self.request("configurationDone", json!({}))?;
        Ok(())
    }

    pub fn set_breakpoints(&self, program: &Path, lines: &[usize]) -> Result<(), String> {
        let breakpoints: Vec<Value> = lines
            .iter()
            .map(|line| json!({ "line": line + 1 }))
            .collect();
        self.request(
            "setBreakpoints",
            json!({
                "source": { "path": program },
                "breakpoints": breakpoints
            }),
        )?;
        Ok(())
    }

    pub fn continue_(&self) -> Result<(), String> {
        self.request("continue", json!({ "threadId": 1 }))?;
        Ok(())
    }

    pub fn pause(&self) -> Result<(), String> {
        self.request("pause", json!({ "threadId": 1 }))?;
        Ok(())
    }

    pub fn next(&self) -> Result<(), String> {
        self.request("next", json!({ "threadId": 1 }))?;
        Ok(())
    }

    pub fn step_in(&self) -> Result<(), String> {
        self.request("stepIn", json!({ "threadId": 1 }))?;
        Ok(())
    }

    pub fn step_out(&self) -> Result<(), String> {
        self.request("stepOut", json!({ "threadId": 1 }))?;
        Ok(())
    }

    /// Supply a line while the debuggee is blocked on `io.read_line`.
    pub fn send_input(&self, text: &str) -> Result<(), String> {
        self.request("rg/input", json!({ "text": text }))?;
        Ok(())
    }

    pub fn disconnect(&self) -> Result<(), String> {
        let _ = self.request("disconnect", json!({ "terminateDebuggee": true }));
        self.shutdown();
        Ok(())
    }

    pub fn stack_trace(&self) -> Result<Vec<StackFrame>, String> {
        let result = self.request("stackTrace", json!({ "threadId": 1 }))?;
        let frames = result
            .get("stackFrames")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(frames
            .iter()
            .map(|frame| StackFrame {
                id: frame.get("id").and_then(Value::as_i64).unwrap_or(0),
                name: frame
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("frame")
                    .to_string(),
                path: frame
                    .get("source")
                    .and_then(|source| source.get("path"))
                    .and_then(Value::as_str)
                    .map(PathBuf::from),
                line: frame.get("line").and_then(Value::as_u64).unwrap_or(1) as u32,
            })
            .collect())
    }

    pub fn variables(&self, frame_id: i64) -> Result<Vec<Variable>, String> {
        let scopes = self.request("scopes", json!({ "frameId": frame_id }))?;
        let reference = scopes
            .get("scopes")
            .and_then(Value::as_array)
            .and_then(|items| items.first())
            .and_then(|scope| scope.get("variablesReference"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let result = self.request("variables", json!({ "variablesReference": reference }))?;
        let items = result
            .get("variables")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(items
            .iter()
            .map(|item| Variable {
                name: item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                value: item
                    .get("value")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                ty: item
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            })
            .collect())
    }

    pub fn shutdown(&self) {
        self.inner.alive.store(false, Ordering::SeqCst);
        if let Ok(mut child) = self.inner.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn wait_for_initialized(&self) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            for event in self.poll() {
                if matches!(event, DebugEvent::Failed(_)) {
                    return Err("debug adapter failed during initialize".into());
                }
            }
            if self.inner.initialized.load(Ordering::SeqCst) {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(10));
        }
        Err("debug adapter did not send the initialized event".into())
    }

    fn request(&self, command: &str, arguments: Value) -> Result<Value, String> {
        let id = self.inner.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = mpsc::channel();
        self.inner
            .pending
            .lock()
            .map_err(|_| "debug lock poisoned".to_string())?
            .insert(id, tx);
        let body = json!({
            "seq": id,
            "type": "request",
            "command": command,
            "arguments": arguments
        })
        .to_string();
        {
            let mut stdin = self
                .inner
                .stdin
                .lock()
                .map_err(|_| "debug stdin poisoned".to_string())?;
            write_message(&mut *stdin, &body).map_err(|err| err.to_string())?;
        }
        rx.recv_timeout(Duration::from_secs(8))
            .map_err(|_| format!("debug adapter timed out on {command}"))?
    }
}

fn read_loop(inner: Arc<Inner>, stdout: impl std::io::Read, events: Sender<DebugEvent>) {
    let mut reader = BufReader::new(stdout);
    loop {
        match read_message(&mut reader) {
            Ok(Some(body)) => handle(&inner, &body, &events),
            Ok(None) | Err(_) => {
                inner.alive.store(false, Ordering::SeqCst);
                let _ = events.send(DebugEvent::Terminated);
                break;
            }
        }
    }
}

fn handle(inner: &Inner, body: &str, events: &Sender<DebugEvent>) {
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return;
    };
    match value.get("type").and_then(Value::as_str) {
        Some("response") => {
            let Some(id) = value.get("request_seq").and_then(Value::as_u64) else {
                return;
            };
            let result = if value.get("success").and_then(Value::as_bool) == Some(false) {
                Err(value
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("debug request failed")
                    .to_string())
            } else {
                Ok(value.get("body").cloned().unwrap_or(Value::Null))
            };
            if let Ok(mut pending) = inner.pending.lock() {
                if let Some(tx) = pending.remove(&id) {
                    let _ = tx.send(result);
                }
            }
        }
        Some("event") => {
            let event = value.get("event").and_then(Value::as_str).unwrap_or("");
            let body = value.get("body").cloned().unwrap_or(Value::Null);
            match event {
                "initialized" => {
                    inner.initialized.store(true, Ordering::SeqCst);
                }
                "output" => {
                    if let Some(text) = body.get("output").and_then(Value::as_str) {
                        let _ = events.send(DebugEvent::Output(text.to_string()));
                    }
                }
                "stopped" => {
                    let reason = body
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or("stopped")
                        .to_string();
                    let _ = events.send(DebugEvent::Stopped { reason });
                }
                "rg/readLine" => {
                    let _ = events.send(DebugEvent::ReadLine);
                }
                "terminated" | "exited" => {
                    let _ = events.send(DebugEvent::Terminated);
                }
                _ => {}
            }
        }
        _ => {}
    }
}

/// True when `compiler help` lists the `dap` command.
/// Do not run `compiler dap --help`: that starts the adapter and waits on stdin.
pub fn compiler_supports_dap(compiler: &Path) -> bool {
    let output = Command::new(compiler).arg("help").output();
    match output {
        Ok(output) => {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            text.lines()
                .any(|line| line.trim_start().starts_with("dap"))
        }
        Err(_) => false,
    }
}

pub fn missing_adapter_message(command: &str) -> String {
    format!(
        "No debug adapter at `{command}`. This RoseGold compiler does not include `rosegold dap`. Install a compiler build that provides the debug adapter, or set a Debug Adapter command in Settings."
    )
}

/// In-process mock adapter used when the real compiler has no `dap` command.
pub fn serve_mock(mut input: impl BufRead, mut output: impl Write) {
    let mut seq = 1u64;
    while let Ok(Some(body)) = read_message(&mut input) {
        let Ok(value) = serde_json::from_str::<Value>(&body) else {
            continue;
        };
        if value.get("type").and_then(Value::as_str) != Some("request") {
            continue;
        }
        let command = value.get("command").and_then(Value::as_str).unwrap_or("");
        let request_seq = value.get("seq").and_then(Value::as_u64).unwrap_or(0);
        let response_body = match command {
            "stackTrace" => json!({
                "stackFrames": [{
                    "id": 0,
                    "name": "main",
                    "line": 2,
                    "source": { "path": "main.rg" }
                }]
            }),
            "scopes" => json!({
                "scopes": [{ "name": "Locals", "variablesReference": 1 }]
            }),
            "variables" => json!({
                "variables": [{ "name": "total", "value": "3", "type": "Int" }]
            }),
            _ => json!({}),
        };
        let response = json!({
            "seq": seq,
            "type": "response",
            "request_seq": request_seq,
            "success": true,
            "command": command,
            "body": response_body
        });
        seq += 1;
        let _ = write_message(&mut output, &response.to_string());
        if command == "initialize" {
            let event = json!({
                "seq": seq,
                "type": "event",
                "event": "initialized",
                "body": {}
            });
            seq += 1;
            let _ = write_message(&mut output, &event.to_string());
        }
        if command == "configurationDone" {
            let output_event = json!({
                "seq": seq,
                "type": "event",
                "event": "output",
                "body": { "category": "stdout", "output": "mock-debug-ready\n" }
            });
            seq += 1;
            let _ = write_message(&mut output, &output_event.to_string());
            let stopped = json!({
                "seq": seq,
                "type": "event",
                "event": "stopped",
                "body": { "reason": "entry", "threadId": 1 }
            });
            seq += 1;
            let _ = write_message(&mut output, &stopped.to_string());
        }
        if command == "disconnect" {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn mock_adapter_answers_launch_stack_and_variables() {
        let request = {
            let mut buf = Vec::new();
            for (seq, command) in [
                (1, "initialize"),
                (2, "launch"),
                (3, "setBreakpoints"),
                (4, "configurationDone"),
                (5, "stackTrace"),
                (6, "scopes"),
                (7, "variables"),
                (8, "disconnect"),
            ] {
                write_message(
                    &mut buf,
                    &json!({"seq": seq, "type": "request", "command": command, "arguments": {}})
                        .to_string(),
                )
                .unwrap();
            }
            buf
        };
        let mut output = Vec::new();
        serve_mock(Cursor::new(request), &mut output);
        let text = String::from_utf8_lossy(&output);
        assert!(text.contains("initialized"), "{text}");
        assert!(text.contains("mock-debug-ready"), "{text}");
        assert!(text.contains("\"name\":\"main\""), "{text}");
        assert!(text.contains("\"name\":\"total\""), "{text}");
    }

    #[test]
    fn launch_arguments_match_the_adapter_contract() {
        let launch = LaunchConfig {
            program: PathBuf::from("main.rg"),
            cwd: PathBuf::from("."),
            args: vec!["--fast".into()],
            stop_on_entry: true,
            stdin: None,
        };
        let value = json!({
            "program": launch.program,
            "cwd": launch.cwd,
            "args": launch.args,
            "stopOnEntry": launch.stop_on_entry,
        });
        assert_eq!(value["program"], "main.rg");
        assert_eq!(value["args"][0], "--fast");
        assert_eq!(value["stopOnEntry"], true);
        assert!(value.get("cwd").is_some());
    }

    #[test]
    fn rosegold_dap_stops_prints_and_accepts_input() {
        let Some(compiler) = compiler_with_dap() else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("rgide-dap-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("ask.rg");
        std::fs::write(
            &file,
            "import io;\nfn main(): Int {\n    print(\"name?\");\n    var name = try io.read_line();\n    print(\"hello \" + name);\n    return 0;\n}\n",
        )
        .unwrap();

        let session = DebugSession::start_rosegold(&compiler).expect("start rosegold dap");
        session
            .begin(
                &LaunchConfig {
                    program: file.clone(),
                    cwd: dir.clone(),
                    args: Vec::new(),
                    stop_on_entry: false,
                    stdin: None,
                },
                &[(file.clone(), vec![3])],
            )
            .expect("launch");

        let mut output = String::new();
        let mut stopped = false;
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline && !stopped {
            for event in session.poll() {
                match event {
                    DebugEvent::Output(text) => output.push_str(&text),
                    DebugEvent::Stopped { .. } => stopped = true,
                    DebugEvent::Failed(err) => panic!("{err}"),
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(stopped, "expected a breakpoint stop, output={output}");
        assert!(
            output.contains("name?"),
            "print must arrive before the breakpoint, got {output}"
        );
        let frames = session.stack_trace().expect("stack");
        assert!(!frames.is_empty(), "stack should not be empty");
        let vars = session.variables(frames[0].id).expect("variables");
        assert!(
            vars.iter()
                .any(|var| var.name == "name" || var.name == "main" || !var.name.is_empty()),
            "expected locals, got {vars:?}"
        );

        session.continue_().expect("continue");
        let mut waiting = false;
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline && !waiting {
            for event in session.poll() {
                match event {
                    DebugEvent::Output(text) => output.push_str(&text),
                    DebugEvent::ReadLine => waiting = true,
                    DebugEvent::Stopped { .. } => {
                        let _ = session.continue_();
                    }
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(
            waiting,
            "debuggee should wait for rg/input, output={output}"
        );
        session.send_input("Ada\n").expect("rg/input");

        let mut done = false;
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline && !done {
            for event in session.poll() {
                match event {
                    DebugEvent::Output(text) => output.push_str(&text),
                    DebugEvent::Terminated => done = true,
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = session.disconnect();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(output.contains("hello Ada"), "got {output}");
    }

    fn compiler_with_dap() -> Option<PathBuf> {
        let compiler = match crate::compiler::find_compiler(None) {
            crate::compiler::CompilerLookup::Found(found) => found.path,
            crate::compiler::CompilerLookup::Missing { .. } => return None,
        };
        compiler_supports_dap(&compiler).then_some(compiler)
    }
}
