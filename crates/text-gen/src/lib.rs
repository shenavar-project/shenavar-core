//! The text catalog, `core/text/*.toml`: every text the apps show, read and checked here and written
//! out as code. Rust for the `text` crate (its build script), Dart for the phone (`text-gen dart`,
//! the phone's `make text`). Spec: `docs/superpowers/specs/2026-12-21-text-catalog-design.md`.
//!
//! - A file is a screen (`today.toml`) or `common.toml`; a value is a string, a list of strings, or a
//!   table. `{name}` is a placeholder the caller fills, already formatted; `{{` and `}}` are braces.
//! - Tables named `desktop` and `phone` hold what one app says on its own: their keys join the table
//!   above them in that app only. A key both there and in the shared table is an error.
//! - Rust: a file or a table is a module; a plain text a `const NAME: &str`, a text with one
//!   placeholder a `fn name(x) -> String`, with more a struct of named fields that is `Display`
//!   (`Name { a, b }.to_string()`), a list a `const NAME: &[&str]`. Dart: a class per table
//!   (`TToday`, `TTodayHeadline`) with `static const` texts and `static String` methods, their
//!   placeholders named when there are two or more. Named, so rewording a text that moves its
//!   placeholders can't swap the values: a wrong or missing name fails the build.

pub mod scan;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Error(String);

fn bad<T>(at: &str, msg: impl std::fmt::Display) -> Result<T, Error> {
    Err(Error(format!("{at}: {msg}")))
}

/// Which app the code is for: each gets the shared texts and its own platform table's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum App {
    Desktop,
    Phone,
}

