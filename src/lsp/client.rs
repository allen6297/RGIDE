//! Blocking JSON-RPC client for `rosegold lsp`.

use super::framing::{read_message, write_message};
use crate::compiler::lsp_command;
use crate::file_tree::is_rosegold_file;
use crate::pos::{offset_to_position, position_to_offset};
use crate::uri::{path_to_uri, uri_to_path};
use lsp_types::{
    CompletionItem, CompletionItemKind, Diagnostic, DiagnosticSeverity, Hover, HoverContents,
    LocationLink, MarkedString, Position, Range, Uri,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Clone)]
pub struct LspClient {
    inner: Arc<Inner>,
}

struct Inner {
    stdin: Mutex<ChildStdin>,
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, Sender<Result<Value, String>>>>,
    diagnostics: Mutex<HashMap<String, Vec<Diagnostic>>>,
    open_docs: Mutex<HashMap<String, i32>>,
    alive: AtomicBool,
    child: Mutex<Child>,
}

impl LspClient {
    pub fn start(compiler: &Path, root: Option<&Path>) -> Result<Self, String> {
        let mut child = lsp_command(compiler)
            .spawn()
            .map_err(|err| format!("failed to start `{} lsp`: {err}", compiler.display()))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "lsp stdin missing".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "lsp stdout missing".to_string())?;
        if let Some(stderr) = child.stderr.take() {
            thread::Builder::new()
                .name("rgide-lsp-stderr".into())
                .spawn(move || {
                    let mut reader = BufReader::new(stderr);
                    let mut sink = Vec::new();
                    let _ = reader.read_to_end(&mut sink);
                })
                .map_err(|err| err.to_string())?;
        }

        let inner = Arc::new(Inner {
            stdin: Mutex::new(stdin),
            next_id: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            diagnostics: Mutex::new(HashMap::new()),
            open_docs: Mutex::new(HashMap::new()),
            alive: AtomicBool::new(true),
            child: Mutex::new(child),
        });

        let reader_inner = inner.clone();
        thread::Builder::new()
            .name("rgide-lsp".into())
            .spawn(move || read_loop(reader_inner, stdout))
            .map_err(|err| err.to_string())?;

