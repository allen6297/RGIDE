//! RGIDE main window.

use crate::breakpoints::BreakpointStore;
use crate::compiler::{self, CompilerLookup, fmt_command};
use crate::dap::{
    DebugEvent, DebugSession, LaunchConfig, StackFrame, Variable, compiler_supports_dap,
    missing_adapter_message,
};
use crate::explorer::FolderExpansion;
use crate::file_tree::{self, FsNode};
use crate::git::{self, FileStatus, GutterMark, RepoState};
use crate::grammar::LANGUAGE_NAME;
use crate::hints;
use crate::launch::Launch;
use crate::lsp::client::{LspClient, diagnostic_char_range};
use crate::mod_blocks::{self, DEFAULT_PALETTE};
use crate::pos::lsp_to_char_position;
use crate::run::run_cwd;
use crate::settings::{self, Settings};
use crate::terminal::{TermEvent, TerminalSession};
use crate::text::{read_normalized, write_with_ending};
use crate::uri::{path_to_uri, uri_to_path};
use crate::workspace::Workspace;
use gpui::prelude::FluentBuilder;
use gpui::*;
use gpui_component::Disableable;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_component::highlighter::{Diagnostic as EditorDiagnostic, DiagnosticSeverity};
use gpui_component::input::{
    CompletionProvider, DefinitionProvider, Editor, EditorState, GutterDecoration,
    GutterDecorationCollection, HoverProvider, InlayHintProvider, Input, InputEvent, InputState,
    LineDecoration, LineDecorationCollection, LineDecorationProvider, Position, Rope, TabSize,
};
use gpui_component::list::ListItem;
use gpui_component::menu::{DropdownMenu as _, PopupMenu};
use gpui_component::status_bar::StatusBar;
use gpui_component::tree::{TreeEvent, TreeItem, TreeState, tree};
use gpui_component::{ActiveTheme, IconName, Root, Sizable, TitleBar, h_flex, v_flex};
use lsp_types::InlayHint;
use lsp_types::{CompletionContext, CompletionResponse, Hover, LocationLink, ShowDocumentParams};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

actions!(
    rgide,
    [
        OpenFolder,
        OpenFile,
        NewFile,
        Save,
        SaveAll,
        Format,
        Run,
        Stop,
        Quit,
        SetCompiler,
        ToggleExplorer,
        ToggleOutput,
        OpenSettings,
        ToggleBreakpoint,
        Debug
    ]
);

#[derive(Clone, Copy, PartialEq, Eq)]
enum BottomTab {
    Terminal,
    Git,
    Debug,
}

#[derive(Clone, Copy)]
enum DebugCommand {
    Continue,
    Pause,
    StepOver,
    StepIn,
    StepOut,
}

struct EditorChrome {
    gutter: GutterDecorationCollection,
    _lines: LineDecorationCollection,
    _debug_lines: LineDecorationCollection,
    colors: Rc<RefCell<HashMap<usize, u32>>>,
    debug_row: Rc<RefCell<Option<usize>>>,
}

struct ModTint {
    colors: Rc<RefCell<HashMap<usize, u32>>>,
}

#[derive(Clone)]
struct ExplorerResize;

#[derive(Clone)]
struct OutputResize;

impl Render for ExplorerResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl Render for OutputResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

struct DebugLine {
    row: Rc<RefCell<Option<usize>>>,
}

impl LineDecorationProvider for DebugLine {
    fn line_decorations(&self, rows: Range<usize>, _cx: &App) -> Vec<LineDecoration> {
        let Some(row) = *self.row.borrow() else {
            return Vec::new();
        };
        if rows.contains(&row) {
            vec![LineDecoration::new(row).with_background(rgb(0xf59e0b).opacity(0.28).into())]
        } else {
            Vec::new()
        }
    }
}

impl LineDecorationProvider for ModTint {
    fn line_decorations(&self, rows: Range<usize>, _cx: &App) -> Vec<LineDecoration> {
        let map = self.colors.borrow();
        rows.filter_map(|row| {
            let hex = map.get(&row)?;
            Some(LineDecoration::new(row).with_background(rgb(*hex).opacity(0.16).into()))
        })
        .collect()
    }
}

pub struct RgideApp {
    workspace: Workspace,
    editors: Vec<Entity<EditorState>>,
    chrome: Vec<EditorChrome>,
    tree_state: Entity<TreeState>,
    settings: Settings,
    compiler: CompilerLookup,
    lsp: Option<LspClient>,
    terminal: Option<TerminalSession>,
    terminal_output: String,
    terminal_running: bool,
    terminal_exit_reported: bool,
    git: RepoState,
    git_input: Entity<InputState>,
    term_input: Entity<InputState>,
    color_picker: Entity<ColorPickerState>,
    color_target: Option<String>,
    bottom_tab: BottomTab,
    show_explorer: bool,
    show_output: bool,
    explorer_gen: u64,
    output_gen: u64,
    explorer_width: f32,
    output_height: f32,
    panel_dragged: bool,
    explorer_drag: Option<(f32, f32)>,
    output_drag: Option<(f32, f32)>,
    settings_open: bool,
    status: String,
    poll_armed: bool,
    folder_expansion: FolderExpansion,
    breakpoints: BreakpointStore,
    debug: Option<DebugSession>,
    debug_output: String,
    debug_stack: Vec<StackFrame>,
    debug_vars: Vec<Variable>,
    debug_stopped: bool,
    debug_waiting_input: bool,
    _subscriptions: Vec<Subscription>,
}

