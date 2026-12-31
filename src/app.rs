//! RGIDE main window.

use crate::breakpoints::BreakpointStore;
use crate::compiler::{self, CompilerLookup, fmt_command};
use crate::dap::{
    BreakpointSpec, DebugCapabilities, DebugEvent, DebugSession, LaunchConfig, StackFrame,
    Variable, compiler_supports_dap, missing_adapter_message,
};
use crate::explorer::FolderExpansion;
use crate::ext::ExtensionCatalog;
use crate::file_tree::{self, FsNode};
use crate::git::{self, FileStatus, GutterMark, RepoState};
use crate::gutter::{self, RowSlot};
use crate::hints;
use crate::languages;
use crate::launch::Launch;
use crate::lsp::client::{LspClient, diagnostic_char_range};
use crate::mod_blocks::{self, DEFAULT_PALETTE};
use crate::modgraph::{self, GRAPH_NODE_HEIGHT, GRAPH_NODE_WIDTH, ModuleGraph};
use crate::outline::{self, OutlineKind};
use crate::panels::{self, ActivityView};
use crate::panes::{Axis, Layout, Node};
use crate::pos::lsp_to_char_position;
use crate::preview;
use crate::run::run_cwd;
use crate::runconfig::{self, Backend, RunConfigs};
use crate::settings::{self, Settings};
use crate::terminal::{TermEvent, TerminalSession};
use crate::text::{read_normalized, write_with_ending};
use crate::toolbar::{self, ToolbarInput};
use crate::uri::{path_to_uri, uri_to_path};
use crate::workspace::Workspace;
use gpui::PromptLevel;
use gpui::prelude::FluentBuilder;
use gpui::*;
use gpui_component::Disableable;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_component::highlighter::{Diagnostic as EditorDiagnostic, DiagnosticSeverity};
use gpui_component::input::{
    CompletionProvider, DefinitionProvider, Editor, EditorState, GutterDecoration,
    GutterDecorationCollection, HoverProvider, InlayHintProvider, Input, InputEvent, InputHit,
    InputHitArea, InputState, LineDecoration, LineDecorationCollection, LineDecorationProvider,
    Position, Rope, TabSize,
};
use gpui_component::list::ListItem;
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::status_bar::StatusBar;
use gpui_component::switch::Switch;
use gpui_component::tree::{TreeEvent, TreeItem, TreeState, tree};
use gpui_component::{ActiveTheme, IconName, Root, Sizable, TitleBar, h_flex, v_flex};
use lsp_types::InlayHint;
use lsp_types::{CompletionContext, CompletionResponse, Hover, LocationLink, ShowDocumentParams};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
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
        ClearBreakpoints,
        Debug,
        CopyTerminal,
        ClearTerminal,
        SetBreakpointCondition,
        UseInterpreter,
        UseLlvm,
        UseWasm,
        SplitRight,
        SplitDown,
        TogglePreview,
        PreviewToSide
    ]
);

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = rgide, no_json)]
pub struct RunExtensionCommand {
    pub command: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BottomTab {
    Terminal,
    Debug,
}

#[derive(Clone)]
struct TabDrag {
    pane: u64,
    path: PathBuf,
    title: String,
}

struct TabDragPreview {
    title: String,
}

impl Render for TabDragPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .bg(cx.theme().tab_active)
            .text_sm()
            .child(self.title.clone())
    }
}

#[derive(Clone, Copy)]
struct SplitResize;