        let client = Self { inner };
        client.initialize(root)?;
        Ok(client)
    }

    pub fn is_alive(&self) -> bool {
        self.inner.alive.load(Ordering::SeqCst)
    }

    /// Stop the language server process. Safe to call more than once.
    pub fn shutdown(&self) {
        self.inner.alive.store(false, Ordering::SeqCst);
        if let Ok(mut child) = self.inner.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// RoseGold LSP is only for `.rg` files.
    pub fn accepts(path: &Path) -> bool {
        is_rosegold_file(path)
    }

    pub fn document_open(&self, path: &Path) -> bool {
        let uri = path_to_uri(path);
        self.inner
            .open_docs
            .lock()
            .ok()
            .is_some_and(|docs| docs.contains_key(&uri))
    }

    pub fn diagnostics_for(&self, uri: &str) -> Vec<Diagnostic> {
        let Some(path) = uri_to_path(uri) else {
            return Vec::new();
        };
        if !Self::accepts(&path) {
            return Vec::new();
        }
        self.inner
            .diagnostics
            .lock()
            .ok()
            .and_then(|map| map.get(uri).cloned())
            .unwrap_or_default()
    }

    pub fn sync_document(&self, path: &Path, text: &str) -> Result<(), String> {
        if !Self::accepts(path) {
            return Ok(());
        }
        let uri = path_to_uri(path);
        let mut docs = self
            .inner
            .open_docs
            .lock()
            .map_err(|_| "lsp lock poisoned".to_string())?;
        if let Some(version) = docs.get_mut(&uri) {
            *version += 1;
            let version = *version;
            drop(docs);
            self.notify(
                "textDocument/didChange",
                json!({
                    "textDocument": { "uri": uri, "version": version },
                    "contentChanges": [{ "text": text }],
                }),
            )
        } else {
            docs.insert(uri.clone(), 1);
            drop(docs);
            self.notify(
                "textDocument/didOpen",
                json!({
                    "textDocument": {
                        "uri": uri,
                        "languageId": "rosegold",
                        "version": 1,
                        "text": text,
                    }
                }),
            )
        }
    }

    pub fn close_document(&self, path: &Path) {
        if !Self::accepts(path) {
            return;
        }
        let uri = path_to_uri(path);
        if let Ok(mut docs) = self.inner.open_docs.lock() {
            docs.remove(&uri);
        }
        let _ = self.notify(
            "textDocument/didClose",
            json!({ "textDocument": { "uri": uri } }),
        );
    }

    pub fn hover(&self, path: &Path, text: &str, offset: usize) -> Result<Option<Hover>, String> {
        self.sync_document(path, text)?;
        let pos = offset_to_position(text, offset);
        let result = self.request(
            "textDocument/hover",
            json!({
                "textDocument": { "uri": path_to_uri(path) },
                "position": { "line": pos.line, "character": pos.character },
            }),
        )?;
        if result.is_null() {
            return Ok(None);
        }
        serde_json::from_value(result)
            .map(Some)
            .map_err(|err| err.to_string())
    }

    pub fn completions(
        &self,
        path: &Path,
        text: &str,
        offset: usize,
    ) -> Result<Vec<CompletionItem>, String> {
        self.sync_document(path, text)?;
        let pos = offset_to_position(text, offset);
        let result = self.request(
            "textDocument/completion",
            json!({
                "textDocument": { "uri": path_to_uri(path) },
                "position": { "line": pos.line, "character": pos.character },
            }),
        )?;
        parse_completions(result)
    }

    pub fn definitions(
        &self,
        path: &Path,
        text: &str,
        offset: usize,
    ) -> Result<Vec<LocationLink>, String> {
        self.sync_document(path, text)?;
        let pos = offset_to_position(text, offset);
        let result = self.request(
            "textDocument/definition",
            json!({
                "textDocument": { "uri": path_to_uri(path) },
                "position": { "line": pos.line, "character": pos.character },
            }),
        )?;
        parse_definitions(result, text)
    }

    pub fn inlay_hints(&self, path: &Path, text: &str) -> Result<Value, String> {
        self.sync_document(path, text)?;
        let end = offset_to_position(text, text.len());
        self.request(
            "textDocument/inlayHint",
            json!({
                "textDocument": { "uri": path_to_uri(path) },
                "range": {
                    "start": { "line": 0, "character": 0 },
                    "end": { "line": end.line, "character": end.character }
                }
            }),
        )
    }

    pub fn format(&self, path: &Path, text: &str) -> Result<Option<String>, String> {
        self.sync_document(path, text)?;
        let result = self.request(
            "textDocument/formatting",
            json!({
                "textDocument": { "uri": path_to_uri(path) },
                "options": { "tabSize": 4, "insertSpaces": true },
            }),
        )?;
        if let Some(edits) = result.as_array() {
            if let Some(first) = edits.first() {
                if let Some(new_text) = first.get("newText").and_then(Value::as_str) {
                    return Ok(Some(new_text.to_string()));
                }
            }
            if edits.is_empty() {
                return Ok(None);
            }
        }
        Ok(None)
    }

    fn initialize(&self, root: Option<&Path>) -> Result<(), String> {
        let root_uri = root.map(path_to_uri);
        let _ = self.request(
            "initialize",
            json!({
                "processId": std::process::id(),
                "rootUri": root_uri,
                "capabilities": {},
                "clientInfo": { "name": "RGIDE", "version": env!("CARGO_PKG_VERSION") },
            }),
        )?;
        self.notify("initialized", json!({}))
    }

    fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        if !self.is_alive() {
            return Err("language server is not running".into());
        }
        let id = self.inner.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx): (Sender<Result<Value, String>>, Receiver<_>) = mpsc::channel();
        self.inner
            .pending
            .lock()
            .map_err(|_| "lsp lock poisoned".to_string())?
            .insert(id, tx);
        let body = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        self.write(&body.to_string())?;
        rx.recv_timeout(Duration::from_secs(8))
            .map_err(|_| format!("language server timed out on {method}"))?
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        let body = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        self.write(&body.to_string())
    }

    fn write(&self, body: &str) -> Result<(), String> {
        let mut stdin = self
            .inner
            .stdin
            .lock()
            .map_err(|_| "lsp lock poisoned".to_string())?;
        write_message(&mut *stdin, body).map_err(|err| err.to_string())
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::SeqCst);
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn read_loop(inner: Arc<Inner>, stdout: std::process::ChildStdout) {
    let mut reader = BufReader::new(stdout);
    while inner.alive.load(Ordering::SeqCst) {
        match read_message(&mut reader) {
            Ok(Some(body)) => handle_message(&inner, &body),
            Ok(None) | Err(_) => break,
        }
    }
    inner.alive.store(false, Ordering::SeqCst);
}

fn handle_message(inner: &Inner, body: &str) {
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return;
    };
    if let Some(method) = value.get("method").and_then(Value::as_str) {
        if method == "textDocument/publishDiagnostics" {
            store_diagnostics(inner, value.get("params"));
        }
        return;
    }
    let Some(id) = value.get("id").and_then(Value::as_u64) else {
        return;
    };
    let result = if let Some(error) = value.get("error") {
        Err(error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("lsp error")
            .to_string())
    } else {
        Ok(value.get("result").cloned().unwrap_or(Value::Null))
    };
    if let Ok(mut pending) = inner.pending.lock() {
        if let Some(tx) = pending.remove(&id) {
            let _ = tx.send(result);
        }
    }
}

