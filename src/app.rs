//! RGIDE main window.

use crate::compiler::{self, CompilerLookup, fmt_command};
use crate::file_tree::{self, FsNode};
use crate::grammar::LANGUAGE_NAME;
use crate::launch::Launch;
use crate::lsp::client::{LspClient, diagnostic_char_range};
use crate::pos::lsp_to_char_position;
use crate::run::{RunEvent, RunSession, run_cwd};
use crate::settings::Settings;
use crate::text::{read_normalized, write_with_ending};
use crate::uri::{path_to_uri, uri_to_path};
use crate::workspace::Workspace;
use gpui::prelude::FluentBuilder;
use gpui::*;
use gpui_component::Disableable;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::highlighter::{Diagnostic as EditorDiagnostic, DiagnosticSeverity};
use gpui_component::input::{
    CompletionProvider, DefinitionProvider, Editor, EditorState, HoverProvider, InputEvent,
    Position, Rope, TabSize,
};
use gpui_component::list::ListItem;
use gpui_component::resizable::{h_resizable, resizable_panel, v_resizable};
use gpui_component::status_bar::StatusBar;
use gpui_component::tree::{TreeItem, TreeState, tree};
use gpui_component::{ActiveTheme, IconName, Root, Sizable, TitleBar, h_flex, v_flex};
use lsp_types::{CompletionContext, CompletionResponse, Hover, LocationLink, ShowDocumentParams};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

actions!(
    rgide,
    [
        OpenFolder,
        OpenFile,
        Save,
        Format,
        Run,
        Stop,
        Quit,
        SetCompiler
    ]
);

pub struct RgideApp {
    workspace: Workspace,
    editors: Vec<Entity<EditorState>>,
    tree_state: Entity<TreeState>,
    settings: Settings,
    compiler: CompilerLookup,
    lsp: Option<LspClient>,
    output: String,
    run: Option<RunSession>,
    status: String,
    poll_armed: bool,
    _subscriptions: Vec<Subscription>,
}