impl RgideApp {
    pub fn new(launch: Launch, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = Settings::load();
        let compiler = compiler::find_compiler(settings.compiler_path.as_deref());
        let tree_state = cx.new(|cx| TreeState::new(cx));
        let git_input = cx.new(|cx| InputState::new(window, cx).placeholder("Commit message"));
        let term_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Type input and press Enter"));
        let color_picker = cx.new(|cx| ColorPickerState::new(window, cx));
        let show_explorer = settings.show_explorer;
        let show_output = settings.show_output;
        let explorer_width = settings.explorer_width as f32;
        let output_height = settings.output_height as f32;
        let mut app = Self {
            workspace: Workspace::default(),
            editors: Vec::new(),
            chrome: Vec::new(),
            tree_state,
            settings,
            compiler,
            lsp: None,
            terminal: None,
            terminal_output: String::new(),
            terminal_running: false,
            terminal_exit_reported: false,
            git: RepoState::NotARepo,
            git_input: git_input.clone(),
            term_input: term_input.clone(),
            color_picker: color_picker.clone(),
            color_target: None,
            bottom_tab: BottomTab::Terminal,
            show_explorer,
            show_output,
            explorer_gen: 0,
            output_gen: 0,
            explorer_width,
            output_height,
            panel_dragged: false,
            explorer_drag: None,
            output_drag: None,
            settings_open: false,
            status: "Ready".into(),
            poll_armed: false,
            folder_expansion: FolderExpansion::default(),
            breakpoints: BreakpointStore::load(),
            debug: None,
            debug_output: String::new(),
            debug_stack: Vec::new(),
            debug_vars: Vec::new(),
            debug_stopped: false,
            debug_waiting_input: false,
            _subscriptions: Vec::new(),
        };

        let term_sub = cx.subscribe_in(&term_input, window, {
            move |this, state, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.send_terminal_line(state.clone(), window, cx);
                }
            }
        });
        app._subscriptions.push(term_sub);

        let color_sub = cx.subscribe(&color_picker, {
            move |this, _picker, event: &ColorPickerEvent, cx| {
                if let ColorPickerEvent::Change(Some(color)) = event {
                    this.apply_picked_color(*color, cx);
                }
            }
        });
        app._subscriptions.push(color_sub);

        let tree_sub = cx.subscribe(&app.tree_state, {
            move |this, _, event: &TreeEvent, _cx| match event {
                TreeEvent::Expanded(id) => {
                    this.folder_expansion.set_expanded(id.to_string(), true);
                }
                TreeEvent::Collapsed(id) => {
                    this.folder_expansion.set_expanded(id.to_string(), false);
                }
            }
        });
        app._subscriptions.push(tree_sub);

        app.refresh_compiler_status();
        if let Some(folder) = launch.folder.clone() {
            app.open_folder_path(folder, window, cx);
        }
        if let Some(file) = launch.file.clone() {
            app.open_path(file, window, cx);
        }
        if app.lsp.is_none() {
            app.start_lsp(cx);
        }
        app.refresh_git(cx);
        app
    }

    fn refresh_compiler_status(&mut self) {
        if let Some(message) = compiler::missing_compiler_message(&self.compiler) {
            self.status = message;
        } else if let CompilerLookup::Found(found) = &self.compiler {
            self.status = format!("Compiler: {}", found.path.display());
        }
    }

    fn start_lsp(&mut self, cx: &mut Context<Self>) {
        if let Some(old) = self.lsp.take() {
            old.shutdown();
        }
        let CompilerLookup::Found(found) = &self.compiler else {
            return;
        };
        match LspClient::start(&found.path, self.workspace.root.as_deref()) {
            Ok(client) => {
                for tab in &self.workspace.tabs {
                    let _ = client.sync_document(&tab.path, &tab.current_text);
                }
                self.lsp = Some(client);
                self.attach_lsp_providers(cx);
            }
            Err(err) => {
                self.status = format!("Language server failed to start: {err}");
            }
        }
    }

    fn attach_lsp_providers(&mut self, cx: &mut Context<Self>) {
        for (ix, editor) in self.editors.iter().enumerate() {
            let Some(path) = self.workspace.tabs.get(ix).map(|tab| tab.path.clone()) else {
                continue;
            };
            self.attach_lsp_to_editor(editor, path.clone(), cx);
            self.attach_hints(editor, path, cx);
        }
    }

    fn attach_lsp_to_editor(
        &self,
        editor: &Entity<EditorState>,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if !file_tree::is_rosegold_file(&path) {
            return;
        }
        let Some(lsp) = self.lsp.clone() else {
            return;
        };
        let provider = Rc::new(RoseLsp {
            client: lsp,
            path: path.clone(),
        });
        let view = cx.entity().downgrade();
        editor.update(cx, |state, cx| {
            let lsp_state = state.lsp_mut();
            lsp_state.completion_provider = Some(provider.clone());
            lsp_state.hover_provider = Some(provider.clone());
            lsp_state.definition_provider = Some(provider);
            lsp_state.show_document =
                Some(Rc::new(move |params: &ShowDocumentParams, window, cx| {
                    let Some(target) = uri_to_path(params.uri.as_str()) else {
                        return false;
                    };
                    let (line, character) = params
                        .selection
                        .map(|range| (range.start.line, range.start.character))
                        .unwrap_or((0, 0));
                    view.update(cx, |this, cx| {
                        this.jump_to(target, line, character, window, cx);
                    })
                    .is_ok()
                }));
            cx.notify();
        });
    }

    fn attach_hints(&self, editor: &Entity<EditorState>, path: PathBuf, cx: &mut Context<Self>) {
        if !file_tree::is_rosegold_file(&path) || !self.settings.show_inlay_hints {
            editor.update(cx, |state, cx| {
                state.lsp_mut().inlay_hint_provider = None;
                state.refresh(cx);
            });
            return;
        }
        let provider = Rc::new(HintProvider {
            client: self.lsp.clone(),
            path,
        });
        editor.update(cx, |state, cx| {
            state.lsp_mut().inlay_hint_provider = Some(provider);
            state.refresh(cx);
        });
    }

    fn open_folder_path(&mut self, folder: PathBuf, _window: &mut Window, cx: &mut Context<Self>) {
        let folder = absolutize(folder);
        self.workspace.open_folder(folder.clone());
        self.folder_expansion.clear();
        self.reload_tree(cx);
        self.start_lsp(cx);
        self.refresh_git(cx);
        cx.notify();
    }

    fn reload_tree(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.workspace.root.clone() else {
            return;
        };
        let items = tree_items(
            &file_tree::scan_folder(&folder),
            &self.git,
            &folder,
            &self.folder_expansion,
        );
        self.tree_state.update(cx, |state, cx| {
            state.set_items(items, cx);
        });
    }

    fn refresh_git(&mut self, cx: &mut Context<Self>) {
        self.git = match self.workspace.root.as_deref() {
            Some(root) => git::inspect(root),
            None => RepoState::NotARepo,
        };
        self.reload_tree(cx);
        self.refresh_active_decorations(cx);
    }

    fn open_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let path = absolutize(path);
        let (text, line_ending) = match read_normalized(&path) {
            Ok(loaded) => loaded,
            Err(err) => {
                self.status = format!("Could not open {}: {err}", path.display());
                cx.notify();
                return;
            }
        };
        if self.workspace.root.is_none()
            && let Some(parent) = path.parent()
        {
            self.open_folder_path(parent.to_path_buf(), window, cx);
        }
        let ix = self
            .workspace
            .open_file_with_ending(path.clone(), text.clone(), line_ending);
        if ix >= self.editors.len() {
            let editor = self.make_editor(path.clone(), text, window, cx);
            let value = editor.read(cx).value().to_string();
            if let Some(tab) = self.workspace.tabs.get_mut(ix) {
                tab.saved_text = value.clone();
                tab.current_text = value;
            }
            self.editors.push(editor);
        }
        self.workspace.active = Some(ix);
        if let Some(lsp) = &self.lsp
            && let Some(tab) = self.workspace.tabs.get(ix)
        {
            let _ = lsp.sync_document(&tab.path, &tab.current_text);
        }
        self.refresh_chrome(ix, cx);
        cx.notify();
    }

    fn make_editor(
        &mut self,
        path: PathBuf,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<EditorState> {
        let language = if file_tree::is_rosegold_file(&path) {
            LANGUAGE_NAME
        } else {
            "text"
        };
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language)
                .line_number(true)
                .indent_guides(true)
                .folding(true)
                .tab_size(TabSize {
                    tab_size: 4,
                    hard_tabs: false,
                })
                .default_value(text)
        });

        let colors = Rc::new(RefCell::new(HashMap::new()));
        let chrome = editor.update(cx, |state, cx| {
            let gutter = state.create_gutter_decorations_collection(Vec::new(), cx);
            let lines = state.create_line_decorations_collection(
                Rc::new(ModTint {
                    colors: colors.clone(),
                }),
                cx,
            );
            let debug_row = Rc::new(RefCell::new(None));
            let debug_lines = state.create_line_decorations_collection(
                Rc::new(DebugLine {
                    row: debug_row.clone(),
                }),
                cx,
            );
            EditorChrome {
                gutter,
                _lines: lines,
                _debug_lines: debug_lines,
                colors,
                debug_row,
            }
        });
        self.chrome.push(chrome);

        self.attach_lsp_to_editor(&editor, path.clone(), cx);
        self.attach_hints(&editor, path.clone(), cx);

        let path_for_sub = path.clone();
        let subscription = cx.subscribe_in(&editor, window, {
            move |this, state, event: &InputEvent, _window, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                let value = state.read(cx).value().to_string();
                if let Some(tab) = this
                    .workspace
                    .tabs
                    .iter_mut()
                    .find(|tab| tab.path == path_for_sub)
                {
                    let previous = tab.current_text.clone();
                    tab.current_text = value.clone();
                    this.breakpoints
                        .follow_edit(&path_for_sub, &previous, &value);
                    let _ = this.breakpoints.save();
                }
                if let Some(lsp) = &this.lsp {
                    let _ = lsp.sync_document(&path_for_sub, &value);
                }
                if let Some(ix) = this
                    .workspace
                    .tabs
                    .iter()
                    .position(|tab| tab.path == path_for_sub)
                {
                    this.refresh_chrome(ix, cx);
                }
                cx.notify();
            }
        });
        self._subscriptions.push(subscription);
        editor
    }

    fn refresh_chrome(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.workspace.tabs.get(ix) else {
            return;
        };
        let Some(chrome) = self.chrome.get(ix) else {
            return;
        };
        let text = tab.current_text.clone();
        let path = tab.path.clone();
        if file_tree::is_rosegold_file(&path) {
            let rows = mod_blocks::row_colors(&text, &self.settings);
            let mut map = chrome.colors.borrow_mut();
            map.clear();
            for (row, hex) in rows {
                if let Some(value) = mod_blocks::rgb_u32(&hex) {
                    map.insert(row, value);
                }
            }
        } else {
            chrome.colors.borrow_mut().clear();
        }

        let marks = match &self.git {
            RepoState::Ready { root, .. } => {
                if let Some(rel) = git::relative_key(root, &path) {
                    git::gutter_marks_for_file(root, &rel, &text)
                } else {
                    Vec::new()
                }
            }
            _ => Vec::new(),
        };
        let decorations = gutter_decorations(&text, &marks);
        chrome.gutter.set(decorations, cx);
    }

    fn refresh_active_decorations(&mut self, cx: &mut Context<Self>) {
        if let Some(ix) = self.workspace.active {
            self.refresh_chrome(ix, cx);
        }
        for ix in 0..self.workspace.tabs.len() {
            self.refresh_chrome(ix, cx);
        }
    }

    fn active_editor(&self) -> Option<Entity<EditorState>> {
        self.workspace
            .active
            .and_then(|ix| self.editors.get(ix).cloned())
    }

    fn save_index(&mut self, ix: usize, cx: &mut Context<Self>) -> bool {
        let Some(editor) = self.editors.get(ix) else {
            return false;
        };
        let text = editor.read(cx).value().to_string();
        let path = self.workspace.tabs[ix].path.clone();
        let ending = self.workspace.tabs[ix].line_ending;
        match write_with_ending(&path, &text, ending) {
            Ok(()) => {
                self.workspace.tabs[ix].current_text = text;
                self.workspace.tabs[ix].mark_saved();
                true
            }
            Err(err) => {
                self.status = format!("Save failed: {err}");
                false
            }
        }
    }

    fn save_active(&mut self, cx: &mut Context<Self>) {
        let Some(ix) = self.workspace.active else {
            return;
        };
        if self.save_index(ix, cx) {
            let path = self.workspace.tabs[ix].path.clone();
            self.status = format!("Saved {}", path.display());
            self.refresh_git(cx);
        }
        cx.notify();
    }

    fn save_all(&mut self, cx: &mut Context<Self>) {
        let mut saved = 0usize;
        for ix in 0..self.workspace.tabs.len() {
            if self.workspace.tabs[ix].dirty() && self.save_index(ix, cx) {
                saved += 1;
            }
        }
        self.status = format!("Saved {saved} file(s)");
        self.refresh_git(cx);
        cx.notify();
    }

    fn format_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.workspace.active else {
            return;
        };
        let CompilerLookup::Found(found) = self.compiler.clone() else {
            self.status = compiler::missing_compiler_message(&self.compiler)
                .unwrap_or_else(|| "Compiler missing".into());
            cx.notify();
            return;
        };
        self.save_active(cx);
        let path = self.workspace.tabs[ix].path.clone();
        let formatted = if let Some(lsp) = &self.lsp {
            let text = self.workspace.tabs[ix].current_text.clone();
            lsp.format(&path, &text).ok().flatten()
        } else {
            None
        };
        let formatted = formatted.or_else(|| {
            let output = fmt_command(&found.path, &path).output().ok()?;
            if output.status.success() {
                String::from_utf8(output.stdout).ok()
            } else {
                None
            }
        });
        let Some(formatted) = formatted else {
            self.status = "Format failed".into();
            cx.notify();
            return;
        };
        if let Some(editor) = self.editors.get(ix) {
            editor.update(cx, |state, cx| {
                state.set_value(formatted.clone(), window, cx);
            });
            let value = editor.read(cx).value().to_string();
            self.workspace.tabs[ix].current_text = value;
        } else {
            self.workspace.tabs[ix].current_text = formatted;
        }
        self.save_active(cx);
        self.status = format!("Formatted {}", path.display());
        self.refresh_chrome(ix, cx);
        cx.notify();
    }

    fn run_active(&mut self, cx: &mut Context<Self>) {
        if self.terminal_running {
            self.status = "A program is already running".into();
            cx.notify();
            return;
        }
        let CompilerLookup::Found(found) = self.compiler.clone() else {
            self.status = compiler::missing_compiler_message(&self.compiler)
                .unwrap_or_else(|| "Compiler missing".into());
            cx.notify();
            return;
        };
        let Some(tab) = self.workspace.active_tab() else {
            self.status = "Open a .rg file to run".into();
            cx.notify();
            return;
        };
        let dirty = tab.dirty();
        let path = tab.path.clone();
        if dirty {
            self.save_active(cx);
        }
        if !file_tree::is_rosegold_file(&path) {
            self.status = "Run works on .rg files".into();
            cx.notify();
            return;
        }
        let cwd = run_cwd(&path, self.workspace.root.as_ref());
        self.stop_terminal();
        self.terminal_exit_reported = false;
        self.show_output = true;
        self.bottom_tab = BottomTab::Terminal;
        match start_run_session(&found.path, &path, &cwd) {
            Ok((session, banner)) => {
                self.terminal_output = banner;
                self.terminal = Some(session);
                self.terminal_running = true;
                self.status = "Running…".into();
            }
            Err(err) => self.status = err,
        }
        cx.notify();
    }

    fn start_shell(&mut self, cx: &mut Context<Self>) {
        if self.terminal_running {
            return;
        }
        let cwd = self.workspace.root.clone();
        match TerminalSession::spawn_shell(cwd.as_deref()) {
            Ok(session) => {
                self.terminal_output
                    .push_str(&format!("[{}]\n", crate::terminal::default_shell_label()));
                self.terminal = Some(session);
                self.terminal_running = true;
                self.status = "Terminal ready".into();
            }
            Err(err) => self.status = err,
        }
        cx.notify();
    }

    fn stop_run(&mut self, cx: &mut Context<Self>) {
        if self.debug.is_some() {
            self.stop_debug(cx);
            return;
        }
        if self.terminal_running {
            self.stop_terminal();
            self.terminal_output.push_str("\n[stopped]\n");
            self.status = "Stopped".into();
        }
        cx.notify();
    }

    fn toggle_breakpoint_at_cursor(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor() else {
            return;
        };
        let line = editor.read(cx).cursor_position().line as usize;
        self.toggle_breakpoint_line(line, cx);
    }

    fn toggle_breakpoint_line(&mut self, line: usize, cx: &mut Context<Self>) {
        let Some(path) = self.workspace.active_tab().map(|tab| tab.path.clone()) else {
            return;
        };
        self.breakpoints.toggle(&path, line);
        let _ = self.breakpoints.save();
        self.status = if self.breakpoints.contains(&path, line) {
            format!("Breakpoint on line {}", line + 1)
        } else {
            format!("Breakpoint cleared on line {}", line + 1)
        };
        cx.notify();
    }

    fn start_debug(&mut self, cx: &mut Context<Self>) {
        if self.debug.is_some() || self.terminal_running {
            self.status = "A program is already running".into();
            cx.notify();
            return;
        }
        let Some(tab) = self.workspace.active_tab() else {
            self.status = "Open a .rg file to debug".into();
            cx.notify();
            return;
        };
        let dirty = tab.dirty();
        let path = tab.path.clone();
        if dirty {
            self.save_active(cx);
        }
        if !file_tree::is_rosegold_file(&path) {
            self.status = "Debug works on .rg files".into();
            cx.notify();
            return;
        }
        let session = if let Some(command) = self
            .settings
            .debug_adapter
            .as_deref()
            .map(str::trim)
            .filter(|command| !command.is_empty())
        {
            DebugSession::start_command(command)
        } else {
            let CompilerLookup::Found(found) = self.compiler.clone() else {
                self.status = compiler::missing_compiler_message(&self.compiler)
                    .unwrap_or_else(|| "Compiler missing".into());
                cx.notify();
                return;
            };
            if !compiler_supports_dap(&found.path) {
                self.status = missing_adapter_message(&format!("{} dap", found.path.display()));
                self.show_output = true;
                self.bottom_tab = BottomTab::Debug;
                self.debug_output = format!("{}\n", self.status);
                cx.notify();
                return;
            }
            DebugSession::start_rosegold(&found.path)
        };
        let session = match session {
            Ok(session) => session,
            Err(err) => {
                self.status = err;
                cx.notify();
                return;
            }
        };
        let cwd = run_cwd(&path, self.workspace.root.as_ref());
        let mut breakpoints = Vec::new();
        for (file, lines) in &self.breakpoints.files {
            if !lines.is_empty() {
                breakpoints.push((PathBuf::from(file), lines.clone()));
            }
        }
        let launch = LaunchConfig {
            program: path,
            cwd,
            args: Vec::new(),
            stop_on_entry: true,
            stdin: None,
        };
        if let Err(err) = session.begin(&launch, &breakpoints) {
            session.shutdown();
            self.status = err;
            cx.notify();
            return;
        }
        self.debug = Some(session);
        self.debug_output.clear();
        self.debug_stack.clear();
        self.debug_vars.clear();
        self.debug_stopped = false;
        self.debug_waiting_input = false;
        self.show_output = true;
        self.bottom_tab = BottomTab::Debug;
        self.status = "Debugging…".into();
        cx.notify();
    }

    fn debug_command(&mut self, command: DebugCommand, cx: &mut Context<Self>) {
        let Some(session) = &self.debug else {
            return;
        };
        let result = match command {
            DebugCommand::Continue => session.continue_(),
            DebugCommand::Pause => session.pause(),
            DebugCommand::StepOver => session.next(),
            DebugCommand::StepIn => session.step_in(),
            DebugCommand::StepOut => session.step_out(),
        };
        if let Err(err) = result {
            self.status = err;
        } else {
            self.debug_stopped = false;
            self.clear_debug_line(cx);
            self.status = "Debugging…".into();
        }
        cx.notify();
    }

    fn stop_debug(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.debug.take() {
            let _ = session.disconnect();
        }
        self.debug_stopped = false;
        self.debug_waiting_input = false;
        self.debug_output.push_str("\n[debug stopped]\n");
        self.clear_debug_line(cx);
        self.status = "Debug stopped".into();
        cx.notify();
    }

    fn poll_debug(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.debug.as_ref() else {
            return;
        };
        let events = session.poll();
        if events.is_empty() {
            return;
        }
        let mut stopped = false;
        let mut terminated = false;
        for event in events {
            match event {
                DebugEvent::Output(text) => self.debug_output.push_str(&text),
                DebugEvent::Stopped { reason } => {
                    self.debug_stopped = true;
                    self.status = format!("Stopped ({reason})");
                    stopped = true;
                }
                DebugEvent::ReadLine => {
                    self.debug_waiting_input = true;
                    self.bottom_tab = BottomTab::Debug;
                    self.status = "Program is waiting for input".into();
                }
                DebugEvent::Terminated => terminated = true,
                DebugEvent::Failed(err) => self.status = err,
            }
        }
        if stopped {
            let snapshot = self.debug.as_ref().map(|session| {
                let frames = session.stack_trace();
                let vars = frames
                    .as_ref()
                    .ok()
                    .and_then(|frames| frames.first())
                    .and_then(|frame| session.variables(frame.id).ok());
                (frames, vars)
            });
            if let Some((frames, vars)) = snapshot {
                match frames {
                    Ok(frames) => {
                        if let Some(frame) = frames.first().cloned() {
                            self.highlight_debug_frame(&frame, window, cx);
                        }
                        if let Some(vars) = vars {
                            self.debug_vars = vars;
                        }
                        self.debug_stack = frames;
                    }
                    Err(err) => self.status = err,
                }
            }
        }
        if terminated {
            if let Some(session) = self.debug.take() {
                session.shutdown();
            }
            self.debug_stopped = false;
            self.debug_waiting_input = false;
            self.clear_debug_line(cx);
            self.status = "Debug finished".into();
        }
        cx.notify();
    }

    fn highlight_debug_frame(
        &mut self,
        frame: &StackFrame,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = frame.path.clone() else {
            return;
        };
        if !self.workspace.tabs.iter().any(|tab| tab.path == path) && path.is_file() {
            self.open_path(path.clone(), window, cx);
        }
        let row = frame.line.saturating_sub(1) as usize;
        for chrome in &self.chrome {
            *chrome.debug_row.borrow_mut() = None;
        }
        if let Some(ix) = self.workspace.tabs.iter().position(|tab| tab.path == path) {
            if let Some(chrome) = self.chrome.get(ix) {
                *chrome.debug_row.borrow_mut() = Some(row);
            }
            if let Some(editor) = self.editors.get(ix) {
                editor.update(cx, |_, cx| cx.notify());
            }
            self.workspace.active = Some(ix);
        }
    }

    fn clear_debug_line(&mut self, cx: &mut Context<Self>) {
        for chrome in &self.chrome {
            *chrome.debug_row.borrow_mut() = None;
        }
        for editor in &self.editors {
            editor.update(cx, |_, cx| cx.notify());
        }
    }

    fn toggle_inlay_hints(&mut self, cx: &mut Context<Self>) {
        self.settings.show_inlay_hints = !self.settings.show_inlay_hints;
        self.persist_settings();
        for (ix, editor) in self.editors.iter().enumerate() {
            if let Some(path) = self.workspace.tabs.get(ix).map(|tab| tab.path.clone()) {
                self.attach_hints(editor, path, cx);
            }
        }
        cx.notify();
    }

    fn stop_terminal(&mut self) {
        if let Some(session) = self.terminal.take() {
            session.stop();
        }
        self.terminal_running = false;
        self.terminal_exit_reported = false;
    }

    fn send_terminal_line(
        &mut self,
        state: Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let line = state.read(cx).value().to_string();
        if self.debug.is_some() {
            if self.debug_waiting_input {
                if let Some(session) = &self.debug {
                    match session.send_input(&format!("{line}\n")) {
                        Ok(()) => {
                            self.debug_output.push_str(&format!("{line}\n"));
                            self.debug_waiting_input = false;
                            self.status = "Debugging…".into();
                        }
                        Err(err) => self.status = err,
                    }
                }
            } else {
                self.status = "The debuggee is not waiting for input".into();
            }
            state.update(cx, |input, cx| {
                input.set_value("", window, cx);
            });
            cx.notify();
            return;
        }
        if !self.terminal_running {
            self.start_shell(cx);
        }
        if let Some(session) = &self.terminal {
            if let Err(err) = session.write_line(&line) {
                self.status = err;
            }
        }
        state.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        cx.notify();
    }

    fn poll_background(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = &self.terminal {
            let mut disconnected = false;
            loop {
                match session.events.try_recv() {
                    Ok(TermEvent::Output(text)) => self.terminal_output.push_str(&text),
                    Ok(TermEvent::Finished { code }) => {
                        if !self.terminal_exit_reported {
                            self.terminal_output
                                .push_str(&format!("\n[exit {}]\n", code.unwrap_or(-1)));
                            self.terminal_exit_reported = true;
                        }
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
            // Keep the session after Finished so late PTY output is not dropped.
            if disconnected {
                self.terminal = None;
                self.terminal_running = false;
                self.terminal_exit_reported = false;
                self.status = "Ready".into();
            }
        }

        if let (Some(lsp), Some(ix), Some(editor)) = (
            self.lsp.clone(),
            self.workspace.active,
            self.active_editor(),
        ) {
            if !lsp.is_alive() {
                self.status = "Language server stopped".into();
            } else if let Some(tab) = self.workspace.tabs.get(ix) {
                let uri = path_to_uri(&tab.path);
                let text = tab.current_text.clone();
                let diagnostics = lsp.diagnostics_for(&uri);
                editor.update(cx, |state, cx| {
                    if let Some(set) = state.diagnostics_mut() {
                        set.clear();
                        set.extend(diagnostics.into_iter().map(|diag| {
                            let (start, end) = diagnostic_char_range(&text, diag.range);
                            let severity = match diag.severity {
                                Some(lsp_types::DiagnosticSeverity::WARNING) => {
                                    DiagnosticSeverity::Warning
                                }
                                Some(lsp_types::DiagnosticSeverity::INFORMATION) => {
                                    DiagnosticSeverity::Info
                                }
                                Some(lsp_types::DiagnosticSeverity::HINT) => {
                                    DiagnosticSeverity::Hint
                                }
                                _ => DiagnosticSeverity::Error,
                            };
                            EditorDiagnostic::new(
                                Position::new(start.line, start.character)
                                    ..Position::new(end.line, end.character),
                                diag.message,
                            )
                            .with_severity(severity)
                        }));
                    }
                    cx.notify();
                });
            }
        }

        self.poll_debug(window, cx);

        if self.terminal_running || self.debug.is_some() {
            window.request_animation_frame();
        } else if !self.poll_armed {
            self.poll_armed = true;
            cx.spawn_in(window, async move |this, window| {
                window
                    .background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                this.update(window, |this, cx| {
                    this.poll_armed = false;
                    this.refresh_git(cx);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    fn prompt_open_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open folder".into()),
        });
        let view = cx.entity();
        cx.spawn_in(window, async move |_, window| {
            let path = rx.await.ok()?.ok()??.into_iter().next()?;
            window
                .update(|window, cx| {
                    view.update(cx, |this, cx| this.open_folder_path(path, window, cx));
                })
                .ok()
        })
        .detach();
    }

    fn prompt_open_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open file".into()),
        });
        let view = cx.entity();
        cx.spawn_in(window, async move |_, window| {
            let path = rx.await.ok()?.ok()??.into_iter().next()?;
            window
                .update(|window, cx| {
                    view.update(cx, |this, cx| this.open_path(path, window, cx));
                })
                .ok()
        })
        .detach();
    }

    fn prompt_new_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let directory = self
            .workspace
            .root
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let rx = cx.prompt_for_new_path(&directory, Some("untitled.rg"));
        let view = cx.entity();
        cx.spawn_in(window, async move |_, window| {
            let path = rx.await.ok()?.ok()??;
            window
                .update(|window, cx| {
                    view.update(cx, |this, cx| {
                        if let Err(err) = std::fs::write(&path, "") {
                            this.status = format!("Could not create {}: {err}", path.display());
                            cx.notify();
                            return;
                        }
                        this.open_path(path, window, cx);
                        this.reload_tree(cx);
                    });
                })
                .ok()
        })
        .detach();
    }

    fn prompt_compiler(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select rosegold compiler".into()),
        });
        let view = cx.entity();
        cx.spawn_in(window, async move |_, window| {
            let path = rx.await.ok()?.ok()??.into_iter().next()?;
            window
                .update(|_window, cx| {
                    view.update(cx, |this, cx| {
                        this.settings.compiler_path = Some(path);
                        let _ = this.settings.save();
                        this.compiler =
                            compiler::find_compiler(this.settings.compiler_path.as_deref());
                        this.refresh_compiler_status();
                        this.start_lsp(cx);
                        this.attach_lsp_providers(cx);
                        cx.notify();
                    });
                })
                .ok()
        })
        .detach();
    }

    fn close_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.workspace.tabs.len() {
            return;
        }
        if let Some(lsp) = &self.lsp {
            lsp.close_document(&self.workspace.tabs[ix].path);
        }
        self.workspace.close_tab(ix);
        if ix < self.editors.len() {
            self.editors.remove(ix);
        }
        if ix < self.chrome.len() {
            self.chrome.remove(ix);
        }
        cx.notify();
    }

    fn jump_to(
        &mut self,
        path: PathBuf,
        line: u32,
        character: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_path(path, window, cx);
        let text = self
            .workspace
            .active_tab()
            .map(|tab| tab.current_text.clone())
            .unwrap_or_default();
        let (line, character) = lsp_to_char_position(&text, line, character);
        if let Some(editor) = self.active_editor() {
            editor.update(cx, |state, cx| {
                state.set_cursor_position(Position::new(line, character), window, cx);
            });
        }
    }

    fn toggle_explorer(&mut self, cx: &mut Context<Self>) {
        self.show_explorer = !self.show_explorer;
        self.explorer_gen += 1;
        self.settings.show_explorer = self.show_explorer;
        let _ = self.settings.save();
        cx.notify();
    }

    fn toggle_output(&mut self, cx: &mut Context<Self>) {
        self.show_output = !self.show_output;
        self.output_gen += 1;
        self.settings.show_output = self.show_output;
        let _ = self.settings.save();
        cx.notify();
    }

    fn persist_settings(&mut self) {
        let _ = self.settings.save();
    }

    fn begin_explorer_drag(&mut self, x: f32) {
        self.explorer_drag = Some((x, self.explorer_width));
    }

    fn begin_output_drag(&mut self, y: f32) {
        self.output_drag = Some((y, self.output_height));
    }

    fn resize_explorer_to(&mut self, x: f32, cx: &mut Context<Self>) {
        let Some((start_x, start_width)) = self.explorer_drag else {
            return;
        };
        self.explorer_width = settings::clamp_explorer_width(start_width + (x - start_x)) as f32;
        self.panel_dragged = true;
        cx.notify();
    }

    fn resize_output_to(&mut self, y: f32, cx: &mut Context<Self>) {
        let Some((start_y, start_height)) = self.output_drag else {
            return;
        };
        // Dragging the top edge up grows the bottom panel.
        self.output_height = settings::clamp_output_height(start_height + (start_y - y)) as f32;
        self.panel_dragged = true;
        cx.notify();
    }

    fn finish_panel_drag(&mut self, cx: &mut Context<Self>) {
        self.explorer_drag = None;
        self.output_drag = None;
        if !self.panel_dragged {
            return;
        }
        self.panel_dragged = false;
        self.settings.explorer_width = self.explorer_width as u32;
        self.settings.output_height = self.output_height as u32;
        self.persist_settings();
        cx.notify();
    }

    fn apply_picked_color(&mut self, color: Hsla, cx: &mut Context<Self>) {
        let Some(name) = self.color_target.clone() else {
            return;
        };
        let rgba = Rgba::from(color);
        let hex = format!(
            "#{:02x}{:02x}{:02x}",
            (rgba.r * 255.0).round() as u8,
            (rgba.g * 255.0).round() as u8,
            (rgba.b * 255.0).round() as u8
        );
        self.settings.set_module_color(&name, &hex);
        self.persist_settings();
        self.refresh_active_decorations(cx);
        cx.notify();
    }

    fn assign_preset(&mut self, name: String, hex: &str, cx: &mut Context<Self>) {
        self.settings.set_module_color(&name, hex);
        self.persist_settings();
        self.refresh_active_decorations(cx);
        cx.notify();
    }

    fn git_stage(&mut self, rel: String, cx: &mut Context<Self>) {
        if let RepoState::Ready { root, .. } = &self.git {
            if let Err(err) = git::stage(root, &rel) {
                self.status = err;
            } else {
                self.status = format!("Staged {rel}");
            }
        }
        self.refresh_git(cx);
        cx.notify();
    }

    fn git_unstage(&mut self, rel: String, cx: &mut Context<Self>) {
        if let RepoState::Ready { root, .. } = &self.git {
            if let Err(err) = git::unstage(root, &rel) {
                self.status = err;
            } else {
                self.status = format!("Unstaged {rel}");
            }
        }
        self.refresh_git(cx);
        cx.notify();
    }

    fn git_stage_all(&mut self, cx: &mut Context<Self>) {
        if let RepoState::Ready { root, .. } = &self.git {
            if let Err(err) = git::stage_all(root) {
                self.status = err;
            } else {
                self.status = "Staged all changes".into();
            }
        }
        self.refresh_git(cx);
        cx.notify();
    }

    fn git_commit(&mut self, cx: &mut Context<Self>) {
        let message = self.git_input.read(cx).value().to_string();
        if let RepoState::Ready { root, .. } = &self.git {
            match git::commit(root, &message) {
                Ok(sha) => {
                    self.status = format!("Committed {sha}");
                }
                Err(err) => self.status = err,
            }
        } else {
            self.status = self.git.branch_label();
        }
        self.refresh_git(cx);
        cx.notify();
    }
}