impl App {
    fn key(self) -> &'static str {
        match self {
            App::Desktop => "desktop",
            App::Phone => "phone",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Lit(String),
    Arg(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Text(Vec<Part>),
    List(Vec<String>),
}

#[derive(Debug, Clone, Default)]
pub struct Table {
    pub name: String,
    pub items: BTreeMap<String, Value>,
    pub tables: Vec<Table>,
    pub desktop: BTreeMap<String, Value>,
    pub phone: BTreeMap<String, Value>,
}

impl Table {
    /// The texts this app sees in the table: the shared ones and its own.
    pub fn items_for(&self, app: App) -> BTreeMap<&str, &Value> {
        let own = match app {
            App::Desktop => &self.desktop,
            App::Phone => &self.phone,
        };
        self.items
            .iter()
            .chain(own)
            .map(|(k, v)| (k.as_str(), v))
            .collect()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Catalog {
    pub files: Vec<Table>,
}

/// Reads every `*.toml` in `dir`.
pub fn load(dir: &Path) -> Result<Catalog, Error> {
    let at = dir.display().to_string();
    let mut files = Vec::new();
    let entries = std::fs::read_dir(dir).or_else(|e| bad(&at, e))?;
    for entry in entries {
        let path = entry.or_else(|e| bad(&at, e))?.path();
        if path.extension().is_some_and(|x| x == "toml") {
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
            let text = std::fs::read_to_string(&path).or_else(|e| bad(&at, e))?;
            files.push((name, text));
        }
    }
    files.sort();
    from_files(files)
}

/// The catalog from `(file name without .toml, its text)` pairs.
pub fn from_files(files: Vec<(String, String)>) -> Result<Catalog, Error> {
    let mut out = Vec::new();
    for (name, text) in files {
        let at = format!("{name}.toml");
        check_name(&name, &at)?;
        let table: toml::Table = text.parse().or_else(|e| bad(&at, e))?;
        out.push(table_of(&name, &table, &at)?);
    }
    let catalog = Catalog { files: out };
    check_dart_names(&catalog)?;
    Ok(catalog)
}

fn table_of(name: &str, t: &toml::Table, at: &str) -> Result<Table, Error> {
    let mut table = Table {
        name: name.to_string(),
        ..Table::default()
    };
    for (key, value) in t {
        let here = format!("{at} {key}");
        check_name(key, &here)?;
        match value {
            toml::Value::Table(sub) if key == "desktop" || key == "phone" => {
                let mut own = BTreeMap::new();
                for (k, v) in sub {
                    let here = format!("{here}.{k}");
                    check_name(k, &here)?;
                    own.insert(k.clone(), value_of(v, &here)?);
                }
                if key == "desktop" {
                    table.desktop = own;
                } else {
                    table.phone = own;
                }
            }
            toml::Value::Table(sub) => table.tables.push(table_of(key, sub, &here)?),
            v => {
                table.items.insert(key.clone(), value_of(v, &here)?);
            }
        }
    }
    let names: BTreeSet<&str> = table
        .items
        .keys()
        .map(String::as_str)
        .chain(table.tables.iter().map(|t| t.name.as_str()))
        .collect();
    for (app, own) in [(App::Desktop, &table.desktop), (App::Phone, &table.phone)] {
        for k in own.keys() {
            if names.contains(k.as_str()) {
                return bad(
                    at,
                    format!(
                        "«{k}» is both shared and in [{}]: keep it in one place",
                        app.key()
                    ),
                );
            }
        }
        // Dart's names are camelCase: `item_1` and `item1` would be one.
        let mut seen = BTreeMap::new();
        for k in table.items_for(app).keys() {
            if let Some(other) = seen.insert(camel(k), *k) {
                return bad(at, format!("«{other}» and «{k}» make the same Dart name"));
            }
        }
    }
    Ok(table)
}

fn value_of(v: &toml::Value, at: &str) -> Result<Value, Error> {
    match v {
        toml::Value::String(s) => Ok(Value::Text(parse(s, at)?)),
        toml::Value::Array(items) => {
            let mut list = Vec::new();
            for item in items {
                let toml::Value::String(s) = item else {
                    return bad(at, "a list holds strings only");
                };
                match parse(s, at)?.as_slice() {
                    [] => list.push(String::new()),
                    [Part::Lit(l)] => list.push(l.clone()),
                    _ => return bad(at, "a list's texts can't have placeholders"),
                }
            }
            Ok(Value::List(list))
        }
        toml::Value::Table(_) => bad(at, "a platform table holds texts, not tables"),
        _ => bad(at, "a text is a string, a list of strings or a table"),
    }
}

/// `{name}` placeholders, `{{` and `}}` braces.
pub fn parse(s: &str, at: &str) -> Result<Vec<Part>, Error> {
    let mut parts = Vec::new();
    let mut lit = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                lit.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                lit.push('}');
            }
            '{' => {
                let mut name = String::new();
                loop {
                    match chars.next() {
                        Some('}') => break,
                        Some(ch) => name.push(ch),
                        None => return bad(at, "«{» without its «}» (write «{{» for a brace)"),
                    }
                }
                check_name(&name, at)?;
                if !lit.is_empty() {
                    parts.push(Part::Lit(std::mem::take(&mut lit)));
                }
                parts.push(Part::Arg(name));
            }
            '}' => return bad(at, "a lone «}» (write «}}» for a brace)"),
            _ => lit.push(c),
        }
    }
    if !lit.is_empty() {
        parts.push(Part::Lit(lit));
    }
    Ok(parts)
}

/// A template's placeholders, each once, in the order they first show.
pub fn args(parts: &[Part]) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for p in parts {
        if let Part::Arg(a) = p
            && !out.contains(&a.as_str())
        {
            out.push(a);
        }
    }
    out
}

const RUST_KEYWORDS: &[&str] = &[
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "crate",
    "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if", "impl",
    "in", "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub", "ref",
    "return", "self", "static", "struct", "super", "trait", "true", "try", "type", "typeof",
    "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
];

const DART_RESERVED: &[&str] = &[
    "assert",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "default",
    "do",
    "else",
    "enum",
    "extends",
    "false",
    "final",
    "finally",
    "for",
    "if",
    "in",
    "is",
    "new",
    "null",
    "rethrow",
    "return",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "var",
    "void",
    "while",
    "with",
    "hashCode",
    "toString",
    "runtimeType",
    "noSuchMethod",
];

/// `[a-z][a-z0-9_]*`, no `__`, no `_` at the end, and no keyword of either language.
fn check_name(name: &str, at: &str) -> Result<(), Error> {
    let ok = name.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !name.contains("__")
        && !name.ends_with('_');
    if !ok {
        return bad(
            at,
            format!("«{name}»: a name is lowercase letters, digits and single «_»"),
        );
    }
    if RUST_KEYWORDS.contains(&name) || DART_RESERVED.contains(&camel(name).as_str()) {
        return bad(at, format!("«{name}» is a keyword in Rust or Dart"));
    }
    Ok(())
}

