# Shenavar core

[فارسی](README.fa.md)

The part of [Shenavar](https://github.com/shenavar-project/shenavar-desktop) both apps run: the attendance
rules, the adapters for the two Elm-o-Sanat systems, a mock server for working away from the office,
the local cache, the phone's QR sign-in and `AppCore`, the one service the apps talk to. Rust, no UI.

- **[Shenavar for the desktop](https://github.com/shenavar-project/shenavar-desktop)** (Windows, macOS, Linux;
  Tauri) calls `AppCore` from its window's commands.
- **[Shenavar for the phone](https://github.com/shenavar-project/shenavar-mobile)** (Android, iPhone; Flutter)
  loads `crates/mobile-ffi`: the same `AppCore` behind one C function, `shenavar_call(method, json)`.

Both have this repo as their `core/` submodule, so every figure either app shows (when you can leave,
the period's balance, what needs fixing) comes from the same code and the same tests.

## Compatible Elm-o-Sanat versions

Shenavar is not made by or affiliated with Elm-o-Sanat. It talks to the system the way its own web pages
do, so it follows the versions it was built against:

| System | Version | Adapter | What works |
|---|---|---|---|
| The new system (web app with a JSON API, usually at `es.…`) | 3.0 (build code 0.5, published 1405/05/26) | `provider-es` | sign-in, punches, leaves, missions, the system's day results and balance; files manual punches, leaves and telework missions |
| The old site (ASP.NET WebForms) | 1400.0.1.3 | `provider-elmosanat` | sign-in, punches, leaves, the work calendar, the period report; requests are built but not yet tried on a real server |

The versions are the ones the system reported when its answers were captured (`fixtures/`). Another
version may answer differently; if something reads wrong, send a problem report from the app
(«گزارش مشکل»). Both systems answer only on their organization's network, as the apps say.

## Layout

```
crates/
  domain/              plain types: punches, leaves, minutes, Jalali dates. No I/O
  rules/               the attendance policy and the day and period figures. Pure functions
  provider/            the AttendanceProvider trait and an in-process mock
  provider-es/         the new system's adapter (JSON)
  provider-elmosanat/  the old site's adapter (forms and HTML tables)
  mock-elmosanat/      a fake server: made-up people (sim), or the captured answers replayed
  store/               SQLite cache, migrations, config.toml
  secrets/             the password: the OS keyring, or a file encrypted with a key from the device
  sync/                polling, diffs, change events
  io/                  Excel import and export
  pair/                the phone's QR sign-in over the LAN (ChaCha20-Poly1305)
  app-core/            AppCore: sync, cache, every figure the apps show, problem reports
  dto/                 the versioned types the apps read (golden files in tests/golden)
  mobile-ffi/          AppCore for the phone, one C function; the demo runs the mock in-process
  dev-api/             AppCore over HTTP, to look at the DTOs with curl (development only)
  text/, text-gen/     every text the apps show, as code made from the catalog (Rust, and Dart for the phone)
text/                  the text catalog: every text both apps show, a file per screen (TOML, Persian)
fixtures/              captured answers of both systems (names and ids replaced), mock personas
docs/                  what is known about both systems; every config.toml and policy.toml field
policy.toml            the default rules
```

[CLAUDE.md](CLAUDE.md) holds every attendance rule of both apps; [docs/decisions.md](docs/decisions.md) is the log of the
decisions behind them.

## Working on it

Rust stable (edition 2024). `make help` lists the tasks:

```sh
make ci          # format check, clippy, every test, the contract suite against the mock
make mock        # the fake server on 127.0.0.1:8787: personas punctual late early missing telework multi leaves, password demo
make mock-es     # the new system's captured answers replayed (any user; `wrong` is refused)
```

A change here reaches the apps when they move their submodule: commit it here, then `git add core`
in the app. Keep `mobile-ffi`'s methods in step with the desktop's commands, and add fields to the DTOs
rather than renaming them.

## Privacy

- Passwords, cookies and tokens are never written to the cache, the config, the logs or the fixtures.
- Nothing is registered on your behalf: the apps send only the requests the system itself offers, after
  you confirm each one.
- The captured answers in `fixtures/` have names, personnel numbers, emails, addresses and session data
  replaced, and the attendance times aren't real: each day's are moved by some minutes, the same in both
  systems' answers, and the systems' own figures recomputed to match.
