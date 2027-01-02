//! RGIDE main window.

use crate::breakpoints::BreakpointStore;
use crate::commands::builtin_commands;
use crate::compiler::{self, CompilerLookup, fmt_command};
use crate::dap::{
    BreakpointSpec, DebugCapabilities, DebugEvent, DebugSession, LaunchConfig, StackFrame,
    Variable, compiler_supports_dap, missing_adapter_message,
};
use crate::explorer::FolderExpansion;
use crate::ext::ExtensionCatalog;
use crate::file_tree::{self, FsNode};
use crate::fuzzy;
use crate::git::{self, FileStatus, GutterMark, RepoState};
use crate::gutter::{self, RowSlot};
use crate::hints;
use crate::icons::{self, file_icon};
use crate::ignore::Ignore;
use crate::image_view::{self, ImageMeta};
use crate::languages;
use crate::launch::Launch;
use crate::lsp::client::{LspClient, diagnostic_char_range};
use crate::markdown_run::{self, MarkdownBlock};
use crate::mod_blocks::{self, DEFAULT_PALETTE};
use crate::modgraph::{self, GRAPH_NODE_HEIGHT, GRAPH_NODE_WIDTH, ModuleGraph};
use crate::outline::{self, OutlineKind};
use crate::panels::{self, ActivityView};
use crate::panes::{Axis, Layout, Node};
use crate::pos::lsp_to_char_position;
use crate::preview;
use crate::problems::{self, Problem};
use crate::run::run_cwd;
use crate::runconfig::{self, Backend, RunConfigs};
use crate::search::{self, SearchOptions, SearchResults};
use crate::settings::{self, Settings};
use crate::terminal::{TermEvent, TerminalSession};
use crate::text::{read_normalized, write_with_ending};
use crate::toolbar::{self, ToolbarInput};
use crate::uri::{path_to_uri, uri_to_path};
use crate::workspace::Workspace;
use crate::workspace_edit;
use gpui::PromptLevel;
use gpui::prelude::FluentBuilder;
use gpui::*;
use gpui_component::Disableable;
use gpui_component::Selectable;
use gpui_component::button::ButtonGroup;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_component::highlighter::{Diagnostic as EditorDiagnostic, DiagnosticSeverity};
use gpui_component::input::{
    CodeActionProvider, CompletionProvider, DefinitionProvider, Editor, EditorState,
    GutterDecoration, GutterDecorationCollection, HoverProvider, InlayHintProvider, Input,
    InputEvent, InputHit, InputHitArea, InputState, LineDecoration, LineDecorationCollection,
    LineDecorationProvider, Position, RenameProvider, Rope, TabSize,
};
use gpui_component::list::ListItem;
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::status_bar::StatusBar;
use gpui_component::switch::Switch;
use gpui_component::tree::{TreeEvent, TreeItem, TreeState, tree};
use gpui_component::{ActiveTheme, Root, Sizable, TitleBar, h_flex, v_flex};
use gpui_icons::LucideIcon;
use lsp_types::InlayHint;
use lsp_types::{
    CodeAction, CompletionContext, CompletionResponse, Hover, LocationLink, PrepareRenameResponse,
    ShowDocumentParams, TextEdit,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
        PreviewToSide,
        CommandPalette,
        QuickOpen,
        ProjectSearch,
        FindReferences,
        ShowProblems,
        GoToDefinition,
        RenameSymbol,
        QuickFix,
        ShowTests,
        OpenRepl,
        OpenDiff,
        ToggleBlame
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
    Problems,
    References,
    Search,
    Tests,
    Repl,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Overlay {
    None,
    Palette,
    QuickOpen,
}

#[derive(Clone)]
struct RefHit {
    path: PathBuf,
    line: u32,
    character: u32,
    preview: String,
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
            Some(LineDecoration::new(row).with_background(rgb(*hex).opacity(0.22).into()))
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
    applied_diagnostics: HashMap<PathBuf, u64>,
    main_line_cache: RefCell<HashMap<PathBuf, (u64, Vec<hints::RunnableFn>)>>,
    markdown_block_cache: RefCell<Option<(u64, Vec<MarkdownBlock>)>>,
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
    overlay: Overlay,
    palette_input: Entity<InputState>,
    quick_input: Entity<InputState>,
    palette_index: usize,
    quick_index: usize,
    recent_files: Vec<PathBuf>,
    search_query: Entity<InputState>,
    search_replace: Entity<InputState>,
    search_include: Entity<InputState>,
    search_exclude: Entity<InputState>,
    search_regex: bool,
    search_case: bool,
    search_word: bool,
    search_results: SearchResults,
    search_status: String,
    search_gen: u64,
    search_query_text: String,
    search_replace_text: String,
    search_include_text: String,
    search_exclude_text: String,
    references: Vec<RefHit>,
    problems: Vec<(PathBuf, Vec<Problem>)>,
    problem_scan_running: bool,
    quick_fix_lines: HashMap<PathBuf, Vec<usize>>,
    discovered_tests: Vec<crate::testrun::DiscoveredTest>,
    test_report: Option<crate::testrun::TestReport>,
    test_status: String,
    test_supported: bool,
    markdown_supported: bool,
    repl_session: Option<crate::repl::ReplSession>,
    repl_output: String,
    repl_history: Vec<String>,
    repl_history_ix: Option<usize>,
    repl_supported: bool,
    diff_state: Option<Entity<gpui_component::diff::DiffState>>,
    diff_title: String,
    diff_inline: bool,
    blame_text: String,
    recording_binding: Option<String>,
    autosave_gen: u64,
    session_ready: bool,
    session_saved_at: Instant,
    image_tabs: HashMap<PathBuf, ImageTab>,
    svg_as_text: HashSet<PathBuf>,
    image_checked_at: Instant,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone)]
struct ImageTab {
    zoom: Option<f32>,
    pan_x: f32,
    pan_y: f32,
    drag: Option<(f32, f32, f32, f32)>,
    meta: ImageLoad,
    generation: u64,
    viewport: (f32, f32),
    seen_modified: Option<std::time::SystemTime>,
}

#[derive(Clone)]
enum ImageLoad {
    Loading,
    Ready(ImageMeta),
    Failed(String),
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
        let palette_input = cx.new(|cx| InputState::new(window, cx).placeholder("Type a command"));
        let quick_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search files by name"));
        let search_query = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let search_replace = cx.new(|cx| InputState::new(window, cx).placeholder("Replace"));
        let search_include =
            cx.new(|cx| InputState::new(window, cx).placeholder("Include, e.g. *.rg"));
        let search_exclude =
            cx.new(|cx| InputState::new(window, cx).placeholder("Exclude, e.g. target/**"));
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
            applied_diagnostics: HashMap::new(),
            main_line_cache: RefCell::new(HashMap::new()),
            markdown_block_cache: RefCell::new(None),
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
            overlay: Overlay::None,
            palette_input: palette_input.clone(),
            quick_input: quick_input.clone(),
            palette_index: 0,
            quick_index: 0,
            recent_files: Vec::new(),
            search_query: search_query.clone(),
            search_replace: search_replace.clone(),
            search_include: search_include.clone(),
            search_exclude: search_exclude.clone(),
            search_regex: false,
            search_case: false,
            search_word: false,
            search_results: SearchResults::empty(),
            search_status: String::new(),
            search_gen: 0,
            search_query_text: String::new(),
            search_replace_text: String::new(),
            search_include_text: String::new(),
            search_exclude_text: String::new(),
            references: Vec::new(),
            problems: Vec::new(),
            problem_scan_running: false,
            quick_fix_lines: HashMap::new(),
            discovered_tests: Vec::new(),
            test_report: None,
            test_status: String::new(),
            test_supported: false,
            markdown_supported: false,
            repl_session: None,
            repl_output: String::new(),
            repl_history: Vec::new(),
            repl_history_ix: None,
            repl_supported: false,
            diff_state: None,
            diff_title: String::new(),
            diff_inline: false,
            blame_text: String::new(),
            recording_binding: None,
            autosave_gen: 0,
            session_ready: false,
            session_saved_at: Instant::now(),
            image_tabs: HashMap::new(),
            svg_as_text: HashSet::new(),
            image_checked_at: Instant::now(),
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

