//! `text-gen dart [dir]` / `text-gen rust [dir]`: the catalog as code, on standard output. The
//! phone's `make text` writes `lib/core/text.g.dart` with it; `dir` defaults to this core's `text/`.

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let lang = args.next().unwrap_or_default();
    let dir = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../text"));
    let catalog = match text_gen::load(&dir) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("text-gen: {e}");
            return ExitCode::FAILURE;
        }
    };
    match lang.as_str() {
        "dart" => print!("{}", text_gen::dart(&catalog)),
        "rust" => print!("{}", text_gen::rust(&catalog)),
        _ => {
            eprintln!("usage: text-gen dart|rust [catalog dir]");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
