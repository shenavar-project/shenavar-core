//! Every text the apps show, from the catalog `core/text/*.toml`: a module per file and table, a
//! `const` per plain text, a function per text with one placeholder
//! (`text::today::headline::leave_at(clock(at))`), and a struct of named fields per text with more
//! (`text::common::note::BeforeWindow { at, count_from }.to_string()`).
//! The texts live in the catalog; change them there. The phone gets the same catalog as Dart
//! (`text-gen dart`). Spec: `docs/superpowers/specs/2026-12-21-text-catalog-design.md`.

include!(concat!(env!("OUT_DIR"), "/text.rs"));