        let palette_sub = cx.subscribe_in(&palette_input, window, {
            move |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.palette_index = 0;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.confirm_palette(window, cx),
                _ => {}
            }
        });
        app._subscriptions.push(palette_sub);
        let quick_sub = cx.subscribe_in(&quick_input, window, {
            move |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.quick_index = 0;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.confirm_quick_open(window, cx),
                _ => {}
            }
        });
        app._subscriptions.push(quick_sub);
        let search_sub = cx.subscribe_in(&search_query, window, {
            move |this, state, event: &InputEvent, _, cx| {
                this.search_query_text = state.read(cx).text().to_string();
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.run_project_search(cx);
                }
            }
        });
        app._subscriptions.push(search_sub);
        let replace_sub = cx.subscribe_in(&search_replace, window, {
            move |this, state, _: &InputEvent, _, cx| {
                this.search_replace_text = state.read(cx).text().to_string();
            }
        });
        app._subscriptions.push(replace_sub);
        let include_sub = cx.subscribe_in(&search_include, window, {
            move |this, state, _: &InputEvent, _, cx| {
                this.search_include_text = state.read(cx).text().to_string();
            }
        });
        app._subscriptions.push(include_sub);
        let exclude_sub = cx.subscribe_in(&search_exclude, window, {
            move |this, state, _: &InputEvent, _, cx| {
                this.search_exclude_text = state.read(cx).text().to_string();
            }
        });
        app._subscriptions.push(exclude_sub);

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
        app.refresh_compiler_features();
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
                self.refresh_problems(cx);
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
        let caps = lsp.capabilities();
        let provider = Rc::new(RoseLsp {
            client: lsp,
            path: path.clone(),
            debug: self.debug_hover.clone(),
            view: cx.entity().downgrade(),
            hover_cache: Arc::new(Mutex::new(None)),
        });
        let view = cx.entity().downgrade();
        editor.update(cx, |state, cx| {
            let lsp_state = state.lsp_mut();
            lsp_state.completion_provider = Some(provider.clone());
            lsp_state.hover_provider = Some(provider.clone());
            if caps.definition {
                lsp_state.definition_provider = Some(provider.clone());
            }
            if caps.rename {
                lsp_state.rename_provider = Some(provider.clone());
            }
            if caps.code_action {
                lsp_state.code_action_providers = vec![provider];
            }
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
        self.restore_session(window, cx);
        self.discovered_tests = crate::testrun::discover(&folder);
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
        if self.settings.autosave == "focus" {
            self.save_all_quiet(cx);
        }
        let path = absolutize(path);
        if self.opens_as_image(&path) {
            self.open_image_path(path, window, cx);
            return;
        }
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
        self.remember_recent(path.clone());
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
                this.schedule_autosave(cx);
                this.refresh_blame(cx);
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
        if self
            .workspace
            .tabs
            .get(ix)
            .is_some_and(|tab| self.opens_as_image(&tab.path))
        {
            return true;
        }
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
        let fn_name = self.runnable_at_cursor(cx);
        self.run_function(fn_name, cx);
    }

    fn runnable_at_cursor(&self, cx: &App) -> Option<String> {
        let editor = self.active_editor()?;
        let line = editor.read(cx).cursor_position().line as usize;
        let text = self.workspace.active_tab()?.current_text.clone();
        hints::runnable_functions(&text)
            .into_iter()
            .find(|item| item.line == line)
            .map(|item| item.name)
    }

    fn run_function(&mut self, fn_name: Option<String>, cx: &mut Context<Self>) {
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
                    let fn_name = fn_name.clone();
                    async move {
                        start_run_session(
                            &compiler,
                            &path,
                            &cwd,
                            backend,
                            &args,
                            fn_name.as_deref(),
                        )
                    }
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

    fn check_active(&mut self, cx: &mut Context<Self>) {
        let target = self
            .workspace
            .active_tab()
            .map(|tab| tab.path.clone())
            .filter(|path| file_tree::is_rosegold_file(path))
            .or_else(|| self.workspace.root.clone());
        let Some(target) = target else {
            self.status = "Open a folder or a .rg file to check".into();
            cx.notify();
            return;
        };
        if self
            .workspace
            .active_tab()
            .is_some_and(|tab| tab.dirty() && tab.path == target)
        {
            self.save_active(cx);
        }
        self.spawn_compiler_command(&["check".into(), target.to_string_lossy().into_owned()], cx);
    }

    fn mobile_build(&mut self, platform: Option<&str>, cx: &mut Context<Self>) {
        let mut args = vec!["mobile".into(), "build".into()];
        if let Some(flag) = platform {
            args.push(flag.into());
        }
        self.spawn_compiler_command(&args, cx);
    }

    fn spawn_compiler_command(&mut self, args: &[String], cx: &mut Context<Self>) {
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
        let cwd = self
            .workspace
            .root
            .clone()
            .or_else(|| {
                self.workspace
                    .active_tab()
                    .and_then(|tab| tab.path.parent().map(|parent| parent.to_path_buf()))
            })
            .unwrap_or_else(|| PathBuf::from("."));
        self.stop_terminal();
        self.terminal_exit_reported = false;
        self.show_output = true;
        self.bottom_tab = BottomTab::Terminal;
        self.run_starting = true;
        self.status = "Starting…".into();
        cx.notify();
        let compiler = found.path;
        let args = args.to_vec();
        cx.spawn(async move |this, cx| {
            let started = cx
                .background_spawn({
                    let compiler = compiler.clone();
                    let args = args.clone();
                    let cwd = cwd.clone();
                    async move {
                        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                        let session = TerminalSession::spawn_program(&compiler, &refs, Some(&cwd))?;
                        let banner = format!("$ {} {}\n", compiler.display(), args.join(" "));
                        Ok::<_, String>((session, banner))
                    }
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

    fn run_markdown(&mut self, path: PathBuf, block: Option<usize>, cx: &mut Context<Self>) {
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
        if !self.markdown_supported {
            self.status = markdown_run::missing_markdown_message();
            cx.notify();
            return;
        }
        if let Some(ix) = self.tab_index(&path)
            && self.workspace.tabs[ix].dirty()
            && !self.save_index(ix, cx)
        {
            return;
        }
        let blocks = match markdown_run::list_blocks(&found.path, &path) {
            Ok(blocks) => blocks,
            Err(err) => {
                self.status = err;
                cx.notify();
                return;
            }
        };
        if let Some(index) = block
            && !blocks.iter().any(|item| item.index == index)
        {
            self.status = format!("Markdown block {index} is no longer in {}", path.display());
            cx.notify();
            return;
        }
        if block.is_none() && blocks.is_empty() {
            self.status = "This Markdown file has no rg or rosegold blocks".into();
            cx.notify();
            return;
        }
        let backend = self
            .workspace
            .root
            .as_ref()
            .and_then(|_| {
                self.run_configs
                    .active_config()
                    .map(|config| config.backend)
            })
            .unwrap_or(Backend::Interpreter);
        let argv = markdown_run::markdown_run_args(backend, &path, block);
        let cwd = markdown_run::markdown_cwd(&path, self.workspace.root.as_ref());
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
                    let argv = argv.clone();
                    let cwd = cwd.clone();
                    async move { start_argv_session(&compiler, &argv, &cwd) }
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

    fn markdown_blocks_for_preview(&self, text: &str) -> Vec<MarkdownBlock> {
        if !self.markdown_supported {
            return Vec::new();
        }
        let fingerprint = text_fingerprint(text);
        if let Some((cached, blocks)) = self.markdown_block_cache.borrow().as_ref()
            && *cached == fingerprint
        {
            return blocks.clone();
        }
        let blocks = markdown_run::local_blocks(text);
        *self.markdown_block_cache.borrow_mut() = Some((fingerprint, blocks.clone()));
        blocks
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
        self.reload_changed_images(cx);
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
                    let path = tab.path.clone();
                    let diagnostics = if file_tree::is_rosegold_file(&path) {
                        lsp.diagnostics_for(&path_to_uri(&path))
                    } else {
                        Vec::new()
                    };
                    let fingerprint = diagnostic_fingerprint(&text, &diagnostics);
                    if self.applied_diagnostics.get(&path) == Some(&fingerprint) {
                        continue;
                    }
                    self.applied_diagnostics.insert(path, fingerprint);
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
                    .timer(Duration::from_millis(2000))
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
            self.image_tabs.remove(path);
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

    fn save_layout(&mut self) {
        self.layout.close_empty_panes();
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
        layout.close_empty_panes();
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
        if self.opens_as_image(&path) {
            self.open_image_document(path, window, cx);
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

    fn remember_recent(&mut self, path: PathBuf) {
        self.recent_files.retain(|item| item != &path);
        self.recent_files.insert(0, path);
        self.recent_files.truncate(30);
    }

    fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = Overlay::Palette;
        self.palette_index = 0;
        self.palette_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn open_quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = Overlay::QuickOpen;
        self.quick_index = 0;
        self.quick_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn close_overlay(&mut self, cx: &mut Context<Self>) {
        self.overlay = Overlay::None;
        cx.notify();
    }

    fn palette_matches(&self, cx: &App) -> Vec<(String, String, String)> {
        let query = self.palette_input.read(cx).value().to_string();
        let mut items: Vec<(String, String, String)> = builtin_commands()
            .iter()
            .map(|item| {
                (
                    item.title.to_string(),
                    item.keys.to_string(),
                    item.id.to_string(),
                )
            })
            .collect();
        for (title, id) in self.extensions.commands() {
            items.push((title, String::new(), format!("ext:{id}")));
        }
        let ranked = fuzzy::rank(
            &query,
            items.iter().map(|item| (item.0.as_str(), item.clone())),
        );
        ranked.into_iter().map(|(_, item)| item).collect()
    }

    fn quick_matches(&self, cx: &App) -> Vec<PathBuf> {
        let query = self.quick_input.read(cx).value().to_string();
        let mut files = self.recent_files.clone();
        if let Some(root) = &self.workspace.root {
            for path in project_files(root) {
                if !files.iter().any(|item| item == &path) {
                    files.push(path);
                }
            }
        }
        let root = self.workspace.root.clone();
        let recent = self.recent_files.clone();
        let mut ranked = fuzzy::rank(
            &query,
            files
                .iter()
                .map(|path| {
                    let label = root
                        .as_ref()
                        .and_then(|root| path.strip_prefix(root).ok())
                        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_else(|| path.display().to_string());
                    (label, path.clone())
                })
                .collect::<Vec<_>>()
                .iter()
                .map(|(label, path)| (label.as_str(), path.clone())),
        );
        ranked.sort_by(|a, b| {
            let a_recent = recent.iter().position(|path| path == &a.1);
            let b_recent = recent.iter().position(|path| path == &b.1);
            match (a_recent, b_recent) {
                (Some(ai), Some(bi)) if query.trim().is_empty() => ai.cmp(&bi),
                (Some(_), None) if query.trim().is_empty() => std::cmp::Ordering::Less,
                (None, Some(_)) if query.trim().is_empty() => std::cmp::Ordering::Greater,
                (Some(ai), Some(bi)) => b.0.cmp(&a.0).then(ai.cmp(&bi)),
                (Some(_), None) => b.0.cmp(&a.0).then(std::cmp::Ordering::Less),
                (None, Some(_)) => b.0.cmp(&a.0).then(std::cmp::Ordering::Greater),
                (None, None) => b.0.cmp(&a.0),
            }
        });
        ranked.into_iter().map(|(_, path)| path).take(40).collect()
    }

    fn confirm_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.palette_matches(cx);
        let Some(item) = items.get(self.palette_index).cloned() else {
            return;
        };
        self.overlay = Overlay::None;
        self.run_command_id(&item.2, window, cx);
    }

    fn confirm_quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.quick_matches(cx);
        let Some(path) = items.get(self.quick_index).cloned() else {
            return;
        };
        self.overlay = Overlay::None;
        self.open_path(path, window, cx);
    }

    fn run_command_id(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(command) = id.strip_prefix("ext:") {
            self.run_extension_command(command, window, cx);
            return;
        }
        match id {
            "open-folder" => self.prompt_open_folder(window, cx),
            "open-file" => self.prompt_open_file(window, cx),
            "new-file" => self.prompt_new_file(window, cx),
            "save" => self.save_active(cx),
            "save-all" => self.save_all(cx),
            "format" => self.format_active(window, cx),
            "run" => self.run_active(cx),
            "check" => self.check_active(cx),
            "mobile-build" => self.mobile_build(None, cx),
            "mobile-build-ios" => self.mobile_build(Some("--ios"), cx),
            "mobile-build-android" => self.mobile_build(Some("--android"), cx),
            "debug" => self.start_debug(cx),
            "stop" => self.stop_run(cx),
            "toggle-breakpoint" => self.toggle_breakpoint_at_cursor(cx),
            "settings" => self.open_settings_tab(window, cx),
            "split-right" => self.split_editor(crate::panes::Axis::Right, cx),
            "split-down" => self.split_editor(crate::panes::Axis::Down, cx),
            "toggle-preview" => self.toggle_preview(cx),
            "preview-side" => self.preview_to_side(cx),
            "quick-open" => self.open_quick_open(window, cx),
            "search" => self.show_search(cx),
            "problems" => self.show_problems(cx),
            "references" => self.find_references(cx),
            "definition" => self.go_to_definition_at_cursor(window, cx),
            "rename" => self.rename_symbol(window, cx),
            "quick-fix" => self.quick_fix(window, cx),
            "tests" => self.show_tests(cx),
            "repl" => self.show_repl(cx),
            "diff" => self.open_active_diff(cx),
            "blame" => self.toggle_blame(cx),
            "toggle-explorer" => self.toggle_explorer(cx),
            "toggle-output" => self.toggle_output(cx),
            "interpreter" => self.set_backend(Backend::Interpreter, cx),
            "llvm" => self.set_backend(Backend::Llvm, cx),
            "wasm" => self.set_backend(Backend::Wasm, cx),
            _ => {}
        }
    }

    fn show_search(&mut self, cx: &mut Context<Self>) {
        self.show_output = true;
        self.bottom_tab = BottomTab::Search;
        if self.output_height < 320.0 {
            self.output_height = 320.0;
        }
        cx.notify();
    }

    fn show_problems(&mut self, cx: &mut Context<Self>) {
        self.show_output = true;
        self.bottom_tab = BottomTab::Problems;
        self.refresh_problems(cx);
        cx.notify();
    }

    fn input_value(state: &Entity<InputState>, cx: &App) -> String {
        state.read(cx).value().to_string()
    }

    fn search_options(&self, cx: &App) -> SearchOptions {
        SearchOptions {
            query: Self::input_value(&self.search_query, cx),
            regex: self.search_regex,
            case_sensitive: self.search_case,
            whole_word: self.search_word,
            include: crate::ignore::split_globs(&Self::input_value(&self.search_include, cx)),
            exclude: crate::ignore::split_globs(&Self::input_value(&self.search_exclude, cx)),
        }
    }

    fn run_project_search(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.workspace.root.clone() else {
            self.search_status = "Open a folder to search.".into();
            cx.notify();
            return;
        };
        self.search_query_text = Self::input_value(&self.search_query, cx);
        self.search_replace_text = Self::input_value(&self.search_replace, cx);
        self.search_include_text = Self::input_value(&self.search_include, cx);
        self.search_exclude_text = Self::input_value(&self.search_exclude, cx);
        let options = self.search_options(cx);
        self.search_gen = self.search_gen.wrapping_add(1);
        let generation = self.search_gen;
        self.search_status = "Searching…".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let results = cx
                .background_spawn(async move { search::search_project(&root, &options) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.search_gen != generation {
                    return;
                }
                match results {
                    Ok(results) => {
                        this.search_status = format!(
                            "{} matches in {} files",
                            results.match_count,
                            results.files.len()
                        );
                        this.search_results = results;
                    }
                    Err(err) => this.search_status = err,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn replace_one_match(
        &mut self,
        path: PathBuf,
        start: usize,
        end: usize,
        cx: &mut Context<Self>,
    ) {
        let replacement = Self::input_value(&self.search_replace, cx);
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        let text = text.replace("\r\n", "\n");
        let next = search::replace_one_in_text(&text, start, end, &replacement);
        self.write_project_file(&path, &next, cx);
        self.run_project_search(cx);
    }

    fn replace_all_matches(&mut self, cx: &mut Context<Self>) {
        let options = self.search_options(cx);
        let replacement = Self::input_value(&self.search_replace, cx);
        let files: Vec<PathBuf> = self
            .search_results
            .files
            .iter()
            .map(|file| file.path.clone())
            .collect();
        for path in files {
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let text = text.replace("\r\n", "\n");
            if let Ok((next, _)) = search::replace_all_in_text(&text, &options, &replacement) {
                self.write_project_file(&path, &next, cx);
            }
        }
        self.run_project_search(cx);
    }

    fn write_project_file(&mut self, path: &Path, text: &str, cx: &mut Context<Self>) {
        if let Some(ix) = self.workspace.tabs.iter().position(|tab| tab.path == path) {
            if let Some(tab) = self.workspace.tabs.get_mut(ix) {
                tab.current_text = text.to_string();
            }
            let ending = self.workspace.tabs[ix].line_ending;
            let _ = write_with_ending(path, text, ending);
            if let Some(tab) = self.workspace.tabs.get_mut(ix) {
                tab.mark_saved();
            }
        } else {
            let _ = std::fs::write(path, text);
        }
        cx.notify();
    }

    fn apply_file_edits(&mut self, files: &[workspace_edit::FileEdit], cx: &mut Context<Self>) {
        let mut open = HashMap::new();
        for tab in &self.workspace.tabs {
            open.insert(tab.path.clone(), tab.current_text.clone());
        }
        let Ok(updated) = workspace_edit::apply_to_files(files, &open) else {
            self.status = "Could not apply the workspace edit.".into();
            cx.notify();
            return;
        };
        for (path, text) in updated {
            self.write_project_file(&path, &text, cx);
            if let Some(lsp) = &self.lsp
                && file_tree::is_rosegold_file(&path)
            {
                let _ = lsp.sync_document(&path, &text);
            }
        }
        self.status = "Applied workspace edit".into();
        cx.notify();
    }

    fn active_rg(&self, cx: &App) -> Option<(PathBuf, String, usize)> {
        let tab = self.workspace.active_tab()?;
        if !file_tree::is_rosegold_file(&tab.path) {
            return None;
        }
        let editor = self.active_editor()?;
        let offset = editor.read(cx).cursor();
        Some((tab.path.clone(), tab.current_text.clone(), offset))
    }

    fn go_to_definition_at_cursor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, text, offset)) = self.active_rg(cx) else {
            self.status = "Go to definition works in .rg files.".into();
            cx.notify();
            return;
        };
        let Some(lsp) = self.lsp.clone() else {
            self.status = "Language server is not running.".into();
            cx.notify();
            return;
        };
        if !lsp.capabilities().definition {
            self.status = "Language server does not support go to definition.".into();
            cx.notify();
            return;
        }
        match lsp.definitions(&path, &text, offset) {
            Ok(links) => {
                if let Some(link) = links.first() {
                    if let Some(target) = uri_to_path(link.target_uri.as_str()) {
                        self.jump_to(
                            target,
                            link.target_selection_range.start.line,
                            link.target_selection_range.start.character,
                            window,
                            cx,
                        );
                    }
                } else {
                    self.status = "No definition found.".into();
                    cx.notify();
                }
            }
            Err(err) => {
                self.status = err;
                cx.notify();
            }
        }
    }

    fn find_references(&mut self, cx: &mut Context<Self>) {
        let Some((path, text, offset)) = self.active_rg(cx) else {
            self.status = "Find references works in .rg files.".into();
            cx.notify();
            return;
        };
        let Some(lsp) = self.lsp.clone() else {
            self.status = "Language server is not running.".into();
            cx.notify();
            return;
        };
        match lsp.references(&path, &text, offset) {
            Ok(locations) => {
                self.references = locations
                    .into_iter()
                    .filter_map(|location| {
                        let path = uri_to_path(location.uri.as_str())?;
                        let preview = std::fs::read_to_string(&path)
                            .ok()
                            .and_then(|text| {
                                text.lines()
                                    .nth(location.range.start.line as usize)
                                    .map(str::to_string)
                            })
                            .unwrap_or_default();
                        Some(RefHit {
                            path,
                            line: location.range.start.line,
                            character: location.range.start.character,
                            preview,
                        })
                    })
                    .collect();
                self.show_output = true;
                self.bottom_tab = BottomTab::References;
                self.status = format!("{} references", self.references.len());
            }
            Err(err) => self.status = err,
        }
        cx.notify();
    }

    fn rename_symbol(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor() else {
            return;
        };
        if self
            .lsp
            .as_ref()
            .is_some_and(|lsp| !lsp.capabilities().rename)
        {
            self.status = "Language server does not support rename.".into();
            cx.notify();
            return;
        }
        editor.update(cx, |editor, cx| {
            editor.rename(window, cx);
        });
    }

    fn quick_fix(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor() else {
            return;
        };
        if self
            .lsp
            .as_ref()
            .is_some_and(|lsp| !lsp.capabilities().code_action)
        {
            self.status = "Language server does not support quick fixes.".into();
            cx.notify();
            return;
        }
        window.dispatch_action(Box::new(gpui_component::input::ToggleCodeActions), cx);
        let _ = editor;
    }

    fn refresh_problems(&mut self, cx: &mut Context<Self>) {
        if self.problem_scan_running {
            return;
        }
        let Some(lsp) = self.lsp.clone() else {
            self.problems.clear();
            return;
        };
        let root = self.workspace.root.clone();
        let open: Vec<(PathBuf, String)> = self
            .workspace
            .tabs
            .iter()
            .filter(|tab| file_tree::is_rosegold_file(&tab.path))
            .map(|tab| (tab.path.clone(), tab.current_text.clone()))
            .collect();
        self.problem_scan_running = true;
        cx.spawn(async move |this, cx| {
            let collected = cx
                .background_spawn(async move { collect_project_diagnostics(&lsp, root, open) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.problem_scan_running = false;
                this.problems = problems::group(&collected);
                this.quick_fix_lines = this
                    .problems
                    .iter()
                    .map(|(path, items)| {
                        let mut lines: Vec<usize> =
                            items.iter().map(|item| item.line as usize).collect();
                        lines.sort_unstable();
                        lines.dedup();
                        (path.clone(), lines)
                    })
                    .collect();
                cx.notify();
            });
        })
        .detach();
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

struct CachedHover {
    range: Range<usize>,
    fingerprint: u64,
    hover: Option<Hover>,
}

struct RoseLsp {
    client: LspClient,
    path: PathBuf,
    debug: DebugHover,
    view: WeakEntity<RgideApp>,
    hover_cache: Arc<Mutex<Option<CachedHover>>>,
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
        // Rope clone is shared. The full-file String is built off the UI thread.
        let rope = text.clone();
        let debug = self.debug.clone();
        let cache = self.hover_cache.clone();
        let debugging = debug.stopped.load(Ordering::SeqCst);
        if !debugging {
            let range = identifier_range_in_rope(&rope, offset).unwrap_or(offset..offset);
            let fingerprint = rope_fingerprint(&rope);
            if let Ok(guard) = cache.lock()
                && let Some(hit) = guard.as_ref()
                && hit.range == range
                && hit.fingerprint == fingerprint
            {
                return Task::ready(Ok(hit.hover.clone()));
            }
        }
        // The editor already waits 150ms before the first hover. Once a popover
        // is open, every word change asks immediately. Wait until the pointer
        // rests so a sweep across the file does not queue language-server work.
        let delay = cx.background_executor().timer(Duration::from_millis(300));
        cx.background_spawn(async move {
            if !debugging {
                delay.await;
            }
            let range = identifier_range_in_rope(&rope, offset).unwrap_or(offset..offset);
            let fingerprint = rope_fingerprint(&rope);
            let source = rope.to_string();
            if !debugging
                && let Ok(guard) = cache.lock()
                && let Some(hit) = guard.as_ref()
                && hit.range == range
                && hit.fingerprint == fingerprint
            {
                return Ok(hit.hover.clone());
            }
            if debugging {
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
            let hover = match client.hover(&path, &source, offset) {
                Ok(hover) => hover,
                Err(_) => None,
            };
            if !debugging && let Ok(mut guard) = cache.lock() {
                *guard = Some(CachedHover {
                    range,
                    fingerprint,
                    hover: hover.clone(),
                });
            }
            Ok(hover)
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

impl RenameProvider for RoseLsp {
    fn rename(
        &self,
        text: &Rope,
        offset: usize,
        new_name: &str,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<TextEdit>>> {
        let client = self.client.clone();
        let path = self.path.clone();
        let source = text.to_string();
        let new_name = new_name.to_string();
        let view = self.view.clone();
        cx.spawn(async move |cx| {
            let edit = cx
                .background_spawn({
                    let client = client.clone();
                    let path = path.clone();
                    let source = source.clone();
                    let new_name = new_name.clone();
                    async move { client.rename(&path, &source, offset, &new_name) }
                })
                .await
                .map_err(|err| anyhow::anyhow!(err))?
                .ok_or_else(|| anyhow::anyhow!("Nothing to rename"))?;
            let files = workspace_edit::file_edits(&edit);
            let current = path.clone();
            let mut current_edits = Vec::new();
            let mut others = Vec::new();
            for file in files {
                if file.path == current {
                    current_edits.extend(file.edits);
                } else {
                    others.push(file);
                }
            }
            if !others.is_empty() {
                let _ = view.update(cx, |this, cx| {
                    this.apply_file_edits(&others, cx);
                });
            }
            Ok(current_edits)
        })
    }

    fn prepare_rename(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Option<PrepareRenameResponse>>> {
        let text = text.to_string();
        cx.background_spawn(async move {
            let range = word_range(&text, offset);
            Ok(range.map(PrepareRenameResponse::Range))
        })
    }
}

impl CodeActionProvider for RoseLsp {
    fn id(&self) -> SharedString {
        "rosegold".into()
    }

    fn code_actions(
        &self,
        _state: Entity<EditorState>,
        range: std::ops::Range<usize>,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Vec<CodeAction>>> {
        let client = self.client.clone();
        let path = self.path.clone();
        let view = self.view.clone();
        cx.spawn(async move |cx| {
            let source = view
                .read_with(cx, |this, _| {
                    this.workspace
                        .tabs
                        .iter()
                        .find(|tab| tab.path == path)
                        .map(|tab| tab.current_text.clone())
                        .unwrap_or_default()
                })
                .unwrap_or_default();
            let actions = cx
                .background_spawn(async move {
                    client.code_actions(&path, &source, range.start, range.end)
                })
                .await
                .map_err(|err| anyhow::anyhow!(err))?;
            Ok(actions)
        })
    }

    fn perform_code_action(
        &self,
        state: Entity<EditorState>,
        action: CodeAction,
        _push_to_history: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<()>> {
        let _ = state;
        if let Some(edit) = action.edit {
            let files = workspace_edit::file_edits(&edit);
            let path = self.path.clone();
            let _ = self.view.update(cx, |this, cx| {
                this.apply_file_edits(&files, cx);
                for (ix, tab) in this.workspace.tabs.iter().enumerate() {
                    if let Some(editor) = this.editors.get(ix).cloned() {
                        let text = tab.current_text.clone();
                        editor.update(cx, |editor, cx| {
                            editor.set_value(text, window, cx);
                        });
                    }
                }
                let _ = path;
            });
        }
        Task::ready(Ok(()))
    }
}

fn word_range(text: &str, offset: usize) -> Option<lsp_types::Range> {
    let offset = offset.min(text.len());
    let bytes = text.as_bytes();
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    if offset < bytes.len()
        && !is_word(bytes[offset])
        && (offset == 0 || !is_word(bytes[offset - 1]))
    {
        return None;
    }
    let mut start = offset;
    while start > 0 && is_word(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = offset;
    while end < bytes.len() && is_word(bytes[end]) {
        end += 1;
    }
    if start == end {
        return None;
    }
    let start_pos = crate::pos::offset_to_position(text, start);
    let end_pos = crate::pos::offset_to_position(text, end);
    Some(lsp_types::Range {
        start: lsp_types::Position {
            line: start_pos.line,
            character: start_pos.character,
        },
        end: lsp_types::Position {
            line: end_pos.line,
            character: end_pos.character,
        },
    })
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
            .menu_with_icon(
                "Toggle Breakpoint",
                icons::lucide(LucideIcon::CircleDot),
                Box::new(ToggleBreakpoint),
            )
            .menu_with_icon(
                "Set Condition",
                icons::lucide(LucideIcon::Pencil),
                Box::new(SetBreakpointCondition),
            )
            .menu_with_icon(
                "Clear All Breakpoints",
                icons::lucide(LucideIcon::Ban),
                Box::new(ClearBreakpoints),
            );
    }
    let caps = state.context_menu_capabilities();
    let editable = caps.is_editable();
    menu = menu
        .menu_with_icon_disabled(
            "Cut",
            icons::lucide(LucideIcon::Scissors),
            !(editable && caps.is_copyable()),
            Box::new(gpui_component::input::Cut),
        )
        .menu_with_icon_disabled(
            "Copy",
            icons::lucide(LucideIcon::Copy),
            !caps.is_copyable(),
            Box::new(gpui_component::input::Copy),
        )
        .menu_with_icon_disabled(
            "Paste",
            icons::lucide(LucideIcon::ClipboardPaste),
            !editable,
            Box::new(gpui_component::input::Paste),
        )
        .menu_with_icon_disabled(
            "Go to Definition",
            icons::lucide(LucideIcon::Search),
            !caps.has_definition(),
            Box::new(gpui_component::input::GoToDefinition),
        );
    if rosegold {
        menu = menu
            .separator()
            .menu_with_icon("Format", icons::lucide(LucideIcon::Check), Box::new(Format))
            .menu_with_icon("Run", icons::lucide(LucideIcon::Play), Box::new(Run))
            .menu_with_icon("Debug", icons::lucide(LucideIcon::Bug), Box::new(Debug));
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
    menu.item(
        PopupMenuItem::new("Split Right")
            .icon(icons::lucide(LucideIcon::Columns2))
            .on_click({
                let view = view.clone();
                move |_, _, cx| {
                    view.update(cx, |this, cx| this.split_editor(Axis::Right, cx));
                }
            }),
    )
    .item(
        PopupMenuItem::new("Split Down")
            .icon(icons::lucide(LucideIcon::Rows2))
            .on_click({
                let view = view.clone();
                move |_, _, cx| {
                    view.update(cx, |this, cx| this.split_editor(Axis::Down, cx));
                }
            }),
    )
    .item(
        PopupMenuItem::new("Preview")
            .icon(icons::lucide(LucideIcon::Eye))
            .on_click({
                let view = view.clone();
                move |_, _, cx| {
                    view.update(cx, |this, cx| this.toggle_preview(cx));
                }
            }),
    )
    .item(
        PopupMenuItem::new("Open Preview to the Side")
            .icon(icons::lucide(LucideIcon::PanelRight))
            .on_click({
                let view = view.clone();
                move |_, _, cx| {
                    view.update(cx, |this, cx| this.preview_to_side(cx));
                }
            }),
    )
    .item(
        PopupMenuItem::new("Close")
            .icon(icons::lucide(LucideIcon::X))
            .on_click({
                let view = view.clone();
                let path = path.clone();
                move |_, _, cx| {
                    view.update(cx, |this, cx| {
                        this.layout.focus(pane);
                        this.close_tab_in_pane(pane, &path, cx);
                    });
                }
            }),
    )
    .item(
        PopupMenuItem::new("Close Others")
            .icon(icons::lucide(LucideIcon::X))
            .on_click({
                let view = view.clone();
                move |_, _, cx| {
                    view.update(cx, |this, cx| {
                        this.layout.focus(pane);
                        this.close_other_tabs(ix, cx);
                    });
                }
            }),
    )
    .item(
        PopupMenuItem::new("Close All")
            .icon(icons::lucide(LucideIcon::X))
            .on_click({
                let view = view.clone();
                move |_, _, cx| {
                    view.update(cx, |this, cx| {
                        this.layout.focus(pane);
                        this.close_all_tabs(cx);
                    });
                }
            }),
    )
    .item(
        PopupMenuItem::new("Copy Path")
            .icon(icons::lucide(LucideIcon::Copy))
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
            }),
    )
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
    let svg = !folder && image_view::is_svg_path(&path);
    let mut menu = menu
        .item(
            PopupMenuItem::new("Open")
                .icon(icons::lucide(LucideIcon::File))
                .on_click({
                    let view = view.clone();
                    let path = path.clone();
                    move |_, window, cx| {
                        view.update(cx, |this, cx| {
                            this.open_explorer_item(path.clone(), window, cx)
                        });
                    }
                }),
        )
        .item(
            PopupMenuItem::new("New File")
                .icon(icons::lucide(LucideIcon::FilePlus))
                .on_click({
                    let view = view.clone();
                    let path = path.clone();
                    move |_, window, cx| {
                        view.update(cx, |this, cx| {
                            this.prompt_new_entry(path.clone(), false, window, cx)
                        });
                    }
                }),
        )
        .item(
            PopupMenuItem::new("New Folder")
                .icon(icons::lucide(LucideIcon::FolderPlus))
                .on_click({
                    let view = view.clone();
                    let path = path.clone();
                    move |_, window, cx| {
                        view.update(cx, |this, cx| {
                            this.prompt_new_entry(path.clone(), true, window, cx)
                        });
                    }
                }),
        )
        .item(
            PopupMenuItem::new("Rename")
                .icon(icons::lucide(LucideIcon::Pencil))
                .on_click({
                    let view = view.clone();
                    let path = path.clone();
                    move |_, window, cx| {
                        view.update(cx, |this, cx| this.prompt_rename(path.clone(), window, cx));
                    }
                }),
        )
        .item(
            PopupMenuItem::new("Delete")
                .icon(icons::lucide(LucideIcon::Trash2))
                .on_click({
                    let view = view.clone();
                    let path = path.clone();
                    move |_, window, cx| {
                        view.update(cx, |this, cx| this.confirm_delete(path.clone(), window, cx));
                    }
                }),
        )
        .item(
            PopupMenuItem::new("Copy Path")
                .icon(icons::lucide(LucideIcon::Copy))
                .on_click({
                    let path = path.clone();
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(
                            path.display().to_string(),
                        ));
                    }
                }),
        )
        .item(
            PopupMenuItem::new("Reveal in File Manager")
                .icon(icons::lucide(LucideIcon::FolderOpen))
                .on_click({
                    let path = path.clone();
                    move |_, _, cx| {
                        cx.reveal_path(&path);
                    }
                }),
        );
    if svg {
        menu = menu.item(
            PopupMenuItem::new("Open as text")
                .icon(icons::lucide(LucideIcon::FileText))
                .on_click({
                    let view = view.clone();
                    let path = path.clone();
                    move |_, window, cx| {
                        view.update(cx, |this, cx| {
                            this.open_svg_as_text(path.clone(), window, cx);
                        });
                    }
                }),
        );
    }
    if rg {
        menu = menu
            .item(
                PopupMenuItem::new("Run")
                    .icon(icons::lucide(LucideIcon::Play))
                    .on_click({
                        let view = view.clone();
                        let path = path.clone();
                        move |_, window, cx| {
                            view.update(cx, |this, cx| {
                                this.open_path(path.clone(), window, cx);
                                this.run_active(cx);
                            });
                        }
                    }),
            )
            .item(
                PopupMenuItem::new("Debug")
                    .icon(icons::lucide(LucideIcon::Bug))
                    .on_click({
                        let view = view.clone();
                        move |_, window, cx| {
                            view.update(cx, |this, cx| {
                                this.open_path(path.clone(), window, cx);
                                this.start_debug(cx);
                            });
                        }
                    }),
            );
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

fn markdown_run_button(
    lang: Option<gpui::SharedString>,
    span_start: Option<usize>,
    source: &str,
    blocks: &[MarkdownBlock],
    path: PathBuf,
    entity: WeakEntity<RgideApp>,
    pane_id: u64,
) -> AnyElement {
    let Some(lang) = lang else {
        return div().into_any_element();
    };
    if blocks.is_empty() || !markdown_run::is_rosegold_tag(lang.as_ref()) {
        return div().into_any_element();
    }
    let line = span_start
        .map(|start| markdown_run::line_of_byte(source, start))
        .unwrap_or(0);
    let Some(index) = markdown_run::block_for_line(blocks, line).map(|item| item.index) else {
        return div().into_any_element();
    };
    Button::new(("md-run-block", pane_id * 1000 + index as u64))
        .ghost()
        .cursor_pointer()
        .small()
        .icon(icons::lucide(LucideIcon::Play))
        .label("Run")
        .tooltip("Run this RoseGold block")
        .on_click(move |_, _, cx| {
            let path = path.clone();
            let _ = entity.update(cx, |this, cx| {
                this.run_markdown(path, Some(index), cx);
            });
        })
        .into_any_element()
}

/// Start a compiler command and stream it in the output panel.
fn start_argv_session(
    compiler: &std::path::Path,
    argv: &[String],
    cwd: &std::path::Path,
) -> Result<(TerminalSession, String), String> {
    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    let session = TerminalSession::spawn_program(compiler, &refs, Some(cwd))?;
    let banner = format!("$ {} {}\n", compiler.display(), argv.join(" "));
    Ok((session, banner))
}

/// Prefer a native binary so `print` is visible before `io.read_line`.
/// `rosegold run` keeps stdout in the interpreter until the process exits.
fn start_run_session(
    compiler: &std::path::Path,
    file: &std::path::Path,
    cwd: &std::path::Path,
    backend: Backend,
    args: &[String],
    fn_name: Option<&str>,
) -> Result<(TerminalSession, String), String> {
    let wasm_out = runconfig::wasm_output_path(file);
    if backend == Backend::Wasm && fn_name.is_none() {
        if let Some(parent) = wasm_out.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let argv = runconfig::backend_args_for(backend, file, args, &wasm_out, fn_name);
    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    match TerminalSession::spawn_program(compiler, &refs, Some(cwd)) {
        Ok(session) => {
            let banner = format!("$ {} {}\n", compiler.display(), argv.join(" "));
            Ok((session, banner))
        }
        Err(err) if backend == Backend::Llvm && fn_name.is_none() => {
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

fn identifier_range(source: &str, offset: usize) -> Option<Range<usize>> {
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
    if start == end { None } else { Some(start..end) }
}

fn identifier_at(source: &str, offset: usize) -> Option<String> {
    let range = identifier_range(source, offset)?;
    Some(source[range].to_string())
}

fn text_fingerprint(text: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn rope_fingerprint(text: &Rope) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for chunk in text.chunks() {
        chunk.hash(&mut hasher);
    }
    hasher.finish()
}

fn identifier_range_in_rope(text: &Rope, offset: usize) -> Option<Range<usize>> {
    let len = text.len();
    if len == 0 {
        return None;
    }
    let offset = offset.min(len);
    let mut start = offset;
    while start > 0 {
        let ch = text.byte(start - 1) as char;
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            start -= 1;
        } else {
            break;
        }
    }
    let mut end = offset;
    while end < len {
        let ch = text.byte(end) as char;
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            end += 1;
        } else {
            break;
        }
    }
    if start == end { None } else { Some(start..end) }
}

fn diagnostic_fingerprint(text: &str, diagnostics: &[lsp_types::Diagnostic]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    diagnostics.len().hash(&mut hasher);
    for diagnostic in diagnostics {
        diagnostic.range.start.line.hash(&mut hasher);
        diagnostic.range.start.character.hash(&mut hasher);
        diagnostic.range.end.line.hash(&mut hasher);
        diagnostic.range.end.character.hash(&mut hasher);
        diagnostic.message.hash(&mut hasher);
        format!("{:?}", diagnostic.severity).hash(&mut hasher);
    }
    hasher.finish()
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
        if self.session_ready && self.session_saved_at.elapsed() >= Duration::from_secs(1) {
            self.save_session(cx);
            self.session_saved_at = Instant::now();
        }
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
            .min_h(px(0.))
            .overflow_hidden()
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
            .on_action(
                cx.listener(|this, _: &CommandPalette, window, cx| this.open_palette(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &QuickOpen, window, cx| this.open_quick_open(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ProjectSearch, _, cx| this.show_search(cx)))
            .on_action(cx.listener(|this, _: &FindReferences, _, cx| this.find_references(cx)))
            .on_action(cx.listener(|this, _: &ShowProblems, _, cx| this.show_problems(cx)))
            .on_action(cx.listener(|this, _: &GoToDefinition, window, cx| {
                this.go_to_definition_at_cursor(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &RenameSymbol, window, cx| this.rename_symbol(window, cx)),
            )
            .on_action(cx.listener(|this, _: &QuickFix, window, cx| this.quick_fix(window, cx)))
            .on_action(cx.listener(|this, _: &ShowTests, _, cx| this.show_tests(cx)))
            .on_action(cx.listener(|this, _: &OpenRepl, _, cx| this.show_repl(cx)))
            .on_action(cx.listener(|this, _: &OpenDiff, _, cx| this.open_active_diff(cx)))
            .on_action(cx.listener(|this, _: &ToggleBlame, _, cx| this.toggle_blame(cx)))
            .on_action(cx.listener(|this, _: &Quit, _, cx| {
                this.save_session(cx);
                cx.quit();
            }))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.handle_rebind_key(event, cx) {
                    cx.stop_propagation();
                    return;
                }
                if this.bottom_tab == BottomTab::Repl && event.keystroke.key == "enter" {
                    this.submit_repl(window, cx);
                }
                if event.keystroke.key == "up" && this.bottom_tab == BottomTab::Repl {
                    if let Some(last) = this.repl_history.last().cloned() {
                        this.repl_input.update(cx, |input, cx| {
                            input.set_value(last, window, cx);
                        });
                    }
                }
                this.handle_shortcut(event, window, cx);
            }))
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
                        .px_3()
                        .items_center()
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
                    .min_h(px(0.))
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_hidden()
                            .child(self.render_activity_bar(cx))
                            .child(self.render_explorer_slot(cx))
                            .when(self.show_explorer, |this| {
                                this.child(self.render_explorer_handle(cx))
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .h_full()
                                    .min_h(px(0.))
                                    .overflow_hidden()
                                    .child(self.render_center(cx)),
                            ),
                    )
                    .when(self.show_output, |this| {
                        this.child(self.render_output_handle(cx))
                    })
                    .child(self.render_output_slot(cx)),
            )
            .when(self.condition_prompt.is_some(), |this| {
                this.child(self.render_condition_prompt(cx))
            })
            .when(self.overlay != Overlay::None, |this| {
                this.child(self.render_overlay(cx))
            })
            .child(
                StatusBar::new()
                    .px_3()
                    .py_1()
                    .left(div().text_xs().child(self.status.clone()))
                    .right(
                        h_flex()
                            .gap_3()
                            .child(
                                div()
                                    .id("problem-counts")
                                    .text_xs()
                                    .cursor_pointer()
                                    .child(self.problem_label())
                                    .on_click(cx.listener(|this, _, _, cx| this.show_problems(cx))),
                            )
                            .child(div().text_xs().child(branch))
                            .when(!self.blame_text.is_empty(), |this| {
                                this.child(div().text_xs().child(self.blame_text.clone()))
                            })
                            .child(div().text_xs().child(self.image_status_label(cx))),
                    ),
            )
    }
}

impl RgideApp {
    fn problem_label(&self) -> String {
        let counts = problems::counts(&self.problems);
        format!("{} errors, {} warnings", counts.errors, counts.warnings)
    }

    fn handle_shortcut(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let ctrl = mods.control || mods.platform;
        if key == "escape" && self.overlay != Overlay::None {
            self.close_overlay(cx);
            cx.stop_propagation();
            return;
        }
        if self.overlay != Overlay::None && (key == "up" || key == "down") {
            let len = if self.overlay == Overlay::Palette {
                self.palette_matches(cx).len()
            } else {
                self.quick_matches(cx).len()
            };
            if len > 0 {
                let index = if self.overlay == Overlay::Palette {
                    &mut self.palette_index
                } else {
                    &mut self.quick_index
                };
                if key == "down" {
                    *index = (*index + 1) % len;
                } else {
                    *index = (*index + len - 1) % len;
                }
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }
        if ctrl && mods.shift && key == "p" {
            self.open_palette(window, cx);
            cx.stop_propagation();
        } else if ctrl && !mods.shift && key == "p" {
            self.open_quick_open(window, cx);
            cx.stop_propagation();
        } else if ctrl && mods.shift && key == "f" {
            self.show_search(cx);
            cx.stop_propagation();
        } else if key == "f12" && mods.shift {
            self.find_references(cx);
            cx.stop_propagation();
        } else if key == "f12" && !mods.shift {
            self.go_to_definition_at_cursor(window, cx);
            cx.stop_propagation();
        } else if key == "f2" {
            self.rename_symbol(window, cx);
            cx.stop_propagation();
        } else if ctrl && key == "." {
            self.quick_fix(window, cx);
            cx.stop_propagation();
        } else if self.active_image_path().is_some()
            && matches!(key, "=" | "+" | "-" | "0" | "equal" | "plus" | "minus")
        {
            if key == "-" || key == "minus" {
                self.zoom_active_image(false, cx);
            } else if key == "0" {
                self.set_active_image_zoom(Some(1.0), cx);
            } else {
                self.zoom_active_image(true, cx);
            }
            cx.stop_propagation();
        }
    }

    fn quick_fix_line(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.active_editor() {
            editor.update(cx, |state, cx| {
                state.set_cursor_position(Position::new(line as u32, 0), window, cx);
            });
        }
        self.quick_fix(window, cx);
    }

    fn render_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.overlay == Overlay::Palette;
        let input = if palette {
            self.palette_input.clone()
        } else {
            self.quick_input.clone()
        };
        let selected = if palette {
            self.palette_index
        } else {
            self.quick_index
        };
        let mut list = v_flex()
            .id("overlay-list")
            .max_h(px(320.))
            .min_h(px(0.))
            .overflow_y_scrollbar();
        if palette {
            for (ix, item) in self.palette_matches(cx).into_iter().enumerate() {
                let id = item.2.clone();
                list = list.child(
                    h_flex()
                        .id(("palette-item", ix))
                        .px_2()
                        .py_1()
                        .cursor_pointer()
                        .when(ix == selected, |this| this.bg(cx.theme().accent))
                        .child(div().flex_1().text_sm().child(item.0))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(item.1),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.overlay = Overlay::None;
                            this.run_command_id(&id, window, cx);
                        })),
                );
            }
        } else {
            for (ix, path) in self.quick_matches(cx).into_iter().enumerate() {
                let label = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("file")
                    .to_string();
                let detail = path.display().to_string();
                let open = path.clone();
                list = list.child(
                    v_flex()
                        .id(("quick-item", ix))
                        .px_2()
                        .py_1()
                        .cursor_pointer()
                        .when(ix == selected, |this| this.bg(cx.theme().accent))
                        .child(div().text_sm().child(label))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(detail),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.overlay = Overlay::None;
                            this.open_path(open.clone(), window, cx);
                        })),
                );
            }
        }
        div()
            .id("command-overlay")
            .absolute()
            .top(px(48.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                v_flex()
                    .w(px(560.))
                    .p_2()
                    .gap_1()
                    .bg(cx.theme().background)
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius)
                    .child(Input::new(&input))
                    .child(list),
            )
    }

    fn render_problems(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = v_flex()
            .id("problems-list")
            .size_full()
            .min_h(px(0.))
            .overflow_y_scrollbar()
            .px_2();
        if self.problems.is_empty() {
            list = list.child(div().text_sm().child("No problems."));
        }
        for (path, items) in &self.problems {
            list = list.child(div().text_sm().pt_1().child(path.display().to_string()));
            for (ix, item) in items.iter().enumerate() {
                let path = item.path.clone();
                let line = item.line;
                let character = item.character;
                let is_error = matches!(item.severity, lsp_types::DiagnosticSeverity::ERROR);
                let icon = if is_error {
                    LucideIcon::CircleX
                } else {
                    LucideIcon::TriangleAlert
                };
                let color = if is_error {
                    cx.theme().danger
                } else {
                    cx.theme().warning
                };
                let label = format!("{}:{}  {}", item.line + 1, item.character + 1, item.message);
                list = list.child(
                    h_flex()
                        .id(("problem", ix as u64 + path_hash(&path)))
                        .gap_1()
                        .items_center()
                        .text_xs()
                        .cursor_pointer()
                        .child(icons::lucide(icon).size(px(14.)).text_color(color))
                        .child(label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.jump_to(path.clone(), line, character, window, cx);
                        })),
                );
            }
        }
        list
    }

    fn render_references(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = v_flex()
            .id("references-list")
            .size_full()
            .min_h(px(0.))
            .overflow_y_scrollbar()
            .px_2();
        if self.references.is_empty() {
            list = list.child(div().text_sm().child("No references."));
        }
        for (ix, item) in self.references.iter().enumerate() {
            let path = item.path.clone();
            let line = item.line;
            let character = item.character;
            let label = format!(
                "{}:{}  {}",
                item.path.display(),
                item.line + 1,
                item.preview
            );
            list = list.child(
                div()
                    .id(("reference", ix))
                    .text_xs()
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.jump_to(path.clone(), line, character, window, cx);
                    })),
            );
        }
        list
    }

    fn render_search(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let replacement = Self::input_value(&self.search_replace, cx);
        let root = self.workspace.root.clone();
        let mut results = v_flex()
            .id("search-results")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scrollbar()
            .px_2();
        for file in &self.search_results.files {
            let heading = root
                .as_ref()
                .and_then(|root| file.path.strip_prefix(root).ok())
                .map(|rel| rel.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|| file.path.display().to_string());
            results = results.child(
                div()
                    .text_sm()
                    .pt_1()
                    .child(format!("{heading} ({})", file.matches.len())),
            );
            for (ix, found) in file.matches.iter().enumerate() {
                let path = found.path.clone();
                let line = found.line as u32;
                let column = found.column as u32;
                let start = found.start;
                let end = found.end;
                let preview = search::preview_replace(
                    &found.line_text,
                    found.column,
                    found.column
                        + found.line_text[found.column.min(found.line_text.len())..]
                            .chars()
                            .take(found.end.saturating_sub(found.start))
                            .count(),
                    &replacement,
                );
                let label = format!("{}  →  {}", found.line_text, preview);
                let jump_path = path.clone();
                results = results.child(
                    h_flex()
                        .id(("search-hit", ix as u64 + path_hash(&path)))
                        .gap_1()
                        .child(
                            div()
                                .id(("search-jump", ix as u64 + path_hash(&path)))
                                .flex_1()
                                .text_xs()
                                .cursor_pointer()
                                .child(label)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.jump_to(jump_path.clone(), line, column, window, cx);
                                })),
                        )
                        .child(
                            Button::new(("replace-one", ix as u64 + path_hash(&path)))
                                .ghost()
                                .cursor_pointer()
                                .small()
                                .label("Replace")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.replace_one_match(path.clone(), start, end, cx);
                                })),
                        ),
                );
            }
        }
        v_flex()
            .id("search-panel")
            .size_full()
            .min_h(px(0.))
            .gap_1()
            .px_2()
            .child(
                h_flex()
                    .gap_1()
                    .child(div().flex_1().child(Input::new(&self.search_query).small()))
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.search_replace).small()),
                    ),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.search_include).small()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.search_exclude).small()),
                    ),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new("search-regex")
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .label(if self.search_regex {
                                "Regex on"
                            } else {
                                "Regex"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.search_regex = !this.search_regex;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("search-case")
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .label(if self.search_case { "Case on" } else { "Case" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.search_case = !this.search_case;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("search-word")
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .label(if self.search_word { "Word on" } else { "Word" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.search_word = !this.search_word;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("search-run")
                            .primary()
                            .cursor_pointer()
                            .small()
                            .label("Search")
                            .on_click(cx.listener(|this, _, _, cx| this.run_project_search(cx))),
                    )
                    .child(
                        Button::new("search-replace-all")
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .label("Replace all")
                            .on_click(cx.listener(|this, _, _, cx| this.replace_all_matches(cx))),
                    ),
            )
            .child(div().text_xs().child(self.search_status.clone()))
            .child(results)
    }

    fn test_mark_for(&self, path: &Path, line: usize) -> Option<LucideIcon> {
        let report = self.test_report.as_ref()?;
        crate::testrun::marks_for_file(report, path)
            .into_iter()
            .find(|(mark_line, _)| *mark_line == line)
            .map(|(_, mark)| match mark {
                crate::testrun::TestMark::Passed => LucideIcon::CircleCheck,
                crate::testrun::TestMark::Failed => LucideIcon::CircleX,
            })
    }

    fn line_has_git_mark(&self, path: &Path, line: usize) -> bool {
        let RepoState::Ready { root, .. } = &self.git else {
            return false;
        };
        let Some(rel) = git::relative_key(root, path) else {
            return false;
        };
        let Some(ix) = self.tab_index(path) else {
            return false;
        };
        let text = &self.workspace.tabs[ix].current_text;
        git::gutter_marks_for_file(root, &rel, text)
            .iter()
            .any(|(mark_line, _)| *mark_line == line)
    }

    fn render_keybindings(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut list = v_flex().gap_1();
        for (ix, item) in crate::keybindings::commands().iter().enumerate() {
            let id = item.id.to_string();
            let reset_id = item.id.to_string();
            let chord = self.settings.keybindings.chord_for(item.id);
            let recording = self.recording_binding.as_deref() == Some(item.id);
            list = list.child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().w(px(180.)).text_sm().child(item.title))
                    .child(
                        Button::new(("rebind", ix))
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .label(if recording {
                                "Press keys".to_string()
                            } else {
                                chord
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.begin_rebind(id.clone(), cx);
                            })),
                    )
                    .child(
                        Button::new(("reset-bind", ix))
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .label("Reset")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.settings.keybindings.reset(&reset_id);
                                this.persist_settings();
                                cx.notify();
                            })),
                    ),
            );
        }
        list.child(
            Button::new("reset-all-binds")
                .ghost()
                .cursor_pointer()
                .small()
                .label("Reset all")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.settings.keybindings.reset_all();
                    this.persist_settings();
                    cx.notify();
                })),
        )
        .into_any_element()
    }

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
            .py_2()
            .gap_1()
            .items_center();
        for view in panels::builtin_views() {
            let selected = if *view == ActivityView::Settings {
                self.settings_active
            } else {
                self.activity == *view && !self.settings_active
            };
            let icon = match view {
                ActivityView::Explorer => icons::lucide(LucideIcon::Folder),
                ActivityView::SourceControl => icons::lucide(LucideIcon::GitBranch),
                ActivityView::Debug => icons::lucide(LucideIcon::Bug),
                ActivityView::Outline => icons::lucide(LucideIcon::ListTree),
                ActivityView::Extensions => icons::lucide(LucideIcon::Puzzle),
                ActivityView::Settings => icons::lucide(LucideIcon::Settings),
            };
            bar = bar.child(
                div()
                    .w(px(48.))
                    .flex()
                    .justify_center()
                    .when(selected, |this| {
                        this.border_l_2()
                            .border_color(cx.theme().primary)
                            .bg(cx.theme().accent)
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
            .child(
                div()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(title.to_string()),
            )
            .child(div().flex_1().min_h(px(0.)).overflow_hidden().child(body))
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
            .size_full()
            .min_h(px(0.))
            .gap_1()
            .px_2()
            .overflow_y_scrollbar();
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
        v_flex()
            .size_full()
            .min_h(px(0.))
            .child(list.flex_1().min_h(px(0.)))
            .child(
                div().px_2().py_1().child(
                    Button::new("open-module-graph")
                        .ghost()
                        .cursor_pointer()
                        .small()
                        .icon(icons::lucide(LucideIcon::Network))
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
                .child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .child(
                            icons::lucide(LucideIcon::Puzzle)
                                .size(px(14.))
                                .text_color(cx.theme().foreground),
                        )
                        .child(div().text_sm().child(format!(
                            "{} {}",
                            extension.manifest.name, extension.manifest.version
                        ))),
                )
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
        div()
            .id("extensions-scroll")
            .size_full()
            .min_h(px(0.))
            .overflow_y_scrollbar()
            .child(body)
    }

    fn render_toolbar(
        &self,
        toolbar: toolbar::ToolbarButtons,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        h_flex()
            .id("toolbar")
            .gap_1()
            .items_center()
            .px_1()
            // The title bar marks its whole content as a Windows drag caption.
            // Without this, caption hit-testing swallows the button clicks.
            .occlude()
            .child(
                Button::new("menu")
                    .ghost()
                    .cursor_pointer()
                    .small()
                    .icon(icons::lucide(LucideIcon::Menu))
                    .tooltip("Menu")
                    .dropdown_menu(|menu: PopupMenu, _, _| {
                        menu.menu_with_icon(
                            "New File",
                            icons::lucide(LucideIcon::Plus),
                            Box::new(NewFile),
                        )
                        .menu_with_icon(
                            "Save All",
                            icons::lucide(LucideIcon::Save),
                            Box::new(SaveAll),
                        )
                        .separator()
                        .menu_with_icon(
                            "Split Right",
                            icons::lucide(LucideIcon::PanelRight),
                            Box::new(SplitRight),
                        )
                        .menu_with_icon(
                            "Split Down",
                            icons::lucide(LucideIcon::PanelBottom),
                            Box::new(SplitDown),
                        )
                        .menu("Preview", Box::new(TogglePreview))
                        .menu("Open Preview to the Side", Box::new(PreviewToSide))
                        .separator()
                        .menu_with_icon(
                            "Settings",
                            icons::lucide(LucideIcon::Settings),
                            Box::new(OpenSettings),
                        )
                    }),
            )
            .child(
                Button::new("open-folder")
                    .ghost()
                    .cursor_pointer()
                    .small()
                    .icon(icons::lucide(LucideIcon::FolderOpen))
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
                    .icon(icons::lucide(LucideIcon::File))
                    .tooltip("Open File")
                    .on_click(cx.listener(|this, _, window, cx| this.prompt_open_file(window, cx))),
            )
            .child(
                Button::new("save")
                    .ghost()
                    .cursor_pointer()
                    .small()
                    .icon(icons::lucide(LucideIcon::Save))
                    .tooltip("Save")
                    .on_click(cx.listener(|this, _, _, cx| this.save_active(cx))),
            )
            .child(toolbar_separator(cx))
            .child(
                Button::new("split-right")
                    .ghost()
                    .cursor_pointer()
                    .small()
                    .icon(icons::lucide(LucideIcon::Columns2))
                    .tooltip("Split the editor right")
                    .on_click(cx.listener(|this, _, _, cx| this.split_editor(Axis::Right, cx))),
            )
            .child(
                Button::new("split-down")
                    .ghost()
                    .cursor_pointer()
                    .small()
                    .icon(icons::lucide(LucideIcon::Rows2))
                    .tooltip("Split the editor down")
                    .on_click(cx.listener(|this, _, _, cx| this.split_editor(Axis::Down, cx))),
            )
            .child(
                Button::new("format")
                    .ghost()
                    .cursor_pointer()
                    .small()
                    .icon(icons::lucide(LucideIcon::WandSparkles))
                    .tooltip("Format")
                    .disabled(!toolbar.format)
                    .on_click(cx.listener(|this, _, window, cx| this.format_active(window, cx))),
            )
            .child(toolbar_separator(cx))
            .child(
                Button::new("run")
                    .primary()
                    .cursor_pointer()
                    .small()
                    .icon(icons::lucide(LucideIcon::Play))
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
                    .icon(icons::lucide(LucideIcon::Bug))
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
                    .icon(icons::lucide(LucideIcon::Square))
                    .tooltip("Stop")
                    .disabled(!toolbar.stop)
                    .on_click(cx.listener(|this, _, _, cx| this.stop_run(cx))),
            )
            .child(toolbar_separator(cx))
            .child(
                Button::new("toggle-explorer")
                    .ghost()
                    .cursor_pointer()
                    .small()
                    .icon(if self.show_explorer {
                        icons::lucide(LucideIcon::PanelLeftClose)
                    } else {
                        icons::lucide(LucideIcon::PanelLeftOpen)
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
                        icons::lucide(LucideIcon::PanelBottom)
                    } else {
                        icons::lucide(LucideIcon::PanelBottomOpen)
                    })
                    .tooltip("Toggle output")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_output(cx))),
            )
            .child(
                Button::new("compiler")
                    .ghost()
                    .cursor_pointer()
                    .small()
                    .icon(icons::lucide(LucideIcon::Settings))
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
            .min_h(px(0.))
            .overflow_hidden()
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .child(
                div()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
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
                div().flex_1().min_h(px(0.)).overflow_hidden().child(
                    tree(
                        &self.tree_state,
                        move |ix, entry, _selected, _window, cx| {
                            view.update(cx, |_, cx| {
                                let item = entry.item();
                                let path = PathBuf::from(item.id.as_str());
                                let icon = icons::lucide(file_icon(
                                    &path,
                                    entry.is_folder(),
                                    entry.is_expanded(),
                                ))
                                .text_color(cx.theme().sidebar_foreground);
                                let chevron = if entry.is_folder() {
                                    if entry.is_expanded() {
                                        icons::lucide(LucideIcon::ChevronDown)
                                    } else {
                                        icons::lucide(LucideIcon::ChevronRight)
                                    }
                                } else {
                                    icons::lucide(LucideIcon::Minus)
                                };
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
                                                .when_some(color, |this, color| {
                                                    this.text_color(color)
                                                })
                                                .child(item.label.clone()),
                                        ),
                                    )
                                    .on_click(cx.listener({
                                        let item = item.clone();
                                        move |this, _, window, cx| {
                                            if item.is_folder() {
                                                return;
                                            }
                                            this.open_path(
                                                PathBuf::from(item.id.as_str()),
                                                window,
                                                cx,
                                            );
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
                ),
            )
    }

    fn render_center(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.diff_state.is_some() {
            return self.render_diff(cx);
        }
        if self.graph_active {
            return v_flex()
                .size_full()
                .min_h(px(0.))
                .child(self.render_pane_tabs(self.layout.focused, cx))
                .child(
                    div()
                        .flex_1()
                        .min_h(px(0.))
                        .overflow_hidden()
                        .child(self.render_editor(cx)),
                )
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
                        .min_h(px(0.))
                        .min_w(px(0.))
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .min_h(px(0.))
                                .min_w(px(0.))
                                .overflow_hidden()
                                .w(relative(ratio))
                                .child(first),
                        )
                        .child(divider)
                        .child(
                            div()
                                .h_full()
                                .min_h(px(0.))
                                .min_w(px(0.))
                                .overflow_hidden()
                                .flex_1()
                                .child(second),
                        )
                        .into_any_element()
                } else {
                    v_flex()
                        .size_full()
                        .min_h(px(0.))
                        .min_w(px(0.))
                        .overflow_hidden()
                        .child(
                            div()
                                .w_full()
                                .min_h(px(0.))
                                .min_w(px(0.))
                                .overflow_hidden()
                                .h(relative(ratio))
                                .child(first),
                        )
                        .child(divider)
                        .child(
                            div()
                                .w_full()
                                .min_h(px(0.))
                                .min_w(px(0.))
                                .overflow_hidden()
                                .flex_1()
                                .child(second),
                        )
                        .into_any_element()
                }
            }
        }
    }

    fn render_pane(&self, pane_id: u64, cx: &mut Context<Self>) -> AnyElement {
        let focused = self.layout.focused == pane_id;
        v_flex()
            .size_full()
            .min_h(px(0.))
            .border_1()
            .border_color(if focused {
                cx.theme().primary
            } else {
                cx.theme().border
            })
            .child(self.render_pane_tabs(pane_id, cx))
            .child(self.render_preview_bar(pane_id, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_hidden()
                    .child(self.render_pane_body(pane_id, cx)),
            )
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
        if preview_on
            && self.markdown_supported
            && pane_active
                .as_deref()
                .is_some_and(languages::is_markdown_file)
        {
            row = row.child(
                Button::new(("preview-run-all", pane_id))
                    .ghost()
                    .cursor_pointer()
                    .small()
                    .icon(icons::lucide(LucideIcon::Play))
                    .label("Run all")
                    .tooltip("Run every rg and rosegold block")
                    .on_click(cx.listener({
                        let path = pane_active.clone();
                        move |this, _, _, cx| {
                            this.layout.focus(pane_id);
                            if let Some(path) = path.clone() {
                                this.run_markdown(path, None, cx);
                            }
                        }
                    })),
            );
        }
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
            .h(px(36.))
            .px_1()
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
                    .px_3()
                    .h_full()
                    .gap_2()
                    .items_center()
                    .cursor_pointer()
                    .when(active, |this| {
                        this.bg(cx.theme().tab_active)
                            .border_b_2()
                            .border_color(cx.theme().primary)
                    })
                    .when(!active, |this| {
                        this.text_color(cx.theme().muted_foreground)
                            .hover(|this| this.bg(cx.theme().accent))
                    })
                    .active(|this| this.opacity(0.8))
                    .child(
                        icons::lucide(file_icon(&path, false, false))
                            .text_color(cx.theme().foreground),
                    )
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
                        .icon(icons::lucide(LucideIcon::X))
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
                    .child(icons::lucide(LucideIcon::Network).text_color(cx.theme().foreground))
                    .child(div().text_sm().child("Module graph"))
                    .child(
                        Button::new("close-module-graph")
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .compact()
                            .icon(icons::lucide(LucideIcon::X))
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
        if self.settings_tab && self.layout.focused == pane_id {
            row = row.child(
                h_flex()
                    .id(("tab-settings", pane_id))
                    .px_2()
                    .h_full()
                    .gap_1()
                    .items_center()
                    .cursor_pointer()
                    .when(self.settings_active, |this| this.bg(cx.theme().tab_active))
                    .when(!self.settings_active, |this| {
                        this.hover(|this| this.bg(cx.theme().accent))
                    })
                    .child(icons::lucide(LucideIcon::Settings).text_color(cx.theme().foreground))
                    .child(div().text_sm().child("Settings"))
                    .child(
                        Button::new("close-settings")
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .compact()
                            .icon(icons::lucide(LucideIcon::X))
                            .tooltip("Close settings")
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.settings_tab = false;
                                this.settings_active = false;
                                cx.notify();
                            })),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.layout.focus(pane_id);
                        this.sync_active_from_layout();
                        this.settings_active = true;
                        this.graph_active = false;
                        cx.notify();
                    })),
            );
        }
        row
    }

    fn render_pane_body(&self, pane_id: u64, cx: &mut Context<Self>) -> AnyElement {
        if self.settings_active && self.layout.focused == pane_id {
            return self.render_settings_tab(pane_id, cx).into_any_element();
        }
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
                .child("Open a file from the explorer")
                .into_any_element();
        };
        if self.opens_as_image(&path) {
            return self.render_image_viewer(pane_id, &path, cx);
        }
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
            gpui_component::text::TextView::html(("html-preview", pane_id), text).image_source({
                let document = document.clone();
                move |uri| preview::preview_image_source(&document, uri.as_ref())
            })
        } else {
            let blocks = self.markdown_blocks_for_preview(&text);
            let source = text.clone();
            let run_path = path.to_path_buf();
            let entity = cx.entity().downgrade();
            gpui_component::text::TextView::markdown(("md-preview", pane_id), text)
                .image_source({
                    let document = document.clone();
                    move |uri| preview::preview_image_source(&document, uri.as_ref())
                })
                .code_block_actions(move |block, _, _| {
                    markdown_run_button(
                        block.lang(),
                        block.span.map(|span| span.start),
                        &source,
                        &blocks,
                        run_path.clone(),
                        entity.clone(),
                        pane_id,
                    )
                })
        };
        div()
            .id(("preview", pane_id))
            .size_full()
            .min_h(px(0.))
            .overflow_y_scrollbar()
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
            return self
                .render_settings_tab(self.layout.focused, cx)
                .into_any_element();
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
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseUpEvent, window, cx| {
                            if event.modifiers.control || event.modifiers.platform {
                                this.layout.focus(pane_id);
                                this.sync_active_from_layout();
                                this.go_to_definition_at_cursor(window, cx);
                            }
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
            let fingerprint = text_fingerprint(&text);
            let mut cache = self.main_line_cache.borrow_mut();
            if let Some((cached, lines)) = cache.get(&path)
                && *cached == fingerprint
            {
                lines.clone()
            } else {
                let lines = hints::runnable_functions(&text);
                cache.insert(path.clone(), (fingerprint, lines.clone()));
                lines
            }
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
            let run_name = mains
                .iter()
                .find(|item| item.line == line)
                .map(|item| item.name.clone());
            let is_main = run_name.is_some();
            let is_break = breaks.contains(&line);
            let severity = diagnostics.iter().find_map(|diag| {
                if diag.range.start.line as usize == line {
                    Some(diag.severity)
                } else {
                    None
                }
            });
            let has_fix = self
                .quick_fix_lines
                .get(&path)
                .is_some_and(|lines| lines.contains(&line));
            let test_mark = self.test_mark_for(&path, line);
            let mark = if is_main {
                Some(LucideIcon::Play)
            } else if is_break {
                Some(LucideIcon::CircleDot)
            } else if has_fix {
                Some(LucideIcon::Lightbulb)
            } else if matches!(
                severity.flatten(),
                Some(lsp_types::DiagnosticSeverity::ERROR) | None
            ) && severity.is_some()
            {
                Some(LucideIcon::CircleX)
            } else if severity.is_some() {
                Some(LucideIcon::TriangleAlert)
            } else {
                test_mark
            };
            let git_changed = self.line_has_git_mark(&path, line);
            let color = if is_main || mark == Some(LucideIcon::CircleCheck) {
                rgb(0x22c55e)
            } else if is_break
                || mark == Some(LucideIcon::CircleX)
                || mark == Some(LucideIcon::CircleDot)
            {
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
                            .when_some(mark, |this, mark| {
                                this.child(icons::lucide(mark).size(px(14.)).text_color(color))
                            }),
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
                        move |this, _, window, cx| {
                            this.layout.activate(pane_id, &path);
                            this.sync_active_from_layout();
                            if let Some(name) = run_name.clone() {
                                this.run_function(Some(name), cx);
                            } else if has_fix {
                                this.quick_fix_line(line, window, cx);
                            } else if git_changed {
                                this.open_active_diff(cx);
                            } else {
                                this.toggle_breakpoint_line(line, cx);
                            }
                        }
                    }))
                    .context_menu(move |menu, _, _| {
                        menu_line.set(Some(line));
                        menu.menu_with_icon(
                            "Toggle Breakpoint",
                            icons::lucide(LucideIcon::CircleDot),
                            Box::new(ToggleBreakpoint),
                        )
                        .menu_with_icon(
                            "Set Condition",
                            icons::lucide(LucideIcon::Pencil),
                            Box::new(SetBreakpointCondition),
                        )
                        .menu_with_icon(
                            "Clear All Breakpoints",
                            icons::lucide(LucideIcon::Ban),
                            Box::new(ClearBreakpoints),
                        )
                    }),
            );
        }
        column.into_any_element()
    }

    fn render_bottom(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w_full()
            .h(px(self.output_height))
            .min_h(px(0.))
            .bg(cx.theme().muted)
            .child(
                h_flex()
                    .px_2()
                    .py_1()
                    .gap_1()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new("tab-terminal")
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .icon(icons::lucide(LucideIcon::Terminal))
                            .label("Terminal")
                            .when(self.bottom_tab == BottomTab::Terminal, |this| {
                                this.primary()
                            })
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
                            .icon(icons::lucide(LucideIcon::Bug))
                            .label("Debug")
                            .when(self.bottom_tab == BottomTab::Debug, |this| this.primary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.bottom_tab = BottomTab::Debug;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("tab-problems")
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .icon(icons::lucide(LucideIcon::CircleX))
                            .label("Problems")
                            .when(self.bottom_tab == BottomTab::Problems, |this| {
                                this.primary()
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.show_problems(cx))),
                    )
                    .child(
                        Button::new("tab-references")
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .icon(icons::lucide(LucideIcon::Search))
                            .label("References")
                            .when(self.bottom_tab == BottomTab::References, |this| {
                                this.primary()
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.bottom_tab = BottomTab::References;
                                this.show_output = true;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("tab-search")
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .icon(icons::lucide(LucideIcon::Search))
                            .label("Search")
                            .when(self.bottom_tab == BottomTab::Search, |this| this.primary())
                            .on_click(cx.listener(|this, _, _, cx| this.show_search(cx))),
                    )
                    .child(
                        Button::new("tab-tests")
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .icon(icons::lucide(LucideIcon::FlaskConical))
                            .label("Tests")
                            .when(self.bottom_tab == BottomTab::Tests, |this| this.primary())
                            .on_click(cx.listener(|this, _, _, cx| this.show_tests(cx))),
                    )
                    .child(
                        Button::new("tab-repl")
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .icon(icons::lucide(LucideIcon::Terminal))
                            .label("REPL")
                            .when(self.bottom_tab == BottomTab::Repl, |this| this.primary())
                            .on_click(cx.listener(|this, _, _, cx| this.show_repl(cx))),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_hidden()
                    .child(match self.bottom_tab {
                        BottomTab::Terminal => self.render_terminal(cx).into_any_element(),
                        BottomTab::Debug => self.render_debug_console(cx).into_any_element(),
                        BottomTab::Problems => self.render_problems(cx).into_any_element(),
                        BottomTab::References => self.render_references(cx).into_any_element(),
                        BottomTab::Search => self.render_search(cx).into_any_element(),
                        BottomTab::Tests => self.render_tests(cx).into_any_element(),
                        BottomTab::Repl => self.render_repl(cx).into_any_element(),
                    }),
            )
    }

    fn render_terminal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .min_h(px(0.))
            .child(
                div()
                    .id("terminal-output")
                    .flex_1()
                    .min_h(px(0.))
                    .px_2()
                    .overflow_y_scrollbar()
                    .context_menu(|menu, _, _| {
                        menu.menu_with_icon(
                            "Copy",
                            icons::lucide(LucideIcon::Copy),
                            Box::new(CopyTerminal),
                        )
                        .menu_with_icon(
                            "Clear",
                            icons::lucide(LucideIcon::Ban),
                            Box::new(ClearTerminal),
                        )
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
                        .items_center()
                        .child(
                            icons::lucide(LucideIcon::CircleDot)
                                .size(px(12.))
                                .text_color(rgb(0xef4444)),
                        )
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
            .min_h(px(0.))
            .px_2()
            .gap_2()
            .overflow_y_scrollbar()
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
            .size_full()
            .min_h(px(0.))
            .child(
                div()
                    .id("debug-output")
                    .flex_1()
                    .min_h(px(0.))
                    .px_2()
                    .overflow_y_scrollbar()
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
                    .size_full()
                    .min_h(px(0.))
                    .px_2()
                    .gap_1()
                    .overflow_y_scrollbar();
                body = body.child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .child(
                            icons::lucide(LucideIcon::GitBranch)
                                .size(px(14.))
                                .text_color(cx.theme().foreground),
                        )
                        .child(div().text_xs().child(format!("Branch: {branch}"))),
                );
                body = body.child(div().text_xs().child("Staged"));
                if staged.is_empty() {
                    body = body.child(div().text_xs().child("None"));
                }
                for (ix, path) in staged.iter().enumerate() {
                    let rel = path.clone();
                    body = body.child(
                        h_flex()
                            .gap_2()
                            .child(
                                icons::lucide(file_icon(Path::new(path), false, false))
                                    .size(px(14.))
                                    .text_color(cx.theme().foreground),
                            )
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
                            .child(
                                icons::lucide(file_icon(Path::new(path), false, false))
                                    .size(px(14.))
                                    .text_color(cx.theme().foreground),
                            )
                            .child(
                                div()
                                    .id(("git-diff", ix))
                                    .text_sm()
                                    .cursor_pointer()
                                    .child(format!("{mark}  {path}"))
                                    .on_click(cx.listener({
                                        let rel = path.clone();
                                        move |this, _, _, cx| this.open_diff_for(&rel, cx)
                                    })),
                            )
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

    fn refresh_compiler_features(&mut self) {
        if let CompilerLookup::Found(found) = &self.compiler {
            self.test_supported = crate::testrun::json_supported(&found.path);
            self.repl_supported = crate::repl::repl_supported(&found.path);
            self.markdown_supported = markdown_run::compiler_supports_markdown(&found.path);
        } else {
            self.test_supported = false;
            self.repl_supported = false;
            self.markdown_supported = false;
        }
    }

    fn show_tests(&mut self, cx: &mut Context<Self>) {
        self.show_output = true;
        self.bottom_tab = BottomTab::Tests;
        if let Some(root) = self.workspace.root.clone() {
            self.discovered_tests = crate::testrun::discover(&root);
        }
        if !self.test_supported {
            self.test_status = "This compiler does not support `rosegold test --json`.".into();
        }
        cx.notify();
    }

    fn run_tests(
        &mut self,
        target: Option<PathBuf>,
        filter: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.workspace.root.clone() else {
            self.test_status = "Open a folder to run tests.".into();
            cx.notify();
            return;
        };
        let CompilerLookup::Found(found) = self.compiler.clone() else {
            self.test_status = "Compiler missing.".into();
            cx.notify();
            return;
        };
        if !self.test_supported {
            self.test_status = "This compiler does not support `rosegold test --json`.".into();
            cx.notify();
            return;
        }
        self.test_status = "Running tests…".into();
        self.show_output = true;
        self.bottom_tab = BottomTab::Tests;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn({
                    let compiler = found.path.clone();
                    async move {
                        crate::testrun::run(&compiler, &root, target.as_deref(), filter.as_deref())
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(report) => {
                        this.test_status =
                            format!("{} passed, {} failed", report.passed, report.failed);
                        this.test_report = Some(report);
                    }
                    Err(err) => this.test_status = err,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn show_repl(&mut self, cx: &mut Context<Self>) {
        self.show_output = true;
        self.bottom_tab = BottomTab::Repl;
        if !self.repl_supported {
            self.repl_output = "This compiler does not provide `rosegold repl`.".into();
            cx.notify();
            return;
        }
        if self.repl_session.is_none() {
            self.start_repl(cx);
        }
        cx.notify();
    }

    fn start_repl(&mut self, cx: &mut Context<Self>) {
        let CompilerLookup::Found(found) = self.compiler.clone() else {
            self.repl_output = "Compiler missing.".into();
            return;
        };
        match crate::repl::ReplSession::start(&found.path, self.workspace.root.as_deref()) {
            Ok(session) => {
                self.repl_session = Some(session);
                self.repl_output.push_str("RoseGold REPL\n");
            }
            Err(err) => self.repl_output = err,
        }
        self.poll_repl(cx);
    }

    fn poll_repl(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                let keep = this
                    .update(cx, |this, cx| {
                        let Some(session) = this.repl_session.as_ref() else {
                            return false;
                        };
                        let mut changed = false;
                        while let Ok(line) = session.lines.try_recv() {
                            this.repl_output.push_str(&line);
                            this.repl_output.push('\n');
                            changed = true;
                        }
                        if changed {
                            cx.notify();
                        }
                        this.bottom_tab == BottomTab::Repl
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    fn submit_repl(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.repl_input.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        if !crate::repl::input_complete(&text) {
            self.repl_output.push_str("…\n");
            cx.notify();
            return;
        }
        if self.repl_session.is_none() {
            self.start_repl(cx);
        }
        self.repl_output.push_str(&format!("> {text}\n"));
        if let Some(session) = self.repl_session.as_mut() {
            if let Err(err) = session.send(&text) {
                self.repl_output.push_str(&err);
                self.repl_output.push('\n');
            }
        }
        self.repl_history.push(text);
        self.repl_history_ix = None;
        self.repl_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        cx.notify();
    }

    fn clear_repl(&mut self, cx: &mut Context<Self>) {
        self.repl_output.clear();
        cx.notify();
    }

    fn open_diff_for(&mut self, rel: &str, cx: &mut Context<Self>) {
        let Some(root) = self.git_root() else {
            self.status = "Open a git repository to view a diff.".into();
            cx.notify();
            return;
        };
        match crate::gitdiff::working_tree_patch(&root, rel) {
            Ok(patch) if patch.trim().is_empty() => {
                self.status = format!("No working-tree changes in {rel}");
                self.diff_state = None;
            }
            Ok(patch) => match gpui_component::diff::DiffFile::parse(&patch) {
                Ok(files) => {
                    let mode = if self.diff_inline {
                        gpui_component::diff::DiffMode::Unified
                    } else {
                        gpui_component::diff::DiffMode::Split
                    };
                    let state = cx
                        .new(|cx| gpui_component::diff::DiffState::new(files, cx).with_mode(mode));
                    self.diff_state = Some(state);
                    self.diff_title = rel.to_string();
                    self.settings_active = false;
                }
                Err(err) => self.status = format!("Could not parse diff: {err}"),
            },
            Err(err) => self.status = err,
        }
        cx.notify();
    }

    fn git_root(&self) -> Option<PathBuf> {
        match &self.git {
            git::RepoState::Ready { root, .. } => Some(root.clone()),
            _ => None,
        }
    }

    fn open_active_diff(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.workspace.active_tab() else {
            return;
        };
        let Some(root) = self.git_root() else {
            self.status = "Not a git repository.".into();
            cx.notify();
            return;
        };
        let Some(rel) = crate::gitdiff::repo_relative(&root, &tab.path) else {
            return;
        };
        self.open_diff_for(&rel, cx);
    }

    fn toggle_blame(&mut self, cx: &mut Context<Self>) {
        self.settings.inline_blame = !self.settings.inline_blame;
        self.persist_settings();
        self.refresh_blame(cx);
        cx.notify();
    }

    fn refresh_blame(&mut self, cx: &mut Context<Self>) {
        if !self.settings.inline_blame {
            self.blame_text.clear();
            return;
        }
        let Some(tab) = self.workspace.active_tab() else {
            self.blame_text.clear();
            return;
        };
        let Some(root) = self.git_root() else {
            self.blame_text = "Not a git repository".into();
            return;
        };
        let Some(rel) = crate::gitdiff::repo_relative(&root, &tab.path) else {
            return;
        };
        let line = self
            .active_editor()
            .map(|editor| editor.read(cx).cursor_position().line + 1)
            .unwrap_or(1) as usize;
        match crate::gitdiff::blame_line(&root, &rel, line.max(1)) {
            Ok(blame) => {
                self.blame_text =
                    format!("{} · {} · {}", blame.author, blame.relative, blame.summary);
            }
            Err(_) => self.blame_text = "No blame".into(),
        }
    }

    fn apply_theme(&self, cx: &mut App) {
        let mode = if self.settings.theme == "light" {
            gpui_component::ThemeMode::Light
        } else {
            gpui_component::ThemeMode::Dark
        };
        gpui_component::Theme::change(mode, None, cx);
    }

    fn set_theme(&mut self, theme: &str, cx: &mut Context<Self>) {
        self.settings.theme = theme.to_string();
        self.persist_settings();
        self.apply_theme(cx);
        cx.notify();
    }

    fn set_autosave(&mut self, mode: &str, cx: &mut Context<Self>) {
        self.settings.autosave = mode.to_string();
        self.persist_settings();
        cx.notify();
    }

    fn schedule_autosave(&mut self, cx: &mut Context<Self>) {
        if self.settings.autosave != "delay" {
            return;
        }
        self.autosave_gen = self.autosave_gen.wrapping_add(1);
        let generation = self.autosave_gen;
        let delay = self.settings.autosave_delay_ms.max(200);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(delay))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.autosave_gen == generation {
                    this.save_all_quiet(cx);
                }
            });
        })
        .detach();
    }

    fn save_all_quiet(&mut self, cx: &mut Context<Self>) {
        for ix in 0..self.workspace.tabs.len() {
            if self.workspace.tabs[ix].dirty() {
                let _ = self.save_index(ix, cx);
            }
        }
        self.save_session(cx);
    }

    fn save_session(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.workspace.root.clone() else {
            return;
        };
        let mut session = crate::session::Session {
            show_explorer: self.show_explorer,
            show_output: self.show_output,
            explorer_width: self.explorer_width as u32,
            output_height: self.output_height as u32,
            activity: self.activity.id().to_string(),
            bottom_tab: match self.bottom_tab {
                BottomTab::Terminal => "terminal",
                BottomTab::Debug => "debug",
                BottomTab::Problems => "problems",
                BottomTab::References => "references",
                BottomTab::Search => "search",
                BottomTab::Tests => "tests",
                BottomTab::Repl => "repl",
            }
            .into(),
            cursors: HashMap::new(),
            breakpoints: self.breakpoints.clone(),
        };
        for (ix, tab) in self.workspace.tabs.iter().enumerate() {
            if let Some(editor) = self.editors.get(ix) {
                let state = editor.read(cx);
                let pos = state.cursor_position();
                let scroll = state.scroll_offset();
                session.cursors.insert(
                    crate::session::path_key(&tab.path),
                    crate::session::CursorPos {
                        line: pos.line,
                        character: pos.character,
                        scroll_x: f32::from(scroll.x),
                        scroll_y: f32::from(scroll.y),
                    },
                );
            }
        }
        let _ = session.save(&root);
        self.save_layout();
    }

    fn restore_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.workspace.root.clone() else {
            return;
        };
        let session = crate::session::Session::load(&root);
        if crate::session::session_path(&root).is_file() {
            self.show_explorer = session.show_explorer;
            self.show_output = session.show_output;
            if session.explorer_width > 0 {
                self.explorer_width = session.explorer_width as f32;
            }
            if session.output_height > 0 {
                self.output_height = session.output_height as f32;
            }
            self.activity = match session.activity.as_str() {
                "source-control" => ActivityView::SourceControl,
                "debug" => ActivityView::Debug,
                "outline" => ActivityView::Outline,
                "extensions" => ActivityView::Extensions,
                "settings" => ActivityView::Settings,
                _ => ActivityView::Explorer,
            };
            self.bottom_tab = match session.bottom_tab.as_str() {
                "debug" => BottomTab::Debug,
                "problems" => BottomTab::Problems,
                "references" => BottomTab::References,
                "search" => BottomTab::Search,
                "tests" => BottomTab::Tests,
                "repl" => BottomTab::Repl,
                _ => BottomTab::Terminal,
            };
            self.breakpoints = session.breakpoints;
        }
        for (ix, tab) in self.workspace.tabs.iter().enumerate() {
            let Some(cursor) = session.cursors.get(&crate::session::path_key(&tab.path)) else {
                continue;
            };
            if let Some(editor) = self.editors.get(ix).cloned() {
                editor.update(cx, |state, cx| {
                    state.set_cursor_position(
                        Position::new(cursor.line, cursor.character),
                        window,
                        cx,
                    );
                    state.set_scroll_offset(
                        gpui::point(px(cursor.scroll_x), px(cursor.scroll_y)),
                        cx,
                    );
                });
            }
        }
        self.session_ready = true;
    }

    fn begin_rebind(&mut self, id: String, cx: &mut Context<Self>) {
        self.recording_binding = Some(id);
        self.status = "Press the new shortcut. Escape cancels.".into();
        cx.notify();
    }

    fn handle_rebind_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.recording_binding.clone() else {
            return false;
        };
        if event.keystroke.key == "escape" {
            self.recording_binding = None;
            self.status = "Rebind cancelled".into();
            cx.notify();
            return true;
        }
        let mods = event.keystroke.modifiers;
        let Some(chord) = crate::keybindings::chord_from_key(
            &event.keystroke.key,
            mods.control,
            mods.alt,
            mods.shift,
            mods.platform,
        ) else {
            return true;
        };
        if let Some(other) = self.settings.keybindings.conflict(&id, &chord) {
            self.status = format!("{chord} is already bound to {other}");
            cx.notify();
            return true;
        }
        self.settings.keybindings.set(&id, &chord);
        self.persist_settings();
        bind_keybinding_overrides(cx, &self.settings.keybindings);
        self.recording_binding = None;
        self.status = format!("Bound {id} to {chord}");
        cx.notify();
        true
    }

    fn render_tests(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = v_flex()
            .id("test-tree")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scrollbar()
            .px_2();
        let mut current = PathBuf::new();
        for (ix, test) in self.discovered_tests.iter().enumerate() {
            if test.file != current {
                current = test.file.clone();
                let file = test.file.clone();
                list = list.child(
                    h_flex()
                        .gap_2()
                        .child(div().text_sm().child(test.file.display().to_string()))
                        .child(
                            Button::new(("run-file", ix))
                                .ghost()
                                .cursor_pointer()
                                .small()
                                .label("Run file")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.run_tests(Some(file.clone()), None, cx);
                                })),
                        ),
                );
            }
            let mark = self
                .test_report
                .as_ref()
                .and_then(|report| report.tests.iter().find(|case| case.name == test.name));
            let (mark_icon, mark_color, label) = match mark {
                Some(case) if case.ok => (
                    Some(LucideIcon::CircleCheck),
                    rgb(0x22c55e),
                    test.name.clone(),
                ),
                Some(case) => (
                    Some(LucideIcon::CircleX),
                    rgb(0xef4444),
                    format!("{} — {}", test.name, case.message),
                ),
                None => (None, rgb(0x22c55e), test.name.clone()),
            };
            let file = test.file.clone();
            let line = test.line.saturating_sub(1) as u32;
            let name = test.name.clone();
            list = list.child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .when_some(mark_icon, |this, icon| {
                        this.child(icons::lucide(icon).size(px(14.)).text_color(mark_color))
                    })
                    .child(
                        div()
                            .id(("test-jump", ix))
                            .flex_1()
                            .text_xs()
                            .cursor_pointer()
                            .child(label)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.jump_to_test(file.clone(), line, window, cx);
                            })),
                    )
                    .child(
                        Button::new(("run-one", ix))
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .label("Run")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.run_tests(None, Some(name.clone()), cx);
                            })),
                    ),
            );
        }
        v_flex()
            .size_full()
            .min_h(px(0.))
            .child(
                h_flex()
                    .gap_1()
                    .px_2()
                    .child(
                        Button::new("run-all-tests")
                            .primary()
                            .small()
                            .label("Run all")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.run_tests(None, None, cx);
                            })),
                    )
                    .child(div().text_xs().child(self.test_status.clone())),
            )
            .child(list)
    }

    fn jump_to_test(
        &mut self,
        path: PathBuf,
        line: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_path(path, window, cx);
        if let Some(editor) = self.active_editor() {
            editor.update(cx, |state, cx| {
                state.set_cursor_position(Position::new(line, 0), window, cx);
            });
        }
    }

    fn render_repl(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .min_h(px(0.))
            .child(
                div()
                    .id("repl-output")
                    .flex_1()
                    .min_h(px(0.))
                    .px_2()
                    .overflow_y_scrollbar()
                    .child(self.repl_output.clone()),
            )
            .child(
                h_flex()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .child(div().flex_1().child(Input::new(&self.repl_input).small()))
                    .child(
                        Button::new("repl-run")
                            .primary()
                            .small()
                            .label("Run")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_repl(window, cx);
                            })),
                    )
                    .child(
                        Button::new("repl-clear")
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .label("Clear")
                            .on_click(cx.listener(|this, _, _, cx| this.clear_repl(cx))),
                    ),
            )
    }

    fn render_diff(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = self.diff_state.clone() else {
            return div().into_any_element();
        };
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .child(div().flex_1().text_sm().child(self.diff_title.clone()))
                    .child(
                        Button::new("diff-split")
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .label("Side by side")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.diff_inline = false;
                                if let Some(state) = this.diff_state.clone() {
                                    state.update(cx, |state, cx| {
                                        state.set_mode(gpui_component::diff::DiffMode::Split, cx);
                                    });
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("diff-inline")
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .label("Inline")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.diff_inline = true;
                                if let Some(state) = this.diff_state.clone() {
                                    state.update(cx, |state, cx| {
                                        state.set_mode(gpui_component::diff::DiffMode::Unified, cx);
                                    });
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("diff-close")
                            .ghost()
                            .cursor_pointer()
                            .small()
                            .label("Close")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.diff_state = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .child(gpui_component::diff::Diff::new(&state).h_full()),
            )
            .into_any_element()
    }

    fn render_settings_tab(&self, pane_id: u64, cx: &mut Context<Self>) -> impl IntoElement {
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

        let keybindings = self.render_keybindings(cx);
        div()
            .id(("settings-tab", pane_id))
            .flex_1()
            .h_full()
            .min_h(px(0.))
            .bg(cx.theme().background)
            .p_4()
            .overflow_y_scrollbar()
            .id(("settings-scroll", pane_id))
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
                        "Appearance",
                        v_flex()
                            .gap_2()
                            .child(
                                ButtonGroup::new("theme-choice")
                                    .outline()
                                    .child(Button::new("theme-dark").label("Dark").selected(
                                        theme_choice_selected(&self.settings.theme, "dark"),
                                    ))
                                    .child(Button::new("theme-light").label("Light").selected(
                                        theme_choice_selected(&self.settings.theme, "light"),
                                    ))
                                    .on_click(cx.listener(|this, clicks: &Vec<usize>, _, cx| {
                                        if clicks.contains(&0) {
                                            this.set_theme("dark", cx);
                                        } else if clicks.contains(&1) {
                                            this.set_theme("light", cx);
                                        }
                                    })),
                            )
                            .child(
                                ButtonGroup::new("blame-choice")
                                    .outline()
                                    .child(
                                        Button::new("blame-on")
                                            .label("Blame on")
                                            .selected(self.settings.inline_blame),
                                    )
                                    .child(
                                        Button::new("blame-off")
                                            .label("Blame off")
                                            .selected(!self.settings.inline_blame),
                                    )
                                    .on_click(cx.listener(|this, clicks: &Vec<usize>, _, cx| {
                                        let want_on = clicks.contains(&0);
                                        if this.settings.inline_blame != want_on {
                                            this.toggle_blame(cx);
                                        }
                                    })),
                            ),
                        cx,
                    ))
                    .child(settings_section(
                        "Auto-save",
                        ButtonGroup::new("autosave-choice")
                            .outline()
                            .child(
                                Button::new("autosave-off").label("Off").selected(
                                    autosave_choice_selected(&self.settings.autosave, "off"),
                                ),
                            )
                            .child(Button::new("autosave-delay").label("After delay").selected(
                                autosave_choice_selected(&self.settings.autosave, "delay"),
                            ))
                            .child(
                                Button::new("autosave-focus")
                                    .label("On focus change")
                                    .selected(autosave_choice_selected(
                                        &self.settings.autosave,
                                        "focus",
                                    )),
                            )
                            .on_click(cx.listener(|this, clicks: &Vec<usize>, _, cx| {
                                if clicks.contains(&0) {
                                    this.set_autosave("off", cx);
                                } else if clicks.contains(&1) {
                                    this.set_autosave("delay", cx);
                                } else if clicks.contains(&2) {
                                    this.set_autosave("focus", cx);
                                }
                            })),
                        cx,
                    ))
                    .child(settings_section("Keybindings", keybindings, cx))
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

fn theme_choice_selected(theme: &str, choice: &str) -> bool {
    if choice == "light" {
        theme == "light"
    } else {
        theme != "light"
    }
}

fn autosave_choice_selected(mode: &str, choice: &str) -> bool {
    let current = match mode {
        "delay" | "focus" => mode,
        _ => "off",
    };
    current == choice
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

fn path_hash(path: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    hasher.finish()
}

fn project_files(root: &Path) -> Vec<PathBuf> {
    let ignore = Ignore::load(root);
    let mut files = Vec::new();
    collect_files(root, root, &ignore, &mut files);
    files
}

fn collect_files(root: &Path, dir: &Path, ignore: &Ignore, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let is_dir = path.is_dir();
        if ignore.ignored(&rel, is_dir) {
            continue;
        }
        if is_dir {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name == ".git" || name == "target" || name == "node_modules" {
                continue;
            }
            collect_files(root, &path, ignore, out);
        } else {
            out.push(path);
        }
    }
}

/// Bind user keybinding overrides on top of the defaults.
pub fn bind_keybinding_overrides(
    cx: &mut App,
    overrides: &crate::keybindings::KeybindingOverrides,
) {
    for item in crate::keybindings::commands() {
        let chord = overrides.chord_for(item.id);
        if chord == item.default {
            continue;
        }
        let action: Box<dyn gpui::Action> = match item.id {
            "open-folder" => Box::new(OpenFolder),
            "open-file" => Box::new(OpenFile),
            "new-file" => Box::new(NewFile),
            "save" => Box::new(Save),
            "save-all" => Box::new(SaveAll),
            "format" => Box::new(Format),
            "run" => Box::new(Run),
            "debug" => Box::new(Debug),
            "stop" => Box::new(Stop),
            "toggle-breakpoint" => Box::new(ToggleBreakpoint),
            "settings" => Box::new(OpenSettings),
            "split-right" => Box::new(SplitRight),
            "split-down" => Box::new(SplitDown),
            "toggle-explorer" => Box::new(ToggleExplorer),
            "toggle-output" => Box::new(ToggleOutput),
            "quick-open" => Box::new(QuickOpen),
            "search" => Box::new(ProjectSearch),
            "problems" => Box::new(ShowProblems),
            "references" => Box::new(FindReferences),
            "definition" => Box::new(GoToDefinition),
            "rename" => Box::new(RenameSymbol),
            "quick-fix" => Box::new(QuickFix),
            "tests" => Box::new(ShowTests),
            "repl" => Box::new(OpenRepl),
            "diff" => Box::new(OpenDiff),
            "blame" => Box::new(ToggleBlame),
            _ => continue,
        };
        if let Ok(binding) = KeyBinding::load(&chord, action, None, false, None, cx) {
            cx.bind_keys([binding]);
        }
    }
}

fn collect_project_diagnostics(
    lsp: &LspClient,
    root: Option<PathBuf>,
    open: Vec<(PathBuf, String)>,
) -> Vec<(String, Vec<lsp_types::Diagnostic>)> {
    if lsp.capabilities().workspace_diagnostic
        && let Ok(items) = lsp.workspace_diagnostics()
        && !items.is_empty()
    {
        return items;
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (path, text) in &open {
        seen.insert(path.clone());
        let diagnostics = lsp.diagnostics_after_open(path, text);
        out.push((path_to_uri(path), diagnostics));
    }
    if let Some(root) = root {
        for path in project_files(&root) {
            if !file_tree::is_rosegold_file(&path) || seen.contains(&path) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let diagnostics = lsp.diagnostics_after_open(&path, &text);
            if !diagnostics.is_empty() {
                out.push((path_to_uri(&path), diagnostics));
            }
        }
    }
    // Also include anything the server already published.
    for (uri, diagnostics) in lsp.all_diagnostics() {
        if !out.iter().any(|(item, _)| item == &uri) && !diagnostics.is_empty() {
            out.push((uri, diagnostics));
        }
    }
    out
}

pub fn open_main_window(launch: Launch, cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitleBar::title_bar_options()),
            app_id: Some("rgide".into()),
            icon: crate::app_icon::window_icon(),
            ..Default::default()
        },
        |window, cx| {
            let view = cx.new(|cx| RgideApp::new(launch, window, cx));
            cx.new(|cx| Root::new(view, window, cx))
        },
    )
    .detach_and_log_err(cx);
}