/// `no_punch_yet` → `noPunchYet`.
pub fn camel(name: &str) -> String {
    let mut out = String::new();
    let mut up = false;
    for c in name.chars() {
        if c == '_' {
            up = true;
        } else if up {
            out.extend(c.to_uppercase());
            up = false;
        } else {
            out.push(c);
        }
    }
    out
}

fn pascal(name: &str) -> String {
    let c = camel(name);
    let mut chars = c.chars();
    chars
        .next()
        .map(|f| f.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Every table's Dart class name is its own.
fn check_dart_names(catalog: &Catalog) -> Result<(), Error> {
    fn walk(
        t: &Table,
        prefix: &str,
        path: &str,
        seen: &mut BTreeMap<String, String>,
    ) -> Result<(), Error> {
        let class = format!("{prefix}{}", pascal(&t.name));
        let path = if path.is_empty() {
            t.name.clone()
        } else {
            format!("{path}.{}", t.name)
        };
        if let Some(other) = seen.insert(class.clone(), path.clone()) {
            return bad(&path, format!("its Dart class {class} is also {other}'s"));
        }
        for sub in &t.tables {
            walk(sub, &class, &path, seen)?;
        }
        Ok(())
    }
    let mut seen = BTreeMap::new();
    for f in &catalog.files {
        walk(f, "T", "", &mut seen)?;
    }
    Ok(())
}

/// The texts as Rust: a module per file and table. `phone` tables are left out.
pub fn rust(catalog: &Catalog) -> String {
    let mut out = String::from(
        "// Made by text-gen from core/text/*.toml: change the catalog, not this.\n\n",
    );
    for f in &catalog.files {
        let _ = writeln!(out, "#[doc = {:?}]", format!("`core/text/{}.toml`", f.name));
        rust_table(&mut out, f);
    }
    out
}

fn rust_table(out: &mut String, t: &Table) {
    let _ = writeln!(out, "pub mod {} {{", t.name);
    for (key, value) in t.items_for(App::Desktop) {
        let upper = key.to_ascii_uppercase();
        match value {
            Value::List(items) => {
                let _ = writeln!(out, "pub const {upper}: &[&str] = &[");
                for item in items {
                    let _ = writeln!(out, "    {item:?},");
                }
                let _ = writeln!(out, "];");
            }
            Value::Text(parts) => match args(parts).as_slice() {
                [] => {
                    let text = plain(parts);
                    let _ = writeln!(
                        out,
                        "#[doc = {text:?}]\npub const {upper}: &str = {text:?};"
                    );
                }
                [one] => {
                    let _ = writeln!(
                        out,
                        "#[doc = {:?}]\npub fn {key}({one}: impl ::core::fmt::Display) -> ::std::string::String {{\n    ::std::format!({:?})\n}}",
                        template(parts),
                        template(parts),
                    );
                }
                // Two or more are named, so rewording a text that moves them can't swap them:
                // `NoteLate { at: …, core_start: … }.to_string()`.
                names => {
                    let name = pascal(key);
                    let generics: Vec<String> = (0..names.len()).map(|i| format!("P{i}")).collect();
                    let fields: Vec<String> = names
                        .iter()
                        .zip(&generics)
                        .map(|(n, g)| format!("    pub {n}: {g},"))
                        .collect();
                    let bounds: Vec<String> = generics
                        .iter()
                        .map(|g| format!("{g}: ::core::fmt::Display"))
                        .collect();
                    let _ = writeln!(
                        out,
                        "#[doc = {doc:?}]\npub struct {name}<{gs}> {{\n{fields}\n}}\n\
                         impl<{bounds}> ::core::fmt::Display for {name}<{gs}> {{\n    \
                         fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {{\n        \
                         let Self {{ {names} }} = self;\n        ::core::write!(f, {fmt:?})\n    }}\n}}",
                        doc = template(parts),
                        gs = generics.join(", "),
                        fields = fields.join("\n"),
                        bounds = bounds.join(", "),
                        names = names.join(", "),
                        fmt = template(parts),
                    );
                }
            },
        }
    }
    for sub in &t.tables {
        rust_table(out, sub);
    }
    let _ = writeln!(out, "}}");
}

/// A text without placeholders as it reads.
fn plain(parts: &[Part]) -> String {
    parts
        .iter()
        .map(|p| match p {
            Part::Lit(l) => l.as_str(),
            Part::Arg(_) => "",
        })
        .collect()
}

/// A template as written in the catalog (and as Rust's `format!` reads it).
fn template(parts: &[Part]) -> String {
    let mut s = String::new();
    for p in parts {
        match p {
            Part::Lit(l) => s.push_str(&l.replace('{', "{{").replace('}', "}}")),
            Part::Arg(a) => {
                let _ = write!(s, "{{{a}}}");
            }
        }
    }
    s
}

/// The texts as Dart: a class per table (`TToday`, `TTodayHeadline`). `desktop` tables are left out.
pub fn dart(catalog: &Catalog) -> String {
    let mut out = String::from(
        "// Made by text-gen from the core's text/*.toml: change the catalog, not this (`make text`).\n\n",
    );
    for f in &catalog.files {
        dart_table(&mut out, f, "T");
    }
    out
}

fn dart_table(out: &mut String, t: &Table, prefix: &str) {
    let class = format!("{prefix}{}", pascal(&t.name));
    let items = t.items_for(App::Phone);
    if !items.is_empty() {
        let _ = writeln!(out, "abstract final class {class} {{");
        for (key, value) in items {
            let name = camel(key);
            match value {
                Value::List(list) => {
                    let quoted: Vec<String> = list
                        .iter()
                        .map(|s| dart_string(&[Part::Lit(s.clone())]))
                        .collect();
                    let _ = writeln!(
                        out,
                        "  static const {name} = <String>[{}];",
                        quoted.join(", ")
                    );
                }
                Value::Text(parts) => match args(parts).as_slice() {
                    [] => {
                        let _ = writeln!(out, "  static const {name} = {};", dart_string(parts));
                    }
                    [one] => {
                        let _ = writeln!(
                            out,
                            "  static String {name}(Object {}) => {};",
                            camel(one),
                            dart_string(parts)
                        );
                    }
                    // Two or more are named, as in Rust.
                    names => {
                        let params: Vec<String> = names
                            .iter()
                            .map(|n| format!("required Object {}", camel(n)))
                            .collect();
                        let _ = writeln!(
                            out,
                            "  static String {name}({{{}}}) => {};",
                            params.join(", "),
                            dart_string(parts)
                        );
                    }
                },
            }
        }
        let _ = writeln!(out, "}}\n");
    }
    for sub in &t.tables {
        dart_table(out, sub, &class);
    }
}

/// A single-quoted Dart string, placeholders interpolated (`$name`, or `${name}` before a letter).
fn dart_string(parts: &[Part]) -> String {
    let mut s = String::from("'");
    for (i, p) in parts.iter().enumerate() {
        match p {
            Part::Lit(l) => {
                for c in l.chars() {
                    match c {
                        '\\' => s.push_str("\\\\"),
                        '\'' => s.push_str("\\'"),
                        '$' => s.push_str("\\$"),
                        '\n' => s.push_str("\\n"),
                        '\r' => s.push_str("\\r"),
                        '\t' => s.push_str("\\t"),
                        c if c.is_control() => {
                            let _ = write!(s, "\\u{{{:x}}}", c as u32);
                        }
                        c => s.push(c),
                    }
                }
            }
            Part::Arg(a) => {
                let name = camel(a);
                let next = match parts.get(i + 1) {
                    Some(Part::Lit(l)) => l.chars().next(),
                    _ => None,
                };
                if next.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$') {
                    let _ = write!(s, "${{{name}}}");
                } else {
                    let _ = write!(s, "${name}");
                }
            }
        }
    }
    s.push('\'');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(text: &str) -> Result<Catalog, Error> {
        from_files(vec![("today".into(), text.into())])
    }

    #[test]
    fn placeholders_and_braces() {
        let lit = |s: &str| Part::Lit(s.into());
        let arg = |s: &str| Part::Arg(s.into());
        let cases: &[(&str, Vec<Part>)] = &[
            ("امروز", vec![lit("امروز")]),
            (
                "ساعت {time} می‌توانی بروی",
                vec![lit("ساعت "), arg("time"), lit(" می‌توانی بروی")],
            ),
            ("{a}{b}", vec![arg("a"), arg("b")]),
            ("{{x}}", vec![lit("{x}")]),
            ("", vec![]),
        ];
        for (s, want) in cases {
            assert_eq!(&parse(s, "t").unwrap(), want, "{s}");
        }
        for s in ["{", "}", "{Time}", "{a b}", "{}", "x {type} y"] {
            assert!(parse(s, "t").is_err(), "{s}");
        }
    }

    #[test]
    fn args_once_in_order() {
        let p = parse("{b} {a} {b}", "t").unwrap();
        assert_eq!(args(&p), ["b", "a"]);
    }

    #[test]
    fn a_half_space_survives() {
        // ZWNJ (U+200C) in «می‌توانی» stays in both languages' output.
        let c = one("leave = \"می\u{200c}توانی {time}\"").unwrap();
        assert!(rust(&c).contains("می\\u{200c}توانی {time}"));
        assert!(dart(&c).contains("'می\u{200c}توانی $time'"));
    }

    #[test]
    fn platform_tables_join_their_app_only() {
        let c = one(r#"
title = "امروز"
[headline]
done = "تمام شد"
[headline.desktop]
sub = "از نوار سیستم"
[headline.phone]
sub = "از گوشی"
"#)
        .unwrap();
        let rs = rust(&c);
        assert!(rs.contains("pub const SUB: &str = \"از نوار سیستم\";"));
        assert!(!rs.contains("از گوشی"));
        let dt = dart(&c);
        assert!(dt.contains("abstract final class TTodayHeadline {"));
        assert!(dt.contains("static const sub = 'از گوشی';"));
        assert!(!dt.contains("از نوار سیستم"));
        assert!(dt.contains("abstract final class TToday {\n  static const title = 'امروز';"));
    }

    #[test]
    fn templates_become_functions() {
        let c = one(
            "left = \"هنوز {span} مانده\"\nsince = \"از ورود {at} تا {float_start}\"\npoints = [\"یک\", \"دو\"]",
        )
        .unwrap();
        let rs = rust(&c);
        assert!(rs.contains(
            "pub fn left(span: impl ::core::fmt::Display) -> ::std::string::String {\n    ::std::format!(\"هنوز {span} مانده\")\n}"
        ));
        // Two placeholders are named fields, so a reworded text can't swap them.
        assert!(
            rs.contains("pub struct Since<P0, P1> {\n    pub at: P0,\n    pub float_start: P1,\n}")
        );
        assert!(rs.contains("let Self { at, float_start } = self;"));
        assert!(rs.contains("pub const POINTS: &[&str] = &[\n    \"یک\",\n    \"دو\",\n];"));
        let dt = dart(&c);
        assert!(dt.contains("static String left(Object span) => 'هنوز $span مانده';"));
        assert!(dt.contains(
            "static String since({required Object at, required Object floatStart}) => 'از ورود $at تا $floatStart';"
        ));
        assert!(dt.contains("static const points = <String>['یک', 'دو'];"));
    }

    #[test]
    fn dart_escapes() {
        let p = parse("it's $5 {n}x {{}}", "t").unwrap();
        assert_eq!(dart_string(&p), r"'it\'s \$5 ${n}x {}'");
    }

    #[test]
    fn mistakes_are_refused() {
        let cases = [
            ("x = 1", "a text is"),
            ("[t]\nx = \"a\"\n[t.desktop]\nx = \"b\"", "both shared"),
            ("[desktop.inner]\nx = \"a\"", "not tables"),
            ("Title = \"a\"", "lowercase"),
            ("match = \"a\"", "keyword"),
            ("item_1 = \"a\"\nitem1 = \"b\"", "same Dart name"),
            ("l = [\"{a}\"]", "placeholders"),
        ];
        for (text, why) in cases {
            let e = one(text).unwrap_err().to_string();
            assert!(e.contains(why), "{text}: {e}");
        }
        let e = from_files(vec![
            ("today".into(), "[headline]\nx = \"a\"".into()),
            ("today_headline".into(), "x = \"b\"".into()),
        ])
        .unwrap_err();
        assert!(e.to_string().contains("TTodayHeadline"), "{e}");
    }
}
