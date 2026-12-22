#!/usr/bin/env python3
"""Checks that texts moved into the catalog (core/text/*.toml) came over byte for byte.

Every Persian string literal a file had at REV (the commit before the move; comments and a Rust
file's test module aside) must be found in the catalog exactly, half-spaces (ZWNJ) included.
Placeholders compare alike: Rust's `{}`/`{name}`, Dart's `$x`/`${…}` and the catalog's `{name}`, and a
joiner at a literal's edge (« · », « + », « − », « = ») may have stayed in the code. A literal is
"whole" when it is a catalog text (a placeholder standing for any part of it); one found only inside
a longer text (a piece of a sentence the code joined, or a short word that happens to be there) is
listed to look at by eye; one not found at all fails.

  python3 -I core/scripts/text-moved.py [--rev HEAD] [--catalog DIR] FILE...

Run from the repo the files are in; FILE is a path in it (.rs or .dart). Prints what is missing
and exits 1 if anything is.
"""

import argparse
import pathlib
import re
import subprocess
import sys
import tomllib

ARG = "\x00"  # a placeholder, whatever its spelling


def persian(s):
    return any("؀" <= c <= "ۿ" for c in s)


TOKEN = re.compile(r'''"(?:\\.|[^"\\])*"|\br(#*)".*?"\1|//[^\n]*|/\*.*?\*/|'(?:\\[^']+|[^'\\])'|[{};]''', re.S)


def without_tests(src):
    """The source with each `#[cfg(test)]` item blanked (its lines kept)."""
    while (at := src.find("#[cfg(test)]")) >= 0:
        depth, end = 0, len(src)
        for m in TOKEN.finditer(src, at):
            depth += {"{": 1, "}": -1}.get(m[0], 0)
            if depth == 0 and m[0] in "};":
                end = m.end()
                break
        src = src[:at] + "\n" * src.count("\n", at, end) + src[end:]
    return src


def rust_literals(src):
    """(line, text) of each string literal, escapes resolved, format placeholders as ARG."""
    src = without_tests(src)
    out, i, line, n = [], 0, 1, len(src)
    at = lambda k: src[k] if k < n else ""
    while i < n:
        c = src[i]
        if c == "\n":
            line += 1
            i += 1
        elif c == "/" and at(i + 1) == "/":
            while i < n and src[i] != "\n":
                i += 1
        elif c == "/" and at(i + 1) == "*":
            depth = 0
            while i < n:
                if src[i] == "/" and at(i + 1) == "*":
                    depth += 1
                    i += 2
                elif src[i] == "*" and at(i + 1) == "/":
                    depth -= 1
                    i += 2
                    if depth == 0:
                        break
                else:
                    line += src[i] == "\n"
                    i += 1
        elif c == '"':
            start, buf = line, []
            i += 1
            while i < n and src[i] != '"':
                if src[i] == "\\":
                    e = at(i + 1)
                    if e == "u":
                        j = src.index("}", i)
                        buf.append(chr(int(src[i + 3 : j], 16)))
                        i = j + 1
                        continue
                    if e == "\n":  # a line continuation: the newline and the next indent go
                        i += 2
                        while i < n and src[i] in " \t\n":
                            line += src[i] == "\n"
                            i += 1
                        continue
                    buf.append({"n": "\n", "t": "\t", "r": "\r", "0": "\0"}.get(e, e))
                    i += 2
                    continue
                line += src[i] == "\n"
                buf.append(src[i])
                i += 1
            i += 1
            out.append((start, rust_format("".join(buf))))
        elif c == "r" and at(i + 1) in '"#' and not (i and (src[i - 1].isalnum() or src[i - 1] == "_")):
            j, hashes = i + 1, 0
            while at(j) == "#":
                hashes += 1
                j += 1
            if at(j) != '"':
                i += 1
                continue
            close = '"' + "#" * hashes
            end = src.find(close, j + 1)
            end = n if end < 0 else end
            text = src[j + 1 : end]
            out.append((line, rust_format(text)))
            line += text.count("\n")
            i = end + len(close)
        elif c == "'" and at(i + 1) == "\\":
            i = src.index("'", i + 2) + 1
        elif c == "'" and at(i + 2) == "'":
            i += 3
        else:
            i += 1
    return [(l, t) for l, t in out if persian(t)]


def rust_format(s):
    s = re.sub(r"\{[^{}]*\}", ARG, s.replace("{{", "\x01").replace("}}", "\x02"))
    return s.replace("\x01", "{").replace("\x02", "}")


