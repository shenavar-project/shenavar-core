# Every text in one place: the text catalog

Asked 1405/09/30: "for all texts, I want to use i18n, for both mobile and desktop version, and readable from a
toml file", then "I want to read all texts and change them for better ux writing, and ui design." Asked back: the
goal is one source of wording that the user can read and edit, in Persian only. Not a second language (no LTR, no
English plurals, no calendar switch), and not editing at run time: an edit is followed by a build, as any change.
UI design changes come after, as their own work.

## The catalog

`core/text/*.toml`, in the core because both apps have it as their `core/` submodule. One file per screen
(`today.toml`, `issues.toml`, `send.toml` …), plus `common.toml` for the words many screens share (what a day, a
punch, a request or a problem is called). A file is read like its screen: keys in the order they show, a comment
on each saying where.

```toml
# Today («امروز»): when you can leave, the ring, today's punches, this week.
title = "امروز"

[headline]
# Clocked in, with time still owed
leave_at = "ساعت {time} می‌توانی بروی"

[headline.desktop]
# No punch yet; the desktop also has the tray to note it
no_punch_yet_sub = "… پایین یا از منوی نوار سیستم بنویس …"

[headline.phone]
no_punch_yet_sub = "… پایین بنویس …"
```

- A value is a string, a table, or an array of strings (a list, e.g. the disclaimer's points).
- `{name}` is a placeholder: the caller passes it already formatted (Persian digits, a clock, a span), so the
  catalog holds no formatting logic. `{{` and `}}` are literal braces. Names are lowercase `snake_case`.
- Tables named `desktop` and `phone` hold wording one app has, or says differently. Their keys join the table
  above them in that app only, so both apps' code reads `headline.no_punch_yet_sub` and each gets its own. A key
  in both the shared table and a platform table is an error.
- Keys and file names: `[a-z][a-z0-9_]*`, never a Rust or Dart keyword where they become a name.

## Code from the catalog

Nothing parses TOML while the apps run. Two crates in the core:

- `crates/text-gen`: reads and checks the catalog (placeholders, names, collisions) and writes Rust or Dart.
  A library for `text`'s build script and a binary, `text-gen dart`, for the phone.
- `crates/text`: its build script runs the generator into `OUT_DIR`; the crate is that code. A plain value is a
  `pub const NAME: &str`, a value with one placeholder a `pub fn name(x: impl Display) -> String`
  (`text::today::headline::leave_at(clock(at))`), with two or more a struct of named fields that is `Display`
  (`text::common::note::BeforeWindow { at, count_from }.to_string()`), a list a `pub const NAME: &[&str]`; a file
  or a table is a module. `phone` tables are left out. The desktop's `ui` and `app`, and the core's own crates,
  depend on it.
- The phone: `make text` writes `lib/core/text.g.dart` (committed, `dart format`ted): a class per table,
  `TToday`, `TTodayHeadline`, with `static const` values (so `const Text(TToday.title)` still works) and
  `static String` methods for templates, their placeholders named parameters when there are two or more.
  `desktop` tables are left out. `make check` fails if the file is stale.

A missing key, a placeholder renamed or dropped, fails the build of the app that uses it. Placeholders are passed
by name wherever a text has more than one, so a rewrite that moves them around can't swap two values.

## Moving the texts

- **Byte for byte.** Moving a text never changes it, half-spaces (ZWNJ) included. `core/scripts/text-moved.py`
  checks it: every Persian literal a moved file had at the commit before is found in the catalog (`{}` and
  `{name}` compared alike). Rewrites come later, in their own commits, each with its CHANGELOG line.
- **Where the apps differ, both stay.** When the phone and the desktop word the same thing differently, both
  go in, under `desktop` and `phone`, and the differences are listed for the user to settle.
- **No sentences from pieces.** «ساعت {time} می‌توانی بروی» and «از ساعت {time} می‌توانی بروی» are two keys.
  Code that already joins pieces keeps its pieces for now (moved as they are).
- **What stays in code:**
  - The Persian in `provider-elmosanat`, `provider-es` and `mock-elmosanat`: the servers' own wording, which the
    code matches (never reworded).
  - Logs, internal errors, doc comments and tests (they assert what the screens say, so they keep literals).
  - Persian digits and the calendar's month and weekday names (`format.rs`, `fa.dart`): formatting, not copy.
  - Android's and iOS's app names and permission texts, which live in the platforms' own files.
- **The disclaimer** moves in, marked as the user's own text, word for word.
  - The phone's native texts (widgets, shortcuts, the notification channel), in Swift, Kotlin and `res/`: the catalog
    writes none of these.
  - The words `io/src/table.rs` looks for in an imported file's headers. The headers the export writes are in
    `excel.toml`, apart from the screens' words, so rewording a screen never changes the workbook.
- **No going back.** A test fails if a Persian string literal turns up in the code (comments and tests aside):
  `ui/tests/no_persian.rs` (the window and the tray), `crates/text-gen/tests/no_persian.rs` (the core) and the
  phone's `test/text_test.dart`. All moved by 1405/10/01.

## Order

1. The two crates and the phone's generator, then the shared words (`ui/src/status.rs`, the matching part of
   `lib/ui/words.dart`) and Today on both apps. `make ci` in all three repos; the core is committed and pushed
   first, then each app records it. The user reads `today.toml` and says go on.
2. Then a screen at a time, one commit each, both apps together, until no Persian literal is left outside the
   list above: the day panel, the calendar, problems, requests, the confirm dialog, balance, reports, settings,
   help, the slides, about and changes, the tray and notifications, the core's own messages.