impl RgideApp {
    pub fn new(launch: Launch, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = Settings::load();
        let compiler = compiler::find_compiler(settings.compiler_path.as_deref());
        let tree_state = cx.new(|cx| TreeState::new(cx));
        let mut app = Self {
            workspace: Workspace::default(),
            editors: Vec::new(),
            tree_state,
            settings,
            compiler,
            lsp: None,
            output: String::new(),
            run: None,
            status: "Ready".into(),
            poll_armed: false,
            _subscriptions: Vec::new(),
        };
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
            self.attach_lsp_to_editor(editor, path, cx);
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

    fn open_folder_path(&mut self, folder: PathBuf, _window: &mut Window, cx: &mut Context<Self>) {
        let folder = absolutize(folder);
        self.workspace.open_folder(folder.clone());
        let items = tree_items(&file_tree::scan_folder(&folder));
        self.tree_state.update(cx, |state, cx| {
            state.set_items(items, cx);
        });
        self.start_lsp(cx);
        cx.notify();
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
        if self.workspace.root.is_none() {
            if let Some(parent) = path.parent() {
                self.open_folder_path(parent.to_path_buf(), window, cx);
            }
        }
        let ix = self
            .workspace
            .open_file_with_ending(path.clone(), text.clone(), line_ending);
        if ix >= self.editors.len() {
            let editor = self.make_editor(path.clone(), text, window, cx);
            // The editor may normalize the buffer; treat that as the clean baseline.
            let value = editor.read(cx).value().to_string();
            if let Some(tab) = self.workspace.tabs.get_mut(ix) {
                tab.saved_text = value.clone();
                tab.current_text = value;
            }
            self.editors.push(editor);
        }
        self.workspace.active = Some(ix);
        if let Some(lsp) = &self.lsp {
            if let Some(tab) = self.workspace.tabs.get(ix) {
                let _ = lsp.sync_document(&tab.path, &tab.current_text);
            }
        }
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

        self.attach_lsp_to_editor(&editor, path.clone(), cx);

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
                    tab.current_text = value.clone();
                }
                if let Some(lsp) = &this.lsp {
                    let _ = lsp.sync_document(&path_for_sub, &value);
                }
                cx.notify();
            }
        });
        self._subscriptions.push(subscription);
        editor
    }

    fn active_editor(&self) -> Option<Entity<EditorState>> {
        self.workspace
            .active
            .and_then(|ix| self.editors.get(ix).cloned())
    }

    fn save_active(&mut self, cx: &mut Context<Self>) {
        let Some(ix) = self.workspace.active else {
            return;
        };
        let Some(editor) = self.editors.get(ix) else {
            return;
        };
        let text = editor.read(cx).value().to_string();
        let path = self.workspace.tabs[ix].path.clone();
        let ending = self.workspace.tabs[ix].line_ending;
        match write_with_ending(&path, &text, ending) {
            Ok(()) => {
                self.workspace.tabs[ix].current_text = text;
                self.workspace.tabs[ix].mark_saved();
                self.status = format!("Saved {}", path.display());
            }
            Err(err) => self.status = format!("Save failed: {err}"),
        }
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
        cx.notify();
    }

    fn run_active(&mut self, cx: &mut Context<Self>) {
        if self.run.is_some() {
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
        match RunSession::start(&found.path, &path, Some(&cwd)) {
            Ok(session) => {
                self.output = format!("$ {} run {}\n", found.path.display(), path.display());
                self.run = Some(session);
                self.status = "Running…".into();
            }
            Err(err) => self.status = err,
        }
        cx.notify();
    }

    fn stop_run(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = &self.run {
            session.stop();
            self.output.push_str("\n[stopped]\n");
            self.status = "Stopped".into();
        }
        cx.notify();
    }

    fn poll_background(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = &self.run {
            let mut finished = false;
            while let Ok(event) = session.events.try_recv() {
                match event {
                    RunEvent::Line(line) => {
                        self.output.push_str(&line);
                        self.output.push('\n');
                    }
                    RunEvent::Finished { code } => {
                        self.output
                            .push_str(&format!("\n[exit {}]\n", code.unwrap_or(-1)));
                        finished = true;
                    }
                }
            }
            if finished {
                self.run = None;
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

        if self.run.is_some() {
            window.request_animation_frame();
        } else if !self.poll_armed {
            self.poll_armed = true;
            cx.spawn_in(window, async move |this, window| {
                window
                    .background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                this.update(window, |this, cx| {
                    this.poll_armed = false;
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
}

#[derive(Clone)]
struct RoseLsp {
    client: LspClient,
    path: PathBuf,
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

fn tree_items(node: &FsNode) -> Vec<TreeItem> {
    node.children.iter().map(node_to_item).collect()
}

fn node_to_item(node: &FsNode) -> TreeItem {
    let id = node.path.to_string_lossy().to_string();
    if node.is_dir {
        TreeItem::new(id, node.name.clone())
            .folder(true)
            .children(node.children.iter().map(node_to_item).collect::<Vec<_>>())
    } else {
        TreeItem::new(id, node.name.clone())
    }
}

impl Render for RgideApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.poll_background(window, cx);

        let compiler_ok = matches!(self.compiler, CompilerLookup::Found(_));
        let running = self.run.is_some();
        let title = self
            .workspace
            .active_tab()
            .map(|tab| format!("RGIDE — {}", tab.title()))
            .unwrap_or_else(|| "RGIDE".into());

        v_flex()
            .id("rgide")
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_action(
                cx.listener(|this, _: &OpenFolder, window, cx| this.prompt_open_folder(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &OpenFile, window, cx| this.prompt_open_file(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Save, _, cx| this.save_active(cx)))
            .on_action(cx.listener(|this, _: &Format, window, cx| this.format_active(window, cx)))
            .on_action(cx.listener(|this, _: &Run, _, cx| this.run_active(cx)))
            .on_action(cx.listener(|this, _: &Stop, _, cx| this.stop_run(cx)))
            .on_action(
                cx.listener(|this, _: &SetCompiler, window, cx| this.prompt_compiler(window, cx)),
            )
            .on_action(|_: &Quit, _, cx| cx.quit())
            .child(
                TitleBar::new().child(
                    h_flex()
                        .w_full()
                        .px_2()
                        .justify_between()
                        .child(div().text_sm().child(title))
                        .child(
                            h_flex()
                                .gap_1()
                                .child(
                                    Button::new("open-folder")
                                        .ghost()
                                        .small()
                                        .label("Open Folder")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.prompt_open_folder(window, cx)
                                        })),
                                )
                                .child(
                                    Button::new("open-file")
                                        .ghost()
                                        .small()
                                        .label("Open File")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.prompt_open_file(window, cx)
                                        })),
                                )
                                .child(
                                    Button::new("save").ghost().small().label("Save").on_click(
                                        cx.listener(|this, _, _, cx| this.save_active(cx)),
                                    ),
                                )
                                .child(
                                    Button::new("format")
                                        .ghost()
                                        .small()
                                        .label("Format")
                                        .disabled(!compiler_ok)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.format_active(window, cx)
                                        })),
                                )
                                .child(
                                    Button::new("run")
                                        .primary()
                                        .small()
                                        .label("Run")
                                        .disabled(!compiler_ok || running)
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.run_active(cx)),
                                        ),
                                )
                                .child(
                                    Button::new("stop")
                                        .danger()
                                        .small()
                                        .label("Stop")
                                        .disabled(!running)
                                        .on_click(cx.listener(|this, _, _, cx| this.stop_run(cx))),
                                )
                                .child(
                                    Button::new("compiler")
                                        .ghost()
                                        .small()
                                        .label("Compiler…")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.prompt_compiler(window, cx)
                                        })),
                                ),
                        ),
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
                v_resizable("main")
                    .child(
                        resizable_panel().child(
                            h_resizable("editor-row")
                                .child(
                                    resizable_panel()
                                        .size(px(240.))
                                        .child(self.render_sidebar(cx)),
                                )
                                .child(resizable_panel().child(self.render_center(cx))),
                        ),
                    )
                    .child(
                        resizable_panel()
                            .size(px(180.))
                            .child(self.render_output(cx)),
                    ),
            )
            .child(
                StatusBar::new()
                    .left(div().text_xs().child(self.status.clone()))
                    .right(div().text_xs().child(self.cursor_label(cx))),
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

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        v_flex()
            .size_full()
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
                            ListItem::new(ix)
                                .w_full()
                                .rounded(cx.theme().radius)
                                .py_0p5()
                                .px_2()
                                .pl(px(16.) * entry.depth() + px(8.))
                                .child(h_flex().gap_2().child(icon).child(item.label.clone()))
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
                        div()
                            .id(("close", ix))
                            .text_xs()
                            .child("×")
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
            Editor::new(&editor)
                .bordered(false)
                .p_0()
                .h_full()
                .font_family(cx.theme().mono_font_family.clone())
                .text_size(cx.theme().mono_font_size)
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

    fn render_output(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .bg(cx.theme().muted)
            .child(div().px_2().py_1().text_xs().child(if self.run.is_some() {
                "Output (running)"
            } else {
                "Output"
            }))
            .child(
                div()
                    .id("output")
                    .flex_1()
                    .px_2()
                    .overflow_y_scroll()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_sm()
                    .child(self.output.clone()),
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
