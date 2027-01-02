# RGIDE

RGIDE is a standalone desktop editor for the [RoseGold](https://github.com/allen6297/RoseGoldRust) language. It is written in Rust on [GPUI](https://gpui.rs) 0.3 and [GPUI Component](https://gpui-kit.com) 1.2.0.

Windows is the primary target. Linux and macOS are supported.

## Features

- Open a folder and browse an expandable nested file tree
- Tabs, open/save/save all, new file, dirty `*` indicator. Tabs that share a file name include the parent folder
- Tab close buttons use a close icon so they are not mistaken for unsaved markers
- RoseGold syntax highlighting (vendored tree-sitter grammar from RoseGoldRust `d1c17bf8a521cabafe1cc9b7b88e03fab1e6256f`), including trailing closures, builder blocks, struct field defaults, and `var`
- Faint background tint for each `mod name { ... }` block; blocks with the same name share a color
- Settings opens as an editor tab from the activity bar gear and the toolbar menu. Assign a custom module color there; the choice is saved
- File-level `mod name;` declarations are not tinted
- LSP diagnostics, completion, hover, and go-to-definition via `rosegold lsp`
- Inline hints for parameter names and inferred types, from `rosegold lsp` when it answers and from the syntax tree otherwise. Turn them off in Settings. Hints are display-only and do not change the file or cursor positions
- Gutter run button on `main` and on any function with no required arguments. The gutter and the Run action call `rosegold run --fn <name>` for that function, including a nested `mod` function. Click-to-toggle breakpoints persist per file and follow line edits, and error or warning markers sit beside the git change markers. Marks and clicks follow the editor's laid-out rows, including while scrolling
- Command palette actions for `rosegold check` and `rosegold mobile build`, including `--ios` and `--android`
- Right-click menus on the explorer, tabs, editor, gutter, and terminal. Rename and delete keep open tabs, breakpoints, and the file tree in sync
- Toolbar buttons, tabs, and other controls show hover and pressed feedback and use a pointer cursor. Disabled controls stay inactive
- Activity bar beside the sidebar, with icons and tooltips for Explorer, Source Control, Debug, Outline, Extensions, and Settings. Source Control and Debug open in that sidebar. The bottom panel has Terminal and Debug. Debug output and the evaluate console stay in the bottom panel; the stack, variables, watches, and breakpoints stay in the sidebar
- Outline lists modules and functions in the current file, nested the same way as the source. Module rows use the same colors as the `mod` blocks. Click a row to jump to that line. Module graph opens a tab with nodes and directed import edges; click a node to open that file
- Right-click the gutter to toggle a breakpoint or set a condition
- Run switcher for the interpreter (`rosegold run`), LLVM (`rosegold llvm --run`), and Wasm (`rosegold web --serve`). The chosen file, backend, and arguments are saved in `.rgide/run.json` for the open folder. If `llvm --run` cannot start, RGIDE links a native binary and runs that
- Debug with `rosegold dap`: continue, pause, step over, step in, step out, and stop. The sidebar shows the call stack, expandable variables, a watch list, and a breakpoints list with each file's folder. The bottom Debug panel shows live output and the evaluate console. Conditional breakpoints and hover evaluation are used when the adapter advertises `supportsConditionalBreakpoints` and `supportsEvaluateForHovers`. An older compiler still stops on every breakpoint and keeps the usual hover. When the program waits on `io.read_line`, type the line in the bottom Debug panel and press Enter
- Format the current file
- Run the current file in an integrated terminal so the program can read keyboard input
- Git branch, explorer status marks, gutter change markers, and a Source Control view to stage and commit
- Folders that are not git repositories are reported in the UI
- Icon toolbar, menu (New File, Save All, Settings), and toggles that animate the explorer and output panels
- Drag the explorer's right edge or the bottom panel's top edge to resize; hide and show restore the size you chose
- Split the editor right or down from the tab menu, the toolbar menu, or by dragging a tab to a pane edge. Drag tabs between panes, resize the divider, and close a pane when its last tab closes. The focused pane stays highlighted. Gutter marks, inline hints, breakpoints, and mod tints work in every pane. The layout is saved in `.rgide/layout.json`
- Open `.md` and `.html` files as text, with Preview and Open Preview to the Side. The side preview updates while you edit. Markdown covers headings, lists, code blocks, links, relative images, tables, and blockquotes. ` ```rg ` and ` ```rosegold ` blocks use RoseGold highlighting and show a Run button when the compiler provides `md-blocks`. Run all runs the file with `rosegold run`. HTML is a static preview; scripts do not run. Open in browser opens the file in the desktop browser
- Highlight and edit RoseGold FFI companions: C and headers, C++, Rust, and Lua, plus `extern` declarations in `.rg` files. Comment toggle, bracket matching, and auto-indent follow the language. Extension languages with `engine = "ffi"` use those native grammars when the language is one of them

The editor never runs `rg` (ripgrep). It looks for the compiler in this order:

1. The path saved in RGIDE settings (the Settings tab, or `Compiler…`)
2. The `ROSEGOLD_RG` environment variable
3. `rosegold` on `PATH`

## Sample projects

- `examples/hello/` — small two-file program
- `examples/sample/` — nested folder modules (`src/hello`, `src/math/add`, `src/util/greet`), `mods.rg` with colored `mod` blocks, and `ask.rg` which reads a line from the terminal

```bash
cargo run --release -- examples/sample
```

Open `examples/sample/mods.rg` to see module tints. Open `examples/sample/ask.rg`, press Run, then type a name in the terminal and press Enter. Nested imports use folder modules (`import src.math.add` loads `src/math/add/lib.rg`).

Debug starts `rosegold dap` from the configured compiler. Launch sends `program`, `cwd`, `args`, and `stopOnEntry`. Program output arrives as DAP `output` events. If the installed compiler has no `dap` command, RGIDE says so and does not start a session. Click the gutter beside a line to toggle a breakpoint, or press F9. Click the run mark on `main` or on another zero-argument function to run that function with `rosegold run --fn`. Right-click the explorer, a tab, the editor, the gutter, or the terminal for the matching actions.

The toolbar backend control is a dropdown for Interpreter, LLVM, and Wasm. Interpreter runs `rosegold run <file> [args...]`. LLVM runs `rosegold llvm --run <file> [args...]`. Wasm runs `rosegold web <file> -o <html> --serve` and prints the local URL in the terminal. A compiler that streams `print` shows prompts before `io.read_line`. The native-link path is only a fallback when `llvm --run` fails to start. Collapsed explorer folders stay collapsed across git refreshes, tab switches, and panel toggles. Drag a panel edge to resize it; hiding and showing the panel restores that size.

The Extensions view installs a folder that contains `rgide-extension.toml` and a WebAssembly module. You can enable, disable, or remove an extension there. Load errors stay on that extension. Extensions can add commands, toolbar buttons, context menu items, and languages. See [docs/extensions.md](docs/extensions.md). Open `examples/sample/inbox.note` after installing `extensions/sample-hello` to see the Notes language.

## Windows build and run

Install:

- [Rust](https://rustup.rs) 1.100 or later (`rustup` MSVC toolchain)
- Visual Studio 2022 Build Tools with the **Desktop development with C++** workload
- CMake on `PATH`
- Git on `PATH` for source-control features

Install the RoseGold compiler (from a clone of RoseGoldRust):

```bat
cargo install --path crates/rosegold-cli --bin rosegold
```

Build and run RGIDE:

```bat
git clone https://github.com/allen6297/RGIDE.git
cd RGIDE
cargo build --release
target\release\rgide.exe
target\release\rgide.exe path\to\folder
target\release\rgide.exe path\to\file.rg
```

Release builds use the optimized `[profile.release]` settings in `Cargo.toml` (`opt-level = 3` and a stripped binary). The Windows executable embeds `assets/rgide.ico`.

### Windows installer

Install [Inno Setup 6](https://jrsoftware.org/isinfo.php), then from the repository root:

```bat
powershell -File packaging\windows\build-installer.ps1
```

That builds `target\release\rgide.exe` and writes `target\installer\RGIDE-Setup-<version>.exe`. The installer adds a Start menu shortcut and can add a desktop shortcut. It does not install the RoseGold compiler.

The **Package** GitHub Actions workflow builds the same installer on `windows-latest`. Run it from the Actions tab, or push a `v*` tag. The workflow uploads `RGIDE-Setup-<version>.exe` as an artifact. It does not publish a GitHub release.

If `rosegold.exe` is not on `PATH`:

```bat
set ROSEGOLD_RG=C:\Users\you\.cargo\bin\rosegold.exe
target\release\rgide.exe
```

Or open **Settings** / **Compiler…** and pick `rosegold.exe`. Settings, including module colors, are stored in `%APPDATA%\rgide\settings.json`.

The integrated terminal uses Windows ConPTY, so a program started with Run can read stdin.

## Linux and macOS

Linux needs a C toolchain, CMake, Fontconfig, X11/Wayland/XKB development packages, and a Vulkan driver:

```bash
sudo apt install -y gcc g++ clang cmake pkg-config \
  libfontconfig-dev libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libx11-xcb-dev libxcb1-dev libssl-dev libvulkan1
```

On a machine without a GPU, Mesa's software Vulkan driver (`lavapipe`) is enough:

```bash
sudo apt install -y mesa-vulkan-drivers
export VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json
```

```bash
cargo install --path crates/rosegold-cli --bin rosegold
cargo run --release -- examples/hello/main.rg
```

On Linux and macOS, settings live in the platform config directory under `rgide/settings.json`.

## Shortcuts

| Action | Shortcut |
| --- | --- |
| New file | Ctrl+N |
| Open file | Ctrl+O |
| Open folder | Ctrl+Shift+O |
| Save | Ctrl+S |
| Save all | Ctrl+Shift+S |
| Format | Shift+Alt+F |
| Run | F5 or Ctrl+R |
| Stop | Shift+F5 |
| Toggle explorer | Ctrl+B |
| Toggle output / terminal | Ctrl+J |
| Find | Ctrl+F |
| Go to definition | F12 |

On macOS, use Cmd instead of Ctrl.

## Tests

```bash
cargo test --lib
```

## License

RGIDE application code is MIT. GPUI is Apache-2.0. The vendored RoseGold grammar comes from [RoseGoldRust](https://github.com/allen6297/RoseGoldRust).
