fn main() {
    let src = "vendor/tree-sitter-rosegold/src";
    println!("cargo:rerun-if-changed={src}/parser.c");
    println!("cargo:rerun-if-changed={src}/tree_sitter/parser.h");

    cc::Build::new()
        .include(src)
        .file(format!("{src}/parser.c"))
        .flag_if_supported("-Wno-unused-but-set-variable")
        .flag_if_supported("-Wno-unused-parameter")
        .flag_if_supported("-Wno-trigraphs")
        .compile("tree-sitter-rosegold");

    let rules = "vendor/tree-sitter-rgide-rules/src";
    println!("cargo:rerun-if-changed={rules}/parser.c");
    println!("cargo:rerun-if-changed={rules}/tree_sitter/parser.h");
    cc::Build::new()
        .include(rules)
        .file(format!("{rules}/parser.c"))
        .flag_if_supported("-Wno-unused-but-set-variable")
        .flag_if_supported("-Wno-unused-parameter")
        .flag_if_supported("-Wno-trigraphs")
        .compile("tree-sitter-rgide-rules");

    embed_windows_icon();
}

fn embed_windows_icon() {
    println!("cargo:rerun-if-changed=assets/rgide.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("assets/rgide.ico");
    resource.set("ProductName", "RGIDE");
    resource.set("FileDescription", "RGIDE");
    resource.set("OriginalFilename", "rgide.exe");
    resource.set("InternalName", "rgide");
    if let Err(error) = resource.compile() {
        panic!("failed to embed the Windows application icon: {error}");
    }
}