#[derive(Clone)]
struct RoseLsp {
    client: LspClient,
    path: PathBuf,
}

struct HintProvider {
    client: Option<LspClient>,
    path: PathBuf,
}

impl InlayHintProvider for HintProvider {
    fn inlay_hints(
        &self,
        text: &Rope,
        _range: Range<usize>,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Vec<InlayHint>>> {
        let client = self.client.clone();
        let path = self.path.clone();
        let source = text.to_string();
        cx.background_spawn(async move {
            if let Some(client) = client {
                if let Ok(result) = client.inlay_hints(&path, &source) {
                    let hints = hints::parse_lsp_hints(&result);
                    if !hints.is_empty() {
                        return Ok(hints);
                    }
                }
            }
            Ok(hints::syntax_hints(&source))
        })
    }
}

impl CompletionProvider for RoseLsp {
    fn completions(
        &self,
        rope: &Rope,
        offset: usize,
        _trigger: CompletionContext,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let client = self.client.clone();
        let path = self.path.clone();
        let text = rope.to_string();
        cx.background_spawn(async move {
            let items = client.completions(&path, &text, offset).unwrap_or_default();
            let items = items
                .into_iter()
                .map(|mut item| {
                    if item.insert_text.is_none() && item.text_edit.is_none() {
                        item.insert_text = Some(item.label.clone());
                    }
                    item
                })
                .collect();
            Ok(CompletionResponse::Array(items))
        })
    }

    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        new_text
            .chars()
            .last()
            .map(|ch| ch.is_alphanumeric() || ch == '_' || ch == '.' || ch == '@')
            .unwrap_or(false)
    }
}