impl Render for SplitResize {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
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
    settings_tab: bool,
    settings_active: bool,
    compiler_input: Entity<InputState>,
    compiler_version: Option<String>,
    compiler_version_error: Option<String>,
    status: String,
    poll_armed: bool,
    folder_expansion: FolderExpansion,
    breakpoints: BreakpointStore,
    pane_gutters: RefCell<HashMap<u64, Rc<RefCell<Option<Bounds<Pixels>>>>>>,
    gutter_menu_line: Rc<std::cell::Cell<Option<usize>>>,
    layout: Layout,
    split_drag: Option<(u64, Axis, f32, f32)>,
    git_refreshing: bool,
    git_refresh_again: bool,
    run_starting: bool,
    debug: Option<Arc<DebugSession>>,
    debug_output: String,
    debug_stack: Vec<StackFrame>,
    debug_vars: Vec<Variable>,
    debug_stopped: bool,
    debug_waiting_input: bool,
    activity: ActivityView,
    extensions: ExtensionCatalog,
    run_configs: RunConfigs,
    run_args: Entity<InputState>,
    watch_input: Entity<InputState>,
    repl_input: Entity<InputState>,
    condition_input: Entity<InputState>,
    repl_result: String,
    watches: Vec<String>,
    watch_values: Vec<(String, String)>,
    expanded_vars: HashMap<i64, Vec<Variable>>,
    debug_caps: DebugCapabilities,
    module_graph: ModuleGraph,
    debug_hover: DebugHover,
    graph_tab: bool,
    graph_active: bool,
    condition_prompt: Option<usize>,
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
        let run_args = cx.new(|cx| InputState::new(window, cx).placeholder("Program arguments"));
        let watch_input = cx.new(|cx| InputState::new(window, cx).placeholder("Watch expression"));
        let repl_input = cx.new(|cx| InputState::new(window, cx).placeholder("Evaluate or assign"));
        let condition_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Breakpoint condition"));
        let compiler_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Path to rosegold, or leave empty to search PATH")
        });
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
            run_args: run_args.clone(),
            watch_input: watch_input.clone(),
            repl_input: repl_input.clone(),
            condition_input: condition_input.clone(),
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
            settings_tab: false,
            settings_active: false,
            compiler_input: compiler_input.clone(),
            compiler_version: None,
            compiler_version_error: None,
            status: "Ready".into(),
            poll_armed: false,
            folder_expansion: FolderExpansion::default(),
            breakpoints: BreakpointStore::load(),
            pane_gutters: RefCell::new(HashMap::new()),
            gutter_menu_line: Rc::new(std::cell::Cell::new(None)),
            layout: Layout::default(),
            split_drag: None,
            git_refreshing: false,
            git_refresh_again: false,
            run_starting: false,
            debug: None,
            debug_output: String::new(),
            debug_stack: Vec::new(),
            debug_vars: Vec::new(),
            debug_stopped: false,
            debug_waiting_input: false,
            activity: ActivityView::Explorer,
            extensions: ExtensionCatalog::default(),
            run_configs: RunConfigs::default(),
            repl_result: String::new(),
            watches: Vec::new(),
            watch_values: Vec::new(),
            expanded_vars: HashMap::new(),
            debug_caps: DebugCapabilities::default(),
            module_graph: ModuleGraph::default(),
            debug_hover: DebugHover::default(),
            graph_tab: false,
            graph_active: false,
            condition_prompt: None,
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

        let compiler_sub = cx.subscribe_in(&compiler_input, window, {
            move |this, state, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change | InputEvent::PressEnter { .. }) {
                    this.apply_compiler_input(state.read(cx).value().to_string(), cx);
                }
            }
        });
        app._subscriptions.push(compiler_sub);
        let initial_compiler = app
            .settings
            .compiler_path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default();
        compiler_input.update(cx, |input, cx| {
            input.set_value(initial_compiler, window, cx);
        });

        app.refresh_compiler_status();
        app.refresh_compiler_version();
        app.reload_extensions(cx);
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
        self.refresh_compiler_version();
    }

    fn refresh_compiler_version(&mut self) {
        self.compiler_version = None;
        self.compiler_version_error = None;
        let CompilerLookup::Found(found) = &self.compiler else {
            self.compiler_version_error = compiler::missing_compiler_message(&self.compiler);
            return;
        };
        match compiler::compiler_version(&found.path) {
            Ok(version) => self.compiler_version = Some(version),
            Err(err) => self.compiler_version_error = Some(err),
        }
    }

    fn apply_compiler_input(&mut self, value: String, cx: &mut Context<Self>) {
        let trimmed = value.trim();
        let next = if trimmed.is_empty() {
            None
        } else {
            Some(PathBuf::from(trimmed))
        };
        if self.settings.compiler_path == next {
            return;
        }
        self.settings.compiler_path = next;
        let _ = self.settings.save();
        self.compiler = compiler::find_compiler(self.settings.compiler_path.as_deref());
        self.refresh_compiler_status();
        self.start_lsp(cx);
        self.attach_lsp_providers(cx);
        cx.notify();
    }

    fn open_settings_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_tab = true;
        self.settings_active = true;
        self.graph_active = false;
        let value = self
            .settings
            .compiler_path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default();
        self.compiler_input.update(cx, |input, cx| {
            input.set_value(value, window, cx);
        });
        self.refresh_compiler_version();
        cx.notify();
    }

    fn project_modules(&self) -> Vec<String> {
        let extras: Vec<String> = self
            .workspace
            .tabs
            .iter()
            .map(|tab| tab.current_text.clone())
            .collect();
        mod_blocks::project_module_names(self.workspace.root.as_deref(), &extras)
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
                    if file_tree::is_rosegold_file(&tab.path) {
                        let _ = client.sync_document(&tab.path, &tab.current_text);
                    }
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
            debug: self.debug_hover.clone(),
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

    fn open_folder_path(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let folder = absolutize(folder);
        self.workspace.open_folder(folder.clone());
        self.folder_expansion.clear();
        self.reload_tree(cx);
        self.start_lsp(cx);
        self.refresh_git(cx);
        self.reload_project_views();
        self.restore_layout(window, cx);
        cx.notify();
    }

    fn reload_project_views(&mut self) {
        let Some(root) = self.workspace.root.clone() else {
            self.module_graph = ModuleGraph::default();
            self.run_configs = RunConfigs::default();
            return;
        };
        self.run_configs = RunConfigs::load(&root);
        if let Some(path) = self.workspace.active_tab().map(|tab| tab.path.clone()) {
            self.run_configs.ensure_default(&path);
        }
        let graph_root = root.clone();
        self.module_graph = modgraph::project_graph(&graph_root);
    }

    fn reload_tree(&mut self, cx: &mut Context<Self>) {
        self.refresh_git(cx);
    }

    fn refresh_git(&mut self, cx: &mut Context<Self>) {
        if self.git_refreshing {
            self.git_refresh_again = true;
            return;
        }
        self.git_refreshing = true;
        let root = self.workspace.root.clone();
        let expansion = self.folder_expansion.clone();
        cx.spawn(async move |this, cx| {
            let scanned = cx
                .background_spawn(async move {
                    let git = match root.as_deref() {
                        Some(root) => git::inspect(root),
                        None => RepoState::NotARepo,
                    };
                    let scanned = root.as_ref().map(|folder| file_tree::scan_folder(folder));
                    (git, scanned, root, expansion)
                })
                .await;
            this.update(cx, |this, cx| {
                this.git = scanned.0;
                if let (Some(node), Some(folder)) = (scanned.1, scanned.2) {
                    let items = tree_items(&node, &this.git, &folder, &scanned.3);
                    this.tree_state.update(cx, |state, cx| {
                        state.set_items(items, cx);
                    });
                }
                this.refresh_active_decorations(cx);
                this.git_refreshing = false;
                if this.git_refresh_again {
                    this.git_refresh_again = false;
                    this.refresh_git(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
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
        self.graph_active = false;
        self.settings_active = false;
        if let Some(tab) = self.workspace.tabs.get(ix) {
            self.layout.open_in_focused(tab.path.clone());
        }
        self.save_layout();
        if let Some(lsp) = &self.lsp
            && let Some(tab) = self.workspace.tabs.get(ix)
            && file_tree::is_rosegold_file(&tab.path)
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
        let language = if let Some(name) = languages::language_for_path(&path) {
            name.to_string()
        } else if let Some(id) = self.extensions.language_for_path(&path) {
            id
        } else {
            "text".to_string()
        };
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language.as_str())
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

        let subscription = cx.subscribe_in(&editor, window, {
            move |this, state, event: &InputEvent, _window, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                let Some(ix) = this.editors.iter().position(|editor| editor == state) else {
                    return;
                };
                let Some(path) = this.workspace.tabs.get(ix).map(|tab| tab.path.clone()) else {
                    return;
                };
                let value = state.read(cx).value().to_string();
                if let Some(tab) = this.workspace.tabs.get_mut(ix) {
                    let previous = tab.current_text.clone();
                    tab.current_text = value.clone();
                    this.breakpoints.follow_edit(&path, &previous, &value);
                    let _ = this.breakpoints.save();
                }
                if let Some(lsp) = &this.lsp
                    && file_tree::is_rosegold_file(&path)
                {
                    let _ = lsp.sync_document(&path, &value);
                }
                this.refresh_chrome(ix, cx);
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
        let text = self.workspace.tabs[ix].current_text.clone();
        let lsp = self.lsp.clone();
        self.status = "Formatting…".into();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let formatted = cx
                .background_spawn({
                    let path = path.clone();
                    async move {
                        if file_tree::is_rosegold_file(&path)
                            && let Some(lsp) = lsp
                            && let Ok(Some(formatted)) = lsp.format(&path, &text)
                        {
                            return Some(formatted);
                        }
                        let output = fmt_command(&found.path, &path).output().ok()?;
                        if output.status.success() {
                            String::from_utf8(output.stdout).ok()
                        } else {
                            None
                        }
                    }
                })
                .await;
            cx.update(|window, cx| {
                this.update(cx, |this, cx| {
                    let Some(formatted) = formatted else {
                        this.status = "Format failed".into();
                        cx.notify();
                        return;
                    };
                    if let Some(editor) = this.editors.get(ix) {
                        editor.update(cx, |state, cx| {
                            state.set_value(formatted.clone(), window, cx);
                        });
                        let value = editor.read(cx).value().to_string();
                        if let Some(tab) = this.workspace.tabs.get_mut(ix) {
                            tab.current_text = value;
                        }
                    } else if let Some(tab) = this.workspace.tabs.get_mut(ix) {
                        tab.current_text = formatted;
                    }
                    this.save_active(cx);
                    this.status = format!("Formatted {}", path.display());
                    this.refresh_chrome(ix, cx);
                    cx.notify();
                })
                .ok();
            })
            .ok();
        })
        .detach();
    }

    fn run_active(&mut self, cx: &mut Context<Self>) {
        if self.terminal_running || self.run_starting {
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
        let (backend, args, path) = self.run_target(path, cx);
        self.stop_terminal();
        self.terminal_exit_reported = false;
        self.show_output = true;
        self.bottom_tab = BottomTab::Terminal;
        self.run_starting = true;
        self.status = "Starting…".into();
        cx.notify();
        let compiler = found.path.clone();
        cx.spawn(async move |this, cx| {
            let started = cx
                .background_spawn({
                    let compiler = compiler.clone();
                    let path = path.clone();
                    let cwd = cwd.clone();
                    let args = args.clone();
                    async move { start_run_session(&compiler, &path, &cwd, backend, &args) }
                })
                .await;
            this.update(cx, |this, cx| {
                this.run_starting = false;
                match started {
                    Ok((session, banner)) => {
                        this.terminal_output = banner;
                        this.terminal = Some(session);
                        this.terminal_running = true;
                        this.status = "Running…".into();
                    }
                    Err(err) => this.status = err,
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn run_target(
        &mut self,
        active: PathBuf,
        cx: &mut Context<Self>,
    ) -> (Backend, Vec<String>, PathBuf) {
        let typed = runconfig::split_args(&self.run_args.read(cx).value());
        if let Some(root) = self.workspace.root.clone() {
            self.run_configs.ensure_default(&active);
            if let Some(config) = self.run_configs.configs.get_mut(self.run_configs.active) {
                if !typed.is_empty() {
                    config.args = typed.clone();
                }
                let file = if config.file.is_empty() {
                    active.clone()
                } else {
                    let candidate = PathBuf::from(&config.file);
                    if candidate.is_absolute() {
                        candidate
                    } else {
                        root.join(candidate)
                    }
                };
                let backend = config.backend;
                let args = if typed.is_empty() {
                    config.args.clone()
                } else {
                    typed
                };
                let _ = self.run_configs.save(&root);
                return (backend, args, file);
            }
        }
        (Backend::Interpreter, typed, active)
    }

    fn set_backend(&mut self, backend: Backend, cx: &mut Context<Self>) {
        let Some(root) = self.workspace.root.clone() else {
            self.status = "Open a folder to save a run configuration".into();
            cx.notify();
            return;
        };
        let file = self
            .workspace
            .active_tab()
            .map(|tab| tab.path.clone())
            .unwrap_or_else(|| root.join("main.rg"));
        self.run_configs.ensure_default(&file);
        if let Some(config) = self.run_configs.configs.get_mut(self.run_configs.active) {
            config.backend = backend;
            self.status = format!("Run backend: {}", backend.label());
        }
        let _ = self.run_configs.save(&root);
        cx.notify();
    }

    fn backend_menu(
        menu: PopupMenu,
        _window: &mut Window,
        _cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        menu.menu("Interpreter", Box::new(UseInterpreter))
            .menu("LLVM", Box::new(UseLlvm))
            .menu("Wasm", Box::new(UseWasm))
    }

    fn open_module_graph(&mut self, cx: &mut Context<Self>) {
        self.reload_project_views();
        self.graph_tab = true;
        self.graph_active = true;
        self.settings_active = false;
        cx.notify();
    }

    fn begin_condition_prompt(&mut self, line: usize, cx: &mut Context<Self>) {
        let Some(path) = self.workspace.active_tab().map(|tab| tab.path.clone()) else {
            return;
        };
        if !self.breakpoints.contains(&path, line) {
            self.breakpoints.toggle(&path, line);
            let _ = self.breakpoints.save();
        }
        self.condition_prompt = Some(line);
        self.status = format!("Condition for line {}", line + 1);
        cx.notify();
    }

    fn apply_condition_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(line) = self.condition_prompt else {
            return;
        };
        let Some(path) = self.workspace.active_tab().map(|tab| tab.path.clone()) else {
            return;
        };
        let condition = self.condition_input.read(cx).value().to_string();
        self.breakpoints.set_condition(&path, line, &condition);
        let _ = self.breakpoints.save();
        self.condition_prompt = None;
        self.status = if condition.trim().is_empty() {
            format!("Cleared condition on line {}", line + 1)
        } else {
            format!("Condition on line {}: {}", line + 1, condition.trim())
        };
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
                self.activity = ActivityView::Debug;
                self.show_explorer = true;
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
        for (file, specs) in self.breakpoints.enabled_specs() {
            let specs = specs
                .into_iter()
                .map(|(line, condition)| BreakpointSpec { line, condition })
                .collect();
            breakpoints.push((file, specs));
        }
        let launch = LaunchConfig {
            program: path,
            cwd,
            args: self
                .run_configs
                .active_config()
                .map(|config| config.args.clone())
                .unwrap_or_default(),
            stop_on_entry: true,
            stdin: None,
        };
        if let Err(err) = session.begin(&launch, &breakpoints) {
            session.shutdown();
            self.status = err;
            cx.notify();
            return;
        }
        self.debug_caps = session.capabilities();
        self.debug_hover.set(Some(Arc::new(session)));
        self.debug = self.debug_hover.session();
        self.debug_output.clear();
        self.debug_stack.clear();
        self.debug_vars.clear();
        self.expanded_vars.clear();
        self.watch_values.clear();
        self.debug_stopped = false;
        self.debug_waiting_input = false;
        self.activity = ActivityView::Debug;
        self.show_explorer = true;
        self.show_output = true;
        self.bottom_tab = BottomTab::Debug;
        self.status = if self.debug_caps.conditional_breakpoints {
            "Debugging…".into()
        } else {
            "Debugging. This compiler ignores breakpoint conditions.".into()
        };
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
            self.debug_hover.set_stopped(false, 0);
            self.clear_debug_line(cx);
            self.status = "Debugging…".into();
        }
        cx.notify();
    }

    fn stop_debug(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.debug.take() {
            let _ = session.disconnect();
        }
        self.debug_hover.set(None);
        self.debug_hover.set_stopped(false, 0);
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
                    self.debug_hover.set_stopped(true, 0);
                    self.status = format!("Stopped ({reason})");
                    stopped = true;
                }
                DebugEvent::ReadLine => {
                    self.debug_waiting_input = true;
                    self.activity = ActivityView::Debug;
                    self.show_explorer = true;
                    self.show_output = true;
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
                            self.debug_hover.set_stopped(true, frame.id);
                            self.highlight_debug_frame(&frame, window, cx);
                        }
                        if let Some(vars) = vars {
                            self.debug_vars = vars;
                        }
                        self.debug_stack = frames;
                        self.refresh_watches();
                    }
                    Err(err) => self.status = err,
                }
            }
        }
        if terminated {
            if let Some(session) = self.debug.take() {
                session.shutdown();
            }
            self.debug_hover.set(None);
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
                        // ConPTY can keep the reader blocked after the child
                        // exits, so the channel may never disconnect. The
                        // process is done: Run and Debug have to come back.
                        self.terminal_running = false;
                        if self.status == "Running…" || self.status == "Starting…" {
                            self.status = "Ready".into();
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

        if let Some(lsp) = self.lsp.clone() {
            if !lsp.is_alive() {
                self.status = "Language server stopped".into();
            } else {
                for (ix, editor) in self.editors.iter().enumerate() {
                    let Some(tab) = self.workspace.tabs.get(ix) else {
                        continue;
                    };
                    let text = tab.current_text.clone();
                    let diagnostics = if file_tree::is_rosegold_file(&tab.path) {
                        lsp.diagnostics_for(&path_to_uri(&tab.path))
                    } else {
                        Vec::new()
                    };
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
                .update(|window, cx| {
                    view.update(cx, |this, cx| {
                        this.settings.compiler_path = Some(path.clone());
                        let _ = this.settings.save();
                        this.compiler =
                            compiler::find_compiler(this.settings.compiler_path.as_deref());
                        this.compiler_input.update(cx, |input, cx| {
                            input.set_value(path.display().to_string(), window, cx);
                        });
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

    fn close_other_tabs(&mut self, keep: usize, cx: &mut Context<Self>) {
        let Some(keep_path) = self.workspace.tabs.get(keep).map(|tab| tab.path.clone()) else {
            return;
        };
        let pane = self.layout.focused;
        let others: Vec<PathBuf> = self
            .layout
            .pane(pane)
            .map(|slot| {
                slot.tabs
                    .iter()
                    .filter(|path| *path != &keep_path)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        for path in others {
            self.close_tab_in_pane(pane, &path, cx);
        }
    }

    fn close_all_tabs(&mut self, cx: &mut Context<Self>) {
        let pane = self.layout.focused;
        let paths = self
            .layout
            .pane(pane)
            .map(|slot| slot.tabs.clone())
            .unwrap_or_default();
        for path in paths {
            self.close_tab_in_pane(pane, &path, cx);
        }
    }

    fn resize_split_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some((split, axis, start, start_ratio)) = self.split_drag else {
            return;
        };
        let delta = match axis {
            Axis::Right => position.x.as_f32() - start,
            Axis::Down => position.y.as_f32() - start,
        };
        // The center pane is roughly the window minus the sidebar. A 400px span
        // keeps the drag stable without measuring every split on each move.
        let ratio = start_ratio + delta / 800.0;
        self.layout.set_ratio(split, ratio);
        self.save_layout();
        cx.notify();
    }

    fn open_explorer_item(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if path.is_dir() {
            let id = path.to_string_lossy().into_owned();
            let expanded = self.folder_expansion.is_expanded(&id);
            self.folder_expansion.set_expanded(id, !expanded);
            self.reload_tree(cx);
            cx.notify();
            return;
        }
        self.open_path(path, window, cx);
    }

    fn prompt_new_entry(
        &mut self,
        path: PathBuf,
        folder: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let directory = if path.is_dir() {
            path
        } else {
            path.parent().map(Path::to_path_buf).unwrap_or(path)
        };
        let suggested = if folder { "folder" } else { "untitled.rg" };
        let rx = cx.prompt_for_new_path(&directory, Some(suggested));
        let view = cx.entity();
        cx.spawn_in(window, async move |_, window| {
            let path = rx.await.ok()?.ok()??;
            window
                .update(|window, cx| {
                    view.update(cx, |this, cx| {
                        let created = if folder {
                            std::fs::create_dir_all(&path)
                        } else {
                            std::fs::write(&path, "")
                        };
                        if let Err(err) = created {
                            this.status = format!("Could not create {}: {err}", path.display());
                            cx.notify();
                            return;
                        }
                        if !folder {
                            this.open_path(path, window, cx);
                        }
                        this.reload_tree(cx);
                        this.refresh_git(cx);
                    });
                })
                .ok()
        })
        .detach();
    }

    fn prompt_rename(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let directory = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| path.clone());
        let suggested = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("renamed");
        let rx = cx.prompt_for_new_path(&directory, Some(suggested));
        let view = cx.entity();
        cx.spawn_in(window, async move |_, window| {
            let dest = rx.await.ok()?.ok()??;
            window
                .update(|window, cx| {
                    view.update(cx, |this, cx| this.rename_path(path, dest, window, cx));
                })
                .ok()
        })
        .detach();
    }

    fn rename_path(
        &mut self,
        from: PathBuf,
        to: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if from == to {
            return;
        }
        if let Err(err) = std::fs::rename(&from, &to) {
            self.status = format!("Could not rename {}: {err}", from.display());
            cx.notify();
            return;
        }
        self.workspace.rename_path(&from, &to);
        self.breakpoints.rename_path(&from, &to);
        let _ = self.breakpoints.save();
        if let Some(lsp) = &self.lsp {
            for tab in &self.workspace.tabs {
                if (tab.path.starts_with(&to) || tab.path == to)
                    && file_tree::is_rosegold_file(&tab.path)
                {
                    let _ = lsp.sync_document(&tab.path, &tab.current_text);
                }
            }
        }
        for (ix, editor) in self.editors.iter().enumerate() {
            if let Some(tab) = self.workspace.tabs.get(ix) {
                self.attach_lsp_to_editor(editor, tab.path.clone(), cx);
                self.attach_hints(editor, tab.path.clone(), cx);
            }
        }
        let _ = window;
        self.status = format!("Renamed to {}", to.display());
        self.reload_tree(cx);
        self.refresh_git(cx);
        cx.notify();
    }

    fn confirm_delete(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("this item");
        let rx = window.prompt(
            PromptLevel::Warning,
            &format!("Delete {name}?"),
            Some("This cannot be undone."),
            &["Delete", "Cancel"],
            cx,
        );
        let view = cx.entity();
        cx.spawn_in(window, async move |_, window| {
            let answer = rx.await.ok()?;
            if answer != 0 {
                return None;
            }
            window
                .update(|_, cx| {
                    view.update(cx, |this, cx| this.delete_path(path, cx));
                })
                .ok()
        })
        .detach();
    }

    fn delete_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let result = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        if let Err(err) = result {
            self.status = format!("Could not delete {}: {err}", path.display());
            cx.notify();
            return;
        }
        let closed = self.workspace.close_under(&path);
        for ix in closed {
            if ix < self.editors.len() {
                self.editors.remove(ix);
            }
            if ix < self.chrome.len() {
                self.chrome.remove(ix);
            }
        }
        self.breakpoints.remove_path(&path);
        let _ = self.breakpoints.save();
        self.status = format!("Deleted {}", path.display());
        self.reload_tree(cx);
        self.refresh_git(cx);
        cx.notify();
    }

    fn close_tab_in_pane(&mut self, pane: u64, path: &Path, cx: &mut Context<Self>) {
        self.layout.close_tab(pane, path);
        if !self.layout.contains_path(path)
            && let Some(ix) = self.workspace.tabs.iter().position(|tab| tab.path == path)
        {
            if let Some(lsp) = &self.lsp {
                lsp.close_document(path);
            }
            self.workspace.close_tab(ix);
            if ix < self.editors.len() {
                self.editors.remove(ix);
            }
            if ix < self.chrome.len() {
                self.chrome.remove(ix);
            }
        }
        self.sync_active_from_layout();
        self.save_layout();
        cx.notify();
    }

    fn tab_index(&self, path: &Path) -> Option<usize> {
        self.workspace.tabs.iter().position(|tab| tab.path == path)
    }

    fn sync_active_from_layout(&mut self) {
        let path = self.layout.focused_pane().active.clone();
        self.workspace.active = path.and_then(|path| self.tab_index(&path));
    }

    fn save_layout(&self) {
        if let Some(root) = &self.workspace.root {
            let _ = self.layout.save(root);
        }
    }

    fn restore_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.workspace.root.clone() else {
            return;
        };
        let mut layout = Layout::load(&root);
        layout.retain_existing(|path| path.is_file());
        let paths: Vec<PathBuf> = layout
            .panes()
            .iter()
            .flat_map(|pane| pane.tabs.iter().cloned())
            .collect();
        self.layout = layout;
        for path in paths {
            self.open_document(path, window, cx);
        }
        self.sync_active_from_layout();
    }

    /// Open a file buffer without adding it to the focused pane.
    fn open_document(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let path = absolutize(path);
        if self.tab_index(&path).is_some() {
            return;
        }
        let Ok((text, line_ending)) = read_normalized(&path) else {
            return;
        };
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
        self.refresh_chrome(ix, cx);
    }

    fn split_editor(&mut self, axis: Axis, cx: &mut Context<Self>) {
        self.layout.split_focused(axis);
        self.sync_active_from_layout();
        self.save_layout();
        self.status = match axis {
            Axis::Right => "Split right".into(),
            Axis::Down => "Split down".into(),
        };
        cx.notify();
    }

    fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        let previewable = self
            .layout
            .focused_pane()
            .active
            .as_deref()
            .is_some_and(languages::is_preview_file);
        if !previewable {
            self.status = "Preview is available for Markdown and HTML files".into();
            cx.notify();
            return;
        }
        let pane = self.layout.focused_pane_mut();
        pane.preview = !pane.preview;
        self.save_layout();
        cx.notify();
    }

    fn preview_to_side(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.layout.focused_pane().active.clone() else {
            return;
        };
        if !languages::is_preview_file(&path) {
            self.status = "Preview is available for Markdown and HTML files".into();
            cx.notify();
            return;
        }
        let source = self.layout.focused;
        if let Some(pane) = self.layout.pane_mut(source) {
            pane.preview = false;
        }
        let preview = self.layout.split_focused(Axis::Right);
        if let Some(pane) = self.layout.pane_mut(preview) {
            pane.preview = true;
            pane.active = Some(path);
        }
        self.layout.focus(source);
        self.sync_active_from_layout();
        self.save_layout();
        cx.notify();
    }

    fn pane_gutter(&self, pane: u64) -> Rc<RefCell<Option<Bounds<Pixels>>>> {
        self.pane_gutters
            .borrow_mut()
            .entry(pane)
            .or_insert_with(|| Rc::new(RefCell::new(None)))
            .clone()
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

#[derive(Clone, Default)]
struct DebugHover {
    session: Arc<Mutex<Option<Arc<DebugSession>>>>,
    frame: Arc<AtomicI64>,
    stopped: Arc<AtomicBool>,
}

impl DebugHover {
    fn set(&self, session: Option<Arc<DebugSession>>) {
        if let Ok(mut slot) = self.session.lock() {
            *slot = session;
        }
        if self
            .session
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
            .is_none()
        {
            self.set_stopped(false, 0);
        }
    }

    fn session(&self) -> Option<Arc<DebugSession>> {
        self.session.lock().ok().and_then(|slot| slot.clone())
    }

    fn set_stopped(&self, stopped: bool, frame: i64) {
        self.stopped.store(stopped, Ordering::SeqCst);
        self.frame.store(frame, Ordering::SeqCst);
    }
}

struct RoseLsp {
    client: LspClient,
    path: PathBuf,
    debug: DebugHover,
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
        let debug = self.debug.clone();
        cx.background_spawn(async move {
            if debug.stopped.load(Ordering::SeqCst) {
                if let Some(expr) = identifier_at(&source, offset) {
                    if let Some(session) = debug.session() {
                        if session.capabilities().evaluate_for_hovers {
                            let frame = debug.frame.load(Ordering::SeqCst);
                            if let Ok(value) = session.evaluate(&expr, frame, "hover") {
                                return Ok(Some(Hover {
                                    contents: lsp_types::HoverContents::Scalar(
                                        lsp_types::MarkedString::String(format!(
                                            "{expr} = {value}"
                                        )),
                                    ),
                                    range: None,
                                }));
                            }
                        }
                    }
                }
            }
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

fn gutter_slots(state: &EditorState, gutter_top: Option<f32>, line_height: f32) -> Vec<RowSlot> {
    let Some(gutter_top) = gutter_top else {
        return Vec::new();
    };
    let Some(range) = state.visible_row_range() else {
        return Vec::new();
    };
    range
        .filter_map(|line| {
            let bounds = state.row_bounds(line)?;
            Some(gutter::slot_from_row(
                line,
                f32::from(bounds.origin.y),
                f32::from(bounds.size.height),
                gutter_top,
                line_height,
            ))
        })
        .collect()
}

fn editor_menu(
    mut menu: gpui_component::native_menu::NativeMenu,
    editor: &Entity<EditorState>,
    menu_line: &Rc<std::cell::Cell<Option<usize>>>,
    rosegold: bool,
    extension_items: &[(String, String)],
    cx: &App,
) -> gpui_component::native_menu::NativeMenu {
    let state = editor.read(cx);
    if let Some(InputHit {
        area: InputHitArea::Gutter { .. },
        row: Some(row),
        ..
    }) = state.context_menu_hit()
    {
        menu_line.set(Some(row));
        return menu
            .menu("Toggle Breakpoint", Box::new(ToggleBreakpoint))
            .menu("Set Condition", Box::new(SetBreakpointCondition))
            .menu("Clear All Breakpoints", Box::new(ClearBreakpoints));
    }
    let caps = state.context_menu_capabilities();
    let editable = caps.is_editable();
    menu = menu
        .menu_with_disabled(
            "Cut",
            !(editable && caps.is_copyable()),
            Box::new(gpui_component::input::Cut),
        )
        .menu_with_disabled(
            "Copy",
            !caps.is_copyable(),
            Box::new(gpui_component::input::Copy),
        )
        .menu_with_disabled("Paste", !editable, Box::new(gpui_component::input::Paste))
        .menu_with_disabled(
            "Go to Definition",
            !caps.has_definition(),
            Box::new(gpui_component::input::GoToDefinition),
        );
    if rosegold {
        menu = menu
            .separator()
            .menu("Format", Box::new(Format))
            .menu("Run", Box::new(Run))
            .menu("Debug", Box::new(Debug));
    }
    if !extension_items.is_empty() {
        menu = menu.separator();
        for (label, command) in extension_items {
            menu = menu.menu(
                label.clone(),
                Box::new(RunExtensionCommand {
                    command: command.clone(),
                }),
            );
        }
    }
    menu
}

fn tab_menu(
    mut menu: PopupMenu,
    view: Entity<RgideApp>,
    pane: u64,
    ix: usize,
    path: PathBuf,
    extension_items: Vec<(String, String)>,
) -> PopupMenu {
    for (label, command) in extension_items {
        let view = view.clone();
        menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
            view.update(cx, |this, cx| {
                this.run_extension_command(&command, window, cx);
            });
        }));
    }
    menu.item(PopupMenuItem::new("Split Right").on_click({
        let view = view.clone();
        move |_, _, cx| {
            view.update(cx, |this, cx| this.split_editor(Axis::Right, cx));
        }
    }))
    .item(PopupMenuItem::new("Split Down").on_click({
        let view = view.clone();
        move |_, _, cx| {
            view.update(cx, |this, cx| this.split_editor(Axis::Down, cx));
        }
    }))
    .item(PopupMenuItem::new("Preview").on_click({
        let view = view.clone();
        move |_, _, cx| {
            view.update(cx, |this, cx| this.toggle_preview(cx));
        }
    }))
    .item(PopupMenuItem::new("Open Preview to the Side").on_click({
        let view = view.clone();
        move |_, _, cx| {
            view.update(cx, |this, cx| this.preview_to_side(cx));
        }
    }))
    .item(PopupMenuItem::new("Close").on_click({
        let view = view.clone();
        let path = path.clone();
        move |_, _, cx| {
            view.update(cx, |this, cx| {
                this.layout.focus(pane);
                this.close_tab_in_pane(pane, &path, cx);
            });
        }
    }))
    .item(PopupMenuItem::new("Close Others").on_click({
        let view = view.clone();
        move |_, _, cx| {
            view.update(cx, |this, cx| {
                this.layout.focus(pane);
                this.close_other_tabs(ix, cx);
            });
        }
    }))
    .item(PopupMenuItem::new("Close All").on_click({
        let view = view.clone();
        move |_, _, cx| {
            view.update(cx, |this, cx| {
                this.layout.focus(pane);
                this.close_all_tabs(cx);
            });
        }
    }))
    .item(PopupMenuItem::new("Copy Path").on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
    }))
}

fn explorer_menu(
    menu: PopupMenu,
    view: Entity<RgideApp>,
    id: String,
    folder: bool,
    extension_items: Vec<(String, String)>,
) -> PopupMenu {
    let path = PathBuf::from(&id);
    let rg = !folder && file_tree::is_rosegold_file(&path);
    let mut menu = menu
        .item(PopupMenuItem::new("Open").on_click({
            let view = view.clone();
            let path = path.clone();
            move |_, window, cx| {
                view.update(cx, |this, cx| {
                    this.open_explorer_item(path.clone(), window, cx)
                });
            }
        }))
        .item(PopupMenuItem::new("New File").on_click({
            let view = view.clone();
            let path = path.clone();
            move |_, window, cx| {
                view.update(cx, |this, cx| {
                    this.prompt_new_entry(path.clone(), false, window, cx)
                });
            }
        }))
        .item(PopupMenuItem::new("New Folder").on_click({
            let view = view.clone();
            let path = path.clone();
            move |_, window, cx| {
                view.update(cx, |this, cx| {
                    this.prompt_new_entry(path.clone(), true, window, cx)
                });
            }
        }))
        .item(PopupMenuItem::new("Rename").on_click({
            let view = view.clone();
            let path = path.clone();
            move |_, window, cx| {
                view.update(cx, |this, cx| this.prompt_rename(path.clone(), window, cx));
            }
        }))
        .item(PopupMenuItem::new("Delete").on_click({
            let view = view.clone();
            let path = path.clone();
            move |_, window, cx| {
                view.update(cx, |this, cx| this.confirm_delete(path.clone(), window, cx));
            }
        }))
        .item(PopupMenuItem::new("Copy Path").on_click({
            let path = path.clone();
            move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
            }
        }))
        .item(PopupMenuItem::new("Reveal in File Manager").on_click({
            let path = path.clone();
            move |_, _, cx| {
                cx.reveal_path(&path);
            }
        }));
    if rg {
        menu = menu
            .item(PopupMenuItem::new("Run").on_click({
                let view = view.clone();
                let path = path.clone();
                move |_, window, cx| {
                    view.update(cx, |this, cx| {
                        this.open_path(path.clone(), window, cx);
                        this.run_active(cx);
                    });
                }
            }))
            .item(PopupMenuItem::new("Debug").on_click({
                let view = view.clone();
                move |_, window, cx| {
                    view.update(cx, |this, cx| {
                        this.open_path(path.clone(), window, cx);
                        this.start_debug(cx);
                    });
                }
            }));
    }
    for (label, command) in extension_items {
        let view = view.clone();
        menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
            view.update(cx, |this, cx| {
                this.run_extension_command(&command, window, cx);
            });
        }));
    }
    menu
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
    backend: Backend,
    args: &[String],
) -> Result<(TerminalSession, String), String> {
    let wasm_out = runconfig::wasm_output_path(file);
    if backend == Backend::Wasm {
        if let Some(parent) = wasm_out.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let argv = runconfig::backend_args(backend, file, args, &wasm_out);
    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    match TerminalSession::spawn_program(compiler, &refs, Some(cwd)) {
        Ok(session) => {
            let banner = format!("$ {} {}\n", compiler.display(), argv.join(" "));
            Ok((session, banner))
        }
        Err(err) if backend == Backend::Llvm => {
            let output = compiler::native_run_path(file);
            if let Some(parent) = output.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let mut link = compiler::link_command(compiler, file, &output);
            link.current_dir(cwd);
            let linked = link.output().map_err(|link_err| link_err.to_string())?;
            if !linked.status.success() || !output.is_file() {
                return Err(format!(
                    "llvm --run failed to start ({err}) and native link failed"
                ));
            }
            let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
            let session = TerminalSession::spawn_program(&output, &arg_refs, Some(cwd))?;
            let banner = format!(
                "$ {} llvm --run {}\nllvm --run failed to start ({err}). Fell back to a linked binary.\n$ {}\n",
                compiler.display(),
                file.display(),
                output.display()
            );
            Ok((session, banner))
        }
        Err(err) => Err(err),
    }
}

fn parse_hex_color(hex: &str) -> Option<gpui::Hsla> {
    let hex = hex.trim().trim_start_matches('#');
    if hex.len() != 6 {
        return None;
    }
    let value = u32::from_str_radix(hex, 16).ok()?;
    Some(rgb(value).into())
}

fn identifier_at(source: &str, offset: usize) -> Option<String> {
    if source.is_empty() {
        return None;
    }
    let offset = offset.min(source.len());
    let bytes = source.as_bytes();
    let mut start = offset;
    while start > 0 {
        let ch = bytes[start - 1] as char;
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            start -= 1;
        } else {
            break;
        }
    }
    let mut end = offset;
    while end < bytes.len() {
        let ch = bytes[end] as char;
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            end += 1;
        } else {
            break;
        }
    }
    if start == end {
        None
    } else {
        Some(source[start..end].to_string())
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
        let gutters = self.pane_gutters.borrow();
        let gutter_pending = self.layout.panes().iter().any(|pane| {
            gutters
                .get(&pane.id)
                .map(|slot| slot.borrow().is_none())
                .unwrap_or(true)
        });
        drop(gutters);
        if gutter_pending && !self.layout.focused_pane().tabs.is_empty() {
            let view = cx.entity();
            window.on_next_frame(move |_, cx| {
                view.update(cx, |_, cx| cx.notify());
            });
        }

        let compiler_ok = matches!(self.compiler, CompilerLookup::Found(_));
        let toolbar = toolbar::buttons(ToolbarInput {
            compiler_ok,
            terminal_running: self.terminal_running,
            run_starting: self.run_starting,
            debugging: self.debug.is_some(),
        });
        let titles = self.workspace.tab_titles();
        let title = if self.settings_active {
            "RGIDE — Settings".into()
        } else if self.graph_active {
            "RGIDE — Module graph".into()
        } else {
            self.workspace
                .active
                .and_then(|ix| titles.get(ix))
                .map(|tab| format!("RGIDE — {tab}"))
                .unwrap_or_else(|| "RGIDE".into())
        };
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
            .on_action(cx.listener(|this, _: &ToggleBreakpoint, _, cx| {
                if let Some(line) = this.gutter_menu_line.get() {
                    this.gutter_menu_line.set(None);
                    this.toggle_breakpoint_line(line, cx);
                } else {
                    this.toggle_breakpoint_at_cursor(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SetBreakpointCondition, _, cx| {
                let line = this.gutter_menu_line.get().unwrap_or_else(|| {
                    this.active_editor()
                        .map(|editor| editor.read(cx).cursor_position().line as usize)
                        .unwrap_or(0)
                });
                this.gutter_menu_line.set(None);
                this.begin_condition_prompt(line, cx);
            }))
            .on_action(cx.listener(|this, _: &UseInterpreter, _, cx| {
                this.set_backend(Backend::Interpreter, cx)
            }))
            .on_action(cx.listener(|this, _: &UseLlvm, _, cx| this.set_backend(Backend::Llvm, cx)))
            .on_action(cx.listener(|this, _: &UseWasm, _, cx| this.set_backend(Backend::Wasm, cx)))
            .on_action(
                cx.listener(|this, action: &RunExtensionCommand, window, cx| {
                    this.run_extension_command(&action.command, window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &ClearBreakpoints, _, cx| {
                this.breakpoints.clear_all();
                let _ = this.breakpoints.save();
                this.status = "Cleared breakpoints".into();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &CopyTerminal, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(this.terminal_output.clone()));
                this.status = "Copied terminal output".into();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ClearTerminal, _, cx| {
                this.terminal_output.clear();
                this.status = "Terminal cleared".into();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Debug, _, cx| this.start_debug(cx)))
            .on_action(
                cx.listener(|this, _: &SetCompiler, window, cx| this.prompt_compiler(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleExplorer, _, cx| this.toggle_explorer(cx)))
            .on_action(cx.listener(|this, _: &ToggleOutput, _, cx| this.toggle_output(cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                this.open_settings_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &SplitRight, _, cx| {
                this.split_editor(Axis::Right, cx);
            }))
            .on_action(cx.listener(|this, _: &SplitDown, _, cx| {
                this.split_editor(Axis::Down, cx);
            }))
            .on_action(cx.listener(|this, _: &TogglePreview, _, cx| this.toggle_preview(cx)))
            .on_action(cx.listener(|this, _: &PreviewToSide, _, cx| this.preview_to_side(cx)))
            .on_action(|_: &Quit, _, cx| cx.quit())
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<ExplorerResize>, _, cx| {
                    this.resize_explorer_to(event.event.position.x.as_f32(), cx);
                }),
            )
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<SplitResize>, _, cx| {
                    this.resize_split_to(event.event.position, cx);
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
                        .child(self.render_toolbar(toolbar, cx)),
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
                            .child(self.render_activity_bar(cx))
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
            .when(self.condition_prompt.is_some(), |this| {
                this.child(self.render_condition_prompt(cx))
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

    fn refresh_watches(&mut self) {
        let Some(session) = self.debug.clone() else {
            return;
        };
        let frame = self.debug_stack.first().map(|frame| frame.id).unwrap_or(0);
        self.watch_values = self
            .watches
            .iter()
            .map(|expr| {
                let value = session
                    .evaluate(expr, frame, "watch")
                    .unwrap_or_else(|err| err);
                (expr.clone(), value)
            })
            .collect();
    }

    fn add_watch(&mut self, cx: &mut Context<Self>) {
        let expr = self.watch_input.read(cx).value().trim().to_string();
        if expr.is_empty() {
            return;
        }
        if !self.watches.iter().any(|item| item == &expr) {
            self.watches.push(expr);
        }
        if self.debug_stopped {
            self.refresh_watches();
        }
        cx.notify();
    }

    fn evaluate_repl(&mut self, cx: &mut Context<Self>) {
        let expr = self.repl_input.read(cx).value().trim().to_string();
        if expr.is_empty() {
            return;
        }
        let Some(session) = self.debug.clone() else {
            self.repl_result = "Start debugging to evaluate.".into();
            cx.notify();
            return;
        };
        if !self.debug_stopped {
            self.repl_result = "Pause the program to evaluate.".into();
            cx.notify();
            return;
        }
        let frame = self.debug_stack.first().map(|frame| frame.id).unwrap_or(0);
        self.repl_result = match session.evaluate(&expr, frame, "repl") {
            Ok(value) => {
                if let Ok(vars) = session.variables(frame) {
                    self.debug_vars = vars;
                    self.expanded_vars.clear();
                }
                self.refresh_watches();
                value
            }
            Err(err) => err,
        };
        cx.notify();
    }

    fn toggle_variable(&mut self, reference: i64, cx: &mut Context<Self>) {
        if reference <= 0 {
            return;
        }
        if self.expanded_vars.contains_key(&reference) {
            self.expanded_vars.remove(&reference);
        } else if let Some(session) = &self.debug {
            match session.variables_ref(reference) {
                Ok(children) => {
                    self.expanded_vars.insert(reference, children);
                }
                Err(err) => self.status = err,
            }
        }
        cx.notify();
    }

    fn render_activity_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut bar = v_flex()
            .id("activity-bar")
            .w(px(48.))
            .h_full()
            .flex_none()
            .overflow_hidden()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().border)
            .py_1()
            .gap_1()
            .items_center();
        for view in panels::builtin_views() {
            let selected = if *view == ActivityView::Settings {
                self.settings_active
            } else {
                self.activity == *view && !self.settings_active
            };
            let icon = match view {
                ActivityView::Explorer => IconName::Folder,
                ActivityView::SourceControl => IconName::Github,
                ActivityView::Debug => IconName::Inspector,
                ActivityView::Outline => IconName::BookOpen,
                ActivityView::Extensions => IconName::Bot,
                ActivityView::Settings => IconName::Settings,
            };
            bar = bar.child(
                div()
                    .w(px(48.))
                    .flex()
                    .justify_center()
                    .when(selected, |this| {
                        this.border_l_2().border_color(cx.theme().primary)
                    })
                    .child(
                        Button::new(view.id())
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .icon(icon)
                            .tooltip(view.label())
                            .when(selected, |this| this.primary())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if *view == ActivityView::Settings {
                                    this.open_settings_tab(window, cx);
                                    return;
                                }
                                this.activity = *view;
                                this.show_explorer = true;
                                this.settings_active = false;
                                if *view == ActivityView::SourceControl {
                                    this.refresh_git(cx);
                                }
                                if *view == ActivityView::Outline {
                                    this.reload_project_views();
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        bar
    }

    fn render_side_panel(
        &self,
        title: &str,
        body: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        v_flex()
            .w(px(self.explorer_width))
            .h_full()
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .child(div().px_2().py_1().text_xs().child(title.to_string()))
            .child(div().flex_1().overflow_hidden().child(body))
            .into_any_element()
    }

    fn render_outline(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let text = self
            .workspace
            .active_tab()
            .map(|tab| tab.current_text.clone())
            .unwrap_or_default();
        let path = self.workspace.active_tab().map(|tab| tab.path.clone());
        let items = outline::outline(&text);
        let colors = mod_blocks::assigned_colors(&mod_blocks::module_names(&text), &self.settings);
        let mut list = v_flex()
            .id("outline-list")
            .gap_1()
            .px_2()
            .overflow_y_scroll();
        if items.is_empty() {
            list = list.child(
                div()
                    .text_xs()
                    .child("No modules or functions in this file."),
            );
        }
        for (ix, item) in items.into_iter().enumerate() {
            let line = item.line as u32;
            let target = path.clone();
            let color = if item.kind == OutlineKind::Module {
                colors.get(&item.name).cloned().unwrap_or_default()
            } else {
                String::new()
            };
            let label = match item.kind {
                OutlineKind::Module => format!("mod {}", item.name),
                OutlineKind::Function => format!("fn {}", item.name),
            };
            let mut row = div()
                .id(("outline", ix))
                .pl(px(16.0 * item.depth as f32))
                .py_1()
                .cursor_pointer()
                .rounded(cx.theme().radius)
                .hover(|this| this.bg(cx.theme().muted))
                .child(label);
            if let Some(hex) = parse_hex_color(&color) {
                row = row.text_color(hex);
            }
            list = list.child(row.on_click(cx.listener(move |this, _, window, cx| {
                if let Some(path) = target.clone() {
                    this.jump_to(path, line, 0, window, cx);
                }
            })));
        }
        v_flex().size_full().child(list.flex_1()).child(
            div().px_2().py_1().child(
                Button::new("open-module-graph")
                    .ghost()
                    .cursor_pointer()
                    .small()
                    .icon(IconName::Network)
                    .label("Module graph")
                    .tooltip("Open the module graph")
                    .on_click(cx.listener(|this, _, _, cx| this.open_module_graph(cx))),
            ),
        )
    }

    fn reload_extensions(&mut self, cx: &mut Context<Self>) {
        self.extensions = ExtensionCatalog::reload();
        crate::ext::language::register_languages(&self.extensions.languages());
        cx.notify();
    }

    fn prompt_install_extension(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Install extension folder".into()),
        });
        let view = cx.entity();
        cx.spawn_in(window, async move |_, window| {
            let path = rx.await.ok()?.ok()??.into_iter().next()?;
            window
                .update(|_window, cx| {
                    view.update(cx, |this, cx| {
                        match crate::ext::install::install_from(&path) {
                            Ok(manifest) => {
                                this.status = format!("Installed {}", manifest.name);
                                this.reload_extensions(cx);
                            }
                            Err(err) => {
                                this.status = err;
                                cx.notify();
                            }
                        }
                    });
                })
                .ok()
        })
        .detach();
    }

    fn run_extension_command(
        &mut self,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.workspace.active_tab() else {
            self.status = "Open a file before running an extension command".into();
            cx.notify();
            return;
        };
        let document = tab.current_text.clone();
        let path = tab.path.display().to_string();
        match self.extensions.run_command(command, &document, &path) {
            Ok((edited, status)) => {
                if let Some(text) = edited {
                    if let Some(editor) = self.active_editor() {
                        editor.update(cx, |state, cx| {
                            state.set_value(text.clone(), window, cx);
                        });
                    }
                    if let Some(tab) = self.workspace.active_tab_mut() {
                        tab.current_text = text;
                    }
                }
                if let Some(status) = status {
                    self.status = status;
                } else {
                    self.status = format!("Ran {command}");
                }
            }
            Err(err) => self.status = err,
        }
        cx.notify();
    }

    fn render_extensions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = v_flex().p_2().gap_2().child(
            Button::new("install-extension")
                .ghost()
                .cursor_pointer()
                .small()
                .label("Install from folder")
                .tooltip("Install an extension folder that contains rgide-extension.toml")
                .on_click(
                    cx.listener(|this, _, window, cx| this.prompt_install_extension(window, cx)),
                ),
        );
        if self.extensions.extensions.is_empty() {
            body = body.child(div().text_xs().child("No extensions installed."));
        }
        for (ix, extension) in self.extensions.extensions.iter().enumerate() {
            let id = extension.manifest.id.clone();
            let enabled = extension.enabled;
            let mut row = v_flex()
                .gap_1()
                .child(div().text_sm().child(format!(
                    "{} {}",
                    extension.manifest.name, extension.manifest.version
                )))
                .child(div().text_xs().child(extension.manifest.id.clone()));
            if !extension.manifest.description.is_empty() {
                row = row.child(
                    div()
                        .text_xs()
                        .child(extension.manifest.description.clone()),
                );
            }
            if let Some(error) = &extension.error {
                row = row.child(div().text_xs().child(error.clone()));
            } else if extension.enabled {
                row = row.child(
                    div()
                        .text_xs()
                        .child(crate::ext::registrations_summary(&extension.registrations)),
                );
            } else {
                row = row.child(div().text_xs().child("Disabled"));
            }
            let enable_id = id.clone();
            let remove_id = id.clone();
            row = row.child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new(("ext-enable", ix))
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .label(if enabled { "Disable" } else { "Enable" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Err(err) =
                                    crate::ext::install::set_enabled(&enable_id, !enabled)
                                {
                                    this.status = err;
                                    cx.notify();
                                    return;
                                }
                                this.reload_extensions(cx);
                            })),
                    )
                    .child(
                        Button::new(("ext-remove", ix))
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .label("Remove")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Err(err) = crate::ext::install::remove(&remove_id) {
                                    this.status = err;
                                    cx.notify();
                                    return;
                                }
                                this.status = format!("Removed {remove_id}");
                                this.reload_extensions(cx);
                            })),
                    ),
            );
            body = body.child(row);
        }
        body
    }

    fn render_toolbar(
        &self,
        toolbar: toolbar::ToolbarButtons,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        h_flex()
            .id("toolbar")
            .gap_1()
            // The title bar marks its whole content as a Windows drag caption.
            // Without this, caption hit-testing swallows the button clicks.
            .occlude()
            .child(
                Button::new("menu")
                    .ghost()
                    .cursor_pointer()
                    .small()
                    .icon(IconName::Menu)
                    .tooltip("Menu")
                    .dropdown_menu(|menu: PopupMenu, _, _| {
                        menu.menu_with_icon("New File", IconName::Plus, Box::new(NewFile))
                            .menu_with_icon("Save All", IconName::Check, Box::new(SaveAll))
                            .separator()
                            .menu_with_icon(
                                "Split Right",
                                IconName::PanelRight,
                                Box::new(SplitRight),
                            )
                            .menu_with_icon(
                                "Split Down",
                                IconName::PanelBottom,
                                Box::new(SplitDown),
                            )
                            .menu("Preview", Box::new(TogglePreview))
                            .menu("Open Preview to the Side", Box::new(PreviewToSide))
                            .separator()
                            .menu_with_icon("Settings", IconName::Settings, Box::new(OpenSettings))
                    }),
            )
            .child(
                Button::new("open-folder")
                    .ghost()
                    .cursor_pointer()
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
                    .cursor_pointer()
                    .small()
                    .icon(IconName::File)
                    .tooltip("Open File")
                    .on_click(cx.listener(|this, _, window, cx| this.prompt_open_file(window, cx))),
            )
            .child(
                Button::new("save")
                    .ghost()
                    .cursor_pointer()
                    .small()
                    .icon(IconName::Check)
                    .tooltip("Save")
                    .on_click(cx.listener(|this, _, _, cx| this.save_active(cx))),
            )
            .child(
                Button::new("split-right")
                    .ghost()
                    .cursor_pointer()
                    .small()
                    .label("Split Right")
                    .tooltip("Split the editor right")
                    .on_click(cx.listener(|this, _, _, cx| this.split_editor(Axis::Right, cx))),
            )
            .child(
                Button::new("split-down")
                    .ghost()
                    .cursor_pointer()
                    .small()
                    .label("Split Down")
                    .tooltip("Split the editor down")
                    .on_click(cx.listener(|this, _, _, cx| this.split_editor(Axis::Down, cx))),
            )
            .child(
                Button::new("format")
                    .ghost()
                    .cursor_pointer()
                    .small()
                    .label("Format")
                    .disabled(!toolbar.format)
                    .on_click(cx.listener(|this, _, window, cx| this.format_active(window, cx))),
            )
            .child(
                Button::new("run")
                    .primary()
                    .cursor_pointer()
                    .small()
                    .icon(IconName::Play)
                    .tooltip("Run")
                    .disabled(!toolbar.run)
                    .on_click(cx.listener(|this, _, _, cx| this.run_active(cx))),
            )
            .child(
                Button::new("run-backend")
                    .ghost()
                    .cursor_pointer()
                    .small()
                    .dropdown_caret(true)
                    .label(
                        self.run_configs
                            .active_config()
                            .map(|config| config.backend.label())
                            .unwrap_or("Interpreter"),
                    )
                    .tooltip("Choose interpreter, LLVM, or Wasm")
                    .dropdown_menu(Self::backend_menu),
            )
            .children(
                self.extensions
                    .toolbar_buttons()
                    .into_iter()
                    .map(|(id, label, command)| {
                        Button::new(SharedString::from(format!("ext-btn-{id}")))
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .label(label)
                            .tooltip("Extension command")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.run_extension_command(&command, window, cx)
                            }))
                    }),
            )
            .child(
                Button::new("debug")
                    .ghost()
                    .cursor_pointer()
                    .small()
                    .label("Debug")
                    .tooltip("Start debugging")
                    .disabled(!toolbar.debug)
                    .on_click(cx.listener(|this, _, _, cx| this.start_debug(cx))),
            )
            .when(self.debug.is_some(), |this| {
                this.child(
                    Button::new("debug-continue")
                        .ghost()
                        .cursor_pointer()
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
                        .cursor_pointer()
                        .small()
                        .label("Pause")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.debug_command(DebugCommand::Pause, cx)
                        })),
                )
                .child(
                    Button::new("debug-step")
                        .ghost()
                        .cursor_pointer()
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
                        .cursor_pointer()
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
                        .cursor_pointer()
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
                    .cursor_pointer()
                    .small()
                    .icon(IconName::Square)
                    .tooltip("Stop")
                    .disabled(!toolbar.stop)
                    .on_click(cx.listener(|this, _, _, cx| this.stop_run(cx))),
            )
            .child(
                Button::new("toggle-explorer")
                    .ghost()
                    .cursor_pointer()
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
                    .cursor_pointer()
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
                    .cursor_pointer()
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

    fn render_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        match self.activity {
            ActivityView::Explorer => self.render_explorer_panel(cx).into_any_element(),
            ActivityView::SourceControl => {
                let body = self.render_git(cx).into_any_element();
                self.render_side_panel("Source Control", body, cx)
            }
            ActivityView::Debug => {
                let body = self.render_debug(cx).into_any_element();
                self.render_side_panel("Debug", body, cx)
            }
            ActivityView::Outline => {
                let body = self.render_outline(cx).into_any_element();
                self.render_side_panel("Outline", body, cx)
            }
            ActivityView::Extensions => {
                let body = self.render_extensions(cx).into_any_element();
                self.render_side_panel("Extensions", body, cx)
            }
            ActivityView::Settings => self.render_explorer_panel(cx).into_any_element(),
        }
    }

    fn render_explorer_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let menu_view = view.clone();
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
                                .cursor_pointer()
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
                .h_full()
                .context_menu({
                    let view = menu_view.clone();
                    move |_, entry, menu, _, cx| {
                        let items = view
                            .read(cx)
                            .extensions
                            .menu_items(rgide_ext_api::MenuTarget::Explorer);
                        explorer_menu(
                            menu,
                            view.clone(),
                            entry.item().id.to_string(),
                            entry.is_folder(),
                            items,
                        )
                    }
                }),
            )
    }

    fn render_center(&self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.settings_active || self.graph_active {
            return v_flex()
                .size_full()
                .child(self.render_pane_tabs(self.layout.focused, cx))
                .child(self.render_editor(cx))
                .into_any_element();
        }
        self.render_layout(&self.layout.root, cx)
    }

    fn render_layout(&self, node: &Node, cx: &mut Context<Self>) -> AnyElement {
        match node {
            Node::Pane(pane) => self.render_pane(pane.id, cx),
            Node::Split {
                id,
                axis,
                ratio,
                first,
                second,
            } => {
                let split = *id;
                let axis = *axis;
                let ratio = *ratio;
                let first = self.render_layout(first, cx);
                let second = self.render_layout(second, cx);
                let divider = div()
                    .id(("split-divider", split))
                    .flex_none()
                    .bg(cx.theme().border)
                    .hover(|this| this.bg(cx.theme().primary))
                    .when(axis == Axis::Right, |this| {
                        this.w(px(5.)).h_full().cursor_col_resize()
                    })
                    .when(axis == Axis::Down, |this| {
                        this.h(px(5.)).w_full().cursor_row_resize()
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, _| {
                            let start = match axis {
                                Axis::Right => event.position.x.as_f32(),
                                Axis::Down => event.position.y.as_f32(),
                            };
                            this.split_drag = Some((split, axis, start, ratio));
                        }),
                    )
                    .on_drag(SplitResize, |_, _, _, cx| cx.new(|_| SplitResize));
                if axis == Axis::Right {
                    h_flex()
                        .size_full()
                        .child(div().h_full().w(relative(ratio)).child(first))
                        .child(divider)
                        .child(div().h_full().flex_1().child(second))
                        .into_any_element()
                } else {
                    v_flex()
                        .size_full()
                        .child(div().w_full().h(relative(ratio)).child(first))
                        .child(divider)
                        .child(div().w_full().flex_1().child(second))
                        .into_any_element()
                }
            }
        }
    }

    fn render_pane(&self, pane_id: u64, cx: &mut Context<Self>) -> AnyElement {
        let focused = self.layout.focused == pane_id;
        v_flex()
            .size_full()
            .border_1()
            .border_color(if focused {
                cx.theme().primary
            } else {
                cx.theme().border
            })
            .child(self.render_pane_tabs(pane_id, cx))
            .child(self.render_preview_bar(pane_id, cx))
            .child(self.render_pane_body(pane_id, cx))
            .into_any_element()
    }

    fn render_preview_bar(&self, pane_id: u64, cx: &mut Context<Self>) -> AnyElement {
        let pane_active = self
            .layout
            .pane(pane_id)
            .and_then(|pane| pane.active.clone());
        if !pane_active
            .as_deref()
            .is_some_and(languages::is_preview_file)
        {
            return div().into_any_element();
        }
        let preview_on = self
            .layout
            .pane(pane_id)
            .map(|pane| pane.preview)
            .unwrap_or(false);
        let mut row = h_flex()
            .w_full()
            .px_2()
            .py_1()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Button::new(("preview-toggle", pane_id))
                    .ghost()
                    .cursor_pointer()
                    .small()
                    .label(if preview_on { "Source" } else { "Preview" })
                    .tooltip("Toggle preview")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.layout.focus(pane_id);
                        this.toggle_preview(cx);
                    })),
            )
            .child(
                Button::new(("preview-side", pane_id))
                    .ghost()
                    .cursor_pointer()
                    .small()
                    .label("Preview to Side")
                    .tooltip("Open preview to the side")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.layout.focus(pane_id);
                        this.preview_to_side(cx);
                    })),
            );
        if pane_active.as_deref().is_some_and(languages::is_html_file) {
            row = row.child(
                Button::new(("open-browser", pane_id))
                    .ghost()
                    .cursor_pointer()
                    .small()
                    .label("Open in browser")
                    .on_click(cx.listener({
                        let path = pane_active.clone();
                        move |this, _, _, cx| {
                            if let Some(path) = &path {
                                match preview::open_in_browser(path) {
                                    Ok(()) => this.status = "Opened in browser".into(),
                                    Err(err) => this.status = err,
                                }
                                cx.notify();
                            }
                        }
                    })),
            );
        }
        row.into_any_element()
    }

    fn render_pane_tabs(&self, pane_id: u64, cx: &mut Context<Self>) -> impl IntoElement {
        let mut row = h_flex()
            .id(("pane-tabs", pane_id))
            .w_full()
            .h(px(32.))
            .bg(cx.theme().tab_bar)
            .border_b_1()
            .border_color(cx.theme().border)
            .overflow_x_hidden()
            .on_drop(cx.listener(move |this, drag: &TabDrag, _, cx| {
                this.layout.move_tab(drag.pane, &drag.path, pane_id);
                this.sync_active_from_layout();
                this.save_layout();
                cx.notify();
            }));
        let titles = self.workspace.tab_titles();
        let pane_tabs = self
            .layout
            .pane(pane_id)
            .map(|pane| pane.tabs.clone())
            .unwrap_or_default();
        let pane_active = self
            .layout
            .pane(pane_id)
            .and_then(|pane| pane.active.clone());
        for path in pane_tabs {
            let Some(ix) = self.tab_index(&path) else {
                continue;
            };
            let tab = &self.workspace.tabs[ix];
            let active = !self.graph_active
                && !self.settings_active
                && self.layout.focused == pane_id
                && pane_active.as_ref() == Some(&path);
            let title = titles.get(ix).cloned().unwrap_or_else(|| tab.title());
            let drag_title = title.clone();
            let drag_path = path.clone();
            row = row.child(
                h_flex()
                    .id(("tab", pane_id.wrapping_mul(10_000).wrapping_add(ix as u64)))
                    .px_2()
                    .h_full()
                    .gap_1()
                    .items_center()
                    .cursor_pointer()
                    .when(active, |this| this.bg(cx.theme().tab_active))
                    .when(!active, |this| {
                        this.hover(|this| this.bg(cx.theme().accent))
                    })
                    .active(|this| this.opacity(0.8))
                    .child(div().text_sm().child(title))
                    .child(
                        Button::new((
                            "close",
                            pane_id.wrapping_mul(10_000).wrapping_add(ix as u64),
                        ))
                        .ghost()
                        .cursor_pointer()
                        .small()
                        .compact()
                        .icon(IconName::Close)
                        .tooltip("Close tab")
                        .on_click(cx.listener({
                            let path = path.clone();
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_tab_in_pane(pane_id, &path, cx);
                            }
                        })),
                    )
                    .on_click(cx.listener({
                        let path = path.clone();
                        move |this, _, _, cx| {
                            this.layout.activate(pane_id, &path);
                            this.sync_active_from_layout();
                            this.graph_active = false;
                            this.settings_active = false;
                            cx.notify();
                        }
                    }))
                    .on_drag(
                        TabDrag {
                            pane: pane_id,
                            path: drag_path,
                            title: drag_title,
                        },
                        |drag, _, _, cx| {
                            cx.new(|_| TabDragPreview {
                                title: drag.title.clone(),
                            })
                        },
                    )
                    .context_menu({
                        let view = cx.entity();
                        let path = path.clone();
                        move |menu, _, cx| {
                            let items = view
                                .read(cx)
                                .extensions
                                .menu_items(rgide_ext_api::MenuTarget::Tab);
                            tab_menu(menu, view.clone(), pane_id, ix, path.clone(), items)
                        }
                    }),
            );
        }
        if self.graph_tab {
            row = row.child(
                h_flex()
                    .id("tab-module-graph")
                    .px_2()
                    .h_full()
                    .gap_1()
                    .items_center()
                    .cursor_pointer()
                    .when(self.graph_active, |this| this.bg(cx.theme().tab_active))
                    .when(!self.graph_active, |this| {
                        this.hover(|this| this.bg(cx.theme().accent))
                    })
                    .child(div().text_sm().child("Module graph"))
                    .child(
                        Button::new("close-module-graph")
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .compact()
                            .icon(IconName::Close)
                            .tooltip("Close module graph")
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.graph_tab = false;
                                this.graph_active = false;
                                cx.notify();
                            })),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.graph_active = true;
                        this.settings_active = false;
                        cx.notify();
                    })),
            );
        }
        if self.settings_tab {
            row = row.child(
                h_flex()
                    .id("tab-settings")
                    .px_2()
                    .h_full()
                    .gap_1()
                    .items_center()
                    .cursor_pointer()
                    .when(self.settings_active, |this| this.bg(cx.theme().tab_active))
                    .when(!self.settings_active, |this| {
                        this.hover(|this| this.bg(cx.theme().accent))
                    })
                    .child(div().text_sm().child("Settings"))
                    .child(
                        Button::new("close-settings")
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .compact()
                            .icon(IconName::Close)
                            .tooltip("Close settings")
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.settings_tab = false;
                                this.settings_active = false;
                                cx.notify();
                            })),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings_active = true;
                        this.graph_active = false;
                        cx.notify();
                    })),
            );
        }
        row
    }

    fn render_pane_body(&self, pane_id: u64, cx: &mut Context<Self>) -> AnyElement {
        let Some(pane) = self.layout.pane(pane_id) else {
            return div().into_any_element();
        };
        let Some(path) = pane.active.clone() else {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(cx.theme().muted_foreground)
                .child("Open a folder or a .rg file")
                .into_any_element();
        };
        if pane.preview && languages::is_preview_file(&path) {
            return self.render_preview(pane_id, &path, cx);
        }
        self.render_file_editor(pane_id, &path, cx)
    }

    fn render_preview(&self, pane_id: u64, path: &Path, cx: &mut Context<Self>) -> AnyElement {
        let text = self
            .tab_index(path)
            .and_then(|ix| self.workspace.tabs.get(ix))
            .map(|tab| tab.current_text.clone())
            .unwrap_or_default();
        let document = path.to_path_buf();
        let view = if languages::is_html_file(path) {
            gpui_component::text::TextView::html(("html-preview", pane_id), text)
        } else {
            gpui_component::text::TextView::markdown(("md-preview", pane_id), text).image_source(
                move |uri| {
                    let resolved = preview::resolve_relative(&document, uri.as_ref());
                    gpui::ImageSource::from(resolved)
                },
            )
        };
        div()
            .id(("preview", pane_id))
            .size_full()
            .overflow_y_scroll()
            .p_3()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.layout.focus(pane_id);
                    this.sync_active_from_layout();
                    cx.notify();
                }),
            )
            .child(view)
            .into_any_element()
    }

    fn render_module_graph(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (nodes, edges) = modgraph::layout_graph(&self.module_graph);
        let edge_paint = edges.clone();
        let mut canvas_area = div()
            .id("module-graph")
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(cx.theme().background)
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        for edge in &edge_paint {
                            let start = bounds.origin + point(px(edge.x1), px(edge.y1));
                            let end = bounds.origin + point(px(edge.x2), px(edge.y2));
                            let mut builder = PathBuilder::stroke(px(1.5));
                            builder.move_to(start);
                            builder.line_to(end);
                            if let Ok(path) = builder.build() {
                                window.paint_path(path, rgb(0x94a3b8));
                            }
                            let mut arrow = PathBuilder::fill();
                            arrow.move_to(end);
                            arrow.line_to(point(end.x - px(8.), end.y - px(4.)));
                            arrow.line_to(point(end.x - px(8.), end.y + px(4.)));
                            arrow.line_to(end);
                            if let Ok(path) = arrow.build() {
                                window.paint_path(path, rgb(0x94a3b8));
                            }
                        }
                    },
                )
                .absolute()
                .size_full(),
            );
        if nodes.is_empty() {
            canvas_area = canvas_area.child(
                div()
                    .p_4()
                    .text_sm()
                    .child("Open a folder to graph module imports."),
            );
        }
        for (ix, node) in nodes.into_iter().enumerate() {
            let path = node.path.clone();
            canvas_area = canvas_area.child(
                div()
                    .id(("graph-node", ix))
                    .absolute()
                    .left(px(node.x))
                    .top(px(node.y))
                    .w(px(GRAPH_NODE_WIDTH))
                    .h(px(GRAPH_NODE_HEIGHT))
                    .px_2()
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .rounded(cx.theme().radius)
                    .bg(cx.theme().sidebar)
                    .border_1()
                    .border_color(cx.theme().border)
                    .hover(|this| this.bg(cx.theme().accent))
                    .child(div().text_sm().child(node.id))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_path(path.clone(), window, cx);
                    })),
            );
        }
        canvas_area
    }

    fn render_editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.settings_active {
            return self.render_settings_tab(cx).into_any_element();
        }
        if self.graph_active {
            return self.render_module_graph(cx).into_any_element();
        }
        div().into_any_element()
    }

    fn render_file_editor(&self, pane_id: u64, path: &Path, cx: &mut Context<Self>) -> AnyElement {
        let Some(ix) = self.tab_index(path) else {
            return div().into_any_element();
        };
        let Some(editor) = self.editors.get(ix).cloned() else {
            return div().into_any_element();
        };
        let menu_editor = editor.clone();
        let menu_line = self.gutter_menu_line.clone();
        let rosegold = file_tree::is_rosegold_file(path);
        let extension_items = self
            .extensions
            .menu_items(rgide_ext_api::MenuTarget::Editor);
        div()
            .relative()
            .size_full()
            .child(
                h_flex()
                    .size_full()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.layout.focus(pane_id);
                            this.sync_active_from_layout();
                            cx.notify();
                        }),
                    )
                    .child(self.render_gutter(pane_id, path, cx))
                    .child(
                        div().flex_1().h_full().child(
                            Editor::new(&editor)
                                .bordered(false)
                                .p_0()
                                .h_full()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_size(cx.theme().mono_font_size)
                                .context_menu(move |menu, _, cx| {
                                    editor_menu(
                                        menu,
                                        &menu_editor,
                                        &menu_line,
                                        rosegold,
                                        &extension_items,
                                        cx,
                                    )
                                }),
                        ),
                    ),
            )
            .child(self.drop_edge(pane_id, "drop-left", Axis::Right, true, cx))
            .child(self.drop_edge(pane_id, "drop-right", Axis::Right, false, cx))
            .child(self.drop_edge(pane_id, "drop-top", Axis::Down, true, cx))
            .child(self.drop_edge(pane_id, "drop-bottom", Axis::Down, false, cx))
            .into_any_element()
    }

    fn drop_edge(
        &self,
        pane_id: u64,
        id: &'static str,
        axis: Axis,
        before: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id((id, pane_id))
            .absolute()
            .when(id == "drop-left", |this| {
                this.left_0().top_0().bottom_0().w(px(18.))
            })
            .when(id == "drop-right", |this| {
                this.right_0().top_0().bottom_0().w(px(18.))
            })
            .when(id == "drop-top", |this| {
                this.top_0().left_0().right_0().h(px(18.))
            })
            .when(id == "drop-bottom", |this| {
                this.bottom_0().left_0().right_0().h(px(18.))
            })
            .on_drop(cx.listener(move |this, drag: &TabDrag, _, cx| {
                this.layout
                    .drop_on_edge(drag.pane, &drag.path, pane_id, axis, before);
                this.sync_active_from_layout();
                this.save_layout();
                cx.notify();
            }))
    }

    fn render_gutter(&self, pane_id: u64, path: &Path, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(ix) = self.tab_index(path) else {
            return div().into_any_element();
        };
        let Some(editor) = self.editors.get(ix).cloned() else {
            return div().into_any_element();
        };
        let Some(tab) = self.workspace.tabs.get(ix) else {
            return div().into_any_element();
        };
        let state = editor.read(cx);
        let line_height = state.line_height().unwrap_or(px(0.));
        let text = tab.current_text.clone();
        let path = tab.path.clone();
        let rosegold = file_tree::is_rosegold_file(&path);
        let mains = if rosegold {
            hints::main_lines(&text)
        } else {
            Vec::new()
        };
        let breaks = self.breakpoints.lines(&path);
        let diagnostics = if rosegold {
            self.lsp
                .as_ref()
                .map(|lsp| lsp.diagnostics_for(&path_to_uri(&path)))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let gutter_slot = self.pane_gutter(pane_id);
        let gutter_top = gutter_slot
            .borrow()
            .map(|bounds| f32::from(bounds.origin.y));
        let slots = gutter_slots(state, gutter_top, f32::from(line_height));
        let bounds_slot = gutter_slot;
        let menu_line = self.gutter_menu_line.clone();
        let mut column = div()
            .id(("debug-gutter", pane_id))
            .w(px(28.))
            .h_full()
            .overflow_hidden()
            .bg(cx.theme().background)
            .relative()
            .child(
                canvas(
                    move |bounds, _, _| {
                        *bounds_slot.borrow_mut() = Some(bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            );
        for slot in slots {
            let line = slot.line;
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
            } else if is_break || mark == "!" {
                rgb(0xef4444)
            } else {
                rgb(0xf59e0b)
            };
            let menu_line = menu_line.clone();
            column = column.child(
                div()
                    .id((
                        "gutter-line",
                        pane_id.wrapping_mul(100_000).wrapping_add(line as u64),
                    ))
                    .absolute()
                    .top(px(slot.top))
                    .left_0()
                    .w_full()
                    .h(px(slot.height))
                    .child(
                        div()
                            .h(px(slot.mark_height))
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(mark),
                    )
                    .flex()
                    .items_start()
                    .cursor_pointer()
                    .hover(|this| this.bg(cx.theme().accent))
                    .active(|this| this.opacity(0.7))
                    .text_color(color)
                    .text_xs()
                    .on_click(cx.listener({
                        let path = path.to_path_buf();
                        move |this, _, _, cx| {
                            this.layout.activate(pane_id, &path);
                            this.sync_active_from_layout();
                            if is_main {
                                this.run_active(cx);
                            } else {
                                this.toggle_breakpoint_line(line, cx);
                            }
                        }
                    }))
                    .context_menu(move |menu, _, _| {
                        menu_line.set(Some(line));
                        menu.menu("Toggle Breakpoint", Box::new(ToggleBreakpoint))
                            .menu("Set Condition", Box::new(SetBreakpointCondition))
                            .menu("Clear All Breakpoints", Box::new(ClearBreakpoints))
                    }),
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
                            .cursor_pointer()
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
                        Button::new("tab-debug")
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .icon(IconName::Inspector)
                            .label("Debug")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.bottom_tab = BottomTab::Debug;
                                cx.notify();
                            })),
                    ),
            )
            .child(match self.bottom_tab {
                BottomTab::Terminal => self.render_terminal(cx).into_any_element(),
                BottomTab::Debug => self.render_debug_console(cx).into_any_element(),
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
                    .context_menu(|menu, _, _| {
                        menu.menu("Copy", Box::new(CopyTerminal))
                            .menu("Clear", Box::new(ClearTerminal))
                    })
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
        for (ix, var) in self.debug_vars.iter().enumerate() {
            vars = vars.child(self.render_variable(ix, var, 0, cx));
        }
        let mut watches = v_flex().gap_1().child(div().text_xs().child("Watch"));
        for (expr, value) in &self.watch_values {
            watches = watches.child(div().text_sm().child(format!("{expr} = {value}")));
        }
        watches = watches.child(
            h_flex()
                .gap_1()
                .child(div().flex_1().child(Input::new(&self.watch_input).small()))
                .child(
                    Button::new("add-watch")
                        .ghost()
                        .cursor_pointer()
                        .small()
                        .label("Add")
                        .on_click(cx.listener(|this, _, _, cx| this.add_watch(cx))),
                ),
        );
        let mut breaks = v_flex().gap_1().child(div().text_xs().child("Breakpoints"));
        let mut ix = 0usize;
        for (file, lines) in &self.breakpoints.files {
            for line in lines {
                let path = PathBuf::from(file);
                let enabled = self.breakpoints.enabled(&path, *line);
                let condition = self.breakpoints.condition(&path, *line).unwrap_or_default();
                let name = self.breakpoint_label(&path);
                let line_no = *line;
                let toggle_path = path.clone();
                let remove_path = path.clone();
                breaks = breaks.child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new(("bp-enable", ix))
                                .ghost()
                                .cursor_pointer()
                                .small()
                                .label(if enabled { "On" } else { "Off" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.breakpoints
                                        .set_enabled(&toggle_path, line_no, !enabled);
                                    let _ = this.breakpoints.save();
                                    cx.notify();
                                })),
                        )
                        .child(div().text_xs().child(format!(
                            "{name}:{}{}",
                            line_no + 1,
                            if condition.is_empty() {
                                String::new()
                            } else {
                                format!(" if {condition}")
                            }
                        )))
                        .child(
                            Button::new(("bp-remove", ix))
                                .ghost()
                                .cursor_pointer()
                                .small()
                                .label("Remove")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.breakpoints.remove(&remove_path, line_no);
                                    let _ = this.breakpoints.save();
                                    cx.notify();
                                })),
                        ),
                );
                ix += 1;
            }
        }
        let caps = if self.debug.is_none() {
            "Start debugging to inspect the program."
        } else if self.debug_caps.conditional_breakpoints {
            "Conditional breakpoints are available."
        } else {
            "This compiler pauses on every breakpoint. Conditions are saved for a newer adapter."
        };
        v_flex()
            .id("debug-panel")
            .size_full()
            .px_2()
            .gap_2()
            .overflow_y_scroll()
            .child(div().text_xs().child(caps))
            .child(stack)
            .child(vars)
            .child(watches)
            .child(breaks)
    }

    fn breakpoint_label(&self, path: &Path) -> String {
        if let Some(root) = &self.workspace.root {
            if let Ok(relative) = path.strip_prefix(root) {
                return relative.display().to_string();
            }
        }
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("file")
            .to_string()
    }

    fn render_debug_console(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .flex_1()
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
            .when(!self.repl_result.is_empty(), |this| {
                this.child(
                    div()
                        .px_2()
                        .text_sm()
                        .child(format!("=> {}", self.repl_result)),
                )
            })
            .child(
                h_flex()
                    .px_2()
                    .py_1()
                    .gap_1()
                    .child(div().text_sm().child(if self.debug_waiting_input {
                        ">"
                    } else {
                        "eval"
                    }))
                    .child(div().flex_1().child(if self.debug_waiting_input {
                        Input::new(&self.term_input).small().into_any_element()
                    } else {
                        Input::new(&self.repl_input).small().into_any_element()
                    }))
                    .when(!self.debug_waiting_input, |this| {
                        this.child(
                            Button::new("eval-repl")
                                .ghost()
                                .cursor_pointer()
                                .small()
                                .label("Eval")
                                .disabled(!self.debug_stopped)
                                .on_click(cx.listener(|this, _, _, cx| this.evaluate_repl(cx))),
                        )
                    }),
            )
    }

    fn render_condition_prompt(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let line = self.condition_prompt.unwrap_or(0) + 1;
        div()
            .id("condition-prompt")
            .absolute()
            .top(px(72.))
            .right(px(16.))
            .w(px(320.))
            .p_3()
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .child(
                v_flex()
                    .gap_2()
                    .child(div().text_sm().child(format!("Condition for line {line}")))
                    .child(Input::new(&self.condition_input).small())
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                Button::new("apply-condition")
                                    .primary()
                                    .cursor_pointer()
                                    .small()
                                    .label("Apply")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.apply_condition_prompt(cx)
                                    })),
                            )
                            .child(
                                Button::new("cancel-condition")
                                    .ghost()
                                    .cursor_pointer()
                                    .small()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.condition_prompt = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }

    fn render_variable(
        &self,
        ix: usize,
        var: &Variable,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let reference = var.variables_reference;
        let mut block = v_flex().child(
            div()
                .id(("var", ix + depth * 1000))
                .pl(px(8.0 * depth as f32))
                .cursor_pointer()
                .text_sm()
                .child(format!(
                    "{}{} = {}  {}",
                    if reference > 0 { "▸ " } else { "" },
                    var.name,
                    var.value,
                    var.ty
                ))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_variable(reference, cx))),
        );
        if let Some(children) = self.expanded_vars.get(&reference) {
            for (child_ix, child) in children.iter().enumerate() {
                block = block.child(self.render_variable(child_ix, child, depth + 1, cx));
            }
        }
        block.into_any_element()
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
                                    .cursor_pointer()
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
                                    .cursor_pointer()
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
                                    .cursor_pointer()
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

    fn render_settings_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let names = self.project_modules();
        let assigned = mod_blocks::assigned_colors(&names, &self.settings);
        let compiler_detail = if let Some(error) = &self.compiler_version_error {
            error.clone()
        } else if let CompilerLookup::Found(found) = &self.compiler {
            let version = self
                .compiler_version
                .clone()
                .unwrap_or_else(|| "version unavailable".into());
            format!("{} — {version}", found.path.display())
        } else {
            "RoseGold compiler not found.".into()
        };
        let backend = self
            .run_configs
            .active_config()
            .map(|config| config.backend.label())
            .unwrap_or("Interpreter");

        let mut colors = v_flex().gap_2();
        if names.is_empty() {
            colors = colors.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("No mod blocks in the open project."),
            );
        }
        for (ix, name) in names.into_iter().enumerate() {
            let current = assigned
                .get(&name)
                .cloned()
                .unwrap_or_else(|| mod_blocks::color_for_module(&name, &self.settings));
            let swatch = mod_blocks::rgb_u32(&current).unwrap_or(0xffffff);
            let custom = self.settings.module_colors.contains_key(&name);
            let pick_name = name.clone();
            let reset_name = name.clone();
            let mut row = h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .id(("mod-swatch", ix))
                        .w(px(18.))
                        .h(px(18.))
                        .rounded(px(3.))
                        .bg(rgb(swatch))
                        .border_1()
                        .border_color(cx.theme().border)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.color_target = Some(pick_name.clone());
                            cx.notify();
                        })),
                )
                .child(div().w(px(120.)).text_sm().child(name.clone()))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(current),
                );
            for (p, hex) in DEFAULT_PALETTE.iter().enumerate() {
                let preset_name = name.clone();
                let hex = *hex;
                let preset = mod_blocks::rgb_u32(hex).unwrap_or(0xffffff);
                row = row.child(
                    div()
                        .id(("swatch", ix * 16 + p))
                        .w(px(16.))
                        .h(px(16.))
                        .rounded(px(3.))
                        .bg(rgb(preset))
                        .cursor_pointer()
                        .hover(|this| this.border_1().border_color(cx.theme().primary))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.color_target = Some(preset_name.clone());
                            this.assign_preset(preset_name.clone(), hex, cx);
                        })),
                );
            }
            row = row.child(
                Button::new(("reset-color", ix))
                    .ghost()
                    .cursor_pointer()
                    .small()
                    .label("Reset")
                    .disabled(!custom)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.clear_module_color(&reset_name);
                        this.persist_settings();
                        this.refresh_active_decorations(cx);
                        cx.notify();
                    })),
            );
            colors = colors.child(row);
        }

        div()
            .id("settings-tab")
            .size_full()
            .overflow_y_scroll()
            .bg(cx.theme().background)
            .p_4()
            .child(
                v_flex()
                    .gap_4()
                    .max_w(px(720.))
                    .child(div().text_lg().child("Settings"))
                    .child(settings_section(
                        "Compiler",
                        v_flex()
                            .gap_2()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(div().flex_1().child(Input::new(&self.compiler_input)))
                                    .child(
                                        Button::new("settings-compiler-browse")
                                            .ghost()
                                            .cursor_pointer()
                                            .small()
                                            .label("Browse")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.prompt_compiler(window, cx)
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(if self.compiler_version_error.is_some() {
                                        cx.theme().danger
                                    } else {
                                        cx.theme().muted_foreground
                                    })
                                    .child(compiler_detail),
                            ),
                        cx,
                    ))
                    .child(settings_section(
                        "Editor",
                        Switch::new("settings-hints")
                            .checked(self.settings.show_inlay_hints)
                            .label("Inline hints")
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                if this.settings.show_inlay_hints != *checked {
                                    this.toggle_inlay_hints(cx);
                                }
                            })),
                        cx,
                    ))
                    .child(settings_section(
                        "Run",
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(div().text_sm().child("Default backend"))
                            .child(
                                Button::new("settings-backend")
                                    .ghost()
                                    .cursor_pointer()
                                    .small()
                                    .dropdown_caret(true)
                                    .label(backend)
                                    .dropdown_menu(Self::backend_menu),
                            ),
                        cx,
                    ))
                    .child(settings_section(
                        "Module colors",
                        v_flex()
                            .gap_2()
                            .child(colors)
                            .when(self.color_target.is_some(), |this| {
                                this.child(ColorPicker::new(&self.color_picker))
                            }),
                        cx,
                    ))
                    .child(settings_section(
                        "Extensions",
                        h_flex().child(
                            Button::new("settings-extensions")
                                .ghost()
                                .cursor_pointer()
                                .small()
                                .label("Open Extensions")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.activity = ActivityView::Extensions;
                                    this.show_explorer = true;
                                    this.settings_active = false;
                                    cx.notify();
                                })),
                        ),
                        cx,
                    )),
            )
    }
}

fn settings_section(title: &str, body: impl IntoElement, cx: &App) -> impl IntoElement {
    v_flex()
        .gap_2()
        .child(div().text_sm().child(title.to_string()))
        .child(
            div()
                .p_3()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().sidebar)
                .child(body),
        )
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
