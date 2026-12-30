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
}