impl HoverProvider for RoseLsp {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Option<Hover>>> {
        let client = self.client.clone();
        let path = self.path.clone();
        let source = text.to_string();
        cx.background_spawn(async move {
            match client.hover(&path, &source, offset) {
                Ok(hover) => Ok(hover),
                Err(_) => Ok(None),
            }
        })
    }
}

impl DefinitionProvider for RoseLsp {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<LocationLink>>> {
        let client = self.client.clone();
        let path = self.path.clone();
        let source = text.to_string();
        cx.background_spawn(async move {
            Ok(client
                .definitions(&path, &source, offset)
                .unwrap_or_default())
        })
    }
}

fn absolutize(path: PathBuf) -> PathBuf {
    let joined = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(&path))
            .unwrap_or(path)
    };
    dunce::canonicalize(&joined).unwrap_or(joined)
}

fn tree_items(
    node: &FsNode,
    git: &RepoState,
    root: &std::path::Path,
    expansion: &FolderExpansion,
) -> Vec<TreeItem> {
    node.children
        .iter()
        .map(|child| node_to_item(child, git, root, expansion))
        .collect()
}

fn node_to_item(
    node: &FsNode,
    git: &RepoState,
    root: &std::path::Path,
    expansion: &FolderExpansion,
) -> TreeItem {
    let id = node.path.to_string_lossy().to_string();
    let mut label = node.name.clone();
    if !node.is_dir
        && let Some(status) = git.status_for(root, &node.path)
    {
        label = format!("{}  {}", node.name, status.label());
    }
    if node.is_dir {
        let expanded = expansion.is_expanded(&id);
        TreeItem::new(id, label)
            .folder(true)
            .expanded(expanded)
            .children(
                node.children
                    .iter()
                    .map(|child| node_to_item(child, git, root, expansion))
                    .collect::<Vec<_>>(),
            )
    } else {
        TreeItem::new(id, label)
    }
}

