# Writing an RGIDE extension

Extensions are Rust crates compiled to WebAssembly. RGIDE loads them in a sandbox with a memory cap and a time limit, so a crash or a hang stays inside that extension.

## Package layout

An extension folder contains:

- `rgide-extension.toml` — the manifest
- the `.wasm` file named by the manifest

```toml
id = "sample-hello"
name = "Sample Hello"
version = "0.1.0"
api = 1
wasm = "sample_hello.wasm"
description = "Optional summary shown in the Extensions panel."
```

`id` may contain letters, digits, `.`, `-`, and `_`. `api` must be `1`, the version this editor implements. `wasm` is a file name in the same folder, not a path.

The manifest may also declare languages:

```toml
[[language]]
id = "notes"
name = "Notes"
extensions = ["note"]
keywords = ["todo", "done"]
line_comment = "#"
engine = "rules"
```

`engine = "rules"` highlights comments, strings, numbers, and the listed keywords. `engine = "ffi"` uses a native grammar when the id or an extension is C, C++, Rust, Lua, Markdown, or HTML. Other FFI languages use a built-in C-like lexer. The editor does not download grammars.

## Rust crate

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
rgide-ext-api = { path = "path/to/RGIDE/crates/rgide-ext-api" }
```

```rust
use rgide_ext_api::{Host, MenuTarget};

fn activate(host: &mut Host) {
    host.register_command("hello.insert", "Insert greeting");
    host.register_toolbar_button("hello", "Hello", "hello.insert");
    host.register_menu_item(MenuTarget::Editor, "hello.menu", "Insert greeting", "hello.insert");
}

fn run_command(host: &mut Host, id: &str) {
    if id != "hello.insert" {
        return;
    }
    let mut text = host.document_text();
    text.push_str("# hello\n");
    host.set_document_text(&text);
}

rgide_ext_api::export_extension! {
    activate: activate,
    run: run_command,
}
```

Build:

```bash
rustup target add wasm32-unknown-unknown
cargo build --manifest-path extensions/sample-hello/Cargo.toml --target wasm32-unknown-unknown --release
```

Copy `target/wasm32-unknown-unknown/release/sample_hello.wasm` next to the manifest. The sample folder in this repository already includes a built `sample_hello.wasm`.

## Host API

During `activate` and `run_command` the extension can:

- `register_command`, `register_toolbar_button`, `register_menu_item`
- `register_language`
- `document_text`, `set_document_text`, `document_path`
- `log`, `set_status`

Menu targets are `editor`, `explorer`, and `tab`.

The host calls `activate` when the extension loads, and again before each command. Keep command handlers self-contained.

## Limits

- Linear memory: 16 MiB
- One call: a fuel budget that stops a runaway loop
- Wasm file: 8 MiB
- No filesystem, network, or process access. The module only sees the `rgide` host imports.

A trap, a timeout, or a rejected memory growth is shown on the extension in the Extensions panel. The editor keeps running.

## Install

Open the Extensions view, choose **Install from folder**, and pick the folder that contains `rgide-extension.toml`. You can enable, disable, or remove an installed extension there. Load errors stay on that row.
