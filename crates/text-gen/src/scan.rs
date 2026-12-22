//! Finds the Persian left in a source's string literals, for the guards that keep the apps' texts in
//! the catalog: `tests/no_persian.rs` here (the core) and the desktop's `ui/tests/no_persian.rs`.

use std::path::Path;

/// `file:line: text` for each Persian literal in the `.rs` files under `dirs` (paths from `root`)
/// that isn't in `stays`: (file, the texts that stay there, whole).
pub fn left_in(root: &Path, dirs: &[&str], stays: &[(&str, &[&str])]) -> Vec<String> {
    let mut files = Vec::new();
    for d in dirs {
        walk(&root.join(d), &mut files);
    }
    assert!(!files.is_empty(), "no sources under {dirs:?}");
    files.sort();
    let mut found = Vec::new();
    for path in files {
        let name = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let src = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
        let ok = stays
            .iter()
            .filter(|(f, _)| *f == name)
            .flat_map(|(_, t)| t.iter())
            .collect::<Vec<_>>();
        for (line, text) in persian_literals(&src) {
            if !ok.contains(&&text.as_str()) {
                found.push(format!("{name}:{line}: {text}"));
            }
        }
    }
    found
}

fn walk(dir: &Path, files: &mut Vec<std::path::PathBuf>) {
    let entries = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    for path in entries.map(|e| e.expect("a readable folder").path()) {
        if path.is_dir() {
            walk(&path, files);
        } else if path.extension().is_some_and(|x| x == "rs") {
            files.push(path);
        }
    }
}

fn persian(s: &str) -> bool {
    s.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c))
}

fn starts(chars: &[char], with: &str) -> bool {
    with.chars()
        .enumerate()
        .all(|(k, c)| chars.get(k) == Some(&c))
}

/// The string literals with Persian in them, with their line, `#[cfg(test)]` items aside (tests
/// assert what the screens say): a small lexer that knows comments, strings, raw strings, char
/// literals and lifetimes.
pub fn persian_literals(src: &str) -> Vec<(usize, String)> {
    let chars: Vec<char> = src.chars().collect();
    let at = |i: usize| chars.get(i).copied().unwrap_or('\0');
    let mut out = Vec::new();
    let (mut i, mut line) = (0, 1);
    // Inside a test item: how many of its braces are open, and where `out` stood before it.
    let mut test: Option<(usize, usize)> = None;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '#' if test.is_none() && starts(&chars[i..], "#[cfg(test)]") => {
                test = Some((0, out.len()));
                i += "#[cfg(test)]".len();
            }
            '{' | '}' | ';' if test.is_some() => {
                if let Some((open, before)) = test {
                    let open = match c {
                        '{' => open + 1,
                        '}' => open.saturating_sub(1),
                        _ => open,
                    };
                    test = Some((open, before));
                    if open == 0 {
                        out.truncate(before);
                        test = None;
                    }
                }
                i += 1;
            }
            '\n' => {
                line += 1;
                i += 1;
            }
            '/' if at(i + 1) == '/' => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '/' if at(i + 1) == '*' => {
                let mut depth = 0;
                while i < chars.len() {
                    if chars[i] == '/' && at(i + 1) == '*' {
                        depth += 1;
                        i += 2;
                    } else if chars[i] == '*' && at(i + 1) == '/' {
                        depth -= 1;
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        if chars[i] == '\n' {
                            line += 1;
                        }
                        i += 1;
                    }
                }
            }
            '"' => {
                let start = line;
                let mut s = String::new();
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\\' {
                        s.push(chars[i]);
                        i += 1;
                    }
                    if at(i) == '\n' {
                        line += 1;
                    }
                    s.push(at(i));
                    i += 1;
                }
                i += 1;
                if persian(&s) {
                    out.push((start, s));
                }
            }
            'r' if (at(i + 1) == '"' || at(i + 1) == '#')
                && !(i > 0 && (chars[i - 1].is_alphanumeric() || chars[i - 1] == '_')) =>
            {
                let mut j = i + 1;
                let mut hashes = 0;
                while at(j) == '#' {
                    hashes += 1;
                    j += 1;
                }
                if at(j) != '"' {
                    i += 1;
                    continue;
                }
                let start = line;
                let close: String = std::iter::once('"')
                    .chain(std::iter::repeat_n('#', hashes))
                    .collect();
                let rest: String = chars[j + 1..].iter().collect();
                let end = rest.find(&close).unwrap_or(rest.len());
                let s = &rest[..end];
                line += s.matches('\n').count();
                if persian(s) {
                    out.push((start, s.to_string()));
                }
                i = j + 1 + s.chars().count() + close.chars().count();
            }
            // A char literal ('x', '\n', '"'), or a lifetime ('a), which has no closing quote.
            '\'' if at(i + 1) == '\\' => {
                i += 2;
                while i < chars.len() && chars[i] != '\'' {
                    i += 1;
                }
                i += 1;
            }
            '\'' if at(i + 2) == '\'' => i += 3,
            _ => i += 1,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_literals_not_comments() {
        let src = "// «امروز»\n/* «فردا» */ let a = \"ورود\";\nlet b = r#\"خروج\"#;\nlet c = 'x'; let d = \"ok\";\nfn f<'a>() {}\n";
        assert_eq!(
            persian_literals(src),
            vec![(2, "ورود".to_string()), (3, "خروج".to_string())]
        );
    }

    #[test]
    fn skips_each_test_item_and_nothing_after_it() {
        let src = "#[cfg(test)]\nfn t() { if x { \"یک}\" } }\n#[cfg(test)]\nuse a::b;\nlet a = \"دو\";\n#[cfg(test)]\nmod tests { const S: &str = \"سه\"; }\n";
        assert_eq!(persian_literals(src), vec![(5, "دو".to_string())]);
    }
}