#[cfg(test)]
mod settings_choice_tests {
    use super::{autosave_choice_selected, theme_choice_selected};

    #[test]
    fn appearance_and_autosave_choices_mark_the_active_option() {
        assert!(theme_choice_selected("dark", "dark"));
        assert!(!theme_choice_selected("dark", "light"));
        assert!(theme_choice_selected("light", "light"));
        assert!(!theme_choice_selected("light", "dark"));
        assert!(theme_choice_selected("", "dark"));

        assert!(autosave_choice_selected("off", "off"));
        assert!(autosave_choice_selected("delay", "delay"));
        assert!(autosave_choice_selected("focus", "focus"));
        assert!(!autosave_choice_selected("delay", "off"));
        assert!(autosave_choice_selected("unknown", "off"));
    }

    #[test]
    fn hover_word_range_covers_the_identifier_under_the_pointer() {
        let source = "fn greet(name: String) {\n    print(name);\n}\n";
        let greet = source.find("greet").unwrap();
        assert_eq!(
            super::identifier_range(source, greet + 2),
            Some(greet..greet + 5)
        );
        assert_eq!(
            super::identifier_at(source, greet + 2).as_deref(),
            Some("greet")
        );
        let space = source.find("    print").unwrap() + 1;
        assert_eq!(super::identifier_range(source, space), None);
        let rope = super::Rope::from_str(source);
        assert_eq!(
            super::identifier_range_in_rope(&rope, greet + 2),
            Some(greet..greet + 5)
        );
        assert_eq!(
            super::text_fingerprint(source),
            super::text_fingerprint(source)
        );
        assert_ne!(
            super::text_fingerprint(source),
            super::text_fingerprint("fn other() {}")
        );
        assert_eq!(
            super::rope_fingerprint(&rope),
            super::rope_fingerprint(&rope)
        );
    }
}