def dart_literals(src):
    """(line, text) of each string literal, interpolations as ARG (and their own strings too)."""
    out = []
    n = len(src)
    at = lambda k: src[k] if k < n else ""

    def code(i, line, until_brace):
        depth = 0
        while i < n:
            c = src[i]
            if c == "\n":
                line += 1
                i += 1
            elif c == "/" and at(i + 1) == "/":
                while i < n and src[i] != "\n":
                    i += 1
            elif c == "/" and at(i + 1) == "*":
                end = src.find("*/", i + 2)
                end = n if end < 0 else end
                line += src[i:end].count("\n")
                i = end + 2
            elif c == "{":
                depth += 1
                i += 1
            elif c == "}":
                if until_brace and depth == 0:
                    return i + 1, line
                depth -= 1
                i += 1
            elif c in "'\"":
                raw = i > 0 and src[i - 1] == "r" and not (i > 1 and (src[i - 2].isalnum() or src[i - 2] == "_"))
                i, line = string(i, line, raw)
            else:
                i += 1
        return i, line

    def string(i, line, raw):
        q = src[i]
        triple = src[i : i + 3] == q * 3
        close = q * 3 if triple else q
        i += len(close)
        start, buf = line, []
        while i < n and src[i : i + len(close)] != close:
            c = src[i]
            if c == "\\" and not raw:
                e = at(i + 1)
                buf.append({"n": "\n", "t": "\t", "r": "\r"}.get(e, e))
                i += 2
            elif c == "$" and not raw and at(i + 1) == "{":
                buf.append(ARG)
                i, line = code(i + 2, line, True)
            elif c == "$" and not raw and (at(i + 1).isalpha() or at(i + 1) == "_"):
                buf.append(ARG)
                i += 1
                while i < n and (src[i].isalnum() or src[i] == "_"):
                    i += 1
            else:
                line += c == "\n"
                buf.append(c)
                i += 1
        text = "".join(buf)
        if persian(text):
            out.append((start, text))
        return i + len(close), line

    code(0, 1, False)
    return out


def catalog_values(folder):
    values = []

    def walk(v):
        if isinstance(v, str):
            values.append(rust_format(v))
        elif isinstance(v, list):
            for x in v:
                walk(x)
        elif isinstance(v, dict):
            for x in v.values():
                walk(x)

    for path in sorted(pathlib.Path(folder).glob("*.toml")):
        walk(tomllib.loads(path.read_text(encoding="utf-8")))
    return values


# The joiners the code keeps between texts (« · », the formula's « + − = »), at a piece's edges.
JOINER = re.compile(r"^\s*[·+−=]\s+|\s+[·+−=]\s*$")


def match(literal, values):
    """"whole": the literal is a catalog value, its placeholders standing for the value's (a piece
    the code joined being a whole sentence's start or end there); "part": only somewhere inside one
    (a short word is easily inside another text, so a part is listed for a look by eye); None."""
    for pieces in (literal.split(ARG), [JOINER.sub("", p) for p in literal.split(ARG)]):
        whole = re.compile("^" + ".*?".join(re.escape(p) for p in pieces) + "$", re.S)
        if any(whole.search(v) for v in values):
            return "whole"
    part = re.compile(".*?".join(re.escape(p) for p in pieces if p), re.S)
    return "part" if any(part.search(v) for v in values) else None


def main():
    here = pathlib.Path(__file__).resolve().parent
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--rev", default="HEAD")
    ap.add_argument("--catalog", default=str(here.parent / "text"))
    ap.add_argument("files", nargs="+")
    args = ap.parse_args()
    values = catalog_values(args.catalog)
    missing, parts, total = [], [], 0
    for f in args.files:
        src = subprocess.run(["git", "show", f"{args.rev}:{f}"], capture_output=True, text=True, check=True).stdout
        lits = rust_literals(src) if f.endswith(".rs") else dart_literals(src)
        total += len(lits)
        for line, text in lits:
            how = match(text, values)
            where = f"{f}:{line}: {text.replace(ARG, '{}')!r}"
            if how is None:
                missing.append(where)
            elif how == "part":
                parts.append(where)
    print(f"{total - len(missing) - len(parts)} of {total} Persian literals are a catalog text whole")
    for p in parts:
        print("  only inside a text (look):", p)
    for m in missing:
        print("  not found:", m)
    return 1 if missing else 0


if __name__ == "__main__":
    sys.exit(main())