/// Prefer a native binary so `print` is visible before `io.read_line`.
/// `rosegold run` keeps stdout in the interpreter until the process exits.
fn start_run_session(
    compiler: &std::path::Path,
    file: &std::path::Path,
    cwd: &std::path::Path,
) -> Result<(TerminalSession, String), String> {
    let output = compiler::native_run_path(file);
    if let Some(parent) = output.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut link = compiler::link_command(compiler, file, &output);
    link.current_dir(cwd);
    match link.output() {
        Ok(result) if result.status.success() && output.is_file() => {
            let session = TerminalSession::spawn_program(&output, &[], Some(cwd))?;
            let banner = format!(
                "$ {} llvm --link {}\n$ {}\n",
                compiler.display(),
                file.display(),
                output.display()
            );
            Ok((session, banner))
        }
        other => {
            let detail = match other {
                Ok(result) => {
                    let mut text = String::from_utf8_lossy(&result.stderr).into_owned();
                    if text.trim().is_empty() {
                        text = String::from_utf8_lossy(&result.stdout).into_owned();
                    }
                    text
                }
                Err(err) => err.to_string(),
            };
            let file_arg = file.to_string_lossy().to_string();
            let session = TerminalSession::spawn_program(compiler, &["run", &file_arg], Some(cwd))?;
            let banner = format!(
                "$ {} run {}\nNative link unavailable ({detail}). Interpreter output appears after the program exits, so prompts may show only after input.\n",
                compiler.display(),
                file.display()
            );
            Ok((session, banner))
        }
    }
}

