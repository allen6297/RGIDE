//! Sample RGIDE extension. Build with:
//! `cargo build --manifest-path extensions/sample-hello/Cargo.toml --target wasm32-unknown-unknown --release`

use rgide_ext_api::{HighlightEngine, Host, Language, MenuTarget};

fn activate(host: &mut Host) {
    host.register_command("sample.hello.insert", "Insert greeting");
    host.register_toolbar_button("sample.hello", "Hello", "sample.hello.insert");
    host.register_menu_item(
        MenuTarget::Editor,
        "sample.hello.menu",
        "Insert greeting",
        "sample.hello.insert",
    );
    host.register_language(&Language {
        id: "notes".into(),
        name: "Notes".into(),
        extensions: vec!["note".into()],
        keywords: vec!["todo".into(), "done".into()],
        line_comment: Some("#".into()),
        block_comment: None,
        engine: HighlightEngine::Rules,
    });
    host.log("Sample Hello activated");
}

fn run_command(host: &mut Host, id: &str) {
    if id != "sample.hello.insert" {
        return;
    }
    let mut text = host.document_text();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("# hello from the sample extension\n");
    if host.set_document_text(&text) {
        host.set_status("Inserted the sample greeting");
    } else {
        host.set_status("Open a file before running Insert greeting");
    }
}

rgide_ext_api::export_extension! {
    activate: activate,
    run: run_command,
}