fn store_diagnostics(inner: &Inner, params: Option<&Value>) {
    let Some(params) = params else {
        return;
    };
    let Some(uri) = params.get("uri").and_then(Value::as_str) else {
        return;
    };
    let items = params
        .get("diagnostics")
        .cloned()
        .unwrap_or(Value::Array(vec![]));
    let diagnostics = serde_json::from_value::<Vec<Diagnostic>>(items).unwrap_or_default();
    if let Ok(mut map) = inner.diagnostics.lock() {
        map.insert(uri.to_string(), diagnostics);
    }
}

fn parse_completions(result: Value) -> Result<Vec<CompletionItem>, String> {
    if result.is_null() {
        return Ok(Vec::new());
    }
    if let Ok(items) = serde_json::from_value::<Vec<CompletionItem>>(result.clone()) {
        return Ok(items);
    }
    if let Some(items) = result.get("items") {
        return serde_json::from_value(items.clone()).map_err(|err| err.to_string());
    }
    Ok(Vec::new())
}

fn parse_definitions(result: Value, _text: &str) -> Result<Vec<LocationLink>, String> {
    if result.is_null() {
        return Ok(Vec::new());
    }
    if let Ok(links) = serde_json::from_value::<Vec<LocationLink>>(result.clone()) {
        return Ok(links);
    }
    if let Ok(link) = serde_json::from_value::<LocationLink>(result.clone()) {
        return Ok(vec![link]);
    }
    // RoseGold returns a Location object, not LocationLink.
    if let Some(uri) = result.get("uri").and_then(Value::as_str) {
        let range = parse_range(result.get("range"));
        let target_uri: Uri = uri.parse().map_err(|err| format!("{err}"))?;
        return Ok(vec![LocationLink {
            origin_selection_range: None,
            target_uri,
            target_range: range,
            target_selection_range: range,
        }]);
    }
    if let Some(items) = result.as_array() {
        let mut links = Vec::new();
        for item in items {
            links.extend(parse_definitions(item.clone(), _text)?);
        }
        return Ok(links);
    }
    Ok(Vec::new())
}

fn parse_range(value: Option<&Value>) -> Range {
    let Some(value) = value else {
        return Range::default();
    };
    serde_json::from_value(value.clone()).unwrap_or_default()
}

pub fn diagnostic_severity(severity: Option<DiagnosticSeverity>) -> DiagnosticSeverity {
    severity.unwrap_or(DiagnosticSeverity::ERROR)
}

pub fn hover_markdown(hover: &Hover) -> String {
    match &hover.contents {
        HoverContents::Scalar(MarkedString::String(s)) => s.clone(),
        HoverContents::Scalar(MarkedString::LanguageString(s)) => s.value.clone(),
        HoverContents::Array(items) => items
            .iter()
            .map(|item| match item {
                MarkedString::String(s) => s.clone(),
                MarkedString::LanguageString(s) => s.value.clone(),
            })
            .collect::<Vec<_>>()
            .join("\n\n"),
        HoverContents::Markup(markup) => markup.value.clone(),
    }
}

pub fn completion_kind_label(kind: Option<CompletionItemKind>) -> &'static str {
    match kind {
        Some(CompletionItemKind::FUNCTION) | Some(CompletionItemKind::METHOD) => "fn",
        Some(CompletionItemKind::CLASS) | Some(CompletionItemKind::STRUCT) => "type",
        Some(CompletionItemKind::KEYWORD) => "kw",
        Some(CompletionItemKind::VARIABLE) => "var",
        _ => "item",
    }
}

/// Convert an LSP diagnostic range into character columns for gpui-component.
pub fn diagnostic_char_range(text: &str, range: Range) -> (Position, Position) {
    let start_off = position_to_offset(text, range.start.line, range.start.character);
    let end_off = position_to_offset(text, range.end.line, range.end.character);
    let start = offset_to_char_position(text, start_off);
    let end = offset_to_char_position(text, end_off);
    (start, end)
}

fn offset_to_char_position(text: &str, offset: usize) -> Position {
    let mut line = 0u32;
    let mut character = 0u32;
    for (i, ch) in text.char_indices() {
        if i >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            character = 0;
        } else {
            character += 1;
        }
    }
    Position { line, character }
}

