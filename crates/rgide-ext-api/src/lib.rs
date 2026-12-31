//! Versioned API for RGIDE extensions.
//!
//! Extensions are Rust crates compiled to `wasm32-unknown-unknown`. The host
//! loads API version [`API_VERSION`] only. Later host versions keep this ABI
//! and add new imports beside it.

use serde::{Deserialize, Serialize};

/// ABI version exported by `rgide_api_version` and required by the manifest `api` field.
pub const API_VERSION: u32 = 1;

/// Where a context-menu item appears.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MenuTarget {
    Editor,
    Explorer,
    Tab,
}

impl MenuTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Editor => "editor",
            Self::Explorer => "explorer",
            Self::Tab => "tab",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "editor" => Some(Self::Editor),
            "explorer" => Some(Self::Explorer),
            "tab" => Some(Self::Tab),
            _ => None,
        }
    }
}

/// How the host highlights a registered language.
///
/// `Rules` uses the built-in lexer and the language's keyword and comment lists.
/// `Ffi` is reserved for a later native highlighter. The host accepts the value
/// and treats the language as plain text until that support lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum HighlightEngine {
    #[default]
    Rules,
    Ffi,
}

/// A language an extension adds to the editor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Language {
    pub id: String,
    pub name: String,
    /// File extensions without the leading dot, matched case-insensitively.
    pub extensions: Vec<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub line_comment: Option<String>,
    #[serde(default)]
    pub block_comment: Option<(String, String)>,
    #[serde(default)]
    pub engine: HighlightEngine,
}

/// Host calls available while an extension is activating or running a command.
pub struct Host {
    _private: (),
}

impl Host {
    fn new() -> Self {
        Self { _private: () }
    }

    pub fn log(&self, message: &str) {
        sys::log(message);
    }

    pub fn set_status(&self, message: &str) {
        sys::set_status(message);
    }

    pub fn register_command(&self, id: &str, title: &str) {
        sys::register_command(id, title);
    }

    pub fn register_toolbar_button(&self, id: &str, label: &str, command: &str) {
        sys::register_toolbar_button(id, label, command);
    }

    pub fn register_menu_item(&self, target: MenuTarget, id: &str, label: &str, command: &str) {
        sys::register_menu_item(target.as_str(), id, label, command);
    }

    pub fn register_language(&self, language: &Language) {
        let json = serde_json::to_string(language).unwrap_or_else(|_| "{}".into());
        sys::register_language(&json);
    }

    /// Current document text, or an empty string when no file is open.
    pub fn document_text(&self) -> String {
        sys::document_text()
    }

    /// Replace the current document. Returns false when no file is open.
    pub fn set_document_text(&self, text: &str) -> bool {
        sys::set_document_text(text)
    }

    /// Path of the current document, if one is open.
    pub fn document_path(&self) -> Option<String> {
        let path = sys::document_path();
        if path.is_empty() { None } else { Some(path) }
    }
}

