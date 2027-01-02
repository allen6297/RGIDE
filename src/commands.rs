//! Built-in commands shown in the command palette.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandItem {
    pub id: &'static str,
    pub title: &'static str,
    pub keys: &'static str,
}

pub fn builtin_commands() -> &'static [CommandItem] {
    &[
        CommandItem {
            id: "open-folder",
            title: "Open Folder",
            keys: "Ctrl+Shift+O",
        },
        CommandItem {
            id: "open-file",
            title: "Open File",
            keys: "Ctrl+O",
        },
        CommandItem {
            id: "new-file",
            title: "New File",
            keys: "Ctrl+N",
        },
        CommandItem {
            id: "save",
            title: "Save",
            keys: "Ctrl+S",
        },
        CommandItem {
            id: "save-all",
            title: "Save All",
            keys: "Ctrl+Shift+S",
        },
        CommandItem {
            id: "format",
            title: "Format Document",
            keys: "Shift+Alt+F",
        },
        CommandItem {
            id: "run",
            title: "Run",
            keys: "F5",
        },
        CommandItem {
            id: "check",
            title: "Check",
            keys: "",
        },
        CommandItem {
            id: "mobile-build",
            title: "Mobile Build",
            keys: "",
        },
        CommandItem {
            id: "mobile-build-ios",
            title: "Mobile Build iOS",
            keys: "",
        },
        CommandItem {
            id: "mobile-build-android",
            title: "Mobile Build Android",
            keys: "",
        },
        CommandItem {
            id: "debug",
            title: "Debug",
            keys: "Ctrl+F5",
        },
        CommandItem {
            id: "stop",
            title: "Stop",
            keys: "Shift+F5",
        },
        CommandItem {
            id: "toggle-breakpoint",
            title: "Toggle Breakpoint",
            keys: "F9",
        },
        CommandItem {
            id: "settings",
            title: "Open Settings",
            keys: "",
        },
        CommandItem {
            id: "split-right",
            title: "Split Editor Right",
            keys: "Ctrl+\\",
        },
        CommandItem {
            id: "split-down",
            title: "Split Editor Down",
            keys: "Ctrl+Shift+\\",
        },
        CommandItem {
            id: "toggle-preview",
            title: "Toggle Preview",
            keys: "",
        },
        CommandItem {
            id: "preview-side",
            title: "Preview to Side",
            keys: "",
        },
        CommandItem {
            id: "quick-open",
            title: "Quick Open",
            keys: "Ctrl+P",
        },
        CommandItem {
            id: "search",
            title: "Search in Project",
            keys: "Ctrl+Shift+F",
        },
        CommandItem {
            id: "problems",
            title: "Show Problems",
            keys: "",
        },
        CommandItem {
            id: "references",
            title: "Find References",
            keys: "Shift+F12",
        },
        CommandItem {
            id: "definition",
            title: "Go to Definition",
            keys: "F12",
        },
        CommandItem {
            id: "rename",
            title: "Rename Symbol",
            keys: "F2",
        },
        CommandItem {
            id: "quick-fix",
            title: "Quick Fix",
            keys: "Ctrl+.",
        },
        CommandItem {
            id: "tests",
            title: "Show Tests",
            keys: "Ctrl+Shift+T",
        },
        CommandItem {
            id: "repl",
            title: "Open REPL",
            keys: "Ctrl+Shift+Y",
        },
        CommandItem {
            id: "diff",
            title: "Open Diff",
            keys: "Ctrl+Shift+D",
        },
        CommandItem {
            id: "blame",
            title: "Toggle Inline Blame",
            keys: "Ctrl+Alt+B",
        },
        CommandItem {
            id: "toggle-explorer",
            title: "Toggle Explorer",
            keys: "Ctrl+B",
        },
        CommandItem {
            id: "toggle-output",
            title: "Toggle Output",
            keys: "Ctrl+J",
        },
        CommandItem {
            id: "interpreter",
            title: "Run with Interpreter",
            keys: "",
        },
        CommandItem {
            id: "llvm",
            title: "Run with LLVM",
            keys: "",
        },
        CommandItem {
            id: "wasm",
            title: "Run with Wasm",
            keys: "",
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_lists_run_debug_split_and_settings() {
        let ids: Vec<_> = builtin_commands().iter().map(|item| item.id).collect();
        for id in [
            "run",
            "check",
            "mobile-build",
            "mobile-build-ios",
            "mobile-build-android",
            "debug",
            "split-right",
            "split-down",
            "settings",
            "search",
        ] {
            assert!(ids.contains(&id), "missing {id}");
        }
        let run = builtin_commands()
            .iter()
            .find(|item| item.id == "run")
            .unwrap();
        assert_eq!(run.keys, "F5");
    }
}