pub fn uri_of(path: &PathBuf) -> String {
    path_to_uri(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::find_compiler;
    use std::path::PathBuf;
    use std::thread;
    use std::time::Duration;

    fn compiler_path() -> Option<PathBuf> {
        match find_compiler(None) {
            crate::compiler::CompilerLookup::Found(found) => Some(found.path),
            crate::compiler::CompilerLookup::Missing { .. } => None,
        }
    }

    #[test]
    fn lsp_hover_and_definition_when_compiler_is_available() {
        let Some(compiler) = compiler_path() else {
            return;
        };
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/hello");
        let main = root.join("main.rg");
        let text = std::fs::read_to_string(&main).expect("sample main.rg");
        let client = LspClient::start(&compiler, Some(&root)).expect("start rosegold lsp");
        client.sync_document(&main, &text).expect("didOpen");

        let hover = client
            .hover(&main, &text, text.find("greet").expect("greet"))
            .expect("hover");
        let hover = hover.expect("hover result");
        let markdown = hover_markdown(&hover);
        assert!(
            markdown.contains("greet"),
            "hover should mention greet, got {markdown}"
        );

        let defs = client
            .definitions(&main, &text, text.find("greet").expect("greet"))
            .expect("definition");
        assert!(!defs.is_empty(), "expected a definition for greet");
        let target = defs[0].target_uri.as_str();
        assert!(
            target.contains("util.rg"),
            "greet should be defined in util.rg, got {target}"
        );

        // Give the server a moment to publish diagnostics for a valid file.
        thread::sleep(Duration::from_millis(200));
        let diagnostics = client.diagnostics_for(&path_to_uri(&main));
        assert!(
            diagnostics.is_empty(),
            "sample program should be clean, got {diagnostics:?}"
        );

        let bad = "mod main;\nfn main(): Int {\n    return \"nope\";\n}\n";
        client.sync_document(&main, bad).expect("didChange");
        let mut saw_error = false;
        for _ in 0..20 {
            thread::sleep(Duration::from_millis(50));
            if !client.diagnostics_for(&path_to_uri(&main)).is_empty() {
                saw_error = true;
                break;
            }
        }
        assert!(saw_error, "invalid source should publish diagnostics");
        client.shutdown();
        assert!(!client.is_alive());
    }

    #[test]
    fn language_server_accepts_only_rg_paths() {
        for name in [
            "c_add.c",
            "c_add.h",
            "cpp_add.cpp",
            "lib.rs",
            "add.lua",
            "guide.md",
            "page.html",
            "inbox.note",
        ] {
            assert!(!LspClient::accepts(Path::new(name)), "{name}");
        }
        assert!(LspClient::accepts(Path::new("main.rg")));
        assert!(LspClient::accepts(Path::new("MAIN.RG")));
    }

    #[test]
    fn non_rg_sync_does_not_open_the_document() {
        let Some(compiler) = compiler_path() else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("rgide-lsp-norg-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let source = dir.join("c_add.c");
        std::fs::write(
            &source,
            "/* not RoseGold */\nlong long c_add() { return 0; }\n",
        )
        .expect("write c file");
        let client = LspClient::start(&compiler, Some(&dir)).expect("start rosegold lsp");
        client
            .sync_document(&source, "/* not RoseGold */\n")
            .expect("non-rg sync is ignored");
        assert!(!client.document_open(&source));
        thread::sleep(Duration::from_millis(200));
        assert!(
            client.diagnostics_for(&path_to_uri(&source)).is_empty(),
            "C files must not receive RoseGold diagnostics"
        );
        client.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn lsp_inlay_hints_include_parameters_and_types() {
        let Some(compiler) = compiler_path() else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("rgide-hints-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("hints.rg");
        let text = "fn add(a: Int, b: Int): Int {\n    return a + b;\n}\nfn main(): Int {\n    var name = \"hi\";\n    var total = add(1, 2);\n    print(name);\n    print(total);\n    return 0;\n}\n";
        std::fs::write(&path, text).unwrap();
        let client = LspClient::start(&compiler, Some(&dir)).expect("start lsp");
        let result = client.inlay_hints(&path, text).expect("inlay hints");
        let hints = crate::hints::parse_lsp_hints(&result);
        let labels: Vec<String> = hints
            .iter()
            .map(|hint| match &hint.label {
                lsp_types::InlayHintLabel::String(label) => label.clone(),
                _ => String::new(),
            })
            .collect();
        let saved = std::fs::read_to_string(&path).unwrap();
        client.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            labels.iter().any(|label| label.contains("a:"))
                && labels.iter().any(|label| label.starts_with(':')),
            "expected parameter and type hints, got {labels:?} from {result}"
        );
        assert_eq!(text, saved);
    }
}