fn gutter_decorations(text: &str, marks: &[(usize, GutterMark)]) -> Vec<GutterDecoration> {
    marks
        .iter()
        .filter_map(|(row, mark)| {
            let range = line_byte_range(text, *row)?;
            let color = match mark {
                GutterMark::Added => rgb(0x22c55e),
                GutterMark::Modified => rgb(0x3b82f6),
                GutterMark::Deleted => rgb(0xef4444),
            };
            Some(GutterDecoration::new(range).with_color(color.into()))
        })
        .collect()
}

fn line_byte_range(text: &str, row: usize) -> Option<Range<usize>> {
    let mut start = 0usize;
    for (ix, line) in text.split_inclusive('\n').enumerate() {
        let end = start + line.len();
        if ix == row {
            return Some(start..end.max(start + 1).min(text.len().max(start)));
        }
        start = end;
    }
    if row == 0 && text.is_empty() {
        return Some(0..0);
    }
    if row == text.lines().count() && !text.is_empty() {
        let last = text.len().saturating_sub(1);
        return Some(last..text.len());
    }
    None
}

fn status_color(status: FileStatus) -> Hsla {
    match status {
        FileStatus::Untracked | FileStatus::Added => rgb(0x22c55e).into(),
        FileStatus::Modified | FileStatus::Staged | FileStatus::Renamed => rgb(0xeab308).into(),
        FileStatus::Deleted | FileStatus::Conflict => rgb(0xef4444).into(),
    }
}