impl RgideApp {
    fn opens_as_image(&self, path: &Path) -> bool {
        image_view::is_image_path(path) && !self.svg_as_text.contains(path)
    }

    fn active_image_path(&self) -> Option<PathBuf> {
        let path = self.workspace.active_tab()?.path.clone();
        self.opens_as_image(&path).then_some(path)
    }

    fn open_image_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.root.is_none()
            && let Some(parent) = path.parent()
        {
            self.open_folder_path(parent.to_path_buf(), window, cx);
        }
        self.open_image_document(path.clone(), window, cx);
        if let Some(ix) = self.tab_index(&path) {
            self.workspace.active = Some(ix);
            self.layout.open_in_focused(path.clone());
        }
        self.graph_active = false;
        self.settings_active = false;
        self.remember_recent(path);
        self.save_layout();
        cx.notify();
    }

    fn open_image_document(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab_index(&path).is_some() {
            self.start_image_probe(path, cx);
            return;
        }
        let ix = self.workspace.open_file_with_ending(
            path.clone(),
            String::new(),
            crate::text::LineEnding::Lf,
        );
        if ix >= self.editors.len() {
            let editor = self.make_editor(path.clone(), String::new(), window, cx);
            self.editors.push(editor);
        }
        self.image_tabs.entry(path.clone()).or_insert(ImageTab {
            zoom: None,
            pan_x: 0.0,
            pan_y: 0.0,
            drag: None,
            meta: ImageLoad::Loading,
            generation: 0,
            viewport: (0.0, 0.0),
            seen_modified: None,
        });
        self.start_image_probe(path, cx);
    }

    fn start_image_probe(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let modified = std::fs::metadata(&path)
            .ok()
            .and_then(|meta| meta.modified().ok());
        if let Some(tab) = self.image_tabs.get_mut(&path) {
            tab.meta = ImageLoad::Loading;
            tab.seen_modified = modified;
        }
        cx.spawn(async move |this, cx| {
            let probe_path = path.clone();
            let result = cx
                .background_spawn(async move { image_view::probe(&probe_path) })
                .await;
            this.update(cx, |this, cx| {
                if let Some(tab) = this.image_tabs.get_mut(&path) {
                    tab.meta = match result {
                        Ok(meta) => ImageLoad::Ready(meta),
                        Err(err) => ImageLoad::Failed(err),
                    };
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn reload_changed_images(&mut self, cx: &mut Context<Self>) {
        if self.image_checked_at.elapsed() < Duration::from_millis(800) {
            return;
        }
        self.image_checked_at = Instant::now();
        let paths: Vec<PathBuf> = self.image_tabs.keys().cloned().collect();
        for path in paths {
            let modified = std::fs::metadata(&path)
                .ok()
                .and_then(|meta| meta.modified().ok());
            let previous = self.image_tabs.get(&path).and_then(|tab| tab.seen_modified);
            let loading = self
                .image_tabs
                .get(&path)
                .is_some_and(|tab| matches!(tab.meta, ImageLoad::Loading));
            if !loading && modified != previous {
                gpui::ImageSource::from(path.clone()).remove_asset(cx);
                if let Some(tab) = self.image_tabs.get_mut(&path) {
                    tab.generation = tab.generation.wrapping_add(1);
                }
                self.start_image_probe(path, cx);
            }
        }
    }

    fn image_status_label(&self, cx: &App) -> String {
        let Some(path) = self.active_image_path() else {
            return self.cursor_label(cx);
        };
        let Some(tab) = self.image_tabs.get(&path) else {
            return "Image".into();
        };
        match &tab.meta {
            ImageLoad::Loading => "Loading image…".into(),
            ImageLoad::Failed(err) => err.clone(),
            ImageLoad::Ready(meta) => {
                let zoom = match tab.zoom {
                    None => {
                        let scale = image_view::fit_scale(
                            meta.width,
                            meta.height,
                            tab.viewport.0,
                            tab.viewport.1,
                        );
                        format!("Fit ({:.0}%)", scale * 100.0)
                    }
                    Some(scale) => format!("{:.0}%", scale * 100.0),
                };
                format!(
                    "{}×{}  {}  {zoom}",
                    meta.width,
                    meta.height,
                    image_view::format_bytes(meta.bytes)
                )
            }
        }
    }

    fn zoom_active_image(&mut self, zoom_in: bool, cx: &mut Context<Self>) {
        let Some(path) = self.active_image_path() else {
            return;
        };
        self.zoom_image(&path, zoom_in, cx);
    }

    fn set_active_image_zoom(&mut self, zoom: Option<f32>, cx: &mut Context<Self>) {
        let Some(path) = self.active_image_path() else {
            return;
        };
        if let Some(tab) = self.image_tabs.get_mut(&path) {
            tab.zoom = zoom;
            tab.pan_x = 0.0;
            tab.pan_y = 0.0;
        }
        cx.notify();
    }

    fn zoom_image(&mut self, path: &Path, zoom_in: bool, cx: &mut Context<Self>) {
        let Some(tab) = self.image_tabs.get(path) else {
            return;
        };
        let fit = match &tab.meta {
            ImageLoad::Ready(meta) => {
                image_view::fit_scale(meta.width, meta.height, tab.viewport.0, tab.viewport.1)
            }
            _ => 1.0,
        };
        let next = if zoom_in {
            image_view::zoom_in(tab.zoom, fit)
        } else {
            image_view::zoom_out(tab.zoom, fit)
        };
        if let Some(tab) = self.image_tabs.get_mut(path) {
            tab.zoom = next;
        }
        cx.notify();
    }

    fn open_svg_as_text(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.svg_as_text.insert(path.clone());
        self.image_tabs.remove(&path);
        if let Some(ix) = self.tab_index(&path) {
            if let Ok((text, ending)) = read_normalized(&path) {
                if let Some(editor) = self.editors.get(ix).cloned() {
                    editor.update(cx, |state, cx| {
                        state.set_value(text.clone(), window, cx);
                    });
                }
                if let Some(tab) = self.workspace.tabs.get_mut(ix) {
                    tab.saved_text = text.clone();
                    tab.current_text = text;
                    tab.line_ending = ending;
                }
            }
        } else {
            self.open_path(path, window, cx);
            return;
        }
        cx.notify();
    }

    fn render_image_viewer(&self, pane_id: u64, path: &Path, cx: &mut Context<Self>) -> AnyElement {
        let tab = self.image_tabs.get(path).cloned().unwrap_or(ImageTab {
            zoom: None,
            pan_x: 0.0,
            pan_y: 0.0,
            drag: None,
            meta: ImageLoad::Loading,
            generation: 0,
            viewport: (0.0, 0.0),
            seen_modified: None,
        });
        let path_buf = path.to_path_buf();
        let svg = image_view::is_svg_path(path);
        let toolbar = h_flex()
            .gap_1()
            .px_2()
            .py_1()
            .child(
                Button::new(("image-zoom-out", pane_id))
                    .ghost()
                    .small()
                    .label("−")
                    .tooltip("Zoom out")
                    .on_click({
                        let path = path_buf.clone();
                        cx.listener(move |this, _, _, cx| this.zoom_image(&path, false, cx))
                    }),
            )
            .child(
                Button::new(("image-zoom-100", pane_id))
                    .ghost()
                    .small()
                    .label("100%")
                    .tooltip("Actual size")
                    .on_click({
                        let path = path_buf.clone();
                        cx.listener(move |this, _, _, cx| {
                            if let Some(tab) = this.image_tabs.get_mut(&path) {
                                tab.zoom = Some(1.0);
                                tab.pan_x = 0.0;
                                tab.pan_y = 0.0;
                            }
                            cx.notify();
                        })
                    }),
            )
            .child(
                Button::new(("image-zoom-in", pane_id))
                    .ghost()
                    .small()
                    .label("+")
                    .tooltip("Zoom in")
                    .on_click({
                        let path = path_buf.clone();
                        cx.listener(move |this, _, _, cx| this.zoom_image(&path, true, cx))
                    }),
            )
            .child(
                Button::new(("image-zoom-fit", pane_id))
                    .ghost()
                    .small()
                    .label("Fit")
                    .tooltip("Fit to window")
                    .on_click({
                        let path = path_buf.clone();
                        cx.listener(move |this, _, _, cx| {
                            if let Some(tab) = this.image_tabs.get_mut(&path) {
                                tab.zoom = None;
                                tab.pan_x = 0.0;
                                tab.pan_y = 0.0;
                            }
                            cx.notify();
                        })
                    }),
            )
            .when(svg, |this| {
                this.child(
                    Button::new(("image-open-text", pane_id))
                        .ghost()
                        .small()
                        .label("Open as text")
                        .tooltip("Open this SVG in the text editor")
                        .on_click({
                            let path = path_buf.clone();
                            cx.listener(move |this, _, window, cx| {
                                this.open_svg_as_text(path.clone(), window, cx)
                            })
                        }),
                )
            });

        let body = match &tab.meta {
            ImageLoad::Loading => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child("Loading image…")
                .into_any_element(),
            ImageLoad::Failed(err) => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .child(format!("Could not show this image. {err}"))
                .into_any_element(),
            ImageLoad::Ready(meta) => {
                let scale = tab.zoom.unwrap_or_else(|| {
                    image_view::fit_scale(meta.width, meta.height, tab.viewport.0, tab.viewport.1)
                });
                let width = meta.width as f32 * scale;
                let height = meta.height as f32 * scale;
                let generation = tab.generation;
                let view_w = tab.viewport.0;
                let view_h = tab.viewport.1;
                let pan_x = if tab.zoom.is_none() {
                    ((view_w - width) / 2.0).max(0.0)
                } else {
                    tab.pan_x
                };
                let pan_y = if tab.zoom.is_none() {
                    ((view_h - height) / 2.0).max(0.0)
                } else {
                    tab.pan_y
                };
                let path_for_view = path_buf.clone();
                let view = cx.entity();
                div()
                    .id(("image-stage", pane_id))
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_hidden()
                    .relative()
                    .child(
                        canvas(move |bounds, _, _| bounds, {
                            let path = path_for_view.clone();
                            move |bounds, _, window, cx| {
                                let next =
                                    (bounds.size.width.as_f32(), bounds.size.height.as_f32());
                                view.update(cx, |this, cx| {
                                    if let Some(tab) = this.image_tabs.get_mut(&path)
                                        && tab.viewport != next
                                    {
                                        tab.viewport = next;
                                        cx.notify();
                                    }
                                });
                                let cell = 8.0;
                                let cols = (bounds.size.width.as_f32() / cell).ceil() as i32;
                                let rows = (bounds.size.height.as_f32() / cell).ceil() as i32;
                                for row in 0..rows {
                                    for col in 0..cols {
                                        if (row + col) % 2 == 0 {
                                            continue;
                                        }
                                        let mut quad = gpui::FillOptions::default();
                                        let _ = &mut quad;
                                        window.paint_quad(fill(
                                            Bounds {
                                                origin: bounds.origin
                                                    + point(
                                                        px(col as f32 * cell),
                                                        px(row as f32 * cell),
                                                    ),
                                                size: size(px(cell), px(cell)),
                                            },
                                            rgb(0xd4d4d8),
                                        ));
                                    }
                                }
                            }
                        })
                        .absolute()
                        .size_full(),
                    )
                    .child(
                        div().absolute().left(px(pan_x)).top(px(pan_y)).child(
                            img(path_buf.clone())
                                .id(("image-pixels", pane_id.wrapping_add(generation)))
                                .w(px(width))
                                .h(px(height))
                                .with_fallback(|| {
                                    div()
                                        .child("Could not decode this image.")
                                        .into_any_element()
                                }),
                        ),
                    )
                    .on_scroll({
                        let path = path_buf.clone();
                        cx.listener(move |this, event: &ScrollEvent, _, cx| {
                            let delta = event.delta.pixel_delta(px(16.));
                            if event.modifiers.control || event.modifiers.platform {
                                this.zoom_image(&path, delta.y.as_f32() > 0.0, cx);
                            } else if let Some(tab) = this.image_tabs.get_mut(&path)
                                && tab.zoom.is_some()
                            {
                                tab.pan_x += delta.x.as_f32();
                                tab.pan_y += delta.y.as_f32();
                                cx.notify();
                            }
                        })
                    })
                    .on_mouse_down(MouseButton::Left, {
                        let path = path_buf.clone();
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.layout.focus(pane_id);
                            this.sync_active_from_layout();
                            if let Some(tab) = this.image_tabs.get_mut(&path) {
                                tab.drag = Some((
                                    event.position.x.as_f32(),
                                    event.position.y.as_f32(),
                                    tab.pan_x,
                                    tab.pan_y,
                                ));
                            }
                            cx.notify();
                        })
                    })
                    .on_mouse_move({
                        let path = path_buf.clone();
                        cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                            let Some(tab) = this.image_tabs.get_mut(&path) else {
                                return;
                            };
                            let Some((x, y, pan_x, pan_y)) = tab.drag else {
                                return;
                            };
                            if tab.zoom.is_none() {
                                return;
                            }
                            tab.pan_x = pan_x + event.position.x.as_f32() - x;
                            tab.pan_y = pan_y + event.position.y.as_f32() - y;
                            cx.notify();
                        })
                    })
                    .on_mouse_up(MouseButton::Left, {
                        let path = path_buf.clone();
                        cx.listener(move |this, _, _, cx| {
                            if let Some(tab) = this.image_tabs.get_mut(&path) {
                                tab.drag = None;
                            }
                            cx.notify();
                        })
                    })
                    .into_any_element()
            }
        };

        // Record the stage size on the next frame through a canvas sibling.
        v_flex()
            .size_full()
            .min_h(px(0.))
            .bg(cx.theme().background)
            .child(toolbar)
            .child(body)
            .into_any_element()
    }
}

fn toolbar_separator(cx: &App) -> impl IntoElement {
    div()
        .w(px(1.))
        .h(px(16.))
        .mx_1()
        .flex_none()
        .bg(cx.theme().border)
}
