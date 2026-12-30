# RGIDE

RGIDE is a standalone desktop editor for the [RoseGold](https://github.com/allen6297/RoseGoldRust) language. It is written in Rust on [GPUI](https://gpui.rs) 0.3 and [GPUI Component](https://gpui-kit.com) 1.2.0.

Windows is the primary target. Linux and macOS are supported.

## Features (v1)

- Open a folder and browse a file tree
- Tabs, open/save, dirty `*` indicator
- RoseGold syntax highlighting (vendored tree-sitter grammar from RoseGoldRust `890f606`)
- LSP diagnostics, completion, hover, and go-to-definition via `rosegold lsp`
- Format the current file
- Non-blocking Run with streamed output and a Stop button
- Missing compiler is reported in the UI instead of crashing

The editor never runs `rg` (ripgrep). It looks for the compiler in this order:

1. The path saved in RGIDE settings (`Compiler…`)
2. The `ROSEGOLD_RG` environment variable
3. `rosegold` on `PATH`

## Windows build and run

Install:

- [Rust](https://rustup.rs) 1.100 or later (`rustup` MSVC toolchain)
- Visual Studio 2022 Build Tools with the **Desktop development with C++** workload
- CMake on `PATH`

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

If `rosegold.exe` is not on `PATH`:

```bat
set ROSEGOLD_RG=C:\Users\you\.cargo\bin\rosegold.exe
target\release\rgide.exe
```

Or click **Compiler…** in the toolbar and pick `rosegold.exe`. Settings are stored in `%APPDATA%\rgide\settings.json`.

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

## Shortcuts

| Action | Shortcut |
| --- | --- |
| Open file | Ctrl+O |
| Open folder | Ctrl+Shift+O |
| Save | Ctrl+S |
| Format | Shift+Alt+F |
| Run | F5 or Ctrl+R |
| Stop | Shift+F5 |
| Find | Ctrl+F |
| Go to definition | F12 |

On macOS, use Cmd instead of Ctrl.

## Tests

```bash
cargo test --lib
```

## License

RGIDE application code is MIT. GPUI is Apache-2.0. The vendored RoseGold grammar comes from [RoseGoldRust](https://github.com/allen6297/RoseGoldRust).