/// Export the extension entry points the host calls.
///
/// ```ignore
/// rgide_ext_api::export_extension! {
///     activate: activate,
///     run: run_command,
/// }
/// ```
#[macro_export]
macro_rules! export_extension {
    (activate: $activate:path, run: $run:path $(,)?) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn rgide_api_version() -> i32 {
            $crate::API_VERSION as i32
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn rgide_alloc(size: i32) -> i32 {
            $crate::guest_alloc(size)
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn rgide_dealloc(ptr: i32, size: i32) {
            $crate::guest_dealloc(ptr, size)
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn rgide_activate() -> i32 {
            let mut host = $crate::Host::guest();
            $activate(&mut host);
            0
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn rgide_run_command(ptr: i32, len: i32) -> i32 {
            let id = $crate::guest_string(ptr, len);
            let mut host = $crate::Host::guest();
            $run(&mut host, &id);
            0
        }
    };
}

impl Host {
    #[doc(hidden)]
    pub fn guest() -> Self {
        Self::new()
    }
}

#[doc(hidden)]
pub fn guest_alloc(size: i32) -> i32 {
    if size <= 0 {
        return 0;
    }
    let mut buf = Vec::<u8>::with_capacity(size as usize);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr as i32
}

#[doc(hidden)]
pub fn guest_dealloc(ptr: i32, size: i32) {
    if ptr == 0 || size <= 0 {
        return;
    }
    unsafe {
        drop(Vec::from_raw_parts(ptr as *mut u8, 0, size as usize));
    }
}

#[doc(hidden)]
pub fn guest_string(ptr: i32, len: i32) -> String {
    if ptr == 0 || len <= 0 {
        return String::new();
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(target_arch = "wasm32")]
mod sys {
    #[link(wasm_import_module = "rgide")]
    unsafe extern "C" {
        fn host_log(ptr: i32, len: i32);
        fn host_set_status(ptr: i32, len: i32);
        fn host_register_command(id_ptr: i32, id_len: i32, title_ptr: i32, title_len: i32);
        fn host_register_toolbar(
            id_ptr: i32,
            id_len: i32,
            label_ptr: i32,
            label_len: i32,
            command_ptr: i32,
            command_len: i32,
        );
        fn host_register_menu(
            target_ptr: i32,
            target_len: i32,
            id_ptr: i32,
            id_len: i32,
            label_ptr: i32,
            label_len: i32,
            command_ptr: i32,
            command_len: i32,
        );
        fn host_register_language(ptr: i32, len: i32);
        fn host_document_len() -> i32;
        fn host_document_read(ptr: i32, cap: i32) -> i32;
        fn host_document_write(ptr: i32, len: i32) -> i32;
        fn host_document_path(ptr: i32, cap: i32) -> i32;
    }

    fn with_bytes(text: &str, f: impl FnOnce(i32, i32)) {
        f(text.as_ptr() as i32, text.len() as i32);
    }

    pub fn log(message: &str) {
        with_bytes(message, |ptr, len| unsafe { host_log(ptr, len) });
    }

    pub fn set_status(message: &str) {
        with_bytes(message, |ptr, len| unsafe { host_set_status(ptr, len) });
    }

    pub fn register_command(id: &str, title: &str) {
        unsafe {
            host_register_command(
                id.as_ptr() as i32,
                id.len() as i32,
                title.as_ptr() as i32,
                title.len() as i32,
            )
        }
    }

    pub fn register_toolbar_button(id: &str, label: &str, command: &str) {
        unsafe {
            host_register_toolbar(
                id.as_ptr() as i32,
                id.len() as i32,
                label.as_ptr() as i32,
                label.len() as i32,
                command.as_ptr() as i32,
                command.len() as i32,
            )
        }
    }

    pub fn register_menu_item(target: &str, id: &str, label: &str, command: &str) {
        unsafe {
            host_register_menu(
                target.as_ptr() as i32,
                target.len() as i32,
                id.as_ptr() as i32,
                id.len() as i32,
                label.as_ptr() as i32,
                label.len() as i32,
                command.as_ptr() as i32,
                command.len() as i32,
            )
        }
    }

    pub fn register_language(json: &str) {
        with_bytes(json, |ptr, len| unsafe { host_register_language(ptr, len) });
    }

    pub fn document_text() -> String {
        let len = unsafe { host_document_len() };
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u8; len as usize];
        let read = unsafe { host_document_read(buf.as_mut_ptr() as i32, len) };
        if read <= 0 {
            return String::new();
        }
        buf.truncate(read as usize);
        String::from_utf8_lossy(&buf).into_owned()
    }

    pub fn set_document_text(text: &str) -> bool {
        with_bytes_ret(text, |ptr, len| unsafe { host_document_write(ptr, len) }) != 0
    }

    fn with_bytes_ret(text: &str, f: impl FnOnce(i32, i32) -> i32) -> i32 {
        f(text.as_ptr() as i32, text.len() as i32)
    }

    pub fn document_path() -> String {
        let mut buf = vec![0u8; 4096];
        let read = unsafe { host_document_path(buf.as_mut_ptr() as i32, buf.len() as i32) };
        if read <= 0 {
            return String::new();
        }
        buf.truncate(read as usize);
        String::from_utf8_lossy(&buf).into_owned()
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod sys {
    pub fn log(_message: &str) {}
    pub fn set_status(_message: &str) {}
    pub fn register_command(_id: &str, _title: &str) {}
    pub fn register_toolbar_button(_id: &str, _label: &str, _command: &str) {}
    pub fn register_menu_item(_target: &str, _id: &str, _label: &str, _command: &str) {}
    pub fn register_language(_json: &str) {}
    pub fn document_text() -> String {
        String::new()
    }
    pub fn set_document_text(_text: &str) -> bool {
        false
    }
    pub fn document_path() -> String {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_version_is_one() {
        assert_eq!(API_VERSION, 1);
    }

    #[test]
    fn language_json_round_trip_keeps_ffi_engine() {
        let language = Language {
            id: "notes".into(),
            name: "Notes".into(),
            extensions: vec!["note".into()],
            keywords: vec!["todo".into()],
            line_comment: Some("#".into()),
            block_comment: None,
            engine: HighlightEngine::Ffi,
        };
        let json = serde_json::to_string(&language).unwrap();
        let parsed: Language = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.engine, HighlightEngine::Ffi);
        assert_eq!(MenuTarget::parse("editor"), Some(MenuTarget::Editor));
    }
}
