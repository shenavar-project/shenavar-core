//! The catalog (`core/text/*.toml`) as Rust, into `OUT_DIR/text.rs`. A mistake in it (a bad name,
//! a stray brace) stops the build here, with the file and key.

use std::path::PathBuf;

fn main() {
    let dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets it"))
        .join("../../text");
    println!("cargo::rerun-if-changed={}", dir.display());
    let catalog = text_gen::load(&dir).unwrap_or_else(|e| panic!("the text catalog: {e}"));
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets it")).join("text.rs");
    std::fs::write(out, text_gen::rust(&catalog)).expect("write text.rs");
}