impl Render for RgideApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.poll_background(window, cx);

        let compiler_ok = matches!(self.compiler, CompilerLookup::Found(_));
        let running = self.terminal_running || self.debug.is_some();
        let title = self
            .workspace
            .active_tab()
            .map(|tab| format!("RGIDE — {}", tab.title()))
            .unwrap_or_else(|| "RGIDE".into());
        let branch = self.git.branch_label();

        v_flex()
            .id("rgide")
            .relative()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_action(
                cx.listener(|this, _: &OpenFolder, window, cx| this.prompt_open_folder(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &OpenFile, window, cx| this.prompt_open_file(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &NewFile, window, cx| this.prompt_new_file(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Save, _, cx| this.save_active(cx)))
            .on_action(cx.listener(|this, _: &SaveAll, _, cx| this.save_all(cx)))
            .on_action(cx.listener(|this, _: &Format, window, cx| this.format_active(window, cx)))
            .on_action(cx.listener(|this, _: &Run, _, cx| this.run_active(cx)))
            .on_action(cx.listener(|this, _: &Stop, _, cx| this.stop_run(cx)))
            .on_action(
                cx.listener(|this, _: &ToggleBreakpoint, _, cx| {
                    this.toggle_breakpoint_at_cursor(cx)
                }),
            )
            .on_action(cx.listener(|this, _: &Debug, _, cx| this.start_debug(cx)))
            .on_action(
                cx.listener(|this, _: &SetCompiler, window, cx| this.prompt_compiler(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleExplorer, _, cx| this.toggle_explorer(cx)))
            .on_action(cx.listener(|this, _: &ToggleOutput, _, cx| this.toggle_output(cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| {
                this.settings_open = true;
                cx.notify();
            }))
            .on_action(|_: &Quit, _, cx| cx.quit())
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<ExplorerResize>, _, cx| {
                    this.resize_explorer_to(event.event.position.x.as_f32(), cx);
                }),
            )
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<OutputResize>, _, cx| {
                    this.resize_output_to(event.event.position.y.as_f32(), cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_panel_drag(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_panel_drag(cx)),
            )
            .child(
                TitleBar::new().child(
                    h_flex()
                        .w_full()
                        .px_2()
                        .justify_between()
                        .child(div().text_sm().child(title))
                        .child(self.render_toolbar(compiler_ok, running, cx)),
                ),
            )
            .when(!compiler_ok, |this| {
                this.child(
                    div()
                        .w_full()
                        .px_3()
                        .py_1()
                        .bg(cx.theme().warning)
                        .text_color(cx.theme().warning_foreground)
                        .text_sm()
                        .child(
                            compiler::missing_compiler_message(&self.compiler).unwrap_or_default(),
                        ),
                )
            })
            .child(
                v_flex()
                    .flex_1()
                    .child(
                        h_flex()
                            .flex_1()
                            .child(self.render_explorer_slot(cx))
                            .when(self.show_explorer, |this| {
                                this.child(self.render_explorer_handle(cx))
                            })
                            .child(div().flex_1().h_full().child(self.render_center(cx))),
                    )
                    .when(self.show_output, |this| {
                        this.child(self.render_output_handle(cx))
                    })
                    .child(self.render_output_slot(cx)),
            )
            .when(self.settings_open, |this| {
                this.child(self.render_settings_overlay(cx))
            })
            .child(
                StatusBar::new()
                    .left(div().text_xs().child(self.status.clone()))
                    .right(
                        h_flex()
                            .gap_3()
                            .child(div().text_xs().child(branch))
                            .child(div().text_xs().child(self.cursor_label(cx))),
                    ),
            )
    }
}

impl RgideApp {
    fn cursor_label(&self, cx: &App) -> String {
        let Some(editor) = self.active_editor() else {
            return String::new();
        };
        let pos = editor.read(cx).cursor_position();
        format!("{}:{}", pos.line + 1, pos.character + 1)
    }

    fn render_toolbar(
        &self,
        compiler_ok: bool,
        running: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        h_flex()
            .gap_1()
            .child(
                Button::new("menu")
                    .ghost()
                    .small()
                    .icon(IconName::Menu)
                    .tooltip("Menu")
                    .dropdown_menu(|menu: PopupMenu, _, _| {
                        menu.menu_with_icon("New File", IconName::Plus, Box::new(NewFile))
                            .menu_with_icon("Save All", IconName::Check, Box::new(SaveAll))
                            .separator()
                            .menu_with_icon("Settings", IconName::Settings, Box::new(OpenSettings))
                    }),
            )
            .child(
                Button::new("open-folder")
                    .ghost()
                    .small()
                    .icon(IconName::FolderOpen)
                    .tooltip("Open Folder")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.prompt_open_folder(window, cx)),
                    ),
            )
            .child(
                Button::new("open-file")
                    .ghost()
                    .small()
                    .icon(IconName::File)
                    .tooltip("Open File")
                    .on_click(cx.listener(|this, _, window, cx| this.prompt_open_file(window, cx))),
            )
            .child(
                Button::new("save")
                    .ghost()
                    .small()
                    .icon(IconName::Check)
                    .tooltip("Save")
                    .on_click(cx.listener(|this, _, _, cx| this.save_active(cx))),
            )
            .child(
                Button::new("format")
                    .ghost()
                    .small()
                    .label("Format")
                    .disabled(!compiler_ok)
                    .on_click(cx.listener(|this, _, window, cx| this.format_active(window, cx))),
            )
            .child(
                Button::new("run")
                    .primary()
                    .small()
                    .icon(IconName::Play)
                    .tooltip("Run")
                    .disabled(!compiler_ok || running || self.debug.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.run_active(cx))),
            )
            .child(
                Button::new("debug")
                    .ghost()
                    .small()
                    .label("Debug")
                    .tooltip("Start debugging")
                    .disabled(!compiler_ok || running || self.debug.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.start_debug(cx))),
            )
            .when(self.debug.is_some(), |this| {
                this.child(
                    Button::new("debug-continue")
                        .ghost()
                        .small()
                        .label("Continue")
                        .disabled(!self.debug_stopped)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.debug_command(DebugCommand::Continue, cx)
                        })),
                )
                .child(
                    Button::new("debug-pause")
                        .ghost()
                        .small()
                        .label("Pause")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.debug_command(DebugCommand::Pause, cx)
                        })),
                )
                .child(
                    Button::new("debug-step")
                        .ghost()
                        .small()
                        .label("Step Over")
                        .disabled(!self.debug_stopped)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.debug_command(DebugCommand::StepOver, cx)
                        })),
                )
                .child(
                    Button::new("debug-in")
                        .ghost()
                        .small()
                        .label("Step In")
                        .disabled(!self.debug_stopped)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.debug_command(DebugCommand::StepIn, cx)
                        })),
                )
                .child(
                    Button::new("debug-out")
                        .ghost()
                        .small()
                        .label("Step Out")
                        .disabled(!self.debug_stopped)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.debug_command(DebugCommand::StepOut, cx)
                        })),
                )
            })
            .child(
                Button::new("stop")
                    .danger()
                    .small()
                    .icon(IconName::Square)
                    .tooltip("Stop")
                    .disabled(!running && self.debug.is_none())
                    .on_click(cx.listener(|this, _, _, cx| this.stop_run(cx))),
            )
            .child(
                Button::new("toggle-explorer")
                    .ghost()
                    .small()
                    .icon(if self.show_explorer {
                        IconName::PanelLeftClose
                    } else {
                        IconName::PanelLeftOpen
                    })
                    .tooltip("Toggle explorer")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_explorer(cx))),
            )
            .child(
                Button::new("toggle-output")
                    .ghost()
                    .small()
                    .icon(if self.show_output {
                        IconName::PanelBottom
                    } else {
                        IconName::PanelBottomOpen
                    })
                    .tooltip("Toggle output")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_output(cx))),
            )
            .child(
                Button::new("compiler")
                    .ghost()
                    .small()
                    .icon(IconName::Settings2)
                    .tooltip("Compiler…")
                    .on_click(cx.listener(|this, _, window, cx| this.prompt_compiler(window, cx))),
            )
    }

    fn render_explorer_slot(&self, cx: &mut Context<Self>) -> AnyElement {
        let show = self.show_explorer;
        let chosen = self.explorer_width;
        let panel = div()
            .id("explorer-slot")
            .h_full()
            .overflow_hidden()
            .child(self.render_sidebar(cx));
        if self.explorer_gen == 0 {
            panel
                .w(px(settings::visible_panel_size(show, chosen as u32)))
                .into_any_element()
        } else {
            panel
                .with_animation(
                    ("explorer", self.explorer_gen),
                    Animation::new(Duration::from_millis(180)).with_easing(ease_in_out),
                    move |el, t| {
                        let width = if show { chosen * t } else { chosen * (1.0 - t) };
                        el.w(px(width))
                    },
                )
                .into_any_element()
        }
    }

    fn render_output_slot(&self, cx: &mut Context<Self>) -> AnyElement {
        let show = self.show_output;
        let chosen = self.output_height;
        let panel = div()
            .id("output-slot")
            .w_full()
            .overflow_hidden()
            .child(self.render_bottom(cx));
        if self.output_gen == 0 {
            panel
                .h(px(settings::visible_panel_size(show, chosen as u32)))
                .into_any_element()
        } else {
            panel
                .with_animation(
                    ("output", self.output_gen),
                    Animation::new(Duration::from_millis(180)).with_easing(ease_in_out),
                    move |el, t| {
                        let height = if show { chosen * t } else { chosen * (1.0 - t) };
                        el.h(px(height))
                    },
                )
                .into_any_element()
        }
    }

    fn render_explorer_handle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("explorer-resize")
            .w(px(5.))
            .h_full()
            .flex_none()
            .cursor_col_resize()
            .bg(cx.theme().border)
            .hover(|this| this.bg(cx.theme().primary))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, _| {
                    this.begin_explorer_drag(event.position.x.as_f32());
                }),
            )
            .on_drag(ExplorerResize, |_, _, _, cx| cx.new(|_| ExplorerResize))
    }

    fn render_output_handle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("output-resize")
            .h(px(5.))
            .w_full()
            .flex_none()
            .cursor_row_resize()
            .bg(cx.theme().border)
            .hover(|this| this.bg(cx.theme().primary))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, _| {
                    this.begin_output_drag(event.position.y.as_f32());
                }),
            )
            .on_drag(OutputResize, |_, _, _, cx| cx.new(|_| OutputResize))
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let git = self.git.clone();
        let root = self.workspace.root.clone();
        v_flex()
            .w(px(self.explorer_width))
            .h_full()
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .child(
                div().px_2().py_1().text_xs().child(
                    self.workspace
                        .root
                        .as_ref()
                        .map(|p| {
                            p.file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("Folder")
                                .to_string()
                        })
                        .unwrap_or_else(|| "No folder open".into()),
                ),
            )
            .child(
                tree(
                    &self.tree_state,
                    move |ix, entry, _selected, _window, cx| {
                        view.update(cx, |_, cx| {
                            let item = entry.item();
                            let icon = if !entry.is_folder() {
                                IconName::File
                            } else if entry.is_expanded() {
                                IconName::FolderOpen
                            } else {
                                IconName::Folder
                            };
                            let chevron = if entry.is_folder() {
                                if entry.is_expanded() {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                }
                            } else {
                                IconName::Dash
                            };
                            let path = PathBuf::from(item.id.as_str());
                            let color = root
                                .as_ref()
                                .and_then(|root| git.status_for(root, &path).map(status_color));
                            ListItem::new(ix)
                                .w_full()
                                .rounded(cx.theme().radius)
                                .py_0p5()
                                .px_2()
                                .pl(px(12.) * entry.depth() + px(6.))
                                .child(
                                    h_flex().gap_1().child(chevron).child(icon).child(
                                        div()
                                            .when_some(color, |this, color| this.text_color(color))
                                            .child(item.label.clone()),
                                    ),
                                )
                                .on_click(cx.listener({
                                    let item = item.clone();
                                    move |this, _, window, cx| {
                                        if item.is_folder() {
                                            return;
                                        }
                                        this.open_path(PathBuf::from(item.id.as_str()), window, cx);
                                    }
                                }))
                        })
                    },
                )
                .text_sm()
                .p_1()
                .h_full(),
            )
    }

    fn render_center(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .child(self.render_tabs(cx))
            .child(self.render_editor(cx))
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut row = h_flex()
            .w_full()
            .h(px(32.))
            .bg(cx.theme().tab_bar)
            .border_b_1()
            .border_color(cx.theme().border)
            .overflow_x_hidden();
        for (ix, tab) in self.workspace.tabs.iter().enumerate() {
            let active = self.workspace.active == Some(ix);
            row = row.child(
                h_flex()
                    .id(("tab", ix))
                    .px_2()
                    .h_full()
                    .gap_1()
                    .items_center()
                    .cursor_pointer()
                    .when(active, |this| this.bg(cx.theme().tab_active))
                    .child(div().text_sm().child(tab.title()))
                    .child(
                        Button::new(("close", ix))
                            .ghost()
                            .small()
                            .compact()
                            .icon(IconName::Close)
                            .tooltip("Close tab")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_tab(ix, cx);
                            })),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.workspace.active = Some(ix);
                        cx.notify();
                    })),
            );
        }
        row
    }

    fn render_editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(editor) = self.active_editor() {
            h_flex()
                .size_full()
                .child(self.render_gutter(cx))
                .child(
                    div().flex_1().h_full().child(
                        Editor::new(&editor)
                            .bordered(false)
                            .p_0()
                            .h_full()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(cx.theme().mono_font_size),
                    ),
                )
                .into_any_element()
        } else {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(cx.theme().muted_foreground)
                .child("Open a folder or a .rg file")
                .into_any_element()
        }
    }

    fn render_gutter(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(editor) = self.active_editor() else {
            return div().into_any_element();
        };
        let Some(tab) = self.workspace.active_tab() else {
            return div().into_any_element();
        };
        let state = editor.read(cx);
        let line_height = state.line_height().unwrap_or(px(20.));
        let scroll_y = state.scroll_offset().y;
        let text = tab.current_text.clone();
        let path = tab.path.clone();
        let mains = hints::main_lines(&text);
        let breaks = self.breakpoints.lines(&path);
        let diagnostics = self
            .lsp
            .as_ref()
            .map(|lsp| lsp.diagnostics_for(&path_to_uri(&path)))
            .unwrap_or_default();
        let line_count = text.lines().count().max(1);
        let mut column = div()
            .id("debug-gutter")
            .w(px(28.))
            .h_full()
            .overflow_hidden()
            .bg(cx.theme().background)
            .relative();
        let height: f32 = line_height.into();
        let scroll: f32 = scroll_y.into();
        for line in 0..line_count {
            let top = line as f32 * height - scroll;
            if top + height < 0. || top > 2000. {
                continue;
            }
            let is_main = mains.contains(&line);
            let is_break = breaks.contains(&line);
            let severity = diagnostics.iter().find_map(|diag| {
                if diag.range.start.line as usize == line {
                    Some(diag.severity)
                } else {
                    None
                }
            });
            let mark = if is_main {
                "▶"
            } else if is_break {
                "●"
            } else if matches!(
                severity.flatten(),
                Some(lsp_types::DiagnosticSeverity::ERROR) | None
            ) && severity.is_some()
            {
                "!"
            } else if severity.is_some() {
                "▲"
            } else {
                ""
            };
            let color = if is_main {
                rgb(0x22c55e)
            } else if is_break {
                rgb(0xef4444)
            } else if mark == "!" {
                rgb(0xef4444)
            } else {
                rgb(0xf59e0b)
            };
            column = column.child(
                div()
                    .id(("gutter-line", line))
                    .absolute()
                    .top(px(top))
                    .left_0()
                    .w_full()
                    .h(line_height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(color)
                    .text_xs()
                    .child(mark)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if is_main {
                            this.run_active(cx);
                        } else {
                            this.toggle_breakpoint_line(line, cx);
                        }
                    })),
            );
        }
        column.into_any_element()
    }

    fn render_bottom(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w_full()
            .h(px(self.output_height))
            .bg(cx.theme().muted)
            .child(
                h_flex()
                    .px_2()
                    .py_1()
                    .gap_1()
                    .child(
                        Button::new("tab-terminal")
                            .ghost()
                            .small()
                            .icon(IconName::SquareTerminal)
                            .label("Terminal")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.bottom_tab = BottomTab::Terminal;
                                if !this.terminal_running {
                                    this.start_shell(cx);
                                } else {
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new("tab-git")
                            .ghost()
                            .small()
                            .label("Source Control")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.bottom_tab = BottomTab::Git;
                                this.refresh_git(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("tab-debug")
                            .ghost()
                            .small()
                            .label("Debug")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.bottom_tab = BottomTab::Debug;
                                cx.notify();
                            })),
                    ),
            )
            .child(match self.bottom_tab {
                BottomTab::Terminal => self.render_terminal(cx).into_any_element(),
                BottomTab::Git => self.render_git(cx).into_any_element(),
                BottomTab::Debug => self.render_debug(cx).into_any_element(),
            })
    }

    fn render_terminal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .flex_1()
            .child(
                div()
                    .id("terminal-output")
                    .flex_1()
                    .px_2()
                    .overflow_y_scroll()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_sm()
                    .child(if self.terminal_output.is_empty() {
                        "Run a program or type a command. Keyboard input goes to the process."
                            .into()
                    } else {
                        self.terminal_output.clone()
                    }),
            )
            .child(
                h_flex()
                    .px_2()
                    .py_1()
                    .gap_1()
                    .child(div().text_sm().child(">"))
                    .child(div().flex_1().child(Input::new(&self.term_input).small())),
            )
    }

    fn render_debug(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut stack = v_flex().gap_1().child(div().text_xs().child("Call stack"));
        if self.debug_stack.is_empty() {
            stack = stack.child(div().text_xs().child("No frames"));
        }
        for frame in &self.debug_stack {
            let file = frame
                .path
                .as_ref()
                .and_then(|path| path.file_name())
                .and_then(|name| name.to_str())
                .unwrap_or("");
            stack = stack.child(
                div()
                    .text_sm()
                    .child(format!("{}  {}:{}", frame.name, file, frame.line)),
            );
        }
        let mut vars = v_flex().gap_1().child(div().text_xs().child("Variables"));
        if self.debug_vars.is_empty() {
            vars = vars.child(div().text_xs().child("No variables"));
        }
        for var in &self.debug_vars {
            vars = vars.child(
                div()
                    .text_sm()
                    .child(format!("{} = {}  {}", var.name, var.value, var.ty)),
            );
        }
        h_flex()
            .size_full()
            .child(
                v_flex()
                    .flex_1()
                    .h_full()
                    .child(
                        div()
                            .id("debug-output")
                            .flex_1()
                            .px_2()
                            .overflow_y_scroll()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_sm()
                            .child(if self.debug_output.is_empty() {
                                "Debug output appears here.".to_string()
                            } else {
                                self.debug_output.clone()
                            }),
                    )
                    .child(
                        h_flex()
                            .px_2()
                            .py_1()
                            .gap_1()
                            .child(div().text_sm().child(">"))
                            .child(div().flex_1().child(Input::new(&self.term_input).small())),
                    ),
            )
            .child(
                v_flex()
                    .id("debug-inspect")
                    .w(px(280.))
                    .h_full()
                    .px_2()
                    .overflow_y_scroll()
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .child(stack)
                    .child(vars),
            )
    }

    fn render_git(&self, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.git {
            RepoState::GitMissing => div()
                .p_2()
                .text_sm()
                .child("Git is not installed or not on PATH.")
                .into_any_element(),
            RepoState::NotARepo => div()
                .p_2()
                .text_sm()
                .child("This folder is not a git repository.")
                .into_any_element(),
            RepoState::Ready {
                branch,
                staged,
                unstaged,
                files,
                ..
            } => {
                let mut body = v_flex()
                    .id("git-changes")
                    .flex_1()
                    .px_2()
                    .gap_1()
                    .overflow_y_scroll();
                body = body.child(div().text_xs().child(format!("Branch: {branch}")));
                body = body.child(div().text_xs().child("Staged"));
                if staged.is_empty() {
                    body = body.child(div().text_xs().child("None"));
                }
                for (ix, path) in staged.iter().enumerate() {
                    let rel = path.clone();
                    body = body.child(
                        h_flex()
                            .gap_2()
                            .child(div().text_sm().child(path.clone()))
                            .child(
                                Button::new(("unstage", ix))
                                    .ghost()
                                    .small()
                                    .label("Unstage")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git_unstage(rel.clone(), cx)
                                    })),
                            ),
                    );
                }
                body = body.child(div().text_xs().child("Changes"));
                if unstaged.is_empty() {
                    body = body.child(div().text_xs().child("None"));
                }
                for (ix, path) in unstaged.iter().enumerate() {
                    let rel = path.clone();
                    let mark = files.get(path).map(|s| s.label()).unwrap_or("M");
                    body = body.child(
                        h_flex()
                            .gap_2()
                            .child(div().text_sm().child(format!("{mark}  {path}")))
                            .child(
                                Button::new(("stage", ix))
                                    .ghost()
                                    .small()
                                    .label("Stage")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git_stage(rel.clone(), cx)
                                    })),
                            ),
                    );
                }
                v_flex()
                    .flex_1()
                    .child(body)
                    .child(
                        h_flex()
                            .px_2()
                            .py_1()
                            .gap_1()
                            .child(div().flex_1().child(Input::new(&self.git_input).small()))
                            .child(
                                Button::new("stage-all")
                                    .ghost()
                                    .small()
                                    .label("Stage All")
                                    .on_click(cx.listener(|this, _, _, cx| this.git_stage_all(cx))),
                            )
                            .child(
                                Button::new("commit")
                                    .primary()
                                    .small()
                                    .label("Commit")
                                    .on_click(cx.listener(|this, _, _, cx| this.git_commit(cx))),
                            ),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_settings_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let names = self
            .workspace
            .active_tab()
            .map(|tab| mod_blocks::module_names(&tab.current_text))
            .unwrap_or_default();
        let assigned = mod_blocks::assigned_colors(&names, &self.settings);
        let mut list = v_flex().gap_2();
        if names.is_empty() {
            list = list.child(
                div()
                    .text_sm()
                    .child("Open a file with `mod name { ... }` blocks to assign colors."),
            );
        }
        for (ix, name) in names.into_iter().enumerate() {
            let current = assigned
                .get(&name)
                .cloned()
                .unwrap_or_else(|| mod_blocks::color_for_module(&name, &self.settings));
            let mut row = h_flex().gap_1().items_center().child(
                div()
                    .w(px(120.))
                    .text_sm()
                    .child(format!("{name}  {current}")),
            );
            for (p, hex) in DEFAULT_PALETTE.iter().enumerate() {
                let name = name.clone();
                let hex = *hex;
                let swatch = mod_blocks::rgb_u32(hex).unwrap_or(0xffffff);
                row = row.child(
                    div()
                        .id(("swatch", ix * 16 + p))
                        .w(px(16.))
                        .h(px(16.))
                        .rounded(px(3.))
                        .bg(rgb(swatch))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.color_target = Some(name.clone());
                            this.assign_preset(name.clone(), hex, cx);
                        })),
                );
            }
            let pick_name = name.clone();
            row = row.child(
                Button::new(("pick", ix))
                    .ghost()
                    .small()
                    .label("Custom")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.color_target = Some(pick_name.clone());
                        cx.notify();
                    })),
            );
            list = list.child(row);
        }

        div()
            .id("settings-overlay")
            .absolute()
            .top(px(48.))
            .right(px(16.))
            .w(px(420.))
            .p_3()
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .child(
                v_flex()
                    .gap_2()
                    .child(div().text_sm().child("Settings"))
                    .child(
                        Button::new("settings-compiler")
                            .ghost()
                            .small()
                            .label("Choose compiler…")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.prompt_compiler(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("settings-hints")
                            .ghost()
                            .small()
                            .label(if self.settings.show_inlay_hints {
                                "Inline hints: on"
                            } else {
                                "Inline hints: off"
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_inlay_hints(cx))),
                    )
                    .child(div().text_xs().child("Module colors"))
                    .child(list)
                    .when(self.color_target.is_some(), |this| {
                        this.child(ColorPicker::new(&self.color_picker))
                    })
                    .child(
                        Button::new("settings-close")
                            .small()
                            .label("Close")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings_open = false;
                                cx.notify();
                            })),
                    ),
            )
    }
}

pub fn open_main_window(launch: Launch, cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitleBar::title_bar_options()),
            ..Default::default()
        },
        |window, cx| {
            let view = cx.new(|cx| RgideApp::new(launch, window, cx));
            cx.new(|cx| Root::new(view, window, cx))
        },
    )
    .detach_and_log_err(cx);
}
